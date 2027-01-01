//! Marked tasks (bulk edit design): `Space` and `Ctrl-a` mark, `m` and `#` act on the marks,
//! `Esc` clears them, and every other key that writes a task is refused while there are any.

use std::collections::{BTreeSet, HashMap, HashSet};

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use twydo_core::edit::{BulkChange, Op};
use twydo_core::model::Status;
use twydo_core::model::nameindex::NameIndex;
use twydo_core::model::tags::{check_tag, same_tag, shown};
use twydo_core::views::{Snapshot, View};

use super::{App, ListPicker, ListPickerAction, Mode, Offer, Outcome, Pane, PickerTarget};
use crate::backups::count;
use crate::tagcard::{TagCard, TagCardAction, TagRow};
use crate::write::Request;

/// The keys of the task panes that are not for marked tasks, besides an `Enter` on a card.
const REFUSED: &str = "xXcdtT][}{JK><irADSeFoOa";
const NOT_FOR_MARKED: &str = "not for marked tasks · Esc clear";

/// The marks, by UID in the order they were made, and what is known of UIDs that changed.
#[derive(Debug, Default)]
pub(super) struct Marks {
    uids: Vec<String>,
    /// The UIDs that bulk moves of this session gave tasks, each with those it stands beside:
    /// the old and the new one, as undo and redo go both ways.
    linked: HashMap<String, Vec<String>>,
    /// The tasks the cursor was on when a reload took them away, the first one first, until the
    /// user moves the cursor.
    pub(super) lost: Vec<String>,
    /// The message that says what the next `Ctrl-a` adds.
    offer: Option<String>,
}

impl Marks {
    /// The marks go; what is known of moved tasks stays.
    pub(super) fn clear(&mut self) {
        self.uids.clear();
    }

    fn link(&mut self, a: &str, b: &str) {
        for (from, to) in [(a, b), (b, a)] {
            let known = self.linked.entry(from.to_string()).or_default();
            if from != to && !known.iter().any(|k| k == to) {
                known.push(to.to_string());
            }
        }
    }

    /// The one task `uid` stands for: its own, or else the only one linked to it.
    fn task_of(&self, uid: &str, by_uid: &ByUid<'_>) -> Option<usize> {
        if let Some(at) = by_uid.get(uid) {
            return *at;
        }
        let mut seen = HashSet::from([uid]);
        let mut open = vec![uid];
        let mut found = BTreeSet::new();
        while let Some(from) = open.pop() {
            for to in self.linked.get(from).into_iter().flatten() {
                if !seen.insert(to) {
                    continue;
                }
                if let Some(at) = by_uid.get(to.as_str()) {
                    found.insert((*at)?);
                }
                // Also beyond one that is there: a sync may have brought it back.
                open.push(to);
            }
        }
        found.first().copied().filter(|_| found.len() == 1)
    }
}

/// The task of each UID; `None` for one that cannot be told apart: empty, or in several files.
type ByUid<'a> = HashMap<&'a str, Option<usize>>;

fn by_uid(snap: &Snapshot) -> ByUid<'_> {
    let mut out = ByUid::with_capacity(snap.tasks.len());
    for (i, t) in snap.tasks.iter().enumerate() {
        let only = (!t.uid.is_empty()).then_some(i);
        out.entry(&t.uid)
            .and_modify(|at| *at = None)
            .or_insert(only);
    }
    out
}

fn left_out_text(n: usize) -> String {
    format!("{} left out: UID missing or shared", count(n, "task"))
}

/// The rows as `Ctrl-a` sees them.
#[derive(Debug, Default)]
pub(crate) struct ToMark {
    pub(crate) open: OfKind,
    pub(crate) closed: OfKind,
}

#[derive(Debug, Default)]
pub(crate) struct OfKind {
    /// Tasks that can be marked and are not yet.
    pub(crate) new: Vec<usize>,
    marked: usize,
    /// Tasks that cannot be told apart.
    left_out: usize,
}

/// A marked task as far as `m` and `#` depend on it.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct MarkSeen {
    /// The mark, which stays when the task gets another UID.
    mark: String,
    status: Status,
    place: Place,
    pending: bool,
    /// A queued move of this session is not yet shown on it.
    awaiting_move: Option<BulkChange>,
}

#[derive(Debug, Clone, PartialEq)]
struct Place {
    uid: String,
    list: String,
    parent: Option<String>,
    subtasks: Vec<String>,
}

impl Marks {
    /// Whether a move of this session made one of the UIDs the other.
    fn moved(&self, a: &str, b: &str) -> bool {
        self.linked.get(a).is_some_and(|l| l.iter().any(|u| u == b))
    }

    /// Whether `now` is where our `change` puts the task that was `then`, one of `marked`, with
    /// the family it had.
    fn is_result(
        &self,
        change: &BulkChange,
        marked: &[MarkSeen],
        then: &Place,
        now: &Place,
    ) -> bool {
        match change {
            BulkChange::MoveTo(list) => {
                // A marked parent takes it along; without one it becomes a top-level task.
                let along = |p: &&String| marked.iter().any(|m| m.place.uid == **p);
                let parent = match (then.parent.as_ref().filter(along), &now.parent) {
                    (Some(old), Some(new)) => self.moved(old, new),
                    (old, new) => old.is_none() && new.is_none(),
                };
                now.list == *list
                    && parent
                    && then.subtasks.len() == now.subtasks.len()
                    && (then.subtasks.iter())
                        .all(|old| now.subtasks.iter().any(|new| self.moved(old, new)))
            }
            BulkChange::Under(parent) => {
                now.uid == then.uid
                    && now.parent.as_ref() == Some(parent)
                    && now.subtasks == then.subtasks
            }
            BulkChange::Tags { .. } => false,
        }
    }

    /// Whether the marks `drawn` are still what `now` says of them. Where our own queued move
    /// puts them is no news to the user.
    pub(super) fn same(&self, drawn: &[MarkSeen], now: &[MarkSeen]) -> bool {
        let same = |a: &MarkSeen, b: &MarkSeen| {
            let ours = |m| b.pending && self.is_result(m, drawn, &a.place, &b.place);
            a.mark == b.mark
                && a.status == b.status
                && (a.place == b.place || a.awaiting_move.as_ref().is_some_and(ours))
        };
        drawn.len() == now.len() && drawn.iter().zip(now).all(|(a, b)| same(a, b))
    }
}

/// The first of `texts` that fits in `room` cells, else the numbers alone: `5 · 2 hidden`, `5·2`.
fn numbers_that_fit(mut texts: Vec<String>, n: usize, hidden: &str, room: usize) -> String {
    texts.push(format!("{n}{hidden}"));
    let shortest = format!("{n}{hidden}")
        .replace(" hidden", "")
        .replace(' ', "");
    let mut texts = texts.into_iter();
    texts
        .find(|t| t.chars().count() <= room)
        .unwrap_or(shortest)
}

impl App {
    /// Each marked task there is, once, with its mark, in the order they were marked.
    fn marks_found(&self) -> Vec<(&str, usize)> {
        if self.marks.uids.is_empty() {
            return Vec::new();
        }
        let by_uid = by_uid(&self.snapshot);
        let mut seen = HashSet::new();
        let marks = self.marks.uids.iter();
        marks
            .filter_map(|u| Some((u.as_str(), self.marks.task_of(u, &by_uid)?)))
            .filter(|(_, i)| seen.insert(*i))
            .collect()
    }

    /// The marked tasks, also those without a row.
    pub fn marked(&self) -> Vec<usize> {
        self.marks_found().into_iter().map(|(_, i)| i).collect()
    }

    pub(super) fn has_marks(&self) -> bool {
        !self.marks_found().is_empty()
    }

    /// The marked ones first as the view shows them, then those without a row.
    fn marked_in_order(&self) -> Vec<usize> {
        let marked = self.marked();
        let known: HashSet<usize> = marked.iter().copied().collect();
        let rows = self.visible_rows().into_iter().map(|r| r.task);
        let mut seen = HashSet::new();
        rows.filter(|i| known.contains(i))
            .chain(marked)
            .filter(|i| seen.insert(*i))
            .collect()
    }

    fn marked_uids(&self) -> Vec<String> {
        let marked = self.marked_in_order().into_iter();
        marked.map(|i| self.snapshot.tasks[i].uid.clone()).collect()
    }

    /// `5 marked · 2 hidden`, or nothing; shorter, with the same numbers, where `room` cells do
    /// not take that.
    pub(crate) fn marked_text(&self, room: usize) -> Option<String> {
        let marked = self.marked();
        let (n, hidden) = (marked.len(), self.hidden_text(&marked));
        let full = format!("{n} marked{hidden}");
        (n > 0).then(|| numbers_that_fit(vec![full], n, &hidden, room))
    }

    /// ` · 2 hidden` when some of `marked` have no row.
    fn hidden_text(&self, marked: &[usize]) -> String {
        let rows: HashSet<usize> = self.visible_rows().iter().map(|r| r.task).collect();
        match marked.iter().filter(|i| !rows.contains(i)).count() {
            0 => String::new(),
            n => format!(" · {n} hidden"),
        }
    }

    /// The title of the picker or the card in `room` cells: `Move 3 tasks · 1 hidden`. Its
    /// numbers stay when the words do not fit.
    pub(crate) fn marked_title(&self, before: &str, room: usize) -> String {
        let marked = self.marked();
        let hidden = self.hidden_text(&marked);
        let n = marked.len();
        let titles = vec![
            format!(" {before}{}{hidden} ", count(n, "task")),
            format!(" {before}{n}{hidden} "),
        ];
        numbers_that_fit(titles, n, &hidden, room)
    }

    pub(super) fn marks_seen(&self) -> Vec<MarkSeen> {
        let uid = |i: usize| self.snapshot.tasks[i].uid.clone();
        let found = self.marks_found().into_iter();
        found
            .map(|(mark, i)| {
                let t = &self.snapshot.tasks[i];
                MarkSeen {
                    mark: mark.to_string(),
                    status: t.status,
                    place: Place {
                        uid: t.uid.clone(),
                        list: t.collection.clone(),
                        parent: t.parent.clone(),
                        subtasks: self.snapshot.children(i).iter().map(|&c| uid(c)).collect(),
                    },
                    pending: self.snapshot.is_pending(i),
                    awaiting_move: self.awaits_own_move(&t.uid),
                }
            })
            .collect()
    }

    /// Whether `a` and `b` are UIDs of one task, before and after moves of this session.
    pub(super) fn same_task(&self, a: &str, b: &str) -> bool {
        let by_uid = by_uid(&self.snapshot);
        let task = |uid| self.marks.task_of(uid, &by_uid);
        a == b || task(a).is_some_and(|i| task(b) == Some(i))
    }

    /// A bulk move gave these tasks new UIDs. Its answer may come after a reload that shows
    /// them, and after the app stopped waiting for it.
    pub fn tasks_moved(&mut self, moved: &[(String, String)]) {
        let before = self.marked();
        for (old, new) in moved {
            self.marks.link(old, new);
            // A parent that was open stays so.
            for e in [
                &mut self.expansion,
                &mut self.query.expansion,
                &mut self.filters.expansion,
            ] {
                if e.is_open(old) {
                    e.open(new);
                }
            }
        }
        self.find_lost();
        // Also a picker for the selected task, which the marks now go before.
        let moves = self.picker.as_ref().is_some_and(|p| p.action.moves());
        if moves && self.marked() != before {
            self.picker = None;
            self.message = Some("the marks changed while choosing; press m again".into());
        }
    }

    /// Put the cursor on the task it was on, if a move gave that another UID.
    fn find_lost(&mut self) {
        let by_uid = by_uid(&self.snapshot);
        let marks = &self.marks;
        let moved = marks.lost.iter().filter(|u| marks.linked.contains_key(*u));
        let Some(i) = moved.filter_map(|u| marks.task_of(u, &by_uid)).next() else {
            return;
        };
        self.marks.lost.clear();
        if let Some(at) = self.visible_rows().iter().position(|r| r.task == i) {
            self.cursor = at;
        }
    }

    /// After a reload: `uid`, which the cursor was on, may have gone.
    pub(super) fn follow_lost(&mut self, uid: Option<String>) {
        let gone = uid.filter(|u| self.snapshot.find(u).is_none());
        self.marks.lost.extend(gone);
        self.find_lost();
    }

    /// Marks start again when none of the old ones is in sight.
    fn mark(&mut self, uid: String) {
        if !self.has_marks() {
            self.marks.clear();
        }
        self.marks.uids.push(uid);
    }

    /// `Space`: mark or unmark the selected task and go to the next.
    pub(super) fn toggle_mark(&mut self) {
        let Some(i) = self.selected() else { return };
        let by_uid = by_uid(&self.snapshot);
        let t = &self.snapshot.tasks[i];
        let uid = t.uid.clone();
        if by_uid.get(uid.as_str()) != Some(&Some(i)) {
            let why = match uid.is_empty() {
                true => "it has no UID",
                false => "another file has the same UID",
            };
            self.message = Some(format!("cannot mark \"{}\": {why}", t.summary));
            return;
        }
        let marks = &self.marks;
        let of_it = |u: &String| marks.task_of(u, &by_uid) == Some(i);
        let left: Vec<String> = marks.uids.iter().filter(|u| !of_it(u)).cloned().collect();
        if left.len() < self.marks.uids.len() {
            self.marks.uids = left;
        } else {
            self.mark(uid);
        }
        self.move_cursor(1);
    }

    /// What `Ctrl-a` finds among the rows.
    pub(crate) fn to_mark(&self) -> ToMark {
        let marked: HashSet<usize> = self.marked().into_iter().collect();
        let by_uid = by_uid(&self.snapshot);
        let mut found = ToMark::default();
        for r in self.visible_rows() {
            let t = &self.snapshot.tasks[r.task];
            let of_kind = match t.status {
                Status::Open => &mut found.open,
                _ => &mut found.closed,
            };
            if marked.contains(&r.task) {
                of_kind.marked += 1;
            } else if matches!(by_uid.get(t.uid.as_str()), Some(Some(_))) {
                of_kind.new.push(r.task);
            } else {
                of_kind.left_out += 1;
            }
        }
        found
    }

    /// `Ctrl-a`: mark every open task that has a row, or the closed ones when no open one is
    /// left to mark.
    pub(super) fn mark_all(&mut self) {
        if self.query_wrong() || self.rows_hidden.get() {
            return;
        }
        let ToMark { open, closed } = self.to_mark();
        let (new, left_out) = match open.new.is_empty() {
            false => (open.new, open.left_out),
            true => (closed.new, open.left_out + closed.left_out),
        };
        if !self.has_marks() {
            self.marks.clear();
        }
        let uids = new.iter().map(|&i| self.snapshot.tasks[i].uid.clone());
        self.marks.uids.extend(uids);
        self.marks.offer = self.closed_offer();
        if let Some(offer) = self.marks.offer.clone() {
            self.notice(offer);
        } else if left_out > 0 {
            self.notice(left_out_text(left_out));
        } else if matches!(&self.transient, Some((t, _)) if self.message.as_ref() == Some(t)) {
            // What the press before said of this one.
            self.message = None;
        }
    }

    /// What the next `Ctrl-a` adds, when that is closed tasks.
    fn closed_offer(&self) -> Option<String> {
        let ToMark { open, closed } = self.to_mark();
        let off = self.focus != Pane::Tasks || self.rows_hidden.get();
        if off || !open.new.is_empty() || closed.new.is_empty() {
            return None;
        }
        let first = match open.left_out {
            0 => format!("{} open marked", open.marked),
            n => left_out_text(n),
        };
        Some(format!(
            "{first} · ^a again adds {} closed",
            closed.new.len()
        ))
    }

    /// Whether `text` is what was said of the next `Ctrl-a`.
    pub(crate) fn is_closed_offer(&self, text: &str) -> bool {
        self.marks.offer.as_deref() == Some(text)
    }

    /// Before a frame: take the offer of `Ctrl-a` off the line once it is no longer true.
    pub(crate) fn drop_old_offer(&mut self) {
        if self.marks.offer.is_none() {
            return;
        }
        let shown = self.message == self.marks.offer;
        if shown && self.closed_offer() == self.marks.offer {
            return;
        }
        self.marks.offer = None;
        if shown {
            self.message = None;
        }
    }

    /// `Esc`: whether there were marks in sight to clear.
    pub(super) fn clear_marks(&mut self) -> bool {
        let had = self.has_marks();
        self.marks.clear();
        had
    }

    /// Whether `c` in a task pane is refused because tasks are marked; says so.
    pub(super) fn refused_for_marked(&mut self, c: char) -> bool {
        let refused = REFUSED.contains(c) && self.focus != Pane::Sidebar && self.has_marks();
        if refused {
            self.refuse_for_marked();
        }
        refused
    }

    pub(super) fn refuse_for_marked(&mut self) {
        self.notice(NOT_FOR_MARKED);
    }

    /// `m` on the marked tasks.
    pub(super) fn open_marked_picker(&mut self) {
        let marked = self.marked_in_order();
        let (parents, note) = match self.no_parents(&marked) {
            Some(why) => (Vec::new(), Some(format!("no parents: {why}"))),
            None => (self.parents_for(&marked), None),
        };
        let mut targets = parents;
        for view in self.sidebar_items() {
            let View::List(id) = view else { continue };
            // The list where every one of them would stay as it is.
            let stays = |&i: &usize| {
                let parent = self.snapshot.parent(i);
                self.snapshot.tasks[i].collection == id
                    && match parent {
                        Some(p) => marked.contains(&p),
                        None => self.snapshot.tasks[i].parent.is_none(),
                    }
            };
            if !marked.iter().all(stays) {
                targets.push(PickerTarget::List(id.clone()));
            }
        }
        if targets.is_empty() {
            self.message = Some("no other list to move to".into());
            return;
        }
        self.picker = Some(ListPicker {
            action: ListPickerAction::MoveMarked(self.marked_uids()),
            targets,
            based_on: self.snapshot_based_on.clone(),
            cursor: 0,
            query: String::new(),
            query_caret: Default::default(),
            filtering: false,
            note,
        });
    }

    /// Why `marked` cannot all go under one parent.
    fn no_parents(&self, marked: &[usize]) -> Option<String> {
        let tasks = || marked.iter().map(|&i| &self.snapshot.tasks[i]);
        let lists: BTreeSet<&str> = tasks().map(|t| t.collection.as_str()).collect();
        if lists.len() > 1 {
            return Some(format!("tasks are in {} lists", lists.len()));
        }
        let i = *marked.iter().find(|&&i| !self.can_take_parent(i))?;
        let t = &self.snapshot.tasks[i];
        let why = match t.status {
            _ if t.blocked.is_some() => "is read-only",
            Status::Completed => "is done",
            Status::Cancelled => "is cancelled",
            _ if t.copy_of.is_some() => "is a completed copy",
            _ => "has subtasks",
        };
        Some(format!("\"{}\" {why}", t.summary))
    }

    /// The parents `marked`, all in one list, can go under, by title: not one that all of them
    /// are under.
    fn parents_for(&self, marked: &[usize]) -> Vec<PickerTarget> {
        let Some(&first) = marked.first() else {
            return Vec::new();
        };
        let known: HashSet<usize> = marked.iter().copied().collect();
        let list = &self.snapshot.tasks[first].collection;
        let theirs = self.snapshot.parent(first);
        let shared = theirs.filter(|&p| marked.iter().all(|&i| self.snapshot.parent(i) == Some(p)));
        self.parent_targets(list, |j| !known.contains(&j) && Some(j) != shared)
    }

    /// The write that puts the tasks `uids` at `target`.
    pub(super) fn move_marked(uids: Vec<String>, target: PickerTarget) -> Outcome {
        let change = match target {
            PickerTarget::Parent { uid, .. } => BulkChange::Under(uid),
            PickerTarget::List(to) => BulkChange::MoveTo(to),
        };
        Outcome::Write(Request::Apply(Op::Bulk { uids, change }))
    }

    /// `#` on the marked tasks.
    pub(super) fn open_tag_card(&mut self) {
        self.tag_card = Some(TagCard::default());
        self.mode = Mode::Insert;
    }

    pub(super) fn close_tag_card(&mut self) {
        self.tag_card = None;
        self.mode = Mode::Normal;
    }

    pub(super) fn tag_card_key(&mut self, k: KeyEvent) -> Outcome {
        if k.code == KeyCode::Char('c') && k.modifiers.contains(KeyModifiers::CONTROL) {
            return Outcome::Quit;
        }
        let offer = self.offer.take();
        let Some(card) = self.tag_card.as_mut() else {
            return Outcome::Continue;
        };
        if k.code == KeyCode::Tab
            && !card.discarding
            && offer.is_some_and(|o| card.complete(|text, caret| o.take(text, caret)))
        {
            return Outcome::Continue;
        }
        match card.key(k) {
            TagCardAction::None => {}
            TagCardAction::Cancel => self.close_tag_card(),
            TagCardAction::Save => match self.tag_change() {
                Ok(op) => return Outcome::Write(Request::Apply(op)),
                Err(why) => self.tag_card_says(why),
            },
        }
        Outcome::Continue
    }

    /// Why the card did not save; its text stays.
    pub(super) fn tag_card_says(&mut self, why: String) {
        if let Some(card) = self.tag_card.as_mut() {
            card.error = Some(why);
        }
    }

    /// The write of the card, or why there is none.
    fn tag_change(&self) -> Result<Op, String> {
        let card = self.tag_card.as_ref().ok_or("no card")?;
        let marked = self.marked();
        if marked.is_empty() {
            return Err("no task is marked any more".into());
        }
        let remove = card.remove.names();
        let add: Vec<String> = card
            .add
            .names()
            .iter()
            .map(|n| check_tag(n))
            .collect::<Result<_, _>>()?;
        if add.is_empty() && remove.is_empty() {
            return Err("type a tag to add or remove".into());
        }
        if let Some(both) = add.iter().find(|a| remove.iter().any(|r| same_tag(r, a))) {
            return Err(format!("{} is in both rows", shown(both)));
        }
        for name in &remove {
            let mut with = marked
                .iter()
                .map(|&i| &self.snapshot.tasks[i])
                .filter(|t| t.tags.iter().any(|tag| same_tag(tag, name)))
                .peekable();
            if with.peek().is_none() {
                return Err(format!("no marked task has {}", shown(name)));
            }
            if with.all(|t| t.blocked.is_some()) {
                return Err(format!("only read-only tasks have {}", shown(name)));
            }
        }
        Ok(Op::Bulk {
            uids: self.marked_uids(),
            change: BulkChange::Tags { add, remove },
        })
    }

    /// The tags of the marked tasks, the most used first.
    pub(crate) fn marked_tags(&self) -> NameIndex {
        let marked = self.marked().into_iter();
        NameIndex::tags(marked.map(|i| self.snapshot.tasks[i].tags.as_slice()))
    }

    /// The hint of the card's focused row: Remove offers only what the marked tasks have.
    pub(crate) fn tag_card_hint(
        &self,
        card: &TagCard,
    ) -> (twydo_core::form::NameHint, Option<Offer>) {
        use twydo_core::form::NameHint;
        let draft = card.focused();
        let caret = card.caret().byte(&draft.text);
        let index = match card.focus() {
            TagRow::Add => NameIndex::tags(self.snapshot.tasks.iter().map(|t| t.tags.as_slice())),
            TagRow::Remove => self.marked_tags(),
        };
        let hint = draft.hint(caret, &index);
        let offer = match &hint {
            NameHint::Matches { names, at } if !card.discarding => Some(Offer {
                text: draft.text.clone(),
                caret,
                at: at.clone(),
                with: names[0].clone(),
            }),
            _ => None,
        };
        (hint, offer)
    }
}
