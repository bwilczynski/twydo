//! Collection markers must fence task writes, queueing and ordinary sync.

mod common;

use chrono::Utc;
use common::store::Store;
use std::fs;
use twydo_core::config::{Config, SyncConfig};
use twydo_core::lists::{
    call::RemoteRequest,
    operation::{self, Phase},
};
use twydo_core::store::journal::Journal;

fn setup() -> (tempfile::TempDir, Config, RemoteRequest) {
    let root = tempfile::tempdir().unwrap();
    let mut cfg = Config::with_vdir(root.path().join("vdir"));
    cfg.state_dir = Some(root.path().join("state"));
    cfg.sync = Some(SyncConfig::default());
    fs::create_dir_all(cfg.vdir.join("synthetic")).unwrap();
    fs::write(cfg.vdir.join("synthetic/displayname"), "Synthetic").unwrap();
    let mut request = RemoteRequest::new(&cfg, "edit").unwrap();
    request.collection = Some("synthetic".into());
    (root, cfg, request)
}

#[test]
fn unfinished_operation_fences_recovery_and_sync_without_running_a_command() {
    let (_root, cfg, request) = setup();
    let record = operation::prepare(&cfg, request, Utc::now()).unwrap();
    let state = twydo_core::store::bind_vdir_state(&cfg.state_dir(), &cfg.vdir).unwrap();
    assert!(operation::ensure_idle(&state).is_err());
    assert!(Store::open(&cfg).is_err());
    let sync = common::sync::run(&cfg, &Default::default(), Utc::now());
    assert!(sync.is_err());
    assert!(Journal::open(&state).unwrap().list().unwrap().is_empty());
    assert_eq!(
        fs::read_to_string(cfg.vdir.join("synthetic/displayname")).unwrap(),
        "Synthetic"
    );
    assert_eq!(record.phase, Phase::Prepared);
}

#[test]
fn read_only_preview_reconciliation_clears_its_fence_before_refusing() {
    let (_root, cfg, mut request) = setup();
    request.action = "preview-delete".into();
    let record = operation::prepare(&cfg, request, Utc::now()).unwrap();
    let mut service = twydo_core::lists::ListService::open(&cfg, None).unwrap();
    let error = service.reconcile(&record.id).unwrap_err().to_string();
    assert!(error.contains("read-only"), "{error}");
    assert!(operation::active(&cfg).unwrap().is_none());
}

#[test]
fn stale_collection_bytes_cannot_be_confirmed_or_silently_rebased() {
    let (_root, cfg, request) = setup();
    let mut record = operation::prepare(&cfg, request, Utc::now()).unwrap();
    fs::write(
        cfg.vdir.join("synthetic/new.ics"),
        "synthetic concurrent task",
    )
    .unwrap();
    assert!(operation::validate_local(&record).is_err());
    assert!(operation::finish(&cfg, &mut record).is_err());
    let state = twydo_core::store::bind_vdir_state(&cfg.state_dir(), &cfg.vdir).unwrap();
    assert!(operation::ensure_idle(&state).is_err());
}

#[test]
fn operation_requires_explicit_remote_and_local_confirmation() {
    let (_root, cfg, request) = setup();
    let mut record = operation::prepare(&cfg, request, Utc::now()).unwrap();
    assert!(operation::finish(&cfg, &mut record).is_err());
    operation::set_phase(&cfg, &mut record, Phase::RemoteStarted).unwrap();
    operation::set_phase(&cfg, &mut record, Phase::RemoteConfirmed).unwrap();
    operation::set_phase(&cfg, &mut record, Phase::LocalConfirmed).unwrap();
    operation::finish(&cfg, &mut record).unwrap();
    let state = twydo_core::store::bind_vdir_state(&cfg.state_dir(), &cfg.vdir).unwrap();
    operation::ensure_idle(&state).unwrap();
    assert!(Store::open(&cfg).is_ok());
}

#[test]
fn malformed_active_marker_fails_closed() {
    let (_root, cfg, request) = setup();
    operation::prepare(&cfg, request, Utc::now()).unwrap();
    let state = twydo_core::store::bind_vdir_state(&cfg.state_dir(), &cfg.vdir).unwrap();
    fs::write(state.join("lists/active"), "../other").unwrap();
    assert!(operation::ensure_idle(&state).is_err());
}

#[test]
fn unreadable_queue_prevents_preparing_a_collection_operation() {
    let (_root, cfg, request) = setup();
    let state = twydo_core::store::bind_vdir_state(&cfg.state_dir(), &cfg.vdir).unwrap();
    fs::create_dir_all(state.join("queue")).unwrap();
    fs::write(state.join("queue/interrupted.json"), "{").unwrap();
    assert!(operation::prepare(&cfg, request, Utc::now()).is_err());
    assert!(!state.join("lists/active").exists());
}

/// While a list operation talks to the server it owns the sync run lock and a shared vdir
/// lock: no sync and no task writer can interleave, local readers stay responsive, and both
/// locks are released when the operation ends.
#[cfg(unix)]
#[test]
fn a_list_operation_holds_the_run_lock_and_a_shared_vdir_lock_until_it_ends() {
    use common::lists::{count, locks, offline};
    use twydo_core::lists::{ListRequest, ListService};
    let (d, _server, cfg) = offline();
    let mut service = ListService::open(&cfg, None).unwrap();
    service
        .execute(ListRequest::Create {
            id: "new-id".into(),
            name: "Synthetic list".into(),
            color: (50, 137, 210),
        })
        .unwrap();
    let idle = locks(&cfg);
    assert!(!idle.run_held && !idle.vdir_exclusive_refused && idle.shared_allowed);
    // The server holds the next write for a second, with the operation running.
    twydo_testdav::flag_value(d.path(), "slow_write", "1");
    let expected = service.state("new-id").unwrap();
    let during = std::thread::scope(|scope| {
        let edit = scope.spawn(|| {
            service
                .execute(ListRequest::Edit {
                    id: "new-id".into(),
                    name: "Renamed".into(),
                    color: expected.color,
                    expected: expected.clone(),
                })
                .unwrap()
        });
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while count(d.path(), "PROPPATCH") == 0 {
            assert!(
                std::time::Instant::now() < deadline,
                "the write never started"
            );
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let during = locks(&cfg);
        edit.join().unwrap();
        during
    });
    assert!(during.run_held, "the run lock was not held");
    assert!(
        during.vdir_exclusive_refused,
        "an exclusive vdir lock was granted during the operation"
    );
    assert!(
        during.shared_allowed,
        "readers must remain responsive during the remote-only phase"
    );
    let after = locks(&cfg);
    assert!(!after.run_held && !after.vdir_exclusive_refused && after.shared_allowed);
    assert_eq!(service.state("new-id").unwrap().name, "Renamed");
}

/// The fence moved from `Queue::push` to the drain (daemon plan 2): an edit queued while a
/// list operation runs is written to the queue, and a drain during the operation refuses an
/// item of the fenced list with the fence's message; unrelated queued work waits.
#[test]
fn active_marker_fences_queued_edits_at_drain_and_preserves_unrelated_queued_work() {
    use twydo_core::edit::{NewTask, Op};
    use twydo_core::store::{DrainOutcome, Submitted, fsio::VdirLock, queue::Queue};
    use twydo_core::views::Snapshot;
    let (_root, cfg, request) = setup();
    fs::create_dir(cfg.vdir.join("other")).unwrap();
    let view = Snapshot::new(twydo_core::vdir::load(&cfg.vdir).unwrap(), cfg.clone());
    let (mut store, _) = Store::open(&cfg).unwrap();
    let state = store.state_dir().to_path_buf();
    let queue = Queue::open(&state).unwrap();
    let lock = VdirLock::exclusive(&state).unwrap();
    let mut queued = |list: &str| {
        let submitted = store
            .submit(
                &view,
                &Op::Create(NewTask::plain(list, "Synthetic task")),
                "create",
                "test",
                Utc::now(),
            )
            .unwrap();
        let Submitted::Queued(item) = submitted else {
            panic!("expected queued create")
        };
        item
    };
    let item = queued("other");
    // An edit of the fenced list, as one saved during the list job: planned before the
    // operation, queued after it began.
    let fenced = queued("synthetic");
    assert!(queue.cancel(&fenced.id).unwrap());
    drop(lock);
    let mut operation = operation::prepare(&cfg, request, Utc::now()).unwrap();
    queue.push(&fenced).unwrap();
    assert!(
        store
            .submit(
                &view,
                &Op::Create(NewTask::plain("synthetic", "Another task")),
                "create",
                "test",
                Utc::now()
            )
            .is_err(),
        "an edit saved outside a list job is still fenced at once"
    );
    let drained = store.drain(Utc::now()).unwrap();
    assert_eq!(drained.len(), 1);
    assert_eq!(drained[0].item.id, fenced.id);
    let DrainOutcome::Refused(reason) = &drained[0].outcome else {
        panic!("expected a refusal: {:?}", drained[0].outcome)
    };
    assert!(
        reason.contains("is unfinished; reconcile it before writing or syncing"),
        "{reason}"
    );
    assert_eq!(queue.list().unwrap(), vec![item.clone()]);
    let error = store.drain(Utc::now()).unwrap_err().to_string();
    assert!(error.contains("is unfinished"), "{error}");
    operation::set_phase(&cfg, &mut operation, Phase::RemoteStarted).unwrap();
    operation::set_phase(&cfg, &mut operation, Phase::RemoteConfirmed).unwrap();
    operation::set_phase(&cfg, &mut operation, Phase::LocalConfirmed).unwrap();
    operation::finish(&cfg, &mut operation).unwrap();
    assert_eq!(queue.list().unwrap(), vec![item]);
    assert_eq!(store.drain(Utc::now()).unwrap().len(), 1);
    assert_eq!(Journal::open(&state).unwrap().pending().unwrap().len(), 1);
}

/// Undo and redo never plan through the gate, so a queued one is fenced when it is saved:
/// with an operation active and the vdir held, both are refused at once.
#[test]
fn queued_undo_and_redo_keep_the_save_time_fence() {
    use twydo_core::edit::{NewTask, Op};
    use twydo_core::store::{Submitted, fsio::VdirLock};
    use twydo_core::views::Snapshot;
    let (_root, cfg, request) = setup();
    fs::create_dir(cfg.vdir.join("other")).unwrap();
    let view = Snapshot::new(twydo_core::vdir::load(&cfg.vdir).unwrap(), cfg.clone());
    let (mut store, _) = Store::open(&cfg).unwrap();
    let state = store.state_dir().to_path_buf();
    let create = |title: &str| Op::Create(NewTask::plain("other", title));
    // An undo of an applied step.
    let applied = store
        .submit(&view, &create("Applied"), "create", "test", Utc::now())
        .unwrap();
    assert!(matches!(applied, Submitted::Applied(_)));
    // A redo of a cancelled step: queued while the vdir is held, then undone (cancelled).
    let lock = VdirLock::exclusive(&state).unwrap();
    let queued = store
        .submit(&view, &create("Queued"), "create", "test", Utc::now())
        .unwrap();
    assert!(matches!(queued, Submitted::Queued(_)));
    assert!(matches!(
        store.undo_last(Utc::now()).unwrap(),
        Submitted::Cancelled
    ));
    drop(lock);
    let _operation = operation::prepare(&cfg, request, Utc::now()).unwrap();
    let _lock = VdirLock::exclusive(&state).unwrap();
    for (what, got) in [
        ("undo", store.undo_last(Utc::now())),
        // The redo stack holds the cancelled create.
        ("redo", store.redo_last(Utc::now())),
    ] {
        let error = got.unwrap_err().to_string();
        assert!(
            error.contains("is unfinished; reconcile it before writing or syncing"),
            "{what}: {error}"
        );
    }
    assert!(
        twydo_core::store::queue::Queue::open(&state)
            .unwrap()
            .list()
            .unwrap()
            .is_empty()
    );
}

#[test]
fn metadata_finalization_preserves_tasks_and_is_repeatable_after_partial_writes() {
    let (_root, cfg, request) = setup();
    fs::write(cfg.vdir.join("synthetic/held.ics"), "held synthetic bytes").unwrap();
    let mut record = operation::prepare(&cfg, request, Utc::now()).unwrap();
    operation::set_phase(&cfg, &mut record, Phase::RemoteStarted).unwrap();
    record.receipt = Some(serde_json::json!({"name":"After", "color":"#379417"}));
    operation::set_phase(&cfg, &mut record, Phase::RemoteConfirmed).unwrap();
    operation::finalize_metadata(&cfg, &mut record).unwrap();
    assert_eq!(
        fs::read_to_string(cfg.vdir.join("synthetic/displayname")).unwrap(),
        "After"
    );
    assert_eq!(
        fs::read_to_string(cfg.vdir.join("synthetic/color")).unwrap(),
        "#379417"
    );
    assert_eq!(
        fs::read_to_string(cfg.vdir.join("synthetic/held.ics")).unwrap(),
        "held synthetic bytes"
    );
    // An interruption can leave either the old or new metadata file; both are recorded.
    fs::write(cfg.vdir.join("synthetic/displayname"), "Synthetic").unwrap();
    let temp = cfg.vdir.join("synthetic/.displayname.tdo-tmp");
    fs::write(&temp, "Af").unwrap();
    operation::finalize_metadata(&cfg, &mut record).unwrap();
    assert!(!temp.exists());
    assert_eq!(
        fs::read_to_string(cfg.vdir.join("synthetic/displayname")).unwrap(),
        "After"
    );
    fs::write(cfg.vdir.join("synthetic/held.ics"), "remote edit").unwrap();
    // Refuse changed task bytes before deleting even a recognized scratch file.
    fs::write(&temp, "Af").unwrap();
    assert!(operation::finalize_metadata(&cfg, &mut record).is_err());
    assert_eq!(fs::read_to_string(&temp).unwrap(), "Af");
}

#[test]
fn metadata_temp_recovery_still_refuses_unexpected_or_changed_bytes() {
    for (name, bytes) in [
        (".displayname.tdo-tmp", "unexpected"),
        (".color.tdo-tmp", "#379417extra"),
        (".held.ics.tdo-tmp", "held synthetic bytes"),
        ("held.ics", "changed task"),
    ] {
        let (_root, cfg, request) = setup();
        fs::write(cfg.vdir.join("synthetic/held.ics"), "held synthetic bytes").unwrap();
        let mut record = operation::prepare(&cfg, request, Utc::now()).unwrap();
        operation::set_phase(&cfg, &mut record, Phase::RemoteStarted).unwrap();
        record.receipt = Some(serde_json::json!({"name":"After", "color":"#379417"}));
        operation::set_phase(&cfg, &mut record, Phase::RemoteConfirmed).unwrap();
        operation::finalize_metadata(&cfg, &mut record).unwrap();
        let path = cfg.vdir.join("synthetic").join(name);
        fs::write(&path, bytes).unwrap();
        assert!(
            operation::finalize_metadata(&cfg, &mut record).is_err(),
            "{name}"
        );
        assert_eq!(fs::read_to_string(path).unwrap(), bytes);
    }
}

#[test]
fn metadata_finalization_preserves_preexisting_temporary_files() {
    let (_root, cfg, request) = setup();
    let path = cfg.vdir.join("synthetic/.displayname.tdo-tmp");
    fs::write(&path, "A").unwrap();
    let mut record = operation::prepare(&cfg, request, Utc::now()).unwrap();
    operation::set_phase(&cfg, &mut record, Phase::RemoteStarted).unwrap();
    record.receipt = Some(serde_json::json!({"name":"After", "color":"#379417"}));
    operation::set_phase(&cfg, &mut record, Phase::RemoteConfirmed).unwrap();
    assert!(operation::finalize_metadata(&cfg, &mut record).is_err());
    assert_eq!(fs::read_to_string(&path).unwrap(), "A");
    assert_eq!(
        fs::read_to_string(cfg.vdir.join("synthetic/displayname")).unwrap(),
        "Synthetic"
    );
}

fn confirm(
    cfg: &Config,
    request: RemoteRequest,
    receipt: serde_json::Value,
) -> operation::ListOperation {
    let mut record = operation::prepare(cfg, request, Utc::now()).unwrap();
    operation::set_phase(cfg, &mut record, Phase::RemoteStarted).unwrap();
    record.receipt = Some(receipt);
    operation::set_phase(cfg, &mut record, Phase::RemoteConfirmed).unwrap();
    record
}

#[test]
fn order_edit_finalizes_the_local_order_file() {
    let (_root, cfg, mut request) = setup();
    request.order = Some(2048);
    fs::write(cfg.vdir.join("synthetic/held.ics"), "held synthetic bytes").unwrap();
    let mut record = confirm(
        &cfg,
        request,
        serde_json::json!({"name":"Synthetic", "color":null, "order":"2048"}),
    );
    operation::finalize_metadata(&cfg, &mut record).unwrap();
    let dir = cfg.vdir.join("synthetic");
    assert_eq!(fs::read_to_string(dir.join("order")).unwrap(), "2048");
    assert_eq!(
        fs::read_to_string(dir.join("displayname")).unwrap(),
        "Synthetic"
    );
    assert_eq!(
        fs::read_to_string(dir.join("held.ics")).unwrap(),
        "held synthetic bytes"
    );
    assert!(!dir.join("color").exists());
}

#[test]
fn receipt_null_order_removes_the_file() {
    let (_root, cfg, request) = setup();
    fs::write(cfg.vdir.join("synthetic/order"), "512").unwrap();
    let mut record = confirm(
        &cfg,
        request,
        serde_json::json!({"name":"Synthetic", "color":null, "order":null}),
    );
    operation::finalize_metadata(&cfg, &mut record).unwrap();
    assert!(!cfg.vdir.join("synthetic/order").exists());
}

#[test]
fn receipt_without_order_keeps_the_file() {
    let (_root, cfg, request) = setup();
    fs::write(cfg.vdir.join("synthetic/order"), "0512").unwrap();
    let mut record = confirm(
        &cfg,
        request,
        serde_json::json!({"name":"Synthetic", "color":null}),
    );
    operation::finalize_metadata(&cfg, &mut record).unwrap();
    assert_eq!(
        fs::read(cfg.vdir.join("synthetic/order")).unwrap(),
        b"0512".to_vec()
    );
}
