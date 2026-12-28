//! The offline import engine: converts a frozen 2Do-format account snapshot to Twydo's format.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::io;
use std::path::Path;

use chrono::{DateTime, Utc};
use thiserror::Error;

use self::classify::{Class, Classified, classify};
use self::compare::{Allowed, Difference, NotRun, compare, keys_of, new_snapshot};
use self::convert::{Change, ConvertedTask, convert};
use self::inspect::inspect;
use self::report::{Entry, ListConfig, ListCount, Report};
use self::snapshot::SourceSnapshot;
use crate::config::{Config, StorageFormat};
use crate::remind::Settings;

mod legacy;

#[cfg(test)]
#[path = "../../tests/common/import.rs"]
mod fixture_support;

#[cfg(test)]
mod test_classify;

#[cfg(test)]
mod test_compare;

#[cfg(test)]
mod test_outcome;

#[cfg(test)]
mod test_snapshot;

pub mod account;
pub mod classify;
pub mod command;
pub mod compare;
pub mod convert;
pub mod destination;
pub mod download;
pub mod inspect;
pub mod record;
pub mod report;
pub mod run;
pub mod snapshot;
pub mod verify;

/// A downloaded resource, named by its collection id and its href on the server.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct ResourceKey {
    pub collection: String,
    pub href: String,
}

impl fmt::Display for ResourceKey {
    /// `<collection>/<href>`: the whole href, so that no two resources share a key (a collection
    /// id never contains `/`). This is also the key the user accepts a quarantined resource by.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}", self.collection, self.href)
    }
}

#[derive(Debug, Error)]
pub enum ImportError {
    #[error("{0}")]
    Refused(String),
    #[error("the snapshot changed: {0}")]
    Changed(String),
    #[error("{0}")]
    Io(#[from] io::Error),
}

/// What the caller decides about an import.
#[derive(Debug, Clone)]
pub struct Options {
    /// Quarantined resources the user accepts leaving behind: `<collection>/<href>` keys, or a
    /// UID when the resource has exactly one VTODO with a unique UID.
    pub accept: BTreeSet<String>,
    /// The instant the comparison counts from.
    pub now: DateTime<Utc>,
}

/// A resource the import leaves alone because it cannot be read as one task.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Quarantine {
    pub key: ResourceKey,
    /// Set when the resource has exactly one VTODO whose UID no other resource uses.
    pub uid: Option<String>,
    pub reason: String,
    /// The `SUMMARY` of its first VTODO, empty when it has none.
    pub title: String,
    /// Every `TRIGGER`, `DUE`, `DTSTART` and `RRULE` line it carries, or `unparseable: unknown`.
    pub obligations: Vec<String>,
}

#[derive(Debug)]
pub struct Outcome {
    /// What the new account holds for the converted and read-only resources, in snapshot order.
    pub payloads: Vec<(ResourceKey, Vec<u8>)>,
    pub converted: Vec<ConvertedTask>,
    pub read_only: Vec<(ResourceKey, String)>,
    pub quarantined: Vec<Quarantine>,
    pub differences: Vec<Difference>,
    pub not_run: Vec<NotRun>,
    /// Converted resources that differ from their source beyond their recorded changes.
    pub byte_failures: Vec<(ResourceKey, String)>,
    pub report: Report,
    pub config: ListConfig,
}

impl Outcome {
    /// Everything that stops the import until it is fixed or accepted.
    pub fn blocking(&self, opts: &Options) -> Vec<String> {
        let mut out = Vec::new();
        for d in self.differences.iter().filter(|d| d.allowed.is_none()) {
            out.push(format!(
                "{} ({}): unexpected difference in {:?}: {} -> {}",
                d.key, d.uid, d.field, d.old, d.new
            ));
        }
        for (key, why) in &self.byte_failures {
            out.push(format!(
                "{key}: converted bytes differ from the source: {why}"
            ));
        }
        for n in self.not_run.iter().filter(|n| n.blocking) {
            out.push(format!("{}: {} could not run: {}", n.key, n.check, n.why));
        }
        for q in &self.quarantined {
            if q.obligations.is_empty() {
                continue;
            }
            let accepted = opts.accept.contains(&q.key.to_string())
                || q.uid.as_ref().is_some_and(|u| opts.accept.contains(u));
            if !accepted {
                out.push(format!(
                    "{}: quarantined ({}) with {}; accept it by its key to leave it behind",
                    q.key,
                    q.reason,
                    q.obligations.join("; ")
                ));
            }
        }
        out
    }
}

/// Refuses when the new configuration disagrees with the old on a setting reminders depend on.
fn check_settings(old: &Config, new: &Config) -> Result<(), ImportError> {
    let mut bad = Vec::new();
    if old.tz() != new.tz() {
        bad.push("timezone");
    }
    if old.morning_time != new.morning_time {
        bad.push("morning_time");
    }
    if old.work_days != new.work_days {
        bad.push("work_days");
    }
    if old.week_start != new.week_start {
        bad.push("week_start");
    }
    if old.notifications.enabled != new.notifications.enabled {
        bad.push("notifications.enabled");
    }
    if old.notifications.catch_up_hours != new.notifications.catch_up_hours {
        bad.push("catch_up_hours");
    }
    if bad.is_empty() {
        Ok(())
    } else {
        Err(ImportError::Refused(format!(
            "the new configuration differs from the old in {}",
            bad.join(", ")
        )))
    }
}

/// The `TRIGGER`, `DUE`, `DTSTART` and `RRULE` lines of a raw body.
fn obligations(body: &[u8], parsed: bool) -> Vec<String> {
    if !parsed {
        return vec!["unparseable: unknown".to_string()];
    }
    let text = String::from_utf8_lossy(body)
        .replace("\r\n ", "")
        .replace("\r\n\t", "")
        .replace("\n ", "")
        .replace("\n\t", "");
    text.lines()
        .map(str::trim_end)
        .filter(|l| {
            let name = l
                .split([';', ':'])
                .next()
                .unwrap_or("")
                .to_ascii_uppercase();
            matches!(name.as_str(), "TRIGGER" | "DUE" | "DTSTART" | "RRULE")
        })
        .map(str::to_string)
        .collect()
}

/// Plans the import of `snap` (the dry run): classifies and converts every resource, checks the
/// converted bytes, reads the staged account back with the new reader and compares old and new
/// semantics. Writes only under `scratch`, and removes it again.
pub fn plan_import(
    snap: &SourceSnapshot,
    dir: &Path,
    old: &Config,
    new: &Config,
    scratch: &Path,
    opts: &Options,
) -> Result<Outcome, ImportError> {
    plan_import_with(snap, dir, old, new, scratch, opts, &|_, _| {})
}

/// [`plan_import`] with a hook that may change the classes and the converted tasks before they
/// are checked, so tests can drive the guards that normally never fire.
#[doc(hidden)]
#[allow(clippy::too_many_arguments)]
pub fn plan_import_with(
    snap: &SourceSnapshot,
    dir: &Path,
    old: &Config,
    new: &Config,
    scratch: &Path,
    opts: &Options,
    tamper: &dyn Fn(&mut Classified, &mut Vec<ConvertedTask>),
) -> Result<Outcome, ImportError> {
    check_settings(old, new)?;
    let mut c = classify(snap, dir, old)?;
    let mut converted = convert(&c, snap, dir, old.tz())?;
    tamper(&mut c, &mut converted);

    let mut byte_failures = Vec::new();
    for t in &converted {
        let source = snap.body(dir, &t.key)?;
        if let Err(why) = verify::check(&source, t) {
            byte_failures.push((t.key.clone(), why));
        }
    }

    // Both sides take list eligibility from `old` (design section 11, step 4): the new account
    // is keyed by the old collection ids until the printed list table is applied. The staging
    // directory is the plan's own, created under `scratch` and removed again.
    let mut new_side = old.clone();
    new_side.storage.format = StorageFormat::New;
    let new_snap = new_snapshot(&c, &converted, snap, dir, &new_side, scratch)?;

    let keys = keys_of(&c);
    check_read_back(&c, &new_snap)?;
    let settings = Settings::from_config(old);
    let (differences, not_run) =
        compare(&c.legacy, &new_snap, &converted, &keys, opts.now, &settings);

    let mut payloads = Vec::new();
    let mut read_only = Vec::new();
    let mut quarantined = Vec::new();
    let mut reminders: BTreeMap<ResourceKey, Vec<String>> = BTreeMap::new();
    let mut facts = BTreeMap::new();
    let mut uses: BTreeMap<String, usize> = BTreeMap::new();
    let mut bodies = BTreeMap::new();
    for col in &snap.collections {
        for r in &col.resources {
            let key = col.key(r);
            let body = snap.body(dir, &key)?;
            let f = inspect(&body);
            for u in f.uids.iter().collect::<BTreeSet<_>>() {
                *uses.entry(u.clone()).or_default() += 1;
            }
            facts.insert(key.clone(), f);
            bodies.insert(key, body);
        }
    }
    let by_key: BTreeMap<&ResourceKey, &ConvertedTask> =
        converted.iter().map(|t| (&t.key, t)).collect();
    for col in &snap.collections {
        for r in &col.resources {
            let key = col.key(r);
            match c.classes.get(&key) {
                Some(Class::Converted) => {
                    let t = by_key.get(&key).ok_or_else(|| {
                        ImportError::Refused(format!("{key}: converted, but no converted bytes"))
                    })?;
                    payloads.push((key, t.bytes.clone()));
                }
                Some(Class::ReadOnly(why)) => {
                    payloads.push((key.clone(), bodies[&key].clone()));
                    reminders.insert(
                        key.clone(),
                        obligations(&bodies[&key], facts[&key].parsed.is_some()),
                    );
                    read_only.push((key, why.clone()));
                }
                Some(Class::Quarantined(why)) => {
                    let f = &facts[&key];
                    let uid = (f.uids.len() == 1 && uses.get(&f.uids[0]) == Some(&1))
                        .then(|| f.uids[0].clone());
                    quarantined.push(Quarantine {
                        title: summary_of(f),
                        obligations: obligations(&bodies[&key], f.parsed.is_some()),
                        key,
                        uid,
                        reason: why.clone(),
                    });
                }
                None => {
                    return Err(ImportError::Refused(format!("{key}: no class")));
                }
            }
        }
    }

    let config = list_config(snap, old);
    let report = build_report(
        snap,
        &c,
        old,
        &converted,
        &read_only,
        &reminders,
        &quarantined,
        &differences,
        &not_run,
        &byte_failures,
    );
    Ok(Outcome {
        payloads,
        converted,
        read_only,
        quarantined,
        differences,
        not_run,
        byte_failures,
        report,
        config,
    })
}

/// The converted resources must read as writable and the preserved ones as read-only.
fn check_read_back(c: &Classified, new: &crate::views::Snapshot) -> Result<(), ImportError> {
    let by_uid: BTreeMap<&str, &crate::model::Task> =
        new.tasks.iter().map(|t| (t.uid.as_str(), t)).collect();
    for (key, class) in &c.classes {
        let Some(&idx) = c.task_of.get(key) else {
            continue;
        };
        let uid = c.legacy.tasks[idx].uid.as_str();
        let task = by_uid
            .get(uid)
            .ok_or_else(|| ImportError::Refused(format!("{key}: the new reader finds no task")))?;
        match (class, &task.blocked) {
            (Class::Converted, Some(why)) => {
                return Err(ImportError::Refused(format!(
                    "{key}: converted, but the new reader blocks it: {why}"
                )));
            }
            // The import leaves a cancelled task alone; the new format can write one.
            (Class::ReadOnly(_), None) if task.status != crate::model::Status::Cancelled => {
                return Err(ImportError::Refused(format!(
                    "{key}: preserved as read-only, but the new reader would let it be edited"
                )));
            }
            _ => {}
        }
    }
    Ok(())
}

fn list_config(snap: &SourceSnapshot, old: &Config) -> ListConfig {
    let names: BTreeMap<String, String> = snap
        .collections
        .iter()
        .map(|c| (c.id.clone(), c.name.clone().unwrap_or_else(|| c.id.clone())))
        .collect();
    ListConfig {
        lists: old
            .lists
            .iter()
            .filter(|(id, _)| names.contains_key(*id))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect(),
        groups: old.groups.clone(),
        default_list: old.default_list.clone().filter(|d| names.contains_key(d)),
        names,
    }
}

#[allow(clippy::too_many_arguments)]
fn build_report(
    snap: &SourceSnapshot,
    c: &Classified,
    old: &Config,
    converted: &[ConvertedTask],
    read_only: &[(ResourceKey, String)],
    reminders: &BTreeMap<ResourceKey, Vec<String>>,
    quarantined: &[Quarantine],
    differences: &[Difference],
    not_run: &[NotRun],
    byte_failures: &[(ResourceKey, String)],
) -> Report {
    let title_of_key = |k: &ResourceKey| {
        c.task_of
            .get(k)
            .map(|&i| c.legacy.tasks[i].summary.clone())
            .unwrap_or_default()
    };
    let title_of_uid = |u: &str| {
        c.legacy
            .tasks
            .iter()
            .find(|t| t.uid == u)
            .map(|t| t.summary.clone())
            .unwrap_or_default()
    };
    let entry = |key: &ResourceKey, text: String| Entry {
        title: title_of_key(key),
        key: key.clone(),
        text,
    };
    let mut r = Report::default();
    for col in &snap.collections {
        let mut n = ListCount {
            collection: col.id.clone(),
            name: col.name.clone(),
            converted: 0,
            read_only: 0,
            quarantined: 0,
        };
        for res in &col.resources {
            match c.classes.get(&col.key(res)) {
                Some(Class::Converted) => n.converted += 1,
                Some(Class::ReadOnly(_)) => n.read_only += 1,
                Some(Class::Quarantined(_)) => n.quarantined += 1,
                None => {}
            }
        }
        r.per_list.push(n);
    }
    for q in quarantined {
        let mut text = q.reason.clone();
        if !q.obligations.is_empty() {
            text.push_str(&format!(" [{}]", q.obligations.join("; ")));
        }
        r.quarantined.push(Entry {
            key: q.key.clone(),
            title: q.title.clone(),
            text,
        });
    }
    for (k, why) in read_only {
        let mut text = why.clone();
        if let Some(lines) = reminders.get(k).filter(|l| !l.is_empty()) {
            text.push_str(&format!(" [{}]", lines.join("; ")));
        }
        r.read_only.push(entry(k, text));
    }
    for (k, why) in byte_failures {
        r.byte_failures.push(entry(k, why.clone()));
    }
    for t in converted {
        for ch in &t.changes {
            match ch {
                Change::Flattened { was } => {
                    r.flattened.push(entry(
                        &t.key,
                        format!("was under {}", title_or(&title_of_uid(was), was)),
                    ));
                }
                Change::ItemDatesRemoved { due, start, alerts } => {
                    // The lines as written are printed when conversion recorded them.
                    if t.changes
                        .iter()
                        .any(|c| matches!(c, Change::ItemLinesRemoved(_)))
                    {
                        continue;
                    }
                    let mut parts = Vec::new();
                    if let Some(d) = due {
                        parts.push(format!("due {d}"));
                    }
                    if let Some(s) = start {
                        parts.push(format!("start {s}"));
                    }
                    for a in alerts {
                        parts.push(format!("alert {a}"));
                    }
                    r.items_cleared
                        .push(entry(&t.key, format!("removed {}", parts.join(", "))));
                }
                Change::ItemLinesRemoved(lines) => {
                    r.items_cleared
                        .push(entry(&t.key, format!("removed {}", lines.join(", "))));
                }
                Change::StartWritten(Some(note)) => {
                    r.starts_written.push(entry(&t.key, note.clone()));
                }
                Change::Drifted28 => r
                    .drifted_28
                    .push(entry(&t.key, "monthly on the 28th".into())),
                Change::HistoryWithoutSeries => {
                    r.history_orphans
                        .push(entry(&t.key, "no live series in the account".into()));
                }
                Change::AlertElapsed { was, now, .. } => {
                    r.elapsed_alerts
                        .push(entry(&t.key, format!("{was} -> {now}")));
                }
                Change::StartDropped { was } if !was.is_empty() => {
                    r.starts_dropped
                        .push(entry(&t.key, format!("start {was} dropped")));
                }
                _ => {}
            }
        }
    }
    for d in differences {
        let text = format!(
            "{:?}: {} -> {}{}",
            d.field,
            d.old,
            d.new,
            d.allowed.map_or(String::new(), |a| format!(" ({a:?})"))
        );
        let e = Entry {
            key: d.key.clone(),
            title: title_of_uid(&d.uid),
            text,
        };
        match d.allowed {
            Some(Allowed::FutureStart) => r.future_start_overdue.push(e),
            Some(_) => r.allowed.push(e),
            None => r.unexpected.push(e),
        }
    }
    for n in not_run {
        r.not_run
            .push(entry(&n.key, format!("{}: {}", n.check, n.why)));
    }
    let present: BTreeSet<&str> = snap.collections.iter().map(|c| c.id.as_str()).collect();
    let mut missing: BTreeSet<String> = old
        .lists
        .keys()
        .filter(|k| !present.contains(k.as_str()))
        .cloned()
        .collect();
    for l in old
        .groups
        .iter()
        .flat_map(|g| &g.lists)
        .chain(old.default_list.iter())
    {
        if !present.contains(l.as_str()) {
            missing.insert(l.clone());
        }
    }
    r.missing_lists = missing.into_iter().collect();
    r
}

fn title_or<'a>(title: &'a str, uid: &'a str) -> &'a str {
    if title.is_empty() { uid } else { title }
}

/// The `SUMMARY` of the first VTODO of a resource, empty when there is none.
fn summary_of(f: &inspect::Facts) -> String {
    f.parsed
        .as_ref()
        .and_then(|c| c.root.children_named("VTODO").next())
        .and_then(|t| t.prop("SUMMARY"))
        .map(|p| p.value.trim().to_string())
        .unwrap_or_default()
}
