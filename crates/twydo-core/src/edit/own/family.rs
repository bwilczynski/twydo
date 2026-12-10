//! What a family operation does to one member (design sections 5 and 7). The parent's own
//! completion is [`super::complete_repeating`]; this carries its calendar step to the members.
//! Reopening a member is [`super::reopen`], which keeps its rule.

use chrono::{DateTime, Utc};

use super::complete::{COPY_OF, open_only, write_start_day};
use super::{START_DAY, read_date, recur_err, set_date_prop};
use crate::edit::complete::{State, mark_completed, mark_open, state};
use crate::edit::{EditError, the_todo, touch};
use crate::ical::value::IcalDateTime;
use crate::ical::{Calendar, Component, Property};
use crate::recur::{self, Dates, Step};

fn refuse<T>(why: &str) -> Result<T, EditError> {
    Err(EditError::Unsupported(why.into()))
}

/// The date a repeat counts from: the due, else the start.
fn anchor(todo: &Component) -> Result<Option<IcalDateTime>, EditError> {
    Ok(match read_date(todo, "DUE")? {
        Some(d) => Some(d),
        None => read_date(todo, "DTSTART")?,
    })
}

/// The calendar step the parent's repeat took, from the parent before its completion to the
/// parent after: months or years between its dates for monthly and yearly rules, days
/// otherwise.
pub fn parent_step(before: &Calendar, after: &Calendar) -> Result<Step, EditError> {
    let mut old = before.clone();
    let mut new = after.clone();
    let (old, new) = (the_todo(&mut old)?, the_todo(&mut new)?);
    let raw = match old.prop("RRULE") {
        Some(p) => p.value.clone(),
        None => return refuse("task does not repeat"),
    };
    let freq = recur::parse_strict(&raw).map_err(recur_err)?.freq;
    match (anchor(old)?, anchor(new)?) {
        (Some(a), Some(b)) => Ok(recur::step_between(&a, &b, freq)),
        _ => refuse("a repeating task needs a date"),
    }
}

/// Complete a member where it is, its rule and dates kept: the parent's series ended, or the
/// parent does not repeat.
pub fn complete_in_place(cal: &mut Calendar, now: DateTime<Utc>) -> Result<(), EditError> {
    let mut work = cal.clone();
    let todo = the_todo(&mut work)?;
    open_only(todo)?;
    mark_completed(todo, now);
    touch(todo, now);
    *cal = work;
    Ok(())
}

/// A member when its parent repeats.
#[derive(Debug, Clone)]
pub struct Advanced {
    /// The member moved on, or `None` when it stays as it is.
    pub live: Option<Calendar>,
    /// The completed copy that goes under the parent's copy.
    pub copy: Calendar,
}

/// A member of a parent that repeats. An open one is copied and stays open, a completed one
/// is copied, reopened and moved, and a completed one with a rule (its series ended) is copied
/// and stays completed. Dates move by `step`, the parent's, each on the member's own
/// remembered start day; its rule and `COUNT` are not touched, and an undated step does not
/// move. The copy keeps the member's completion time if it had one, else takes `now`.
pub fn advance_member(
    cal: &Calendar,
    copy_uid: &str,
    parent_uid: &str,
    parent_copy_uid: &str,
    step: Step,
    now: DateTime<Utc>,
) -> Result<Advanced, EditError> {
    let mut live = cal.clone();
    let todo = the_todo(&mut live)?;
    let uid = todo
        .prop("UID")
        .map(|p| p.value.clone())
        .unwrap_or_default();
    if copy_uid.is_empty() || copy_uid == uid {
        return refuse("the copy needs a new UID");
    }
    let done = match state(todo) {
        State::Open => false,
        State::Completed => true,
        State::Cancelled => return refuse("a cancelled subtask is not copied"),
    };
    let ended = done && todo.prop("RRULE").is_some();

    let mut copy = cal.clone();
    let c = the_todo(&mut copy)?;
    if let Some(p) = c.prop_mut("UID") {
        p.set_value(copy_uid);
    }
    for name in ["RRULE", "X-TWYDO-REPEAT-FROM", START_DAY, COPY_OF] {
        c.remove_props(name);
    }
    for p in &mut c.props {
        if p.name.eq_ignore_ascii_case("RELATED-TO")
            && crate::model::own::is_parent_link(p)
            && p.value.trim() == parent_uid
        {
            p.set_value(parent_copy_uid);
        }
    }
    let after = ["X-TWYDO-ORDER", "RELATED-TO", "STATUS"]
        .into_iter()
        .find(|n| c.prop(n).is_some());
    c.insert_prop(Property::new(COPY_OF, Vec::new(), &uid), after);
    if !done {
        mark_completed(c, now);
    }
    touch(c, now);

    if ended {
        return Ok(Advanced { live: None, copy });
    }
    if done {
        mark_open(todo);
    }
    let dates = Dates {
        due: read_date(todo, "DUE")?,
        start: read_date(todo, "DTSTART")?,
        start_day: todo
            .prop(START_DAY)
            .and_then(|p| crate::model::own::parse_start_day(&p.value)),
    };
    let moved = recur::shift_member(&dates, step).map_err(recur_err)?;
    if let Some(v) = &moved.due {
        set_date_prop(todo, "DUE", v, &[]);
    }
    if let Some(v) = &moved.start {
        set_date_prop(todo, "DTSTART", v, &[]);
        write_start_day(todo, moved.start_day);
    }
    let live = if done || moved != dates {
        touch(todo, now);
        Some(live)
    } else {
        None
    };
    Ok(Advanced { live, copy })
}
