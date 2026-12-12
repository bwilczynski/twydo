//! Runs the import: plans it, records the plan durably, then creates the lists and uploads the
//! resources on the new account, create-only, and checks the account against the plan.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use chrono::Utc;

use super::account::{bind, binding_of, blocks_import, client, different, refusal};
use super::destination::{Destination, inspect};
use super::record::{self, ImportRecord, PlannedList, PlannedResource};
use super::snapshot::{SourceSnapshot, sha256_hex};
use super::{ImportError, Options, plan_import};
use crate::config::{Config, StorageFormat, SyncConfig};
use crate::edit::create::new_uid;
use crate::lists::dav::{PutOutcome, canonical_color};
use crate::lists::engine::create_target;
use crate::store::fsio::{LOCK_FILE, create_dirs_durable};
use crate::store::{DAEMON_LOCK_FILE, VDIR_ID_FILE, bind_vdir_state, vdir_state_path};
use crate::sync::lock::LockFile;

/// The colour of a list whose old colour is missing or unreadable.
const DEFAULT_COLOR: &str = "#808080";

pub struct RunInputs<'a> {
    pub old: &'a Config,
    pub new: &'a Config,
    pub snapshot: &'a Path,
    pub accept: BTreeSet<String>,
    pub dry_run: bool,
    /// The new vdir's daemon lock, held by the caller (see [`lock_new`]) for the whole run.
    pub lock: &'a LockFile,
}

#[derive(Debug)]
pub enum RunResult {
    Done {
        report: String,
        config: String,
    },
    Blocked {
        report: String,
        reasons: Vec<String>,
    },
    DryRun {
        report: String,
        config: String,
    },
}

fn refused(msg: impl Into<String>) -> ImportError {
    ImportError::Refused(msg.into())
}

/// Binds the new vdir's state (creating the vdir if missing) and takes its daemon lock without
/// waiting. Refuses while a daemon holds it.
pub fn lock_new(new: &Config) -> Result<LockFile, ImportError> {
    // Every new directory is durable before the first server write: the record that fences a
    // rerun must not be lost to a missing directory entry.
    create_dirs_durable(&new.vdir)?;
    let vdir = fs::canonicalize(&new.vdir)?;
    create_dirs_durable(&vdir_state_path(&new.state_dir(), &vdir))?;
    let state = bind_vdir_state(&new.state_dir(), &new.vdir)?;
    LockFile::take(&state.join(DAEMON_LOCK_FILE), true)?
        .ok_or_else(|| refused("a daemon is running for the new vdir; stop it first"))
}

#[cfg(debug_assertions)]
fn wrote() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static WRITES: AtomicUsize = AtomicUsize::new(0);
    let n = WRITES.fetch_add(1, Ordering::SeqCst) + 1;
    if std::env::var("TWYDO_TEST_IMPORT_ABORT").is_ok_and(|v| v.parse() == Ok(n)) {
        std::process::abort();
    }
}

#[cfg(not(debug_assertions))]
fn wrote() {}

pub(super) fn sync_of<'a>(cfg: &'a Config, which: &str) -> Result<&'a SyncConfig, ImportError> {
    cfg.sync
        .as_ref()
        .ok_or_else(|| refused(format!("the {which} configuration has no [sync] table")))
}

/// Digest of what a rerun must find unchanged besides the accounts: the formats, the reminder
/// settings and the old list preferences.
fn inputs_digest(old: &Config, new: &Config) -> String {
    let text = format!(
        "{:?}|{:?}|{:?}|{:?}|{:?}|{:?}|{:?}|{:?}|{}|{}|{}|{:?}|{:?}|{:?}|{:?}|{:?}|{:?}",
        old.storage.format,
        new.storage.format,
        old.tz(),
        old.morning_time,
        old.work_days,
        old.week_start,
        old.notifications.enabled,
        old.notifications.catch_up_hours,
        serde_json::to_string(&old.lists).unwrap_or_default(),
        serde_json::to_string(&old.groups).unwrap_or_default(),
        old.default_list.clone().unwrap_or_default(),
        new.tz(),
        new.morning_time,
        new.work_days,
        new.week_start,
        new.notifications.enabled,
        new.notifications.catch_up_hours,
    );
    sha256_hex(text.as_bytes())
}

pub(super) fn check_formats(old: &Config, new: &Config) -> Result<(), ImportError> {
    if old.storage.format != StorageFormat::Legacy {
        return Err(refused(
            "the old configuration must have format = \"legacy\"",
        ));
    }
    if new.storage.format != StorageFormat::New {
        return Err(refused("the new configuration must have format = \"new\""));
    }
    Ok(())
}

/// The new vdir must be empty and its state hold nothing but the files binding and locking it
/// (and a previous import's own directory).
pub(super) fn check_unused(new: &Config, state: &Path) -> Result<(), ImportError> {
    if fs::read_dir(&new.vdir)?.next().is_some() {
        return Err(refused(format!(
            "the new vdir {} is not empty",
            new.vdir.display()
        )));
    }
    for entry in fs::read_dir(state)? {
        let name = entry?.file_name().to_string_lossy().into_owned();
        if ![VDIR_ID_FILE, DAEMON_LOCK_FILE, LOCK_FILE, "import"].contains(&name.as_str()) {
            return Err(refused(format!(
                "the new vdir's state is in use ({name} exists in {})",
                state.display()
            )));
        }
    }
    Ok(())
}

fn colour(raw: Option<&str>) -> (String, bool, bool) {
    match raw.and_then(|c| canonical_color(c).map(|k| (k, c))) {
        Some((k, c)) => {
            let dropped = c.len() == 9 && !c[7..].eq_ignore_ascii_case("FF");
            (k, dropped, false)
        }
        None => (DEFAULT_COLOR.to_string(), false, true),
    }
}

fn extras(lists: &[PlannedList], existing: &[(String, String)], ids: bool) -> String {
    let mut out = String::new();
    if ids {
        out.push_str("\nNew account lists\n");
        for l in lists {
            out.push_str(&format!("  {} ({} -> {})\n", l.name, l.old_id, l.new_id));
        }
    }
    let dropped: Vec<&PlannedList> = lists.iter().filter(|l| l.alpha_dropped).collect();
    if !dropped.is_empty() {
        out.push_str("\nColours written without their transparency\n");
        for l in dropped {
            out.push_str(&format!("  {} ({})\n", l.name, l.color));
        }
    }
    let defaulted: Vec<&PlannedList> = lists.iter().filter(|l| l.color_defaulted).collect();
    if !defaulted.is_empty() {
        out.push_str("\nLists without a usable colour\n");
        for l in defaulted {
            out.push_str(&format!(
                "  {}: no colour in the old account; written as {}\n",
                l.name, l.color
            ));
        }
    }
    if !existing.is_empty() {
        out.push_str("\nCalendars the new account already has (left alone)\n");
        for (id, _) in existing {
            out.push_str(&format!("  {id}\n"));
        }
    }
    out
}

pub fn run(inputs: RunInputs) -> Result<RunResult, ImportError> {
    let _held = inputs.lock;
    let old_sync = sync_of(inputs.old, "old")?;
    let new_sync = sync_of(inputs.new, "new")?;
    let state = bind_vdir_state(&inputs.new.state_dir(), &inputs.new.vdir)?;
    let dir = record::dir_of(&state);
    let (snap, hash) = SourceSnapshot::load(inputs.snapshot)?;

    if let Some(rec) = record::load(&dir)? {
        if inputs.dry_run {
            return Err(refused(if rec.done {
                "the import into the new vdir is done; there is nothing to preview"
            } else {
                "an import record exists for the new vdir; rerun tdo import without --dry-run"
            }));
        }
        let changed = || refused("the import inputs changed");
        if rec.snapshot_hash != hash
            || rec.inputs_digest != inputs_digest(inputs.old, inputs.new)
            || bind(old_sync)? != rec.old
            || bind(new_sync)? != rec.new
        {
            return Err(changed());
        }
        if rec.accept != inputs.accept {
            return Err(refused(format!(
                "the import was planned with different --accept-quarantine keys: {}",
                rec.accept.iter().cloned().collect::<Vec<_>>().join(", ")
            )));
        }
        if rec.done {
            return Ok(RunResult::Done {
                report: rec.report,
                config: rec.config,
            });
        }
        return apply(&rec, &dir, new_sync);
    }

    check_formats(inputs.old, inputs.new)?;
    check_unused(inputs.new, &state)?;
    if snap.binding.url != old_sync.url || snap.binding.username != old_sync.username {
        return Err(refused("the snapshot is not of the old account"));
    }
    let dest: Destination = inspect(new_sync)?;
    different(&snap.binding, &dest.binding)?;

    let opts = Options {
        accept: inputs.accept.clone(),
        now: Utc::now(),
    };
    // No record: whatever `import/` holds is the leftover of a run that stopped before saving.
    match fs::remove_dir_all(&dir) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e.into()),
    }
    let scratch = dir.join("scratch");
    let planned = plan_import(
        &snap,
        inputs.snapshot,
        inputs.old,
        inputs.new,
        &scratch,
        &opts,
    );
    let _ = fs::remove_dir_all(&scratch);
    let outcome = planned?;
    let mut report = outcome.report.to_string();
    let reasons = outcome.blocking(&opts);
    if !reasons.is_empty() {
        return Ok(RunResult::Blocked { report, reasons });
    }

    let mut lists = Vec::new();
    let mut ids = BTreeMap::new();
    for col in &snap.collections {
        let new_id = new_uid();
        let (color, alpha_dropped, color_defaulted) = colour(col.color.as_deref());
        lists.push(PlannedList {
            old_id: col.id.clone(),
            href: create_target(&dest.binding.home, &new_id),
            name: col.name.clone().unwrap_or_else(|| col.id.clone()),
            new_id: new_id.clone(),
            color,
            alpha_dropped,
            color_defaulted,
        });
        ids.insert(col.id.clone(), new_id);
    }
    if inputs.dry_run {
        report.push_str(&extras(&lists, &dest.existing, false));
        return Ok(RunResult::DryRun {
            report,
            config: outcome.config.render(&BTreeMap::new(), true)?,
        });
    }
    let config = outcome.config.render(&ids, false)?;
    report.push_str(&extras(&lists, &dest.existing, true));

    let mut resources = Vec::new();
    let mut payloads = BTreeMap::new();
    for (key, bytes) in &outcome.payloads {
        let body = String::from_utf8(bytes.clone())
            .map_err(|_| refused(format!("{key}: the payload is not UTF-8")))?;
        let col = snap
            .collections
            .iter()
            .find(|c| c.id == key.collection)
            .ok_or_else(|| refused(format!("{key}: no such collection")))?;
        let res = col
            .resources
            .iter()
            .find(|r| r.href == key.href)
            .ok_or_else(|| refused(format!("{key}: no such resource")))?;
        let sha = sha256_hex(body.as_bytes());
        resources.push(PlannedResource {
            collection: key.collection.clone(),
            source_href: key.href.clone(),
            list: ids[&key.collection].clone(),
            file: res.file.clone(),
            sha256: sha.clone(),
        });
        payloads.insert(sha, body);
    }
    for q in &outcome.quarantined {
        let col = snap.collections.iter().find(|c| c.id == q.key.collection);
        let res = col.and_then(|c| c.resources.iter().find(|r| r.href == q.key.href));
        let (Some(col), Some(res)) = (col, res) else {
            return Err(refused(format!("{}: no such resource", q.key)));
        };
        record::save_quarantined(
            &dir,
            &col.id,
            &res.file,
            &snap.body(inputs.snapshot, &q.key)?,
        )?;
    }
    let rec = ImportRecord {
        format: record::FORMAT,
        snapshot_dir: absolute(inputs.snapshot),
        snapshot_hash: hash,
        old: snap.binding.clone(),
        new: dest.binding.clone(),
        existing: dest.existing.clone(),
        now: opts.now,
        accept: inputs.accept,
        inputs_digest: inputs_digest(inputs.old, inputs.new),
        lists,
        resources,
        report,
        config,
        done: false,
    };
    let payloads: Vec<(String, String)> = payloads.into_iter().collect();
    record::save(&dir, &rec, &payloads)?;
    apply(&rec, &dir, new_sync)
}

fn absolute(p: &Path) -> PathBuf {
    fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf())
}

fn same(a: &str, b: &str) -> bool {
    a.trim_end_matches('/') == b.trim_end_matches('/')
}

/// Creates the lists, uploads the resources and checks the account against the record.
fn apply(rec: &ImportRecord, dir: &Path, new: &SyncConfig) -> Result<RunResult, ImportError> {
    let what = "cannot write to the new account";
    let dav = client(new, what)?;
    // The client that writes is the one that is checked: the same principal and home.
    let (bound, _) = binding_of(&dav, new, what)?;
    if bound != rec.new {
        return Err(refused(
            "the new account's principal or calendar home changed",
        ));
    }
    let home = bound.home;
    for l in &rec.lists {
        if l.href != create_target(&home, &l.new_id) {
            return Err(refused(format!(
                "the recorded href {} is not the one for list {}",
                l.href, l.new_id
            )));
        }
        let list = dav
            .collection(&l.href, &l.new_id)
            .map_err(|e| refusal(what, e))?;
        if list.absent().map_err(|e| refusal(what, e))? {
            list.create(&l.name, &l.color)
                .map_err(|e| refusal(what, e))?;
            wrote();
        } else {
            let props = list.properties_any().map_err(|e| refusal(what, e))?;
            if props.name.as_deref() != Some(l.name.as_str()) {
                return Err(refused(format!(
                    "collection {} exists and is not the one this import created",
                    l.href
                )));
            }
        }
    }
    for r in &rec.resources {
        let l = rec
            .lists
            .iter()
            .find(|l| l.new_id == r.list)
            .ok_or_else(|| refused("the import record names an unknown list"))?;
        let list = dav
            .collection(&l.href, &l.new_id)
            .map_err(|e| refusal(what, e))?;
        let body = record::payload(dir, &r.sha256)?;
        match list.put_new(&r.file, &body).map_err(|e| refusal(what, e))? {
            PutOutcome::Created => wrote(),
            PutOutcome::Exists => {
                let found = list.get(&r.file).map_err(|e| refusal(what, e))?;
                if found.as_deref() != Some(body.as_str()) {
                    return Err(refused(format!(
                        "{}{} on the server differs from the import's",
                        l.href, r.file
                    )));
                }
            }
        }
    }
    let reasons = reconcile(rec, dir, &dav)?;
    if !reasons.is_empty() {
        return Ok(RunResult::Blocked {
            report: rec.report.clone(),
            reasons,
        });
    }
    record::mark_done(dir)?;
    Ok(RunResult::Done {
        report: rec.report.clone(),
        config: rec.config.clone(),
    })
}

fn clip(line: &str) -> String {
    line.chars().take(120).collect()
}

/// The first line where `found` differs from `expected`.
fn first_difference(expected: &str, found: &str) -> String {
    let (a, b): (Vec<&str>, Vec<&str>) = (expected.lines().collect(), found.lines().collect());
    for n in 0..a.len().max(b.len()) {
        let (x, y) = (a.get(n), b.get(n));
        if x != y {
            return format!(
                "first differing line {}: expected {:?}, found {:?}",
                n + 1,
                x.map_or(String::new(), |l| clip(l)),
                y.map_or(String::new(), |l| clip(l))
            );
        }
    }
    "the bytes differ in their line endings or their length".to_string()
}

fn reconcile(
    rec: &ImportRecord,
    dir: &Path,
    dav: &crate::lists::dav::Dav,
) -> Result<Vec<String>, ImportError> {
    let what = "cannot check the new account";
    let mut reasons = Vec::new();
    let (home, listed) = dav.list_home_exact().map_err(|e| refusal(what, e))?;
    if !same(&home, &rec.new.home) {
        reasons.push("the new account's calendar home changed".to_string());
        return Ok(reasons);
    }
    let trimmed = |id: &str, url: &str| (id.to_string(), url.trim_end_matches('/').to_string());
    let mut want: Vec<(String, String)> = rec
        .lists
        .iter()
        .map(|l| trimmed(&l.new_id, &l.href))
        .chain(rec.existing.iter().map(|(i, u)| trimmed(i, u)))
        .collect();
    let mut got: Vec<(String, String)> = listed.iter().map(|l| trimmed(&l.id, &l.url)).collect();
    want.sort();
    got.sort();
    if want != got {
        reasons.push(format!(
            "the new account's calendars are not the planned ones: expected {:?}, found {:?}",
            want.iter().map(|w| &w.0).collect::<Vec<_>>(),
            got.iter().map(|g| &g.0).collect::<Vec<_>>()
        ));
        return Ok(reasons);
    }
    for l in &rec.lists {
        let list = dav
            .collection(&l.href, &l.new_id)
            .map_err(|e| refusal(what, e))?;
        let props = list.properties_any().map_err(|e| refusal(what, e))?;
        if props.name.as_deref() != Some(l.name.as_str()) {
            reasons.push(format!("{}: the list's name differs from the plan", l.href));
        }
        let captured = list.capture().map_err(|e| refusal(what, e))?;
        let mut expected = BTreeSet::new();
        for r in rec.resources.iter().filter(|r| r.list == l.new_id) {
            let href = format!("{}{}", l.href, r.file);
            expected.insert(href.clone());
            let body = record::payload(dir, &r.sha256)?;
            let found: Vec<_> = captured
                .resources
                .iter()
                .filter(|c| c.href == href)
                .collect();
            match found.as_slice() {
                [] => reasons.push(format!("{href}: missing from the new account")),
                [one] => {
                    let bytes = STANDARD
                        .decode(&one.bytes)
                        .map_err(|_| refused("a resource body is not valid"))?;
                    if bytes != body.as_bytes() {
                        reasons.push(format!(
                            "{href}: {}",
                            first_difference(&body, &String::from_utf8_lossy(&bytes))
                        ));
                    }
                }
                _ => reasons.push(format!("{href}: listed more than once")),
            }
        }
        for c in &captured.resources {
            if !expected.contains(&c.href) {
                reasons.push(format!("{}: not part of the import", c.href));
            }
        }
    }
    for (id, url) in &rec.existing {
        let list = dav.collection(url, id).map_err(|e| refusal(what, e))?;
        if blocks_import(&list, what)? {
            reasons.push(format!("{url}: an existing calendar now holds resources"));
        }
    }
    Ok(reasons)
}
