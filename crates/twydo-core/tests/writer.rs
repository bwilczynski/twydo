//! The single vdir writer: commit, lock, queue and drain through `Writer`/`Locked`, and the
//! frozen durable forms. Synthetic fixture content.

mod common;

use std::time::Duration;

use chrono::{DateTime, TimeZone, Utc};

use twydo_core::compat::Matrix;
use twydo_core::config::WriteMode;
use twydo_core::edit::{Change, Op};
use twydo_core::store::fsio::VdirLock;
use twydo_core::store::journal::{Entry, Journal, RequestRef, Stage};
use twydo_core::store::queue::{Item, Kind, Queue};
use twydo_core::store::{Ctx, DrainOutcome, Fence, Writer};

use common::Env;

const A: &str = "0a04f22aeb294b719633c978fe1975e5";

fn now() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 11, 4, 15, 0, 0).unwrap()
}

fn matrix() -> Matrix {
    common::matrix("unverified", &[])
}

fn env() -> Env {
    Env::new(WriteMode::Test, "complete/standalone-lifecycle/edit/list1")
}

fn title(text: &str) -> Op {
    Op::Edit {
        uid: A.into(),
        changes: vec![Change::Summary(text.into())],
    }
}

fn request() -> RequestRef {
    RequestRef {
        session: "s1".into(),
        request_id: "r1".into(),
    }
}

fn ctx(env: &Env) -> Ctx<'_> {
    Ctx {
        now: now(),
        request: Some(request()),
        config: &env.cfg,
    }
}

#[test]
fn commit_under_the_lock_journals_and_applies() {
    let env = env();
    let writer = Writer::open(&env.cfg, matrix()).unwrap();
    let ctx = ctx(&env);
    let prepared = writer.plan(&env.snap(), &title("Planned"), now()).unwrap();
    let lock = writer.lock(Duration::ZERO).unwrap().expect("lock is free");
    let id = lock.commit(prepared, &ctx).unwrap();
    drop(lock);
    let entry = Journal::open(&env.state)
        .unwrap()
        .get(&id)
        .unwrap()
        .unwrap();
    assert_eq!(entry.stage, Stage::Applied);
    assert_eq!(entry.request, Some(request()));
    let text = std::fs::read_to_string(env.file(A)).unwrap();
    assert!(text.contains("SUMMARY:Planned"), "{text}");
}

#[test]
fn lock_is_none_while_an_outside_holder_has_it() {
    let env = env();
    let writer = Writer::open(&env.cfg, matrix()).unwrap();
    let _outside = VdirLock::exclusive(&env.state).unwrap();
    assert!(writer.lock(Duration::from_millis(50)).unwrap().is_none());
}

#[test]
fn enqueue_then_drain_applies_the_item_once() {
    let env = env();
    let writer = Writer::open(&env.cfg, matrix()).unwrap();
    let ctx = ctx(&env);
    let op = title("Queued");
    let prepared = writer.plan(&env.snap(), &op, now()).unwrap();
    let item = writer
        .enqueue(Kind::Op { op, prepared }, "t", "daemon", Fence::Now, &ctx)
        .unwrap();
    assert_eq!(item.request, Some(request()));
    assert_eq!(Queue::open(&env.state).unwrap().list().unwrap().len(), 1);

    let lock = writer.lock(Duration::ZERO).unwrap().expect("lock is free");
    let drained = lock.drain(&ctx).unwrap();
    assert_eq!(drained.len(), 1);
    assert_eq!(drained[0].item.id, item.id);
    let DrainOutcome::Applied(id) = &drained[0].outcome else {
        panic!("applied: {:?}", drained[0].outcome)
    };
    let entry = Journal::open(&env.state).unwrap().get(id).unwrap().unwrap();
    assert_eq!(
        entry.from_queue.as_ref().map(|f| f.id.as_str()),
        Some(item.id.as_str())
    );
    assert!(lock.drain(&ctx).unwrap().is_empty());
    drop(lock);
    let text = std::fs::read_to_string(env.file(A)).unwrap();
    assert!(text.contains("SUMMARY:Queued"), "{text}");
}

const DATA: &str = "BEGIN:VCALENDAR\nVERSION:2.0\nBEGIN:VTODO\nUID:0a04f22aeb294b719633c978fe1975e5\n\
                    SUMMARY:A2\nEND:VTODO\nEND:VCALENDAR\n";

/// A 0.3.1-shaped queue item (`kind: "op"`, with `prepared`) and journal entry. Generated
/// after the refactor, with serde code unchanged by it, then shortened to a synthetic task.
fn item_json() -> String {
    r#"{"format":1,"id":"20261104T150000000000Z-00000000-0000265988","created":"2026-11-04T15:00:00Z",
"origin":{"tool":"op","pid":1,"started":"2026-01-01T00:00:00Z"},
"label":"Synthetic title","request":{"session":"s1","request_id":"r1"},
"kind":"op","op":{"Edit":{"uid":"0a04f22aeb294b719633c978fe1975e5","changes":[{"Summary":"Synthetic title"}]}},
"prepared":{"entry":{"format":1,"id":"20261104T150000Z-fabb82b5","created":"2026-11-04T15:00:00Z",
"kind":"edit","uids":["0a04f22aeb294b719633c978fe1975e5"],"stage":"prepared","inverse_of":null,
"writes":[{"path":"list1/0a04f22aeb294b719633c978fe1975e5.ics","before":"@DATA@","after":"@DATA@"}],
"family":{"collection":"list1","parent_uid":"0a04f22aeb294b719633c978fe1975e5",
"loaded":["list1/0a04f22aeb294b719633c978fe1975e5.ics"],"parent_aliases":["0a04f22aeb294b719633c978fe1975e5"]},
"request":{"session":"s1","request_id":"r1"}},
"holds":[],
"family":{"collection":"list1","parent_uid":"0a04f22aeb294b719633c978fe1975e5",
"loaded":["list1/0a04f22aeb294b719633c978fe1975e5.ics"],"parent_aliases":["0a04f22aeb294b719633c978fe1975e5"]}}}"#
        .replace("@DATA@", &DATA.replace('\n', "\\n"))
}

fn entry_json() -> String {
    r#"{"format":1,"id":"20261104T150000Z-4c61fbab","created":"2026-11-04T15:00:00Z","kind":"edit",
"uids":["0a04f22aeb294b719633c978fe1975e5"],"stage":"applied","inverse_of":null,
"writes":[{"path":"list1/0a04f22aeb294b719633c978fe1975e5.ics","before":"@DATA@","after":"@DATA@"}],
"family":{"collection":"list1","parent_uid":"0a04f22aeb294b719633c978fe1975e5",
"loaded":["list1/0a04f22aeb294b719633c978fe1975e5.ics"],"parent_aliases":["0a04f22aeb294b719633c978fe1975e5"]},
"from_queue":{"id":"20261104T150000000000Z-00000000-0000265988","queued":"2026-11-04T15:00:00Z"},
"request":{"session":"s1","request_id":"r1"}}"#
        .replace("@DATA@", &DATA.replace('\n', "\\n"))
}

#[test]
fn a_0_3_1_queue_item_and_journal_entry_still_decode() {
    for (json, what) in [(item_json(), "item"), (entry_json(), "entry")] {
        let want: serde_json::Value = serde_json::from_str(&json).unwrap();
        let back = if what == "item" {
            let item: Item = serde_json::from_str(&json).unwrap();
            assert!(matches!(item.kind, Kind::Op { .. }));
            serde_json::to_value(&item).unwrap()
        } else {
            let entry: Entry = serde_json::from_str(&json).unwrap();
            assert_eq!(entry.stage, Stage::Applied);
            serde_json::to_value(&entry).unwrap()
        };
        assert_eq!(back, want, "{what} re-serializes to the same JSON");
    }
}

/// Marks a collection operation as active with a record that cannot be read: `ensure_idle`
/// then refuses, as it does for an unfinished operation.
fn fence(env: &Env) {
    std::fs::create_dir_all(env.state.join("lists")).unwrap();
    std::fs::write(env.state.join("lists/active"), "unfinished-op").unwrap();
}

/// The collection fence's refusal: the I/O error `ensure_idle` returns when the record behind
/// the marker cannot be read (`NotFound` here), not a gate, journal or lock error.
fn is_fence(e: &twydo_core::store::WriteError) -> bool {
    matches!(e, twydo_core::store::WriteError::Io(io) if io.kind() == std::io::ErrorKind::NotFound)
}

#[test]
fn commit_refuses_while_a_collection_operation_is_unfinished() {
    let env = env();
    let writer = Writer::open(&env.cfg, matrix()).unwrap();
    let prepared = writer.plan(&env.snap(), &title("Fenced"), now()).unwrap();
    fence(&env);
    let lock = writer.lock(Duration::ZERO).unwrap().expect("lock is free");
    let err = lock.commit(prepared, &ctx(&env)).unwrap_err();
    assert!(is_fence(&err), "{err}");
    drop(lock);
    assert!(env.journal().is_empty());
}

#[test]
fn enqueue_at_drain_skips_the_fence_that_enqueue_now_checks() {
    let env = env();
    let writer = Writer::open(&env.cfg, matrix()).unwrap();
    let ctx = ctx(&env);
    let op = title("Fenced");
    let kind = |op: &Op| Kind::Op {
        op: op.clone(),
        prepared: writer.plan(&env.snap(), op, now()).unwrap(),
    };
    fence(&env);
    let err = writer
        .enqueue(kind(&op), "t", "daemon", Fence::Now, &ctx)
        .unwrap_err();
    assert!(is_fence(&err), "{err}");
    assert!(writer.check_fence(Fence::Now).is_err_and(|e| is_fence(&e)));
    writer.check_fence(Fence::AtDrain).unwrap();
    assert!(Queue::open(&env.state).unwrap().list().unwrap().is_empty());
    writer
        .enqueue(kind(&op), "t", "daemon", Fence::AtDrain, &ctx)
        .unwrap();
    assert_eq!(Queue::open(&env.state).unwrap().list().unwrap().len(), 1);
}

#[test]
fn opening_a_store_recovers_before_the_journal_exists() {
    let env = env();
    // A state directory with no journal is skipped by recovery, even with a fence that would
    // make `recover_locked` fail.
    fence(&env);
    let (_store, report) = common::store::Store::open_with(&env.cfg, matrix()).unwrap();
    assert!(report.stuck.is_empty() && report.resumed.is_empty());
}

fn new_format_writer(env: &Env) -> Writer {
    let mut cfg = env.cfg.clone();
    cfg.storage.format = twydo_core::config::StorageFormat::New;
    Writer::open(&cfg, matrix()).unwrap()
}

fn file(env: &Env) -> std::path::PathBuf {
    env.snap().tasks[0].path.clone()
}

#[test]
fn a_prepared_entry_is_not_committed_on_the_new_storage_format() {
    let env = env();
    let prepared = Writer::open(&env.cfg, matrix())
        .unwrap()
        .plan(&env.snap(), &title("Planned"), now())
        .unwrap();
    let before = std::fs::read(file(&env)).unwrap();
    let writer = new_format_writer(&env);
    let lock = writer.lock(Duration::ZERO).unwrap().expect("lock is free");
    let err = lock.commit(prepared, &ctx(&env)).unwrap_err();
    assert!(
        err.to_string().contains("made under the legacy format"),
        "{err}"
    );
    assert_eq!(std::fs::read(file(&env)).unwrap(), before);
}

#[test]
fn a_revert_is_not_applied_on_the_new_storage_format() {
    let env = env();
    let legacy = Writer::open(&env.cfg, matrix()).unwrap();
    let prepared = legacy.plan(&env.snap(), &title("Planned"), now()).unwrap();
    let lock = legacy.lock(Duration::ZERO).unwrap().unwrap();
    let id = lock.commit(prepared, &ctx(&env)).unwrap();
    drop(lock);
    let after = std::fs::read(file(&env)).unwrap();
    let writer = new_format_writer(&env);
    let lock = writer.lock(Duration::ZERO).unwrap().unwrap();
    let err = lock.revert(&id, &ctx(&env)).unwrap_err();
    // The applied, unsynced entry is held work of the legacy format.
    assert!(err.to_string().contains(FINISH_LEGACY), "{err}");
    assert_eq!(std::fs::read(file(&env)).unwrap(), after);
}

const FINISH_LEGACY: &str = "[storage] format = \"legacy\" first";

/// A prepared entry (planned and journaled, never applied) under the legacy format.
fn leave_prepared(env: &Env) -> (String, Vec<u8>) {
    let writer = Writer::open(&env.cfg, matrix()).unwrap();
    let prepared = writer.plan(&env.snap(), &title("Planned"), now()).unwrap();
    let before = std::fs::read(file(env)).unwrap();
    Journal::open(writer.state_dir())
        .unwrap()
        .prepare(&prepared.entry)
        .unwrap();
    (prepared.entry.id.clone(), before)
}

#[test]
fn recovery_leaves_a_prepared_entry_alone_on_the_new_storage_format() {
    let env = env();
    let (id, before) = leave_prepared(&env);
    let writer = new_format_writer(&env);
    let lock = writer.lock(Duration::ZERO).unwrap().expect("lock is free");
    let err = lock.recover().unwrap_err().to_string();
    assert!(err.contains(FINISH_LEGACY), "{err}");
    drop(lock);
    assert_eq!(std::fs::read(file(&env)).unwrap(), before);
    let entry = Journal::open(writer.state_dir())
        .unwrap()
        .get(&id)
        .unwrap()
        .unwrap();
    assert_eq!(entry.stage, Stage::Prepared);
    // Under the legacy format the same entry is finished.
    let legacy = Writer::open(&env.cfg, matrix()).unwrap();
    let report = legacy
        .lock(Duration::ZERO)
        .unwrap()
        .unwrap()
        .recover()
        .unwrap();
    assert_eq!(report.resumed, vec![id]);
}

#[test]
fn recovery_is_a_no_op_on_the_new_storage_format_when_nothing_is_pending() {
    let env = env();
    let writer = new_format_writer(&env);
    let lock = writer.lock(Duration::ZERO).unwrap().expect("lock is free");
    let report = lock.recover().unwrap();
    assert!(report.resumed.is_empty() && report.stuck.is_empty());
}

#[test]
fn a_pending_retirement_is_not_resumed_on_the_new_storage_format() {
    let env = env();
    let writer = new_format_writer(&env);
    let state = writer.state_dir().to_path_buf();
    let coll = std::fs::read_dir(&env.vdir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .find(|p| p.is_dir())
        .unwrap();
    let name = coll.file_name().unwrap().to_str().unwrap().to_string();
    let files = twydo_core::lists::operation::snapshot(&coll)
        .unwrap()
        .unwrap();
    let id = "20261112T000000Z-pending";
    let dir = state.join("retired").join(id);
    for (f, bytes) in &files {
        let path = dir.join("data").join(&name).join(f);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    }
    let manifest = twydo_core::retired::Backup {
        format: 1,
        id: id.into(),
        collection: name.clone(),
        name: "Before".into(),
        created: now(),
        tasks: 1,
        pending: 0,
        files: files.keys().cloned().collect(),
        journal: vec![],
        conflicts: vec![],
        retired: false,
        recovery: None,
        destination: None,
        storage: Default::default(),
    };
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("backup.json"),
        serde_json::to_vec(&manifest).unwrap(),
    )
    .unwrap();
    let before = env.files();
    let lock = writer.lock(Duration::ZERO).unwrap().expect("lock is free");
    let err = lock.recover().unwrap_err().to_string();
    assert!(err.contains(FINISH_LEGACY), "{err}");
    drop(lock);
    assert!(coll.is_dir());
    assert_eq!(env.files(), before);
    assert!(!state.join("sync/rediscover").exists());
}

#[test]
fn the_shared_gate_checks_the_new_storage_format_on_its_own_rules() {
    let env = env();
    let mut snap = env.snap();
    snap.config.storage.format = twydo_core::config::StorageFormat::New;
    let m = matrix();
    let op = twydo_core::edit::Op::Delete {
        uid: "nobody".into(),
    };
    let err = twydo_core::gate::check_at(&snap, &m, WriteMode::Test, &op, now()).unwrap_err();
    assert_eq!(err.to_string(), "task not found");
    let err = twydo_core::gate::Checker::at(&snap, &m, WriteMode::Test, now())
        .check(&op)
        .unwrap_err();
    assert_eq!(err.to_string(), "task not found");
    // A checker built from a date alone has no instant to decide with.
    let today = now().date_naive();
    let err = twydo_core::gate::Checker::new(&snap, &m, WriteMode::Test, today)
        .check(&op)
        .unwrap_err();
    assert!(err.to_string().contains("operation instant"), "{err}");
}

#[test]
fn a_legacy_planned_entry_is_not_queued_on_the_new_storage_format() {
    let env = env();
    let legacy = Writer::open(&env.cfg, matrix()).unwrap();
    let prepared = legacy.plan(&env.snap(), &title("Planned"), now()).unwrap();
    let writer = new_format_writer(&env);
    let kind = Kind::Op {
        op: title("Planned"),
        prepared,
    };
    let err = writer
        .enqueue(kind, "x", "test", Fence::Now, &ctx(&env))
        .unwrap_err();
    assert!(
        err.to_string().contains("made under the legacy format"),
        "{err}"
    );
    assert!(
        Queue::open(writer.state_dir())
            .unwrap()
            .list()
            .unwrap()
            .is_empty()
    );
}
