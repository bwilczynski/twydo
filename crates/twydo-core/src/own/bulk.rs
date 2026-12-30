//! One change to several tasks (bulk edit design, sections 4 to 7): which of them it changes,
//! which already are as they should be, and which it cannot change.
//!
//! [`reduce`] decides that once, when the edit is submitted. The gate and the planner then take
//! the reduced operation, which refuses as a whole when one of its tasks cannot be changed.

use std::collections::{BTreeMap, BTreeSet};

use chrono::{DateTime, Utc};

use super::Head;
use super::effects::{Cx, Effects, RANK_OVERFLOW, UNCLEAR_FAMILY, refuse};
use crate::admission::{Blocked, admit};
use crate::edit::{BulkChange, Change, Op, own as edit};
use crate::model::Status;
use crate::model::tags::{MAX_TAGS, check_tag, same_tag, shown};
use crate::store::journal::{BulkDone, BulkSkip, SkipKind};
use crate::views::Snapshot;

/// What happens to a task that is written for itself, not along with its parent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Step {
    /// To another list, with its subtasks.
    Relocate,
    /// Out of its parent, in its list.
    Outdent,
    /// Under the parent, with this rank.
    Under(i64),
    Tags,
}

pub(crate) struct Part {
    pub idx: usize,
    pub step: Step,
    pub fx: Effects,
}

/// The tasks of a bulk edit, sorted. The numbers count the tasks asked for.
#[derive(Default)]
pub(crate) struct Sorted {
    pub parts: Vec<Part>,
    pub changed: usize,
    pub unchanged: usize,
    pub skipped: Vec<BulkSkip>,
}

/// The tag changes as those of an ordinary edit.
pub(crate) fn tag_changes(add: &[String], remove: &[String]) -> Vec<Change> {
    let remove = remove
        .iter()
        .map(|name| Change::RemoveTag { name: name.clone() });
    let add = add.iter().map(|name| Change::AddTag { name: name.clone() });
    remove.chain(add).collect()
}

/// `op` with only the tasks it changes, and what became of the others. Refused when nothing is
/// left to change.
pub fn reduce(snap: &Snapshot, op: &Op, now: DateTime<Utc>) -> Result<(Op, BulkDone), Blocked> {
    let Op::Bulk { uids, change } = op else {
        return refuse("not an edit of several tasks");
    };
    let sorted = sort(&Cx::new(snap, now), uids, change)?;
    let done = BulkDone {
        moved: Vec::new(),
        changed: sorted.changed,
        unchanged: sorted.unchanged,
        skipped: sorted.skipped,
    };
    if sorted.parts.is_empty() {
        let skipped = done.skipped_text();
        let same = match done.unchanged {
            0 => None,
            1 => Some("1 is so already".to_string()),
            n => Some(format!("{n} are so already")),
        };
        let why: Vec<String> = skipped.into_iter().chain(same).collect();
        return refuse(format!("nothing to change: {}", why.join(", ")));
    }
    let left = sorted.parts.iter();
    let op = Op::Bulk {
        uids: left.map(|p| snap.tasks[p.idx].uid.clone()).collect(),
        change: change.clone(),
    };
    Ok((op, done))
}

/// The tasks of a reduced operation: refused when one of them cannot be changed.
pub(crate) fn sort_all(
    cx: &Cx<'_>,
    uids: &[String],
    change: &BulkChange,
) -> Result<Sorted, Blocked> {
    let sorted = sort(cx, uids, change)?;
    if let Some(s) = sorted.skipped.first() {
        let title = cx.snap.find(&s.uid).map(|i| &cx.task(i).summary);
        return refuse(format!("\"{}\": {}", title.unwrap_or(&s.uid), s.reason));
    }
    if sorted.parts.is_empty() {
        return refuse("nothing to change");
    }
    Ok(sorted)
}

/// The effects of all tasks as those of one operation.
pub(super) fn effects(
    cx: &Cx<'_>,
    uids: &[String],
    change: &BulkChange,
) -> Result<Effects, Blocked> {
    let sorted = sort_all(cx, uids, change)?;
    let mut parts = sorted.parts.into_iter();
    let mut all = parts.next().expect("a part").fx;
    for part in parts {
        all.changed.extend(part.fx.changed);
        all.holds.extend(part.fx.holds);
        all.heads.extend(part.fx.heads);
        all.ranks.extend(part.fx.ranks);
    }
    let changed: BTreeSet<usize> = all.changed.iter().map(|m| m.idx).collect();
    let mut held = BTreeSet::new();
    all.holds
        .retain(|i| !changed.contains(i) && held.insert(*i));
    let mut known = BTreeSet::new();
    all.heads.retain(|h| match h {
        Head::Existing { uid, .. } => known.insert(uid.clone()),
        Head::Allocated { .. } => true,
    });
    Ok(all)
}

fn sort(cx: &Cx<'_>, uids: &[String], change: &BulkChange) -> Result<Sorted, Blocked> {
    let mut tasks = Vec::new();
    let mut seen = BTreeSet::new();
    for uid in uids {
        match cx.snap.find(uid) {
            Some(i) if seen.insert(i) => tasks.push(i),
            Some(_) => {}
            None => return refuse("task not found"),
        }
    }
    if tasks.is_empty() {
        return refuse("no tasks given");
    }
    match change {
        BulkChange::MoveTo(to) => move_to(cx, &tasks, to),
        BulkChange::Under(parent) => under(cx, &tasks, parent),
        BulkChange::Tags { add, remove } => tags(cx, &tasks, add, remove),
    }
}

impl Sorted {
    fn change(&mut self, idx: usize, step: Step, fx: Effects) {
        self.parts.push(Part { idx, step, fx });
        self.changed += 1;
    }

    fn skip(&mut self, cx: &Cx<'_>, idx: usize, kind: SkipKind, reason: impl Into<String>) {
        self.skipped.push(BulkSkip {
            uid: cx.task(idx).uid.clone(),
            kind,
            reason: reason.into(),
        });
    }
}

/// What became of a task, for the marked subtasks that go with it.
#[derive(Clone)]
enum Fate {
    Changed,
    Unchanged,
    Skipped(String),
}

/// Refused when a task shown under `i`, or under its parent, names another one in its file: a
/// new UID for that one would leave it without a parent.
fn whole_family(cx: &Cx<'_>, i: usize) -> Result<(), Blocked> {
    let members: BTreeSet<usize> = cx.members(i)?.into_iter().collect();
    let shown: BTreeSet<usize> = cx.snap.children(i).iter().copied().collect();
    match members == shown {
        true => Ok(()),
        false => refuse(UNCLEAR_FAMILY),
    }
}

fn move_to(cx: &Cx<'_>, tasks: &[usize], to: &str) -> Result<Sorted, Blocked> {
    if !cx.snap.collections.iter().any(|c| c.id == to) {
        return refuse("no such list");
    }
    let given: BTreeSet<usize> = tasks.iter().copied().collect();
    let mut out = Sorted::default();
    let mut fates: BTreeMap<usize, Fate> = BTreeMap::new();
    let mut along = Vec::new();
    for &i in tasks {
        let links = match cx.links(i) {
            Ok(l) => l,
            Err(why) => {
                out.skip(cx, i, SkipKind::ReadOnly, why.0);
                continue;
            }
        };
        let parent = links.first().and_then(|p| cx.snap.find(p));
        if let Some(p) = parent.filter(|p| given.contains(p) && *p != i) {
            along.push((i, p));
            continue;
        }
        let here = cx.task(i).collection == to;
        let fate = if links.is_empty() && here {
            out.unchanged += 1;
            Fate::Unchanged
        } else {
            let (step, fx) = match here {
                true => (Step::Outdent, cx.reparent(&cx.task(i).uid, to, None)),
                false => (
                    Step::Relocate,
                    whole_family(cx, i).and_then(|()| cx.relocate(i, to)),
                ),
            };
            match fx.and_then(|fx| admit(cx.snap, &fx).map(|()| fx)) {
                Ok(fx) => {
                    out.change(i, step, fx);
                    Fate::Changed
                }
                Err(why) => {
                    out.skip(cx, i, SkipKind::ReadOnly, why.0.clone());
                    Fate::Skipped(why.0)
                }
            }
        };
        fates.insert(i, fate);
    }
    for (i, parent) in along {
        // Without a fate the parent goes along itself, which only files that name each other as
        // parents could do; those are read-only.
        match fates.get(&parent).cloned() {
            Some(Fate::Changed) => out.changed += 1,
            Some(Fate::Unchanged) => out.unchanged += 1,
            Some(Fate::Skipped(why)) => out.skip(cx, i, SkipKind::ReadOnly, why),
            None => out.skip(cx, i, SkipKind::ReadOnly, "its parent is unclear"),
        }
    }
    Ok(out)
}

/// Every task has to qualify, those already under the parent too.
fn under(cx: &Cx<'_>, tasks: &[usize], parent: &str) -> Result<Sorted, Blocked> {
    let Some(p) = cx.snap.find(parent) else {
        return refuse("parent not found");
    };
    let list = cx.task(p).collection.clone();
    cx.open_parent(parent, &list)?;
    if cx.task(p).status != Status::Open {
        return refuse(format!("\"{}\" is not open", cx.task(p).summary));
    }
    let mut moving = Vec::new();
    let mut out = Sorted::default();
    for &i in tasks {
        let t = cx.task(i);
        let no = |why: &str| refuse(format!("\"{}\" {why}", t.summary));
        if i == p {
            return no("cannot be its own parent");
        }
        if let Some(why) = &t.blocked {
            return no(&format!("is read-only: {why}"));
        }
        if t.status != Status::Open || t.copy_of.is_some() {
            return no("is not open");
        }
        if t.collection != list {
            return no("is in another list than the parent");
        }
        if !cx.members(i)?.is_empty() {
            return no("has subtasks");
        }
        if cx.links(i)?.first().is_some_and(|l| l == parent) {
            out.unchanged += 1;
        } else {
            moving.push(i);
        }
    }
    let siblings = cx.members(p)?;
    let (mut rank, _) = cx.next_rank(&siblings)?;
    // A sync that ranks one of them must not leave a rank twice; nor one that reopens a
    // completed copy, which takes part in the order again.
    let mut holds = vec![p];
    holds.extend(siblings.iter().filter(|j| !tasks.contains(j)));
    for (n, &i) in moving.iter().enumerate() {
        if n > 0 {
            rank = rank
                .checked_add(1)
                .ok_or_else(|| Blocked(RANK_OVERFLOW.into()))?;
        }
        let mut fx = cx.reparent(&cx.task(i).uid, &list, Some(parent))?;
        fx.ranks = vec![(i, rank)];
        fx.holds = if n == 0 {
            std::mem::take(&mut holds)
        } else {
            Vec::new()
        };
        out.change(i, Step::Under(rank), fx);
    }
    Ok(out)
}

fn tags(
    cx: &Cx<'_>,
    tasks: &[usize],
    add: &[String],
    remove: &[String],
) -> Result<Sorted, Blocked> {
    if add.is_empty() && remove.is_empty() {
        return refuse("no tags given");
    }
    for name in add {
        check_tag(name).map_err(Blocked)?;
        if remove.iter().any(|r| same_tag(r, name)) {
            return refuse(format!("\"{}\" is both added and removed", name.trim()));
        }
    }
    if remove.iter().any(|r| r.trim().is_empty()) {
        return refuse("a tag needs a name");
    }
    let changes = tag_changes(add, remove);
    let mut out = Sorted::default();
    for &i in tasks {
        let t = cx.task(i);
        if let Some(why) = &t.blocked {
            out.skip(cx, i, SkipKind::ReadOnly, why.clone());
        } else if !edit::has_effect(&t.tags, &changes) {
            out.unchanged += 1;
        } else if let Err(why) = cx.dry_edit(i, &changes) {
            let kept = t
                .tags
                .iter()
                .filter(|t| !remove.iter().any(|r| same_tag(t, r)));
            let new = add
                .iter()
                .filter(|a| !t.tags.iter().any(|t| same_tag(t, a)));
            let kind = match kept.count() + new.count() > MAX_TAGS {
                true => SkipKind::TooManyTags,
                false => SkipKind::ReadOnly,
            };
            out.skip(cx, i, kind, why.0);
        } else {
            out.change(i, Step::Tags, cx.only(i));
        }
    }
    // Adding the new name while the old one stays would be half a renaming.
    let has = |i: usize, name: &str| cx.task(i).tags.iter().any(|t| same_tag(t, name));
    for name in remove {
        if !tasks.iter().any(|&i| has(i, name)) {
            return refuse(format!("none of the tasks has {}", shown(name.trim())));
        }
        if !out.parts.iter().any(|p| has(p.idx, name)) {
            return refuse(format!(
                "only tasks that cannot be changed have {}",
                shown(name.trim())
            ));
        }
    }
    Ok(out)
}
