//! Journaled apply, undo and redo against a synthetic vdir.

mod common;

use std::fs;
use std::path::PathBuf;
use std::time::SystemTime;

use chrono::{DateTime, TimeZone, Utc};

use common::store::Store;
use twydo_core::edit::{Change, NewTask, Op};
use twydo_core::ical::{Component, parse};
use twydo_core::store::journal::{Entry, Journal, Stage, Write};
use twydo_core::store::{Submitted, WriteError};

use common::Env;

const A: &str = "0a04f22aeb294b719633c978fe1975e5";
const E: &str = "44123b09407c4ea1adae8f2ecdb64d49";

fn now() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 11, 4, 15, 0, 0).unwrap()
}

fn later() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 11, 4, 15, 5, 0).unwrap()
}

fn test_env() -> (Env, Store) {
    let env = Env::new();
    let store = env.store();
    (env, store)
}

fn todo_of(bytes: &[u8]) -> Component {
    common::todo(&parse(bytes).unwrap()).clone()
}

fn value(todo: &Component, name: &str) -> String {
    todo.prop(name).unwrap().value.clone()
}

fn complete(uid: &str) -> Op {
    Op::Complete { uid: uid.into() }
}

#[test]
fn unchanged_resources_untouched() {
    let (env, mut store) = test_env();
    let others: Vec<PathBuf> = env
        .files()
        .keys()
        .filter(|k| !k.contains(E))
        .map(|k| env.vdir.join(k))
        .collect();
    let state = |ps: &[PathBuf]| -> Vec<(Vec<u8>, SystemTime)> {
        ps.iter()
            .map(|p| {
                (
                    fs::read(p).unwrap(),
                    fs::metadata(p).unwrap().modified().unwrap(),
                )
            })
            .collect()
    };
    let before = state(&others);
    store.apply(&env.snap(), &complete(E), now()).unwrap();
    assert_eq!(state(&others), before);
}

#[test]
fn apply_refuses_when_file_changed_since_load() {
    let (env, mut store) = test_env();
    let snap = env.snap();
    let changed = fs::read_to_string(env.file(A))
        .unwrap()
        .replace("SUMMARY:A2", "SUMMARY:A3");
    fs::write(env.file(A), &changed).unwrap();

    let op = Op::Edit {
        uid: A.into(),
        changes: vec![Change::Summary("new".into())],
    };
    match store.apply(&snap, &op, now()) {
        Err(WriteError::Stale(p)) => assert_eq!(p, env.file(A)),
        other => panic!("expected Stale, got {other:?}"),
    }
    assert!(env.journal().is_empty());
    assert_eq!(fs::read_to_string(env.file(A)).unwrap(), changed);
}

#[test]
fn undo_restores_bytes_exactly() {
    let (env, mut store) = test_env();
    let before = env.files();
    let id = store.apply(&env.snap(), &complete(E), now()).unwrap();
    let applied = env.files();
    assert_ne!(applied, before);

    let Submitted::Applied(undo_id) = store.undo_last(later()).unwrap() else {
        panic!("the lock is free");
    };
    assert_eq!(env.files(), before);
    let undo = Journal::open(&env.state)
        .unwrap()
        .get(&undo_id)
        .unwrap()
        .unwrap();
    assert_eq!(undo.inverse_of.as_deref(), Some(id.as_str()));
    assert_eq!(undo.stage, Stage::Applied);
    assert!(matches!(
        store.undo_last(later()),
        Err(WriteError::NothingToUndo)
    ));
}

#[test]
fn redo_last_reapplies() {
    let (env, mut store) = test_env();
    assert!(matches!(
        store.redo_last(now()),
        Err(WriteError::NothingToRedo)
    ));
    store.apply(&env.snap(), &complete(E), now()).unwrap();
    let applied = env.files();
    store.undo_last(later()).unwrap();
    store.redo_last(later()).unwrap();
    assert_eq!(env.files(), applied);
    assert!(matches!(
        store.redo_last(later()),
        Err(WriteError::NothingToRedo)
    ));
    // The redo can itself be undone.
    store.undo_last(later()).unwrap();
    assert_eq!(env.files().len(), applied.len());
}

#[test]
fn new_apply_clears_redo() {
    let (env, mut store) = test_env();
    store.apply(&env.snap(), &complete(E), now()).unwrap();
    store.undo_last(later()).unwrap();
    store.apply(&env.snap(), &complete(A), later()).unwrap();
    assert!(matches!(
        store.redo_last(later()),
        Err(WriteError::NothingToRedo)
    ));
}

#[test]
fn undo_refuses_after_external_change() {
    let (env, mut store) = test_env();
    let op = Op::Edit {
        uid: A.into(),
        changes: vec![Change::Summary("new".into())],
    };
    store.apply(&env.snap(), &op, now()).unwrap();
    let changed = fs::read_to_string(env.file(A))
        .unwrap()
        .replace("SUMMARY:new", "SUMMARY:other");
    fs::write(env.file(A), &changed).unwrap();
    let journal = env.journal();

    match store.undo_last(later()) {
        Err(WriteError::Stale(p)) => assert_eq!(p, env.file(A)),
        other => panic!("expected Stale, got {other:?}"),
    }
    assert_eq!(fs::read_to_string(env.file(A)).unwrap(), changed);
    assert_eq!(env.journal(), journal);
}

#[test]
fn move_creates_new_uid() {
    let (env, mut store) = test_env();
    let source = fs::read(env.file(E)).unwrap();
    let op = Op::Move {
        uid: E.into(),
        to: "list2".into(),
    };
    store.apply(&env.snap(), &op, now()).unwrap();

    assert!(!env.file(E).exists());
    let moved: Vec<PathBuf> = fs::read_dir(env.vdir.join("list2"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    assert_eq!(moved.len(), 1);
    let new_uid = moved[0].file_stem().unwrap().to_string_lossy().to_string();
    assert_ne!(new_uid, E);

    let src = todo_of(&source);
    let dst = todo_of(&fs::read(&moved[0]).unwrap());
    assert_eq!(value(&dst, "UID"), new_uid);
    assert_eq!(value(&dst, "DTSTAMP"), "20261104T150000Z");
    assert_eq!(value(&dst, "LAST-MODIFIED"), "20261104T150000Z");
    assert_eq!(value(&dst, "SUMMARY"), value(&src, "SUMMARY"));

    let e = &env.journal()[0];
    assert_eq!(e.kind, "move");
    assert_eq!(e.writes.len(), 2);
    assert!(e.writes[0].before.is_none() && e.writes[0].path.starts_with("list2/"));
    assert_eq!(e.writes[1].path, format!("list1/{E}.ics"));
    assert!(e.writes[1].after.is_none());
}

#[test]
fn undo_move_restores_source_and_removes_copy() {
    let (env, mut store) = test_env();
    let before = env.files();
    let op = Op::Move {
        uid: E.into(),
        to: "list2".into(),
    };
    store.apply(&env.snap(), &op, now()).unwrap();
    store.undo_last(later()).unwrap();
    assert_eq!(env.files(), before);
}

#[test]
fn delete_then_undo_restores_file() {
    let (env, mut store) = test_env();
    let before = env.files();
    store
        .apply(&env.snap(), &Op::Delete { uid: A.into() }, now())
        .unwrap();
    assert!(!env.file(A).exists());
    store.undo_last(later()).unwrap();
    assert_eq!(env.files(), before);
}

#[test]
fn create_writes_new_uid_file() {
    let (env, mut store) = test_env();
    let before = env.files();
    let op = Op::Create(NewTask::plain("list2", "Synthetic"));
    store.apply(&env.snap(), &op, now()).unwrap();
    let after = env.files();
    assert_eq!(after.len(), before.len() + 1);
    let (path, bytes) = after
        .iter()
        .find(|(k, _)| !before.contains_key(*k))
        .unwrap();
    let todo = todo_of(bytes);
    let uid = value(&todo, "UID");
    assert_eq!(path, &format!("list2/{uid}.ics"));
    assert_eq!(value(&todo, "SUMMARY"), "Synthetic");
    let e = &env.journal()[0];
    assert_eq!(e.kind, "create");
    assert_eq!(e.uids, vec![uid]);
    assert_eq!(e.writes.len(), 1);
    assert!(e.writes[0].before.is_none());
}

#[test]
fn blocked_op_writes_nothing() {
    let env = Env::new();
    let mut store = env.store();
    let before = env.files();
    match store.apply(&env.snap(), &complete("missing"), now()) {
        Err(WriteError::Blocked(b)) => assert_eq!(b.to_string(), "task not found"),
        other => panic!("expected Blocked, got {other:?}"),
    }
    assert_eq!(env.files(), before);
    assert!(env.journal().is_empty());
}

#[test]
fn stuck_journal_blocks_writes() {
    let env = Env::new();
    let journal = Journal::open(&env.state).unwrap();
    let stuck = Entry {
        bulk: None,
        cut: false,
        notices: Vec::new(),
        format: 1,
        id: "20261101T120000Z-deadbeef".into(),
        created: Utc.with_ymd_and_hms(2026, 11, 1, 12, 0, 0).unwrap(),
        kind: "edit".into(),
        uids: vec![A.into()],
        stage: Stage::Prepared,
        inverse_of: None,
        from_queue: None,
        request: None,
        synced: None,
        holds: Vec::new(),
        family: None,
        families: Vec::new(),
        writes: vec![Write {
            path: format!("list1/{A}.ics"),
            before: Some("neither".into()),
            after: Some("nor".into()),
        }],
        storage: twydo_core::config::StorageFormat::New,
    };
    journal.prepare(&stuck).unwrap();
    let before = env.files();

    let (mut store, report) = Store::open(&env.cfg).unwrap();
    assert_eq!(report.stuck.len(), 1);
    assert_eq!(report.stuck[0].0, stuck.id);
    match store.apply(&env.snap(), &complete(A), now()) {
        Err(WriteError::Stuck(msg)) => assert!(msg.contains(&stuck.id), "{msg}"),
        other => panic!("expected Stuck, got {other:?}"),
    }
    assert_eq!(env.files(), before);

    store.abandon(&stuck.id).unwrap();
    assert_eq!(
        journal.get(&stuck.id).unwrap().unwrap().stage,
        Stage::Abandoned
    );
    store.apply(&env.snap(), &complete(A), now()).unwrap();
    assert_eq!(
        todo_of(&fs::read(env.file(A)).unwrap())
            .prop("STATUS")
            .unwrap()
            .value,
        "COMPLETED"
    );
}

#[test]
fn abandon_twice_is_not_an_error() {
    let env = Env::new();
    let journal = Journal::open(&env.state).unwrap();
    let stuck = Entry {
        bulk: None,
        cut: false,
        notices: Vec::new(),
        format: 1,
        id: "20261101T120000Z-deadbeef".into(),
        created: Utc.with_ymd_and_hms(2026, 11, 1, 12, 0, 0).unwrap(),
        kind: "edit".into(),
        uids: vec![A.into()],
        stage: Stage::Prepared,
        inverse_of: None,
        from_queue: None,
        request: None,
        synced: None,
        holds: Vec::new(),
        family: None,
        families: Vec::new(),
        writes: vec![Write {
            path: format!("list1/{A}.ics"),
            before: Some("neither".into()),
            after: Some("nor".into()),
        }],
        storage: twydo_core::config::StorageFormat::New,
    };
    journal.prepare(&stuck).unwrap();
    let (mut store, _) = Store::open(&env.cfg).unwrap();
    assert!(store.abandon(&stuck.id).unwrap());
    assert!(!store.abandon(&stuck.id).unwrap());
    assert_eq!(
        journal.get(&stuck.id).unwrap().unwrap().stage,
        Stage::Abandoned
    );
    // An applied entry is still refused.
    let applied = Entry {
        id: "20261101T120001Z-deadbeef".into(),
        stage: Stage::Applied,
        ..stuck
    };
    journal.prepare(&applied).unwrap();
    journal.set_stage(&applied.id, Stage::Applied).unwrap();
    assert!(store.abandon(&applied.id).is_err());
}

/// Moving a repeat's history copy keeps its `RUID` pointing at the series: only a live
/// task's self-reference follows the new UID (H5).
/// A Twydo-created timed task carries 2Do's auto alert, and the gate still lets a one-time
/// timed task be completed (alarms only block repeating completions).
#[test]
fn undo_works_on_synced_entry() {
    let (env, mut store) = test_env();
    let before = env.files();
    let id = store.apply(&env.snap(), &complete(E), now()).unwrap();
    Journal::open(&env.state)
        .unwrap()
        .mark_synced(&id, later())
        .unwrap();
    store.undo(&id, later()).unwrap();
    assert_eq!(env.files(), before);
}

#[test]
fn restore_writes_through_journal_and_refuses_stale() {
    // Verified mode and an all-unverified matrix: `restore` has no gate.
    let env = Env::new();
    let mut store = env.store();
    let rel = format!("list1/{A}.ics");
    let before = fs::read_to_string(env.file(A)).unwrap();
    let id = store
        .restore(
            &rel,
            Some(&before),
            Some("restored\n"),
            vec![A.into()],
            now(),
        )
        .unwrap();
    assert_eq!(fs::read_to_string(env.file(A)).unwrap(), "restored\n");
    let e = env.journal().into_iter().find(|e| e.id == id).unwrap();
    assert_eq!(e.kind, "resolve");
    assert_eq!(e.stage, Stage::Applied);
    assert_eq!(e.writes[0].before.as_deref(), Some(before.as_str()));
    assert_eq!(e.writes[0].after.as_deref(), Some("restored\n"));
    // The file no longer holds `before`: refused, nothing written or journaled.
    let n = env.journal().len();
    match store.restore(
        &rel,
        Some(&before),
        Some("again\n"),
        vec![A.into()],
        later(),
    ) {
        Err(WriteError::Stale(p)) => assert_eq!(p, env.file(A)),
        other => panic!("expected Stale, got {other:?}"),
    }
    assert_eq!(fs::read_to_string(env.file(A)).unwrap(), "restored\n");
    assert_eq!(env.journal().len(), n);
    // Deleting works, and creating requires the file to be absent.
    store
        .restore(&rel, Some("restored\n"), None, vec![A.into()], later())
        .unwrap();
    assert!(!env.file(A).exists());
    store
        .restore(&rel, None, Some("new\n"), vec![A.into()], later())
        .unwrap();
    assert!(matches!(
        store.restore(&rel, None, Some("x\n"), vec![A.into()], later()),
        Err(WriteError::Stale(_))
    ));
}

#[test]
fn save_with_move_is_one_undo_step() {
    let (env, mut store) = test_env();
    let before = env.files();
    let source = fs::read_to_string(env.file(E)).unwrap();
    let op = Op::Save {
        uid: E.into(),
        changes: vec![Change::Summary("Synthetic renamed".into())],
        to: Some("list2".into()),
    };
    store.apply(&env.snap(), &op, now()).unwrap();

    assert!(!env.file(E).exists());
    let moved: Vec<PathBuf> = fs::read_dir(env.vdir.join("list2"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    assert_eq!(moved.len(), 1);
    let dst = todo_of(&fs::read(&moved[0]).unwrap());
    assert_eq!(value(&dst, "SUMMARY"), "Synthetic renamed");

    let journal = env.journal();
    assert_eq!(journal.len(), 1);
    let e = &journal[0];
    assert_eq!(e.kind, "save");
    // The source was edited, then removed: one write, the first before and the last after.
    let src: Vec<&Write> = e
        .writes
        .iter()
        .filter(|w| w.path == format!("list1/{E}.ics"))
        .collect();
    assert_eq!(src.len(), 1);
    assert_eq!(src[0].before.as_deref(), Some(source.as_str()));
    assert!(src[0].after.is_none());
    assert_eq!(e.writes.len(), 2);

    store.undo_last(later()).unwrap();
    assert_eq!(env.files(), before);
}

// Native phone round trips; see the capture log's regression-test map.
