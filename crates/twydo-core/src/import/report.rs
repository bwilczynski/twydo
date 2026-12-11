//! The text `tdo import` prints (titles shown: it runs locally) and the list configuration the
//! import prints for the new account.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use serde::Serialize;

use super::{ImportError, ResourceKey};
use crate::config::{Group, ListPrefs};

/// One line of the report: a resource, its title and what to say about it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub key: ResourceKey,
    pub title: String,
    pub text: String,
}

/// What an account's list holds after the import.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListCount {
    pub collection: String,
    pub name: Option<String>,
    pub converted: usize,
    pub read_only: usize,
    pub quarantined: usize,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Report {
    pub per_list: Vec<ListCount>,
    pub quarantined: Vec<Entry>,
    pub read_only: Vec<Entry>,
    pub flattened: Vec<Entry>,
    /// Checklist items that lost their dates and alerts.
    pub items_cleared: Vec<Entry>,
    pub drifted_28: Vec<Entry>,
    /// Completed copies whose live series is not in the account.
    pub history_orphans: Vec<Entry>,
    /// Nominal-day alerts rewritten as the same number of hours.
    pub elapsed_alerts: Vec<Entry>,
    /// Starts that were dropped (not 2Do's own copy of the due).
    pub starts_dropped: Vec<Entry>,
    /// Starts written in the form of the due, with the notice about what that changed.
    pub starts_written: Vec<Entry>,
    /// Converted resources that differ from their source beyond their recorded changes.
    pub byte_failures: Vec<Entry>,
    /// Overdue or due-today tasks with a future start that Today now lists.
    pub future_start_overdue: Vec<Entry>,
    pub allowed: Vec<Entry>,
    pub unexpected: Vec<Entry>,
    pub not_run: Vec<Entry>,
    /// Entries of the old configuration that name no collection of the account.
    pub missing_lists: Vec<String>,
}

fn section(f: &mut fmt::Formatter<'_>, heading: &str, entries: &[Entry]) -> fmt::Result {
    if entries.is_empty() {
        return Ok(());
    }
    writeln!(f, "\n{heading} ({})", entries.len())?;
    for e in entries {
        if e.title.is_empty() {
            writeln!(f, "  {}: {}", e.key, e.text)?;
        } else {
            writeln!(f, "  {} ({}): {}", e.title, e.key, e.text)?;
        }
    }
    Ok(())
}

impl fmt::Display for Report {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(f, "Lists")?;
        for l in &self.per_list {
            let name = l.name.as_deref().unwrap_or(&l.collection);
            writeln!(
                f,
                "  {name} ({}): {} converted, {} read-only, {} quarantined",
                l.collection, l.converted, l.read_only, l.quarantined
            )?;
        }
        section(f, "Quarantined", &self.quarantined)?;
        section(f, "Read-only", &self.read_only)?;
        section(f, "Flattened to the top task", &self.flattened)?;
        section(
            f,
            "Checklist items without dates or alerts",
            &self.items_cleared,
        )?;
        section(f, "Drifted to the 28th", &self.drifted_28)?;
        section(f, "History without a live series", &self.history_orphans)?;
        section(f, "Alerts made elapsed", &self.elapsed_alerts)?;
        section(f, "Starts dropped", &self.starts_dropped)?;
        section(f, "Starts rewritten", &self.starts_written)?;
        section(
            f,
            "Converted bytes that differ from the source",
            &self.byte_failures,
        )?;
        section(
            f,
            "Overdue or due today with a future start (now in Today)",
            &self.future_start_overdue,
        )?;
        section(f, "Allowed differences", &self.allowed)?;
        section(f, "Unexpected differences", &self.unexpected)?;
        section(f, "Checks not run", &self.not_run)?;
        if !self.missing_lists.is_empty() {
            writeln!(
                f,
                "\nLists missing from the account ({})",
                self.missing_lists.len()
            )?;
            for l in &self.missing_lists {
                writeln!(f, "  {l}")?;
            }
        }
        Ok(())
    }
}

/// The list settings of the old configuration, for the lists the account has.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ListConfig {
    /// Old collection id to its display name (the id when it has none), for every collection.
    pub names: BTreeMap<String, String>,
    pub lists: BTreeMap<String, ListPrefs>,
    pub groups: Vec<Group>,
    pub default_list: Option<String>,
}

#[derive(Serialize)]
struct Lists<'a> {
    lists: BTreeMap<&'a str, &'a ListPrefs>,
}

#[derive(Serialize)]
struct Groups<'a> {
    groups: [&'a Group; 1],
}

#[derive(Serialize)]
struct DefaultList<'a> {
    default_list: &'a str,
}

fn comment(name: &str) -> String {
    let one_line: String = name
        .chars()
        .map(|c| {
            if c.is_control() || matches!(c, '\u{2028}' | '\u{2029}') {
                ' '
            } else {
                c
            }
        })
        .collect();
    format!("# {one_line}\n")
}

impl ListConfig {
    /// The TOML to put in the new configuration. Old ids become `ids[old]`, or the list's
    /// display name when `by_name` (a dry run: two lists with one name get `(1)`, `(2)`, none of
    /// them a label another list already has). A list the account lacks is left out; with
    /// actual ids, a list of the account without an id, or two lists with one id, is an error.
    pub fn render(
        &self,
        ids: &BTreeMap<String, String>,
        by_name: bool,
    ) -> Result<String, ImportError> {
        let mut map: BTreeMap<&str, String> = BTreeMap::new();
        if by_name {
            let mut count: BTreeMap<&str, usize> = BTreeMap::new();
            for n in self.names.values() {
                *count.entry(n).or_default() += 1;
            }
            // Every name that is its own label is taken before any number is chosen.
            let mut taken: BTreeSet<String> = count
                .iter()
                .filter(|(_, n)| **n == 1)
                .map(|(n, _)| (*n).to_string())
                .collect();
            let mut seen: BTreeMap<&str, usize> = BTreeMap::new();
            for (id, name) in &self.names {
                let label = if count[name.as_str()] > 1 {
                    let n = seen.entry(name).or_default();
                    loop {
                        *n += 1;
                        let label = format!("{name} ({n})");
                        if taken.insert(label.clone()) {
                            break label;
                        }
                    }
                } else {
                    name.clone()
                };
                map.insert(id, label);
            }
        } else {
            let mut used: BTreeMap<&str, &str> = BTreeMap::new();
            for id in self.names.keys() {
                let new = ids.get(id).ok_or_else(|| {
                    ImportError::Refused(format!("the new account has no list for {id}"))
                })?;
                if let Some(other) = used.insert(new, id) {
                    return Err(ImportError::Refused(format!(
                        "{other} and {id} are both {new} in the new account"
                    )));
                }
                map.insert(id, new.clone());
            }
        }
        let mut out = String::new();
        if let Some(d) = self.default_list.as_ref().and_then(|d| map.get(d.as_str())) {
            out.push_str(&toml::to_string(&DefaultList { default_list: d }).expect("serialises"));
            out.push('\n');
        }
        for (id, prefs) in &self.lists {
            let Some(new) = map.get(id.as_str()) else {
                continue;
            };
            out.push_str(&comment(self.names.get(id).map_or(id, |n| n)));
            let one = Lists {
                lists: BTreeMap::from([(new.as_str(), prefs)]),
            };
            out.push_str(&toml::to_string(&one).expect("serialises"));
            out.push('\n');
        }
        for g in &self.groups {
            let mapped = Group {
                name: g.name.clone(),
                lists: g
                    .lists
                    .iter()
                    .filter_map(|l| map.get(l.as_str()).cloned())
                    .collect(),
            };
            out.push_str(&comment(&g.name));
            out.push_str(&toml::to_string(&Groups { groups: [&mapped] }).expect("serialises"));
            out.push('\n');
        }
        Ok(out)
    }
}
