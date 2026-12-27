//! Writing custom fields (custom fields design, sections 4, 5 and 7).

use std::cell::Cell;
use std::collections::BTreeSet;

use sha2::{Digest, Sha256};

use super::unsupported;
use crate::edit::{Change, EditError, NewField};
use crate::ical::value::{escape_text, unescape_text};
use crate::ical::{Calendar, Component, Param, Property, serialize};
use crate::model::fields::{
    CustomField, FIELD, MAX_FIELDS, OCCURRENCE, Per, check_name, check_value, kind_of, read_fields,
    same_name, stamp_of, tied_to_occurrence,
};
use crate::model::own::{SERIES_DUE, series_due};
use crate::views::rev_of;

const CHANGED: &str = "the task changed; open it again";

/// Apply every [`Change::RemoveFieldAt`] of one operation: positions count in the unedited
/// resource `cal`, so this comes before any other change of `todo`.
pub(super) fn remove_at(
    todo: &mut Component,
    cal: &Calendar,
    changes: &[Change],
) -> Result<(), EditError> {
    let mut gone = BTreeSet::new();
    let mut now = None;
    let fields = read_fields(todo);
    for change in changes {
        let Change::RemoveFieldAt { index, rev } = change else {
            continue;
        };
        if now.get_or_insert_with(|| rev_of(&serialize(cal))) != rev {
            return Err(unsupported(CHANGED));
        }
        let index = *index as usize;
        let field = fields.get(index).ok_or_else(|| unsupported(CHANGED))?;
        if field.unclear.is_none() {
            return Err(unsupported(format!(
                "remove \"{}\" by its name",
                field.name
            )));
        }
        if !gone.insert(index) {
            return Err(unsupported(CHANGED));
        }
    }
    if gone.is_empty() {
        return Ok(());
    }
    let at = Cell::new(0);
    todo.remove_props_where(|p| p.name == FIELD && gone.contains(&at.replace(at.get() + 1)));
    Ok(())
}

/// What the next stamp takes from the occurrence `todo` holds, so ask before its dates or stamp
/// change: UID, stamp and the date left. That date is the series', so moving this occurrence's
/// due on one device changes nothing.
pub(super) fn leaving(todo: &Component) -> String {
    let date_of = if series_due(todo).is_some() {
        SERIES_DUE
    } else {
        due_or_start(todo)
    };
    let previous = stamp_of(todo).unwrap_or_default();
    [raw(todo, "UID"), &previous, raw(todo, date_of)].join("\n")
}

fn raw<'a>(todo: &'a Component, name: &str) -> &'a str {
    todo.prop(name).map_or("", |p| p.value.as_str())
}

fn due_or_start(todo: &Component) -> &'static str {
    if todo.prop("DUE").is_some() {
        "DUE"
    } else {
        "DTSTART"
    }
}

/// Empty the "this time" values; a field of unclear kind keeps its line.
pub(super) fn empty_this_time(todo: &mut Component) {
    for p in &mut todo.props {
        if p.name == FIELD && kind_of(p) == Some(Per::Occurrence) && !p.value.is_empty() {
            p.set_value("");
        }
    }
}

/// The live task has moved on to another occurrence, its new dates written: empty its "this
/// time" values and stamp it. A field of unclear kind keeps its line. The stamp is made from
/// `left` (see [`leaving`]), the date entered and, for a member that advances with its parent,
/// the parent's new stamp: two devices reaching the same occurrence write the same.
pub(super) fn next_occurrence(todo: &mut Component, left: &str, parent: Option<&str>) {
    let entered = raw(todo, due_or_start(todo));
    let of = [left, entered, parent.unwrap_or("")].join("\n");
    let stamp: String = Sha256::digest(of.as_bytes())[..16]
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    empty_this_time(todo);
    match todo.prop_mut(OCCURRENCE) {
        Some(p) => p.set_value(&stamp),
        None => todo.insert_prop(Property::new(OCCURRENCE, Vec::new(), &stamp), None),
    }
}

/// The name, and the fields of the unedited task that carry it.
fn looked_up<'a>(
    before: &'a [CustomField],
    name: &str,
) -> Result<(String, Vec<&'a CustomField>), EditError> {
    let name = check_name(name).map_err(unsupported)?;
    let found = before
        .iter()
        .filter(|f| same_name(&f.name, &name))
        .collect();
    Ok((name, found))
}

/// The position among `todo`'s properties of the field called `name`.
fn position(todo: &Component, name: &str) -> Option<usize> {
    let index = read_fields(todo)
        .iter()
        .position(|f| same_name(&f.name, name))?;
    todo.props
        .iter()
        .enumerate()
        .filter(|(_, p)| p.name == FIELD)
        .nth(index)
        .map(|(i, _)| i)
}

/// Refuse a change made for another occurrence than the task's.
fn check_stamp(todo: &Component, name: &str, stamp: Option<&str>) -> Result<(), EditError> {
    if stamp == stamp_of(todo).as_deref() {
        return Ok(());
    }
    Err(unsupported(format!(
        "\"{name}\" was for an occurrence that is now completed"
    )))
}

fn per_param(per: Per) -> Param {
    Param {
        name: "X-PER".into(),
        values: vec![
            match per {
                Per::Series => "SERIES",
                Per::Occurrence => "OCCURRENCE",
            }
            .into(),
        ],
    }
}

/// Append a field after the last one.
fn add(todo: &mut Component, name: &str, value: &str, per: Per) -> Result<(), EditError> {
    if todo.props_named(FIELD).count() >= MAX_FIELDS {
        return Err(unsupported(format!(
            "a task has at most {MAX_FIELDS} fields"
        )));
    }
    let params = vec![
        Param {
            name: "X-NAME".into(),
            values: vec![name.into()],
        },
        per_param(per),
    ];
    todo.insert_prop_after_last(Property::new(FIELD, params, &escape_text(value)), FIELD);
    Ok(())
}

/// [`Change::SetField`]. `before` is the task's fields as the operation found them.
pub(super) fn set(
    todo: &mut Component,
    before: &[CustomField],
    name: &str,
    value: Option<&str>,
    per: Option<Per>,
    stamp: Option<&str>,
) -> Result<(), EditError> {
    let (name, found) = looked_up(before, name)?;
    if found.len() > 1 {
        return Err(unsupported(format!(
            "two fields are named \"{name}\"; remove one on the edit card"
        )));
    }
    let at = position(todo, &name);
    let stored = at.map(|i| kind_of(&todo.props[i]));
    if stored == Some(None) && per.is_none() {
        return Err(unsupported(format!(
            "\"{name}\": choose this time or every time first"
        )));
    }
    let result = per.or(stored.flatten()).unwrap_or(Per::Occurrence);
    if tied_to_occurrence(stored, Some(result)) {
        check_stamp(todo, &name, stamp)?;
    }
    if let Some(v) = value {
        check_value(v).map_err(unsupported)?;
    }
    let Some(i) = at else {
        return add(todo, &name, value.unwrap_or(""), result);
    };
    let p = &mut todo.props[i];
    // The value of a field with an unclear kind never comes back as a current one.
    let value = if stored == Some(None) {
        Some(value.unwrap_or(""))
    } else {
        value
    };
    if let Some(v) = value
        && unescape_text(&p.value) != v
    {
        p.set_value(&escape_text(v));
    }
    if stored != Some(Some(result)) {
        let is_per = |a: &Param| a.name == "X-PER";
        let first = p.params.iter().position(is_per);
        let mut params = p.params.clone();
        params.retain(|a| !is_per(a));
        params.insert(first.unwrap_or(params.len()), per_param(result));
        p.set_params(params);
    }
    Ok(())
}

/// [`Change::RemoveField`].
pub(super) fn remove(
    todo: &mut Component,
    before: &[CustomField],
    name: &str,
    stamp: Option<&str>,
) -> Result<(), EditError> {
    let (name, found) = looked_up(before, name)?;
    if found.len() > 1 || found.iter().any(|f| f.unclear.is_some()) {
        return Err(unsupported(format!(
            "\"{name}\" is unclear; remove it on the edit card"
        )));
    }
    let Some(i) = position(todo, &name) else {
        return Err(unsupported(format!("there is no field named \"{name}\"")));
    };
    if tied_to_occurrence(Some(kind_of(&todo.props[i])), None) {
        check_stamp(todo, &name, stamp)?;
    }
    let at = Cell::new(0);
    todo.remove_props_where(|_| at.replace(at.get() + 1) == i);
    Ok(())
}

/// The fields of a new task, checked as one list.
pub(super) fn add_new(todo: &mut Component, fields: &[NewField]) -> Result<(), EditError> {
    let mut names: Vec<String> = Vec::new();
    for field in fields {
        let name = check_name(&field.name).map_err(unsupported)?;
        check_value(&field.value).map_err(unsupported)?;
        if names.iter().any(|n| same_name(n, &name)) {
            return Err(unsupported(format!("two fields are named \"{name}\"")));
        }
        add(
            todo,
            &name,
            &field.value,
            field.per.unwrap_or(Per::Occurrence),
        )?;
        names.push(name);
    }
    Ok(())
}
