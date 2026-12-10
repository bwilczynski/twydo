//! Twydo's own storage format (design section 4): plain iCalendar plus `X-TWYDO-*` properties.
//! No 2Do metadata is read here.

use std::path::Path;

use super::alert::{AlertOffset, CustomAlert};
use super::task::{Task, TaskKind, date_field, read_alarms, read_status, text_field};
use crate::ical::value::{parse_duration, unescape_text};
use crate::ical::{Calendar, Component};

/// Reads the task of one calendar resource: its master VTODO, picked as the legacy reader does.
/// Blocking is left to [`classify`].
pub fn tasks_from_calendar(cal: &Calendar, collection: &str, path: &Path) -> Vec<Task> {
    let todos: Vec<&Component> = cal.root.children_named("VTODO").collect();
    let master = todos
        .iter()
        .find(|t| t.prop("RECURRENCE-ID").is_none())
        .or(todos.first());
    match master {
        Some(m) => vec![read_todo(m, collection, path)],
        None => Vec::new(),
    }
}

fn read_todo(c: &Component, collection: &str, path: &Path) -> Task {
    let mut warnings = Vec::new();
    let uid = match c.prop("UID") {
        Some(p) => p.value.trim().to_string(),
        None => {
            warnings.push("missing UID".to_string());
            String::new()
        }
    };
    let summary = text_field(c, "SUMMARY").unwrap_or_else(|| {
        warnings.push("missing SUMMARY".to_string());
        String::new()
    });
    let due = date_field(c, "DUE", &mut warnings);
    let start = date_field(c, "DTSTART", &mut warnings);
    let completed = date_field(c, "COMPLETED", &mut warnings);
    let created = date_field(c, "CREATED", &mut warnings);
    let last_modified = date_field(c, "LAST-MODIFIED", &mut warnings);
    let status = read_status(c, &mut warnings);
    let parent = c
        .props_named("RELATED-TO")
        .find(|p| {
            p.param("RELTYPE")
                .is_none_or(|r| r.eq_ignore_ascii_case("PARENT"))
        })
        .map(|p| p.value.trim().to_string());

    let from_completion = match c.prop("X-TWYDO-REPEAT-FROM") {
        None => false,
        Some(p) if p.value.trim().eq_ignore_ascii_case("COMPLETION") => true,
        Some(p) => {
            warnings.push(format!("invalid X-TWYDO-REPEAT-FROM: {}", p.value.trim()));
            false
        }
    };
    let order = c.prop("X-TWYDO-ORDER").and_then(|p| {
        let v = p.value.trim().parse::<i64>().ok();
        if v.is_none() {
            warnings.push(format!("invalid X-TWYDO-ORDER: {}", p.value.trim()));
        }
        v
    });
    let start_day = c.prop("X-TWYDO-START-DAY").and_then(|p| {
        let v = p
            .value
            .trim()
            .parse::<u32>()
            .ok()
            .filter(|d| (1..=31).contains(d));
        if v.is_none() {
            warnings.push(format!("invalid X-TWYDO-START-DAY: {}", p.value.trim()));
        }
        v
    });
    let copy_of = c
        .prop("X-TWYDO-COPY-OF")
        .map(|p| unescape_text(&p.value).trim().to_string());

    let alarms = read_alarms(c, &mut warnings);
    Task {
        uid,
        collection: collection.to_string(),
        path: path.to_path_buf(),
        summary,
        description: text_field(c, "DESCRIPTION"),
        due,
        start,
        status,
        completed,
        created,
        last_modified,
        rrule: c.prop("RRULE").map(|p| p.value.trim().to_string()),
        parent,
        kind: TaskKind::Task,
        alarms,
        custom_alert: custom_alert(c),
        meta: Default::default(),
        from_completion,
        warnings,
        blocked: None,
        copy_of,
        order,
        start_day,
    }
}

/// The single alert Twydo edits: exactly one VALARM with a relative `RELATED=END` trigger of a
/// whole number of minutes, zero or before. A zero offset has no [`AlertOffset`], so it is
/// kept as it is.
fn custom_alert(todo: &Component) -> CustomAlert {
    let alarms: Vec<_> = todo.children_named("VALARM").collect();
    let [a] = alarms.as_slice() else {
        return if alarms.is_empty() {
            CustomAlert::None
        } else {
            CustomAlert::Unsupported
        };
    };
    let editable = a.prop("TRIGGER").and_then(|p| {
        let is_dt = p
            .param("VALUE")
            .is_some_and(|v| v.eq_ignore_ascii_case("DATE-TIME"));
        let end = p
            .param("RELATED")
            .is_some_and(|r| r.eq_ignore_ascii_case("END"));
        if is_dt || !end {
            return None;
        }
        let secs = parse_duration(p.value.trim()).ok()?.num_seconds();
        if secs > 0 || secs % 60 != 0 {
            return None;
        }
        AlertOffset::new(u32::try_from(-secs / 60).ok()?)
    });
    editable.map_or(CustomAlert::Unsupported, CustomAlert::One)
}

/// Cross-file checks of the new format; a no-op for now.
pub fn classify(_tasks: &mut [Task]) {}
