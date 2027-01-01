//! The new row (`o`, `O`, `a`): a title typed straight into the list. `Enter` saves it as one
//! [`Op::Create`]; inside a project or checklist the next item's row opens after the save
//! (the `Enter` chain). `Tab` turns the row into the card, `Esc` drops it unwritten.

use chrono_tz::Tz;
use ratatui::crossterm::event::{KeyCode, KeyEvent};
use twydo_core::edit::Placement;
use twydo_core::views::{Expansion, Row, View, default_list};

use super::{App, Mode, Outcome};
use crate::form::{EditForm, NewTarget, one_line};
use crate::lineedit::{self, Caret, Edit};
use crate::write::Request;

/// The row being typed: where the task goes and where the row is drawn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewRow {
    /// None for append; explicit sibling placement for o/O.
    pub insertion: Option<(String, Placement)>,
    pub target: NewTarget,
    pub title: String,
    /// The cursor in `title`.
    pub caret: Caret,
    /// Drawn below `anchor` (`o`, `a`, the chain), else above it (`O`).
    pub below: bool,
    /// UID of the row it is drawn next to; `None` (or not in the view): at the top.
    pub anchor: Option<String>,
    /// Why the last save was refused; typing clears it.
    pub error: Option<String>,
}

impl NewRow {
    /// The card that saves what the row says.
    pub(super) fn to_form(&self, tz: Tz) -> EditForm {
        let mut form = EditForm::new_task(self.target.clone(), self.title.clone(), tz);
        form.insertion = self.insertion.clone();
        form
    }
}

/// The view and task a queued clone was followed from.
#[derive(Debug, Clone)]
pub(super) struct CloneOrigin {
    clone: String,
    view: View,
    search: Option<String>,
    uid: Option<String>,
    /// The open families of the shared views, of Search and of the saved filter.
    open: [Expansion; 3],
}

impl App {
    /// `o` (`below`) / `O`: a new row next to the selected task, as a sibling item when that
    /// task is an item, else a task for the current view (§3.1).
    pub(super) fn open_new_row(&mut self, below: bool) {
        let selected = self.selected();
        // Nothing can be put beside a copy, which has no place among its siblings.
        if let Some(i) = selected
            && self.snapshot.tasks[i].copy_of.is_some()
            && self.snapshot.parent(i).is_some()
        {
            return self.add_subtask(i);
        }
        let target = match selected.and_then(|i| self.snapshot.parent(i)) {
            Some(p) => self.item_target(p),
            None => NewTarget {
                collection: match &self.view {
                    View::List(id) => id.clone(),
                    _ => default_list(&self.snapshot),
                },
                parent: None,
                due_today: self.view == View::Today,
            },
        };
        if target.collection.is_empty() {
            self.message = Some("no list to add the task to".into());
            return;
        }
        let anchor = selected.map(|i| self.snapshot.tasks[i].uid.clone());
        let insertion = target.parent.as_ref().and(anchor.clone()).map(|uid| {
            (
                uid,
                if below {
                    Placement::After
                } else {
                    Placement::Before
                },
            )
        });
        self.show_row(target, anchor, below);
        if let Some(row) = &mut self.new_row {
            row.insertion = insertion;
        }
    }

    /// `a`: an item row at the end of the selected parent (or of the selected item's parent);
    /// every open supported task can take subtasks.
    pub(super) fn add_items(&mut self) {
        let Some(i) = self.selected() else { return };
        self.add_subtask(i);
    }

    /// `a` on the new format: a subtask row at the end of the selected task's subtasks, or of
    /// its parent's when it is a subtask; no type to choose. A task that takes none says why.
    fn add_subtask(&mut self, i: usize) {
        let p = self.snapshot.parent(i).unwrap_or(i);
        if self.snapshot.family(p).is_some_and(|f| f.addable) {
            return self.open_item_row(p);
        }
        let t = &self.snapshot.tasks[p];
        self.message = Some(match &t.blocked {
            Some(reason) => format!("\"{}\" is read-only: {reason}", t.summary),
            None if t.copy_of.is_some() => "a completed copy takes no subtasks".into(),
            None => format!("\"{}\" takes no subtasks", t.summary),
        });
    }

    /// Where a subtask of parent `p` goes. In Today it is due today.
    fn item_target(&self, p: usize) -> NewTarget {
        let parent = &self.snapshot.tasks[p];
        NewTarget {
            collection: parent.collection.clone(),
            parent: Some(parent.uid.clone()),
            due_today: self.view == View::Today,
        }
    }

    /// The item row at the end of parent `p`'s items, expanding it.
    fn open_item_row(&mut self, p: usize) {
        let uid = self.snapshot.tasks[p].uid.clone();
        // A `/` filter shows the row without that, and leaves the families as they are.
        if self.active_filter().is_none() {
            self.expansion_mut().open(&uid);
        }
        let selected = self.selected_uid();
        let anchor = self.last_item_anchor(p, selected.as_deref());
        let target = self.item_target(p);
        self.show_row(target, Some(anchor), true);
    }

    /// The row an item at the end of parent `p` is drawn below: the last item, else the parent,
    /// else, when neither is shown, the parent's subtask `beside` on a row of its own.
    fn last_item_anchor(&self, p: usize, beside: Option<&str>) -> String {
        let rows = self.visible_rows();
        // Children shown on their own rows (detached sections, other date groups) are not
        // anchors for this parent's item row; only those nested beneath it are.
        let last = rows
            .iter()
            .rfind(|r| self.snapshot.parent(r.task) == Some(p) && r.depth > 0);
        let parent = || rows.iter().find(|r| r.task == p);
        let lone = || {
            rows.iter().find(|r| {
                self.snapshot.parent(r.task) == Some(p)
                    && Some(self.snapshot.tasks[r.task].uid.as_str()) == beside
            })
        };
        let anchor = last.or_else(parent).or_else(lone);
        let task = anchor.map_or(p, |r| r.task);
        self.snapshot.tasks[task].uid.clone()
    }

    /// The task the open row is drawn next to. A row that appends to a parent (`a`, the
    /// `Enter` chain) follows the parent's last nested item in the current snapshot, so items
    /// that arrive after the save's answer still come before it.
    pub fn new_row_anchor(&self) -> Option<String> {
        let row = self.new_row.as_ref()?;
        let appending = row.insertion.is_none() && row.below;
        match &row.target.parent {
            Some(parent) if appending => {
                let p = self.snapshot.find(parent)?;
                Some(self.last_item_anchor(p, row.anchor.as_deref()))
            }
            _ => row.anchor.clone(),
        }
    }

    fn show_row(&mut self, target: NewTarget, anchor: Option<String>, below: bool) {
        self.message = None;
        self.new_row = Some(NewRow {
            insertion: None,
            target,
            title: String::new(),
            caret: Caret::End,
            below,
            anchor,
            error: None,
        });
        self.mode = Mode::Insert;
    }

    pub(super) fn close_row(&mut self) {
        if self.new_row.take().is_some() && self.form.is_none() {
            self.mode = Mode::Normal;
        }
    }

    pub(super) fn row_key(&mut self, k: KeyEvent) -> Outcome {
        let Some(row) = self.new_row.as_mut() else {
            return Outcome::Continue;
        };
        match k.code {
            KeyCode::Esc => self.close_row(),
            KeyCode::Enter => return self.save_row(),
            KeyCode::Tab => self.row_to_card(),
            _ => {
                if lineedit::edit(&mut row.title, &mut row.caret, k) == Edit::Changed {
                    row.error = None;
                }
            }
        }
        Outcome::Continue
    }

    pub(super) fn row_paste(&mut self, text: &str) {
        if let Some(row) = self.new_row.as_mut() {
            lineedit::insert(&mut row.title, &mut row.caret, &one_line(text));
            row.error = None;
        }
    }

    /// `Enter`: an empty title closes the row; otherwise the create, built by the card's
    /// rules so the row and the card write the same task.
    fn save_row(&mut self) -> Outcome {
        let Some(row) = self.new_row.as_ref() else {
            return Outcome::Continue;
        };
        if row.title.trim().is_empty() {
            self.close_row();
            return Outcome::Continue;
        }
        let form = row.to_form(self.snapshot.tz());
        let saved = form.save(self.now.date_naive(), &self.snapshot.config.work_days);
        let row = self.new_row.as_mut().expect("row is open");
        match saved {
            Ok(op) => {
                row.error = None;
                Outcome::Write(Request::Apply(op))
            }
            Err(e) => {
                row.error = Some(e);
                Outcome::Continue
            }
        }
    }

    /// `Tab`: the card for the new task, with the title typed so far, on the next field.
    fn row_to_card(&mut self) {
        let Some(row) = self.new_row.take() else {
            return;
        };
        let mut form = row.to_form(self.snapshot.tz());
        if let Some(next) = form.fields().get(1) {
            form.set_focus(*next);
        }
        self.form = Some(form);
        self.hold_form_base();
        self.mode = Mode::Insert;
    }

    /// A row save was refused with `e`: keep the row and its text with the reason. Returns
    /// false (the row closes, the caller shows `e`) when there is no row, or when the row's
    /// parent is gone (deleted elsewhere mid-chain), so no item can be saved under it.
    pub(super) fn row_refused(&mut self, e: &str) -> bool {
        let Some(row) = self.new_row.as_mut() else {
            return false;
        };
        let parent_gone = row
            .target
            .parent
            .as_ref()
            .is_some_and(|p| self.snapshot.find(p).is_none());
        if parent_gone {
            self.close_row();
            return false;
        }
        row.error = Some(e.to_string());
        true
    }

    /// The user has gone on: a clone that shows up, or is refused, later moves nothing.
    pub fn stop_following(&mut self) {
        self.cloning = None;
        self.clone_origin = None;
        self.awaited = None;
        self.went_on = None;
    }

    /// After a reload: when the queued clone the cursor went to is gone, it was refused, and the
    /// cursor goes back to where it came from.
    pub(super) fn return_from_refused_clone(&mut self) {
        let Some(from) = self.clone_origin.take() else {
            return;
        };
        match self.snapshot.find(&from.clone) {
            Some(i) if self.snapshot.is_pending(i) => self.clone_origin = Some(from),
            Some(_) => {}
            None => {
                self.open(from.view);
                self.search = from.search;
                [self.expansion, self.query.expansion, self.filters.expansion] = from.open;
                self.leave_lost_filter();
                self.restore(from.uid);
            }
        }
    }

    /// Put the cursor on the clone `uid`, now or when its row arrives, unless a key comes
    /// first. A view that does not show it gives way to its list.
    pub fn follow_clone(&mut self, uid: String) {
        let Some(i) = self.snapshot.find(&uid) else {
            self.cloning = Some(uid);
            return;
        };
        if self.snapshot.is_pending(i) {
            self.clone_origin = Some(CloneOrigin {
                clone: uid.clone(),
                view: self.view.clone(),
                search: self.search.clone(),
                uid: self.selected_uid(),
                open: [
                    self.expansion.clone(),
                    self.query.expansion.clone(),
                    self.filters.expansion.clone(),
                ],
            });
        }
        let parent = self.snapshot.parent(i);
        let parent = parent.map(|p| self.snapshot.tasks[p].uid.clone());
        // A `/` filter shows the clone without that, or its list opens.
        if let Some(parent) = parent.as_ref().filter(|_| self.active_filter().is_none()) {
            self.expansion_mut().open(parent);
            self.expansion.open(parent);
        }
        let shown = |app: &App| app.visible_rows().iter().any(|r| r.task == i);
        if !shown(self) {
            if let Some(parent) = &parent {
                self.expansion.open(parent);
            }
            self.open(View::List(self.snapshot.tasks[i].collection.clone()));
            self.search = None;
        }
        self.restore(Some(uid));
    }

    /// After the create of `uid`: an open row (the `Enter` chain) moves to the end of its
    /// parent's visible items.
    pub(super) fn move_chain(&mut self, uid: &str) {
        let anchor = self
            .new_row
            .as_ref()
            .and_then(|row| row.target.parent.as_deref())
            .and_then(|parent| self.snapshot.find(parent))
            .map(|p| {
                // A hidden task leaves the row where it is.
                let rows = self.visible_rows();
                let shown = |r: &Row| self.snapshot.tasks[r.task].uid == uid;
                let before = self.new_row.as_ref().and_then(|row| row.anchor.as_deref());
                let beside = if rows.iter().any(shown) {
                    Some(uid)
                } else {
                    before
                };
                self.last_item_anchor(p, beside)
            })
            .unwrap_or_else(|| uid.to_string());
        if let Some(row) = self.new_row.as_mut() {
            row.insertion = None;
            row.anchor = Some(anchor);
            row.below = true;
        }
    }
}
