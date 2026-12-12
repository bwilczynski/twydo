//! In-memory projection of the next occurrence under the legacy rules.

use crate::edit::complete::rule_text;
use crate::ical::value::{IcalDateTime, parse_date_time};
use crate::ical::{Calendar, Component};
use crate::model::{
    Status,
    repeat::{End, Freq, RRule},
};
use chrono::{DateTime, Datelike, Days, Months, NaiveDate, Weekday};

use super::meta::wrapped_json_object;
use super::{Task, parse_rrule};

const FROM_DUE: i64 = 1;
const FROM_COMPLETION: i64 = 2;

fn unsupported(reason: impl Into<String>) -> String {
    reason.into()
}

/// The repeat shapes the legacy completion accepts.
enum Step {
    /// `FREQ=DAILY` (N days) and plain `FREQ=WEEKLY` (7N days).
    Days(u64),
    /// Plain `FREQ=MONTHLY` (N months) and `FREQ=YEARLY` (12N months).
    Months(u32),
    /// `FREQ=WEEKLY;BYDAY=<set>`, 2Do's weekday bitmask (no interval).
    Weekdays(Vec<Weekday>),
    /// `FREQ=MONTHLY;BYDAY=<n><day>`, n 1..=5 or -1 (last).
    NthWeekday(i8, Weekday),
}

fn step_of(rule: &RRule) -> Result<Step, String> {
    let plain = rule.by_month_day.is_empty()
        && rule.by_month.is_empty()
        && rule.by_set_pos.is_empty()
        && rule.unknown.is_empty()
        && rule.interval >= 1;
    let n = rule.interval;
    let step = match (rule.freq, rule.by_day.as_slice()) {
        _ if !plain => None,
        (Freq::Daily, []) => Some(Step::Days(u64::from(n))),
        (Freq::Weekly, []) => Some(Step::Days(u64::from(n) * 7)),
        (Freq::Weekly, days) if n == 1 && days.iter().all(|(o, _)| o.is_none()) => {
            Some(Step::Weekdays(days.iter().map(|(_, w)| *w).collect()))
        }
        (Freq::Monthly, []) => Some(Step::Months(n)),
        (Freq::Monthly, [(Some(o), w)]) if n == 1 && matches!(o, 1..=5 | -1) => {
            Some(Step::NthWeekday(*o, *w))
        }
        (Freq::Yearly, []) => n.checked_mul(12).map(Step::Months),
        _ => None,
    };
    step.ok_or_else(|| {
        unsupported(format!(
            "repeat rule shape not verified: {}",
            rule_text(rule)
        ))
    })
}

/// The `n`th (`-1` = last) `w` of the month.
fn nth_weekday(year: i32, month: u32, n: i8, w: Weekday) -> Option<NaiveDate> {
    if n > 0 {
        return NaiveDate::from_weekday_of_month_opt(year, month, w, n.unsigned_abs());
    }
    let first = NaiveDate::from_ymd_opt(year, month, 1)?;
    let last = first.checked_add_months(Months::new(1))?.pred_opt()?;
    let back = (7 + last.weekday().num_days_from_monday() - w.num_days_from_monday()) % 7;
    last.checked_sub_days(Days::new(u64::from(back)))
}

/// The first `n`th `w` of a month after `base`. A month without one (a 5th Tuesday) is
/// skipped, as RFC 5545 does.
fn nth_weekday_after(base: NaiveDate, n: i8, w: Weekday) -> Option<NaiveDate> {
    let mut month = base.with_day(1)?;
    for _ in 0..24 {
        if let Some(d) = nth_weekday(month.year(), month.month(), n, w)
            && d > base
        {
            return Some(d);
        }
        month = month.checked_add_months(Months::new(1))?;
    }
    None
}

/// The date part of an `UNTIL`.
fn until_date(u: &IcalDateTime) -> NaiveDate {
    match u {
        IcalDateTime::Date(d) => *d,
        IcalDateTime::Floating(n) => n.date(),
        IcalDateTime::Utc(t) => t.date_naive(),
        IcalDateTime::Zoned { local, .. } => local.date(),
    }
}

/// The next due date of a repeat whose current due date is `due`. `from` is the day a
/// from-completion rule counts from: the completion day, whatever the task's start date
/// (session C, `FS`: due Dec 7 with start Dec 20, completed Nov 4 -> Dec 4); `None` counts
/// from `due`.
/// `Ok(None)`: the rule has ended (`COUNT=1`, or the next date is after `UNTIL`), so
/// completing finishes the series.
///
/// Stateless, from the one date given (2Do keeps no other day): every N days or weeks; a
/// weekday set's next day in the set; every N calendar months or years, a day the shorter
/// month lacks becoming its last day (Jan 31 -> Feb 28, Feb 29 -> Feb 28; then the 28th);
/// the Nth or last weekday of the next month that has one.
pub fn next_due(
    due: NaiveDate,
    rule: &RRule,
    from: Option<NaiveDate>,
) -> Result<Option<NaiveDate>, String> {
    let step = step_of(rule)?;
    let base = from.unwrap_or(due);
    let next = match step {
        Step::Days(n) => base.checked_add_days(Days::new(n)),
        Step::Months(n) => base.checked_add_months(Months::new(n)),
        Step::Weekdays(set) => (1..=7)
            .filter_map(|i| base.checked_add_days(Days::new(i)))
            .find(|d| set.contains(&d.weekday())),
        Step::NthWeekday(n, w) => nth_weekday_after(base, n, w),
    }
    .ok_or_else(|| unsupported("next due date is out of range"))?;
    let ended = match &rule.end {
        End::Never => false,
        End::Count(n) => *n <= 1,
        End::Until(u) => next > until_date(u),
    };
    Ok((!ended).then_some(next))
}

/// What Twydo wrote for "last" in the Nth-weekday class before session C showed the phone's
/// own 6 ([`super::repeat::LAST_ORDINAL`]); files written then still carry it.
const OLD_LAST_ORDINAL: i64 = -1;

/// Whether `rule` is the last-weekday-of-the-month shape (`BYDAY=-1<day>`).
fn is_last_weekday(rule: &RRule) -> bool {
    rule.freq == Freq::Monthly && matches!(rule.by_day.as_slice(), [(Some(-1), _)])
}

/// The JSON repeat fields must describe the same rule as `RRULE`: the codes Twydo and the
/// phone write for it ([`twodo_codes`]; for "last" in the Nth-weekday class also the -1 older
/// Twydo files carry), from the due date (1) or from completion (2), and the matching end: an `UNTIL`'s
/// day must be the UTC day of JSON `RecurrenceEndDate`. Returns whether the rule repeats
/// from completion.
fn check_repeat_meta(
    m: &serde_json::Map<String, serde_json::Value>,
    rule: &RRule,
) -> Result<bool, String> {
    let refuse = |key: &str, got: Option<i64>| {
        unsupported(format!(
            "2Do repeat metadata not verified for completion: {key} = {}",
            got.map_or("missing".to_string(), |v| v.to_string())
        ))
    };
    let get_i64 = |key| m.get(key).and_then(serde_json::Value::as_i64);
    let from = get_i64("RecurrenceFrom");
    let from_completion = match from {
        Some(FROM_DUE) => false,
        Some(FROM_COMPLETION) => true,
        _ => return Err(refuse("RecurrenceFrom", from)),
    };
    let (kind, value) = twodo_codes(rule);
    let kind_got = get_i64("RecurrenceType");
    if kind_got != Some(kind) {
        return Err(refuse("RecurrenceType", kind_got));
    }
    let value_got = get_i64("RecurrenceValue");
    let old_last = is_last_weekday(rule) && value_got == Some(OLD_LAST_ORDINAL);
    if value_got != Some(value) && !old_last {
        return Err(refuse("RecurrenceValue", value_got));
    }
    let end = get_i64("RecurrenceEndType");
    let end_ok = match &rule.end {
        End::Never => end.is_none_or(|t| t == 0),
        End::Count(n) => {
            end == Some(2) && get_i64("RecurrenceEndRepetitions") == Some(i64::from(*n))
        }
        End::Until(_) => end == Some(1),
    };
    if !end_ok {
        return Err(refuse("RecurrenceEndType", end));
    }
    if let End::Until(u) = &rule.end {
        let secs = get_i64("RecurrenceEndDate");
        let day = secs
            .and_then(|s| DateTime::from_timestamp(s, 0))
            .map(|t| t.date_naive());
        if day != Some(until_date(u)) {
            return Err(refuse("RecurrenceEndDate", secs));
        }
    }
    Ok(from_completion)
}

/// `raw` (an RRULE value) with its `COUNT` part set to `n`, every other part as written.
fn with_count(raw: &str, n: u32) -> String {
    raw.split(';')
        .map(|part| match part.split_once('=') {
            Some((k, _)) if k.trim().eq_ignore_ascii_case("COUNT") => format!("{k}={n}"),
            _ => part.to_string(),
        })
        .collect::<Vec<_>>()
        .join(";")
}

fn day_bit(w: Weekday) -> i64 {
    match w {
        Weekday::Sun => 1,
        Weekday::Sat => 2,
        Weekday::Fri => 4,
        Weekday::Thu => 8,
        Weekday::Wed => 16,
        Weekday::Tue => 32,
        Weekday::Mon => 64,
    }
}

const WEEKDAYS: [Weekday; 5] = [
    Weekday::Mon,
    Weekday::Tue,
    Weekday::Wed,
    Weekday::Thu,
    Weekday::Fri,
];
const WEEKEND: [Weekday; 2] = [Weekday::Sat, Weekday::Sun];

fn is_set(by_day: &[(Option<i8>, Weekday)], set: &[Weekday]) -> bool {
    by_day.len() == set.len() && set.iter().all(|w| by_day.iter().any(|(_, d)| d == w))
}

/// 2Do's `RecurrenceValue` for "last" in the Nth-weekday class (`0x104`-`0x10A`).
pub const LAST_ORDINAL: i64 = 6;

/// `(RecurrenceType, RecurrenceValue)` for `r`. A rule 2Do has no code for (such as a plain
/// `FREQ=MONTHLY` with `BYMONTHDAY=5`) falls back to its plain every-N-units code.
pub fn twodo_codes(r: &RRule) -> (i64, i64) {
    let interval = i64::from(r.interval);
    match r.freq {
        Freq::Daily => (0x100, interval),
        Freq::Weekly if r.by_day.is_empty() => (0x101, interval),
        Freq::Weekly => (r.by_day.iter().map(|(_, w)| day_bit(*w)).sum(), interval),
        Freq::Yearly => (0x103, interval),
        Freq::Monthly => {
            let pos = r.by_set_pos.first().map_or(-1, |p| i64::from(*p));
            if r.by_month_day == [-1] {
                (0x10B, interval)
            } else if let [(Some(n), w)] = r.by_day[..] {
                // "Last" is 6, the phone's own code (session A `R09`, session C `LF`).
                let n = if n == -1 { LAST_ORDINAL } else { i64::from(n) };
                (0x104 + i64::from(w.num_days_from_monday()), n)
            } else if is_set(&r.by_day, &WEEKDAYS) && !r.by_set_pos.is_empty() {
                (0x10C, pos)
            } else if is_set(&r.by_day, &WEEKEND) && !r.by_set_pos.is_empty() {
                (0x10D, pos)
            } else {
                (0x102, interval)
            }
        }
    }
}

fn has_own_dtstart(todo: &Component) -> bool {
    match (todo.prop("DTSTART"), todo.prop("DUE")) {
        (Some(s), Some(d)) => s.params != d.params || s.value != d.value,
        (Some(_), None) => true,
        (None, _) => false,
    }
}

pub(in crate::import) fn complete_recurring(
    cal: &Calendar,
    task: &Task,
    today: NaiveDate,
) -> Result<Option<Task>, String> {
    let mut todos = cal.root.children_named("VTODO");
    let todo = todos.next().ok_or("no VTODO")?;
    if todos.next().is_some() || todo.prop("RECURRENCE-ID").is_some() {
        return Err(unsupported("recurrence overrides are not supported"));
    }
    if task.uid.is_empty() {
        return Err(unsupported("task has no UID"));
    }
    if task.uid == "import-compare-copy" {
        return Err(unsupported("history copy needs a new UID"));
    }
    let raw = match todo.props_named("RRULE").collect::<Vec<_>>().as_slice() {
        [] => return Err(unsupported("task does not repeat")),
        [p] => {
            if task.projected_json.is_some() {
                task.rrule.as_deref().ok_or("task does not repeat")?
            } else {
                p.value.as_str()
            }
        }
        _ => return Err(unsupported("several RRULEs are not supported")),
    };
    if task.status != Status::Open {
        return Err(unsupported("only an open repeating task can be completed"));
    }
    let rule = parse_rrule(raw).map_err(|e| unsupported(format!("unreadable repeat rule: {e}")))?;
    let prop = todo
        .prop("DUE")
        .ok_or("completing a repeat without a due date is not verified")?;
    let parsed =
        parse_date_time(prop).map_err(|e| unsupported(format!("unreadable due date: {e}")))?;
    let due = task.due.as_ref().unwrap_or(&parsed);
    let date = match due {
        IcalDateTime::Date(d) => *d,
        IcalDateTime::Floating(t) => t.date(),
        _ => {
            return Err(unsupported(
                "completing a repeat with a zoned due time is not verified",
            ));
        }
    };
    step_of(&rule).map_err(|_| unsupported(format!("repeat rule shape not verified: {raw}")))?;
    let meta = task
        .projected_json
        .clone()
        .or_else(|| wrapped_json_object(&todo.prop("X-2DOAPP-METADATA")?.value))
        .ok_or("completing a repeat without 2Do JSON metadata is not verified")?;
    let from_completion = check_repeat_meta(&meta, &rule)?;
    if has_own_dtstart(todo) {
        return Err(unsupported(
            "completing a repeat with its own start (DTSTART) is not verified",
        ));
    }
    let start = match meta.get("StartDate").and_then(serde_json::Value::as_i64) {
        None => None,
        Some(secs) if secs <= 0 => {
            return Err(unsupported(
                "completing a repeat with an unusual start date is not verified",
            ));
        }
        Some(secs) => Some(
            DateTime::from_timestamp(secs, 0)
                .ok_or("2Do start date is out of range")?
                .naive_utc(),
        ),
    };
    let Some(next) = next_due(date, &rule, from_completion.then_some(today))? else {
        return Ok(None);
    };
    let mut live = task.clone();
    live.due = Some(match due {
        IcalDateTime::Floating(t) => IcalDateTime::Floating(next.and_time(t.time())),
        _ => IcalDateTime::Date(next),
    });
    let mut meta = meta;
    if let Some(start) = start {
        let shifted = start
            .checked_add_signed(next - date)
            .ok_or("next start date is out of range")?;
        let secs = shifted.and_utc().timestamp();
        if secs <= 0 {
            return Err(unsupported(
                "the next start would fall on or before 1970-01-01, which 2Do cannot store",
            ));
        }
        meta.insert("StartDate".into(), secs.into());
    }
    live.shift_start(next - date, todo.prop("DTSTART").is_some());
    meta.insert("RecurrenceValue".into(), twodo_codes(&rule).1.into());
    if let End::Count(n) = rule.end {
        live.rrule = Some(with_count(raw, n - 1));
        meta.insert("RecurrenceEndRepetitions".into(), (n - 1).into());
    }
    live.projected_json = Some(meta);
    Ok(Some(live))
}
