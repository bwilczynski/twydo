//! What an operation would change on a new-format vdir.
//!
//! One function, [`effects`], decides it for the gate and for the planner, so a check and a
//! plan cannot disagree. It reads only the snapshot and the operation instant; it writes
//! nothing. Family membership is read from the original `RELATED-TO` links in each file, not
//! from `Task.parent`, which `classify` repairs for display.

use std::collections::BTreeSet;

use chrono::{DateTime, Utc};

use crate::edit::{Change, NewTask, Op, Placement, own as edit};
use crate::gate::Blocked;
use crate::ical::Calendar;
use crate::model::Status;
use crate::model::own::{master_todo, parent_links};
use crate::recur::{self, Basis, Dates};
use crate::views::{Snapshot, compare_items};

const NO_TYPES: &str = "the new format has no task types";
const SUBTASK_OF_SUBTASK: &str = "subtasks cannot have subtasks";
const PARENT_BECOMES_SUBTASK: &str = "a task with subtasks cannot become a subtask";
const SAME_LIST_AS_PARENT: &str = "a subtask must be in its parent's list";
const SIBLINGS_ONLY: &str = "can only reorder among siblings";
const TOP_LEVEL_ALREADY: &str = "a top-level task cannot be outdented";
const RANK_OVERFLOW: &str = "no room to number another subtask";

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

/// How completing the target ends, decided once from its rule, its repeat basis and the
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
    /// Set for a completion only.
    pub completion: Option<Completion>,
    /// The rank a task being created takes; none for a top-level one.
    pub new_rank: Option<i64>,
    /// The rank each existing member of `changed` is rewritten with, by index.
    pub ranks: Vec<(usize, i64)>,
}

/// What `op` would change, or why it is refused. `now` is the operation instant: a queued
/// operation passes the instant it was planned at.
pub fn effects(snap: &Snapshot, op: &Op, now: DateTime<Utc>) -> Result<Effects, Blocked> {
    let cx = Cx { snap, now };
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
        Op::Complete { uid } => cx.complete(uid),
        Op::Reopen { uid } => cx.reopen(uid),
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

struct Cx<'a> {
    snap: &'a Snapshot,
    now: DateTime<Utc>,
}

fn refuse<T>(why: impl Into<String>) -> Result<T, Blocked> {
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
    let mut flat = Vec::with_capacity(bytes.len());
    let mut i = 0;
    let mut folded = false;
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
            folded = true;
            i += skip;
        } else {
            flat.push(bytes[i]);
            i += 1;
        }
    }
    folded && contains(&flat, n)
}

impl Cx<'_> {
    fn task(&self, i: usize) -> &crate::model::Task {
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
    fn links(&self, i: usize) -> Result<Vec<String>, Blocked> {
        self.snap
            .source(&self.task(i).path)
            .and_then(|b| crate::ical::parse(b).ok())
            .and_then(|cal| master_todo(&cal).map(parent_links))
            .map_or_else(|| refuse("unreadable"), Ok)
    }

    fn is_subtask(&self, i: usize) -> Result<bool, Blocked> {
        Ok(!self.links(i)?.is_empty())
    }

    /// The tasks whose files link to task `i` as their parent. A file in the same list that
    /// cannot be read might be a member, so it blocks.
    fn members(&self, i: usize) -> Result<Vec<usize>, Blocked> {
        let uid = &self.task(i).uid;
        let list = &self.task(i).collection;
        let mut out = Vec::new();
        for (j, t) in self.snap.tasks.iter().enumerate() {
            if j == i {
                continue;
            }
            let Some(bytes) = self.snap.source(&t.path) else {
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
            match self.links(j) {
                Ok(l) if l.iter().any(|p| p == uid) => out.push(j),
                Ok(_) => {}
                Err(e) if t.collection == *list => return Err(e),
                Err(_) => {}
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

    /// The members that take part in ranking: not copies, not cancelled.
    fn live(&self, members: &[usize]) -> Vec<usize> {
        members
            .iter()
            .copied()
            .filter(|&j| !matches!(self.role(j), Role::Copy | Role::CancelledSub))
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

    fn only(&self, i: usize) -> Effects {
        Effects {
            target: Subject::Existing(i),
            changed: vec![Member {
                idx: i,
                role: Role::Target,
            }],
            holds: Vec::new(),
            heads: Vec::new(),
            completion: None,
            new_rank: None,
            ranks: Vec::new(),
        }
    }

    fn dry_edit(&self, i: usize, changes: &[Change]) -> Result<(), Blocked> {
        if changes.iter().any(|c| matches!(c, Change::Kind(_))) {
            return refuse(NO_TYPES);
        }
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
        edit_dry_run(&mut cal, changes, self.now, self.snap.tz())
    }

    /// The rank a new subtask of `members`' parent takes, and the sibling that sets it.
    fn next_rank(&self, members: &[usize]) -> Result<(i64, Option<usize>), Blocked> {
        let top = self
            .live(members)
            .into_iter()
            .filter_map(|j| self.task(j).order.map(|o| (o, j)))
            .max_by_key(|&(o, _)| o);
        match top {
            None => Ok((1, None)),
            Some((o, j)) => match o.checked_add(1) {
                Some(n) => Ok((n, Some(j))),
                None => refuse(RANK_OVERFLOW),
            },
        }
    }

    /// The parent of a new or indented task, checked: it must be a top-level task of `list`.
    fn open_parent(&self, uid: &str, list: &str) -> Result<usize, Blocked> {
        let p = match self.snap.find(uid) {
            Some(p) => p,
            None => return refuse("parent not found"),
        };
        if let Some(why) = &self.task(p).blocked {
            return refuse(why.clone());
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
        edit::new_task(t, "pending", order, self.now, self.snap.tz())
            .map(|_| ())
            .map_err(|e| Blocked(e.to_string()))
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
        if let Some(t) = new
            && t.collection != self.task(p).collection
        {
            return refuse(SAME_LIST_AS_PARENT);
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
        if recur::count_exhausted(&rule) {
            return Ok(Completion::EndsInPlace);
        }
        let basis = if t.from_completion {
            Basis::Completion(self.now.with_timezone(&self.snap.tz()).date_naive())
        } else {
            Basis::Due
        };
        let dates = Dates {
            due: t.due.clone(),
            start: t.start.clone(),
            start_day: t.start_day,
        };
        let next = recur::advance(&dates, &rule, basis).map_err(wrong)?;
        let anchor = next.due.as_ref().or(next.start.as_ref());
        match anchor {
            Some(a) if recur::until_passed(&rule, a).map_err(wrong)? => Ok(Completion::EndsInPlace),
            _ => Ok(Completion::Advances),
        }
    }

    fn complete(&self, uid: &str) -> Result<Effects, Blocked> {
        let i = self.ready(uid)?;
        if self.task(i).status != Status::Open {
            return refuse("only an open task can be completed");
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
                Completion::Advances => matches!(
                    role,
                    Role::OpenSub | Role::CompletedSub | Role::ExhaustedSub
                ),
                _ => role == Role::OpenSub,
            };
            if touched {
                e.changed.push(Member { idx: j, role });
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
        if self.task(i).status != Status::Completed {
            return refuse("only a completed task can be reopened");
        }
        let mut e = self.only(i);
        if self.is_subtask(i)? {
            return Ok(e);
        }
        for j in self.members(i)? {
            let role = self.role(j);
            if matches!(role, Role::CompletedSub | Role::ExhaustedSub) {
                e.changed.push(Member { idx: j, role });
            }
        }
        e.heads.push(self.head(i)?);
        Ok(e)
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
    fn relocate(&self, i: usize, to: &str) -> Result<Effects, Blocked> {
        if !self.snap.collections.iter().any(|c| c.id == to) {
            return refuse("no such list");
        }
        if self.task(i).collection == to {
            return refuse("the task is already in that list");
        }
        if self.is_subtask(i)? {
            return refuse(SAME_LIST_AS_PARENT);
        }
        let mut e = self.only(i);
        for j in self.members(i)? {
            e.changed.push(Member {
                idx: j,
                role: self.role(j),
            });
        }
        e.heads.push(self.head(i)?);
        e.heads.push(Head::Allocated {
            slot: Slot::Moved(self.task(i).uid.clone()),
            collection: to.to_string(),
        });
        Ok(e)
    }

    /// Indent (`parent` set) or outdent: the link is rewritten in place, the UID is kept.
    fn reparent(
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
            let (_, setter) = self.next_rank(&siblings)?;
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
) -> Result<(), Blocked> {
    edit::apply_changes(cal, changes, now, tz)
        .map(|_| ())
        .map_err(|e| Blocked(e.to_string()))
}
