//! The state of a subtask that decides what an operation on its parent does with it.

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::model::{Status, Task};

/// How a subtask counts in an operation on its parent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Standing {
    Open,
    Completed,
    /// Completed with an `RRULE`: a series that ended in place.
    Ended,
    Cancelled,
    /// A copy that a repeating task left behind.
    Copy,
}

impl Standing {
    pub fn of(t: &Task) -> Standing {
        match t.status {
            _ if t.copy_of.is_some() => Standing::Copy,
            Status::Open => Standing::Open,
            Status::Cancelled => Standing::Cancelled,
            Status::Completed if t.rrule.is_some() => Standing::Ended,
            Status::Completed => Standing::Completed,
        }
    }

    /// The standing in a file as it is now, as the loader reads it; `None` when it holds no
    /// task that can be read.
    fn read(bytes: &[u8]) -> Option<Standing> {
        let cal = crate::ical::parse(bytes).ok()?;
        let tasks = crate::model::own::tasks_from_calendar(&cal, "", Path::new(""));
        tasks.first().map(Standing::of)
    }
}

/// A subtask's vdir-relative path and its standing when the operation was planned.
pub type Planned = (String, Standing);

/// The first of `planned` whose file now stands otherwise. A
/// file that is gone cannot be left behind by the operation, so it does not count.
pub fn moved(
    planned: &[Planned],
    read: impl Fn(&str) -> std::io::Result<Option<Vec<u8>>>,
) -> std::io::Result<Option<&Path>> {
    for (rel, was) in planned {
        if let Some(bytes) = read(rel)?
            && Standing::read(&bytes) != Some(*was)
        {
            return Ok(Some(Path::new(rel)));
        }
    }
    Ok(None)
}
