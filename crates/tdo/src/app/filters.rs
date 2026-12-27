//! Saved filters: what each finds, and the sidebar entries that open them. The results are
//! indexes into one snapshot, so every change of the snapshot or the day finds them again.

use std::collections::HashMap;

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use twydo_core::filters::{Change, Filter};
use twydo_core::search::{Hits, parse};
use twydo_core::views::{Counts, Expansion, SidebarEntry, Snapshot, View, hit_counts};

use super::{App, Confirmation, Mode, Outcome, Pane};
use crate::filterform::{FilterForm, FilterFormAction};
use crate::lineedit::Caret;

/// What a filter's query found, or why it cannot be answered.
#[derive(Debug, Clone, Default)]
pub struct Found {
    pub hits: Hits,
    pub notices: Vec<String>,
    /// The hits are empty then.
    pub error: Option<String>,
}

/// Why a change was not reported as made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotSaved {
    pub why: String,
    /// It may have been made all the same: no answer came, or one that something went wrong after.
    pub unsure: bool,
}

impl<T: Into<String>> From<T> for NotSaved {
    /// A plain refusal.
    fn from(why: T) -> NotSaved {
        NotSaved {
            why: why.into(),
            unsure: false,
        }
    }
}

/// The results of every filter, by name.
#[derive(Debug, Default)]
pub struct FilterResults {
    found: HashMap<String, Found>,
    /// Which parents show their other subtasks in the open filter.
    pub(super) expansion: Expansion,
    /// A change sent to the daemon and not yet answered.
    sent: Option<Change>,
}

/// `entries` with the filters under their heading, after Search.
pub(super) fn with_filters(mut entries: Vec<SidebarEntry>, snap: &Snapshot) -> Vec<SidebarEntry> {
    let names = snap.config.filters.list.iter().map(|f| f.name.clone());
    let items: Vec<_> = names.map(|n| SidebarEntry::Item(View::Filter(n))).collect();
    let search = SidebarEntry::Item(View::Search);
    if !items.is_empty()
        && let Some(at) = entries.iter().position(|e| *e == search)
    {
        let heading = SidebarEntry::Heading("Filters".into());
        entries.splice(at + 1..at + 1, std::iter::once(heading).chain(items));
    }
    entries
}

impl App {
    /// Find the tasks of every filter in the current snapshot.
    pub(super) fn run_filters(&mut self) {
        let today = self.today();
        let find = |f: &Filter| match parse(&f.query, &self.snapshot, today) {
            Ok(Some(q)) => Found {
                hits: q.hits(&self.snapshot),
                notices: q.notices().to_vec(),
                error: None,
            },
            Ok(None) => Found {
                error: Some("the query is empty".into()),
                ..Found::default()
            },
            Err(e) => Found {
                error: Some(e),
                ..Found::default()
            },
        };
        let filters = &self.snapshot.config.filters.list;
        self.filters.found = filters.iter().map(|f| (f.name.clone(), find(f))).collect();
    }

    /// The filter called exactly `name`.
    pub(super) fn filter(&self, name: &str) -> Option<&Filter> {
        let filters = &self.snapshot.config.filters.list;
        filters.iter().find(|f| f.name == name)
    }

    /// The open filter.
    pub fn open_filter(&self) -> Option<&Filter> {
        match &self.view {
            View::Filter(name) => self.filter(name),
            _ => None,
        }
    }

    /// What the open filter found.
    pub fn open_found(&self) -> Option<&Found> {
        match &self.view {
            View::Filter(name) => self.filters.found.get(name),
            _ => None,
        }
    }

    /// The counts of the filter `name`; `None` when its query cannot be answered.
    pub fn filter_counts(&self, name: &str) -> Option<Counts> {
        let found = self.filters.found.get(name)?;
        (found.error.is_none()).then(|| hit_counts(&self.snapshot, &found.hits, self.now))
    }

    /// After a reload: leave a filter that is no longer there.
    pub(super) fn leave_lost_filter(&mut self) {
        let View::Filter(name) = &self.view else {
            return;
        };
        if self.filter(name).is_some() {
            return;
        }
        match &self.filters.sent {
            // Our own change arrives before its answer, which says the rest.
            Some(Change::Update { expected, new })
                if expected.name == *name && self.filter(&new.name) == Some(new) =>
            {
                self.view = View::Filter(new.name.clone());
                return;
            }
            Some(Change::Delete(f)) if f.name == *name => {}
            _ => self.message = Some(format!("filter {name:?} is no longer in the config")),
        }
        if self.mode == Mode::Search {
            self.close_prompt();
        }
        self.show(View::Today);
    }

    /// Why `query` cannot be saved in a filter.
    pub(crate) fn query_error(&self, query: &str) -> Option<String> {
        match parse(query, &self.snapshot, self.today()) {
            Ok(Some(_)) => None,
            Ok(None) => Some("query must not be empty".into()),
            Err(e) => Some(e),
        }
    }

    /// The filter a key acts on: the one under the sidebar cursor, else the open one.
    pub(super) fn filter_at_hand(&self) -> Option<&Filter> {
        if self.focus != Pane::Sidebar {
            return self.open_filter();
        }
        match self.sidebar_items().get(self.sidebar_cursor)? {
            View::Filter(name) => self.filter(name),
            _ => None,
        }
    }

    /// `Ctrl-s` in Search: the card with its query.
    pub(super) fn save_search(&mut self) {
        let query = self.query.text.clone();
        if let Some(e) = self.query_error(&query) {
            self.message = Some(if query.trim().is_empty() {
                "type a search to save first".into()
            } else {
                format!("cannot save this search: {e}")
            });
            return;
        }
        let name = self.query.filter.clone().unwrap_or_default();
        self.open_filter_form(FilterForm::save(name, query));
    }

    pub(super) fn open_filter_form(&mut self, form: FilterForm) {
        self.message = None;
        self.filter_form = Some(form);
        self.mode = Mode::Insert;
    }

    /// `f` on a filter: Search with its query, to try changes.
    pub(super) fn search_from_filter(&mut self, filter: Filter) {
        self.query.text = filter.query;
        self.query.caret = Caret::End;
        self.query.good.clear();
        self.query.filter = Some(filter.name);
        self.open(View::Search);
        self.query_changed();
        self.enter_query_line();
    }

    pub(super) fn filter_form_key(&mut self, k: KeyEvent) -> Outcome {
        if k.code == KeyCode::Char('c') && k.modifiers.contains(KeyModifiers::CONTROL) {
            return Outcome::Quit;
        }
        let form = self.filter_form.as_mut().expect("filter card");
        let change = match form.key(k) {
            FilterFormAction::None => return Outcome::Continue,
            FilterFormAction::Cancel => {
                self.close_filter_form();
                return Outcome::Continue;
            }
            FilterFormAction::Replace(filter) => form.replacing(filter),
            FilterFormAction::Save => {
                let filters = &self.snapshot.config.filters.list;
                let change = form.change(filters);
                // A filter that stopped working can still be renamed.
                let old = form.original.as_ref().map(|f| f.query.clone());
                let query = form.query.clone();
                let wrong = (old.as_ref() != Some(&query)).then(|| self.query_error(&query));
                let result = match (change, wrong.flatten()) {
                    (Err(e), _) | (Ok(_), Some(e)) => Err(e),
                    (Ok(c), None) => Ok(c),
                };
                let form = self.filter_form.as_mut().expect("filter card");
                match result {
                    Ok(Some(change)) => change,
                    Ok(None) => return Outcome::Continue,
                    Err(e) => {
                        form.ask = None;
                        form.error = Some(e);
                        return Outcome::Continue;
                    }
                }
            }
        };
        self.send_filter_change(change)
    }

    fn close_filter_form(&mut self) {
        self.filter_form = None;
        self.mode = Mode::Normal;
    }

    pub(super) fn send_filter_change(&mut self, change: Change) -> Outcome {
        if self.filters.sent.is_some() {
            let why = Some("a filter is still being saved; try again".into());
            match self.filter_form.as_mut() {
                Some(form) => form.error = why,
                None => self.message = why,
            }
            return Outcome::Continue;
        }
        if let Some(form) = self.filter_form.as_mut()
            && let Change::Create(new) | Change::Update { new, .. } = &change
        {
            form.submit(new.clone());
        }
        self.filters.sent = Some(change.clone());
        Outcome::ManageFilter(change)
    }

    /// The answer to [`Outcome::ManageFilter`]. A snapshot with the change came before it.
    pub fn filter_finished(&mut self, change: &Change, result: Result<(), NotSaved>) {
        self.filters.sent = None;
        let filters = &self.snapshot.config.filters.list;
        // Another card may have been opened since a filter was deleted: that one goes on.
        let card = self.filter_form.as_mut().filter(|f| f.busy);
        match (change, result) {
            (_, Err(e)) => match card {
                Some(form) => form.failed(e, filters),
                None => self.message = Some(e.why),
            },
            // Nothing sends one yet.
            (Change::Reorder { .. }, Ok(())) => {}
            (Change::Delete(f), Ok(())) if filters.iter().any(|o| o.name == f.name) => {
                self.message = Some(format!("filter {:?} deleted, but added again", f.name));
            }
            (Change::Delete(f), Ok(())) => self.notice(format!("Filter {:?} deleted", f.name)),
            (Change::Create(f) | Change::Update { new: f, .. }, Ok(())) => {
                if !filters.contains(f) {
                    // Another window was quicker than our look at the result.
                    if let Some(form) = card {
                        form.overtaken(f.clone(), filters);
                    }
                    return;
                }
                if card.is_some() {
                    self.close_filter_form();
                    self.open(View::Filter(f.name.clone()));
                }
                self.notice(format!("Filter {:?} saved", f.name));
            }
        }
    }

    /// After a reload: the card and the question about deleting follow the filters.
    pub(super) fn recheck_filter_card(&mut self) {
        let filters = &self.snapshot.config.filters.list;
        if let Some(form) = self.filter_form.as_mut() {
            form.follow(filters);
        }
        if let Some(Confirmation::DeleteFilter(f)) = &self.confirmation
            && !filters.contains(f)
        {
            self.confirmation = None;
            self.message = Some("the filter changed; nothing was deleted".into());
        }
    }
}
