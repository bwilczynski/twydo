//! The scheduler (daemon spec §8): the startup sync, the periodic sync, the batched sync after
//! edits, and catching up after the machine slept. One thread decides with [`next`] and posts
//! background syncs to the job runner, which skips them while switched off or backing off.
//!
//! The thread never waits longer than [`MAX_WAIT`] and re-reads the clock on every wake, so a
//! laptop that wakes from sleep syncs within that time. After such a sleep a [`CatchUp`] ends
//! the backoff that earlier failures left and retries quickly: the network is often not up yet
//! when the first sync runs. Every wake of the thread also asks for a queue drain
//! when items wait and no long job holds the lane: a drain that gave up because another process
//! held the vdir ([`twydo_core::store::WriteError::Busy`]) has no other later trigger.

use std::sync::{Arc, Condvar, Mutex, Weak};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use twydo_core::sync::batch::{self, Due};
use twydo_core::sync::run::{SYNC_STOPPED, end_backoff};
use twydo_core::sync::status::SyncStatus;
use twydo_core::sync::switch;

use super::Shared;
use super::notifier::is_wake;
use crate::protocol::sync::SyncReason;

/// The longest the scheduler waits before it looks at the clock again.
pub const MAX_WAIT: Duration = Duration::from_secs(5);

/// How long to wait after `batch::due` failed before trying again.
const ERROR_WAIT: Duration = Duration::from_secs(5);

/// The pauses before each retry of a sync that fails after the machine woke, counted from the
/// end of the failed one. After the last retry the runner's own backoff applies.
const WAKE_RETRIES: [chrono::Duration; 3] = [
    chrono::Duration::seconds(5),
    chrono::Duration::seconds(10),
    chrono::Duration::seconds(20),
];

/// A sync that ran longer than this gets no quick retry.
const QUICK_RETRY_MAX_RUN: chrono::Duration = chrono::Duration::seconds(120);

/// The scheduler's idea of now; tests replace it.
pub trait Clock: Send + Sync {
    fn now(&self) -> DateTime<Utc>;
}

/// The real clock.
pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> DateTime<Utc> {
        Utc::now()
    }
}

/// What the scheduler remembers between wakes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SchedState {
    /// The startup sync has not been posted yet.
    pub startup_pending: bool,
    /// When the periodic sync is next due.
    pub next_periodic: DateTime<Utc>,
}

/// What the scheduler does next.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Next {
    Sync(SyncReason),
    Wait(DateTime<Utc>),
}

/// The rule: the startup sync first, then a due batch, then the periodic sync; otherwise wait
/// for the earlier of the periodic sync and the batch deadline.
pub fn next(s: &SchedState, batch: Due, now: DateTime<Utc>) -> Next {
    if s.startup_pending {
        return Next::Sync(SyncReason::Startup);
    }
    if batch == Due::Now {
        return Next::Sync(SyncReason::Batch);
    }
    if now >= s.next_periodic {
        return Next::Sync(SyncReason::Periodic);
    }
    match batch {
        Due::At(t) => Next::Wait(t.min(s.next_periodic)),
        _ => Next::Wait(s.next_periodic),
    }
}

/// Syncing after the machine woke, whatever backoff there was, until a sync succeeds, the user
/// stops one, or [`WAKE_RETRIES`] is used up.
#[derive(Debug, Clone, PartialEq, Eq)]
struct CatchUp {
    retries: usize,
    /// When to post the next sync; `None` while a posted one has not ended.
    due: Option<DateTime<Utc>>,
    /// The last sync result taken into account.
    seen: Outcome,
}

/// What tells one sync result in the status from the next. Ending the backoff changes neither
/// field.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Outcome {
    last_attempt: Option<DateTime<Utc>>,
    last_error: Option<String>,
}

impl Outcome {
    fn of(status: &SyncStatus) -> Outcome {
        Outcome {
            last_attempt: status.last_attempt,
            last_error: status.last_error.clone(),
        }
    }
}

impl CatchUp {
    fn new(status: &SyncStatus, now: DateTime<Utc>) -> CatchUp {
        CatchUp {
            retries: 0,
            due: Some(now),
            seen: Outcome::of(status),
        }
    }

    /// Takes in the `status` as it is now; `None` when there is nothing left to do. Any sync
    /// counts, also one the user ran or one that began before the sleep. `took` is how long ago
    /// the last one began.
    fn observe(
        mut self,
        status: &SyncStatus,
        now: DateTime<Utc>,
        took: chrono::Duration,
    ) -> Option<CatchUp> {
        // The clock may have stepped back since the time was set: never wait longer than the
        // pause itself.
        let pause = match self.retries {
            0 => chrono::Duration::zero(),
            n => WAKE_RETRIES[n - 1],
        };
        self.due = self.due.map(|at| at.min(later(now, pause)));
        let outcome = Outcome::of(status);
        if outcome == self.seen {
            return Some(self);
        }
        if matches!(outcome.last_error.as_deref(), None | Some(SYNC_STOPPED)) {
            return None;
        }
        self.seen = outcome;
        if self.due.is_none() {
            if took > QUICK_RETRY_MAX_RUN {
                return None;
            }
            self.due = Some(later(now, *WAKE_RETRIES.get(self.retries)?));
            self.retries += 1;
        }
        Some(self)
    }
}

/// Moves `catch_up` on. When its sync is due, ends the backoff and makes the periodic sync due
/// (a due batch still goes first and covers it).
fn advance(
    core: &Core,
    shared: &Shared,
    catch_up: CatchUp,
    now: DateTime<Utc>,
) -> std::io::Result<Option<CatchUp>> {
    if shared.cfg.sync.is_none() || switch::is_off(&shared.cfg)? {
        return Ok(None);
    }
    let observe = |c: CatchUp, status: &SyncStatus| {
        // The status is stamped by the real clock, not the scheduler's.
        let took = status
            .last_attempt
            .map_or(chrono::Duration::zero(), |t| Utc::now() - t);
        c.observe(status, now, took)
    };
    let Some(catch_up) = observe(catch_up, &SyncStatus::load(&shared.state_dir)?) else {
        return Ok(None);
    };
    if catch_up.due.is_none_or(|at| now < at) {
        return Ok(Some(catch_up));
    }
    // A sync may have ended since the status was read: decide again under the run lock.
    let wanted = |status: &SyncStatus| observe(catch_up.clone(), status).is_some();
    let Some(status) = end_backoff(&shared.cfg, wanted)? else {
        // A sync still runs (it may have begun before the sleep): its end pokes.
        return Ok(Some(catch_up));
    };
    let Some(mut catch_up) = observe(catch_up, &status) else {
        return Ok(None);
    };
    catch_up.due = None;
    core.inner.lock().unwrap().state.next_periodic = now;
    Ok(Some(catch_up))
}

/// `now` plus `d`; an overflow means no deadline (the end of time).
fn later(now: DateTime<Utc>, d: chrono::Duration) -> DateTime<Utc> {
    now.checked_add_signed(d)
        .unwrap_or(DateTime::<Utc>::MAX_UTC)
}

struct Inner {
    state: SchedState,
    poked: bool,
    stopped: bool,
}

struct Core {
    inner: Mutex<Inner>,
    cv: Condvar,
    clock: Arc<dyn Clock>,
    periodic: chrono::Duration,
}

impl Core {
    /// Posts a background sync for `reason` and moves the periodic sync `periodic` past now.
    fn post(&self, shared: &Shared, reason: SyncReason) {
        shared.runner.background_sync(reason);
        let now = self.clock.now();
        let mut g = self.inner.lock().unwrap();
        g.state.next_periodic = later(now, self.periodic);
    }
}

/// The scheduler thread and its controls.
pub struct Scheduler {
    core: Arc<Core>,
    shared: Weak<Shared>,
    handle: Mutex<Option<JoinHandle<()>>>,
}

impl Scheduler {
    /// Starts the thread. The startup sync is posted at once.
    pub fn start(shared: Weak<Shared>, clock: Arc<dyn Clock>, periodic: Duration) -> Scheduler {
        let periodic = chrono::Duration::from_std(periodic).unwrap_or(chrono::Duration::MAX);
        let now = clock.now();
        let core = Arc::new(Core {
            inner: Mutex::new(Inner {
                state: SchedState {
                    startup_pending: true,
                    next_periodic: later(now, periodic),
                },
                poked: false,
                stopped: false,
            }),
            cv: Condvar::new(),
            clock,
            periodic,
        });
        let handle = {
            let core = Arc::clone(&core);
            let shared = shared.clone();
            std::thread::spawn(move || run(&core, &shared))
        };
        Scheduler {
            core,
            shared,
            handle: Mutex::new(Some(handle)),
        }
    }

    /// Wakes the thread to decide again (after a write, at the end of a sync).
    pub fn poke(&self) {
        let mut g = self.core.inner.lock().unwrap();
        g.poked = true;
        self.core.cv.notify_all();
    }

    /// Posts a background sync for `reason` now.
    pub fn sync_now(&self, reason: SyncReason) {
        if self.core.inner.lock().unwrap().stopped {
            return;
        }
        if let Some(shared) = self.shared.upgrade() {
            self.core.post(&shared, reason);
        }
        self.poke();
    }

    /// The scheduler's now.
    pub fn now(&self) -> DateTime<Utc> {
        self.core.clock.now()
    }

    /// Stops the thread and waits for it. Idempotent.
    pub fn stop(&self) {
        {
            let mut g = self.core.inner.lock().unwrap();
            g.stopped = true;
            self.core.cv.notify_all();
        }
        if let Some(h) = self.handle.lock().unwrap().take() {
            let _ = h.join();
        }
    }
}

fn run(core: &Core, shared: &Weak<Shared>) {
    let mut last: Option<(DateTime<Utc>, Instant)> = None;
    let mut catch_up: Option<CatchUp> = None;
    loop {
        let wait = {
            let Some(shared) = shared.upgrade() else {
                return;
            };
            if shared.is_stopping() {
                return;
            }
            // A drain that gave up on a busy vdir is retried here.
            if shared.lane.current_long().is_none() && shared.queue_has_items() {
                shared.request_drain();
            }
            let now = core.clock.now();
            let woke = last
                .is_some_and(|(prev, at)| is_wake(now.signed_duration_since(prev), at.elapsed()));
            last = Some((now, Instant::now()));
            let moved = if woke {
                SyncStatus::load(&shared.state_dir).map(|s| Some(CatchUp::new(&s, now)))
            } else {
                Ok(catch_up.take())
            }
            .and_then(|c| c.map_or(Ok(None), |c| advance(core, &shared, c, now)));
            catch_up = moved.unwrap_or_else(|e| {
                eprintln!("tdo daemon: cannot retry the sync after a wake: {e}");
                None
            });
            let retry_at = catch_up.as_ref().and_then(|c| c.due).filter(|at| *at > now);
            match batch::due(&shared.cfg, now) {
                Err(e) => {
                    eprintln!("tdo daemon: cannot tell whether a sync is due: {e}");
                    ERROR_WAIT
                }
                Ok(due) => {
                    let state = core.inner.lock().unwrap().state;
                    match next(&state, due, now) {
                        Next::Sync(reason) => {
                            core.post(&shared, reason);
                            core.inner.lock().unwrap().state.startup_pending = false;
                            // The sync's end pokes; until then there is nothing to decide.
                            MAX_WAIT
                        }
                        Next::Wait(t) => (retry_at.map_or(t, |r| r.min(t)) - now)
                            .to_std()
                            .unwrap_or_default()
                            .min(MAX_WAIT),
                    }
                }
            }
        };
        let g = core.inner.lock().unwrap();
        let (mut g, _) = core
            .cv
            .wait_timeout_while(g, wait, |i| !i.poked && !i.stopped)
            .unwrap();
        if g.stopped {
            return;
        }
        g.poked = false;
    }
}

impl Shared {
    /// Wakes the scheduler, if it runs.
    pub fn poke_scheduler(&self) {
        self.poke_notifier();
        if let Some(s) = self.scheduler.lock().unwrap().as_ref() {
            s.poke();
        }
    }

    /// Posts a background sync for `reason` now, if the scheduler runs.
    pub fn sync_now(&self, reason: SyncReason) {
        if let Some(s) = self.scheduler.lock().unwrap().as_ref() {
            s.sync_now(reason);
        }
    }

    /// Starts the scheduler unless the daemon is stopping (checked under the slot's lock,
    /// which teardown takes after stop is set, so a scheduler never starts after teardown
    /// looked).
    pub(super) fn start_scheduler(self: &Arc<Self>, clock: Arc<dyn Clock>, periodic: Duration) {
        let mut slot = self.scheduler.lock().unwrap();
        if self.is_stopping() || slot.is_some() {
            return;
        }
        *slot = Some(Scheduler::start(Arc::downgrade(self), clock, periodic));
    }

    /// Stops the scheduler (teardown, before the runner is closed).
    pub(super) fn stop_scheduler(&self) {
        let s = self.scheduler.lock().unwrap().take();
        if let Some(s) = s {
            s.stop();
        }
    }

    /// What follows switching automatic sync on: a background sync at once when edits are
    /// unsynced (or when that cannot be told).
    pub fn after_switch_on(self: &Arc<Self>) {
        let Some(now) = self.scheduler.lock().unwrap().as_ref().map(Scheduler::now) else {
            return;
        };
        if !matches!(batch::due(&self.cfg, now), Ok(Due::Nothing)) {
            self.sync_now(SyncReason::SwitchOn);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn t(secs: i64) -> DateTime<Utc> {
        Utc.timestamp_opt(1_800_000_000 + secs, 0).unwrap()
    }

    fn state(startup_pending: bool, next_periodic: i64) -> SchedState {
        SchedState {
            startup_pending,
            next_periodic: t(next_periodic),
        }
    }

    fn status(attempt: i64, error: Option<&str>) -> SyncStatus {
        SyncStatus {
            last_attempt: Some(t(attempt)),
            last_error: error.map(str::to_string),
            ..SyncStatus::default()
        }
    }

    fn catch_up(retries: usize, due: Option<i64>) -> CatchUp {
        CatchUp {
            retries,
            due: due.map(t),
            seen: Outcome::of(&status(-100, Some("no network"))),
        }
    }

    const SHORT: chrono::Duration = chrono::Duration::seconds(2);

    #[test]
    fn a_failed_sync_after_a_wake_is_retried_with_growing_pauses_then_given_up() {
        let failed = status(1, Some("no network"));
        let after = |retries| catch_up(retries, None).observe(&failed, t(3), SHORT);
        for (retries, at) in [(0, 8), (1, 13), (2, 23)] {
            let c = after(retries).unwrap();
            assert_eq!((c.retries, c.due), (retries + 1, Some(t(at))));
        }
        assert_eq!(after(3), None);
    }

    #[test]
    fn a_successful_or_stopped_sync_ends_the_catching_up() {
        for due in [None, Some(8)] {
            for error in [None, Some(SYNC_STOPPED)] {
                let s = status(1, error);
                assert_eq!(catch_up(1, due).observe(&s, t(3), SHORT), None);
            }
        }
    }

    #[test]
    fn a_failure_of_another_sync_leaves_the_due_one_due() {
        let c = catch_up(1, Some(6)).observe(&status(1, Some("no network")), t(3), SHORT);
        let c = c.unwrap();
        assert_eq!((c.retries, c.due), (1, Some(t(6))));
    }

    #[test]
    fn a_long_failed_sync_gets_no_quick_retry() {
        let failed = status(1, Some("sync timed out"));
        let long = chrono::Duration::seconds(300);
        assert_eq!(catch_up(0, None).observe(&failed, t(301), long), None);
    }

    #[test]
    fn a_clock_stepped_back_does_not_stretch_the_pause() {
        let same = status(-100, Some("no network"));
        let c = catch_up(1, Some(5)).observe(&same, t(-3600), SHORT);
        assert_eq!(c.unwrap().due, Some(t(-3595)));
    }

    #[test]
    fn startup_comes_first() {
        assert_eq!(
            next(&state(true, 0), Due::Now, t(10)),
            Next::Sync(SyncReason::Startup)
        );
    }

    #[test]
    fn a_due_batch_comes_before_the_periodic_sync() {
        assert_eq!(
            next(&state(false, 0), Due::Now, t(10)),
            Next::Sync(SyncReason::Batch)
        );
    }

    #[test]
    fn periodic_when_due() {
        assert_eq!(
            next(&state(false, 60), Due::Nothing, t(60)),
            Next::Sync(SyncReason::Periodic)
        );
        assert_eq!(
            next(&state(false, 60), Due::At(t(100)), t(61)),
            Next::Sync(SyncReason::Periodic)
        );
    }

    #[test]
    fn waits_for_the_earlier_of_periodic_and_the_batch_deadline() {
        assert_eq!(
            next(&state(false, 60), Due::At(t(30)), t(10)),
            Next::Wait(t(30))
        );
        assert_eq!(
            next(&state(false, 60), Due::At(t(90)), t(10)),
            Next::Wait(t(60))
        );
    }

    #[test]
    fn nothing_due_waits_for_periodic() {
        assert_eq!(
            next(&state(false, 60), Due::Nothing, t(10)),
            Next::Wait(t(60))
        );
    }
}
