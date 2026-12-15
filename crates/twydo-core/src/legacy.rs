//! Everything the importer needs from the 2Do format. Plan 5 moves the code behind these names
//! into this module; only the importer may use it.

use std::io;
use std::path::Path;

use chrono_tz::Tz;

use crate::config::{Config, StorageFormat};
use crate::model::{Task, TaskKind};
use crate::vdir::{self, LoadReport};
use crate::views::Snapshot;

pub use crate::edit::complete::{complete_recurring, next_due};
pub use crate::model::alert::is_auto_alarm;
pub use crate::model::meta::{MetaFormat, Metadata, parse_metadata, start_is_malformed};
pub use crate::model::repeat::{End, Freq, RRule, parse_rrule};
pub use crate::model::task::{Trigger, tasks_from_calendar};

/// Loads a directory of lists as 2Do-format tasks.
pub fn load(dir: &Path, tz: Tz) -> io::Result<LoadReport> {
    vdir::load_as(dir, StorageFormat::Legacy, tz)
}

/// A view snapshot of `report`, with `cfg` forced to the legacy format.
pub fn snapshot(report: LoadReport, mut cfg: Config) -> Snapshot {
    cfg.storage.format = StorageFormat::Legacy;
    Snapshot::new(report, cfg)
}

/// The JSON `RUID` of a task's 2Do metadata: `None` when absent, empty or unreadable.
pub fn series_id(t: &Task) -> Option<String> {
    let meta = crate::gate::json_meta(t)?;
    meta.get_str("RUID")
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

/// The task's position among its siblings.
pub fn display_order(t: &Task) -> i64 {
    t.meta.display_order()
}

/// Whether the task is a checklist.
pub fn is_checklist(t: &Task) -> bool {
    t.kind == TaskKind::Checklist
}

/// Whether a relative alert of `t` counts from its start under the legacy rules.
pub fn alert_counts_from_start(t: &Task, related_end: bool) -> bool {
    t.alert_counts_from_start(related_end)
}
