//! Task model: VTODO components interpreted as Twydo tasks.

pub mod alert;
pub mod own;
pub mod repeat;
pub mod task;

pub use alert::{AlertOffset, CustomAlert};
pub use own::tasks_from_calendar;
pub use task::{Alarm, Fallback, Status, Task, Trigger};

pub fn read_tasks(
    cal: &crate::ical::Calendar,
    collection: &str,
    path: &std::path::Path,
    _format: crate::config::StorageFormat,
) -> Vec<Task> {
    tasks_from_calendar(cal, collection, path)
}
