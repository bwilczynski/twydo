//! Every durable record carries the storage format it was made under, and a daemon bound to the
//! other format holds it, untouched, until a start under its own format finishes it. Synthetic
//! fixture content.

mod common;

use std::fs;
use std::time::Duration;

use chrono::{DateTime, TimeZone, Utc};

use twydo_core::compat::Matrix;
use twydo_core::config::{StorageFormat, WriteMode};
use twydo_core::conflicts::{ConflictKind, ConflictState, ConflictStore, NewConflict, Side};
use twydo_core::edit::{Change, Op};
use twydo_core::store::journal::{Foreign, Journal, Stage, foreign_pending, held_message};
use twydo_core::store::queue::{self, Kind, Queue};
use twydo_core::store::{Ctx, DrainOutcome, Fence, Writer, bind_vdir_state};
use twydo_core::sync::hook::conflict_hook_as;
use twydo_core::sync::manifest::Manifest;
use twydo_core::sync::vdirsyncer::LOCAL_STORAGE;

use common::Env;

const A: &str = "0a04f22aeb294b719633c978fe1975e5";

fn now() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 12, 10, 10, 0, 0).unwrap()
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

fn ctx(env: &Env) -> Ctx<'_> {
    Ctx {
        now: now(),
        request: None,
        config: &env.cfg,
    }
}

fn writer_in(env: &Env, format: StorageFormat) -> Writer {
    let mut cfg = env.cfg.clone();
    cfg.storage.format = format;
    Writer::open(&cfg, matrix()).unwrap()
}

/// A prepared entry (journaled, never applied) made under `format`.
fn leave_prepared(env: &Env, format: StorageFormat, text: &str) -> String {
    let legacy = writer_in(env, StorageFormat::Legacy);
    let mut prepared = legacy.plan(&env.snap(), &title(text), now()).unwrap();
    prepared.entry.storage = format;
    Journal::open(legacy.state_dir())
        .unwrap()
        .prepare(&prepared.entry)
        .unwrap();
    prepared.entry.id
}

const B: &str = "0b04f22aeb294b719633c978fe1975e5";

/// A second task, a copy of the first under another UID.
fn add_second_task(env: &Env) {
    let text = fs::read_to_string(env.file(A)).unwrap().replace(A, B);
    fs::write(env.file(B), text).unwrap();
}

fn queue_legacy_edit(env: &Env, text: &str) -> queue::Item {
    let legacy = writer_in(env, StorageFormat::Legacy);
    let op = Op::Edit {
        uid: B.into(),
        changes: vec![Change::Summary(text.into())],
    };
    let prepared = legacy.plan(&env.snap(), &op, now()).unwrap();
    let kind = Kind::Op { op, prepared };
    legacy
        .enqueue(kind, text, "test", Fence::Now, &ctx(env))
        .unwrap()
}

fn task_bytes(env: &Env) -> Vec<u8> {
    fs::read(env.file(A)).unwrap()
}

// ---------------------------------------------------------------------------------------------
// The tag in the bytes.

#[test]
fn the_tag_round_trips() {
    let env = env();
    // Entry and queue item.
    let legacy = writer_in(&env, StorageFormat::Legacy);
    let mut prepared = legacy.plan(&env.snap(), &title("T"), now()).unwrap();
    let legacy_json = serde_json::to_string(&prepared.entry).unwrap();
    assert!(!legacy_json.contains("storage"), "{legacy_json}");
    prepared.entry.storage = StorageFormat::New;
    let new_json = serde_json::to_string(&prepared.entry).unwrap();
    assert!(new_json.contains("\"storage\":\"new\""), "{new_json}");
    let back: twydo_core::store::journal::Entry = serde_json::from_str(&new_json).unwrap();
    assert_eq!(back.storage, StorageFormat::New);
    let back: twydo_core::store::journal::Entry = serde_json::from_str(&legacy_json).unwrap();
    assert_eq!(back.storage, StorageFormat::Legacy);

    let kind = || Kind::Revert {
        entry: "e".into(),
        writes: Vec::new(),
    };
    let item = legacy
        .enqueue(kind(), "x", "test", Fence::Now, &ctx(&env))
        .unwrap();
    assert!(!serde_json::to_string(&item).unwrap().contains("storage"));
    let mut item = item;
    item.storage = StorageFormat::New;
    let json = serde_json::to_string(&item).unwrap();
    assert!(json.contains("\"storage\":\"new\""), "{json}");
    let back: queue::Item = serde_json::from_str(&json).unwrap();
    assert_eq!(back.storage, StorageFormat::New);
}

#[test]
fn conflicts_and_manifests_carry_the_tag() {
    let env = env();
    let state = &env.state;
    let record = |format| {
        let store = ConflictStore::open_as(state, format).unwrap();
        store
            .record(
                NewConflict {
                    uid: A.into(),
                    collection: "list1".into(),
                    path: format!("list1/{A}.ics"),
                    kind: ConflictKind::BothChanged,
                    held: false,
                    vdir_holds: Side::Local,
                    local: Some("L".into()),
                    remote: Some("R".into()),
                },
                now(),
            )
            .unwrap()
    };
    let legacy = record(StorageFormat::Legacy);
    let text = fs::read_to_string(
        state
            .join("conflicts")
            .join(&legacy.id)
            .join("conflict.json"),
    )
    .unwrap();
    assert!(!text.contains("storage"), "{text}");
    let new = record(StorageFormat::New);
    assert_ne!(legacy.id, new.id, "a conflict never changes origin");
    let text =
        fs::read_to_string(state.join("conflicts").join(&new.id).join("conflict.json")).unwrap();
    assert!(text.contains("\"storage\": \"new\""), "{text}");
    // The other format's record is left unresolved, not superseded.
    let store = ConflictStore::open(state).unwrap();
    assert_eq!(
        store.get(&legacy.id).unwrap().unwrap().state,
        ConflictState::Open
    );

    // Manifest: a legacy manifest keeps its bytes and reads as legacy.
    let mut m = Manifest::default();
    m.lists.insert("c1".into(), vec!["c1/a.ics".into()]);
    m.save(state).unwrap();
    let text = fs::read_to_string(Manifest::path(state)).unwrap();
    assert!(!text.contains("storage"), "{text}");
    assert_eq!(
        Manifest::load(state).unwrap().storage,
        StorageFormat::Legacy
    );
    m.storage = StorageFormat::New;
    m.save(state).unwrap();
    let text = fs::read_to_string(Manifest::path(state)).unwrap();
    assert!(text.contains("\"storage\": \"new\""), "{text}");
    assert_eq!(Manifest::load(state).unwrap().storage, StorageFormat::New);
}

// ---------------------------------------------------------------------------------------------
// Both switch directions.

#[test]
fn a_new_prepared_entry_is_held_by_a_legacy_daemon() {
    let env = env();
    let id = leave_prepared(&env, StorageFormat::New, "Planned");
    let before = task_bytes(&env);
    let legacy = writer_in(&env, StorageFormat::Legacy);
    assert_eq!(
        foreign_pending(legacy.state_dir(), StorageFormat::Legacy).unwrap(),
        Foreign::One(StorageFormat::New)
    );
    let err = legacy
        .lock(Duration::ZERO)
        .unwrap()
        .unwrap()
        .recover()
        .unwrap_err()
        .to_string();
    assert!(err.contains("[storage] format = \"new\""), "{err}");
    let message = held_message(legacy.state_dir(), StorageFormat::Legacy)
        .unwrap()
        .unwrap();
    assert!(
        message.contains(&format!("journal entry {id}")),
        "{message}"
    );
    assert_eq!(task_bytes(&env), before);
    let journal = Journal::open(legacy.state_dir()).unwrap();
    assert_eq!(journal.get(&id).unwrap().unwrap().stage, Stage::Prepared);
    // Under its own format the entry is rolled forward.
    let new = writer_in(&env, StorageFormat::New);
    let report = new
        .lock(Duration::ZERO)
        .unwrap()
        .unwrap()
        .recover()
        .unwrap();
    assert_eq!(report.resumed, vec![id.clone()]);
    assert_ne!(task_bytes(&env), before);
    assert_eq!(journal.get(&id).unwrap().unwrap().stage, Stage::Applied);
}

#[test]
fn a_legacy_prepared_entry_is_held_by_a_new_daemon() {
    let env = env();
    let id = leave_prepared(&env, StorageFormat::Legacy, "Planned");
    let before = task_bytes(&env);
    let new = writer_in(&env, StorageFormat::New);
    assert_eq!(
        foreign_pending(new.state_dir(), StorageFormat::New).unwrap(),
        Foreign::One(StorageFormat::Legacy)
    );
    let err = new
        .lock(Duration::ZERO)
        .unwrap()
        .unwrap()
        .recover()
        .unwrap_err()
        .to_string();
    assert!(err.contains("[storage] format = \"legacy\""), "{err}");
    assert_eq!(task_bytes(&env), before);
    let journal = Journal::open(new.state_dir()).unwrap();
    assert_eq!(journal.get(&id).unwrap().unwrap().stage, Stage::Prepared);
}

#[test]
fn a_legacy_applied_delete_is_not_undone_under_the_new_format() {
    let env = env();
    let legacy = writer_in(&env, StorageFormat::Legacy);
    let prepared = legacy
        .plan(&env.snap(), &Op::Delete { uid: A.into() }, now())
        .unwrap();
    let lock = legacy.lock(Duration::ZERO).unwrap().unwrap();
    let id = lock.commit(prepared, &ctx(&env)).unwrap();
    drop(lock);
    assert!(!env.file(A).exists());
    // A sync confirmed it, so nothing is pending: the tag alone refuses the undo.
    Journal::open(legacy.state_dir())
        .unwrap()
        .mark_synced(&id, now())
        .unwrap();
    let new = writer_in(&env, StorageFormat::New);
    let err = new
        .lock(Duration::ZERO)
        .unwrap()
        .unwrap()
        .revert(&id, &ctx(&env))
        .unwrap_err()
        .to_string();
    assert!(
        err.contains("made under the legacy format; undo it there"),
        "{err}"
    );
    assert!(!env.file(A).exists(), "nothing was recreated");
    // Queued undo is refused the same way, and queues nothing.
    let err = new.revert_item(&id).unwrap_err().to_string();
    assert!(err.contains("made under the legacy format"), "{err}");
}

#[test]
fn an_inverse_is_tagged_with_its_source_entry() {
    let env = env();
    let new = writer_in(&env, StorageFormat::New);
    let legacy = writer_in(&env, StorageFormat::Legacy);
    // An applied, synced New entry (made as the planner will, here by hand).
    let mut prepared = legacy.plan(&env.snap(), &title("Changed"), now()).unwrap();
    prepared.entry.storage = StorageFormat::New;
    let lock = new.lock(Duration::ZERO).unwrap().unwrap();
    let id = lock.commit(prepared, &ctx(&env)).unwrap();
    drop(lock);
    Journal::open(new.state_dir())
        .unwrap()
        .mark_synced(&id, now())
        .unwrap();
    let lock = new.lock(Duration::ZERO).unwrap().unwrap();
    let inverse = lock.revert(&id, &ctx(&env)).unwrap();
    drop(lock);
    let entry = Journal::open(new.state_dir())
        .unwrap()
        .get(&inverse)
        .unwrap()
        .unwrap();
    assert_eq!(entry.storage, StorageFormat::New);
    assert_eq!(entry.inverse_of.as_deref(), Some(id.as_str()));
    // A legacy daemon refuses to undo it.
    let err = legacy
        .lock(Duration::ZERO)
        .unwrap()
        .unwrap()
        .revert(&inverse, &ctx(&env))
        .unwrap_err()
        .to_string();
    assert!(err.contains("made under the new format"), "{err}");
}

#[test]
fn a_legacy_queued_item_is_neither_overlaid_nor_drained_under_the_new_format() {
    let env = env();
    add_second_task(&env);
    let item = queue_legacy_edit(&env, "Queued");
    let before = task_bytes(&env);
    let mut cfg = env.cfg.clone();
    cfg.storage.format = StorageFormat::New;
    let report = twydo_core::vdir::load_as(&env.vdir, StorageFormat::New, cfg.tz()).unwrap();
    let snap = queue::view(report, cfg.clone());
    assert!(
        !snap.tasks.iter().any(|t| t.summary == "Queued"),
        "a held item is not overlaid"
    );
    assert!((0..snap.tasks.len()).all(|i| !snap.is_pending(i)));
    // Under the legacy format the same item is overlaid.
    let legacy_snap = queue::view(twydo_core::vdir::load(&env.vdir).unwrap(), env.cfg.clone());
    assert!(legacy_snap.tasks.iter().any(|t| t.summary == "Queued"));

    let new = writer_in(&env, StorageFormat::New);
    let lock = new.lock(Duration::ZERO).unwrap().unwrap();
    let err = lock.drain(&ctx(&env)).unwrap_err().to_string();
    assert!(err.contains("[storage] format = \"legacy\""), "{err}");
    drop(lock);
    assert_eq!(task_bytes(&env), before);
    let queue = Queue::open(new.state_dir()).unwrap();
    assert_eq!(queue.list().unwrap().len(), 1);
    assert!(!queue.is_refused(&item.id).unwrap());
    assert!(
        Queue::open(new.state_dir())
            .unwrap()
            .unreadable()
            .unwrap()
            .is_empty()
    );
}

// ---------------------------------------------------------------------------------------------
// Held states run to completion by their remedy.

#[test]
fn a_legacy_queue_and_prepared_entry_are_finished_by_one_legacy_start() {
    let env = env();
    add_second_task(&env);
    let prepared_id = leave_prepared(&env, StorageFormat::Legacy, "First");
    let item = queue_legacy_edit(&env, "First");
    let state = bind_vdir_state(&env.cfg.state_dir(), &env.cfg.vdir).unwrap();

    // Under `new`: held, and nothing new is admitted beside it.
    let new = writer_in(&env, StorageFormat::New);
    let message = held_message(&state, StorageFormat::New).unwrap().unwrap();
    assert!(message.contains("journal entry"), "{message}");
    assert!(message.contains("queued edit"), "{message}");
    // (The planner still refuses the new format, so the entry is tagged by hand.)
    let mut planned = new.plan(&env.snap(), &title("Beside"), now()).unwrap();
    planned.entry.storage = StorageFormat::New;
    let lock = new.lock(Duration::ZERO).unwrap().unwrap();
    assert!(lock.commit(planned.clone(), &ctx(&env)).is_err());
    drop(lock);
    let err = new
        .enqueue(
            Kind::Op {
                op: title("Beside"),
                prepared: planned,
            },
            "x",
            "test",
            Fence::Now,
            &ctx(&env),
        )
        .unwrap_err()
        .to_string();
    assert!(err.contains("[storage] format = \"legacy\""), "{err}");
    assert_eq!(Queue::open(&state).unwrap().list().unwrap().len(), 1);
    let journal = Journal::open(&state).unwrap();
    assert_eq!(journal.list().unwrap().len(), 1);

    // One legacy start finishes both.
    let legacy = writer_in(&env, StorageFormat::Legacy);
    let lock = legacy.lock(Duration::ZERO).unwrap().unwrap();
    let report = lock.recover().unwrap();
    assert_eq!(report.resumed, vec![prepared_id]);
    let drained = lock.drain(&ctx(&env)).unwrap();
    drop(lock);
    assert_eq!(drained.len(), 1);
    assert!(
        matches!(drained[0].outcome, DrainOutcome::Applied(_)),
        "{drained:?}"
    );
    assert_eq!(drained[0].item.id, item.id);
    // The applied edits still await a sync, so they hold the new format until then.
    assert!(matches!(
        foreign_pending(&state, StorageFormat::New).unwrap(),
        Foreign::One(StorageFormat::Legacy)
    ));
    for e in journal.list().unwrap() {
        journal.mark_synced(&e.id, now()).unwrap();
    }
    assert_eq!(
        foreign_pending(&state, StorageFormat::New).unwrap(),
        Foreign::None
    );
    // Then `new` writes work.
    let lock = new.lock(Duration::ZERO).unwrap().unwrap();
    lock.recover().unwrap();
    let mut planned = new.plan(&env.snap(), &title("Beside"), now()).unwrap();
    planned.entry.storage = StorageFormat::New;
    let id = lock.commit(planned, &ctx(&env)).unwrap();
    drop(lock);
    assert_eq!(
        journal.get(&id).unwrap().unwrap().storage,
        StorageFormat::New
    );
}

#[test]
fn an_unreadable_record_keeps_the_existing_diagnostics() {
    let env = env();
    let legacy = writer_in(&env, StorageFormat::Legacy);
    let state = legacy.state_dir().to_path_buf();
    Journal::open(&state).unwrap();
    fs::write(state.join("journal/broken.json"), "{ not json").unwrap();
    for format in [StorageFormat::Legacy, StorageFormat::New] {
        assert!(matches!(
            foreign_pending(&state, format).unwrap(),
            Foreign::Unreadable(_)
        ));
        assert_eq!(held_message(&state, format).unwrap(), None);
        let w = writer_in(&env, format);
        let report = w.lock(Duration::ZERO).unwrap().unwrap().recover().unwrap();
        assert_eq!(report.stuck.len(), 1, "{report:?}");
        assert!(report.stuck[0].1.contains("unreadable journal entry"));
    }
}

#[test]
fn both_formats_pending_is_a_mixed_state_nothing_resolves_by_itself() {
    let env = env();
    let state = bind_vdir_state(&env.cfg.state_dir(), &env.cfg.vdir).unwrap();
    let a = leave_prepared(&env, StorageFormat::Legacy, "One");
    let b = leave_prepared(&env, StorageFormat::New, "Two");
    for format in [StorageFormat::Legacy, StorageFormat::New] {
        let Foreign::Mixed(all) = foreign_pending(&state, format).unwrap() else {
            panic!("not mixed");
        };
        assert!(all.iter().any(|d| d.contains(&a)) && all.iter().any(|d| d.contains(&b)));
        let w = writer_in(&env, format);
        assert!(w.lock(Duration::ZERO).unwrap().unwrap().recover().is_err());
    }
    let journal = Journal::open(&state).unwrap();
    assert!(
        journal
            .list()
            .unwrap()
            .iter()
            .all(|e| e.stage == Stage::Prepared)
    );
}

// ---------------------------------------------------------------------------------------------
// Conflicts.

const LOCAL: &str = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:x\r\nBEGIN:VTODO\r\nUID:u1\r\n\
                     SUMMARY:Local\r\nEND:VTODO\r\nEND:VCALENDAR\r\n";
const REMOTE: &str = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:x\r\nBEGIN:VTODO\r\nUID:u1\r\n\
                      SUMMARY:Remote\r\nEND:VTODO\r\nEND:VCALENDAR\r\n";

struct Hook {
    dir: tempfile::TempDir,
    cfg: twydo_core::config::Config,
}

impl Hook {
    fn new(format: StorageFormat) -> Hook {
        let dir = tempfile::tempdir().unwrap();
        let vdir = dir.path().join("vdir");
        fs::create_dir_all(vdir.join("c1")).unwrap();
        fs::write(vdir.join("c1/u1.ics"), LOCAL).unwrap();
        let mut cfg = twydo_core::config::Config::with_vdir(vdir);
        cfg.state_dir = Some(dir.path().join("state"));
        cfg.sync = Some(Default::default());
        cfg.storage.format = format;
        Hook { dir, cfg }
    }

    fn state(&self) -> std::path::PathBuf {
        bind_vdir_state(&self.cfg.state_dir(), &self.cfg.vdir).unwrap()
    }

    /// A conflict of `tag`, chosen for the remote side.
    fn conflict(&self, tag: StorageFormat, held: bool, choose: bool) -> String {
        let store = ConflictStore::open_as(&self.state(), tag).unwrap();
        let c = store
            .record(
                NewConflict {
                    uid: "u1".into(),
                    collection: "c1".into(),
                    path: "c1/u1.ics".into(),
                    kind: ConflictKind::BothChanged,
                    held,
                    vdir_holds: Side::Local,
                    local: Some(LOCAL.into()),
                    remote: Some(REMOTE.into()),
                },
                now(),
            )
            .unwrap();
        if choose {
            store.choose(&c.id, Side::Remote).unwrap();
        }
        c.id
    }

    /// Runs the hook under `bound`; the two files vdirsyncer would pass.
    fn run(&self, bound: StorageFormat) -> (Result<(), String>, String, String) {
        let (a, b) = (self.dir.path().join("a"), self.dir.path().join("b"));
        fs::create_dir_all(&a).unwrap();
        fs::create_dir_all(&b).unwrap();
        let local = a.join(LOCAL_STORAGE);
        let remote = b.join("twydo_remote");
        fs::write(&local, LOCAL).unwrap();
        fs::write(&remote, REMOTE).unwrap();
        let r = conflict_hook_as(&self.cfg, bound, &local, &remote, now())
            .map(|_| ())
            .map_err(|e| e.to_string());
        (
            r,
            fs::read_to_string(&local).unwrap(),
            fs::read_to_string(&remote).unwrap(),
        )
    }

    fn conflicts(&self) -> Vec<(String, ConflictState, Option<Side>)> {
        ConflictStore::open(&self.state())
            .unwrap()
            .list()
            .unwrap()
            .into_iter()
            .map(|c| (c.id, c.state, c.choice))
            .collect()
    }
}

#[test]
fn a_foreign_conflict_is_not_applied_matched_or_recorded_beside() {
    for held in [true, false] {
        let hook = Hook::new(StorageFormat::New);
        hook.conflict(StorageFormat::Legacy, held, true);
        let before = hook.conflicts();
        let (r, local, remote) = hook.run(StorageFormat::New);
        let err = r.unwrap_err();
        assert!(err.contains("[storage] format = \"legacy\""), "{err}");
        assert_eq!((local.as_str(), remote.as_str()), (LOCAL, REMOTE));
        assert_eq!(hook.conflicts(), before, "held = {held}");
        // Its own format finishes it.
        let (r, local, _) = hook.run(StorageFormat::Legacy);
        r.unwrap();
        assert_eq!(local, REMOTE);
    }
}

#[test]
fn a_conflict_of_the_bound_format_resolves_normally_and_not_in_reverse() {
    let hook = Hook::new(StorageFormat::New);
    hook.conflict(StorageFormat::New, true, true);
    let (r, local, _) = hook.run(StorageFormat::New);
    r.unwrap();
    assert_eq!(local, REMOTE);
    // The mirror image: a New conflict is held by a legacy daemon.
    let hook = Hook::new(StorageFormat::Legacy);
    hook.conflict(StorageFormat::New, true, true);
    let (r, local, remote) = hook.run(StorageFormat::Legacy);
    let err = r.unwrap_err();
    assert!(err.contains("[storage] format = \"new\""), "{err}");
    assert_eq!((local.as_str(), remote.as_str()), (LOCAL, REMOTE));
}

#[test]
fn the_hook_uses_the_runners_format_not_the_configuration() {
    // The configuration was flipped to `new` during a legacy run: the hook still acts as the
    // run's format, so a legacy choice is applied and a new conflict is recorded as legacy.
    let hook = Hook::new(StorageFormat::New);
    hook.conflict(StorageFormat::Legacy, true, true);
    let (r, local, _) = hook.run(StorageFormat::Legacy);
    r.unwrap();
    assert_eq!(local, REMOTE);

    let hook = Hook::new(StorageFormat::New);
    let (r, _, _) = hook.run(StorageFormat::Legacy);
    r.unwrap();
    let store = ConflictStore::open(&hook.state()).unwrap();
    assert_eq!(
        store.list().unwrap()[0].storage,
        StorageFormat::Legacy,
        "tagged at detection with the run's format"
    );
}

#[test]
fn resolving_a_foreign_conflict_is_refused_and_changes_nothing() {
    use twydo_core::sync::resolve::{Keep, resolve};
    let hook = Hook::new(StorageFormat::New);
    let id = hook.conflict(StorageFormat::Legacy, false, false);
    let before = hook.conflicts();
    let writer = Writer::open(&hook.cfg, matrix()).unwrap();
    for keep in [Keep::Local, Keep::Remote, Keep::Current] {
        let err = resolve(&hook.cfg, &writer, &id, keep, now()).unwrap_err();
        assert!(
            err.to_string().contains("made under the legacy format"),
            "{err}"
        );
    }
    assert_eq!(hook.conflicts(), before);
    assert_eq!(
        fs::read_to_string(hook.cfg.vdir.join("c1/u1.ics")).unwrap(),
        LOCAL
    );
    // Under its own format it resolves.
    let mut cfg = hook.cfg.clone();
    cfg.storage.format = StorageFormat::Legacy;
    let writer = Writer::open(&cfg, matrix()).unwrap();
    resolve(&cfg, &writer, &id, Keep::Current, now()).unwrap();
}

#[test]
fn a_legacy_open_conflict_holds_a_new_daemon_until_it_is_chosen_and_closed() {
    let hook = Hook::new(StorageFormat::New);
    let id = hook.conflict(StorageFormat::Legacy, true, false);
    let state = hook.state();
    assert_eq!(
        foreign_pending(&state, StorageFormat::New).unwrap(),
        Foreign::One(StorageFormat::Legacy)
    );
    let message = held_message(&state, StorageFormat::New).unwrap().unwrap();
    assert!(message.contains(&format!("conflict {id}")), "{message}");
    assert!(message.contains("tdo conflicts"), "{message}");
    // Chosen and applied under legacy, then closed by the sync that follows.
    let store = ConflictStore::open(&state).unwrap();
    store.choose(&id, Side::Remote).unwrap();
    let (r, local, _) = hook.run(StorageFormat::Legacy);
    r.unwrap();
    assert_eq!(local, REMOTE);
    store.mark_resolved(&id, now()).unwrap();
    assert_eq!(
        foreign_pending(&state, StorageFormat::New).unwrap(),
        Foreign::None
    );
}

// ---------------------------------------------------------------------------------------------
// List operations.

#[test]
fn a_remote_confirmed_legacy_list_delete_holds_a_new_daemon_until_reconciled() {
    use twydo_core::lists::call::RemoteRequest;
    use twydo_core::lists::operation::{self, Phase};
    let root = tempfile::tempdir().unwrap();
    let mut cfg = twydo_core::config::Config::with_vdir(root.path().join("vdir"));
    cfg.state_dir = Some(root.path().join("state"));
    cfg.sync = Some(Default::default());
    fs::create_dir_all(cfg.vdir.join("synthetic")).unwrap();
    fs::write(cfg.vdir.join("synthetic/displayname"), "Synthetic").unwrap();
    let mut request = RemoteRequest::new(&cfg, "edit").unwrap();
    request.collection = Some("synthetic".into());
    let mut record = operation::prepare(&cfg, request, now()).unwrap();
    assert_eq!(record.storage, StorageFormat::Legacy);
    operation::set_phase(&cfg, &mut record, Phase::RemoteStarted).unwrap();
    operation::set_phase(&cfg, &mut record, Phase::RemoteConfirmed).unwrap();
    let state = bind_vdir_state(&cfg.state_dir(), &cfg.vdir).unwrap();

    let mut new_cfg = cfg.clone();
    new_cfg.storage.format = StorageFormat::New;
    let message = held_message(&state, StorageFormat::New).unwrap().unwrap();
    assert!(
        message.contains(&format!("list operation {}", record.id)),
        "{message}"
    );
    // Held: nothing is recovered, and no new list operation starts beside it.
    let writer = Writer::open(&new_cfg, matrix()).unwrap();
    assert!(
        writer
            .lock(Duration::ZERO)
            .unwrap()
            .unwrap()
            .recover()
            .is_err()
    );
    let mut other = RemoteRequest::new(&new_cfg, "edit").unwrap();
    other.collection = Some("synthetic".into());
    assert!(operation::prepare(&new_cfg, other, now()).is_err());
    assert!(operation::check_format(&record, StorageFormat::New).is_err());
    assert!(operation::check_format(&record, StorageFormat::Legacy).is_ok());

    // Reconciled under legacy (here: finished), then `new` is free.
    operation::set_phase(&cfg, &mut record, Phase::LocalConfirmed).unwrap();
    operation::finish(&cfg, &mut record).unwrap();
    assert_eq!(
        foreign_pending(&state, StorageFormat::New).unwrap(),
        Foreign::None
    );
    let mut request = RemoteRequest::new(&new_cfg, "edit").unwrap();
    request.collection = Some("synthetic".into());
    let record = operation::prepare(&new_cfg, request, now()).unwrap();
    assert_eq!(record.storage, StorageFormat::New);
}

#[test]
fn a_foreign_queued_item_is_not_withdrawn_and_an_unreadable_manifest_is_listed() {
    let env = env();
    add_second_task(&env);
    let item = queue_legacy_edit(&env, "Queued");
    let new = writer_in(&env, StorageFormat::New);
    let err = new.cancel(&item, &ctx(&env)).unwrap_err().to_string();
    assert!(err.contains("made under the legacy format"), "{err}");
    assert_eq!(
        Queue::open(new.state_dir()).unwrap().list().unwrap().len(),
        1
    );

    let state = new.state_dir().to_path_buf();
    fs::create_dir_all(state.join("sync")).unwrap();
    fs::write(Manifest::path(&state), "{ not json").unwrap();
    let scan = twydo_core::store::journal::scan_pending(&state, StorageFormat::Legacy).unwrap();
    assert!(
        scan.unreadable.iter().any(|u| u == "sync manifest"),
        "{scan:?}"
    );
}

#[test]
fn held_messages_name_their_remedy() {
    // An erroring collection: its held manifest evidence.
    let env = env();
    let new = writer_in(&env, StorageFormat::New);
    let mut m = Manifest::default();
    m.lists.insert("c1".into(), vec!["c1/a.ics".into()]);
    m.held.insert("c1".into());
    m.save(new.state_dir()).unwrap();
    let message = held_message(new.state_dir(), StorageFormat::New)
        .unwrap()
        .unwrap();
    assert!(
        message.contains(
            "start with `[storage] format = \"legacy\"`, fix the reported list or sync error, \
             and let one sync succeed before switching back"
        ),
        "{message}"
    );
    assert!(!message.contains("switching back before that"), "{message}");

    // A recovered collection: an entry applied, not yet confirmed by a sync.
    let env = self::env();
    let id = leave_prepared(&env, StorageFormat::Legacy, "Planned");
    let new = writer_in(&env, StorageFormat::New);
    Journal::open(new.state_dir())
        .unwrap()
        .set_stage(&id, Stage::Applied)
        .unwrap();
    let message = held_message(new.state_dir(), StorageFormat::New)
        .unwrap()
        .unwrap();
    assert!(
        message.contains(
            "they are confirmed only by a successful sync under legacy; switching back before \
             that keeps them held"
        ),
        "{message}"
    );
    assert!(!message.contains("fix the reported list"), "{message}");
}
