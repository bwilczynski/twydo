//! Human-readable text for dates and alerts. Pure functions of their inputs.

use chrono::{DateTime, Datelike, Duration, Months, NaiveDate, Utc};
use chrono_tz::Tz;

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
    let (day, time) = day_and_time(d, now.timezone());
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
    with_time(text, time)
}

/// When something happened, by its date: `Today`, `Yesterday`, else `Mon 2 Nov`, with the year
/// when it is not `now`'s. Timed values (in `now`'s zone) append ` HH:MM`.
pub fn past_date(d: &IcalDateTime, now: DateTime<Tz>) -> String {
    let (day, time) = day_and_time(d, now.timezone());
    let text = match (now.date_naive() - day).num_days() {
        0 => "Today".to_string(),
        1 => "Yesterday".to_string(),
        _ if day.year() == now.year() => day.format("%a %-d %b").to_string(),
        _ => day.format("%a %-d %b %Y").to_string(),
    };
    with_time(text, time)
}

/// The date of an occurrence, by its day: `Tue 5 Jan`, with the year when it is 11 months or more
/// from `now`. Timed values (in `now`'s zone) append ` HH:MM`.
pub fn next_date(d: &IcalDateTime, now: DateTime<Tz>) -> String {
    let (day, time) = day_and_time(d, now.timezone());
    let (from, to) = (day.min(now.date_naive()), day.max(now.date_naive()));
    let near = from
        .checked_add_months(Months::new(11))
        .is_some_and(|end| to < end);
    let text = if near {
        day.format("%a %-d %b").to_string()
    } else {
        day.format("%a %-d %b %Y").to_string()
    };
    with_time(text, time)
}

/// The day of `d` in `tz`, and its `HH:MM` when it has a time.
fn day_and_time(d: &IcalDateTime, tz: Tz) -> (NaiveDate, Option<String>) {
    match d.resolve(tz).0 {
        Resolved::Date(day) => (day, None),
        Resolved::Instant(t) => {
            // A value with its own TZID stays in that zone; date and time are `tz`'s.
            let t = t.with_timezone(&tz);
            (t.date_naive(), Some(t.format("%H:%M").to_string()))
        }
    }
}

fn with_time(day: String, time: Option<String>) -> String {
    match time {
        Some(t) => format!("{day} {t}"),
        None => day,
    }
}

/// One alert in words: `15 min before due`, `at start`, `at 09:00 6 Nov` (absolute, in `tz`).
/// Relative alerts use the anchor selected by [`Task::alert_anchor`].
pub fn describe_alarm(a: &Alarm, task: &Task, tz: Tz) -> String {
    match &a.trigger {
        Trigger::Absolute(t) => t.with_timezone(&tz).format("at %H:%M %-d %b").to_string(),
        Trigger::Relative {
            offset,
            related_end,
        } => {
            let due = matches!(
                (*related_end, task.alert_anchor(*related_end)),
                (true, Some((_, Fallback::Named))) | (false, Some((_, Fallback::ToDue)))
            );
            let anchor = if due { "due" } else { "start" };
            if offset.is_zero() {
                return format!("at {anchor}");
            }
            let dir = if *offset < Duration::zero() {
                "before"
            } else {
                "after"
            };
            let text = nominal_span(a.days.abs(), offset.abs());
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
