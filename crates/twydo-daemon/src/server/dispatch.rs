//! Request dispatch: the lifecycle methods and the table later tasks extend.

use std::sync::mpsc::SyncSender;
use std::sync::{Arc, Mutex};

use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use super::Shared;
use crate::PROTOCOL;
use crate::protocol::methods::{DaemonInfo, HelloParams, HelloResult, ShutdownParams};
use crate::protocol::rpc::{ErrorData, ErrorKind, INVALID_PARAMS, METHOD_NOT_FOUND, RpcError};
use crate::schema;

fn invalid_params(e: impl std::fmt::Display) -> RpcError {
    RpcError {
        code: INVALID_PARAMS,
        message: format!("invalid params: {e}"),
        data: Some(ErrorData::new(ErrorKind::Invalid)),
    }
}

fn parse<P: DeserializeOwned>(params: Option<Value>) -> Result<P, RpcError> {
    serde_json::from_value(params.unwrap_or_else(|| json!({}))).map_err(invalid_params)
}

fn to_result<R: serde::Serialize>(r: R) -> Result<Value, RpcError> {
    serde_json::to_value(r).map_err(|e| RpcError::refused(ErrorKind::Internal, e.to_string()))
}

/// Per-connection state the dispatch needs.
pub struct ConnState {
    pub id: u64,
    pub session: Mutex<Option<String>>,
    /// The connection's outbound queue; the bus sends notifications into it.
    pub out: SyncSender<String>,
}

impl ConnState {
    pub fn new(id: u64, out: SyncSender<String>) -> ConnState {
        ConnState {
            id,
            session: Mutex::new(None),
            out,
        }
    }
}

/// Is `method` answered without a successful hello?
fn is_lifecycle(method: &str) -> Option<bool> {
    schema::METHODS
        .iter()
        .find(|m| m.name == method)
        .map(|m| m.lifecycle)
}

/// Runs one request. Methods the later tasks implement get an arm in the final `match`.
pub fn dispatch(
    shared: &Arc<Shared>,
    conn: &ConnState,
    method: &str,
    params: Option<Value>,
) -> Result<Value, RpcError> {
    let Some(lifecycle) = is_lifecycle(method) else {
        return Err(RpcError {
            code: METHOD_NOT_FOUND,
            message: format!("method not found: {method}"),
            data: None,
        });
    };
    if lifecycle {
        return match method {
            "hello" => hello(shared, conn, parse(params)?),
            "rpc.discover" => Ok(schema::document()),
            "daemon.info" => to_result(DaemonInfo {
                version: shared.version.clone(),
                protocol: PROTOCOL,
                pid: std::process::id(),
                uptime_secs: shared.started.elapsed().as_secs(),
                vdir: shared.vdir.clone(),
                epoch: shared.epoch.clone(),
            }),
            "daemon.shutdown" => {
                // The parameters were parsed once by the connection layer (`is_shutdown`),
                // which refused new jobs (`when_idle`) before this reply and stops the daemon
                // after it: see `conn::serve`.
                Ok(json!({}))
            }
            _ => unreachable!("lifecycle table and dispatch disagree"),
        };
    }
    // Stopping first: at shutdown the connection reader takes the session while a request it
    // already spawned is still on its way here, and that request must see "unavailable".
    if shared.is_stopping() {
        return Err(RpcError::refused(
            ErrorKind::Unavailable,
            "the daemon is shutting down",
        ));
    }
    shared.test_point("dispatch:after-stopping-check");
    if conn.session.lock().unwrap().is_none() {
        // Teardown sets stop, then takes the session: a missing session with stop set now is
        // that race, not a client that skipped `hello`.
        if shared.is_stopping() {
            return Err(RpcError::refused(
                ErrorKind::Unavailable,
                "the daemon is shutting down",
            ));
        }
        return Err(RpcError::refused(ErrorKind::Invalid, "say hello first"));
    }
    if let Some(e) = shared.startup_error.lock().unwrap().as_ref() {
        return Err(RpcError::refused(
            ErrorKind::Internal,
            format!("the daemon failed to start: {e}"),
        ));
    }
    if !shared.is_ready() {
        return Err(RpcError::refused(
            ErrorKind::Unavailable,
            crate::protocol::rpc::STARTING,
        ));
    }
    match method {
        "refusals.ack" => super::writes::ack(shared, parse(params)?),
        "op.submit" => super::writes::submit(shared, parse(params)?),
        "op.undo" => super::writes::undo(shared, parse(params)?, false),
        "op.redo" => super::writes::undo(shared, parse(params)?, true),
        "op.get" => super::writes::get(shared, parse(params)?),
        "export" => super::reports::export(shared),
        "tasks.query" => super::query::query(shared, parse(params)?),
        "op.check" => super::writes::check(shared, parse(params)?),
        "sync.run" => super::syncjob::sync_run(shared, conn, parse(params)?),
        "sync.stop" => super::syncjob::sync_stop(shared),
        "sync.set_auto" => super::syncjob::sync_set_auto(shared, parse(params)?),
        "notify.test" => shared.notify_test(),
        "conflicts.list" => super::admin::conflicts_list(shared),
        "conflicts.show" => super::admin::conflicts_show(shared, parse(params)?),
        "conflicts.resolve" => super::admin::conflicts_resolve(shared, conn, parse(params)?),
        "journal.list" => super::admin::journal_list(shared),
        "journal.recover" => super::admin::journal_recover(shared),
        "journal.revert" => super::writes::journal_revert(shared, parse(params)?),
        "journal.abandon" => super::admin::journal_abandon(shared, parse(params)?),
        "backup.status" => super::backup::status(shared),
        "backup.create" => super::backup::create(shared),
        "backup.init" => super::backup::init(shared),
        "backup.list" => super::backup::list(shared),
        "backup.lists" => super::backup::lists(shared, parse(params)?),
        "backup.find" => super::backup::find_tasks(shared, parse(params)?),
        "backup.diff" => super::backup::compare(shared, parse(params)?),
        "backup.verify" => super::backup::verify(shared, parse(params)?),
        "backup.preview" => super::backup::preview(shared, parse(params)?),
        "backup.restore" => super::backup::restore(shared, conn, parse(params)?),
        "backup.dismiss" => super::backup::dismiss(shared, parse(params)?),
        "backup.settle" => super::backup::settle(shared, parse(params)?),
        "input.parse" => super::admin::input_parse(shared, parse(params)?),
        "job.get" => super::jobs::get(shared, parse(params)?),
        "lists.create" => super::lists::create(shared, conn, parse(params)?),
        "lists.update" => super::lists::update(shared, conn, parse(params)?),
        "lists.reorder" => super::lists::reorder(shared, conn, parse(params)?),
        "lists.archive" => super::lists::archive(shared, conn, parse(params)?, true),
        "lists.unarchive" => super::lists::archive(shared, conn, parse(params)?, false),
        "lists.preview_delete" => super::lists::preview_delete(shared, conn, parse(params)?),
        "lists.delete" => super::lists::delete(shared, conn, parse(params)?),
        "lists.reconcile" => super::lists::reconcile(shared, conn, parse(params)?),
        "lists.export" => super::lists::export(shared, conn, parse(params)?),
        "lists.forget" => super::lists::forget(shared, conn, parse(params)?),
        "lists.recover" => super::lists::recover(shared, conn, parse(params)?),
        "lists.preview_forget" => super::lists::preview_forget(shared, parse(params)?),
        "lists.pending" => super::lists::pending(shared),
        "lists.backups" => super::lists::backups(shared),
        "lists.backup_preview" => super::lists::backup_preview(shared, parse(params)?),
        "events.subscribe" => to_result(shared.publisher.subscribe(conn.id, conn.out.clone())),
        "events.unsubscribe" => {
            shared.bus.unsubscribe(conn.id);
            Ok(json!({}))
        }
        "filters.create" => super::filters::create(shared, parse(params)?),
        "filters.update" => super::filters::update(shared, parse(params)?),
        "filters.delete" => super::filters::delete(shared, parse(params)?),
        "filters.reorder" => super::filters::reorder(shared, parse(params)?),
        "views.list" => super::views::list(shared),
        "views.get" => super::views::get(shared, parse(params)?),
        "settings.get" => super::settings::get(shared),
        "tasks.get" => super::tasks::get(shared, parse(params)?),
        "tasks.form" => super::tasks::form(shared, parse(params)?),
        "snapshot.get" => to_result(&shared.publisher.current().1.wire),
        "status.get" => match shared.publisher.status() {
            Some(v) => to_result(v),
            None => Err(RpcError::refused(
                ErrorKind::Unavailable,
                crate::protocol::rpc::STARTING,
            )),
        },
        _ => Err(RpcError {
            code: METHOD_NOT_FOUND,
            message: format!("method not implemented yet: {method}"),
            data: None,
        }),
    }
}

fn hello(shared: &Arc<Shared>, conn: &ConnState, p: HelloParams) -> Result<Value, RpcError> {
    // The instance is checked first: a `protocol` refusal therefore means the client asked
    // for this very daemon, which is what lets a newer client replace it (spec §10.3).
    if p.instance != shared.instance {
        return Err(RpcError::refused(
            ErrorKind::WrongInstance,
            format!(
                "this daemon serves {}, not the instance you asked for",
                shared.vdir.display()
            ),
        ));
    }
    let ours = PROTOCOL;
    if p.protocol != ours {
        let mut data = ErrorData::new(ErrorKind::Protocol);
        data.daemon = Some(shared.version.clone());
        data.protocol = Some(ours);
        return Err(RpcError {
            code: crate::protocol::rpc::REFUSED,
            message: format!(
                "protocol {} is not supported; this daemon speaks protocol {ours}",
                p.protocol
            ),
            data: Some(data),
        });
    }
    // Opens (or resumes) the session attached to this connection; a second hello on the same
    // connection lets go of the first.
    let session = shared.sessions.open(p.session.as_deref());
    if let Some(old) = conn.session.lock().unwrap().replace(session.clone()) {
        shared.sessions.detach(&old);
    }
    to_result(HelloResult {
        daemon: shared.version.clone(),
        protocol: ours,
        epoch: shared.epoch.clone(),
        session,
        vdir: shared.vdir.clone(),
    })
}

/// For the shutdown call, its parameters parsed (once: the connection layer acts on them
/// before and after the reply); `None` for any other request.
pub fn is_shutdown(
    method: &str,
    params: Option<&Value>,
) -> Option<Result<ShutdownParams, RpcError>> {
    (method == "daemon.shutdown").then(|| {
        serde_json::from_value(params.cloned().unwrap_or_else(|| json!({}))).map_err(invalid_params)
    })
}
