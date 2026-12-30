//! The pure planner: the gate and the plan of one operation on a loaded snapshot, with no
//! I/O. [`plan`] produces the [`Prepared`] entry; the [`Writer`](super::Writer) adds what reads
//! the state directory (the collection fence) and the request.

use std::io;
use std::path::{Component, Path};

use chrono::{DateTime, Utc};

use super::journal::{Entry, FORMAT, FamilyGuard, Stage, Write, new_op_id};
use super::queue::Prepared;
use super::{WriteError, io_error};
use crate::admission::Blocked;
use crate::edit::{Op, file_name};
use crate::ical::{self, Calendar};
use crate::own::standing::Planned;
use crate::views::Snapshot;

/// The gate and the plan: the journal entry `op` produces on the files loaded in `snap`,
/// with the holds and family it must find unchanged when it is committed. Reads nothing
/// beyond `snap`. The entry carries no request; the writer stamps it.
pub fn plan(snap: &Snapshot, op: &Op, now: DateTime<Utc>) -> Result<Prepared, WriteError> {
    plan_in(&snap.config.vdir, snap, op, now)
}

/// [`plan`] with the vdir named by the caller (the writer's own) instead of the snapshot's
/// configuration.
pub(super) fn plan_in(
    vdir: &Path,
    snap: &Snapshot,
    op: &Op,
    now: DateTime<Utc>,
) -> Result<Prepared, WriteError> {
    let planner = Planner { vdir };
    crate::admission::check(snap, op, now).map_err(WriteError::Blocked)?;
    let planned = super::own_plan::plan(&planner, snap, op, now)?;
    let plan = planned.plan;
    let notices = planned.notices;
    let holds = plan.holds;
    // The originals of a clone are checked at the commit only: undo and redo check what the
    // entry holds, and must not depend on them.
    let entry = Entry {
        bulk: planned.bulk,
        cut: false,
        format: FORMAT,
        id: new_op_id(now),
        created: now,
        kind: plan.kind.to_string(),
        uids: plan.uids,
        stage: Stage::Prepared,
        inverse_of: None,
        from_queue: None,
        request: None,
        synced: None,
        holds: holds.clone(),
        family: None,
        families: plan.families.clone(),
        writes: plan.writes,
        storage: snap.storage_format(),
        // Set from `Prepared::notices` when the entry is committed.
        notices: Vec::new(),
    };
    Ok(Prepared {
        entry,
        holds: holds.into_iter().chain(plan.sources).collect(),
        family: None,
        families: plan
            .families
            .into_iter()
            .chain(plan.source_families)
            .collect(),
        notices,
        standings: plan.standings,
    })
}

/// Plans operations against one snapshot; the `plan_*` methods of the sibling modules extend it.
pub(super) struct Planner<'a> {
    pub vdir: &'a Path,
}

/// The parts of a journal entry an operation produces.
pub(super) struct Plan {
    pub(super) families: Vec<FamilyGuard>,
    pub(super) kind: &'static str,
    pub(super) uids: Vec<String>,
    pub(super) writes: Vec<Write>,
    /// Loaded files the op reads but does not write (`rel`, loaded bytes): a family member
    /// left as it is. Each must still hold its bytes when the entry is applied.
    pub(super) holds: Vec<(String, String)>,
    /// The originals of a clone, and their family: as `holds` and `families`, but checked only
    /// when the entry is committed.
    pub(super) sources: Vec<(String, String)>,
    pub(super) source_families: Vec<FamilyGuard>,
    /// The subtasks passed over because of their state (`rel`, state); checked at the commit only.
    pub(super) standings: Vec<Planned>,
}

/// The loaded resource an operation targets.
pub(super) struct Target {
    pub(super) collection: String,
    pub(super) rel: String,
    pub(super) source: String,
    pub(super) cal: Calendar,
}

impl Target {
    pub(super) fn update(self, cal: &Calendar) -> Result<Write, WriteError> {
        Ok(Write {
            path: self.rel,
            before: Some(self.source),
            after: Some(text(cal)?),
        })
    }

    pub(super) fn remove(self) -> Write {
        Write {
            path: self.rel,
            before: Some(self.source),
            after: None,
        }
    }

    /// The file is left as it is, but must still hold the loaded bytes.
    pub(super) fn hold(self) -> (String, String) {
        (self.rel, self.source)
    }
}

pub(super) fn text(cal: &Calendar) -> Result<String, WriteError> {
    String::from_utf8(ical::serialize(cal))
        .map_err(|_| io_error(io::ErrorKind::InvalidData, "resource is not UTF-8"))
}

pub(super) fn create(collection: &str, uid: &str, cal: &Calendar) -> Result<Write, WriteError> {
    Ok(Write {
        path: format!("{collection}/{}", file_name(uid)),
        before: None,
        after: Some(text(cal)?),
    })
}

impl Planner<'_> {
    /// `<collection>/<file>` of a loaded task's absolute path.
    pub(super) fn rel(&self, path: &Path) -> Result<String, WriteError> {
        let outside = || {
            io_error(
                io::ErrorKind::InvalidInput,
                format!("{} is not in the vdir", path.display()),
            )
        };
        let rest = path.strip_prefix(self.vdir).map_err(|_| outside())?;
        let parts = rest
            .components()
            .map(|c| match c {
                Component::Normal(s) => s.to_str().ok_or_else(outside),
                _ => Err(outside()),
            })
            .collect::<Result<Vec<&str>, _>>()?;
        if parts.len() != 2 {
            return Err(outside());
        }
        Ok(parts.join("/"))
    }

    pub(super) fn target(&self, snap: &Snapshot, uid: &str) -> Result<Target, WriteError> {
        let i = snap
            .find(uid)
            .ok_or_else(|| WriteError::Blocked(Blocked(format!("no task with UID {uid}"))))?;
        self.target_at(snap, i)
    }

    /// Task `i` itself, whichever other file has its UID.
    pub(super) fn target_at(&self, snap: &Snapshot, i: usize) -> Result<Target, WriteError> {
        let t = &snap.tasks[i];
        let bytes = snap
            .source(&t.path)
            .ok_or_else(|| WriteError::Stale(t.path.clone()))?;
        let bad = |why: String| io_error(io::ErrorKind::InvalidData, why);
        let source = String::from_utf8(bytes.to_vec())
            .map_err(|_| bad(format!("{} is not UTF-8", t.path.display())))?;
        let cal = ical::parse(bytes).map_err(|e| bad(format!("{}: {e}", t.path.display())))?;
        Ok(Target {
            collection: t.collection.clone(),
            rel: self.rel(&t.path)?,
            source,
            cal,
        })
    }
}
