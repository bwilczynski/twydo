//! The card's custom fields (custom fields design, sections 4, 5 and 6.2): one row per field,
//! the changes a save writes for them, and what a rebase carries. A "this time" edit never
//! reaches another occurrence.

use super::NameHint;
use super::{Form, Rebased};
use crate::edit::Change;
use crate::model::Task;
use crate::model::fields::{
    CustomField, MAX_FIELDS, Per, Unclear, check_name, check_value, same_name, tied_to_occurrence,
};
use crate::model::nameindex::NameIndex;

/// One field on the card.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FieldRow {
    pub name: String,
    /// Empty while the kind is unknown: the stored value is never shown.
    pub value: String,
    pub per: Option<Per>,
    pub unclear: Option<Unclear>,
    /// The stored field; none for a row added here.
    origin: Option<Origin>,
    /// This typing was made on a field that was "this time" or unclear, so it stays with its
    /// occurrence, whatever kind later versions give the field.
    once: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Origin {
    /// Position in the file.
    at: u32,
    value: Option<String>,
    per: Option<Per>,
    unclear: Option<Unclear>,
}

/// Whether typing over a field of this kind and flaw belongs to one occurrence.
fn belongs_once(per: Option<Per>, unclear: Option<Unclear>) -> bool {
    tied_to_occurrence(Some(per), None) || unclear.is_some()
}

impl Origin {
    fn is_once(&self) -> bool {
        belongs_once(self.per, self.unclear)
    }
}

impl FieldRow {
    fn value_changed(&self) -> bool {
        self.origin
            .as_ref()
            .is_none_or(|o| self.per.is_some() && o.value.as_deref() != Some(&self.value))
    }

    fn kind_changed(&self) -> bool {
        self.origin.as_ref().is_none_or(|o| o.per != self.per)
    }

    fn changed(&self) -> bool {
        self.value_changed() || self.kind_changed()
    }

    fn is_once(&self) -> bool {
        belongs_once(self.per, self.unclear)
    }

    /// Whether only the kind was changed here, so there is no typed value to name.
    fn only_kind(&self) -> bool {
        self.origin
            .as_ref()
            .is_some_and(|o| !self.value_changed() || (o.per.is_none() && self.value.is_empty()))
    }

    /// What was typed here, as a message names it: the value, or only the kind.
    fn typed_text(&self) -> String {
        let name = self.shown_name();
        match () {
            _ if self.only_kind() => format!("the kind of {name}"),
            _ if self.value.is_empty() => format!("{name} —"),
            _ => format!("{name} {}", self.value),
        }
    }

    /// The sentence for a change here that the saved version cannot take.
    fn dropped_text(&self) -> String {
        let whose = if self.only_kind() { "" } else { "your " };
        format!("{whose}{} could not be kept", self.typed_text())
    }

    fn shown_name(&self) -> String {
        match self.name.is_empty() {
            true => "(no name)".into(),
            false => self.name.clone(),
        }
    }
}

/// The card's custom fields, beside its built-in ones.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CustomFields {
    pub rows: Vec<FieldRow>,
    /// typed after "+ field"
    pub adding: String,
    pub show_add: bool,
    /// Stored fields removed here.
    removed: Vec<FieldRow>,
    /// The stamp of the occurrence the card shows.
    stamp: Option<String>,
    /// The file's revision, which a removal by position needs.
    rev: Option<String>,
    parent_repeats: bool,
}

impl CustomFields {
    pub(super) fn open(task: &Task) -> CustomFields {
        let rows: Vec<FieldRow> = task.fields.iter().enumerate().map(row).collect();
        CustomFields {
            show_add: !rows.is_empty(),
            rows,
            stamp: task.occurrence.clone(),
            ..Default::default()
        }
    }

    pub(super) fn is_dirty(&self) -> bool {
        !self.removed.is_empty()
            || self.rows.iter().any(FieldRow::changed)
            || !self.adding.trim().is_empty()
    }

    /// The custom field called `name`, in the spelling the card has, if a save would still
    /// write or remove it.
    pub fn still_changes(&self, name: &str) -> Option<String> {
        let mut changed = self
            .rows
            .iter()
            .filter(|r| r.changed())
            .chain(&self.removed);
        let row = changed.find(|r| same_name(&r.shown_name(), name))?;
        Some(row.shown_name())
    }

    /// What was typed and is not saved yet, each as a message names it.
    pub fn typed(&self) -> Vec<String> {
        let rows = self.rows.iter().filter(|r| r.changed());
        let adding = Some(self.adding.trim()).filter(|a| !a.is_empty());
        rows.map(FieldRow::typed_text)
            .chain(adding.map(str::to_string))
            .collect()
    }

    /// The hint for the name typed after "+ field". Names the card has already are not offered.
    pub fn hint(&self, index: &NameIndex) -> NameHint {
        let typed = self.adding.trim();
        if typed.is_empty() && index.is_empty() {
            return NameHint::NoneYet;
        }
        if !typed.is_empty() && index.has(typed) {
            return NameHint::Nothing;
        }
        let taken = |name: &str| self.rows.iter().any(|r| same_name(&r.name, name));
        let found = index.matching(typed).into_iter();
        let names: Vec<String> = found
            .filter_map(|e| e.writable.clone())
            .filter(|name| !taken(name))
            .collect();
        if typed.is_empty() {
            return NameHint::Existing(names);
        }
        if !names.is_empty() {
            let at = 0..self.adding.len();
            return NameHint::Matches { names, at };
        }
        match check_name(typed) {
            Ok(name) if !taken(&name) => NameHint::New,
            _ => NameHint::Nothing,
        }
    }

    /// Removals first: they make room under the limit, and a removed name may be added again.
    pub(super) fn changes(&self) -> Result<Vec<Change>, String> {
        let adding = self.adding.trim();
        if !adding.is_empty() {
            return Err(format!(
                "finish the new field \"{adding}\" with Enter, or clear it"
            ));
        }
        let mut out = Vec::new();
        for r in &self.removed {
            if let (Some(o), Some(rev)) = (&r.origin, &self.rev)
                && o.unclear.is_some()
            {
                out.push(Change::RemoveFieldAt {
                    index: o.at,
                    rev: rev.clone(),
                });
            }
        }
        for r in &self.removed {
            if r.origin.as_ref().is_some_and(|o| o.unclear.is_none()) {
                out.push(Change::RemoveField {
                    name: r.name.clone(),
                    occurrence: self.stamp.clone(),
                });
            }
        }
        for r in self.rows.iter().filter(|r| r.changed()) {
            out.push(Change::SetField {
                name: r.name.clone(),
                value: r.value_changed().then(|| r.value.clone()),
                per: r.per.filter(|_| r.kind_changed()),
                occurrence: self.stamp.clone(),
            });
        }
        Ok(out)
    }

    /// Carry what was changed here onto `onto`, the fields of the saved version, by name.
    /// `due` is the day of the occurrence this card shows.
    pub(super) fn rebase(&self, onto: &mut CustomFields, due: Option<&str>, out: &mut Rebased) {
        onto.adding = self.adding.clone();
        onto.show_add |= self.show_add;
        let completed = self.stamp != onto.stamp;
        let same_file = self.rev.is_some() && self.rev == onto.rev;
        let saved = onto.rows.clone();
        let named = |name: &str| -> Vec<&FieldRow> {
            saved.iter().filter(|s| same_name(&s.name, name)).collect()
        };
        let was = match due {
            Some(day) => format!("was for {day}, now completed"),
            None => "was for an occurrence that is now completed".into(),
        };

        for r in &self.removed {
            let Some(o) = &r.origin else { continue };
            let found = named(&r.name);
            let once = r.once || o.is_once() || found.iter().any(|s| s.is_once());
            let name = r.shown_name();
            if completed && once {
                out.expired.push(format!("removing {name} {was}"));
                continue;
            }
            let at = |s: &FieldRow| s.origin.as_ref().map(|s| s.at);
            let target = if o.unclear.is_some() {
                if !same_file {
                    let text = format!("removing {name} could not be kept");
                    push_new(&mut out.field_dropped, text);
                    continue;
                }
                Some(o.at)
            } else {
                match found[..] {
                    [] => None,
                    [s] if s.unclear.is_none() => {
                        if (&s.value, s.per) != (&text_of(&o.value), o.per) {
                            push_new(&mut out.field_overlap, name);
                        }
                        at(s)
                    }
                    _ => {
                        let text = format!("removing {name} could not be kept");
                        push_new(&mut out.field_dropped, text);
                        None
                    }
                }
            };
            if target.is_some()
                && let Some(i) = onto.rows.iter().position(|s| at(s) == target)
            {
                let mut gone = onto.rows.remove(i);
                gone.once = once;
                onto.removed.push(gone);
            }
        }

        for r in self.rows.iter().filter(|r| r.changed()) {
            let found = named(&r.name);
            // A new row under a removed name is that field's typing too.
            let replaced = self
                .removed
                .iter()
                .filter(|gone| r.origin.is_none() && same_name(&gone.name, &r.name))
                .any(|gone| gone.once || gone.origin.as_ref().is_some_and(Origin::is_once));
            let once = r.once
                || replaced
                || r.origin.as_ref().is_some_and(Origin::is_once)
                || r.is_once()
                || found.iter().any(|s| s.is_once());
            let name = r.shown_name();
            if completed && once {
                out.expired.push(format!("{} {was}", r.typed_text()));
                continue;
            }
            // The saved row, unless a carried removal has taken it away.
            let target = onto
                .rows
                .iter()
                .position(|s| s.origin.is_some() && same_name(&s.name, &r.name));
            let removed_here = onto.removed.iter().any(|g| same_name(&g.name, &r.name));
            let Some(i) = target else {
                if r.origin.is_some() && !removed_here {
                    push_new(&mut out.field_overlap, name);
                }
                onto.rows.push(FieldRow {
                    origin: None,
                    unclear: None,
                    once,
                    ..r.clone()
                });
                continue;
            };
            let s = &mut onto.rows[i];
            let changed_there = match &r.origin {
                Some(o) => (&s.value, s.per, s.unclear) != (&text_of(&o.value), o.per, o.unclear),
                None => true,
            };
            if found.len() > 1 || (s.unclear.is_some() && (r.origin.is_none() || changed_there)) {
                push_new(&mut out.field_dropped, r.dropped_text());
                continue;
            }
            let value = match r.value_changed() {
                true => &r.value,
                false => &s.value,
            };
            let per = match r.kind_changed() {
                true => r.per,
                false => s.per,
            };
            if (value, per) == (&s.value, s.per) {
                continue;
            }
            if changed_there {
                push_new(&mut out.field_overlap, name);
            }
            s.value = value.clone();
            if s.per.is_none() {
                s.unclear = None;
            }
            s.per = per;
            s.once = once;
        }
    }
}

fn text_of(value: &Option<String>) -> String {
    value.clone().unwrap_or_default()
}

fn push_new(list: &mut Vec<String>, name: String) {
    if !list.contains(&name) {
        list.push(name);
    }
}

fn row((at, f): (usize, &CustomField)) -> FieldRow {
    FieldRow {
        name: f.name.clone(),
        value: text_of(&f.value),
        per: f.per,
        unclear: f.unclear,
        origin: Some(Origin {
            at: at as u32,
            value: f.value.clone(),
            per: f.per,
            unclear: f.unclear,
        }),
        once: false,
    }
}

/// Pasted text as one line: line breaks and other control characters become spaces.
fn one_line(text: &str) -> String {
    let line: String = text
        .split('\n')
        .map(|l| l.trim_end_matches('\r'))
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    line.trim_end().to_string()
}

impl Form {
    /// The file the task was read from: its revision, and whether the task's parent repeats.
    pub fn with_file(mut self, rev: Option<&str>, parent_repeats: bool) -> Form {
        self.custom.rev = rev.map(str::to_string);
        self.custom.parent_repeats = parent_repeats;
        self
    }

    /// Whether "this time" and "every time" mean anything on this card.
    pub fn shows_kind(&self) -> bool {
        self.custom.parent_repeats || self.stored_rrule.is_some() || !self.repeat.trim().is_empty()
    }

    /// The name typed after "+ field" becomes a row for this time; its index.
    pub fn finish_name(&mut self) -> Result<usize, String> {
        let name = self.custom.adding.clone();
        self.add_row(&name, "")
    }

    /// Text pasted after "+ field": `name: value` becomes a row, split at the first colon;
    /// without one it is more of the name (`None`).
    pub fn paste_field(&mut self, text: &str) -> Result<Option<usize>, String> {
        let line = one_line(text);
        let Some((name, value)) = line.split_once(':') else {
            self.custom.adding.push_str(&line);
            return Ok(None);
        };
        let name = format!("{}{name}", self.custom.adding);
        self.add_row(&name, value.trim()).map(Some)
    }

    fn add_row(&mut self, name: &str, value: &str) -> Result<usize, String> {
        let name = check_name(name)?;
        check_value(value)?;
        let custom = &mut self.custom;
        if custom.rows.iter().any(|r| same_name(&r.name, &name)) {
            return Err(format!("there is already a field named \"{name}\""));
        }
        // The core looks names up as the file has them, so a doubled one is free only once
        // its removal is saved.
        let gone = custom.removed.iter().filter(|r| same_name(&r.name, &name));
        if gone.count() > 1 {
            return Err(format!("save first, then add \"{name}\" again"));
        }
        if custom.rows.len() >= MAX_FIELDS {
            return Err(format!("a task has at most {MAX_FIELDS} fields"));
        }
        custom.rows.push(FieldRow {
            name,
            value: value.to_string(),
            per: Some(Per::Occurrence),
            unclear: None,
            origin: None,
            once: false,
        });
        custom.adding.clear();
        custom.show_add = true;
        Ok(custom.rows.len() - 1)
    }

    /// The row, unless it cannot be typed into: its name is doubled or not valid.
    fn usable_row(&mut self, row: usize) -> Result<&mut FieldRow, String> {
        let rows = &self.custom.rows;
        let name = &rows.get(row).ok_or(NO_ROW)?.name;
        if check_name(name).is_err() {
            return Err("this field's name is not valid; remove it with Ctrl-x".into());
        }
        if rows.iter().filter(|r| same_name(&r.name, name)).count() > 1 {
            return Err(format!(
                "two fields are named \"{name}\"; remove one with Ctrl-x"
            ));
        }
        // The core looks names up as the file has them: a stored field whose twin is removed
        // here is still doubled.
        let mut gone = self.custom.removed.iter();
        if rows[row].origin.is_some() && gone.any(|r| same_name(&r.name, name)) {
            return Err(format!("save first, then edit \"{name}\""));
        }
        Ok(&mut self.custom.rows[row])
    }

    /// Switch between "this time" and "every time". A field of unknown kind becomes "this
    /// time", with an empty value.
    pub fn toggle_kind(&mut self, row: usize) -> Result<(), String> {
        let shows = self.shows_kind();
        let r = self.usable_row(row)?;
        r.per = Some(match r.per {
            None => {
                r.value.clear();
                r.unclear = None;
                Per::Occurrence
            }
            Some(_) if !shows => return Err("only a repeating task has every-time fields".into()),
            Some(Per::Occurrence) => Per::Series,
            Some(Per::Series) => Per::Occurrence,
        });
        Ok(())
    }

    /// Remove the row with the next save.
    pub fn remove_row(&mut self, row: usize) -> Result<(), String> {
        let custom = &mut self.custom;
        let r = custom.rows.get(row).ok_or(NO_ROW)?;
        let by_position = r.origin.as_ref().is_some_and(|o| o.unclear.is_some());
        if by_position && custom.rev.is_none() {
            return Err("this field cannot be removed here; open the task again".into());
        }
        let r = custom.rows.remove(row);
        if r.origin.is_some() {
            custom.removed.push(r);
        }
        Ok(())
    }

    /// The text that typing into the row changes, or why it cannot be typed into.
    pub fn row_text_mut(&mut self, row: usize) -> Result<&mut String, String> {
        let r = self.usable_row(row)?;
        if r.per.is_none() {
            return Err(format!(
                "\"{}\": choose this time or every time first",
                r.name
            ));
        }
        Ok(&mut r.value)
    }
}

const NO_ROW: &str = "there is no such field";
