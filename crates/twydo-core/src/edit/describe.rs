//! The words for a write: the title of the task an operation touches and the success message.
//! Pure: reads the snapshot and the planned entry, does no I/O.

use chrono::{DateTime, Utc};

use crate::edit::{BulkChange, Op};
use crate::format::next_date;
use crate::ical;
use crate::ical::value::IcalDateTime;
use crate::model::Status;
use crate::model::own::tasks_from_calendar;
use crate::own::{cloned_subtasks, skips};
use crate::store::journal::{BulkDone, Entry};
use crate::views::Snapshot;

/// The title of the task an operation writes, as it is before the write.
pub fn op_title(snap: &Snapshot, op: &Op) -> String {
    let uid = match op {
        Op::Create(t) | Op::CreateAt { task: t, .. } => return t.summary.trim().to_string(),
        Op::Bulk { uids, .. } => return tasks_title(uids.len()),
        Op::Edit { uid, .. }
        | Op::Save { uid, .. }
        | Op::Complete { uid }
        | Op::CompleteCancelRest { uid }
        | Op::Cancel { uid }
        | Op::Reopen { uid }
        | Op::Clone { uid }
        | Op::Reparent { uid, .. }
        | Op::Move { uid, .. }
        | Op::Delete { uid }
        | Op::Reorder { uid, .. } => uid,
    };
    snap.find(uid)
        .map_or_else(|| uid.clone(), |i| snap.tasks[i].summary.clone())
}

/// What stands for the title of `n` tasks changed together.
pub fn tasks_title(n: usize) -> String {
    format!("{n} {}", if n == 1 { "task" } else { "tasks" })
}

/// What a change to several tasks says: first what it left out, as the end can be cut off.
fn bulk_message(snap: &Snapshot, change: &BulkChange, done: &BulkDone) -> String {
    let n = done.changed;
    let did = match change {
        BulkChange::MoveTo(to) => format!("moved {n} to {}", list_title(snap, to)),
        BulkChange::Under(p) => {
            let title = snap.find(p).map_or(p, |i| &snap.tasks[i].summary);
            format!("moved {n} under \"{title}\"")
        }
        BulkChange::Tags { .. } => format!("changed tags on {}", tasks_title(n)),
    };
    let same = (done.unchanged > 0).then(|| match change {
        BulkChange::Tags { .. } => format!("{} unchanged", done.unchanged),
        _ => format!("{} already there", done.unchanged),
    });
    let parts: Vec<String> = done
        .skipped_text()
        .into_iter()
        .chain([did])
        .chain(same)
        .collect();
    format!("{} · u undo", parts.join(", "))
}

fn list_title(snap: &Snapshot, id: &str) -> String {
    snap.collections
        .iter()
        .find(|c| c.id == id)
        .and_then(|c| c.display_name.clone())
        .unwrap_or_else(|| id.to_string())
}

/// How many children an operation writes with the task, from the snapshot before the write.
fn family_size(snap: &Snapshot, op: &Op, now: DateTime<Utc>) -> usize {
    if let Op::Clone { uid } = op {
        return cloned_subtasks(snap, uid);
    }
    let (Op::Complete { uid }
    | Op::CompleteCancelRest { uid }
    | Op::Cancel { uid }
    | Op::Reopen { uid }
    | Op::Move { uid, .. }
    | Op::Delete { uid }) = op
    else {
        return 0;
    };
    let Some(idx) = snap.find(uid) else { return 0 };
    let kids = snap.children(idx);
    // Copies stay as they are when their parent is closed or reopened.
    let own = || {
        let own = kids.iter().map(|&c| &snap.tasks[c]);
        own.filter(|t| t.copy_of.is_none())
    };
    match op {
        // All its subtasks move on with it.
        Op::Complete { .. } | Op::Cancel { .. } if skips(snap, uid, now) => own().count(),
        // Of the others only the open ones are closed.
        Op::Complete { .. } | Op::CompleteCancelRest { .. } | Op::Cancel { .. } => {
            own().filter(|t| t.status == Status::Open).count()
        }
        Op::Reopen { .. } => own().filter(|t| t.status == snap.tasks[idx].status).count(),
        _ => kids.len(),
    }
}

/// The date the task `uid` has once `written` is on disk: its due, else its start.
fn written_date(snap: &Snapshot, uid: &str, written: &Entry) -> Option<IcalDateTime> {
    let t = &snap.tasks[snap.find(uid)?];
    let w = written.writes.iter().find(|w| t.path.ends_with(&w.path))?;
    let cal = ical::parse(w.after.as_ref()?.as_bytes()).ok()?;
    let task = tasks_from_calendar(&cal, &t.collection, &t.path).pop()?;
    task.due.or(task.start)
}

/// What closing a repeating task says: how it ended, the task, and the next occurrence as
/// `written` has it. `None` for any other operation, or a task that does not repeat.
///
/// The TUI shortens the title to keep the rest: it relies on the quotes and on what follows.
fn repeat_message(snap: &Snapshot, op: &Op, written: &Entry, now: DateTime<Utc>) -> Option<String> {
    let (Op::Complete { uid } | Op::CompleteCancelRest { uid } | Op::Cancel { uid }) = op else {
        return None;
    };
    snap.tasks[snap.find(uid)?].rrule.as_ref()?;
    let goes_on = skips(snap, uid, now);
    let how = match op {
        Op::Cancel { .. } if goes_on => "Skipped",
        Op::Cancel { .. } => "Cancelled",
        _ => "Done",
    };
    let n = family_size(snap, op, now);
    let items = if n == 1 { "item" } else { "items" };
    let family = match op {
        _ if n == 0 => String::new(),
        Op::CompleteCancelRest { .. } => format!(", {n} {items} cancelled"),
        _ => format!(" and {n} {items}"),
    };
    let then = if goes_on {
        let next = written_date(snap, uid, written);
        next.map_or_else(String::new, |d| {
            format!(" · Next {}", next_date(&d, now.with_timezone(&snap.tz())))
        })
    } else {
        " · Series ended".into()
    };
    let title = op_title(snap, op);
    Some(format!("{how} · \"{title}\"{family}{then} · u undo"))
}

/// What a write of `op` says when it went well. `written` is its planned entry; `now` tells
/// whether a repeating task has another occurrence to go to.
pub fn success_message(snap: &Snapshot, op: &Op, written: &Entry, now: DateTime<Utc>) -> String {
    if let Some(said) = repeat_message(snap, op, written, now) {
        return said;
    }
    if let (Op::Bulk { change, .. }, Some(done)) = (op, &written.bulk) {
        return bulk_message(snap, change, done);
    }
    let n = family_size(snap, op, now);
    let title = op_title(snap, op);
    let items = if n == 1 { "item" } else { "items" };
    let with = |verb: &str| {
        if n > 0 {
            format!("{verb}: \"{title}\" and {n} {items}")
        } else {
            verb.to_string()
        }
    };
    match op {
        Op::Complete { .. } => with("done"),
        Op::CompleteCancelRest { .. } if n > 0 => {
            format!("done: \"{title}\", {n} {items} cancelled")
        }
        Op::CompleteCancelRest { .. } => with("done"),
        Op::Cancel { .. } => with("cancelled"),
        Op::Reopen { .. } => with("reopened"),
        Op::Clone { .. } => format!("{} · u to undo", with("cloned")),
        Op::Delete { .. } if n > 0 => format!("deleted \"{title}\" and {n} {items} · u to undo"),
        Op::Delete { .. } => "deleted · u to undo".into(),
        Op::Edit { .. } | Op::Save { .. } | Op::Bulk { .. } => "saved".into(),
        Op::Create(_) | Op::CreateAt { .. } => "added".into(),
        Op::Reorder { .. } => "reordered · u to undo".into(),
        Op::Reparent { .. } => "relocated · u to undo".into(),
        Op::Move { to, .. } => {
            let name = list_title(snap, to);
            if n > 0 {
                format!("moved \"{title}\" and {n} {items} to {name}")
            } else {
                format!("moved to {name}")
            }
        }
    }
}
