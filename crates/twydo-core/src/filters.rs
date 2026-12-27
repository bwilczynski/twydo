//! Saved filters: search queries kept under a name in `[[filters]]` of `config.toml` (saved
//! filters design). Reading them never fails, so one bad entry cannot stop the daemon.
//! Changing them edits the text itself, so every other byte of the file stays.

use std::io;
use std::ops::Range;
use std::path::Path;

use schemars::JsonSchema;
use serde::{Deserialize, Deserializer, Serialize};
use toml_edit::{Document, Item, Table};

use crate::configfile;

/// Why a change planned on an older filter, or an older order of them, is refused.
pub const CHANGED: &str = "the filter changed; check it and try again";

/// A named query. The query may be wrong; whoever runs it says so.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Filter {
    /// Trimmed, on one line and unique ignoring case.
    pub name: String,
    pub query: String,
}

/// The filters of a configuration, in file order.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, JsonSchema)]
pub struct Filters {
    pub list: Vec<Filter>,
    /// What to tell the user about each entry that cannot be used.
    pub left_out: Vec<String>,
}

impl<'de> Deserialize<'de> for Filters {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Filters, D::Error> {
        Ok(Filters::of(&toml::Value::deserialize(d)?))
    }
}

/// Whether two filter names count as one.
pub fn same_filter(a: &str, b: &str) -> bool {
    a.trim().to_lowercase() == b.trim().to_lowercase()
}

impl Filters {
    fn of(value: &toml::Value) -> Filters {
        let Some(entries) = value.as_array() else {
            return Filters {
                list: Vec::new(),
                left_out: vec!["config: write filters as [[filters]] tables".into()],
            };
        };
        let mut out = Filters::default();
        for entry in read(entries) {
            match entry {
                Ok(f) => out.list.push(f),
                Err(why) => out.left_out.push(why),
            }
        }
        out
    }

    /// The filter called `name`, ignoring case.
    pub fn find(&self, name: &str) -> Option<&Filter> {
        self.list.iter().find(|f| same_filter(&f.name, name))
    }
}

/// Every entry in file order: the filter, or why it is left out.
fn read(entries: &[toml::Value]) -> Vec<Result<Filter, String>> {
    let mut taken: Vec<String> = Vec::new();
    let one = |entry: &toml::Value| -> Result<Filter, String> {
        let table = entry.as_table().ok_or("it is not a table")?;
        if let Some(key) = table
            .keys()
            .find(|k| !matches!(k.as_str(), "name" | "query"))
        {
            return Err(format!("unknown key {key:?}"));
        }
        let text = |key: &str| match table.get(key) {
            Some(v) => v.as_str().ok_or(format!("{key} must be a string")),
            None => Err(format!("{key} is missing")),
        };
        Ok(Filter {
            name: valid_name(text("name")?)?,
            query: text("query")?.to_string(),
        })
    };
    let mut out = Vec::new();
    for (i, entry) in entries.iter().enumerate() {
        let read = one(entry).and_then(|f| {
            if taken.iter().any(|t| same_filter(t, &f.name)) {
                return Err(format!("the name {:?} is taken", f.name));
            }
            taken.push(f.name.clone());
            Ok(f)
        });
        out.push(read.map_err(|why| format!("config: filter {} is left out: {why}", i + 1)));
    }
    out
}

/// `name` as it is kept, or why it cannot be a name.
pub fn valid_name(name: &str) -> Result<String, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("name must not be empty".into());
    }
    if name.contains(char::is_control) {
        return Err("name must be on one line".into());
    }
    Ok(name.to_string())
}

/// One change of the filters, with what it was planned on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Change {
    /// A new filter, after the others.
    Create(Filter),
    Update {
        expected: Filter,
        new: Filter,
    },
    Delete(Filter),
    /// The names of `expected` in their new order.
    Reorder {
        expected: Vec<Filter>,
        names: Vec<String>,
    },
}

/// Makes `change` in the configuration at `path`, which must belong to `vdir`; returns the new
/// text of the file.
pub fn apply(path: &Path, vdir: &Path, change: &Change) -> io::Result<String> {
    apply_holding(path, vdir, change, || Ok(()))
}

/// [`apply`] that asks `hold` once the file is locked and keeps what it gives until the file is
/// written; an error of it leaves the file alone.
pub fn apply_holding<G>(
    path: &Path,
    vdir: &Path,
    change: &Change,
    hold: impl FnOnce() -> io::Result<G>,
) -> io::Result<String> {
    let mut held = None;
    let mut written = String::new();
    configfile::edit(path, vdir, |text| {
        held = Some(hold()?);
        let new =
            changed(text, change).map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))?;
        written.clone_from(&new);
        Ok(new)
    })?;
    drop(held);
    Ok(written)
}

/// `text` with `change` made in it.
pub fn changed(text: &str, change: &Change) -> Result<String, String> {
    let held = Held::read(text)?;
    let before: Vec<Filter> = held.filters().cloned().collect();
    let mut want = before.clone();
    let taken = |name: &str| before.iter().find(|f| same_filter(&f.name, name));
    let new = match change {
        Change::Create(f) => {
            let f = checked(f)?;
            if let Some(old) = taken(&f.name) {
                return Err(format!("a filter named {:?} exists already", old.name));
            }
            want.push(f.clone());
            held.insert(&f)
        }
        Change::Update { expected, new } => {
            let new = checked(new)?;
            let at = position(&before, expected)?;
            if taken(&new.name).is_some_and(|f| f != expected) {
                return Err(format!("a filter named {:?} exists already", new.name));
            }
            want[at] = new.clone();
            held.update(at, &new)
        }
        Change::Delete(expected) => {
            let at = position(&before, expected)?;
            want.remove(at);
            held.delete(at)
        }
        Change::Reorder { expected, names } => {
            if *expected != before {
                return Err("the filters changed; try again".into());
            }
            let order: Option<Vec<usize>> = names
                .iter()
                .map(|n| before.iter().position(|f| f.name == *n))
                .collect();
            let order = order.ok_or("the filters changed; try again")?;
            let mut sorted = order.clone();
            sorted.sort_unstable();
            if !sorted.into_iter().eq(0..before.len()) {
                return Err("the new order must name every filter once".into());
            }
            want = order.iter().map(|&i| before[i].clone()).collect();
            held.reorder(&order)
        }
    };
    // An entry that was left out for its name may come up, or hide another, once names move.
    let after = Held::read(&new)?;
    if !after.filters().eq(want.iter()) || after.entries.len() - want.len() != held.hidden() {
        return Err("two filters in config.toml have one name; fix that there first".into());
    }
    Ok(new)
}

fn checked(f: &Filter) -> Result<Filter, String> {
    Ok(Filter {
        name: valid_name(&f.name)?,
        query: f.query.clone(),
    })
}

fn position(filters: &[Filter], expected: &Filter) -> Result<usize, String> {
    let at = filters.iter().position(|f| f == expected);
    at.ok_or_else(|| CHANGED.to_string())
}

/// One `[[filters]]` entry in the text.
struct Entry {
    /// Its lines, with the comment lines directly above.
    lines: Range<usize>,
    /// The filter with the places of its two values; `None` when it is left out.
    filter: Option<(Filter, Range<usize>, Range<usize>)>,
}

struct Held<'a> {
    text: &'a str,
    entries: Vec<Entry>,
}

impl<'a> Held<'a> {
    fn read(text: &'a str) -> Result<Held<'a>, String> {
        let doc = Document::parse(text).map_err(|e| e.to_string())?;
        let tables = match doc.get("filters") {
            None => {
                return Ok(Held {
                    text,
                    entries: Vec::new(),
                });
            }
            Some(Item::ArrayOfTables(a)) => a,
            Some(_) => {
                return Err("write the filters in config.toml as [[filters]] tables first".into());
            }
        };
        let values: toml::Table = toml::from_str(text).map_err(|e| e.to_string())?;
        let read = read(values["filters"].as_array().map_or(&[], Vec::as_slice));
        let place = |t: &Table, key: &str| t.get(key).and_then(Item::span);
        let entries = tables.iter().zip(read).map(|(table, read)| {
            let head = table.span().ok_or("cannot find a filter in config.toml")?;
            let end = last_byte(table).max(head.end);
            let filter = match (read, place(table, "name"), place(table, "query")) {
                (Ok(f), Some(name), Some(query)) => Some((f, name, query)),
                _ => None,
            };
            Ok(Entry {
                lines: with_comments(text, line_start(text, head.start))..line_end(text, end),
                filter,
            })
        });
        let entries = entries.collect::<Result<Vec<_>, String>>()?;
        Ok(Held { text, entries })
    }

    fn filters(&self) -> impl Iterator<Item = &Filter> {
        self.shown().map(|(_, f)| f)
    }

    /// The entries that are filters.
    fn shown(&self) -> impl Iterator<Item = (&Entry, &Filter)> {
        self.entries
            .iter()
            .filter_map(|e| e.filter.as_ref().map(|(f, ..)| (e, f)))
    }

    fn hidden(&self) -> usize {
        self.entries.iter().filter(|e| e.filter.is_none()).count()
    }

    fn newline(&self) -> &'static str {
        if self.text.contains("\r\n") {
            "\r\n"
        } else {
            "\n"
        }
    }

    fn insert(&self, f: &Filter) -> String {
        let nl = self.newline();
        let at = self.entries.iter().map(|e| e.lines.end).max();
        let (before, after) = self.text.split_at(at.unwrap_or(self.text.len()));
        let mut out = before.to_string();
        if !out.is_empty() {
            if !out.ends_with('\n') {
                out.push_str(nl);
            }
            out.push_str(nl);
        }
        let (name, query) = (literal(&f.name), literal(&f.query));
        out.push_str(&format!(
            "[[filters]]{nl}name = {name}{nl}query = {query}{nl}"
        ));
        if !after.is_empty() && !after.starts_with(['\n', '\r']) {
            out.push_str(nl);
        }
        out + after
    }

    fn update(&self, at: usize, new: &Filter) -> String {
        let (entry, old) = self.shown().nth(at).expect("a filter");
        let (_, name, query) = entry.filter.as_ref().expect("a filter");
        let mut edits = Vec::new();
        if old.name != new.name {
            edits.push((name.clone(), literal(&new.name)));
        }
        if old.query != new.query {
            edits.push((query.clone(), literal(&new.query)));
        }
        // From the end, so the places before stay right.
        edits.sort_by_key(|(place, _)| std::cmp::Reverse(place.start));
        let mut out = self.text.to_string();
        for (place, with) in edits {
            out.replace_range(place, &with);
        }
        out
    }

    fn delete(&self, at: usize) -> String {
        let lines = self.shown().nth(at).expect("a filter").0.lines.clone();
        let (mut before, mut after) = (&self.text[..lines.start], &self.text[lines.end..]);
        // One of the blank lines around it goes too.
        let blank = |s: &str| s.ends_with("\n\n") || s.ends_with("\n\r\n");
        if let Some(rest) = after.strip_prefix("\r\n").or(after.strip_prefix('\n')) {
            after = rest;
        } else if after.is_empty() && blank(before) {
            before = before
                .strip_suffix("\r\n")
                .unwrap_or(&before[..before.len() - 1]);
        }
        format!("{before}{after}")
    }

    /// Entry `order[i]` of the filters goes to the place of the `i`th.
    fn reorder(&self, order: &[usize]) -> String {
        let places: Vec<Range<usize>> = self.shown().map(|(e, _)| e.lines.clone()).collect();
        let mut out = String::with_capacity(self.text.len() + 2);
        let mut done = 0;
        for (place, &from) in places.iter().zip(order) {
            out.push_str(&self.text[done..place.start]);
            let moved = &self.text[places[from].clone()];
            out.push_str(moved);
            // The last line of the file may lack its end.
            if !moved.ends_with('\n') && place.end < self.text.len() {
                out.push_str(self.newline());
            }
            done = place.end;
        }
        out.push_str(&self.text[done..]);
        out
    }
}

fn literal(text: &str) -> String {
    toml_edit::Value::from(text).to_string().trim().to_string()
}

/// The end of the last thing written in `table`, tables below it included.
fn last_byte(table: &Table) -> usize {
    let end = |item: &Item| match item {
        Item::Table(t) => last_byte(t),
        Item::ArrayOfTables(a) => a.iter().map(last_byte).max().unwrap_or(0),
        other => other.span().map_or(0, |s| s.end),
    };
    let own = table.span().map_or(0, |s| s.end);
    table
        .iter()
        .map(|(_, item)| end(item))
        .fold(own, usize::max)
}

fn line_start(text: &str, at: usize) -> usize {
    text[..at].rfind('\n').map_or(0, |i| i + 1)
}

/// Behind the end of the line `at` is in.
fn line_end(text: &str, at: usize) -> usize {
    text[at..].find('\n').map_or(text.len(), |i| at + i + 1)
}

/// The start of the comment lines that end where the line at `start` begins.
fn with_comments(text: &str, start: usize) -> usize {
    let mut at = start;
    while at > 0 {
        let above = line_start(text, at - 1);
        if !text[above..at].trim_start().starts_with('#') {
            break;
        }
        at = above;
    }
    at
}
