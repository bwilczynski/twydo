//! What differs between two states of the task files, task by task and field by field.
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

use chrono_tz::Tz;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::drops::load;
use super::store::Affected;
use crate::conflicts::field_differences;
use crate::dateinput::local_parts;
use crate::details::{alert_lines, repeat_text};
use crate::ical::value::{IcalDateTime, Resolved};
use crate::model::fields::Per;
use crate::model::{Status, Task};
use crate::vdir::LoadReport;

/// One state of the task files.
pub struct Side {
    pub report: LoadReport,
    /// Collection id to shown name.
    pub names: BTreeMap<String, String>,
}

impl Side {
    /// From files named as in a backup.
    pub fn new(files: &BTreeMap<String, Vec<u8>>, tz: Tz) -> Side {
        let mut names = BTreeMap::new();
        for (name, bytes) in files {
            let Some((list, file)) = name.strip_prefix("data/").and_then(|r| r.split_once('/'))
            else {
                continue;
            };
            let shown = names
                .entry(list.to_string())
                .or_insert_with(|| list.to_string());
            let text = String::from_utf8_lossy(bytes);
            if file == "displayname" && !text.trim().is_empty() {
                *shown = text.trim().to_string();
            }
        }
        Side {
            report: load(files, tz),
            names,
        }
    }

    pub fn list_name(&self, id: &str) -> String {
        self.names
            .get(id)
            .cloned()
            .unwrap_or_else(|| id.to_string())
    }
}

/// Which tasks to look at; nothing set means all.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Filter {
    /// A collection id or a unique list name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub list: Option<String>,
    /// A task's UID.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task: Option<String>,
}

/// The collection `name` stands for: its id, else the one list with that name.
pub fn list_id<'a>(
    names: impl IntoIterator<Item = (&'a String, &'a String)>,
    name: &str,
) -> Result<String, String> {
    let mut by_name = std::collections::BTreeSet::new();
    for (id, shown) in names {
        if id == name {
            return Ok(id.clone());
        }
        if shown == name {
            by_name.insert(id.clone());
        }
    }
    match by_name.len() {
        0 => Err(format!("no list \"{name}\"")),
        1 => Ok(by_name.pop_first().expect("one")),
        _ => Err(format!(
            "several lists are called \"{name}\"; use an id: {}",
            by_name.into_iter().collect::<Vec<_>>().join(", ")
        )),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[schemars(transform = crate::schema::open_enum)]
#[schemars(rename = "BackupDiffKind")]
pub enum Kind {
    Missing,
    MaybeMoved,
    Unreadable,
    Changed,
    Added,
    /// From a newer daemon.
    #[serde(other)]
    #[schemars(skip)]
    Unknown,
}

/// One field that differs. No text on either side: only that it differs is known or shown.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[schemars(rename = "BackupFieldChange")]
pub struct FieldChange {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[schemars(rename = "BackupTaskDiff")]
pub struct TaskDiff {
    pub kind: Kind,
    pub uid: String,
    pub title: String,
    /// The list's name.
    pub list: String,
    /// `<collection>/<file>`.
    pub path: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fields: Vec<FieldChange>,
    /// Why Twydo cannot edit the later version, when it could edit the earlier one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub read_only: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[schemars(rename = "BackupDiff")]
pub struct Diff {
    pub tasks: Vec<TaskDiff>,
    /// What the compared backups do not vouch for, of the lists and tasks shown.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub incomplete: Vec<Affected>,
    /// Where the tasks shown are now, when that is another place than shown.
    #[serde(skip)]
    elsewhere: Vec<String>,
}

impl Diff {
    /// Adds the doubts that concern a task shown here.
    pub fn doubt(&mut self, mut doubts: Vec<Affected>) {
        let shown = || self.tasks.iter().map(|t| &t.path).chain(&self.elsewhere);
        doubts.retain(|a| shown().any(|p| a.concerns(p)));
        doubts.sort_by(|a, b| (&a.path, &a.why).cmp(&(&b.path, &b.why)));
        doubts.dedup();
        self.incomplete = doubts;
    }
}

fn day(d: &IcalDateTime, tz: Tz) -> String {
    let (day, time) = local_parts(d, tz);
    match time {
        Some(t) => format!("{} {}", day.format("%Y-%m-%d"), t.format("%H:%M")),
        None => day.format("%Y-%m-%d").to_string(),
    }
}

/// [`day`] with the seconds and the offset, which tells apart the two passes of a repeated hour.
fn instant(d: &IcalDateTime, tz: Tz) -> String {
    match d.resolve(tz).0 {
        Resolved::Instant(t) => {
            let local = t.with_timezone(&tz);
            local.format("%Y-%m-%d %H:%M:%S %:z").to_string()
        }
        Resolved::Date(d) => d.format("%Y-%m-%d").to_string(),
    }
}

fn status(s: Status) -> &'static str {
    match s {
        Status::Open => "open",
        Status::Completed => "completed",
        Status::Cancelled => "cancelled",
    }
}

/// Everything of the task that no named field shows, except the change stamps.
fn others(source: &[u8]) -> Vec<String> {
    const SHOWN: [&str; 19] = [
        "SUMMARY",
        "DESCRIPTION",
        "DUE",
        "DTSTART",
        "STATUS",
        "COMPLETED",
        "X-TWYDO-CANCELLED",
        "PERCENT-COMPLETE",
        "RELATED-TO",
        "RRULE",
        "CATEGORIES",
        "X-TWYDO-REPEAT-FROM",
        "X-TWYDO-FIELD",
        "DTSTAMP",
        "LAST-MODIFIED",
        "SEQUENCE",
        "X-TWYDO-OCCURRENCE",
        "X-TWYDO-SERIES-DUE",
        "X-TWYDO-START-DAY",
    ];
    let Ok(cal) = crate::ical::parse(source) else {
        return Vec::new();
    };
    let mut out: Vec<String> = cal
        .root
        .children_named("VTODO")
        .flat_map(|t| &t.props)
        .filter(|p| !SHOWN.iter().any(|s| p.name.eq_ignore_ascii_case(s)))
        .map(|p| format!("{}:{}", p.name, p.value))
        .collect();
    out.sort();
    out
}

/// The parent's UID as written.
pub(super) fn parent(source: &[u8]) -> Option<String> {
    let cal = crate::ical::parse(source).ok()?;
    let todo = crate::model::own::master_todo(&cal)?;
    crate::model::own::parent_links(todo).into_iter().next()
}

/// The fields in which two versions of a task differ; at least one when their bytes do.
pub fn fields(a: &Task, a_src: &[u8], b: &Task, b_src: &[u8], tz: Tz) -> Vec<FieldChange> {
    let mut out = Vec::new();
    let mut add = |name: &str, before: Option<String>, after: Option<String>| {
        if before != after {
            out.push(FieldChange {
                name: name.to_string(),
                before,
                after,
            });
        }
    };
    let list = |v: Vec<String>| (!v.is_empty()).then(|| v.join(", "));
    let date = |d: &Option<IcalDateTime>| d.as_ref().map(|d| day(d, tz));
    add("title", Some(a.summary.clone()), Some(b.summary.clone()));
    add(
        "list",
        Some(a.collection.clone()),
        Some(b.collection.clone()),
    );
    add(
        "status",
        Some(status(a.status).into()),
        Some(status(b.status).into()),
    );
    let (before, after) = (date(&a.cancelled), date(&b.cancelled));
    if before == after && a.cancelled != b.cancelled {
        // Within one minute, or in the hour a clock change repeats.
        let exact = |d: &Option<IcalDateTime>| d.as_ref().map(|d| instant(d, tz));
        add("cancelled", exact(&a.cancelled), exact(&b.cancelled));
    } else {
        add("cancelled", before, after);
    }
    add("due", date(&a.due), date(&b.due));
    add("start", date(&a.start), date(&b.start));
    add("repeat", repeat_text(a, tz), repeat_text(b, tz));
    add("alerts", list(alert_lines(a, tz)), list(alert_lines(b, tz)));
    // As written: the loader drops a link to a parent that is not there.
    add("parent", parent(a_src), parent(b_src));
    add("tags", list(a.tags.clone()), list(b.tags.clone()));
    add("notes", a.description.clone(), b.description.clone());
    let (x, y) = (
        String::from_utf8_lossy(a_src),
        String::from_utf8_lossy(b_src),
    );
    for f in field_differences(&x, &y) {
        let side = |text: Option<String>, per: Option<Per>| match per {
            Some(per) => text.map(|t| format!("{t} ({})", per.words())),
            None => text,
        };
        let (before, after) = (side(f.local, f.local_per), side(f.remote, f.remote_per));
        // Of a kind Twydo does not know, both read the same: only that they differ is said.
        let (before, after) = match before == after {
            true => (None, None),
            false => (before, after),
        };
        out.push(FieldChange {
            name: f.name,
            before,
            after,
        });
    }
    if a_src != b_src && (out.is_empty() || others(a_src) != others(b_src)) {
        out.push(FieldChange {
            name: "other properties".into(),
            before: None,
            after: None,
        });
    }
    out
}

/// Tasks by UID; those without one are left out.
fn by_uid(r: &LoadReport) -> HashMap<&str, &Task> {
    let mut out = HashMap::new();
    for t in r.tasks.iter().filter(|t| !t.uid.is_empty()) {
        out.entry(t.uid.as_str()).or_insert(t);
    }
    out
}

/// What identifies a task that got a new UID when it moved: a move keeps both.
fn moved_key(t: &Task) -> Option<(String, String)> {
    Some((format!("{:?}", t.created.as_ref()?), t.summary.clone()))
}

/// The tasks of `after` whose UID is new, by what a move keeps. Those in `known` are not new.
fn fresh<'a>(
    before: &LoadReport,
    after: &'a LoadReport,
    known: &HashSet<String>,
) -> HashMap<(String, String), Vec<&'a Task>> {
    let old = by_uid(before);
    let mut out: HashMap<(String, String), Vec<&Task>> = HashMap::new();
    for t in after
        .tasks
        .iter()
        .filter(|t| !old.contains_key(t.uid.as_str()) && !known.contains(&t.uid))
    {
        if let Some(k) = moved_key(t) {
            out.entry(k).or_default().push(t);
        }
    }
    out
}

/// The UIDs of all tasks of `before` that a new one of `after` may stand for, also when it can
/// stand for only one of them. The UIDs in `known` stand for themselves.
pub(super) fn may_have_moved(
    before: &LoadReport,
    after: &LoadReport,
    known: &HashSet<String>,
) -> HashSet<String> {
    let fresh = fresh(before, after, known);
    let moved = |t: &&Task| moved_key(t).is_some_and(|k| fresh.contains_key(&k));
    let tasks = before.tasks.iter().filter(moved);
    tasks.map(|t| t.uid.clone()).collect()
}

/// The tasks of `after` that may be `before`'s under a new UID, by the old UID.
fn maybe_moved<'a>(before: &LoadReport, after: &'a LoadReport) -> HashMap<String, &'a Task> {
    let new = by_uid(after);
    let mut fresh = fresh(before, after, &HashSet::new());
    let mut out = HashMap::new();
    for t in before
        .tasks
        .iter()
        .filter(|t| !new.contains_key(t.uid.as_str()))
    {
        // One new task stands for one old one.
        if let Some(n) = moved_key(t).and_then(|k| fresh.get_mut(&k)?.pop()) {
            out.insert(t.uid.clone(), n);
        }
    }
    out
}

/// Compares `before` (a backup) with `after`. Tasks are matched by UID.
pub fn diff(before: &Side, after: &Side, filter: &Filter) -> Result<Diff, String> {
    let list = match &filter.list {
        Some(l) => Some(list_id(before.names.iter().chain(&after.names), l)?),
        None => None,
    };
    let wanted = |t: &Task| {
        list.as_ref().is_none_or(|l| *l == t.collection)
            && filter.task.as_ref().is_none_or(|u| *u == t.uid)
    };
    let tz = after.report.tz;
    let readable: HashSet<&Path> = after
        .report
        .tasks
        .iter()
        .filter(|t| !t.uid.is_empty())
        .map(|t| t.path.as_path())
        .collect();
    let moved = maybe_moved(&before.report, &after.report);
    // The one file each stands for; another with its UID is a task of its own.
    let moved_to = |t: &Task| moved.get(&t.uid).copied();
    let taken: HashSet<&Path> = before
        .report
        .tasks
        .iter()
        .filter_map(|t| Some(moved_to(t)?.path.as_path()))
        .collect();
    let mut elsewhere = Vec::new();
    let entry = |kind: Kind, t: &Task, side: &Side| TaskDiff {
        kind,
        uid: t.uid.clone(),
        title: t.summary.clone(),
        list: side.list_name(&t.collection),
        path: t.path.to_string_lossy().into_owned(),
        fields: Vec::new(),
        read_only: None,
    };
    let bytes = |r: &LoadReport, p: &PathBuf| r.sources.get(p).cloned().unwrap_or_default();
    let mut tasks = Vec::new();
    // Each file stands for one task: the one at the same place first, then any other with its
    // UID that no file of the backup stands for.
    let mut free: HashMap<&str, Vec<&Task>> = HashMap::new();
    let places = |r: &LoadReport| -> HashSet<(String, PathBuf)> {
        r.tasks
            .iter()
            .map(|t| (t.uid.clone(), t.path.clone()))
            .collect()
    };
    let (old_places, new_places) = (places(&before.report), places(&after.report));
    for t in after.report.tasks.iter().rev() {
        if !old_places.contains(&(t.uid.clone(), t.path.clone())) {
            free.entry(&t.uid).or_default().push(t);
        }
    }
    let shown = |t: &Task| wanted(t) || moved_to(t).is_some_and(wanted);
    for t in before.report.tasks.iter().filter(|t| !t.uid.is_empty()) {
        let here = if new_places.contains(&(t.uid.clone(), t.path.clone())) {
            let same = |n: &&Task| n.uid == t.uid && n.path == t.path;
            after.report.tasks.iter().find(same)
        } else {
            free.get_mut(t.uid.as_str()).and_then(Vec::pop)
        };
        if !shown(t) && !here.is_some_and(wanted) {
            continue;
        }
        match here {
            Some(n) => {
                let (a, b) = (
                    bytes(&before.report, &t.path),
                    bytes(&after.report, &n.path),
                );
                if a == b && t.path == n.path {
                    continue;
                }
                let mut e = entry(Kind::Changed, t, before);
                e.fields = fields(t, &a, n, &b, tz);
                if t.blocked.is_none() {
                    e.read_only = n.blocked.clone();
                }
                elsewhere.push(n.path.to_string_lossy().into_owned());
                tasks.push(e);
            }
            None => {
                let broken =
                    after.report.sources.contains_key(&t.path) && !readable.contains(&*t.path);
                let kind = if broken {
                    Kind::Unreadable
                } else if moved.contains_key(&t.uid) {
                    Kind::MaybeMoved
                } else {
                    Kind::Missing
                };
                if kind == Kind::MaybeMoved {
                    elsewhere.extend(moved_to(t).map(|n| n.path.to_string_lossy().into_owned()));
                }
                tasks.push(entry(kind, t, before));
            }
        }
    }
    let mut added: Vec<&Task> = free.into_values().flatten().collect();
    added.sort_by(|a, b| a.path.cmp(&b.path));
    for t in added {
        if !t.uid.is_empty() && wanted(t) && !taken.contains(t.path.as_path()) {
            tasks.push(entry(Kind::Added, t, after));
        }
    }
    Ok(Diff {
        tasks,
        incomplete: Vec::new(),
        elsewhere,
    })
}
