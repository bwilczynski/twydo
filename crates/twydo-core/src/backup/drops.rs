//! Noticing that many tasks are suddenly gone or broken.
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use chrono_tz::Tz;

use crate::vdir::{LoadReport, classify};

/// The task files of a backup as the loader reads them, under paths `<collection>/<file>`.
/// `files` has a backup's names (`data/<collection>/<file>`); others are ignored.
pub fn load(files: &BTreeMap<String, Vec<u8>>, tz: Tz) -> LoadReport {
    let mut report = LoadReport {
        tz,
        ..LoadReport::default()
    };
    for (name, bytes) in files {
        let Some(rel) = name.strip_prefix("data/").filter(|r| r.ends_with(".ics")) else {
            continue;
        };
        let collection = rel.split('/').next().unwrap_or_default();
        report.add_resource(collection, PathBuf::from(rel), bytes.clone());
    }
    classify(&mut report);
    report
}

/// What matters for a comparison.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Contents {
    /// Name and task files, by collection.
    lists: BTreeMap<String, (String, usize)>,
    /// Task files Twydo can read and edit.
    editable: BTreeSet<PathBuf>,
    files: BTreeSet<PathBuf>,
}

impl Contents {
    pub fn of(
        lists: impl IntoIterator<Item = String>,
        files: &BTreeMap<String, Vec<u8>>,
        tz: Tz,
    ) -> Contents {
        let report = load(files, tz);
        let in_list = |p: &Path, c: &str| p.starts_with(c);
        Contents {
            lists: lists
                .into_iter()
                .map(|c| {
                    let name = files
                        .get(&format!("data/{c}/displayname"))
                        .map(|b| String::from_utf8_lossy(b).trim().to_string())
                        .filter(|n| !n.is_empty())
                        .unwrap_or_else(|| c.clone());
                    let n = report.sources.keys().filter(|p| in_list(p, &c)).count();
                    (c, (name, n))
                })
                .collect(),
            editable: report
                .tasks
                .iter()
                .filter(|t| t.blocked.is_none())
                .map(|t| t.path.clone())
                .collect(),
            files: report.sources.into_keys().collect(),
        }
    }
}

/// What was suddenly lost between two backups, in words, if anything.
pub fn sudden_drop(before: &Contents, now: &Contents) -> Option<String> {
    let mut lost = Vec::new();
    for (id, (name, n)) in &before.lists {
        match now.lists.get(id) {
            None => lost.push(format!("list \"{name}\" is gone")),
            Some((_, 0)) if *n >= 5 => lost.push(format!("list \"{name}\" is empty, it had {n}")),
            Some(_) => {}
        }
    }
    let (had, has) = (before.files.len(), now.files.len());
    let gone = had.saturating_sub(has);
    if gone >= 50 || (gone >= 5 && gone * 5 >= had) {
        lost.push(format!("{had} tasks before, {has} now"));
    }
    let broken = before
        .editable
        .iter()
        .filter(|p| now.files.contains(*p) && !now.editable.contains(*p))
        .count();
    if broken >= 5 {
        lost.push(format!("{broken} tasks can no longer be read or edited"));
    }
    (!lost.is_empty()).then(|| lost.join("; "))
}
