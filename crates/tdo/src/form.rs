//! The edit card (`i`, `r`, `Enter` on a leaf): one field per editable task property. The
//! model is [`twydo_core::form::Form`]; this wrapper adds the TUI's state: the focused field,
//! the last refusal and the discard question. The app turns [`FormAction::Save`] into one
//! [`twydo_core::edit::Op`] (see [`Form::save`]), [`FormAction::PickList`] into the list picker and
//! [`FormAction::EditNotes`] into `$EDITOR`. `Esc` on a card with changes asks before
//! discarding them (see [`EditForm::discarding`]). A save that moves a repeating task's due may
//! ask which occurrences it is for (see [`EditForm::due_question`]).

use std::ops::{Deref, DerefMut};

use chrono::{NaiveDate, Weekday};
use chrono_tz::Tz;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use twydo_core::edit::Op;
use twydo_core::form::Form;
pub use twydo_core::form::{ALERT_READ_ONLY, Field, NO_CHANGES, NewTarget, Rebased};
use twydo_core::model::Task;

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

/// The card: the form model plus what the terminal needs to drive it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditForm {
    pub form: Form,
    pub focus: Field,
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
    /// The cursor and the field it was left in; any other focused field starts at its end
    /// (see [`EditForm::caret`]).
    caret: (Field, Caret),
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
    fn wrap(form: Form) -> EditForm {
        EditForm {
            form,
            focus: Field::Title,
            error: None,
            discarding: false,
            due_question: None,
            help: false,
            caret: (Field::Title, Caret::End),
        }
    }

    /// The card for an existing task, with its current parent membership.
    pub fn open(task: &Task, is_subtask: bool, tz: Tz) -> EditForm {
        EditForm::wrap(Form::open(task, is_subtask, tz))
    }

    /// The card for a task not written yet, starting with `title` (see [`Form::new_task`]).
    pub fn new_task(target: NewTarget, title: String, tz: Tz) -> EditForm {
        EditForm::wrap(Form::new_task(target, title, tz))
    }

    /// This card's typing carried onto `onto` (see [`Form::rebase`]); the result starts with
    /// the default focus and no error.
    pub fn rebase(&self, onto: EditForm) -> (EditForm, Rebased) {
        let (form, rebased) = self.form.rebase(onto.form);
        (EditForm::wrap(form), rebased)
    }

    /// The line beside a field (see [`Form::preview`]); the examples show on the focused one,
    /// unless its fuller help is shown below it.
    pub fn preview(&self, f: Field, today: NaiveDate, work_days: &[Weekday]) -> Option<String> {
        let examples = self.focus == f && self.shown_help().is_none();
        self.form.preview(f, today, work_days, examples)
    }

    /// Whether `Esc` would lose anything (see [`Form::is_dirty`]).
    pub fn is_dirty(&self) -> bool {
        self.form.is_dirty()
    }

    /// The help the card shows now: `?` was pressed and the focused field has some.
    pub fn shown_help(&self) -> Option<&'static [(&'static str, &'static str)]> {
        self.help.then(|| self.focus.help()).flatten()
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

    fn step(&mut self, delta: isize) {
        let fields = self.fields();
        let at = fields.iter().position(|f| *f == self.focus).unwrap_or(0) as isize;
        let n = fields.len() as isize;
        self.set_focus(fields[(at + delta).rem_euclid(n) as usize]);
    }

    /// Focus `f`; a different field than the focused one starts with the cursor at its end.
    pub fn set_focus(&mut self, f: Field) {
        if f != self.focus {
            self.focus = f;
            self.caret = (f, Caret::End);
        }
    }

    /// The cursor in the focused field: where it was left, unless focus moved since, then the
    /// end. Move focus in code with [`EditForm::set_focus`]: a direct assignment is noticed
    /// only until the next edit.
    pub fn caret(&self) -> Caret {
        match self.caret {
            (f, c) if f == self.focus => c,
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
        match (k.code, ctrl) {
            // No date, repeat or alert is written with a `?`, so it is free in those fields.
            (KeyCode::Char('?'), _) if plain && self.focus.help().is_some() => {
                self.help = !self.help;
            }
            (KeyCode::Esc, _) if self.shown_help().is_some() => self.help = false,
            (KeyCode::Esc, _) if self.is_dirty() => self.discarding = true,
            (KeyCode::Esc, _) => return FormAction::Cancel,
            (KeyCode::Char('s'), true) => return FormAction::Save,
            (KeyCode::Enter, _) if self.focus == Field::Notes => return FormAction::EditNotes,
            (KeyCode::Enter, _) if self.focus == Field::List => return FormAction::PickList,
            (KeyCode::Enter, _) => return FormAction::Save,
            (KeyCode::Tab | KeyCode::Down, _) => self.step(1),
            (KeyCode::BackTab | KeyCode::Up, _) => self.step(-1),
            _ if self.focus == Field::Alert && !self.alert_editable() => {
                self.error = Some(ALERT_READ_ONLY.into());
            }
            _ => {
                let (focus, mut caret) = (self.focus, self.caret());
                if let Some(t) = self.form.text_mut(focus) {
                    lineedit::edit(t, &mut caret, k);
                    self.caret = (focus, caret);
                }
            }
        }
        FormAction::None
    }

    /// Insert pasted text into the focused text field as one line: line breaks become
    /// spaces, a trailing one is dropped. Notes take no paste (they are edited in `$EDITOR`).
    pub fn paste(&mut self, text: &str) {
        if self.discarding || self.due_question.is_some() {
            return;
        }
        let (focus, mut caret) = (self.focus, self.caret());
        if let Some(t) = self.form.text_mut(focus) {
            lineedit::insert(t, &mut caret, &one_line(text));
            self.caret = (focus, caret);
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
