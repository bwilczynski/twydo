//! List actions as jobs: create, update, archive, delete, export, a resent request, and edits
//! saved during a list job (queued, fenced at drain). The list calls run in the daemon against
//! the fake CalDAV server of `twydo-testdav`, with its fake vdirsyncer. Synthetic fixtures;
//! no network, no real vdirsyncer.

mod common;

use std::cell::Cell;
use std::fs;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use common::{Fixture, TestDaemon, edit_title, empty, submit, wait_event};
use serde_json::{Value, json};
use twydo_core::config::Config;
use twydo_daemon::client::{Client, Notification};
use twydo_daemon::protocol::events::{Cause, Event};
use twydo_daemon::protocol::jobs::{JobResult, JobStarted, JobState};
use twydo_daemon::protocol::lists::{
    BackupPreviewParams, Backups, ForgetPreview, ListArchiveParams, ListCreateParams,
    ListDeleteParams, ListExportParams, ListForgetParams, ListPreviewDeleteParams,
    ListPreviewForgetParams, ListRecoverParams, ListReorderParams, ListUpdateParams,
    WireDeletePreview, WireListState,
};
use twydo_daemon::protocol::methods::{OpState, WriteOutcome};
use twydo_daemon::protocol::rpc::ErrorKind;
use twydo_daemon::protocol::sync::{SyncReason, SyncRunParams};
use twydo_daemon::protocol::wire::WireSnapshot;
use twydo_daemon::server::DaemonOptions;

const BOUND: Duration = Duration::from_secs(20);

/// A daemon serving a vdir with lists `c1` and `c2` (one task each) that the synthetic server
/// also holds, configured from its own `config.toml`.
struct Env {
    fx: Fixture,
    td: TestDaemon,
    c: Client,
    /// The fake CalDAV server; stops when dropped.
    _server: twydo_testdav::FakeDav,
    /// How many PROPPATCH requests [`Env::wait_write_started`] has already seen.
    writes_seen: Cell<usize>,
}

impl Env {
    fn root(&self) -> PathBuf {
        self.fx.vdir().parent().unwrap().to_path_buf()
    }

    /// Sets a flag of the synthetic server (`ignore_write`: it answers a write without
    /// applying it).
    fn flag(&self, name: &str) {
        twydo_testdav::flag(&self.root(), name);
    }

    /// From now on the server holds every list write for 1 s before it applies it.
    fn slow(&self) {
        twydo_testdav::flag_value(&self.root(), "slow_write", "1");
    }

    /// Waits until the server has received a list write that [`Env::slow`] holds (the job
    /// holds the lane, its operation is on).
    fn wait_write_started(&self) {
        let deadline = Instant::now() + BOUND;
        loop {
            let seen = twydo_testdav::calls(&self.root())
                .iter()
                .filter(|call| *call == "PROPPATCH")
                .count();
            if seen > self.writes_seen.get() {
                self.writes_seen.set(seen);
                return;
            }
            assert!(Instant::now() < deadline, "the list write never started");
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

const COLOR: &str = "#3289d2";

fn env_with(f: impl FnOnce(&mut Config)) -> Env {
    env_opts(f, |_| {})
}

/// [`env_with`], and daemon options set by `o`.
fn env_opts(f: impl FnOnce(&mut Config), o: impl FnOnce(&mut DaemonOptions)) -> Env {
    env_toml("", f, o)
}

/// [`env_opts`], with `extra` appended to the daemon's `config.toml`.
fn env_toml(extra: &str, f: impl FnOnce(&mut Config), o: impl FnOnce(&mut DaemonOptions)) -> Env {
    let fx = Fixture::new(&[("c1", "u1", "One", None), ("c2", "u2", "Two", None)]);
    let root = fx.vdir().parent().unwrap().to_path_buf();
    let server = twydo_testdav::FakeDav::start(&root);
    for (id, name) in [("c1", "Synthetic one"), ("c2", "Synthetic two")] {
        fx.write(&format!("{id}/displayname"), name);
        fx.write(&format!("{id}/color"), COLOR);
        twydo_testdav::add_collection(&root, id, name, COLOR);
        let uid = if id == "c1" { "u1" } else { "u2" };
        twydo_testdav::add_resource(
            &root,
            id,
            "remote.ics",
            "\"v0\"",
            &fx.read(&format!("{id}/{uid}.ics")),
        );
    }
    let vdirsyncer = twydo_testdav::fake_vdirsyncer(&root);
    let path = fx.instance().config;
    fs::write(
        &path,
        format!(
            "vdir = {:?}\nstate_dir = {:?}\n[storage]\nformat = \"new\"\n[sync]\n\
             url = {:?}\nusername = \"alice\"\n\
             password_command = [\"printf\", \"secret\"]\ncommand = {:?}\n\
             metasync = false\n{}",
            fx.vdir(),
            fx.config().state_dir(),
            server.url(),
            vdirsyncer,
            extra,
        ),
    )
    .unwrap();
    let mut cfg = Config::load(&path).unwrap();
    f(&mut cfg);
    let td = TestDaemon::start_cfg(&fx, cfg, o);
    let c = td.client();
    let _: Value = c.call("events.subscribe", empty()).unwrap();
    Env {
        fx,
        td,
        c,
        _server: server,
        writes_seen: Cell::new(0),
    }
}

fn env() -> Env {
    env_with(|_| {})
}

fn state(id: &str, name: &str, archived: bool) -> WireListState {
    WireListState {
        id: id.into(),
        name: name.into(),
        color: Some(COLOR.into()),
        archived,
        order: None,
    }
}

fn call(c: &Client, method: &str, params: impl serde::Serialize) -> String {
    c.call::<_, JobStarted>(method, params).unwrap().job_id
}

/// The events up to and including `job.finished` of `job_id`, and its state.
fn until_finished(c: &Client, job_id: &str) -> (JobState, Vec<Event>) {
    let deadline = Instant::now() + BOUND;
    let mut seen = Vec::new();
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        match c.notifications().recv_timeout(left) {
            Ok(Notification::Event(ev)) => match ev.event {
                Event::JobFinished {
                    job_id: id, state, ..
                } if id == job_id => return (state, seen),
                other => seen.push(other),
            },
            Ok(_) => {}
            Err(e) => panic!("job {job_id} did not finish within {BOUND:?}: {e}"),
        }
    }
}

fn finished(c: &Client, job_id: &str) -> JobState {
    until_finished(c, job_id).0
}

fn saved(state: JobState) -> WireListState {
    match state {
        JobState::Finished {
            result: JobResult::ListSaved { state, .. },
        } => state,
        other => panic!("expected list_saved: {other:?}"),
    }
}

fn failed(state: JobState) -> (ErrorKind, String) {
    match state {
        JobState::Failed { kind, message } => (kind, message),
        other => panic!("expected failed: {other:?}"),
    }
}

fn preview(e: &Env, id: &str) -> WireDeletePreview {
    let job = call(
        &e.c,
        "lists.preview_delete",
        ListPreviewDeleteParams {
            request_id: e.c.next_request_id(),
            id: id.into(),
        },
    );
    match finished(&e.c, &job) {
        JobState::Finished {
            result: JobResult::DeletePreview(p),
        } => p,
        other => panic!("expected delete_preview: {other:?}"),
    }
}

#[test]
fn create_list_job_finishes_with_the_state() {
    let e = env();
    let job = call(
        &e.c,
        "lists.create",
        ListCreateParams {
            request_id: e.c.next_request_id(),
            id: "c3".into(),
            name: "Synthetic three".into(),
            color: "#379417".into(),
        },
    );
    let (state, before) = until_finished(&e.c, &job);
    let state = saved(state);
    assert_eq!(state.id, "c3");
    assert_eq!(state.name, "Synthetic three");
    assert_eq!(state.color.as_deref(), Some("#379417"));
    assert!(!state.archived);
    assert!(
        before.iter().any(|ev| matches!(
            ev,
            Event::DataChanged {
                cause: Cause::List,
                ..
            }
        )),
        "{before:?}"
    );
    let snap = common::snapshot(&e.c);
    let list = snap.collections.iter().find(|l| l.id == "c3");
    assert_eq!(
        list.and_then(|l| l.display_name.as_deref()),
        Some("Synthetic three"),
        "{:?}",
        snap.collections
    );
}

#[test]
fn update_with_a_stale_expected_state_fails() {
    let e = env();
    let job = call(
        &e.c,
        "lists.update",
        ListUpdateParams {
            request_id: e.c.next_request_id(),
            id: "c1".into(),
            name: "Renamed".into(),
            color: Some(COLOR.into()),
            expected: state("c1", "Another name", false),
        },
    );
    assert_eq!(
        failed(finished(&e.c, &job)),
        (
            ErrorKind::Blocked,
            "list changed; reload and try again".to_string()
        )
    );
    assert_eq!(e.fx.read("c1/displayname"), "Synthetic one");
}

#[test]
fn old_client_update_without_order() {
    let e = env();
    twydo_testdav::set_order(&e.root(), "c1", "2048");
    e.fx.write("c1/order", "2048");
    // An older client's `expected` has no `order` member at all.
    let params = json!({
        "request_id": e.c.next_request_id(),
        "id": "c1",
        "name": "Renamed",
        "color": COLOR,
        "expected": {
            "id": "c1",
            "name": "Synthetic one",
            "color": COLOR,
            "archived": false,
        },
    });
    let job = call(&e.c, "lists.update", params);
    assert_eq!(saved(finished(&e.c, &job)).name, "Renamed");
    assert_eq!(e.fx.read("c1/displayname"), "Renamed");
}

#[test]
fn archive_and_unarchive_write_the_config() {
    let e = env();
    let job = call(
        &e.c,
        "lists.archive",
        ListArchiveParams {
            request_id: e.c.next_request_id(),
            expected: state("c1", "Synthetic one", false),
        },
    );
    assert!(saved(finished(&e.c, &job)).archived);
    wait_event(&e.c, BOUND, |ev| {
        matches!(
            ev,
            Event::DataChanged {
                cause: Cause::Config,
                ..
            }
        )
    });
    assert!(common::snapshot(&e.c).config.lists["c1"].archived);
    let text = fs::read_to_string(e.fx.instance().config).unwrap();
    assert!(text.contains("archived = true"), "{text}");

    let job = call(
        &e.c,
        "lists.unarchive",
        ListArchiveParams {
            request_id: e.c.next_request_id(),
            expected: state("c1", "Synthetic one", true),
        },
    );
    assert!(!saved(finished(&e.c, &job)).archived);
    wait_event(&e.c, BOUND, |ev| {
        matches!(
            ev,
            Event::DataChanged {
                cause: Cause::Config,
                ..
            }
        )
    });
    assert!(
        !common::snapshot(&e.c)
            .config
            .lists
            .get("c1")
            .is_some_and(|p| p.archived)
    );
}

/// The daemon runs the service's best-effort deletion and reports the deleted list and the
/// backup it kept.
#[test]
fn delete_job_reports_the_deleted_list() {
    let e = env();
    let p = preview(&e, "c1");
    assert_eq!(p.collection, "c1");
    assert_eq!(p.name, "Synthetic one");
    let backup = p.backup.clone();
    let job = call(
        &e.c,
        "lists.delete",
        ListDeleteParams {
            request_id: e.c.next_request_id(),
            preview: p,
        },
    );
    let finished = finished(&e.c, &job);
    assert!(
        matches!(&finished, JobState::Finished { result: JobResult::ListDeleted { name, collection, backup: b, .. } }
            if name == "Synthetic one" && collection == "c1" && *b == backup),
        "{finished:?}"
    );
    assert!(!e.fx.vdir().join("c1").exists());
}

/// Edits of a task in the list a job is changing, saved while the job runs, are queued. When
/// the job ends they drain: applied when the job finished its operation, refused with the
/// fence's message when it left the operation unfinished.
#[test]
fn edit_during_a_list_job_is_queued_and_fenced_at_drain() {
    let e = env();
    let update = |id: &str, name: &str, old: &str| {
        call(
            &e.c,
            "lists.update",
            ListUpdateParams {
                request_id: e.c.next_request_id(),
                id: id.into(),
                name: name.into(),
                color: Some(COLOR.into()),
                expected: state(id, old, false),
            },
        )
    };
    let op_finished = |events: &[Event], op: &str| {
        events
            .iter()
            .find_map(|ev| match ev {
                Event::OpFinished { op_id, state, .. } if op_id == op => Some(state.clone()),
                _ => None,
            })
            .unwrap_or_else(|| panic!("no op.finished for {op} before job.finished: {events:?}"))
    };

    // The job finishes its operation: the edit applies after it.
    e.slow();
    let job = update("c1", "Renamed one", "Synthetic one");
    e.wait_write_started();
    let r = submit(&e.c, edit_title("u1", "Edited one")).unwrap();
    assert_eq!(r.outcome, WriteOutcome::Queued, "{r:?}");
    let (state, events) = until_finished(&e.c, &job);
    assert_eq!(saved(state).name, "Renamed one");
    assert!(
        matches!(op_finished(&events, &r.op_id), OpState::Applied { .. }),
        "{events:?}"
    );
    assert!(e.fx.read("c1/u1.ics").contains("SUMMARY:Edited one"));

    // The server ignores the write: the operation is left for a reconcile, and the edit is
    // refused at drain with the fence's message.
    e.flag("ignore_write");
    e.slow();
    let job = update("c2", "Renamed two", "Synthetic two");
    e.wait_write_started();
    let r = submit(&e.c, edit_title("u2", "Edited two")).unwrap();
    assert_eq!(r.outcome, WriteOutcome::Queued, "{r:?}");
    let (state, events) = until_finished(&e.c, &job);
    let (kind, message) = failed(state);
    assert_eq!(kind, ErrorKind::Blocked);
    assert!(message.contains("needs reconciliation"), "{message}");
    match op_finished(&events, &r.op_id) {
        OpState::Refused { kind, message } => {
            assert_eq!(kind, ErrorKind::Blocked);
            assert!(
                message.contains("is unfinished; reconcile it before writing or syncing"),
                "{message}"
            );
        }
        other => panic!("expected refused: {other:?}"),
    }
    assert!(e.fx.read("c2/u2.ics").contains("SUMMARY:Two"));
}

/// An undo saved during a list job is queued too (its fence waits for the drain), and applies
/// after the job.
#[test]
fn undo_during_a_list_job_is_queued() {
    let e = env();
    let r = submit(&e.c, edit_title("u2", "Edited two")).unwrap();
    assert_eq!(r.outcome, WriteOutcome::Applied, "{r:?}");
    e.slow();
    let job = call(
        &e.c,
        "lists.update",
        ListUpdateParams {
            request_id: e.c.next_request_id(),
            id: "c1".into(),
            name: "Renamed one".into(),
            color: Some(COLOR.into()),
            expected: state("c1", "Synthetic one", false),
        },
    );
    e.wait_write_started();
    let u = common::undo(&e.c).unwrap();
    assert_eq!(u.outcome, WriteOutcome::Queued, "{u:?}");
    let (state, events) = until_finished(&e.c, &job);
    saved(state);
    assert!(
        events.iter().any(|ev| matches!(
            ev,
            Event::OpFinished { op_id, state: OpState::Applied { .. }, .. } if *op_id == u.op_id
        )),
        "{events:?}"
    );
    assert!(e.fx.read("c2/u2.ics").contains("SUMMARY:Two"));
}

#[test]
fn deletion_preview_reports_a_remote_resource_refusal_without_deleting() {
    let e = env();
    let root = e.root();
    twydo_testdav::add_resource(&root, "c1", "unknown.bin", "\"opaque\"", "opaque body");
    let before = twydo_testdav::resources(&root, "c1");
    let job = call(
        &e.c,
        "lists.preview_delete",
        ListPreviewDeleteParams {
            request_id: e.c.next_request_id(),
            id: "c1".into(),
        },
    );
    let (kind, message) = failed(finished(&e.c, &job));
    assert_eq!(kind, ErrorKind::Blocked);
    assert!(
        message.contains("unknown.bin") && message.contains("unreadable"),
        "{message}"
    );
    assert_eq!(twydo_testdav::resources(&root, "c1"), before);
    assert!(
        !twydo_testdav::calls(&root)
            .iter()
            .any(|method| method == "DELETE")
    );
}

#[test]
fn export_writes_the_backup_file() {
    let e = env();
    let p = preview(&e, "c1");
    let destination = e.root().join("export");
    let job = call(
        &e.c,
        "lists.export",
        ListExportParams {
            request_id: e.c.next_request_id(),
            backup: p.backup.clone(),
            destination: destination.clone(),
        },
    );
    match finished(&e.c, &job) {
        JobState::Finished {
            result:
                JobResult::Exported {
                    backup,
                    destination: d,
                },
        } => {
            assert_eq!(backup, p.backup);
            assert_eq!(d, destination);
        }
        other => panic!("expected exported: {other:?}"),
    }
    let remote = fs::read_dir(destination.join("remote")).unwrap().count();
    assert_eq!(remote, p.resources);
}

#[test]
fn resent_list_job_returns_the_same_job() {
    let e = env();
    let params = ListCreateParams {
        request_id: e.c.next_request_id(),
        id: "c3".into(),
        name: "Synthetic three".into(),
        color: "#379417".into(),
    };
    let first = call(&e.c, "lists.create", params.clone());
    let again = call(&e.c, "lists.create", params.clone());
    assert_eq!(first, again);
    saved(finished(&e.c, &first));
    // After the job ended too: no second create (which would refuse the existing list).
    assert_eq!(call(&e.c, "lists.create", params), first);
    let creates = twydo_testdav::calls(&e.root())
        .iter()
        .filter(|v| *v == "MKCALENDAR")
        .count();
    assert_eq!(creates, 1);
}

#[test]
fn invalid_colour_is_refused_before_a_job_starts() {
    let e = env();
    let err =
        e.c.call::<_, JobStarted>(
            "lists.create",
            ListCreateParams {
                request_id: e.c.next_request_id(),
                id: "c3".into(),
                name: "Synthetic three".into(),
                color: "green".into(),
            },
        )
        .unwrap_err();
    assert_eq!(common::kind(&err), ErrorKind::Invalid);
    let _ = &e.td;
}

/// Forgets `c1` (as `Synthetic one`); returns the job's state and the events before it ended.
fn forget(e: &Env) -> (JobState, Vec<Event>) {
    let p: ForgetPreview =
        e.c.call(
            "lists.preview_forget",
            ListPreviewForgetParams { name: "c1".into() },
        )
        .unwrap();
    // The list is gone from the server, so the sync that follows does not discover it again.
    twydo_testdav::remove_collection(&e.root(), "c1");
    let job = call(
        &e.c,
        "lists.forget",
        ListForgetParams {
            request_id: e.c.next_request_id(),
            name: "c1".into(),
            collection: p.collection,
        },
    );
    until_finished(&e.c, &job)
}

fn forgot(state: JobState) -> (String, String, bool) {
    match state {
        JobState::Finished {
            result:
                JobResult::Forgot {
                    backup,
                    message,
                    sync,
                    ..
                },
        } => (backup, message, sync.is_some()),
        other => panic!("expected forgot: {other:?}"),
    }
}

fn recover_params(e: &Env, backup: &str, to: &str) -> ListRecoverParams {
    ListRecoverParams {
        session: e.c.session().expect("hello"),
        request_id: e.c.next_request_id(),
        backup: backup.into(),
        to: to.into(),
    }
}

fn recovered(state: JobState) -> (Option<String>, bool, String) {
    match state {
        JobState::Finished {
            result:
                JobResult::Recovered {
                    op_id,
                    applied,
                    message,
                },
        } => (op_id, applied, message),
        other => panic!("expected recovered: {other:?}"),
    }
}

#[test]
fn forget_preserves_and_syncs() {
    let e = env();
    let p: ForgetPreview =
        e.c.call(
            "lists.preview_forget",
            ListPreviewForgetParams { name: "c1".into() },
        )
        .unwrap();
    assert_eq!(
        (p.collection.as_str(), p.name.as_str(), p.tasks, p.pending),
        ("c1", "Synthetic one", 1, 0)
    );
    let (state, events) = forget(&e);
    let (backup, message, synced) = forgot(state);
    assert_eq!(
        message,
        format!(
            "preserved \"Synthetic one\" as {backup}; recover with :recover {backup} <destination-list>"
        )
    );
    assert!(synced);
    let started = events
        .iter()
        .filter(|ev| {
            matches!(
                ev,
                Event::SyncStarted {
                    reason: SyncReason::List,
                    ..
                }
            )
        })
        .count();
    assert_eq!(started, 1);
    let snap: WireSnapshot = e.c.call("snapshot.get", empty()).unwrap();
    assert!(snap.collections.iter().all(|c| c.id != "c1"));
}

#[test]
fn forget_without_a_sync_table_runs_no_sync() {
    let e = env_with(|cfg| cfg.sync = None);
    let (state, events) = forget(&e);
    let (_, _, synced) = forgot(state);
    assert!(!synced);
    assert!(
        events
            .iter()
            .all(|ev| !matches!(ev, Event::SyncStarted { .. } | Event::SyncFinished { .. })),
        "{events:?}"
    );
}

#[test]
fn forget_sends_sync_finished_before_job_finished() {
    let e = env();
    let p: ForgetPreview =
        e.c.call(
            "lists.preview_forget",
            ListPreviewForgetParams { name: "c1".into() },
        )
        .unwrap();
    twydo_testdav::remove_collection(&e.root(), "c1");
    let job = call(
        &e.c,
        "lists.forget",
        ListForgetParams {
            request_id: e.c.next_request_id(),
            name: "c1".into(),
            collection: p.collection,
        },
    );
    let (_, mut events) = until_finished(&e.c, &job);
    // `until_finished` stops at `job.finished`: it comes after every event it returned.
    events.push(Event::JobFinished {
        job_id: job.clone(),
        request_id: None,
        state: JobState::Interrupted,
    });
    let at = |f: &dyn Fn(&Event) -> bool| events.iter().position(f);
    let sync = at(&|ev| {
        matches!(
            ev,
            Event::SyncFinished {
                reason: SyncReason::List,
                ..
            }
        )
    });
    let end = at(&|ev| matches!(ev, Event::JobFinished { .. }));
    assert!(sync.is_some(), "{events:?}");
    assert!(sync < end, "{events:?}");
}

/// The picker chooses a list by id; the TUI sends its display name with it. Another list with
/// the same name must not make the job ambiguous.
#[test]
fn forget_picks_the_list_by_id_when_another_shares_its_name() {
    let e = env();
    e.fx.write("c2/displayname", "Synthetic one");
    twydo_testdav::remove_collection(&e.root(), "c1");
    let job = call(
        &e.c,
        "lists.forget",
        ListForgetParams {
            request_id: e.c.next_request_id(),
            name: "Synthetic one".into(),
            collection: "c1".into(),
        },
    );
    let (backup, message, _) = forgot(finished(&e.c, &job));
    assert!(message.starts_with(&format!("preserved \"Synthetic one\" as {backup};")));
    let snap: WireSnapshot = e.c.call("snapshot.get", empty()).unwrap();
    assert!(snap.collections.iter().all(|c| c.id != "c1"));
    assert!(snap.collections.iter().any(|c| c.id == "c2"));
}

#[test]
fn forget_with_a_changed_list_fails() {
    let e = env();
    let job = call(
        &e.c,
        "lists.forget",
        ListForgetParams {
            request_id: e.c.next_request_id(),
            name: "c1".into(),
            collection: "c2".into(),
        },
    );
    let (kind, message) = failed(finished(&e.c, &job));
    assert_eq!(kind, ErrorKind::Blocked);
    assert_eq!(message, "list changed; reload and try again");
    let snap: WireSnapshot = e.c.call("snapshot.get", empty()).unwrap();
    assert!(snap.collections.iter().any(|c| c.id == "c1"));
}

#[test]
fn recover_into_a_list_applies_once() {
    let e = env();
    let (backup, _, _) = forgot(forget(&e).0);
    let params = recover_params(&e, &backup, "c2");
    let job = call(&e.c, "lists.recover", params.clone());
    assert_eq!(call(&e.c, "lists.recover", params.clone()), job);
    let (op_id, applied, message) = recovered(finished(&e.c, &job));
    assert!(applied && op_id.is_some());
    assert_eq!(message, "recovered local snapshot into c2; backup retained");
    let snap: WireSnapshot = e.c.call("snapshot.get", empty()).unwrap();
    assert_eq!(
        snap.tasks
            .iter()
            .filter(|t| t.task.path.starts_with("c2/"))
            .count(),
        2
    );

    let again = call(&e.c, "lists.recover", recover_params(&e, &backup, "c2"));
    let (_, applied, message) = recovered(finished(&e.c, &again));
    assert!(!applied);
    assert_eq!(message, "already recovered; backup retained");
}

#[test]
fn recover_waits_behind_a_sync_instead_of_failing() {
    let e = env();
    let (backup, _, _) = forgot(forget(&e).0);
    // From now on the configured vdirsyncer takes a second and does nothing.
    {
        use std::os::unix::fs::PermissionsExt;
        let script = e.root().join("vdirsyncer");
        let tmp = e.root().join("vdirsyncer.slow");
        fs::write(&tmp, "#!/bin/sh\nsleep 1\n").unwrap();
        fs::set_permissions(&tmp, fs::Permissions::from_mode(0o755)).unwrap();
        fs::rename(&tmp, &script).unwrap();
    }
    let sync: JobStarted =
        e.c.call(
            "sync.run",
            SyncRunParams {
                request_id: e.c.next_request_id(),
                force_delete: Vec::new(),
                discover: false,
            },
        )
        .unwrap();
    wait_event(&e.c, BOUND, |ev| matches!(ev, Event::SyncStarted { .. }));
    let job = call(&e.c, "lists.recover", recover_params(&e, &backup, "c2"));
    let (state, events) = until_finished(&e.c, &job);
    let (_, applied, _) = recovered(state);
    assert!(applied);
    assert!(
        events.iter().any(|ev| matches!(
            ev,
            Event::SyncFinished { job_id: Some(id), .. } if *id == sync.job_id
        )),
        "sync.finished must come before the recover finishes: {events:?}"
    );
}

#[test]
fn backups_list_both_kinds() {
    let e = env();
    let (backup, _, _) = forgot(forget(&e).0);
    let deleted = preview(&e, "c2");
    let b: Backups = e.c.call("lists.backups", empty()).unwrap();
    assert_eq!(b.retired.len(), 1);
    let r = &b.retired[0];
    assert_eq!(
        (
            r.id.as_str(),
            r.collection.as_str(),
            r.name.as_str(),
            r.tasks,
            r.pending,
            r.retired
        ),
        (backup.as_str(), "c1", "Synthetic one", 1, 0, true)
    );
    assert_eq!(b.deleted.len(), 1);
    assert_eq!(b.deleted[0].id, deleted.backup);
    assert_eq!(b.deleted[0].collection, "c2");
}

#[test]
fn backup_preview_shows_the_tasks() {
    let e = env();
    let (backup, _, _) = forgot(forget(&e).0);
    let snap: WireSnapshot =
        e.c.call("lists.backup_preview", BackupPreviewParams { id: backup })
            .unwrap();
    assert_eq!(snap.revision, 0);
    assert_eq!(snap.tasks.len(), 1);
    assert_eq!(snap.collections.len(), 1);
    assert_eq!(snap.collections[0].id, "c1");
}

#[test]
fn recover_can_be_undone() {
    let e = env();
    let (backup, _, _) = forgot(forget(&e).0);
    let job = call(&e.c, "lists.recover", recover_params(&e, &backup, "c2"));
    assert!(recovered(finished(&e.c, &job)).1);
    let count = |e: &Env| {
        let snap: WireSnapshot = e.c.call("snapshot.get", empty()).unwrap();
        snap.tasks
            .iter()
            .filter(|t| t.task.path.starts_with("c2/"))
            .count()
    };
    assert_eq!(count(&e), 2);

    // Another session's undo does not touch it.
    let other = e.td.client();
    let _ = common::undo(&other);
    assert_eq!(count(&e), 2);

    let r = common::undo(&e.c).unwrap();
    assert_eq!(r.message, "undone: recovered list");
    assert_eq!(count(&e), 1);
}

#[test]
fn recover_with_an_unknown_session_is_refused() {
    let e = env();
    let (backup, _, _) = forgot(forget(&e).0);
    let mut p = recover_params(&e, &backup, "c2");
    p.session = "s-nope".into();
    let err = e.c.call::<_, JobStarted>("lists.recover", p).unwrap_err();
    assert_eq!(common::kind(&err), ErrorKind::NotFound);
}

/// Final review: a panic in the recovery (holding the session) fails the job and leaves the
/// session usable: its writes and undo still work.
#[test]
fn a_panic_in_recover_leaves_the_session_usable() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    let armed = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&armed);
    let e = env_opts(
        |_| {},
        move |o| {
            o.test_point = Some(Arc::new(move |p: &str| {
                if p == "recover" && flag.swap(false, Ordering::SeqCst) {
                    panic!("test panic in recover");
                }
            }));
        },
    );
    let (backup, _, _) = forgot(forget(&e).0);
    armed.store(true, Ordering::SeqCst);
    let job = call(&e.c, "lists.recover", recover_params(&e, &backup, "c2"));
    let (kind, _) = failed(finished(&e.c, &job));
    assert_eq!(kind, ErrorKind::Internal);
    let w = submit(&e.c, edit_title("u2", "After")).unwrap();
    assert_eq!(w.outcome, WriteOutcome::Applied);
    let u = common::undo(&e.c).unwrap();
    assert_eq!(u.message, "undone: Two");
    // The recovery itself runs on a retry.
    let again = call(&e.c, "lists.recover", recover_params(&e, &backup, "c2"));
    assert!(recovered(finished(&e.c, &again)).1);
}

/// Final review: the unknown-session refusal is not recorded (as for task writes), so the same
/// request resent under a new session runs.
#[test]
fn recover_resent_under_a_new_session_runs() {
    let e = env();
    let (backup, _, _) = forgot(forget(&e).0);
    let mut p = recover_params(&e, &backup, "c2");
    p.session = "s-expired".into();
    let err =
        e.c.call::<_, JobStarted>("lists.recover", p.clone())
            .unwrap_err();
    assert_eq!(common::kind(&err), ErrorKind::NotFound);
    // Hello again: a new session; the same request id.
    let fresh = e.td.client();
    p.session = fresh.session().expect("hello");
    let job = call(&e.c, "lists.recover", p);
    assert!(recovered(finished(&e.c, &job)).1);
}

/// Writes an unfinished list operation record and marks it active, as an interrupted save
/// leaves it.
fn seed_pending(fx: &Fixture, observed: Option<Value>) -> String {
    seed_pending_order(fx, None, observed)
}

fn seed_pending_order(fx: &Fixture, order: Option<i64>, observed: Option<Value>) -> String {
    use twydo_core::lists::call::RemoteRequest;
    use twydo_core::lists::operation::{ListOperation, Phase};
    let cfg = fx.config();
    let state = twydo_core::store::bind_vdir_state(&cfg.state_dir(), &cfg.vdir).unwrap();
    let id = "op-synthetic-1".to_string();
    let request = RemoteRequest {
        action: "update".into(),
        vdir: fx.vdir(),
        collection: Some("inbox".into()),
        operation: None,
        backup: None,
        state: None,
        name: Some("Renamed".into()),
        color: Some("#112233".into()),
        order,
        expected: None,
        mode: "execute".into(),
        keep_server: false,
        timeout_secs: 5,
    };
    let record = ListOperation {
        format: 1,
        id: id.clone(),
        created: chrono::Utc::now(),
        vdir: fs::canonicalize(fx.vdir()).unwrap(),
        phase: Phase::Uncertain,
        request,
        holds: None,
        receipt: observed.map(|o| json!({"observed": o})),
        remote_target: None,
        connection_digest: None,
        connection: None,
        local_base: None,
        local_after: None,
        retired: None,
        legacy_receipt: false,
        storage: Default::default(),
    };
    twydo_core::lists::operation::save(&state, &record).unwrap();
    fs::create_dir_all(state.join("lists")).unwrap();
    fs::write(state.join("lists/active"), &id).unwrap();
    id
}

#[test]
fn lists_pending_reports_an_unfinished_list_save() {
    use twydo_daemon::protocol::lists::PendingListOp;
    let fx = Fixture::new(&[("inbox", "u1", "One", None)]);
    let id = seed_pending(
        &fx,
        Some(json!({"name": "Server name", "color": "#445566"})),
    );
    let td = TestDaemon::start(&fx);
    let got: Option<PendingListOp> = td.client().call("lists.pending", empty()).unwrap();
    assert_eq!(
        got,
        Some(PendingListOp {
            operation: id,
            action: "update".into(),
            collection: Some("inbox".into()),
            name: Some("Renamed".into()),
            color: Some("#112233".into()),
            observed_name: Some("Server name".into()),
            observed_color: Some("#445566".into()),
            order: None,
            observed_order: None,
            observed_order_known: false,
        })
    );
}

#[test]
fn lists_pending_reports_the_requested_and_observed_order() {
    use twydo_daemon::protocol::lists::PendingListOp;
    let fx = Fixture::new(&[("inbox", "u1", "One", None)]);
    seed_pending_order(&fx, Some(2048), Some(json!({"order": "512"})));
    let td = TestDaemon::start(&fx);
    let got: Option<PendingListOp> = td.client().call("lists.pending", empty()).unwrap();
    let got = got.unwrap();
    assert_eq!(got.order, Some(2048));
    assert_eq!(got.observed_order.as_deref(), Some("512"));
    assert!(got.observed_order_known);
    assert_eq!(got.observed_name, None);
}

#[test]
fn lists_pending_tells_an_absent_order_from_an_unknown_one() {
    use twydo_daemon::protocol::lists::PendingListOp;
    for (observed, absent_known) in [
        (
            json!({"name": "Server name", "color": null, "order": null}),
            true,
        ),
        (json!({"name": "Server name", "color": null}), false),
    ] {
        let fx = Fixture::new(&[("inbox", "u1", "One", None)]);
        seed_pending_order(&fx, Some(2048), Some(observed));
        let td = TestDaemon::start(&fx);
        let got: Option<PendingListOp> = td.client().call("lists.pending", empty()).unwrap();
        let got = got.unwrap();
        assert_eq!(got.observed_order, None);
        assert_eq!(got.observed_order_known, absent_known);
    }
}

#[test]
fn lists_pending_is_none_when_idle() {
    use twydo_daemon::protocol::lists::PendingListOp;
    let fx = Fixture::new(&[("inbox", "u1", "One", None)]);
    let td = TestDaemon::start(&fx);
    let got: Option<PendingListOp> = td.client().call("lists.pending", empty()).unwrap();
    assert_eq!(got, None);
}

/// A fixture with a journal (so startup recovery really runs) and an unfinished list
/// operation on `inbox` (a preview, which reconciling clears without the server).
fn fenced_fixture() -> (Fixture, Config, String) {
    let fx = Fixture::new(&[("inbox", "u1", "One", None)]);
    let mut cfg = fx.config();
    cfg.sync = Some(twydo_core::config::SyncConfig::default());
    fs::create_dir_all(fx.state().join("journal")).unwrap();
    let mut request = twydo_core::lists::call::RemoteRequest::new(&cfg, "preview-delete").unwrap();
    request.collection = Some("inbox".into());
    let record = twydo_core::lists::operation::prepare(&cfg, request, chrono::Utc::now()).unwrap();
    (fx, cfg, record.id)
}

#[test]
fn a_daemon_starts_over_an_unfinished_list_operation() {
    use twydo_daemon::protocol::lists::PendingListOp;
    use twydo_daemon::protocol::methods::StatusView;
    let (fx, cfg, id) = fenced_fixture();
    let td = TestDaemon::start_cfg(&fx, cfg, |_| {});
    let c = td.client();
    let pending: Option<PendingListOp> = c.call("lists.pending", empty()).unwrap();
    assert_eq!(pending.expect("the operation is pending").operation, id);
    assert_eq!(common::snapshot(&c).tasks.len(), 1);
    let st: StatusView = c.call("status.get", empty()).unwrap();
    assert!(
        st.drain_error
            .as_deref()
            .is_some_and(|m| m.contains("waits for the unfinished operation")),
        "{:?}",
        st.drain_error
    );
    // A task write into the fenced list is not applied.
    let _ = submit(&c, edit_title("u1", "Changed"));
    assert!(!fx.read("inbox/u1.ics").contains("Changed"));
}

/// The daemon opens its writer (which creates `journal/`) before recovery, so the fence is
/// checked explicitly at startup: a state directory that had no journal starts the same way.
#[test]
fn a_daemon_starts_over_an_unfinished_list_operation_without_a_journal() {
    use twydo_daemon::protocol::lists::PendingListOp;
    use twydo_daemon::protocol::methods::StatusView;
    let fx = Fixture::new(&[("inbox", "u1", "One", None)]);
    let mut cfg = fx.config();
    cfg.sync = Some(twydo_core::config::SyncConfig::default());
    assert!(!fx.state().join("journal").exists());
    let mut request = twydo_core::lists::call::RemoteRequest::new(&cfg, "preview-delete").unwrap();
    request.collection = Some("inbox".into());
    let record = twydo_core::lists::operation::prepare(&cfg, request, chrono::Utc::now()).unwrap();
    let td = TestDaemon::start_cfg(&fx, cfg, |_| {});
    let c = td.client();
    let pending: Option<PendingListOp> = c.call("lists.pending", empty()).unwrap();
    assert_eq!(
        pending.expect("the operation is pending").operation,
        record.id
    );
    assert_eq!(common::snapshot(&c).tasks.len(), 1);
    let st: StatusView = c.call("status.get", empty()).unwrap();
    assert!(
        st.drain_error
            .as_deref()
            .is_some_and(|m| m.contains("waits for the unfinished operation")),
        "{:?}",
        st.drain_error
    );
}

/// With the lane free, a write into a fenced collection is refused by the fence itself, before
/// the plan and before the drain: the item already queued in that list is neither refused by
/// a drain this submit triggered nor lost.
#[test]
fn a_fenced_submit_is_refused_before_it_drains_or_gates() {
    let fx = Fixture::new(&[("inbox", "u1", "One", None), ("inbox", "u2", "Two", None)]);
    let mut cfg = fx.config();
    cfg.sync = Some(twydo_core::config::SyncConfig::default());
    fs::create_dir_all(fx.state().join("journal")).unwrap();
    let td = TestDaemon::start_cfg(&fx, cfg.clone(), |_| {});
    let c = td.client();
    // An edit queued while the collection was idle, then an operation left unfinished.
    let queued = common::queue_op(
        &cfg,
        &fx.snapshot(),
        &edit_title("u1", "Queued"),
        "queued",
        None,
        chrono::Utc::now(),
    );
    // `prepare` refuses a list with queued edits, so the item is put back after it.
    let queue = twydo_core::store::queue::Queue::open(&fx.state()).unwrap();
    fs::remove_file(fx.state().join(format!("queue/{}.json", queued.id))).unwrap();
    let mut request = twydo_core::lists::call::RemoteRequest::new(&cfg, "preview-delete").unwrap();
    request.collection = Some("inbox".into());
    let record = twydo_core::lists::operation::prepare(&cfg, request, chrono::Utc::now()).unwrap();
    queue.push(&queued).unwrap();
    let err = submit(&c, edit_title("u2", "Changed")).unwrap_err();
    let message = err.to_string();
    assert!(
        message.contains(&format!("collection operation {} is unfinished", record.id)),
        "{message}"
    );
    let items = queue.list().unwrap();
    assert_eq!(items.len(), 1, "{items:?}");
    assert_eq!(items[0].id, queued.id);
    assert!(!queue.is_refused(&queued.id).unwrap());
    assert!(!fx.read("inbox/u2.ics").contains("Changed"));
}

#[test]
fn reconciling_the_operation_lets_recovery_and_writes_go_on() {
    use twydo_daemon::protocol::lists::{ListReconcileParams, PendingListOp};
    use twydo_daemon::protocol::methods::StatusView;
    let (fx, cfg, id) = fenced_fixture();
    // Startup can finish over the fence, including after a daemon restart.
    let first = TestDaemon::start_cfg(&fx, cfg.clone(), |_| {});
    let pending: Option<PendingListOp> = first.client().call("lists.pending", empty()).unwrap();
    assert_eq!(pending.expect("the operation is pending").operation, id);
    first.handle().shutdown();
    drop(first);
    let td = TestDaemon::start_cfg(&fx, cfg, |_| {});
    let c = td.client();
    let _: Value = c.call("events.subscribe", empty()).unwrap();
    let job = call(
        &c,
        "lists.reconcile",
        ListReconcileParams {
            request_id: c.next_request_id(),
            operation: id,
            keep_server: false,
        },
    );
    // The preview needs no server: the job may report the engine's refusal, the fence is gone.
    let _ = finished(&c, &job);
    let pending: Option<PendingListOp> = c.call("lists.pending", empty()).unwrap();
    assert_eq!(pending, None);
    let st: StatusView = c.call("status.get", empty()).unwrap();
    assert_eq!(st.drain_error, None);
    let original = fx.read("inbox/u1.ics");
    let written = submit(&c, edit_title("u1", "Changed")).unwrap();
    assert_eq!(written.outcome, WriteOutcome::Applied);
    assert!(fx.read("inbox/u1.ics").contains("Changed"));
    let undone = common::undo(&c).unwrap();
    assert_eq!(undone.outcome, WriteOutcome::Applied);
    assert_eq!(undone.message, "undone: One");
    assert_eq!(fx.read("inbox/u1.ics"), original);
}

fn reorder_params(
    e: &Env,
    ids: &[&str],
    moved: &str,
    expected: Vec<WireListState>,
) -> ListReorderParams {
    ListReorderParams {
        request_id: e.c.next_request_id(),
        ids: ids.iter().map(|s| s.to_string()).collect(),
        moved: moved.into(),
        expected,
    }
}

fn both() -> Vec<WireListState> {
    vec![
        state("c1", "Synthetic one", false),
        state("c2", "Synthetic two", false),
    ]
}

/// The list names the sidebar shows, in order.
fn sidebar_names(c: &Client) -> Vec<String> {
    use twydo_daemon::protocol::views::{ViewsEntry, ViewsListResult};
    let r: ViewsListResult = c.call("views.list", json!({})).unwrap();
    r.entries
        .into_iter()
        .filter_map(|e| match e {
            ViewsEntry::View(i) => Some(i.name),
            ViewsEntry::Heading { .. } => None,
        })
        .filter(|n| n.starts_with("Synthetic"))
        .collect()
}

fn proppatches(e: &Env) -> usize {
    twydo_testdav::calls(&e.root())
        .iter()
        .filter(|c| *c == "PROPPATCH")
        .count()
}

#[test]
fn reorder_job_saves_and_reports() {
    let e = env();
    assert_eq!(sidebar_names(&e.c), ["Synthetic one", "Synthetic two"]);
    let params = reorder_params(&e, &["c2", "c1"], "c2", both());
    let job = call(&e.c, "lists.reorder", params);
    match finished(&e.c, &job) {
        JobState::Finished {
            result: JobResult::ListsReordered { written, states },
        } => {
            assert!(written >= 1, "{written}");
            let ids: Vec<_> = states.iter().map(|s| s.id.as_str()).collect();
            assert_eq!(ids, ["c2", "c1"]);
            assert!(states[0].order < states[1].order, "{states:?}");
        }
        other => panic!("expected lists_reordered: {other:?}"),
    }
    assert_eq!(sidebar_names(&e.c), ["Synthetic two", "Synthetic one"]);
}

#[test]
fn reorder_refuses_ids_that_are_not_one_heading() {
    let e = env_toml(
        "[[groups]]\nname = \"G\"\nlists = [\"c1\"]\n",
        |_| {},
        |_| {},
    );
    let before = proppatches(&e);
    let bad: [(&[&str], &str); 3] = [(&[], "c1"), (&["c1", "c2"], "c1"), (&["c3"], "c3")];
    for (ids, moved) in bad {
        let params = reorder_params(&e, ids, moved, both());
        let err =
            e.c.call::<_, JobStarted>("lists.reorder", params)
                .expect_err(&format!("{ids:?}"));
        assert!(
            format!("{err}").contains("invalid list order"),
            "{ids:?}: {err}"
        );
    }
    assert_eq!(proppatches(&e), before);
}

#[test]
fn reorder_refuses_a_missing_member_and_a_multi_list_permutation() {
    let e = env();
    let job = call(
        &e.c,
        "lists.create",
        ListCreateParams {
            request_id: e.c.next_request_id(),
            id: "c3".into(),
            name: "Synthetic three".into(),
            color: "#379417".into(),
        },
    );
    saved(finished(&e.c, &job));
    let all = vec![
        state("c1", "Synthetic one", false),
        state("c2", "Synthetic two", false),
        state("c3", "Synthetic three", false),
    ];
    let before = proppatches(&e);
    for (ids, moved) in [
        (&["c2", "c1"][..], "c2"),
        (&["c3", "c2", "c1"][..], "c3"),
        (&["c2", "c3", "c1"][..], "c1"),
    ] {
        let params = reorder_params(&e, ids, moved, all.clone());
        assert!(
            e.c.call::<_, JobStarted>("lists.reorder", params).is_err(),
            "{ids:?}"
        );
    }
    assert_eq!(proppatches(&e), before);
}

#[test]
fn reorder_revalidates_when_the_job_runs() {
    let e = env();
    // Two list jobs run before the reorder; the second adds a visible list to the heading,
    // after the reorder was accepted. `expected` already matches what the
    // held job saves, so only the heading check can refuse.
    e.slow();
    let update = call(
        &e.c,
        "lists.update",
        ListUpdateParams {
            request_id: e.c.next_request_id(),
            id: "c1".into(),
            name: "Renamed one".into(),
            color: Some(COLOR.into()),
            expected: state("c1", "Synthetic one", false),
        },
    );
    e.wait_write_started();
    let create = call(
        &e.c,
        "lists.create",
        ListCreateParams {
            request_id: e.c.next_request_id(),
            id: "c3".into(),
            name: "Synthetic three".into(),
            color: "#379417".into(),
        },
    );
    let before = proppatches(&e);
    let expected = vec![
        state("c1", "Renamed one", false),
        state("c2", "Synthetic two", false),
    ];
    let params = reorder_params(&e, &["c2", "c1"], "c2", expected);
    let reorder = call(&e.c, "lists.reorder", params);
    saved(finished(&e.c, &update));
    saved(finished(&e.c, &create));
    let (kind, message) = failed(finished(&e.c, &reorder));
    assert_eq!(kind, ErrorKind::Blocked);
    assert_eq!(message, "list changed; reload and try again");
    assert_eq!(proppatches(&e), before);
}

/// Writes the daemon's `config.toml` again with `extra` appended; the first lines are the
/// ones [`env_toml`] wrote.
fn rewrite_config(e: &Env, extra: &str) {
    let path = e.fx.instance().config;
    let text = fs::read_to_string(&path).unwrap();
    let text = text.split("\n[[groups]]").next().unwrap().to_string();
    fs::write(&path, format!("{text}\n{extra}")).unwrap();
}

#[test]
fn reorder_checks_the_heading_on_the_disk_when_the_job_runs() {
    for extra in [
        "[lists.c1]\nhidden = true\n",
        "[[groups]]\nname = \"G\"\nlists = [\"c1\"]\n",
    ] {
        let e = env();
        // A list job holds the lane while the config file changes under the queued reorder.
        e.slow();
        let update = call(
            &e.c,
            "lists.update",
            ListUpdateParams {
                request_id: e.c.next_request_id(),
                id: "c1".into(),
                name: "Synthetic one".into(),
                color: Some("#112233".into()),
                expected: state("c1", "Synthetic one", false),
            },
        );
        e.wait_write_started();
        let mut expected = both();
        expected[0].color = Some("#112233".into());
        let params = reorder_params(&e, &["c2", "c1"], "c2", expected);
        let reorder = call(&e.c, "lists.reorder", params);
        rewrite_config(&e, extra);
        saved(finished(&e.c, &update));
        let before = proppatches(&e);
        let (kind, message) = failed(finished(&e.c, &reorder));
        assert_eq!(kind, ErrorKind::Blocked, "{extra:?}");
        assert_eq!(message, "list changed; reload and try again", "{extra:?}");
        assert_eq!(proppatches(&e), before, "{extra:?}");
    }
}

#[test]
fn reorder_says_the_inbox_stays_at_the_top() {
    let e = env();
    let job = call(
        &e.c,
        "lists.create",
        ListCreateParams {
            request_id: e.c.next_request_id(),
            id: "inbox".into(),
            name: "Inbox".into(),
            color: "#379417".into(),
        },
    );
    saved(finished(&e.c, &job));
    let before = proppatches(&e);
    let params = reorder_params(
        &e,
        &["inbox"],
        "inbox",
        vec![state("inbox", "Inbox", false)],
    );
    let err =
        e.c.call::<_, JobStarted>("lists.reorder", params)
            .expect_err("the Inbox is not reordered");
    assert!(
        format!("{err}").contains("the Inbox stays at the top"),
        "{err}"
    );
    assert_eq!(proppatches(&e), before);
}

/// Makes the vdir unreadable so the daemon's reload after a list job fails; restores it on drop.
struct Unreadable(PathBuf);

impl Unreadable {
    fn new(path: PathBuf) -> Self {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o000)).unwrap();
        Unreadable(path)
    }
}

impl Drop for Unreadable {
    fn drop(&mut self) {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&self.0, fs::Permissions::from_mode(0o755));
    }
}

#[test]
fn a_failed_publication_keeps_the_typed_result_of_an_export() {
    let e = env();
    let p = preview(&e, "c1");
    let destination = e.root().join("export");
    let _locked = Unreadable::new(e.fx.vdir());
    let job = call(
        &e.c,
        "lists.export",
        ListExportParams {
            request_id: e.c.next_request_id(),
            backup: p.backup.clone(),
            destination: destination.clone(),
        },
    );
    match finished(&e.c, &job) {
        JobState::Finished {
            result: JobResult::Exported { backup, .. },
        } => assert_eq!(backup, p.backup),
        other => panic!("expected exported: {other:?}"),
    }
}

#[test]
fn a_failed_publication_is_added_to_a_failed_job_message() {
    let e = env();
    let _locked = Unreadable::new(e.fx.vdir());
    let job = call(
        &e.c,
        "lists.export",
        ListExportParams {
            request_id: e.c.next_request_id(),
            backup: "no-such-backup".into(),
            destination: e.root().join("export"),
        },
    );
    let (_, message) = failed(finished(&e.c, &job));
    assert!(
        message.contains("; the sidebar could not be refreshed:"),
        "{message}"
    );
    assert!(!message.starts_with("the list job finished"), "{message}");
}
