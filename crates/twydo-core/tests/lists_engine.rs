//! The in-process list engine against the fake server. Names and addresses are synthetic.

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use tempfile::TempDir;
use twydo_core::config::{Config, SyncConfig};
use twydo_core::lists::backup::Remote;
use twydo_core::lists::call::RemoteRequest;
use twydo_core::lists::engine::run;
use twydo_core::lists::operation::{self, ListOperation, Phase, snapshot};
use twydo_core::lists::order;
use twydo_core::store::bind_vdir_state;
use twydo_testdav::{
    FakeDav, add_collection, add_resource, calls, collections, fake_vdirsyncer, flag, flag_value,
};

const ID: &str = "op-1";

struct Env {
    server_root: TempDir,
    server: FakeDav,
    _work: TempDir,
    cfg: Config,
    state: PathBuf,
    vdir: PathBuf,
}

fn env_with(password_command: &[&str]) -> Env {
    let server_root = tempfile::tempdir().unwrap();
    let server = FakeDav::start(server_root.path());
    let work = tempfile::tempdir().unwrap();
    let vdir = fs::canonicalize(work.path()).unwrap().join("vdir");
    fs::create_dir_all(&vdir).unwrap();
    let mut cfg = Config::with_vdir(vdir.clone());
    cfg.state_dir = Some(work.path().join("state"));
    cfg.sync = Some(SyncConfig {
        url: server.url(),
        username: "alice".into(),
        password_command: password_command.iter().map(|s| s.to_string()).collect(),
        command: fake_vdirsyncer(server_root.path())
            .to_string_lossy()
            .into_owned(),
        timeout_secs: 30,
        ..SyncConfig::default()
    });
    let state = bind_vdir_state(&cfg.state_dir(), &cfg.vdir).unwrap();
    Env {
        server_root,
        server,
        _work: work,
        cfg,
        state,
        vdir,
    }
}

fn env() -> Env {
    env_with(&["printf", "secret"])
}

fn root(e: &Env) -> &Path {
    e.server_root.path()
}

fn count(e: &Env, method: &str) -> usize {
    calls(root(e)).iter().filter(|c| *c == method).count()
}

/// A local list folder holding a name and a colour.
fn local_list(e: &Env, id: &str, name: &str, color: &str) {
    let dir = e.vdir.join(id);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("displayname"), name).unwrap();
    fs::write(dir.join("color"), color).unwrap();
}

fn request(e: &Env, action: &str, collection: &str) -> RemoteRequest {
    let mut request = RemoteRequest::new(&e.cfg, action).unwrap();
    request.collection = Some(collection.into());
    request.operation = Some(e.state.join("lists/operations").join(format!("{ID}.json")));
    request.state = Some(e.state.clone());
    request.vdir = e.vdir.clone();
    match action {
        "create" => {
            request.name = Some("Fresh".into());
            request.color = Some("#aabbcc".into());
        }
        "edit" => {
            request.name = Some("Renamed".into());
            request.expected = Some(json!({"name": "Work", "color": "#112233"}));
        }
        "delete" => request.backup = Some(ID.into()),
        _ => {}
    }
    request
}

/// Writes the record and the files `operation::prepare` leaves, in the shape the current
/// version writes them (a helper-shaped request with the fields the engine ignores).
fn prepare(e: &Env, request: &RemoteRequest, phase: &str, extra: Value) {
    fs::create_dir_all(e.state.join("lists/operations")).unwrap();
    fs::create_dir_all(e.state.join("sync")).unwrap();
    let mut stored = serde_json::to_value(request).unwrap();
    stored["version"] = json!(1);
    stored["pair"] = json!("twydo");
    stored["local_storage"] = json!("twydo_local");
    stored["config"] = json!(e.state.join("vdirsyncer/config"));
    let holds = snapshot(&e.vdir.join(request.collection.as_deref().unwrap())).unwrap();
    let mut record = json!({
        "format": 1,
        "id": ID,
        "created": "2026-11-15T00:00:00Z",
        "vdir": e.vdir,
        "phase": phase,
        "request": stored,
        "holds": holds,
        "connection": twydo_core::lists::engine::connection_digest(
            e.cfg.sync.as_ref().unwrap(),
            &e.vdir,
        )
        .unwrap(),
    });
    for (key, value) in extra.as_object().unwrap() {
        record[key] = value.clone();
    }
    fs::write(
        e.state.join("lists/operations").join(format!("{ID}.json")),
        serde_json::to_vec_pretty(&record).unwrap(),
    )
    .unwrap();
    fs::write(e.state.join("lists/active"), ID).unwrap();
}

fn record(e: &Env) -> ListOperation {
    operation::read(&e.state, ID).unwrap()
}

#[test]
fn create_walks_prepared_to_remote_confirmed() {
    let e = env();
    let request = request(&e, "create", "fresh");
    prepare(&e, &request, "prepared", json!({}));
    let result = run(&e.cfg, &request).unwrap();
    assert_eq!(result["collection"], "fresh");
    assert_eq!(result["remote_collection"], "fresh");
    assert_eq!(result["name"], "Fresh");
    assert_eq!(result["color"], "#aabbcc");
    let saved = record(&e);
    assert_eq!(saved.phase, Phase::RemoteConfirmed);
    assert_eq!(saved.receipt.as_ref(), Some(&result));
    assert!(saved.remote_target.as_deref().unwrap().ends_with("/fresh/"));
    assert_eq!(saved.connection.as_deref().map(str::len), Some(64));
    assert_eq!(count(&e, "MKCALENDAR"), 1);
    assert_eq!(collections(root(&e))["fresh"].0.as_deref(), Some("Fresh"));
}

#[test]
fn refresh_confirms_locally_after_discover() {
    let e = env();
    add_collection(root(&e), "work", "Work", "#112233");
    local_list(&e, "work", "Renamed", "#112233");
    let after = snapshot(&e.vdir.join("work")).unwrap();
    let mut request = request(&e, "edit", "work");
    request.mode = "refresh".into();
    prepare(
        &e,
        &request,
        "remote-confirmed",
        json!({"local_after": after, "local_base": after}),
    );
    let result = run(&e.cfg, &request).unwrap();
    assert_eq!(result, json!({"refreshed": true}));
    assert_eq!(record(&e).phase, Phase::LocalConfirmed);
    assert_eq!(count(&e, "DISCOVER"), 1);
}

/// A refresh of a confirmed edit, with the fake vdirsyncer's behaviour set by `setup`.
fn refresh_with(setup: impl FnOnce(&mut Env)) -> twydo_core::lists::call::Refused {
    let mut e = env();
    setup(&mut e);
    add_collection(root(&e), "work", "Work", "#112233");
    local_list(&e, "work", "Renamed", "#112233");
    let after = snapshot(&e.vdir.join("work")).unwrap();
    let mut request = request(&e, "edit", "work");
    request.mode = "refresh".into();
    prepare(
        &e,
        &request,
        "remote-confirmed",
        json!({"local_after": after, "local_base": after}),
    );
    run(&e.cfg, &request).unwrap_err()
}

#[test]
fn a_refresh_that_cannot_start_vdirsyncer_says_so() {
    let refused = refresh_with(|e| {
        e.cfg.sync.as_mut().unwrap().command = "/nonexistent/synthetic-vdirsyncer".into();
    });
    assert_eq!(refused.code, "vdirsyncer");
    assert_eq!(
        refused.to_string(),
        "cannot run vdirsyncer; check [sync].command"
    );
}

#[test]
fn a_refresh_that_times_out_is_a_timeout() {
    let refused = refresh_with(|e| {
        flag_value(root(e), "discover_sleep", "10");
        e.cfg.sync.as_mut().unwrap().timeout_secs = 1;
    });
    assert_eq!(refused.code, "timeout");
}

#[test]
fn a_refresh_that_vdirsyncer_fails_is_a_discovery_failure() {
    let refused = refresh_with(|e| flag(root(e), "fail_refresh_once"));
    assert_eq!(refused.code, "discovery");
    assert!(refused.to_string().contains("could not refresh"));
}

#[test]
fn a_stale_edit_records_no_remote_write() {
    let e = env();
    add_collection(root(&e), "work", "Work", "#112233");
    local_list(&e, "work", "Work", "#112233");
    let mut request = request(&e, "edit", "work");
    request.expected = Some(json!({"name": "Not the name", "color": "#112233"}));
    prepare(&e, &request, "prepared", json!({}));
    let refused = run(&e.cfg, &request).unwrap_err();
    assert_eq!(refused.code, "stale");
    assert!(!refused.sent);
    let saved = record(&e);
    assert_eq!(saved.phase, Phase::Uncertain);
    assert_eq!(
        saved.receipt,
        Some(json!({"no_remote_write": true, "reason": "stale"}))
    );
    assert_eq!(count(&e, "PROPPATCH"), 0);
}

#[test]
fn a_wrong_phase_is_refused_before_any_request() {
    let e = env();
    add_collection(root(&e), "work", "Work", "#112233");
    local_list(&e, "work", "Work", "#112233");
    let request = request(&e, "edit", "work");
    prepare(&e, &request, "remote-confirmed", json!({}));
    let refused = run(&e.cfg, &request).unwrap_err();
    assert_eq!(refused.code, "operation");
    assert!(calls(root(&e)).is_empty());
    assert_eq!(record(&e).phase, Phase::RemoteConfirmed);
}

#[test]
fn a_changed_local_collection_is_refused_before_any_request() {
    let e = env();
    add_collection(root(&e), "work", "Work", "#112233");
    local_list(&e, "work", "Work", "#112233");
    let request = request(&e, "edit", "work");
    prepare(&e, &request, "prepared", json!({}));
    fs::write(e.vdir.join("work/displayname"), "Edited meanwhile").unwrap();
    let refused = run(&e.cfg, &request).unwrap_err();
    assert_eq!(refused.code, "operation");
    assert!(calls(root(&e)).is_empty());
    assert_eq!(record(&e).phase, Phase::Prepared);
}

#[test]
fn a_failing_password_command_records_no_remote_write() {
    let e = env_with(&["false"]);
    let request = request(&e, "create", "fresh");
    prepare(&e, &request, "prepared", json!({}));
    let refused = run(&e.cfg, &request).unwrap_err();
    assert_eq!(refused.code, "credentials");
    assert!(!refused.sent);
    let saved = record(&e);
    assert_eq!(saved.phase, Phase::Uncertain);
    assert_eq!(
        saved.receipt,
        Some(json!({"no_remote_write": true, "reason": "credentials"}))
    );
    assert!(calls(root(&e)).is_empty());
}

#[test]
fn a_hung_server_times_out_as_uncertain() {
    let e = env();
    flag(root(&e), "hang_after_create_once");
    flag_value(root(&e), "hang_seconds", "4");
    let mut request = request(&e, "create", "fresh");
    request.timeout_secs = 1;
    prepare(&e, &request, "prepared", json!({}));
    let refused = run(&e.cfg, &request).unwrap_err();
    assert_eq!(refused.code, "timeout");
    let saved = record(&e);
    assert_eq!(saved.phase, Phase::Uncertain);
    assert!(saved.remote_target.is_some());
    assert_eq!(saved.receipt, None);
}

#[test]
fn reconcile_reports_differing_server_values_as_choice() {
    let e = env();
    add_collection(root(&e), "work", "Server name", "#112233");
    local_list(&e, "work", "Work", "#112233");
    let mut request = request(&e, "edit", "work");
    request.mode = "reconcile".into();
    prepare(
        &e,
        &request,
        "uncertain",
        json!({"remote_target": format!("{}work/", e.server.url())}),
    );
    let refused = run(&e.cfg, &request).unwrap_err();
    assert_eq!(refused.code, "choice");
    let saved = record(&e);
    assert_eq!(saved.phase, Phase::Uncertain);
    assert_eq!(
        operation::observed(&saved),
        Some((Some("Server name".into()), Some("#112233".into())))
    );
    // Keeping the server's values confirms what is there instead.
    request.keep_server = true;
    let result = run(&e.cfg, &request).unwrap();
    assert_eq!(result["name"], "Server name");
    assert_eq!(record(&e).phase, Phase::RemoteConfirmed);
    assert_eq!(count(&e, "PROPPATCH"), 0);
}

#[test]
fn a_changed_connection_is_a_mapping_refusal() {
    let e = env();
    add_collection(root(&e), "work", "Work", "#112233");
    local_list(&e, "work", "Work", "#112233");
    let mut request = request(&e, "edit", "work");
    request.mode = "reconcile".into();
    prepare(
        &e,
        &request,
        "uncertain",
        json!({
            "remote_target": format!("{}work/", e.server.url()),
            "connection": "0".repeat(64),
        }),
    );
    let refused = run(&e.cfg, &request).unwrap_err();
    assert_eq!(refused.code, "mapping");
    assert!(calls(root(&e)).is_empty());
}

/// A record as the version before the Rust list client wrote it: no `connection`.
fn old_record(e: &Env, remote_target: Option<&str>) -> RemoteRequest {
    let operation = e.state.join("lists/operations").join(format!("{ID}.json"));
    fs::create_dir_all(operation.parent().unwrap()).unwrap();
    fs::create_dir_all(e.state.join("sync")).unwrap();
    let stored = json!({
        "version": 1,
        "action": "edit",
        "pair": "twydo",
        "local_storage": "twydo_local",
        "vdir": e.vdir,
        "config": e.state.join("vdirsyncer/config"),
        "collection": "work",
        "operation": operation,
        "state": e.state,
        "name": "Renamed",
        "color": null,
        "expected": {"name": "Work", "color": "#112233"},
        "backup": null,
        "mode": "execute",
        "keep_server": false,
        "timeout_secs": 300
    });
    let fixture = format!(
        r#"{{
  "format": 1, "id": "{ID}", "created": "2026-11-12T10:00:00Z", "vdir": {vdir},
  "phase": "remote-started", "request": {stored},
  "holds": {{"displayname": [87, 111, 114, 107], "color": [35, 49, 49, 50, 50, 51, 51]}},
  "receipt": null, "remote_target": {target}, "connection_digest": "abc",
  "local_base": null, "local_after": null, "retired": null
}}"#,
        vdir = json!(e.vdir),
        target = json!(remote_target)
    );
    fs::write(&operation, fixture).unwrap();
    fs::write(e.state.join("lists/active"), ID).unwrap();
    serde_json::from_value(stored).unwrap()
}

#[test]
fn a_record_from_before_the_upgrade_is_refused_before_any_request() {
    let e = env();
    add_collection(root(&e), "work", "Renamed", "#112233");
    local_list(&e, "work", "Work", "#112233");
    let target = format!("{}work/", e.server.url());
    let stored = old_record(&e, Some(&target));
    // It still reads.
    assert!(record(&e).connection.is_none());
    for (mode, keep_server) in [("reconcile", false), ("reconcile", true)] {
        let mut request = stored.clone();
        request.mode = mode.into();
        request.keep_server = keep_server;
        let refused = run(&e.cfg, &request).unwrap_err();
        assert_eq!(refused.code, "upgrade", "{mode}");
        assert!(!refused.sent);
        assert!(calls(root(&e)).is_empty());
    }
    let saved = record(&e);
    assert_eq!(saved.phase, Phase::RemoteStarted);
    assert!(saved.connection.is_none());
}

#[test]
fn a_record_from_before_the_upgrade_with_no_target_can_still_be_cancelled() {
    let e = env();
    local_list(&e, "work", "Work", "#112233");
    old_record(&e, None);
    operation::cancel_unstarted(&e.cfg, ID).unwrap();
    assert_eq!(record(&e).phase, Phase::Complete);
    assert!(!e.state.join("lists/active").exists());
}

/// Two resources on "work", a local folder, and a finished preview; returns the backup id.
fn previewed(e: &Env) -> String {
    add_collection(root(e), "work", "Work", "#112233");
    add_resource(
        root(e),
        "work",
        "a.ics",
        "\"1\"",
        "first synthetic resource",
    );
    add_resource(
        root(e),
        "work",
        "b.ics",
        "\"2\"",
        "second synthetic resource",
    );
    local_list(e, "work", "Work", "#112233");
    let request = request(e, "preview-delete", "work");
    prepare(e, &request, "prepared", json!({}));
    let result = run(&e.cfg, &request).unwrap();
    assert_eq!(result["resources"], 2);
    assert_eq!(record(e).phase, Phase::RemoteConfirmed);
    ID.to_string()
}

/// Replaces the finished preview record by a prepared `delete` naming the backup.
fn prepared_delete(e: &Env, backup: &str, phase: &str, mode: &str) -> RemoteRequest {
    let mut request = request(e, "delete", "work");
    request.backup = Some(backup.into());
    request.mode = mode.into();
    prepare(e, &request, phase, json!({}));
    request
}

fn none_of(e: &Env, methods: &[&str]) {
    for method in methods {
        assert_eq!(count(e, method), 0, "{method} was sent");
    }
}

#[test]
fn preview_delete_writes_a_backup_that_backup_rs_can_read() {
    let e = env();
    let id = previewed(&e);
    // Matched to `backup::Remote`, the type `backup.rs` reads `remote.json` as.
    let path = e.state.join("lists/backups").join(&id).join("remote.json");
    let remote: Remote = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    assert_eq!(remote.format, 1);
    assert_eq!(remote.resources.len(), 2);
    assert!(remote.resources.iter().all(|r| r.sha256.len() == 64));
    assert_eq!(record(&e).receipt.unwrap()["backup"], id);
    none_of(&e, &["DELETE", "PROPPATCH", "MKCALENDAR"]);
}

#[test]
fn delete_revalidates_against_the_backup_then_deletes() {
    let e = env();
    let id = previewed(&e);
    let request = prepared_delete(&e, &id, "prepared", "execute");
    let result = run(&e.cfg, &request).unwrap();
    assert_eq!(result["deleted"], true);
    let saved = record(&e);
    assert_eq!(saved.phase, Phase::RemoteConfirmed);
    assert_eq!(saved.receipt.as_ref(), Some(&result));
    assert!(!collections(root(&e)).contains_key("work"));
    assert_eq!(count(&e, "DELETE"), 1);
}

#[test]
fn delete_refuses_when_the_server_changed_since_the_preview() {
    let e = env();
    let id = previewed(&e);
    flag(root(&e), "mutate_before_delete");
    let request = prepared_delete(&e, &id, "prepared", "execute");
    let refused = run(&e.cfg, &request).unwrap_err();
    assert_eq!(refused.code, "changed");
    let saved = record(&e);
    assert_eq!(saved.phase, Phase::Uncertain);
    assert_eq!(
        saved.receipt,
        Some(json!({"no_remote_write": true, "reason": "changed"}))
    );
    none_of(&e, &["DELETE"]);
    assert!(collections(root(&e)).contains_key("work"));
}

#[test]
fn reconcile_of_a_delete_reports_present_when_nothing_was_deleted() {
    let e = env();
    let id = previewed(&e);
    let request = prepared_delete(&e, &id, "remote-started", "reconcile");
    // A reconcile needs the target the execute recorded.
    let mut saved = record(&e);
    saved.remote_target = Some(format!("{}work/", e.server.url()));
    operation::save(&e.state, &saved).unwrap();
    let refused = run(&e.cfg, &request).unwrap_err();
    assert_eq!(refused.code, "present");
    assert_eq!(
        record(&e).receipt,
        Some(json!({"present": true, "reason": "present"}))
    );
    none_of(&e, &["DELETE"]);
}

#[test]
fn an_unrelated_server_list_with_an_odd_id_does_not_block_an_edit() {
    let e = env();
    add_collection(root(&e), "work", "Work", "#112233");
    add_collection(root(&e), ".hidden", "Odd", "#000000");
    local_list(&e, "work", "Work", "#112233");
    let request = request(&e, "edit", "work");
    prepare(&e, &request, "prepared", json!({}));
    let result = run(&e.cfg, &request).unwrap();
    assert_eq!(result["name"], "Renamed");
    assert_eq!(record(&e).phase, Phase::RemoteConfirmed);
}

#[test]
fn a_create_whose_probe_fails_records_no_remote_write_and_can_be_cancelled() {
    let e = env();
    flag(root(&e), "fail_propfind_once");
    let request = request(&e, "create", "fresh");
    prepare(&e, &request, "prepared", json!({}));
    let refused = run(&e.cfg, &request).unwrap_err();
    assert!(!refused.sent);
    assert_eq!(count(&e, "MKCALENDAR"), 0);
    let saved = record(&e);
    assert_eq!(saved.phase, Phase::Uncertain);
    assert!(saved.remote_target.is_some());
    assert_eq!(
        saved
            .receipt
            .as_ref()
            .and_then(|r| r.get("no_remote_write")),
        Some(&json!(true))
    );
    operation::cancel_unstarted(&e.cfg, ID).unwrap();
    assert_eq!(record(&e).phase, Phase::Complete);
}

#[test]
fn a_create_applied_by_the_server_then_cut_off_is_uncertain_and_not_cancellable() {
    let e = env();
    flag(root(&e), "gone_after_write");
    let request = request(&e, "create", "fresh");
    prepare(&e, &request, "prepared", json!({}));
    let refused = run(&e.cfg, &request).unwrap_err();
    assert!(refused.sent);
    assert_eq!(count(&e, "MKCALENDAR"), 1);
    let saved = record(&e);
    assert_eq!(saved.phase, Phase::Uncertain);
    assert!(saved.remote_target.is_some());
    assert_eq!(
        saved
            .receipt
            .as_ref()
            .and_then(|r| r.get("no_remote_write")),
        None
    );
    assert!(operation::cancel_unstarted(&e.cfg, ID).is_err());
}

#[test]
fn a_deadline_that_expires_after_the_target_is_recorded_is_cancellable() {
    let e = env();
    flag_value(root(&e), "delay_propfind_once", "3");
    let mut request = request(&e, "create", "fresh");
    request.timeout_secs = 1;
    prepare(&e, &request, "prepared", json!({}));
    let refused = run(&e.cfg, &request).unwrap_err();
    assert_eq!(refused.code, "timeout");
    assert!(!refused.sent);
    assert_eq!(count(&e, "MKCALENDAR"), 0);
    let saved = record(&e);
    assert!(saved.remote_target.is_some());
    assert_eq!(
        saved
            .receipt
            .as_ref()
            .and_then(|r| r.get("no_remote_write")),
        Some(&json!(true))
    );
    operation::cancel_unstarted(&e.cfg, ID).unwrap();
    assert_eq!(record(&e).phase, Phase::Complete);
}

fn order_request(e: &Env) -> RemoteRequest {
    let mut request = request(e, "edit", "work");
    request.name = None;
    request.order = Some(2048);
    request.expected = Some(json!({"name": "Work", "color": "#112233", "order": null}));
    request
}

#[test]
fn an_order_edit_confirms_the_written_order() {
    let e = env();
    add_collection(root(&e), "work", "Work", "#112233");
    local_list(&e, "work", "Work", "#112233");
    let request = order_request(&e);
    prepare(&e, &request, "prepared", json!({}));
    let result = run(&e.cfg, &request).unwrap();
    assert_eq!(result["order"], "2048");
    assert_eq!(result["name"], "Work");
    assert_eq!(record(&e).phase, Phase::RemoteConfirmed);
    assert_eq!(record(&e).receipt.unwrap()["order"], "2048");
    assert_eq!(count(&e, "PROPPATCH"), 1);
}

#[test]
fn an_order_outside_the_written_range_is_refused_before_any_request() {
    for order in [-1, order::MAX + 1] {
        let e = env();
        add_collection(root(&e), "work", "Work", "#112233");
        local_list(&e, "work", "Work", "#112233");
        let mut request = order_request(&e);
        request.order = Some(order);
        prepare(&e, &request, "prepared", json!({}));
        let refused = run(&e.cfg, &request).unwrap_err();
        assert_eq!(refused.code, "operation", "{order}");
        assert_eq!(calls(root(&e)).len(), 0, "{order}");
    }
}

#[test]
fn legacy_request_without_order_compares_equal() {
    let e = env();
    add_collection(root(&e), "work", "Work", "#112233");
    local_list(&e, "work", "Work", "#112233");
    let request = request(&e, "edit", "work");
    prepare(&e, &request, "prepared", json!({}));
    // The stored request predates list order and has no such key.
    let path = e.state.join("lists/operations").join(format!("{ID}.json"));
    let mut raw: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    raw["request"].as_object_mut().unwrap().remove("order");
    fs::write(&path, serde_json::to_vec(&raw).unwrap()).unwrap();
    let result = run(&e.cfg, &request).unwrap();
    assert_eq!(result["name"], "Renamed");
    assert_eq!(count(&e, "PROPPATCH"), 1);
}

#[test]
fn reconcile_reports_a_differing_order_and_keep_server_accepts_an_absent_one() {
    let e = env();
    add_collection(root(&e), "work", "Work", "#112233");
    local_list(&e, "work", "Work", "#112233");
    let mut request = order_request(&e);
    request.mode = "reconcile".into();
    prepare(
        &e,
        &request,
        "uncertain",
        json!({"remote_target": format!("{}work/", e.server.url())}),
    );
    let refused = run(&e.cfg, &request).unwrap_err();
    assert_eq!(refused.code, "choice");
    assert_eq!(operation::observed_order(&record(&e)), Some(None));
    // A receipt that names no order says nothing about it: unknown, not absent.
    let mut unknown = record(&e);
    unknown.receipt = Some(json!({"observed": {"name": "Work", "color": null}}));
    assert_eq!(operation::observed_order(&unknown), None);
    request.keep_server = true;
    let result = run(&e.cfg, &request).unwrap();
    assert_eq!(result["order"], Value::Null);
    assert_eq!(record(&e).phase, Phase::RemoteConfirmed);
    assert_eq!(count(&e, "PROPPATCH"), 0);
}
