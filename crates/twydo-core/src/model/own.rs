//! Twydo's own storage format (design section 4): plain iCalendar plus `X-TWYDO-*` properties.
//! No 2Do metadata is read here.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use super::alert::{AlertOffset, CustomAlert};
use super::fields::{FIELD, read_fields, stamp_of};
use super::tags::read_tags;
use super::task::{Status, Task, Trigger, date_field, read_alarms, read_status, text_field};
use crate::ical::value::{IcalDateTime, parse_date_time, parse_duration, unescape_text};
use crate::ical::{Calendar, Component};
use crate::model::repeat::{End, Freq};
use chrono::{LocalResult, NaiveDateTime, TimeZone, Utc};
use chrono_tz::Tz;

/// Reads the task of one calendar resource: its master VTODO, picked as the legacy reader does.
/// Blocking is left to [`classify`].
pub fn tasks_from_calendar(cal: &Calendar, collection: &str, path: &Path) -> Vec<Task> {
    match master_todo(cal) {
        Some(m) => vec![read_todo(m, collection, path)],
        None => Vec::new(),
    }
}

/// The master VTODO of a resource, as the reader picks it.
pub(crate) fn master_todo(cal: &Calendar) -> Option<&Component> {
    let mut todos = cal.root.children_named("VTODO");
    let first = todos.next()?;
    if first.prop("RECURRENCE-ID").is_none() {
        return Some(first);
    }
    cal.root
        .children_named("VTODO")
        .find(|t| t.prop("RECURRENCE-ID").is_none())
        .or(Some(first))
}

/// Whether a `RELATED-TO` property is a parent link as the reader takes it: `RELTYPE=PARENT`
/// or no `RELTYPE`.
pub(crate) fn is_parent_link(p: &crate::ical::Property) -> bool {
    p.param("RELTYPE")
        .is_none_or(|r| r.eq_ignore_ascii_case("PARENT"))
}

/// The parent links of a task component, trimmed, in file order.
pub(crate) fn parent_links(todo: &Component) -> Vec<String> {
    todo.props_named("RELATED-TO")
        .filter(|p| is_parent_link(p))
        .map(|p| p.value.trim().to_string())
        .collect()
}

/// Whether the resource belongs to the family of `uid` or is its identity: some `VTODO` in it
/// has that UID or a parent link (the reader's predicate) to it. Other `RELATED-TO` types and
/// 2Do's own identities are not membership. Every `VTODO` counts, not only the master, so an
/// override cannot slip a member in unseen.
pub(crate) fn joins_family(cal: &Calendar, uid: &str) -> bool {
    cal.root.children_named("VTODO").any(|t| {
        t.props_named("UID").any(|p| p.value.trim() == uid)
            || parent_links(t).iter().any(|p| p == uid)
    })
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
    let cancelled = (status == Status::Cancelled)
        .then(|| cancelled_at(c).map(|(_, at)| at))
        .flatten();
    let parent = parent_links(c).into_iter().next();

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
        let v = parse_start_day(&p.value);
        if v.is_none() {
            warnings.push(format!("invalid X-TWYDO-START-DAY: {}", p.value.trim()));
        }
        v
    });
    let copy_of = c
        .prop("X-TWYDO-COPY-OF")
        .filter(|_| status != Status::Cancelled || cancelled_here(c))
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
        cancelled,
        created,
        last_modified,
        rrule: c.prop("RRULE").map(rrule_text),
        parent,
        alarms,
        custom_alert: custom_alert(c),
        from_completion,
        warnings,
        blocked: None,
        copy_of,
        order,
        start_day,
        series_due: series_due(c),
        fields: read_fields(c),
        occurrence: stamp_of(c),
        tags: read_tags(c),
    }
}

/// The due the series gives this occurrence, kept while its due is moved on its own.
pub(crate) const SERIES_DUE: &str = "X-TWYDO-SERIES-DUE";

/// The value of [`SERIES_DUE`], when it counts: there is exactly one, it parses, its single
/// `X-TWYDO-FOR` is the current `DUE` value, and the task has a supported rule that selects it.
/// It has at most one `TZID` and `VALUE`, and no `TZID` on a UTC value. A zone Twydo does not
/// know counts only when `DUE` carries the same one or is a date.
/// Otherwise it is ignored and never blocks the task. The one reader.
pub(crate) fn series_due(todo: &Component) -> Option<IcalDateTime> {
    let mut all = todo.props_named(SERIES_DUE);
    let (Some(p), None) = (all.next(), all.next()) else {
        return None;
    };
    let mut written_for = p
        .params
        .iter()
        .filter(|a| a.name.eq_ignore_ascii_case("X-TWYDO-FOR"))
        .flat_map(|a| &a.values);
    let (Some(written_for), None) = (written_for.next(), written_for.next()) else {
        return None;
    };
    if written_for != todo.prop("DUE")?.value.trim() {
        return None;
    }
    let values = |name: &str| {
        p.params
            .iter()
            .filter(|a| a.name.eq_ignore_ascii_case(name))
            .map(|a| a.values.len().max(1))
            .sum::<usize>()
    };
    if values("TZID") > 1 || values("VALUE") > 1 {
        return None;
    }
    let value = parse_date_time(p).ok()?;
    match &value {
        IcalDateTime::Utc(_) if p.param("TZID").is_some() => return None,
        IcalDateTime::Zoned { tzid, .. }
            if tzid.parse::<chrono_tz::Tz>().is_err()
                && todo.prop("DUE")?.param("TZID") != Some(tzid.as_str())
                // A one-off date without a time drops the zone from `DUE`.
                && !parse_date_time(todo.prop("DUE")?).is_ok_and(|d| d.is_date_only()) =>
        {
            return None;
        }
        _ => {}
    }
    let raw = rrule_text(todo.prop("RRULE")?);
    let from_completion = todo
        .prop("X-TWYDO-REPEAT-FROM")
        .is_some_and(|p| p.value.trim().eq_ignore_ascii_case("COMPLETION"));
    if repeat_problem(&raw, Some(&value), from_completion).is_some() {
        return None;
    }
    let rule = crate::recur::parse_strict(&raw).ok()?;
    crate::recur::selects(&rule, crate::recur::date_of(&value))
        .ok()?
        .then_some(value)
}

/// The single alert Twydo edits: exactly one VALARM with a relative `RELATED=END` trigger of a
/// whole number of minutes, zero or before. A zero offset reads as [`CustomAlert::AtDue`].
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
        let minutes = u32::try_from(-secs / 60).ok()?;
        Some(AlertOffset::new(minutes).map_or(CustomAlert::AtDue, CustomAlert::One))
    });
    editable.unwrap_or(CustomAlert::Unsupported)
}

/// What the component of one task says that classification needs, read from the original
/// component before any field is extracted.
struct Facts {
    has_2do_metadata: bool,
    extra_components: bool,
    extra_uids: bool,
    /// The first singleton property that occurs more than once.
    repeated: Option<String>,
    missing_uid: bool,
    /// The first date property that does not parse.
    invalid_date: Option<String>,
    /// The trimmed `STATUS` value, as written.
    status: Option<String>,
    parent_links: Vec<String>,
    /// Every `UID` property of every task component of the resource, trimmed.
    uids: Vec<String>,
}

/// When Twydo cancelled the task.
pub(crate) const CANCELLED: &str = "X-TWYDO-CANCELLED";

/// The property that tells when a cancelled task was cancelled, and its value: Twydo's own, or
/// for one another program cancelled `COMPLETED`, else the last change.
pub(crate) fn cancelled_at(todo: &Component) -> Option<(&crate::ical::Property, IcalDateTime)> {
    [CANCELLED, "COMPLETED", "LAST-MODIFIED"]
        .into_iter()
        .filter_map(|n| todo.prop(n))
        .find_map(|p| Some((p, crate::ical::value::parse_date_time(p).ok()?)))
}

/// Whether Twydo recorded when it cancelled the task. Of the tasks with a copy link only such a
/// one is a skipped occurrence; one without is a step that another program cancelled.
pub(crate) fn cancelled_here(todo: &Component) -> bool {
    cancelled_at(todo).is_some_and(|(p, _)| p.name.eq_ignore_ascii_case(CANCELLED))
}

/// The text of an RRULE property, as the model and the editors both read it: trimmed.
pub(crate) fn rrule_text(p: &crate::ical::Property) -> String {
    p.value.trim().to_string()
}

const SINGLETONS: [&str; 4] = ["RRULE", "DUE", "DTSTART", "STATUS"];
const DATES: [&str; 5] = ["DUE", "DTSTART", "COMPLETED", "CREATED", "LAST-MODIFIED"];

fn facts(cal: &Calendar) -> Option<Facts> {
    let todos: Vec<&Component> = cal.root.children_named("VTODO").collect();
    let master = master_todo(cal)?;
    let links = parent_links(master);
    let mut repeated = SINGLETONS
        .iter()
        .find(|n| master.props_named(n).nth(1).is_some())
        .map(|n| (*n).to_string());
    if repeated.is_none() {
        let mut seen: HashSet<String> = HashSet::new();
        repeated = master
            .props
            .iter()
            .map(|p| p.name.to_ascii_uppercase())
            .filter(|n| n.starts_with("X-TWYDO-") && n != SERIES_DUE && n != FIELD)
            .find(|n| !seen.insert(n.clone()));
    }
    let master_uids: Vec<String> = master
        .props_named("UID")
        .map(|p| p.value.trim().to_string())
        .collect();
    Some(Facts {
        parent_links: links,
        has_2do_metadata: master.prop("X-2DOAPP-METADATA").is_some(),
        extra_uids: master_uids.len() > 1,
        repeated,
        missing_uid: master_uids.first().is_none_or(|u| u.is_empty()),
        invalid_date: DATES
            .iter()
            .find(|n| {
                master
                    .prop(n)
                    .is_some_and(|p| crate::ical::value::parse_date_time(p).is_err())
            })
            .map(|n| (*n).to_string()),
        extra_components: todos.len() > 1
            || ["RECURRENCE-ID", "RDATE", "EXDATE"]
                .iter()
                .any(|n| master.prop(n).is_some()),
        status: master.prop("STATUS").map(|p| p.value.trim().to_string()),
        uids: todos
            .iter()
            .flat_map(|t| t.props_named("UID"))
            .map(|p| p.value.trim().to_string())
            .filter(|u| !u.is_empty())
            .collect(),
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

/// The remembered day of `X-TWYDO-START-DAY`: 1 to 31, otherwise none. The one reader, for the
/// model and the editors.
pub(crate) fn parse_start_day(raw: &str) -> Option<u32> {
    raw.trim()
        .parse::<u32>()
        .ok()
        .filter(|d| (1..=31).contains(d))
}

/// Why `rule` cannot be written back, when its `UNTIL` does not take the form of the anchor.
pub(crate) fn repeat_problem(
    raw: &str,
    anchor: Option<&IcalDateTime>,
    from_completion: bool,
) -> Option<String> {
    let rule = match crate::recur::parse_strict(raw) {
        Ok(r) => r,
        Err(e) => return Some(e.to_string()),
    };
    // A plain monthly or yearly rule (no day or date) repeats after done only (section 7).
    if !from_completion
        && matches!(crate::recur::shape(&rule), Ok(crate::recur::Shape::Every))
        && matches!(rule.freq, Freq::Monthly | Freq::Yearly)
    {
        return Some("a monthly or yearly repeat without a day repeats after done only".into());
    }
    let Some(anchor) = anchor else {
        return Some("no date".to_string());
    };
    let End::Until(until) = &rule.end else {
        return None;
    };
    let fits = until_fits(anchor, until);
    (!fits).then(|| "UNTIL does not match the form of the start or due date".to_string())
}

/// The instant of a date-time: a floating value, or one in a zone this build does not know,
/// is local time in `tz` (design section 4). A date has none.
pub(crate) fn instant_in(v: &IcalDateTime, tz: Tz) -> Option<chrono::DateTime<Utc>> {
    let local = |l: &NaiveDateTime| match tz.from_local_datetime(l) {
        LocalResult::Single(t) | LocalResult::Ambiguous(t, _) => Some(t.with_timezone(&Utc)),
        LocalResult::None => crate::recur::instant(&IcalDateTime::Zoned {
            local: *l,
            tzid: tz.name().to_string(),
        })
        .ok(),
    };
    match v {
        IcalDateTime::Date(_) => None,
        IcalDateTime::Utc(t) => Some(*t),
        IcalDateTime::Floating(l) => local(l),
        IcalDateTime::Zoned { local: l, tzid } => match tzid.parse::<Tz>() {
            Ok(_) => crate::recur::instant(v).ok(),
            Err(_) => local(l),
        },
    }
}

/// Whether `due` is strictly after `start`: dates compare with dates; date-times compare as
/// instants, floating and unknown-zone values being read in `tz`. A date and a date-time never
/// fit together.
fn start_before_due(start: &IcalDateTime, due: &IcalDateTime, tz: Tz) -> bool {
    match (start, due) {
        (IcalDateTime::Date(s), IcalDateTime::Date(d)) => d > s,
        (IcalDateTime::Date(_), _) | (_, IcalDateTime::Date(_)) => false,
        _ => match (instant_in(start, tz), instant_in(due, tz)) {
            (Some(s), Some(d)) => d > s,
            _ => false,
        },
    }
}

fn unknown_zone_warning(v: &IcalDateTime) -> Option<String> {
    match v {
        IcalDateTime::Zoned { tzid, .. } if tzid.parse::<Tz>().is_err() => {
            Some(format!("unknown time zone {tzid}, read as local time"))
        }
        _ => None,
    }
}

/// Cross-file checks of the new format (design section 10): marks what Twydo does not write
/// as blocked, and fixes `parent` for display. `sources` holds the bytes of every loaded file;
/// `tz` is the configured zone.
///
/// Each task gets the first reason that applies, in this order:
///
/// 1. 2Do format; 2. recurrence overrides, `RDATE`/`EXDATE`, or more than one `UID`;
/// 3. a repeated singleton property; 4. a missing `UID`; 5. a date that does not parse;
/// 6. a `STATUS` Twydo does not write (`IN-PROCESS`, anything but `NEEDS-ACTION`, `COMPLETED` and
///    `CANCELLED`); 7. more than one parent; 8. a duplicate `UID`; 9. a repeat rule not
///    supported (with its repeat mode); 10. parent not found or in another list; 11. parent
///    cycle; 12. third level; 13. start and due do not fit.
///
/// Identity exclusion (a duplicate or multiple `UID` is nobody's parent) and the structural
/// fixes to `parent` apply regardless of the reason shown, so the tree stays displayable.
/// Earlier results are discarded first, so this can run again after a change.
///
/// Returns the parent links of each file and the UIDs found in more than one.
pub fn classify(
    tasks: &mut [Task],
    sources: &HashMap<PathBuf, Vec<u8>>,
    tz: Tz,
) -> (HashMap<PathBuf, Vec<String>>, HashSet<String>) {
    let mut reasons: Vec<Option<String>> = vec![None; tasks.len()];
    let mut paths_of: HashMap<String, HashSet<PathBuf>> = HashMap::new();
    let mut multi_uid: HashSet<String> = HashSet::new();
    let mut resource_facts = HashMap::with_capacity(sources.len());
    for (path, bytes) in sources {
        let Some(f) = crate::ical::parse(bytes).ok().and_then(|c| facts(&c)) else {
            continue;
        };
        if f.uids.len() > 1 {
            multi_uid.extend(f.uids.iter().cloned());
        }
        for u in &f.uids {
            paths_of.entry(u.clone()).or_default().insert(path.clone());
        }
        resource_facts.insert(path.clone(), f);
    }
    for t in tasks.iter().filter(|t| !t.uid.is_empty()) {
        paths_of
            .entry(t.uid.clone())
            .or_default()
            .insert(t.path.clone());
    }
    // A UID in more than one resource, or beside another UID, is nobody's parent.
    let duplicated: HashSet<String> = paths_of
        .iter()
        .filter(|(_, p)| p.len() > 1)
        .map(|(u, _)| u.clone())
        .collect();
    let ambiguous: HashSet<String> = duplicated.union(&multi_uid).cloned().collect();
    // Facts that come from each task's own file.
    for (t, reason) in tasks.iter_mut().zip(&mut reasons) {
        t.blocked = None;
        let Some(f) = resource_facts.get(&t.path) else {
            // Fail closed: nothing is known about this task, so it is not written.
            t.parent = None;
            *reason = Some("unreadable".to_string());
            continue;
        };
        // Display fixes of an earlier run are undone.
        t.parent = f.parent_links.first().cloned();
        *reason = if f.has_2do_metadata {
            Some("2Do format".to_string())
        } else if f.extra_components {
            Some("recurrence overrides or extra dates are not supported".to_string())
        } else if f.extra_uids {
            Some("more than one UID".to_string())
        } else if let Some(name) = &f.repeated {
            Some(format!("repeated {name}"))
        } else if f.missing_uid {
            Some("missing UID".to_string())
        } else if let Some(name) = &f.invalid_date {
            Some(format!("invalid {name}"))
        } else {
            let status = f.status.as_deref().map(str::to_ascii_uppercase);
            match status.as_deref() {
                None | Some("NEEDS-ACTION" | "COMPLETED" | "CANCELLED") => {
                    if f.parent_links.len() > 1 {
                        Some("more than one parent".to_string())
                    } else {
                        None
                    }
                }
                Some("IN-PROCESS") => Some("status in progress is not supported".to_string()),
                Some(_) => Some(format!(
                    "status {} is not supported",
                    f.status.as_deref().unwrap_or_default()
                )),
            }
        };
    }
    // Duplicate UIDs.
    for (t, reason) in tasks.iter().zip(&mut reasons) {
        if reason.is_none() && duplicated.contains(&t.uid) {
            *reason = Some("duplicate UID".to_string());
        }
    }
    // The repeat rule, with its repeat mode.
    for (t, reason) in tasks.iter().zip(&mut reasons) {
        if let (None, Some(raw)) = (&*reason, &t.rrule)
            && let Some(why) = repeat_problem(raw, t.series_anchor(), t.from_completion)
        {
            *reason = Some(format!("repeat rule not supported: {why}"));
        }
    }
    // The tree. A parent is a unique, loaded UID in the same collection.
    let known: HashMap<String, String> = tasks
        .iter()
        .filter(|t| !t.uid.is_empty() && !ambiguous.contains(&t.uid))
        .map(|t| (t.uid.clone(), t.collection.clone()))
        .collect();
    let mut missing: Vec<Option<&str>> = vec![None; tasks.len()];
    for (t, gone) in tasks.iter_mut().zip(&mut missing) {
        let why = match t.parent.as_ref().map(|p| known.get(p)) {
            Some(None) => Some("parent not found"),
            Some(Some(c)) if *c != t.collection => Some("parent in another list"),
            _ => None,
        };
        if why.is_some() {
            t.parent = None;
            *gone = why;
        }
    }
    let mut parent_of: HashMap<String, Option<String>> = HashMap::new();
    for t in tasks.iter().filter(|t| !ambiguous.contains(&t.uid)) {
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
        let unique = !ambiguous.contains(&t.uid);
        let structural = if missing[i].is_some() {
            missing[i]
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
    // Start and due; an unknown zone reads as local time, with a warning.
    for t in tasks.iter_mut() {
        t.warnings.retain(|w| !w.starts_with("unknown time zone "));
        let found: Vec<String> = [&t.start, &t.due]
            .into_iter()
            .flatten()
            .filter_map(unknown_zone_warning)
            .collect();
        t.warnings.extend(found);
        // A relative alert whose named date is absent counts from the other one.
        t.warnings.retain(|w| !w.starts_with("alert counted from "));
        let mut fell: Vec<&'static str> = t
            .alarms
            .iter()
            .filter_map(|a| match &a.trigger {
                Trigger::Relative { related_end, .. } => {
                    t.alert_anchor(*related_end).and_then(|(_, f)| f.warning())
                }
                Trigger::Absolute(_) => None,
            })
            .collect();
        fell.sort_unstable();
        fell.dedup();
        t.warnings.extend(fell.into_iter().map(str::to_string));
    }
    for (t, reason) in tasks.iter().zip(&mut reasons) {
        if let (None, Some(s), Some(d)) = (&*reason, &t.start, &t.due)
            && !start_before_due(s, d, tz)
        {
            *reason = Some("start and due do not fit together".to_string());
        }
    }
    for (t, reason) in tasks.iter_mut().zip(reasons) {
        t.blocked = reason;
    }
    let links = resource_facts
        .into_iter()
        .map(|(path, f)| (path, f.parent_links))
        .collect();
    (links, duplicated)
}
