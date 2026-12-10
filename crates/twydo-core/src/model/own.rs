//! Twydo's own storage format. Temporary stub until the reader lands.

use std::path::Path;

use crate::ical::Calendar;
use crate::model::Task;

/// Temporary: the legacy reading, blocked.
pub fn tasks_from_calendar(cal: &Calendar, collection: &str, path: &Path) -> Vec<Task> {
    let mut tasks = super::tasks_from_calendar(cal, collection, path);
    for t in &mut tasks {
        t.blocked = Some("new format not implemented".into());
    }
    tasks
}

/// Cross-file checks of the new format; a no-op for now.
pub fn classify(_tasks: &mut [Task]) {}
