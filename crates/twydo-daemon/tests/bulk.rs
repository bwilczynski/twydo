//! One change to several tasks through the daemon: the answer, replays, the queue, undo and
//! `op.check`. Synthetic fixture content.

mod common;

use std::time::{Duration, Instant};

use common::{Fixture, TestDaemon, based, empty, err_data, kind, redo, snapshot, submit_at, undo};
use twydo_core::edit::{BulkChange, Op};
use twydo_daemon::client::Client;
use twydo_daemon::protocol::admin::JournalRevertParams;
use twydo_daemon::protocol::methods::{
    BulkResult, CheckParams, CheckResult, OpGetParams, OpState, StatusView, WriteOutcome,
    WriteResult,
};
use twydo_daemon::protocol::rpc::ErrorKind;
use twydo_daemon::server::lane::LongKind;

/// Two parents make a task read-only.
const LOCKED: &str = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Synthetic//EN\r\nBEGIN:VTODO\r\n\
    UID:locked\r\nSUMMARY:Locked\r\nRELATED-TO;RELTYPE=PARENT:x\r\nRELATED-TO;RELTYPE=PARENT:y\r\n\
    END:VTODO\r\nEND:VCALENDAR\r\n";

/// A family in the inbox, a plain task, a read-only one, and one that is in work already.
fn fx() -> Fixture {
    let fx = Fixture::new(&[
        ("inbox", "p", "Trip", None),
        ("inbox", "s", "Pack", Some("p")),
        ("inbox", "a", "Call", None),
        ("work", "w", "Report", None),
    ]);
    fx.write("inbox/locked.ics", LOCKED);
    fx
}

fn bulk(uids: &[&str], change: BulkChange) -> Op {
    Op::Bulk {
        uids: uids.iter().map(ToString::to_string).collect(),
        change,
    }
}

fn to_work() -> Op {
    bulk(
        &["p", "a", "locked", "w"],
        BulkChange::MoveTo("work".into()),
    )
}

fn send(c: &Client, rid: &str, op: Op) -> WriteResult {
    submit_at(c, based(c), rid, op).unwrap()
}

fn list_of(c: &Client, title: &str) -> String {
    let s = snapshot(c);
    let t = s.tasks.iter().find(|t| t.task.summary == title);
    t.unwrap_or_else(|| panic!("no {title}"))
        .task
        .collection
        .clone()
}

/// `bulk` names every moved task as the snapshot then has it.
fn assert_moved(c: &Client, b: &BulkResult) {
    assert_eq!((b.changed, b.unchanged), (2, 1));
    let skipped: Vec<&str> = b.skipped.iter().map(|s| s.uid.as_str()).collect();
    assert_eq!(skipped, ["locked"]);
    let mut from: Vec<&str> = b.moved.iter().map(|m| m.from.as_str()).collect();
    from.sort_unstable();
    assert_eq!(from, ["a", "p", "s"]);
    let s = snapshot(c);
    for m in &b.moved {
        let t = s.tasks.iter().find(|t| t.task.uid == m.uid).expect("moved");
        assert_eq!(t.task.collection, "work");
    }
}

fn until(what: &str, mut ok: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(5);
    while !ok() {
        assert!(Instant::now() < end, "{what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn an_applied_answer_is_the_same_when_asked_again() {
    let fx = fx();
    let first = {
        let td = TestDaemon::start(&fx);
        let c = td.client();
        let r = send(&c, "B1", to_work());
        assert_eq!(r.outcome, WriteOutcome::Applied);
        assert_eq!(
            r.message,
            "skipped 1 (read-only), moved 2 to work, 1 already there · u undo"
        );
        assert!(r.task.is_none() && r.created.is_none());
        assert_moved(&c, r.bulk.as_ref().unwrap());
        assert_eq!(send(&c, "B1", to_work()).bulk, r.bulk);
        r
    };
    let td = TestDaemon::start(&fx);
    let again = send(&td.client(), "B1", to_work());
    assert_eq!((again.op_id, again.bulk), (first.op_id, first.bulk));
}

#[test]
fn a_task_that_became_read_only_unseen_stops_an_immediate_edit() {
    let copy = |uid: &str| {
        format!(
            "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Synthetic//EN\r\nBEGIN:VTODO\r\n\
             UID:{uid}\r\nSUMMARY:Copy\r\nEND:VTODO\r\nEND:VCALENDAR\r\n"
        )
    };
    let tags = BulkChange::Tags {
        add: vec!["film".into()],
        remove: vec![],
    };
    // A second file with the UID of a named task, or of a subtask that goes along.
    for (twin, op) in [
        ("a", bulk(&["a", "p"], tags)),
        ("s", bulk(&["a", "p"], BulkChange::MoveTo("work".into()))),
    ] {
        let fx = fx();
        let td = TestDaemon::start(&fx);
        let c = td.client();
        let seen = based(&c);
        let before = fx.read("inbox/p.ics");
        fx.write("work/twin.ics", &copy(twin));
        let e = submit_at(&c, seen, "B1", op).unwrap_err();
        assert_eq!(err_data(&e).kind, ErrorKind::Blocked, "{e:?}");
        assert_eq!(fx.read("inbox/p.ics"), before);
        assert!(!fx.read("inbox/a.ics").contains("film"));
        assert!(undo(&c).is_err(), "nothing was written");
    }
}

#[test]
fn undo_and_redo_are_one_step_named_by_the_number_of_tasks() {
    let fx = fx();
    let td = TestDaemon::start(&fx);
    let c = td.client();
    let r = send(&c, "B1", to_work());
    let u = undo(&c).unwrap();
    assert_eq!((u.message.as_str(), &u.bulk), ("undone: 2 tasks", &None));
    for t in ["Trip", "Pack", "Call"] {
        assert_eq!(list_of(&c, t), "inbox", "{t}");
    }
    assert_eq!(redo(&c).unwrap().message, "redone: 2 tasks");
    assert_moved(&c, r.bulk.as_ref().unwrap());

    // By name, as `tdo op undo <id>` does.
    let r = send(&c, "B2", bulk(&["w"], BulkChange::MoveTo("inbox".into())));
    let params = JournalRevertParams {
        session: c.session().unwrap(),
        request_id: c.next_request_id(),
        op_id: r.op_id,
    };
    let named: WriteResult = c.call("journal.revert", params).unwrap();
    assert_eq!(named.message, "undone: 1 task");
    assert_eq!(list_of(&c, "Report"), "work");
}

#[test]
fn a_queued_answer_is_the_same_when_asked_again_and_once_applied() {
    let fx = fx();
    let td = TestDaemon::start(&fx);
    let c = td.client();
    let job = td.handle().hold_long(LongKind::Test);
    let r = send(&c, "B1", to_work());
    assert_eq!(r.outcome, WriteOutcome::Queued);
    assert_eq!(send(&c, "B1", to_work()).bulk, r.bulk);
    until("shown pending", || {
        let s = snapshot(&c);
        s.tasks
            .iter()
            .filter(|t| t.pending && t.task.collection == "work")
            .count()
            == 3
    });
    drop(job);
    until("applied", || snapshot(&c).tasks.iter().all(|t| !t.pending));
    assert_moved(&c, r.bulk.as_ref().unwrap());
    drop(td);
    let td = TestDaemon::start(&fx);
    assert_eq!(send(&td.client(), "B1", to_work()).bulk, r.bulk);
}

#[test]
fn a_queued_edit_is_withdrawn_by_undo_and_brought_back_by_redo() {
    let fx = fx();
    let td = TestDaemon::start(&fx);
    let c = td.client();
    let job = td.handle().hold_long(LongKind::Test);
    let r = send(&c, "B1", to_work());
    assert_eq!(undo(&c).unwrap().message, "undone: 2 tasks");
    assert_eq!(send(&c, "B1", to_work()).bulk, r.bulk, "as answered then");
    redo(&c).unwrap();
    drop(job);
    until("applied", || {
        let s = snapshot(&c);
        s.tasks
            .iter()
            .any(|t| t.task.summary == "Call" && t.task.collection == "work" && !t.pending)
    });
    assert_moved(&c, r.bulk.as_ref().unwrap());
}

#[test]
fn a_queued_edit_is_refused_whole_and_says_so() {
    let fx = fx();
    let td = TestDaemon::start(&fx);
    let c = td.client();
    let job = td.handle().hold_long(LongKind::Test);
    let change = BulkChange::Tags {
        add: vec!["movie".into()],
        remove: Vec::new(),
    };
    let r = send(&c, "B1", bulk(&["p", "a"], change));
    fx.write("inbox/a.ics", &common::todo_ics("a", "Call back", None));
    drop(job);
    let state = || -> OpState {
        let params = OpGetParams {
            op_id: Some(r.op_id.clone()),
            request_id: None,
        };
        c.call("op.get", params).unwrap()
    };
    until("refused", || !matches!(state(), OpState::Pending));
    let st: StatusView = c.call("status.get", empty()).unwrap();
    assert_eq!(
        st.refusals[0].message,
        "Not saved: 2 tasks, nothing was changed: one changed on another device; +#movie"
    );
    assert!(!fx.read("inbox/p.ics").contains("CATEGORIES"));
}

#[test]
fn an_edit_that_changes_nothing_is_refused_and_leaves_nothing_to_undo() {
    let fx = fx();
    let td = TestDaemon::start(&fx);
    let c = td.client();
    let op = bulk(&["w", "locked"], BulkChange::MoveTo("work".into()));
    let e = submit_at(&c, based(&c), "B1", op.clone()).unwrap_err();
    assert_eq!(kind(&e), ErrorKind::Blocked, "{:?}", err_data(&e));
    assert_eq!(
        e.to_string(),
        "nothing to change: skipped 1 (read-only), 1 is so already"
    );
    assert_eq!(undo(&c).unwrap_err().to_string(), "nothing to undo");
    let check = |op: Op| -> CheckResult {
        let params = CheckParams {
            based_on: based(&c),
            op,
        };
        c.call("op.check", params).unwrap()
    };
    assert!(!check(op).allowed);
    assert!(
        check(to_work()).allowed,
        "one that is left out does not refuse it"
    );
}
