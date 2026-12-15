//! One storage format per daemon: a changed `[storage] format` waits for a restart and changes
//! nothing; on the new format a valid write applies, queues and undoes end to end, its notices
//! survive a retried request, and unfinished legacy work is neither applied nor discarded.
//! Synthetic fixtures.

mod common;

use std::fs;
use std::time::{Duration, Instant};

use chrono::NaiveDate;
use chrono::Utc;
use common::{Fixture, TestDaemon, based, edit_title, empty, snapshot, submit, submit_at, undo};
use twydo_core::config::StorageFormat;
use twydo_core::edit::{Change, Due, NewTask, Op};
use twydo_core::store::fsio::VdirLock;
use twydo_core::store::journal::{Entry, Journal, Stage, Write};
use twydo_core::store::queue::Queue;
use twydo_daemon::client::Client;
use twydo_daemon::protocol::admin::JournalRevertParams;
use twydo_daemon::protocol::methods::{
    CheckParams, CheckResult, StatusView, SubmitParams, WriteOutcome, WriteResult,
};

fn fx() -> Fixture {
    Fixture::new(&[("c1", "u1", "One", None)])
}

fn config_text(fx: &Fixture, format: &str) -> String {
    format!(
        "vdir = {:?}\nstate_dir = {:?}\n[writes]\nmode = \"test\"\n[storage]\nformat = {format:?}\n",
        fx.vdir(),
        fx.config().state_dir(),
    )
}

fn write_config(fx: &Fixture, format: &str) {
    fs::write(fx.instance().config, config_text(fx, format)).unwrap();
}

fn status(c: &Client) -> StatusView {
    c.call("status.get", empty()).unwrap()
}

fn wait_restart_needed(c: &Client) -> StatusView {
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        let st = status(c);
        if !st.config.restart_needed.is_empty() {
            return st;
        }
        assert!(Instant::now() < deadline, "never reported: {st:?}");
        std::thread::sleep(Duration::from_millis(25));
    }
}

fn check(c: &Client) -> CheckResult {
    c.call(
        "op.check",
        CheckParams {
            based_on: based(c),
            op: edit_title("u1", "Changed"),
        },
    )
    .unwrap()
}

fn cfg_in(fx: &Fixture, format: StorageFormat) -> twydo_core::config::Config {
    let mut cfg = fx.config();
    cfg.storage.format = format;
    cfg
}

#[test]
fn a_live_flip_to_new_needs_a_restart_and_changes_nothing() {
    let fx = fx();
    write_config(&fx, "legacy");
    let td = TestDaemon::start(&fx);
    let c = td.client();
    write_config(&fx, "new");
    let st = wait_restart_needed(&c);
    assert_eq!(st.config.restart_needed, ["storage"]);
    // Still legacy everywhere: the check allows, the write and its undo apply.
    assert!(check(&c).allowed);
    let w = submit(&c, edit_title("u1", "Changed")).unwrap();
    assert_eq!(w.outcome, WriteOutcome::Applied);
    assert!(fx.read("c1/u1.ics").contains("SUMMARY:Changed"));
    assert_eq!(undo(&c).unwrap().outcome, WriteOutcome::Applied);
    assert!(fx.read("c1/u1.ics").contains("SUMMARY:One"));
}

#[test]
fn a_live_flip_to_legacy_needs_a_restart_and_changes_nothing() {
    let fx = fx();
    write_config(&fx, "new");
    let td = TestDaemon::start_cfg(&fx, cfg_in(&fx, StorageFormat::New), |_| {});
    let c = td.client();
    let before = fx.read("c1/u1.ics");
    write_config(&fx, "legacy");
    let st = wait_restart_needed(&c);
    assert_eq!(st.config.restart_needed, ["storage"]);
    // Still the new format everywhere: the check allows, the write and its undo apply.
    assert!(check(&c).allowed);
    let w = submit(&c, edit_title("u1", "Changed")).unwrap();
    assert_eq!(w.outcome, WriteOutcome::Applied);
    assert!(fx.read("c1/u1.ics").contains("SUMMARY:Changed"));
    assert_eq!(undo(&c).unwrap().outcome, WriteOutcome::Applied);
    assert_eq!(fx.read("c1/u1.ics"), before);
}

#[test]
fn a_valid_write_succeeds_end_to_end_on_the_new_format() {
    let fx = fx();
    let td = TestDaemon::start_cfg(&fx, cfg_in(&fx, StorageFormat::New), |_| {});
    let c = td.client();
    assert!(check(&c).allowed);
    let w = submit(&c, edit_title("u1", "Changed")).unwrap();
    assert_eq!(w.outcome, WriteOutcome::Applied);
    assert!(fx.read("c1/u1.ics").contains("SUMMARY:Changed"));
    let e = Journal::open(&fx.state())
        .unwrap()
        .get(&w.op_id)
        .unwrap()
        .unwrap();
    assert_eq!(e.storage, StorageFormat::New);
    assert_eq!(e.stage, Stage::Applied);
    // A create under it takes the first rank, and an undo takes it away again.
    let made = submit(
        &c,
        Op::Create(NewTask {
            parent: Some("u1".into()),
            ..NewTask::plain("c1", "Child")
        }),
    )
    .unwrap();
    let created = made.created.expect("the created task");
    assert!(
        fx.read(&format!("c1/{}.ics", created.uid))
            .contains("X-TWYDO-ORDER:1")
    );
    assert_eq!(undo(&c).unwrap().outcome, WriteOutcome::Applied);
    assert!(!fx.vdir().join(format!("c1/{}.ics", created.uid)).exists());
    assert_eq!(undo(&c).unwrap().outcome, WriteOutcome::Applied);
    assert!(fx.read("c1/u1.ics").contains("SUMMARY:One"));
}

fn task_ics(uid: &str, body: &str) -> String {
    format!(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//synthetic//EN\r\nBEGIN:VTODO\r\nUID:{uid}\r\n\
         SUMMARY:{uid}\r\n{body}END:VTODO\r\nEND:VCALENDAR\r\n"
    )
}

#[test]
fn create_edit_complete_and_undo_over_the_socket_on_the_new_format() {
    let fx = fx();
    fx.write(
        "c1/rep.ics",
        &task_ics(
            "rep",
            "DUE;VALUE=DATE:20270305\r\nRRULE:FREQ=MONTHLY;BYMONTHDAY=5\r\n",
        ),
    );
    let td = TestDaemon::start_cfg(&fx, cfg_in(&fx, StorageFormat::New), |_| {});
    let c = td.client();
    let journal = Journal::open(&fx.state()).unwrap();
    let kind = |w: &WriteResult| {
        let e = journal.get(&w.op_id).unwrap().unwrap();
        assert_eq!(e.storage, StorageFormat::New);
        e.kind
    };

    let made = submit(&c, Op::Create(NewTask::plain("c1", "Made"))).unwrap();
    assert_eq!(made.outcome, WriteOutcome::Applied);
    assert_eq!(kind(&made), "create");
    let uid = made.created.expect("the created task").uid;
    assert!(fx.read(&format!("c1/{uid}.ics")).contains("SUMMARY:Made"));

    let edited = submit(&c, edit_title(&uid, "Edited")).unwrap();
    assert_eq!(kind(&edited), "edit");
    assert!(fx.read(&format!("c1/{uid}.ics")).contains("SUMMARY:Edited"));

    // A repeating task completes into a completed copy and advances.
    let done = submit(&c, Op::Complete { uid: "rep".into() }).unwrap();
    assert_eq!(done.outcome, WriteOutcome::Applied);
    assert_eq!(kind(&done), "complete");
    let after = fx.read("c1/rep.ics");
    assert!(after.contains("DUE;VALUE=DATE:2027"), "{after}");
    assert!(
        !after.contains("DUE;VALUE=DATE:20270305"),
        "advanced: {after}"
    );
    let copies = journal.get(&done.op_id).unwrap().unwrap().uids;
    assert_eq!(copies.len(), 2, "{copies:?}");
    let copy = fx.read(&format!("c1/{}.ics", copies[1]));
    assert!(copy.contains("X-TWYDO-COPY-OF:rep"), "{copy}");
    assert!(copy.contains("STATUS:COMPLETED"), "{copy}");

    // Undo takes the three away, newest first.
    for _ in 0..3 {
        assert_eq!(undo(&c).unwrap().outcome, WriteOutcome::Applied);
    }
    assert!(fx.read("c1/rep.ics").contains("DUE;VALUE=DATE:20270305"));
    assert!(!fx.vdir().join(format!("c1/{}.ics", copies[1])).exists());
    assert!(!fx.vdir().join(format!("c1/{uid}.ics")).exists());
}

#[test]
fn check_returns_the_read_only_reason_on_the_new_format() {
    let fx = fx();
    let ro = task_ics("ro", "RDATE:20270401T100000Z\r\n");
    fx.write("c1/ro.ics", &ro);
    let td = TestDaemon::start_cfg(&fx, cfg_in(&fx, StorageFormat::New), |_| {});
    let c = td.client();
    let result: CheckResult = c
        .call(
            "op.check",
            CheckParams {
                based_on: based(&c),
                op: edit_title("ro", "Changed"),
            },
        )
        .unwrap();
    assert!(!result.allowed);
    assert_eq!(
        result.reason.as_deref(),
        Some("recurrence overrides or extra dates are not supported")
    );
    assert!(submit(&c, edit_title("ro", "Changed")).is_err());
    assert_eq!(fx.read("c1/ro.ics"), ro);
}

/// An edit whose start time the date-only due date cannot keep.
fn notice_edit() -> Op {
    Op::Edit {
        uid: "u1".into(),
        changes: vec![
            Change::Due(Some(Due::Date(
                NaiveDate::from_ymd_opt(2027, 4, 1).unwrap(),
            ))),
            Change::Start(Some(Due::Time(
                NaiveDate::from_ymd_opt(2027, 3, 30)
                    .unwrap()
                    .and_hms_opt(9, 0, 0)
                    .unwrap(),
            ))),
        ],
    }
}

const DROPPED: &str = "The start time was dropped: the due date has no time.";

#[test]
fn notices_reach_the_reply_and_survive_a_lost_reply_and_a_restart() {
    let fx = fx();
    let id;
    {
        let td = TestDaemon::start_cfg(&fx, cfg_in(&fx, StorageFormat::New), |_| {});
        let c = td.client();
        id = c.next_request_id();
        let w = submit_at(&c, based(&c), &id, notice_edit()).unwrap();
        assert_eq!(w.notices, [DROPPED]);
        let again = submit_at(&c, based(&c), &id, notice_edit()).unwrap();
        assert_eq!(again.notices, [DROPPED], "replayed in this epoch");
    }
    let td = TestDaemon::start_cfg(&fx, cfg_in(&fx, StorageFormat::New), |_| {});
    let c = td.client();
    let again = submit_at(&c, based(&c), &id, notice_edit()).unwrap();
    assert_eq!(again.message, "already applied");
    assert_eq!(again.notices, [DROPPED], "rehydrated from the journal");
    // An edit with nothing to say has no `notices` key at all.
    let raw: serde_json::Value = c
        .call(
            "op.submit",
            SubmitParams {
                session: c.session().expect("hello"),
                request_id: c.next_request_id(),
                based_on: based(&c),
                op: edit_title("u1", "Quiet"),
            },
        )
        .unwrap();
    assert!(raw.get("notices").is_none(), "{raw}");
}

#[test]
fn a_queued_write_keeps_its_notices_until_it_drains_and_after() {
    use twydo_daemon::server::lane::LongKind;
    let fx = fx();
    let td = TestDaemon::start_cfg(&fx, cfg_in(&fx, StorageFormat::New), |_| {});
    let c = td.client();
    let long = td.handle().hold_long(LongKind::Test);
    let id = c.next_request_id();
    let w = submit_at(&c, based(&c), &id, notice_edit()).unwrap();
    assert_eq!(w.outcome, WriteOutcome::Queued);
    assert_eq!(w.notices, [DROPPED]);
    let again = submit_at(&c, based(&c), &id, notice_edit()).unwrap();
    assert_eq!(again.notices, [DROPPED], "while queued");
    drop(long);
    let deadline = Instant::now() + Duration::from_secs(5);
    while !fx.read("c1/u1.ics").contains("DUE;VALUE=DATE:20270401") {
        assert!(Instant::now() < deadline, "never drained");
        std::thread::sleep(Duration::from_millis(25));
    }
    drop(c);
    drop(td);
    let td = TestDaemon::start_cfg(&fx, cfg_in(&fx, StorageFormat::New), |_| {});
    let c = td.client();
    let after = submit_at(&c, based(&c), &id, notice_edit()).unwrap();
    assert_eq!(after.notices, [DROPPED], "after it drained and a restart");
}

#[test]
fn legacy_replies_have_no_notices_key() {
    let fx = fx();
    let td = TestDaemon::start(&fx);
    let c = td.client();
    let raw: serde_json::Value = c
        .call(
            "op.submit",
            SubmitParams {
                session: c.session().expect("hello"),
                request_id: c.next_request_id(),
                based_on: based(&c),
                op: edit_title("u1", "Plain"),
            },
        )
        .unwrap();
    assert!(raw.get("notices").is_none(), "{raw}");
}

fn entry(id: &str, stage: Stage, rel: &str, before: Option<&str>, after: &str) -> Entry {
    Entry {
        notices: Vec::new(),
        format: 1,
        id: id.into(),
        created: Utc::now(),
        kind: "edit".into(),
        uids: vec!["u1".into()],
        stage,
        inverse_of: None,
        from_queue: None,
        request: None,
        synced: None,
        holds: Vec::new(),
        family: None,
        families: Vec::new(),
        writes: vec![Write {
            path: rel.into(),
            before: before.map(str::to_string),
            after: Some(after.into()),
        }],
        storage: Default::default(),
    }
}

#[test]
fn a_refused_revert_enqueues_nothing() {
    let fx = fx();
    let applied = fx.read("c1/u1.ics");
    Journal::open(&fx.state())
        .unwrap()
        .prepare(&entry(
            "20261101T120000Z-0000000a",
            Stage::Applied,
            "c1/u1.ics",
            Some("old"),
            &applied,
        ))
        .unwrap();
    let td = TestDaemon::start_cfg(&fx, cfg_in(&fx, StorageFormat::New), |_| {});
    let c = td.client();
    // Another process holds the vdir, so the revert would be queued, not applied.
    let _lock = VdirLock::shared(&fx.state()).unwrap();
    let err = c
        .call::<_, WriteResult>(
            "journal.revert",
            JournalRevertParams {
                session: c.session().expect("hello"),
                request_id: "rv1".into(),
                op_id: "20261101T120000Z-0000000a".into(),
            },
        )
        .unwrap_err();
    assert!(
        err.to_string()
            .contains("made under the legacy format; undo it there"),
        "{err}"
    );
    assert!(Queue::open(&fx.state()).unwrap().list().unwrap().is_empty());
    assert_eq!(fx.read("c1/u1.ics"), applied);
}

#[test]
fn unfinished_writes_are_reported_and_left_alone_on_the_new_format() {
    let fx = fx();
    let before = fx.read("c1/u1.ics");
    let id = "20261101T120000Z-0000000b";
    Journal::open(&fx.state())
        .unwrap()
        .prepare(&entry(id, Stage::Prepared, "c1/made.ics", None, "made"))
        .unwrap();
    let td = TestDaemon::start_cfg(&fx, cfg_in(&fx, StorageFormat::New), |_| {});
    let c = td.client();
    let st = status(&c);
    let why = st.drain_error.expect("reported");
    assert!(
        why.contains(&format!("journal entry {id}")) && why.contains("format = \"legacy\""),
        "{why}"
    );
    assert!(!fx.vdir().join("c1/made.ics").exists());
    assert_eq!(fx.read("c1/u1.ics"), before);
    let e = Journal::open(&fx.state())
        .unwrap()
        .get(id)
        .unwrap()
        .unwrap();
    assert_eq!(e.stage, Stage::Prepared);
    // Held legacy work refuses new writes before anything is stored.
    let err = submit(&c, edit_title("u1", "Changed")).unwrap_err();
    assert!(err.to_string().contains("format = \"legacy\""), "{err}");
    assert_eq!(fx.read("c1/u1.ics"), before);
    assert!(snapshot(&c).tasks.len() == 1);
    drop(td);
    // Under legacy the daemon finishes it.
    let td = TestDaemon::start_cfg(&fx, cfg_in(&fx, StorageFormat::Legacy), |_| {});
    let _ = td;
    assert!(fx.vdir().join("c1/made.ics").exists());
}

#[test]
fn a_queued_edit_is_kept_on_the_new_format_and_applied_after_a_legacy_start() {
    let fx = fx();
    let cfg = fx.config();
    let state = twydo_core::store::bind_vdir_state(&cfg.state_dir(), &cfg.vdir).unwrap();
    {
        // An earlier legacy daemon queued the edit while an outside holder kept the lock.
        let _lock = VdirLock::exclusive(&state).unwrap();
        let op = twydo_core::edit::Op::Edit {
            uid: "u1".into(),
            changes: vec![twydo_core::edit::Change::Summary("Queued".into())],
        };
        let now = Utc::now();
        common::queue_op(&cfg, &fx.snapshot(), &op, "edit", None, now);
    }
    let queue = Queue::open(&state).unwrap();
    assert_eq!(queue.list().unwrap().len(), 1);
    let before = fx.read("c1/u1.ics");
    let td = TestDaemon::start_cfg(&fx, cfg_in(&fx, StorageFormat::New), |_| {});
    let c = td.client();
    let why = status(&c).drain_error.expect("reported");
    assert!(why.contains("format = \"legacy\""), "{why}");
    // Still queued, not refused, and the vdir is untouched.
    assert_eq!(queue.list().unwrap().len(), 1);
    assert!(queue.unshown().unwrap().is_empty());
    assert_eq!(
        fs::read_dir(state.join("queue/refused")).unwrap().count(),
        0
    );
    assert_eq!(fx.read("c1/u1.ics"), before);
    drop(td);
    let td = TestDaemon::start_cfg(&fx, cfg_in(&fx, StorageFormat::Legacy), |_| {});
    let deadline = Instant::now() + Duration::from_secs(5);
    while !fx.read("c1/u1.ics").contains("SUMMARY:Queued") {
        assert!(Instant::now() < deadline, "never applied");
        std::thread::sleep(Duration::from_millis(25));
    }
    assert!(queue.list().unwrap().is_empty());
    drop(td);
}

#[test]
fn unfinished_new_format_writes_are_held_by_a_legacy_daemon_and_finished_by_a_new_one() {
    let fx = fx();
    let before = fx.read("c1/u1.ics");
    let id = "20261101T120000Z-0000000c";
    let mut held = entry(id, Stage::Prepared, "c1/made.ics", None, "made");
    held.storage = StorageFormat::New;
    Journal::open(&fx.state()).unwrap().prepare(&held).unwrap();
    let td = TestDaemon::start_cfg(&fx, cfg_in(&fx, StorageFormat::Legacy), |_| {});
    let c = td.client();
    let why = status(&c).drain_error.expect("reported");
    assert!(
        why.contains(&format!("journal entry {id}")) && why.contains("format = \"new\""),
        "{why}"
    );
    // Held: nothing applied, and a new write is refused before anything is stored.
    let err = submit(&c, edit_title("u1", "Changed")).unwrap_err();
    assert!(err.to_string().contains("format = \"new\""), "{err}");
    assert!(!fx.vdir().join("c1/made.ics").exists());
    assert_eq!(fx.read("c1/u1.ics"), before);
    let journal = Journal::open(&fx.state()).unwrap();
    assert_eq!(journal.list().unwrap().len(), 1);
    assert_eq!(journal.get(id).unwrap().unwrap().stage, Stage::Prepared);
    drop(td);
    // Under its own format the daemon finishes it.
    let td = TestDaemon::start_cfg(&fx, cfg_in(&fx, StorageFormat::New), |_| {});
    assert!(status(&td.client()).drain_error.is_none());
    assert!(fx.vdir().join("c1/made.ics").exists());
    assert_eq!(journal.get(id).unwrap().unwrap().stage, Stage::Applied);
}
