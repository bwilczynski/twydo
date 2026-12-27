//! Admission on the new format (design section 10).
//!
//! [`crate::own::effects`] says which resources an operation writes and refuses the target's
//! own defects. This adds the family members: a read-only member in the way refuses the whole
//! operation, naming it, before anything is written.

use chrono::{DateTime, Utc};

use crate::edit::Op;
use crate::own::{Effects, Member, Role, effects_with_notices};
use crate::views::Snapshot;

use std::fmt;
/// Why the gate refused an operation. `Display` is the reason.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Blocked(pub String);

impl fmt::Display for Blocked {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Blocked {}

/// Allow `op` on the new format or say why not.
pub fn check(snap: &Snapshot, op: &Op, now: DateTime<Utc>) -> Result<(), Blocked> {
    check_with_notices(snap, op, now).map(|_| ())
}

/// [`check`], with what the editor would write differently from what was asked.
pub fn check_with_notices(
    snap: &Snapshot,
    op: &Op,
    now: DateTime<Utc>,
) -> Result<Vec<String>, Blocked> {
    let (e, notices) = effects_with_notices(snap, op, now)?;
    admit(snap, op, &e)?;
    Ok(notices)
}

/// The member admission of [`check`] over effects already computed (the edit form asks the
/// editor for them and must not accept what the gate would refuse).
pub fn admit(snap: &Snapshot, op: &Op, e: &Effects) -> Result<(), Blocked> {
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
    // A clone only reads its originals, so being cancelled is no defect there.
    for m in &e.cloned {
        if snap.tasks[m.idx].blocked.is_none() {
            continue;
        }
        let rest = lone.get_or_insert_with(|| without_cancelled(snap));
        match &rest[m.idx] {
            Some(why) if m.role == Role::Target => return Err(Blocked(why.clone())),
            Some(why) => return Err(read_only(snap, m, why)),
            None => {}
        }
    }
    Ok(())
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
