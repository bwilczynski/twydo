//! Copying files out of a backup, with nothing but the backup itself.
use std::collections::BTreeSet;
use std::fs::{self, DirBuilder, OpenOptions};
use std::io::{self, Write as _};
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _};
use std::path::{Path, PathBuf};

use super::compare::{Filter, Side, list_id};
use super::store::{Affected, read_backup, rename_new};
use crate::store::fsio::sync_dir;

pub struct Request {
    /// The backup's own folder.
    pub backup: PathBuf,
    pub filter: Filter,
    /// Must not exist.
    pub out: PathBuf,
    /// Leave damaged files out instead of failing.
    pub skip_damaged: bool,
    /// Folders known to hold live data, when a configuration could be read.
    pub live: Vec<PathBuf>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Extracted {
    pub files: usize,
    /// `<collection>/<file>` of what was left out.
    pub skipped: Vec<String>,
    /// Copied, but the backup does not vouch for them.
    pub doubts: Vec<Affected>,
}

fn refuse(m: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, m.into())
}

/// Whether `dir` looks like part of a vdir, a state directory or a backup store.
fn looks_live(dir: &Path) -> bool {
    let has = |d: &Path, name: &str| d.join(name).symlink_metadata().is_ok();
    let list = |d: &Path| has(d, "displayname");
    let entries = || fs::read_dir(dir).into_iter().flatten().flatten();
    list(dir)
        || has(dir, "store.json")
        || has(dir, "SHA256SUMS")
        || has(dir, "vdirs")
        || entries().any(|e| e.path().extension().is_some_and(|x| x == "ics") || list(&e.path()))
}

fn check_destination(r: &Request) -> io::Result<PathBuf> {
    let name = r
        .out
        .file_name()
        .ok_or_else(|| refuse("choose a new folder for the files"))?;
    let parent = match r.out.parent() {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => Path::new("."),
    };
    let parent = fs::canonicalize(parent)
        .map_err(|e| io::Error::new(e.kind(), format!("{}: {e}", parent.display())))?;
    let out = parent.join(name);
    if out.symlink_metadata().is_ok() {
        return Err(refuse(format!(
            "{} exists; choose a new folder",
            out.display()
        )));
    }
    for live in &r.live {
        // Also one that is not there now: what is made in its place would be taken for it.
        let live_now = super::keeper::resolve(live)?;
        if out.starts_with(&live_now) || live_now.starts_with(&out) {
            return Err(refuse(format!(
                "{} is where Twydo keeps its data; choose a folder elsewhere",
                live.display()
            )));
        }
    }
    let backup = fs::canonicalize(&r.backup)
        .map_err(|e| io::Error::new(e.kind(), format!("{}: {e}", r.backup.display())))?;
    let state = parent
        .ancestors()
        .any(|a| a.file_name().is_some_and(|n| n == "vdirs"));
    // Also deep inside: an empty list of a backup carries no mark of its own.
    let stored = parent.ancestors().any(|a| {
        let has = |n: &str| a.join(n).symlink_metadata().is_ok();
        has("store.json") || has("SHA256SUMS") && has("manifest.json")
    });
    if looks_live(&parent) || stored || state || parent.starts_with(&backup) {
        return Err(refuse(format!(
            "{} looks like a folder of tasks, state or backups; choose one elsewhere",
            parent.display()
        )));
    }
    Ok(out)
}

pub fn extract(r: &Request) -> io::Result<Extracted> {
    extract_with(r, &|| Ok(()))
}

/// [`extract`]; `written` runs before the files become visible under their final name.
#[doc(hidden)]
pub fn extract_with(r: &Request, written: &dyn Fn() -> io::Result<()>) -> io::Result<Extracted> {
    let out = check_destination(r)?;
    let mut skipped = Vec::new();
    let backup = read_backup(&r.backup, &mut |name, e| {
        if !r.skip_damaged {
            return Err(e);
        }
        skipped.push(name.strip_prefix("data/").unwrap_or(name).to_string());
        Ok(())
    })?;
    let side = Side::new(&backup.files, chrono_tz::Tz::UTC);
    let mut names = side.names.clone();
    for id in backup.manifest.lists.keys() {
        names.entry(id.clone()).or_insert_with(|| id.clone());
    }
    let list = match &r.filter.list {
        Some(l) => Some(list_id(&names, l).map_err(refuse)?),
        None => None,
    };
    let of_task: Option<BTreeSet<String>> = r.filter.task.as_ref().map(|uid| {
        side.report
            .tasks
            .iter()
            .filter(|t| t.uid == *uid)
            .map(|t| t.path.to_string_lossy().into_owned())
            .collect()
    });
    // A lost folder is named by its files, or by itself when it had none.
    skipped.sort();
    skipped.dedup();
    let wanted = |rel: &str| {
        list.as_ref()
            .is_none_or(|l| rel.split('/').next() == Some(l.as_str()))
            && of_task.as_ref().is_none_or(|s| s.contains(rel))
    };
    let files: Vec<(&str, &Vec<u8>)> = backup
        .files
        .iter()
        .filter_map(|(n, b)| Some((n.strip_prefix("data/")?, b)))
        .filter(|(rel, _)| wanted(rel))
        .collect();
    if of_task.is_some() && files.is_empty() {
        return Err(refuse("this backup has no such task"));
    }
    if of_task.is_none() {
        skipped.retain(|s| wanted(s));
    }
    let mut folders: BTreeSet<&str> = files
        .iter()
        .filter_map(|(r, _)| r.split('/').next())
        .collect();
    if of_task.is_none() {
        folders.extend(
            names
                .keys()
                .filter(|id| list.as_ref().is_none_or(|l| l == *id))
                .map(String::as_str),
        );
    }
    let parent = out.parent().expect("checked");
    let staging = parent.join(format!(".tdo-extract-{}", uuid::Uuid::new_v4().simple()));
    let done = (|| {
        let dir = |p: &Path| DirBuilder::new().mode(0o700).create(p);
        dir(&staging)?;
        for f in &folders {
            dir(&staging.join(f))?;
        }
        let write = |rel: &str, bytes: &[u8]| -> io::Result<()> {
            let mut f = OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(staging.join(rel))?;
            f.write_all(bytes)?;
            f.sync_all()
        };
        for (rel, bytes) in &files {
            write(rel, bytes)?;
        }
        if !skipped.is_empty() {
            write("SKIPPED", format!("{}\n", skipped.join("\n")).as_bytes())?;
        }
        for f in &folders {
            sync_dir(&staging.join(f))?;
        }
        sync_dir(&staging)?;
        written()?;
        rename_new(&staging, &out)?;
        sync_dir(parent)
    })();
    if let Err(e) = done {
        let _ = fs::remove_dir_all(&staging);
        return Err(e);
    }
    let mut doubts = backup.manifest.incomplete.clone();
    doubts.retain(|a| files.iter().any(|(rel, _)| a.concerns(rel)));
    Ok(Extracted {
        files: files.len(),
        skipped,
        doubts,
    })
}
