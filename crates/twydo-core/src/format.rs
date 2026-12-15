//! Human-readable text for dates and alerts. Pure functions of their inputs.

use chrono::{DateTime, Datelike, Duration, Utc};
use chrono_tz::Tz;

use crate::config::StorageFormat;
use crate::ical::value::{IcalDateTime, Resolved};
use crate::model::{Alarm, Fallback, Task, Trigger};

/// Whether a start is still ahead at `now`: a later day for a date, a later moment for a time.
pub fn start_ahead(d: &IcalDateTime, now: DateTime<Tz>) -> bool {
    match d.resolve(now.timezone()).0 {
        Resolved::Date(day) => day > now.date_naive(),
        Resolved::Instant(i) => i > now.with_timezone(&Utc),
    }
}

/// A due/start value relative to `now`: `7 days ago`, `Yesterday`, `Today`, `Tomorrow`, a weekday
/// abbreviation for 2-6 days ahead, `6 Nov` within `now`'s year, else `6 Nov 2027`. Timed values
/// (in `now`'s zone) append ` HH:MM`.
pub fn relative_date(d: &IcalDateTime, now: DateTime<Tz>) -> String {
    let (day, time) = match d.resolve(now.timezone()).0 {
        Resolved::Date(day) => (day, None),
        Resolved::Instant(t) => {
            // A value with its own TZID stays in that zone; date and time are `now`'s.
            let t = t.with_timezone(&now.timezone());
            (t.date_naive(), Some(t.format("%H:%M").to_string()))
        }
    };
    let days = (day - now.date_naive()).num_days();
    let text = match days {
        i64::MIN..=-2 => format!("{} days ago", -days),
        -1 => "Yesterday".to_string(),
        0 => "Today".to_string(),
        1 => "Tomorrow".to_string(),
        2..=6 => day.format("%a").to_string(),
        _ if day.year() == now.year() => day.format("%-d %b").to_string(),
        _ => day.format("%-d %b %Y").to_string(),
    };
    match time {
        Some(t) => format!("{text} {t}"),
        None => text,
    }
}

/// One alert in words: `15 min before due`, `at start`, `at 09:00 6 Nov` (absolute, in `tz`).
/// A relative alert is anchored to the end (due) when marked so, or when the task has no start;
/// otherwise to the start.
pub fn describe_alarm(a: &Alarm, task: &Task, tz: Tz) -> String {
    describe_alarm_in(a, task, tz, StorageFormat::Legacy)
}

/// [`describe_alarm`] for a task in `format`; the new format names the anchor it actually
/// counts from (see [`Task::alert_anchor_in`]).
pub fn describe_alarm_in(a: &Alarm, task: &Task, tz: Tz, format: StorageFormat) -> String {
    match &a.trigger {
        Trigger::Absolute(t) => t.with_timezone(&tz).format("at %H:%M %-d %b").to_string(),
        Trigger::Relative {
            offset,
            related_end,
        } => {
            let due = match format {
                StorageFormat::Legacy => task.alert_anchor(*related_end) == task.due.as_ref(),
                StorageFormat::New => {
                    matches!(
                        (*related_end, task.alert_anchor_in(true, format)),
                        (true, Some((_, Fallback::Named)))
                    ) || matches!(
                        (*related_end, task.alert_anchor_in(false, format)),
                        (false, Some((_, Fallback::ToDue)))
                    )
                }
            };
            let anchor = if due { "due" } else { "start" };
            if offset.is_zero() {
                return format!("at {anchor}");
            }
            let dir = if *offset < Duration::zero() {
                "before"
            } else {
                "after"
            };
            let text = match format {
                StorageFormat::Legacy => span(offset.abs()),
                // The nominal days and the elapsed remainder differ across a DST change:
                // `-P1D` and `-PT24H` are not the same alert.
                StorageFormat::New => nominal_span(a.days.abs(), offset.abs()),
            };
            format!("{text} {dir} {anchor}")
        }
    }
}

/// A new-format span: the stored nominal days, then the elapsed remainder in hours or minutes
/// (never folded into days). Without nominal days it reads as the elapsed time alone.
fn nominal_span(days: i64, total: Duration) -> String {
    let rest = Duration::try_days(days)
        .and_then(|d| total.checked_sub(&d))
        .filter(|r| *r >= Duration::zero())
        .unwrap_or(total);
    let days = if rest == total { 0 } else { days };
    let mins = rest.num_minutes();
    let elapsed = if mins == 0 {
        None
    } else if mins % 60 == 0 {
        Some(format!("{} h", mins / 60))
    } else {
        Some(format!("{mins} min"))
    };
    match (days, elapsed) {
        (0, Some(e)) => e,
        (d, None) => format!("{d} d"),
        (d, Some(e)) => format!("{d} d {e}"),
    }
}

/// The largest unit that divides the duration exactly: days, hours, else minutes.
fn span(d: Duration) -> String {
    let mins = d.num_minutes();
    if mins != 0 && mins % 1440 == 0 {
        format!("{} d", mins / 1440)
    } else if mins != 0 && mins % 60 == 0 {
        format!("{} h", mins / 60)
    } else {
        format!("{mins} min")
    }
}
