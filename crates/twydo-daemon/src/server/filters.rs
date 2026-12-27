//! `filters.create`, `.update`, `.delete` and `.reorder`: one change of `config.toml`, applied to
//! the running daemon before the answer.

use std::io;
use std::sync::Arc;

use serde_json::Value;
use twydo_core::filters::{self, Change, Filter};
use twydo_core::search;

use super::Shared;
use crate::protocol::filters::{
    FilterCreateParams, FilterDeleteParams, FilterReorderParams, FilterUpdateParams, FiltersResult,
};
use crate::protocol::rpc::{ErrorKind, RpcError};

pub fn create(shared: &Arc<Shared>, p: FilterCreateParams) -> Result<Value, RpcError> {
    answerable(shared, &p.filter)?;
    apply(shared, Change::Create(p.filter))
}

pub fn update(shared: &Arc<Shared>, p: FilterUpdateParams) -> Result<Value, RpcError> {
    // A filter that stopped working can still be renamed.
    if p.filter.query != p.expected.query {
        answerable(shared, &p.filter)?;
    }
    let (expected, new) = (p.expected, p.filter);
    apply(shared, Change::Update { expected, new })
}

pub fn delete(shared: &Arc<Shared>, p: FilterDeleteParams) -> Result<Value, RpcError> {
    apply(shared, Change::Delete(p.expected))
}

pub fn reorder(shared: &Arc<Shared>, p: FilterReorderParams) -> Result<Value, RpcError> {
    let (expected, names) = (p.expected, p.names);
    apply(shared, Change::Reorder { expected, names })
}

/// Refuses a query that finds nothing because it is empty or wrong.
fn answerable(shared: &Shared, filter: &Filter) -> Result<(), RpcError> {
    let invalid = |m: String| RpcError::refused(ErrorKind::Invalid, m);
    let (_, published) = shared.publisher.current();
    let snap = &published.snap;
    let today = shared.clock.now().with_timezone(&snap.tz()).date_naive();
    match search::parse(&filter.query, snap, today) {
        Ok(Some(_)) => Ok(()),
        Ok(None) => Err(invalid("query must not be empty".into())),
        Err(e) => Err(invalid(e)),
    }
}

fn apply(shared: &Arc<Shared>, change: Change) -> Result<Value, RpcError> {
    let stopping = |m: &str| RpcError::refused(ErrorKind::Unavailable, m.to_string());
    let (status, revision) = super::config::change(shared, || {
        // The folder of the start: the one the file names may lead elsewhere by now. Shutdown
        // waits for a write inside the gate, not for one that still waits for the file's lock.
        let (path, vdir) = (&shared.instance.config, &shared.vdir);
        let gate = || {
            let gate = shared.commit_gate();
            gate.ok_or_else(|| io::ErrorKind::NotConnected.into())
        };
        filters::apply_holding(path, vdir, &change, gate).map_err(|e| match e.kind() {
            io::ErrorKind::NotConnected => stopping("the daemon is shutting down"),
            // Whatever it was, nothing is written: a client need not wonder.
            _ => RpcError::refused(ErrorKind::Invalid, e.to_string()),
        })
    })?;
    if shared.publisher.is_closed() {
        return Err(stopping("saved, but the daemon is shutting down"));
    }
    if let Some(e) = status.error {
        let why = format!("saved, but the configuration cannot be applied: {e}");
        return Err(RpcError::refused(ErrorKind::Internal, why));
    }
    serde_json::to_value(FiltersResult { revision })
        .map_err(|e| RpcError::refused(ErrorKind::Internal, e.to_string()))
}
