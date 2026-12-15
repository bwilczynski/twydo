//! Family and view membership as read from the frozen source.

use chrono::DateTime;
use chrono_tz::Tz;
use std::{
    cmp::Ordering,
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
};

use super::Task;
use super::reader::TaskKind;
use crate::config::{Config, ListPrefs};
use crate::ical::value::{IcalDateTime, Resolved};
use crate::model::Status;
use crate::views::View;

#[derive(Default)]
pub(in crate::import) struct LoadReport {
    pub tasks: Vec<Task>,
    pub sources: HashMap<PathBuf, Vec<u8>>,
}

#[derive(Debug, Clone)]
pub(in crate::import) struct Snapshot {
    pub tasks: Vec<Task>,
    pub config: Config,
    parents: Vec<Option<usize>>,
    children: Vec<Vec<usize>>,
    sources: HashMap<PathBuf, Vec<u8>>,
    by_uid: HashMap<String, usize>,
}

impl Snapshot {
    pub fn new(report: LoadReport, config: Config) -> Self {
        let mut tasks = report.tasks;
        let mut by_uid = HashMap::new();
        for (i, t) in tasks.iter().enumerate() {
            by_uid.entry(t.uid.clone()).or_insert(i);
        }
        let mut parents: Vec<_> = tasks
            .iter()
            .map(|t| t.parent.as_ref().and_then(|uid| by_uid.get(uid)).copied())
            .collect();
        let mut broken: Vec<_> = tasks
            .iter()
            .zip(&parents)
            .map(|(t, p)| t.parent.is_some() && p.is_none())
            .collect();
        cut_cycles(&mut parents, &mut broken);
        let mut children = vec![Vec::new(); tasks.len()];
        for (i, p) in parents.iter().enumerate() {
            if let Some(p) = p {
                children[*p].push(i);
            }
        }
        for (i, t) in tasks.iter_mut().enumerate() {
            if broken[i] {
                t.warnings.push("broken parent link".into());
            }
            if t.kind == TaskKind::Task && !children[i].is_empty() {
                t.kind = TaskKind::Project;
                t.warnings
                    .push("parent type not encoded; shown as project".into());
            }
            if t.rrule
                .as_ref()
                .is_some_and(|r| super::parse_rrule(r).is_err())
                && t.blocked.is_none()
            {
                t.blocked = Some("unsupported repeat rule".into());
            }
            let zone_warnings: Vec<_> = [&t.due, &t.start, &t.completed]
                .into_iter()
                .flatten()
                .filter_map(|v| v.resolve(config.tz()).1)
                .collect();
            for w in zone_warnings {
                if !t.warnings.contains(&w) {
                    t.warnings.push(w);
                }
            }
        }
        Self {
            tasks,
            config,
            parents,
            children,
            sources: report.sources,
            by_uid,
        }
    }

    pub fn find(&self, uid: &str) -> Option<usize> {
        self.by_uid.get(uid).copied()
    }

    pub fn children(&self, idx: usize) -> &[usize] {
        &self.children[idx]
    }

    pub fn parent(&self, idx: usize) -> Option<usize> {
        self.parents[idx]
    }

    #[cfg(test)]
    pub fn tz(&self) -> Tz {
        self.config.tz()
    }

    pub fn prefs(&self, idx: usize) -> ListPrefs {
        self.config.list_prefs(&self.tasks[idx].collection)
    }

    pub fn is_item(&self, idx: usize) -> bool {
        self.parent(idx)
            .is_some_and(|p| self.tasks[p].is_checklist())
    }

    pub fn source(&self, path: &Path) -> Option<&[u8]> {
        self.sources.get(path).map(Vec::as_slice)
    }
}

/// Cut the parent link of every task that lies on a cycle, marking it broken.
fn cut_cycles(parents: &mut [Option<usize>], broken: &mut [bool]) {
    // 0 = unvisited, 1 = on the current walk, 2 = finished.
    let mut state = vec![0u8; parents.len()];
    for start in 0..parents.len() {
        let mut walk = Vec::new();
        let mut cur = Some(start);
        while let Some(i) = cur {
            match state[i] {
                2 => break,
                1 => {
                    let from = walk.iter().position(|&w| w == i).expect("on walk");
                    for &c in &walk[from..] {
                        parents[c] = None;
                        broken[c] = true;
                    }
                    break;
                }
                _ => {
                    state[i] = 1;
                    walk.push(i);
                    cur = parents[i];
                }
            }
        }
        for i in walk {
            state[i] = 2;
        }
    }
}

/// The creation sort key: calendar day, then the timed values before date-only values.
fn creation_key(v: &IcalDateTime, tz: Tz) -> (chrono::NaiveDate, bool, Option<DateTime<Tz>>) {
    match v.resolve(tz).0 {
        Resolved::Date(d) => (d, true, None),
        Resolved::Instant(t) => {
            let at = t.with_timezone(&tz);
            (at.date_naive(), false, Some(at))
        }
    }
}

pub(in crate::import) fn compare_items(s: &Snapshot, tz: Tz, a: usize, b: usize) -> Ordering {
    let (a, b) = (&s.tasks[a], &s.tasks[b]);
    a.display_order()
        .cmp(&b.display_order())
        .then_with(|| match (&a.created, &b.created) {
            (Some(a), Some(b)) => creation_key(a, tz).cmp(&creation_key(b, tz)),
            (Some(_), None) => Ordering::Less,
            (None, Some(_)) => Ordering::Greater,
            (None, None) => Ordering::Equal,
        })
        .then_with(|| a.uid.cmp(&b.uid))
}

/// Membership of the fully expanded Today and Next 3 Days views used by the comparison.
pub(in crate::import) fn view_members(
    s: &Snapshot,
    view: &View,
    now: DateTime<Tz>,
) -> HashSet<String> {
    let today = now.date_naive();
    let open_current: Vec<_> = s
        .tasks
        .iter()
        .map(|t| {
            t.status == Status::Open
                && !t
                    .start
                    .as_ref()
                    .is_some_and(|start| crate::format::start_ahead(start, now))
        })
        .collect();
    let roots: Vec<_> = s
        .tasks
        .iter()
        .enumerate()
        .map(|(i, t)| {
            let prefs = s.prefs(i);
            if !open_current[i] || prefs.archived || prefs.hidden || s.is_item(i) {
                return false;
            }
            let due = t.due.as_ref().map(|v| v.resolve(now.timezone()).0);
            match view {
                View::Today => {
                    prefs.show_in_today
                        && (t.start.is_some()
                            || due.is_some_and(|d| match d {
                                Resolved::Date(d) => d <= today,
                                Resolved::Instant(t) => {
                                    t.with_timezone(&now.timezone()).date_naive() <= today
                                }
                            }))
                }
                View::Next3Days => due.is_some_and(|d| {
                    let date = match d {
                        Resolved::Date(date) => date,
                        Resolved::Instant(at) if at >= now => {
                            at.with_timezone(&now.timezone()).date_naive()
                        }
                        Resolved::Instant(_) => return false,
                    };
                    (0..3).contains(&(date - today).num_days())
                }),
                _ => false,
            }
        })
        .collect();
    let mut pending: Vec<_> = roots
        .iter()
        .enumerate()
        .filter_map(|(i, root)| root.then_some(i))
        .collect();
    let mut members = HashSet::new();
    while let Some(i) = pending.pop() {
        members.insert(s.tasks[i].uid.clone());
        pending.extend(
            s.children(i)
                .iter()
                .copied()
                .filter(|&k| !roots[k] && open_current[k]),
        );
    }
    members
}
