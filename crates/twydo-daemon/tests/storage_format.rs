//! One storage format per daemon: a changed `[storage] format` waits for a restart and changes
//! nothing; on the new format every write path is refused alike (check, submit, undo entry,
//! revert) and unfinished legacy work is neither applied nor discarded. Synthetic fixtures.

mod common;

use std::fs;
use std::time::{Duration, Instant};

use chrono::Utc;
use common::{Fixture, TestDaemon, based, edit_title, empty, snapshot, submit, undo};
use twydo_core::config::{NEW_FORMAT_REFUSAL, StorageFormat};
use twydo_core::store::fsio::VdirLock;
use twydo_core::store::journal::{Entry, Journal, Stage, Write};
use twydo_core::store::queue::Queue;
use twydo_daemon::client::Client;
use twydo_daemon::protocol::admin::JournalRevertParams;
use twydo_daemon::protocol::methods::{
    CheckParams, CheckResult, StatusView, WriteOutcome, WriteResult,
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
    let check = check(&c);
    assert!(!check.allowed);
    assert_eq!(check.reason.as_deref(), Some(NEW_FORMAT_REFUSAL));
    let err = submit(&c, edit_title("u1", "Changed")).unwrap_err();
    assert!(err.to_string().contains(NEW_FORMAT_REFUSAL), "{err}");
    assert_eq!(fx.read("c1/u1.ics"), before);
}

#[test]
fn check_and_apply_agree_on_the_new_format() {
    let fx = fx();
    let td = TestDaemon::start_cfg(&fx, cfg_in(&fx, StorageFormat::New), |_| {});
    let c = td.client();
    let r = check(&c);
    assert!(!r.allowed);
    let err = submit(&c, edit_title("u1", "Changed")).unwrap_err();
    assert!(
        err.to_string().contains(r.reason.as_deref().unwrap()),
        "{err}"
    );
    assert!(
        Journal::open(&fx.state())
            .unwrap()
            .list()
            .unwrap()
            .is_empty()
    );
}

fn entry(id: &str, stage: Stage, rel: &str, before: Option<&str>, after: &str) -> Entry {
    Entry {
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
    assert!(err.to_string().contains(NEW_FORMAT_REFUSAL), "{err}");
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
        why.contains("unfinished writes") && why.contains("format = \"legacy\""),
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
    // Writes stay refused.
    assert!(!check(&c).allowed);
    assert!(snapshot(&c).tasks.len() == 1);
    drop(td);
    // Under legacy the daemon finishes it.
    let td = TestDaemon::start_cfg(&fx, cfg_in(&fx, StorageFormat::Legacy), |_| {});
    let _ = td;
    assert!(fx.vdir().join("c1/made.ics").exists());
}
