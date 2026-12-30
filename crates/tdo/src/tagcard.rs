//! The Tags card of the marked tasks: a row of tags to add and one of tags to remove. Pure input
//! state; [`crate::app`] sends what it asks for.

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use twydo_core::form::TagDraft;

use crate::form::one_line;
use crate::lineedit::{self, Caret, Edit};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum TagRow {
    #[default]
    Add,
    Remove,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TagCardAction {
    None,
    Cancel,
    Save,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TagCard {
    pub add: TagDraft,
    pub remove: TagDraft,
    pub error: Option<String>,
    /// `Esc` asked whether to drop what was typed.
    pub discarding: bool,
    focus: TagRow,
    /// The cursor in the focused row.
    caret: Caret,
}

impl TagCard {
    pub fn focus(&self) -> TagRow {
        self.focus
    }

    pub fn caret(&self) -> Caret {
        self.caret
    }

    pub fn row(&self, row: TagRow) -> &TagDraft {
        match row {
            TagRow::Add => &self.add,
            TagRow::Remove => &self.remove,
        }
    }

    pub fn focused(&self) -> &TagDraft {
        self.row(self.focus)
    }

    /// Let `write` change the focused row; whether it did.
    pub fn complete(&mut self, write: impl FnOnce(&mut String, &mut Caret) -> bool) -> bool {
        let text = match self.focus {
            TagRow::Add => &mut self.add.text,
            TagRow::Remove => &mut self.remove.text,
        };
        let changed = write(text, &mut self.caret);
        if changed {
            self.error = None;
        }
        changed
    }

    fn is_dirty(&self) -> bool {
        [&self.add, &self.remove]
            .iter()
            .any(|row| !row.text.trim().is_empty())
    }

    pub fn key(&mut self, k: KeyEvent) -> TagCardAction {
        if self.discarding {
            // Any other key only goes back to the card.
            self.discarding = false;
            let yes = k.code == KeyCode::Char('y') && k.modifiers.is_empty();
            return match yes {
                true => TagCardAction::Cancel,
                false => TagCardAction::None,
            };
        }
        match (k.code, k.modifiers.contains(KeyModifiers::CONTROL)) {
            (KeyCode::Esc, _) if self.is_dirty() => self.discarding = true,
            (KeyCode::Esc, _) => return TagCardAction::Cancel,
            (KeyCode::Enter, _) | (KeyCode::Char('s'), true) => return TagCardAction::Save,
            (KeyCode::Tab | KeyCode::BackTab | KeyCode::Down | KeyCode::Up, _) => {
                self.focus = match self.focus {
                    TagRow::Add => TagRow::Remove,
                    TagRow::Remove => TagRow::Add,
                };
                self.caret = Caret::End;
            }
            _ => {
                self.complete(|text, caret| lineedit::edit(text, caret, k) == Edit::Changed);
            }
        }
        TagCardAction::None
    }

    pub fn paste(&mut self, text: &str) {
        if !self.discarding {
            self.complete(|field, caret| {
                lineedit::insert(field, caret, &one_line(text));
                true
            });
        }
    }
}
