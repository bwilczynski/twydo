//! What a family operation does to one member (design sections 5 and 7). The parent's own
//! completion is [`super::close_repeating`]; this carries its calendar step to the members.
//! Reopening a member is [`super::reopen`], which keeps its rule.

use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use chrono_tz::Tz;

use super::complete::{COPY_OF, open_only, write_start_day};
use super::fields::{leaving, next_occurrence};
use super::{
    START_DAY, drop_ignored_series_due, read_date, recur_err, series_dates, set_date_prop,
};
use crate::edit::complete::{Closing, State, keep_cancelled_at, mark_closed, mark_open, state};
use crate::edit::{EditError, the_todo, touch};
use crate::ical::value::IcalDateTime;
use crate::ical::{Calendar, Component, Param, Property};
use crate::model::own::{SERIES_DUE, series_due};
use crate::recur::{self, Step};

fn refuse<T>(why: &str) -> Result<T, EditError> {
    Err(EditError::Unsupported(why.into()))
}

/// The date a repeat counts from: the series due, else the due, else the start.
fn anchor(todo: &Component) -> Result<Option<IcalDateTime>, EditError> {
    if let Some(series) = series_due(todo) {
        return Ok(Some(series));
    }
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
        Some(p) => crate::model::own::rrule_text(p),
        None => return refuse("task does not repeat"),
    };
    let freq = recur::parse_strict(&raw).map_err(recur_err)?.freq;
    match (anchor(old)?, anchor(new)?) {
        (Some(a), Some(b)) => Ok(recur::step_between(&a, &b, freq)),
        _ => refuse("a repeating task needs a date"),
    }
}

/// Complete or cancel a member where it is, its rule and dates kept: the parent's series ended, or the
/// parent does not repeat.
pub fn close_in_place(
    cal: &mut Calendar,
    how: Closing,
    now: DateTime<Utc>,
) -> Result<(), EditError> {
    let mut work = cal.clone();
    let todo = the_todo(&mut work)?;
    open_only(todo, how)?;
    drop_ignored_series_due(todo);
    mark_closed(todo, how, now);
    touch(todo, now);
    *cal = work;
    Ok(())
}

/// A member when its parent repeats.
#[derive(Debug, Clone)]
pub struct Advanced {
    /// The member moved on, or `None` when its series ended and it stays as it is.
    pub live: Option<Calendar>,
    /// The closed copy that goes under the parent's copy.
    pub copy: Calendar,
}

/// A member of a parent that repeats. An open one is copied, the copy closed as `how` says, and
/// stays open. A completed or cancelled one is copied as it is, reopened and moved; with a rule
/// (its series ended) it is copied and stays closed. Dates move by `step`, the parent's, each on the member's own
/// remembered start day; its rule and `COUNT` are not touched, and an undated step does not
/// move. Every member that moves on, dated or not, loses its "this time" values and gets its
/// own new stamp, which takes in `parent_stamp`, the parent's new one. A live member with a changed due returns to its series due before the
/// step. The copy keeps the time the member was closed if it had one, else takes `now`.
#[allow(clippy::too_many_arguments)]
pub fn advance_member(
    cal: &Calendar,
    how: Closing,
    copy_uid: &str,
    parent_uid: &str,
    parent_copy_uid: &str,
    step: Step,
    parent_stamp: Option<&str>,
    tz: Tz,
    now: DateTime<Utc>,
) -> Result<Advanced, EditError> {
    let mut live = cal.clone();
    let todo = the_todo(&mut live)?;
    // Before the copy gets its link, and while the live one still has its state.
    keep_cancelled_at(todo, now);
    let uid = todo
        .prop("UID")
        .map(|p| p.value.clone())
        .unwrap_or_default();
    if copy_uid.is_empty() || copy_uid == uid {
        return refuse("the copy needs a new UID");
    }
    let closed = state(todo) != State::Open;
    let ended = closed && todo.prop("RRULE").is_some();

    let mut copy = live.clone();
    let todo = the_todo(&mut live)?;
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
    let link = crate::ical::value::escape_text(uid.trim());
    c.insert_prop(Property::new(COPY_OF, Vec::new(), &link), after);
    if !closed {
        mark_closed(c, how, now);
    }
    touch(c, now);

    if ended {
        return Ok(Advanced { live: None, copy });
    }
    let left = leaving(todo);
    if closed {
        mark_open(todo);
    }
    let dates = series_dates(
        read_date(todo, "DUE")?,
        read_date(todo, "DTSTART")?,
        todo.prop(START_DAY)
            .and_then(|p| crate::model::own::parse_start_day(&p.value)),
        series_due(todo),
        tz,
    )?;
    let moved = recur::shift_member(&dates, step).map_err(recur_err)?;
    if let Some(v) = &moved.due {
        set_date_prop(todo, "DUE", v, &[]);
    }
    if let Some(v) = &moved.start {
        set_date_prop(todo, "DTSTART", v, &[]);
        write_start_day(todo, moved.start_day);
    }
    todo.remove_props(SERIES_DUE);
    next_occurrence(todo, &left, parent_stamp);
    touch(todo, now);
    Ok(Advanced {
        live: Some(live),
        copy,
    })
}

/// A task moved to another list with the family it travels with (design section 9): its UID
/// becomes `map[uid]`, and every `RELATED-TO` (any `RELTYPE`, parameters kept) and
/// `X-TWYDO-COPY-OF` that names a UID in `map` names its new UID. A reference to a UID
/// outside the map, and every other line, keeps its bytes.
pub fn moved(
    cal: &Calendar,
    map: &BTreeMap<String, String>,
    now: DateTime<Utc>,
) -> Result<Calendar, EditError> {
    let mut work = cal.clone();
    let todo = the_todo(&mut work)?;
    let uid = todo
        .prop("UID")
        .map(|p| p.value.trim().to_string())
        .unwrap_or_default();
    let Some(new) = map.get(&uid) else {
        return refuse("a moved task needs a new UID");
    };
    if let Some(p) = todo.prop_mut("UID") {
        p.set_value(new);
    }
    remap_references(todo, map);
    touch(todo, now);
    Ok(work)
}

/// Rewrite the `RELATED-TO` and `X-TWYDO-COPY-OF` values of `todo` that name a key of `map`.
pub fn remap_references(todo: &mut Component, map: &BTreeMap<String, String>) {
    for p in &mut todo.props {
        if p.name.eq_ignore_ascii_case("RELATED-TO") {
            if let Some(new) = map.get(p.value.trim()) {
                p.set_value(new);
            }
        } else if p.name.eq_ignore_ascii_case(COPY_OF) {
            // TEXT: the name is matched unescaped and written escaped.
            let named = crate::ical::value::unescape_text(&p.value)
                .trim()
                .to_string();
            if let Some(new) = map.get(&named) {
                p.set_value(&crate::ical::value::escape_text(new));
            }
        }
    }
}

/// A subtask moved alone: a top-level task under `new_uid`. Its parent link and its rank are
/// gone; its copies stay behind under the old parent. Every other line keeps its bytes.
pub fn moved_alone(
    cal: &Calendar,
    new_uid: &str,
    now: DateTime<Utc>,
) -> Result<Calendar, EditError> {
    let mut work = cal.clone();
    let todo = the_todo(&mut work)?;
    if new_uid.is_empty() {
        return refuse("a moved task needs a new UID");
    }
    if let Some(p) = todo.prop_mut("UID") {
        p.set_value(new_uid);
    }
    detach(todo);
    touch(todo, now);
    Ok(work)
}

/// [`moved`] for a task of a bulk edit that leaves its parent behind: also without its parent
/// link and rank. One that stays in its list keeps its UID when `map` does not have it.
pub fn moved_out(
    cal: &Calendar,
    map: &BTreeMap<String, String>,
    now: DateTime<Utc>,
) -> Result<Calendar, EditError> {
    let mut work = cal.clone();
    let todo = the_todo(&mut work)?;
    detach(todo);
    if let Some(p) = todo.prop_mut("UID")
        && let Some(new) = map.get(p.value.trim())
    {
        p.set_value(new);
    }
    remap_references(todo, map);
    touch(todo, now);
    Ok(work)
}

/// Remove the parent link and the rank.
fn detach(todo: &mut Component) {
    todo.remove_props_where(|p| {
        p.name.eq_ignore_ascii_case("RELATED-TO") && crate::model::own::is_parent_link(p)
    });
    todo.remove_props("X-TWYDO-ORDER");
}

/// Indent under `parent` with rank `rank`, or outdent (`parent` = `None`): the parent link
/// is replaced where it is (its form kept) or removed, and the UID, dates and every other
/// `RELATED-TO` stay. Indenting appends the rank; outdenting removes it.
pub fn reparented(
    cal: &Calendar,
    parent: Option<(&str, i64)>,
    now: DateTime<Utc>,
) -> Result<Calendar, EditError> {
    let mut work = cal.clone();
    let todo = the_todo(&mut work)?;
    match parent {
        None => {
            detach(todo);
            touch(todo, now);
        }
        Some((puid, rank)) => {
            let mut linked = false;
            for p in &mut todo.props {
                if p.name.eq_ignore_ascii_case("RELATED-TO") && crate::model::own::is_parent_link(p)
                {
                    if linked {
                        return refuse("the task has more than one parent");
                    }
                    p.set_value(puid);
                    linked = true;
                }
            }
            if !linked {
                let rel = Param {
                    name: "RELTYPE".into(),
                    values: vec!["PARENT".into()],
                };
                todo.insert_prop(Property::new("RELATED-TO", vec![rel], puid), None);
            }
            super::rank(&mut work, rank, now)?;
        }
    }
    Ok(work)
}
