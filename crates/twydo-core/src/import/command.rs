//! The steps of `tdo import` below the printing: paths, the new vdir's lock, the freeze check,
//! the download and the run. The CLI only loads the two configurations and prints the result.

use std::collections::BTreeSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use super::download::download;
use super::record;
use super::run::{RunInputs, RunResult, check_formats, check_unused, lock_new, run, sync_of};
use super::{ImportError, snapshot::SourceSnapshot};
use crate::config::Config;
use crate::store::{bind_vdir_state, vdir_state_path};
use crate::sync::freeze;
use crate::sync::lock::LockFile;

pub struct Request {
    /// The old configuration file (its own path must stay out of the way of the directories).
    pub old_config: PathBuf,
    pub old: Config,
    pub new: Config,
    pub snapshot: PathBuf,
    pub accept: BTreeSet<String>,
    pub dry_run: bool,
}

#[derive(Debug)]
pub enum Finished {
    Done {
        report: String,
        config: String,
    },
    DryRun {
        report: String,
        config: String,
    },
    /// Something stops the import: the reasons, with the report when a plan exists.
    Blocked {
        report: String,
        reasons: Vec<String>,
    },
}

/// An absolute path with symlinks resolved; a missing tail is appended to the resolved nearest
/// existing ancestor (a `..` in the missing tail is refused), so symlinks above it count.
pub fn canonical(path: &Path) -> io::Result<PathBuf> {
    let abs = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()?.join(path)
    };
    let mut tail = Vec::new();
    let mut head = abs.as_path();
    loop {
        // `canonicalize` follows `..` through symlinks as the filesystem does.
        match fs::canonicalize(head) {
            Ok(mut found) => {
                for part in tail.iter().rev() {
                    found.push(part);
                }
                return Ok(found);
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                let (Some(name), Some(parent)) = (head.file_name(), head.parent()) else {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        format!(
                            "{} cannot be resolved ('..' in a missing path)",
                            abs.display()
                        ),
                    ));
                };
                tail.push(name.to_os_string());
                head = parent;
            }
            Err(e) => return Err(e),
        }
    }
}

/// Refuses when two of the named paths are equal or one is inside the other.
fn disjoint(paths: &[(&str, PathBuf)]) -> Result<(), ImportError> {
    for (i, (a, pa)) in paths.iter().enumerate() {
        for (b, pb) in &paths[i + 1..] {
            if pa.starts_with(pb) || pb.starts_with(pa) {
                return Err(ImportError::Refused(format!(
                    "the {a} ({}) and the {b} ({}) are the same or one is inside the other",
                    pa.display(),
                    pb.display()
                )));
            }
        }
    }
    Ok(())
}

fn refused(msg: impl Into<String>) -> ImportError {
    ImportError::Refused(msg.into())
}

/// Turns what stops a started import into a blocked result; I/O errors stay errors.
fn stop(e: ImportError) -> Result<Finished, ImportError> {
    match e {
        ImportError::Io(_) => Err(e),
        other => Ok(Finished::Blocked {
            report: String::new(),
            reasons: vec![other.to_string()],
        }),
    }
}

pub fn execute(req: Request) -> Result<Finished, ImportError> {
    let Request {
        old_config,
        mut old,
        mut new,
        snapshot,
        accept,
        dry_run,
    } = req;
    for cfg in [&mut old, &mut new] {
        cfg.vdir = canonical(&cfg.vdir)?;
        cfg.state_dir = cfg.state_dir.as_deref().map(canonical).transpose()?;
    }
    let snapshot = canonical(&snapshot)?;
    let old_config = canonical(&old_config)?;
    let name = snapshot
        .file_name()
        .ok_or_else(|| refused("the snapshot directory has no name"))?
        .to_os_string();
    let mut staging_name = std::ffi::OsString::from(".");
    staging_name.push(&name);
    staging_name.push(".partial");
    let staging = snapshot.with_file_name(staging_name);

    let mut named = vec![
        ("snapshot directory", snapshot.clone()),
        ("snapshot's staging directory", staging),
        ("old vdir", old.vdir.clone()),
        ("new vdir", new.vdir.clone()),
        ("old configuration file", old_config.clone()),
    ];
    // Both bound states are computed, not created, and resolved through their nearest existing
    // ancestor (so a symlink above them counts) before anything is written.
    named.push((
        "old vdir's state",
        canonical(&vdir_state_path(&old.state_dir(), &old.vdir))?,
    ));
    named.push((
        "new vdir's state",
        canonical(&vdir_state_path(&new.state_dir(), &new.vdir))?,
    ));
    disjoint(&named)?;

    let lock = lock_new(&new)?;
    let state = bind_vdir_state(&new.state_dir(), &new.vdir)?;

    let dir = record::dir_of(&state);
    let recorded = record::load(&dir)?;
    let mut fresh = false;
    if let Some(rec) = &recorded {
        if canonical(&rec.snapshot_dir)? != snapshot {
            return Err(refused(format!(
                "the import was started with snapshot {}",
                rec.snapshot_dir.display()
            )));
        }
        if !rec.done {
            // A vdir or state that gained data since the interruption would be synced
            // against the new account.
            check_unused(&new, &state)?;
        }
        if dry_run {
            return Err(refused(if rec.done {
                "the import into the new vdir is done; there is nothing to preview".to_string()
            } else {
                format!(
                    "an import is unfinished; run `tdo import --snapshot {} --old-config {}` \
                     (without --dry-run) to finish it",
                    rec.snapshot_dir.display(),
                    old_config.display()
                )
            }));
        }
    } else {
        match fs::symlink_metadata(&snapshot) {
            Ok(_) => {
                return Err(refused(format!(
                    "{} already exists; a fresh import downloads into a directory that does not",
                    snapshot.display()
                )));
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
        // What needs no download is checked first, so a refusal costs no snapshot.
        check_formats(&old, &new)?;
        check_unused(&new, &state)?;
        sync_of(&old, "old")?;
        sync_of(&new, "new")?;
        fresh = true;
    }
    let (result, downloaded) = proceed(&old, &new, &snapshot, accept, dry_run, &lock, fresh);
    discard_unrecorded(&snapshot, downloaded, &dir);
    result
}

/// Removes a snapshot this invocation downloaded unless a record names it. When the record
/// cannot be checked the snapshot stays.
fn discard_unrecorded(snapshot: &Path, downloaded: bool, record_dir: &Path) {
    if downloaded && matches!(record::exists(record_dir), Ok(false)) {
        let _ = fs::remove_dir_all(snapshot);
    }
}

fn proceed(
    old: &Config,
    new: &Config,
    snapshot: &Path,
    accept: BTreeSet<String>,
    dry_run: bool,
    lock: &LockFile,
    fresh: bool,
) -> (Result<Finished, ImportError>, bool) {
    let mut downloaded = false;
    let result = proceed_inner(
        old,
        new,
        snapshot,
        accept,
        dry_run,
        lock,
        fresh,
        &mut downloaded,
    );
    (result, downloaded)
}

#[allow(clippy::too_many_arguments)]
fn proceed_inner(
    old: &Config,
    new: &Config,
    snapshot: &Path,
    accept: BTreeSet<String>,
    dry_run: bool,
    lock: &LockFile,
    fresh: bool,
    downloaded: &mut bool,
) -> Result<Finished, ImportError> {
    if fresh {
        let sync = sync_of(old, "old")?;
        let (facts, _old_lock) = match freeze::offline(old) {
            Ok(held) => held,
            Err(e) => {
                return Ok(Finished::Blocked {
                    report: String::new(),
                    reasons: vec![e.to_string()],
                });
            }
        };
        let problems = facts.problems();
        if !problems.is_empty() {
            return Ok(Finished::Blocked {
                report: String::new(),
                reasons: problems,
            });
        }
        // The old daemon lock is held until the download is done.
        if let Err(e) = download(sync, snapshot) {
            return stop(e);
        }
        *downloaded = true;
    }
    // Reading the snapshot first gives a clear error when a rerun's snapshot is gone.
    SourceSnapshot::load(snapshot)?;
    let result = run(RunInputs {
        old,
        new,
        snapshot,
        accept,
        dry_run,
        lock,
    });
    match result {
        Ok(RunResult::Done { report, config }) => Ok(Finished::Done { report, config }),
        Ok(RunResult::DryRun { report, config }) => Ok(Finished::DryRun { report, config }),
        Ok(RunResult::Blocked { report, reasons }) => Ok(Finished::Blocked { report, reasons }),
        Err(e) => stop(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snapshot_with_file(root: &Path) -> PathBuf {
        let snap = root.join("snap");
        fs::create_dir_all(&snap).unwrap();
        fs::write(snap.join("manifest.json"), "{}").unwrap();
        snap
    }

    #[test]
    fn a_snapshot_this_run_did_not_download_is_never_deleted() {
        let tmp = tempfile::tempdir().unwrap();
        let snap = snapshot_with_file(tmp.path());
        discard_unrecorded(&snap, false, &tmp.path().join("import"));
        assert!(snap.join("manifest.json").exists());
    }

    #[test]
    fn a_downloaded_snapshot_goes_unless_a_record_names_it() {
        let tmp = tempfile::tempdir().unwrap();
        let snap = snapshot_with_file(tmp.path());
        let dir = tmp.path().join("import");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("record.json"), "{").unwrap();
        discard_unrecorded(&snap, true, &dir);
        assert!(snap.exists());
        // Looking for the record fails (not NotFound): the snapshot stays.
        fs::remove_file(dir.join("record.json")).unwrap();
        let blocked = tmp.path().join("blocked");
        fs::write(&blocked, "x").unwrap();
        discard_unrecorded(&snap, true, &blocked);
        assert!(snap.exists());
        discard_unrecorded(&snap, true, &dir);
        assert!(!snap.exists());
    }
}
