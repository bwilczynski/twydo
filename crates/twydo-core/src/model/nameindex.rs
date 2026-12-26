//! The tags and the custom field names that exist, collected from the tasks that have them (tag
//! hints design, section 3, and completion design, section 5).

use std::cmp::Reverse;
use std::collections::BTreeMap;

use super::Task;
use super::fields::{check_name, name_key};
use super::tags::check_tag;

/// One name and how many tasks have it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NameEntry {
    /// The most used spelling, as stored.
    pub name: String,
    /// The most used spelling a card can write, if there is one.
    pub writable: Option<String>,
    /// How many tasks the search finds by it.
    pub tasks: usize,
    key: String,
}

/// Every name once, the most used first, then by name.
#[derive(Debug, Clone)]
pub struct NameIndex {
    entries: Vec<NameEntry>,
    key: fn(&str) -> String,
}

/// What the search compares for tags: names with one key find the same tasks.
pub(crate) fn key(name: &str) -> String {
    name.replace(char::is_control, " ").trim().to_lowercase()
}

impl NameIndex {
    /// The index of the tasks with these tags, one item for each task.
    pub fn tags<'a>(tasks: impl IntoIterator<Item = &'a [String]>) -> NameIndex {
        let names = tasks.into_iter().map(|t| t.iter().map(String::as_str));
        NameIndex::collect(names, key, check_tag)
    }

    /// The index of the custom field names of `tasks`.
    pub fn fields<'a>(tasks: impl IntoIterator<Item = &'a Task>) -> NameIndex {
        let names = tasks
            .into_iter()
            .map(|t| t.fields.iter().map(|f| f.name.as_str()));
        NameIndex::collect(names, name_key, check_name)
    }

    fn collect<'a>(
        tasks: impl IntoIterator<Item = impl IntoIterator<Item = &'a str>>,
        key: fn(&str) -> String,
        check: fn(&str) -> Result<String, String>,
    ) -> NameIndex {
        // By key: the tasks, and how many of them use each spelling.
        let mut found: BTreeMap<String, (usize, BTreeMap<&str, usize>)> = BTreeMap::new();
        for tags in tasks {
            let mut counted: Vec<String> = Vec::new();
            for tag in tags {
                let key = key(tag);
                if key.is_empty() {
                    continue;
                }
                let (count, spellings) = found.entry(key.clone()).or_default();
                *spellings.entry(tag).or_default() += 1;
                if !counted.contains(&key) {
                    *count += 1;
                    counted.push(key);
                }
            }
        }
        let mut entries: Vec<NameEntry> = found
            .into_iter()
            .map(|(key, (tasks, spellings))| {
                let mut spellings: Vec<(&str, usize)> = spellings.into_iter().collect();
                // Stable, so a tie keeps code point order.
                spellings.sort_by_key(|&(_, n)| Reverse(n));
                let writable = spellings
                    .iter()
                    .find(|(s, _)| check(s).is_ok_and(|name| name == *s));
                NameEntry {
                    name: spellings[0].0.to_string(),
                    writable: writable.map(|(s, _)| s.to_string()),
                    tasks,
                    key,
                }
            })
            .collect();
        entries.sort_by_key(|e| Reverse(e.tasks));
        NameIndex { entries, key }
    }

    pub fn entries(&self) -> &[NameEntry] {
        &self.entries
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Whether `name` is a whole name some task has.
    pub fn has(&self, name: &str) -> bool {
        let key = (self.key)(name);
        self.entries.iter().any(|e| e.key == key)
    }

    /// The names `typed` is a part of: those it starts, then those that hold it elsewhere. A
    /// blank one is a part of all.
    pub fn matching(&self, typed: &str) -> Vec<&NameEntry> {
        let typed = (self.key)(typed);
        let (mut out, rest): (Vec<_>, Vec<_>) = self
            .entries
            .iter()
            .filter(|e| e.key.contains(&typed))
            .partition(|e| e.key.starts_with(&typed));
        out.extend(rest);
        out
    }
}
