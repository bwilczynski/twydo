//! The importer’s private reader and behavioral reference for 2Do resources.

mod meta;
mod reader;
mod recurrence;
mod reminders;
mod views;

pub(in crate::import) use meta::{parse_metadata, start_is_malformed};
pub(in crate::import) use reader::{Task, is_auto_alarm, tasks_from_calendar};
pub(in crate::import) use recurrence::{complete_recurring, next_due};
pub(in crate::import) use reminders::{digest_members, eligible, timed};
pub(in crate::import) use views::{LoadReport, Snapshot, compare_items, view_members};

pub(in crate::import) use crate::model::Trigger;
pub(in crate::import) use crate::model::repeat::{End, Freq, RRule};
pub(in crate::import) use rrule::parse_rrule;

mod rrule;
