//! The write queue inside the daemon: writes during a long job are queued at once and shown
//! pending, drained when the job ends (and at startup), refusals stay in the status until
//! acknowledged. Synthetic fixture content.

mod common;

use std::time::{Duration, Instant};

use common::{
    Fixture, TestDaemon, count_titled, edit_title, empty, kind, queue_op, snapshot, submit, task,
    todo_ics, undo,
};
use twydo_core::edit::{Change, Op};
use twydo_core::model::fields::Per;
use twydo_core::store::bind_vdir_state;
use twydo_core::store::fsio::VdirLock;
use twydo_core::store::journal::RequestRef;
use twydo_core::store::queue::Queue;
use twydo_core::store::{Ctx, Writer};
use twydo_daemon::client::{Client, Notification};
use twydo_daemon::protocol::events::{Cause, Event};
use twydo_daemon::protocol::methods::{
    AckParams, AckResult, OpGetParams, OpState, StatusView, WriteOutcome,
};
use twydo_daemon::protocol::rpc::ErrorKind;
use twydo_daemon::protocol::wire::WireSnapshot;
use twydo_daemon::server::lane::LongKind;

const BOUND: Duration = Duration::from_secs(5);

fn fx() -> Fixture {
    Fixture::new(&[("inbox", "u1", "One", None), ("inbox", "u2", "Two", None)])
}

/// Polls `snapshot.get` until `ok` holds, within [`BOUND`].
fn snapshot_until(c: &Client, what: &str, ok: impl Fn(&WireSnapshot) -> bool) -> WireSnapshot {
    let deadline = Instant::now() + BOUND;
    loop {
        let s = snapshot(c);
        if ok(&s) {
            return s;
        }
        assert!(Instant::now() < deadline, "{what}: {s:?}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Polls `status.get` until `ok` holds, within [`BOUND`].
fn status_until(c: &Client, what: &str, ok: impl Fn(&StatusView) -> bool) -> StatusView {
    let deadline = Instant::now() + BOUND;
    loop {
        let s: StatusView = c.call("status.get", empty()).unwrap();
        if ok(&s) {
            return s;
        }
        assert!(Instant::now() < deadline, "{what}: {s:?}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// The next `op.finished` for `op_id`, within [`BOUND`].
fn op_finished(c: &Client, op_id: &str) -> (Option<String>, OpState) {
    let deadline = Instant::now() + BOUND;
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        match c.notifications().recv_timeout(left) {
            Ok(Notification::Event(ev)) => {
                if let Event::OpFinished {
                    op_id: id,
                    request_id,
                    state,
                } = ev.event
                    && id == op_id
                {
                    return (request_id, state);
                }
            }
            Ok(_) => {}
            Err(e) => panic!("no op.finished for {op_id}: {e}"),
        }
    }
}

fn op_get(c: &Client, op_id: Option<&str>, request_id: Option<&str>) -> OpState {
    c.call(
        "op.get",
        OpGetParams {
            op_id: op_id.map(str::to_string),
            request_id: request_id.map(str::to_string),
        },
    )
    .unwrap()
}

fn state_dir(fx: &Fixture) -> std::path::PathBuf {
    let cfg = fx.config();
    bind_vdir_state(&cfg.state_dir(), &cfg.vdir).unwrap()
}

fn queue_len(fx: &Fixture) -> usize {
    Queue::existing(&state_dir(fx)).map_or(0, |q| q.len().unwrap())
}

#[test]
fn an_edit_during_a_long_job_is_queued_at_once_and_shown_pending() {
    let fx = fx();
    let td = TestDaemon::start(&fx);
    let c = td.client();
    let job = td.handle().hold_long(LongKind::Test);
    let t = Instant::now();
    let r = submit(&c, edit_title("u1", "Renamed")).unwrap();
    assert_eq!(r.outcome, WriteOutcome::Queued);
    assert!(
        t.elapsed() < Duration::from_millis(200),
        "never waits for the lane"
    );
    let snap = snapshot_until(&c, "the queued row is never shown pending", |s| {
        task(s, "u1").pending
    });
    let u1 = task(&snap, "u1");
    assert_eq!(u1.task.summary, "Renamed");
    assert!(!task(&snap, "u2").pending);
    assert!(!fx.read("inbox/u1.ics").contains("Renamed"));
    drop(job);
}

#[test]
fn queued_row_is_pending_while_the_vdir_lock_is_held() {
    let fx = fx();
    let td = TestDaemon::start(&fx);
    let c = td.client();
    let _: serde_json::Value = c.call("events.subscribe", empty()).unwrap();
    let job = td.handle().hold_long(LongKind::Test);
    // As a sync's reconcile step does: no reader gets the vdir while this is held.
    let lock = VdirLock::exclusive(&state_dir(&fx)).unwrap();
    let r = submit(&c, edit_title("u1", "Renamed")).unwrap();
    assert_eq!(r.outcome, WriteOutcome::Queued);
    let deadline = Instant::now() + Duration::from_secs(1);
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        match c.notifications().recv_timeout(left) {
            Ok(Notification::Event(ev)) if matches!(ev.event, Event::DataChanged { .. }) => break,
            Ok(_) => {}
            Err(e) => panic!("no data.changed while the vdir lock is held: {e}"),
        }
    }
    let snap = snapshot(&c);
    assert!(task(&snap, "u1").pending);
    assert_eq!(task(&snap, "u1").task.summary, "Renamed");
    assert!(!task(&snap, "u2").pending);
    drop(lock);
    drop(job);
}

#[test]
fn an_edit_saved_while_an_outside_process_holds_the_vdir_lock_is_queued_then_applied() {
    let fx = fx();
    let td = TestDaemon::start(&fx);
    let c = td.client();
    let _: serde_json::Value = c.call("events.subscribe", empty()).unwrap();
    let lock = VdirLock::exclusive(&state_dir(&fx)).unwrap();
    let t = Instant::now();
    let r = submit(&c, edit_title("u1", "Renamed")).unwrap();
    assert_eq!(r.outcome, WriteOutcome::Queued);
    assert!(t.elapsed() < Duration::from_secs(2), "{:?}", t.elapsed());
    drop(lock);
    // No further request: the daemon drains the item once the lock is free.
    let (_, state) = op_finished(&c, &r.op_id);
    assert!(matches!(state, OpState::Applied { .. }), "{state:?}");
    assert!(fx.read("inbox/u1.ics").contains("SUMMARY:Renamed"));
}

/// A write that drains a queued item and then fails itself still publishes what the drain
/// applied before that item's `op.finished`.
#[test]
fn a_failed_write_publishes_what_it_drained_before_op_finished() {
    let fx = fx();
    let td = TestDaemon::start(&fx);
    let c = td.client();
    let _: serde_json::Value = c.call("events.subscribe", empty()).unwrap();
    let based = common::based(&c);
    let queued = common::queue_op(
        &fx.config(),
        &fx.snapshot(),
        &edit_title("u1", "Queued"),
        "queued",
        None,
        chrono::Utc::now(),
    );
    // Planned against the snapshot from before the queued edit: the drain applies that edit,
    // then this commit finds the task changed.
    let err =
        common::submit_at(&c, based, &c.next_request_id(), edit_title("u1", "Late")).unwrap_err();
    assert!(fx.read("inbox/u1.ics").contains("SUMMARY:Queued"), "{err}");
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut published = false;
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        match c.notifications().recv_timeout(left) {
            Ok(Notification::Event(ev)) => match ev.event {
                Event::DataChanged { .. } => published = true,
                Event::OpFinished { op_id, state, .. } if op_id == queued.id => {
                    assert!(matches!(state, OpState::Applied { .. }), "{state:?}");
                    break;
                }
                _ => {}
            },
            Ok(_) => {}
            Err(e) => panic!("no op.finished for the drained item: {e}"),
        }
    }
    assert!(
        published,
        "op.finished came before the drained change was published"
    );
    assert_eq!(task(&snapshot(&c), "u1").task.summary, "Queued");
}

#[test]
fn overlay_is_not_blocked_by_a_waiting_watcher_reload() {
    let fx = fx();
    let td = TestDaemon::start(&fx);
    let c = td.client();
    let _: serde_json::Value = c.call("events.subscribe", empty()).unwrap();
    let job = td.handle().hold_long(LongKind::Test);
    let lock = VdirLock::exclusive(&state_dir(&fx)).unwrap();
    std::thread::scope(|scope| {
        let publisher = td.handle().publisher_for_test();
        let reload = scope.spawn(move || publisher.reload(Cause::Op, Vec::new()));
        std::thread::sleep(Duration::from_millis(200));
        assert!(
            !reload.is_finished(),
            "the reload must wait for the vdir lock"
        );
        let r = submit(&c, edit_title("u1", "Renamed")).unwrap();
        assert_eq!(r.outcome, WriteOutcome::Queued);
        let deadline = Instant::now() + Duration::from_secs(1);
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            match c.notifications().recv_timeout(left) {
                Ok(Notification::Event(ev)) if matches!(ev.event, Event::DataChanged { .. }) => {
                    break;
                }
                Ok(_) => {}
                Err(e) => panic!("overlay blocked behind a waiting reload: {e}"),
            }
        }
        assert!(task(&snapshot(&c), "u1").pending);
        drop(lock);
        reload.join().unwrap().unwrap();
    });
    drop(job);
}

#[test]
fn the_drain_after_the_job_applies_and_reports_op_finished() {
    let fx = fx();
    let td = TestDaemon::start(&fx);
    let c = td.client();
    let _: serde_json::Value = c.call("events.subscribe", empty()).unwrap();
    let job = td.handle().hold_long(LongKind::Test);
    let rid = c.next_request_id();
    let r = common::submit_at(&c, common::based(&c), &rid, edit_title("u1", "Renamed")).unwrap();
    assert_eq!(r.outcome, WriteOutcome::Queued);
    drop(job);
    let (request_id, state) = op_finished(&c, &r.op_id);
    assert_eq!(request_id.as_deref(), Some(rid.as_str()));
    let OpState::Applied { op_id } = state else {
        panic!("not applied: {state:?}");
    };
    assert_ne!(op_id, r.op_id, "applied names the journal entry");
    assert!(fx.read("inbox/u1.ics").contains("SUMMARY:Renamed"));
    // Published before the event went out.
    let u1 = task(&snapshot(&c), "u1").clone();
    assert!(!u1.pending);
    assert_eq!(u1.task.summary, "Renamed");
    assert_eq!(queue_len(&fx), 0);
}

#[test]
fn a_queued_edit_refused_at_drain_stays_in_status_until_acknowledged() {
    let fx = fx();
    let td = TestDaemon::start(&fx);
    let c = td.client();
    let _: serde_json::Value = c.call("events.subscribe", empty()).unwrap();
    let job = td.handle().hold_long(LongKind::Test);
    let rid = c.next_request_id();
    let r = common::submit_at(&c, common::based(&c), &rid, edit_title("u1", "Renamed")).unwrap();
    assert_eq!(r.outcome, WriteOutcome::Queued);
    fx.write("inbox/u1.ics", &todo_ics("u1", "One from outside", None));
    drop(job);
    let (_, state) = op_finished(&c, &r.op_id);
    let OpState::Refused { kind: k, message } = state else {
        panic!("not refused: {state:?}");
    };
    assert_eq!(k, ErrorKind::Stale);
    assert_eq!(message, "Not saved: \"One\" changed on another device");
    assert!(fx.read("inbox/u1.ics").contains("One from outside"));

    // The status was refreshed before the event: the refusal is there at once.
    let st: StatusView = c.call("status.get", empty()).unwrap();
    assert_eq!(st.refusals.len(), 1, "{st:?}");
    let rv = &st.refusals[0];
    assert_eq!(rv.id, r.op_id);
    assert_eq!(rv.message, message);
    assert_eq!(rv.session, c.session());
    assert_eq!(rv.request_id.as_deref(), Some(rid.as_str()));

    // Acknowledging needs a hello and a request id.
    let e = td
        .raw()
        .call::<_, AckResult>(
            "refusals.ack",
            AckParams {
                request_id: "x-1".into(),
                ids: vec![r.op_id.clone()],
            },
        )
        .unwrap_err();
    assert_eq!(kind(&e), ErrorKind::Invalid);
    assert!(e.to_string().contains("say hello first"), "{e}");
    let e = c
        .call::<_, AckResult>(
            "refusals.ack",
            AckParams {
                request_id: String::new(),
                ids: vec![r.op_id.clone()],
            },
        )
        .unwrap_err();
    assert_eq!(kind(&e), ErrorKind::Invalid);

    let ack_id = c.next_request_id();
    let params = AckParams {
        request_id: ack_id,
        ids: vec![r.op_id.clone(), "unknown".into()],
    };
    let a: AckResult = c.call("refusals.ack", params.clone()).unwrap();
    assert_eq!(a.acknowledged, 1);
    // A resend replays the first answer.
    let again: AckResult = c.call("refusals.ack", params).unwrap();
    assert_eq!(again, a);
    status_until(&c, "the acknowledged refusal stays", |s| {
        s.refusals.is_empty()
    });
    // op.get still reports the refusal.
    assert!(matches!(
        op_get(&c, Some(&r.op_id), None),
        OpState::Refused { .. }
    ));
}

#[test]
fn undo_of_a_still_queued_edit_removes_it() {
    let fx = fx();
    let td = TestDaemon::start(&fx);
    let c = td.client();
    let job = td.handle().hold_long(LongKind::Test);
    let q = submit(&c, edit_title("u1", "Renamed")).unwrap();
    assert_eq!(q.outcome, WriteOutcome::Queued);
    snapshot_until(&c, "pending", |s| task(s, "u1").pending);
    let u = undo(&c).unwrap();
    assert_eq!(u.outcome, WriteOutcome::Applied);
    assert_eq!(u.op_id, q.op_id);
    assert_eq!(u.message, "undone: One");
    assert_eq!(queue_len(&fx), 0);
    // The overlay without the item is published.
    let snap = snapshot_until(&c, "the cancelled row stays pending", |s| {
        !task(s, "u1").pending
    });
    assert_eq!(task(&snap, "u1").task.summary, "One");
    drop(job);
    assert_eq!(count_titled(&td, "Renamed"), 0);
    assert_eq!(op_get(&c, Some(&q.op_id), None), OpState::Cancelled);
}

#[test]
fn undo_skips_a_refused_queued_edit() {
    let fx = fx();
    let td = TestDaemon::start(&fx);
    let c = td.client();
    let a = submit(&c, edit_title("u2", "U2")).unwrap();
    assert_eq!(a.outcome, WriteOutcome::Applied);
    let job = td.handle().hold_long(LongKind::Test);
    let q = submit(&c, edit_title("u1", "Renamed")).unwrap();
    assert_eq!(q.outcome, WriteOutcome::Queued);
    fx.write("inbox/u1.ics", &todo_ics("u1", "One from outside", None));
    drop(job);
    assert!(matches!(
        op_get(&c, Some(&q.op_id), None),
        OpState::Refused { .. }
    ));
    let u = undo(&c).unwrap();
    assert_eq!(u.outcome, WriteOutcome::Applied);
    assert_eq!(u.undid.as_ref().map(|t| t.title.as_str()), Some("Two"));
    assert_eq!(
        u.undid.as_ref().and_then(|t| t.op_id.as_deref()),
        Some(a.op_id.as_str())
    );
    assert_eq!(u.message, "undone: Two");
    assert!(fx.read("inbox/u2.ics").contains("SUMMARY:Two"));
    assert!(fx.read("inbox/u1.ics").contains("One from outside"));
}

#[test]
fn op_get_follows_a_queued_op_to_its_outcome() {
    let fx = fx();
    let td = TestDaemon::start(&fx);
    let c = td.client();
    let job = td.handle().hold_long(LongKind::Test);
    let rid = c.next_request_id();
    let q = common::submit_at(&c, common::based(&c), &rid, edit_title("u1", "Renamed")).unwrap();
    assert_eq!(op_get(&c, Some(&q.op_id), None), OpState::Pending);
    assert_eq!(op_get(&c, None, Some(&rid)), OpState::Pending);
    drop(job);
    let by_id = op_get(&c, Some(&q.op_id), None);
    let OpState::Applied { op_id } = &by_id else {
        panic!("not applied: {by_id:?}");
    };
    assert_ne!(op_id, &q.op_id);
    assert_eq!(op_get(&c, None, Some(&rid)), by_id);
}

/// The client moves its cursor to the UID, so the answer names it before the row is shown.
#[test]
fn every_answer_about_a_clone_names_it() {
    let fx = Fixture::new(&[
        ("inbox", "u1", "One", None),
        ("inbox", "s1", "Step", Some("u1")),
    ]);
    let td = TestDaemon::start(&fx);
    let (c, other) = (td.client(), td.client());
    let clone = || Op::Clone { uid: "u1".into() };
    let send = |c: &Client, rid: &str| common::submit_at(c, common::based(c), rid, clone());
    let titled = |uid: &str| {
        let s = snapshot(&c);
        let t = s.tasks.iter().find(|t| t.task.uid == uid);
        t.map(|t| (t.task.summary.clone(), t.rev.clone()))
    };
    let applied = send(&c, "C1").unwrap().created.expect("applied");
    assert_eq!(
        titled(&applied.uid),
        Some(("One".into(), applied.rev.clone()))
    );

    let job = td.handle().hold_long(LongKind::Test);
    let queued = send(&c, "C2").unwrap();
    assert_eq!(queued.outcome, WriteOutcome::Queued);
    let mine = queued.created.expect("queued");
    let theirs = send(&other, "C3").unwrap().created.expect("queued");
    assert_ne!(mine.uid, theirs.uid, "two clones of one task");
    let again = send(&c, "C2").unwrap().created;
    assert_eq!(again, Some(mine.clone()), "asked again while queued");
    drop(job);
    snapshot_until(&c, "both clones", |s| {
        let there = |uid: &str| s.tasks.iter().any(|t| t.task.uid == uid && !t.pending);
        there(&mine.uid) && there(&theirs.uid)
    });
    assert_eq!(titled(&mine.uid), Some(("One".into(), mine.rev.clone())));
    drop(td);
    let td = TestDaemon::start(&fx);
    let again = send(&td.client(), "C2").unwrap();
    assert_eq!(again.message, "already applied");
    assert_eq!(again.created, Some(mine), "asked again after a restart");
}

/// Every write that leaves a task says which, by the UID and revision its file then has:
/// applied, queued, asked again, and asked again after a restart.
#[test]
fn an_answer_names_the_task_as_the_write_leaves_it() {
    use twydo_core::edit::{NewTask, Placement};
    let fx = Fixture::new(&[
        ("inbox", "u1", "One", None),
        ("inbox", "s1", "Step", Some("u1")),
        ("inbox", "s2", "Second", Some("u1")),
        ("inbox", "u2", "Two", None),
        ("inbox", "u3", "Three", None),
        ("inbox", "u4", "Four", None),
        ("inbox", "u5", "Five", None),
        ("work", "w1", "Work", None),
    ]);
    let title = |t: &str| vec![Change::Summary(t.into())];
    let uid = |u: &str| u.to_string();
    // The operation, the title of the task it leaves, and whether that has a new UID.
    let ops = |n: &str| -> Vec<(Op, String, bool)> {
        vec![
            (
                common::create(&format!("New {n}")),
                format!("New {n}"),
                true,
            ),
            (
                Op::CreateAt {
                    task: NewTask {
                        parent: Some(uid("u1")),
                        ..NewTask::plain("inbox", &format!("Item {n}"))
                    },
                    anchor: uid("s1"),
                    placement: Placement::After,
                },
                format!("Item {n}"),
                true,
            ),
            (Op::Clone { uid: uid("u4") }, uid("Four"), true),
            (
                edit_title("u2", &format!("Two {n}")),
                format!("Two {n}"),
                false,
            ),
            (
                Op::Save {
                    uid: uid("u5"),
                    changes: title(&format!("Five {n}")),
                    to: None,
                },
                format!("Five {n}"),
                false,
            ),
        ]
    };
    let moves = [
        (
            Op::Move {
                uid: uid("u1"),
                to: uid("work"),
            },
            "One",
            true,
        ),
        (
            Op::Save {
                uid: uid("u3"),
                changes: title("Three moved"),
                to: Some(uid("work")),
            },
            "Three moved",
            true,
        ),
        (
            Op::Reparent {
                uid: uid("u4"),
                collection: uid("inbox"),
                parent: Some(uid("u2")),
            },
            "Four",
            false,
        ),
    ];
    let mut td = TestDaemon::start(&fx);
    let mut seen = Vec::new();
    for hold in [false, true] {
        let c = td.client();
        let job = hold.then(|| td.handle().hold_long(LongKind::Test));
        let mut all = ops(if hold { "b" } else { "a" });
        if hold {
            all.extend(moves.iter().map(|(o, t, n)| (o.clone(), t.to_string(), *n)));
        }
        for (op, title, new) in all {
            let rid = c.next_request_id();
            let r = common::submit_at(&c, common::based(&c), &rid, op.clone()).unwrap();
            let state = if hold {
                WriteOutcome::Queued
            } else {
                WriteOutcome::Applied
            };
            assert_eq!(r.outcome, state, "{op:?}");
            let left = r.task.unwrap_or_else(|| panic!("{op:?}"));
            assert_eq!(left.uid.len() > 2, new, "{op:?}");
            let again = common::submit_at(&c, common::based(&c), &rid, op.clone()).unwrap();
            assert_eq!(again.task.as_ref(), Some(&left), "asked again: {op:?}");
            let snap = snapshot_until(&c, "the row", |s| {
                s.tasks
                    .iter()
                    .any(|t| t.task.uid == left.uid && t.rev == left.rev)
            });
            assert_eq!(task(&snap, &left.uid).task.summary, title);
            seen.push((rid, op, left));
        }
        drop(job);
        snapshot_until(&c, "the drain", |s| s.tasks.iter().all(|t| !t.pending));
    }
    drop(td);
    td = TestDaemon::start(&fx);
    let c = td.client();
    for (rid, op, left) in seen {
        let again = common::submit_at(&c, common::based(&c), &rid, op.clone()).unwrap();
        assert_eq!(again.message, "already applied");
        assert_eq!(again.task, Some(left), "after a restart: {op:?}");
    }
}

#[test]
fn a_delete_an_undo_and_a_redo_name_no_task() {
    let fx = fx();
    let td = TestDaemon::start(&fx);
    let c = td.client();
    assert_eq!(
        submit(&c, Op::Delete { uid: "u2".into() }).unwrap().task,
        None
    );
    assert_eq!(undo(&c).unwrap().task, None);
    let job = td.handle().hold_long(LongKind::Test);
    let rid = c.next_request_id();
    let create = || common::create("Withdrawn");
    let made = common::submit_at(&c, common::based(&c), &rid, create()).unwrap();
    assert!(made.task.is_some());
    assert_eq!(undo(&c).unwrap().task, None);
    // The queued redo has the entry of a first create.
    let redo_id = c.next_request_id();
    let redo = |c: &Client| -> twydo_daemon::protocol::methods::WriteResult {
        let params = twydo_daemon::protocol::methods::UndoParams {
            session: c.session().unwrap(),
            request_id: redo_id.clone(),
        };
        c.call("op.redo", params).unwrap()
    };
    let queued = redo(&c);
    assert_eq!((queued.outcome, queued.task), (WriteOutcome::Queued, None));
    drop(job);
    drop(td);
    let td = TestDaemon::start(&fx);
    let c = td.client();
    let again = redo(&c);
    assert_eq!(again.message, "already applied");
    assert_eq!(again.task, None);
    let withdrawn = common::submit_at(&c, common::based(&c), &rid, create()).unwrap();
    assert_eq!(withdrawn.message, "already queued; since undone");
    assert_eq!(withdrawn.task, None);
}

#[test]
fn an_outside_lock_at_drain_leaves_items_for_the_next_drain() {
    let fx = fx();
    let td = TestDaemon::start(&fx);
    let c = td.client();
    let job = td.handle().hold_long(LongKind::Test);
    let q = submit(&c, edit_title("u1", "Renamed")).unwrap();
    let outside = VdirLock::exclusive(&state_dir(&fx)).unwrap();
    drop(job);
    assert_eq!(op_get(&c, Some(&q.op_id), None), OpState::Pending);
    drop(outside);
    // Not an error: the status names no drain problem.
    let st: StatusView = c.call("status.get", empty()).unwrap();
    assert_eq!(st.drain_error, None);
    drop(td.handle().hold_long(LongKind::Test));
    assert!(matches!(
        op_get(&c, Some(&q.op_id), None),
        OpState::Applied { .. }
    ));
    assert!(fx.read("inbox/u1.ics").contains("SUMMARY:Renamed"));
}

#[test]
fn queued_items_left_by_an_earlier_daemon_drain_at_startup() {
    let fx = fx();
    let cfg = fx.config();
    let state = state_dir(&fx);
    {
        // A sync of an earlier owner holds the vdir: the edit is queued.
        let _lock = VdirLock::shared(&state).unwrap();
        queue_op(
            &cfg,
            &fx.snapshot(),
            &edit_title("u1", "Renamed"),
            "One",
            Some(RequestRef {
                session: "s-earlier".into(),
                request_id: "s-earlier-1-1".into(),
            }),
            chrono::Utc::now(),
        );
    }
    assert_eq!(queue_len(&fx), 1);
    let td = TestDaemon::start(&fx);
    let c = td.client();
    assert!(fx.read("inbox/u1.ics").contains("SUMMARY:Renamed"));
    assert_eq!(queue_len(&fx), 0);
    assert!(matches!(
        op_get(&c, None, Some("s-earlier-1-1")),
        OpState::Applied { .. }
    ));
    let u1 = task(&snapshot(&c), "u1").clone();
    assert_eq!(u1.task.summary, "Renamed");
    assert!(!u1.pending);
}

#[test]
fn an_edit_queued_while_the_drain_runs_is_drained_after_the_job() {
    use std::sync::mpsc;
    use std::sync::{Arc, Mutex};
    let fx = fx();
    let (entered_tx, entered_rx) = mpsc::channel::<()>();
    let (go_tx, go_rx) = mpsc::channel::<()>();
    // The first drain after its last pass waits for `go`: the job still holds the lane.
    let gate = Arc::new(Mutex::new(Some((entered_tx, go_rx))));
    let td = TestDaemon::start_with(&fx, |o| {
        let gate = Arc::clone(&gate);
        o.after_drain_passes = Some(Arc::new(move || {
            let taken = gate.lock().unwrap().take();
            if let Some((tx, rx)) = taken {
                tx.send(()).unwrap();
                let _ = rx.recv_timeout(BOUND);
            }
        }));
    });
    let c = td.client();
    let _: serde_json::Value = c.call("events.subscribe", empty()).unwrap();
    let job = td.handle().hold_long(LongKind::Test);
    let a = submit(&c, edit_title("u1", "Renamed")).unwrap();
    assert_eq!(a.outcome, WriteOutcome::Queued);
    std::thread::scope(|scope| {
        let ending = scope.spawn(move || drop(job));
        entered_rx
            .recv_timeout(BOUND)
            .expect("the drain never reached its end");
        assert_eq!(
            td.handle().lane_for_test().current_long(),
            Some(LongKind::Test)
        );
        let b = submit(&c, edit_title("u2", "Late")).unwrap();
        assert_eq!(b.outcome, WriteOutcome::Queued);
        go_tx.send(()).unwrap();
        ending.join().unwrap();
        let (_, state) = op_finished(&c, &b.op_id);
        assert!(matches!(state, OpState::Applied { .. }), "{state:?}");
    });
    assert!(fx.read("inbox/u1.ics").contains("SUMMARY:Renamed"));
    assert!(fx.read("inbox/u2.ics").contains("SUMMARY:Late"));
    snapshot_until(&c, "the late edit stays pending", |s| {
        !task(s, "u2").pending && task(s, "u2").task.summary == "Late"
    });
    assert_eq!(queue_len(&fx), 0);
}

#[test]
fn an_undo_during_a_background_drain_that_refuses_its_item_does_not_deadlock() {
    use std::sync::mpsc;
    use std::sync::{Arc, Mutex};
    let fx = fx();
    let (entered_tx, entered_rx) = mpsc::channel::<()>();
    let (go_tx, go_rx) = mpsc::channel::<()>();
    // The background drain waits after its passes, still holding the write lane.
    let gate = Arc::new(Mutex::new(Some((entered_tx, go_rx))));
    let td = TestDaemon::start_with(&fx, |o| {
        let gate = Arc::clone(&gate);
        o.after_drain_passes = Some(Arc::new(move || {
            let taken = gate.lock().unwrap().take();
            if let Some((tx, rx)) = taken {
                tx.send(()).unwrap();
                let _ = rx.recv_timeout(BOUND);
            }
        }));
    });
    let c = td.client();
    // An outside lock holder: the edit is queued, then made stale before the drain sees it.
    let lock = VdirLock::exclusive(&state_dir(&fx)).unwrap();
    let r = submit(&c, edit_title("u1", "Renamed")).unwrap();
    assert_eq!(r.outcome, WriteOutcome::Queued);
    fx.write("inbox/u1.ics", &todo_ics("u1", "Outside", None));
    drop(lock);
    entered_rx
        .recv_timeout(BOUND)
        .expect("the background drain never finished its passes");
    let caller = c.caller();
    let params = twydo_daemon::protocol::methods::UndoParams {
        session: c.session().unwrap(),
        request_id: c.next_request_id(),
    };
    let (done_tx, done_rx) = mpsc::channel();
    std::thread::spawn(move || {
        let r = caller.call::<_, twydo_daemon::protocol::methods::WriteResult>("op.undo", params);
        let _ = done_tx.send(r);
    });
    // Let the undo take its session and wait for the lane, then let the drain go on.
    std::thread::sleep(Duration::from_millis(200));
    go_tx.send(()).unwrap();
    let undone = done_rx
        .recv_timeout(BOUND)
        .expect("the undo never returned: the drain and the undo deadlocked");
    // The refused edit left the undo stack: nothing is left to undo.
    assert_eq!(kind(&undone.unwrap_err()), ErrorKind::Invalid);
    // Writes still go through.
    let w = submit(&c, edit_title("u2", "After")).unwrap();
    assert_eq!(w.outcome, WriteOutcome::Applied);
}

#[test]
fn a_resent_undo_that_withdrew_a_queued_edit_is_answered_after_a_restart() {
    let fx = fx();
    let (edit_rid, undo_rid);
    {
        let td = TestDaemon::start(&fx);
        let c = td.client();
        let job = td.handle().hold_long(LongKind::Test);
        edit_rid = c.next_request_id();
        let q = common::submit_at(&c, common::based(&c), &edit_rid, edit_title("u1", "Queued"))
            .unwrap();
        assert_eq!(q.outcome, WriteOutcome::Queued);
        undo_rid = c.next_request_id();
        let u = common::undo_with(&c, &undo_rid).unwrap();
        assert_eq!(u.outcome, WriteOutcome::Applied);
        drop(job);
    }
    let td = TestDaemon::start(&fx);
    let c = td.client();
    let later = submit(&c, edit_title("u1", "Later")).unwrap();
    assert_eq!(later.outcome, WriteOutcome::Applied);
    // Resent from the new session: answered from disk, the later edit stays.
    let again = common::undo_with(&c, &undo_rid).unwrap();
    assert_eq!(again.outcome, WriteOutcome::Applied);
    assert_eq!(again.message, "already undone");
    assert_eq!(task(&snapshot(&c), "u1").task.summary, "Later");
    // The withdrawn edit's own request is not run again either.
    let edit =
        common::submit_at(&c, common::based(&c), &edit_rid, edit_title("u1", "Queued")).unwrap();
    assert_eq!(edit.outcome, WriteOutcome::Queued);
    assert_eq!(op_get(&c, Some(&edit.op_id), None), OpState::Cancelled);
    assert_eq!(op_get(&c, None, Some(&edit_rid)), OpState::Cancelled);
    assert_eq!(task(&snapshot(&c), "u1").task.summary, "Later");
    assert_eq!(queue_len(&fx), 0);
}

#[test]
fn a_resent_undo_cut_short_by_a_crash_is_refused_not_rerun() {
    use twydo_core::store::queue::{Cancellation, FORMAT};
    let fx = fx();
    let td = TestDaemon::start(&fx);
    let c = td.client();
    let _: serde_json::Value = c.call("events.subscribe", empty()).unwrap();
    let job = td.handle().hold_long(LongKind::Test);
    let q = submit(&c, edit_title("u1", "Queued")).unwrap();
    assert_eq!(q.outcome, WriteOutcome::Queued);
    // The record an undo writes before removing the item, left alone by a crash.
    let queue = Queue::existing(&state_dir(&fx)).unwrap();
    let item = queue.list().unwrap().remove(0);
    let rec = Cancellation {
        format: FORMAT,
        item: item.clone(),
        by: Some(RequestRef {
            session: "s-gone".into(),
            request_id: "s-gone-1-1".into(),
        }),
        at: chrono::Utc::now(),
    };
    let dir = state_dir(&fx).join("queue/cancelled");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join(format!("{}.json", item.id)),
        serde_json::to_vec(&rec).unwrap(),
    )
    .unwrap();
    let e = common::undo_with(&c, "s-gone-1-1").unwrap_err();
    assert_eq!(kind(&e), ErrorKind::Blocked);
    // Nothing was undone: the edit is still queued and drains when the job ends.
    assert_eq!(queue_len(&fx), 1);
    drop(job);
    let (_, state) = op_finished(&c, &q.op_id);
    assert!(matches!(state, OpState::Applied { .. }), "{state:?}");
}

#[test]
fn an_undo_names_the_step_it_reverted_when_a_drain_refuses_one_meanwhile() {
    use std::sync::mpsc;
    use std::sync::{Arc, Mutex};
    let fx = fx();
    let (entered_tx, entered_rx) = mpsc::channel::<()>();
    let (go_tx, go_rx) = mpsc::channel::<()>();
    // Armed below: the background drain then waits before its passes, holding the lane.
    type Gate = Option<(mpsc::Sender<()>, mpsc::Receiver<()>)>;
    let gate: Arc<Mutex<Gate>> = Arc::new(Mutex::new(None));
    let td = TestDaemon::start_with(&fx, |o| {
        let gate = Arc::clone(&gate);
        o.before_drain_passes = Some(Arc::new(move || {
            let taken = gate.lock().unwrap().take();
            if let Some((tx, rx)) = taken {
                tx.send(()).unwrap();
                let _ = rx.recv_timeout(BOUND);
            }
        }));
    });
    let c = td.client();
    let first = submit(&c, edit_title("u1", "First")).unwrap();
    assert_eq!(first.outcome, WriteOutcome::Applied);
    *gate.lock().unwrap() = Some((entered_tx, go_rx));
    // An outside lock holder: the second edit is queued; the drainer picks it up.
    let lock = VdirLock::exclusive(&state_dir(&fx)).unwrap();
    let second = submit(&c, edit_title("u2", "Second")).unwrap();
    assert_eq!(second.outcome, WriteOutcome::Queued);
    entered_rx
        .recv_timeout(BOUND)
        .expect("the background drain never started");
    // Made stale before the drain sees it: the drain will refuse it.
    fx.write("inbox/u2.ics", &todo_ics("u2", "Outside", None));
    drop(lock);
    let caller = c.caller();
    let params = twydo_daemon::protocol::methods::UndoParams {
        session: c.session().unwrap(),
        request_id: c.next_request_id(),
    };
    let (done_tx, done_rx) = mpsc::channel();
    std::thread::spawn(move || {
        let r = caller.call::<_, twydo_daemon::protocol::methods::WriteResult>("op.undo", params);
        let _ = done_tx.send(r);
    });
    // Let the undo take its session and wait for the lane, then let the drain refuse.
    std::thread::sleep(Duration::from_millis(200));
    go_tx.send(()).unwrap();
    let undone = done_rx.recv_timeout(BOUND).unwrap().unwrap();
    // The store skipped the refused edit and reverted the first one; the reply says so.
    assert_eq!(undone.outcome, WriteOutcome::Applied);
    let undid = undone.undid.expect("names what it undid");
    assert_eq!(undid.op_id, Some(first.op_id.clone()));
    assert!(undone.message.contains("One"), "{}", undone.message);
    assert_eq!(task(&snapshot(&c), "u1").task.summary, "One");
    // Redo names it too.
    let redone = common::redo(&c).unwrap();
    assert_eq!(
        redone.undid.expect("names what it redid").op_id,
        Some(undone.op_id.clone())
    );
    assert_eq!(task(&snapshot(&c), "u1").task.summary, "First");
}

/// Final review: with no long job, an outside holder of the vdir lock leaves the overlay
/// refresher waiting in a reload (`request_overlay_publish`'s reload path). Shutdown still
/// finishes within its bound, and nothing is published after it.
#[test]
fn shutdown_does_not_wait_for_a_reload_stuck_behind_an_outside_lock() {
    let fx = fx();
    let td = TestDaemon::start(&fx);
    let c = td.client();
    let lock = VdirLock::exclusive(&state_dir(&fx)).unwrap();
    // No long job: the edit is queued (the vdir is busy) and its overlay reloads the vdir,
    // which waits for the lock.
    let r = submit(&c, edit_title("u1", "Renamed")).unwrap();
    assert_eq!(r.outcome, WriteOutcome::Queued);
    assert!(
        !td.handle()
            .refresher_idle_for_test(Duration::from_millis(300)),
        "the refresher must be waiting for the vdir lock"
    );
    let publisher = td.handle().publisher_for_test();
    let before = publisher.current().0;
    let t = Instant::now();
    td.handle().shutdown();
    assert!(t.elapsed() < BOUND, "shutdown took {:?}", t.elapsed());
    drop(lock);
    // The refresher gets the lock now; the closed publisher must publish nothing.
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(publisher.current().0, before);
    assert!(fx.read("inbox/u1.ics").contains("SUMMARY:One"));
}

#[test]
fn a_last_day_repeat_is_applied_by_the_sync_runners_drain() {
    use twydo_core::edit::{Due, NewTask, Op};
    let fx = fx();
    let dir = fx.vdir().parent().unwrap().to_path_buf();
    let gate = dir.join("gate");
    let entered = dir.join("entered");
    std::fs::write(&gate, "").unwrap();
    let body = format!(
        "touch '{}'\nwhile [ -e '{}' ]; do sleep 0.05; done\necho 'Syncing twydo/inbox' >&2\nexit 0",
        entered.display(),
        gate.display()
    );
    let td = TestDaemon::start_cfg(&fx, fx.with_sync(&body), |_| {});
    let c = td.client();
    let _: serde_json::Value = c.call("events.subscribe", empty()).unwrap();
    let _: serde_json::Value = c
        .call(
            "sync.run",
            twydo_daemon::protocol::sync::SyncRunParams {
                request_id: c.next_request_id(),
                force_delete: Vec::new(),
                discover: false,
            },
        )
        .unwrap();
    let t = Instant::now();
    while !entered.exists() {
        assert!(t.elapsed() < BOUND, "the sync never started");
        std::thread::sleep(Duration::from_millis(10));
    }
    let day = chrono::NaiveDate::from_ymd_opt(2030, 1, 31).unwrap();
    let op = Op::Create(NewTask {
        due: Some(Due::Date(day)),
        repeat: twydo_core::repeatinput::parse("last day", day, &[]).unwrap(),
        ..NewTask::plain("inbox", "Monthly end")
    });
    let a = submit(&c, op).unwrap();
    assert_eq!(a.outcome, WriteOutcome::Queued);
    std::fs::remove_file(&gate).unwrap();
    let (_, state) = op_finished(&c, &a.op_id);
    assert!(matches!(state, OpState::Applied { .. }), "{state:?}");
    assert_eq!(count_titled(&td, "Monthly end"), 1);
}

#[test]
fn a_queued_field_edit_keeps_to_its_occurrence() {
    let fx = fx();
    let with_stamp =
        todo_ics("u1", "One", None).replace("END:VTODO", "X-TWYDO-OCCURRENCE:second\r\nEND:VTODO");
    fx.write("inbox/u1.ics", &with_stamp);
    let td = TestDaemon::start(&fx);
    let c = td.client();
    let _: serde_json::Value = c.call("events.subscribe", empty()).unwrap();
    let job = td.handle().hold_long(LongKind::Test);
    let amount = |stamp: &str| Op::Edit {
        uid: "u1".into(),
        changes: vec![Change::SetField {
            name: "Amount".into(),
            value: Some("214.50 PLN".into()),
            per: None,
            occurrence: Some(stamp.into()),
        }],
    };
    let err = submit(&c, amount("first")).unwrap_err();
    assert!(
        err.to_string()
            .contains("was for an occurrence that is now completed"),
        "{err}"
    );
    assert_eq!(queue_len(&fx), 0);
    let r = submit(&c, amount("second")).unwrap();
    assert_eq!(r.outcome, WriteOutcome::Queued);
    drop(job);
    let (_, state) = op_finished(&c, &r.op_id);
    assert!(matches!(state, OpState::Applied { .. }), "{state:?}");
    let after = fx.read("inbox/u1.ics");
    assert!(
        after.contains("X-TWYDO-FIELD;X-NAME=Amount;X-PER=OCCURRENCE:214.50 PLN"),
        "{after}"
    );
}

const AMOUNT: &str = "X-TWYDO-FIELD;X-NAME=Amount;X-PER=OCCURRENCE:";
const SUPPLIER: &str = "X-TWYDO-FIELD;X-NAME=Supplier;X-PER=SERIES:billing@supplier.example";

/// A monthly task `u1` of the occurrence `first` with these field lines.
fn bill(fields: &[&str]) -> Fixture {
    let fx = fx();
    let mut lines = vec![
        "DUE;VALUE=DATE:20300105",
        "RRULE:FREQ=MONTHLY;BYMONTHDAY=5",
        "X-TWYDO-OCCURRENCE:first",
    ];
    lines.extend(fields);
    lines.push("END:VTODO");
    let text = todo_ics("u1", "One", None).replace("END:VTODO", &lines.join("\r\n"));
    fx.write("inbox/u1.ics", &text);
    fx
}

fn set_field(name: &str, value: Option<&str>, per: Option<Per>, stamp: &str) -> Change {
    Change::SetField {
        name: name.into(),
        value: value.map(Into::into),
        per,
        occurrence: Some(stamp.into()),
    }
}

fn edit_field(change: Change) -> Op {
    Op::Edit {
        uid: "u1".into(),
        changes: vec![change],
    }
}

/// Completes `u1` as another writer of the vdir, past the daemon's queue.
fn complete_elsewhere(fx: &Fixture) {
    let cfg = fx.config();
    let writer = Writer::open(&cfg).unwrap();
    let now = chrono::Utc::now();
    let op = Op::Complete { uid: "u1".into() };
    let prepared = writer.plan(&fx.snapshot(), &op, now).unwrap();
    let ctx = Ctx {
        now,
        request: None,
        config: &cfg,
    };
    writer
        .lock_waiting()
        .unwrap()
        .commit(prepared, &ctx)
        .unwrap();
}

/// The one completed copy of `u1`.
fn copy_of_u1(fx: &Fixture) -> String {
    let found: Vec<String> = std::fs::read_dir(fx.vdir().join("inbox"))
        .unwrap()
        .map(|f| std::fs::read_to_string(f.unwrap().path()).unwrap_or_default())
        .filter(|t| t.contains("X-TWYDO-COPY-OF:u1\r\n"))
        .collect();
    assert_eq!(found.len(), 1, "{found:?}");
    found[0].clone()
}

fn assert_line(text: &str, line: &str) {
    assert!(text.lines().any(|l| l == line), "{line}: {text}");
}

#[test]
fn a_queued_amount_is_refused_after_the_task_advanced() {
    let amount = format!("{AMOUNT}214.50 PLN");
    let unclear = "X-TWYDO-FIELD;X-NAME=Amount:214.50 PLN";
    let cases: [(&str, Vec<&str>, Change); 6] = [
        (
            "a value",
            vec![&amount],
            set_field("Amount", Some("1"), None, "first"),
        ),
        (
            "a removal",
            vec![&amount],
            Change::RemoveField {
                name: "Amount".into(),
                occurrence: Some("first".into()),
            },
        ),
        (
            "to every time",
            vec![&amount],
            set_field("Amount", None, Some(Per::Series), "first"),
        ),
        (
            "to this time",
            vec![SUPPLIER],
            set_field("Supplier", None, Some(Per::Occurrence), "first"),
        ),
        (
            "a kind for an unclear one",
            vec![unclear],
            set_field("Amount", None, Some(Per::Series), "first"),
        ),
        (
            "a first field",
            vec![],
            set_field("Amount", Some("1"), None, "first"),
        ),
    ];
    for (what, fields, change) in cases {
        let fx = bill(&fields);
        let td = TestDaemon::start(&fx);
        let c = td.client();
        let _: serde_json::Value = c.call("events.subscribe", empty()).unwrap();
        let job = td.handle().hold_long(LongKind::Test);
        let r = submit(&c, edit_field(change)).unwrap();
        assert_eq!(r.outcome, WriteOutcome::Queued, "{what}");
        complete_elsewhere(&fx);
        let completed = fx.read("inbox/u1.ics");
        drop(job);
        let (_, state) = op_finished(&c, &r.op_id);
        assert!(
            matches!(state, OpState::Refused { .. }),
            "{what}: {state:?}"
        );
        assert_eq!(fx.read("inbox/u1.ics"), completed, "{what}");

        let copy = copy_of_u1(&fx);
        let stamp = completed
            .lines()
            .find_map(|l| l.strip_prefix("X-TWYDO-OCCURRENCE:"))
            .unwrap();
        assert_ne!(stamp, "first", "{what}");
        assert_line(&copy, "X-TWYDO-OCCURRENCE:first");
        for field in fields {
            assert_line(&copy, field);
            let live = if field == amount { AMOUNT } else { field };
            assert_line(&completed, live);
        }
    }
}

/// Queues a completion of `u1` and, from a second client, an amount for the occurrence the
/// pending row shows. Returns the two clients and op ids.
fn queued_completion_then_amount(td: &TestDaemon) -> [(Client, String); 2] {
    let (first, second) = (td.client(), td.client());
    let done = submit(&first, Op::Complete { uid: "u1".into() }).unwrap();
    assert_eq!(done.outcome, WriteOutcome::Queued);
    let snap = snapshot_until(&second, "the completion is not shown pending", |s| {
        task(s, "u1").task.occurrence.as_deref() != Some("first")
    });
    let stamp = task(&snap, "u1").task.occurrence.clone().unwrap();
    let change = set_field("Amount", Some("230.00 PLN"), None, &stamp);
    let amount = submit(&second, edit_field(change)).unwrap();
    assert_eq!(amount.outcome, WriteOutcome::Queued);
    [(first, done.op_id), (second, amount.op_id)]
}

fn assert_amount_landed(fx: &Fixture, c: &Client, ids: [&str; 2]) {
    for id in ids {
        let state = op_get(c, Some(id), None);
        assert!(matches!(state, OpState::Applied { .. }), "{state:?}");
    }
    assert_line(&fx.read("inbox/u1.ics"), &format!("{AMOUNT}230.00 PLN"));
    assert_line(&copy_of_u1(fx), &format!("{AMOUNT}214.50 PLN"));
}

#[test]
fn an_edit_on_a_queued_completion_lands_only_with_it() {
    let amount = format!("{AMOUNT}214.50 PLN");

    let fx = bill(&[&amount]);
    let td = TestDaemon::start(&fx);
    let job = td.handle().hold_long(LongKind::Test);
    let [(c, done), (_, edit)] = queued_completion_then_amount(&td);
    drop(job);
    assert_amount_landed(&fx, &c, [&done, &edit]);

    // Left by a daemon that stopped before it could drain.
    let fx = bill(&[&amount]);
    let td = TestDaemon::start(&fx);
    let job = td.handle().hold_long(LongKind::Test);
    let [(_, done), (_, edit)] = queued_completion_then_amount(&td);
    let lock = VdirLock::shared(&state_dir(&fx)).unwrap();
    td.handle().shutdown();
    drop(job);
    drop(td);
    assert_eq!(queue_len(&fx), 2);
    drop(lock);
    let td = TestDaemon::start(&fx);
    assert_amount_landed(&fx, &td.client(), [&done, &edit]);

    let fx = bill(&[&amount]);
    let td = TestDaemon::start(&fx);
    let job = td.handle().hold_long(LongKind::Test);
    let before = fx.read("inbox/u1.ics");
    let [(c, done), (_, edit)] = queued_completion_then_amount(&td);
    assert_eq!(undo(&c).unwrap().op_id, done);
    drop(job);
    let state = op_get(&c, Some(&edit), None);
    assert!(matches!(state, OpState::Refused { .. }), "{state:?}");
    assert_eq!(fx.read("inbox/u1.ics"), before);
}
