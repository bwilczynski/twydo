//! Shared fixtures: a vdir of synthetic tasks in a tempdir.
#![allow(dead_code)]

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use serde_json::Value;
use twydo_core::edit::{Change, NewTask, Op};
use twydo_core::remind::Delivery;
use twydo_daemon::client::{Client, ClientError, Notification};
use twydo_daemon::protocol::events::Event;
use twydo_daemon::protocol::methods::{
    BasedOn, HelloParams, Instance, SubmitParams, UndoParams, WriteResult,
};
use twydo_daemon::protocol::rpc::{ErrorData, ErrorKind};
use twydo_daemon::protocol::wire::{WireSnapshot, WireTask};
use twydo_daemon::server::notifier::Sink;
use twydo_daemon::server::schedule::Clock;
use twydo_daemon::server::{Daemon, DaemonHandle, DaemonOptions, TestPoint};

use twydo_core::config::{Config, Group, ListPrefs, Sort, SortField, SyncConfig};
use twydo_core::vdir;
use twydo_core::views::Snapshot;

const POINT_BOUND: Duration = Duration::from_secs(10);

/// Test points at which the daemon's threads wait while armed.
#[derive(Default)]
pub struct Points {
    state: Mutex<(HashSet<String>, HashSet<String>)>,
    cv: Condvar,
}

impl Points {
    /// Never poisoned for the daemon's sake: a panic in its threads would hang the teardown of
    /// a test that is already failing.
    fn lock(&self) -> MutexGuard<'_, (HashSet<String>, HashSet<String>)> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn hook(self: &Arc<Self>) -> TestPoint {
        let points = Arc::clone(self);
        Arc::new(move |name: &str| {
            let mut g = points.lock();
            if !g.0.contains(name) {
                return;
            }
            g.1.insert(name.to_string());
            points.cv.notify_all();
            // Bounded, so a failing test cannot hold the daemon's teardown.
            drop(
                points
                    .cv
                    .wait_timeout_while(g, POINT_BOUND, |g| g.0.contains(name))
                    .unwrap_or_else(PoisonError::into_inner),
            );
        })
    }

    pub fn arm(&self, name: &str) {
        let mut g = self.lock();
        g.0.insert(name.to_string());
        g.1.remove(name);
    }

    pub fn release(&self, name: &str) {
        self.lock().0.remove(name);
        self.cv.notify_all();
    }

    pub fn wait(&self, name: &str) {
        let timed_out = self
            .cv
            .wait_timeout_while(self.lock(), POINT_BOUND, |g| !g.1.contains(name))
            .unwrap_or_else(PoisonError::into_inner)
            .1
            .timed_out();
        assert!(!timed_out, "never reached {name}");
    }
}

pub struct Fixture {
    tmp: tempfile::TempDir,
}

/// A synthetic VTODO resource.
pub fn todo_ics(uid: &str, summary: &str, parent: Option<&str>) -> String {
    let related = parent
        .map(|p| format!("RELATED-TO;RELTYPE=PARENT:{p}\r\n"))
        .unwrap_or_default();
    format!(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//synthetic//EN\r\nBEGIN:VTODO\r\nUID:{uid}\r\n\
         SUMMARY:{summary}\r\n{related}END:VTODO\r\nEND:VCALENDAR\r\n"
    )
}

impl Fixture {
    /// Tasks as `(collection, uid, summary, parent uid)`.
    pub fn new(tasks: &[(&str, &str, &str, Option<&str>)]) -> Fixture {
        let fx = Fixture {
            tmp: tempfile::tempdir().unwrap(),
        };
        fs::create_dir_all(fx.vdir()).unwrap();
        for (collection, uid, summary, parent) in tasks {
            fx.write(
                &format!("{collection}/{uid}.ics"),
                &todo_ics(uid, summary, *parent),
            );
        }
        fx
    }

    pub fn vdir(&self) -> PathBuf {
        self.tmp.path().join("vdir")
    }

    /// The instance identity a client of this fixture's daemon presents.
    pub fn instance(&self) -> Instance {
        Instance {
            config: self.tmp.path().join("config.toml"),
            vdir: Some(self.vdir()),
        }
    }

    pub fn config(&self) -> Config {
        let mut c = Config::with_vdir(self.vdir());
        c.state_dir = Some(self.tmp.path().join("state"));
        c
    }

    /// [`Fixture::config`] with `[sync]` whose command is a fake vdirsyncer running `body`
    /// (see [`fake_vdirsyncer`]); metasync off.
    pub fn with_sync(&self, body: &str) -> Config {
        let fake = fake_vdirsyncer(self.tmp.path(), body);
        let mut c = self.config();
        c.sync = Some(SyncConfig {
            command: fake.to_str().unwrap().to_string(),
            metasync: false,
            ..SyncConfig::default()
        });
        // As after a first sync: the generated vdirsyncer config exists and no discovery is
        // pending, so tests see only the discoveries they ask for.
        let state = twydo_core::store::bind_vdir_state(&c.state_dir(), &c.vdir).unwrap();
        twydo_core::sync::vdirsyncer::ensure(&c, c.sync.as_ref().unwrap(), &state).unwrap();
        let _ = fs::remove_file(state.join("sync/rediscover"));
        c
    }

    /// The per-vdir state directory.
    pub fn state(&self) -> PathBuf {
        twydo_core::store::bind_vdir_state(&self.config().state_dir(), &self.vdir()).unwrap()
    }

    pub fn snapshot(&self) -> Snapshot {
        Snapshot::new(vdir::load(&self.vdir()).unwrap(), self.config())
    }

    /// Writes the open task `uid` titled `summary` at `rel`, due at the floating local time
    /// `due` (`YYYYMMDDTHHMMSS`) with the automatic alert at the due time (as 2Do writes it).
    pub fn write_reminder(&self, rel: &str, uid: &str, summary: &str, due: &str) {
        self.write(
            rel,
            &format!(
                "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//synthetic//EN\r\nBEGIN:VTODO\r\n\
                 UID:{uid}\r\nSUMMARY:{summary}\r\nDUE:{due}\r\nBEGIN:VALARM\r\n\
                 ACTION:DISPLAY\r\nTRIGGER;RELATED=END:PT0S\r\nEND:VALARM\r\n\
                 END:VTODO\r\nEND:VCALENDAR\r\n"
            ),
        );
    }

    /// Write `text` at `rel` (relative to the vdir), as a change from outside.
    pub fn write(&self, rel: &str, text: &str) {
        let p = self.vdir().join(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, text).unwrap();
    }

    /// The text at `rel` (relative to the vdir).
    pub fn read(&self, rel: &str) -> String {
        fs::read_to_string(self.vdir().join(rel)).unwrap()
    }

    pub fn remove(&self, rel: &str) {
        fs::remove_file(self.vdir().join(rel)).unwrap();
    }
}

/// Writes `dir/fake-vdirsyncer`, an executable `sh` script running `body` (`$1` is `sync`,
/// `discover` or `metasync`), and waits until it can be executed. A script written while
/// another test thread forks can briefly fail with "Text file busy" (ETXTBSY): the forked
/// child holds a copy of the write descriptor until it execs. The script answers `__probe`
/// by exiting at once, so probing has no side effects.
pub fn fake_vdirsyncer(dir: &Path, body: &str) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let path = dir.join("fake-vdirsyncer");
    fs::write(
        &path,
        format!("#!/bin/sh\n[ \"$1\" = __probe ] && exit 0\n{body}\n"),
    )
    .unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        match std::process::Command::new(&path).arg("__probe").status() {
            Ok(st) => {
                assert!(st.success(), "probe of {} failed", path.display());
                return path;
            }
            Err(e) if e.raw_os_error() == Some(26) && Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(e) => panic!("cannot run {}: {e}", path.display()),
        }
    }
}

/// A clock the test moves. [`FakeClock::advance`] moves it past the later of itself and the
/// real clock, so edits (stamped by the real clock) are never in its future.
pub struct FakeClock {
    pub now: Mutex<DateTime<Utc>>,
}

impl FakeClock {
    pub fn new() -> Arc<FakeClock> {
        Arc::new(FakeClock {
            now: Mutex::new(Utc::now()),
        })
    }

    pub fn advance(&self, d: Duration) {
        let mut g = self.now.lock().unwrap();
        *g = (*g).max(Utc::now()) + chrono::Duration::from_std(d).unwrap();
    }
}

impl FakeClock {
    /// A clock standing at exactly `at` (reminder tests need fixed dates).
    pub fn at(at: DateTime<Utc>) -> Arc<FakeClock> {
        Arc::new(FakeClock {
            now: Mutex::new(at),
        })
    }

    /// Moves the clock to exactly `at`, backwards included.
    pub fn set(&self, at: DateTime<Utc>) {
        *self.now.lock().unwrap() = at;
    }
}

/// A notification sink that records what it was asked to deliver; fails while `fail` is set.
#[derive(Default)]
pub struct RecordingSink {
    pub got: Mutex<Vec<Delivery>>,
    pub fail: AtomicBool,
    /// Fails (only) the delivery with this key while set.
    pub fail_key: Mutex<Option<String>>,
    /// The next delivery panics (once).
    pub panic_once: AtomicBool,
}

impl Sink for RecordingSink {
    fn deliver(&self, d: &Delivery) -> Result<(), String> {
        if self.panic_once.swap(false, Ordering::SeqCst) {
            panic!("sink panic");
        }
        if self.fail.load(Ordering::SeqCst)
            || self.fail_key.lock().unwrap().as_deref() == Some(d.key.as_str())
        {
            return Err("boom".to_string());
        }
        self.got.lock().unwrap().push(d.clone());
        Ok(())
    }
}

impl Clock for FakeClock {
    fn now(&self) -> DateTime<Utc> {
        *self.now.lock().unwrap()
    }
}

/// The next event matching `pred` (others are skipped), within `limit`.
pub fn wait_event(c: &Client, limit: Duration, pred: impl Fn(&Event) -> bool) -> Event {
    let deadline = Instant::now() + limit;
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        match c.notifications().recv_timeout(left) {
            Ok(Notification::Event(ev)) if pred(&ev.event) => return ev.event,
            Ok(_) => {}
            Err(e) => panic!("no matching event within {limit:?}: {e}"),
        }
    }
}

/// A configuration with every table set (synthetic values).
pub fn full_config() -> Config {
    let mut c = Config::with_vdir(PathBuf::from("/synthetic/vdir"));
    c.timezone = Some("Europe/Berlin".into());
    c.week_start = chrono::Weekday::Sun;
    c.work_days = vec![chrono::Weekday::Mon, chrono::Weekday::Wed];
    c.morning_time = chrono::NaiveTime::from_hms_opt(7, 30, 0).unwrap();
    c.default_list = Some("inbox".into());
    c.lists.insert(
        "inbox".into(),
        ListPrefs {
            archived: true,
            hidden: true,
            show_in_all: false,
            show_in_today: false,
            show_in_done: false,
            sort: Sort {
                field: SortField::Title,
                descending: true,
            },
        },
    );
    c.groups = vec![Group {
        name: "Synthetic group".into(),
        lists: vec!["inbox".into()],
    }];
    c.state_dir = Some(PathBuf::from("/synthetic/state"));
    c.sync = Some(SyncConfig {
        url: "https://dav.example.test/alice/".into(),
        username: "alice".into(),
        password_command: vec!["pass".into(), "show".into(), "twydo/caldav".into()],
        ca_file: Some(PathBuf::from("/synthetic/ca.pem")),
        ..SyncConfig::default()
    });
    c
}

/// A daemon on a socket of its own. Unix socket paths are limited to about 104 bytes, so the
/// socket lives in a short directory under `/tmp`, not in the (long) fixture tempdir. The
/// socket's parent directory (`s`) is left to the daemon to create.
pub struct TestDaemon {
    handle: Option<DaemonHandle>,
    socket: PathBuf,
    instance: Instance,
    vdir: PathBuf,
    _dir: tempfile::TempDir,
}

/// The daemon refuses a socket directory that is not private, so this one is made 0700.
pub fn short_socket_dir() -> tempfile::TempDir {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::Builder::new()
        .prefix("td")
        .tempdir_in("/tmp")
        .unwrap();
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
    dir
}

impl TestDaemon {
    /// Starts and waits until the daemon is ready.
    pub fn start(fx: &Fixture) -> TestDaemon {
        Self::start_with(fx, |_| {})
    }

    pub fn start_with(fx: &Fixture, f: impl FnOnce(&mut DaemonOptions)) -> TestDaemon {
        let td = Self::start_unready(fx, f);
        assert!(td.handle().wait_ready(Duration::from_secs(10)), "not ready");
        td
    }

    /// Starts with configuration `cfg` (for `fx`'s vdir) and waits until ready.
    pub fn start_cfg(fx: &Fixture, cfg: Config, f: impl FnOnce(&mut DaemonOptions)) -> TestDaemon {
        let td = Self::start_unready_cfg(fx, cfg, f);
        assert!(td.handle().wait_ready(Duration::from_secs(10)), "not ready");
        td
    }

    /// Starts with configuration `cfg` and the scheduler on, its clock `clock`; waits until
    /// ready. The scheduler posts its startup sync at once.
    pub fn start_scheduled(fx: &Fixture, cfg: Config, clock: Arc<FakeClock>) -> TestDaemon {
        Self::start_scheduled_with(fx, cfg, clock, |_| {})
    }

    pub fn start_scheduled_with(
        fx: &Fixture,
        cfg: Config,
        clock: Arc<FakeClock>,
        f: impl FnOnce(&mut DaemonOptions),
    ) -> TestDaemon {
        Self::start_cfg(fx, cfg, |o| {
            o.schedule = true;
            o.clock = clock;
            f(o);
        })
    }

    /// Starts without waiting for startup to finish.
    pub fn start_unready(fx: &Fixture, f: impl FnOnce(&mut DaemonOptions)) -> TestDaemon {
        Self::start_unready_cfg(fx, fx.config(), f)
    }

    pub fn start_unready_cfg(
        fx: &Fixture,
        cfg: Config,
        f: impl FnOnce(&mut DaemonOptions),
    ) -> TestDaemon {
        let dir = short_socket_dir();
        let socket = dir.path().join("s").join("tdo.sock");
        let mut opts = DaemonOptions::new(socket.clone());
        // No test runs the scheduler unless it asks to (`start_scheduled`).
        opts.schedule = false;
        f(&mut opts);
        let instance = fx.instance();
        let handle = Daemon::start(cfg, instance.clone(), opts).expect("start");
        TestDaemon {
            handle: Some(handle),
            socket,
            instance,
            vdir: fx.vdir(),
            _dir: dir,
        }
    }

    /// Writes `text` at `rel` in the vdir (a change from outside) and reloads as the watcher
    /// will; returns the revision.
    pub fn touch_outside(&self, rel: &str, text: &str) -> u64 {
        let p = self.vdir.join(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, text).unwrap();
        self.handle()
            .reload_for_test(twydo_daemon::protocol::events::Cause::Outside)
            .unwrap()
    }

    pub fn handle(&self) -> &DaemonHandle {
        self.handle.as_ref().unwrap()
    }

    pub fn socket(&self) -> &Path {
        &self.socket
    }

    pub fn hello_params(&self) -> HelloParams {
        HelloParams {
            client: "test".into(),
            version: "0".into(),
            protocol: twydo_daemon::PROTOCOL,
            session: None,
            instance: self.instance.clone(),
        }
    }

    /// A client that has said hello.
    pub fn client(&self) -> Client {
        Client::connect(&self.socket, self.hello_params())
            .expect("hello")
            .0
    }

    /// A client that has said hello asking to resume `session`.
    pub fn client_resuming(&self, session: &str) -> Client {
        let mut p = self.hello_params();
        p.session = Some(session.to_string());
        Client::connect(&self.socket, p).expect("hello").0
    }

    pub fn vdir(&self) -> &Path {
        &self.vdir
    }

    /// A client that has not said hello.
    pub fn raw(&self) -> Client {
        Client::connect_raw(&self.socket).expect("connect")
    }
}

pub fn kind(e: &ClientError) -> ErrorKind {
    err_data(e).kind
}

pub fn err_data(e: &ClientError) -> ErrorData {
    match e {
        ClientError::Rpc(r) => r.data.clone().expect("error data"),
        other => panic!("not an rpc error: {other:?}"),
    }
}

pub fn code(e: &ClientError) -> i64 {
    match e {
        ClientError::Rpc(r) => r.code,
        other => panic!("not an rpc error: {other:?}"),
    }
}

pub fn empty() -> Value {
    serde_json::json!({})
}

// ---- writes ----

/// The latest snapshot.
pub fn snapshot(c: &Client) -> WireSnapshot {
    c.call("snapshot.get", empty()).unwrap()
}

/// The task `uid` in `snap`.
pub fn task<'a>(snap: &'a WireSnapshot, uid: &str) -> &'a WireTask {
    snap.tasks
        .iter()
        .find(|t| t.task.uid == uid)
        .unwrap_or_else(|| panic!("no task {uid}"))
}

/// The snapshot `c` sees now, as `based_on`.
pub fn based(c: &Client) -> BasedOn {
    BasedOn {
        epoch: c.epoch().expect("hello"),
        revision: snapshot(c).revision,
    }
}

/// Submits `op` based on the current revision, with a fresh request id.
pub fn submit(c: &Client, op: Op) -> Result<WriteResult, ClientError> {
    let b = based(c);
    submit_at(c, b, &c.next_request_id(), op)
}

pub fn submit_at(
    c: &Client,
    based_on: BasedOn,
    request_id: &str,
    op: Op,
) -> Result<WriteResult, ClientError> {
    c.call(
        "op.submit",
        SubmitParams {
            session: c.session().expect("hello"),
            request_id: request_id.to_string(),
            based_on,
            op,
        },
    )
}

pub fn undo(c: &Client) -> Result<WriteResult, ClientError> {
    undo_with(c, &c.next_request_id())
}

pub fn undo_with(c: &Client, request_id: &str) -> Result<WriteResult, ClientError> {
    c.call(
        "op.undo",
        UndoParams {
            session: c.session().expect("hello"),
            request_id: request_id.to_string(),
        },
    )
}

pub fn redo(c: &Client) -> Result<WriteResult, ClientError> {
    c.call(
        "op.redo",
        UndoParams {
            session: c.session().expect("hello"),
            request_id: c.next_request_id(),
        },
    )
}

pub fn create(title: &str) -> Op {
    Op::Create(NewTask::plain("inbox", title))
}

pub fn edit_title(uid: &str, title: &str) -> Op {
    Op::Edit {
        uid: uid.into(),
        changes: vec![Change::Summary(title.into())],
    }
}

/// How many `.ics` files in the vdir have SUMMARY `title`.
pub fn count_titled(td: &TestDaemon, title: &str) -> usize {
    let want = format!("SUMMARY:{title}");
    let mut n = 0;
    for col in fs::read_dir(td.vdir()).unwrap() {
        let col = col.unwrap().path();
        if !col.is_dir() {
            continue;
        }
        for f in fs::read_dir(&col).unwrap() {
            let f = f.unwrap().path();
            if f.extension().is_some_and(|e| e == "ics")
                && fs::read_to_string(&f)
                    .unwrap()
                    .lines()
                    .any(|l| l.trim_end() == want)
            {
                n += 1;
            }
        }
    }
    n
}

/// A parent with three open children in a synthetic list.
pub mod project {
    pub const P: &str = "p";
    pub const P1: &str = "p1";
    pub const P2: &str = "p2";
    pub const P3: &str = "p3";
    pub const LIST: &str = "list1";

    pub fn fixture() -> super::Fixture {
        super::Fixture::new(&[
            (LIST, P, "Synthetic parent", None),
            (LIST, P1, "Synthetic first child", Some(P)),
            (LIST, P2, "Synthetic second child", Some(P)),
            (LIST, P3, "Synthetic third child", Some(P)),
        ])
    }
}

/// Queues `op` as an earlier owner of the vdir did while an outside holder kept its lock:
/// plans it on `snap` and pushes it, applying nothing.
pub fn queue_op(
    cfg: &Config,
    snap: &Snapshot,
    op: &Op,
    label: &str,
    request: Option<twydo_core::store::journal::RequestRef>,
    now: DateTime<Utc>,
) -> twydo_core::store::queue::Item {
    use twydo_core::store::queue::Kind;
    use twydo_core::store::{Ctx, Fence, Writer};
    let writer = Writer::open(cfg).unwrap();
    let mut prepared = writer.plan(snap, op, now).unwrap();
    prepared.entry.request = request.clone();
    let ctx = Ctx {
        now,
        request,
        config: cfg,
    };
    let kind = Kind::Op {
        op: op.clone(),
        prepared,
    };
    writer
        .enqueue(kind, label, "daemon", Fence::Now, &ctx)
        .unwrap()
}
