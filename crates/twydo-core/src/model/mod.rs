//! Task model: VTODO components interpreted as Twydo tasks.

pub mod alert;
pub mod meta;
pub mod meta_edit;
pub mod own;
pub mod repeat;
pub mod task;

pub use alert::{AlertOffset, CustomAlert, custom_alert};
pub use meta::{MetaFormat, Metadata, parse_metadata};
pub use task::{Alarm, Fallback, Status, Task, TaskKind, Trigger, tasks_from_calendar};

/// Reads the tasks of one calendar resource in the given storage format.
pub fn read_tasks(
    cal: &crate::ical::Calendar,
    collection: &str,
    path: &std::path::Path,
    format: crate::config::StorageFormat,
) -> Vec<Task> {
    match format {
        crate::config::StorageFormat::Legacy => tasks_from_calendar(cal, collection, path),
        crate::config::StorageFormat::New => own::tasks_from_calendar(cal, collection, path),
    }
}
