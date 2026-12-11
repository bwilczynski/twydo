//! Sorts every resource of a snapshot into quarantined (left alone), read-only (kept as it is,
//! the new format cannot hold it) or converted. The first matching rule wins.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use chrono::NaiveDate;

use super::convert::{StartOutcome, raw_dtstart, repeat_plan, start_outcome};
use super::inspect::{Facts, inspect};
use super::snapshot::SourceSnapshot;
use super::{ImportError, ResourceKey};
use crate::config::Config;
use crate::ical::value::IcalDateTime;
use crate::legacy;
use crate::model::repeat::RRule;
use crate::model::{Status, Task, Trigger};
use crate::recur::{self, DayEdit};
use crate::vdir::{Collection, LoadReport};
use crate::views::Snapshot;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Class {
    /// Not touched: the reason it cannot be read as one task.
    Quarantined(String),
    /// Kept as it is on the server; the reason the new format cannot hold it.
    ReadOnly(String),
    Converted,
}

#[derive(Debug)]
pub struct Classified {
    pub classes: BTreeMap<ResourceKey, Class>,
    /// The tasks of every resource that was not quarantined, read as 2Do-format tasks.
    pub legacy: Snapshot,
    /// The index into `legacy.tasks` of each such resource's task.
    pub task_of: BTreeMap<ResourceKey, usize>,
}

/// The date of a value in its own frame (no zone conversion).
fn own_date(v: &IcalDateTime) -> NaiveDate {
    match v {
        IcalDateTime::Date(d) => *d,
        IcalDateTime::Floating(n) => n.date(),
        IcalDateTime::Utc(t) => t.date_naive(),
        IcalDateTime::Zoned { local, .. } => local.date(),
    }
}

/// The repeat rule the converted file carries, or why the new format cannot hold the task's.
///
/// An explicit `BYMONTHDAY`, `BYDAY` or `BYSETPOS` and the end are kept; a plain monthly or
/// yearly rule counted from the due gets the day written into it; a plain after-done rule stays
/// plain.
pub fn rule_for(t: &Task, from_completion: bool) -> Result<Option<RRule>, String> {
    let Some(raw) = &t.rrule else {
        return Ok(None);
    };
    let rule = recur::parse_strict(raw).map_err(|e| e.to_string())?;
    recur::shape(&rule).map_err(|e| e.to_string())?;
    let plain = rule.by_day.is_empty()
        && rule.by_month_day.is_empty()
        && rule.by_month.is_empty()
        && rule.by_set_pos.is_empty();
    let monthly_or_yearly = matches!(
        rule.freq,
        crate::model::repeat::Freq::Monthly | crate::model::repeat::Freq::Yearly
    );
    let anchor = t.due.as_ref().or(t.start.as_ref()).map(own_date);
    match anchor {
        Some(day) if plain && monthly_or_yearly => {
            recur::with_day(&rule, day, from_completion, DayEdit::Chosen)
                .map(Some)
                .map_err(|e| e.to_string())
        }
        _ => Ok(Some(rule)),
    }
}

fn read_only(reason: impl Into<String>) -> Class {
    Class::ReadOnly(reason.into())
}

/// The first reason the resource's own content keeps the new format from holding it, from its
/// raw facts.
fn fact_reason(f: &Facts) -> Option<String> {
    if f.overrides {
        return Some("recurrence overrides are not supported".to_string());
    }
    if f.rdate_exdate {
        return Some("RDATE and EXDATE are not supported".to_string());
    }
    if let Some(s) = &f.status
        && !s.eq_ignore_ascii_case("NEEDS-ACTION")
        && !s.eq_ignore_ascii_case("COMPLETED")
    {
        return Some(format!("STATUS {s} is not supported"));
    }
    if f.parent_links > 1 {
        return Some("more than one parent link".to_string());
    }
    if !f.duplicate_singletons.is_empty() {
        return Some(format!("repeated {}", f.duplicate_singletons.join(", ")));
    }
    if !f.invalid_dates.is_empty() {
        return Some(format!("invalid {}", f.invalid_dates.join(", ")));
    }
    if f.unreadable_meta {
        return Some("unreadable 2Do metadata".to_string());
    }
    if f.malformed_start {
        return Some("malformed 2Do start metadata".to_string());
    }
    if !f.other_components.is_empty() {
        return Some(format!(
            "other components beside the VTODO: {}",
            f.other_components.join(", ")
        ));
    }
    None
}

/// The first VTODO's `DTSTART` as written.
fn first_dtstart(f: &Facts) -> Option<IcalDateTime> {
    let cal = f.parsed.as_ref()?;
    raw_dtstart(cal.root.children_named("VTODO").next()?)
}

fn quarantine_reason(f: &Facts) -> Option<String> {
    if f.parsed.is_none() {
        return Some("not parseable as iCalendar".to_string());
    }
    if f.todos == 0 {
        return Some("no VTODO".to_string());
    }
    if f.missing_uid {
        return Some("a VTODO has no UID".to_string());
    }
    let distinct: BTreeSet<&String> = f.uids.iter().collect();
    if distinct.len() > 1 {
        return Some("more than one UID".to_string());
    }
    None
}

/// Whether following parent links from `uid` comes back to `uid`.
fn on_cycle(uid: &str, parent_of: &HashMap<&str, &str>) -> bool {
    let mut seen = BTreeSet::new();
    let mut cur = uid;
    while let Some(p) = parent_of.get(cur) {
        if *p == uid {
            return true;
        }
        if !seen.insert(*p) {
            return false;
        }
        cur = p;
    }
    false
}

pub fn classify(
    snap: &SourceSnapshot,
    dir: &Path,
    old: &Config,
) -> Result<Classified, ImportError> {
    let tz = old.tz();
    let mut facts: BTreeMap<ResourceKey, Facts> = BTreeMap::new();
    let mut bodies: BTreeMap<ResourceKey, Vec<u8>> = BTreeMap::new();
    let mut files: BTreeMap<ResourceKey, PathBuf> = BTreeMap::new();
    for c in &snap.collections {
        for r in &c.resources {
            let key = c.key(r);
            let body = snap.body(dir, &key)?;
            facts.insert(key.clone(), inspect(&body));
            bodies.insert(key.clone(), body);
            files.insert(key, PathBuf::from(&c.id).join(&r.file));
        }
    }

    let mut classes: BTreeMap<ResourceKey, Class> = BTreeMap::new();
    let mut uses: BTreeMap<&str, usize> = BTreeMap::new();
    for f in facts.values() {
        let distinct: BTreeSet<&str> = f.uids.iter().map(String::as_str).collect();
        for u in distinct {
            *uses.entry(u).or_default() += 1;
        }
    }
    for (key, f) in &facts {
        let reason = quarantine_reason(f).or_else(|| {
            f.uids.iter().find_map(|u| {
                let n = uses.get(u.as_str()).copied().unwrap_or(0);
                (n > 1).then(|| format!("UID used by {n} resources"))
            })
        });
        if let Some(r) = reason {
            classes.insert(key.clone(), Class::Quarantined(r));
        }
    }

    // Read the rest as 2Do-format tasks.
    let mut report = LoadReport {
        format: crate::config::StorageFormat::Legacy,
        tz,
        ..LoadReport::default()
    };
    let mut path_key: HashMap<PathBuf, ResourceKey> = HashMap::new();
    for c in &snap.collections {
        report.collections.push(Collection {
            id: c.id.clone(),
            path: PathBuf::from(&c.id),
            display_name: c.name.clone(),
            color: c.color.as_deref().and_then(crate::vdir::parse_color),
        });
        for r in &c.resources {
            let key = c.key(r);
            if classes.contains_key(&key) {
                continue;
            }
            let path = files[&key].clone();
            if let Some(cal) = &facts[&key].parsed {
                report
                    .tasks
                    .extend(crate::legacy::tasks_from_calendar(cal, &c.id, &path));
            }
            report.sources.insert(path.clone(), bodies[&key].clone());
            path_key.insert(path, key);
        }
    }
    let legacy_snap = legacy::snapshot(report, old.clone());
    let mut task_of: BTreeMap<ResourceKey, usize> = BTreeMap::new();
    for (i, t) in legacy_snap.tasks.iter().enumerate() {
        if let Some(k) = path_key.get(&t.path) {
            task_of.insert(k.clone(), i);
        }
    }
    let tasks = &legacy_snap.tasks;
    let quarantined_uids: BTreeSet<&str> = facts
        .iter()
        .filter(|(k, _)| matches!(classes.get(k), Some(Class::Quarantined(_))))
        .flat_map(|(_, f)| f.uids.iter().map(String::as_str))
        .collect();
    let by_uid: HashMap<&str, usize> = tasks
        .iter()
        .enumerate()
        .map(|(i, t)| (t.uid.as_str(), i))
        .collect();
    let parent_of: HashMap<&str, &str> = tasks
        .iter()
        .filter_map(|t| Some((t.uid.as_str(), t.parent.as_deref()?)))
        .collect();

    // Read-only by the resource's own content.
    for (key, &idx) in &task_of {
        let f = &facts[key];
        let t = &tasks[idx];
        let reason = (|| -> Option<String> {
            if let Some(r) = fact_reason(f) {
                return Some(r);
            }
            if let Some(todo) = f
                .parsed
                .as_ref()
                .and_then(|c| c.root.children_named("VTODO").next())
                && let Some(p) = todo.props.iter().find(|p| {
                    matches!(
                        p.name.as_str(),
                        "X-TWYDO-REPEAT-FROM" | "X-TWYDO-COPY-OF" | "X-TWYDO-ORDER"
                    )
                })
            {
                return Some(format!("already carries {}", p.name));
            }
            let parent = t.parent.as_deref().and_then(|p| by_uid.get(p).copied());
            if t.rrule.is_some() && parent.is_some_and(|p| legacy::is_checklist(&tasks[p])) {
                return Some("a checklist item with its own repeat rule".to_string());
            }
            if let Err(e) = rule_for(t, t.from_completion) {
                return Some(e);
            }
            if let Some(p) = t.parent.as_deref() {
                if !by_uid.contains_key(p) && !quarantined_uids.contains(p) {
                    return Some("parent not found".to_string());
                }
                // The new reader blocks a link across lists, and a task on a cycle itself,
                // not the tasks that merely hang from it.
                if by_uid
                    .get(p)
                    .is_some_and(|&i| tasks[i].collection != t.collection)
                {
                    return Some("parent in another list".to_string());
                }
                if on_cycle(t.uid.as_str(), &parent_of) {
                    return Some("parent on a cycle".to_string());
                }
            }
            if ambiguous_series(t, tasks) {
                return Some("ambiguous series identity".to_string());
            }
            // A checklist item loses its dates, so its start cannot matter.
            if parent.is_some_and(|p| legacy::is_checklist(&tasks[p])) {
                return None;
            }
            let outcome = start_outcome(t, first_dtstart(f).as_ref(), tz);
            match &outcome {
                StartOutcome::Unrepresentable(why) => return Some(why.clone()),
                StartOutcome::Write(v, _)
                    if counted_from_start(t)
                        && t.start.as_ref().is_some_and(|old| {
                            crate::remind::instant(old, tz) != crate::remind::instant(v, tz)
                        }) =>
                {
                    return Some(
                        "converting the start would move a start-relative alert".to_string(),
                    );
                }
                StartOutcome::Drop { .. } if counted_from_start(t) => {
                    return Some(
                        "a start at or after the due with an alert counted from the start"
                            .to_string(),
                    );
                }
                _ => {}
            }
            if let Err(e) = repeat_plan(t, &outcome) {
                return Some(e);
            }
            None
        })();
        if let Some(r) = reason {
            classes.insert(key.clone(), read_only(r));
        }
    }
    for key in task_of.keys() {
        classes.entry(key.clone()).or_insert(Class::Converted);
    }

    // A child whose parent is quarantined or absent is blocked by the new reader ("parent not
    // found"); a child of a parent that is merely preserved read-only is not, so it converts.
    let key_of: HashMap<usize, &ResourceKey> = task_of.iter().map(|(k, &i)| (i, k)).collect();
    loop {
        let mut changed = false;
        for (key, &idx) in &task_of {
            if classes[key] != Class::Converted {
                continue;
            }
            let Some(parent) = tasks[idx].parent.as_deref() else {
                continue;
            };
            let parent_ok = by_uid.get(parent).and_then(|p| key_of.get(p)).is_some();
            if !parent_ok {
                classes.insert(key.clone(), read_only("parent is not converted"));
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    Ok(Classified {
        classes,
        legacy: legacy_snap,
        task_of,
    })
}

/// Whether an alert of `t` counts from its start under the legacy rules (the anchor rule itself,
/// not whether the start and due values happen to be equal).
pub(crate) fn counted_from_start(t: &Task) -> bool {
    t.alarms.iter().any(|a| {
        matches!(
            a.trigger,
            Trigger::Relative {
                related_end: false,
                ..
            }
        )
    }) && legacy::alert_counts_from_start(t, false)
}

/// Whether `t` is a history copy whose live task cannot be told apart: a copy is a completed
/// task with no repeat whose series id is not its own UID; its live task is the task with that
/// UID, else the one task with a repeat and that series id.
fn ambiguous_series(t: &Task, tasks: &[Task]) -> bool {
    if t.status != Status::Completed || t.rrule.is_some() {
        return false;
    }
    let Some(id) = legacy::series_id(t).filter(|id| *id != t.uid) else {
        return false;
    };
    if tasks.iter().any(|o| o.uid == id) {
        return false;
    }
    tasks
        .iter()
        .filter(|o| o.rrule.is_some() && legacy::series_id(o).as_deref() == Some(id.as_str()))
        .count()
        > 1
}
