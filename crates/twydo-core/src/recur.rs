//! The repeat-rule engine of the own data model: a closed list of supported rule shapes and the
//! next occurrence of each. Pure; every shape selects a known set of dates per period.

use chrono::{DateTime, Datelike, LocalResult, NaiveDate, Offset, TimeZone, Utc, Weekday};
use thiserror::Error;

use crate::ical::value::IcalDateTime;
use crate::model::repeat::{End, Freq, RRule, parse_parts};

#[derive(Debug, PartialEq, Eq, Error)]
pub enum RecurError {
    #[error("unsupported repeat rule: {0}")]
    Unsupported(String),
    #[error("the repeat rule never selects a date")]
    NeverHappens,
    #[error("the next occurrence is outside the supported date range")]
    OutOfRange,
}

/// How a monthly month-day rule picks its day.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MonthDay {
    /// A day 1-28.
    Day(u32),
    /// 29th, or the last day of a shorter month.
    Clamp29,
    /// 30th, or the last day of a shorter month.
    Clamp30,
    /// The last day of the month.
    Last,
    /// A plain 29th, 30th or 31st: months without that day are skipped.
    Skip(u32),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum YearDay {
    Day(u32),
    /// The last day of February.
    FebLast,
}

/// A supported rule shape (one per row of the design's table).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Shape {
    /// No `BY` part: inherits the weekday, day or month and day from the anchor.
    Every,
    WeekdaySet(Vec<Weekday>),
    MonthDay(MonthDay),
    NthWeekday(i8, Weekday),
    NthOfSet(i8, Vec<Weekday>),
    YearlyDate(u32, YearDay),
}

fn unsupported<T>(what: &str) -> Result<T, RecurError> {
    Err(RecurError::Unsupported(what.to_string()))
}

fn valid_ordinal(n: i8) -> bool {
    (1..=5).contains(&n) || n == -1
}

fn plain_days(by_day: &[(Option<i8>, Weekday)]) -> Option<Vec<Weekday>> {
    let mut days: Vec<Weekday> = by_day
        .iter()
        .map(|(n, w)| n.is_none().then_some(*w))
        .collect::<Option<_>>()?;
    days.sort_by_key(|w| w.num_days_from_monday());
    days.dedup();
    Some(days)
}

/// The shortest length of month `m` (February without its leap day).
fn min_month_len(m: u32) -> u32 {
    match m {
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// Parse a standard rule with unique parts and a supported recurrence shape.
pub fn parse_strict(raw: &str) -> Result<RRule, RecurError> {
    let text = raw.trim();
    let text = text.strip_prefix("RRULE:").unwrap_or(text);
    let mut seen: Vec<String> = Vec::new();
    if text.is_empty() {
        return unsupported("empty repeat rule");
    }
    for part in text.split(';') {
        if part.trim().is_empty() {
            return unsupported("empty part in the repeat rule");
        }
        let name = part.split_once('=').map_or(part, |(k, _)| k);
        let name = name.trim().to_ascii_uppercase();
        if seen.contains(&name) {
            return unsupported(&format!("repeated {name}"));
        }
        seen.push(name);
    }
    if seen.is_empty() {
        return unsupported("empty repeat rule");
    }
    if !seen.iter().any(|n| n == "FREQ") {
        return unsupported("missing FREQ");
    }
    if seen.iter().any(|n| n == "COUNT") && seen.iter().any(|n| n == "UNTIL") {
        return unsupported("COUNT together with UNTIL");
    }
    let rule = parse_parts(text.split(';')).map_err(|e| RecurError::Unsupported(e.to_string()))?;
    if rule.end == End::Count(0) {
        return unsupported("COUNT=0");
    }
    if !(1..=1000).contains(&rule.interval) {
        return unsupported("INTERVAL outside 1-1000");
    }
    shape(&rule)?;
    Ok(rule)
}

/// Classify a rule into a supported shape.
pub fn shape(rule: &RRule) -> Result<Shape, RecurError> {
    if !(1..=1000).contains(&rule.interval) {
        return unsupported("INTERVAL outside 1-1000");
    }
    let wkst_ok = match rule.unknown.as_slice() {
        [] => true,
        [(k, v)] => k == "WKST" && v.eq_ignore_ascii_case("MO"),
        _ => false,
    };
    if !wkst_ok {
        return unsupported("parts other than WKST=MO");
    }
    let (by_day, md, mo, pos) = (
        rule.by_day.as_slice(),
        rule.by_month_day.as_slice(),
        rule.by_month.as_slice(),
        rule.by_set_pos.as_slice(),
    );
    match rule.freq {
        Freq::Daily => {
            if by_day.is_empty() && md.is_empty() && mo.is_empty() && pos.is_empty() {
                Ok(Shape::Every)
            } else {
                unsupported("BY parts on a daily rule")
            }
        }
        Freq::Weekly => {
            if !md.is_empty() || !mo.is_empty() || !pos.is_empty() {
                return unsupported("weekly rule with BYMONTHDAY, BYMONTH or BYSETPOS");
            }
            if by_day.is_empty() {
                return Ok(Shape::Every);
            }
            match plain_days(by_day) {
                Some(days) => Ok(Shape::WeekdaySet(days)),
                None => unsupported("weekly BYDAY with an ordinal"),
            }
        }
        Freq::Monthly => {
            if !mo.is_empty() {
                return unsupported("monthly rule with BYMONTH");
            }
            if by_day.is_empty() {
                let mut sorted = md.to_vec();
                sorted.sort();
                return match (sorted.as_slice(), pos) {
                    ([], []) => Ok(Shape::Every),
                    ([-1], []) => Ok(Shape::MonthDay(MonthDay::Last)),
                    ([d], []) if (1..=28).contains(d) => {
                        Ok(Shape::MonthDay(MonthDay::Day(*d as u32)))
                    }
                    ([d @ 29..=31], []) => Ok(Shape::MonthDay(MonthDay::Skip(*d as u32))),
                    ([28, 29], [-1]) => Ok(Shape::MonthDay(MonthDay::Clamp29)),
                    ([28, 29, 30], [-1]) => Ok(Shape::MonthDay(MonthDay::Clamp30)),
                    _ => unsupported("monthly BYMONTHDAY/BYSETPOS combination"),
                };
            }
            if !md.is_empty() {
                return unsupported("monthly BYDAY together with BYMONTHDAY");
            }
            match (by_day, pos) {
                ([(Some(n), w)], []) if valid_ordinal(*n) => Ok(Shape::NthWeekday(*n, *w)),
                (_, [n]) if valid_ordinal(*n) => match plain_days(by_day) {
                    Some(days) => Ok(Shape::NthOfSet(*n, days)),
                    None => unsupported("BYSETPOS with an ordinal BYDAY"),
                },
                _ => unsupported("monthly BYDAY/BYSETPOS combination"),
            }
        }
        Freq::Yearly => {
            if !by_day.is_empty() || !pos.is_empty() {
                return unsupported("yearly rule with BYDAY or BYSETPOS");
            }
            match (mo, md) {
                ([], []) => Ok(Shape::Every),
                ([m], [-1]) if *m == 2 => Ok(Shape::YearlyDate(2, YearDay::FebLast)),
                ([m], [d]) if (1..=12).contains(m) && *d >= 1 => {
                    let m = u32::from(*m);
                    let d = *d as u32;
                    if d <= min_month_len(m) {
                        Ok(Shape::YearlyDate(m, YearDay::Day(d)))
                    } else {
                        unsupported("yearly date that not every year has")
                    }
                }
                _ => unsupported("yearly BYMONTH/BYMONTHDAY combination"),
            }
        }
    }
}

/// Whether the next due comes from the completion date alone: after done, with no day or date.
pub fn plain_after_done(rule: &RRule, from_completion: bool) -> bool {
    from_completion && matches!(shape(rule), Ok(Shape::Every))
}

fn ymd(y: i32, m: u32, d: u32) -> Result<NaiveDate, RecurError> {
    NaiveDate::from_ymd_opt(y, m, d).ok_or(RecurError::OutOfRange)
}

fn month_len(y: i32, m: u32) -> u32 {
    match m {
        2 if NaiveDate::from_ymd_opt(y, 2, 29).is_some() => 29,
        _ => min_month_len(m),
    }
}

/// The period index of a date: days, ISO weeks (Monday start), months or years.
fn period_of(freq: Freq, date: NaiveDate) -> i64 {
    match freq {
        Freq::Daily => i64::from(date.num_days_from_ce()),
        Freq::Weekly => {
            let monday = date.num_days_from_ce() - date.weekday().num_days_from_monday() as i32;
            i64::from((monday - 1) / 7)
        }
        Freq::Monthly => i64::from(date.year()) * 12 + i64::from(date.month0()),
        Freq::Yearly => i64::from(date.year()),
    }
}

/// How many periods of this frequency cover 400 Gregorian years.
fn periods_in_400_years(freq: Freq) -> i64 {
    match freq {
        Freq::Daily => 146_097,
        Freq::Weekly => 20_871,
        Freq::Monthly => 4_800,
        Freq::Yearly => 400,
    }
}

fn nth_weekday(y: i32, m: u32, n: i8, wd: Weekday) -> Result<Option<NaiveDate>, RecurError> {
    let len = month_len(y, m);
    let day = if n > 0 {
        let first = ymd(y, m, 1)?.weekday();
        let offset = (wd.num_days_from_monday() + 7 - first.num_days_from_monday()) % 7;
        1 + offset + 7 * (n as u32 - 1)
    } else {
        let last = ymd(y, m, len)?.weekday();
        len - (last.num_days_from_monday() + 7 - wd.num_days_from_monday()) % 7
    };
    if day > len {
        return Ok(None);
    }
    ymd(y, m, day).map(Some)
}

/// The selected dates of one period (sorted).
fn period_dates(
    shape: &Shape,
    freq: Freq,
    anchor: NaiveDate,
    period: i64,
) -> Result<Vec<NaiveDate>, RecurError> {
    let (year, month) = (period.div_euclid(12), period.rem_euclid(12) as u32 + 1);
    let monday = || {
        i32::try_from(period * 7 + 1)
            .ok()
            .and_then(NaiveDate::from_num_days_from_ce_opt)
            .ok_or(RecurError::OutOfRange)
    };
    let in_month = |day: u32| -> Result<Vec<NaiveDate>, RecurError> {
        let y = i32::try_from(year).map_err(|_| RecurError::OutOfRange)?;
        Ok(if day <= month_len(y, month) {
            vec![ymd(y, month, day)?]
        } else {
            vec![]
        })
    };
    let month_year = || i32::try_from(year).map_err(|_| RecurError::OutOfRange);
    Ok(match shape {
        Shape::Every => match freq {
            Freq::Daily => vec![
                i32::try_from(period)
                    .ok()
                    .and_then(NaiveDate::from_num_days_from_ce_opt)
                    .ok_or(RecurError::OutOfRange)?,
            ],
            Freq::Weekly => {
                let offset = i64::from(anchor.weekday().num_days_from_monday());
                vec![monday()? + chrono::Duration::days(offset)]
            }
            Freq::Monthly => {
                let y = month_year()?;
                vec![ymd(y, month, anchor.day().min(month_len(y, month)))?]
            }
            Freq::Yearly => {
                let y = i32::try_from(period).map_err(|_| RecurError::OutOfRange)?;
                vec![ymd(
                    y,
                    anchor.month(),
                    anchor.day().min(month_len(y, anchor.month())),
                )?]
            }
        },
        Shape::WeekdaySet(days) => {
            let monday = monday()?;
            days.iter()
                .map(|w| monday + chrono::Duration::days(i64::from(w.num_days_from_monday())))
                .collect()
        }
        Shape::MonthDay(md) => {
            let y = month_year()?;
            let len = month_len(y, month);
            match md {
                MonthDay::Day(d) => in_month(*d)?,
                MonthDay::Clamp29 => vec![ymd(y, month, len.min(29))?],
                MonthDay::Clamp30 => vec![ymd(y, month, len.min(30))?],
                MonthDay::Last => vec![ymd(y, month, len)?],
                MonthDay::Skip(d) => in_month(*d)?,
            }
        }
        Shape::NthWeekday(n, wd) => nth_weekday(month_year()?, month, *n, *wd)?
            .into_iter()
            .collect(),
        Shape::NthOfSet(n, days) => {
            let y = month_year()?;
            let mut all = Vec::new();
            for day in 1..=month_len(y, month) {
                let date = ymd(y, month, day)?;
                if days.contains(&date.weekday()) {
                    all.push(date);
                }
            }
            let picked = if *n > 0 {
                all.get(*n as usize - 1)
            } else {
                all.last()
            };
            picked.copied().into_iter().collect()
        }
        Shape::YearlyDate(m, day) => {
            let y = i32::try_from(period).map_err(|_| RecurError::OutOfRange)?;
            let d = match day {
                YearDay::Day(d) => *d,
                YearDay::FebLast => month_len(y, 2),
            };
            vec![ymd(y, *m, d)?]
        }
    })
}

/// The first date selected by `rule` strictly after `after`, stepping periods from `anchor`'s.
/// `COUNT` and `UNTIL` are not consulted. `NeverHappens` means none within 400 years of
/// candidate periods (one window); with very large intervals that is a spec-literal bound.
pub fn next_after(
    rule: &RRule,
    anchor: NaiveDate,
    after: NaiveDate,
) -> Result<NaiveDate, RecurError> {
    let shape = shape(rule)?;
    let freq = rule.freq;
    let interval = i64::from(rule.interval);
    let p0 = period_of(freq, anchor);
    let gap = period_of(freq, after) - p0;
    let first = if gap <= 0 {
        0
    } else {
        (gap + interval - 1) / interval
    };
    let tries = periods_in_400_years(freq) / interval + 1;
    for k in first..first + tries {
        let dates = period_dates(&shape, freq, anchor, p0 + k * interval)?;
        if let Some(date) = dates.into_iter().find(|date| *date > after) {
            return Ok(date);
        }
    }
    Err(RecurError::NeverHappens)
}

/// Whether `date` is selected in its own period when it is also the anchor (no phase).
pub fn selects(rule: &RRule, date: NaiveDate) -> Result<bool, RecurError> {
    let shape = shape(rule)?;
    let dates = period_dates(&shape, rule.freq, date, period_of(rule.freq, date))?;
    Ok(dates.contains(&date))
}

/// Whether `COUNT` leaves no further occurrence: completing the last counted one finishes in
/// place, so this is checked before a next date is computed.
pub fn count_exhausted(rule: &RRule) -> bool {
    matches!(rule.end, End::Count(n) if n <= 1)
}

/// The rule with `COUNT` one lower after an occurrence is used up. Saturating: `Count(0|1)`
/// becomes `Count(0)`; other ends are unchanged.
pub fn decrement_count(rule: &RRule) -> RRule {
    let mut out = rule.clone();
    if let End::Count(n) = out.end {
        out.end = End::Count(n.saturating_sub(1));
    }
    out
}

/// The instant of a `Utc` or `Zoned` value. A wall time in a DST gap uses the offset before the
/// gap; an ambiguous one is the earlier instant.
pub fn instant(v: &IcalDateTime) -> Result<DateTime<Utc>, RecurError> {
    match v {
        IcalDateTime::Utc(t) => Ok(*t),
        IcalDateTime::Zoned { local, tzid } => {
            let tz: chrono_tz::Tz = tzid
                .parse()
                .map_err(|_| RecurError::Unsupported(format!("unknown time zone {tzid}")))?;
            match tz.from_local_datetime(local) {
                LocalResult::Single(t) => Ok(t.with_timezone(&Utc)),
                LocalResult::Ambiguous(first, _) => Ok(first.with_timezone(&Utc)),
                LocalResult::None => {
                    // The offset before the gap: probe a day earlier, which is outside it.
                    let before = *local - chrono::Duration::days(1);
                    let offset = match tz.from_local_datetime(&before) {
                        LocalResult::Single(t) => t.offset().fix(),
                        LocalResult::Ambiguous(first, _) => first.offset().fix(),
                        LocalResult::None => return Err(RecurError::OutOfRange),
                    };
                    offset
                        .from_local_datetime(local)
                        .single()
                        .map(|t| t.with_timezone(&Utc))
                        .ok_or(RecurError::OutOfRange)
                }
            }
        }
        _ => Err(RecurError::Unsupported(
            "a date without a time zone has no instant".into(),
        )),
    }
}

/// Whether `next` lies after the rule's `UNTIL` (inclusive end). `UNTIL` must have the form of
/// the repeat's date (spec section 4). No conversion between UNTIL forms happens here; a
/// mismatch is refused.
pub fn until_passed(rule: &RRule, next: &IcalDateTime) -> Result<bool, RecurError> {
    let End::Until(until) = &rule.end else {
        return Ok(false);
    };
    match (next, until) {
        (IcalDateTime::Date(n), IcalDateTime::Date(u)) => Ok(n > u),
        (IcalDateTime::Floating(n), IcalDateTime::Floating(u)) => Ok(n > u),
        (IcalDateTime::Utc(_) | IcalDateTime::Zoned { .. }, IcalDateTime::Utc(u)) => {
            Ok(instant(next)? > *u)
        }
        _ => Err(RecurError::Unsupported(
            "UNTIL form does not match the repeat's date".into(),
        )),
    }
}

/// The dates of a task that a repeat moves. `start_day` is `X-TWYDO-START-DAY`: the day of the
/// month the start returns to after a clamp (`None` means the start's own day).
///
/// `after` is the civil date of a due changed for this occurrence only. When it is set, `due` is
/// the series value, `start` has its form, and the next due is after both dates. It is read as a
/// plain date, with no time zone conversion: the caller converts a changed due with a time into
/// the series value's zone first. Dates the engine returns have `after: None`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Dates {
    pub due: Option<IcalDateTime>,
    pub start: Option<IcalDateTime>,
    pub start_day: Option<u32>,
    pub after: Option<NaiveDate>,
}

/// What the next occurrence is counted from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Basis {
    /// The due (or start) date: a fixed schedule.
    Due,
    /// The completion's local calendar day: "after done".
    Completion(NaiveDate),
}

/// The civil date of a value in its own frame.
pub(crate) fn date_of(v: &IcalDateTime) -> NaiveDate {
    match v {
        IcalDateTime::Date(d) => *d,
        IcalDateTime::Floating(n) => n.date(),
        IcalDateTime::Utc(t) => t.date_naive(),
        IcalDateTime::Zoned { local, .. } => local.date(),
    }
}

/// The value with its civil date replaced; form, frame and wall time are kept.
fn with_date(v: &IcalDateTime, date: NaiveDate) -> IcalDateTime {
    match v {
        IcalDateTime::Date(_) => IcalDateTime::Date(date),
        IcalDateTime::Floating(n) => IcalDateTime::Floating(date.and_time(n.time())),
        IcalDateTime::Utc(t) => IcalDateTime::Utc(date.and_time(t.time()).and_utc()),
        IcalDateTime::Zoned { local, tzid } => IcalDateTime::Zoned {
            local: date.and_time(local.time()),
            tzid: tzid.clone(),
        },
    }
}

/// The month `months` away from `date`'s, on `day` clamped to the month end.
fn add_months(date: NaiveDate, months: i64, day: u32) -> Result<NaiveDate, RecurError> {
    let index = i64::from(date.year()) * 12 + i64::from(date.month0()) + months;
    let y = i32::try_from(index.div_euclid(12)).map_err(|_| RecurError::OutOfRange)?;
    let m = index.rem_euclid(12) as u32 + 1;
    ymd(y, m, day.min(month_len(y, m)))
}

fn add_days(date: NaiveDate, days: i64) -> Result<NaiveDate, RecurError> {
    chrono::Duration::try_days(days)
        .and_then(|d| date.checked_add_signed(d))
        .ok_or(RecurError::OutOfRange)
}

/// The last day of the period containing `date`.
fn period_end(freq: Freq, date: NaiveDate) -> Result<NaiveDate, RecurError> {
    match freq {
        Freq::Daily => Ok(date),
        Freq::Weekly => add_days(date, 6 - i64::from(date.weekday().num_days_from_monday())),
        Freq::Monthly => ymd(
            date.year(),
            date.month(),
            month_len(date.year(), date.month()),
        ),
        Freq::Yearly => ymd(date.year(), 12, 31),
    }
}

fn completion_next(rule: &RRule, c: NaiveDate) -> Result<NaiveDate, RecurError> {
    let n = i64::from(rule.interval);
    if shape(rule)? == Shape::Every {
        return match rule.freq {
            Freq::Daily => add_days(c, n),
            Freq::Weekly => add_days(c, 7 * n),
            Freq::Monthly => add_months(c, n, c.day()),
            Freq::Yearly => add_months(c, 12 * n, c.day()),
        };
    }
    // Period 0 has nothing after its own last day, so the search starts `interval` periods on.
    next_after(rule, c, period_end(rule.freq, c)?)
}

/// Whether `start` is at or after `due`, comparing timed values by instant and date or floating
/// values as wall values.
fn start_reaches_due(start: &IcalDateTime, due: &IcalDateTime) -> Result<bool, RecurError> {
    use IcalDateTime::*;
    match (start, due) {
        (Date(s), Date(d)) => Ok(s >= d),
        (Floating(s), Floating(d)) => Ok(s >= d),
        (Utc(_) | Zoned { .. }, Utc(_) | Zoned { .. }) => Ok(instant(start)? >= instant(due)?),
        _ => Err(RecurError::Unsupported(
            "start and due differ in form".into(),
        )),
    }
}

/// The dates of the next occurrence. `COUNT` and `UNTIL` are the caller's. Each date keeps its
/// form, frame and time of day; the configured time zone is never used. Counted from the due,
/// the next date is after both the series date and `Dates::after`; the start still steps from
/// the series date.
///
/// Caller order: check [`count_exhausted`] before computing; compute with `advance`; check
/// [`until_passed`] on the new due (or start when there is no due); then [`decrement_count`] on
/// the rule that is kept.
///
/// Due-counted `MONTHLY` and `YEARLY` `Every` rules are expected to have had [`with_day`]
/// applied; otherwise a clamped due drifts to the shorter day.
pub fn advance(dates: &Dates, rule: &RRule, basis: Basis) -> Result<Dates, RecurError> {
    let (anchor_value, has_due) = match (&dates.due, &dates.start) {
        (Some(due), _) => (due, true),
        (None, Some(start)) => (start, false),
        (None, None) => return unsupported("a repeating task without a date"),
    };
    let anchor = date_of(anchor_value);
    let new_anchor = match basis {
        Basis::Due => next_after(rule, anchor, dates.after.map_or(anchor, |a| a.max(anchor)))?,
        Basis::Completion(c) => completion_next(rule, c)?,
    };
    if !has_due {
        return Ok(Dates {
            due: None,
            start: dates.start.as_ref().map(|s| with_date(s, new_anchor)),
            start_day: None,
            after: None,
        });
    }
    let due = dates.due.as_ref().map(|v| with_date(v, new_anchor));
    let Some(old_start) = &dates.start else {
        return Ok(Dates {
            due,
            start: None,
            start_day: None,
            after: None,
        });
    };
    let step = step_between(anchor_value, due.as_ref().expect("due present"), rule.freq);
    let target = match step {
        Step::Days(_) => None,
        Step::Months(_) | Step::Years(_) => {
            Some(dates.start_day.unwrap_or(date_of(old_start).day()))
        }
    };
    let stepped = shift(old_start, step, target)?;
    let due_value = due.as_ref().expect("due present");
    let (start, start_day) = correct_start(&stepped, due_value, target)?;
    Ok(Dates {
        due,
        start: Some(start),
        start_day,
        after: None,
    })
}

/// A signed calendar difference.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Days(i64),
    Months(i32),
    Years(i32),
}

/// One value moved by `by` in its own frame, landing on `day` (default: its own day) clamped to
/// the month end. Form, frame and time of day are kept.
pub fn shift(value: &IcalDateTime, by: Step, day: Option<u32>) -> Result<IcalDateTime, RecurError> {
    let date = date_of(value);
    let moved = match by {
        Step::Days(n) => add_days(date, n)?,
        Step::Months(n) => add_months(date, i64::from(n), day.unwrap_or(date.day()))?,
        Step::Years(n) => add_months(date, 12 * i64::from(n), day.unwrap_or(date.day()))?,
    };
    Ok(with_date(value, moved))
}

/// The step from `from` to `to`, from the dates in each value's stored frame: months or years
/// between year-months for monthly and yearly rules, days otherwise.
pub fn step_between(from: &IcalDateTime, to: &IcalDateTime, freq: Freq) -> Step {
    let (a, b) = (date_of(from), date_of(to));
    let ym = |d: NaiveDate| i64::from(d.year()) * 12 + i64::from(d.month0());
    let narrow = |n: i64| i32::try_from(n).unwrap_or(if n < 0 { i32::MIN } else { i32::MAX });
    match freq {
        Freq::Monthly => Step::Months(narrow(ym(b) - ym(a))),
        Freq::Yearly => Step::Years(narrow(i64::from(b.year() - a.year()))),
        Freq::Daily | Freq::Weekly => Step::Days(b.signed_duration_since(a).num_days()),
    }
}

/// The start next to its new `due` (spec section 7): a start at or after the due moves to the
/// day before the due's civil date, keeping its time. `start_day` is the day the start is meant
/// to be on (`None` for a daily or weekly step); the second value is the day to remember, when
/// the start ends on another one.
pub fn correct_start(
    start: &IcalDateTime,
    due: &IcalDateTime,
    start_day: Option<u32>,
) -> Result<(IcalDateTime, Option<u32>), RecurError> {
    let mut start = start.clone();
    if start_reaches_due(&start, due)? {
        // In another frame the day before can still reach the due, so it steps back a day
        // more, at most twice.
        let mut day = add_days(date_of(due), -1)?;
        start = with_date(&start, day);
        for step in 0..3 {
            if !start_reaches_due(&start, due)? {
                break;
            }
            if step == 2 {
                return Err(RecurError::OutOfRange);
            }
            day = add_days(day, -1)?;
            start = with_date(&start, day);
        }
    }
    let remembered = start_day.filter(|&t| date_of(&start).day() != t);
    Ok((start, remembered))
}

/// A family member moved by the parent's step: its own due and start each shifted (the start
/// on its remembered day), then the start corrected against its own new due.
pub fn shift_member(dates: &Dates, by: Step) -> Result<Dates, RecurError> {
    let due = dates.due.as_ref().map(|d| shift(d, by, None)).transpose()?;
    let Some(old) = &dates.start else {
        return Ok(Dates {
            due,
            start: None,
            start_day: None,
            after: None,
        });
    };
    let target = match by {
        Step::Days(_) => None,
        _ => Some(dates.start_day.unwrap_or(date_of(old).day())),
    };
    let stepped = shift(old, by, target)?;
    let (start, start_day) = match &due {
        Some(d) => correct_start(&stepped, d, target)?,
        None => {
            let kept = target.filter(|&t| date_of(&stepped).day() != t);
            (stepped, kept)
        }
    };
    Ok(Dates {
        due,
        start: Some(start),
        start_day,
        after: None,
    })
}

/// The next occurrence, or `None` when the series ends with this one: `COUNT` used up, or the
/// next date after `UNTIL`. The one place that decides it, for the effects and the editors.
pub fn occurrence(dates: &Dates, rule: &RRule, basis: Basis) -> Result<Option<Dates>, RecurError> {
    if count_exhausted(rule) {
        return Ok(None);
    }
    let next = advance(dates, rule, basis)?;
    let anchor = next.due.as_ref().or(next.start.as_ref());
    match anchor {
        Some(a) if until_passed(rule, a)? => Ok(None),
        _ => Ok(Some(next)),
    }
}

/// What a repeat is counted from at `now`: the due, or the local day of `now` in `tz`.
pub fn basis_at(from_completion: bool, now: DateTime<Utc>, tz: chrono_tz::Tz) -> Basis {
    if from_completion {
        Basis::Completion(now.with_timezone(&tz).date_naive())
    } else {
        Basis::Due
    }
}

/// Who chose the day a rule is written for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DayEdit {
    /// The user picked the repeat and the due together (a new or changed repeat).
    Chosen,
    /// The user edited the due of an existing repeat.
    DueEdited,
}

fn off_day() -> RecurError {
    RecurError::Unsupported("the due is not on this repeat's day".to_string())
}

/// The rule with the due's day written into it (spec §7 "Writing the day"); the first matching
/// row wins. Interval and end are kept.
pub fn with_day(
    rule: &RRule,
    due: NaiveDate,
    from_completion: bool,
    how: DayEdit,
) -> Result<RRule, RecurError> {
    let sh = shape(rule)?;
    let has_by = !(rule.by_day.is_empty()
        && rule.by_month_day.is_empty()
        && rule.by_month.is_empty()
        && rule.by_set_pos.is_empty());
    let keep = |rule: &RRule| {
        if selects(rule, due)? {
            Ok(rule.clone())
        } else {
            Err(off_day())
        }
    };
    if how == DayEdit::Chosen && has_by {
        return keep(rule);
    }
    let mut out = rule.clone();
    if !from_completion {
        match (rule.freq, &sh) {
            (
                Freq::Monthly,
                Shape::Every
                | Shape::MonthDay(
                    MonthDay::Day(_) | MonthDay::Clamp29 | MonthDay::Clamp30 | MonthDay::Last,
                ),
            ) => {
                let (days, pos): (Vec<i8>, Vec<i8>) = match due.day() {
                    29 => (vec![28, 29], vec![-1]),
                    30 => (vec![28, 29, 30], vec![-1]),
                    31 => (vec![-1], vec![]),
                    n => (vec![n as i8], vec![]),
                };
                out.by_month_day = days;
                out.by_set_pos = pos;
                return Ok(out);
            }
            (Freq::Yearly, Shape::Every | Shape::YearlyDate(..)) => {
                out.by_month = vec![due.month() as u8];
                out.by_month_day = if due.month() == 2 && due.day() == 29 {
                    vec![-1]
                } else {
                    vec![due.day() as i8]
                };
                return Ok(out);
            }
            _ => {}
        }
    } else if sh == Shape::Every && matches!(rule.freq, Freq::Monthly | Freq::Yearly) {
        return Ok(out);
    }
    if sh == Shape::Every {
        return Ok(out);
    }
    keep(rule)
}
