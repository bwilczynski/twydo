//! Backups in the daemon (task backups design, sections 4 and 5). One thread writes them; it
//! alone touches the backup folder, except for the methods that only read it, so a disk that
//! hangs holds up nothing else. The files are read into memory under the lane and the vdir
//! lock, and both are let go before anything is written to the backup folder.
//!
//! A sync waits in [`before_sync`] for a check that is due, on the runner thread and before it
//! takes the lane, for at most [`DaemonOptions::backup_wait`](super::DaemonOptions).

use std::collections::VecDeque;
use std::io;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use serde_json::{Value, json};
use twydo_core::backup::capture::{self, capture, read_vdir};
use twydo_core::backup::compare::{Filter, Side, diff};
use twydo_core::backup::find::{FindResult, find};
use twydo_core::backup::keeper::{Keeper, Outcome, is_unusable};
use twydo_core::backup::overview::{self, Entry};
use twydo_core::backup::restore::{self, Asked, Folder, Now, Plan, Source};
use twydo_core::backup::store::{Draft, Manifest, Reason, Store, same_folder};
use twydo_core::store::journal::RequestRef;
use twydo_core::store::journal::{Journal, RecoveryReport, Stage};
use twydo_core::store::{Ctx, Locked, Submitted, WriteError, Writer};

use super::jobs::NotStarted;
use super::lane::LongKind;
use super::writes;
use super::{ConnState, Shared};
use crate::protocol::backup::{
    BackupBrief, BackupDiffParams, BackupDismissParams, BackupFindParams, BackupInitResult,
    BackupListsParams, BackupMade, BackupSettleParams, BackupStatus, BackupVerifyParams,
    RestoreParams, RestorePreviewParams,
};
use crate::protocol::events::Cause;
use crate::protocol::jobs::{JobKind, JobResult, JobState};
use crate::protocol::rpc::{ErrorKind, RpcError};

/// How often the thread looks at the clock.
const TICK: Duration = Duration::from_secs(30);
/// How long startup waits for the `upgrade` backup to be written before it goes on.
const STARTUP_WAIT: Duration = Duration::from_secs(5);
/// How long a backup waits for another program that holds the vdir.
const VDIR_WAIT: Duration = Duration::from_secs(30);
/// After how many times the wait of a sync a backup in hand counts as stuck: 10 minutes.
const STUCK: u32 = 20;
const TRY_LOCK: Duration = Duration::from_millis(250);
/// How long teardown waits for a backup being written.
const STOP_WAIT: Duration = Duration::from_secs(5);

enum Ask {
    /// Whatever is due.
    Check,
    /// What startup has just read, however lately another backup failed.
    Held,
    Now(Sender<Result<Manifest, String>>),
    /// What a restore has read before it changes anything, and the folder it restores from when
    /// that is not Twydo's own: nothing may be written there.
    Save(
        Box<Draft>,
        Option<PathBuf>,
        Sender<Result<Manifest, String>>,
    ),
    Init(Sender<Result<PathBuf, String>>),
}

#[derive(Default)]
struct Inner {
    asks: VecDeque<Ask>,
    /// Since when the thread has been at work.
    busy: Option<(Instant, DateTime<Utc>)>,
    /// A sync has waited in vain for the work in hand: the next ones do not wait.
    given_up: bool,
    /// Read before this version changed anything, and not written yet.
    held: Option<Draft>,
    stopped: bool,
    handle: Option<JoinHandle<()>>,
    watch: Option<JoinHandle<()>>,
}

pub struct Backups {
    /// Or why the record of earlier backups cannot be read.
    keeper: Result<Keeper, String>,
    inner: Mutex<Inner>,
    cv: Condvar,
    /// Whether this daemon makes backups by itself; tests switch it off with the scheduler.
    auto: bool,
    wait: Duration,
}

impl Backups {
    pub(super) fn new(keeper: io::Result<Keeper>, auto: bool, wait: Duration) -> Backups {
        Backups {
            keeper: keeper.map_err(|e| e.to_string()),
            inner: Mutex::new(Inner::default()),
            cv: Condvar::new(),
            auto,
            wait,
        }
    }

    fn ask(&self, a: Ask) {
        let mut g = self.inner.lock().unwrap();
        // Dropped once stopped: nobody would answer.
        if !g.stopped {
            g.asks.push_back(a);
        }
        self.cv.notify_all();
    }

    /// Wakes the thread to look at the clock.
    pub(super) fn poke(&self) {
        let mut g = self.inner.lock().unwrap();
        if g.asks.is_empty() {
            g.asks.push_back(Ask::Check);
        }
        self.cv.notify_all();
    }

    /// Waits until the thread has nothing to do; false after `limit` or once `stop` says so.
    fn wait_idle(&self, limit: Duration, stop: impl Fn() -> bool) -> bool {
        let end = Instant::now() + limit;
        let mut g = self.inner.lock().unwrap();
        while g.busy.is_some() || !g.asks.is_empty() {
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() || stop() {
                return false;
            }
            let step = left.min(Duration::from_millis(100));
            g = self.cv.wait_timeout(g, step).unwrap().0;
        }
        true
    }
}

impl Backups {
    /// Since when the work in hand has been stuck, once it counts as that.
    fn stuck(&self) -> Option<DateTime<Utc>> {
        let g = self.inner.lock().unwrap();
        let (begun, at) = g.busy?;
        (g.given_up || begun.elapsed() >= self.wait * STUCK).then_some(at)
    }
}

fn keeper(shared: &Shared) -> Result<&Keeper, String> {
    shared.backups.keeper.as_ref().map_err(Clone::clone)
}

/// The configured folder, from the live configuration.
fn folder(shared: &Shared) -> Option<PathBuf> {
    shared.publisher.config().backup.dir
}

fn automatic(shared: &Shared) -> bool {
    shared.backups.auto && shared.publisher.config().backup.enabled
}

/// Starts the thread.
pub(super) fn start(shared: &Arc<Shared>) {
    let mut g = shared.backups.inner.lock().unwrap();
    if g.handle.is_some() || g.stopped {
        return;
    }
    let (one, two) = (Arc::clone(shared), Arc::clone(shared));
    g.handle = Some(std::thread::spawn(move || work(&one)));
    g.watch = Some(std::thread::spawn(move || watch(&two)));
}

/// Reports a backup that hangs: its own thread cannot, and without `[sync]` nothing else waits
/// for it.
fn watch(shared: &Arc<Shared>) {
    let b = &shared.backups;
    let step = (b.wait * STUCK / 4).clamp(Duration::from_millis(20), TICK);
    let mut told = false;
    loop {
        {
            let g = b.inner.lock().unwrap();
            // Woken by other work as well: then this looks once more, which does no harm.
            if g.stopped || b.cv.wait_timeout(g, step).unwrap().0.stopped {
                return;
            }
        }
        let stuck = b.stuck().is_some();
        if stuck != told {
            told = stuck;
            shared.request_status_refresh();
        }
    }
}

/// Ends the thread. One stuck on its disk is left behind: it may still finish the backup in
/// hand, but no longer writes to the state directory.
pub(super) fn stop(shared: &Shared) {
    let b = &shared.backups;
    let (handle, watch) = {
        let mut g = b.inner.lock().unwrap();
        g.stopped = true;
        g.asks.clear();
        b.cv.notify_all();
        (g.handle.take(), g.watch.take())
    };
    if let Some(w) = watch {
        let _ = w.join();
    }
    // Also for a method still at work: the next daemon owns the state directory.
    let close = || {
        if let Ok(k) = &b.keeper {
            k.close();
        }
    };
    let Some(handle) = handle else { return close() };
    let end = Instant::now() + STOP_WAIT;
    while !handle.is_finished() && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(10));
    }
    if handle.is_finished() {
        let _ = handle.join();
    } else {
        eprintln!("tdo daemon: a backup is still being written; not waiting for it");
    }
    close();
}

fn work(shared: &Arc<Shared>) {
    let b = &shared.backups;
    loop {
        let ask = {
            let mut g = b.inner.lock().unwrap();
            if g.asks.is_empty() && !g.stopped {
                g = b.cv.wait_timeout(g, TICK).unwrap().0;
            }
            if g.stopped {
                return;
            }
            let ask = g.asks.pop_front().unwrap_or(Ask::Check);
            g.busy = Some((Instant::now(), shared.clock.now()));
            ask
        };
        if catch_unwind(AssertUnwindSafe(|| carry_out(shared, ask))).is_err() {
            eprintln!("tdo daemon: a backup failed unexpectedly");
        }
        {
            let mut g = b.inner.lock().unwrap();
            g.busy = None;
            g.given_up = false;
            b.cv.notify_all();
        }
    }
}

fn carry_out(shared: &Arc<Shared>, ask: Ask) {
    match ask {
        Ask::Check => {
            let Ok(k) = keeper(shared) else { return };
            let held = shared.backups.inner.lock().unwrap().held.is_some();
            // Before ready only what startup has read: recovery is not done yet.
            let now = shared.clock.now();
            let due = shared.is_ready() && k.due(folder(shared).as_deref(), now);
            if !automatic(shared) || !(held && k.may_retry(folder(shared).as_deref(), now) || due) {
                return;
            }
            let _ = check(shared, k);
        }
        Ask::Held => {
            if let Ok(k) = keeper(shared) {
                let _ = check(shared, k);
            }
        }
        Ask::Now(reply) => {
            let _ = reply.send(make(shared, None, || read(shared, Reason::Manual)));
        }
        Ask::Save(draft, source, reply) => {
            let _ = reply.send(make(shared, source.as_deref(), || Ok(*draft)));
        }
        Ask::Init(reply) => {
            let done = keeper(shared)
                .and_then(|k| k.init(folder(shared).as_deref()).map_err(|e| e.to_string()));
            let ok = done.is_ok();
            let _ = reply.send(done);
            // What failed until now is tried again at once.
            if ok
                && automatic(shared)
                && let Ok(k) = keeper(shared)
            {
                let _ = check(shared, k);
            }
        }
    }
    shared.request_status_refresh();
}

/// A backup somebody waits for, after the one that is still held. Never one in `source`.
fn make(
    shared: &Arc<Shared>,
    source: Option<&Path>,
    draft: impl FnOnce() -> Result<Draft, String>,
) -> Result<Manifest, String> {
    let k = keeper(shared)?;
    let dir = folder(shared);
    let dir = dir.as_deref();
    // The configuration or a link may have changed since the restore looked.
    if let (Some(source), Some(own)) = (source, k.store_dir(dir))
        && same_folder(source, &own).unwrap_or(false)
    {
        return Err(format!(
            "{} is now the folder of your own backups; look again",
            source.display()
        ));
    }
    write_held(shared, k, dir)?;
    match save(shared, k, dir, draft()?)? {
        Outcome::Made(m) => Ok(*m),
        Outcome::Unchanged => Err("nothing was written".into()),
    }
}

/// The automatic backup; a failure is recorded, and logged when it is news.
fn check(shared: &Arc<Shared>, k: &Keeper) -> Result<(), String> {
    // Read once: the configuration can change meanwhile, and a failure is about one folder.
    let dir = folder(shared);
    let dir = dir.as_deref();
    let done = (|| {
        // What startup read may be old by now, and does not count as today's check.
        let wrote = write_held(shared, k, dir)?;
        let due = k.due(dir, shared.clock.now());
        if !shared.is_ready() || wrote && !due {
            return Ok(());
        }
        let draft = match read(shared, Reason::Auto) {
            // Still due, so the next look makes it; the restore has its own backup.
            Err(e) if e == RESTORING => return Ok(()),
            read => read?,
        };
        save(shared, k, dir, draft).map(|_| ())
    })();
    if let Err(e) = &done
        && !shared.is_stopping()
    {
        let before = k.record().failure;
        if before.is_none_or(|f| f.message != *e) {
            eprintln!("tdo daemon: no backup was made: {e}");
        }
        if let Err(e) = k.failed(dir, e, shared.clock.now()) {
            eprintln!("tdo daemon: cannot record the failed backup: {e}");
        }
    }
    done
}

/// Writes what startup read; true if there was something.
fn write_held(shared: &Arc<Shared>, k: &Keeper, dir: Option<&Path>) -> Result<bool, String> {
    let Some(mut draft) = shared.backups.inner.lock().unwrap().held.take() else {
        return Ok(false);
    };
    match save_held(shared, k, dir, &mut draft) {
        Ok(_) => Ok(true),
        // It will never do; the current tasks may.
        Err(e) if is_unusable(&e) => {
            eprintln!("tdo daemon: what was read at the start is no backup: {e}");
            Ok(false)
        }
        Err(e) => {
            shared.backups.inner.lock().unwrap().held = Some(draft);
            Err(e.to_string())
        }
    }
}

fn save(
    shared: &Shared,
    k: &Keeper,
    dir: Option<&Path>,
    mut draft: Draft,
) -> Result<Outcome, String> {
    save_held(shared, k, dir, &mut draft).map_err(|e| e.to_string())
}

fn save_held(
    shared: &Shared,
    k: &Keeper,
    dir: Option<&Path>,
    draft: &mut Draft,
) -> io::Result<Outcome> {
    let had_failed = k.record().failure.is_some();
    let made = k.save_held(dir, draft, shared.clock.now())?;
    if had_failed {
        eprintln!("tdo daemon: backups work again");
    }
    if let Outcome::Made(m) = &made {
        eprintln!(
            "tdo daemon: backup {} made: {} lists, {} tasks",
            m.id,
            m.lists.len(),
            m.tasks()
        );
    }
    Ok(made)
}

/// Runs `f` under the exclusive vdir lock, or `None` if another program holds that.
fn once_locked<T>(
    w: &Writer,
    f: impl Fn(&Locked<'_>) -> Result<T, String>,
) -> Option<Result<T, String>> {
    match w.lock(TRY_LOCK) {
        Ok(Some(locked)) => Some(f(&locked)),
        Ok(None) | Err(WriteError::Busy) => None,
        Err(e) => Some(Err(e.to_string())),
    }
}

/// A restore waits for the backup thread, so that must not wait for the restore.
const RESTORING: &str = "a restore is running; try again when it is done";
const LOCKED: &str = "the task folder stayed locked by another program";

/// [`under_lock`] for a job that holds the lane.
fn under_lock_in_job<T>(
    shared: &Arc<Shared>,
    f: impl Fn(&Locked<'_>) -> Result<T, String>,
) -> Result<T, String> {
    let end = Instant::now() + VDIR_WAIT;
    loop {
        match writes::with_gate(shared, |w| once_locked(w, &f)).map_err(|e| e.message)? {
            Some(r) => return r,
            None if Instant::now() < end => std::thread::sleep(TRY_LOCK),
            None => return Err(LOCKED.into()),
        }
    }
}

/// Runs `f` under the lane and the exclusive vdir lock. Waits for a running sync or list
/// change (the backup thread, which drains, not for a restore), and for another program for at
/// most [`VDIR_WAIT`], letting the lane go between.
fn under_lock<T>(
    shared: &Arc<Shared>,
    drain: bool,
    f: impl Fn(&Locked<'_>) -> Result<T, String>,
) -> Result<T, String> {
    let end = Instant::now() + VDIR_WAIT;
    loop {
        let lane = shared
            .lane
            .write_waiting_unless(|k| drain && k == LongKind::Restore)
            .map_err(|_| RESTORING.to_string())?;
        let drained = if drain {
            writes::drain_passes(shared)
        } else {
            Vec::new()
        };
        let got = writes::with_vdir(shared, &lane, |w| once_locked(w, &f));
        drop(lane);
        if drain {
            writes::finish_drain(shared, drained);
        }
        match got.map_err(|e| e.message)? {
            Some(r) => return r,
            None if Instant::now() < end => std::thread::sleep(TRY_LOCK),
            None => return Err(LOCKED.into()),
        }
    }
}

/// Reads the tasks as a write would find them: interrupted operations finished, waiting edits
/// applied.
fn read(shared: &Arc<Shared>, reason: Reason) -> Result<Draft, String> {
    let now = shared.clock.now();
    let (mut draft, recovered) = under_lock(shared, true, |locked| {
        // What recovery cannot finish stays in the journal, and is marked in the backup.
        let recovered = locked.recover().ok();
        let draft = capture(locked, reason, now).map_err(|e| e.to_string())?;
        note_unclear(shared, locked);
        Ok((draft, recovered))
    })?;
    if let Some(r) = recovered {
        note_recovery(shared, r);
    }
    draft.version = shared.version.clone();
    Ok(draft)
}

fn note_recovery(shared: &Shared, r: RecoveryReport) {
    if !shared.publisher.recovery_deferred() {
        let stuck = r.stuck.into_iter().map(|(id, _)| id).collect();
        shared.publisher.set_stuck(stuck);
    }
    if !r.resumed.is_empty()
        && let Err(e) = shared.publisher.reload(Cause::Recovery, Vec::new())
    {
        eprintln!("tdo daemon: reload after recovery failed: {e}");
    }
}

fn note_unclear(shared: &Shared, locked: &Locked<'_>) {
    let w = locked.writer();
    if let Ok(k) = keeper(shared)
        && let Ok(ids) = capture::unclear(w.vdir(), w.state_dir())
        && let Err(e) = k.set_unclear(ids)
    {
        eprintln!("tdo daemon: cannot record unclear operations: {e}");
    }
}

/// Startup, before recovery: a version that has made no backup yet reads everything as the
/// version before left it. The daemon goes on once it is written, or after [`STARTUP_WAIT`]:
/// it is in memory then, and still written when the disk answers. Until it is, the user is told
/// that this version runs without one: at its next start the files are no longer as the version
/// before left them, so that chance does not come back.
pub(super) fn at_startup(shared: &Arc<Shared>) {
    let Ok(k) = keeper(shared) else { return };
    if !automatic(shared) || !k.upgrade_wanted(&shared.version) {
        return;
    }
    let read = match shared.writer.lock(STARTUP_WAIT) {
        Ok(Some(locked)) => {
            capture(&locked, Reason::Upgrade, shared.clock.now()).map_err(|e| e.to_string())
        }
        Ok(None) => Err(LOCKED.into()),
        Err(e) => Err(e.to_string()),
    };
    let missed = |why: &str| {
        if let Err(e) = k.missed_upgrade(&shared.version, why, shared.clock.now()) {
            eprintln!("tdo daemon: cannot record the missing backup: {e}");
        }
    };
    match read {
        Ok(mut draft) => {
            draft.version = shared.version.clone();
            shared.backups.inner.lock().unwrap().held = Some(draft);
            shared.backups.ask(Ask::Held);
            shared
                .backups
                .wait_idle(STARTUP_WAIT, || shared.is_stopping());
            if k.upgrade_wanted(&shared.version) {
                let why = k.record().failure.map(|f| f.message);
                missed(
                    why.as_deref()
                        .unwrap_or("the backup folder does not answer"),
                );
            }
        }
        Err(e) => {
            eprintln!("tdo daemon: no backup was made before the start: {e}");
            missed(&e);
            if let Err(e) = k.failed(folder(shared).as_deref(), &e, shared.clock.now()) {
                eprintln!("tdo daemon: cannot record the failed backup: {e}");
            }
        }
    }
}

/// Before a sync: what it brings may be a deletion or damage made elsewhere, so a check that
/// is due comes first. A disk that does not answer holds up one sync, not every one.
pub(super) fn before_sync(shared: &Arc<Shared>) {
    let b = &shared.backups;
    let Ok(k) = keeper(shared) else { return };
    if !automatic(shared) {
        return;
    }
    let due = k.due(folder(shared).as_deref(), shared.clock.now());
    {
        let mut g = b.inner.lock().unwrap();
        let busy = g.busy.is_some() || !g.asks.is_empty();
        if g.stopped || g.given_up || !(busy || due) {
            return;
        }
        // Also behind work in hand: that may be something else.
        if due {
            g.asks.push_back(Ask::Check);
            b.cv.notify_all();
        }
    }
    if !b.wait_idle(b.wait, || shared.is_stopping()) && !shared.is_stopping() {
        b.inner.lock().unwrap().given_up = true;
        eprintln!("tdo daemon: the backup is taking long; syncing without it");
        shared.request_status_refresh();
    }
}

impl Shared {
    /// The backups' part of the status.
    pub(super) fn backup_brief(&self) -> BackupBrief {
        let enabled = self.publisher.config().backup.enabled;
        let r = match &self.backups.keeper {
            Ok(k) => k.current(folder(self).as_deref()),
            Err(e) => {
                return BackupBrief {
                    enabled,
                    last: None,
                    checked: None,
                    error: Some(e.clone()),
                    error_since: None,
                    warnings: Vec::new(),
                    damaged: 0,
                };
            }
        };
        let stuck = self.backups.stuck();
        let (error, error_since) = match r.failure {
            _ if stuck.is_some() => (
                Some("the backup folder does not answer; is its disk all right?".to_string()),
                stuck,
            ),
            // Switched off, an old failure is of no interest.
            Some(f) if enabled => (Some(f.message), Some(f.since)),
            _ => (None, None),
        };
        BackupBrief {
            enabled,
            last: r.last,
            checked: r.checked,
            error,
            error_since,
            warnings: r.warnings,
            damaged: r.damaged.len(),
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Methods
// ---------------------------------------------------------------------------------------------

fn refused(m: impl ToString) -> RpcError {
    RpcError::refused(ErrorKind::Invalid, m.to_string())
}

fn answer(v: impl serde::Serialize) -> Result<Value, RpcError> {
    serde_json::to_value(v).map_err(|e| RpcError::refused(ErrorKind::Internal, e.to_string()))
}

fn wait_for<T>(
    shared: &Shared,
    ask: impl FnOnce(Sender<Result<T, String>>) -> Ask,
) -> Result<T, RpcError> {
    let (tx, rx) = channel();
    shared.backups.ask(ask(tx));
    // The thread drops the request when the daemon stops.
    rx.recv()
        .map_err(|_| RpcError::refused(ErrorKind::Unavailable, "the daemon is shutting down"))?
        .map_err(refused)
}

/// The store to read, if there is one.
fn open(shared: &Shared) -> Result<Option<Store>, RpcError> {
    let k = keeper(shared).map_err(refused)?;
    k.store_to_read(folder(shared).as_deref()).map_err(refused)
}

fn store(shared: &Shared) -> Result<Store, RpcError> {
    open(shared)?.ok_or_else(|| refused("there is no backup yet"))
}

pub fn status(shared: &Arc<Shared>) -> Result<Value, RpcError> {
    let k = keeper(shared).map_err(refused)?;
    let dir = folder(shared);
    let r = k.current(dir.as_deref());
    let brief = shared.backup_brief();
    answer(BackupStatus {
        next_check: brief
            .enabled
            .then(|| k.next_check(dir.as_deref()))
            .flatten(),
        brief,
        store: k.store_dir(dir.as_deref()),
        other_stores: k.other_stores(dir.as_deref()),
        count: r.count,
        bytes: r.bytes,
        complete: r.complete,
        incomplete: r.incomplete,
        unclear: r.unclear,
        damaged: r.damaged.into_iter().collect(),
    })
}

pub fn create(shared: &Arc<Shared>) -> Result<Value, RpcError> {
    let m = wait_for(shared, Ask::Now)?;
    answer(BackupMade {
        entry: Entry::of(m),
    })
}

pub fn init(shared: &Arc<Shared>) -> Result<Value, RpcError> {
    let store = wait_for(shared, Ask::Init)?;
    answer(BackupInitResult { store })
}

pub fn list(shared: &Arc<Shared>) -> Result<Value, RpcError> {
    match open(shared)? {
        Some(s) => answer(overview::entries(&s).map_err(refused)?),
        None => answer(Vec::<Entry>::new()),
    }
}

pub fn lists(shared: &Arc<Shared>, p: BackupListsParams) -> Result<Value, RpcError> {
    let s = store(shared)?;
    answer(overview::lists(&s, &p.id).map_err(refused)?)
}

pub fn find_tasks(shared: &Arc<Shared>, p: BackupFindParams) -> Result<Value, RpcError> {
    let mut r = match open(shared)? {
        Some(s) => find(&s, &p.text).map_err(refused)?,
        None => FindResult::default(),
    };
    let snap = shared.publisher.current().1;
    for f in &mut r.found {
        f.here = Some(snap.wire.tasks.iter().any(|t| t.task.uid == f.uid));
    }
    answer(r)
}

pub fn compare(shared: &Arc<Shared>, p: BackupDiffParams) -> Result<Value, RpcError> {
    let s = store(shared)?;
    let tz = shared.publisher.config().tz();
    let filter = Filter {
        list: p.list,
        task: p.task,
    };
    if let Some(other) = &p.against {
        return answer(overview::diff_backups(&s, &p.id, other, &filter, tz).map_err(refused)?);
    }
    let (before, doubts) = overview::side(&s, &p.id, tz).map_err(refused)?;
    let (_, files) = under_lock(shared, false, |locked| {
        read_vdir(locked.writer().vdir()).map_err(|e| e.to_string())
    })
    .map_err(refused)?;
    let mut d = diff(&before, &Side::new(&files, tz), &filter).map_err(refused)?;
    d.doubt(doubts);
    answer(d)
}

pub fn verify(shared: &Arc<Shared>, p: BackupVerifyParams) -> Result<Value, RpcError> {
    let s = store(shared)?;
    let k = keeper(shared).map_err(refused)?;
    // What a crash kept from being noted.
    k.replay(&s).map_err(refused)?;
    let found = overview::verify(&s, p.id.as_deref()).map_err(refused)?;
    for c in &found {
        k.checked(&s, &c.id, c.health()).map_err(refused)?;
    }
    k.summarize(&s).map_err(refused)?;
    shared.request_status_refresh();
    answer(found)
}

pub fn dismiss(shared: &Arc<Shared>, p: BackupDismissParams) -> Result<Value, RpcError> {
    let k = keeper(shared).map_err(refused)?;
    k.dismiss(&p.id).map_err(refused)?;
    shared.request_status_refresh();
    Ok(json!({}))
}

pub fn settle(shared: &Arc<Shared>, p: BackupSettleParams) -> Result<Value, RpcError> {
    under_lock(shared, false, |locked| {
        let w = locked.writer();
        capture::settle(w.vdir(), w.state_dir(), &p.operation).map_err(|e| e.to_string())?;
        note_unclear(shared, locked);
        Ok(())
    })
    .map_err(refused)?;
    Ok(json!({}))
}

fn plan(
    shared: &Shared,
    src: &Source,
    now: &Now,
    sel: &restore::Selection,
) -> Result<Plan, String> {
    let tz = shared.publisher.config().tz();
    restore::plan(src, now, sel, shared.clock.now(), tz)
}

fn read_now(locked: &Locked<'_>) -> Result<Now, String> {
    let w = locked.writer();
    Now::read(w.vdir(), w.state_dir()).map_err(|e| e.to_string())
}

pub fn preview(shared: &Arc<Shared>, p: RestorePreviewParams) -> Result<Value, RpcError> {
    let place = Place::of(shared, p.from.clone())?;
    let src = read_source(shared, &place, &p.id).map_err(refused)?;
    let now = under_lock(shared, false, read_now).map_err(refused)?;
    let mut plan = plan(shared, &src, &now, &p.selection).map_err(refused)?;
    plan.preview.asked = Some(Asked {
        to: p.selection.to,
        from: p.from,
    });
    answer(plan.preview)
}

/// How many times the wait of a sync a restore gives its safety backup: 2 minutes.
const SAFETY: u32 = 4;

pub fn restore(
    shared: &Arc<Shared>,
    conn: &ConnState,
    p: RestoreParams,
) -> Result<Value, RpcError> {
    let session = conn.session.lock().unwrap().clone();
    let rid = p.request_id.clone();
    let request = RequestRef {
        session: session.clone().unwrap_or_default(),
        request_id: rid.clone(),
    };
    let kind = JobKind::Restore;
    shared.start_job_with(&rid, session.as_deref(), kind, LongKind::Restore, || {
        // Not recorded: the disk with the backups may be back at the next try.
        let place = Place::of(shared, p.from.clone()).map_err(NotStarted::Unrecorded)?;
        Ok(Box::new(move |shared: &Arc<Shared>| {
            carry_out_restore(shared, &place, &p, request)
                .map_err(|m| RpcError::refused(ErrorKind::Blocked, m))
        }))
    })
}

/// The job (design, section 8.4). It holds the lane; the vdir lock only while it reads, and
/// again from the last check to the end of the commit, never while the backup disk is in use.
fn carry_out_restore(
    shared: &Arc<Shared>,
    place: &Place,
    p: &RestoreParams,
    request: RequestRef,
) -> Result<JobResult, String> {
    let src = read_source(shared, place, &p.id)?;
    let as_previewed = |now: &Now| {
        let plan = plan(shared, &src, now, &p.selection)?;
        if plan.preview.digest != p.digest {
            return Err("your tasks changed since the preview; look again".to_string());
        }
        if plan.writes.is_empty() {
            return Err("there is nothing to restore".into());
        }
        Ok(plan)
    };
    let drained = writes::drain_passes(shared);
    writes::finish_drain(shared, drained);
    let (recovered, read) = under_lock_in_job(shared, |locked| {
        let recovered = locked.recover().map_err(|e| e.to_string())?;
        if let Some((id, why)) = recovered.stuck.first() {
            let why = format!("operation {id} is unfinished ({why}); recover or abandon it first");
            return Ok((recovered, Err(why)));
        }
        let read = read_now(locked).and_then(|now| {
            as_previewed(&now)?;
            capture(locked, Reason::BeforeRestore, shared.clock.now()).map_err(|e| e.to_string())
        });
        Ok((recovered, read))
    })?;
    note_recovery(shared, recovered);
    let mut draft = read?;
    let other = src.store.as_ref().filter(|f| !f.own);
    let other = other.map(|f| f.path.clone());
    // Making room for it must not cost the backup in use.
    if other.is_none() {
        draft.keeps = Some(src.backup.manifest.id.clone());
    }
    draft.version = shared.version.clone();
    shared.test_point("restore:read");
    let saved = save_first(shared, draft, other)
        .map_err(|e| format!("no backup could be made first, so nothing was restored: {e}"))?;
    shared.test_point("restore:saved");
    let cfg = shared.publisher.config();
    let (op_id, tasks) = under_lock_in_job(shared, |locked| {
        let plan = as_previewed(&read_now(locked)?)?;
        let ctx = Ctx {
            now: Utc::now(),
            request: Some(request.clone()),
            config: &cfg,
        };
        let id = restore::commit(locked, &plan, &ctx)
            .map_err(|e| not_finished(shared, &request, e.to_string()))?;
        Ok((id, plan.writes.len()))
    })?;
    // On the undo list of the session that asked, like any of its writes. Not held during the
    // job: edits made meanwhile need the session.
    if let Some(s) = shared.sessions.get(&request.session) {
        let n = if tasks == 1 { "task" } else { "tasks" };
        super::sessions::lock(&s).history.record(
            format!("restored {tasks} {n}"),
            &Submitted::Applied(op_id.clone()),
        );
    }
    shared.test_point("restore:committed");
    writes::publish_applied(shared, Some(&op_id), &[]);
    eprintln!("tdo daemon: restored {tasks} tasks from {}", p.id);
    Ok(JobResult::Restored {
        op_id,
        tasks,
        backup: Some(saved.id),
    })
}

/// Why a commit failed. Once it is in the journal, recovery carries it out as soon as it can.
fn not_finished(shared: &Shared, request: &RequestRef, why: String) -> String {
    let entry = Journal::existing(&shared.state_dir)
        .and_then(|j| j.by_request(&request.request_id).ok().flatten())
        .filter(|e| e.stage == Stage::Prepared);
    match entry {
        Some(e) => format!(
            "the restore is not finished: {why}. Twydo goes on with it at the next change or sync; \
             to take it back then: tdo op undo {}",
            e.id
        ),
        None => why,
    }
}

/// Reads the backup in a thread of its own: a disk that hangs must not hold up the caller, who
/// may hold the lane, for longer than the wait for the safety backup.
fn read_source(shared: &Arc<Shared>, place: &Place, id: &str) -> Result<Source, String> {
    let (tx, rx) = channel();
    let id = id.to_string();
    let (one, place) = (Arc::clone(shared), place.clone());
    std::thread::spawn(move || {
        let read = match place {
            Place::Own(store) => Source::read(&store, &id).map_err(|e| e.to_string()),
            Place::At(dir) => read_at(&one, &dir, &id),
        };
        let _ = tx.send(read);
    });
    answer_of(shared, &rx)
}

/// Where a restore reads.
#[derive(Clone)]
enum Place {
    Own(Store),
    /// A folder the user named. Nothing about it is known before the thread that reads it looks.
    At(PathBuf),
}

impl Place {
    fn of(shared: &Shared, from: Option<PathBuf>) -> Result<Place, RpcError> {
        match from {
            None => store(shared).map(Place::Own),
            Some(dir) if dir.is_absolute() => Ok(Place::At(dir)),
            Some(dir) => Err(refused(format!(
                "{}: a backup folder needs its whole path",
                dir.display()
            ))),
        }
    }
}

/// Reads backup `id` in folder `dir`, which may be Twydo's own under another name.
fn read_at(shared: &Shared, dir: &Path, id: &str) -> Result<Source, String> {
    let path = dir
        .canonicalize()
        .map_err(|e| format!("cannot open the backup folder {}: {e}", dir.display()))?;
    // Once: the setting may change meanwhile.
    let (k, configured) = (keeper(shared)?, folder(shared));
    let own = k.store_dir(configured.as_deref());
    // One that is not there now is not the one just opened.
    let own = own.is_some_and(|o| same_folder(&path, &o).unwrap_or(false));
    let s = if own {
        let s = k.store_to_read(configured.as_deref());
        s.map_err(|e| e.to_string())?
            .ok_or("there is no backup yet")?
    } else {
        Store::open_read_only(&path).map_err(|e| e.to_string())?
    };
    let mut src = Source::read(&s, id).map_err(|e| e.to_string())?;
    src.store = Some(Folder { path, own });
    Ok(src)
}

/// Waits for work on the backup folder, but not for one that hangs.
fn answer_of<T>(shared: &Shared, rx: &Receiver<Result<T, String>>) -> Result<T, String> {
    let end = Instant::now() + shared.backups.wait * SAFETY;
    loop {
        let left = end.saturating_duration_since(Instant::now());
        match rx.recv_timeout(left.min(Duration::from_millis(100))) {
            Ok(r) => return r,
            Err(RecvTimeoutError::Timeout) if shared.is_stopping() => {
                return Err("the daemon is shutting down".into());
            }
            Err(RecvTimeoutError::Timeout) if left.is_zero() => {
                return Err("the backup folder does not answer".into());
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => {
                return Err("the daemon is shutting down".into());
            }
        }
    }
}

/// Has the backup thread write `draft`, but not to `source`.
fn save_first(shared: &Shared, draft: Draft, source: Option<PathBuf>) -> Result<Manifest, String> {
    let (tx, rx) = channel();
    shared.backups.ask(Ask::Save(Box::new(draft), source, tx));
    answer_of(shared, &rx)
}

/// Startup, after recovery: a restore cut off by a crash was carried out if the journal has it.
pub(super) fn end_interrupted(shared: &Shared) -> io::Result<()> {
    for view in shared.jobs.unfinished(JobKind::Restore)? {
        let entry = match (&view.request_id, Journal::existing(&shared.state_dir)) {
            (Some(rid), Some(j)) => j.by_request(rid)?,
            _ => None,
        };
        let state = match entry {
            Some(e) if e.stage == Stage::Prepared => JobState::Failed {
                kind: ErrorKind::Blocked,
                message: format!(
                    "the restore was cut off and operation {} is unfinished; recover or abandon it",
                    e.id
                ),
            },
            Some(e) if e.stage == Stage::Abandoned => JobState::Failed {
                kind: ErrorKind::Blocked,
                message: format!("the restore was cut off and operation {} abandoned", e.id),
            },
            Some(e) => JobState::Finished {
                result: JobResult::Restored {
                    tasks: e.writes.len(),
                    op_id: e.id,
                    backup: None,
                },
            },
            None => JobState::Interrupted,
        };
        shared.jobs.set_state(&view.job_id, state)?;
    }
    Ok(())
}
