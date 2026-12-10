//! Admission on the new format (design section 10).
//!
//! [`crate::own::effects`] says which resources an operation writes and refuses the target's
//! own defects. This adds the family members: a read-only member in the way refuses the whole
//! operation, naming it, before anything is written.

use chrono::{DateTime, Utc};

use crate::edit::Op;
use crate::own::{Member, Role, effects};
use crate::views::Snapshot;

use super::Blocked;

/// What the new format refuses to plan yet. The one place an operation is lifted, so the
/// check and the planner cannot disagree. Every operation is planned now; the function stays
/// as the single fence for whatever is added next.
pub(crate) fn not_yet(_op: &Op) -> Result<(), Blocked> {
    Ok(())
}

/// Allow `op` on the new format or say why not.
pub fn check(snap: &Snapshot, op: &Op, now: DateTime<Utc>) -> Result<(), Blocked> {
    let e = effects(snap, op, now)?;
    let travels = matches!(
        op,
        Op::Move { .. } | Op::Delete { .. } | Op::Save { to: Some(_), .. }
    );
    let mut lone: Option<Vec<Option<String>>> = None;
    for (n, m) in e.changed.iter().enumerate() {
        let Some(why) = &snap.tasks[m.idx].blocked else {
            continue;
        };
        if n == 0 && m.role == Role::Target {
            return Err(Blocked(why.clone()));
        }
        // Only a cancelled subtask goes along with its parent, and only when that is its
        // sole defect.
        if travels && m.role == Role::CancelledSub {
            let rest = lone.get_or_insert_with(|| without_cancelled(snap));
            if rest[m.idx].is_none() {
                continue;
            }
            return Err(read_only(snap, m, rest[m.idx].as_deref().unwrap_or(why)));
        }
        return Err(read_only(snap, m, why));
    }
    not_yet(op)
}

fn read_only(snap: &Snapshot, m: &Member, why: &str) -> Blocked {
    Blocked(format!(
        "subtask \"{}\" is read-only: {why}",
        snap.tasks[m.idx].summary
    ))
}

/// Every task's reason with the status reason left out.
fn without_cancelled(snap: &Snapshot) -> Vec<Option<String>> {
    let mut tasks = snap.tasks.clone();
    crate::model::own::classify_ignoring_cancelled(&mut tasks, snap.sources(), snap.tz());
    tasks.into_iter().map(|t| t.blocked).collect()
}
