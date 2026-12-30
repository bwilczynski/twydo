//! `gf` and `Ctrl-o`: going to a task in its own list and back. A write that takes its task out
//! of the open view offers the way on the status line; `gf` then goes to that task, by the
//! identity the daemon's answer gives, and otherwise to the selected one.

use std::path::PathBuf;

use chrono::{DateTime, Duration};
use chrono_tz::Tz;
use ratatui::crossterm::event::{KeyCode, KeyEvent};
use twydo_core::edit::{Change, Op};
use twydo_core::format::relative_date;
use twydo_core::views::{Expansion, View, build_view};
use twydo_daemon::protocol::methods::Created;

use super::drawn::VIEW_CHANGED;
use super::{App, MESSAGE_SECS, Mode, OnceNote, Pane, TaskFile};
use crate::lineedit::Caret;
use crate::ui::{list_name, view_name};
use crate::write::Request;

/// The most places `Ctrl-o` can go back to.
const PLACES: usize = 20;
/// Said of a new or moved task that the answer to its write does not name.
const UNKNOWN: &str = "cannot tell which task to follow";

/// What the daemon's answer says beside its message.
#[derive(Debug, Clone, Default)]
pub struct Written {
    /// The task as the write leaves it.
    pub task: Option<Created>,
    /// What the write changed from what was asked.
    pub notices: Vec<String>,
    /// The id of the queued item, when the write waits for a sync.
    pub queued: Option<String>,
    /// Another daemon than the one that did the write answered, so it cannot undo it.
    pub no_undo: bool,
    /// The old and the new UID of each task that a bulk edit moved.
    pub moved: Vec<(String, String)>,
}

/// The write on its way to the daemon.
#[derive(Debug, Clone)]
pub(super) struct Sent {
    op: Op,
    uid: Option<String>,
}

/// A write that went well, until a row shows it.
#[derive(Debug)]
pub(super) struct Awaited {
    sent: Sent,
    task: Created,
    notices: Vec<String>,
    once: Option<OnceNote>,
    queued: Option<String>,
    no_undo: bool,
    /// What the line said of it; another message there ends the waiting.
    said: Option<String>,
    /// Whether the line is free for an offer: not when it warns of something.
    offers: bool,
}

/// The line about a task that a write took out of the open view. It holds while it is the
/// message, until the next key.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Follow {
    pub title: String,
    /// What the write did: `Due tomorrow`, `Added to Inbox`.
    pub what: String,
    /// What moved with it, after `what`: ` with 3 subtasks`.
    pub family: String,
    /// What else there is to say.
    pub notes: String,
    /// Whether `gf` follows it; not while the next new row is open.
    pub follows: bool,
    /// The write waits for a sync.
    pub waits: bool,
    /// `u` would not take it back.
    pub no_undo: bool,
    uid: String,
    path: PathBuf,
    /// The queued item, and the revision its row has to keep until it is written.
    queued: Option<(String, String)>,
    /// Why it cannot be followed any more.
    lost: Option<String>,
    /// A frame can show it. The turn that made it may have waited for the daemon, so its clock
    /// is not the time of that frame.
    drawn: bool,
    /// When it was first seen on the screen.
    seen: Option<DateTime<Tz>>,
    /// On the screen long enough to give way to a refusal.
    read: bool,
}

pub(crate) const FOLLOW: &str = " · gf follow";

impl Follow {
    /// All of it.
    pub fn text(&self) -> String {
        if let Some(lost) = &self.lost {
            return lost.clone();
        }
        let notes = match self.notes.as_str() {
            "" => String::new(),
            notes => format!(" · {notes}"),
        };
        let follow = if self.follows { FOLLOW } else { "" };
        let end = match self.waits {
            true => twydo_daemon::server::sessions::QUEUED,
            false => self.undo(),
        };
        format!(
            "{} · {}{}{notes}{follow}{end}",
            self.title, self.what, self.family
        )
    }

    /// The hint for the key that takes the write back.
    pub(crate) fn undo(&self) -> &'static str {
        if self.no_undo { "" } else { " · u undo" }
    }

    /// Whether it says only that the task cannot be followed any more.
    pub(crate) fn is_lost(&self) -> bool {
        self.lost.is_some()
    }
}

/// What `gf` would follow.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) enum Target {
    #[default]
    None,
    Selected(TaskFile),
    Offered(TaskFile),
}

/// Where `gf` was pressed.
#[derive(Debug)]
pub(super) struct Place {
    view: View,
    focus: Pane,
    /// The query of Search: its text, last good text and source filter.
    query: Option<(String, String, Option<String>)>,
    /// The open parents, where the view has its own.
    expansion: Option<Expansion>,
    search: Option<String>,
    filter_origin: (Option<TaskFile>, usize),
    file: Option<TaskFile>,
    row: usize,
    /// The parent the jump opened, and whether it was marked expanded and collapsed before.
    opened: Option<(String, bool, bool)>,
    /// The list the jump opened.
    to: View,
}

/// The new due, with the words for the days around today in lower case.
fn due_words(app: &App, i: usize) -> String {
    let Some(due) = &app.snapshot.tasks[i].due else {
        return "No due date".into();
    };
    let date = relative_date(due, app.now);
    let near = ["Today", "Tomorrow", "Yesterday"];
    match near.iter().find_map(|w| Some((w, date.strip_prefix(w)?))) {
        Some((word, time)) => format!("Due {}{time}", word.to_lowercase()),
        None => format!("Due {date}"),
    }
}

impl App {
    /// Remember the write `req` that a key asked for.
    pub(super) fn note_sent(&mut self, req: &Request) {
        self.sent = match req {
            Request::Apply(op) => Some(Sent {
                uid: match op {
                    Op::Edit { uid, .. }
                    | Op::Save { uid, .. }
                    | Op::Move { uid, .. }
                    | Op::Reparent { uid, .. }
                    | Op::Reopen { uid } => Some(uid.clone()),
                    _ => None,
                },
                op: op.clone(),
            }),
            _ => None,
        };
    }

    /// `sent` went well and its message is on the line: put the cursor on the task, or offer to
    /// follow it, once a row shows the write.
    pub(super) fn await_row(
        &mut self,
        sent: Sent,
        written: Written,
        once: Option<OnceNote>,
        offers: bool,
    ) {
        let creates = matches!(sent.op, Op::Create(_) | Op::CreateAt { .. });
        if !creates && sent.uid.is_none() {
            return;
        }
        let Some(task) = written.task else {
            let moves = matches!(sent.op, Op::Move { .. } | Op::Save { to: Some(_), .. });
            if (creates || moves)
                && offers
                && let Some(said) = &self.message
            {
                self.notice(format!("{said} · {UNKNOWN}"));
            }
            return;
        };
        self.awaited = Some(Awaited {
            sent,
            task,
            notices: written.notices,
            once,
            queued: written.queued,
            no_undo: written.no_undo,
            said: self.message.clone(),
            offers,
        });
        self.settle_awaited();
    }

    /// The row that shows the awaited write: the only one with its UID, in its revision.
    fn awaited_row(&self, task: &Created) -> Option<usize> {
        let i = self.only_task(&task.uid)?;
        (self.snapshot.rev(i) == Some(task.rev.as_str())).then_some(i)
    }

    fn only_task(&self, uid: &str) -> Option<usize> {
        let mut with =
            (0..self.snapshot.tasks.len()).filter(|&i| self.snapshot.tasks[i].uid == uid);
        with.next().filter(|_| with.next().is_none())
    }

    /// After an answer or a reload: act on the awaited write if a row shows it by now.
    pub(super) fn settle_awaited(&mut self) {
        let Some(w) = self.awaited.take() else { return };
        if self.message != w.said {
            return;
        }
        let Some(i) = self.awaited_row(&w.task) else {
            self.awaited = Some(w);
            return;
        };
        let shown = self.visible_rows().iter().position(|r| r.task == i);
        let same = w.sent.uid.as_ref() == Some(&w.task.uid);
        if let Some(at) = shown {
            // An edit keeps the cursor by itself; a new UID needs this.
            if !same {
                self.cursor = at;
            }
        } else if w.offers {
            let follow = self.offer_of(&w, i);
            if follow.follows {
                self.message = Some(follow.text());
                self.transient = None;
            } else {
                self.notice(follow.text());
            }
            self.follow = Some(follow);
        }
        self.move_chain(&w.task.uid);
    }

    fn offer_of(&self, w: &Awaited, i: usize) -> Follow {
        let t = &self.snapshot.tasks[i];
        let list = || list_name(&self.snapshot, &t.collection);
        let mut family = String::new();
        let what = match &w.sent.op {
            Op::Create(_) | Op::CreateAt { .. } => format!("Added to {}", list()),
            Op::Move { .. } | Op::Save { to: Some(_), .. } => {
                family = match self.snapshot.children(i).len() {
                    0 => String::new(),
                    1 => " with 1 subtask".into(),
                    n => format!(" with {n} subtasks"),
                };
                format!("Moved to {}", list())
            }
            Op::Reparent { .. } => match self.snapshot.parent(i) {
                Some(p) => format!("Under {}", self.snapshot.tasks[p].summary),
                None => "Now a top-level task".into(),
            },
            Op::Edit { changes, .. } | Op::Save { changes, .. }
                if changes
                    .iter()
                    .any(|c| matches!(c, Change::Due(_) | Change::DueOnce(_))) =>
            {
                due_words(self, i)
            }
            Op::Reopen { .. } => "Reopened".into(),
            _ => "Saved".into(),
        };
        let once = w.once.clone().and_then(|n| self.once_text(n));
        let notes: Vec<String> = once.into_iter().chain(w.notices.iter().cloned()).collect();
        Follow {
            title: t.summary.clone(),
            what,
            family,
            notes: notes.join("; "),
            follows: self.new_row.is_none(),
            waits: w.queued.is_some(),
            no_undo: w.no_undo,
            uid: t.uid.clone(),
            path: t.path.clone(),
            queued: w.queued.clone().map(|id| (id, w.task.rev.clone())),
            ..Follow::default()
        }
    }

    /// The line about a followed task, while it is the message.
    pub fn follow_line(&self) -> Option<&Follow> {
        let follow = self.follow.as_ref()?;
        (self.message.as_ref() == Some(&follow.text())).then_some(follow)
    }

    /// The offer that `gf` takes: on the screen, not only on its way there.
    fn offered(&self) -> Option<&Follow> {
        self.follow_line()
            .filter(|f| f.follows && crate::ui::offer_visible(self, f))
    }

    /// After a reload: whether the offered task is still there, as the write left it.
    pub(super) fn recheck_follow(&mut self) {
        if self.follow_line().is_none() {
            self.follow = None;
            return;
        }
        let Some(mut follow) = self.follow.take() else {
            return;
        };
        let mut tasks = self.snapshot.tasks.iter();
        let at = tasks.position(|t| t.uid == follow.uid && t.path == follow.path);
        let same = self.snapshot.tasks.iter().filter(|t| t.uid == follow.uid);
        let twins = same.count();
        if follow.lost.is_none() {
            let title = &follow.title;
            follow.lost = match at {
                None if twins > 1 => Some(format!("cannot tell which \"{title}\" to follow")),
                None => Some(format!("\"{title}\" is no longer there")),
                Some(i) if !self.snapshot.is_pending(i) => {
                    let written = follow.queued.take().map(|(_, rev)| rev);
                    let as_written = |rev| self.snapshot.rev(i) == Some(rev);
                    (!written.as_deref().is_none_or(as_written))
                        .then(|| format!("\"{title}\" changed meanwhile"))
                }
                Some(_) => None,
            };
        }
        self.message = Some(follow.text());
        self.follow = Some(follow);
    }

    /// The queued writes `ids` were refused: nothing said or awaited of them holds.
    pub fn writes_refused(&mut self, ids: &[&str]) {
        let is = |id: &String| ids.contains(&id.as_str());
        if self
            .awaited
            .as_ref()
            .and_then(|w| w.queued.as_ref())
            .is_some_and(is)
        {
            self.awaited = None;
        }
        let of_offer = |f: &Follow| f.queued.as_ref().is_some_and(|(id, _)| is(id));
        if self.follow_line().is_some_and(of_offer) {
            self.end_follow();
        }
    }

    /// Whether the line of a followed task holds back a refusal of another write. Once it has
    /// been read, or when there is no room for it, it goes.
    pub fn holds_refusals(&mut self) -> bool {
        let visible = self.follow_visible();
        let line = self.follow_line().filter(|f| f.follows);
        match line.map(|f| f.read || f.lost.is_some() || !visible) {
            Some(true) => {
                self.end_follow();
                false
            }
            Some(false) => true,
            None => false,
        }
    }

    /// Count how long the line of a followed task has been on the screen.
    pub(super) fn time_follow(&mut self, now: DateTime<Tz>) {
        let visible = self.follow_visible();
        if let Some(f) = &mut self.follow {
            f.seen = f.seen.or(Some(now)).filter(|_| visible && f.drawn);
            f.drawn = visible;
            f.read |= f
                .seen
                .is_some_and(|since| now - since >= Duration::seconds(MESSAGE_SECS));
        }
    }

    /// Whether the screen has the line about a followed task.
    pub(super) fn follow_visible(&self) -> bool {
        self.follow_line()
            .is_some_and(|f| crate::ui::offer_visible(self, f))
    }

    /// No row is awaited any more: another message has the line, if only for a moment.
    pub fn stop_awaiting(&mut self) {
        self.awaited = None;
    }

    /// The message has been on the line for its time. After the awaited write's own the row may
    /// still come; another one has ended the wait.
    pub(super) fn said_long_enough(&mut self) {
        self.awaited = self.awaited.take().filter(|w| w.said == self.message);
        if let Some(w) = &mut self.awaited {
            w.said = None;
        }
    }

    /// The user opened or closed the parent `uid`: the way back leaves it so.
    pub(super) fn keep_toggled(&mut self, uid: &str) {
        for place in &mut self.places {
            if place.opened.as_ref().is_some_and(|(p, ..)| p == uid) {
                place.opened = None;
            }
        }
    }

    /// Whether the line offers to follow a task.
    pub fn offers_follow(&self) -> bool {
        self.follow_line().is_some_and(|f| f.follows)
    }

    /// Take the offer away with its line; `true` when there was one. Without an offer the line
    /// goes like any other message.
    fn end_follow(&mut self) -> bool {
        let there = self.offers_follow();
        if !there && self.follow_line().is_some() {
            return false;
        }
        if there {
            self.message = None;
        }
        self.follow = None;
        there
    }

    pub(super) fn follow_target(&self) -> Target {
        if let Some(f) = self.offered() {
            return Target::Offered((f.uid.clone(), f.path.clone()));
        }
        match self.selected().map(|i| &self.snapshot.tasks[i]) {
            Some(t) => Target::Selected((t.uid.clone(), t.path.clone())),
            None => Target::None,
        }
    }

    /// What the first `g` was pressed on, and the message then, when the frame before it showed
    /// something else than there is now.
    pub(super) fn bind_g(&mut self, shown: Target, said: Option<String>) {
        if self.pending == Some('g') {
            (self.g_target, self.g_said) = (shown, said);
        }
    }

    /// What every key does to the offer, before it does anything else. `true` when that was all.
    pub(super) fn key_on_follow(&mut self, k: KeyEvent) -> bool {
        let panes = self.panes_have_keys();
        let g = panes && k.code == KeyCode::Char('g') && k.modifiers.is_empty();
        if g && self.pending != Some('g') {
            (self.g_target, self.g_said) = (self.follow_target(), self.message.clone());
            return false;
        }
        if panes
            && self.pending == Some('g')
            && k.code == KeyCode::Char('f')
            && k.modifiers.is_empty()
        {
            self.pending = None;
            self.follow_key();
            return true;
        }
        let seen = self.follow_visible();
        if self.end_follow() && seen && k.code == KeyCode::Esc && panes {
            self.pending = None;
            return true;
        }
        false
    }

    /// The second key of `gf`.
    fn follow_key(&mut self) {
        let bound = std::mem::take(&mut self.g_target);
        if self.focus == Pane::Sidebar {
            self.end_follow();
            self.message = Some("gf works in Tasks and Details".into());
            return;
        }
        if bound != self.follow_target() {
            self.end_follow();
            // What came between the keys may be said only once, so it stays.
            let new = self
                .message
                .take()
                .filter(|m| Some(m) != self.g_said.as_ref());
            self.message = Some(match new {
                Some(new) => format!("{new} · {VIEW_CHANGED}"),
                None => VIEW_CHANGED.into(),
            });
            return;
        }
        let (uid, path) = match bound {
            Target::None => {
                self.message = Some("no task to follow".into());
                return;
            }
            // It keeps saying so, rather than follow the selected task.
            Target::Offered(_) if self.follow.as_ref().is_some_and(|f| f.lost.is_some()) => return,
            Target::Offered(file) | Target::Selected(file) => file,
        };
        let mut tasks = self.snapshot.tasks.iter();
        let Some(i) = tasks.position(|t| t.uid == uid && t.path == path) else {
            return;
        };
        self.end_follow();
        self.jump_to(i);
    }

    /// Open the list of task `i` with the cursor on it, and remember the way back.
    fn jump_to(&mut self, i: usize) {
        let t = &self.snapshot.tasks[i];
        let to = View::List(t.collection.clone());
        let list = list_name(&self.snapshot, &t.collection);
        if self.view == to && self.active_filter().is_none() && self.selected() == Some(i) {
            self.notice(format!("already in {list}"));
            return;
        }
        let mut expansion = self.expansion.clone();
        let closed = self
            .snapshot
            .parent(i)
            .filter(|&p| !expansion.is_open(&self.snapshot, &to, p));
        let opened = closed.map(|p| {
            let uid = self.snapshot.tasks[p].uid.clone();
            let before = (
                expansion.expanded.contains(&uid),
                expansion.collapsed.contains(&uid),
            );
            expansion.open(&uid);
            (uid, before.0, before.1)
        });
        let groups = build_view(&self.snapshot, &to, self.now, &expansion).groups;
        let mut rows = groups.iter().flat_map(|(_, rows)| rows);
        let Some(at) = rows.position(|r| r.task == i) else {
            self.message = Some(format!(
                "{list} does not show \"{}\": lists show tasks closed in the last 30 days",
                t.summary
            ));
            return;
        };
        let place = self.place(to.clone(), opened);
        let back = view_name(&self.snapshot, &place.view);
        self.places.push(place);
        if self.places.len() > PLACES {
            self.places.remove(0);
        }
        self.open(to);
        self.search = None;
        self.expansion = expansion;
        self.focus = Pane::Tasks;
        self.cursor = at;
        self.notice(format!("Ctrl-o back to {back}"));
    }

    fn place(&self, to: View, opened: Option<(String, bool, bool)>) -> Place {
        let q = &self.query;
        Place {
            focus: self.focus,
            query: (self.view == View::Search)
                .then(|| (q.text.clone(), q.good.clone(), q.filter.clone())),
            expansion: matches!(self.view, View::Search | View::Filter(_))
                .then(|| self.expansion().clone()),
            search: self.search.clone(),
            filter_origin: self.filter_origin.clone(),
            file: self.selected_file(),
            row: self.cursor,
            view: self.view.clone(),
            opened,
            to,
        }
    }

    /// Whether the open view is the one the last `gf` went to.
    pub fn can_go_back(&self) -> bool {
        self.places.last().is_some_and(|p| p.to == self.view)
    }

    /// `Ctrl-o`: back to where the last `gf` was pressed.
    pub(super) fn go_back(&mut self) {
        let Some(place) = self.places.pop() else {
            self.message = Some("nothing to go back to".into());
            return;
        };
        let here = self.selected_file();
        if let Some((uid, expanded, collapsed)) = place.opened {
            let e = &mut self.expansion;
            // Not when the user has closed it since.
            if e.expanded.contains(&uid) && !e.collapsed.contains(&uid) {
                if !expanded {
                    e.expanded.remove(&uid);
                }
                if collapsed {
                    e.collapsed.insert(uid);
                }
            }
        }
        let gone = match &place.view {
            View::List(id) if !self.snapshot.collections.iter().any(|c| c.id == *id) => "list",
            View::Filter(name) if self.filter(name).is_none() => "filter",
            _ => "",
        };
        if !gone.is_empty() {
            self.restore_file(here);
            self.message = Some(format!("the {gone} is no longer there"));
            return;
        }
        self.message = None;
        self.open(place.view);
        if let Some((text, good, filter)) = place.query {
            self.query.text = text;
            self.query.good = good;
            self.query.filter = filter;
            self.query.caret = Caret::End;
            self.run_query();
        }
        if let Some(expansion) = place.expansion {
            *self.expansion_mut() = expansion;
        }
        self.search = place.search;
        self.filter_origin = place.filter_origin;
        self.focus = match place.focus {
            Pane::Details if !self.details_visible() => Pane::Tasks,
            pane => pane,
        };
        self.cursor = place.row;
        // Another file with the UID is not the task that was selected.
        let file = place.file.filter(|(uid, path)| {
            let mut tasks = self.snapshot.tasks.iter();
            tasks.any(|t| t.uid == *uid && t.path == *path) || self.only_task(uid).is_some()
        });
        self.restore_file(file);
        if self.query_wrong() && self.mode == Mode::Normal {
            self.enter_query_line();
        }
    }
}
