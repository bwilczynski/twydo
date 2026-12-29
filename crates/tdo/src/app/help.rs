//! The Help overlay's keys. While it is open they scroll or close it and reach nothing else.

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use super::{App, Outcome};

impl App {
    pub(super) fn open_help(&mut self) {
        self.show_help = true;
        self.help_scroll.set(0);
        self.help_g = false;
    }

    pub(super) fn help_key(&mut self, k: KeyEvent) -> Outcome {
        let g = std::mem::take(&mut self.help_g);
        let at = self.help_scroll.get();
        let half = (self.help_room.get() / 2).max(1);
        let to = if k.modifiers.contains(KeyModifiers::CONTROL) {
            match k.code {
                KeyCode::Char('c') => return Outcome::Quit,
                KeyCode::Char('d') => at.saturating_add(half),
                KeyCode::Char('u') => at.saturating_sub(half),
                _ => at,
            }
        } else {
            match k.code {
                KeyCode::Esc | KeyCode::Char('?') => {
                    self.show_help = false;
                    at
                }
                KeyCode::Char('j') | KeyCode::Down => at.saturating_add(1),
                KeyCode::Char('k') | KeyCode::Up => at.saturating_sub(1),
                KeyCode::Char('G') => u16::MAX,
                KeyCode::Char('g') if g => 0,
                KeyCode::Char('g') => {
                    self.help_g = true;
                    at
                }
                _ => at,
            }
        };
        // Without a row for the text the place is kept.
        if self.help_room.get() > 0 {
            self.help_scroll.set(to.min(self.help_max.get()));
        }
        Outcome::Continue
    }
}
