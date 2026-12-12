//! The pure planner: gate and plan on a loaded snapshot, with no store and no state directory.

mod common;

use chrono::{DateTime, TimeZone, Utc};

use twydo_core::admission;
use twydo_core::edit::{Change, Op};
use twydo_core::store::WriteError;
use twydo_core::store::plan::plan;

use common::Env;

const A: &str = "0a04f22aeb294b719633c978fe1975e5";

fn now() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 11, 4, 15, 0, 0).unwrap()
}

fn title_edit() -> Op {
    Op::Edit {
        uid: A.into(),
        changes: vec![Change::Summary("Planned title".into())],
    }
}

#[test]
fn plan_of_a_title_edit_writes_one_file_and_takes_no_state() {
    let env = Env::new();
    let snap = env.snap();
    let prepared = plan(&snap, &title_edit(), now()).unwrap();
    assert_eq!(prepared.entry.writes.len(), 1);
    let w = &prepared.entry.writes[0];
    let loaded = std::fs::read_to_string(env.file(A)).unwrap();
    assert_eq!(w.before.as_deref(), Some(loaded.as_str()));
    assert!(
        w.after
            .as_deref()
            .unwrap()
            .contains("SUMMARY:Planned title")
    );
    assert!(!env.cfg.state_dir().exists());
    assert!(!env.state.exists());
}

#[test]
fn plan_refuses_what_the_gate_refuses() {
    let env = Env::new();
    let snap = env.snap();

    let op = Op::Complete { uid: "nope".into() };
    let want = admission::check(&snap, &op, now()).unwrap_err();
    match plan(&snap, &op, now()) {
        Err(WriteError::Blocked(got)) => assert_eq!(got.0, want.0),
        other => panic!("expected Blocked, got {other:?}"),
    }
}

#[test]
fn plan_matches_store_prepare() {
    let env = Env::new();
    let snap = env.snap();
    let prepared = plan(&snap, &title_edit(), now()).unwrap();
    let mut store = env.store();
    store.apply(&snap, &title_edit(), now()).unwrap();
    let journal = env.journal();
    assert_eq!(journal.len(), 1);
    assert_eq!(journal[0].writes, prepared.entry.writes);
}

#[test]
fn deleting_a_standalone_task_guards_against_its_first_child() {
    let env = Env::new();
    let prepared = plan(&env.snap(), &Op::Delete { uid: A.into() }, now()).unwrap();
    assert_eq!(prepared.families, prepared.entry.families);
    let family = &prepared.families[0];
    assert_eq!(family.parent_uid, A);
    assert_eq!(
        family.loaded,
        std::collections::BTreeSet::from([format!("list1/{A}.ics")])
    );
    assert!(prepared.holds.is_empty() && prepared.entry.holds.is_empty());
}

#[test]
fn plan_decides_on_the_new_format_rules_on_the_new_storage_format() {
    let env = Env::new();
    let mut snap = env.snap();
    snap.config.storage.format = twydo_core::config::StorageFormat::New;
    // The new format's admission refuses before anything is planned, in its own words.
    let op = Op::Delete {
        uid: "nobody".into(),
    };
    match plan(&snap, &op, now()) {
        Err(WriteError::Blocked(got)) => assert_eq!(got.0, "task not found"),
        other => panic!("expected Blocked, got {other:?}"),
    }
}
