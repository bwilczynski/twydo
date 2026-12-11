//! Conversion of one classified resource to the new format.

use chrono_tz::Tz;

use crate::ical::value::IcalDateTime;
use crate::model::Task;

/// What conversion does with a task's start (the design's section 4 table).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StartOutcome {
    /// The start is written as it is.
    Keep,
    /// The start is rewritten to this value, with the note to record (if any).
    Write(IcalDateTime, Option<String>),
    /// The start is dropped; `was` describes what it was.
    Drop { was: String },
    /// The start cannot be written in the due's form: the resource stays read-only.
    Unrepresentable(String),
}

/// The fate of `t`'s start; `raw_dtstart` is the `DTSTART` as written in the file.
pub(crate) fn start_outcome(
    _t: &Task,
    _raw_dtstart: Option<&IcalDateTime>,
    _tz: Tz,
) -> StartOutcome {
    StartOutcome::Keep // Task 3
}
