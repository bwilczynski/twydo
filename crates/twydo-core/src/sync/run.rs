//! The sync runner: one serialized vdirsyncer run per call, with recovery before it,
//! reconciliation after it, and backoff on transient failures.
//!
//! Locks, always in this order: the run lock `<state>/sync/run.lock`, the vdir lock, the
//! conflicts lock. vdirsyncer runs under the shared vdir lock only (readers continue, writers
//! wait), and never while this process holds the conflicts lock, because the conflict hook
//! takes that lock itself.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use chrono::{DateTime, Utc};

use super::SyncError;
use super::discover::{DiscoverError, discover_watched};
use super::hook::{read_hook_log, uid_of};
use super::lock::LockFile;
use super::manifest::Manifest;
use super::output::{SyncOutput, parse};
use super::reconcile::reconcile;
use super::running::{self, Running, running_path, stop_requested};
use super::status::{
    CollState, SyncStatus, backoff, clear_unfinished, coll_states, mark_unfinished,
};
use super::vdirsyncer::{self, Control, LOCAL_STORAGE, Outcome, PAIR, Ran, Vdirsyncer};
use crate::config::{Config, SyncConfig};
use crate::conflicts::{ConflictKind, ConflictStore, NewConflict, Side};
use crate::store::fsio::{VdirLock, remove_durable, write_atomic};
use crate::store::journal::{Journal, Stage, recover_locked_as};
use crate::store::{Ctx, DrainOutcome, Drained, Writer};
use crate::store::{bind_vdir_state, existing_vdir_state};

/// How `run` was asked to run.
#[derive(Debug, Clone, Default)]
pub struct RunOptions {
    /// Timer, startup, waiter or batch-full sync: never wait for another runner, honour
    /// backoff.
    pub background: bool,
    /// Collection ids to sync with `--force-delete` (the user's confirmation).
    pub force_delete: Vec<String>,
    /// While set, queued edits stay on disk: the runner's drains are skipped; set before the
    /// run has the run lock, the run writes nothing at all and returns stopped. Another
    /// thread may set it during the run; the daemon does when it shuts down during a sync, so
    /// the edits wait for the next daemon (daemon spec §7.5). Each pass's recovery checks it
    /// again once it holds the vdir lock: set by then, the run stops there, writing nothing
    /// more (nothing at all in its first pass), and no further pass starts.
    pub hold_queue: Arc<AtomicBool>,
    /// Discover lists created on the server before the first pass's `vdirsyncer sync`
    /// (`tdo sync --discover`). Without it a run still discovers while `<state>/sync/discover`
    /// exists (the daemon writes it at startup) or after `:forget-list` (`sync/rediscover`).
    pub discover: bool,
}

/// Why a run did nothing.
#[derive(Debug, Clone, PartialEq)]
pub enum Skip {
    NotConfigured,
    /// A background run while automatic sync is switched off.
    Off,
    /// Another runner holds the run lock; it was asked to run once more.
    Busy,
    /// A background run during backoff.
    Backoff {
        until: DateTime<Utc>,
    },
}

/// What a run did. With several passes (reruns requested while running), the lists collect
/// every pass and the rest describe the last one.
#[derive(Debug, Clone, Default)]
pub struct RunReport {
    pub skipped: Option<Skip>,
    pub collections: BTreeMap<String, CollState>,
    /// First line of a transient failure (see [`run_with`]).
    pub transient: Option<String>,
    pub new_conflicts: Vec<String>,
    pub confirmed: Vec<String>,
    /// Held conflicts closed by this run.
    pub resolved: Vec<String>,
    /// Paths that changed in the vdir with no conflict to explain it (left pending).
    pub unexpected: Vec<String>,
    /// Paths the server changed again after their edit synced, confirmed with the server's
    /// version (see [`super::reconcile::Reconciled::superseded`]).
    pub superseded: Vec<String>,
    /// Queued edits the runner dealt with (applied, already applied or refused).
    pub drained: Vec<Drained>,
    /// Journal entries, conflicts and refusals pruned.
    pub pruned: usize,
    pub forced: Vec<String>,
    /// The part of `forced` that the runner chose itself (a list Twydo emptied).
    pub auto_forced: Vec<String>,
    /// The part of `auto_forced` applied because the server emptied the list.
    pub auto_forced_remote: Vec<String>,
    /// Emptied lists (either side) this run did not force, by collection id.
    pub held_emptied: BTreeMap<String, HeldEmptied>,
    pub metasync_error: Option<String>,
    /// A pass was stopped on request (see [`super::running::request_stop`]); no rerun
    /// followed it.
    pub stopped: bool,
    /// Problems that did not stop the run (an unreadable or unwritable manifest).
    pub warnings: Vec<String>,
    /// The error that ended the run after it had drained queued edits. Without drained edits
    /// the error is returned as `Err` instead; with them it rides here so the caller can still
    /// finish each drained item.
    pub error: Option<String>,
    /// Collection ids the discovery adopted (new lists created on the server).
    pub adopted: Vec<String>,
    /// Why the discovery failed (the sync ran regardless).
    pub discovery_error: Option<String>,
    /// The failure is only a warning: a background run, or a discovery that only the
    /// `sync/rediscover` gate triggered.
    pub discovery_is_warning: bool,
}

/// An emptied list the runner left alone, and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeldEmptied {
    /// The server side was emptied (otherwise the local side).
    pub remote: bool,
    pub reason: HeldReason,
}

/// Why an emptied list was not forced automatically.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HeldReason {
    NotEmptiedByTwydo,
    NoRecord,
    LocalOnlyFiles,
    QueuedEdits,
    Conflict,
    EveryListEmptied,
}

impl std::fmt::Display for HeldReason {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            HeldReason::NotEmptiedByTwydo => "not emptied by Twydo",
            HeldReason::NoRecord => "no record of the last sync",
            HeldReason::LocalOnlyFiles => "tasks here that the server never had",
            HeldReason::QueuedEdits => "edits here not yet synced",
            HeldReason::Conflict => "unresolved conflict",
            HeldReason::EveryListEmptied => "the server may have lost its data",
        })
    }
}

/// `last_error` of a run that was stopped on request.
pub const SYNC_STOPPED: &str = "sync stopped";

/// A requested rerun happens at most this many times per call.
const MAX_RERUNS: usize = 2;

/// The exclusive lock on `<state>/sync/run.lock` (see [`LockFile::take`]).
pub(crate) fn run_lock(sync_dir: &Path, try_only: bool) -> io::Result<Option<LockFile>> {
    LockFile::take(&sync_dir.join("run.lock"), try_only)
}

fn skipped(s: Skip) -> RunReport {
    RunReport {
        skipped: Some(s),
        ..RunReport::default()
    }
}

/// Runs a sync for `cfg`, draining the queued edits through `writer` (the daemon passes its
/// own):
///
/// 1. Takes the run lock (background: without waiting; when busy, asks the holder for a
///    rerun through `sync/requested` and returns [`Skip::Busy`]).
/// 2. In background mode, skips while `status.next_attempt > now`.
/// 3. Recovers the journal; a stuck entry's conflicting writes become `Journal` conflicts
///    and the entry is abandoned.
/// 4. Under the shared vdir lock: runs `<command> sync <pair>` (or `--force-delete` for the
///    forced collections), killed after `timeout_secs`, then `metasync` when configured.
/// 5. Under the exclusive vdir lock: reconciles the result with the journal and the
///    conflicts (see [`reconcile`]), then updates the manifest: the files of every counted
///    collection, no entry for one this run may have changed without counting (see
///    [`Manifest::update`]).
/// 6. Classifies each collection and saves `status.json`. A run whose command could not
///    run, timed out, exited non-zero without explanation, printed unattributed errors, or
///    left a collection in `Error`, is a transient failure and backs off.
/// 7. Repeats from 3, at most twice, while `sync/requested` exists.
///
/// `sync/unfinished` marks a run, or a rerun, that has not saved its status.
pub fn run_with(
    cfg: &Config,
    writer: &Writer,
    opts: &RunOptions,
    now: DateTime<Utc>,
) -> Result<RunReport, SyncError> {
    // Capture before taking run.lock: an orphan stop cannot record backoff while we hold
    // that lock, even if we have not reached recovery yet. Every pass must honor that stop.
    let started = Utc::now();
    let Some(sync) = &cfg.sync else {
        return Ok(skipped(Skip::NotConfigured));
    };
    if opts.background && super::switch::is_off(cfg)? {
        return Ok(skipped(Skip::Off));
    }
    let state = bind_vdir_state(&cfg.state_dir(), &cfg.vdir)?;
    let sync_dir = state.join("sync");
    fs::create_dir_all(&sync_dir)?;
    let requested = sync_dir.join("requested");

    // Step 1: the run lock, held until this function returns.
    let Some(_run_lock) = run_lock(&sync_dir, opts.background)? else {
        File::create(&requested)?;
        return Ok(skipped(Skip::Busy));
    };
    // The caller is shutting down: write nothing at all, not even recovery or status; the
    // next owner of the vdir recovers. An ordinary stop request is not
    // enough: that run still recovers and records its stop (step 4).
    if opts.hold_queue.load(Ordering::SeqCst) {
        return Ok(RunReport {
            stopped: true,
            ..RunReport::default()
        });
    }

    // Until a status is saved, this run counts as failed (see [`super::status::unfinished`]):
    // marked first, so an early error, a panic or a crash leaves it. A run that then does
    // nothing takes back only a marker of its own.
    let mut marked = mark_unfinished(&state)?;

    // Only under the run lock: a run that is discovering must not lose the rediscover marker
    // that a changed config leaves. After the hold_queue return, so a stopping caller writes
    // nothing.
    let vdirsyncer_config = vdirsyncer::ensure(cfg, sync, &state)?;

    // Step 2: backoff.
    let mut status = SyncStatus::load(&state)?;
    if opts.background
        && let Some(until) = status.next_attempt.filter(|t| *t > now)
    {
        if marked {
            clear_unfinished(&state)?;
        }
        return Ok(skipped(Skip::Backoff { until }));
    }

    let mut report = RunReport {
        discovery_is_warning: !(opts.discover && !opts.background),
        ..RunReport::default()
    };
    let mut force = opts.force_delete.clone();
    for pass in 0..=MAX_RERUNS {
        if pass > 0 {
            marked = mark_unfinished(&state)?;
        }
        let ran = match one_pass(
            pass == MAX_RERUNS,
            pass == 0,
            opts.discover,
            &opts.hold_queue,
            cfg,
            writer,
            sync,
            &state,
            &vdirsyncer_config,
            &force,
            now,
            started,
            &mut status,
            &mut report,
        ) {
            Ok(ran) => ran,
            // Edits already drained were applied to the vdir: report them with the error.
            Err(e) if !report.drained.is_empty() => {
                report.error = Some(e.to_string());
                break;
            }
            Err(e) => return Err(e),
        };
        if !ran {
            if marked {
                clear_unfinished(&state)?;
            }
            break;
        }
        force.clear();
        // Step 7.
        // A stopped pass is not rerun: the user stopped the sync so that they can write.
        if report.stopped || pass == MAX_RERUNS || !requested.exists() {
            break;
        }
        fs::remove_file(&requested)?;
    }
    Ok(report)
}

/// Steps 3 to 6. `last_pass`: no rerun follows, so edits drained in step 5 wait for the next
/// sync. False when `hold_queue` was set by the time recovery held the vdir lock: the pass
/// stopped there and wrote nothing (`report.stopped` is set).
#[allow(clippy::too_many_arguments)]
fn one_pass(
    last_pass: bool,
    first_pass: bool,
    discover_requested: bool,
    hold_queue: &AtomicBool,
    cfg: &Config,
    writer: &Writer,
    sync: &SyncConfig,
    state: &Path,
    vdirsyncer_config: &Path,
    force: &[String],
    now: DateTime<Utc>,
    started: DateTime<Utc>,
    status: &mut SyncStatus,
    report: &mut RunReport,
) -> Result<bool, SyncError> {
    // Step 3: recovery under the exclusive lock.
    if !recover_and_park(cfg, writer, state, now, hold_queue, report)? {
        report.stopped = true;
        return Ok(false);
    }

    // Step 4: vdirsyncer under the shared lock.
    let hook_log = state.join("sync").join("hook.log");
    let shared = VdirLock::shared(state)?;
    let guard = RefCell::new(RunningGuard::start(state, started)?);
    let journal = Journal::open(state)?;
    let pending = journal.pending()?;
    // The evidence is consumed before vdirsyncer runs: read into memory (past that point an
    // error would skip reconciliation), then cut down on disk to the held records, so a run
    // that does not reach its update in step 5 (killed, failed, or unable to save) leaves
    // only those behind: vdirsyncer transfers nothing in a list emptied on the server, and a
    // lost record of one could never come back (issue #159). The copy in memory, which
    // predates this run, decides this run's auto-force. An unreadable or unremovable
    // manifest is no evidence (nothing is auto-forced).
    let mut manifest = match Manifest::load(state) {
        Ok(m) => m,
        Err(e) => {
            report.warnings.push(format!(
                "sync/manifest.json is unreadable ({e}); emptied lists will not be applied \
                 automatically until the next sync rewrites it"
            ));
            Manifest::default()
        }
    };
    // Evidence recorded under the other format authorizes nothing (held evidence of the other
    // format already stopped the run in recovery).
    let bound = cfg.storage.format;
    if manifest.storage != bound {
        manifest = Manifest::default();
    }
    manifest.storage = bound;
    let empty = |m: &Manifest| {
        m.lists.is_empty()
            && m.held.is_empty()
            && m.all_emptied.is_empty()
            && m.known.is_empty()
            && m.last_clean.is_empty()
    };
    let held = manifest.held_only();
    let consumed = if empty(&held) {
        remove_durable(&Manifest::path(state))
    } else {
        held.save(state)
            .or_else(|_| remove_durable(&Manifest::path(state)))
    };
    if let Err(e) = consumed
        && !empty(&manifest)
    {
        report.warnings.push(format!(
            "sync/manifest.json could not be removed before the sync ({e}); emptied lists \
             will not be applied automatically in this run"
        ));
        manifest = Manifest {
            storage: bound,
            ..Manifest::default()
        };
    }
    fs::write(&hook_log, b"")?;
    let vds = Vdirsyncer {
        sync,
        config: vdirsyncer_config,
        vdir: &cfg.vdir,
        state,
        hook_log: Some(&hook_log),
        storage: bound,
    };
    let control = RunControl {
        running: &guard,
        state,
    };
    let rediscover = state.join("sync/rediscover");
    let discover_marker = state.join("sync/discover");
    // Once per run: the first pass, before the gate's plain discovery and the sync.
    let mut discovered_here = false;
    if first_pass
        && (discover_requested || discover_marker.exists() || rediscover.exists())
        && !stop_pending(&guard, state)
    {
        let mut timed_out = false;
        match discover_watched(cfg, &vds, &control) {
            Ok(found) => {
                report.adopted.extend(found.adopted);
                status.discovery_error = None;
                discovered_here = true;
            }
            // The stop is the run's outcome (the sync below stops too); nothing is learned.
            // Discovery's own stop checks only query, so record the stop here.
            Err(DiscoverError::Stopped) => guard.borrow_mut().stopped = true,
            Err(e) => {
                timed_out = matches!(e, DiscoverError::TimedOut(_));
                let name = match &e {
                    DiscoverError::Missing { id } => list_display_name(cfg, id),
                    _ => None,
                };
                let message = e.describe(name.as_deref());
                report.discovery_error = Some(message.clone());
                // vdirsyncer that cannot start is only worth a stored problem when the
                // user asked for the discovery.
                if discover_requested || !matches!(e, DiscoverError::Unavailable(_)) {
                    status.discovery_error = Some(message);
                }
            }
        }
        // An attempt that ran is spent, failed or not: a broken discovery is not retried on
        // every sync. A stopped or timed out one (which left nothing learned) is retried.
        if timed_out && fs::read(&discover_marker).ok().as_deref() != Some(TIMED_OUT_MARK) {
            // The first timeout is retried once: the marker remembers it. A discovery that
            // keeps timing out would otherwise cost a full timeout on every sync.
            if discover_marker.exists() {
                write_atomic(&discover_marker, TIMED_OUT_MARK)?;
            }
        } else if !guard.borrow().stopped {
            remove_durable(&discover_marker)?;
        }
    }
    // Discovery already ran the plain discovery (refresh the cache), without creating
    // anything on the server: the gate is satisfied.
    if discovered_here {
        remove_durable(&rediscover)?;
    }
    let mut discovery_reports = BTreeMap::new();
    let discovery = if rediscover.exists() {
        let mut ran = vds.discover(&control)?;
        let success = matches!(&ran.outcome, Outcome::Exited(st) if st.success())
            && !ran
                .stderr
                .lines()
                .any(|l| l.starts_with("error: ") || l.starts_with("critical: "));
        if success {
            remove_durable(&rediscover)?;
            None
        } else {
            discovery_reports = missing_during_discovery(cfg, status, &ran.stderr)?;
            // transient() reports the first critical line. Keep the actual diagnostic
            // there too, even when this vdirsyncer version uses an unrecognized format.
            let detail = ran
                .stderr
                .lines()
                .map(str::trim)
                .filter(|line| !line.is_empty())
                .collect::<Vec<_>>()
                .join(" · ");
            ran.stderr = format!(
                "critical: list discovery failed; use :forget-list to choose other lists you deleted; backup retained; otherwise check vdirsyncer configuration before retrying{}\n{}",
                if detail.is_empty() {
                    String::new()
                } else {
                    format!(" · {detail}")
                },
                ran.stderr
            );
            Some(ran)
        }
    } else {
        None
    };
    let mut ran = match discovery {
        Some(failed) => failed,
        None => vds.sync(force, &control)?,
    };
    let mut out = parse(PAIR, &ran.stderr);
    report.forced.extend(force.iter().cloned());
    let mut seen = coll_states(&out, &[], LOCAL_STORAGE);
    let first_cut_short = cut_short(&ran.outcome, &seen);
    if let Some(message) = first_cut_short {
        not_finished(&mut seen, message);
    }
    // Local emptied by Twydo itself: rerun forced, once, still under the shared lock.
    let auto = auto_force(
        &out,
        &seen,
        first_cut_short.is_none() && out.unattributed.is_empty(),
        &pending,
        &manifest,
        &cfg.vdir,
        ConflictStore::existing_as(state, cfg.storage.format)?,
        force,
    )?;
    let suspect = |h: &HeldEmptied| h.reason == HeldReason::EveryListEmptied;
    let lists = auto.held.iter().filter(|(_, h)| suspect(h));
    manifest.all_emptied.extend(lists.map(|(c, _)| c.clone()));
    report.held_emptied.extend(auto.held);
    let both: Vec<String> = auto.local.iter().chain(&auto.remote).cloned().collect();
    // Lists whose forced second pass ran; reported as applied only once the pass left them Ok.
    let mut second_pass = Vec::new();
    if !both.is_empty() && first_cut_short.is_none() {
        // The forced pass replaces the first pass's report on these lists, so a forced pass
        // that fails would leave no sign that the server emptied them: hold their records
        // now, in memory and on disk (the pass may be killed), or they could never be
        // applied automatically again (issue #159).
        if !auto.remote.is_empty() {
            manifest.held.extend(auto.remote.iter().cloned());
            if let Err(e) = manifest.held_only().save(state) {
                report.warnings.push(format!(
                    "sync/manifest.json could not be written ({e}); a list emptied on the \
                     server may not be applied automatically if this sync is interrupted"
                ));
            }
        }
        let second = vds.sync(&both, &control)?;
        merge_forced(&mut out, parse(PAIR, &second.stderr), &both);
        ran.outcome = second.outcome;
        second_pass = both;
    }
    // (Selected lists get no second pass when the first one was cut short: they are neither held
    // nor applied, and keep their emptied state.)
    // Not after a failed sync: a failure that repeats (no password, no network) would make
    // metasync wait the same way while writers still wait for the lock.
    let sync_failed = || {
        let states = coll_states(&out, &[], LOCAL_STORAGE);
        transient(sync, &ran, &out, &states).is_some()
    };
    report.metasync_error = match ran.outcome {
        Outcome::Exited(_) if sync.metasync && !sync_failed() => metasync(&vds, &control)?,
        _ => None,
    };
    let hook = read_hook_log(&hook_log)?;
    let pass_stopped = guard.borrow().stopped;
    report.stopped |= pass_stopped;
    drop(guard);
    drop(shared);

    let mut collections = coll_states(&out, &hook, LOCAL_STORAGE);
    let cut_short = cut_short(&ran.outcome, &collections);
    if let Some(message) = cut_short {
        not_finished(&mut collections, message);
    }

    // A forced list counts as applied only when the pass that forced it did not fail for it.
    for id in second_pass {
        if collections.get(&id) == Some(&CollState::Ok) {
            report.forced.push(id.clone());
            if auto.remote.contains(&id) {
                report.auto_forced_remote.push(id.clone());
            }
            report.auto_forced.push(id);
        }
    }

    // Step 5: reconcile under the exclusive lock (the conflicts lock nests inside it).
    {
        let _excl = VdirLock::exclusive(state)?;
        let r = reconcile(
            &cfg.vdir,
            &journal,
            &ConflictStore::open_as(state, cfg.storage.format)?,
            sync,
            &collections,
            &pending,
            &out,
            &hook,
            now,
        )?;
        report.confirmed.extend(r.confirmed);
        report.new_conflicts.extend(r.new_conflicts);
        report.resolved.extend(r.resolved);
        report.unexpected.extend(r.unexpected);
        report.superseded.extend(r.superseded);
        report.pruned += r.pruned;
        // Record the files the completed sync saw, before queued edits change them. In
        // particular, a queued deletion of the final task must not erase the evidence
        // needed to authorize force-delete on the next pass.
        let uncertain = !out.unattributed.is_empty() || cut_short.is_some();
        if let Err(e) = manifest
            .update(&cfg.vdir, &collections, uncertain)
            .and_then(|()| manifest.save(state))
        {
            report.warnings.push(format!(
                "sync/manifest.json could not be written ({e}); emptied lists will not be \
                 applied automatically until a sync writes it"
            ));
        }
        // Edits queued while vdirsyncer ran are applied now, under the same lock; a rerun
        // sends them.
        let drained = drain_into(cfg, writer, &_excl, now, hold_queue, &mut report.warnings);
        // Not after a stopped or failed pass: a rerun would stop or fail the same way, and the
        // batch waiter covers those edits.
        let failed = pass_stopped
            || cut_short.is_some()
            || transient(sync, &ran, &out, &collections).is_some();
        if !last_pass
            && !failed
            && drained
                .iter()
                .any(|d| matches!(d.outcome, DrainOutcome::Applied(_)))
        {
            File::create(state.join("sync").join("requested"))?;
        }
        report.drained.extend(drained);
    }

    // Step 6: status.
    // A pass stopped on request backs off even when only metasync was stopped: the next
    // attempt would most likely get stuck the same way.
    let transient = transient(sync, &ran, &out, &collections)
        .or_else(|| pass_stopped.then(|| SYNC_STOPPED.to_string()));
    // Discovery did not sync these lists. Keep its reports for the UI without letting
    // historical errors count as fresh evidence for reconciliation or force-delete.
    for (id, error) in discovery_reports {
        collections.entry(id).or_insert(error);
    }
    status.last_attempt = Some(now);
    status.collections = collections.clone();
    status.unhooked = super::status::unhooked(&out);
    status.metasync_error = report.metasync_error.clone();
    match &transient {
        Some(msg) => record_failure(status, sync, msg, now),
        None => {
            status.last_success = Some(now);
            status.failures = 0;
            status.next_attempt = None;
            status.last_error = None;
        }
    }
    status.save(state)?;
    clear_unfinished(state)?;
    report.collections = collections;
    report.transient = transient;
    Ok(true)
}

/// The display name of local list `id`, when it has one.
fn list_display_name(cfg: &Config, id: &str) -> Option<String> {
    crate::vdir::load_as(&cfg.vdir, cfg.storage.format, cfg.tz())
        .ok()?
        .collections
        .into_iter()
        .find(|c| c.id == id)?
        .display_name
}

/// Content of `sync/discover` after a discovery timed out once.
const TIMED_OUT_MARK: &[u8] = b"timed-out";

/// Whether the pass must stop now: a stop request. Like `Vdirsyncer::run`, not `hold_queue`: a
/// daemon shutdown gives a running sync its grace period before it writes the request.
fn stop_pending(guard: &RefCell<RunningGuard>, state: &Path) -> bool {
    let since = guard.borrow().rec.started;
    let stop = stop_requested(state, since).unwrap_or(false);
    if stop {
        guard.borrow_mut().stopped = true;
    }
    stop
}

/// Records a vdirsyncer child in `running.json` and stops it on request.
struct RunControl<'a> {
    running: &'a RefCell<RunningGuard>,
    state: &'a Path,
}

impl Control for RunControl<'_> {
    fn started(&self, pid: u32) {
        // Best effort: without the record the sync cannot be stopped from elsewhere, but it
        // runs.
        let _ = self.running.borrow_mut().set_child(Some(pid));
    }

    fn finished(&self) {
        let _ = self.running.borrow_mut().set_child(None);
    }

    fn stop_requested(&self) -> Result<bool, SyncError> {
        let since = self.running.borrow().rec.started;
        Ok(stop_requested(self.state, since)?)
    }

    fn stopped(&self) {
        self.running.borrow_mut().stopped = true;
    }
}

/// A failed discovery may stop at the first missing collection, before sync can report
/// the others. Retain prior Not Found reports for active local lists and add the remote
/// missing-collection diagnostics emitted by this discovery. Neither proves deletion.
fn missing_during_discovery(
    cfg: &Config,
    status: &SyncStatus,
    stderr: &str,
) -> io::Result<BTreeMap<String, CollState>> {
    let active = crate::vdir::load_as(&cfg.vdir, cfg.storage.format, cfg.tz())?.collections;
    let mut missing: BTreeMap<_, _> = active
        .iter()
        .filter_map(|c| match status.collections.get(&c.id) {
            Some(error @ CollState::Error { message })
                if message.trim_end_matches(';').ends_with("Not Found") =>
            {
                Some((c.id.clone(), error.clone()))
            }
            _ => None,
        })
        .collect();
    for line in stderr.lines() {
        let line = line.trim();
        let line = line.strip_prefix("warning: ").unwrap_or(line);
        let Some((name, storage)) = line
            .strip_prefix("No collection ")
            .and_then(|s| s.rsplit_once(" found for storage "))
        else {
            continue;
        };
        let Some(storage) = storage.strip_suffix('.') else {
            continue;
        };
        if storage.is_empty() || storage == LOCAL_STORAGE {
            continue;
        }
        let Ok(id) = serde_json::from_str::<String>(name) else {
            continue;
        };
        if active.iter().any(|c| c.id == id) {
            missing.insert(
                id,
                CollState::Error {
                    message: format!(
                        "collection missing from storage {storage} during discovery: Not Found"
                    ),
                },
            );
        }
    }
    Ok(missing)
}

/// Counts a transient failure in `status` and sets its backoff.
fn record_failure(status: &mut SyncStatus, sync: &SyncConfig, msg: &str, now: DateTime<Utc>) {
    status.failures = status.failures.saturating_add(1);
    let delay = backoff(status.failures, Duration::from_secs(sync.max_backoff_secs));
    let delay = chrono::Duration::from_std(delay).unwrap_or(chrono::Duration::MAX);
    status.next_attempt = now.checked_add_signed(delay);
    status.last_error = Some(msg.lines().next().unwrap_or_default().to_string());
}

/// Records a sync whose runner was gone and whose vdirsyncer [`super::running::request_stop`]
/// killed: nobody else will, and without a backoff the sync after the write could start another
/// stuck run at once. Under the run lock, like every status write; when another runner holds
/// it, its run began before the stop, so it stops before vdirsyncer (`sync/last_stop`) and
/// records the stop itself.
pub(crate) fn record_orphan_stop(cfg: &Config, state: &Path) -> io::Result<()> {
    let Some(sync) = &cfg.sync else {
        return Ok(());
    };
    let sync_dir = state.join("sync");
    fs::create_dir_all(&sync_dir)?;
    let Some(_run_lock) = run_lock(&sync_dir, true)? else {
        return Ok(());
    };
    // Not an attempt that began: `last_attempt` stays, so the edits the stopped run did not
    // sync still count for batching.
    let mut status = SyncStatus::load(state)?;
    record_failure(&mut status, sync, SYNC_STOPPED, Utc::now());
    status.save(state)
}

/// Lets the next background run go ahead whatever failed before, for a caller that knows the
/// circumstances changed (the machine woke). `wanted` decides on the status under the run lock;
/// if it says no, the backoff stays. The last error stays, and one failure stays
/// counted: the last attempt did fail, which [`super::freeze`] relies on. Returns the status
/// as it now is, or `None` when another runner holds the run lock: its status is still to
/// come, so ask again later.
pub fn end_backoff(
    cfg: &Config,
    wanted: impl FnOnce(&SyncStatus) -> bool,
) -> io::Result<Option<SyncStatus>> {
    let Some(state) = existing_vdir_state(&cfg.state_dir(), &cfg.vdir)? else {
        return Ok(Some(SyncStatus::default()));
    };
    let sync_dir = state.join("sync");
    if !sync_dir.is_dir() {
        return Ok(Some(SyncStatus::default()));
    }
    let Some(_run_lock) = run_lock(&sync_dir, true)? else {
        return Ok(None);
    };
    let mut status = SyncStatus::load(&state)?;
    if status.next_attempt.is_some() && wanted(&status) {
        status.next_attempt = None;
        status.failures = status.failures.min(1);
        status.save(&state)?;
    }
    Ok(Some(status))
}

/// What [`auto_force`] decided about the emptied collections.
struct AutoForce {
    /// Emptied locally by Twydo.
    local: Vec<String>,
    /// Emptied on the server, with nothing local that the force would lose.
    remote: Vec<String>,
    /// Emptied collections left alone.
    held: BTreeMap<String, HeldEmptied>,
}

/// Why a run ended before vdirsyncer was done, if it did. Something else may kill it too
/// (the system, short of memory); a shell reports that as 128 and the signal.
fn killed(outcome: &Outcome) -> Option<&'static str> {
    match outcome {
        Outcome::TimedOut => Some("sync timed out"),
        Outcome::Stopped => Some(SYNC_STOPPED),
        Outcome::Exited(st) if st.code().is_none_or(|code| code > 128) => Some("sync was killed"),
        Outcome::Exited(_) | Outcome::SpawnFailed(_) => None,
    }
}

/// The state of the lists after a run that failed without a word on what went wrong.
const UNEXPLAINED: &str = "sync failed without saying why";

/// Whether vdirsyncer failed and nothing it printed says why.
fn failed_unexplained(outcome: &Outcome, states: &BTreeMap<String, CollState>) -> bool {
    let silent = |s: &CollState| match s {
        CollState::Ok => true,
        CollState::Error { message } => message == UNEXPLAINED,
        _ => false,
    };
    matches!(outcome, Outcome::Exited(st) if !st.success()) && states.values().all(silent)
}

/// Why a run may not have got through the lists it named, if so.
fn cut_short(outcome: &Outcome, states: &BTreeMap<String, CollState>) -> Option<&'static str> {
    killed(outcome).or_else(|| failed_unexplained(outcome, states).then_some(UNEXPLAINED))
}

/// A run cut short may have stopped in the middle of any collection it reported, conflicted
/// ones included (reconciliation counts those too): vdirsyncer names a collection first.
fn not_finished(states: &mut BTreeMap<String, CollState>, message: &str) {
    for s in states.values_mut() {
        if matches!(s, CollState::Ok | CollState::Conflict) {
            *s = CollState::Error {
                message: message.into(),
            };
        }
    }
}

/// Collections to force-delete automatically, among those not forced explicitly. `states` is
/// what the run saw of each; `complete` is false when it was cut short or printed errors of its
/// own, so that it may not have seen everything.
///
/// Emptied on the local side: no unresolved conflict, and every file at the last counted
/// run (the manifest) a pending entry removed (see [`Manifest::emptied_by`]). An emptied
/// collection the journal does not fully account for (files removed by hand, a broken
/// vdir, no Twydo sync yet) is held.
///
/// Emptied on the server: another collection, one that still has a task of its record from
/// before, was well in the run (a server on which none is more likely broken than cleaned up,
/// and a new or empty one says nothing about the others; an only list, seen by a complete run, is taken at its word), nor did an earlier run find that of the list without a sync since (see
/// [`Manifest::all_emptied`]), no unresolved conflict, no pending write in the list, a
/// manifest record, and no file in the list that the record lacks. Then the force deletes
/// only what the server already lost. A run that is not complete leaves it to the next one.
#[allow(clippy::too_many_arguments)]
fn auto_force(
    out: &SyncOutput,
    states: &BTreeMap<String, CollState>,
    complete: bool,
    pending: &[crate::store::journal::Entry],
    manifest: &Manifest,
    vdir: &Path,
    conflicts: Option<ConflictStore>,
    explicit: &[String],
) -> Result<AutoForce, SyncError> {
    let unresolved = match conflicts {
        Some(store) => store.unresolved()?,
        None => Vec::new(),
    };
    let emptied = |s: &CollState| *s == CollState::EmptiedRemote;
    let recorded = |c: &String| manifest.lists.contains_key(c) || manifest.known.contains_key(c);
    let well: Vec<&String> = states
        .iter()
        .filter(|(_, s)| !emptied(s) && !matches!(s, CollState::Error { .. }))
        .map(|(c, _)| c)
        .collect();
    // vdirsyncer says that a list was emptied only when the other side still has tasks. So the
    // server has some of a list emptied here, but one without any here looks well also on a
    // server that lost everything.
    let proves = |c: &String| {
        states.get(c) == Some(&CollState::EmptiedLocal) || manifest.had_before(vdir, c)
    };
    let only_list = states.len() == 1 && complete;
    let server_suspect = !only_list && !well.iter().any(|c| proves(c));
    let mut auto = AutoForce {
        local: Vec::new(),
        remote: Vec::new(),
        held: BTreeMap::new(),
    };
    for c in out.emptied.keys().filter(|c| !explicit.contains(c)) {
        let remote = match states.get(c) {
            Some(CollState::EmptiedLocal) => false,
            Some(CollState::EmptiedRemote) => true,
            _ => continue,
        };
        let conflicted = unresolved.iter().any(|u| &u.collection == c);
        let prefix = format!("{c}/");
        let held = if !remote {
            if !conflicted && manifest.emptied_by(c, pending) {
                auto.local.push(c.clone());
                continue;
            }
            if conflicted {
                HeldReason::Conflict
            } else {
                HeldReason::NotEmptiedByTwydo
            }
        } else if manifest.all_emptied.contains(c)
            // Without any record there is nothing to tell a new list by; it is held for that.
            || server_suspect && (well.is_empty() || recorded(c))
        {
            HeldReason::EveryListEmptied
        } else if conflicted {
            HeldReason::Conflict
        } else if pending
            .iter()
            .flat_map(|e| &e.writes)
            .any(|w| w.path.starts_with(&prefix))
        {
            HeldReason::QueuedEdits
        } else {
            match manifest.covers_local(vdir, c)? {
                None => HeldReason::NoRecord,
                Some(false) => HeldReason::LocalOnlyFiles,
                Some(true) => {
                    if complete {
                        auto.remote.push(c.clone());
                    }
                    continue;
                }
            }
        };
        auto.held.insert(
            c.clone(),
            HeldEmptied {
                remote,
                reason: held,
            },
        );
    }
    Ok(auto)
}

/// Replaces what `first` says about the `forced` collections with what `second` says.
fn merge_forced(first: &mut SyncOutput, second: SyncOutput, forced: &[String]) {
    for c in forced {
        first.synced.remove(c);
        first.emptied.remove(c);
        first.errors.remove(c);
        first.unhooked.remove(c);
    }
    first.transfers.retain(|t| !forced.contains(&t.collection));
    first.conflict_items.extend(second.conflict_items);
    first.synced.extend(second.synced);
    first.transfers.extend(second.transfers);
    first.unhooked.extend(second.unhooked);
    first.emptied.extend(second.emptied);
    first.errors.extend(second.errors);
    first.unattributed.extend(second.unattributed);
}

/// The transient failure of a run, if any (see [`run_with`], step 6).
fn transient(
    sync: &SyncConfig,
    ran: &Ran,
    out: &SyncOutput,
    collections: &BTreeMap<String, CollState>,
) -> Option<String> {
    match &ran.outcome {
        Outcome::SpawnFailed(msg) => return Some(msg.clone()),
        Outcome::Stopped => return Some(SYNC_STOPPED.into()),
        Outcome::TimedOut => {
            return Some(format!(
                "{} sync timed out after {} s",
                sync.command, sync.timeout_secs
            ));
        }
        Outcome::Exited(st) if killed(&ran.outcome).is_some() => {
            return Some(format!("{} sync was killed ({st})", sync.command));
        }
        Outcome::Exited(_) => {}
    }
    if let Some(line) = out.unattributed.first() {
        return Some(line.clone());
    }
    if let Outcome::Exited(st) = &ran.outcome
        && failed_unexplained(&ran.outcome, collections)
    {
        return Some(format!("{} sync exited with {st}", sync.command));
    }
    if let Some((c, msg)) = collections.iter().find_map(|(c, s)| match s {
        CollState::Error { message } => Some((c, message)),
        _ => None,
    }) {
        return Some(format!("{c}: {msg}"));
    }
    None
}

/// Step 3: rolls Prepared entries forward. For a stuck entry, every write whose file does
/// not hold its `after` (it holds the `before`, or a third version) becomes a `Journal`
/// conflict (the vdir keeps the file as it is), and the entry is abandoned. Writes already
/// applied stay. Entries that cannot be read or have an invalid path are left stuck. The new
/// conflict ids go to `out`.
///
/// False, having written nothing, when `hold_queue` is set once the lock is held: the lock
/// may have been waited for (another process held it) while the caller began shutting down.
fn recover_and_park(
    cfg: &Config,
    writer: &Writer,
    state: &Path,
    now: DateTime<Utc>,
    hold_queue: &AtomicBool,
    out: &mut RunReport,
) -> io::Result<bool> {
    let vdir = &cfg.vdir;
    let lock = VdirLock::exclusive(state)?;
    if hold_queue.load(Ordering::SeqCst) {
        return Ok(false);
    }
    let journal = Journal::open(state)?;
    let report = recover_locked_as(vdir, &journal, cfg.storage.format)?;
    let mut ids = Vec::new();
    if report.stuck.is_empty() {
        // Nothing stuck: apply what was queued while no sync held the lock.
        out.drained.extend(drain_into(
            cfg,
            writer,
            &lock,
            now,
            hold_queue,
            &mut out.warnings,
        ));
        return Ok(true);
    }
    let conflicts = ConflictStore::open_as(state, cfg.storage.format)?;
    for (id, _reason) in &report.stuck {
        let Ok(Some(e)) = journal.get(id) else {
            continue;
        };
        if e.stage != Stage::Prepared || &e.id != id {
            continue;
        }
        let Some(files) = e
            .writes
            .iter()
            .map(|w| safe_path(vdir, &w.path))
            .collect::<Option<Vec<PathBuf>>>()
        else {
            continue;
        };
        for (w, file) in e.writes.iter().zip(files) {
            let current = match fs::read(&file) {
                Ok(b) => Some(b),
                Err(err) if err.kind() == io::ErrorKind::NotFound => None,
                Err(err) => return Err(err),
            };
            let holds =
                |want: &Option<String>| current.as_deref() == want.as_ref().map(String::as_bytes);
            // An applied write stays. One not applied (the file still holds `before`) is
            // recorded too, so abandoning the entry drops none of its writes unseen.
            if holds(&w.after) {
                continue;
            }
            let current = current.map(|b| String::from_utf8_lossy(&b).into_owned());
            let uid = [&w.after, &w.before, &current]
                .into_iter()
                .flatten()
                .find_map(|text| uid_of(text, &file).ok())
                .or_else(|| e.uids.first().cloned())
                .unwrap_or_default();
            let collection = Path::new(&w.path)
                .parent()
                .and_then(Path::to_str)
                .unwrap_or_default()
                .to_string();
            let c = conflicts.record_for(
                NewConflict {
                    uid,
                    collection,
                    path: w.path.clone(),
                    kind: ConflictKind::Journal,
                    held: false,
                    vdir_holds: Side::Remote,
                    local: w.after.clone(),
                    remote: current,
                },
                now,
                id,
            )?;
            ids.push(c.id);
        }
        journal.set_stage(id, Stage::Abandoned)?;
    }
    out.new_conflicts.extend(ids);
    Ok(true)
}

/// Drains the write queue under `held`, unless `hold_queue` is set (see
/// [`RunOptions::hold_queue`]). An error (a stuck journal, an unreadable queue) is a warning,
/// never a failed run; the items stay queued.
fn drain_into(
    cfg: &Config,
    writer: &Writer,
    held: &VdirLock,
    now: DateTime<Utc>,
    hold_queue: &AtomicBool,
    warnings: &mut Vec<String>,
) -> Vec<Drained> {
    if hold_queue.load(Ordering::SeqCst) {
        return Vec::new();
    }
    let ctx = Ctx {
        now,
        request: None,
        config: cfg,
    };
    match writer.with_lock(held).drain(&ctx) {
        Ok(d) => d,
        Err(e) => {
            warnings.push(format!("queued edits were not applied: {e}"));
            Vec::new()
        }
    }
}

/// `vdir/rel` when `rel` is a plain relative path inside the vdir.
fn safe_path(vdir: &Path, rel: &str) -> Option<PathBuf> {
    let p = Path::new(rel);
    let ok = !rel.is_empty()
        && p.components()
            .all(|c| matches!(c, std::path::Component::Normal(_)));
    ok.then(|| vdir.join(p))
}

/// Runs `<command> metasync <pair>`; returns its failure, if any.
fn metasync(vds: &Vdirsyncer, c: &dyn Control) -> Result<Option<String>, SyncError> {
    let sync = vds.sync;
    let ran = vds.metasync(c)?;
    // The first `error:`/`critical:` line (progress lines like `Metasyncing …` come first),
    // else the first non-empty line.
    let message = || {
        let lines = || ran.stderr.lines().map(str::trim).filter(|l| !l.is_empty());
        lines()
            .find_map(|l| {
                l.strip_prefix("error: ")
                    .or_else(|| l.strip_prefix("critical: "))
            })
            .or_else(|| lines().next())
            .map(|l| l.trim().to_string())
    };
    Ok(match &ran.outcome {
        Outcome::Exited(st) if st.success() => None,
        Outcome::Exited(st) => {
            Some(message().unwrap_or_else(|| format!("metasync exited with {st}")))
        }
        Outcome::TimedOut => Some(format!("metasync timed out after {} s", sync.timeout_secs)),
        Outcome::Stopped => Some("metasync stopped".into()),
        Outcome::SpawnFailed(msg) => Some(msg.clone()),
    })
}

/// Keeps `sync/running.json` for the pass that created it, and removes it on drop.
struct RunningGuard {
    state: PathBuf,
    rec: Running,
    /// A child of this pass was killed on request.
    stopped: bool,
}

impl RunningGuard {
    /// Records the pass of the run begun at `started`, with no child yet.
    fn start(state: &Path, started: DateTime<Utc>) -> io::Result<RunningGuard> {
        let g = RunningGuard {
            state: state.to_path_buf(),
            rec: Running {
                runner_pid: std::process::id(),
                runner_start: running::process_start(std::process::id()),
                child_pgid: None,
                child_start: None,
                started,
            },
            stopped: false,
        };
        g.save()?;
        Ok(g)
    }

    fn set_child(&mut self, pgid: Option<u32>) -> io::Result<()> {
        self.rec.child_pgid = pgid;
        self.rec.child_start = pgid.and_then(running::process_start);
        self.save()
    }

    /// Written whole through a rename, so a reader never sees half a record.
    fn save(&self) -> io::Result<()> {
        let path = running_path(&self.state);
        let tmp = path.with_extension("json.tmp");
        fs::write(
            &tmp,
            serde_json::to_vec_pretty(&self.rec).map_err(io::Error::other)?,
        )?;
        fs::rename(&tmp, &path)
    }
}

impl Drop for RunningGuard {
    fn drop(&mut self) {
        let _ = remove_if_exists(&running_path(&self.state));
    }
}

fn remove_if_exists(p: &Path) -> io::Result<()> {
    match fs::remove_file(p) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}
