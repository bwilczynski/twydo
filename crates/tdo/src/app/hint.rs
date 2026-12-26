//! Completing with `Tab`, on the card, in the query line and on the `:` line (tag hints and
//! completion designs). The frame that shows what can be completed leaves an [`Offer`]; the key
//! takes only that one.

use std::ops::Range;

use twydo_core::form::NameHint;
use twydo_core::model::nameindex::NameIndex;
use twydo_core::search::completion_at;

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

/// What a line of text lists as next: beside a command or under the query.
pub(crate) struct LineHint {
    pub names: Vec<String>,
    /// `Tab` puts in the first; `None` while nothing is typed.
    pub offer: Option<Offer>,
}

impl App {
    /// The hint of the card's Tags row or "+ field" while it has the keys.
    pub(crate) fn card_hint(&self, e: &EditForm) -> Option<(NameHint, Option<Offer>)> {
        let tasks = &self.snapshot.tasks;
        let caret = |text: &str| e.caret().byte(text);
        let (text, hint) = match e.spot() {
            Spot::Tags => {
                let index = NameIndex::tags(tasks.iter().map(|t| t.tags.as_slice()));
                let text = &e.tags.text;
                (text, e.tags.hint(caret(text), &index))
            }
            Spot::Add => {
                let index = NameIndex::fields(tasks);
                (&e.custom.adding, e.custom.hint(&index))
            }
            _ => return None,
        };
        let asking = e.discarding || e.due_question.is_some();
        let offer = match &hint {
            NameHint::Matches { names, at } if !asking => Some(Offer {
                text: text.clone(),
                caret: caret(text),
                at: at.clone(),
                with: names[0].clone(),
            }),
            _ => None,
        };
        Some((hint, offer))
    }

    /// The hint of the query line for the part of it the cursor is in, until that is whole.
    pub(crate) fn query_hint(&self) -> Option<LineHint> {
        if self.mode != Mode::Query {
            return None;
        }
        let text = &self.query.text;
        let caret = self.query.caret.byte(text);
        let found = completion_at(text, caret, &self.snapshot, self.today())?;
        let offer = found.typed.then(|| Offer {
            text: text.clone(),
            caret,
            at: found.at,
            with: found.choices[0].written.clone(),
        });
        let names = found.choices.into_iter().map(|c| c.shown).collect();
        Some(LineHint { names, offer })
    }

    /// `Tab` on the card. `false` when the last frame offered nothing to complete.
    pub(super) fn complete_card(&mut self) -> bool {
        let offer = self.offer.take();
        let Some((offer, form)) = offer.zip(self.form.as_mut()) else {
            return false;
        };
        form.complete(|text, caret| offer.take(text, caret))
    }

    /// `Tab` in the query line; the same.
    pub(super) fn complete_query(&mut self) -> bool {
        let q = &mut self.query;
        self.offer
            .take()
            .is_some_and(|offer| offer.take(&mut q.text, &mut q.caret))
    }
}
