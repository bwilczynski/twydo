//! A settled read: the tasks as every confirmed edit left them, read from disk (search design
//! §6 and §7).
//!
//! A confirmed edit is on disk, in its task file or in the queue, before it is confirmed; the
//! published snapshot follows later. Task files change only under the exclusive vdir lock,
//! except by vdirsyncer, which holds the shared one. So a read under the exclusive lock sees
//! every confirmed edit and no half-finished transfer. Where that cannot be had, or anything
//! is in doubt, the answer names a problem: an answer without one is complete.

use std::collections::HashSet;
use std::fs;
use std::io;
use std::path::Path;
use std::sync::TryLockError;
use std::time::{Duration, Instant};

use twydo_core::config::Config;
use twydo_core::conflicts::{Conflict, ConflictStore};
use twydo_core::lists::operation;
use twydo_core::model::Task;
use twydo_core::retired;
use twydo_core::store::journal::{Entry, Journal, Stage};
use twydo_core::store::queue::{Item, Laid, Queue, lay_over};
use twydo_core::sync::manifest::Manifest;
use twydo_core::sync::status::{self, CollState, SyncStatus};
use twydo_core::vdir::{self, LoadReport};
use twydo_core::views::Snapshot;

use super::Shared;
use crate::protocol::methods::ConfigStatus;

/// Every reason an answer is not healthy, as the user reads it. None names a task, a list, a
/// path, an address or an error: `tdo status` has the detail.
pub mod problem {
    pub const SYNC_FAILED: &str = "The last sync failed.";
    pub const DISCOVERY_FAILED: &str = "The last list discovery failed.";
    pub const EMPTIED_HELD: &str = "An emptied list is held back.";
    pub const CONFLICT_UNMATCHED: &str = "A conflict cannot be matched to a task.";
    pub const EDIT_UNPLACED: &str = "A queued edit no longer fits its task.";
    pub const BUSY: &str = "A sync or a list change is running.";
    pub const LOCKED: &str = "The task folder stayed locked.";
    pub const LOCK_FAILED: &str = "The task folder cannot be locked.";
    pub const WRITE_UNFINISHED: &str = "A write is unfinished.";
    pub const LIST_UNFINISHED: &str = "A list change is unfinished.";
    pub const QUEUE_UNREADABLE: &str = "A queued edit cannot be read.";
    pub const JOURNAL_UNREADABLE: &str = "The record of writes cannot be read.";
    pub const CONFLICTS_UNREADABLE: &str = "The conflict records cannot be read.";
    pub const LISTS_UNREADABLE: &str = "The record of list changes cannot be read.";
    pub const SYNC_UNREADABLE: &str = "The sync status cannot be read.";
    pub const TASK_UNREADABLE: &str = "A task file cannot be read.";
    pub const DUPLICATE_ID: &str = "Two task files have the same task id.";
    pub const MISSING_ID: &str = "A task file has no task id.";
    pub const CONFIG_ERROR: &str = "The configuration has an error.";
    pub const CONFIG_RESTART: &str = "The configuration waits for a restart of the daemon.";
    pub const CONFIG_BUSY: &str = "The configuration is still being applied.";
}

/// The limit on waiting for the configuration and the vdir lock, together. Reading the files
/// is not limited.
const WAIT: Duration = Duration::from_secs(2);
const RETRY: Duration = Duration::from_millis(25);

/// What a settled read found. It is healthy, and then complete, only without `problems`.
#[derive(Debug)]
pub struct Settled {
    /// The files with the queued edits laid over them; with a problem that kept them from
    /// being read, the published snapshot.
    pub snap: Snapshot,
    /// Every task with a queued edit, deleted ones too.
    pub pending: HashSet<String>,
    /// Every task with an unresolved conflict.
    pub conflicts: HashSet<String>,
    /// Sentences of [`problem`], each once.
    pub problems: Vec<String>,
}

#[derive(Default)]
struct Problems(Vec<String>);

impl Problems {
    fn add(&mut self, problem: &str) {
        if !self.0.iter().any(|p| p == problem) {
            self.0.push(problem.to_string());
        }
    }

    /// `read`, or `None` with `problem` added.
    fn check<T, E>(&mut self, problem: &str, read: Result<T, E>) -> Option<T> {
        read.map_err(|_| self.add(problem)).ok()
    }
}

/// Reads the settled state. Takes the vdir lock alone: never the lane, `reload_lock` or a
/// session (see the lock order in `writes.rs`).
pub fn read(shared: &Shared) -> Settled {
    let deadline = Instant::now() + WAIT;
    let mut problems = Problems::default();
    let Some((cfg, config)) = configuration(shared, deadline) else {
        problems.add(problem::CONFIG_BUSY);
        return published(shared, problems);
    };
    if config.error.is_some() {
        problems.add(problem::CONFIG_ERROR);
    }
    if !config.restart_needed.is_empty() {
        problems.add(problem::CONFIG_RESTART);
    }

    if shared.lane.current_long().is_some() {
        problems.add(problem::BUSY);
        return published(shared, problems);
    }
    let locked = shared
        .writer
        .lock(deadline.saturating_duration_since(Instant::now()));
    // A job that took the lane while this waited is why it failed, or is about to write.
    if shared.lane.current_long().is_some() {
        drop(locked);
        problems.add(problem::BUSY);
        return published(shared, problems);
    }
    let locked = match locked {
        Ok(Some(locked)) => locked,
        other => {
            problems.add(match other {
                Ok(_) => problem::LOCKED,
                Err(_) => problem::LOCK_FAILED,
            });
            return published(shared, problems);
        }
    };
    let disk = Disk::read(shared, &cfg, &mut problems);
    drop(locked);
    match disk {
        Some(disk) => disk.settle(cfg, problems),
        None => published(shared, problems),
    }
}

/// The live configuration and what the daemon says about its file, taken together. Never
/// blocks: a reload holds `config_seen` while it waits for the vdir.
fn configuration(shared: &Shared, deadline: Instant) -> Option<(Config, ConfigStatus)> {
    loop {
        let seen = match shared.config_seen.try_lock() {
            Ok(seen) => Some(seen),
            Err(TryLockError::Poisoned(e)) => Some(e.into_inner()),
            Err(TryLockError::WouldBlock) => None,
        };
        if let Some(_seen) = seen {
            return Some((shared.publisher.config(), shared.publisher.config_status()));
        }
        if Instant::now() >= deadline {
            return None;
        }
        std::thread::sleep(RETRY);
    }
}

/// The answer without the vdir: the published snapshot with its own marks, and the conflicts
/// as their records say now.
fn published(shared: &Shared, mut problems: Problems) -> Settled {
    let (_, published) = shared.publisher.current();
    let snap = published.snap.clone();
    let archived = archived(&shared.state_dir, &mut problems);
    let conflicts = conflicts(&shared.state_dir, &archived, &mut problems)
        .into_iter()
        .map(|c| c.uid)
        .collect();
    Settled {
        pending: snap.pending_uids().clone(),
        snap,
        conflicts,
        problems: problems.0,
    }
}

/// What was read under the lock, each thing once.
struct Disk {
    report: LoadReport,
    /// The queued items no drain has refused. An undo removes one without the vdir lock, so
    /// the rows, the pending tasks and the problems all come from this one read.
    items: Vec<Item>,
    entries: Vec<Entry>,
    conflicts: Vec<Conflict>,
    /// What the last sync left in conflict.
    in_conflict: InConflict,
}

impl Disk {
    /// `None` when the task files cannot be read at all.
    fn read(shared: &Shared, cfg: &Config, problems: &mut Problems) -> Option<Disk> {
        let state = shared.state_dir.as_path();
        let report = problems.check(
            problem::TASK_UNREADABLE,
            vdir::load_as(&cfg.vdir, cfg.storage.format, cfg.tz()),
        )?;
        let items = problems
            .check(problem::QUEUE_UNREADABLE, queued(state))
            .unwrap_or_default();
        shared.test_point("settled: queue read");
        let journal = Journal::existing(state).and_then(|j| j.list().ok());
        if journal.is_none() {
            problems.add(problem::JOURNAL_UNREADABLE);
        }
        let entries = journal.unwrap_or_default();
        if entries.iter().any(|e| e.stage == Stage::Prepared) {
            problems.add(problem::WRITE_UNFINISHED);
        }
        let archived = archived(state, problems);
        let conflicts = conflicts(state, &archived, problems);
        if archived.iter().any(|b| !b.retired)
            || problems
                .check(problem::LISTS_UNREADABLE, operation::pending_tag(state))
                .flatten()
                .is_some()
        {
            problems.add(problem::LIST_UNFINISHED);
        }
        let in_conflict = match cfg.sync {
            Some(_) => last_sync(state, cfg, &archived, problems),
            None => InConflict::default(),
        };
        Some(Disk {
            report,
            items,
            entries,
            conflicts,
            in_conflict,
        })
    }

    /// Matches what was read, the lock let go.
    fn settle(self, cfg: Config, mut problems: Problems) -> Settled {
        let Disk {
            report,
            items,
            entries,
            conflicts,
            in_conflict,
        } = self;
        // Before the queue is laid over: that would hide a broken file it writes.
        if !report.errors.is_empty() {
            problems.add(problem::TASK_UNREADABLE);
        }
        identities(&report.tasks, !report.duplicates.is_empty(), &mut problems);
        let tasks: HashSet<&str> = report.tasks.iter().map(|t| t.uid.as_str()).collect();
        if conflicts.iter().any(|c| !tasks.contains(c.uid.as_str()))
            || in_conflict
                .lists
                .iter()
                .any(|list| !conflicts.iter().any(|c| c.collection == *list))
            || in_conflict.items.iter().any(|(list, uid)| {
                !conflicts
                    .iter()
                    .any(|c| c.collection == *list && c.uid == *uid)
            })
        {
            problems.add(problem::CONFLICT_UNMATCHED);
        }
        let Laid {
            snap,
            pending,
            unplaced,
            duplicates,
        } = lay_over(report, cfg, items, &entries);
        if unplaced > 0 {
            problems.add(problem::EDIT_UNPLACED);
        }
        identities(&snap.tasks, duplicates, &mut problems);
        Settled {
            snap,
            pending,
            conflicts: conflicts.into_iter().map(|c| c.uid).collect(),
            problems: problems.0,
        }
    }
}

/// Every task needs an id that no other file has; `duplicates` is what the classifier found.
fn identities(tasks: &[Task], duplicates: bool, problems: &mut Problems) {
    if tasks.iter().any(|t| t.uid.is_empty()) {
        problems.add(problem::MISSING_ID);
    }
    if duplicates {
        problems.add(problem::DUPLICATE_ID);
    }
}

/// Whether the directory `path` is there; an error if that cannot be told.
fn is_present(path: &Path) -> io::Result<bool> {
    match fs::metadata(path) {
        Ok(m) if m.is_dir() => Ok(true),
        Ok(_) => Err(io::ErrorKind::NotADirectory.into()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

/// The queued items no drain has refused; none without a queue directory.
fn queued(state: &Path) -> io::Result<Vec<Item>> {
    if !is_present(&state.join("queue"))? {
        return Ok(Vec::new());
    }
    let Some(queue) = Queue::existing(state) else {
        return Ok(Vec::new());
    };
    let mut items = Vec::new();
    for item in queue.list_strict()? {
        if !queue.is_refused(&item.id)? {
            items.push(item);
        }
    }
    Ok(items)
}

/// The retirements of lists, finished or not.
fn archived(state: &Path, problems: &mut Problems) -> Vec<retired::Backup> {
    problems
        .check(problem::LISTS_UNREADABLE, retired::list_state(state))
        .unwrap_or_default()
}

/// The unresolved conflicts of the lists that are not archived.
fn conflicts(state: &Path, archived: &[retired::Backup], problems: &mut Problems) -> Vec<Conflict> {
    let records = || -> io::Result<Vec<Conflict>> {
        if !is_present(&state.join("conflicts"))? {
            return Ok(Vec::new());
        }
        match ConflictStore::existing(state)? {
            Some(store) => store.unresolved_records(),
            None => Ok(Vec::new()),
        }
    };
    let mut found = problems
        .check(problem::CONFLICTS_UNREADABLE, records())
        .unwrap_or_default();
    found.retain(|c| !archived.iter().any(|b| b.conflicts.contains(&c.id)));
    found
}

/// The lists, and the items by list and id, that the last sync left in conflict.
#[derive(Default)]
struct InConflict {
    lists: Vec<String>,
    items: Vec<(String, String)>,
}

/// What the last sync left behind; returns what it left in conflict. A failed sync of list
/// names or colours is not a problem, nor is what it says of a list that was retired since and
/// is gone.
fn last_sync(
    state: &Path,
    cfg: &Config,
    archived: &[retired::Backup],
    problems: &mut Problems,
) -> InConflict {
    let gone = |list: &str| {
        archived.iter().any(|b| b.retired && b.collection == list)
            && matches!(is_present(&cfg.vdir.join(list)), Ok(false))
    };
    if problems.check(problem::SYNC_UNREADABLE, status::unfinished(state)) == Some(true) {
        problems.add(problem::SYNC_FAILED);
    }
    if let Some(manifest) = problems.check(problem::SYNC_UNREADABLE, Manifest::load(state))
        && manifest.storage == cfg.storage.format
        && manifest.held.iter().any(|list| !gone(list))
    {
        problems.add(problem::EMPTIED_HELD);
    }
    let mut in_conflict = InConflict::default();
    let Some(status) = problems.check(problem::SYNC_UNREADABLE, SyncStatus::load(state)) else {
        return in_conflict;
    };
    if status.last_error.is_some() {
        problems.add(problem::SYNC_FAILED);
    }
    if status.discovery_error.is_some() {
        problems.add(problem::DISCOVERY_FAILED);
    }
    for (list, state) in status.collections {
        if gone(&list) {
            continue;
        }
        match state {
            CollState::Ok => {}
            CollState::Conflict => in_conflict.lists.push(list),
            CollState::EmptiedLocal | CollState::EmptiedRemote => {
                problems.add(problem::EMPTIED_HELD);
            }
            CollState::Error { .. } => problems.add(problem::SYNC_FAILED),
        }
    }
    for (list, uids) in status.unhooked {
        if !gone(&list) {
            let items = uids.into_iter().map(|uid| (list.clone(), uid));
            in_conflict.items.extend(items);
        }
    }
    in_conflict
}
