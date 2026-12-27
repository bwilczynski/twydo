//! The card of a saved filter: its name, its query and the questions it asks. Pure input state;
//! [`crate::app`] sends what it returns.

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use twydo_core::filters::{Change, Filter, same_filter, valid_name};

use crate::app::NotSaved;
use crate::form::one_line;
use crate::lineedit::{self, Caret, Edit};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FilterField {
    Name,
    Query,
}

/// A question the card waits on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ask {
    Discard,
    /// The name is this filter's: take its place?
    Replace(Filter),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FilterFormAction {
    None,
    Cancel,
    Save,
    /// Yes to [`Ask::Replace`].
    Replace(Filter),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FilterForm {
    /// The filter being changed; none for one saved from Search.
    pub original: Option<Filter>,
    pub name: String,
    pub query: String,
    pub focus: FilterField,
    pub error: Option<String>,
    pub ask: Option<Ask>,
    /// A save is on its way.
    pub busy: bool,
    /// The cursor in the focused field.
    caret: Caret,
    /// What happened to the filter outside the card, or to its save. Typing does not clear it.
    note: Option<String>,
    /// What a save without an answer asked for: it may turn up in the config.
    submitted: Option<Filter>,
    /// What the card opened with.
    start: (String, String),
}

impl FilterForm {
    fn new(original: Option<Filter>, name: String, query: String) -> FilterForm {
        FilterForm {
            original,
            start: (name.clone(), query.clone()),
            name,
            query,
            focus: FilterField::Name,
            error: None,
            ask: None,
            busy: false,
            caret: Caret::End,
            note: None,
            submitted: None,
        }
    }

    /// The card to change `filter`.
    pub fn edit(filter: Filter) -> FilterForm {
        let (name, query) = (filter.name.clone(), filter.query.clone());
        FilterForm::new(Some(filter), name, query)
    }

    /// The card to save the search `query`, perhaps under the name it came from.
    pub fn save(name: String, query: String) -> FilterForm {
        FilterForm::new(None, name, query)
    }

    /// The cursor in `field`, when it has the keys.
    pub fn caret_in(&self, field: FilterField) -> Option<Caret> {
        (self.focus == field && self.ask.is_none() && !self.busy).then_some(self.caret)
    }

    /// What the card says: why the text cannot be saved, else what happened to the filter.
    pub fn said(&self) -> Option<&str> {
        self.error.as_deref().or(self.note.as_deref())
    }

    fn is_dirty(&self) -> bool {
        self.name != self.start.0 || self.query != self.start.1
    }

    fn text_mut(&mut self) -> (&mut String, &mut Caret) {
        match self.focus {
            FilterField::Name => (&mut self.name, &mut self.caret),
            FilterField::Query => (&mut self.query, &mut self.caret),
        }
    }

    pub fn key(&mut self, k: KeyEvent) -> FilterFormAction {
        if self.busy {
            return FilterFormAction::None;
        }
        if let Some(ask) = self.ask.take() {
            return self.answer(ask, k);
        }
        match (k.code, k.modifiers.contains(KeyModifiers::CONTROL)) {
            (KeyCode::Esc, _) if self.is_dirty() => self.ask = Some(Ask::Discard),
            (KeyCode::Esc, _) => return FilterFormAction::Cancel,
            (KeyCode::Enter, _) | (KeyCode::Char('s'), true) => return FilterFormAction::Save,
            (KeyCode::Tab | KeyCode::BackTab | KeyCode::Down | KeyCode::Up, _) => {
                self.focus = match self.focus {
                    FilterField::Name => FilterField::Query,
                    FilterField::Query => FilterField::Name,
                };
                self.caret = Caret::End;
            }
            _ => {
                let (text, caret) = self.text_mut();
                if lineedit::edit(text, caret, k) == Edit::Changed {
                    self.error = None;
                }
            }
        }
        FilterFormAction::None
    }

    fn answer(&mut self, ask: Ask, k: KeyEvent) -> FilterFormAction {
        let yes = k.code == KeyCode::Char('y') && k.modifiers.is_empty();
        match ask {
            Ask::Discard if yes => FilterFormAction::Cancel,
            Ask::Replace(filter) if yes => FilterFormAction::Replace(filter),
            // Any other key only goes back to the card.
            Ask::Discard | Ask::Replace(_) => FilterFormAction::None,
        }
    }

    pub fn paste(&mut self, text: &str) {
        if self.busy || self.ask.is_some() {
            return;
        }
        let (field, caret) = self.text_mut();
        lineedit::insert(field, caret, &one_line(text));
        self.error = None;
    }

    /// The change a save stands for, given the `filters` there are. `Ok(None)`: a question was
    /// asked instead. Whether the query can be answered is the caller's to check.
    pub fn change(&mut self, filters: &[Filter]) -> Result<Option<Change>, String> {
        let new = Filter {
            name: valid_name(&self.name)?,
            query: self.query.clone(),
        };
        let taken = filters.iter().find(|f| same_filter(&f.name, &new.name));
        let Some(old) = &self.original else {
            return Ok(match taken {
                Some(f) if f.query == new.query => {
                    return Err(format!("{:?} has this query already", f.name));
                }
                Some(f) => {
                    self.ask = Some(Ask::Replace(f.clone()));
                    None
                }
                None => Some(Change::Create(new)),
            });
        };
        if new == *old {
            return Err("no changes".into());
        }
        if let Some(f) = taken.filter(|f| !same_filter(&f.name, &old.name)) {
            return Err(format!("a filter named {:?} exists already", f.name));
        }
        Ok(Some(Change::Update {
            expected: old.clone(),
            new,
        }))
    }

    /// The query takes the place of that of `filter`, which keeps its name.
    pub fn replacing(&self, filter: Filter) -> Change {
        let new = Filter {
            name: filter.name.clone(),
            query: self.query.clone(),
        };
        Change::Update {
            expected: filter,
            new,
        }
    }

    /// The save that stores `filter` is on its way.
    pub fn submit(&mut self, filter: Filter) {
        self.busy = true;
        self.error = None;
        self.note = None;
        self.submitted = Some(filter);
    }

    /// The save was refused, or may have been made without an answer: says why, unless `filters`
    /// say more.
    pub fn failed(&mut self, e: NotSaved, filters: &[Filter]) {
        self.busy = false;
        if !e.unsure {
            self.submitted = None;
        }
        self.follow(filters);
        self.note.get_or_insert(e.why);
    }

    /// The save was made as `saved`, but `filters` hold something else by now.
    pub fn overtaken(&mut self, saved: Filter, filters: &[Filter]) {
        self.busy = false;
        self.submitted = None;
        self.original = Some(saved);
        self.rebase(filters, false);
    }

    /// The filters were loaded again: what the card was opened on, or asks about, may be
    /// another filter now. Text that was not touched follows; the user is told either way.
    pub fn follow(&mut self, filters: &[Filter]) {
        if self.busy {
            return;
        }
        if let Some(Ask::Replace(f)) = &self.ask
            && !filters.contains(f)
        {
            self.ask = None;
            self.note = Some("the filter changed; save again to replace it".into());
        }
        let there = |f: &Filter| filters.contains(f);
        let old_there = self.original.as_ref().is_some_and(there);
        if let Some(made) = self.submitted.take_if(|f| there(f) && !old_there) {
            let same = self.name.trim() == made.name && self.query == made.query;
            self.error = None;
            self.note = Some(if same {
                self.start = (self.name.clone(), self.query.clone());
                "this is in the config already; Esc closes".into()
            } else {
                "the last save was made after all; Enter saves this text too".into()
            });
            self.original = Some(made);
            return;
        }
        self.rebase(filters, true);
    }

    /// Go on from what `filters` hold of the filter the card is about. Text not touched since the
    /// card opened follows if `replace`.
    fn rebase(&mut self, filters: &[Filter], replace: bool) {
        let Some(old) = &self.original else {
            return;
        };
        if filters.contains(old) {
            return;
        }
        // Before anything typed wrong: this is news.
        self.error = None;
        let Some(now) = filters.iter().find(|f| f.name == old.name) else {
            self.news("this filter is gone; Enter saves it as a new one");
            self.original = None;
            return;
        };
        if replace && self.query == old.query {
            self.query.clone_from(&now.query);
            if self.focus == FilterField::Query {
                self.caret = Caret::End;
            }
            self.news("the query was changed meanwhile");
        } else {
            self.news(&format!(
                "changed meanwhile; saving replaces: {}",
                now.query
            ));
        }
        self.start = (now.name.clone(), now.query.clone());
        self.original = Some(now.clone());
    }

    /// Say what happened to the filter, and still that a save without an answer may apply.
    fn news(&mut self, what: &str) {
        let unsure = self
            .submitted
            .as_ref()
            .map(|_| "last save may still apply; ");
        self.note = Some(format!("{}{what}", unsure.unwrap_or_default()));
    }
}
