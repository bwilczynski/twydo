//! Twydo's own storage format (design section 4): plain iCalendar plus `X-TWYDO-*` properties.
//! No 2Do metadata is read here.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use super::alert::{AlertOffset, CustomAlert};
use super::task::{Task, TaskKind, date_field, read_alarms, read_status, text_field};
use crate::ical::value::{IcalDateTime, parse_duration, unescape_text};
use crate::ical::{Calendar, Component};
use crate::model::repeat::End;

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
/// whole number of minutes, zero or before. A zero offset has no [`AlertOffset`], so it reads
/// as [`CustomAlert::Unsupported`].
pub(crate) fn custom_alert(todo: &Component) -> CustomAlert {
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

/// What the component of one task says that classification needs.
struct Facts {
    has_2do_metadata: bool,
    extra_components: bool,
    extra_uids: bool,
    status: Option<String>,
    /// The first parent link, as the reader takes it.
    parent: Option<String>,
    parent_links: usize,
}

fn facts(cal: &Calendar) -> Option<Facts> {
    let todos: Vec<&Component> = cal.root.children_named("VTODO").collect();
    let master = todos
        .iter()
        .find(|t| t.prop("RECURRENCE-ID").is_none())
        .or(todos.first())?;
    let links: Vec<String> = master
        .props_named("RELATED-TO")
        .filter(|p| {
            p.param("RELTYPE")
                .is_none_or(|r| r.eq_ignore_ascii_case("PARENT"))
        })
        .map(|p| p.value.trim().to_string())
        .collect();
    Some(Facts {
        parent: links.first().cloned(),
        parent_links: links.len(),
        has_2do_metadata: master.prop("X-2DOAPP-METADATA").is_some(),
        extra_uids: master.props_named("UID").nth(1).is_some(),
        extra_components: todos.len() > 1
            || ["RECURRENCE-ID", "RDATE", "EXDATE"]
                .iter()
                .any(|n| master.prop(n).is_some()),
        status: master
            .prop("STATUS")
            .map(|p| p.value.trim().to_ascii_uppercase()),
    })
}

/// Whether an `UNTIL` has the form its anchor needs (design section 4).
pub(crate) fn until_fits(anchor: &IcalDateTime, until: &IcalDateTime) -> bool {
    matches!(
        (anchor, until),
        (IcalDateTime::Date(_), IcalDateTime::Date(_))
            | (IcalDateTime::Floating(_), IcalDateTime::Floating(_))
            | (
                IcalDateTime::Utc(_) | IcalDateTime::Zoned { .. },
                IcalDateTime::Utc(_)
            )
    )
}

/// Why `rule` cannot be written back, when its `UNTIL` does not take the form of the anchor.
fn repeat_problem(raw: &str, anchor: Option<&IcalDateTime>) -> Option<String> {
    let rule = match crate::recur::parse_strict(raw) {
        Ok(r) => r,
        Err(e) => return Some(e.to_string()),
    };
    let Some(anchor) = anchor else {
        return Some("no date".to_string());
    };
    let End::Until(until) = &rule.end else {
        return None;
    };
    let fits = until_fits(anchor, until);
    (!fits).then(|| "UNTIL does not match the form of the start or due date".to_string())
}

/// Whether `due` is strictly after `start`. Instants are compared for UTC and zoned values;
/// without a configured zone, a floating value only compares with a floating one and a date
/// only with a date. Anything else, or an unknown zone, does not fit.
fn start_before_due(start: &IcalDateTime, due: &IcalDateTime) -> bool {
    use IcalDateTime::{Date, Floating, Utc, Zoned};
    match (start, due) {
        (Date(s), Date(d)) => d > s,
        (Floating(s), Floating(d)) => d > s,
        (Utc(_) | Zoned { .. }, Utc(_) | Zoned { .. }) => {
            match (crate::recur::instant(start), crate::recur::instant(due)) {
                (Ok(s), Ok(d)) => d > s,
                _ => false,
            }
        }
        _ => false,
    }
}

/// Cross-file checks of the new format (design section 10): marks what Twydo does not write
/// as blocked, and fixes `parent` for display. `sources` holds the bytes of every loaded file.
///
/// Each task gets the first reason that applies, in the order of the design; the structural
/// fixes to `parent` (not found, cycle, third level) apply regardless, so the tree stays
/// displayable. Earlier results are discarded first, so this can run again after a change.
pub fn classify(tasks: &mut [Task], sources: &HashMap<PathBuf, Vec<u8>>) {
    let mut reasons: Vec<Option<String>> = vec![None; tasks.len()];
    // Facts that come from each task's own file (reasons 1 to 4).
    for (t, reason) in tasks.iter_mut().zip(&mut reasons) {
        t.blocked = None;
        let f = sources
            .get(&t.path)
            .and_then(|b| crate::ical::parse(b).ok())
            .and_then(|c| facts(&c));
        let Some(f) = f else {
            // Fail closed: nothing is known about this task, so it is not written.
            t.parent = None;
            *reason = Some("unreadable".to_string());
            continue;
        };
        // Display fixes of an earlier run are undone.
        t.parent = f.parent.clone();
        *reason = if f.has_2do_metadata {
            Some("2Do format".to_string())
        } else if f.extra_components {
            Some("recurrence overrides or extra dates are not supported".to_string())
        } else if f.extra_uids {
            Some("more than one UID".to_string())
        } else if f.status.as_deref() == Some("IN-PROCESS") {
            Some("status in progress is not supported".to_string())
        } else if f.status.as_deref() == Some("CANCELLED") {
            Some("cancelled".to_string())
        } else if f.parent_links > 1 {
            Some("more than one parent".to_string())
        } else {
            None
        };
    }
    // Reason 5: a UID in more than one resource is nobody's parent.
    let mut counts: HashMap<&str, usize> = HashMap::new();
    for t in tasks.iter().filter(|t| !t.uid.is_empty()) {
        *counts.entry(&t.uid).or_default() += 1;
    }
    let duplicated: HashSet<String> = counts
        .into_iter()
        .filter(|&(_, n)| n > 1)
        .map(|(u, _)| u.to_string())
        .collect();
    for (t, reason) in tasks.iter().zip(&mut reasons) {
        if reason.is_none() && duplicated.contains(&t.uid) {
            *reason = Some("duplicate UID".to_string());
        }
    }
    // Reason 6: the repeat rule.
    for (t, reason) in tasks.iter().zip(&mut reasons) {
        if let (None, Some(raw)) = (&*reason, &t.rrule) {
            let anchor = t.due.as_ref().or(t.start.as_ref());
            if let Some(why) = repeat_problem(raw, anchor) {
                *reason = Some(format!("repeat rule not supported: {why}"));
            }
        }
    }
    // Reasons 7 to 9: the tree. A parent is a unique, loaded UID.
    let known: HashSet<String> = tasks
        .iter()
        .filter(|t| !t.uid.is_empty() && !duplicated.contains(&t.uid))
        .map(|t| t.uid.clone())
        .collect();
    let mut missing = vec![false; tasks.len()];
    for (t, gone) in tasks.iter_mut().zip(&mut missing) {
        if t.parent.as_ref().is_some_and(|p| !known.contains(p)) {
            t.parent = None;
            *gone = true;
        }
    }
    let mut parent_of: HashMap<String, Option<String>> = HashMap::new();
    for t in tasks.iter().filter(|t| !duplicated.contains(&t.uid)) {
        parent_of.insert(t.uid.clone(), t.parent.clone());
    }
    // Cycles: a chain that returns to the task it started from.
    let in_cycle: HashSet<String> = parent_of
        .keys()
        .filter(|start| {
            let mut seen = HashSet::new();
            let mut cur = parent_of.get(*start).cloned().flatten();
            while let Some(c) = cur {
                if &c == *start {
                    return true;
                }
                if !seen.insert(c.clone()) {
                    return false;
                }
                cur = parent_of.get(&c).cloned().flatten();
            }
            false
        })
        .cloned()
        .collect();
    for u in &in_cycle {
        parent_of.insert(u.clone(), None);
    }
    for (i, t) in tasks.iter_mut().enumerate() {
        let unique = !duplicated.contains(&t.uid);
        let structural = if missing[i] {
            Some("parent not found")
        } else if unique && in_cycle.contains(&t.uid) {
            t.parent = None;
            Some("parent cycle")
        } else if let Some(p) = t.parent.clone().filter(|_| unique) {
            // A task whose parent has a parent is on the third level: show it under the top.
            if parent_of.get(&p).is_some_and(|g| g.is_some()) {
                let mut top = p;
                while let Some(Some(up)) = parent_of.get(&top) {
                    top = up.clone();
                }
                t.parent = Some(top);
                Some("third level")
            } else {
                None
            }
        } else {
            None
        };
        if reasons[i].is_none() {
            reasons[i] = structural.map(str::to_string);
        }
    }
    // Reason 10: start and due.
    for (t, reason) in tasks.iter().zip(&mut reasons) {
        if let (None, Some(s), Some(d)) = (&*reason, &t.start, &t.due)
            && !start_before_due(s, d)
        {
            *reason = Some("start and due do not fit together".to_string());
        }
    }
    for (t, reason) in tasks.iter_mut().zip(reasons) {
        t.blocked = reason;
    }
}
