//! The TUI's link to the daemon: one thread that owns the connection. The loop sends it
//! [`Command`]s and receives [`Update`]s, so nothing on the UI thread blocks on a socket.
//!
//! The thread connects (starting the daemon on demand), subscribes to events and fetches the
//! snapshot and status. It re-fetches the snapshot after `data.changed` (unless it already
//! holds that revision), after `missed` and after its own writes, and the status and
//! conflict list after `status.changed`. After a lost connection it reconnects with backoff
//! (250 ms doubling to 2 s), resuming its session, and resends the write that was in flight
//! with the same request id. Long jobs (a sync, list actions) never block the thread: they
//! are started, remembered, and reported when `job.finished` arrives (or `job.get` says so;
//! it is asked every 5 s and after a reconnect).

mod restore;

use std::collections::HashMap;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, TryIter, TryRecvError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::Serialize;
use twydo_core::edit::Op;
use twydo_core::filters::Change as FilterChange;
use twydo_core::lists::{ListRequest, ListResult, ListState};
use twydo_core::sync::report::is_missing;
use twydo_core::views::Snapshot;
use twydo_daemon::client::{Caller, Client, ClientError, Notification};
use twydo_daemon::protocol::admin::{
    ConflictList, ConflictsResolveParams, ResolveResult, WireKeep,
};
use twydo_daemon::protocol::events::{Cause, Event};
use twydo_daemon::protocol::filters::{
    FilterCreateParams, FilterDeleteParams, FilterReorderParams, FilterUpdateParams, FiltersResult,
};
use twydo_daemon::protocol::jobs::{
    JobGetParams, JobResult, JobStarted, JobState, JobView, forgot_message,
};
use twydo_daemon::protocol::lists::{
    ListArchiveParams, ListCreateParams, ListDeleteParams, ListExportParams, ListForgetParams,
    ListPreviewDeleteParams, ListReconcileParams, ListReorderParams, ListUpdateParams,
    PendingListOp, WireListState, color_hex,
};
use twydo_daemon::protocol::methods::{
    AckParams, BasedOn, HelloResult, StatusView, SubscribeResult, SyncView, WriteOutcome,
};
use twydo_daemon::protocol::rpc::{ErrorKind as RpcKind, METHOD_NOT_FOUND};
use twydo_daemon::protocol::sync::{
    SyncOutcome, SyncResult, SyncRunParams, SyncSetAutoParams, SyncSetAutoResult,
};
use twydo_daemon::protocol::wire::{WireSnapshot, from_wire};

use crate::app::{
    BackupAnswer, BackupAsk, ClientSync, ListAction, ListCompletion, NotSaved, RestoreCall,
    RestoreEnd, SYNC_DONE, Written, missing_lists,
};
use crate::client::{self, ConnectError, Target};
use crate::write;
use crate::write::Request;

const CLIENT: &str = "tdo-tui";
/// How long a call from the link thread may take.
const CALL: Duration = Duration::from_secs(5);
/// How long a call waits for a daemon that is still starting.
const STARTUP_WAIT: Duration = Duration::from_secs(30);
/// How often an unfinished job is asked about when no event arrives.
const JOB_POLL: Duration = Duration::from_secs(5);
/// How often the thread looks at the command queue and the events.
const TICK: Duration = Duration::from_millis(20);
const BACKOFF_FIRST: Duration = Duration::from_millis(250);
const BACKOFF_MAX: Duration = Duration::from_secs(2);
/// How long a write the daemon answered `unavailable` waits before it is sent again.
const BUSY_RETRY: Duration = Duration::from_millis(200);
/// How many times in a row such a write is sent again before the refusal is reported (about
/// 5 s: the loop waits 8 s for the answer).
const BUSY_RETRIES: u32 = 25;

/// The text of a call that timed out.
pub const NO_ANSWER: &str =
    "daemon did not answer; the save may still apply — check before retrying";

/// A write the loop asks for: the request and the snapshot revision it was planned against.
#[derive(Debug, Clone, PartialEq)]
pub struct WriteRequest {
    pub request: Request,
    pub based_on: BasedOn,
}

// Messages are sent one at a time; boxing the large variants would only add noise.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone)]
pub enum Command {
    /// A write; `seq` is chosen by the sender and echoed by [`Update::Written`], so a late
    /// reply is never taken for the answer to a newer write.
    Write {
        seq: u64,
        write: WriteRequest,
    },
    Sync {
        force_delete: Vec<String>,
        discover: bool,
    },
    SetAuto(bool),
    Resolve {
        id: String,
        keep: WireKeep,
    },
    Forget {
        name: String,
        collection: String,
    },
    List(ListAction),
    /// Change the saved filters.
    Filter(FilterChange),
    /// A question of the backups panel, echoed with its number by [`Update::Backups`].
    Backups(u64, BackupAsk),
    /// Restore from a backup, or take that back; one at a time.
    Restore(RestoreCall),
    /// Acknowledge refusals that were shown (`refusals.ack`).
    Ack(Vec<String>),
    Quit,
}

#[allow(clippy::large_enum_variant)]
#[derive(Debug)]
pub enum Update {
    /// Connected (again); `restarted` when the daemon is not the one seen before.
    Connected {
        epoch: String,
        restarted: bool,
    },
    /// Not connected: `daemon not running: ...; retrying`.
    Down(String),
    Snapshot {
        /// The epoch and revision of `snapshot`: what a write planned on it is `based_on`.
        based_on: BasedOn,
        snapshot: Snapshot,
        cause: Cause,
        uids: Vec<String>,
    },
    Status(ClientSync),
    /// The reply to [`Command::Write`]: the message, or why nothing was written.
    Written {
        seq: u64,
        result: Result<String, String>,
        /// The task it leaves, and the queued item's id when it waits behind a running sync:
        /// its pending row comes later, and a refusal names the id.
        written: Written,
        /// The UID of the clone the write makes, queued or not.
        cloned: Option<String>,
    },
    /// A sync ended with something to say ([`sync_message`]), or the answer to `SetAuto` or `Resolve`.
    SyncDone(String),
    Forgot(String),
    /// The answer to [`Command::Filter`]; a snapshot with the change came first.
    FilterDone {
        change: FilterChange,
        result: Result<(), NotSaved>,
    },
    ListDone(ListCompletion),
    /// The answer to [`Command::Backups`].
    Backups(u64, Result<BackupAnswer, String>),
    /// How a [`Command::Restore`] goes.
    Restore(RestoreEnd),
}

/// How the link connects: `None` for no session yet, else the one to resume.
pub type Connector =
    Box<dyn FnMut(Option<String>) -> Result<(Client, HelloResult), ConnectError> + Send>;

pub struct Link {
    tx: Sender<Command>,
    rx: Receiver<Update>,
    caller: Arc<Mutex<Option<Caller>>>,
    based_on: Arc<Mutex<Option<BasedOn>>>,
}

impl Link {
    /// Starts the thread; it connects on its own (starting the daemon when none runs).
    pub fn start(target: Target) -> Link {
        Link::start_with(Box::new(move |session| {
            client::connect(&target, CLIENT, session)
        }))
    }

    /// [`Link::start`] with another way to connect (tests).
    pub fn start_with(connect: Connector) -> Link {
        let (tx, cmd_rx) = mpsc::channel();
        let (up_tx, rx) = mpsc::channel();
        let caller = Arc::new(Mutex::new(None));
        let based_on = Arc::new(Mutex::new(None));
        let thread = Thread {
            connect,
            cmds: cmd_rx,
            ups: up_tx,
            caller: Arc::clone(&caller),
            based_on: Arc::clone(&based_on),
            session: None,
            epoch: None,
            inflight: None,
            retry_at: None,
            acks: Vec::new(),
            jobs: HashMap::new(),
            restore: None,
            lookups: restore::Lookups::default(),
            down: None,
        };
        std::thread::Builder::new()
            .name("tdo-link".into())
            .spawn(move || thread.run())
            .expect("spawn the link thread");
        Link {
            tx,
            rx,
            caller,
            based_on,
        }
    }

    /// A link that only delivers `updates`: no thread, no daemon.
    #[cfg(test)]
    pub fn scripted(updates: Vec<Update>) -> Link {
        let (up_tx, rx) = mpsc::channel();
        for update in updates {
            up_tx.send(update).unwrap();
        }
        Link {
            tx: mpsc::channel().0,
            rx,
            caller: Arc::default(),
            based_on: Arc::default(),
        }
    }

    pub fn send(&self, c: Command) {
        let _ = self.tx.send(c);
    }

    pub fn try_updates(&self) -> TryIter<'_, Update> {
        self.rx.try_iter()
    }

    /// The updates, waiting up to `limit` for the next one (tests).
    pub fn next_update(&self, limit: Duration) -> Option<Update> {
        self.rx.recv_timeout(limit).ok()
    }

    /// A handle on the live connection, for blocking reads made on another thread (the
    /// panels); `None` while disconnected.
    pub fn caller(&self) -> Option<Caller> {
        self.caller.lock().unwrap().clone()
    }

    /// [`Link::caller`] as a function that outlives the link value: it follows reconnects.
    pub fn caller_source(&self) -> Arc<dyn Fn() -> Option<Caller> + Send + Sync> {
        let caller = Arc::clone(&self.caller);
        Arc::new(move || caller.lock().unwrap().clone())
    }

    /// The epoch and revision of the last snapshot the link sent.
    pub fn based_on(&self) -> Option<BasedOn> {
        self.based_on.lock().unwrap().clone()
    }
}

impl Drop for Link {
    fn drop(&mut self) {
        let _ = self.tx.send(Command::Quit);
    }
}

/// The status-line message of a finished sync, as `tdo sync` words it: problems, then warnings
/// as `warning: <w>`, joined with ` · `; [`SYNC_DONE`] when there is nothing to say and the
/// run was fine (or did nothing), `sync failed` or `sync stopped` otherwise. What the line
/// already says about `state`, the sync state after the run, is left out; `None` when that
/// was everything.
pub fn sync_message(r: &SyncResult, state: Option<&SyncView>) -> Option<String> {
    let warnings = r.warnings.iter().map(|w| format!("warning: {w}"));
    let parts: Vec<String> = r.problems.iter().cloned().chain(warnings).collect();
    if parts.is_empty() {
        let text = match r.outcome {
            SyncOutcome::Ok | SyncOutcome::Skipped => SYNC_DONE,
            SyncOutcome::Failed => "sync failed",
            SyncOutcome::Stopped | SyncOutcome::Unknown => "sync stopped",
        };
        return Some(text.into());
    }
    let new = not_said(parts, state);
    (!new.is_empty()).then(|| new.join(" · "))
}

/// The `parts` of a sync's report that the status line does not say about `state`, the sync
/// state after the run.
fn not_said(mut parts: Vec<String>, state: Option<&SyncView>) -> Vec<String> {
    parts.retain(|p| !state.is_some_and(|s| line_says(s, p)));
    parts
}

/// Whether the status line's sync part says what `part` of a sync's report does: it names a
/// missing list, or else the last error, and points to `:errors` for the rest.
fn line_says(s: &SyncView, part: &str) -> bool {
    let discovery = part.strip_prefix("warning: ").unwrap_or(part);
    let of_discovery = s.discovery_error.as_deref() == Some(discovery);
    if missing_lists(s).any(|(id, _)| {
        is_missing(part, id) || of_discovery && discovery.ends_with(&format!(" :forget-list {id}"))
    }) {
        return true;
    }
    let Some(error) = part.strip_prefix("sync failed: ") else {
        return false;
    };
    let error = error.lines().next().unwrap_or_default();
    s.last_error.as_deref() == Some(error)
        && (missing_lists(s).next().is_none()
            || error.starts_with("list discovery failed;")
            || missing_lists(s).any(|(id, message)| error == format!("{id}: {message}")))
}

/// A write that was sent and not yet answered.
struct Inflight {
    seq: u64,
    request_id: String,
    write: WriteRequest,
    /// The epoch of the daemon it was first sent to: only that one can undo it.
    epoch: Option<String>,
    /// How many times the daemon answered `unavailable` to this write.
    busy: u32,
}

/// What a started job will report.
enum Job {
    Sync,
    List(ListAction),
    Forget,
    /// A recovery, answered as the write `seq`.
    Recover(u64),
    /// A restore from a backup.
    Restore,
}

/// Why the connection is over.
enum Lost {
    Quit,
    /// The connection failed (or timed out); the message says why.
    Failed(String),
}

struct Thread {
    connect: Connector,
    cmds: Receiver<Command>,
    ups: Sender<Update>,
    caller: Arc<Mutex<Option<Caller>>>,
    based_on: Arc<Mutex<Option<BasedOn>>>,
    session: Option<String>,
    epoch: Option<String>,
    inflight: Option<Inflight>,
    /// When the in-flight write the daemon found busy is sent again.
    retry_at: Option<Instant>,
    jobs: HashMap<String, Job>,
    restore: Option<restore::Pending>,
    /// Whether the daemon can say how the running restore goes.
    lookups: restore::Lookups,
    /// Refusals the loop acknowledged while down; sent after the next connect.
    acks: Vec<String>,
    /// The last `Down` text, so an outage is reported once.
    down: Option<String>,
}

/// What the connection has fetched so far.
struct Held {
    revision: u64,
    status_rev: u64,
    epoch: String,
    /// Task titles by uid, from the last snapshot: they name a stale refusal.
    titles: HashMap<String, String>,
}

impl Thread {
    fn run(mut self) {
        let mut backoff = BACKOFF_FIRST;
        loop {
            match (self.connect)(self.session.clone()) {
                Ok((client, hello)) => {
                    backoff = BACKOFF_FIRST;
                    self.session = Some(hello.session.clone());
                    let restarted = self.epoch.as_ref().is_some_and(|e| *e != hello.epoch);
                    self.epoch = Some(hello.epoch.clone());
                    self.down = None;
                    *self.caller.lock().unwrap() = Some(client.caller());
                    self.send(Update::Connected {
                        epoch: hello.epoch.clone(),
                        restarted,
                    });
                    let lost = self.serve(&client, &hello);
                    *self.caller.lock().unwrap() = None;
                    drop(client);
                    match lost {
                        Lost::Quit => return,
                        Lost::Failed(why) => {
                            self.report_down(format!("daemon not running: {why}; retrying"))
                        }
                    }
                }
                // These will not change by waiting (spec §10.3): say so and stop trying.
                Err(e @ (ConnectError::WrongInstance(_) | ConnectError::TooOld { .. })) => {
                    self.report_down(e.to_string());
                    self.restore_given_up();
                    while self.idle(BACKOFF_MAX) {}
                    return;
                }
                Err(e) => self.report_down(format!("{e}; retrying")),
            }
            if !self.idle(backoff) {
                return;
            }
            backoff = (backoff * 2).min(BACKOFF_MAX);
        }
    }

    fn send(&self, u: Update) {
        let _ = self.ups.send(u);
    }

    fn report_down(&mut self, text: String) {
        if self.down.as_deref() != Some(text.as_str()) {
            self.down = Some(text.clone());
            self.send(Update::Down(text));
        }
    }

    /// Waits `limit` while disconnected, answering what the loop sends so nothing waits for
    /// a daemon that is away. False once told to quit.
    fn idle(&mut self, limit: Duration) -> bool {
        let until = Instant::now() + limit;
        while Instant::now() < until {
            loop {
                match self.cmds.try_recv() {
                    Ok(Command::Quit) | Err(TryRecvError::Disconnected) => return false,
                    Ok(c) => self.refuse_while_down(c),
                    Err(TryRecvError::Empty) => break,
                }
            }
            std::thread::sleep(TICK);
        }
        true
    }

    fn refuse_while_down(&mut self, c: Command) {
        let why = self
            .down
            .clone()
            .unwrap_or_else(|| "daemon not running; retrying".into());
        match c {
            // The write in flight is kept for the next connection; a new one is not taken.
            Command::Write { seq, .. } => self.send(Update::Written {
                seq,
                result: Err(if self.inflight.is_some() {
                    "a previous save is still being sent; try again".into()
                } else {
                    why
                }),
                written: Written::default(),
                cloned: None,
            }),
            Command::Sync { .. } | Command::SetAuto(_) | Command::Resolve { .. } => {
                self.send(Update::SyncDone(why))
            }
            Command::Forget { .. } => {
                self.send(Update::Forgot(format!("list was not removed: {why}")))
            }
            Command::List(action) => self.send(Update::ListDone(ListCompletion {
                action,
                result: Err(why),
                pending: None,
                server_values: None,
            })),
            Command::Filter(change) => self.send(Update::FilterDone {
                change,
                result: Err(why.into()),
            }),
            Command::Ack(ids) => self.acks.extend(ids),
            Command::Backups(n, _) => self.send(Update::Backups(n, Err(why))),
            Command::Restore(_) => self.send(Update::Restore(RestoreEnd::Failed(why))),
            Command::Quit => {}
        }
    }

    /// One connection's life.
    fn serve(&mut self, client: &Client, hello: &HelloResult) -> Lost {
        let caller = client.caller();
        let mut held = Held {
            revision: 0,
            status_rev: 0,
            epoch: hello.epoch.clone(),
            titles: HashMap::new(),
        };
        if let Err(e) = self.start_up(&caller, &mut held) {
            return Lost::Failed(e);
        }
        if let Err(e) = self.send_acks(&caller) {
            return Lost::Failed(e);
        }
        self.retry_at = None;
        if let Some(i) = self.inflight.take() {
            // The connection dropped (or timed out) under this write: ask again with the
            // same request id; the daemon replays an answer it already gave.
            if let Err(lost) = self.write(client, &mut held, i) {
                return lost;
            }
        }
        let mut last_poll = Instant::now();
        loop {
            loop {
                match self.cmds.try_recv() {
                    Ok(Command::Quit) | Err(TryRecvError::Disconnected) => return Lost::Quit,
                    Ok(c) => {
                        if let Err(lost) = self.command(client, &mut held, c) {
                            return lost;
                        }
                    }
                    Err(TryRecvError::Empty) => break,
                }
            }
            if self.retry_at.is_some_and(|at| Instant::now() >= at) {
                self.retry_at = None;
                if let Some(i) = self.inflight.take()
                    && let Err(lost) = self.write(client, &mut held, i)
                {
                    return lost;
                }
            }
            if let Err(lost) = self.restore_due(&caller, &mut held) {
                return lost;
            }
            match client.notifications().recv_timeout(TICK) {
                Ok(n) => {
                    if let Err(e) = self.notification(&caller, &mut held, n) {
                        return Lost::Failed(e);
                    }
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => {
                    return Lost::Failed("the daemon closed the connection".into());
                }
            }
            if !self.jobs.is_empty() && last_poll.elapsed() >= JOB_POLL {
                last_poll = Instant::now();
                if let Err(e) = self.poll_jobs(&caller, &mut held) {
                    return Lost::Failed(e);
                }
            }
        }
    }

    /// Subscribes, then fetches everything and checks the jobs still outstanding.
    fn start_up(&mut self, caller: &Caller, held: &mut Held) -> Result<(), String> {
        let _: SubscribeResult =
            ready(caller, "events.subscribe", &serde_json::json!({})).map_err(|e| e.to_string())?;
        self.fetch_snapshot(caller, held, Cause::Unknown, Vec::new())
            .map_err(|e| e.to_string())?;
        self.fetch_status(caller, held).map_err(|e| e.to_string())?;
        self.poll_jobs(caller, held)
    }

    fn fetch_snapshot(
        &self,
        caller: &Caller,
        held: &mut Held,
        cause: Cause,
        uids: Vec<String>,
    ) -> Result<(), ClientError> {
        let wire: WireSnapshot = ready(caller, "snapshot.get", &serde_json::json!({}))?;
        held.revision = wire.revision;
        let revision = wire.revision;
        let snapshot = from_wire(wire);
        held.titles = snapshot
            .tasks
            .iter()
            .map(|t| (t.uid.clone(), t.summary.clone()))
            .collect();
        let based_on = BasedOn {
            epoch: held.epoch.clone(),
            revision,
        };
        // Held over the send: whoever reads the new revision also finds its update.
        let mut noted = self.based_on.lock().unwrap();
        *noted = Some(based_on.clone());
        self.send(Update::Snapshot {
            based_on,
            snapshot,
            cause,
            uids,
        });
        drop(noted);
        Ok(())
    }

    /// Sends the daemon's status on and returns its sync state.
    fn fetch_status(
        &self,
        caller: &Caller,
        held: &mut Held,
    ) -> Result<Option<SyncView>, ClientError> {
        let status: StatusView = ready(caller, "status.get", &serde_json::json!({}))?;
        let list: ConflictList = ready(caller, "conflicts.list", &serde_json::json!({}))?;
        held.status_rev = status.status_rev;
        self.send(Update::Status(ClientSync::from_status(
            &status,
            list.conflicts,
        )));
        Ok(status.sync)
    }

    fn notification(
        &mut self,
        caller: &Caller,
        held: &mut Held,
        n: Notification,
    ) -> Result<(), String> {
        let broken = |e: ClientError| e.to_string();
        match n {
            Notification::Heartbeat(_) => {}
            Notification::Missed(_) => {
                self.fetch_snapshot(caller, held, Cause::Unknown, Vec::new())
                    .map_err(broken)?;
                self.fetch_status(caller, held).map_err(broken)?;
                self.poll_jobs(caller, held)?;
            }
            Notification::Event(env) => match env.event {
                Event::DataChanged {
                    revision,
                    cause,
                    uids,
                } if revision > held.revision => {
                    self.fetch_snapshot(caller, held, cause, uids)
                        .map_err(broken)?;
                }
                Event::StatusChanged { status_rev } if status_rev > held.status_rev => {
                    self.fetch_status(caller, held).map_err(broken)?;
                }
                Event::JobFinished { job_id, state, .. } => {
                    self.job_ended(caller, held, &job_id, state);
                }
                _ => {}
            },
        }
        Ok(())
    }

    fn command(&mut self, client: &Client, held: &mut Held, c: Command) -> Result<(), Lost> {
        let caller = &client.caller();
        match c {
            Command::Quit => Err(Lost::Quit),
            Command::Backups(n, ask) => {
                restore::read(self, client.caller(), n, ask);
                Ok(())
            }
            Command::Restore(call) => self.restore(caller, held, call),
            Command::Write { seq, write } => {
                let request_id = caller.next_request_id();
                self.write(
                    client,
                    held,
                    Inflight {
                        seq,
                        request_id,
                        write,
                        epoch: None,
                        busy: 0,
                    },
                )
            }
            Command::Sync {
                force_delete,
                discover,
            } => {
                let id = caller.next_request_id();
                let started = call::<_, JobStarted>(
                    caller,
                    "sync.run",
                    &SyncRunParams {
                        request_id: format!("sync-{id}"),
                        force_delete,
                        discover,
                    },
                );
                self.started(caller, held, started, Job::Sync, Update::SyncDone)
            }
            Command::SetAuto(on) => {
                let params = SyncSetAutoParams {
                    request_id: format!("sync-{}", caller.next_request_id()),
                    on,
                };
                match call::<_, SyncSetAutoResult>(caller, "sync.set_auto", &params) {
                    Ok(r) => self.send(Update::SyncDone(r.message)),
                    Err(e) => self.answer_failed(e, Update::SyncDone)?,
                }
                Ok(())
            }
            Command::Resolve { id, keep } => {
                let params = ConflictsResolveParams {
                    request_id: format!("resolve-{}", caller.next_request_id()),
                    id,
                    keep,
                };
                match call::<_, ResolveResult>(caller, "conflicts.resolve", &params) {
                    Ok(r) => self.send(Update::SyncDone(r.message)),
                    Err(e) => {
                        self.answer_failed(e, |m| Update::SyncDone(format!("resolve failed: {m}")))?
                    }
                }
                Ok(())
            }
            Command::Forget { name, collection } => {
                let params = ListForgetParams {
                    request_id: format!("forget-{}", caller.next_request_id()),
                    name,
                    collection,
                };
                let started = call::<_, JobStarted>(caller, "lists.forget", &params);
                self.started(caller, held, started, Job::Forget, |m| {
                    Update::Forgot(format!("list was not removed: {m}"))
                })
            }
            Command::Filter(change) => {
                let (method, params) = filter_call(&change);
                let done = |change, result| Update::FilterDone { change, result };
                let unsure = |why| NotSaved { why, unsure: true };
                match call::<_, FiltersResult>(caller, method, &params) {
                    Ok(_) => {
                        let fetched = self.fetch_snapshot(caller, held, Cause::Config, Vec::new());
                        let result = fetched.as_ref().map_err(|e| {
                            unsure(format!(
                                "saved, but the sidebar could not be refreshed: {e}"
                            ))
                        });
                        self.send(done(change, result.copied()));
                        fetched.map_err(|e| Lost::Failed(e.to_string()))
                    }
                    Err(ClientError::Rpc(e)) if e.code == METHOD_NOT_FOUND => {
                        let why = "the daemon is older than this tdo; run tdo daemon stop";
                        self.send(done(change, Err(why.into())));
                        Ok(())
                    }
                    Err(e) => {
                        let refused = matches!(&e, ClientError::Rpc(r)
                            if r.data.as_ref().is_some_and(|d| d.kind == RpcKind::Invalid));
                        self.answer_failed(e, |why| {
                            let unsure = !refused;
                            done(change, Err(NotSaved { why, unsure }))
                        })
                    }
                }
            }
            Command::List(action) => {
                let rid = format!("lists-{}", caller.next_request_id());
                let (method, params) = list_call(&action, rid);
                let started = call::<_, JobStarted>(caller, method, &params);
                let failed = action.clone();
                self.started(caller, held, started, Job::List(action), move |m| {
                    Update::ListDone(ListCompletion {
                        action: failed.clone(),
                        result: Err(m),
                        pending: None,
                        server_values: None,
                    })
                })
            }
            Command::Ack(ids) => {
                let params = AckParams {
                    request_id: caller.next_request_id(),
                    ids,
                };
                match call::<_, serde_json::Value>(caller, "refusals.ack", &params) {
                    Err(e) if is_connection(&e) => {
                        self.acks.extend(params.ids);
                        Err(Lost::Failed(e.to_string()))
                    }
                    _ => Ok(()),
                }
            }
        }
    }

    /// A call that failed on an answer: an error the daemon gave is the reply; a lost
    /// connection ends this one.
    fn answer_failed(
        &self,
        e: ClientError,
        reply: impl FnOnce(String) -> Update,
    ) -> Result<(), Lost> {
        match e {
            ClientError::Rpc(e) => {
                self.send(reply(e.message));
                Ok(())
            }
            // The daemon's reply made no sense: an answer, not a lost connection.
            ClientError::Decode(m) => {
                self.send(reply(m));
                Ok(())
            }
            ClientError::TimedOut(_) => {
                self.send(reply(NO_ANSWER.into()));
                Err(Lost::Failed(NO_ANSWER.into()))
            }
            e => {
                self.send(reply("daemon connection lost; try again".into()));
                Err(Lost::Failed(e.to_string()))
            }
        }
    }

    /// Remembers the job a call started, or reports why it did not; checks it once at
    /// once, in case its event came first.
    fn started(
        &mut self,
        caller: &Caller,
        held: &mut Held,
        started: Result<JobStarted, ClientError>,
        job: Job,
        failed: impl FnOnce(String) -> Update,
    ) -> Result<(), Lost> {
        match started {
            Ok(s) => {
                self.jobs.insert(s.job_id.clone(), job);
                self.check_job(caller, held, &s.job_id)
                    .map_err(Lost::Failed)
            }
            Err(e) => self.answer_failed(e, failed),
        }
    }

    /// Sends a write and reports the answer, tied to the write by `seq`. Whenever no answer
    /// arrived (the connection dropped, or the call timed out and the link reconnects) the
    /// write stays in flight and is sent again, with the same request id, after the next
    /// connect.
    fn write(&mut self, client: &Client, held: &mut Held, mut i: Inflight) -> Result<(), Lost> {
        let caller = &client.caller();
        let seq = i.seq;
        let session = caller.session().unwrap_or_default();
        if let Request::Recover { backup, to } = &i.write.request {
            let params = write::recover_params(&session, &i.request_id, backup, to);
            return match call::<_, JobStarted>(caller, "lists.recover", &params) {
                Ok(s) => {
                    self.jobs.insert(s.job_id.clone(), Job::Recover(seq));
                    self.check_job(caller, held, &s.job_id)
                        .map_err(Lost::Failed)
                }
                Err(e) => self.write_failed(i, e, held),
            };
        }
        let first = i.epoch.get_or_insert_with(|| held.epoch.clone());
        let no_undo = *first != held.epoch;
        let sent = write::submit(
            caller,
            &session,
            &i.write.based_on,
            &i.write.request,
            &i.request_id,
            CALL,
        );
        match sent {
            Ok(r) => {
                // The daemon publishes the change (`data.changed`, cause `op`, with the uids)
                // before it answers, so the event is already waiting: take it first, and it
                // brings the snapshot with its cause and uids. When it did not come (or not
                // yet), fetch the snapshot here as `Cause::Op` with no uids, so an own write
                // never looks like a change from outside; the later event for the same
                // revision is then skipped as a duplicate. The answer follows the snapshot,
                // so a loop that shows the result has the data it refers to.
                let fetched = self.take_waiting(client, held).and_then(|()| {
                    if r.revision > held.revision {
                        self.fetch_snapshot(caller, held, Cause::Op, Vec::new())
                            .map_err(|e| e.to_string())
                    } else {
                        Ok(())
                    }
                });
                let cloned = matches!(i.write.request, Request::Apply(Op::Clone { .. }));
                self.send(Update::Written {
                    seq,
                    result: Ok(crate::write::result_text(&r)),
                    written: Written {
                        // A daemon that names no task still names what it created.
                        task: r.task.or_else(|| r.created.clone()),
                        notices: r.notices,
                        queued: (r.outcome == WriteOutcome::Queued).then_some(r.op_id),
                        no_undo,
                        moved: r.bulk.map_or_else(Vec::new, |b| {
                            b.moved.into_iter().map(|m| (m.from, m.uid)).collect()
                        }),
                    },
                    cloned: r.created.filter(|_| cloned).map(|c| c.uid),
                });
                fetched.map_err(Lost::Failed)
            }
            Err(e) => self.write_failed(i, e, held),
        }
    }

    /// A write call that failed: an answer of the daemon (an error, or a reply that does not
    /// parse) is reported; anything else (a lost connection, a timeout) keeps the write in
    /// flight and ends this connection.
    fn write_failed(&mut self, mut i: Inflight, e: ClientError, held: &Held) -> Result<(), Lost> {
        match e {
            // "Still being applied" or "starting" is no final answer: the write stays in
            // flight and goes out again, with the same request id, shortly.
            ClientError::Rpc(ref r)
                if r.data.as_ref().map(|d| d.kind) == Some(RpcKind::Unavailable)
                    && i.busy < BUSY_RETRIES =>
            {
                i.busy += 1;
                self.inflight = Some(i);
                self.retry_at = Some(Instant::now() + BUSY_RETRY);
                Ok(())
            }
            ClientError::Rpc(e) => {
                self.send(Update::Written {
                    seq: i.seq,
                    result: Err(write::refused(&i.write.request, &e, |uid| {
                        held.titles.get(uid).cloned()
                    })),
                    written: Written::default(),
                    cloned: None,
                });
                Ok(())
            }
            ClientError::Decode(m) => {
                self.send(Update::Written {
                    seq: i.seq,
                    result: Err(m),
                    written: Written::default(),
                    cloned: None,
                });
                Ok(())
            }
            e => {
                let seq = i.seq;
                self.inflight = Some(i);
                Err(Lost::Failed(match e {
                    ClientError::TimedOut(_) => {
                        // Unblock the loop now; the write is sent again after the reconnect
                        // and a later answer for this seq is ignored there.
                        self.send(Update::Written {
                            seq,
                            result: Err(NO_ANSWER.to_string()),
                            written: Written::default(),
                            cloned: None,
                        });
                        NO_ANSWER.to_string()
                    }
                    e => e.to_string(),
                }))
            }
        }
    }

    /// Handles the notifications that are already waiting.
    fn take_waiting(&mut self, client: &Client, held: &mut Held) -> Result<(), String> {
        while let Ok(n) = client.notifications().try_recv() {
            self.notification(&client.caller(), held, n)?;
        }
        Ok(())
    }

    /// Sends the acknowledgements kept while down.
    fn send_acks(&mut self, caller: &Caller) -> Result<(), String> {
        if self.acks.is_empty() {
            return Ok(());
        }
        let params = AckParams {
            request_id: caller.next_request_id(),
            ids: std::mem::take(&mut self.acks),
        };
        match call::<_, serde_json::Value>(caller, "refusals.ack", &params) {
            Err(e) if is_connection(&e) => {
                self.acks = params.ids;
                Err(e.to_string())
            }
            _ => Ok(()),
        }
    }

    fn poll_jobs(&mut self, caller: &Caller, held: &mut Held) -> Result<(), String> {
        let ids: Vec<String> = self.jobs.keys().cloned().collect();
        for id in ids {
            self.check_job(caller, held, &id)?;
        }
        Ok(())
    }

    /// Asks `job.get`; an answer from the daemon that is not a job (it forgot it) ends the
    /// job as lost.
    fn check_job(&mut self, caller: &Caller, held: &mut Held, id: &str) -> Result<(), String> {
        let got: Result<JobView, ClientError> = call(
            caller,
            "job.get",
            &JobGetParams {
                job_id: Some(id.to_string()),
                request_id: None,
            },
        );
        let restore = matches!(self.jobs.get(id), Some(Job::Restore));
        if restore && got.is_ok() {
            self.lookups = restore::Lookups::default();
        }
        let e = match got {
            Ok(v) => {
                if v.state.is_final() {
                    self.job_ended(caller, held, id, v.state);
                }
                return Ok(());
            }
            Err(e) => e,
        };
        let kind = match &e {
            ClientError::Rpc(e) => e.data.as_ref().map(|d| d.kind),
            _ => None,
        };
        // Only the lookup failed: the restore goes on, and its end may still be told.
        if restore && kind != Some(RpcKind::NotFound) {
            if self.lookups.given_up(Instant::now()) {
                let state = JobState::Failed {
                    kind: RpcKind::NotFound,
                    message: e.to_string(),
                };
                self.job_ended(caller, held, id, state);
                return Ok(());
            }
            return match e {
                ClientError::Rpc(_) => Ok(()),
                e => Err(e.to_string()),
            };
        }
        match e {
            ClientError::Rpc(_) if kind == Some(RpcKind::Unavailable) => Ok(()),
            ClientError::Rpc(e) => {
                let state = JobState::Failed {
                    kind: kind.unwrap_or(RpcKind::Internal),
                    message: e.message,
                };
                self.job_ended(caller, held, id, state);
                Ok(())
            }
            e => Err(e.to_string()),
        }
    }

    /// Reports the end of job `id`, once.
    fn job_ended(&mut self, caller: &Caller, held: &mut Held, id: &str, state: JobState) {
        let Some(job) = self.jobs.remove(id) else {
            return;
        };
        let problem = |state: &JobState| match state {
            JobState::Failed { message, .. } => message.clone(),
            _ => "the daemon stopped before the job ended".into(),
        };
        match job {
            Job::Sync => {
                let message = match state {
                    JobState::Finished {
                        result: JobResult::Sync(r),
                    } => {
                        // The status of this run may still wait behind the answer that it
                        // ended, and an older one could hide what this run found.
                        let state = self.fetch_status(caller, held).ok().flatten();
                        sync_message(&r, state.as_ref())
                    }
                    other => Some(problem(&other)),
                };
                if let Some(message) = message {
                    self.send(Update::SyncDone(message));
                }
            }
            Job::Forget => self.send(Update::Forgot(match state {
                JobState::Finished {
                    result:
                        JobResult::Forgot {
                            backup, name, sync, ..
                        },
                } => {
                    // Not the daemon's `message`, which has all problems of the sync.
                    let mut parts = vec![forgot_message(&name, &backup)];
                    if let Some(r) = sync {
                        let state = self.fetch_status(caller, held).ok().flatten();
                        parts.extend(not_said(r.problems, state.as_ref()));
                    }
                    parts.join(" · ")
                }
                other => format!("list was not removed: {}", problem(&other)),
            })),
            Job::Recover(seq) => self.send(Update::Written {
                seq,
                result: write::recover_outcome(state),
                written: Written::default(),
                cloned: None,
            }),
            Job::Restore => self.send(Update::Restore(restore::ended(state))),
            Job::List(action) => {
                let reorder = matches!(action, ListAction::Reorder { .. });
                let mut result = match &state {
                    JobState::Finished { .. } | JobState::Failed { .. } => list_result(state),
                    _ if reorder => {
                        Err("list order save interrupted; the sidebar shows what was saved".into())
                    }
                    _ => list_result(state),
                };
                if reorder
                    && let Err(e) = self.fetch_snapshot(caller, held, Cause::Unknown, Vec::new())
                {
                    // The sidebar may still show the old order: say so rather than report
                    // the save alone.
                    let said = match result {
                        Ok(_) => "List order saved".to_string(),
                        Err(m) => m,
                    };
                    result = Err(format!("{said}; the sidebar could not be refreshed: {e}"));
                }
                let (pending, server_values) = pending_list(caller);
                self.send(Update::ListDone(ListCompletion {
                    action,
                    result,
                    pending,
                    server_values,
                }));
            }
        }
    }
}

/// The result a list job's final state stands for.
fn list_result(state: JobState) -> Result<ListResult, String> {
    match state {
        JobState::Finished { result } => match result {
            JobResult::ListSaved { operation, state } => Ok(ListResult::Saved {
                operation,
                state: ListState::try_from(state)?,
            }),
            JobResult::ListsReordered { written, states } => Ok(ListResult::Reordered {
                written: written as usize,
                states: states
                    .into_iter()
                    .map(ListState::try_from)
                    .collect::<Result<_, _>>()?,
            }),
            JobResult::DeletePreview(p) => Ok(ListResult::DeletePreview(p.into())),
            JobResult::Exported {
                backup,
                destination,
            } => Ok(ListResult::Exported {
                backup,
                destination,
            }),
            JobResult::ListDeleted {
                operation,
                collection,
                name,
                backup,
            } => Ok(ListResult::Deleted {
                operation,
                collection,
                name,
                backup,
                // The daemon does not report the local copy's id; the TUI does not show it.
                retired: String::new(),
            }),
            _ => Err("the daemon answered with something unexpected".into()),
        },
        JobState::Failed { message, .. } => Err(message),
        _ => Err("the daemon stopped before the job ended".into()),
    }
}

/// The unfinished list operation, if any: `(operation, collection)` and the server's name
/// and colour when it reported them.
#[allow(clippy::type_complexity)]
fn pending_list(
    caller: &Caller,
) -> (
    Option<(String, String)>,
    Option<crate::listform::ServerValues>,
) {
    let got: Result<Option<PendingListOp>, _> =
        call(caller, "lists.pending", &serde_json::json!({}));
    let Ok(Some(p)) = got else {
        return (None, None);
    };
    let server = crate::app::server_values(&p);
    let pending = p.collection.map(|c| (p.operation, c));
    (pending, server)
}

/// The method and params that make `change`.
fn filter_call(change: &FilterChange) -> (&'static str, serde_json::Value) {
    fn v<T: Serialize>(p: T) -> serde_json::Value {
        serde_json::to_value(p).expect("params serialize")
    }
    match change.clone() {
        FilterChange::Create(filter) => ("filters.create", v(FilterCreateParams { filter })),
        FilterChange::Update { expected, new } => (
            "filters.update",
            v(FilterUpdateParams {
                expected,
                filter: new,
            }),
        ),
        FilterChange::Delete(expected) => ("filters.delete", v(FilterDeleteParams { expected })),
        FilterChange::Reorder { expected, names } => (
            "filters.reorder",
            v(FilterReorderParams { expected, names }),
        ),
    }
}

/// The method and params that start the job `action` stands for.
fn list_call(action: &ListAction, request_id: String) -> (&'static str, serde_json::Value) {
    fn v<T: Serialize>(p: T) -> serde_json::Value {
        serde_json::to_value(p).expect("params serialize")
    }
    match action {
        ListAction::Save(ListRequest::Create { id, name, color }) => (
            "lists.create",
            v(ListCreateParams {
                request_id,
                id: id.clone(),
                name: name.clone(),
                color: color_hex(*color),
            }),
        ),
        ListAction::Save(ListRequest::Edit {
            id,
            name,
            color,
            expected,
        }) => (
            "lists.update",
            v(ListUpdateParams {
                request_id,
                id: id.clone(),
                name: name.clone(),
                color: color.map(color_hex),
                expected: WireListState::from(expected.clone()),
            }),
        ),
        ListAction::Archive { expected, archived } => (
            if *archived {
                "lists.archive"
            } else {
                "lists.unarchive"
            },
            v(ListArchiveParams {
                request_id,
                expected: WireListState::from(expected.clone()),
            }),
        ),
        ListAction::Reorder {
            ids,
            moved,
            expected,
        } => (
            "lists.reorder",
            v(ListReorderParams {
                request_id,
                ids: ids.clone(),
                moved: moved.clone(),
                expected: expected.iter().cloned().map(WireListState::from).collect(),
            }),
        ),
        ListAction::PreviewDelete { id } => (
            "lists.preview_delete",
            v(ListPreviewDeleteParams {
                request_id,
                id: id.clone(),
            }),
        ),
        ListAction::Delete(preview) => (
            "lists.delete",
            v(ListDeleteParams {
                request_id,
                preview: preview.clone().into(),
            }),
        ),
        ListAction::Reconcile {
            operation,
            keep_server,
        } => (
            "lists.reconcile",
            v(ListReconcileParams {
                request_id,
                operation: operation.clone(),
                keep_server: *keep_server,
            }),
        ),
        ListAction::ExportBackup {
            backup,
            destination,
        } => (
            "lists.export",
            v(ListExportParams {
                request_id,
                backup: backup.clone(),
                destination: destination.clone(),
            }),
        ),
    }
}

fn call<P: Serialize, R: serde::de::DeserializeOwned>(
    caller: &Caller,
    method: &str,
    params: &P,
) -> Result<R, ClientError> {
    caller.call_timeout(method, params, CALL)
}

/// [`call`], retried while the daemon says it is still starting.
fn ready<P: Serialize, R: serde::de::DeserializeOwned>(
    caller: &Caller,
    method: &str,
    params: &P,
) -> Result<R, ClientError> {
    client::call_ready(caller, method, params, CALL, STARTUP_WAIT)
}

/// Did the connection fail (rather than the daemon answer with an error)?
fn is_connection(e: &ClientError) -> bool {
    !matches!(e, ClientError::Rpc(_) | ClientError::Decode(_))
}
