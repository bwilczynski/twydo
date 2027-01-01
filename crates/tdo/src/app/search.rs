//! The Search view: its query line, the results it keeps and the sidebar entry. The results are
//! indexes into one snapshot, so every change of the snapshot or the day runs the query again.

use chrono::NaiveDate;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use twydo_core::search::{Hits, Query, parse};
use twydo_core::views::{
    ChildPlaces, Expansion, View, ViewResult, build_search_in, build_view_in, child_places,
    search_child_places,
};

use super::{App, Mode, Outcome, Pane, SidebarEntry};
use crate::form::one_line;
use crate::lineedit::{self, Caret, Edit};

/// The query and what it found, kept while other views are open.
#[derive(Debug, Default)]
pub struct QueryState {
    /// The line as typed.
    pub text: String,
    /// The cursor in `text`.
    pub caret: Caret,
    /// The last text that could be read.
    pub good: String,
    /// The tasks of `text`, or of `good` while `text` is wrong.
    pub hits: Hits,
    /// The notices of the query `hits` came from.
    pub notices: Vec<String>,
    /// Why `text` cannot be answered.
    pub error: Option<String>,
    /// Which parents show their other subtasks; Search shares none of this with other views.
    pub expansion: Expansion,
    /// The saved filter the text came from: the name `Ctrl-s` offers.
    pub filter: Option<String>,
}

/// `entries` with the Search entry after Done.
pub(super) fn with_search_entry(mut entries: Vec<SidebarEntry>) -> Vec<SidebarEntry> {
    let done = SidebarEntry::Item(View::Done);
    if let Some(at) = entries.iter().position(|e| *e == done) {
        entries.insert(at + 1, SidebarEntry::Item(View::Search));
    }
    entries
}

impl App {
    /// The open view's rows and counts, without the `/` filter. Every caller of the open view goes through here.
    pub fn view_result(&self) -> ViewResult {
        self.view_with(self.expansion())
    }

    /// The open view with the parents open that `expansion` says.
    pub(super) fn view_with(&self, expansion: &Expansion) -> ViewResult {
        let (snap, now, layout) = (&self.snapshot, self.now, self.layout());
        match self.view {
            View::Search => build_search_in(layout, snap, &self.query.hits, now, expansion),
            View::Filter(_) => {
                let none = Hits::default();
                let hits = self.open_found().map_or(&none, |f| &f.hits);
                build_search_in(layout, snap, hits, now, expansion)
            }
            _ => build_view_in(layout, snap, &self.view, now, expansion),
        }
    }

    /// Where the open view has the subtasks of task `idx`.
    pub fn child_places(&self, idx: usize) -> ChildPlaces {
        let (snap, now, layout) = (&self.snapshot, self.now, self.layout());
        match self.view {
            View::Search => search_child_places(snap, &self.query.hits, layout, now, idx),
            View::Filter(_) => self.open_found().map_or_else(ChildPlaces::default, |f| {
                search_child_places(snap, &f.hits, layout, now, idx)
            }),
            _ => child_places(snap, &self.view, layout, now, idx),
        }
    }

    /// Whether parent `idx` is open, when `Enter` can change that: not when it has nothing to
    /// show beneath it, nor under the `/` filter, which shows every match.
    pub fn family_open(&self, idx: usize) -> Option<bool> {
        (self.active_filter().is_none() && self.child_places(idx).nested > 0)
            .then(|| self.expansion().is_open(&self.snapshot.tasks[idx].uid))
    }

    /// Which parents are open in the open view.
    pub fn expansion(&self) -> &Expansion {
        match self.view {
            View::Search => &self.query.expansion,
            View::Filter(_) => &self.filters.expansion,
            _ => &self.expansion,
        }
    }

    pub(super) fn expansion_mut(&mut self) -> &mut Expansion {
        match self.view {
            View::Search => &mut self.query.expansion,
            View::Filter(_) => &mut self.filters.expansion,
            _ => &mut self.expansion,
        }
    }

    /// Whether the rows on screen are not those of the query line, so none of them is selected.
    pub fn query_wrong(&self) -> bool {
        self.view == View::Search && self.query.error.is_some()
    }

    /// The day the date words of a query count from.
    pub(super) fn today(&self) -> NaiveDate {
        self.now.with_timezone(&self.snapshot.tz()).date_naive()
    }

    /// Read the line, or the last good one while it is wrong, against the current snapshot.
    pub(super) fn run_query(&mut self) {
        let today = self.today();
        let read = |text: &str| parse(text, &self.snapshot, today);
        let found: Option<Query> = match read(&self.query.text) {
            Ok(q) => {
                self.query.good.clone_from(&self.query.text);
                self.query.error = None;
                q
            }
            Err(e) => {
                self.query.error = Some(e);
                read(&self.query.good).ok().flatten()
            }
        };
        self.query.hits = found
            .as_ref()
            .map_or_else(Hits::default, |q| q.hits(&self.snapshot));
        self.query.notices = found.map_or_else(Vec::new, |q| q.notices().to_vec());
    }

    /// The line's text changed: its results start afresh, with no filter over them.
    pub(super) fn query_changed(&mut self) {
        if self.query.text.is_empty() {
            self.query.filter = None;
        }
        self.search = None;
        self.cursor = 0;
        self.query.expansion = Expansion::default();
        self.run_query();
    }

    /// Put the keys in the query line, with the cursor at its end. Nothing stays over the line.
    pub(super) fn enter_query_line(&mut self) {
        self.show_help = false;
        self.show_errors = false;
        self.show_conflicts = false;
        self.focus = Pane::Tasks;
        self.mode = Mode::Query;
        self.query.caret = Caret::End;
    }

    /// `f`: the Search view with the keys in its line; on a saved filter, with its query.
    pub(super) fn open_search(&mut self) {
        if let Some(filter) = self.filter_at_hand().cloned() {
            return self.search_from_filter(filter);
        }
        self.open(View::Search);
        self.enter_query_line();
    }

    /// After the focus moved from `from`: rows of a wrong query take no keys, so coming to
    /// them goes to the line. A panel or a question keeps the keys it has.
    pub(super) fn line_on_arrival(&mut self, from: Pane) {
        if from != Pane::Tasks
            && self.focus == Pane::Tasks
            && self.mode == Mode::Normal
            && self.query_wrong()
            && !self.overlay_open()
            && self.picker.is_none()
        {
            self.enter_query_line();
        }
    }

    pub(super) fn query_key(&mut self, k: KeyEvent) -> Outcome {
        match k.code {
            KeyCode::Enter if self.query.error.is_none() => self.mode = Mode::Normal,
            KeyCode::Enter => {}
            KeyCode::Char('s') if k.modifiers.contains(KeyModifiers::CONTROL) => {
                self.save_search();
            }
            KeyCode::Tab if k.modifiers.is_empty() => {
                if self.complete_query() {
                    self.query_changed();
                }
            }
            KeyCode::Esc => {
                if self.query.error.is_some() {
                    self.restore_good_query();
                }
                self.mode = Mode::Normal;
            }
            _ => {
                let q = &mut self.query;
                if lineedit::edit(&mut q.text, &mut q.caret, k) == Edit::Changed {
                    self.query_changed();
                }
            }
        }
        Outcome::Continue
    }

    /// Put the last good query back, or empty the line when that one is wrong by now.
    fn restore_good_query(&mut self) {
        let good = std::mem::take(&mut self.query.good);
        let readable = parse(&good, &self.snapshot, self.today()).is_ok();
        self.query.text = if readable { good } else { String::new() };
        self.query.caret = Caret::End;
        self.query_changed();
    }

    pub(super) fn query_paste(&mut self, text: &str) {
        let q = &mut self.query;
        let before = q.text.len();
        lineedit::insert(&mut q.text, &mut q.caret, &one_line(text));
        if q.text.len() != before {
            self.query_changed();
        }
    }
}
