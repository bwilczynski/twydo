//! The journal entry of a change to several tasks (bulk edit design, section 8). Each task is
//! edited as an ordinary operation would; what differs is how the results are joined: one UID
//! mapping, every creation before any removal, no hold on a file the entry writes, and a guard
//! for each family.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use chrono::{DateTime, Utc};

use super::WriteError;
use super::journal::{BulkDone, FamilyGuard, Write};
use super::own_plan::{OwnPlan, own_parent_links};
use super::plan::{Plan, Planner, create};
use crate::edit::own as edit;
use crate::edit::{BulkChange, file_name, new_uid};
use crate::own::Head;
use crate::own::bulk::{Sorted, Step, sort_all, tag_changes};
use crate::own::effects::Cx;
use crate::views::Snapshot;

pub(super) fn plan(
    planner: &Planner<'_>,
    snap: &Snapshot,
    uids: &[String],
    change: &BulkChange,
    now: DateTime<Utc>,
) -> Result<OwnPlan, WriteError> {
    let sorted = sort_all(&Cx::new(snap, now), uids, change).map_err(WriteError::Blocked)?;
    let uid = |i: usize| snap.tasks[i].uid.clone();

    // One mapping over the whole set, so that references between the families follow too.
    let mut map: BTreeMap<String, String> = BTreeMap::new();
    for part in sorted.parts.iter().filter(|p| p.step == Step::Relocate) {
        for m in &part.fx.changed {
            map.insert(uid(m.idx), new_uid());
        }
    }

    let (mut creates, mut updates, mut removes) = (Vec::new(), Vec::new(), Vec::new());
    let mut notices = Vec::new();
    let mut changed_uids = Vec::new();
    let mut moved = Vec::new();
    let mut fresh_families = Vec::new();
    for part in &sorted.parts {
        let old = uid(part.idx);
        let t = planner.target(snap, &old)?;
        match (part.step, change) {
            (Step::Relocate, BulkChange::MoveTo(to)) => {
                let mut fresh = Vec::new();
                for (n, m) in part.fx.changed.iter().enumerate() {
                    let old = uid(m.idx);
                    let t = planner.target(snap, &old)?;
                    let new = map[&old].clone();
                    let cal = match n {
                        // A subtask leaves its parent behind.
                        0 if !own_parent_links(&t.cal).is_empty() => {
                            edit::moved_out(&t.cal, &map, now)?
                        }
                        _ => edit::moved(&t.cal, &map, now)?,
                    };
                    creates.push(create(to, &new, &cal)?);
                    removes.push(t.remove());
                    moved.push((old, new.clone()));
                    fresh.push(new);
                }
                fresh_families.push(FamilyGuard {
                    collection: to.clone(),
                    parent_uid: fresh[0].clone(),
                    loaded: fresh
                        .iter()
                        .map(|u| format!("{to}/{}", file_name(u)))
                        .collect(),
                    parent_aliases: BTreeSet::new(),
                });
                continue;
            }
            (Step::Outdent, _) => {
                let cal = edit::moved_out(&t.cal, &map, now)?;
                updates.push(t.update(&cal)?);
            }
            (Step::Under(rank), BulkChange::Under(parent)) => {
                let cal = edit::reparented(&t.cal, Some((parent, rank)), now)?;
                updates.push(t.update(&cal)?);
            }
            (Step::Tags, BulkChange::Tags { add, remove }) => {
                let mut cal = t.cal.clone();
                let notes =
                    edit::apply_changes(&mut cal, &tag_changes(add, remove), now, snap.tz())?;
                notices.extend(notes.iter().map(ToString::to_string));
                updates.push(t.update(&cal)?);
            }
            _ => unreachable!("a step of another change"),
        }
        changed_uids.push(old);
    }
    let kind = match change {
        BulkChange::Tags { .. } => "edit",
        BulkChange::MoveTo(_) if !moved.is_empty() => "move",
        BulkChange::MoveTo(_) | BulkChange::Under(_) => "reparent",
    };
    if kind == "move" {
        // Old/new pairs, as in the entry of a single move; a task that kept its UID is its own.
        let kept = sorted.parts.iter().filter(|p| p.step == Step::Outdent);
        let kept: Vec<String> = kept.map(|p| uid(p.idx)).collect();
        let pairs = moved
            .iter()
            .flat_map(|(old, new)| [old.clone(), new.clone()]);
        changed_uids = pairs.collect();
        changed_uids.extend(kept.into_iter().flat_map(|u| [u.clone(), u]));
    }

    let writes: Vec<Write> = creates.into_iter().chain(updates).chain(removes).collect();
    let written: BTreeSet<&str> = writes.iter().map(|w| w.path.as_str()).collect();
    let held: BTreeSet<usize> = sorted
        .parts
        .iter()
        .flat_map(|p| p.fx.holds.clone())
        .collect();
    let mut holds: Vec<(String, String)> = Vec::new();
    for i in held {
        let held = planner.target_at(snap, i)?.hold();
        if !written.contains(held.0.as_str()) {
            holds.push(held);
        }
    }
    let mut families = existing_guards(planner, snap, &sorted, change)?;
    families.extend(fresh_families);
    notices.dedup();
    Ok(OwnPlan {
        plan: Plan {
            families,
            kind,
            uids: changed_uids,
            writes,
            holds,
            sources: Vec::new(),
            source_families: Vec::new(),
            standings: Vec::new(),
        },
        notices,
        bulk: Some(BulkDone {
            moved,
            changed: sorted.changed,
            unchanged: 0,
            skipped: Vec::new(),
        }),
    })
}

/// A guard for each family the entry reads: its head, its members, and the tasks that join it.
/// The other files of the entry are not listed, which would let one of them join unseen.
fn existing_guards(
    planner: &Planner<'_>,
    snap: &Snapshot,
    sorted: &Sorted,
    change: &BulkChange,
) -> Result<Vec<FamilyGuard>, WriteError> {
    let mut paths: HashMap<&str, Vec<usize>> = HashMap::new();
    for (i, t) in snap.tasks.iter().enumerate() {
        paths.entry(&t.uid).or_default().push(i);
    }
    let mut known = BTreeSet::new();
    let mut out = Vec::new();
    for head in sorted.parts.iter().flat_map(|p| &p.fx.heads) {
        let Head::Existing { uid, members } = head else {
            continue;
        };
        if !known.insert(uid) {
            continue;
        }
        let joins = matches!(change, BulkChange::Under(p) if p == uid);
        let joining = sorted.parts.iter().filter(|_| joins);
        let mut loaded = BTreeSet::new();
        for u in std::iter::once(uid).chain(members) {
            for &i in paths.get(u.as_str()).into_iter().flatten() {
                loaded.insert(planner.rel(&snap.tasks[i].path)?);
            }
        }
        for part in joining {
            loaded.insert(planner.rel(&snap.tasks[part.idx].path)?);
        }
        let i = snap.find(uid).expect("a head that was read");
        out.push(FamilyGuard {
            collection: snap.tasks[i].collection.clone(),
            parent_uid: uid.clone(),
            loaded,
            parent_aliases: BTreeSet::new(),
        });
    }
    Ok(out)
}
