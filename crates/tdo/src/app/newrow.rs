//! The new row (`o`, `O`, `a`): a title typed straight into the list. `Enter` saves it as one
//! [`Op::Create`]; inside a project or checklist the next item's row opens after the save
//! (the `Enter` chain). `Tab` turns the row into the card, `Esc` drops it unwritten.

use std::collections::HashSet;

use chrono_tz::Tz;
use ratatui::crossterm::event::{KeyCode, KeyEvent};
use twydo_core::edit::{NewTask, Op, Placement};
use twydo_core::views::{View, default_list};
use twydo_daemon::server::sessions::QUEUED;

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

/// A task saved where the open view does not show it.
pub struct AddedTask {
    pub title: String,
    /// The name of the list it went to.
    pub list: String,
    /// The write is queued behind a sync.
    pub waits: bool,
}

impl AddedTask {
    /// The message about it.
    pub fn text(&self) -> String {
        let queued = if self.waits { QUEUED } else { "" };
        format!("Added \"{}\" to {}{queued}", self.title, self.list)
    }
}

impl NewRow {
    /// The card that saves what the row says.
    pub(super) fn to_form(&self, tz: Tz) -> EditForm {
        let mut form = EditForm::new_task(self.target.clone(), self.title.clone(), tz);
        form.insertion = self.insertion.clone();
        form
    }
}

/// A create on its way to the store, to find the new task in the reload that follows.
#[derive(Debug, Clone)]
pub(super) struct Adding {
    task: NewTask,
    /// UIDs loaded before the write.
    before: HashSet<String>,
}

/// The view and task a queued clone was followed from.
#[derive(Debug, Clone)]
pub(super) struct CloneOrigin {
    clone: String,
    view: View,
    search: Option<String>,
    uid: Option<String>,
}

impl App {
    /// `o` (`below`) / `O`: a new row next to the selected task, as a sibling item when that
    /// task is an item, else a task for the current view (§3.1).
    pub(super) fn open_new_row(&mut self, below: bool) {
        let selected = self.selected();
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
        self.expansion_mut().open(&uid);
        let anchor = self.last_item_anchor(p);
        let target = self.item_target(p);
        self.show_row(target, Some(anchor), true);
    }

    fn last_item_anchor(&self, p: usize) -> String {
        self.visible_rows()
            .iter()
            // Children shown on their own rows (detached sections, other date groups) are not
            // anchors for this parent's item row; only those nested beneath it are.
            .rfind(|r| self.snapshot.parent(r.task) == Some(p) && r.depth > 0)
            .map(|r| self.snapshot.tasks[r.task].uid.clone())
            .unwrap_or_else(|| self.snapshot.tasks[p].uid.clone())
    }

    /// The task the open row is drawn next to. A row that appends to a parent (`a`, the
    /// `Enter` chain) follows the parent's last nested item in the current snapshot, so items
    /// that arrive after the save's answer still come before it.
    pub fn new_row_anchor(&self) -> Option<String> {
        let row = self.new_row.as_ref()?;
        let appending = row.insertion.is_none() && row.below;
        match row
            .target
            .parent
            .as_deref()
            .and_then(|p| self.snapshot.find(p))
        {
            Some(p) if appending => Some(self.last_item_anchor(p)),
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
                self.note_create(&op);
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

    /// Remember a create, so [`App::follow_created`] can find the task it wrote.
    pub(super) fn note_create(&mut self, op: &Op) {
        if let Op::Create(task) | Op::CreateAt { task, .. } = op {
            self.adding = Some(Adding {
                task: task.clone(),
                before: self.snapshot.tasks.iter().map(|t| t.uid.clone()).collect(),
            });
        }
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
            });
        }
        if let Some(p) = self.snapshot.parent(i) {
            let parent = self.snapshot.tasks[p].uid.clone();
            self.expansion_mut().open(&parent);
            self.expansion.open(&parent);
        }
        let shown = |app: &App| app.visible_rows().iter().any(|r| r.task == i);
        if !shown(self) {
            self.open(View::List(self.snapshot.tasks[i].collection.clone()));
            self.search = None;
        }
        self.restore(Some(uid));
    }

    /// After a successful create (the snapshot is already reloaded): put the cursor on the
    /// new task, or say where it went when the view does not show it. An open row (the
    /// `Enter` chain) moves to the end of its parent's visible items.
    pub(super) fn follow_created(&mut self, added: Adding) {
        let t = &added.task;
        let uid = self
            .snapshot
            .tasks
            .iter()
            .find(|n| {
                !added.before.contains(&n.uid)
                    && n.summary == t.summary
                    && n.collection == t.collection
                    && n.parent == t.parent
            })
            .map(|n| n.uid.clone());
        let Some(uid) = uid else { return };
        let shown = self
            .visible_rows()
            .iter()
            .any(|r| self.snapshot.tasks[r.task].uid == uid);
        if shown {
            self.restore(Some(uid.clone()));
        } else {
            let list = crate::ui::list_name(&self.snapshot, &t.collection);
            // Its row can come before the answer that says the write is queued, which this replaces.
            let waits = self
                .snapshot
                .find(&uid)
                .is_some_and(|i| self.snapshot.is_pending(i));
            let added = AddedTask {
                title: t.summary.clone(),
                list,
                waits,
            };
            self.notice(added.text());
            self.added = Some(added);
        }
        let anchor = self
            .new_row
            .as_ref()
            .and_then(|row| row.target.parent.as_deref())
            .and_then(|parent| self.snapshot.find(parent))
            .map(|p| self.last_item_anchor(p))
            .unwrap_or(uid);
        if let Some(row) = self.new_row.as_mut() {
            row.insertion = None;
            row.anchor = Some(anchor);
            row.below = true;
        }
    }
}
