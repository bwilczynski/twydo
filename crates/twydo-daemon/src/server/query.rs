//! `tasks.query`: a search over a settled read of the tasks (search design §6 and §7).

use std::sync::Arc;

use serde_json::Value;
use twydo_core::search;
use twydo_core::views::list_name;

use super::Shared;
use super::reports::{date_string, status_name};
use super::settled::{self, Settled};
use crate::protocol::query::{QueryTask, TasksQueryParams, TasksQueryResult};
use crate::protocol::rpc::{ErrorKind, RpcError};

pub fn query(shared: &Arc<Shared>, p: TasksQueryParams) -> Result<Value, RpcError> {
    let invalid = |m: String| RpcError::refused(ErrorKind::Invalid, m);
    let settled = settled::read(shared);
    let now = shared.clock.now().with_timezone(&settled.snap.tz());
    // Parsed before the answer is looked at: a wrong query is refused, healthy or not.
    let query = search::parse(&p.query, &settled.snap, now.date_naive())
        .map_err(invalid)?
        .ok_or_else(|| invalid("empty query".to_string()))?;
    let tasks = query
        .hits(&settled.snap)
        .ordered(&settled.snap, now)
        .into_iter()
        .map(|i| row(&settled, i))
        .collect();
    let result = TasksQueryResult {
        healthy: settled.problems.is_empty(),
        pending: settled.pending.len(),
        conflicts: settled.conflicts.len(),
        notices: query.notices().to_vec(),
        problems: settled.problems,
        tasks,
    };
    serde_json::to_value(result).map_err(|e| RpcError::refused(ErrorKind::Internal, e.to_string()))
}

fn row(settled: &Settled, i: usize) -> QueryTask {
    let snap = &settled.snap;
    let t = &snap.tasks[i];
    let uid = |i: usize| snap.tasks[i].uid.clone();
    QueryTask {
        uid: t.uid.clone(),
        rev: snap.rev(i).unwrap_or_default().to_string(),
        title: t.summary.clone(),
        list: t.collection.clone(),
        list_name: list_name(snap, &t.collection),
        status: status_name(t.status).to_string(),
        completed: t.completed.as_ref().map(|d| date_string(d, snap)),
        cancelled: t.cancelled.as_ref().map(|d| date_string(d, snap)),
        due: t.due.as_ref().map(|d| date_string(d, snap)),
        series_due: t.series_due.as_ref().map(|d| date_string(d, snap)),
        repeat: t.rrule.clone(),
        after_done: t.from_completion,
        fields: t.fields.clone(),
        tags: t.tags.clone(),
        occurrence: t.occurrence.clone(),
        copy_of: t.copy_of.clone(),
        parent: snap.parent(i).map(uid),
        subtasks: snap.children(i).iter().map(|&c| uid(c)).collect(),
        pending: settled.pending.contains(&t.uid),
        conflict: settled.conflicts.contains(&t.uid),
        blocked: t.blocked.clone(),
    }
}
