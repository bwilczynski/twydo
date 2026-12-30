//! A key acts only on what the last frame showed. The loop takes [`App::drawn`] before it
//! applies the daemon's updates; a key that would reach something else by then is dropped.

use chrono::DateTime;
use chrono_tz::Tz;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use twydo_core::edit::{BulkChange, Change, Op};
use twydo_core::filters::Filter;
use twydo_core::ical::value::IcalDateTime;
use twydo_core::model::{Status, Task};
use twydo_core::views::{Row, Snapshot, View};

use super::backups::PanelSeen;
use super::find::Seen;
use super::follow::Target;
use super::marks::MarkSeen;
use super::{App, Mode, Outcome, Pane, answers};
use crate::write::Request;

pub(super) const VIEW_CHANGED: &str = "the view changed; check the selection and try again";
/// The keys that write, edit or open the selected task, besides Enter.
const ROW_KEYS: &str = "xXctT[]{}dm><airADSeFoOJK#";
/// The keys whose effect also depends on the rows next to the selected one.
const NEIGHBOUR_KEYS: &str = "JK><";
/// The conflicts panel's choices for the conflict under its cursor.
const CHOICE_KEYS: &str = "lrc";

/// Who gets the next key, in the order [`App::handle_key`] asks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Owner {
    /// A yes-or-no question, the card's due question included.
    Question,
    Picker,
    ListForm,
    FilterForm,
    Form,
    TagCard,
    NewRow,
    /// The recovery, deleted lists or backups panel.
    Panel,
    /// The query line of the Search view.
    QueryLine,
    /// The `/` or `:` line.
    Prompt,
    /// Help, which takes every key.
    Help,
    Move,
    Conflicts,
    Errors,
    Sidebar,
    /// The task rows, or the Details of the selected one.
    Rows,
}

#[derive(Debug, Clone, PartialEq)]
struct DrawnRow {
    uid: String,
    status: Status,
    occurrence: Option<String>,
    rev: Option<String>,
    /// Its `path` tells apart tasks whose UID is empty or shared, which also share a `rev`.
    task: Task,
    before: Option<String>,
    after: Option<String>,
    /// The parent `>>` would take, which can change further up than the rows beside this one.
    indents_to: Option<String>,
    /// The siblings `J` and `K` would move past.
    moves_past: [Option<String>; 2],
    pending: bool,
    /// A queued write of this session is not yet shown on the row.
    awaiting_own: Option<OwnWrite>,
}

impl DrawnRow {
    /// Whether where `key` moves the task has changed; never for keys that do not move it.
    fn moved_target(&self, now: &DrawnRow, key: Option<char>) -> bool {
        let Some(key) = key.filter(|k| NEIGHBOUR_KEYS.contains(*k)) else {
            return false;
        };
        self.before != now.before
            || self.after != now.after
            || match key {
                '>' => self.indents_to != now.indents_to,
                'J' => self.moves_past[0] != now.moves_past[0],
                'K' => self.moves_past[1] != now.moves_past[1],
                _ => false,
            }
    }

    fn changed(&self, now: &DrawnRow, key: Option<char>) -> bool {
        // What our own queued write changes on its row is no news to the user.
        let content = match &self.awaiting_own {
            Some(own) if now.pending => {
                own.hide(&self.task, &self.task) != own.hide(&self.task, &now.task)
            }
            _ => self.rev != now.rev || self.task.path != now.task.path,
        };
        self.uid != now.uid
            || self.status != now.status
            || self.occurrence != now.occurrence
            || content
            || self.moved_target(now, key)
    }
}

/// What the last frame showed, as far as a key's effect depends on it.
#[derive(Debug, Clone, PartialEq)]
pub struct Drawn {
    owner: Owner,
    row: Option<DrawnRow>,
    conflict: Option<String>,
    message: Option<String>,
    /// The key whose question about the selected task is on the status line.
    asked: Option<char>,
    /// Whether the status line said that a first `d` waits.
    delete_waiting: bool,
    /// The saved filter that keys would act on; under its card, the one a save replaces.
    filter: Option<Filter>,
    /// What of the backups panel keys would act on.
    backups: Option<PanelSeen>,
    /// The entry the sidebar's `/` prompt would open.
    found: Option<Seen>,
    /// What `gf` would follow.
    target: Target,
    marks: Vec<MarkSeen>,
}

/// What a queued write is expected to change on its task's row.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct RowState {
    rev: Option<String>,
    pending: bool,
}

impl RowState {
    fn of(snapshot: &Snapshot, i: usize) -> RowState {
        RowState {
            rev: snapshot.rev(i).map(str::to_string),
            pending: snapshot.is_pending(i),
        }
    }
}

/// What a write of this session may change on its task.
#[derive(Debug, Clone, PartialEq, Eq)]
enum OwnWrite {
    Op(Box<Op>),
    /// A card's save: anything.
    Card,
}

impl OwnWrite {
    /// `task` without what the write may change from `before`, to compare the rest.
    fn hide(&self, before: &Task, task: &Task) -> Option<Task> {
        let OwnWrite::Op(op) = self else { return None };
        let mut t = task.clone();
        t.last_modified = None;
        match op.as_ref() {
            Op::Edit { changes, .. } => {
                // A key edits nothing but the due.
                let due = |c: &Change| matches!(c, Change::Due(_) | Change::DueOnce(_));
                if changes.iter().any(due) {
                    hide_due(&mut t, before);
                }
            }
            Op::Complete { .. }
            | Op::CompleteCancelRest { .. }
            | Op::Cancel { .. }
            | Op::Reopen { .. } => (t.completed, t.cancelled) = (None, None),
            Op::Reorder { .. } => t.order = None,
            Op::Reparent { .. } => (t.parent, t.order) = (None, None),
            // A moved task gets a new UID, and a deleted one goes: neither row is compared.
            Op::Move { .. } | Op::Delete { .. } => {}
            Op::Bulk { change, .. } => match change {
                BulkChange::MoveTo(_) | BulkChange::Under(_) => {
                    (t.parent, t.order) = (None, None);
                }
                BulkChange::Tags { .. } => t.tags.clear(),
            },
            Op::Save { .. } | Op::Create(_) | Op::CreateAt { .. } | Op::Clone { .. } => {
                return None;
            }
        }
        Some(t)
    }
}

/// What a new due changes: itself, the series due kept beside it, and a start written in
/// another form, which is rewritten to take the due's. Never the rule or the alerts.
fn hide_due(t: &mut Task, before: &Task) {
    (t.due, t.series_due) = (None, None);
    let due = before.due.as_ref();
    if before
        .start
        .as_ref()
        .is_some_and(|s| !due.is_some_and(|d| same_form(s, d)))
    {
        (t.start, t.start_day) = (None, None);
    }
}

fn same_form(a: &IcalDateTime, b: &IcalDateTime) -> bool {
    use IcalDateTime::{Date, Floating, Utc, Zoned};
    match (a, b) {
        (Date(_), Date(_)) | (Floating(_), Floating(_)) | (Utc(_), Utc(_)) => true,
        (Zoned { tzid: a, .. }, Zoned { tzid: b, .. }) => a == b,
        _ => false,
    }
}

/// The tasks a write is about to change, as the app held them then.
#[derive(Debug)]
pub struct WriteTarget {
    rows: Vec<(String, RowState)>,
    write: OwnWrite,
}

/// A queued write whose row has not shown it yet.
#[derive(Debug)]
pub(super) struct Queued {
    row: RowState,
    write: OwnWrite,
}

impl App {
    fn key_owner(&self) -> Owner {
        let due_question = self.form.as_ref().is_some_and(|f| f.due_question.is_some());
        if self.confirmation.is_some() {
            Owner::Question
        } else if self.picker.is_some() {
            Owner::Picker
        } else if self.list_form.is_some() {
            Owner::ListForm
        } else if let Some(form) = &self.filter_form {
            match form.ask {
                Some(_) => Owner::Question,
                None => Owner::FilterForm,
            }
        } else if due_question || self.tag_card.as_ref().is_some_and(|c| c.discarding) {
            Owner::Question
        } else if self.form.is_some() {
            Owner::Form
        } else if self.tag_card.is_some() {
            Owner::TagCard
        } else if self.new_row.is_some() {
            Owner::NewRow
        } else if self.mode == Mode::Query {
            Owner::QueryLine
        } else if self.mode != Mode::Normal {
            Owner::Prompt
        } else if self.recovery.is_some() || self.deleted_lists.is_some() || self.backups.is_some()
        {
            Owner::Panel
        } else if self.show_help {
            Owner::Help
        } else if self.list_move.is_some() || self.filter_move.is_some() {
            Owner::Move
        } else if self.show_conflicts {
            Owner::Conflicts
        } else if self.show_errors {
            Owner::Errors
        } else if self.focus == Pane::Sidebar {
            Owner::Sidebar
        } else {
            Owner::Rows
        }
    }

    /// Whether a key goes to the panes, not to something over them or a prompt.
    pub(super) fn panes_have_keys(&self) -> bool {
        matches!(self.key_owner(), Owner::Sidebar | Owner::Rows)
    }

    /// What a second `d` would delete while a first one waits for it. Drawn from the pending
    /// key, not kept as a message, so it lasts exactly as long as the key does.
    pub(crate) fn delete_waiting(&self) -> Option<&'static str> {
        if self.pending != Some('d') {
            return None;
        }
        match self.key_owner() {
            Owner::Sidebar if self.filter_at_hand().is_some() => Some("filter"),
            Owner::Sidebar => {
                let entry = self.sidebar_items().get(self.sidebar_cursor).cloned();
                matches!(entry, Some(View::List(_))).then_some("list")
            }
            Owner::Rows => self.selected().map(|_| "task"),
            _ => None,
        }
    }

    /// Whether `Esc` would clear the `/` filter now, rather than leave what else has the keys.
    pub(crate) fn esc_clears_filter(&self) -> bool {
        match self.key_owner() {
            // The first `Esc` only takes an offer off the line.
            Owner::Sidebar | Owner::Rows => {
                self.delete_waiting().is_none()
                    && !self.has_marks()
                    && !(self.offers_follow() && self.follow_visible())
            }
            Owner::Prompt => self.mode == Mode::Search,
            _ => false,
        }
    }

    /// What the screen shows now; see [`App::key_drawn`].
    pub fn drawn(&self) -> Drawn {
        let groups = self.visible_groups();
        let rows: Vec<Row> = groups.iter().flat_map(|(_, rows)| rows).copied().collect();
        let uid_of = |t: usize| self.snapshot.tasks[t].uid.clone();
        let uid_at = |r: &Row| uid_of(r.task);
        let row = self.selected_row().map(|r| {
            let task = &self.snapshot.tasks[r.task];
            DrawnRow {
                uid: task.uid.clone(),
                status: task.status,
                occurrence: task.occurrence.clone(),
                rev: self.snapshot.rev(r.task).map(str::to_string),
                task: task.clone(),
                before: self
                    .cursor
                    .checked_sub(1)
                    .and_then(|i| rows.get(i))
                    .map(uid_at),
                after: rows.get(self.cursor + 1).map(uid_at),
                indents_to: self.indent_parent(&rows).map(uid_of),
                moves_past: [true, false].map(|down| self.move_past(&groups, r, down).map(uid_of)),
                pending: self.snapshot.is_pending(r.task),
                awaiting_own: self.own_queued.get(&task.uid).map(|q| q.write.clone()),
            }
        });
        Drawn {
            owner: self.key_owner(),
            row,
            conflict: self
                .conflicts()
                .get(self.conflict_cursor)
                .map(|c| c.id.clone()),
            message: self.message.clone(),
            asked: self.pending.filter(|_| self.asking()),
            delete_waiting: self.delete_waiting().is_some(),
            filter: match &self.filter_form {
                Some(form) => form.original.clone(),
                None => self.filter_at_hand().cloned(),
            },
            backups: self.panel_seen(),
            found: self.found_seen(),
            target: self.follow_target(),
            marks: self.marks_seen(),
        }
    }

    /// [`App::handle_key`] for a key pressed while `drawn` was on screen, with the clock
    /// brought up to `now` first, so a date key never uses a day the minute tick has not
    /// caught up with. A sync or the clock may have changed things since the frame: a key for
    /// a card, picker or question that has closed is dropped, and so is one that would act on
    /// a task or conflict the user has not seen selected.
    pub fn key_drawn(&mut self, k: KeyEvent, now: DateTime<Tz>, drawn: &Drawn) -> Outcome {
        self.tick(now);
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        if ctrl && k.code == KeyCode::Char('c') {
            return self.handle_key(k);
        }
        let current = self.drawn();
        let y = k.code == KeyCode::Char('y');
        // What the key stands for; `handle_key` takes it as it came.
        let code = self.without_unbound(k).code;
        if current.owner != drawn.owner {
            if y {
                self.y_came();
            }
            // What closed it may have said why since the frame was drawn.
            if self.message.is_none() || self.message == drawn.message {
                self.message = Some(VIEW_CHANGED.into());
            }
            // The key was the second one, wherever it went.
            if self.pending == Some('g') {
                self.pending = None;
            }
            return Outcome::Continue;
        }
        // Meant for the offer, which something else has replaced: not for a `/` filter, and what
        // replaced it, also that the task is gone, has not been seen.
        let offered = matches!(drawn.target, Target::Offered(_));
        if code == KeyCode::Esc && offered && self.message != drawn.message {
            self.drop_pending();
            return Outcome::Continue;
        }
        // Meant to drop a question or a waiting `d` that has gone since the frame: not to quit.
        let held = |d: &Drawn| d.asked.is_some() || d.delete_waiting;
        if !ctrl && code == KeyCode::Char('q') && held(drawn) && !held(&current) {
            self.drop_pending();
            return Outcome::Continue;
        }
        // It answers or dismisses a question that a message has replaced since the frame: the
        // message stays, as asking again or `Esc` would hide it unread.
        if !ctrl
            && drawn
                .asked
                .is_some_and(|asked| answers(asked, code) || code == KeyCode::Esc)
            && current.asked.is_none()
            && self.message.is_some()
            && self.message != drawn.message
        {
            self.drop_pending();
            return Outcome::Continue;
        }
        let filter_changed = drawn.filter != current.filter;
        // The card has followed a change of the file: a key was meant for the text before it.
        // The card says what happened.
        if drawn.owner == Owner::FilterForm && filter_changed {
            return Outcome::Continue;
        }
        // It opens no search, and checks by itself what it follows.
        let follows = code == KeyCode::Char('f') && self.pending == Some('g');
        let any_marks = !drawn.marks.is_empty() || !current.marks.is_empty();
        let marks_changed = !self.marks.same(&drawn.marks, &current.marks);
        // The card has the new number in its title, and its text is still there.
        let saves = code == KeyCode::Enter || (ctrl && code == KeyCode::Char('s'));
        if drawn.owner == Owner::TagCard && saves && marks_changed {
            self.tag_card_says("the marked tasks changed; check and save again".into());
            return Outcome::Continue;
        }
        let unseen = !ctrl
            && !follows
            && match (drawn.owner, code) {
                // It answers what to do with the open subtasks; alone it would cancel the parent.
                (Owner::Rows, KeyCode::Char('X'))
                    if drawn.asked == Some('x') && current.asked != drawn.asked =>
                {
                    true
                }
                (Owner::Sidebar, KeyCode::Char('i' | 'd' | 'm' | 'f')) => filter_changed,
                (Owner::Panel, KeyCode::Enter | KeyCode::Char('r' | 'R' | 'y' | 'u')) => {
                    drawn.backups != current.backups
                }
                (Owner::Prompt, KeyCode::Enter) => drawn.found != current.found,
                (Owner::Rows | Owner::Errors | Owner::Conflicts, KeyCode::Char('f')) => {
                    filter_changed
                }
                (Owner::Rows, KeyCode::Char('m' | '#')) if any_marks => marks_changed,
                // It writes nothing, so only which task it marks matters.
                (Owner::Rows, KeyCode::Char(' ')) => match (&drawn.row, &current.row) {
                    (Some(a), Some(b)) => {
                        !(a.uid == b.uid && a.task.path == b.task.path
                            || a.uid != b.uid && self.same_task(&a.uid, &b.uid))
                    }
                    (a, b) => a.is_some() != b.is_some(),
                },
                (Owner::Rows, KeyCode::Enter) => row_changed(drawn, &current, None),
                (Owner::Rows, KeyCode::Char(c)) if ROW_KEYS.contains(c) => {
                    row_changed(drawn, &current, Some(c))
                }
                (Owner::Conflicts, KeyCode::Char(c)) if CHOICE_KEYS.contains(c) => {
                    drawn.conflict != current.conflict
                }
                _ => false,
            };
        if unseen {
            if y {
                self.y_came();
            }
            self.drop_pending();
            if self.mode == Mode::Find {
                self.find_changed = true;
            } else {
                self.message = Some(VIEW_CHANGED.into());
            }
            return Outcome::Continue;
        }
        let first_g = code == KeyCode::Char('g') && self.pending != Some('g');
        let out = self.handle_key(k);
        if first_g {
            self.bind_g(drawn.target.clone(), drawn.message.clone());
        }
        out
    }

    /// [`App::paste`] of text pasted while `drawn` was on screen: not into a filter's card that
    /// has closed, asks something or shows another filter by now.
    pub fn paste_drawn(&mut self, text: &str, drawn: &Drawn) -> Outcome {
        let current = self.drawn();
        let card = [drawn.owner, current.owner].contains(&Owner::FilterForm);
        if card && (current.owner != drawn.owner || current.filter != drawn.filter) {
            return Outcome::Continue;
        }
        self.paste(text)
    }

    /// The tasks `req` changes, to tell [`App::write_queued`] about once the write is queued.
    pub fn write_target(&self, req: &Request) -> Option<WriteTarget> {
        let Request::Apply(op) = req else { return None };
        let uids = match op {
            // A clone leaves its original's row as it is.
            Op::Create(_) | Op::CreateAt { .. } | Op::Clone { .. } => return None,
            Op::Bulk { uids, .. } => uids.as_slice(),
            Op::Reorder { uid, .. }
            | Op::Edit { uid, .. }
            | Op::Complete { uid }
            | Op::CompleteCancelRest { uid }
            | Op::Cancel { uid }
            | Op::Reopen { uid }
            | Op::Move { uid, .. }
            | Op::Delete { uid }
            | Op::Reparent { uid, .. }
            | Op::Save { uid, .. } => std::slice::from_ref(uid),
        };
        let rows: Vec<_> = uids
            .iter()
            .filter_map(|uid| {
                let i = self.snapshot.find(uid)?;
                Some((uid.clone(), RowState::of(&self.snapshot, i)))
            })
            .collect();
        (!rows.is_empty()).then(|| WriteTarget {
            rows,
            write: match self.form {
                Some(_) => OwnWrite::Card,
                None => OwnWrite::Op(Box::new(op.clone())),
            },
        })
    }

    /// The write of `target` was queued behind a sync: the pending row that shows it arrives
    /// later (unless it already has), and what it changes must not drop the next key.
    pub fn write_queued(&mut self, target: WriteTarget) {
        for (uid, row) in target.rows {
            let Some(i) = self.snapshot.find(&uid) else {
                continue;
            };
            let now = RowState::of(&self.snapshot, i);
            if now.pending && now != row {
                continue;
            }
            let write = target.write.clone();
            self.own_queued.insert(uid, Queued { row, write });
        }
    }

    /// The queued bulk move of this session that the task `uid` does not show yet.
    pub(super) fn awaits_own_move(&self, uid: &str) -> Option<BulkChange> {
        let OwnWrite::Op(op) = &self.own_queued.get(uid)?.write else {
            return None;
        };
        match op.as_ref() {
            Op::Bulk { change, .. } => Some(change.clone()),
            _ => None,
        }
    }

    /// Ends the exemption of each queued write a new snapshot answers: with its pending row,
    /// or with nothing pending (refused, or already written). One write exempts one change.
    pub(super) fn follow_queued(&mut self) {
        let snapshot = &self.snapshot;
        let any_pending = (0..snapshot.tasks.len()).any(|i| snapshot.is_pending(i));
        self.own_queued.retain(|uid, queued| {
            any_pending
                && snapshot
                    .find(uid)
                    .is_some_and(|i| RowState::of(snapshot, i) == queued.row)
        });
    }
}

fn row_changed(drawn: &Drawn, now: &Drawn, key: Option<char>) -> bool {
    match (&drawn.row, &now.row) {
        (Some(a), Some(b)) => a.changed(b, key),
        (a, b) => a.is_some() != b.is_some(),
    }
}
