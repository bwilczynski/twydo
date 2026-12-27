//! Saved filters: what each finds, and the sidebar entries that open them. The results are
//! indexes into one snapshot, so every change of the snapshot or the day finds them again.

use std::collections::HashMap;

use twydo_core::filters::Filter;
use twydo_core::search::{Hits, parse};
use twydo_core::views::{Counts, Expansion, SidebarEntry, Snapshot, View, hit_counts};

use super::{App, Mode};

/// What a filter's query found, or why it cannot be answered.
#[derive(Debug, Clone, Default)]
pub struct Found {
    pub hits: Hits,
    pub notices: Vec<String>,
    /// The hits are empty then.
    pub error: Option<String>,
}

/// The results of every filter, by name.
#[derive(Debug, Default)]
pub struct FilterResults {
    found: HashMap<String, Found>,
    /// Which parents show their other subtasks in the open filter.
    pub(super) expansion: Expansion,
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
        self.message = Some(format!("filter {name:?} is no longer in the config"));
        if self.mode == Mode::Search {
            self.close_prompt();
        }
        self.show(View::Today);
    }
}
