//! The planner for the new storage format: creation (also at a position), field edits, sibling
//! order, completion and reopening, deletion, move, reparent, save with a move; every
//! operation the gate admits. [`crate::own::effects`] decides what changes and which
//! membership must hold; this turns it into the writes, byte holds and family guards of one
//! journal entry, so a check and a plan cannot disagree.
//!
//! Byte holds cover only unchanged dependencies ([`Effects::holds`]). A changed file is
//! protected by its write's `before` and `after`, which is what lets an undo, and a roll
//! forward after a crash, still apply. Each family head gets a guard whose member set covers
//! the held and the written paths; an allocated head is bound to the UID written for it.

use std::collections::{BTreeMap, BTreeSet};

use chrono::{DateTime, Utc};

use super::WriteError;
use super::journal::{BulkDone, FamilyGuard, Write};
use super::plan::{Plan, Planner, create};
use crate::admission::Blocked;
use crate::edit::own::{self as edit, Closing};
use crate::edit::{Change, EditError, Op, new_uid};
use crate::form::NO_CHANGES;
use crate::model::fields::stamp_of;
use crate::own::standing::Standing;
use crate::own::{Effects, Head, Role, Slot, Subject, effects};
use crate::views::Snapshot;

const INVARIANT: &str = "planner invariant broken: the checked effects and the plan disagree";
const DISAGREE: &str = "the repeat could not be advanced the way it was checked";

/// What planning an operation on the new format produced.
pub(super) struct OwnPlan {
    pub(super) plan: Plan,
    /// What was written differently from what was asked, as display text.
    pub(super) notices: Vec<String>,
    /// Set for a change to several tasks.
    pub(super) bulk: Option<BulkDone>,
}

/// An internal invariant failed; the checked effects promised what the plan did not find.
fn invariant() -> WriteError {
    WriteError::Blocked(Blocked(INVARIANT.into()))
}

/// Plan `op` on the new-format `snap`; the gate has already allowed it.
pub(super) fn plan(
    planner: &Planner<'_>,
    snap: &Snapshot,
    op: &Op,
    now: DateTime<Utc>,
) -> Result<OwnPlan, WriteError> {
    if let Op::Bulk { uids, change } = op {
        return super::bulk_plan::plan(planner, snap, uids, change, now);
    }
    let fx = effects(snap, op, now).map_err(WriteError::Blocked)?;
    let mut w = Work {
        planner,
        snap,
        fx: &fx,
        now,
        kind: "edit",
        uids: Vec::new(),
        writes: Vec::new(),
        notices: Vec::new(),
        created: None,
        copy: None,
        member_copies: Vec::new(),
        held: Vec::new(),
        moved: None,
    };
    match op {
        Op::Create(t) => w.created_task(t, "create")?,
        Op::CreateAt { task, .. } => {
            let Subject::New {
                parent: Some(p), ..
            } = &fx.target
            else {
                return Err(invariant());
            };
            let mut task = task.clone();
            task.parent = Some(snap.tasks[*p].uid.clone());
            w.created_task(&task, "insert")?;
        }
        Op::Reorder { uid, .. } => {
            w.kind = "reorder";
            w.uids.push(uid.clone());
        }
        Op::Edit { uid, changes }
        | Op::Save {
            uid,
            changes,
            to: None,
        } => {
            w.kind = if matches!(op, Op::Save { .. }) {
                "save"
            } else {
                "edit"
            };
            let t = planner.target(snap, uid)?;
            let tags = snap.find(uid).map_or(&[][..], |i| &snap.tasks[i].tags);
            if !changes.is_empty() && !edit::has_effect(tags, changes) {
                return Err(EditError::Unsupported(NO_CHANGES.into()).into());
            }
            let mut cal = t.cal.clone();
            let notes = edit::apply_changes(&mut cal, changes, now, snap.tz())?;
            w.notices = notes.iter().map(ToString::to_string).collect();
            w.uids.push(uid.clone());
            w.writes.push(t.update(&cal)?);
        }
        Op::Move { uid, to } => {
            w.relocate(uid, to, &[])?;
            return w.finish();
        }
        Op::Save {
            uid,
            changes,
            to: Some(to),
        } => {
            w.relocate(uid, to, changes)?;
            w.kind = "save";
            return w.finish();
        }
        Op::Reparent { uid, parent, .. } => {
            w.reparent(uid, parent.as_deref())?;
            return w.finish();
        }
        Op::Delete { .. } => w.delete()?,
        Op::Complete { uid } => w.close(uid, Closing::Done, Closing::Done)?,
        Op::CompleteCancelRest { uid } => w.close(uid, Closing::Done, Closing::Cancelled)?,
        Op::Cancel { uid } => w.close(uid, Closing::Cancelled, Closing::Cancelled)?,
        Op::Reopen { uid } => w.reopen(uid)?,
        Op::Clone { .. } => w.clone_family()?,
        Op::Bulk { .. } => return Err(invariant()),
    }
    w.renumber()?;
    w.finish()
}

/// The entry being assembled.
struct Work<'a> {
    planner: &'a Planner<'a>,
    snap: &'a Snapshot,
    fx: &'a Effects,
    now: DateTime<Utc>,
    kind: &'static str,
    uids: Vec<String>,
    writes: Vec<Write>,
    notices: Vec<String>,
    /// The UID allocated for the created task.
    created: Option<String>,
    /// The UID allocated for the closed copy of a repeating task.
    copy: Option<String>,
    /// The UIDs allocated for the copies of its members, which hang from `copy`, or for the
    /// subtasks of a clone, which hang from `created`.
    member_copies: Vec<String>,
    /// Members the entry reads but leaves as they are.
    held: Vec<usize>,
    /// The new UIDs of a moved family, its head first.
    moved: Option<Vec<String>>,
}

impl Work<'_> {
    /// The new task, written first.
    fn created_task(
        &mut self,
        t: &crate::edit::NewTask,
        kind: &'static str,
    ) -> Result<(), WriteError> {
        let uid = new_uid();
        let (cal, notes) = edit::new_task(t, &uid, self.fx.new_rank, self.now, self.snap.tz())?;
        self.notices = notes.iter().map(ToString::to_string).collect();
        self.writes.push(create(&t.collection, &uid, &cal)?);
        self.kind = kind;
        self.uids.push(uid.clone());
        self.created = Some(uid);
        Ok(())
    }

    /// The members of the target the operation changes, after the target itself.
    fn members(&self) -> Vec<(usize, Role)> {
        self.fx
            .changed
            .iter()
            .skip(1)
            .map(|m| (m.idx, m.role))
            .collect()
    }

    /// Close the target as `how` and its open members as `rest`: a copy and the live task moved
    /// on, the series ended in place, or a one-time closing, as the effects decided.
    fn close(&mut self, uid: &str, how: Closing, rest: Closing) -> Result<(), WriteError> {
        use crate::own::Completion;
        self.kind = match how {
            Closing::Done => "complete",
            Closing::Cancelled => "cancel",
        };
        let t = self.planner.target(self.snap, uid)?;
        self.uids.push(uid.to_owned());
        let members = self.members();
        match self.fx.completion {
            Some(Completion::Advances) => {
                let copy_uid = new_uid();
                let repeated =
                    edit::close_repeating(&t.cal, how, self.now, self.snap.tz(), &copy_uid)?;
                let edit::Repeated::Advanced { live, copy } = repeated else {
                    return Err(WriteError::Blocked(Blocked(DISAGREE.into())));
                };
                self.writes.push(create(&t.collection, &copy_uid, &copy)?);
                self.uids.push(copy_uid.clone());
                let step = edit::parent_step(&t.cal, &live)?;
                let parent = live.root.children_named("VTODO").next().and_then(stamp_of);
                let mut moved = Vec::new();
                for (idx, _) in members {
                    let m_uid = self.snap.tasks[idx].uid.clone();
                    let m = self.planner.target(self.snap, &m_uid)?;
                    let m_copy = new_uid();
                    let tz = self.snap.tz();
                    let adv = edit::advance_member(
                        &m.cal,
                        rest,
                        &m_copy,
                        uid,
                        &copy_uid,
                        step,
                        parent.as_deref(),
                        tz,
                        self.now,
                    )?;
                    self.writes.push(create(&t.collection, &m_copy, &adv.copy)?);
                    self.uids.push(m_copy.clone());
                    self.member_copies.push(m_copy);
                    match adv.live {
                        Some(cal) => {
                            self.uids.push(m_uid);
                            moved.push(m.update(&cal)?);
                        }
                        None => self.held.push(idx),
                    }
                }
                self.writes.push(t.update(&live)?);
                self.writes.extend(moved);
                self.copy = Some(copy_uid);
            }
            Some(Completion::EndsInPlace) => {
                let cal =
                    match edit::close_repeating(&t.cal, how, self.now, self.snap.tz(), "ended")? {
                        edit::Repeated::Ended(cal) => cal,
                        edit::Repeated::Advanced { .. } => {
                            return Err(WriteError::Blocked(Blocked(DISAGREE.into())));
                        }
                    };
                self.writes.push(t.update(&cal)?);
                self.members_in_place(members, rest)?;
            }
            _ => {
                let mut cal = t.cal.clone();
                edit::close(&mut cal, how, self.now)?;
                self.writes.push(t.update(&cal)?);
                self.members_in_place(members, rest)?;
            }
        }
        Ok(())
    }

    /// The open subtasks of a parent that was closed where it is.
    fn members_in_place(
        &mut self,
        members: Vec<(usize, Role)>,
        rest: Closing,
    ) -> Result<(), WriteError> {
        for (idx, _) in members {
            let uid = self.snap.tasks[idx].uid.clone();
            let m = self.planner.target(self.snap, &uid)?;
            let mut cal = m.cal.clone();
            edit::close_in_place(&mut cal, rest, self.now)?;
            self.writes.push(m.update(&cal)?);
            self.uids.push(uid);
        }
        Ok(())
    }

    /// Reopen the target and every subtask closed the same way, a series that ended included.
    fn reopen(&mut self, uid: &str) -> Result<(), WriteError> {
        self.kind = "reopen";
        let mut all = vec![uid.to_owned()];
        all.extend(
            self.members()
                .iter()
                .map(|&(i, _)| self.snap.tasks[i].uid.clone()),
        );
        for u in all {
            let t = self.planner.target(self.snap, &u)?;
            let mut cal = t.cal.clone();
            edit::reopen(&mut cal, self.now)?;
            self.writes.push(t.update(&cal)?);
            self.uids.push(u);
        }
        Ok(())
    }

    /// The clone of the target, then those of its subtasks, numbered in their order.
    fn clone_family(&mut self) -> Result<(), WriteError> {
        self.kind = "clone";
        let uid = |i: usize| self.snap.tasks[i].uid.clone();
        let map: BTreeMap<String, String> = self
            .fx
            .cloned
            .iter()
            .map(|m| (uid(m.idx), new_uid()))
            .collect();
        for (n, m) in self.fx.cloned.iter().enumerate() {
            let t = self.planner.target(self.snap, &uid(m.idx))?;
            let new = map[&uid(m.idx)].clone();
            let rank = match n {
                0 => self.fx.new_rank,
                n => Some(i64::try_from(n).map_err(|_| invariant())?),
            };
            let cal = edit::cloned(&t.cal, &map, rank, self.now)?;
            self.writes.push(create(&t.collection, &new, &cal)?);
            self.uids.push(new.clone());
            match n {
                0 => self.created = Some(new),
                _ => self.member_copies.push(new),
            }
        }
        Ok(())
    }

    /// Delete the target and every member of it, whatever its state.
    fn delete(&mut self) -> Result<(), WriteError> {
        self.kind = "delete";
        for m in &self.fx.changed {
            let uid = self.snap.tasks[m.idx].uid.clone();
            self.writes
                .push(self.planner.target(self.snap, &uid)?.remove());
            self.uids.push(uid);
        }
        Ok(())
    }

    /// Move `uid` to list `to` after applying `changes` to it (design section 9). A top-level
    /// task takes its family along: every member gets a new UID and every reference inside the
    /// set follows. A subtask moves alone and becomes a top-level task.
    fn relocate(&mut self, uid: &str, to: &str, changes: &[Change]) -> Result<(), WriteError> {
        self.kind = "move";
        let t = self.planner.target(self.snap, uid)?;
        let mut head = t.cal.clone();
        if !changes.is_empty() {
            let notes = edit::apply_changes(&mut head, changes, self.now, self.snap.tz())?;
            self.notices = notes.iter().map(ToString::to_string).collect();
        }
        let members: Vec<String> = self
            .members()
            .iter()
            .map(|&(i, _)| self.snap.tasks[i].uid.clone())
            .collect();
        // `uids` holds old/new pairs here (old UID, then its new UID): `recover_list` relies on it.
        let new_head = new_uid();
        let mut creates = Vec::new();
        let mut removes = vec![t.remove()];
        let mut fresh = vec![new_head.clone()];
        self.uids.push(uid.to_owned());
        self.uids.push(new_head.clone());
        if members.is_empty() && !own_parent_links(&head).is_empty() {
            creates.push(create(
                to,
                &new_head,
                &edit::moved_alone(&head, &new_head, self.now)?,
            )?);
        } else {
            let mut map = BTreeMap::from([(uid.to_owned(), new_head.clone())]);
            for m in &members {
                map.insert(m.clone(), new_uid());
            }
            creates.push(create(to, &new_head, &edit::moved(&head, &map, self.now)?)?);
            for m in &members {
                let target = self.planner.target(self.snap, m)?;
                let new = map[m].clone();
                creates.push(create(
                    to,
                    &new,
                    &edit::moved(&target.cal, &map, self.now)?,
                )?);
                removes.push(target.remove());
                self.uids.push(m.clone());
                self.uids.push(new.clone());
                fresh.push(new);
            }
        }
        self.writes.extend(creates);
        self.writes.extend(removes);
        self.moved = Some(fresh);
        Ok(())
    }

    /// Indent under `parent`, or outdent: the target's link is rewritten, its UID kept.
    fn reparent(&mut self, uid: &str, parent: Option<&str>) -> Result<(), WriteError> {
        self.kind = "reparent";
        let t = self.planner.target(self.snap, uid)?;
        let link = match parent {
            Some(p) => {
                let rank = self
                    .fx
                    .ranks
                    .first()
                    .map(|&(_, r)| r)
                    .ok_or_else(invariant)?;
                Some((p, rank))
            }
            None => None,
        };
        let cal = edit::reparented(&t.cal, link, self.now)?;
        self.writes.push(t.update(&cal)?);
        self.uids.push(uid.to_owned());
        Ok(())
    }

    /// The rank rewrites of existing siblings, after the creation.
    fn renumber(&mut self) -> Result<(), WriteError> {
        for &(idx, rank) in &self.fx.ranks {
            let uid = self.snap.tasks[idx].uid.clone();
            let t = self.planner.target(self.snap, &uid)?;
            let mut cal = t.cal.clone();
            edit::set_order(&mut cal, rank, self.now)?;
            self.writes.push(t.update(&cal)?);
            if !self.uids.contains(&uid) {
                self.uids.push(uid);
            }
        }
        Ok(())
    }

    fn finish(self) -> Result<OwnPlan, WriteError> {
        let mut holds: Vec<(String, String)> = Vec::new();
        for &i in self.fx.holds.iter().chain(&self.held) {
            let held = self
                .planner
                .target(self.snap, &self.snap.tasks[i].uid)?
                .hold();
            if self.writes.iter().all(|w| w.path != held.0) && holds.iter().all(|h| h.0 != held.0) {
                holds.push(held);
            }
        }
        let families = self.guards(&self.fx.heads, &holds)?;
        let mut sources = Vec::new();
        let cloned = self.fx.cloned.iter().map(|m| &m.idx);
        for &i in cloned.chain(&self.fx.passed_over) {
            let uid = &self.snap.tasks[i].uid;
            sources.push(self.planner.target(self.snap, uid)?.hold());
        }
        let source_families = self.guards(self.fx.cloned_head.as_slice(), &sources)?;
        let mut standings = Vec::new();
        for &i in &self.fx.bystanders {
            let t = &self.snap.tasks[i];
            standings.push((self.planner.rel(&t.path)?, Standing::of(t)));
        }
        Ok(OwnPlan {
            plan: Plan {
                standings,
                sources,
                source_families,
                families,
                kind: self.kind,
                uids: self.uids,
                writes: self.writes,
                holds,
            },
            notices: self.notices,
            bulk: None,
        })
    }

    /// One guard per family head. The member set covers the held and the written paths too,
    /// so the entry's own files never count as newcomers.
    fn guards(
        &self,
        heads: &[Head],
        holds: &[(String, String)],
    ) -> Result<Vec<FamilyGuard>, WriteError> {
        let covered: BTreeSet<String> = self
            .writes
            .iter()
            .map(|w| w.path.clone())
            .chain(holds.iter().map(|h| h.0.clone()))
            .collect();
        let mut out = Vec::new();
        for head in heads {
            out.push(match head {
                Head::Existing { uid, members } => {
                    let mut loaded = covered.clone();
                    let mut collection = None;
                    for t in &self.snap.tasks {
                        if t.uid == *uid || members.contains(&t.uid) {
                            loaded.insert(self.planner.rel(&t.path)?);
                        }
                        if t.uid == *uid {
                            collection.get_or_insert_with(|| t.collection.clone());
                        }
                    }
                    FamilyGuard {
                        collection: collection.ok_or_else(invariant)?,
                        parent_uid: uid.clone(),
                        loaded,
                        parent_aliases: BTreeSet::new(),
                    }
                }
                Head::Allocated {
                    slot: Slot::Created,
                    collection,
                } => {
                    let uid = self.created.clone().ok_or_else(invariant)?;
                    self.allocated(collection, uid)
                }
                Head::Allocated {
                    slot: Slot::Copy,
                    collection,
                } => {
                    let uid = self.copy.clone().ok_or_else(invariant)?;
                    self.allocated(collection, uid)
                }
                Head::Allocated {
                    slot: Slot::Moved(_),
                    collection,
                } => {
                    let fresh = self.moved.as_ref().ok_or_else(invariant)?;
                    FamilyGuard {
                        collection: collection.clone(),
                        loaded: fresh
                            .iter()
                            .map(|u| format!("{collection}/{}", crate::edit::file_name(u)))
                            .collect(),
                        parent_uid: fresh[0].clone(),
                        parent_aliases: BTreeSet::new(),
                    }
                }
            });
        }
        Ok(out)
    }

    /// The guard of a new head and the members written with it.
    fn allocated(&self, collection: &str, uid: String) -> FamilyGuard {
        let loaded = std::iter::once(&uid)
            .chain(&self.member_copies)
            .map(|u| format!("{collection}/{}", crate::edit::file_name(u)))
            .collect();
        FamilyGuard {
            collection: collection.to_owned(),
            loaded,
            parent_uid: uid,
            parent_aliases: BTreeSet::new(),
        }
    }
}

/// The parent links of the resource's task.
pub(super) fn own_parent_links(cal: &crate::ical::Calendar) -> Vec<String> {
    crate::model::own::master_todo(cal).map_or_else(Vec::new, crate::model::own::parent_links)
}
