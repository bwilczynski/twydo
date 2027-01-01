//! What an operation would change on a new-format vdir.
//!
//! One function, [`effects`], decides it for the gate and for the planner, so a check and a
//! plan cannot disagree. It reads only the snapshot and the operation instant; it writes
//! nothing. Family membership is read from the original `RELATED-TO` links in each file, not
//! from `Task.parent`, which `classify` repairs for display.

use std::collections::{BTreeMap, BTreeSet};

use chrono::{DateTime, Utc};

use crate::admission::Blocked;
use crate::edit::{Change, NewTask, Op, Placement, own as edit};
use crate::ical::Calendar;
use crate::ical::value::Resolved;
use crate::model::Status;
#[cfg(test)]
use crate::model::own::{master_todo, parent_links};
use crate::recur;
use crate::views::{FamilyFacts, Snapshot, Source, compare_items};

const SUBTASK_OF_SUBTASK: &str = "subtasks cannot have subtasks";
const PARENT_BECOMES_SUBTASK: &str = "a task with subtasks cannot become a subtask";
const SAME_LIST_AS_PARENT: &str = "a subtask must be in its parent's list";
const SIBLINGS_ONLY: &str = "can only reorder among siblings";
const TOP_LEVEL_ALREADY: &str = "a top-level task cannot be outdented";
const OUTDENT_STAYS: &str = "outdenting keeps a task in its list; move it to change lists";
const COPY_TAKES_NONE: &str = "a completed copy takes no subtasks";
pub(super) const UNCLEAR_FAMILY: &str =
    "the subtasks shown here do not match the task files (a third level, or an unclear parent)";
pub(super) const RANK_OVERFLOW: &str = "no room to number another subtask";

/// What an operation acts on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Subject {
    Existing(usize),
    /// A task that does not exist yet; a create in an empty list has no parent index.
    New {
        collection: String,
        parent: Option<usize>,
    },
}

/// The part a resource plays in an operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Target,
    OpenSub,
    CompletedSub,
    /// Completed with an `RRULE`: a series that ended in place.
    ExhaustedSub,
    CancelledSub,
    Copy,
    /// A sibling whose rank is rewritten.
    Sibling,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Member {
    pub idx: usize,
    pub role: Role,
}

/// Where a family head that does not exist yet comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Slot {
    Created,
    Copy,
    /// The moved task, named by its UID before the move.
    Moved(String),
}

/// A family head whose membership must not change before commit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Head {
    Existing {
        uid: String,
        members: BTreeSet<String>,
    },
    /// Not there yet: the planner allocates its UID once and binds it.
    Allocated { slot: Slot, collection: String },
}

/// How completing or cancelling the target ends, decided once from its rule, its repeat basis and the
/// operation instant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Completion {
    /// A copy is written and the live task moves to its next occurrence.
    Advances,
    /// The series ends: the task is completed where it is, keeping its rule.
    EndsInPlace,
    /// The task does not repeat.
    OneTime,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Effects {
    pub target: Subject,
    /// Every resource whose bytes or history the operation writes.
    pub changed: Vec<Member>,
    /// Unchanged resources whose state decided admission or a value.
    pub holds: Vec<usize>,
    pub heads: Vec<Head>,
    /// The originals a clone is made from, the target first, then its subtasks in the order
    /// they get. They must be unchanged when the clone is written, but not for its undo.
    pub cloned: Vec<Member>,
    /// The original's other subtasks, the history among them: what they are decided which
    /// ones are cloned, so they too must be unchanged when the clone is written.
    pub passed_over: Vec<usize>,
    /// The original's family, whose membership must not change before the clone is written.
    pub cloned_head: Option<Head>,
    /// The subtasks that closing or reopening their parent passes over because of their state. They may
    /// change otherwise, but must still be passed over when it is written.
    pub bystanders: Vec<usize>,
    /// Set when a task is completed or cancelled only.
    pub completion: Option<Completion>,
    /// The rank a task being created takes; none for a top-level one.
    pub new_rank: Option<i64>,
    /// The rank each existing member of `changed` is rewritten with, by index.
    pub ranks: Vec<(usize, i64)>,
}

/// The family facts of task `i`: its open direct subtasks (those completing it completes)
/// and whether a subtask can be added under it. Read from the files' parent links.
pub fn family_facts(snap: &Snapshot, i: usize) -> FamilyFacts {
    let cx = Cx {
        snap,
        now: DateTime::<Utc>::MIN_UTC,
        notes: Default::default(),
    };
    // The completion planner's own decision: a subtask completes alone (and one whose links
    // cannot be read is refused), so it promises no subtasks.
    let open = if cx.is_subtask(i).unwrap_or(true) {
        0
    } else {
        cx.members(i).map_or(0, |m| {
            m.into_iter()
                .filter(|&j| cx.role(j) == Role::OpenSub)
                .count()
        })
    };
    let t = cx.task(i);
    let addable =
        t.blocked.is_none() && t.copy_of.is_none() && cx.links(i).is_ok_and(|l| l.is_empty());
    FamilyFacts {
        open_subtasks: u32::try_from(open).unwrap_or(u32::MAX),
        addable,
    }
}

/// How many subtasks cloning the task `uid` makes; 0 when it is refused.
pub fn cloned_subtasks(snap: &Snapshot, uid: &str) -> usize {
    let cx = Cx {
        snap,
        now: DateTime::<Utc>::MIN_UTC,
        notes: Default::default(),
    };
    cx.clone_task(uid)
        .map_or(0, |e| e.cloned.len().saturating_sub(1))
}

/// Whether cancelling the task `uid` at `now` skips an occurrence: the task goes on repeating.
pub fn skips(snap: &Snapshot, uid: &str, now: DateTime<Utc>) -> bool {
    let cx = Cx {
        snap,
        now,
        notes: Default::default(),
    };
    snap.find(uid)
        .is_some_and(|i| cx.completion(i) == Ok(Completion::Advances))
}

/// What `op` would change, or why it is refused. `now` is the operation instant: a queued
/// operation passes the instant it was planned at.
pub fn effects(snap: &Snapshot, op: &Op, now: DateTime<Utc>) -> Result<Effects, Blocked> {
    effects_with_notices(snap, op, now).map(|(e, _)| e)
}

/// [`effects`], with the notices the editor would give: what it would write differently from
/// what was asked (a start time dropped, a start converted), worded as a submit reports them.
pub fn effects_with_notices(
    snap: &Snapshot,
    op: &Op,
    now: DateTime<Utc>,
) -> Result<(Effects, Vec<String>), Blocked> {
    let cx = Cx {
        snap,
        now,
        notes: Default::default(),
    };
    let e = plan_effects(&cx, op)?;
    Ok((e, cx.notes.into_inner()))
}

fn plan_effects(cx: &Cx<'_>, op: &Op) -> Result<Effects, Blocked> {
    match op {
        Op::Create(t) => cx.create(t),
        Op::CreateAt {
            task,
            anchor,
            placement,
        } => cx.insert_or_reorder(None, Some(task), anchor, *placement),
        Op::Reorder {
            uid,
            anchor,
            placement,
        } => cx.insert_or_reorder(Some(uid), None, anchor, *placement),
        Op::Edit { uid, changes } => {
            let i = cx.ready(uid)?;
            cx.dry_edit(i, changes)?;
            Ok(cx.only(i))
        }
        Op::Complete { uid } | Op::CompleteCancelRest { uid } => {
            cx.close(uid, "only an open task can be completed")
        }
        Op::Cancel { uid } => cx.close(uid, "only an open task can be cancelled"),
        Op::Reopen { uid } => cx.reopen(uid),
        Op::Clone { uid } => cx.clone_task(uid),
        Op::Delete { uid } => cx.delete(uid),
        Op::Move { uid, to } => {
            let i = cx.ready(uid)?;
            cx.relocate(i, to)
        }
        Op::Reparent {
            uid,
            collection,
            parent,
        } => cx.reparent(uid, collection, parent.as_deref()),
        Op::Bulk { uids, change } => super::bulk::effects(cx, uids, change),
        Op::Save { uid, changes, to } => {
            let i = cx.ready(uid)?;
            cx.dry_edit(i, changes)?;
            match to {
                Some(to) => cx.relocate(i, to),
                None => Ok(cx.only(i)),
            }
        }
    }
}

pub(crate) struct Cx<'a> {
    pub(super) snap: &'a Snapshot,
    now: DateTime<Utc>,
    /// What the editor's dry runs would write differently from what was asked.
    notes: std::cell::RefCell<Vec<String>>,
}

pub(super) fn refuse<T>(why: impl Into<String>) -> Result<T, Blocked> {
    Err(Blocked(why.into()))
}

fn contains(bytes: &[u8], needle: &[u8]) -> bool {
    !needle.is_empty() && bytes.windows(needle.len()).any(|w| w == needle)
}

/// Whether `bytes` could name `needle`: a content line may be folded anywhere, so a value
/// split across a line break is matched after the folds are removed.
fn mentions(bytes: &[u8], needle: &str) -> bool {
    let n = needle.as_bytes();
    if contains(bytes, n) {
        return true;
    }
    if !bytes
        .windows(2)
        .any(|w| w[0] == b'\n' && (w[1] == b' ' || w[1] == b'\t'))
    {
        return false;
    }
    let mut flat = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let rest = &bytes[i..];
        let skip = if rest.starts_with(b"\r\n ") || rest.starts_with(b"\r\n\t") {
            3
        } else if rest.starts_with(b"\n ") || rest.starts_with(b"\n\t") {
            2
        } else {
            0
        };
        if skip > 0 {
            i += skip;
        } else {
            flat.push(bytes[i]);
            i += 1;
        }
    }
    contains(&flat, n)
}

impl<'a> Cx<'a> {
    pub(crate) fn new(snap: &'a Snapshot, now: DateTime<Utc>) -> Cx<'a> {
        Cx {
            snap,
            now,
            notes: Default::default(),
        }
    }

    pub(super) fn task(&self, i: usize) -> &crate::model::Task {
        &self.snap.tasks[i]
    }

    fn find(&self, uid: &str) -> Result<usize, Blocked> {
        match self.snap.find(uid) {
            Some(i) => Ok(i),
            None => refuse("task not found"),
        }
    }

    /// The task with `uid`, if the new format lets Twydo write it (design section 10).
    fn ready(&self, uid: &str) -> Result<usize, Blocked> {
        let i = self.find(uid)?;
        match &self.task(i).blocked {
            Some(why) => refuse(why.clone()),
            None => Ok(i),
        }
    }

    /// The parent links of task `i` as its file says.
    pub(super) fn links(&self, i: usize) -> Result<Vec<String>, Blocked> {
        match &self.snap.links().sources[i] {
            Source::Links(l) => Ok(l.clone()),
            Source::Absent | Source::Unparseable => refuse("unreadable"),
        }
    }

    fn is_subtask(&self, i: usize) -> Result<bool, Blocked> {
        Ok(!self.links(i)?.is_empty())
    }

    /// The tasks whose files link to task `i` as their parent. A file in the same list that
    /// cannot be read might be a member, so it blocks.
    ///
    /// Candidates are the tasks the index lists under this UID plus the ones it cannot vouch
    /// for (`unsure`), taken in task order. Only an unsure task's bytes are searched for the
    /// UID; every other task names it exactly when its parsed links do.
    pub(super) fn members(&self, i: usize) -> Result<Vec<usize>, Blocked> {
        let uid = &self.task(i).uid;
        let list = &self.task(i).collection;
        let index = self.snap.links();
        let linked: &[usize] = index.by_parent.get(uid).map_or(&[], Vec::as_slice);
        let mut out = Vec::new();
        let (mut a, mut b) = (0, 0);
        while a < linked.len() || b < index.unsure.len() {
            let j = match (linked.get(a), index.unsure.get(b)) {
                (Some(&x), Some(&y)) if y < x => {
                    b += 1;
                    y
                }
                (Some(&x), Some(&y)) if y == x => {
                    a += 1;
                    b += 1;
                    x
                }
                (Some(&x), _) => {
                    a += 1;
                    x
                }
                (None, Some(&y)) => {
                    b += 1;
                    y
                }
                (None, None) => break,
            };
            if j == i {
                continue;
            }
            let t = self.task(j);
            let same = t.collection == *list;
            let Some(bytes) = self.snap.source(&t.path) else {
                if same {
                    return refuse("unreadable");
                }
                continue;
            };
            let member = linked.binary_search(&j).is_ok();
            let named = member || (index.unsure.binary_search(&j).is_ok() && mentions(bytes, uid));
            if !named {
                if same && t.blocked.as_deref() == Some("unreadable") {
                    return refuse("a task in this list cannot be read");
                }
                continue;
            }
            match &index.sources[j] {
                Source::Links(_) => {
                    if member {
                        out.push(j);
                    }
                }
                _ if same => return refuse("unreadable"),
                _ => {}
            }
        }
        Ok(out)
    }

    fn role(&self, j: usize) -> Role {
        let t = self.task(j);
        if t.copy_of.is_some() {
            Role::Copy
        } else {
            match t.status {
                Status::Cancelled => Role::CancelledSub,
                Status::Open => Role::OpenSub,
                Status::Completed if t.rrule.is_some() => Role::ExhaustedSub,
                Status::Completed => Role::CompletedSub,
            }
        }
    }

    /// The members that take part in ranking: all but copies.
    pub(super) fn live(&self, members: &[usize]) -> Vec<usize> {
        members
            .iter()
            .copied()
            .filter(|&j| self.role(j) != Role::Copy)
            .collect()
    }

    fn head(&self, i: usize) -> Result<Head, Blocked> {
        let members = self
            .members(i)?
            .into_iter()
            .map(|j| self.task(j).uid.clone())
            .collect();
        Ok(Head::Existing {
            uid: self.task(i).uid.clone(),
            members,
        })
    }

    /// The head `i` hangs from, if it is a subtask whose parent can be found.
    fn parent_of(&self, i: usize) -> Result<Option<usize>, Blocked> {
        Ok(self.links(i)?.first().and_then(|p| self.snap.find(p)))
    }

    pub(super) fn only(&self, i: usize) -> Effects {
        Effects {
            target: Subject::Existing(i),
            changed: vec![Member {
                idx: i,
                role: Role::Target,
            }],
            holds: Vec::new(),
            heads: Vec::new(),
            cloned: Vec::new(),
            passed_over: Vec::new(),
            bystanders: Vec::new(),
            cloned_head: None,
            completion: None,
            new_rank: None,
            ranks: Vec::new(),
        }
    }

    pub(super) fn dry_edit(&self, i: usize, changes: &[Change]) -> Result<(), Blocked> {
        if changes.is_empty() {
            return Ok(());
        }
        let Some(mut cal) = self
            .snap
            .source(&self.task(i).path)
            .and_then(|b| crate::ical::parse(b).ok())
        else {
            return refuse("unreadable");
        };
        let notes = edit_dry_run(&mut cal, changes, self.now, self.snap.tz())?;
        self.notes.borrow_mut().extend(notes);
        Ok(())
    }

    /// The rank a new subtask of `members`' parent takes, and the sibling that sets it.
    pub(super) fn next_rank(&self, members: &[usize]) -> Result<(i64, Option<usize>), Blocked> {
        // A subtask without a number is shown as if it had 0. Copies count, since they are shown
        // at the number they had; a live sibling with the same one goes first.
        let top = members
            .iter()
            .map(|&j| (self.task(j).order.unwrap_or(0), j))
            .max_by_key(|&(o, j)| (o, self.role(j) != Role::Copy));
        match top {
            None => Ok((1, None)),
            Some((o, j)) => match o.checked_add(1) {
                Some(n) => Ok((n, self.task(j).order.is_some().then_some(j))),
                None => refuse(RANK_OVERFLOW),
            },
        }
    }

    /// The parent of a new or indented task, checked: it must be a top-level task of `list`.
    pub(super) fn open_parent(&self, uid: &str, list: &str) -> Result<usize, Blocked> {
        let p = match self.snap.find(uid) {
            Some(p) => p,
            None => return refuse("parent not found"),
        };
        if let Some(why) = &self.task(p).blocked {
            return refuse(why.clone());
        }
        if self.task(p).copy_of.is_some() {
            return refuse(COPY_TAKES_NONE);
        }
        if self.is_subtask(p)? {
            return refuse(SUBTASK_OF_SUBTASK);
        }
        if self.task(p).collection != list {
            return refuse(SAME_LIST_AS_PARENT);
        }
        Ok(p)
    }

    fn dry_create(&self, t: &NewTask, order: Option<i64>) -> Result<(), Blocked> {
        let (_, notes) = edit::new_task(t, "pending", order, self.now, self.snap.tz())
            .map_err(|e| Blocked(e.to_string()))?;
        self.notes
            .borrow_mut()
            .extend(notes.iter().map(ToString::to_string));
        Ok(())
    }

    fn create(&self, t: &NewTask) -> Result<Effects, Blocked> {
        if !self.snap.collections.iter().any(|c| c.id == t.collection) {
            return refuse("no such list");
        }
        let created = Head::Allocated {
            slot: Slot::Created,
            collection: t.collection.clone(),
        };
        let Some(puid) = &t.parent else {
            self.dry_create(t, None)?;
            return Ok(Effects {
                target: Subject::New {
                    collection: t.collection.clone(),
                    parent: None,
                },
                changed: Vec::new(),
                holds: Vec::new(),
                heads: vec![created],
                cloned: Vec::new(),
                passed_over: Vec::new(),
                bystanders: Vec::new(),
                cloned_head: None,
                completion: None,
                new_rank: None,
                ranks: Vec::new(),
            });
        };
        let p = self.open_parent(puid, &t.collection)?;
        let members = self.members(p)?;
        let (rank, _) = self.next_rank(&members)?;
        self.dry_create(t, Some(rank))?;
        // Every live sibling is held: a sync that ranks one of them must not leave a
        // duplicate rank behind a queued create.
        let mut holds = vec![p];
        holds.extend(self.live(&members));
        Ok(Effects {
            target: Subject::New {
                collection: t.collection.clone(),
                parent: Some(p),
            },
            changed: Vec::new(),
            holds,
            heads: vec![self.head(p)?, created],
            cloned: Vec::new(),
            passed_over: Vec::new(),
            bystanders: Vec::new(),
            cloned_head: None,
            completion: None,
            new_rank: Some(rank),
            ranks: Vec::new(),
        })
    }

    /// `CreateAt` (`new`) and `Reorder` (`moving`): the live siblings of the anchor are
    /// numbered 1..n in display order with the task in its new place.
    fn insert_or_reorder(
        &self,
        moving: Option<&String>,
        new: Option<&NewTask>,
        anchor: &str,
        placement: Placement,
    ) -> Result<Effects, Blocked> {
        let moving = moving.map(|u| self.ready(u)).transpose()?;
        let a = self.ready(anchor)?;
        let Some(link) = self.links(a)?.into_iter().next() else {
            return refuse(SIBLINGS_ONLY);
        };
        let p = self.find(&link)?;
        if let Some(why) = &self.task(p).blocked {
            return refuse(why.clone());
        }
        if let Some(t) = new {
            if self.task(p).copy_of.is_some() {
                return refuse(COPY_TAKES_NONE);
            }
            if t.collection != self.task(p).collection {
                return refuse(SAME_LIST_AS_PARENT);
            }
        }
        let members = self.members(p)?;
        let mut sequence = self.live(&members);
        if !sequence.contains(&a) || moving == Some(a) {
            return refuse(SIBLINGS_ONLY);
        }
        if let Some(m) = moving {
            if !sequence.contains(&m) {
                return refuse(SIBLINGS_ONLY);
            }
            sequence.retain(|&j| j != m);
        }
        sequence.sort_by(|&x, &y| compare_items(self.snap, self.snap.tz(), x, y));
        let at = sequence
            .iter()
            .position(|&j| j == a)
            .expect("anchor present")
            + usize::from(placement == Placement::After);
        let mut order: Vec<Option<usize>> = sequence.into_iter().map(Some).collect();
        order.insert(at, moving);
        let mut changed = Vec::new();
        let mut holds = vec![p];
        let mut new_rank = None;
        let mut ranks = Vec::new();
        for (n, item) in order.iter().enumerate() {
            let rank = i64::try_from(n + 1).map_err(|_| Blocked(RANK_OVERFLOW.into()))?;
            match item {
                Some(j) if Some(*j) == moving => ranks.push((*j, rank)),
                Some(j) if self.task(*j).order == Some(rank) => holds.push(*j),
                Some(j) => {
                    ranks.push((*j, rank));
                    changed.push(Member {
                        idx: *j,
                        role: Role::Sibling,
                    });
                }
                None => new_rank = Some(rank),
            }
            if item.is_some() && *item == moving {
                changed.insert(
                    0,
                    Member {
                        idx: moving.expect("moving"),
                        role: Role::Target,
                    },
                );
            }
        }
        let target = match (moving, new) {
            (Some(m), _) => Subject::Existing(m),
            (None, Some(t)) => {
                let mut t = t.clone();
                t.parent = Some(self.task(p).uid.clone());
                self.dry_create(&t, new_rank)?;
                Subject::New {
                    collection: t.collection,
                    parent: Some(p),
                }
            }
            (None, None) => unreachable!("an insert or a reorder"),
        };
        let mut heads = vec![self.head(p)?];
        if let Subject::New { collection, .. } = &target {
            heads.push(Head::Allocated {
                slot: Slot::Created,
                collection: collection.clone(),
            });
        }
        Ok(Effects {
            target,
            changed,
            holds,
            heads,
            cloned: Vec::new(),
            passed_over: Vec::new(),
            bystanders: Vec::new(),
            cloned_head: None,
            completion: None,
            new_rank,
            ranks,
        })
    }

    /// How completing `i` ends.
    fn completion(&self, i: usize) -> Result<Completion, Blocked> {
        let t = self.task(i);
        let Some(raw) = &t.rrule else {
            return Ok(Completion::OneTime);
        };
        let wrong = |e: recur::RecurError| Blocked(e.to_string());
        let rule = recur::parse_strict(raw).map_err(wrong)?;
        let basis = recur::basis_at(t.from_completion, self.now, self.snap.tz());
        let dates = edit::series_dates(
            t.due.clone(),
            t.start.clone(),
            t.start_day,
            t.series_due.clone(),
            self.snap.tz(),
        )
        .map_err(|e| Blocked(e.to_string()))?;
        Ok(
            match recur::occurrence(&dates, &rule, basis).map_err(wrong)? {
                Some(_) => Completion::Advances,
                None => Completion::EndsInPlace,
            },
        )
    }

    /// Complete or cancel a task; `closed` is said of one that is not open.
    fn close(&self, uid: &str, closed: &str) -> Result<Effects, Blocked> {
        let i = self.ready(uid)?;
        if self.task(i).status != Status::Open {
            return refuse(closed);
        }
        let completion = self.completion(i)?;
        let mut e = self.only(i);
        e.completion = Some(completion);
        if self.is_subtask(i)? {
            if completion == Completion::Advances
                && let Some(p) = self.parent_of(i)?
            {
                e.heads.push(self.head(p)?);
            }
            return Ok(e);
        }
        for j in self.members(i)? {
            let role = self.role(j);
            let touched = match completion {
                Completion::Advances => role != Role::Copy,
                _ => role == Role::OpenSub,
            };
            if touched {
                e.changed.push(Member { idx: j, role });
            } else {
                e.bystanders.push(j);
            }
        }
        e.heads.push(self.head(i)?);
        if completion == Completion::Advances {
            e.heads.push(Head::Allocated {
                slot: Slot::Copy,
                collection: self.task(i).collection.clone(),
            });
        }
        Ok(e)
    }

    fn reopen(&self, uid: &str) -> Result<Effects, Blocked> {
        let i = self.ready(uid)?;
        let closed = self.task(i).status;
        if closed == Status::Open {
            return refuse("only a completed or cancelled task can be reopened");
        }
        let mut e = self.only(i);
        if self.is_subtask(i)? {
            return Ok(e);
        }
        for j in self.members(i)? {
            let role = self.role(j);
            // The subtasks that were closed the way their parent was.
            if role != Role::Copy && self.task(j).status == closed {
                e.changed.push(Member { idx: j, role });
            } else {
                e.bystanders.push(j);
            }
        }
        e.heads.push(self.head(i)?);
        Ok(e)
    }

    /// Clone a task with its subtasks, or a subtask alone under the same parent. Read-only
    /// originals are left to the gate.
    fn clone_task(&self, uid: &str) -> Result<Effects, Blocked> {
        let i = self.find(uid)?;
        let collection = self.task(i).collection.clone();
        let members = self.members(i)?;
        let mut e = Effects {
            target: Subject::New {
                collection: collection.clone(),
                parent: None,
            },
            changed: Vec::new(),
            holds: Vec::new(),
            heads: Vec::new(),
            cloned: vec![Member {
                idx: i,
                role: Role::Target,
            }],
            passed_over: Vec::new(),
            bystanders: Vec::new(),
            cloned_head: Some(self.head(i)?),
            completion: None,
            new_rank: None,
            ranks: Vec::new(),
        };
        // What the files say and what is shown must be the same family: a third level is shown
        // under the top task, and its file names another.
        let shown: BTreeSet<usize> = self.snap.children(i).iter().copied().collect();
        if shown != members.iter().copied().collect() {
            return refuse(UNCLEAR_FAMILY);
        }
        if let Some(puid) = self.links(i)?.first() {
            let p = self.open_parent(puid, &collection)?;
            let siblings = self.members(p)?;
            let (rank, _) = self.next_rank(&siblings)?;
            e.new_rank = Some(rank);
            e.target = Subject::New {
                collection: collection.clone(),
                parent: Some(p),
            };
            // As for a new subtask, but the original may change before an undo.
            e.holds.push(p);
            e.holds
                .extend(self.live(&siblings).into_iter().filter(|&j| j != i));
            e.heads.push(self.head(p)?);
        }
        let steps = self.steps(&members);
        e.passed_over = members.into_iter().filter(|j| !steps.contains(j)).collect();
        for j in steps {
            e.cloned.push(Member {
                idx: j,
                role: self.role(j),
            });
        }
        e.heads.push(Head::Allocated {
            slot: Slot::Created,
            collection,
        });
        Ok(e)
    }

    /// The subtasks among `members` a clone of their parent gets, in sibling order. A completed
    /// copy is the history of a member that is cloned itself, or else a step of a finished
    /// round of a repeating parent: then the latest copy of each task counts.
    fn steps(&self, members: &[usize]) -> Vec<usize> {
        let uids: BTreeSet<&str> = members.iter().map(|&j| self.task(j).uid.as_str()).collect();
        let mut out = Vec::new();
        let mut copies: BTreeMap<&str, usize> = BTreeMap::new();
        let done = |j: usize| {
            self.task(j)
                .closed_at()
                .map(|v| match v.resolve(self.snap.tz()).0 {
                    Resolved::Instant(t) => t.naive_utc(),
                    Resolved::Date(d) => d.and_time(chrono::NaiveTime::MIN),
                })
        };
        for &j in members {
            let t = self.task(j);
            // An open one with the link is a step.
            let of = t.copy_of.as_deref();
            let Some(of) = of.filter(|_| t.status != Status::Open) else {
                out.push(j);
                continue;
            };
            if uids.contains(of) {
                continue;
            }
            copies
                .entry(of)
                .and_modify(|k| {
                    let newer = done(j)
                        .cmp(&done(*k))
                        .then_with(|| self.task(*k).uid.cmp(&self.task(j).uid));
                    if newer.is_gt() {
                        *k = j;
                    }
                })
                .or_insert(j);
        }
        out.extend(copies.into_values());
        out.sort_by(|&a, &b| compare_items(self.snap, self.snap.tz(), a, b));
        out
    }

    fn delete(&self, uid: &str) -> Result<Effects, Blocked> {
        let i = self.ready(uid)?;
        let mut e = self.only(i);
        if let Some(p) = self.parent_of(i)? {
            e.heads.push(self.head(p)?);
            return Ok(e);
        }
        for j in self.members(i)? {
            e.changed.push(Member {
                idx: j,
                role: self.role(j),
            });
        }
        e.heads.push(self.head(i)?);
        Ok(e)
    }

    /// A move of task `i` to list `to`; its members go with it.
    pub(super) fn relocate(&self, i: usize, to: &str) -> Result<Effects, Blocked> {
        if !self.snap.collections.iter().any(|c| c.id == to) {
            return refuse("no such list");
        }
        if self.task(i).collection == to {
            return refuse("the task is already in that list");
        }
        let mut e = self.only(i);
        if self.is_subtask(i)? {
            // A subtask moves alone and becomes a top-level task; its copies stay behind.
            if let Some(old) = self.parent_of(i)? {
                e.heads.push(self.head(old)?);
            }
        } else {
            for j in self.members(i)? {
                e.changed.push(Member {
                    idx: j,
                    role: self.role(j),
                });
            }
        }
        e.heads.push(self.head(i)?);
        e.heads.push(Head::Allocated {
            slot: Slot::Moved(self.task(i).uid.clone()),
            collection: to.to_string(),
        });
        Ok(e)
    }

    /// Indent (`parent` set) or outdent: the link is rewritten in place, the UID is kept.
    pub(super) fn reparent(
        &self,
        uid: &str,
        collection: &str,
        parent: Option<&str>,
    ) -> Result<Effects, Blocked> {
        if parent == Some(uid) {
            return refuse("a task cannot be its own parent");
        }
        let i = self.ready(uid)?;
        if parent.is_none() && !self.is_subtask(i)? {
            return refuse(TOP_LEVEL_ALREADY);
        }
        if parent.is_none() && self.task(i).collection != collection {
            return refuse(OUTDENT_STAYS);
        }
        let mut e = self.only(i);
        let mut heads = vec![self.head(i)?];
        if let Some(old) = self.parent_of(i)? {
            heads.push(self.head(old)?);
        }
        if let Some(puid) = parent {
            let p = self.open_parent(puid, &self.task(i).collection)?;
            if self.task(i).collection != collection {
                return refuse(SAME_LIST_AS_PARENT);
            }
            if !self.members(i)?.is_empty() {
                return refuse(PARENT_BECOMES_SUBTASK);
            }
            let siblings: Vec<usize> = self.members(p)?.into_iter().filter(|&j| j != i).collect();
            let (rank, setter) = self.next_rank(&siblings)?;
            e.ranks.push((i, rank));
            e.holds.push(p);
            e.holds.extend(setter);
            heads.push(self.head(p)?);
        }
        e.heads = heads;
        Ok(e)
    }
}

fn edit_dry_run(
    cal: &mut Calendar,
    changes: &[Change],
    now: DateTime<Utc>,
    tz: chrono_tz::Tz,
) -> Result<Vec<String>, Blocked> {
    edit::apply_changes(cal, changes, now, tz)
        .map(|n| n.iter().map(ToString::to_string).collect())
        .map_err(|e| Blocked(e.to_string()))
}

#[cfg(test)]
mod tests {
    //! The indexed `members` against the quadratic scan it replaced.

    use std::path::{Path, PathBuf};

    use chrono::TimeZone;

    use super::*;
    use crate::config::{Config, StorageFormat};
    use crate::model::Task;
    use crate::vdir::load_as;

    const TZ: chrono_tz::Tz = chrono_tz::Tz::Europe__Warsaw;

    fn data(sub: &str) -> PathBuf {
        PathBuf::from(format!(
            "{}/tests/data/own/{sub}",
            env!("CARGO_MANIFEST_DIR")
        ))
    }

    fn snap_at(root: &Path) -> Snapshot {
        let report = load_as(root, StorageFormat::New, TZ).unwrap();
        let mut cfg = Config::with_vdir(root.to_path_buf());
        cfg.storage.format = StorageFormat::New;
        cfg.timezone = Some("Europe/Warsaw".to_string());
        Snapshot::new(report, cfg)
    }

    fn cx(snap: &Snapshot) -> Cx<'_> {
        Cx {
            snap,
            notes: Default::default(),
            now: Utc.with_ymd_and_hms(2027, 3, 1, 10, 0, 0).unwrap(),
        }
    }

    fn idx(s: &Snapshot, uid: &str) -> usize {
        s.tasks.iter().position(|t| t.uid == uid).expect(uid)
    }

    /// The scan `members` used before the index, kept as the reference.
    fn old_links(snap: &Snapshot, t: &Task) -> Result<Vec<String>, Blocked> {
        snap.source(&t.path)
            .and_then(|b| crate::ical::parse(b).ok())
            .and_then(|cal| master_todo(&cal).map(parent_links))
            .map_or_else(|| refuse("unreadable"), Ok)
    }

    fn old_members(snap: &Snapshot, i: usize) -> Result<Vec<usize>, Blocked> {
        let uid = &snap.tasks[i].uid;
        let list = &snap.tasks[i].collection;
        let mut out = Vec::new();
        for (j, t) in snap.tasks.iter().enumerate() {
            if j == i {
                continue;
            }
            let Some(bytes) = snap.source(&t.path) else {
                if t.collection == *list {
                    return refuse("unreadable");
                }
                continue;
            };
            if !mentions(bytes, uid) {
                if t.collection == *list && t.blocked.as_deref() == Some("unreadable") {
                    return refuse("a task in this list cannot be read");
                }
                continue;
            }
            match old_links(snap, t) {
                Ok(l) if l.iter().any(|p| p == uid) => out.push(j),
                Ok(_) => {}
                Err(e) if t.collection == *list => return Err(e),
                Err(_) => {}
            }
        }
        Ok(out)
    }

    fn agree(snap: &Snapshot, what: &str) {
        let c = cx(snap);
        for i in 0..snap.tasks.len() {
            let old = old_members(snap, i);
            let new = c.members(i);
            assert_eq!(
                old.as_ref().map_err(|e| &e.0),
                new.as_ref().map_err(|e| &e.0),
                "{what}: members of {}",
                snap.tasks[i].uid
            );
            assert_eq!(
                old_links(snap, &snap.tasks[i]).map_err(|e| e.0),
                c.links(i).map_err(|e| e.0),
                "{what}: links of {}",
                snap.tasks[i].uid
            );
        }
    }

    #[test]
    fn members_match_the_old_scan() {
        for sub in [
            "classify/2do-format",
            "classify/cancelled",
            "classify/chain4",
            "classify/clean-family",
            "classify/cycle3",
            "classify/duplicate-uid",
            "classify/parent-cycle",
            "classify/parent-missing",
            "classify/third-level",
            "classify/two-parents",
            "classify/two-uids",
            "effects/family",
            "ranked",
            "vdir",
            "index",
        ] {
            agree(&snap_at(&data(sub)), sub);
        }
    }

    /// Each way a file can be unreadable, alone and all together, on the `index` fixture.
    #[test]
    fn members_match_the_old_scan_when_files_cannot_be_read() {
        type Damage = fn(&mut Snapshot);
        fn corrupt(s: &mut Snapshot, uid: &str, text: &[u8]) {
            let path = s.tasks[idx(s, uid)].path.clone();
            s.set_source(&path, text.to_vec());
        }
        let damages: [(&str, Damage); 7] = [
            ("unparseable, names the parent", |s| {
                corrupt(s, "ix-garbage-names", b"not a calendar ix-parent")
            }),
            ("unparseable, does not", |s| {
                corrupt(s, "ix-garbage-other", b"not a calendar")
            }),
            ("unparseable in another list", |s| {
                corrupt(s, "ix-far-garbage", b"not a calendar ix-parent")
            }),
            ("no source", |s| {
                let i = idx(s, "ix-no-source");
                s.tasks[i].path = PathBuf::from("/nowhere/ix-no-source.ics");
            }),
            ("no source in another list", |s| {
                let i = idx(s, "ix-far-kid");
                s.tasks[i].path = PathBuf::from("/nowhere/ix-far-kid.ics");
            }),
            ("blocked candidate", |s| {
                let i = idx(s, "ix-blocked");
                s.tasks[i].blocked = Some("unreadable".to_string());
            }),
            ("blocked candidate that names the parent", |s| {
                let i = idx(s, "ix-kid");
                s.tasks[i].blocked = Some("unreadable".to_string());
            }),
        ];
        for (what, damage) in &damages {
            let mut s = snap_at(&data("index"));
            damage(&mut s);
            agree(&s, what);
        }
        let mut s = snap_at(&data("index"));
        for (_, damage) in &damages {
            damage(&mut s);
        }
        agree(&s, "all");
        for (n, (what, damage)) in damages.iter().enumerate() {
            for (_, other) in &damages[n + 1..] {
                let mut s = snap_at(&data("index"));
                damage(&mut s);
                other(&mut s);
                agree(&s, what);
            }
        }
    }

    #[test]
    fn index_lists_each_candidate_once_and_keeps_task_order() {
        let s = snap_at(&data("index"));
        let parent = s.tasks[idx(&s, "ix-parent")].uid.clone();
        let listed = &s.links().by_parent[&parent];
        assert!(listed.windows(2).all(|w| w[0] < w[1]), "{listed:?}");
        assert_eq!(
            listed
                .iter()
                .filter(|&&j| s.tasks[j].uid == "ix-dup")
                .count(),
            1
        );
        let found = cx(&s).members(idx(&s, "ix-parent")).unwrap();
        assert!(found.windows(2).all(|w| w[0] < w[1]), "{found:?}");
        let mut names: Vec<&str> = found.iter().map(|&j| s.tasks[j].uid.as_str()).collect();
        names.sort_unstable();
        assert_eq!(
            names,
            [
                "ix-dup",
                "ix-far-garbage",
                "ix-far-kid",
                "ix-folded",
                "ix-garbage-names",
                "ix-kid"
            ]
        );
    }

    #[test]
    fn index_follows_set_source() {
        let mut s = snap_at(&data("index"));
        let p = idx(&s, "ix-parent");
        let before = cx(&s).members(p).unwrap();
        let other = idx(&s, "ix-garbage-other");
        assert!(!before.contains(&other));
        let path = s.tasks[other].path.clone();
        let text = "BEGIN:VCALENDAR\r\nBEGIN:VTODO\r\nUID:ix-garbage-other\r\n\
                    RELATED-TO:ix-parent\r\nEND:VTODO\r\nEND:VCALENDAR\r\n";
        s.set_source(&path, text.as_bytes().to_vec());
        assert!(cx(&s).members(p).unwrap().contains(&other));
        assert_eq!(cx(&s).links(other).unwrap(), ["ix-parent"]);
    }

    #[test]
    fn find_uses_the_map() {
        let s = snap_at(&data("classify/duplicate-uid"));
        let dup = s
            .tasks
            .iter()
            .find(|t| s.tasks.iter().filter(|u| u.uid == t.uid).count() > 1)
            .expect("a duplicated uid")
            .uid
            .clone();
        let first = s.tasks.iter().position(|t| t.uid == dup).unwrap();
        assert_eq!(s.find(&dup), Some(first));
        assert_eq!(s.find("no-such-uid"), None);
    }
}
