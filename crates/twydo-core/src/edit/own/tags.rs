//! Writing tags (tags design, sections 3, 4 and 6).

use std::cell::Cell;

use super::unsupported;
use crate::edit::{Change, EditError};
use crate::ical::value::{escape_text, unescape_text};
use crate::ical::{Component, Property};
use crate::model::tags::{CATEGORIES, MAX_TAGS, check_tag, read_tags, same_tag, segments};

/// Whether an operation of `changes` on a task with `tags` writes anything: any change that is
/// not a tag change does.
pub fn has_effect(tags: &[String], changes: &[Change]) -> bool {
    let there = |name: &str| tags.iter().any(|t| same_tag(t, name));
    changes.iter().any(|c| match c {
        Change::AddTag { name } => !there(name),
        Change::RemoveTag { name } => there(name),
        _ => true,
    })
}

/// Every tag change of one operation: removals, then additions, then the limit.
pub(super) fn apply(todo: &mut Component, changes: &[Change]) -> Result<(), EditError> {
    let mut added = Vec::new();
    let mut removed = Vec::new();
    for change in changes {
        match change {
            Change::AddTag { name } => added.push(name.as_str()),
            Change::RemoveTag { name } => removed.push(name.as_str()),
            _ => {}
        }
    }
    if let Some(name) = added
        .iter()
        .find(|a| removed.iter().any(|r| same_tag(a, r)))
    {
        return Err(unsupported(format!(
            "\"{}\" is both added and removed",
            name.trim()
        )));
    }
    for name in removed {
        remove(todo, name);
    }
    let mut tags = read_tags(todo);
    let had = tags.len();
    for name in added {
        if tags.iter().any(|t| same_tag(t, name)) {
            continue;
        }
        tags.push(check_tag(name).map_err(unsupported)?);
    }
    if tags.len() == had {
        return Ok(());
    }
    if tags.len() > MAX_TAGS {
        return Err(unsupported(format!("a task has at most {MAX_TAGS} tags")));
    }
    append(todo, &tags[had..]);
    Ok(())
}

fn blank(segment: &str) -> bool {
    unescape_text(segment).trim().is_empty()
}

/// Take every value that is the tag `name` off every line; the other values stay as written.
fn remove(todo: &mut Component, name: &str) {
    // Blank values are no tags.
    if name.trim().is_empty() {
        return;
    }
    let mut emptied = Vec::new();
    for (i, p) in todo.props.iter_mut().enumerate() {
        if !p.name.eq_ignore_ascii_case(CATEGORIES) {
            continue;
        }
        let all = segments(&p.value);
        let kept: Vec<&str> = all
            .iter()
            .copied()
            .filter(|s| !same_tag(&unescape_text(s), name))
            .collect();
        if kept.len() == all.len() {
            continue;
        }
        if kept.iter().all(|s| blank(s)) {
            emptied.push(i);
        } else {
            let value = kept.join(",");
            p.set_value(&value);
        }
    }
    let at = Cell::new(0);
    todo.remove_props_where(|_| emptied.contains(&at.replace(at.get() + 1)));
}

/// Whether a value can follow this one: not after a backslash that would take the comma.
fn open_ended(value: &str) -> bool {
    value.chars().rev().take_while(|&c| c == '\\').count() % 2 == 0
}

/// Put `tags` on the first line without parameters, else on a new line after the last one, so
/// that they take no language that is not theirs.
fn append(todo: &mut Component, tags: &[String]) {
    let new: Vec<String> = tags.iter().map(|t| escape_text(t)).collect();
    let new = new.join(",");
    let plain = todo.props.iter_mut().find(|p| {
        p.name.eq_ignore_ascii_case(CATEGORIES) && p.params.is_empty() && open_ended(&p.value)
    });
    match plain {
        Some(p) if p.value.is_empty() => p.set_value(&new),
        Some(p) => {
            let value = format!("{},{new}", p.value);
            p.set_value(&value);
        }
        None => {
            let line = Property::new(CATEGORIES, Vec::new(), &new);
            todo.insert_prop_after_last(line, CATEGORIES);
        }
    }
}
