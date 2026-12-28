//! `tasks.get`: one task and its children, worded for a thin client's task screen, from the
//! published snapshot with queued edits laid over it, at the daemon's clock.

use std::sync::Arc;

use chrono::{NaiveDate, Weekday};
use serde_json::Value;
use twydo_core::admission::check_with_notices;
use twydo_core::details;
use twydo_core::edit::Op;
use twydo_core::form::{Form, NO_CHANGES, NewTarget};
use twydo_core::format::relative_date;
use twydo_core::model::Status;
use twydo_core::own::{DueSave, due_save};
use twydo_core::views::Snapshot;

use super::Shared;
use super::admin::unresolved_conflict_uids;
use super::views::{due_flags, list_color, list_name};
use crate::protocol::rpc::{ErrorKind, RpcError};
use crate::protocol::tasks::{
    ChildRow, FieldPreview, FormState, OnceSave, RebasedForm, TaskDetail, TaskParent,
    TasksFormParams, TasksFormResult, TasksGetParams, TasksGetResult,
};
use crate::protocol::views::{RowList, SubtaskCount};

fn internal(e: impl std::fmt::Display) -> RpcError {
    RpcError::refused(ErrorKind::Internal, e.to_string())
}

/// The note text, none when blank.
fn note_of(d: &Option<String>) -> Option<String> {
    d.as_ref().filter(|n| !n.trim().is_empty()).cloned()
}

/// Open the form with the task's subtask status.
pub(crate) fn open_form(snap: &Snapshot, idx: usize) -> Form {
    Form::open(&snap.tasks[idx], snap.parent(idx).is_some(), snap.tz())
}

pub(crate) fn form_state(f: &Form, today: NaiveDate, work_days: &[Weekday]) -> FormState {
    FormState {
        fields: f.fields(),
        values: f.values(),
        previews: f
            .previews(today, work_days)
            .into_iter()
            .map(|(field, text)| FieldPreview { field, text })
            .collect(),
        alert_editable: f.alert_editable(),
        basis: f.basis(),
    }
}

pub fn get(shared: &Arc<Shared>, p: TasksGetParams) -> Result<Value, RpcError> {
    let (revision, published) = shared.publisher.current();
    let snap: &Snapshot = &published.snap;
    let tz = snap.tz();
    let now = shared.clock.now().with_timezone(&tz);
    let conflicts = unresolved_conflict_uids(shared).map_err(internal)?;
    let idx = snap
        .tasks
        .iter()
        .position(|t| t.uid == p.uid)
        .ok_or_else(|| RpcError::refused(ErrorKind::Invalid, "no such task".to_string()))?;
    let t = &snap.tasks[idx];
    let (overdue, due_today) = due_flags(snap, idx, now);
    let list_name = list_name(snap, &t.collection);
    let task = TaskDetail {
        uid: t.uid.clone(),
        title: t.summary.clone(),
        list: RowList {
            id: t.collection.clone(),
            name: list_name,
            color: list_color(snap, &t.collection),
        },
        due: t.due.as_ref().map(|d| relative_date(d, now)),
        series_due: details::series_text(t, tz),
        overdue,
        due_today,
        start: t.start.as_ref().map(|s| relative_date(s, now)),
        repeat: details::repeat_text(t, tz),
        alerts: details::alert_lines(t, tz),
        warnings: t.warnings.clone(),
        blocked: t.blocked.clone(),
        conflict: conflicts.contains(&t.uid),
        note: note_of(&t.description),
        completed: t.status != Status::Open,
        cancelled: t.status == Status::Cancelled,
        pending: snap.is_pending(idx),
        parent: snap.parent(idx).map(|p| TaskParent {
            uid: snap.tasks[p].uid.clone(),
            title: snap.tasks[p].summary.clone(),
        }),
        subtasks: details::subtask_count(snap, idx).map(|(done, total)| SubtaskCount {
            done: done as u32,
            total: total as u32,
        }),
        family: snap.family(idx),
        fields: t.fields.clone(),
        occurrence: t.occurrence.clone(),
        tags: t.tags.clone(),
    };
    let children = details::child_order(snap, tz, idx)
        .into_iter()
        .map(|c| {
            let ct = &snap.tasks[c];
            let (overdue, due_today) = due_flags(snap, c, now);
            ChildRow {
                uid: ct.uid.clone(),
                title: ct.summary.clone(),
                due: ct.due.as_ref().map(|d| relative_date(d, now)),
                overdue,
                due_today,
                completed: ct.status != Status::Open,
                cancelled: ct.status == Status::Cancelled,
                pending: snap.is_pending(c),
                has_note: note_of(&ct.description).is_some(),
                child_count: snap.children(c).len() as u32,
                blocked: ct.blocked.clone(),
            }
        })
        .collect();
    let form = form_state(
        &open_form(snap, idx),
        now.date_naive(),
        &snap.config.work_days,
    );
    serde_json::to_value(TasksGetResult {
        epoch: shared.epoch.clone(),
        revision,
        now: now.fixed_offset(),
        today: now.date_naive(),
        task,
        children,
        form,
    })
    .map_err(internal)
}

/// The notices of a save that moves this occurrence only because the series cannot move.
fn once_only(mut notices: Vec<String>, why: &str) -> Vec<String> {
    notices.insert(0, format!("only this one; the series can't move: {why}"));
    notices
}

/// `tasks.form`: checks a typed form against the published snapshot; writes nothing and keeps
/// no state.
pub fn form(shared: &Arc<Shared>, p: TasksFormParams) -> Result<Value, RpcError> {
    let invalid = |m: &str| RpcError::refused(ErrorKind::Invalid, m.to_string());
    let (revision, published) = shared.publisher.current();
    let snap: &Snapshot = &published.snap;
    let tz = snap.tz();
    let today = shared.clock.now().with_timezone(&tz).date_naive();
    let find = |uid: &str| {
        snap.tasks
            .iter()
            .position(|t| t.uid == uid)
            .ok_or_else(|| invalid("no such task"))
    };
    let cur = match (&p.uid, p.new) {
        (Some(uid), None) => open_form(snap, find(uid)?),
        (None, Some(new)) => {
            if let Some(uid) = &new.parent {
                find(uid)?;
            }
            Form::new_task(
                NewTarget {
                    collection: new.collection,
                    parent: new.parent,
                    due_today: new.due == Some(today),
                },
                String::new(),
                tz,
            )
        }
        _ => return Err(invalid("give uid or new")),
    };
    // Changed since the client opened the form: its starting text, or what the text cannot
    // show (a stored rule or alert). A new task's starting text is
    // the client's own, so only its basis counts.
    let text_changed = cur.uid.is_some() && p.initial.as_ref().is_some_and(|i| i != cur.initial());
    let basis_changed = p.opened.as_ref().is_some_and(|o| *o != cur.basis());
    let (form, changed_since, rebased) = if text_changed || basis_changed {
        let initial = p.initial.unwrap_or_else(|| cur.initial().clone());
        let opened = p.opened.unwrap_or_else(|| cur.basis());
        // The client's typing over what it opened; [`Form::rebase_from`] carries it onto the
        // current form, dropping fields that form no longer has.
        let mut mine = cur.clone().with_initial(initial);
        if let Some(v) = p.values {
            mine.set_values(v);
        }
        let (form, r) = mine.rebase_from(&opened, cur);
        let rebased = RebasedForm {
            initial: form.initial().clone(),
            basis: form.basis(),
            overwritten: r.overlap,
            dropped: r.dropped,
        };
        (form, true, Some(rebased))
    } else {
        let mut cur = cur;
        if let Some(v) = p.values {
            cur.set_values(v);
        }
        (cur, false, None)
    };
    let mut notices = Vec::new();
    let mut once = None;
    // The new format's rules (a repeat needs a date, a start comes before its due, a dependent
    // alert needs its due) are the editor's: ask it before the client submits.
    let now = shared.clock.now();
    let check = |op: &Op| check_with_notices(snap, op, now).map_err(|why| why.0);
    let write = form
        .save(today, &snap.config.work_days)
        .and_then(|op| match due_save(snap, op) {
            DueSave::Nothing => Err(NO_CHANGES.to_string()),
            DueSave::Write(op) => Ok((check(&op)?, op)),
            DueSave::Ask {
                once: this_one,
                series,
            } => match check(&series) {
                Ok(notes) => {
                    once = Some(OnceSave {
                        notices: check(&this_one).unwrap_or_default(),
                        op: this_one,
                    });
                    Ok((notes, series))
                }
                // Only the series is refused: there is nothing left to ask.
                Err(why) => match check(&this_one) {
                    Ok(notes) => Ok((once_only(notes, &why), this_one)),
                    Err(_) => Err(why),
                },
            },
            DueSave::OnceOnly { op, why } => Ok((once_only(check(&op)?, &why), op)),
        });
    let (op, error) = match write {
        Ok((notes, op)) => {
            notices = notes;
            (Some(op), None)
        }
        Err(e) => {
            once = None;
            (None, Some(e))
        }
    };
    serde_json::to_value(TasksFormResult {
        epoch: shared.epoch.clone(),
        revision,
        form: form_state(&form, today, &snap.config.work_days),
        op,
        error,
        changed_since,
        rebased,
        notices,
        once,
    })
    .map_err(internal)
}
