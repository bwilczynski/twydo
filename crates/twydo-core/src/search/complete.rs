//! What can be typed next in a query (tag hints design, section 5, and completion design,
//! section 5). The parser says which part of the query the cursor is in, and every name offered
//! is read by it again.

use std::collections::{HashMap, HashSet};
use std::ops::Range;

use chrono::NaiveDate;

use super::{Parser, Slot, SlotKind, Test, has_value, quote};
use crate::model::fields::{name_key, same_name};
use crate::model::nameindex::NameIndex;
use crate::model::tags::shown;
use crate::views::{Snapshot, list_name, lists_in_order};

/// The filters a query has, in the order they are offered.
const FILTERS: [&str; 5] = ["is", "due", "list", "tag", "has"];
const IS: [&str; 4] = ["open", "done", "cancelled", "repeating"];
const DAYS: [&str; 9] = [
    "today",
    "tomorrow",
    "monday",
    "tuesday",
    "wednesday",
    "thursday",
    "friday",
    "saturday",
    "sunday",
];

/// One way to go on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Choice {
    /// As it is listed: with a count, or with the id of a list.
    pub shown: String,
    /// What takes the place of [`Completion::at`].
    pub written: String,
}

/// What can stand where the cursor is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Completion {
    /// The bytes of the query a choice replaces.
    pub at: Range<usize>,
    /// The best first; never empty.
    pub choices: Vec<Choice>,
    /// Something is typed there already, which the choices fit.
    pub typed: bool,
}

/// The name of a tag term in a query, finished or not.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TagTerm {
    /// The name as the search reads it, blank when none is typed yet.
    pub name: String,
    /// The bytes of the query it takes, with its quotes.
    pub at: Range<usize>,
    quoted: bool,
    /// Written as `tag:…`, not `#…`.
    filter: bool,
}

impl TagTerm {
    /// Whether this is `tag:none`, the filter for tasks without tags.
    pub fn is_untagged(&self) -> bool {
        self.filter && !self.quoted && self.name.eq_ignore_ascii_case("none")
    }

    /// What to write at [`TagTerm::at`] to ask for `tag`. Quotes stay: the next term may
    /// start right after them.
    pub fn completed(&self, tag: &str) -> String {
        let name = shown(tag)[1..].to_string();
        let bare = !name.starts_with('"');
        if bare && (self.quoted || (self.filter && name.eq_ignore_ascii_case("none"))) {
            quote(&name)
        } else {
            name
        }
    }
}

impl Slot {
    /// This as a tag term, if it is one.
    fn tag(self) -> Option<TagTerm> {
        matches!(self.kind, SlotKind::Tag | SlotKind::TagFilter).then_some(TagTerm {
            filter: self.kind == SlotKind::TagFilter,
            name: self.name,
            at: self.at,
            quoted: self.quoted,
        })
    }

    /// The ways to write `name` here: bare unless there are quotes already, and quoted.
    fn forms(&self, name: &str) -> Vec<String> {
        let bare = (!self.quoted).then(|| name.to_string());
        bare.into_iter().chain([quote(name)]).collect()
    }
}

/// The part of `text` that byte `caret` is in or right behind. The rest of the query may be
/// wrong.
fn slot_at(text: &str, caret: usize, snap: &Snapshot, today: NaiveDate) -> Option<Slot> {
    let mut parser = Parser::new(text, snap, today);
    parser.scan();
    parser
        .slots
        .into_iter()
        // Before a word stands nothing yet; before a name stands what it belongs to.
        .filter(|s| s.kind != SlotKind::Word || caret > s.at.start)
        .find(|s| (s.at.start..=s.at.end).contains(&caret))
}

/// The tag term whose name byte `caret` of `text` is in or right behind. The rest of the query
/// may be wrong.
pub fn tag_term_at(text: &str, caret: usize, snap: &Snapshot, today: NaiveDate) -> Option<TagTerm> {
    slot_at(text, caret, snap, today)?.tag()
}

/// What can be typed at byte `caret` of `text`. `None` when nothing fits, or when what is there
/// is whole.
pub fn completion_at(
    text: &str,
    caret: usize,
    snap: &Snapshot,
    today: NaiveDate,
) -> Option<Completion> {
    let slot = slot_at(text, caret, snap, today)?;
    let reader = Reader { snap, today };
    // A field takes the next word as its value, also after a space.
    let last = text[slot.at.end..].trim().is_empty();
    let mut typed = !slot.name.trim().is_empty();
    let choices = match slot.kind {
        SlotKind::Tag | SlotKind::TagFilter => tags(slot.clone().tag()?, snap)?,
        SlotKind::Is => words(&slot, "", &slot.name, &IS)?,
        SlotKind::Due => {
            let day = slot.name.trim_start_matches(['<', '>', '=']);
            let sign = &slot.name[..slot.name.len() - day.len()];
            if !["", "<", "<=", ">", ">="].contains(&sign) {
                return None;
            }
            typed = !day.is_empty();
            if reader
                .reads(&format!("due:{}", quote(&slot.name)))
                .is_some()
            {
                return None;
            }
            let mut days = DAYS.to_vec();
            if sign.is_empty() {
                days.push("none");
            }
            words(&slot, sign, day, &days)?
        }
        SlotKind::List => reader.lists(&slot)?,
        SlotKind::Has => reader.has(&slot)?,
        SlotKind::Field if last => reader.fields(&slot, "field.", &NameIndex::fields(&snap.tasks)),
        SlotKind::Word if slot.name.starts_with(char::is_alphabetic) => {
            let typed = slot.name.to_lowercase();
            let filters = FILTERS.iter().filter(|f| f.starts_with(&typed));
            let mut out: Vec<Choice> = filters.map(|f| plain(format!("{f}:"))).collect();
            if last {
                out.extend(reader.fields(&slot, "", &NameIndex::fields(&snap.tasks)));
            }
            out
        }
        SlotKind::Field | SlotKind::Word => return None,
    };
    (!choices.is_empty()).then_some(Completion {
        at: slot.at,
        choices,
        typed,
    })
}

/// A choice listed as it is written.
fn plain(written: String) -> Choice {
    Choice {
        shown: written.clone(),
        written,
    }
}

/// `items` whose key holds `typed`, those that start with it first.
fn matching<T>(items: Vec<(String, T)>, typed: &str) -> Vec<T> {
    let typed = typed.to_lowercase();
    let mut found: Vec<(String, T)> = items
        .into_iter()
        .map(|(key, item)| (key.to_lowercase(), item))
        .filter(|(key, _)| key.contains(&typed))
        .collect();
    found.sort_by_key(|(key, _)| !key.starts_with(&typed));
    found.into_iter().map(|(_, item)| item).collect()
}

/// The fixed `values` that fit `typed`, behind `sign`. `None` when it is one of them.
fn words(slot: &Slot, sign: &str, typed: &str, values: &[&str]) -> Option<Vec<Choice>> {
    if values.iter().any(|v| v.eq_ignore_ascii_case(typed)) {
        return None;
    }
    let items = values.iter().map(|v| {
        let value = format!("{sign}{v}");
        let written = if slot.quoted { quote(&value) } else { value };
        let shown = v.to_string();
        (shown.clone(), Choice { shown, written })
    });
    Some(matching(items.collect(), typed))
}

fn tags(term: TagTerm, snap: &Snapshot) -> Option<Vec<Choice>> {
    let index = NameIndex::tags(snap.tasks.iter().map(|t| t.tags.as_slice()));
    let blank = term.name.trim().is_empty();
    if term.is_untagged() || (!blank && index.has(&term.name)) {
        return None;
    }
    let found = index.matching(&term.name).into_iter();
    let choices = found.map(|e| Choice {
        shown: format!("{} {}", shown(&e.name), e.tasks),
        written: term.completed(&e.name),
    });
    Some(choices.collect())
}

/// Reads what would be written, so that nothing is offered that means something else.
struct Reader<'a> {
    snap: &'a Snapshot,
    today: NaiveDate,
}

impl Reader<'_> {
    /// The only term of `text`, when it is one that can be answered.
    fn reads(&self, text: &str) -> Option<Test> {
        // The query is one line.
        if text.contains(char::is_control) {
            return None;
        }
        let mut parser = Parser::new(text, self.snap, self.today);
        parser.run().ok()?;
        let term = parser.terms.pop()?;
        (parser.terms.is_empty() && !term.not).then_some(term.test)
    }

    /// The first of `forms` that `prefix` turns into `wanted`.
    fn written(&self, prefix: &str, forms: Vec<String>, wanted: &Test) -> Option<String> {
        let mut forms = forms.into_iter();
        forms.find(|w| self.reads(&format!("{prefix}{w}")).as_ref() == Some(wanted))
    }

    /// Every list, by its name when the search finds it by that, else by its id.
    fn lists(&self, slot: &Slot) -> Option<Vec<Choice>> {
        let whole = Parser::new("", self.snap, self.today).list(&slot.name);
        if whole.is_ok() {
            return None;
        }
        let mut counts: HashMap<&str, usize> = HashMap::new();
        for task in &self.snap.tasks {
            *counts.entry(&task.collection).or_default() += 1;
        }
        let mut items = Vec::new();
        for id in lists_in_order(self.snap) {
            let name = list_name(self.snap, &id);
            let tasks = counts.get(id.as_str()).copied().unwrap_or(0);
            let wanted = Test::List(id.clone());
            if let Some(written) = self.written("list:", slot.forms(&name), &wanted) {
                let shown = format!("{written} {tasks}");
                items.push((name, Choice { shown, written }));
            } else if let Some(written) = self.written("list:", slot.forms(&id), &wanted) {
                let plain = name.replace(char::is_control, " ");
                let shown = format!("{plain} ({id}) {tasks}");
                items.push((format!("{name} {id}"), Choice { shown, written }));
            }
        }
        Some(matching(items, &slot.name))
    }

    fn has(&self, slot: &Slot) -> Option<Vec<Choice>> {
        let index = NameIndex::fields(&self.snap.tasks);
        if index.has(&slot.name) {
            return None;
        }
        // What each would find, in one pass: this runs on every frame.
        let mut counts: HashMap<String, usize> = HashMap::new();
        for task in &self.snap.tasks {
            let valued = task.fields.iter().filter(|f| has_value(f));
            let names: HashSet<String> = valued.map(|f| name_key(&f.name)).collect();
            for name in names {
                *counts.entry(name).or_default() += 1;
            }
        }
        let choices = index.matching(&slot.name).into_iter().filter_map(|e| {
            let wanted = Test::Has(e.name.clone());
            let written = self.written("has:", slot.forms(&e.name), &wanted)?;
            let tasks = counts.get(&name_key(&e.name)).copied().unwrap_or(0);
            let shown = format!("{written} {tasks}");
            Some(Choice { shown, written })
        });
        Some(choices.collect())
    }

    /// The field names that go on from the one at `slot`, with their colon. A bare word goes on
    /// only to names that start with it, and needs `field.` before one the search would read as
    /// something else.
    fn fields(&self, slot: &Slot, prefix: &str, index: &NameIndex) -> Vec<Choice> {
        let word = slot.kind == SlotKind::Word;
        let typed = name_key(&slot.name);
        let found = index.matching(&slot.name).into_iter();
        found
            .filter(|e| !word || name_key(&e.name).starts_with(&typed))
            .filter_map(|e| {
                let mut forms = slot.forms(&e.name).into_iter().flat_map(|form| {
                    let behind = word.then(|| format!("field.{form}:"));
                    [Some(format!("{form}:")), behind].into_iter().flatten()
                });
                let written = forms.find(|w| match self.reads(&format!("{prefix}{w}x")) {
                    Some(Test::Field { name, value }) => same_name(&name, &e.name) && value == "x",
                    _ => false,
                })?;
                Some(plain(written))
            })
            .collect()
    }
}
