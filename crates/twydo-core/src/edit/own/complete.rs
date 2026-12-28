//! Completing and reopening a task on the new format (design section 7).
//! The decision whether a repeat advances or ends is [`recur::occurrence`], the one
//! the effects use too, so the check and the plan cannot disagree.

use chrono::{DateTime, Utc};
use chrono_tz::Tz;

use super::fields::{leaving, next_occurrence};
use super::{
    START_DAY, drop_ignored_series_due, from_completion, read_date, recur_err, series_dates,
    set_date_prop, write_rule,
};
use crate::edit::complete::{Closing, State, mark_closed, mark_open, state};
use crate::edit::{EditError, the_todo, touch};
use crate::ical::{Calendar, Component, Property};
use crate::model::own::{SERIES_DUE, series_due};
use crate::recur;

pub(super) const COPY_OF: &str = "X-TWYDO-COPY-OF";

fn refuse<T>(why: &str) -> Result<T, EditError> {
    Err(EditError::Unsupported(why.into()))
}

/// What closing a repeating task wrote.
#[derive(Debug, Clone)]
pub enum Repeated {
    /// The live task moved to its next occurrence; the copy records the one that was closed.
    Advanced { live: Calendar, copy: Calendar },
    /// The series ends: the task is closed where it is, keeping its rule.
    Ended(Calendar),
}

/// Complete or cancel a task that does not repeat. All or nothing.
pub fn close(cal: &mut Calendar, how: Closing, now: DateTime<Utc>) -> Result<(), EditError> {
    let mut work = cal.clone();
    let todo = the_todo(&mut work)?;
    if todo.prop("RRULE").is_some() {
        return refuse("use close_repeating for repeating tasks");
    }
    open_only(todo, how)?;
    drop_ignored_series_due(todo);
    mark_closed(todo, how, now);
    touch(todo, now);
    *cal = work;
    Ok(())
}

pub(super) fn open_only(todo: &Component, how: Closing) -> Result<(), EditError> {
    match (state(todo), how) {
        (State::Open, _) => Ok(()),
        (_, Closing::Done) => refuse("only an open task can be completed"),
        (_, Closing::Cancelled) => refuse("only an open task can be cancelled"),
    }
}

/// Complete a repeating task or skip its occurrence: a closed copy under `copy_uid` and the live task moved on, or
/// the series ended in place (`COUNT` used up, or the next date after `UNTIL`).
pub fn close_repeating(
    cal: &Calendar,
    how: Closing,
    now: DateTime<Utc>,
    tz: Tz,
    copy_uid: &str,
) -> Result<Repeated, EditError> {
    let mut live = cal.clone();
    let todo = the_todo(&mut live)?;
    let uid = todo
        .prop("UID")
        .map(|p| p.value.clone())
        .unwrap_or_default();
    if copy_uid.is_empty() || copy_uid == uid {
        return refuse("the copy needs a new UID");
    }
    open_only(todo, how)?;
    let left = leaving(todo);
    let raw = match todo.props_named("RRULE").collect::<Vec<_>>().as_slice() {
        [p] => crate::model::own::rrule_text(p),
        [] => return refuse("task does not repeat"),
        _ => return refuse("several RRULEs are not supported"),
    };
    let rule = recur::parse_strict(&raw).map_err(recur_err)?;
    let dates = series_dates(
        read_date(todo, "DUE")?,
        read_date(todo, "DTSTART")?,
        todo.prop(START_DAY)
            .and_then(|p| crate::model::own::parse_start_day(&p.value)),
        series_due(todo),
        tz,
    )?;
    let basis = recur::basis_at(from_completion(todo), now, tz);
    let Some(next) = recur::occurrence(&dates, &rule, basis).map_err(recur_err)? else {
        drop_ignored_series_due(todo);
        mark_closed(todo, how, now);
        touch(todo, now);
        return Ok(Repeated::Ended(live));
    };

    // The copy is the task as it was, done: no rule, and a link to the live task.
    let mut copy = cal.clone();
    let c = the_todo(&mut copy)?;
    if let Some(p) = c.prop_mut("UID") {
        p.set_value(copy_uid);
    }
    for name in [
        "RRULE",
        "X-TWYDO-REPEAT-FROM",
        START_DAY,
        SERIES_DUE,
        COPY_OF,
    ] {
        c.remove_props(name);
    }
    let after = ["X-TWYDO-ORDER", "RELATED-TO", "STATUS"]
        .into_iter()
        .find(|n| c.prop(n).is_some());
    // The reader takes a UID as written but reads this link as TEXT.
    let link = crate::ical::value::escape_text(uid.trim());
    c.insert_prop(Property::new(COPY_OF, Vec::new(), &link), after);
    mark_closed(c, how, now);
    touch(c, now);

    if let Some(v) = &next.due {
        set_date_prop(todo, "DUE", v, &[]);
    }
    if let Some(v) = &next.start {
        set_date_prop(todo, "DTSTART", v, &[]);
    }
    write_start_day(todo, next.start_day);
    todo.remove_props(SERIES_DUE);
    write_rule(todo, &recur::decrement_count(&rule));
    next_occurrence(todo, &left, None);
    touch(todo, now);
    Ok(Repeated::Advanced { live, copy })
}

/// Remember `day` as the day the start returns to, or forget it.
pub(super) fn write_start_day(todo: &mut Component, day: Option<u32>) {
    match day {
        Some(d) => match todo.prop_mut(START_DAY) {
            Some(p) => {
                if p.value != d.to_string() {
                    p.set_value(&d.to_string());
                }
            }
            None => {
                let after = ["RRULE", "DUE", "DTSTART"]
                    .into_iter()
                    .find(|n| todo.prop(n).is_some());
                todo.insert_prop(Property::new(START_DAY, Vec::new(), &d.to_string()), after);
            }
        },
        None => {
            todo.remove_props(START_DAY);
        }
    }
}

/// Reopen a completed or cancelled task: open again, no time it was closed, no progress. A copy becomes an
/// ordinary task (its link to the live task goes); a rule, links, order and alerts are kept.
pub fn reopen(cal: &mut Calendar, now: DateTime<Utc>) -> Result<(), EditError> {
    let mut work = cal.clone();
    let todo = the_todo(&mut work)?;
    if state(todo) == State::Open {
        return refuse("only a completed or cancelled task can be reopened");
    }
    mark_open(todo);
    todo.remove_props(COPY_OF);
    touch(todo, now);
    *cal = work;
    Ok(())
}

/// Reopen the last occurrence of an ended series; its rule, `COUNT` included, is kept.
pub fn reopen_ended(cal: &mut Calendar, now: DateTime<Utc>) -> Result<(), EditError> {
    let mut work = cal.clone();
    if the_todo(&mut work)?.prop("RRULE").is_none() {
        return refuse("task does not repeat");
    }
    reopen(cal, now)
}
