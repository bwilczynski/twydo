//! What saving a changed due writes: a repeating task's due can move for this occurrence only
//! ([`Change::DueOnce`]) or take the series with it ([`Change::Due`]).

use crate::edit::own::{frame_date, reconcile_start, recur_err, to_ical_due};
use crate::edit::{Change, Op};
use crate::model::Task;
use crate::model::repeat::RRule;
use crate::recur::{self, DayEdit, parse_strict};
use crate::views::Snapshot;

/// How to save an operation that may change a due.
#[derive(Debug, Clone, PartialEq, Eq)]
#[allow(clippy::large_enum_variant)]
pub enum DueSave {
    /// Nothing is left to write.
    Nothing,
    /// Write this; there is nothing to ask.
    Write(Op),
    /// Ask "Only this one" (`once`) or "This and future" (`series`).
    Ask { once: Op, series: Op },
    /// The series cannot take the new due (`why`), so only this occurrence moves.
    OnceOnly { op: Op, why: String },
}

/// Decide how to save `op`, a [`Op::Save`] or [`Op::Edit`] with a [`Change::Due`]; anything
/// else is written as it is. A due that would be written as it already stands is left out.
///
/// It reads the tasks' fields only, so that a client holding no file bytes decides as the daemon
/// does; whether a write is admitted is checked where it is written.
pub fn due_save(snap: &Snapshot, op: Op) -> DueSave {
    let (uid, changes, moves) = match &op {
        Op::Save { uid, changes, to } => (uid, changes, to.is_some()),
        Op::Edit { uid, changes } => (uid, changes, false),
        _ => return DueSave::Write(op),
    };
    let Some(task) = snap.find(uid).map(|i| &snap.tasks[i]) else {
        return DueSave::Write(op);
    };
    // A read-only task takes no write: the op goes through, so that its refusal shows.
    if task.blocked.is_some() {
        return DueSave::Write(op);
    }
    let Some((at, due)) = changes.iter().enumerate().find_map(|(n, c)| match c {
        Change::Due(Some(d)) => Some((n, *d)),
        _ => None,
    }) else {
        return DueSave::Write(op);
    };
    let old = task.series_due.as_ref().or(task.due.as_ref());
    // A due the editor cannot write goes through, so that its refusal shows.
    let Ok(new) = to_ical_due(due, task.due.as_ref(), old, snap.tz()) else {
        return DueSave::Write(op);
    };
    if task.due.as_ref() == Some(&new) {
        if changes.len() == 1 && !moves {
            return DueSave::Nothing;
        }
        return DueSave::Write(edit_changes(op, |c| {
            c.remove(at);
        }));
    }
    // A new rule is set for the new due; it cannot go with a one-off change.
    if changes.iter().any(|c| matches!(c, Change::Repeat(_))) {
        return DueSave::Write(op);
    }
    let once = edit_changes(op.clone(), |c| c[at] = Change::DueOnce(due));
    if task.series_due.as_ref() == Some(&new) {
        return DueSave::Write(once);
    }
    let Some(rule) = movable_rule(task) else {
        return DueSave::Write(op);
    };
    // A start the new due cannot go with is refused either way: the write says so. A start
    // changed in the same save is not the one the task has.
    if !changes.iter().any(|c| matches!(c, Change::Start(_)))
        && let Some(start) = &task.start
        && reconcile_start(start, &new, snap.tz(), &mut Vec::new()).is_err()
    {
        return DueSave::Write(op);
    }
    let day = frame_date(&new);
    match recur::with_day(&rule, day, task.from_completion, DayEdit::DueEdited) {
        Ok(_) => DueSave::Ask { once, series: op },
        Err(e) => DueSave::OnceOnly {
            op: once,
            why: recur_err(e).to_string(),
        },
    }
}

/// The rule of a task whose current occurrence can move on its own: a writable task with a due
/// and a supported rule. A plain "after done" repeat has no series date to keep.
pub fn movable_rule(task: &Task) -> Option<RRule> {
    if task.blocked.is_some() || task.due.is_none() {
        return None;
    }
    let rule = parse_strict(task.rrule.as_deref()?).ok()?;
    (!recur::plain_after_done(&rule, task.from_completion)).then_some(rule)
}

/// `op` with its changes edited; only [`Op::Save`] and [`Op::Edit`] have any.
fn edit_changes(mut op: Op, f: impl FnOnce(&mut Vec<Change>)) -> Op {
    if let Op::Save { changes, .. } | Op::Edit { changes, .. } = &mut op {
        f(changes);
    }
    op
}
