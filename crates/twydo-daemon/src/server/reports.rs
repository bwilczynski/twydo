//! The JSON export of the last on-disk snapshot.

use super::Shared;
use crate::protocol::reports::ExportResult;
use crate::protocol::rpc::{ErrorKind, RpcError};
use chrono::SecondsFormat;
use serde_json::{Value, json};
use std::sync::Arc;
use twydo_core::ical::value::{IcalDateTime, Resolved};
use twydo_core::model::{Status, Task, Trigger};
use twydo_core::views::Snapshot;

/// `export`: the schema v2 document of the files as the last reload read them (queued edits
/// not applied), built on the request thread.
pub fn export(shared: &Arc<Shared>) -> Result<Value, RpcError> {
    let snap = shared.publisher.disk_snapshot();
    let result = ExportResult {
        skipped: snap.errors.len(),
        document: export_document(&snap),
    };
    serde_json::to_value(result).map_err(|e| RpcError::refused(ErrorKind::Internal, e.to_string()))
}

pub(super) fn date_string(v: &IcalDateTime, snap: &Snapshot) -> String {
    match v {
        IcalDateTime::Date(d) => d.format("%Y-%m-%d").to_string(),
        IcalDateTime::Floating(n) => n.format("%Y-%m-%dT%H:%M:%S").to_string(),
        IcalDateTime::Utc(t) => t.to_rfc3339_opts(SecondsFormat::Secs, true),
        IcalDateTime::Zoned { .. } => match v.resolve(snap.tz()).0 {
            Resolved::Instant(t) => t.to_rfc3339_opts(SecondsFormat::Secs, false),
            Resolved::Date(d) => d.format("%Y-%m-%d").to_string(),
        },
    }
}

fn opt_date(v: &Option<IcalDateTime>, snap: &Snapshot) -> Value {
    v.as_ref()
        .map_or(Value::Null, |d| Value::String(date_string(d, snap)))
}

fn is_date(v: &Option<IcalDateTime>) -> bool {
    v.as_ref().is_some_and(|d| d.is_date_only())
}

pub(super) fn status_name(status: Status) -> &'static str {
    match status {
        Status::Open => "open",
        Status::Completed => "completed",
        Status::Cancelled => "cancelled",
    }
}

fn task_json(t: &Task, snap: &Snapshot) -> Value {
    let alarms: Vec<Value> = t
        .alarms
        .iter()
        .map(|a| match &a.trigger {
            Trigger::Relative {
                offset,
                related_end,
            } => json!({"relative_seconds": offset.num_seconds(), "days": a.days, "related_end": related_end}),
            Trigger::Absolute(at) => json!({
                "absolute": at.to_rfc3339_opts(SecondsFormat::Secs, true),
                "related_end": false,
            }),
        })
        .collect();
    json!({
        "uid": t.uid,
        "collection": t.collection,
        "summary": t.summary,
        "status": status_name(t.status),
        "due": opt_date(&t.due, snap),
        "due_is_date": is_date(&t.due),
        "start": opt_date(&t.start, snap),
        "start_is_date": is_date(&t.start),
        "completed": opt_date(&t.completed, snap),
        "cancelled": opt_date(&t.cancelled, snap),
        "rrule": t.rrule,
        "from_completion": t.from_completion,
        "parent": t.parent,
        "alarms": alarms,
        "order": t.order,
        "copy_of": t.copy_of,
        "start_day": t.start_day,
        "series_due": opt_date(&t.series_due, snap),
        "warnings": t.warnings,
        "blocked": t.blocked,
        "fields": t.fields,
        "occurrence": t.occurrence,
        "tags": t.tags,
    })
}

pub fn export_document(snap: &Snapshot) -> Value {
    let mut cols: Vec<_> = snap.collections.iter().collect();
    cols.sort_by(|a, b| a.id.cmp(&b.id));
    let collections: Vec<Value> = cols
        .iter()
        .map(|c| {
            json!({
                "id": c.id,
                "display_name": c.display_name,
                "color": c.color.map(|(r, g, b)| format!("#{r:02X}{g:02X}{b:02X}")),
            })
        })
        .collect();
    let mut tasks: Vec<&Task> = snap.tasks.iter().collect();
    tasks.sort_by(|a, b| (&a.collection, &a.uid).cmp(&(&b.collection, &b.uid)));
    json!({
        "schema": 2,
        "collections": collections,
        "tasks": tasks.iter().map(|t| task_json(t, snap)).collect::<Vec<_>>(),
    })
}
