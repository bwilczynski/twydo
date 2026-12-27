//! `/` in the sidebar: its entries narrowed by name while typing, until one is opened. The
//! sidebar cursor and the open view stay as they are meanwhile, so `Esc` has nothing to undo.

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use twydo_core::filters::Filter;
use twydo_core::views::View;

use super::drawn::VIEW_CHANGED;
use super::{App, Mode, Outcome, SidebarEntry};
use crate::lineedit::{self, Edit};
use crate::ui::view_name;

/// The selected match as the user sees it, to tell whether it is still the same one.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Seen {
    view: View,
    name: String,
    /// The filter behind it, whose query can change under the same name.
    filter: Option<Filter>,
}

impl App {
    /// The entry under the sidebar cursor.
    fn sidebar_entry(&self) -> Option<View> {
        self.sidebar_items().get(self.sidebar_cursor).cloned()
    }

    /// Open the prompt over the whole sidebar. Nothing stays over it.
    pub(super) fn open_find(&mut self) {
        self.show_help = false;
        self.show_errors = false;
        self.show_conflicts = false;
        self.open_prompt(Mode::Find);
        self.find_changed = false;
        self.found = self.sidebar_entry();
    }

    /// The sidebar's entries whose name has the typed text, with the headings above them.
    fn matching_entries(&self) -> Vec<SidebarEntry> {
        let needle = self.input.to_lowercase();
        let mut out = Vec::new();
        let mut heading = None;
        for entry in self.sidebar_entries() {
            match &entry {
                SidebarEntry::Heading(_) => heading = Some(entry),
                SidebarEntry::Item(view) => {
                    let name = view_name(&self.snapshot, view);
                    if name.to_lowercase().contains(&needle) {
                        out.extend(heading.take());
                        out.push(entry);
                    }
                }
            }
        }
        out
    }

    fn matches(&self) -> Vec<View> {
        let entries = self.matching_entries().into_iter();
        entries
            .filter_map(|e| match e {
                SidebarEntry::Item(v) => Some(v),
                SidebarEntry::Heading(_) => None,
            })
            .collect()
    }

    /// The selected match, while it is one.
    fn found_match(&self) -> Option<View> {
        let found = self.found.as_ref()?;
        self.matches().into_iter().find(|v| v == found)
    }

    /// The entries the sidebar shows and the selected one.
    pub(crate) fn shown_sidebar(&self) -> (Vec<SidebarEntry>, Option<View>) {
        if self.mode == Mode::Find {
            (self.matching_entries(), self.found_match())
        } else {
            (self.sidebar_entries(), self.sidebar_entry())
        }
    }

    /// What `Enter` would open, as shown.
    pub(super) fn found_seen(&self) -> Option<Seen> {
        if self.mode != Mode::Find {
            return None;
        }
        let view = self.found_match()?;
        Some(Seen {
            name: view_name(&self.snapshot, &view),
            filter: match &view {
                View::Filter(name) => self.filter(name).cloned(),
                _ => None,
            },
            view,
        })
    }

    /// After a reload: a selected match that is gone stays unselected, also if it comes back.
    pub(super) fn recheck_found(&mut self) {
        if self.mode == Mode::Find {
            self.found = self.found_match();
        }
    }

    /// Why the prompt opened nothing, until the next key.
    pub(crate) fn find_warning(&self) -> Option<&'static str> {
        (self.mode == Mode::Find && self.find_changed).then_some(VIEW_CHANGED)
    }

    /// The typed text changed: its first match is selected, or without text the entry `Esc`
    /// returns to.
    pub(super) fn find_edited(&mut self) {
        self.find_changed = false;
        self.found = if self.input.is_empty() {
            self.sidebar_entry()
        } else {
            self.matches().into_iter().next()
        };
    }

    fn step_found(&mut self, down: bool) {
        let matches = self.matches();
        let at = self
            .found
            .as_ref()
            .and_then(|f| matches.iter().position(|v| v == f));
        let to = match at {
            Some(at) if down => (at + 1).min(matches.len() - 1),
            Some(at) => at.saturating_sub(1),
            None => 0,
        };
        self.found = matches.get(to).cloned();
    }

    pub(super) fn find_key(&mut self, k: KeyEvent) -> Outcome {
        self.find_changed = false;
        match k.code {
            KeyCode::Esc => {
                self.found = None;
                self.close_prompt();
            }
            KeyCode::Enter if k.modifiers == KeyModifiers::NONE => self.open_found_match(),
            KeyCode::Down => self.step_found(true),
            KeyCode::Up => self.step_found(false),
            _ => {
                if lineedit::edit(&mut self.input, &mut self.input_caret, k) == Edit::Changed {
                    self.find_edited();
                }
            }
        }
        Outcome::Continue
    }

    fn open_found_match(&mut self) {
        if self.sidebar_hidden.get() {
            return;
        }
        let Some(view) = self.found_match() else {
            return;
        };
        let Some(at) = self.sidebar_items().iter().position(|v| *v == view) else {
            return;
        };
        self.found = None;
        self.close_prompt();
        self.sidebar_cursor = at;
        self.open_sidebar();
    }
}
