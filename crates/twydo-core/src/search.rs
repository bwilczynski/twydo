//! The search query (search design, section 4): how its text is read, and which tasks of a
//! [`Snapshot`] it finds. Both are pure; nothing here touches a file.

mod complete;

pub use complete::{Choice, Completion, TagTerm, completion_at, tag_term_at};

use std::ops::Range;

use chrono::{DateTime, NaiveDate};
use chrono_tz::Tz;

use crate::dateinput::parse_day;
use crate::model::fields::{CustomField, same_name};
use crate::model::tags::same_tag;
use crate::model::{Status, Task};
use crate::views::{Expansion, Snapshot, build_search, list_name, local_day};

const BRACKETS: &str = "brackets are not supported yet; quote the text";
const COMPARE: &str = "only due can be compared; quote the value to search for the text";
const EMPTY_QUOTES: &str = "nothing between the quotes";
const IS_VALUES: &str = "open, done, cancelled or repeating";
/// Filter names kept for later versions.
const RESERVED: [&str; 7] = [
    "title",
    "notes",
    "start",
    "completed",
    "created",
    "repeat",
    "parent",
];
/// The longest a word of the query is quoted back in a message, in characters.
const QUOTED_BACK: usize = 40;

/// A parsed query. Its dates and lists are those of the day and snapshot it was parsed against.
#[derive(Debug, Clone)]
pub struct Query {
    terms: Vec<Term>,
    /// Whether words and field values must match in case.
    sensitive: bool,
    notices: Vec<String>,
}

#[derive(Debug, Clone)]
struct Term {
    not: bool,
    test: Test,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Test {
    /// In the title, the notes or a field value.
    Text(String),
    Field {
        name: String,
        value: String,
    },
    Has(String),
    Tag(String),
    /// No tags at all.
    Untagged,
    Typed(TaskTest),
    Repeating,
    /// A list id.
    List(String),
}

/// The tests a query shares with the built-in views.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TaskTest {
    Status(Status),
    Due(Due),
}

impl TaskTest {
    /// Whether `task` passes, with its due day as it is in `tz`.
    pub(crate) fn holds(self, task: &Task, tz: Tz) -> bool {
        match self {
            TaskTest::Status(status) => task.status == status,
            TaskTest::Due(due) => {
                let day = task.due.as_ref().map(|d| local_day(d, tz));
                match due {
                    Due::None => day.is_none(),
                    Due::Before(x) => day.is_some_and(|d| d < x),
                    Due::Until(x) => day.is_some_and(|d| d <= x),
                    Due::On(x) => day == Some(x),
                    Due::From(x) => day.is_some_and(|d| d >= x),
                    Due::After(x) => day.is_some_and(|d| d > x),
                }
            }
        }
    }
}

/// A test of the due day.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Due {
    None,
    Before(NaiveDate),
    Until(NaiveDate),
    On(NaiveDate),
    From(NaiveDate),
    After(NaiveDate),
}

/// The tasks a query found, by index into the [`Snapshot::tasks`] it ran on.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Hits {
    found: Vec<bool>,
}

impl Hits {
    /// The hits in the order of the Search view, without its groups and context rows.
    pub fn ordered(&self, snap: &Snapshot, now: DateTime<Tz>) -> Vec<usize> {
        // Collapsed, the view's rows are exactly the hits.
        build_search(snap, self, now, &Expansion::default())
            .groups
            .into_iter()
            .flat_map(|(_, rows)| rows)
            .map(|row| row.task)
            .collect()
    }

    pub fn contains(&self, idx: usize) -> bool {
        self.found.get(idx).copied().unwrap_or(false)
    }

    pub fn len(&self) -> usize {
        self.found.iter().filter(|&&f| f).count()
    }

    pub fn is_empty(&self) -> bool {
        !self.found.contains(&true)
    }
}

/// Read `text` against the lists and fields of `snap`. `Ok(None)` is an empty query; `Err` is
/// the message that says what to write instead.
pub fn parse(text: &str, snap: &Snapshot, today: NaiveDate) -> Result<Option<Query>, String> {
    let mut parser = Parser::new(text, snap, today);
    parser.run()?;
    if parser.terms.is_empty() {
        return Ok(None);
    }
    // Field names, list names and filter words are not searched text, so their capitals do not
    // count. Without a capital the needles are lowercase already.
    let sensitive = parser.terms.iter().any(|t| match &t.test {
        Test::Text(s) | Test::Field { value: s, .. } => s.to_lowercase() != *s,
        _ => false,
    });
    let notices = parser.notices();
    Ok(Some(Query {
        terms: parser.terms,
        sensitive,
        notices,
    }))
}

impl Query {
    /// What the user should know about a result that is not an error.
    pub fn notices(&self) -> &[String] {
        &self.notices
    }

    /// The tasks of `snap` that every term matches: any status, in any list.
    pub fn hits(&self, snap: &Snapshot) -> Hits {
        let found = snap
            .tasks
            .iter()
            .map(|task| {
                self.terms
                    .iter()
                    .all(|term| self.matches(&term.test, task, snap) != term.not)
            })
            .collect();
        Hits { found }
    }

    fn matches(&self, test: &Test, task: &Task, snap: &Snapshot) -> bool {
        let contains = |hay: &str, needle: &str| {
            if self.sensitive {
                hay.contains(needle)
            } else {
                hay.to_lowercase().contains(needle)
            }
        };
        match test {
            Test::Text(needle) => {
                contains(&task.summary, needle)
                    || task
                        .description
                        .as_deref()
                        .is_some_and(|d| contains(d, needle))
                    || task
                        .fields
                        .iter()
                        .filter_map(value_of)
                        .any(|v| contains(v, needle))
            }
            Test::Field { name, value } => fields_named(task, name)
                .filter_map(value_of)
                .any(|v| contains(v, value)),
            Test::Has(name) => fields_named(task, name).any(has_value),
            Test::Tag(name) => has_tag(task, name),
            Test::Untagged => task.tags.is_empty(),
            Test::Typed(test) => test.holds(task, snap.tz()),
            Test::Repeating => task.rrule.is_some(),
            Test::List(id) => task.collection == *id,
        }
    }
}

/// A field's value, when it can be read and holds more than spaces.
fn value_of(field: &CustomField) -> Option<&str> {
    field.value.as_deref().filter(|v| !v.trim().is_empty())
}

/// Whether `has:` counts `field`: a value that cannot be read is one too.
fn has_value(field: &CustomField) -> bool {
    field.value.is_none() || value_of(field).is_some()
}

/// The fields of `task` called `name`; a blank name names none.
fn fields_named<'a>(task: &'a Task, name: &'a str) -> impl Iterator<Item = &'a CustomField> {
    task.fields
        .iter()
        .filter(move |f| !name.trim().is_empty() && same_name(&f.name, name))
}

/// Whether `task` has the whole tag `name`. A control character counts as a space, as the tag
/// is shown.
fn has_tag(task: &Task, name: &str) -> bool {
    let plain = |tag: &str| tag.replace(char::is_control, " ");
    let name = plain(name);
    task.tags.iter().any(|t| same_tag(&plain(t), &name))
}

/// A field or tag name a term asked for.
struct Asked {
    name: String,
    tag: bool,
    /// The whole word, when a field term may have been meant as text.
    word: Option<String>,
}

struct Parser<'a> {
    /// The text not yet read.
    rest: &'a str,
    snap: &'a Snapshot,
    today: NaiveDate,
    terms: Vec<Term>,
    asked: Vec<Asked>,
    /// The bytes of the whole text.
    len: usize,
    /// The names and values met so far that can be completed, also one that turned out wrong.
    slots: Vec<Slot>,
    /// What an open quote holds, when the text ended before it was closed.
    unclosed: Option<String>,
    /// The last term was wrong for want of a value, and `rest` starts with the next term.
    at_term: bool,
}

/// What a completable part of the query is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SlotKind {
    /// The name in `#…`.
    Tag,
    /// The name in `tag:…`.
    TagFilter,
    Is,
    Due,
    List,
    Has,
    /// The name behind `field.`, with no colon yet.
    Field,
    /// A word of text, which may be the start of a filter.
    Word,
}

/// One completable part of the query, finished or not.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Slot {
    kind: SlotKind,
    /// As the search reads it, blank when none is typed yet.
    name: String,
    /// The bytes of the query it takes, with its quotes.
    at: Range<usize>,
    quoted: bool,
}

impl<'a> Parser<'a> {
    fn new(text: &'a str, snap: &'a Snapshot, today: NaiveDate) -> Parser<'a> {
        Parser {
            rest: text.trim_start(),
            snap,
            today,
            terms: Vec::new(),
            asked: Vec::new(),
            len: text.len(),
            slots: Vec::new(),
            unclosed: None,
            at_term: false,
        }
    }

    /// Meet every term, going on after a wrong one. An open quote takes the rest of the text.
    fn scan(&mut self) {
        while !self.rest.is_empty() && self.unclosed.is_none() {
            let (start, not) = (self.rest, first_word(self.rest));
            self.at_term = false;
            if not.eq_ignore_ascii_case("not") {
                self.rest = &start[not.len()..];
            } else if self.term().is_err() {
                // What a wrong term left unread is its own, up to a space; after a closing
                // quote the next term may start.
                let read = &start[..start.len() - self.rest.len()];
                if !read.ends_with('"') && !self.at_term {
                    self.rest = &self.rest[first_word(self.rest).len()..];
                }
            }
            self.rest = self.rest.trim_start();
        }
    }

    /// Note the name or value `rest` starts with, before it is read and maybe refused.
    fn note(&mut self, kind: SlotKind) {
        let start = self.len - self.rest.len();
        let quoted = self.rest.starts_with('"');
        let (name, end) = if quoted {
            let from = self.rest;
            let read = self.quoted();
            let end = self.len - self.rest.len();
            self.rest = from;
            match self.unclosed.take() {
                Some(name) => (name, self.len),
                // Nothing between the quotes is a name not typed yet.
                None => (read.unwrap_or_default(), end),
            }
        } else {
            let name = first_word(self.rest);
            (name.to_string(), start + name.len())
        };
        self.slots.push(Slot {
            kind,
            name,
            at: start..end,
            quoted,
        });
    }

    fn run(&mut self) -> Result<(), String> {
        let mut not = false;
        while !self.rest.is_empty() {
            let word = first_word(self.rest);
            if word.eq_ignore_ascii_case("not") {
                if not {
                    return Err("write a single not".to_string());
                }
                not = true;
                self.rest = &self.rest[word.len()..];
            } else {
                let test = self.term()?;
                self.terms.push(Term { not, test });
                not = false;
            }
            self.rest = self.rest.trim_start();
        }
        if not {
            return Err("not needs something after it".to_string());
        }
        Ok(())
    }

    /// One term other than `not`. The first case that fits decides (section 4.5).
    fn term(&mut self) -> Result<Test, String> {
        let start = self.rest;
        if start.starts_with('"') {
            let text = self.quoted()?;
            let written = &start[..start.len() - self.rest.len()];
            return match self.rest.strip_prefix(':') {
                Some(rest) => {
                    self.rest = rest;
                    self.field(written, text)
                }
                None => Ok(Test::Text(text)),
            };
        }
        let word = first_word(start);
        if let Some(test) = self.prefixed_field(word)? {
            return Ok(test);
        }
        if let Some(after) = start.strip_prefix('#') {
            return self.hashed(after);
        }
        if word.starts_with('(') {
            return Err(BRACKETS.to_string());
        }
        if let Some(after) = word.strip_prefix('-').filter(|a| !a.is_empty()) {
            let meant = after.trim_start_matches('-');
            let mut meant = if meant.is_empty() { after } else { meant };
            // `-"pay rent"`, `-#"a b"` and `-tag:"a b"` are quoted back whole, not up to
            // the first space.
            let opens = |q: &usize| matches!(&meant[..*q], "" | "#") || meant[..*q].ends_with(':');
            if let Some(q) = meant.find('"').filter(opens) {
                let from = &start[word.len() - meant.len()..];
                self.rest = &from[q..];
                self.quoted()?;
                meant = &from[..from.len() - self.rest.len()];
            }
            let meant = if bracketed(meant) {
                quote(&short(meant))
            } else {
                short(meant)
            };
            return Err(format!("write not {meant}, or quote the text"));
        }
        if is_operator(word) {
            let word = quote(word);
            return Err(format!(
                "{word} is not supported yet; quote it to search for the word"
            ));
        }
        if let Some(meant) = compared_due(word) {
            return Err(meant);
        }
        if let Some(colon) = word.find(':').filter(|&i| i > 0) {
            self.rest = &start[colon + 1..];
            return self.filter(&word[..colon], word);
        }
        if word.ends_with(')') {
            return Err(BRACKETS.to_string());
        }
        self.note(SlotKind::Word);
        self.rest = &start[word.len()..];
        Ok(Test::Text(word.to_string()))
    }

    /// The term `#…`, with `after` the text behind the `#`.
    fn hashed(&mut self, after: &'a str) -> Result<Test, String> {
        self.rest = after;
        self.note(SlotKind::Tag);
        let name = if after.starts_with('"') {
            self.quoted()?
        } else {
            let name = first_word(after);
            if name.is_empty() {
                return Err("# needs a tag name".to_string());
            }
            if bracketed(name) {
                return Err(BRACKETS.to_string());
            }
            self.rest = &after[name.len()..];
            name.to_string()
        };
        self.tag(name)
    }

    fn tag(&mut self, name: String) -> Result<Test, String> {
        if name.trim().is_empty() {
            return Err(EMPTY_QUOTES.to_string());
        }
        self.asked.push(Asked {
            name: name.clone(),
            tag: true,
            word: None,
        });
        Ok(Test::Tag(name))
    }

    /// `field.name:` and `field."name":`, and the text that only looks like the second.
    fn prefixed_field(&mut self, word: &'a str) -> Result<Option<Test>, String> {
        const PREFIX: &str = "field.";
        if !word
            .get(..PREFIX.len())
            .is_some_and(|p| p.eq_ignore_ascii_case(PREFIX))
        {
            return Ok(None);
        }
        let start = self.rest;
        if start[PREFIX.len()..].starts_with('"') {
            self.rest = &start[PREFIX.len()..];
            self.note(SlotKind::Field);
            let name = self.quoted()?;
            let written = &start[..start.len() - self.rest.len()];
            if self.rest.starts_with(':') {
                self.slots.pop();
            }
            return match self.rest.strip_prefix(':') {
                Some(rest) => {
                    self.rest = rest;
                    self.field(written, name).map(Some)
                }
                None => Ok(Some(Test::Text(written.to_string()))),
            };
        }
        let Some(colon) = word[PREFIX.len()..].find(':') else {
            self.rest = &start[PREFIX.len()..];
            self.note(SlotKind::Field);
            self.rest = start;
            return Ok(None);
        };
        if colon == 0 {
            return Err("field. needs a name".to_string());
        }
        let end = PREFIX.len() + colon;
        self.rest = &start[end + 1..];
        self.field(&start[..end], start[PREFIX.len()..end].to_string())
            .map(Some)
    }

    /// The term `name:…`, with `rest` just after the colon.
    fn filter(&mut self, name: &str, word: &str) -> Result<Test, String> {
        let attached = !self.rest.is_empty() && !self.rest.starts_with(char::is_whitespace);
        match name.to_lowercase().as_str() {
            "is" => {
                self.note(SlotKind::Is);
                let needs = format!("a value right after the colon; use {IS_VALUES}");
                let value = self.filter_value(name, &needs)?;
                Ok(match value.to_lowercase().as_str() {
                    "open" => Test::Typed(TaskTest::Status(Status::Open)),
                    "done" => Test::Typed(TaskTest::Status(Status::Completed)),
                    "cancelled" => Test::Typed(TaskTest::Status(Status::Cancelled)),
                    "repeating" => Test::Repeating,
                    _ => {
                        return Err(format!("unknown {name}:{}; use {IS_VALUES}", short(&value)));
                    }
                })
            }
            "has" => {
                self.note(SlotKind::Has);
                let needs = "a field name right after the colon";
                let field = self.filter_value(name, needs)?;
                if field.trim().is_empty() {
                    return Err(format!("{name}: needs a field name"));
                }
                self.asked.push(Asked {
                    name: field.clone(),
                    tag: false,
                    word: None,
                });
                Ok(Test::Has(field))
            }
            "tag" => {
                self.note(SlotKind::TagFilter);
                let quoted = self.rest.starts_with('"');
                let needs = "a tag name or none right after the colon";
                let value = self.filter_value(name, needs)?;
                if !quoted && value.eq_ignore_ascii_case("none") {
                    Ok(Test::Untagged)
                } else {
                    self.tag(value)
                }
            }
            "list" => {
                self.note(SlotKind::List);
                let needs = "a list name or id right after the colon";
                let value = self.filter_value(name, needs)?;
                self.list(&value).map(Test::List)
            }
            "due" => {
                self.note(SlotKind::Due);
                let needs = "a date or none right after the colon";
                let value = self.filter_value(name, needs)?;
                self.due(&value).map(|due| Test::Typed(TaskTest::Due(due)))
            }
            "no" => {
                self.rest = self.rest.trim_start();
                let field = if self.rest.starts_with('"') {
                    self.quoted()?
                } else {
                    first_word(self.rest).to_string()
                };
                let field = if field.is_empty() {
                    "amount".to_string()
                } else {
                    field
                };
                Err(format!("write not has:{}", as_name(&field)))
            }
            lower if RESERVED.contains(&lower) => Err(format!(
                "{name}: is reserved; use field.{name}: for a custom field"
            )),
            _ => {
                // `10:30` is read as a field, but may have been meant as text.
                let meant_as_text = attached && !self.rest.starts_with('"');
                let test = self.field(name, name.to_string())?;
                if meant_as_text && let Some(asked) = self.asked.last_mut() {
                    asked.word = Some(word.to_string());
                }
                Ok(test)
            }
        }
    }

    /// The value of a built-in filter: quoted, or the word that follows the colon directly.
    fn filter_value(&mut self, name: &str, needs: &str) -> Result<String, String> {
        if self.rest.starts_with('"') {
            return self.quoted();
        }
        let value = first_word(self.rest);
        if value.is_empty() {
            return Err(format!("{name}: needs {needs}"));
        }
        if bracketed(value) {
            return Err(BRACKETS.to_string());
        }
        self.rest = &self.rest[value.len()..];
        Ok(value.to_string())
    }

    /// A custom field's term, with `rest` just after the colon. `written` is the name as the
    /// user wrote it, for messages.
    fn field(&mut self, written: &str, name: String) -> Result<Test, String> {
        let spaced = self.rest.starts_with(char::is_whitespace);
        self.rest = self.rest.trim_start();
        let needs = || {
            format!(
                "{}: needs a value; use has:{} for any value",
                short(written),
                as_name(&name)
            )
        };
        if self.rest.is_empty() {
            return Err(needs());
        }
        let value = if self.rest.starts_with('"') {
            self.quoted()?
        } else {
            let value = first_word(self.rest);
            // After a space, what looks like the next term is not taken as the value.
            if spaced
                && (value.eq_ignore_ascii_case("not") || is_operator(value) || value.contains(':'))
            {
                // `#a:b` without its colon would be the value.
                self.at_term = !value.starts_with('#');
                return Err(format!("{}; quote the value if you mean it", needs()));
            }
            if bracketed(value) {
                return Err(BRACKETS.to_string());
            }
            if value.starts_with(['<', '>', '=']) {
                return Err(COMPARE.to_string());
            }
            self.rest = &self.rest[value.len()..];
            value.to_string()
        };
        self.asked.push(Asked {
            name: name.clone(),
            tag: false,
            word: None,
        });
        Ok(Test::Field { name, value })
    }

    /// The text of the quoted string `rest` starts with; `rest` moves past the closing quote.
    fn quoted(&mut self) -> Result<String, String> {
        let mut out = String::new();
        let mut chars = self.rest.char_indices().skip(1).peekable();
        while let Some((i, c)) = chars.next() {
            match c {
                '"' => {
                    self.rest = &self.rest[i + 1..];
                    if out.is_empty() {
                        return Err(EMPTY_QUOTES.to_string());
                    }
                    return Ok(out);
                }
                // Any other backslash is an ordinary character.
                '\\' => match chars.next_if(|&(_, n)| n == '"' || n == '\\') {
                    Some((_, escaped)) => out.push(escaped),
                    None => out.push('\\'),
                },
                c => out.push(c),
            }
        }
        self.unclosed = Some(out);
        Err("missing closing \"".to_string())
    }

    /// The id of the list `wanted` names: an id wins over a name.
    fn list(&self, wanted: &str) -> Result<String, String> {
        let key = wanted.to_lowercase();
        let lists = &self.snap.collections;
        let ids: Vec<&str> = lists
            .iter()
            .map(|c| c.id.as_str())
            .filter(|id| id.to_lowercase() == key)
            .collect();
        match ids.as_slice() {
            [id] => return Ok(id.to_string()),
            [] => {}
            _ => return Err(format!("several lists have the id {}", short(wanted))),
        }
        let named: Vec<&str> = lists
            .iter()
            .map(|c| c.id.as_str())
            .filter(|id| list_name(self.snap, id).to_lowercase() == key)
            .collect();
        match named.as_slice() {
            [id] => Ok(id.to_string()),
            [] => Err(format!("unknown list: {}", short(wanted))),
            _ => Err(format!(
                "several lists are named {}; use the id",
                short(wanted)
            )),
        }
    }

    fn due(&self, value: &str) -> Result<Due, String> {
        if value.eq_ignore_ascii_case("none") {
            return Ok(Due::None);
        }
        let (make, day): (fn(NaiveDate) -> Due, &str) = if let Some(d) = value.strip_prefix("<=") {
            (Due::Until, d)
        } else if let Some(d) = value.strip_prefix(">=") {
            (Due::From, d)
        } else if let Some(d) = value.strip_prefix('<') {
            (Due::Before, d)
        } else if let Some(d) = value.strip_prefix('>') {
            (Due::After, d)
        } else {
            (Due::On, value)
        };
        if day.is_empty() {
            return Err("due: needs a date or none right after the colon".to_string());
        }
        parse_day(day, self.today)
            .map(make)
            .ok_or_else(|| format!("can't read date \"{}\"", short(day)))
    }

    /// One notice for each tag and field name that no task has, in the order asked.
    fn notices(&self) -> Vec<String> {
        let mut seen: Vec<&Asked> = Vec::new();
        let mut out = Vec::new();
        for asked in &self.asked {
            let same = |s: &&Asked| {
                s.tag == asked.tag
                    && if asked.tag {
                        same_tag(&s.name, &asked.name)
                    } else {
                        same_name(&s.name, &asked.name)
                    }
            };
            if seen.iter().any(same) {
                continue;
            }
            seen.push(asked);
            let known = self.snap.tasks.iter().any(|t| {
                if asked.tag {
                    has_tag(t, &asked.name)
                } else {
                    fields_named(t, &asked.name).next().is_some()
                }
            });
            if known {
                continue;
            }
            let kind = if asked.tag { "tag" } else { "field" };
            let name = quote(&short(&asked.name));
            let mut notice = format!("no task has a {kind} named {name}");
            if let Some(word) = &asked.word {
                notice.push_str(&format!(
                    "; write {} to search for the text",
                    quote(&short(word))
                ));
            }
            // `has:tag` asks for a custom field, but may have been meant for tags.
            let asks_has_tag = |t: &Term| matches!(&t.test, Test::Has(n) if same_name(n, "tag"));
            if !asked.tag && same_name(&asked.name, "tag") && self.terms.iter().any(asks_has_tag) {
                notice.push_str("; write not tag:none for tasks with tags");
            }
            out.push(notice);
        }
        out
    }
}

/// `text` up to the next space.
fn first_word(text: &str) -> &str {
    &text[..text.find(char::is_whitespace).unwrap_or(text.len())]
}

fn is_operator(word: &str) -> bool {
    word.eq_ignore_ascii_case("or") || word.eq_ignore_ascii_case("and")
}

/// Whether an unquoted word or value looks like grouping, which is kept for later.
fn bracketed(text: &str) -> bool {
    text.starts_with('(') || text.ends_with(')')
}

/// The message for `due<7d` and its like, which lack the colon.
fn compared_due(word: &str) -> Option<String> {
    let (name, rest) = word.split_at_checked(3)?;
    if !name.eq_ignore_ascii_case("due") || !rest.starts_with(['<', '>', '=']) {
        return None;
    }
    // `due=fri` means `due:fri`. A closing bracket would make the suggestion an error.
    let meant = rest.strip_prefix('=').unwrap_or(rest).trim_end_matches(')');
    let meant = if !meant.trim_start_matches(['<', '>', '=']).is_empty() {
        meant
    } else if rest.trim_start_matches('=').starts_with('>') {
        ">today"
    } else {
        "<7d"
    };
    Some(format!("write due:{}", short(meant)))
}

/// A word of the query as a message quotes it back: one line, and not too long.
fn short(word: &str) -> String {
    let mut out: String = word
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    if let Some((end, _)) = out.char_indices().nth(QUOTED_BACK) {
        out.truncate(end);
        out.pop();
        out.push('…');
    }
    out
}

/// `text` in quotes, as the query reads it.
fn quote(text: &str) -> String {
    format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\""))
}

/// A field name as `has:` takes it.
fn as_name(name: &str) -> String {
    let name = short(name);
    if name.contains(char::is_whitespace) || name.starts_with('"') || bracketed(&name) {
        quote(&name)
    } else {
        name
    }
}
