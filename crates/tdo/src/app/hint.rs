//! Completing with `Tab`, on the card, in the query line and on the `:` line (tag hints and
//! completion designs). The frame that shows what can be completed leaves an [`Offer`]; the key
//! takes only that one.

use std::ops::Range;

use twydo_core::form::TagHint;
use twydo_core::model::tagindex::TagIndex;
use twydo_core::model::tags::shown;
use twydo_core::search::tag_term_at;

use super::{App, Mode};
use crate::form::{EditForm, Spot};
use crate::lineedit::{self, Caret};

/// What `Tab` writes, as long as the field is as it was drawn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Offer {
    pub(super) text: String,
    pub(super) caret: usize,
    /// The bytes of `text` that `with` replaces.
    pub(super) at: Range<usize>,
    pub(super) with: String,
}

impl Offer {
    /// Put it in, with the cursor behind it. `false` when the field has changed.
    pub(super) fn take(self, text: &mut String, caret: &mut Caret) -> bool {
        if *text != self.text || caret.byte(text) != self.caret {
            return false;
        }
        lineedit::replace(text, caret, self.at, &self.with);
        true
    }
}

/// The tags the query line lists: as the search reads them, each with its count.
pub(crate) struct QueryHint {
    pub names: Vec<String>,
    /// `Tab` puts in the first; `None` while no name is typed.
    pub offer: Option<Offer>,
}

impl App {
    fn tag_index(&self) -> TagIndex {
        TagIndex::of(self.snapshot.tasks.iter().map(|t| t.tags.as_slice()))
    }

    /// The hint of the card's Tags row while it has the keys.
    pub(crate) fn card_hint(&self, e: &EditForm) -> Option<(TagHint, Option<Offer>)> {
        if e.spot() != Spot::Tags {
            return None;
        }
        let text = &e.tags.text;
        let caret = e.caret().byte(text);
        let hint = e.tags.hint(caret, &self.tag_index());
        let asking = e.discarding || e.due_question.is_some();
        let offer = match &hint {
            TagHint::Matches { names, at } if !asking => Some(Offer {
                text: text.clone(),
                caret,
                at: at.clone(),
                with: names[0].clone(),
            }),
            _ => None,
        };
        Some((hint, offer))
    }

    /// The hint of the query line while the cursor is in a tag term that is not whole.
    pub(crate) fn query_hint(&self) -> Option<QueryHint> {
        if self.mode != Mode::Query {
            return None;
        }
        let text = &self.query.text;
        let caret = self.query.caret.byte(text);
        let term = tag_term_at(text, caret, &self.snapshot, self.today())?;
        let blank = term.name.trim().is_empty();
        let index = self.tag_index();
        if term.is_untagged() || (!blank && index.has(&term.name)) {
            return None;
        }
        let found = index.matching(&term.name);
        let first = found.first()?;
        let offer = (!blank).then(|| Offer {
            text: text.clone(),
            caret,
            with: term.completed(&first.name),
            at: term.at.clone(),
        });
        let names = found
            .iter()
            .map(|e| format!("{} {}", shown(&e.name), e.tasks))
            .collect();
        Some(QueryHint { names, offer })
    }

    /// `Tab` on the card. `false` when the last frame offered nothing to complete.
    pub(super) fn complete_card_tag(&mut self) -> bool {
        let offer = self.offer.take();
        let Some((offer, form)) = offer.zip(self.form.as_mut()) else {
            return false;
        };
        form.spot() == Spot::Tags && form.complete_tag(|text, caret| offer.take(text, caret))
    }

    /// `Tab` in the query line; the same.
    pub(super) fn complete_query_tag(&mut self) -> bool {
        let q = &mut self.query;
        self.offer
            .take()
            .is_some_and(|offer| offer.take(&mut q.text, &mut q.caret))
    }
}
