//! The settled read behind `tasks.query`: what every confirmed edit left, read from disk, and
//! the reasons an answer is not healthy. Synthetic fixture content.

mod common;

use std::collections::HashSet;
use std::fs;
use std::process::Command;
use std::sync::Arc;
use std::time::{Duration, Instant};

use chrono::Utc;
use common::{
    FakeClock, Fixture, Points, TestDaemon, edit_title, empty, kind, project, queue_op, snapshot,
    submit, task, todo_ics, undo, wait_event,
};
use serde_json::{Value, json};
use twydo_core::config::Config;
use twydo_core::conflicts::{ConflictKind, ConflictStore, NewConflict, Side};
use twydo_core::edit::Op;
use twydo_core::store::fsio::VdirLock;
use twydo_core::store::journal::{Entry, Journal, Stage, Write};
use twydo_core::store::queue::{self, Item, Kind, Queue};
use twydo_core::sync::manifest::Manifest;
use twydo_core::sync::status::{CollState, SyncStatus};
use twydo_core::sync::switch;
use twydo_daemon::client::ClientError;
use twydo_daemon::protocol::admin::{ConflictsResolveParams, ResolveResult, WireKeep};
use twydo_daemon::protocol::events::Event;
use twydo_daemon::protocol::methods::{StatusView, WriteOutcome};
use twydo_daemon::protocol::rpc::ErrorKind;
use twydo_daemon::protocol::sync::SyncReason;
use twydo_daemon::server::DaemonOptions;
use twydo_daemon::server::lane::LongKind;
use twydo_daemon::server::settled::{Settled, problem};

const BOUND: Duration = Duration::from_secs(10);
const QUEUE_READ: &str = "settled: queue read";

fn fx() -> Fixture {
    Fixture::new(&[("inbox", "u1", "One", None), ("inbox", "u2", "Two", None)])
}

/// A daemon that does not watch the vdir, so only its own steps publish, with test points.
fn start(fx: &Fixture) -> (TestDaemon, Arc<Points>) {
    start_cfg(fx, fx.config())
}

fn start_cfg(fx: &Fixture, cfg: Config) -> (TestDaemon, Arc<Points>) {
    let points = Arc::new(Points::default());
    let hook = points.hook();
    let td = TestDaemon::start_cfg(fx, cfg, |o| {
        o.watch = false;
        o.test_point = Some(hook);
    });
    (td, points)
}

/// A daemon whose drainer waits at its test point until this is dropped, so a planted item stays
/// queued. Without it, the drain the daemon asks for just after it is ready can apply the item
/// before the test reads.
struct Held {
    td: TestDaemon,
    points: Arc<Points>,
}

impl std::ops::Deref for Held {
    type Target = TestDaemon;

    fn deref(&self) -> &TestDaemon {
        &self.td
    }
}

impl Drop for Held {
    /// Before the daemon stops, which waits for its drainer.
    fn drop(&mut self) {
        self.points.release("drain");
    }
}

fn start_held(fx: &Fixture, cfg: Config, f: impl FnOnce(&mut DaemonOptions)) -> Held {
    let points = Arc::new(Points::default());
    points.arm("drain");
    let hook = points.hook();
    let td = TestDaemon::start_cfg(fx, cfg, |o| {
        o.watch = false;
        o.test_point = Some(hook);
        f(o);
    });
    Held { td, points }
}

fn settled(td: &TestDaemon) -> Settled {
    td.handle().settled_for_test()
}

fn healthy(td: &TestDaemon) -> Settled {
    let s = settled(td);
    assert!(s.problems.is_empty(), "{:?}", s.problems);
    s
}

fn title(s: &Settled, uid: &str) -> String {
    let task = s.snap.tasks.iter().find(|t| t.uid == uid);
    task.unwrap_or_else(|| panic!("no task {uid}"))
        .summary
        .clone()
}

fn published_title(td: &TestDaemon, uid: &str) -> String {
    let (_, p) = td.handle().publisher_for_test().current();
    let task = p.snap.tasks.iter().find(|t| t.uid == uid);
    task.unwrap_or_else(|| panic!("no task {uid}"))
        .summary
        .clone()
}

fn uids(ids: &[&str]) -> HashSet<String> {
    ids.iter().map(|s| s.to_string()).collect()
}

fn until(what: &str, ok: impl Fn() -> bool) {
    let deadline = Instant::now() + BOUND;
    while !ok() {
        assert!(Instant::now() < deadline, "{what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Queues `op` behind the daemon's back, as an earlier owner of the vdir left it.
fn plant(fx: &Fixture, op: Op) -> Item {
    queue_op(
        &fx.config(),
        &fx.snapshot(),
        &op,
        "planted",
        None,
        Utc::now(),
    )
}

/// Saves a title edit through the daemon while a shared lock keeps it from being applied.
fn queue_edit(fx: &Fixture, td: &TestDaemon, uid: &str, text: &str) -> VdirLock {
    let c = td.client();
    let lock = VdirLock::shared(&fx.state()).unwrap();
    let r = submit(&c, edit_title(uid, text)).unwrap();
    assert_eq!(r.outcome, WriteOutcome::Queued);
    lock
}

fn entry(stage: Stage) -> Entry {
    Entry {
        bulk: None,
        cut: false,
        notices: Vec::new(),
        format: 1,
        id: "20261101T090000Z-0000beef".into(),
        created: Utc::now(),
        kind: "edit".into(),
        uids: vec!["u2".into()],
        stage,
        inverse_of: None,
        from_queue: None,
        request: None,
        synced: None,
        holds: Vec::new(),
        family: None,
        families: Vec::new(),
        writes: vec![Write {
            path: "inbox/u2.ics".into(),
            before: Some("before".into()),
            after: Some("after".into()),
        }],
        storage: twydo_core::config::StorageFormat::New,
    }
}

fn record_conflict(fx: &Fixture, uid: &str, collection: &str, local: &str, remote: &str) -> String {
    ConflictStore::open(&fx.state())
        .unwrap()
        .record(
            NewConflict {
                uid: uid.into(),
                collection: collection.into(),
                path: format!("{collection}/{uid}.ics"),
                kind: ConflictKind::BothChanged,
                held: false,
                vdir_holds: Side::Local,
                local: Some(local.into()),
                remote: Some(remote.into()),
            },
            Utc::now(),
        )
        .unwrap()
        .id
}

fn save_status(fx: &Fixture, f: impl FnOnce(&mut SyncStatus)) {
    let mut status = SyncStatus::default();
    f(&mut status);
    status.save(&fx.state()).unwrap();
}

fn write_state(fx: &Fixture, rel: &str, text: &str) {
    let path = fx.state().join(rel);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

/// The text of the fixture's configuration file, with `extra` lines.
fn config_toml(fx: &Fixture, extra: &str) -> String {
    format!(
        "vdir = {:?}\nstate_dir = {:?}\n{extra}\n[storage]\nformat = \"new\"\n",
        fx.vdir(),
        fx.config().state_dir(),
    )
}

fn status(td: &TestDaemon) -> StatusView {
    td.client().call("status.get", empty()).unwrap()
}

// ---- healthy, with a change the published snapshot lacks ----

#[test]
fn queued_edit_before_the_overlay() {
    let fx = fx();
    let (td, points) = start(&fx);
    points.arm("overlay");
    points.arm("drain");
    drop(queue_edit(&fx, &td, "u1", "Renamed"));
    points.wait("overlay");
    assert_eq!(published_title(&td, "u1"), "One");
    let s = healthy(&td);
    assert_eq!(title(&s, "u1"), "Renamed");
    assert_eq!(s.pending, uids(&["u1"]));
    points.release("overlay");
    points.release("drain");
}

#[test]
fn cancelled_edit_before_the_overlay() {
    let fx = fx();
    let (td, points) = start(&fx);
    let c = td.client();
    points.arm("drain");
    let lock = VdirLock::shared(&fx.state()).unwrap();
    let r = submit(&c, edit_title("u1", "Renamed")).unwrap();
    assert_eq!(r.outcome, WriteOutcome::Queued);
    until("the edit is never shown", || {
        published_title(&td, "u1") == "Renamed"
    });
    assert!(td.handle().refresher_idle_for_test(BOUND));
    points.arm("overlay");
    undo(&c).unwrap();
    drop(lock);
    points.wait("overlay");
    assert_eq!(published_title(&td, "u1"), "Renamed");
    let s = healthy(&td);
    assert_eq!(title(&s, "u1"), "One");
    assert!(s.pending.is_empty(), "{:?}", s.pending);
    points.release("overlay");
    points.release("drain");
}

#[test]
fn drained_edit_before_its_publish() {
    let fx = fx();
    let (td, points) = start(&fx);
    points.arm("overlay");
    points.arm("drain");
    points.arm("drained");
    drop(queue_edit(&fx, &td, "u1", "Renamed"));
    points.wait("drain");
    points.release("drain");
    points.wait("drained");
    assert!(fx.read("inbox/u1.ics").contains("SUMMARY:Renamed"));
    assert_eq!(published_title(&td, "u1"), "One");
    let s = healthy(&td);
    assert_eq!(title(&s, "u1"), "Renamed");
    assert!(s.pending.is_empty(), "{:?}", s.pending);
    points.release("drained");
    points.release("overlay");
}

#[test]
fn a_configuration_change_does_not_bring_back_a_task_as_it_was_before_a_drained_edit() {
    let fx = fx();
    let (td, points) = start(&fx);
    let c = td.client();
    points.arm("drain");
    let lock = VdirLock::shared(&fx.state()).unwrap();
    let r = submit(&c, edit_title("u1", "Renamed")).unwrap();
    assert_eq!(r.outcome, WriteOutcome::Queued);
    until("the edit is never shown", || {
        published_title(&td, "u1") == "Renamed"
    });
    points.arm("drained");
    drop(lock);
    points.release("drain");
    // In the file and out of the queue, but not loaded again.
    points.wait("drained");
    let mut cfg = td.handle().publisher_for_test().config();
    cfg.week_start = chrono::Weekday::Sun;
    td.handle().publisher_for_test().reconfigure(cfg).unwrap();
    let (_, now) = td.handle().publisher_for_test().current();
    assert_eq!(now.snap.config.week_start, chrono::Weekday::Sun);
    assert_eq!(published_title(&td, "u1"), "Renamed");
    points.release("drained");
}

#[test]
fn conflict_resolved_before_its_reload() {
    let fx = fx();
    let (td, points) = start(&fx);
    let local = fx.read("inbox/u1.ics");
    let remote = todo_ics("u1", "Theirs", None);
    let id = record_conflict(&fx, "u1", "inbox", &local, &remote);
    assert_eq!(healthy(&td).conflicts, uids(&["u1"]));
    points.arm("resolved");
    let c = td.client();
    let resolving = std::thread::spawn(move || {
        c.call::<_, ResolveResult>(
            "conflicts.resolve",
            ConflictsResolveParams {
                request_id: c.next_request_id(),
                id,
                keep: WireKeep::Remote,
            },
        )
        .unwrap();
    });
    points.wait("resolved");
    assert_eq!(published_title(&td, "u1"), "One");
    let s = healthy(&td);
    assert_eq!(title(&s, "u1"), "Theirs");
    assert!(s.conflicts.is_empty(), "{:?}", s.conflicts);
    points.release("resolved");
    resolving.join().unwrap();
}

#[test]
fn undo_during_the_read_is_all_or_nothing() {
    let fx = fx();
    let (td, points) = start(&fx);
    let c = td.client();
    points.arm("drain");
    let lock = VdirLock::shared(&fx.state()).unwrap();
    submit(&c, edit_title("u1", "Renamed")).unwrap();
    drop(lock);
    assert!(td.handle().refresher_idle_for_test(BOUND));
    points.arm(QUEUE_READ);
    std::thread::scope(|scope| {
        let query = scope.spawn(|| healthy(&td));
        points.wait(QUEUE_READ);
        undo(&c).unwrap();
        points.release(QUEUE_READ);
        let s = query.join().unwrap();
        assert_eq!(title(&s, "u1"), "Renamed");
        assert_eq!(s.pending, uids(&["u1"]));
    });
    let s = healthy(&td);
    assert_eq!(title(&s, "u1"), "One");
    assert!(s.pending.is_empty());
    points.release("drain");
}

#[test]
fn a_write_during_a_query_is_applied_in_the_end() {
    let fx = fx();
    let (td, points) = start(&fx);
    let c = td.client();
    points.arm(QUEUE_READ);
    points.arm("drain");
    std::thread::scope(|scope| {
        let query = scope.spawn(|| healthy(&td));
        points.wait(QUEUE_READ);
        let r = submit(&c, edit_title("u1", "Renamed")).unwrap();
        assert_eq!(r.outcome, WriteOutcome::Queued);
        points.release(QUEUE_READ);
        let s = query.join().unwrap();
        assert_eq!(title(&s, "u1"), "One");
        assert!(s.pending.is_empty());
    });
    points.release("drain");
    until("the queued edit is never applied", || {
        fx.read("inbox/u1.ics").contains("SUMMARY:Renamed")
    });
}

// ---- what is pending and in conflict ----

#[test]
fn queued_family_completion_counts_each_task_once() {
    let fx = project::fixture();
    let td = start_held(&fx, fx.config(), |_| {});
    plant(
        &fx,
        Op::Complete {
            uid: project::P.into(),
        },
    );
    let s = healthy(&td);
    assert_eq!(
        s.pending,
        uids(&[project::P, project::P1, project::P2, project::P3])
    );
}

#[test]
fn two_edits_of_one_task_count_once_and_show_the_last() {
    let fx = fx();
    let (td, points) = start(&fx);
    let c = td.client();
    points.arm("drain");
    let lock = VdirLock::shared(&fx.state()).unwrap();
    submit(&c, edit_title("u1", "First")).unwrap();
    until("the first edit is never shown", || {
        published_title(&td, "u1") == "First"
    });
    let r = submit(&c, edit_title("u1", "Second")).unwrap();
    assert_eq!(r.outcome, WriteOutcome::Queued);
    drop(lock);
    let s = healthy(&td);
    assert_eq!(title(&s, "u1"), "Second");
    assert_eq!(s.pending, uids(&["u1"]));
    points.release("drain");
}

#[test]
fn queued_delete_and_move_count() {
    let fx = fx();
    fx.write("other/u3.ics", &todo_ics("u3", "Three", None));
    let td = start_held(&fx, fx.config(), |_| {});
    plant(&fx, Op::Delete { uid: "u1".into() });
    plant(
        &fx,
        Op::Move {
            uid: "u2".into(),
            to: "other".into(),
        },
    );
    let s = healthy(&td);
    // A move writes the task under a new id: both the gone one and the new one are affected.
    let moved = s.snap.tasks.iter().find(|t| t.summary == "Two").unwrap();
    assert_eq!(s.pending, uids(&["u1", "u2", &moved.uid]));
    assert!(s.snap.tasks.iter().all(|t| t.uid != "u1"));
}

#[test]
fn conflicts_count_without_sync() {
    let fx = fx();
    let (td, _points) = start(&fx);
    let text = fx.read("inbox/u1.ics");
    record_conflict(&fx, "u1", "inbox", &text, &text);
    let s = healthy(&td);
    assert_eq!(s.conflicts, uids(&["u1"]));
}

// ---- healthy ----

#[test]
fn edit_waiting_for_sync() {
    let fx = fx();
    let (td, _points) = start_cfg(&fx, fx.with_sync("exit 0"));
    let c = td.client();
    let r = submit(&c, edit_title("u1", "Renamed")).unwrap();
    assert_eq!(r.outcome, WriteOutcome::Applied);
    let s = healthy(&td);
    assert_eq!(title(&s, "u1"), "Renamed");
    assert!(s.pending.is_empty());
}

#[test]
fn auto_sync_off_and_no_sync() {
    let plain = fx();
    let (td, _points) = start(&plain);
    healthy(&td);

    let off = fx();
    let cfg = off.with_sync("exit 0");
    switch::set(&cfg, true).unwrap();
    let (td, _points) = start_cfg(&off, cfg);
    healthy(&td);
}

#[test]
fn failed_sync_of_list_colours() {
    let fx = fx();
    let mut cfg = fx.with_sync(
        r#"
        if [ "$1" = metasync ]; then echo 'error: no colours' >&2; exit 1; fi
        [ "$1" = sync ] && echo 'Syncing twydo/inbox' >&2
        exit 0
    "#,
    );
    cfg.sync.as_mut().unwrap().metasync = true;
    let (td, _points) = start_cfg(&fx, cfg);
    // The startup list discovery needs a login; this test is about the colours.
    fs::remove_file(fx.state().join("sync/discover")).unwrap();
    sync_once(&td);
    assert!(
        SyncStatus::load(&fx.state())
            .unwrap()
            .metasync_error
            .is_some()
    );
    healthy(&td);
}

#[test]
fn after_the_lock_is_free_again() {
    let fx = fx();
    let (td, _points) = start(&fx);
    let lock = VdirLock::exclusive(&fx.state()).unwrap();
    assert_eq!(settled(&td).problems, [problem::LOCKED]);
    drop(lock);
    healthy(&td);
}

#[test]
fn several_queries_at_once() {
    let fx = fx();
    let td = start_held(&fx, fx.config(), |_| {});
    plant(&fx, edit_title("u1", "Renamed"));
    std::thread::scope(|scope| {
        let queries: Vec<_> = (0..8).map(|_| scope.spawn(|| healthy(&td))).collect();
        for q in queries {
            assert_eq!(title(&q.join().unwrap(), "u1"), "Renamed");
        }
    });
}

// ---- not healthy ----

fn sync_once(td: &TestDaemon) {
    let c = td.client();
    let _: serde_json::Value = c.call("events.subscribe", empty()).unwrap();
    td.handle().post_sync_for_test(SyncReason::Manual);
    wait_event(&c, BOUND, |e| matches!(e, Event::SyncFinished { .. }));
}

#[test]
fn running_sync_and_list_job() {
    let fx = fx();
    let (td, _points) = start(&fx);
    for kind in [LongKind::Sync, LongKind::List] {
        let job = td.handle().hold_long(kind);
        let t = Instant::now();
        assert_eq!(settled(&td).problems, [problem::BUSY]);
        assert!(t.elapsed() < Duration::from_secs(1), "{:?}", t.elapsed());
        drop(job);
    }
}

#[test]
fn folder_locked_by_another_process() {
    let fx = fx();
    let (td, _points) = start(&fx);
    let _lock = VdirLock::exclusive(&fx.state()).unwrap();
    let t = Instant::now();
    let s = settled(&td);
    assert!(t.elapsed() < Duration::from_secs(3), "{:?}", t.elapsed());
    assert_eq!(s.problems, [problem::LOCKED]);
    // The published snapshot still answers.
    assert_eq!(title(&s, "u1"), "One");
}

#[test]
fn left_over_vdirsyncer_without_sync() {
    let fx = fx();
    let (td, _points) = start(&fx);
    // The child keeps the shared lock it inherits, as an orphaned vdirsyncer does.
    let lock = VdirLock::shared_for_child(&fx.state()).unwrap();
    let mut child = Command::new("sleep").arg("30").stdin(lock).spawn().unwrap();
    let s = settled(&td);
    child.kill().unwrap();
    child.wait().unwrap();
    assert_eq!(s.problems, [problem::LOCKED]);
}

#[test]
fn prepared_journal_entry() {
    let fx = fx();
    let (td, _points) = start(&fx);
    Journal::open(&fx.state())
        .unwrap()
        .prepare(&entry(Stage::Prepared))
        .unwrap();
    assert_eq!(settled(&td).problems, [problem::WRITE_UNFINISHED]);
}

#[test]
fn unreadable_queue_item() {
    let fx = fx();
    let (td, _points) = start(&fx);
    write_state(&fx, "queue/broken.json", "{");
    assert_eq!(settled(&td).problems, [problem::QUEUE_UNREADABLE]);
}

#[test]
fn unreadable_task_under_a_queued_edit() {
    let fx = fx();
    let td = start_held(&fx, fx.config(), |_| {});
    plant(&fx, edit_title("u1", "Renamed"));
    fx.write("inbox/u1.ics", "not a calendar");
    assert_eq!(
        settled(&td).problems,
        [problem::TASK_UNREADABLE, problem::EDIT_UNPLACED]
    );

    // A queued edit that fits the broken file hides it in the rows, not in the problems.
    Queue::open(&fx.state())
        .unwrap()
        .push(&Item {
            format: queue::FORMAT,
            id: queue::new_id(Utc::now()),
            created: Utc::now(),
            origin: queue::origin("daemon"),
            label: "planted".into(),
            request: None,
            storage: twydo_core::config::StorageFormat::New,
            kind: Kind::Revert {
                entry: "20261101T090000Z-0000dead".into(),
                writes: vec![Write {
                    path: "inbox/u1.ics".into(),
                    before: Some("not a calendar".into()),
                    after: Some(todo_ics("u1", "Restored", None)),
                }],
            },
        })
        .unwrap();
    let s = settled(&td);
    assert!(
        s.problems.contains(&problem::TASK_UNREADABLE.to_string()),
        "{:?}",
        s.problems
    );
    assert_eq!(title(&s, "u1"), "Restored");
}

#[test]
fn queued_edit_with_a_changed_base() {
    let fx = fx();
    let td = start_held(&fx, fx.config(), |_| {});
    plant(&fx, edit_title("u1", "Renamed"));
    fx.write("inbox/u1.ics", &todo_ics("u1", "From outside", None));
    let s = settled(&td);
    assert_eq!(s.problems, [problem::EDIT_UNPLACED]);
    assert_eq!(title(&s, "u1"), "From outside");
    assert_eq!(s.pending, uids(&["u1"]));
}

#[test]
fn failed_sync_then_restart_with_auto_sync_off() {
    let fx = fx();
    let cfg = fx.with_sync("exit 0");
    // The generated configuration cannot be written: the run fails before it saves a status.
    let generated = fx.state().join("vdirsyncer/config");
    fs::remove_file(&generated).unwrap();
    fs::create_dir(&generated).unwrap();
    let (td, _points) = start_cfg(&fx, cfg.clone());
    sync_once(&td);
    drop(td);
    assert!(!fx.state().join("sync/status.json").exists());
    switch::set(&cfg, true).unwrap();
    let (td, _points) = start_cfg(&fx, cfg);
    assert_eq!(settled(&td).problems, [problem::SYNC_FAILED]);
}

#[test]
fn held_list_missing_from_the_last_run() {
    let fx = fx();
    let (td, _points) = start_cfg(&fx, fx.with_sync("exit 0"));
    healthy(&td);
    Manifest {
        held: ["inbox".to_string()].into(),
        storage: twydo_core::config::StorageFormat::New,
        ..Manifest::default()
    }
    .save(&fx.state())
    .unwrap();
    assert_eq!(settled(&td).problems, [problem::EMPTIED_HELD]);
}

#[test]
fn conflict_without_a_task() {
    let fx = fx();
    let (td, _points) = start(&fx);
    record_conflict(&fx, "gone", "inbox", "local", "remote");
    let s = settled(&td);
    assert_eq!(s.problems, [problem::CONFLICT_UNMATCHED]);
    assert_eq!(s.conflicts, uids(&["gone"]));
}

#[test]
fn list_in_conflict_without_a_record() {
    let fx = fx();
    let (td, _points) = start_cfg(&fx, fx.with_sync("exit 0"));
    save_status(&fx, |s| {
        s.collections.insert("inbox".into(), CollState::Conflict);
    });
    assert_eq!(settled(&td).problems, [problem::CONFLICT_UNMATCHED]);
    let text = fx.read("inbox/u1.ics");
    record_conflict(&fx, "u1", "inbox", &text, &text);
    healthy(&td);
}

#[test]
fn duplicate_uid() {
    let fx = fx();
    let (td, _points) = start(&fx);
    fx.write("other/copy.ics", &todo_ics("u1", "Copy", None));
    assert_eq!(settled(&td).problems, [problem::DUPLICATE_ID]);
}

#[test]
fn a_duplicate_in_a_second_component_counts_and_an_override_does_not() {
    let fx = fx();
    let (td, _points) = start(&fx);
    let with_second = |uid: &str, second: &str| {
        let text = todo_ics(uid, "Master", None);
        let todo = format!(
            "BEGIN:VTODO\r\nUID:{second}\r\nSUMMARY:Second\r\n{}END:VTODO\r\n",
            {
                match uid == second {
                    true => "RECURRENCE-ID:20270101T090000Z\r\n",
                    false => "",
                }
            }
        );
        text.replace("END:VCALENDAR", &format!("{todo}END:VCALENDAR"))
    };
    fx.write("inbox/u3.ics", &with_second("u3", "u3"));
    healthy(&td);
    fx.write("inbox/u4.ics", &with_second("u4", "u5"));
    fx.write("other/u5.ics", &todo_ics("u5", "Elsewhere", None));
    assert_eq!(settled(&td).problems, [problem::DUPLICATE_ID]);
}

#[test]
fn each_conflict_reported_without_the_hook_needs_its_own_record() {
    let fx = fx();
    let (td, _points) = start_cfg(&fx, fx.with_sync("exit 0"));
    let unhooked = |uids: &str| {
        write_state(
            &fx,
            "sync/status.json",
            &format!(
                r#"{{"last_attempt":null,"last_success":null,"failures":0,"next_attempt":null,
                "last_error":null,"metasync_error":null,
                "collections":{{"inbox":{{"state":"conflict"}}}},
                "unhooked":{{"inbox":{uids}}}}}"#
            ),
        );
    };
    let text = fx.read("inbox/u1.ics");
    record_conflict(&fx, "u1", "inbox", &text, &text);
    unhooked(r#"["u1","u2"]"#);
    assert_eq!(settled(&td).problems, [problem::CONFLICT_UNMATCHED]);
    let text = fx.read("inbox/u2.ics");
    record_conflict(&fx, "u2", "inbox", &text, &text);
    healthy(&td);
    // A report that named no item matches no record.
    unhooked(r#"["u1",""]"#);
    assert_eq!(settled(&td).problems, [problem::CONFLICT_UNMATCHED]);
}

#[test]
fn a_held_list_that_was_retired_and_is_gone_is_no_problem() {
    let fx = fx();
    let (td, _points) = start_cfg(&fx, fx.with_sync("exit 0"));
    Manifest {
        held: ["gone".to_string()].into(),
        storage: twydo_core::config::StorageFormat::New,
        ..Manifest::default()
    }
    .save(&fx.state())
    .unwrap();
    save_status(&fx, |s| {
        s.collections
            .insert("gone".into(), CollState::EmptiedRemote);
    });
    assert_eq!(settled(&td).problems, [problem::EMPTIED_HELD]);
    let retirement = serde_json::json!({
        "format": 1, "id": "r1", "collection": "gone", "name": "gone",
        "created": "2026-11-01T09:00:00Z", "tasks": 0, "pending": 0, "files": [],
        "journal": [], "conflicts": [], "retired": true, "recovery": null,
        "destination": null, "storage": "new",
    });
    write_state(&fx, "retired/r1/backup.json", &retirement.to_string());
    healthy(&td);
    // The list came back.
    fs::create_dir_all(fx.vdir().join("gone")).unwrap();
    assert_eq!(settled(&td).problems, [problem::EMPTIED_HELD]);
}

#[test]
fn changed_time_zone_waits_for_a_restart() {
    let fx = fx();
    let (td, _points) = start(&fx);
    fs::write(
        fx.instance().config,
        config_toml(&fx, "timezone = \"Europe/Berlin\""),
    )
    .unwrap();
    until("the configuration is never reread", || {
        !status(&td).config.restart_needed.is_empty()
    });
    assert_eq!(settled(&td).problems, [problem::CONFIG_RESTART]);
}

#[test]
fn a_configuration_still_being_applied_is_not_waited_for() {
    let fx = fx();
    let (td, points) = start(&fx);
    points.arm("config");
    fs::write(
        fx.instance().config,
        config_toml(&fx, "week_start = \"sun\""),
    )
    .unwrap();
    points.wait("config");
    let t = Instant::now();
    let problems = settled(&td).problems;
    points.release("config");
    assert_eq!(problems, [problem::CONFIG_BUSY]);
    assert!(t.elapsed() < Duration::from_secs(3), "{:?}", t.elapsed());
}

#[test]
fn a_configuration_change_does_not_wait_for_a_locked_task_folder() {
    let fx = fx();
    let (td, _points) = start(&fx);
    // As a running sync holds it.
    let _lock = VdirLock::exclusive(&fx.state()).unwrap();
    fs::write(
        fx.instance().config,
        config_toml(&fx, "week_start = \"sun\""),
    )
    .unwrap();
    until("the configuration is never published", || {
        let (_, now) = td.handle().publisher_for_test().current();
        now.snap.config.week_start == chrono::Weekday::Sun
    });
    assert_eq!(settled(&td).problems, [problem::LOCKED]);
}

/// Damage done to the state of a running daemon, and the sentence it must give.
type Damage = (&'static str, fn(&Fixture, &TestDaemon));

#[test]
fn each_problem_has_its_sentence() {
    let cases: &[Damage] = &[
        (problem::SYNC_FAILED, |fx, _| {
            save_status(fx, |s| s.last_error = Some("offline".into()));
        }),
        (problem::SYNC_FAILED, |fx, _| {
            save_status(fx, |s| {
                let error = CollState::Error {
                    message: "refused".into(),
                };
                s.collections.insert("inbox".into(), error);
            });
        }),
        (problem::DISCOVERY_FAILED, |fx, _| {
            save_status(fx, |s| s.discovery_error = Some("list not found".into()));
        }),
        (problem::EMPTIED_HELD, |fx, _| {
            save_status(fx, |s| {
                s.collections
                    .insert("inbox".into(), CollState::EmptiedRemote);
            });
        }),
        (problem::SYNC_UNREADABLE, |fx, _| {
            write_state(fx, "sync/status.json", "{");
        }),
        (problem::SYNC_UNREADABLE, |fx, _| {
            write_state(fx, "sync/manifest.json", "{");
        }),
        (problem::JOURNAL_UNREADABLE, |fx, _| {
            write_state(fx, "journal/broken.json", "{");
        }),
        (problem::JOURNAL_UNREADABLE, |fx, _| {
            fs::remove_dir_all(fx.state().join("journal")).unwrap();
        }),
        (problem::QUEUE_UNREADABLE, |fx, _| {
            let queue = fx.state().join("queue");
            if queue.exists() {
                fs::remove_dir_all(&queue).unwrap();
            }
            fs::write(queue, "").unwrap();
        }),
        (problem::CONFLICTS_UNREADABLE, |fx, _| {
            write_state(fx, "conflicts/broken/conflict.json", "{");
        }),
        (problem::LIST_UNFINISHED, |fx, _| {
            let retirement = serde_json::json!({
                "format": 1, "id": "r1", "collection": "gone", "name": "gone",
                "created": "2026-11-01T09:00:00Z", "tasks": 0, "pending": 0, "files": [],
                "journal": [], "conflicts": [], "retired": false, "recovery": null,
                "destination": null, "storage": "new",
            });
            write_state(fx, "retired/r1/backup.json", &retirement.to_string());
        }),
        (problem::LISTS_UNREADABLE, |fx, _| {
            write_state(fx, "lists/active", "missing");
        }),
        (problem::TASK_UNREADABLE, |fx, _| {
            fx.write("inbox/u3.ics", "not a calendar");
        }),
        (problem::MISSING_ID, |fx, _| {
            fx.write("inbox/u3.ics", &todo_ics("", "No id", None));
        }),
        (problem::CONFIG_ERROR, |fx, td| {
            fs::write(fx.instance().config, "not toml =").unwrap();
            until("the configuration is never reread", || {
                status(td).config.error.is_some()
            });
        }),
        (problem::LOCK_FAILED, |fx, _| {
            let lock = fx.state().join("vdir.lock");
            fs::remove_file(&lock).unwrap();
            fs::create_dir(lock).unwrap();
        }),
    ];
    for (sentence, damage) in cases {
        let fx = fx();
        let (td, _points) = start_cfg(&fx, fx.with_sync("exit 0"));
        healthy(&td);
        damage(&fx, &td);
        assert_eq!(settled(&td).problems, [*sentence]);
        assert!(sentence.ends_with('.'), "{sentence}");
    }
}

#[test]
fn sentences_hide_names_paths_and_logins() {
    let fx = Fixture::new(&[("secretlist", "secretuid", "Secret title", None)]);
    let mut cfg = fx.with_sync("exit 0");
    let sync = cfg.sync.as_mut().unwrap();
    sync.url = "https://dav.example.test/secretuser/".into();
    sync.username = "secretuser".into();
    let (td, _points) = start_cfg(&fx, cfg);
    save_status(&fx, |s| {
        s.last_error = Some("secretuser at https://dav.example.test refused".into());
        s.discovery_error = Some("list \"secretlist\" not found".into());
        s.collections
            .insert("secretlist".into(), CollState::EmptiedRemote);
    });
    fx.write("secretlist/broken.ics", "secret");
    fx.write(
        "secretlist/copy.ics",
        &todo_ics("secretuid", "Secret copy", None),
    );
    record_conflict(&fx, "secretgone", "secretlist", "local", "remote");
    write_state(&fx, "queue/secretitem.json", "{");
    let s = settled(&td);
    assert_eq!(s.problems.len(), 7, "{:?}", s.problems);
    for sentence in &s.problems {
        let lower = sentence.to_lowercase();
        assert!(
            !lower.contains("secret") && !lower.contains('/') && !lower.contains("dav"),
            "{sentence}"
        );
    }
}

// ---- tasks.query ----

/// A VTODO with `extra` lines.
fn todo(uid: &str, summary: &str, extra: &str) -> String {
    todo_ics(uid, summary, None).replace("END:VTODO", &format!("{extra}END:VTODO"))
}

/// A family of synthetic bills in the list `Bills`, and a daemon whose zone is New York.
fn bills() -> (Fixture, Held) {
    let fx = Fixture::new(&[]);
    fx.write("bills/displayname", "Bills");
    fx.write(
        "bills/power.ics",
        &todo(
            "power",
            "Pay electricity",
            "DUE;VALUE=DATE:20261228\r\nRRULE:FREQ=MONTHLY;BYMONTHDAY=26\r\n\
             DESCRIPTION:Secret note\r\n\
             X-TWYDO-SERIES-DUE;VALUE=DATE;X-TWYDO-FOR=20261228:20261226\r\n\
             X-TWYDO-OCCURRENCE:second\r\n\
             X-TWYDO-FIELD;X-NAME=Amount;X-PER=OCCURRENCE:\r\n\
             X-TWYDO-FIELD;X-NAME=Ref:A-1\r\n\
             CATEGORIES:home,pay later\r\n",
        ),
    );
    fx.write(
        "bills/meter.ics",
        &todo(
            "meter",
            "Read the meter",
            "RELATED-TO;RELTYPE=PARENT:power\r\nSTATUS:COMPLETED\r\n\
             DUE:20261227T180000Z\r\nCOMPLETED:20261224T101500Z\r\n\
             X-TWYDO-COPY-OF:old-meter\r\n",
        ),
    );
    fx.write(
        "bills/water.ics",
        &todo(
            "water",
            "Pay water",
            "DUE;TZID=Europe/London:20261229T090000\r\nSTATUS:IN-PROCESS\r\n",
        ),
    );
    let mut cfg = fx.config();
    cfg.timezone = Some("America/New_York".into());
    let clock = FakeClock::at("2026-12-28T03:00:00Z".parse().unwrap());
    let td = start_held(&fx, cfg, |o| o.clock = clock);
    (fx, td)
}

fn query(td: &TestDaemon, text: &str) -> Result<Value, ClientError> {
    td.client().call("tasks.query", json!({ "query": text }))
}

fn found(answer: &Value) -> Vec<&str> {
    let tasks = answer["tasks"].as_array().unwrap();
    tasks.iter().map(|t| t["uid"].as_str().unwrap()).collect()
}

#[test]
fn answers_with_exactly_the_documented_json() {
    let (fx, td) = bills();
    let text = fx.read("bills/power.ics");
    record_conflict(&fx, "power", "bills", &text, &text);
    // Not found by the query, but still counted.
    plant(&fx, edit_title("meter", "Read the meter again"));
    let answer = query(&td, "pay").unwrap();
    let snap = snapshot(&td.client());
    let rev = |uid: &str| task(&snap, uid).rev.clone();
    assert_eq!(rev("water").len(), 16);
    assert_eq!(
        answer,
        json!({
            "healthy": true, "problems": [],
            "pending": 1, "conflicts": 1,
            "notices": [],
            "tasks": [
                {"uid": "power", "rev": rev("power"), "title": "Pay electricity",
                 "list": "bills", "list_name": "Bills", "status": "open", "completed": null,
                 "cancelled": null,
                 "due": "2026-12-28", "series_due": "2026-12-26",
                 "repeat": "FREQ=MONTHLY;BYMONTHDAY=26", "after_done": false,
                 "fields": [
                     {"name": "Amount", "value": "", "per": "occurrence"},
                     {"name": "Ref", "value": null, "per": null, "unclear": "kind"},
                 ],
                 "tags": ["home", "pay later"],
                 "occurrence": "second", "copy_of": null, "parent": null,
                 "subtasks": ["meter"],
                 "pending": false, "conflict": true, "blocked": null},
                {"uid": "water", "rev": rev("water"), "title": "Pay water",
                 "list": "bills", "list_name": "Bills", "status": "open", "completed": null,
                 "cancelled": null,
                 "due": "2026-12-29T09:00:00+00:00", "series_due": null,
                 "repeat": null, "after_done": false,
                 "fields": [], "tags": [], "occurrence": null, "copy_of": null, "parent": null,
                 "subtasks": [],
                 "pending": false, "conflict": false,
                 "blocked": "status in progress is not supported"},
            ],
        })
    );
    let whole = answer.to_string();
    assert!(!whole.contains("Secret note"), "{whole}");
    assert!(!whole.contains(".ics"), "{whole}");
    assert!(!whole.contains(fx.vdir().to_str().unwrap()), "{whole}");
}

#[test]
fn context_rows_are_not_results() {
    let (_fx, td) = bills();
    let answer = query(&td, "meter").unwrap();
    assert_eq!(found(&answer), ["meter"]);
    let meter = &answer["tasks"][0];
    assert_eq!(meter["parent"], "power");
    assert_eq!(meter["status"], "completed");
    assert_eq!(meter["completed"], "2026-12-24T10:15:00Z");
    assert_eq!(meter["due"], "2026-12-27T18:00:00Z");
    assert_eq!(meter["copy_of"], "old-meter");
    assert_eq!(found(&query(&td, "electricity").unwrap()), ["power"]);
}

#[test]
fn a_cancelled_task_tells_when() {
    let (fx, td) = bills();
    fx.write(
        "bills/gas.ics",
        &todo(
            "gas",
            "Pay gas",
            "STATUS:CANCELLED\r\nX-TWYDO-CANCELLED:20261224T101500Z\r\n",
        ),
    );
    let find = || query(&td, "gas is:cancelled").unwrap()["tasks"][0].clone();
    until("the new file is read", || !find().is_null());
    let gas = find();
    assert_eq!(gas["status"], "cancelled");
    assert_eq!(gas["completed"], Value::Null);
    assert_eq!(gas["cancelled"], "2026-12-24T10:15:00Z");
    assert_eq!(gas["blocked"], Value::Null);
}

#[test]
fn a_tag_term_finds_by_tag() {
    let (_fx, td) = bills();
    assert_eq!(found(&query(&td, "#\"Pay later\"").unwrap()), ["power"]);
    assert_eq!(found(&query(&td, "tag:none is:open").unwrap()), ["water"]);
    let answer = query(&td, "tag:pay").unwrap();
    assert!(found(&answer).is_empty());
    assert_eq!(
        answer["notices"],
        json!(["no task has a tag named \"pay\""])
    );
}

#[test]
fn a_queued_edit_marks_its_row() {
    let (fx, td) = bills();
    plant(&fx, edit_title("meter", "Read the meter again"));
    let answer = query(&td, "again").unwrap();
    assert_eq!(found(&answer), ["meter"]);
    assert_eq!(answer["tasks"][0]["pending"], true);
    assert_eq!(answer["pending"], 1);
}

#[test]
fn dates_of_a_query_count_from_the_day_in_the_configured_zone() {
    let (_fx, td) = bills();
    // 03:00 UTC on the 28th is still the 27th in New York.
    assert_eq!(found(&query(&td, "due:today").unwrap()), ["meter"]);
}

#[test]
fn a_notice_of_the_query_is_passed_on() {
    let (_fx, td) = bills();
    let answer = query(&td, "has:Supplier").unwrap();
    assert!(found(&answer).is_empty());
    let notices = answer["notices"].as_array().unwrap();
    assert_eq!(notices.len(), 1, "{notices:?}");
}

#[test]
fn wrong_query_is_invalid() {
    let (fx, td) = bills();
    // Refused even when the answer would not be healthy.
    fx.write("bills/broken.ics", "BEGIN:VCALENDAR\r\n");
    for (text, message) in [
        (
            "is:maybe",
            "unknown is:maybe; use open, done, cancelled or repeating",
        ),
        ("", "empty query"),
        ("   ", "empty query"),
    ] {
        let e = query(&td, text).unwrap_err();
        assert_eq!(kind(&e), ErrorKind::Invalid, "{text:?}");
        assert_eq!(err_message(&e), message, "{text:?}");
    }
    assert_eq!(query(&td, "pay").unwrap()["healthy"], false);
}

#[test]
fn views_do_not_know_search() {
    let (_fx, td) = bills();
    let c = td.client();
    let list: Value = c.call("views.list", empty()).unwrap();
    assert!(
        !list.to_string().to_lowercase().contains("search"),
        "{list}"
    );
    let e = c
        .call::<_, Value>("views.get", json!({"view": "search"}))
        .unwrap_err();
    assert_eq!(kind(&e), ErrorKind::Invalid);
}

fn err_message(e: &ClientError) -> String {
    match e {
        ClientError::Rpc(r) => r.message.clone(),
        other => panic!("not an rpc error: {other:?}"),
    }
}
