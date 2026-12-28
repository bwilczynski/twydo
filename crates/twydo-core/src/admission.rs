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
    admit(snap, &e)?;
    Ok(notices)
}

/// The member admission of [`check`] over effects already computed (the edit form asks the
/// editor for them and must not accept what the gate would refuse).
pub fn admit(snap: &Snapshot, e: &Effects) -> Result<(), Blocked> {
    // The originals a clone reads must be sound too: what is copied is all of a task.
    for m in e.changed.iter().chain(&e.cloned) {
        match &snap.tasks[m.idx].blocked {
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
