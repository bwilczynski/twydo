//! Making a new task from an existing one (clone design, section 3).

use std::collections::BTreeMap;

use chrono::{DateTime, Utc};

use super::complete::COPY_OF;
use super::fields::empty_this_time;
use super::{START_DAY, remap_references, unsupported};
use crate::edit::complete::mark_open;
use crate::edit::{EditError, the_todo, touch};
use crate::ical::{Calendar, Property};
use crate::model::fields::OCCURRENCE;
use crate::model::own::{CANCELLED, SERIES_DUE};

/// What belongs to the original's dates, series or occurrence.
const LEFT_BEHIND: [&str; 10] = [
    "DUE",
    "DTSTART",
    "DURATION",
    "RRULE",
    "X-TWYDO-REPEAT-FROM",
    START_DAY,
    SERIES_DUE,
    COPY_OF,
    OCCURRENCE,
    CANCELLED,
];

/// A new open task made from `cal`: its UID becomes `map[uid]`, references to a task in `map`
/// name that task's clone, and `rank` is its place among its siblings, if it has any. The
/// dates, the repeat, the alerts and the "this time" values are gone; every other line, unknown
/// ones too, keeps its bytes.
pub fn cloned(
    cal: &Calendar,
    map: &BTreeMap<String, String>,
    rank: Option<i64>,
    now: DateTime<Utc>,
) -> Result<Calendar, EditError> {
    let mut work = cal.clone();
    let todo = the_todo(&mut work)?;
    let uid = todo
        .prop("UID")
        .map(|p| p.value.trim().to_string())
        .unwrap_or_default();
    let Some(new) = map.get(&uid) else {
        return Err(unsupported("a clone needs a new UID"));
    };
    let stamp = now.format("%Y%m%dT%H%M%SZ").to_string();
    todo.set_prop(Property::new("UID", Vec::new(), new));
    remap_references(todo, map);
    for name in LEFT_BEHIND {
        todo.remove_props(name);
    }
    todo.remove_children(|c| c.name.eq_ignore_ascii_case("VALARM"));
    empty_this_time(todo);
    mark_open(todo);
    todo.set_prop(Property::new("CREATED", Vec::new(), &stamp));
    todo.set_prop(Property::new("SEQUENCE", Vec::new(), "0"));
    match rank {
        Some(rank) => todo.set_prop(Property::new(
            "X-TWYDO-ORDER",
            Vec::new(),
            &rank.to_string(),
        )),
        None => {
            todo.remove_props("X-TWYDO-ORDER");
        }
    }
    touch(todo, now);
    Ok(work)
}
