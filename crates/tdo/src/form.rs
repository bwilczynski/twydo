//! The edit card (`i`, `r`, `Enter` on a leaf): one field per editable task property. The
//! model is [`twydo_core::form::Form`]; this wrapper adds the TUI's state: the focused field,
//! the last refusal and the discard question. The app turns [`FormAction::Save`] into one
//! [`twydo_core::edit::Op`] (see [`Form::save`]), [`FormAction::PickList`] into the list picker and
//! [`FormAction::EditNotes`] into `$EDITOR`. `Esc` on a card with changes asks before
//! discarding them (see [`EditForm::discarding`]). A save that moves a repeating task's due may
//! ask which occurrences it is for (see [`EditForm::due_question`]).

use std::ops::{Deref, DerefMut};

use chrono::{DateTime, Utc, Weekday};
use chrono_tz::Tz;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use twydo_core::edit::Op;
use twydo_core::form::Form;
pub use twydo_core::form::{ALERT_READ_ONLY, Field, NO_CHANGES, NewTarget, Rebased};
use twydo_core::model::Task;
use twydo_core::model::fields::{Per, same_name};

use crate::lineedit::{self, Caret};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FormAction {
    None,
    Cancel,
    Save,
    EditNotes,
    /// `Enter` on List: open the list picker; its choice comes back through
    /// [`Form::set_list`].
    PickList,
    /// The due question's "Only this one".
    OnlyThisOne,
    /// The due question's "This and future".
    AndFuture,
}

/// Where the card's focus can be: a built-in field, the Tags row, one of the custom field
/// rows, or "+ field".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Spot {
    Builtin(Field),
    Tags,
    Row(usize),
    Add,
}

/// A field a save replaces: a custom one may be named like a built-in one.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Replaced {
    Builtin(Field),
    Custom(String),
}

/// The card: the form model plus what the terminal needs to drive it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditForm {
    pub form: Form,
    /// The built-in field last focused; [`EditForm::focus`] says whether it still is.
    focus: Field,
    /// The focused spot that is no built-in field, which takes the keys instead of `focus`.
    extra_spot: Option<Spot>,
    /// What was typed that a rebuilt card could not take, as [`Rebased::expired`] and
    /// [`Rebased::field_dropped`] word it: none of it is written.
    pub not_saved: Vec<String>,
    /// The fields a save replaces although they changed elsewhere meanwhile.
    replaces: Vec<Replaced>,
    /// Why the last save was refused.
    pub error: Option<String>,
    /// `Esc` was pressed with changes: the card asks whether to discard them. `y` cancels,
    /// `n` or `Esc` goes back to editing, every other key is ignored.
    pub discarding: bool,
    /// The save waits on which occurrences the new due is for: `(only this one, this and
    /// future)`. `Enter` picks the first, `f` the second, `Esc` goes back to editing, every
    /// other key is ignored.
    pub due_question: Option<(Op, Op)>,
    /// `?` was pressed: the card shows the focused field's format help (see [`Field::help`])
    /// until `?` or `Esc`. It follows the focus to the other fields that have help.
    pub help: bool,
    /// The cursor and the spot it was left in; any other focused spot starts at its end
    /// (see [`EditForm::caret`]).
    caret: (Spot, Caret),
}

impl Deref for EditForm {
    type Target = Form;
    fn deref(&self) -> &Form {
        &self.form
    }
}

impl DerefMut for EditForm {
    fn deref_mut(&mut self) -> &mut Form {
        &mut self.form
    }
}

impl EditForm {
    pub fn from_form(form: Form) -> EditForm {
        EditForm {
            form,
            focus: Field::Title,
            extra_spot: None,
            not_saved: Vec::new(),
            replaces: Vec::new(),
            error: None,
            discarding: false,
            due_question: None,
            help: false,
            caret: (Spot::Builtin(Field::Title), Caret::End),
        }
    }

    /// The card for an existing task, with its current parent membership.
    pub fn open(task: &Task, is_subtask: bool, tz: Tz) -> EditForm {
        EditForm::from_form(Form::open(task, is_subtask, tz))
    }

    /// The card for a task not written yet, starting with `title` (see [`Form::new_task`]).
    pub fn new_task(target: NewTarget, title: String, tz: Tz) -> EditForm {
        EditForm::from_form(Form::new_task(target, title, tz))
    }

    /// This card's typing carried onto `onto` (see [`Form::rebase`]); the result starts with
    /// the default focus and no error, and keeps what could not be taken, now and before.
    pub fn rebase(&self, onto: EditForm) -> (EditForm, Rebased) {
        let (form, rebased) = self.form.rebase(onto.form);
        let mut card = EditForm::from_form(form);
        card.not_saved = self.not_saved.clone();
        let lost = rebased.expired.iter().chain(&rebased.field_dropped);
        card.not_saved.extend(lost.cloned());
        let builtin = rebased.overlap.iter().map(|&f| Replaced::Builtin(f));
        let custom = rebased.field_overlap.iter().cloned().map(Replaced::Custom);
        for r in self.replaces.iter().cloned().chain(builtin).chain(custom) {
            // A custom name is compared as the core compares it, and said as it is saved now.
            let kept = match r {
                Replaced::Builtin(f) => card.form.still_changes(f).then_some(r),
                Replaced::Custom(name) => {
                    card.form.custom.still_changes(&name).map(Replaced::Custom)
                }
            };
            if let Some(kept) = kept
                && !card.replaces.contains(&kept)
            {
                card.replaces.push(kept);
            }
        }
        (card, rebased)
    }

    /// What the card says under its fields: first what saving replaces, which stays until a
    /// save succeeds, then why the last save was refused.
    pub fn shown_error(&self) -> Option<String> {
        if self.replaces.is_empty() {
            return self.error.clone();
        }
        let names = self.replaces.iter().map(|r| match r {
            Replaced::Builtin(f) => f.name(),
            Replaced::Custom(name) => name,
        });
        let mut text = format!(
            "saving replaces its {}",
            names.collect::<Vec<_>>().join(", ")
        );
        if let Some(e) = &self.error {
            text = format!("{text}; {e}");
        }
        Some(text)
    }

    /// The line beside a field (see [`Form::preview`]); the examples show on the focused one,
    /// unless its fuller help is shown below it.
    pub fn preview(&self, f: Field, now: DateTime<Utc>, work_days: &[Weekday]) -> Option<String> {
        let examples = self.spot() == Spot::Builtin(f) && self.shown_help().is_none();
        self.form.preview(f, now, work_days, examples)
    }

    /// Whether `Esc` would lose anything (see [`Form::is_dirty`]).
    pub fn is_dirty(&self) -> bool {
        self.form.is_dirty()
    }

    /// The help the card shows now: `?` was pressed and the focused field has some.
    pub fn shown_help(&self) -> Option<&'static [(&'static str, &'static str)]> {
        self.help.then(|| self.spot_help()).flatten()
    }

    /// The focused spot's format help: tags and custom fields are free text and have none.
    pub(crate) fn spot_help(&self) -> Option<&'static [(&'static str, &'static str)]> {
        match self.spot() {
            Spot::Builtin(f) => f.help(),
            Spot::Tags | Spot::Row(_) | Spot::Add => None,
        }
    }

    /// A key while the discard question is shown.
    fn discard_key(&mut self, k: KeyEvent) -> FormAction {
        // Only a bare or shifted letter answers: Alt-y must not discard.
        let plain = (k.modifiers - KeyModifiers::SHIFT).is_empty();
        match k.code {
            KeyCode::Char('y' | 'Y') if plain => return FormAction::Cancel,
            KeyCode::Char('n' | 'N') if plain => self.discarding = false,
            KeyCode::Esc => self.discarding = false,
            _ => {}
        }
        FormAction::None
    }

    /// A key while the due question is shown.
    fn due_key(&mut self, k: KeyEvent) -> FormAction {
        let plain = (k.modifiers - KeyModifiers::SHIFT).is_empty();
        match k.code {
            KeyCode::Enter if plain => return FormAction::OnlyThisOne,
            KeyCode::Char('f' | 'F') if plain => return FormAction::AndFuture,
            KeyCode::Esc => self.due_question = None,
            _ => {}
        }
        FormAction::None
    }

    /// The built-in field that has the keys; `None` while another spot has them.
    pub fn focus(&self) -> Option<Field> {
        match self.spot() {
            Spot::Builtin(f) => Some(f),
            Spot::Tags | Spot::Row(_) | Spot::Add => None,
        }
    }

    /// What has the keys.
    pub fn spot(&self) -> Spot {
        self.extra_spot.unwrap_or(Spot::Builtin(self.focus))
    }

    /// The spots in Tab order: the built-in fields, with Tags, the custom rows and "+ field"
    /// before Notes.
    pub fn spots(&self) -> Vec<Spot> {
        let mut out = Vec::new();
        for f in self.fields() {
            if f == Field::Notes {
                out.push(Spot::Tags);
                out.extend((0..self.custom.rows.len()).map(Spot::Row));
                if self.custom.show_add {
                    out.push(Spot::Add);
                }
            }
            out.push(Spot::Builtin(f));
        }
        out
    }

    /// Focus `s`; a different spot than the focused one starts with the cursor at its end.
    pub fn set_spot(&mut self, s: Spot) {
        if s == self.spot() {
            return;
        }
        match s {
            Spot::Builtin(f) => {
                self.focus = f;
                self.extra_spot = None;
            }
            Spot::Tags | Spot::Row(_) | Spot::Add => self.extra_spot = Some(s),
        }
        self.caret = (s, Caret::End);
    }

    /// Focus the built-in field `f` (see [`EditForm::set_spot`]).
    pub fn set_focus(&mut self, f: Field) {
        self.set_spot(Spot::Builtin(f));
    }

    /// Show "+ field" and focus the first field for this time, else "+ field". By kind only:
    /// a field that cannot be typed into is not passed over for the next one.
    pub fn open_fields(&mut self) {
        self.custom.show_add = true;
        let once = |r: &twydo_core::form::FieldRow| r.per == Some(Per::Occurrence);
        let row = self.custom.rows.iter().position(once);
        self.set_spot(row.map_or(Spot::Add, Spot::Row));
    }

    fn step(&mut self, delta: isize) {
        let spots = self.spots();
        let at = spots.iter().position(|s| *s == self.spot()).unwrap_or(0) as isize;
        let n = spots.len() as isize;
        self.set_spot(spots[(at + delta).rem_euclid(n) as usize]);
    }

    /// The cursor in the focused spot: where it was left, unless focus moved since, then the
    /// end. Move focus with [`EditForm::set_spot`].
    pub fn caret(&self) -> Caret {
        match self.caret {
            (s, c) if s == self.spot() => c,
            _ => Caret::End,
        }
    }

    pub fn key(&mut self, k: KeyEvent) -> FormAction {
        if self.due_question.is_some() {
            return self.due_key(k);
        }
        if self.discarding {
            return self.discard_key(k);
        }
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        // Only a bare or shifted `?` (Alt-? and the like stay unbound, as in the text keys).
        let plain = (k.modifiers - KeyModifiers::SHIFT).is_empty();
        let spot = self.spot();
        let naming = spot == Spot::Add && !self.custom.adding.trim().is_empty();
        match (k.code, ctrl) {
            // No date, repeat or alert is written with a `?`, so it is free in those fields.
            (KeyCode::Char('?'), _) if plain && self.spot_help().is_some() => {
                self.help = !self.help;
            }
            (KeyCode::Esc, _) if self.shown_help().is_some() => self.help = false,
            (KeyCode::Esc, _) if self.is_dirty() => self.discarding = true,
            (KeyCode::Esc, _) => return FormAction::Cancel,
            (KeyCode::Char('s'), true) => return FormAction::Save,
            (KeyCode::Enter, _) if spot == Spot::Builtin(Field::Notes) => {
                return FormAction::EditNotes;
            }
            (KeyCode::Enter, _) if spot == Spot::Builtin(Field::List) => {
                return FormAction::PickList;
            }
            (KeyCode::Enter, _) if naming => self.finish_new_field(),
            (KeyCode::Char(':'), _) if plain && naming => self.finish_new_field(),
            (KeyCode::Enter, _) => return FormAction::Save,
            (KeyCode::Tab | KeyCode::Down, _) => self.step(1),
            (KeyCode::BackTab | KeyCode::Up, _) => self.step(-1),
            (KeyCode::Char('t'), true) if matches!(spot, Spot::Row(_)) => {
                if let Spot::Row(i) = spot
                    && let Err(e) = self.form.toggle_kind(i)
                {
                    self.error = Some(e);
                }
            }
            (KeyCode::Char('x'), true) if matches!(spot, Spot::Row(_)) => {
                if let Spot::Row(i) = spot {
                    self.remove_field(i);
                }
            }
            _ if spot == Spot::Builtin(Field::Alert) && !self.alert_editable() => {
                self.error = Some(ALERT_READ_ONLY.into());
            }
            _ => self.edit_text(|t, caret| {
                lineedit::edit(t, caret, k);
            }),
        }
        FormAction::None
    }

    /// Let `complete` put a name into the Tags row or "+ field", and pass on whether it did.
    pub(crate) fn complete(
        &mut self,
        complete: impl FnOnce(&mut String, &mut Caret) -> bool,
    ) -> bool {
        let mut done = false;
        if matches!(self.spot(), Spot::Tags | Spot::Add) {
            self.edit_text(|text, caret| done = complete(text, caret));
        }
        if done {
            self.error = None;
        }
        done
    }

    /// Run `edit` on the focused spot's text, if it has one, or say why it takes none.
    fn edit_text(&mut self, edit: impl FnOnce(&mut String, &mut Caret)) {
        let (spot, mut caret) = (self.spot(), self.caret());
        let text = match spot {
            Spot::Builtin(f) => self.form.text_mut(f),
            Spot::Tags => Some(&mut self.form.tags.text),
            Spot::Add => Some(&mut self.form.custom.adding),
            Spot::Row(i) => match self.form.row_text_mut(i) {
                Ok(t) => Some(t),
                Err(e) => {
                    self.error = Some(e);
                    None
                }
            },
        };
        if let Some(t) = text {
            edit(t, &mut caret);
            self.caret = (spot, caret);
        }
    }

    /// The name typed after "+ field" becomes a row, whose value takes the keys.
    fn finish_new_field(&mut self) {
        match self.form.finish_name() {
            Ok(i) => self.set_spot(Spot::Row(i)),
            Err(e) => self.error = Some(e),
        }
    }

    /// Remove row `i`; the focus goes to the row now in its place, else to "+ field".
    fn remove_field(&mut self, i: usize) {
        if let Err(e) = self.form.remove_row(i) {
            self.error = Some(e);
            return;
        }
        let next = match i < self.custom.rows.len() {
            true => Spot::Row(i),
            false => Spot::Add,
        };
        self.extra_spot = Some(next);
        self.caret = (next, Caret::End);
    }

    /// Insert pasted text into the focused text field as one line: line breaks become
    /// spaces, a trailing one is dropped. Notes take no paste (they are edited in `$EDITOR`).
    /// On "+ field", `name: value` fills in both.
    pub fn paste(&mut self, text: &str) {
        if self.discarding || self.due_question.is_some() {
            return;
        }
        if self.spot() == Spot::Add && text.contains(':') {
            match self.form.paste_field(text) {
                Ok(Some(i)) => self.set_spot(Spot::Row(i)),
                Ok(None) => {}
                Err(e) => self.error = Some(e),
            }
            return;
        }
        self.edit_text(|t, caret| lineedit::insert(t, caret, &one_line(text)));
    }

    /// The row the focus is on, as a name and which of that name it is: what finds it again
    /// on a rebuilt card.
    fn focused_name(&self) -> Option<(String, usize)> {
        let Spot::Row(i) = self.spot() else {
            return None;
        };
        let rows = &self.custom.rows;
        let name = &rows.get(i)?.name;
        let before = rows[..i].iter().filter(|r| same_name(&r.name, name));
        Some((name.clone(), before.count()))
    }

    /// Focus on this card, rebuilt from `old`, what had the keys there: a custom row by its
    /// name, else "+ field".
    pub fn keep_focus(&mut self, old: &EditForm) {
        match old.spot() {
            Spot::Builtin(f) => {
                if self.fields().contains(&f) {
                    self.set_focus(f);
                }
            }
            Spot::Tags => self.set_spot(Spot::Tags),
            spot => {
                let row = old.focused_name().and_then(|(name, nth)| {
                    let rows = self.custom.rows.iter().enumerate();
                    rows.filter(|(_, r)| same_name(&r.name, &name))
                        .nth(nth)
                        .map(|(i, _)| i)
                });
                let next = match (spot, row) {
                    (Spot::Row(_), Some(i)) => Spot::Row(i),
                    _ => {
                        self.custom.show_add = true;
                        Spot::Add
                    }
                };
                self.set_spot(next);
            }
        }
    }
}

/// Pasted text as one line: line breaks become spaces, a trailing one is dropped, other
/// control characters become spaces.
pub(crate) fn one_line(text: &str) -> String {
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
