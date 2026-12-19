mod common;

use std::fs;
use twydo_core::{
    config::Config,
    lists::{ListResult, ListService, backup},
};
use twydo_testdav::{add_collection, add_resource, calls, collections, flag, flag_value};

const REMOTE_TASK: &str = "BEGIN:VCALENDAR\r\nBEGIN:VTODO\r\nUID:local\r\nSUMMARY:Synthetic remote\r\nEND:VTODO\r\nEND:VCALENDAR\r\n";
const SECOND_TASK: &str = "BEGIN:VCALENDAR\r\nBEGIN:VTODO\r\nUID:remote-2\r\nSUMMARY:Second remote task\r\nEND:VTODO\r\nEND:VCALENDAR\r\n";

fn offline() -> (tempfile::TempDir, twydo_testdav::FakeDav, Config) {
    let (d, server, cfg) = common::lists::offline();
    fs::create_dir_all(cfg.vdir.join("synthetic")).unwrap();
    fs::write(cfg.vdir.join("synthetic/displayname"), "Before").unwrap();
    fs::write(
        cfg.vdir.join("synthetic/local.ics"),
        b"BEGIN:VCALENDAR\r\nBEGIN:VTODO\r\nUID:local\r\nSUMMARY:Synthetic local\r\nEND:VTODO\r\nEND:VCALENDAR\r\n",
    )
    .unwrap();
    fs::write(
        cfg.vdir.join("synthetic/unknown.dat"),
        b"opaque local bytes\0",
    )
    .unwrap();
    add_collection(d.path(), "synthetic", "Before", "#3289D2");
    add_resource(d.path(), "synthetic", "remote.ics", "\"v0\"", REMOTE_TASK);
    add_resource(d.path(), "synthetic", "second.ics", "\"v1\"", SECOND_TASK);
    (d, server, cfg)
}

#[test]
fn preview_preserves_remote_and_local_raw_content_without_deleting() {
    let (d, _server, cfg) = offline();
    let before = twydo_core::lists::operation::snapshot(&cfg.vdir.join("synthetic")).unwrap();
    let mut service = ListService::open(&cfg, None).unwrap();
    let preview = service.preview_delete("synthetic").unwrap();
    assert_eq!(preview.resources, 2);
    let saved = backup::get(&cfg, &preview.backup).unwrap();
    assert_eq!(saved.local, before.unwrap());
    assert_eq!(
        saved.remote.resources[0].data().unwrap(),
        REMOTE_TASK.as_bytes()
    );
    assert_eq!(
        saved.remote.resources[1].data().unwrap(),
        SECOND_TASK.as_bytes()
    );
    assert!(
        twydo_core::lists::operation::active(&cfg)
            .unwrap()
            .is_none()
    );
    assert!(!calls(d.path()).iter().any(|v| v == "DELETE"));
    let export = d.path().join("export");
    backup::export(&cfg, &preview.backup, &export).unwrap();
    assert_eq!(
        fs::read(export.join("remote/0000.bin")).unwrap(),
        REMOTE_TASK.as_bytes()
    );
    assert!(backup::export(&cfg, &preview.backup, &export).is_err());
    assert!(backup::export(&cfg, &preview.backup, &cfg.vdir.join("export")).is_err());
}

#[test]
fn incomplete_inventory_never_publishes_a_backup_or_leaves_a_write_fence() {
    let (d, _server, cfg) = offline();
    flag_value(d.path(), "inventory_fault", "weak");
    assert!(
        ListService::open(&cfg, None)
            .unwrap()
            .preview_delete("synthetic")
            .is_err()
    );
    assert!(backup::list(&cfg).unwrap().is_empty());
    assert!(
        twydo_core::lists::operation::active(&cfg)
            .unwrap()
            .is_none()
    );
    assert!(cfg.vdir.join("synthetic/local.ics").exists());
}

#[test]
fn failed_backup_publication_never_deletes_and_releases_the_read_only_fence() {
    let (d, _server, cfg) = offline();
    let bound = twydo_core::store::bind_vdir_state(&cfg.state_dir(), &cfg.vdir).unwrap();
    fs::create_dir_all(bound.join("lists")).unwrap();
    fs::write(
        bound.join("lists/backups"),
        b"synthetic unusable destination",
    )
    .unwrap();
    assert!(
        ListService::open(&cfg, None)
            .unwrap()
            .preview_delete("synthetic")
            .is_err()
    );
    assert!(
        twydo_core::lists::operation::active(&cfg)
            .unwrap()
            .is_none()
    );
    assert!(!calls(d.path()).iter().any(|v| v == "DELETE"));
}

#[test]
fn interrupted_read_only_preview_can_be_cleared_without_repeating_network_requests() {
    let (d, _server, cfg) = offline();
    let mut request = twydo_core::lists::call::RemoteRequest::new(&cfg, "preview-delete").unwrap();
    request.collection = Some("synthetic".into());
    let mut record =
        twydo_core::lists::operation::prepare(&cfg, request, chrono::Utc::now()).unwrap();
    twydo_core::lists::operation::set_phase(
        &cfg,
        &mut record,
        twydo_core::lists::operation::Phase::RemoteStarted,
    )
    .unwrap();
    let message = ListService::open(&cfg, None)
        .unwrap()
        .reconcile(&record.id)
        .unwrap_err()
        .to_string();
    assert!(message.contains("read-only"));
    assert!(
        twydo_core::lists::operation::active(&cfg)
            .unwrap()
            .is_none()
    );
    assert!(calls(d.path()).is_empty());
}

#[test]
fn backup_integrity_and_private_directory_permissions_are_checked_before_export() {
    use std::os::unix::fs::PermissionsExt;
    let (d, _server, cfg) = offline();
    let preview = ListService::open(&cfg, None)
        .unwrap()
        .preview_delete("synthetic")
        .unwrap();
    let bound = twydo_core::store::existing_vdir_state(&cfg.state_dir(), &cfg.vdir)
        .unwrap()
        .unwrap();
    let directory = bound.join("lists/backups").join(&preview.backup);
    assert_eq!(
        fs::metadata(&directory).unwrap().permissions().mode() & 0o777,
        0o700
    );
    let manifest = directory.join("backup.json");
    let mut value: serde_json::Value =
        serde_json::from_slice(&fs::read(&manifest).unwrap()).unwrap();
    value["remote"]["resources"][0]["sha256"] = "invalid".into();
    fs::write(&manifest, value.to_string()).unwrap();
    assert!(backup::export(&cfg, &preview.backup, &d.path().join("export")).is_err());
    assert!(!d.path().join("export").exists());
}

fn deletes(d: &std::path::Path) -> usize {
    calls(d).iter().filter(|v| *v == "DELETE").count()
}
fn set_flag(d: &std::path::Path, name: &str) {
    flag(d, name);
}
fn no_active(cfg: &Config) {
    assert!(twydo_core::lists::operation::active(cfg).unwrap().is_none());
}

#[test]
fn delete_sends_one_delete_retires_local_copy_and_keeps_backup() {
    let (d, _server, cfg) = offline();
    let mut service = ListService::open(&cfg, None).unwrap();
    let preview = service.preview_delete("synthetic").unwrap();
    let ListResult::Deleted {
        collection,
        name,
        backup: saved,
        retired,
        ..
    } = service.delete_list(&preview).unwrap()
    else {
        panic!("expected a deletion")
    };
    assert_eq!(
        (collection.as_str(), name.as_str()),
        ("synthetic", "Before")
    );
    assert_eq!(saved, preview.backup);
    assert_eq!(deletes(d.path()), 1);
    assert!(!collections(d.path()).contains_key("synthetic"));
    assert!(!cfg.vdir.join("synthetic").exists());
    assert!(backup::get(&cfg, &saved).is_ok());
    backup::export(&cfg, &saved, &d.path().join("export")).unwrap();
    let kept = twydo_core::retired::get(&cfg, &retired).unwrap();
    assert!(kept.retired);
    assert_eq!(kept.collection, "synthetic");
    no_active(&cfg);
    let state = twydo_core::store::bind_vdir_state(&cfg.state_dir(), &cfg.vdir).unwrap();
    assert!(state.join("sync/rediscover").exists());
}

fn offline_new() -> (tempfile::TempDir, twydo_testdav::FakeDav, Config) {
    let (d, server, mut cfg) = offline();
    cfg.storage.format = twydo_core::config::StorageFormat::New;
    fs::write(
        cfg.vdir.join("synthetic/local.ics"),
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Synthetic//EN\r\nBEGIN:VTODO\r\nUID:l\r\n\
         SUMMARY:l\r\nEND:VTODO\r\nEND:VCALENDAR\r\n",
    )
    .unwrap();
    (d, server, cfg)
}

#[test]
fn delete_retires_the_local_copy_on_the_new_format() {
    let (d, _server, cfg) = offline_new();
    let mut service = ListService::open(&cfg, None).unwrap();
    let preview = service.preview_delete("synthetic").unwrap();
    let ListResult::Deleted { retired, .. } = service.delete_list(&preview).unwrap() else {
        panic!("expected a deletion")
    };
    assert_eq!(deletes(d.path()), 1);
    assert!(!cfg.vdir.join("synthetic").exists());
    let kept = twydo_core::retired::get(&cfg, &retired).unwrap();
    assert!(kept.retired);
    assert_eq!(kept.storage, twydo_core::config::StorageFormat::New);
    no_active(&cfg);
}

#[test]
fn delete_succeeds_when_the_collection_was_forgotten_before() {
    let (_d, _server, cfg) = offline();
    // A copy retired with a later timestamp must not be mistaken for this deletion's.
    let earlier = twydo_core::retired::preview(&cfg, "Before").unwrap();
    let old = twydo_core::retired::forget(
        &cfg,
        &earlier,
        chrono::Utc::now() + chrono::Duration::hours(1),
    )
    .unwrap();
    // The list is discovered again with the same collection identity.
    fs::create_dir_all(cfg.vdir.join("synthetic")).unwrap();
    fs::write(cfg.vdir.join("synthetic/displayname"), "Before").unwrap();
    fs::write(
        cfg.vdir.join("synthetic/local.ics"),
        b"BEGIN:VCALENDAR\r\nBEGIN:VTODO\r\nUID:local\r\nSUMMARY:Synthetic local\r\nEND:VTODO\r\nEND:VCALENDAR\r\n",
    )
    .unwrap();
    let mut service = ListService::open(&cfg, None).unwrap();
    let preview = service.preview_delete("synthetic").unwrap();
    let ListResult::Deleted { retired, .. } = service.delete_list(&preview).unwrap() else {
        panic!("expected a deletion")
    };
    assert_ne!(retired, old.id);
    assert!(twydo_core::retired::get(&cfg, &retired).unwrap().retired);
    no_active(&cfg);
}

#[test]
fn delete_refuses_changed_local_bytes_without_sending_delete() {
    let (d, _server, cfg) = offline();
    let mut service = ListService::open(&cfg, None).unwrap();
    let preview = service.preview_delete("synthetic").unwrap();
    fs::write(cfg.vdir.join("synthetic/local.ics"), b"BEGIN:VCALENDAR\r\nBEGIN:VTODO\r\nUID:local\r\nSUMMARY:Edited after backup\r\nEND:VTODO\r\nEND:VCALENDAR\r\n").unwrap();
    let message = service.delete_list(&preview).unwrap_err().to_string();
    assert!(message.contains("review deletion again"), "{message}");
    assert_eq!(deletes(d.path()), 0);
    no_active(&cfg);
    assert!(cfg.vdir.join("synthetic").exists());
}

#[test]
fn delete_refuses_changed_remote_inventory_without_sending_delete() {
    let (d, _server, cfg) = offline();
    let mut service = ListService::open(&cfg, None).unwrap();
    let preview = service.preview_delete("synthetic").unwrap();
    set_flag(d.path(), "mutate_before_delete");
    let message = service.delete_list(&preview).unwrap_err().to_string();
    assert!(message.contains("review deletion again"), "{message}");
    assert_eq!(deletes(d.path()), 0);
    no_active(&cfg);
    assert!(cfg.vdir.join("synthetic").exists());
}

#[test]
fn delete_refuses_a_preview_whose_backup_belongs_to_another_list() {
    let (d, _server, cfg) = offline();
    let mut service = ListService::open(&cfg, None).unwrap();
    let mut preview = service.preview_delete("synthetic").unwrap();
    fs::create_dir(cfg.vdir.join("other")).unwrap();
    preview.collection = "other".into();
    assert!(service.delete_list(&preview).is_err());
    assert_eq!(deletes(d.path()), 0);
    no_active(&cfg);
}

#[test]
fn delete_refuses_pending_queue_for_the_list() {
    use crate::common::store::Store;
    use twydo_core::edit::{NewTask, Op};
    use twydo_core::store::Submitted;
    let (d, _server, cfg) = offline();
    let mut service = ListService::open(&cfg, None).unwrap();
    let preview = service.preview_delete("synthetic").unwrap();
    let view =
        twydo_core::views::Snapshot::new(twydo_core::vdir::load(&cfg.vdir).unwrap(), cfg.clone());
    let (mut store, _) = Store::open(&cfg).unwrap();
    // While a sync (here, the lock) holds the vdir the edit waits in the queue.
    let lock = twydo_core::store::fsio::VdirLock::exclusive(store.state_dir()).unwrap();
    let submitted = store
        .submit(
            &view,
            &Op::Create(NewTask::plain("synthetic", "Synthetic task")),
            "create",
            "test",
            chrono::Utc::now(),
        )
        .unwrap();
    assert!(matches!(submitted, Submitted::Queued(_)));
    drop(lock);
    drop(store);
    let message = service.delete_list(&preview).unwrap_err().to_string();
    assert!(message.contains("queued task edits"), "{message}");
    assert_eq!(deletes(d.path()), 0);
    no_active(&cfg);
}

#[cfg(unix)]
#[test]
fn timeout_after_delete_reconciles_absence_and_retires_without_a_second_delete() {
    let (d, _server, mut cfg) = offline();
    cfg.sync.as_mut().unwrap().timeout_secs = 1;
    let mut service = ListService::open(&cfg, None).unwrap();
    let preview = service.preview_delete("synthetic").unwrap();
    set_flag(d.path(), "hang_after_delete_once");
    let message = service.delete_list(&preview).unwrap_err().to_string();
    assert!(message.contains("needs reconciliation"), "{message}");
    assert!(
        cfg.vdir.join("synthetic").exists(),
        "no retirement before confirmation"
    );
    let state = twydo_core::store::bind_vdir_state(&cfg.state_dir(), &cfg.vdir).unwrap();
    let id = fs::read_to_string(state.join("lists/active")).unwrap();
    let result = service.reconcile(id.trim()).unwrap();
    assert!(matches!(result, ListResult::Deleted { .. }), "{result:?}");
    assert_eq!(deletes(d.path()), 1);
    assert!(!cfg.vdir.join("synthetic").exists());
    no_active(&cfg);
    // The finished operation reports the same result when asked again.
    assert!(matches!(
        service.reconcile(id.trim()).unwrap(),
        ListResult::Deleted { .. }
    ));
}

#[cfg(unix)]
#[test]
fn reconcile_with_list_still_present_releases_the_fence() {
    let (d, _server, cfg) = offline();
    let mut service = ListService::open(&cfg, None).unwrap();
    let preview = service.preview_delete("synthetic").unwrap();
    set_flag(d.path(), "fail_delete_once");
    let message = service.delete_list(&preview).unwrap_err().to_string();
    assert!(message.contains("needs reconciliation"), "{message}");
    let state = twydo_core::store::bind_vdir_state(&cfg.state_dir(), &cfg.vdir).unwrap();
    let id = fs::read_to_string(state.join("lists/active")).unwrap();
    let message = service.reconcile(id.trim()).unwrap_err().to_string();
    assert!(message.contains("still exists"), "{message}");
    no_active(&cfg);
    assert!(cfg.vdir.join("synthetic/local.ics").exists());
    assert!(collections(d.path()).contains_key("synthetic"));
    // The list can be deleted again from a fresh preview.
    let preview = service.preview_delete("synthetic").unwrap();
    assert!(matches!(
        service.delete_list(&preview).unwrap(),
        ListResult::Deleted { .. }
    ));
}

#[cfg(unix)]
#[test]
fn deleted_list_is_not_recreated_by_the_next_sync() {
    use twydo_core::sync::discover::discover;
    let (d, _server, cfg) = offline();
    let mut service = ListService::open(&cfg, None).unwrap();
    let preview = service.preview_delete("synthetic").unwrap();
    service.delete_list(&preview).unwrap();
    // Discovery lists a fake server that no longer has the list.
    let state = twydo_core::store::bind_vdir_state(&cfg.state_dir(), &cfg.vdir).unwrap();
    let found = discover(&cfg, &state).unwrap();
    assert!(found.adopted.is_empty());
    assert!(!cfg.vdir.join("synthetic").exists());
    assert!(!calls(d.path()).iter().any(|v| v == "MKCALENDAR"));
}

/// A delete whose DELETE reached the server and was confirmed, with retirement not begun: the
/// operation is unfinished and the next reconcile retires the list.
#[cfg(unix)]
fn confirmed_but_unretired() -> (
    tempfile::TempDir,
    twydo_testdav::FakeDav,
    Config,
    ListService,
    String,
    std::path::PathBuf,
) {
    let (d, server, mut cfg) = offline();
    cfg.sync.as_mut().unwrap().timeout_secs = 1;
    let mut service = ListService::open(&cfg, None).unwrap();
    let preview = service.preview_delete("synthetic").unwrap();
    set_flag(d.path(), "hang_after_delete_once");
    assert!(service.delete_list(&preview).is_err());
    let state = twydo_core::store::bind_vdir_state(&cfg.state_dir(), &cfg.vdir).unwrap();
    let id = fs::read_to_string(state.join("lists/active")).unwrap();
    let id = id.trim().to_string();
    // The engine confirmed the deletion (a crash before retirement began).
    let file = state.join("lists/operations").join(format!("{id}.json"));
    let mut record: serde_json::Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    record["phase"] = "remote-confirmed".into();
    record["receipt"] = serde_json::json!({"deleted": true, "collection": "synthetic"});
    fs::write(file, record.to_string()).unwrap();
    (d, server, cfg, service, id, state)
}

#[cfg(unix)]
#[test]
fn local_edit_after_confirmed_delete_is_preserved_and_retired() {
    let (d, _server, cfg, mut service, id, _state) = confirmed_but_unretired();
    fs::write(
        cfg.vdir.join("synthetic/local.ics"),
        b"edited after the delete",
    )
    .unwrap();
    let ListResult::Deleted { retired, .. } = service.reconcile(&id).unwrap() else {
        panic!("expected a deletion")
    };
    assert_eq!(deletes(d.path()), 1);
    assert!(!cfg.vdir.join("synthetic").exists());
    no_active(&cfg);
    let kept = twydo_core::retired::data_dir(&cfg, &retired).unwrap();
    assert_eq!(
        fs::read(kept.join("synthetic/local.ics")).unwrap(),
        b"edited after the delete"
    );
}

#[cfg(unix)]
#[test]
fn interrupted_retirement_with_partial_directory_resumes() {
    let (d, _server, cfg, mut service, id, state) = confirmed_but_unretired();
    // A crash inside resume_locked: the manifest is in place, removal got part way.
    let files = twydo_core::lists::operation::snapshot(&cfg.vdir.join("synthetic"))
        .unwrap()
        .unwrap();
    let retired_id = "20261112T000000Z-partial";
    let dir = state.join("retired").join(retired_id);
    for (name, bytes) in &files {
        let path = dir.join("data/synthetic").join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
    }
    let manifest = twydo_core::retired::Backup {
        format: 1,
        id: retired_id.into(),
        collection: "synthetic".into(),
        name: "Before".into(),
        created: chrono::Utc::now(),
        tasks: 1,
        pending: 0,
        files: files.keys().cloned().collect(),
        journal: vec![],
        conflicts: vec![],
        retired: false,
        recovery: None,
        destination: None,
        storage: twydo_core::config::StorageFormat::New,
    };
    fs::write(
        dir.join("backup.json"),
        serde_json::to_vec(&manifest).unwrap(),
    )
    .unwrap();
    fs::remove_file(cfg.vdir.join("synthetic/local.ics")).unwrap();
    let ListResult::Deleted { retired, .. } = service.reconcile(&id).unwrap() else {
        panic!("expected a deletion")
    };
    assert_eq!(retired, retired_id);
    assert_eq!(deletes(d.path()), 1);
    assert!(!cfg.vdir.join("synthetic").exists());
    no_active(&cfg);
}

#[cfg(unix)]
#[test]
fn retirement_interrupted_after_removing_the_directory_is_finished() {
    let (d, _server, cfg, mut service, id, state) = confirmed_but_unretired();
    // A crash inside resume_locked after remove_dir_all, before the copy is marked retired.
    let files = twydo_core::lists::operation::snapshot(&cfg.vdir.join("synthetic"))
        .unwrap()
        .unwrap();
    let retired_id = "20261112T000000Z-removed";
    let dir = state.join("retired").join(retired_id);
    for (name, bytes) in &files {
        let path = dir.join("data/synthetic").join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
    }
    let manifest = twydo_core::retired::Backup {
        format: 1,
        id: retired_id.into(),
        collection: "synthetic".into(),
        name: "Before".into(),
        created: chrono::Utc::now(),
        tasks: 1,
        pending: 0,
        files: files.keys().cloned().collect(),
        journal: vec![],
        conflicts: vec![],
        retired: false,
        recovery: None,
        destination: None,
        storage: twydo_core::config::StorageFormat::New,
    };
    fs::write(
        dir.join("backup.json"),
        serde_json::to_vec(&manifest).unwrap(),
    )
    .unwrap();
    fs::remove_dir_all(cfg.vdir.join("synthetic")).unwrap();
    let ListResult::Deleted { retired, .. } = service.reconcile(&id).unwrap() else {
        panic!("expected a deletion")
    };
    assert_eq!(retired, retired_id);
    assert!(twydo_core::retired::get(&cfg, retired_id).unwrap().retired);
    assert_eq!(deletes(d.path()), 1);
    no_active(&cfg);
}

#[cfg(unix)]
#[test]
fn refusal_before_delete_is_sent_releases_the_fence() {
    // Every GET answers with a new ETag, so the pre-DELETE inventory is refused.
    let (d, _server, cfg) = offline();
    let mut service = ListService::open(&cfg, None).unwrap();
    let preview = service.preview_delete("synthetic").unwrap();
    flag_value(d.path(), "inventory_fault", "get-stale");
    let message = service.delete_list(&preview).unwrap_err().to_string();
    assert!(!message.contains("needs reconciliation"), "{message}");
    assert_eq!(deletes(d.path()), 0);
    no_active(&cfg);
    assert!(cfg.vdir.join("synthetic").exists());
}

#[test]
fn refused_delete_preserves_the_list_and_allows_sync() {
    use crate::common::store::Store;
    use twydo_core::lists::operation::{self, Phase};
    use twydo_core::store::{Fence, bind_vdir_state};
    use twydo_core::sync::run::{RunOptions, run_with};

    for (status, explanation) in [
        (
            "405",
            "this server does not support deleting lists over CalDAV",
        ),
        (
            "501",
            "this server does not support deleting lists over CalDAV",
        ),
        ("403", "the server refused to delete the list"),
    ] {
        let (d, _server, cfg) = offline_new();
        let local = cfg.vdir.join("synthetic");
        let before = operation::snapshot(&local).unwrap();
        let remote_before = fs::read(d.path().join("server.json")).unwrap();
        let mut service = ListService::open(&cfg, None).unwrap();
        let preview = service.preview_delete("synthetic").unwrap();
        flag_value(d.path(), "delete_status_once", status);

        let message = service.delete_list(&preview).unwrap_err().to_string();
        assert!(message.contains(explanation), "{status}: {message}");
        assert!(message.contains("server's own tools"), "{message}");
        assert!(
            message.contains(":forget-list when sync reports Not Found"),
            "{message}"
        );
        assert!(!message.contains("needs reconciliation"), "{message}");
        assert_eq!(deletes(d.path()), 1);
        assert_eq!(operation::snapshot(&local).unwrap(), before);
        assert_eq!(
            fs::read(d.path().join("server.json")).unwrap(),
            remote_before
        );
        no_active(&cfg);

        let state = bind_vdir_state(&cfg.state_dir(), &cfg.vdir).unwrap();
        let mut deleted = 0;
        for entry in fs::read_dir(state.join("lists/operations")).unwrap() {
            let path = entry.unwrap().path();
            let id = path.file_stem().unwrap().to_str().unwrap();
            let record = operation::read(&state, id).unwrap();
            assert_eq!(record.phase, Phase::Complete);
            if record.request.action == "delete" {
                deleted += 1;
                assert_eq!(service.reconcile(id).unwrap_err().to_string(), message);
            }
        }
        assert_eq!(deleted, 1);

        let (store, _) = Store::open(&cfg).unwrap();
        store.writer.check_fence(Fence::Now).unwrap();
        let report = run_with(
            &cfg,
            &store.writer,
            &RunOptions::default(),
            chrono::Utc::now(),
        )
        .unwrap();
        assert!(
            report.skipped.is_none() && report.transient.is_none(),
            "{report:?}"
        );
        assert!(calls(d.path()).iter().any(|call| call == "SYNC"));
    }
}

#[test]
fn a_refusal_with_a_partly_removed_list_still_needs_reconciliation() {
    let (d, _server, cfg) = offline_new();
    let mut service = ListService::open(&cfg, None).unwrap();
    let preview = service.preview_delete("synthetic").unwrap();
    flag_value(d.path(), "delete_status_once", "405");
    set_flag(d.path(), "partial_delete_once");

    let message = service.delete_list(&preview).unwrap_err().to_string();
    assert!(message.contains("needs reconciliation"), "{message}");
    let record = twydo_core::lists::operation::active(&cfg).unwrap().unwrap();
    assert_eq!(record.phase, twydo_core::lists::operation::Phase::Uncertain);
    assert!(cfg.vdir.join("synthetic/local.ics").exists());
    assert_eq!(twydo_testdav::resources(d.path(), "synthetic").len(), 1);
}

#[test]
fn a_previous_unverified_refusal_reconciles_to_list_still_present() {
    use twydo_core::lists::operation::{self, Phase};

    let (d, _server, cfg) = offline_new();
    let local = cfg.vdir.join("synthetic");
    let before = operation::snapshot(&local).unwrap();
    let remote_before = fs::read(d.path().join("server.json")).unwrap();
    let mut service = ListService::open(&cfg, None).unwrap();
    let preview = service.preview_delete("synthetic").unwrap();
    // An unrecognized status leaves the same record as a 405 did before this fix.
    flag_value(d.path(), "delete_status_once", "500");
    let message = service.delete_list(&preview).unwrap_err().to_string();
    assert!(message.contains("needs reconciliation"), "{message}");
    assert!(
        message.contains("could not verify the CalDAV response"),
        "{message}"
    );
    let record = operation::active(&cfg).unwrap().unwrap();
    assert_eq!(record.phase, Phase::Uncertain);
    assert!(record.receipt.is_none());

    let message = service.reconcile(&record.id).unwrap_err().to_string();
    assert!(message.contains("still exists"), "{message}");
    no_active(&cfg);
    assert_eq!(deletes(d.path()), 1);
    assert_eq!(operation::snapshot(&local).unwrap(), before);
    assert_eq!(
        fs::read(d.path().join("server.json")).unwrap(),
        remote_before
    );
    let state = twydo_core::store::bind_vdir_state(&cfg.state_dir(), &cfg.vdir).unwrap();
    let resolved = operation::read(&state, &record.id).unwrap();
    assert_eq!(resolved.phase, Phase::Complete);
    assert_eq!(resolved.receipt.unwrap()["reason"], "present");
}

#[cfg(unix)]
#[test]
fn partially_applied_delete_retires_the_local_copy_and_releases_the_fence() {
    // The DELETE removes one resource on the server, then the transport fails.
    let (d, _server, cfg) = offline();
    let mut service = ListService::open(&cfg, None).unwrap();
    let preview = service.preview_delete("synthetic").unwrap();
    set_flag(d.path(), "partial_delete_once");
    let message = service.delete_list(&preview).unwrap_err().to_string();
    assert!(message.contains("needs reconciliation"), "{message}");
    let state = twydo_core::store::bind_vdir_state(&cfg.state_dir(), &cfg.vdir).unwrap();
    let id = fs::read_to_string(state.join("lists/active")).unwrap();
    // Edited after the preview: only the retired copy can hold this.
    fs::write(
        cfg.vdir.join("synthetic/local.ics"),
        b"edited while uncertain",
    )
    .unwrap();
    let message = service.reconcile(id.trim()).unwrap_err().to_string();
    assert!(message.contains("partly"), "{message}");
    assert!(message.contains(&preview.backup), "{message}");
    assert_eq!(deletes(d.path()), 1);
    no_active(&cfg);
    // The local copy is retired, so the next sync rediscovers what is left on the server.
    assert!(!cfg.vdir.join("synthetic").exists());
    assert!(state.join("sync/rediscover").exists());
    let kept = twydo_core::retired::list(&cfg)
        .unwrap()
        .into_iter()
        .find(|b| b.collection == "synthetic" && b.retired)
        .expect("a retired copy");
    let data = twydo_core::retired::data_dir(&cfg, &kept.id).unwrap();
    assert_eq!(
        fs::read(data.join("synthetic/local.ics")).unwrap(),
        b"edited while uncertain"
    );
    assert!(backup::get(&cfg, &preview.backup).is_ok());
}

#[cfg(unix)]
#[test]
fn uncertain_delete_with_local_edit_reconciles_and_preserves_edit() {
    // The server applied the DELETE; the operation timed out and the list was edited afterwards.
    let (d, _server, mut cfg) = offline();
    cfg.sync.as_mut().unwrap().timeout_secs = 1;
    let mut service = ListService::open(&cfg, None).unwrap();
    let preview = service.preview_delete("synthetic").unwrap();
    set_flag(d.path(), "hang_after_delete_once");
    assert!(service.delete_list(&preview).is_err());
    let state = twydo_core::store::bind_vdir_state(&cfg.state_dir(), &cfg.vdir).unwrap();
    let id = fs::read_to_string(state.join("lists/active")).unwrap();
    fs::write(
        cfg.vdir.join("synthetic/local.ics"),
        b"edited while uncertain",
    )
    .unwrap();
    let ListResult::Deleted { retired, .. } = service.reconcile(id.trim()).unwrap() else {
        panic!("expected a deletion")
    };
    assert_eq!(deletes(d.path()), 1);
    assert!(!cfg.vdir.join("synthetic").exists());
    no_active(&cfg);
    let kept = twydo_core::retired::data_dir(&cfg, &retired).unwrap();
    assert_eq!(
        fs::read(kept.join("synthetic/local.ics")).unwrap(),
        b"edited while uncertain"
    );
}

#[cfg(unix)]
#[test]
fn uncertain_delete_with_local_edit_and_list_still_present_releases_the_fence() {
    let (d, _server, cfg) = offline();
    let mut service = ListService::open(&cfg, None).unwrap();
    let preview = service.preview_delete("synthetic").unwrap();
    set_flag(d.path(), "fail_delete_once");
    assert!(service.delete_list(&preview).is_err());
    let state = twydo_core::store::bind_vdir_state(&cfg.state_dir(), &cfg.vdir).unwrap();
    let id = fs::read_to_string(state.join("lists/active")).unwrap();
    fs::write(
        cfg.vdir.join("synthetic/local.ics"),
        b"edited while uncertain",
    )
    .unwrap();
    let message = service.reconcile(id.trim()).unwrap_err().to_string();
    assert!(message.contains("still exists"), "{message}");
    no_active(&cfg);
    assert_eq!(
        fs::read(cfg.vdir.join("synthetic/local.ics")).unwrap(),
        b"edited while uncertain"
    );
}

/// A timed-out delete leaves an unresolved operation; returns its state dir and id.
#[cfg(unix)]
fn unresolved_delete(
    d: &tempfile::TempDir,
    cfg: &Config,
    service: &mut ListService,
) -> (std::path::PathBuf, String) {
    let preview = service.preview_delete("synthetic").unwrap();
    set_flag(d.path(), "hang_after_delete_once");
    service.delete_list(&preview).unwrap_err();
    let state = twydo_core::store::bind_vdir_state(&cfg.state_dir(), &cfg.vdir).unwrap();
    let id = fs::read_to_string(state.join("lists/active")).unwrap();
    (state, id.trim().to_string())
}

#[cfg(unix)]
#[test]
fn recovery_regenerates_the_config_before_reconciling() {
    let (d, _server, mut cfg) = offline();
    cfg.sync.as_mut().unwrap().timeout_secs = 1;
    let mut service = ListService::open(&cfg, None).unwrap();
    let (state, id) = unresolved_delete(&d, &cfg, &mut service);
    let generated = twydo_core::sync::vdirsyncer::config_path(&state);
    fs::remove_file(&generated).unwrap();
    service.reconcile(&id).unwrap();
    assert!(
        generated.exists(),
        "recovery must ensure the generated config"
    );
}

#[cfg(unix)]
#[test]
fn an_unresolved_delete_from_before_the_upgrade_is_refused_and_stays_fenced() {
    let (d, _server, mut cfg) = offline();
    cfg.sync.as_mut().unwrap().timeout_secs = 1;
    let mut service = ListService::open(&cfg, None).unwrap();
    let (state, id) = unresolved_delete(&d, &cfg, &mut service);
    // Rewrite the record as the version before the Rust list client left it.
    let path = state.join("lists/operations").join(format!("{id}.json"));
    let mut record: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    record.as_object_mut().unwrap().remove("connection");
    fs::write(&path, serde_json::to_vec(&record).unwrap()).unwrap();
    let before = calls(d.path()).len();
    let message = service.reconcile(&id).unwrap_err().to_string();
    assert_eq!(message, twydo_core::lists::call::wording("upgrade"));
    assert_eq!(calls(d.path()).len(), before, "no request is made");
    assert_eq!(deletes(d.path()), 1);
    assert_eq!(
        fs::read_to_string(state.join("lists/active"))
            .unwrap()
            .trim(),
        id
    );
}

/// A task the new format cannot write, in the list under deletion.
fn add_read_only_task(cfg: &Config) {
    let _ = fs::remove_file(cfg.vdir.join("synthetic/local.ics"));
    fs::write(
        cfg.vdir.join("synthetic/p.ics"),
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Synthetic//EN\r\nBEGIN:VTODO\r\nUID:p\r\n\
         SUMMARY:p\r\nSTATUS:IN-PROCESS\r\nEND:VTODO\r\nEND:VCALENDAR\r\n",
    )
    .unwrap();
}

fn assert_read_only_refusal(error: twydo_core::lists::ListError) {
    let twydo_core::lists::ListError::Refused(why) = error else {
        panic!("expected a refusal, got {error:?}")
    };
    assert!(why.starts_with("\"p\" is read-only: "), "{why}");
    assert!(why.ends_with("; fix or delete it first"), "{why}");
}

#[test]
fn preview_delete_refuses_a_read_only_task_on_the_new_format() {
    let (d, _server, mut cfg) = offline();
    cfg.storage.format = twydo_core::config::StorageFormat::New;
    add_read_only_task(&cfg);
    let sent = calls(d.path()).len();
    let mut service = ListService::open(&cfg, None).unwrap();
    assert_read_only_refusal(service.preview_delete("synthetic").unwrap_err());
    no_active(&cfg);
    assert_eq!(calls(d.path()).len(), sent, "no remote request");
    assert!(cfg.vdir.join("synthetic/p.ics").exists());
}

#[test]
fn delete_list_refuses_a_read_only_task_on_the_new_format() {
    let (d, _server, mut cfg) = offline();
    let preview = ListService::open(&cfg, None)
        .unwrap()
        .preview_delete("synthetic")
        .unwrap();
    cfg.storage.format = twydo_core::config::StorageFormat::New;
    add_read_only_task(&cfg);
    let sent = calls(d.path()).len();
    let mut service = ListService::open(&cfg, None).unwrap();
    assert_read_only_refusal(service.delete_list(&preview).unwrap_err());
    no_active(&cfg);
    assert_eq!(calls(d.path()).len(), sent, "no remote request");
    assert_eq!(deletes(d.path()), 0);
    assert!(cfg.vdir.join("synthetic/p.ics").exists());
}

#[test]
fn delete_list_refuses_an_unreadable_resource_on_the_new_format() {
    let (d, _server, mut cfg) = offline();
    let preview = ListService::open(&cfg, None)
        .unwrap()
        .preview_delete("synthetic")
        .unwrap();
    cfg.storage.format = twydo_core::config::StorageFormat::New;
    fs::write(
        cfg.vdir.join("synthetic/bad.ics"),
        "BEGIN:VCALENDAR\r\nBEGIN:VTODO\r\n",
    )
    .unwrap();
    let sent = calls(d.path()).len();
    let mut service = ListService::open(&cfg, None).unwrap();
    let twydo_core::lists::ListError::Refused(why) = service.delete_list(&preview).unwrap_err()
    else {
        panic!("expected a refusal")
    };
    assert!(why.contains("bad.ics"), "{why}");
    no_active(&cfg);
    assert_eq!(calls(d.path()).len(), sent, "no remote request");
    assert_eq!(deletes(d.path()), 0);
    assert!(cfg.vdir.join("synthetic/bad.ics").exists());
}

#[test]
fn delete_preview_refuses_remote_only_read_only_resources() {
    for (file, body, reason) in [
        (
            "unsafe.ics",
            REMOTE_TASK.replace("END:VTODO", "RDATE;VALUE=DATE:20270101\r\nEND:VTODO"),
            "extra dates",
        ),
        (
            "unsafe.ics",
            REMOTE_TASK.replace("END:VTODO", "X-2DOAPP-METADATA:synthetic\r\nEND:VTODO"),
            "2Do format",
        ),
        (
            "unsafe.ics",
            "malformed synthetic VTODO".into(),
            "unreadable",
        ),
        (
            "event.ics",
            REMOTE_TASK.replace("VTODO", "VEVENT"),
            "holds no task",
        ),
        (
            "unknown.bin",
            "opaque synthetic resource".into(),
            "unreadable",
        ),
    ] {
        let (d, _server, cfg) = offline();
        add_resource(
            d.path(),
            "synthetic",
            file,
            "\"unsafe\"",
            &body.replace("UID:local", "UID:unsafe"),
        );
        let before = twydo_testdav::resources(d.path(), "synthetic");
        let mut service = ListService::open(&cfg, None).unwrap();
        let error = service.preview_delete("synthetic").unwrap_err().to_string();
        assert!(error.contains(file) && error.contains(reason), "{error}");
        assert_eq!(deletes(d.path()), 0);
        assert!(cfg.vdir.join("synthetic/local.ics").is_file());
        assert_eq!(twydo_testdav::resources(d.path(), "synthetic"), before);
        no_active(&cfg);
    }
}

#[test]
fn check_deletable_refuses_a_vdir_root_load_error() {
    let (d, _server, cfg) = offline();
    let mut service = ListService::open(&cfg, None).unwrap();
    fs::remove_dir_all(&cfg.vdir).unwrap();
    assert_eq!(
        twydo_core::retired::check_deletable(&cfg, "synthetic")
            .unwrap_err()
            .kind(),
        std::io::ErrorKind::NotFound,
    );
    let sent = calls(d.path());
    let root_error = twydo_core::vdir::load(&cfg.vdir).unwrap_err();
    let error = service.preview_delete("synthetic").unwrap_err().to_string();
    assert!(error.contains(&root_error.to_string()), "{error}");
    assert_eq!(calls(d.path()), sent);
}

mod order_records {
    use chrono::Utc;
    use serde_json::{Value, json};
    use std::fs;
    use twydo_core::config::{Config, SyncConfig};
    use twydo_core::lists::{
        ListResult, ListService,
        call::RemoteRequest,
        operation::{self, ListOperation, Phase},
    };

    fn setup() -> (tempfile::TempDir, Config, RemoteRequest) {
        let root = tempfile::tempdir().unwrap();
        let mut cfg = Config::with_vdir(root.path().join("vdir"));
        cfg.state_dir = Some(root.path().join("state"));
        cfg.sync = Some(SyncConfig::default());
        fs::create_dir_all(cfg.vdir.join("synthetic")).unwrap();
        fs::write(cfg.vdir.join("synthetic/displayname"), "Synthetic").unwrap();
        fs::write(cfg.vdir.join("synthetic/order"), "0512").unwrap();
        let mut request = RemoteRequest::new(&cfg, "edit").unwrap();
        request.collection = Some("synthetic".into());
        request.name = Some("After".into());
        (root, cfg, request)
    }

    /// A record as a version without list order wrote it: no `order` in the request, none in
    /// the receipt.
    fn old_record(cfg: &Config, request: RemoteRequest, phase: Phase) -> ListOperation {
        let mut record = operation::prepare(cfg, request, Utc::now()).unwrap();
        operation::set_phase(cfg, &mut record, Phase::RemoteStarted).unwrap();
        record.receipt = Some(json!({"name":"After", "color":null}));
        operation::set_phase(cfg, &mut record, Phase::RemoteConfirmed).unwrap();
        let state = twydo_core::store::bind_vdir_state(&cfg.state_dir(), &cfg.vdir).unwrap();
        let path = state
            .join("lists/operations")
            .join(format!("{}.json", record.id));
        let mut raw: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        raw["request"].as_object_mut().unwrap().remove("order");
        raw["phase"] = serde_json::to_value(phase).unwrap();
        fs::write(&path, serde_json::to_vec(&raw).unwrap()).unwrap();
        operation::read(&state, &record.id).unwrap()
    }

    #[test]
    fn old_remote_confirmed_record_keeps_the_order_file() {
        let (_root, cfg, request) = setup();
        let mut record = old_record(&cfg, request, Phase::RemoteConfirmed);
        assert_eq!(record.request.order, None);
        operation::finalize_metadata(&cfg, &mut record).unwrap();
        let dir = cfg.vdir.join("synthetic");
        assert_eq!(fs::read(dir.join("order")).unwrap(), b"0512".to_vec());
        assert_eq!(
            fs::read_to_string(dir.join("displayname")).unwrap(),
            "After"
        );
    }

    #[test]
    fn old_complete_record_reconciles() {
        let (_root, cfg, request) = setup();
        let record = old_record(&cfg, request, Phase::Complete);
        let mut service = ListService::open(&cfg, None).unwrap();
        let result = service.reconcile(&record.id).unwrap();
        assert!(matches!(result, ListResult::Saved { .. }));
        assert_eq!(
            fs::read(cfg.vdir.join("synthetic/order")).unwrap(),
            b"0512".to_vec()
        );
    }

    fn order_request(mut request: RemoteRequest) -> RemoteRequest {
        request.name = None;
        request.order = Some(2048);
        request
    }

    fn confirmed_order(cfg: &Config, request: RemoteRequest) -> ListOperation {
        let mut record = operation::prepare(cfg, order_request(request), Utc::now()).unwrap();
        operation::set_phase(cfg, &mut record, Phase::RemoteStarted).unwrap();
        record.receipt = Some(json!({"name":"Synthetic", "color":null, "order":"2048"}));
        operation::set_phase(cfg, &mut record, Phase::RemoteConfirmed).unwrap();
        record
    }

    #[test]
    fn owned_order_temp_is_recognised() {
        let (_root, cfg, request) = setup();
        let mut record = confirmed_order(&cfg, request);
        operation::finalize_metadata(&cfg, &mut record).unwrap();
        let dir = cfg.vdir.join("synthetic");
        // An interruption left the old file and a prefix of the new bytes.
        fs::write(dir.join("order"), "0512").unwrap();
        fs::write(dir.join(".order.tdo-tmp"), "20").unwrap();
        operation::finalize_metadata(&cfg, &mut record).unwrap();
        assert!(!dir.join(".order.tdo-tmp").exists());
        assert_eq!(fs::read_to_string(dir.join("order")).unwrap(), "2048");
    }

    #[test]
    fn unowned_order_temp_is_refused() {
        let (_root, cfg, request) = setup();
        let temp = cfg.vdir.join("synthetic/.order.tdo-tmp");
        fs::write(&temp, "stray").unwrap();
        let mut record = confirmed_order(&cfg, request);
        assert!(operation::finalize_metadata(&cfg, &mut record).is_err());
        assert_eq!(fs::read_to_string(&temp).unwrap(), "stray");
        assert_eq!(
            fs::read_to_string(cfg.vdir.join("synthetic/order")).unwrap(),
            "0512"
        );
    }

    /// A legacy record at RemoteConfirmed on a server holding `server_name` and no order, with
    /// a local order file "0512".
    fn legacy_fixture(
        server_name: &str,
    ) -> (
        tempfile::TempDir,
        twydo_testdav::FakeDav,
        Config,
        ListOperation,
    ) {
        let (d, server, cfg) = super::common::lists::offline();
        let dir = cfg.vdir.join("synthetic");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("displayname"), "Synthetic").unwrap();
        fs::write(dir.join("order"), "0512").unwrap();
        twydo_testdav::add_collection(d.path(), "synthetic", server_name, "#3289D2");
        let mut request = RemoteRequest::new(&cfg, "edit").unwrap();
        request.collection = Some("synthetic".into());
        request.name = Some("After".into());
        request.expected = Some(json!({"name": "Synthetic", "color": null}));
        let record = old_record(&cfg, request, Phase::RemoteConfirmed);
        // The record was written on this connection, to this collection.
        let state = twydo_core::store::bind_vdir_state(&cfg.state_dir(), &cfg.vdir).unwrap();
        let path = state
            .join("lists/operations")
            .join(format!("{}.json", record.id));
        let mut raw: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        raw["connection"] = json!(
            twydo_core::lists::engine::connection_digest(cfg.sync.as_ref().unwrap(), &cfg.vdir)
                .unwrap()
        );
        raw["remote_target"] = json!(format!("{}synthetic/", server.url()));
        fs::write(&path, serde_json::to_vec(&raw).unwrap()).unwrap();
        (d, server, cfg, record)
    }

    fn proppatches(root: &std::path::Path) -> usize {
        twydo_testdav::calls(root)
            .iter()
            .filter(|c| *c == "PROPPATCH")
            .count()
    }

    /// Reconciling a record a version without list order left at RemoteConfirmed: the server
    /// is read again, no write is sent, the local order file is not touched and the fence
    /// is cleared.
    #[test]
    fn old_remote_confirmed_record_reconciles_against_the_server() {
        let (d, _server, cfg, record) = legacy_fixture("After");
        let dir = cfg.vdir.join("synthetic");
        let before = proppatches(d.path());
        let mut service = ListService::open(&cfg, None).unwrap();
        let result = service.reconcile(&record.id).unwrap();
        assert!(matches!(result, ListResult::Saved { .. }));
        assert_eq!(fs::read(dir.join("order")).unwrap(), b"0512".to_vec());
        assert_eq!(
            fs::read_to_string(dir.join("displayname")).unwrap(),
            "After"
        );
        assert_eq!(proppatches(d.path()), before);
        assert!(operation::active(&cfg).unwrap().is_none());
    }

    #[test]
    fn a_transient_failure_then_a_retry_keeps_the_order_file() {
        let (d, _server, cfg, record) = legacy_fixture("After");
        let dir = cfg.vdir.join("synthetic");
        let mut service = ListService::open(&cfg, None).unwrap();
        twydo_testdav::flag_value(d.path(), "inventory_fault", "properties");
        assert!(service.reconcile(&record.id).is_err());
        assert_eq!(
            operation::active(&cfg)
                .unwrap()
                .expect("still pending")
                .phase,
            Phase::Uncertain
        );
        fs::remove_file(d.path().join("flags/inventory_fault")).unwrap();
        service.reconcile(&record.id).unwrap();
        assert_eq!(fs::read(dir.join("order")).unwrap(), b"0512".to_vec());
        assert!(operation::active(&cfg).unwrap().is_none());
    }

    #[test]
    fn a_choice_then_keep_server_keeps_the_order_file() {
        let (d, _server, cfg, record) = legacy_fixture("Changed elsewhere");
        let dir = cfg.vdir.join("synthetic");
        let mut service = ListService::open(&cfg, None).unwrap();
        let error = service.reconcile(&record.id).unwrap_err().to_string();
        assert!(error.contains("unresolved"), "{error}");
        service.keep_server(&record.id).unwrap();
        assert_eq!(fs::read(dir.join("order")).unwrap(), b"0512".to_vec());
        assert_eq!(
            fs::read_to_string(dir.join("displayname")).unwrap(),
            "Changed elsewhere"
        );
        assert_eq!(proppatches(d.path()), 0);
        assert!(operation::active(&cfg).unwrap().is_none());
    }

    fn baseline(cfg: &Config) -> std::path::PathBuf {
        twydo_core::store::bind_vdir_state(&cfg.state_dir(), &cfg.vdir)
            .unwrap()
            .join("vdirsyncer/status/twydo/synthetic.metadata")
    }

    #[test]
    fn finalizing_sets_the_metadata_baseline_and_keeps_other_keys() {
        use std::os::unix::fs::PermissionsExt;
        let (_root, cfg, request) = setup();
        let path = baseline(&cfg);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, r##"{"order":"1","color":"#000000","extra":"kept"}"##).unwrap();
        let mut record = confirmed_order(&cfg, request);
        operation::finalize_metadata(&cfg, &mut record).unwrap();
        let status: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        // The receipt names a name, a null colour and an order: each is now the baseline.
        assert_eq!(
            status,
            json!({"displayname":"Synthetic", "order":"2048", "extra":"kept"})
        );
        // vdirsyncer refuses a status file that is not private to its owner.
        let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        // Finalizing again changes nothing.
        operation::finalize_metadata(&cfg, &mut record).unwrap();
        let again: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(again, status);
    }

    #[test]
    fn the_baseline_is_created_when_none_exists() {
        let (_root, cfg, request) = setup();
        assert!(!baseline(&cfg).exists());
        let mut record = confirmed_order(&cfg, request);
        operation::finalize_metadata(&cfg, &mut record).unwrap();
        let status: Value = serde_json::from_slice(&fs::read(baseline(&cfg)).unwrap()).unwrap();
        assert_eq!(status["order"], "2048");
    }

    #[test]
    fn an_old_receipt_leaves_the_order_baseline_alone() {
        let (_root, cfg, request) = setup();
        let path = baseline(&cfg);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, r#"{"order":"0512"}"#).unwrap();
        let mut record = old_record(&cfg, request, Phase::RemoteConfirmed);
        operation::finalize_metadata(&cfg, &mut record).unwrap();
        let status: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(status["order"], "0512");
        assert_eq!(status["displayname"], "After");
    }

    #[test]
    fn an_unowned_scratch_file_beside_the_status_is_left_intact() {
        let (_root, cfg, request) = setup();
        let path = baseline(&cfg);
        let dir = path.parent().unwrap();
        fs::create_dir_all(dir).unwrap();
        let victim = _root.path().join("victim");
        fs::write(&victim, "precious").unwrap();
        let link = dir.join(".synthetic.metadata.tdo-tmp");
        std::os::unix::fs::symlink(&victim, &link).unwrap();
        let plain = dir.join(".synthetic.metadata.unowned.tdo-tmp");
        fs::write(&plain, "stray").unwrap();
        let mut record = confirmed_order(&cfg, request);
        operation::finalize_metadata(&cfg, &mut record).unwrap();
        assert_eq!(fs::read_to_string(&victim).unwrap(), "precious");
        assert!(fs::symlink_metadata(&link).unwrap().is_symlink());
        assert_eq!(fs::read_to_string(&plain).unwrap(), "stray");
        let status: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(status["order"], "2048");
    }

    #[test]
    fn a_linked_status_path_is_refused() {
        let (root, cfg, request) = setup();
        let path = baseline(&cfg);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let target = root.path().join("elsewhere");
        fs::write(&target, "{}").unwrap();
        std::os::unix::fs::symlink(&target, &path).unwrap();
        let mut record = confirmed_order(&cfg, request);
        assert!(operation::finalize_metadata(&cfg, &mut record).is_err());
        assert_eq!(fs::read_to_string(&target).unwrap(), "{}");
    }

    #[test]
    fn an_unreadable_status_is_an_error_and_the_save_stays_recoverable() {
        use std::os::unix::fs::PermissionsExt;
        let (_root, cfg, request) = setup();
        let path = baseline(&cfg);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, r#"{"extra":"kept"}"#).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o000)).unwrap();
        let mut record = confirmed_order(&cfg, request);
        let failed = operation::finalize_metadata(&cfg, &mut record);
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        assert!(failed.is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), r#"{"extra":"kept"}"#);
        // Finalizing again, with the file readable, completes and keeps the other key.
        operation::finalize_metadata(&cfg, &mut record).unwrap();
        let status: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(status["extra"], "kept");
        assert_eq!(status["order"], "2048");
    }

    #[test]
    fn a_status_that_is_not_json_starts_empty() {
        let (_root, cfg, request) = setup();
        let path = baseline(&cfg);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, "not json").unwrap();
        let mut record = confirmed_order(&cfg, request);
        operation::finalize_metadata(&cfg, &mut record).unwrap();
        let status: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(status["order"], "2048");
    }

    #[test]
    fn the_status_directories_are_private() {
        use std::os::unix::fs::PermissionsExt;
        let (_root, cfg, request) = setup();
        let mut record = confirmed_order(&cfg, request);
        operation::finalize_metadata(&cfg, &mut record).unwrap();
        let mut dir = baseline(&cfg);
        dir.pop();
        let mode = fs::metadata(&dir).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o700);
    }
}
