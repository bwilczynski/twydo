//! The one check on the modifiers of a typed character, made before any handler sees the key,
//! so that handlers only look at the character.

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use super::{App, Mode};

impl App {
    /// `k`, or a key nothing knows in place of a character typed with a modifier nothing binds:
    /// it is then no command, no half of a pair and no answer. `Shift` only tells which
    /// character it is. Text fields take `Ctrl` and `Alt` keys (see [`crate::lineedit`]);
    /// elsewhere only `Ctrl` is bound.
    pub(super) fn without_unbound(&self, k: KeyEvent) -> KeyEvent {
        let KeyCode::Char(c) = k.code else {
            return k;
        };
        let mods = k.modifiers - KeyModifiers::SHIFT;
        let bound = mods.is_empty()
            || match mods {
                // Lists of rows move on plain letters and would take these for them.
                KeyModifiers::CONTROL => c == 'c' || !self.choosing_rows(),
                KeyModifiers::ALT => self.typing(),
                _ => false,
            };
        if bound {
            k
        } else {
            KeyEvent::new_with_kind(KeyCode::Null, KeyModifiers::NONE, k.kind)
        }
    }

    /// Whether the keys go to a text field, a card or the list picker.
    fn typing(&self) -> bool {
        self.confirmation.is_none()
            && (self.picker.is_some()
                || self.list_form.is_some()
                || self.filter_form.is_some()
                || self.form.is_some()
                || self.new_row.is_some()
                || self.mode != Mode::Normal)
    }

    /// Whether a confirmation, a recovery list or a move of a list or filter has the keys.
    /// They bind no `Ctrl` key but `Ctrl-c`.
    fn choosing_rows(&self) -> bool {
        !self.typing()
            && (self.confirmation.is_some()
                || self.recovery.is_some()
                || self.deleted_lists.is_some()
                || self.list_move.is_some()
                || self.filter_move.is_some())
    }
}
