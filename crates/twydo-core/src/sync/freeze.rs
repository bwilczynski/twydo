//! Offline freeze check shared by `tdo import` and `tdo status --freeze-check`.
//!
//! Everything here reads only: no directory, lock file or status file is created.

use std::io;
use std::path::Path;

use chrono::{DateTime, Utc};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::lock::LockFile;
use super::status::{CollState, SyncStatus};
use super::vdirsyncer;
use crate::config::Config;
use crate::conflicts::ConflictStore;
use crate::lists::operation::pending_tag;
use crate::store::journal::{Journal, Stage};
use crate::store::queue::Queue;
use crate::store::{DAEMON_LOCK_FILE, existing_vdir_state};

/// What the state says about whether the last sync covers every write.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct FreezeFacts {
    /// Queued edits not yet written to the vdir.
    pub queued: usize,
    /// Journal entries that are Prepared, or Applied and not synced.
    pub unfinished: usize,
    pub conflicts: usize,
    /// A collection operation (create, rename, delete) is unfinished.
    pub list_operation: bool,
    /// Local collections whose sync state is missing or not `Ok`, each with what it is.
    pub collections_not_ok: Vec<String>,
    /// The newest journal entry's creation time.
    pub last_write: Option<DateTime<Utc>>,
    pub last_success: Option<DateTime<Utc>>,
    /// The last sync attempt did not succeed.
    pub last_attempt_failed: bool,
    /// Discovery or metadata sync errors.
    pub sync_errors: Vec<String>,
    /// A recorded vdirsyncer runner or child is still alive.
    pub sync_running: bool,
    /// Queue item files that do not parse. (Refused items, `queue/refused/`, are not counted:
    /// they are shown as refusals and reach neither the vdir nor the server.)
    pub unreadable: Vec<String>,
    /// Missing, ambiguous or changed generated CalDAV pairing.
    #[serde(default)]
    pub other_account: bool,
}

impl FreezeFacts {
    /// One line per reason the state is not frozen; empty means frozen.
    pub fn problems(&self) -> Vec<String> {
        let mut out = Vec::new();
        if self.queued > 0 {
            out.push(format!(
                "{} queued edit(s) are not written yet",
                self.queued
            ));
        }
        for p in &self.unreadable {
            out.push(format!("unreadable queue item {p}"));
        }
        if self.unfinished > 0 {
            out.push(format!(
                "{} journal entr(ies) are not confirmed by a sync",
                self.unfinished
            ));
        }
        if self.conflicts > 0 {
            out.push(format!("{} unresolved conflict(s)", self.conflicts));
        }
        if self.list_operation {
            out.push("a list operation is unfinished".to_string());
        }
        for c in &self.collections_not_ok {
            out.push(format!("list {c} is not synced"));
        }
        for e in &self.sync_errors {
            out.push(format!("sync error: {e}"));
        }
        if self.sync_running {
            out.push("a sync is running".to_string());
        }
        if self.other_account {
            out.push(
                "cannot confirm the last sync used this account; \
                 run a clean sync with 0.7.x on the intended account and stop its daemon again"
                    .to_string(),
            );
        }
        match (self.last_success, self.last_write) {
            (None, _) => out.push("no successful sync yet".to_string()),
            (Some(s), Some(w)) if s < w => {
                out.push("the last successful sync is older than the newest write".to_string())
            }
            _ => {}
        }
        if self.last_attempt_failed {
            out.push("the last sync attempt failed".to_string());
        }
        out
    }
}

/// Reads the freeze facts of the per-vdir `state`. Creates nothing.
pub fn facts(cfg: &Config, state: &Path) -> io::Result<FreezeFacts> {
    let mut f = FreezeFacts::default();
    if let Some(q) = Queue::existing(state) {
        f.queued = q.len()?;
        f.unreadable = q
            .unreadable()?
            .into_iter()
            .map(|p| p.display().to_string())
            .collect();
    }
    if let Some(j) = Journal::existing(state) {
        for e in j.list()? {
            if e.stage == Stage::Prepared || (e.stage == Stage::Applied && e.synced.is_none()) {
                f.unfinished += 1;
            }
            f.last_write = f.last_write.max(Some(e.created));
        }
    }
    if let Some(store) = ConflictStore::existing(state)? {
        f.conflicts = store.unresolved()?.len();
    }
    f.list_operation = pending_tag(state)?.is_some();
    let status = SyncStatus::load(state)?;
    for coll in local_collections(&cfg.vdir)? {
        match status.collections.get(&coll) {
            Some(CollState::Ok) => {}
            Some(other) => f.collections_not_ok.push(format!("{coll} ({other:?})")),
            None => f.collections_not_ok.push(format!("{coll} (no sync state)")),
        }
    }
    f.sync_errors = status
        .discovery_error
        .iter()
        .chain(status.metasync_error.iter())
        .cloned()
        .collect();
    f.last_success = status.last_success;
    f.other_account = match &cfg.sync {
        Some(sync) => {
            state.join("sync/rediscover").try_exists()?
                || !vdirsyncer::matches_account(state, sync)?
                // A killed run may have replaced the pairing without saving its status.
                || (status.last_success.is_some()
                    && std::fs::metadata(vdirsyncer::config_path(state))?.modified()?
                        > std::fs::metadata(super::status::status_path(state))?.modified()?)
        }
        None => true,
    };
    f.last_attempt_failed = status.failures > 0
        || matches!((status.last_attempt, status.last_success), (Some(a), Some(s)) if a > s)
        || (status.last_attempt.is_some() && status.last_success.is_none());
    f.sync_running = super::running::alive(state)?;
    Ok(f)
}

/// The top-level folders of the vdir that name lists (not hidden).
fn local_collections(vdir: &Path) -> io::Result<Vec<String>> {
    let mut out = Vec::new();
    for e in std::fs::read_dir(vdir)? {
        let e = e?;
        if !e.file_type()?.is_dir() {
            continue;
        }
        if let Ok(n) = e.file_name().into_string()
            && !n.starts_with('.')
        {
            out.push(n);
        }
    }
    out.sort();
    Ok(out)
}

/// The facts of a stopped daemon's state. Opens the existing `daemon.lock` (creating nothing)
/// and takes it without waiting; the guard is returned held, so the caller keeps every daemon
/// out until it drops it.
pub fn offline(cfg: &Config) -> io::Result<(FreezeFacts, LockFile)> {
    let vdir = cfg.vdir.display();
    let Some(state) = existing_vdir_state(&cfg.state_dir(), &cfg.vdir)? else {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("no state for {vdir}; was a daemon ever run?"),
        ));
    };
    let path = state.join(DAEMON_LOCK_FILE);
    let lock = match LockFile::take_existing(&path) {
        Ok(Some(l)) => l,
        Ok(None) => {
            return Err(io::Error::new(
                io::ErrorKind::WouldBlock,
                format!("the daemon for {vdir} is still running; stop it first"),
            ));
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                format!(
                    "no daemon lock at {}; run a clean sync with 0.7.x and stop its daemon again",
                    path.display()
                ),
            ));
        }
        Err(e) => return Err(e),
    };
    Ok((facts(cfg, &state)?, lock))
}
