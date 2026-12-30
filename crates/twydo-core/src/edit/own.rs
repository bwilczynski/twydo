//! Field edits in Twydo storage. Untouched lines retain their bytes.

use std::fmt;
use std::path::Path;

use chrono::{DateTime, NaiveDate, NaiveDateTime, NaiveTime, Timelike, Utc};
use chrono_tz::Tz;

use super::alert::{ALERT_NEEDS_THE_DUE, CANT_EDIT, NEEDS_DUE};
pub(crate) use super::complete::rule_text;
use super::{
    Change, Due, EditError, NewTask, set_date_prop, set_summary, set_text, the_todo, touch,
};
use crate::dateinput::local_parts;
use crate::ical::value::{IcalDateTime, escape_text, format_date_time, parse_date_time};
use crate::ical::{Calendar, Component, Param, Property, new_calendar};
use crate::model::alert::CustomAlert;
use crate::model::fields::{CustomField, read_fields};
use crate::model::own::{
    SERIES_DUE, custom_alert, instant_in, repeat_problem, series_due, until_fits,
};
use crate::model::repeat::{End, RRule};
use crate::model::{AlertOffset, Task};
use crate::recur::{self, DayEdit};

mod clone;
mod complete;
mod family;
mod fields;
mod tags;

pub use crate::edit::complete::Closing;
pub use clone::cloned;
pub use complete::{Repeated, close, close_repeating, reopen, reopen_ended};
pub use family::{
    advance_member, close_in_place, moved, moved_alone, moved_out, parent_step, remap_references,
    reparented,
};
pub use tags::has_effect;

/// A written value that differs from what the user typed; shown to them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Notice {
    StartTimeDropped,
    StartAtMidnight,
    StartConverted { from: String, to: String },
    UntilConverted,
}

impl fmt::Display for Notice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Notice::StartTimeDropped => {
                write!(f, "The start time was dropped: the due date has no time.")
            }
            Notice::StartAtMidnight => {
                write!(f, "The start is at 00:00: the due date has a time.")
            }
            Notice::StartConverted { from, to } => {
                write!(
                    f,
                    "The start changed from {from} to {to} to match the due date."
                )
            }
            Notice::UntilConverted => {
                write!(f, "The repeat now ends at the end of its last day.")
            }
        }
    }
}

const START_DAY: &str = "X-TWYDO-START-DAY";
const DUE_AFTER: &[&str] = &["DTSTART", "LAST-MODIFIED", "DTSTAMP", "CREATED"];
const START_AFTER: &[&str] = &["LAST-MODIFIED", "DTSTAMP", "CREATED"];

pub(crate) const REMOVE_THE_REPEAT: &str = "this task repeats: remove the repeat first";

pub(crate) const DROPS_THE_START_TIME: &str =
    "this would drop the start's time: change the start first";

/// The `PRODID` of every resource Twydo writes.
pub(crate) const PRODID: &str = concat!("-//Twydo//tdo ", env!("CARGO_PKG_VERSION"), "//EN");

/// Apply `changes` in order to the resource's VTODO, then [`touch`] it once. All or nothing:
/// on error `cal` is left unchanged. The notices say what was written differently from what
/// was asked.
pub fn apply_changes(
    cal: &mut Calendar,
    changes: &[Change],
    now: DateTime<Utc>,
    tz: Tz,
) -> Result<Vec<Notice>, EditError> {
    let mut work = cal.clone();
    let todo = the_todo(&mut work)?;
    check_due_changes(changes)?;
    // Field names mean what they did before this operation.
    let before = read_fields(todo);
    fields::remove_at(todo, cal, changes)?;
    tags::apply(todo, changes)?;
    let mut notes = Vec::new();
    let mut ordered: Vec<&Change> = changes.iter().collect();
    // A start cleared with a one-off due goes first: the due is checked against the start left.
    if changes.iter().any(|c| matches!(c, Change::DueOnce(_))) {
        ordered.sort_by_key(|c| !matches!(c, Change::Start(None)));
    }
    // A repeat replaced or removed along with the due has no say on the new dates: it goes
    // last and is judged against what the other changes leave.
    let replaced = changes.iter().any(|c| matches!(c, Change::Due(_)))
        && changes.iter().any(|c| matches!(c, Change::Repeat(_)));
    if replaced {
        ordered.sort_by_key(|c| matches!(c, Change::Repeat(_)));
    }
    for c in ordered {
        apply_one(todo, c, &before, replaced, tz, &mut notes)?;
    }
    touch(todo, now);
    *cal = work;
    Ok(notes)
}

/// A [`Change::DueOnce`] is the only change of the due or the repeat in its operation.
fn check_due_changes(changes: &[Change]) -> Result<(), EditError> {
    let once = changes
        .iter()
        .filter(|c| matches!(c, Change::DueOnce(_)))
        .count();
    let other = changes
        .iter()
        .any(|c| matches!(c, Change::Due(_) | Change::Repeat(_)));
    if once > 1 || (once == 1 && other) {
        return Err(unsupported("one due change at a time"));
    }
    Ok(())
}

/// Remove [`SERIES_DUE`] when it does not count (see [`series_due`]); true when it did.
pub(super) fn drop_ignored_series_due(todo: &mut Component) -> bool {
    let ignored = todo.prop(SERIES_DUE).is_some() && series_due(todo).is_none();
    if ignored {
        todo.remove_props(SERIES_DUE);
    }
    ignored
}

/// The dates a completion counts from. With a series due the due is that value, the start is in
/// its form and [`recur::Dates::after`] is the day of the changed due: a timed one is read in
/// the series value's frame (its `TZID`, UTC, or `tz` for a floating one), a date as written.
pub(crate) fn series_dates(
    due: Option<IcalDateTime>,
    start: Option<IcalDateTime>,
    start_day: Option<u32>,
    series_due: Option<IcalDateTime>,
    tz: Tz,
) -> Result<recur::Dates, EditError> {
    let (due, start, after) = match (due, series_due) {
        (Some(changed), Some(series)) => {
            let after = if changed.is_date_only() || series.is_date_only() {
                frame_date(&changed)
            } else {
                let at = instant_of(&changed, tz)?;
                match &series {
                    IcalDateTime::Utc(_) => at.date_naive(),
                    IcalDateTime::Zoned { tzid, .. } => at
                        .with_timezone(&tzid.parse::<Tz>().unwrap_or(tz))
                        .date_naive(),
                    _ => at.with_timezone(&tz).date_naive(),
                }
            };
            // The start goes back to the series' form; a completion reports no notices.
            let start = start
                .map(|s| reconcile_form(&s, &series, tz, &mut Vec::new()))
                .transpose()?;
            (Some(series), start, Some(after))
        }
        (due, _) => (due, start, None),
    };
    Ok(recur::Dates {
        due,
        start,
        start_day,
        after,
    })
}

/// Give the task rank `rank` (`X-TWYDO-ORDER`) and stamp it. Every other line keeps its bytes.
pub fn rank(cal: &mut Calendar, rank: i64, now: DateTime<Utc>) -> Result<(), EditError> {
    let mut work = cal.clone();
    let todo = the_todo(&mut work)?;
    let value = rank.to_string();
    match todo.prop_mut("X-TWYDO-ORDER") {
        Some(p) => {
            if !p.params.is_empty() {
                p.set_params(Vec::new());
            }
            if p.value.trim() != value {
                p.set_value(&value);
            }
        }
        None => todo.insert_prop(Property::new("X-TWYDO-ORDER", Vec::new(), &value), None),
    }
    touch(todo, now);
    *cal = work;
    Ok(())
}

/// Give the task rank `rank`; see [`rank`].
pub fn set_order(cal: &mut Calendar, rank: i64, now: DateTime<Utc>) -> Result<(), EditError> {
    self::rank(cal, rank, now)
}

/// Build the resource for `t` with UID `uid` in the new format. The dates and the repeat go
/// through the same rules as an edit, so they give the same notices and refusals.
pub fn new_task(
    t: &NewTask,
    uid: &str,
    order: Option<i64>,
    now: DateTime<Utc>,
    tz: Tz,
) -> Result<(Calendar, Vec<Notice>), EditError> {
    let stamp = now.format("%Y%m%dT%H%M%SZ").to_string();
    let prop = |n: &str, v: &str| Property::new(n, Vec::new(), v);
    let mut todo = Component::new("VTODO");
    for (n, v) in [
        ("UID", uid),
        ("DTSTAMP", stamp.as_str()),
        ("CREATED", stamp.as_str()),
        ("LAST-MODIFIED", stamp.as_str()),
        ("SEQUENCE", "0"),
        ("SUMMARY", "x"),
        ("STATUS", "NEEDS-ACTION"),
    ] {
        todo.insert_prop(prop(n, v), None);
    }
    set_summary(&mut todo, &t.summary)?;
    if let Some(d) = t.description.as_deref().filter(|d| !d.trim().is_empty()) {
        set_text(&mut todo, "DESCRIPTION", &escape_text(d), "SUMMARY");
    }
    if let Some(parent) = &t.parent {
        todo.insert_prop(
            Property::new(
                "RELATED-TO",
                vec![Param {
                    name: "RELTYPE".into(),
                    values: vec!["PARENT".into()],
                }],
                parent,
            ),
            None,
        );
    }
    if let Some(o) = order {
        todo.insert_prop(prop("X-TWYDO-ORDER", &o.to_string()), None);
    }
    fields::add_new(&mut todo, &t.fields)?;
    let added: Vec<Change> = t
        .tags
        .iter()
        .map(|name| Change::AddTag { name: name.clone() })
        .collect();
    tags::apply(&mut todo, &added)?;
    let mut root = Component::new("VCALENDAR");
    root.insert_prop(prop("VERSION", "2.0"), None);
    root.insert_prop(prop("PRODID", PRODID), None);
    root.insert_prop(prop("CALSCALE", "GREGORIAN"), None);
    root.push_child(todo);
    let mut cal = new_calendar(root);
    let mut changes = Vec::new();
    if t.start.is_some() {
        changes.push(Change::Start(t.start));
    }
    if t.due.is_some() {
        changes.push(Change::Due(t.due));
    }
    if t.repeat.is_some() {
        changes.push(Change::Repeat(t.repeat.clone()));
    }
    let notes = apply_changes(&mut cal, &changes, now, tz)?;
    Ok((cal, notes))
}

/// `t` as the reader gives it back once [`new_task`] has written it, without writing it.
pub fn draft(t: &NewTask, now: DateTime<Utc>, tz: Tz) -> Result<Task, EditError> {
    let (cal, _) = new_task(t, "draft", None, now, tz)?;
    crate::model::own::tasks_from_calendar(&cal, &t.collection, Path::new(""))
        .pop()
        .ok_or(EditError::NoTodo)
}

fn unsupported(msg: impl Into<String>) -> EditError {
    EditError::Unsupported(msg.into())
}

fn apply_one(
    todo: &mut Component,
    change: &Change,
    before: &[CustomField],
    replaced: bool,
    tz: Tz,
    notes: &mut Vec<Notice>,
) -> Result<(), EditError> {
    match change {
        Change::Summary(s) => set_summary(todo, s),
        Change::Description(d) => {
            match d.as_deref() {
                Some(s) if !s.trim().is_empty() => {
                    set_text(todo, "DESCRIPTION", &escape_text(s), "SUMMARY")
                }
                _ => {
                    todo.remove_props("DESCRIPTION");
                }
            }
            Ok(())
        }
        Change::Due(d) => {
            drop_ignored_series_due(todo);
            set_due(todo, *d, replaced, tz, notes)
        }
        Change::DueOnce(d) => {
            drop_ignored_series_due(todo);
            set_due_once(todo, *d, tz, notes)
        }
        Change::Start(s) => set_start(todo, *s, replaced, tz, notes),
        Change::RepeatInterval(n) => {
            drop_ignored_series_due(todo);
            set_interval(todo, *n)
        }
        Change::Repeat(spec) => {
            drop_ignored_series_due(todo);
            set_repeat(todo, spec.as_ref(), notes)
        }
        Change::Alert(a) => set_alert(todo, *a),
        Change::SetField {
            name,
            value,
            per,
            occurrence,
        } => fields::set(
            todo,
            before,
            name,
            value.as_deref(),
            *per,
            occurrence.as_deref(),
        ),
        Change::RemoveField { name, occurrence } => {
            fields::remove(todo, before, name, occurrence.as_deref())
        }
        // Applied first: see `fields::remove_at` and `tags::apply`.
        Change::RemoveFieldAt { .. } | Change::AddTag { .. } | Change::RemoveTag { .. } => Ok(()),
    }
}

fn read_date(todo: &Component, name: &str) -> Result<Option<IcalDateTime>, EditError> {
    todo.prop(name)
        .map(|p| parse_date_time(p).map_err(|e| unsupported(format!("unreadable {name}: {e}"))))
        .transpose()
}

fn to_ical(d: Due) -> IcalDateTime {
    match d {
        Due::Date(x) => IcalDateTime::Date(x),
        Due::Time(t) => IcalDateTime::Floating(t),
    }
}

/// Whether the wall time `t` exists in `zone` (it does not inside a spring-forward gap).
fn wall_exists(t: &NaiveDateTime, zone: Tz) -> bool {
    use chrono::TimeZone;
    !matches!(zone.from_local_datetime(t), chrono::LocalResult::None)
}

fn gap_error(t: &NaiveDateTime) -> EditError {
    unsupported(format!(
        "{} does not exist in the time zone it is read in",
        t.format("%Y-%m-%d %H:%M")
    ))
}

/// Whether `v` is shown as the typed time `t`. The text has no seconds and cannot name the
/// second of two equal wall times, so typing what is shown means `v` itself.
fn shows(v: &IcalDateTime, t: &NaiveDateTime, tz: Tz) -> bool {
    let (day, Some(time)) = local_parts(v, tz) else {
        return false;
    };
    day == t.date() && (time == t.time() || time.with_second(0) == Some(t.time()))
}

/// The due as written, for the new format. A typed wall time is always one of `tz`, the
/// configured timezone, as the card and the shortcuts show it. It keeps the form of an existing
/// timed due (a zone, UTC, or floating), converted to it as the same instant; a due with no time
/// yet becomes floating. The time `shown` is shown as gives `shown` back. Any other
/// time is refused, never shifted, when it falls in a clock-change gap of `tz` or cannot be told apart in the due's
/// own zone. A zone Twydo does not know is read, and so written, as local time.
///
/// `shown` is the value the user sees, `old` the one whose form is kept: they differ on a moved
/// occurrence, which shows its own due and keeps the form of the series due.
pub(crate) fn to_ical_due(
    d: Due,
    shown: Option<&IcalDateTime>,
    old: Option<&IcalDateTime>,
    tz: Tz,
) -> Result<IcalDateTime, EditError> {
    use chrono::TimeZone;
    let Due::Time(t) = d else {
        return Ok(to_ical(d));
    };
    if let Some(v) = shown.filter(|v| shows(v, &t, tz)) {
        return Ok(v.clone());
    }
    // Back at the series due, to the second: a shortcut carries the seconds of the shown one.
    if let Some(v) = old.filter(|v| local_parts(v, tz) == (t.date(), Some(t.time()))) {
        return Ok(v.clone());
    }
    let at = tz
        .from_local_datetime(&t)
        .earliest()
        .ok_or_else(|| gap_error(&t))?;
    Ok(match old {
        Some(IcalDateTime::Zoned { tzid, .. }) => {
            let local = match tzid.parse::<Tz>() {
                Ok(zone) if zone != tz => at.with_timezone(&zone).naive_local(),
                _ => t,
            };
            let new = IcalDateTime::Zoned {
                local,
                tzid: tzid.clone(),
            };
            // The second of two equal wall times in the due's zone reads back as the first.
            if instant_of(&new, tz)? != at {
                return Err(unsupported(format!(
                    "{} cannot be written in this task's time zone, {tzid}: \
                     its clocks change then",
                    t.format("%Y-%m-%d %H:%M")
                )));
            }
            new
        }
        Some(IcalDateTime::Utc(_)) => IcalDateTime::Utc(at.with_timezone(&Utc)),
        _ => IcalDateTime::Floating(t),
    })
}

/// The civil date of a value in its own frame (the day a repeat is counted from).
pub(crate) fn frame_date(v: &IcalDateTime) -> NaiveDate {
    match v {
        IcalDateTime::Date(d) => *d,
        IcalDateTime::Floating(n) => n.date(),
        IcalDateTime::Utc(t) => t.date_naive(),
        IcalDateTime::Zoned { local, .. } => local.date(),
    }
}

fn instant_of(v: &IcalDateTime, tz: Tz) -> Result<DateTime<Utc>, EditError> {
    instant_in(v, tz).ok_or_else(|| unsupported("a date has no time of day"))
}

fn show(v: &IcalDateTime) -> String {
    match v {
        IcalDateTime::Date(d) => d.format("%Y-%m-%d").to_string(),
        IcalDateTime::Floating(n) => n.format("%Y-%m-%d %H:%M").to_string(),
        IcalDateTime::Utc(t) => format!("{} UTC", t.format("%Y-%m-%d %H:%M")),
        IcalDateTime::Zoned { local, tzid } => format!("{} {tzid}", local.format("%Y-%m-%d %H:%M")),
    }
}

/// Whether `due` is strictly after `start`, which are in the same form.
pub(crate) fn is_before(
    start: &IcalDateTime,
    due: &IcalDateTime,
    tz: Tz,
) -> Result<bool, EditError> {
    Ok(match (start, due) {
        (IcalDateTime::Date(s), IcalDateTime::Date(d)) => s < d,
        (IcalDateTime::Floating(s), IcalDateTime::Floating(d)) => s < d,
        _ => instant_of(start, tz)? < instant_of(due, tz)?,
    })
}

/// The start as it is written next to `due` (design section 4's table), or a refusal.
pub(crate) fn reconcile_start(
    start: &IcalDateTime,
    due: &IcalDateTime,
    tz: Tz,
    notes: &mut Vec<Notice>,
) -> Result<IcalDateTime, EditError> {
    let out = reconcile_form(start, due, tz, notes)?;
    if !is_before(&out, due, tz)? {
        return Err(unsupported(if due.is_date_only() {
            "the start must be before the due date"
        } else {
            "the start must be before the due time"
        }));
    }
    Ok(out)
}

/// `start` in the form of `due`, keeping its instant; whether it is before the due is not
/// checked.
pub(crate) fn reconcile_form(
    start: &IcalDateTime,
    due: &IcalDateTime,
    tz: Tz,
    notes: &mut Vec<Notice>,
) -> Result<IcalDateTime, EditError> {
    use IcalDateTime::{Date, Floating, Utc, Zoned};
    let out = match (due, start) {
        (Date(_), Date(_)) => start.clone(),
        (Date(_), _) => {
            notes.push(Notice::StartTimeDropped);
            Date(frame_date(start))
        }
        (_, Date(s)) => {
            notes.push(Notice::StartAtMidnight);
            let midnight = s.and_time(NaiveTime::MIN);
            // Midnight must exist where it is read: the due's zone, or the configured one for
            // a floating due (a UTC midnight always exists).
            let zone = match due {
                Zoned { tzid, .. } => Some(tzid.parse::<Tz>().unwrap_or(tz)),
                Floating(_) => Some(tz),
                _ => None,
            };
            if zone.is_some_and(|z| !wall_exists(&midnight, z)) {
                return Err(gap_error(&midnight));
            }
            match due {
                Zoned { tzid, .. } => Zoned {
                    local: midnight,
                    tzid: tzid.clone(),
                },
                Utc(_) => Utc(midnight.and_utc()),
                _ => Floating(midnight),
            }
        }
        (_, timed) => {
            let same = match (timed, due) {
                (Floating(_), Floating(_)) | (Utc(_), Utc(_)) => true,
                (Zoned { tzid: a, .. }, Zoned { tzid: b, .. }) => a == b,
                _ => false,
            };
            if same {
                start.clone()
            } else {
                let at = instant_of(timed, tz)?;
                let new = match due {
                    Utc(_) => Utc(at),
                    Zoned { tzid, .. } => {
                        // Fail closed: unlike the reader, which reads an unknown zone as local
                        // time, a start is never converted into a zone Twydo cannot resolve.
                        let zone: Tz = tzid
                            .parse()
                            .map_err(|_| unsupported(format!("unknown time zone {tzid}")))?;
                        Zoned {
                            local: at.with_timezone(&zone).naive_local(),
                            tzid: tzid.clone(),
                        }
                    }
                    _ => Floating(at.with_timezone(&tz).naive_local()),
                };
                // The new form must read back as the same instant (design section 7's rule
                // for a fold or a gap).
                if instant_of(&new, tz)? != at {
                    return Err(unsupported(format!(
                        "the start {} cannot be written next to this due date",
                        show(timed)
                    )));
                }
                notes.push(Notice::StartConverted {
                    from: show(timed),
                    to: show(&new),
                });
                new
            }
        }
    };
    Ok(out)
}

/// Write a date property. A `TZID` is only written when the property itself, `DUE`, or the
/// series due that counts already carries it.
fn write_date(
    todo: &mut Component,
    name: &str,
    v: &IcalDateTime,
    after: &[&str],
) -> Result<(), EditError> {
    if let IcalDateTime::Zoned { tzid, .. } = v {
        let known = [name, "DUE"]
            .into_iter()
            .any(|n| todo.prop(n).and_then(|p| p.param("TZID")) == Some(tzid.as_str()));
        let series_zone = matches!(
            series_due(todo),
            Some(IcalDateTime::Zoned { tzid: series, .. }) if series == *tzid
        );
        if !known && !series_zone {
            return Err(unsupported("a new time zone cannot be written"));
        }
    }
    set_date_prop(todo, name, v, after);
    Ok(())
}

fn from_completion(todo: &Component) -> bool {
    todo.prop("X-TWYDO-REPEAT-FROM")
        .is_some_and(|p| p.value.trim().eq_ignore_ascii_case("COMPLETION"))
}

pub(crate) fn recur_err(e: recur::RecurError) -> EditError {
    unsupported(e.to_string())
}

/// The rule with an `UNTIL` in the form of `anchor`: a date `UNTIL` on a timed anchor ends at
/// the end of that day in the anchor's form.
pub(crate) fn fit_until(
    mut rule: RRule,
    anchor: &IcalDateTime,
    old_anchor: Option<&IcalDateTime>,
    notes: &mut Vec<Notice>,
) -> Result<RRule, EditError> {
    let End::Until(until) = &rule.end else {
        return Ok(rule);
    };
    if until_fits(anchor, until) {
        return Ok(rule);
    }
    // A UTC end read as a day of the old anchor's zone, not of UTC.
    let last = match (until, old_anchor) {
        (IcalDateTime::Utc(t), Some(IcalDateTime::Zoned { tzid, .. })) => tzid
            .parse::<Tz>()
            .map_or_else(|_| t.date_naive(), |z| t.with_timezone(&z).date_naive()),
        _ => frame_date(until),
    };
    let end_of_day = last.and_hms_opt(23, 59, 59).unwrap_or_default();
    let new = match anchor {
        IcalDateTime::Date(_) => IcalDateTime::Date(last),
        IcalDateTime::Floating(_) => IcalDateTime::Floating(end_of_day),
        IcalDateTime::Utc(_) => IcalDateTime::Utc(end_of_day.and_utc()),
        IcalDateTime::Zoned { tzid, .. } => IcalDateTime::Utc(
            recur::instant(&IcalDateTime::Zoned {
                local: end_of_day,
                tzid: tzid.clone(),
            })
            .map_err(recur_err)?,
        ),
    };
    rule.end = End::Until(new);
    notes.push(Notice::UntilConverted);
    Ok(rule)
}

/// Write `RRULE`, keeping its bytes when the rule does not change.
fn write_rule(todo: &mut Component, rule: &RRule) {
    let value = rule_text(rule);
    match todo.prop_mut("RRULE") {
        Some(p) => {
            if recur::parse_strict(&p.value).ok().as_ref() != Some(rule) {
                p.set_value(&value);
            }
        }
        None => {
            let after = ["DUE", "DTSTART"]
                .into_iter()
                .find(|n| todo.prop(n).is_some());
            todo.insert_prop(Property::new("RRULE", Vec::new(), &value), after);
        }
    }
}

/// Refuse a rule the reader would block, given the date it counts from.
fn check_rule(rule: &RRule, anchor: &IcalDateTime, from_completion: bool) -> Result<(), EditError> {
    match repeat_problem(&rule_text(rule), Some(anchor), from_completion) {
        Some(why) => Err(unsupported(why)),
        None => Ok(()),
    }
}

/// After a date of a repeating task changed: write the new day into the rule (`day`) and bring
/// its `UNTIL` to the form of `anchor`.
fn refit_rule(
    todo: &mut Component,
    anchor: &IcalDateTime,
    old_anchor: Option<&IcalDateTime>,
    day: Option<NaiveDate>,
    notes: &mut Vec<Notice>,
) -> Result<(), EditError> {
    let Some(p) = todo.prop("RRULE") else {
        return Ok(());
    };
    let mut rule = recur::parse_strict(&p.value).map_err(recur_err)?;
    if let Some(d) = day {
        rule = recur::with_day(&rule, d, from_completion(todo), DayEdit::DueEdited)
            .map_err(recur_err)?;
    }
    let rule = fit_until(rule, anchor, old_anchor, notes)?;
    check_rule(&rule, anchor, from_completion(todo))?;
    write_rule(todo, &rule);
    Ok(())
}

fn alarm_triggers(todo: &Component) -> impl Iterator<Item = &Property> {
    todo.children_named("VALARM")
        .filter_map(|a| a.prop("TRIGGER"))
}

fn is_end_related(p: &Property) -> bool {
    p.param("RELATED")
        .is_some_and(|r| r.eq_ignore_ascii_case("END"))
}

fn is_start_related(p: &Property) -> bool {
    !is_end_related(p)
        && !p
            .param("VALUE")
            .is_some_and(|v| v.eq_ignore_ascii_case("DATE-TIME"))
}

fn set_due(
    todo: &mut Component,
    due: Option<Due>,
    replaced: bool,
    tz: Tz,
    notes: &mut Vec<Notice>,
) -> Result<(), EditError> {
    let start = read_date(todo, "DTSTART")?;
    let current = read_date(todo, "DUE")?;
    // The series due, where there is one, stands for the due the rule was written for.
    let series = series_due(todo);
    let moved = series.is_some();
    let old_due = series.or_else(|| current.clone());
    let old_anchor = old_due.clone().or_else(|| start.clone());
    let Some(d) = due else {
        if todo.prop("DUE").is_none() {
            return Ok(());
        }
        if !replaced && todo.prop("RRULE").is_some() && start.is_none() {
            return Err(unsupported(REMOVE_THE_REPEAT));
        }
        if alarm_triggers(todo).any(is_end_related) {
            return Err(unsupported(ALERT_NEEDS_THE_DUE));
        }
        todo.remove_props("DUE");
        if let Some(s) = &start
            && !replaced
        {
            refit_rule(todo, s, old_anchor.as_ref(), Some(frame_date(s)), notes)?;
        }
        todo.remove_props(SERIES_DUE);
        return Ok(());
    };
    let new = to_ical_due(d, current.as_ref(), old_due.as_ref(), tz)?;
    // The same due again leaves the rule alone; on a moved occurrence it takes the series along.
    let unchanged = !moved && current.as_ref() == Some(&new);
    let new_start = start
        .as_ref()
        .map(|s| reconcile_start(s, &new, tz, notes))
        .transpose()?;
    write_due(todo, &new, start.as_ref().zip(new_start.as_ref()))?;
    if !replaced && !unchanged {
        refit_rule(
            todo,
            &new,
            old_anchor.as_ref(),
            Some(frame_date(&new)),
            notes,
        )?;
    }
    todo.remove_props(SERIES_DUE);
    Ok(())
}

/// Write the new due, and the start as it now reads next to it (`(old, new)`).
fn write_due(
    todo: &mut Component,
    due: &IcalDateTime,
    start: Option<(&IcalDateTime, &IcalDateTime)>,
) -> Result<(), EditError> {
    write_date(todo, "DUE", due, DUE_AFTER)?;
    if let Some((old, fresh)) = start
        && old != fresh
    {
        write_date(todo, "DTSTART", fresh, START_AFTER)?;
        if frame_date(old) != frame_date(fresh) {
            todo.remove_props(START_DAY);
        }
    }
    Ok(())
}

/// Move the due of this occurrence, leaving the rule and remembering the series due.
fn set_due_once(
    todo: &mut Component,
    due: Due,
    tz: Tz,
    notes: &mut Vec<Notice>,
) -> Result<(), EditError> {
    let Some(p) = todo.prop("RRULE") else {
        return Err(unsupported("this task does not repeat"));
    };
    let rule = recur::parse_strict(&p.value).map_err(recur_err)?;
    let Some(old_due) = read_date(todo, "DUE")? else {
        return Err(unsupported("set a due date first"));
    };
    if recur::plain_after_done(&rule, from_completion(todo)) {
        return set_due(todo, Some(due), false, tz, notes);
    }
    let series = series_due(todo).unwrap_or_else(|| old_due.clone());
    let start = read_date(todo, "DTSTART")?;
    let new = to_ical_due(due, Some(&old_due), Some(&series), tz)?;
    // A start timed only for a one-off time on a date-only series goes back to a date.
    let timed_start = start.as_ref().is_some_and(|s| !s.is_date_only());
    if new.is_date_only() && !series.is_date_only() && timed_start {
        return Err(unsupported(DROPS_THE_START_TIME));
    }
    let new_start = start
        .as_ref()
        .map(|s| reconcile_start(s, &new, tz, notes))
        .transpose()?;
    write_due(todo, &new, start.as_ref().zip(new_start.as_ref()))?;
    if new == series {
        todo.remove_props(SERIES_DUE);
        return Ok(());
    }
    write_series_due(todo, &series);
    // Off the rule's days the property does not count: the new due is then the rule's anchor.
    if drop_ignored_series_due(todo) {
        refit_rule(todo, &new, Some(&series), None, notes)?;
    }
    Ok(())
}

/// Write [`SERIES_DUE`] for the current `DUE`, after `RRULE`.
fn write_series_due(todo: &mut Component, series: &IcalDateTime) {
    let (mut params, value) = format_date_time(series);
    params.push(Param {
        name: "X-TWYDO-FOR".into(),
        values: vec![
            todo.prop("DUE")
                .map_or_else(String::new, |p| p.value.trim().to_string()),
        ],
    });
    match todo.prop_mut(SERIES_DUE) {
        Some(p) => {
            if p.params != params {
                p.set_params(params);
            }
            if p.value != value {
                p.set_value(&value);
            }
        }
        None => todo.insert_prop(Property::new(SERIES_DUE, params, &value), Some("RRULE")),
    }
}

/// A typed start as it is written beside `due`, or a refusal.
pub(crate) fn start_beside(
    s: Due,
    old_start: Option<&IcalDateTime>,
    due: &IcalDateTime,
    tz: Tz,
    notes: &mut Vec<Notice>,
) -> Result<IcalDateTime, EditError> {
    let given = match (s, old_start) {
        (Due::Time(t), Some(old)) if shows(old, &t, tz) => old.clone(),
        (Due::Time(t), _) if !wall_exists(&t, tz) => return Err(gap_error(&t)),
        _ => to_ical(s),
    };
    reconcile_start(&given, due, tz, notes)
}

fn set_start(
    todo: &mut Component,
    start: Option<Due>,
    replaced: bool,
    tz: Tz,
    notes: &mut Vec<Notice>,
) -> Result<(), EditError> {
    let due = read_date(todo, "DUE")?;
    let old_start = read_date(todo, "DTSTART")?;
    let Some(s) = start else {
        if todo.prop("DTSTART").is_none() {
            return Ok(());
        }
        if todo.prop("RRULE").is_some() && due.is_none() {
            return Err(unsupported(REMOVE_THE_REPEAT));
        }
        if alarm_triggers(todo).any(is_start_related) {
            return Err(unsupported(
                "this task has an alert before the start: remove the alert first",
            ));
        }
        todo.remove_props("DTSTART");
        todo.remove_props(START_DAY);
        return Ok(());
    };
    let new = match &due {
        Some(d) => start_beside(s, old_start.as_ref(), d, tz, notes)?,
        // A start alone keeps its form, as a due does.
        None => to_ical_due(s, old_start.as_ref(), old_start.as_ref(), tz)?,
    };
    if old_start.as_ref() == Some(&new) {
        return Ok(());
    }
    write_date(todo, "DTSTART", &new, START_AFTER)?;
    todo.remove_props(START_DAY);
    if due.is_none() && !replaced {
        refit_rule(
            todo,
            &new,
            old_start.as_ref(),
            Some(frame_date(&new)),
            notes,
        )?;
    }
    Ok(())
}

fn set_repeat(
    todo: &mut Component,
    spec: Option<&crate::repeatinput::RepeatSpec>,
    notes: &mut Vec<Notice>,
) -> Result<(), EditError> {
    let Some(spec) = spec else {
        for name in ["RRULE", "X-TWYDO-REPEAT-FROM", START_DAY, SERIES_DUE] {
            todo.remove_props(name);
        }
        return Ok(());
    };
    let due = match series_due(todo) {
        Some(series) => Some(series),
        None => read_date(todo, "DUE")?,
    };
    let anchor = match due {
        Some(a) => a,
        None => read_date(todo, "DTSTART")?
            .ok_or_else(|| unsupported("set a due or start date first"))?,
    };
    let rule = recur::with_day(
        &spec.rule,
        frame_date(&anchor),
        spec.from_completion,
        DayEdit::Chosen,
    )
    .map_err(recur_err)?;
    let rule = fit_until(rule, &anchor, None, notes)?;
    check_rule(&rule, &anchor, spec.from_completion)?;
    write_rule(todo, &rule);
    todo.remove_props(START_DAY);
    if spec.from_completion {
        match todo.prop_mut("X-TWYDO-REPEAT-FROM") {
            Some(p) => {
                if p.value != "COMPLETION" {
                    p.set_value("COMPLETION");
                }
            }
            None => todo.insert_prop(
                Property::new("X-TWYDO-REPEAT-FROM", Vec::new(), "COMPLETION"),
                Some("RRULE"),
            ),
        }
    } else {
        todo.remove_props("X-TWYDO-REPEAT-FROM");
    }
    // The series due may not count under the new rule.
    drop_ignored_series_due(todo);
    Ok(())
}

fn set_interval(todo: &mut Component, n: u32) -> Result<(), EditError> {
    if n == 0 {
        return Err(unsupported("repeat interval must be at least 1"));
    }
    let raw = todo
        .prop("RRULE")
        .ok_or_else(|| unsupported("task does not repeat"))?
        .value
        .clone();
    let mut rule = recur::parse_strict(&raw).map_err(recur_err)?;
    if rule.interval == n {
        return Ok(());
    }
    rule.interval = n;
    recur::shape(&rule).map_err(recur_err)?;
    write_rule(todo, &rule);
    Ok(())
}

fn set_alert(todo: &mut Component, alert: Option<AlertOffset>) -> Result<(), EditError> {
    let current = custom_alert(todo);
    if current == CustomAlert::Unsupported {
        return Err(unsupported(CANT_EDIT));
    }
    let Some(offset) = alert else {
        todo.remove_children(|c| c.name == "VALARM");
        return Ok(());
    };
    if todo.prop("DUE").is_none() {
        return Err(unsupported(NEEDS_DUE));
    }
    let trigger = format!("-PT{}M", offset.minutes());
    match current {
        CustomAlert::One(o) if o == offset => {}
        CustomAlert::One(_) | CustomAlert::AtDue => {
            let p = todo
                .children_named_mut("VALARM")
                .next()
                .and_then(|a| a.prop_mut("TRIGGER"))
                .ok_or_else(|| unsupported(CANT_EDIT))?;
            p.set_value(&trigger);
        }
        _ => {
            let summary = todo.prop("SUMMARY").map_or("", |p| p.value.as_str());
            let related = vec![Param {
                name: "RELATED".into(),
                values: vec!["END".into()],
            }];
            let mut a = Component::new("VALARM");
            for (name, params, value) in [
                ("ACTION", Vec::new(), "DISPLAY"),
                ("DESCRIPTION", Vec::new(), summary),
                ("TRIGGER", related, trigger.as_str()),
            ] {
                a.insert_prop(Property::new(name, params, value), None);
            }
            todo.push_child(a);
        }
    }
    Ok(())
}
