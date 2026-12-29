//! The `:errors` and `:conflicts` panels' keys. While one is open it takes every key: what it
//! does not know changes nothing behind it.

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use twydo_core::sync::resolve::Keep;

use super::{App, Mode, Outcome, Pane};

impl App {
    pub(super) fn errors_key(&mut self, k: KeyEvent) -> Outcome {
        if !k.modifiers.contains(KeyModifiers::CONTROL) {
            match k.code {
                KeyCode::Char('j') | KeyCode::Down => {
                    self.errors_scroll = self.errors_scroll.saturating_add(1)
                }
                KeyCode::Char('k') | KeyCode::Up => {
                    self.errors_scroll = self.errors_scroll.saturating_sub(1)
                }
                _ => return self.panel_key(k),
            }
            return Outcome::Continue;
        }
        self.panel_key(k)
    }

    pub(super) fn conflicts_key(&mut self, k: KeyEvent) -> Outcome {
        if k.modifiers.contains(KeyModifiers::CONTROL) {
            return self.panel_key(k);
        }
        let last = self.conflicts().len().saturating_sub(1);
        let keep = match k.code {
            KeyCode::Char('j') => {
                self.conflict_cursor = (self.conflict_cursor + 1).min(last);
                return Outcome::Continue;
            }
            KeyCode::Char('k') => {
                self.conflict_cursor = self.conflict_cursor.saturating_sub(1);
                return Outcome::Continue;
            }
            KeyCode::Char('l') => Keep::Local,
            KeyCode::Char('r') => Keep::Remote,
            KeyCode::Char('c') => Keep::Current,
            _ => return self.panel_key(k),
        };
        match self.conflicts().get(self.conflict_cursor) {
            // A conflict that is not on the screen cannot be chosen for.
            Some(c) if !self.conflict_hidden.get() => Outcome::Resolve {
                id: c.id.clone(),
                keep,
            },
            _ => Outcome::Continue,
        }
    }

    /// The keys both panels take.
    fn panel_key(&mut self, k: KeyEvent) -> Outcome {
        if k.modifiers.contains(KeyModifiers::CONTROL) {
            return match k.code {
                KeyCode::Char('c') => Outcome::Quit,
                _ => Outcome::Continue,
            };
        }
        match k.code {
            KeyCode::Esc => {
                self.message = None;
                self.show_errors = false;
                self.show_conflicts = false;
            }
            KeyCode::Char(':') => self.open_prompt(Mode::Command),
            KeyCode::Char('?') => self.open_help(),
            // Both leave for somewhere else, closing the panel.
            KeyCode::Char('f') => self.open_search(),
            KeyCode::Char('/') if self.focus == Pane::Sidebar => self.open_find(),
            _ => {}
        }
        Outcome::Continue
    }
}
