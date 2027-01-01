//! `:view`: the open view as a tree or flat, until the app ends (view layout design).

use twydo_core::views::{Layout, View};

use super::App;

/// What `:view` takes.
pub(super) const WORDS: [&str; 4] = ["tree", "flat", "toggle", "reset"];

impl App {
    /// The layout `view` is shown in.
    pub(super) fn layout_of(&self, view: &View) -> Layout {
        let chosen = self.layouts.get(view).copied();
        chosen.unwrap_or_else(|| view.built_in_layout())
    }

    /// The layout of the open view.
    pub(super) fn layout(&self) -> Layout {
        self.layout_of(&self.view)
    }

    /// The layout of the open view when it is not the built-in one.
    pub(crate) fn changed_layout(&self) -> Option<Layout> {
        Some(self.layout()).filter(|l| *l != self.view.built_in_layout())
    }

    /// `:view <word>`; `false` when there is no such word.
    pub(super) fn view_command(&mut self, word: &str) -> bool {
        let layout = match word {
            "tree" => Some(Layout::Tree),
            "flat" => Some(Layout::Flat),
            "toggle" => Some(self.layout().other()),
            "reset" => None,
            _ => return false,
        };
        let file = self.selected_file();
        match layout {
            Some(layout) => self.layouts.insert(self.view.clone(), layout),
            None => self.layouts.remove(&self.view),
        };
        self.restore_or_parent(file);
        let now = self.layout();
        let hidden = match now {
            // The `/` filter looks beneath collapsed parents.
            Layout::Tree if self.active_filter().is_none() => self.view_result().hidden,
            _ => 0,
        };
        let beneath = match hidden {
            0 => String::new(),
            1 => " · 1 matching subtask under a collapsed parent".into(),
            n => format!(" · {n} matching subtasks under collapsed parents"),
        };
        self.notice(match layout {
            None => format!("built-in layout: {}{beneath}", now.name()),
            Some(_) if hidden == 0 => format!("{} layout", now.name()),
            Some(_) => format!("{}{beneath}", now.name()),
        });
        true
    }
}
