//! The single vdir writer: the journal and the queue behind one `&self` value with no
//! per-call state. Everything that touches the vdir is a method of [`Locked`], which exists
//! only while the exclusive vdir lock is held; per-call values (the time, the request, the
//! live configuration) arrive in a [`Ctx`].

use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};

use super::fsio::VdirLock;
use super::journal::{
    ApplyError, Entry, FORMAT, FromQueue, Journal, RecoveryReport, RequestRef, Stage, Write,
    apply_entry, new_op_id, recover_locked_as,
};
use super::plan;
use super::queue::{self, Item, Kind, Prepared, Queue};
use super::{DrainOutcome, DrainStep, Drained, WriteError, bind_vdir_state, io_error, no_entry};
use crate::admission::{self, Blocked};
use crate::config::Config;
use crate::edit::Op;
use crate::own::standing;
use crate::views::Snapshot;

/// How often a lock wait retries the vdir lock.
const LOCK_RETRY: Duration = Duration::from_millis(25);

/// The values that belong to one call, not to the writer.
pub struct Ctx<'a> {
    /// The time stamped on what the call creates.
    pub now: DateTime<Utc>,
    /// The client request behind the call, stamped on entries and queue items.
    pub request: Option<RequestRef>,
    /// The live configuration a drain gates on (its time zone).
    pub config: &'a Config,
}

/// When the collection-operation fence is checked for a queued item.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Fence {
    /// At enqueue.
    Now,
    /// Left to the drain.
    AtDrain,
}

/// Owns the journal and the queue of one vdir. Holds no per-call state.
#[derive(Debug)]
pub struct Writer {
    pub(super) vdir: PathBuf,
    pub(super) state: PathBuf,
    pub(super) format: crate::config::StorageFormat,
    pub(super) tz: chrono_tz::Tz,
    pub(super) journal: Journal,
}

const _: fn() = || {
    fn sync<T: Sync>() {}
    sync::<Writer>();
};

// Held only so the lock is released when the `Locked` drops.
#[allow(dead_code)]
enum Held<'a> {
    Owned(VdirLock),
    Borrowed(&'a VdirLock),
}

/// The writer with the exclusive vdir lock held: the only way to touch the vdir.
pub struct Locked<'a> {
    writer: &'a Writer,
    _held: Held<'a>,
}

impl Writer {
    /// Binds the vdir's state directory and opens its journal. Runs no recovery and takes no
    /// lock.
    pub fn open(cfg: &Config) -> Result<Writer, WriteError> {
        let vdir = cfg.vdir.clone();
        let state = bind_vdir_state(&cfg.state_dir(), &vdir)?;
        let journal = Journal::open(&state)?;
        Ok(Writer {
            vdir,
            state,
            format: cfg.storage.format,
            tz: cfg.tz(),
            journal,
        })
    }

    /// The storage format this writer is bound to.
    pub fn storage(&self) -> crate::config::StorageFormat {
        self.format
    }

    /// Pending work made under the other storage format is held, never replayed or added to
    /// (call 9): nothing new is admitted beside it. Checked before a write, queue item or
    /// list operation is stored.
    pub fn refuse_foreign(&self) -> Result<(), WriteError> {
        match super::journal::foreign_pending(&self.state, self.format)? {
            super::journal::Foreign::One(origin) => Err(WriteError::Blocked(Blocked(
                super::journal::pending_refusal(origin),
            ))),
            super::journal::Foreign::Mixed(all) => Err(WriteError::Blocked(Blocked(format!(
                "pending records of both storage formats were found ({}); nothing is applied \
                 or discarded: resolve them with the stuck-operation procedure",
                all.join(", ")
            )))),
            super::journal::Foreign::None | super::journal::Foreign::Unreadable(_) => Ok(()),
        }
    }

    /// A record made under another format is neither applied nor reverted here.
    pub fn check_tag(
        &self,
        tag: crate::config::StorageFormat,
        what: &str,
        verb: &str,
    ) -> Result<(), WriteError> {
        if tag == self.format {
            return Ok(());
        }
        Err(WriteError::Blocked(Blocked(format!(
            "{what} was made under the {} format; {verb} it there",
            tag.name()
        ))))
    }

    pub fn vdir(&self) -> &Path {
        &self.vdir
    }

    /// The per-vdir state directory holding the journal, the queue and the lock.
    pub fn state_dir(&self) -> &Path {
        &self.state
    }

    /// The gate and the plan of `op` on `snap` under this writer's vdir and policy: no I/O and
    /// no fence check. The entry carries no request.
    pub fn plan(
        &self,
        snap: &Snapshot,
        op: &Op,
        now: DateTime<Utc>,
    ) -> Result<Prepared, WriteError> {
        plan::plan_in(&self.vdir, snap, op, now)
    }

    /// The vdir lock, retried every 25 ms for up to `wait`; `None` if it stayed held.
    pub fn lock(&self, wait: Duration) -> Result<Option<Locked<'_>>, WriteError> {
        let deadline = Instant::now() + wait;
        loop {
            if let Some(lock) = VdirLock::try_exclusive(&self.state)? {
                return Ok(Some(Locked {
                    writer: self,
                    _held: Held::Owned(lock),
                }));
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Ok(None);
            }
            std::thread::sleep(left.min(LOCK_RETRY));
        }
    }

    /// The vdir lock, blocking until it is free.
    pub fn lock_waiting(&self) -> Result<Locked<'_>, WriteError> {
        Ok(Locked {
            writer: self,
            _held: Held::Owned(VdirLock::exclusive(&self.state)?),
        })
    }

    /// A lock the caller already holds (the sync runner's). `held` must be the exclusive lock
    /// of this writer's state directory.
    pub(crate) fn with_lock<'a>(&'a self, held: &'a VdirLock) -> Locked<'a> {
        Locked {
            writer: self,
            _held: Held::Borrowed(held),
        }
    }

    /// Queues `kind`: builds the item from `ctx`, checks the collection fence when `fence` is
    /// [`Fence::Now`], and pushes it.
    pub fn enqueue(
        &self,
        kind: Kind,
        label: &str,
        origin: &str,
        fence: Fence,
        ctx: &Ctx<'_>,
    ) -> Result<Item, WriteError> {
        let item = Item {
            format: queue::FORMAT,
            id: queue::new_id(ctx.now),
            created: ctx.now,
            origin: queue::origin(origin),
            label: label.to_string(),
            request: ctx.request.clone(),
            storage: self.format,
            kind,
        };
        self.push(&item, fence)?;
        Ok(item)
    }

    /// The collection fence for a write about to be queued or applied: refuses while a
    /// collection operation is unfinished when `fence` is [`Fence::Now`]; [`Fence::AtDrain`]
    /// leaves it to the drain. The one implementation `enqueue` and `push` share; a caller
    /// calls it before [`Writer::plan`] so the fence is reported before the gate.
    pub fn check_fence(&self, fence: Fence) -> Result<(), WriteError> {
        if fence == Fence::Now {
            crate::lists::operation::ensure_idle(&self.state)?;
        }
        Ok(())
    }

    /// Pushes a ready item, keeping its `created`, `origin` and `label` (which
    /// [`Writer::enqueue`] would overwrite); `History` re-queues a cancelled item with it. The
    /// fence is checked by [`Writer::check_fence`] (`Queue::push` does not check it).
    pub(super) fn push(&self, item: &Item, fence: Fence) -> Result<(), WriteError> {
        self.check_tag(item.storage, "the queued edit", "finish")?;
        if let Kind::Op { prepared, .. } = &item.kind {
            self.check_tag(prepared.entry.storage, "the planned edit", "commit")?;
        }
        self.refuse_foreign()?;
        self.check_fence(fence)?;
        Queue::open(&self.state)?.push(item)?;
        Ok(())
    }

    /// The queued form of reverting journal entry `entry`.
    pub fn revert_item(&self, entry: &str) -> Result<Kind, WriteError> {
        let e = self.journal.get(entry)?.ok_or_else(|| no_entry(entry))?;
        self.check_tag(e.storage, &format!("operation {entry}"), "undo")?;
        check_whole(&e)?;
        let writes = e
            .writes
            .iter()
            .rev()
            .map(|w| Write {
                path: w.path.clone(),
                before: w.after.clone(),
                after: w.before.clone(),
            })
            .collect();
        Ok(Kind::Revert {
            entry: entry.to_string(),
            writes,
        })
    }

    /// Withdraws a queued item no drain has claimed; `false` when one has.
    pub fn cancel(&self, item: &Item, ctx: &Ctx<'_>) -> Result<bool, WriteError> {
        self.check_tag(item.storage, "the queued edit", "withdraw")?;
        Ok(Queue::open(&self.state)?.cancel_by(item, ctx.request.clone(), ctx.now)?)
    }

    /// The file at vdir-relative `rel` must hold `want` (`None`: must not exist).
    pub(super) fn check_holds(&self, rel: &str, want: Option<&str>) -> Result<(), WriteError> {
        if self.read(rel)?.as_deref() == want.map(str::as_bytes) {
            Ok(())
        } else {
            Err(WriteError::Stale(self.vdir.join(rel)))
        }
    }

    /// The bytes of the file at vdir-relative `rel`, or `None` without one.
    fn read(&self, rel: &str) -> io::Result<Option<Vec<u8>>> {
        match fs::read(self.vdir.join(rel)) {
            Ok(b) => Ok(Some(b)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    }
}

/// Refuses to revert an entry that a deleted list took writes from.
fn check_whole(e: &Entry) -> Result<(), WriteError> {
    if e.cut {
        return Err(WriteError::Blocked(Blocked(
            "a list this changed was deleted; it cannot be undone or redone".into(),
        )));
    }
    Ok(())
}

/// `path` must be a plain `<collection>/<file>` vdir-relative path.
fn check_plain_path(path: &str) -> Result<(), WriteError> {
    let plain = Path::new(path).components().count() == 2
        && Path::new(path)
            .components()
            .all(|c| matches!(c, Component::Normal(_)));
    if plain {
        Ok(())
    } else {
        Err(io_error(
            io::ErrorKind::InvalidInput,
            format!("{path} is not a <collection>/<file> path"),
        ))
    }
}

/// Whether `prepared` deals with every task `op` changes on the files of `snap`. A plan made by
/// an earlier version may pass over a subtask that would now be changed.
pub(super) fn covers(snap: &Snapshot, op: &Op, prepared: &Prepared) -> Result<(), WriteError> {
    let e = crate::own::effects(snap, op, prepared.entry.created).map_err(WriteError::Blocked)?;
    let vdir = &snap.config.vdir;
    for m in &e.changed {
        let path = &snap.tasks[m.idx].path;
        let rel = path.strip_prefix(vdir).unwrap_or(path).to_string_lossy();
        let written = prepared.entry.writes.iter().any(|w| w.path == rel);
        if !written && prepared.holds.iter().all(|(held, _)| *held != rel) {
            return Err(WriteError::Stale(path.clone()));
        }
    }
    Ok(())
}

/// Whether the files of `snap` still allow `op` as `prepared` has it.
fn still_allowed(snap: &Snapshot, op: &Op, prepared: &Prepared) -> Result<(), WriteError> {
    admission::check(snap, op, prepared.entry.created).map_err(WriteError::Blocked)?;
    covers(snap, op, prepared)
}

impl Locked<'_> {
    /// The writer this lock belongs to.
    pub fn writer(&self) -> &Writer {
        self.writer
    }

    /// Recovery under the held lock.
    pub fn recover(&self) -> Result<RecoveryReport, WriteError> {
        recover_locked_as(&self.writer.vdir, &self.writer.journal, self.writer.format).map_err(
            |e| match e.kind() {
                // Unfinished legacy work under the new format: a refusal, not a failure.
                io::ErrorKind::PermissionDenied => WriteError::Blocked(Blocked(e.to_string())),
                _ => e.into(),
            },
        )
    }

    /// Commits a prepared entry: refused while a collection operation is unfinished, unless
    /// the journal is clear and every file it reads or writes still holds the bytes it was
    /// planned on. The entry gets a fresh id, `ctx.now` and `ctx.request`.
    pub fn commit(&self, mut p: Prepared, ctx: &Ctx<'_>) -> Result<String, WriteError> {
        self.writer
            .check_tag(p.entry.storage, "the planned edit", "commit")?;
        crate::lists::operation::ensure_idle(&self.writer.state)?;
        p.entry.request = ctx.request.clone();
        self.commit_inner(p, None, ctx.now)
    }

    /// Whether the files as they are now still allow `op`, as the drain asks of a queued edit: a
    /// task may have become read-only through a file the edit does not touch.
    pub fn check_now(&self, op: &Op, p: &Prepared, ctx: &Ctx<'_>) -> Result<(), WriteError> {
        let w = self.writer;
        let report = crate::vdir::load_as(&w.vdir, w.format, w.tz)?;
        still_allowed(&Snapshot::new(report, ctx.config.clone()), op, p)
    }

    /// [`Locked::commit`] without the fence check; names the queued item it carries out.
    pub(super) fn commit_inner(
        &self,
        p: Prepared,
        from_queue: Option<FromQueue>,
        now: DateTime<Utc>,
    ) -> Result<String, WriteError> {
        self.writer
            .check_tag(p.entry.storage, "the planned edit", "commit")?;
        self.check_not_stuck()?;
        for w in &p.entry.writes {
            self.writer.check_holds(&w.path, w.before.as_deref())?;
        }
        for (rel, source) in &p.holds {
            self.writer.check_holds(rel, Some(source))?;
        }
        if let Some(rel) = standing::moved(&p.standings, |rel| self.writer.read(rel))? {
            return Err(WriteError::Stale(self.writer.vdir.join(rel)));
        }
        self.writer
            .check_families(p.family.iter().chain(&p.families))?;
        let mut entry = p.entry;
        entry.notices = p.notices;
        entry.id = new_op_id(now);
        entry.created = now;
        entry.from_queue = from_queue;
        self.run(entry)
    }

    /// Reverts entry `entry` with a new entry (writes swapped and reversed, `inverse_of` =
    /// `entry`). Every file must still hold what `entry` wrote.
    pub fn revert(&self, entry: &str, ctx: &Ctx<'_>) -> Result<String, WriteError> {
        self.revert_inner(entry, None, ctx.request.clone(), ctx.now)
    }

    /// A revert's work; `from_queue` names the queued item it carries out.
    pub(super) fn revert_inner(
        &self,
        id: &str,
        from_queue: Option<FromQueue>,
        request: Option<RequestRef>,
        now: DateTime<Utc>,
    ) -> Result<String, WriteError> {
        let w = self.writer;
        self.check_not_stuck()?;
        let e = w.journal.get(id)?.ok_or_else(|| no_entry(id))?;
        w.check_tag(e.storage, &format!("operation {id}"), "undo")?;
        check_whole(&e)?;
        if e.stage != Stage::Applied {
            return Err(io_error(
                io::ErrorKind::InvalidInput,
                format!("operation {id} was not applied"),
            ));
        }
        for write in &e.writes {
            w.check_holds(&write.path, write.after.as_deref())?;
        }
        let (family, families) = revert_guards(&e);
        w.check_families(family.iter().chain(&families))?;
        for (rel, content) in &e.holds {
            w.check_holds(rel, Some(content))?;
        }
        let writes = e
            .writes
            .iter()
            .rev()
            .map(|w| Write {
                path: w.path.clone(),
                before: w.after.clone(),
                after: w.before.clone(),
            })
            .collect();
        self.run(Entry {
            bulk: None,
            cut: false,
            notices: Vec::new(),
            format: FORMAT,
            id: new_op_id(now),
            created: now,
            kind: e.kind,
            uids: e.uids,
            stage: Stage::Prepared,
            inverse_of: Some(id.to_string()),
            from_queue,
            request,
            synced: None,
            holds: e.holds,
            family,
            families,
            writes,
            storage: e.storage,
        })
    }

    /// Writes one file through the journal (kind "resolve") without the gate: it restores a
    /// version that 2Do or Twydo already wrote. `path` is vdir-relative
    /// (`<collection>/<file>`). Refused with [`WriteError::Stale`] unless the file holds
    /// `expect` (`None`: must not exist). `content` `None` deletes the file.
    pub fn restore(
        &self,
        path: &str,
        expect: Option<&str>,
        content: Option<&str>,
        uids: Vec<String>,
        ctx: &Ctx<'_>,
    ) -> Result<String, WriteError> {
        check_plain_path(path)?;
        let entry = Entry {
            bulk: None,
            cut: false,
            notices: Vec::new(),
            format: FORMAT,
            id: new_op_id(ctx.now),
            created: ctx.now,
            kind: "resolve".to_string(),
            uids,
            stage: Stage::Prepared,
            inverse_of: None,
            from_queue: None,
            request: ctx.request.clone(),
            synced: None,
            holds: Vec::new(),
            family: None,
            families: Vec::new(),
            storage: self.writer.format,
            writes: vec![Write {
                path: path.to_string(),
                before: expect.map(str::to_string),
                after: content.map(str::to_string),
            }],
        };
        self.check_not_stuck()?;
        self.writer.check_holds(path, expect)?;
        self.run(entry)
    }

    /// Marks the unfinished entry `id` Abandoned so writes can continue. Its files are left as
    /// they are. Deliberately allowed for a prepared entry of either storage format: it is the
    /// user's explicit manual escape hatch, and nothing is ever discarded automatically. `false` when the entry was already `Abandoned`.
    pub fn abandon(&self, id: &str) -> Result<bool, WriteError> {
        let e = self.writer.journal.get(id)?.ok_or_else(|| no_entry(id))?;
        if e.stage == Stage::Abandoned {
            return Ok(false);
        }
        if e.stage != Stage::Prepared {
            return Err(io_error(
                io::ErrorKind::InvalidInput,
                format!("operation {id} is not unfinished"),
            ));
        }
        self.writer.journal.set_stage(id, Stage::Abandoned)?;
        Ok(true)
    }

    /// Commits the queued items, oldest first: [`Locked::drain_steps`] without the refusal
    /// errors.
    pub fn drain(&self, ctx: &Ctx<'_>) -> Result<Vec<Drained>, WriteError> {
        Ok(self
            .drain_steps(ctx)?
            .into_iter()
            .map(|s| s.drained)
            .collect())
    }

    /// Drains the queue (spec §6.3): per item, in id order, skip what a journal entry already
    /// names, skip what was cancelled, re-gate on the current files and commit what was
    /// planned. A refused item is recorded and the drain goes on; a stuck journal or I/O error
    /// stops it, leaving the item claimed, and is the error only if nothing drained.
    pub(crate) fn drain_steps(&self, ctx: &Ctx<'_>) -> Result<Vec<DrainStep>, WriteError> {
        let w = self.writer;
        let now = ctx.now;
        // Work made under the other format is neither applied nor refused: it stays queued
        // until a start under its own format finishes it.
        w.refuse_foreign()?;
        if let Err(fence) = crate::lists::operation::ensure_idle(&w.state) {
            return self.refuse_fenced(fence, now);
        }
        let queue = Queue::open(&w.state)?;
        let mut report = crate::vdir::load_as(&w.vdir, w.format, w.tz)?;
        let mut steps: Vec<DrainStep> = Vec::new();
        for item in queue.list()? {
            if let Some(entry) = w.journal.by_queue_id(&item.id)? {
                let outcome = if entry.stage == Stage::Prepared {
                    // An interrupted commit is not yet applied. Finish recovery before
                    // dropping its claim, and refresh the gate's view for dependent items.
                    if let Err(e) = self.check_not_stuck() {
                        if steps.is_empty() {
                            return Err(e);
                        }
                        break;
                    }
                    report = crate::vdir::load_as(&w.vdir, w.format, w.tz)?;
                    DrainOutcome::Applied(entry.id)
                } else {
                    DrainOutcome::AlreadyApplied(entry.id)
                };
                queue.done(&item.id)?;
                steps.push(DrainStep::new(item, outcome));
                continue;
            }
            if !queue.claim(&item.id)? {
                continue;
            }
            if queue.is_refused(&item.id)? {
                // A crash inside `Queue::refuse` left both the claim and the refusal.
                queue.done(&item.id)?;
                continue;
            }
            let from_queue = FromQueue {
                id: item.id.clone(),
                queued: item.created,
            };
            let result = match &item.kind {
                Kind::Op { op, prepared } => {
                    let mut prepared = prepared.clone();
                    prepared.entry.request = item.request.clone();
                    let snap = Snapshot::new(report.clone(), ctx.config.clone());
                    still_allowed(&snap, op, &prepared)
                        .and_then(|()| self.commit_inner(prepared, Some(from_queue), now))
                }
                Kind::Revert { entry, .. } => {
                    self.revert_inner(entry, Some(from_queue), item.request.clone(), now)
                }
            };
            match result {
                Ok(id) => {
                    queue.done(&item.id)?;
                    if let Some(entry) = w.journal.get(&id)? {
                        report.overlay_writes(&w.vdir, &entry.writes);
                    }
                    steps.push(DrainStep::new(item, DrainOutcome::Applied(id)));
                }
                Err(e @ (WriteError::Stuck(_) | WriteError::Io(_))) => {
                    if steps.is_empty() {
                        return Err(e);
                    }
                    break;
                }
                Err(e) => {
                    let reason = e.to_string();
                    let stale = matches!(e, WriteError::Stale(_));
                    queue.refuse(&item, &reason, stale, now)?;
                    steps.push(DrainStep {
                        drained: Drained {
                            item,
                            outcome: DrainOutcome::Refused(reason),
                        },
                        error: Some(e),
                    });
                }
            }
        }
        Ok(steps)
    }

    /// The drain while an unfinished collection operation fences writes: the queued items
    /// that write in its list are refused with the fence's message (they were queued during
    /// the list job: one beginning refuses while its list has queued edits), the others wait
    /// for the operation to be reconciled. The fence's error when nothing was refused.
    fn refuse_fenced(
        &self,
        fence: io::Error,
        now: DateTime<Utc>,
    ) -> Result<Vec<DrainStep>, WriteError> {
        let w = self.writer;
        let Ok(Some(collection)) = crate::lists::operation::fenced_collection(&w.state) else {
            return Err(fence.into());
        };
        let reason = fence.to_string();
        let queue = Queue::open(&w.state)?;
        let mut steps = Vec::new();
        for item in queue.list()? {
            let in_list = item.writes().iter().any(|write| {
                Path::new(&write.path)
                    .components()
                    .next()
                    .is_some_and(|c| c.as_os_str() == collection.as_str())
            });
            // An item a journal entry names was committed: the next drain finishes it.
            if !in_list || w.journal.by_queue_id(&item.id)?.is_some() {
                continue;
            }
            if !queue.claim(&item.id)? {
                continue;
            }
            queue.refuse(&item, &reason, false, now)?;
            steps.push(DrainStep::new(item, DrainOutcome::Refused(reason.clone())));
        }
        if steps.is_empty() {
            return Err(fence.into());
        }
        Ok(steps)
    }

    /// The journal protocol: prepare, apply, mark applied. A conflict leaves the entry
    /// Prepared, which blocks later writes until it is abandoned.
    pub(super) fn run(&self, mut e: Entry) -> Result<String, WriteError> {
        let w = self.writer;
        w.check_tag(e.storage, "the entry", "commit")?;
        // Inverses can recreate resources too. Refuse existing identity collisions
        // before preparing any entry, so a stale undo cannot block unrelated writes.
        super::journal::check_create_identities(&w.vdir, &e).map_err(|err| match err {
            ApplyError::Conflict { path } => WriteError::Stale(w.vdir.join(path)),
            ApplyError::Io(err) => WriteError::Io(err),
            err => io_error(io::ErrorKind::InvalidInput, err.to_string()),
        })?;
        // The exclusive vdir lock serializes commits across stores and processes. A drain
        // passes the same `now` for every item, so persist a strictly increasing commit
        // time rather than letting reconciliation break ties with random journal ids.
        if let Some(last) = w.journal.list()?.iter().map(|e| e.created).max()
            && last >= e.created
        {
            e.created = last
                .checked_add_signed(chrono::Duration::nanoseconds(1))
                .ok_or_else(|| {
                    io_error(io::ErrorKind::InvalidData, "journal commit time overflow")
                })?;
        }
        w.journal.prepare(&e)?;
        match apply_entry(&w.vdir, &e) {
            Ok(()) => {}
            Err(ApplyError::Io(err)) => return Err(err.into()),
            Err(err) => return Err(WriteError::Stuck(format!("{} ({err})", e.id))),
        }
        w.journal.set_stage(&e.id, Stage::Applied)?;
        Ok(e.id)
    }

    /// Recovery under the held lock; any entry it cannot finish blocks the write.
    pub(super) fn check_not_stuck(&self) -> Result<(), WriteError> {
        let report = self.recover()?;
        if report.stuck.is_empty() {
            return Ok(());
        }
        let list: Vec<String> = report
            .stuck
            .iter()
            .map(|(id, why)| format!("{id} ({why})"))
            .collect();
        Err(WriteError::Stuck(list.join("; ")))
    }
}

/// The family guards a revert of `e` checks. Call 13: on the new format a family head's member
/// set is guarded only when the original op changed that membership; a sibling another device
/// added meanwhile does not block undoing an edit, a reorder or a plain completion.
pub(super) fn revert_guards(
    e: &Entry,
) -> (
    Option<super::journal::FamilyGuard>,
    Vec<super::journal::FamilyGuard>,
) {
    if e.storage == crate::config::StorageFormat::New && !changes_membership(e) {
        (None, Vec::new())
    } else {
        (e.family.clone(), e.families.clone())
    }
}

/// Whether an entry made under the new format changed a family's member set: it created or
/// deleted a resource (a create, a delete, a move, a completion that made copies) or relinked
/// a task to another parent.
fn changes_membership(e: &Entry) -> bool {
    e.kind == "reparent"
        || e.writes
            .iter()
            .any(|w| w.before.is_none() || w.after.is_none())
        || e.kind == super::journal::RESTORE && e.writes.iter().any(relinks)
}

/// Whether the two versions have other parents, or one of them cannot be read or has no UID:
/// then only the other is a task that others can belong to.
fn relinks(w: &Write) -> bool {
    let links = |text: &Option<String>| {
        let cal = crate::ical::parse(text.as_ref()?.as_bytes()).ok()?;
        let todo = crate::model::own::master_todo(&cal)?;
        let uid = todo.prop("UID")?.value.trim().to_string();
        (!uid.is_empty()).then(|| (uid, crate::model::own::parent_links(todo)))
    };
    match (links(&w.before), links(&w.after)) {
        (Some(before), Some(after)) => before != after,
        _ => true,
    }
}

impl Writer {
    /// Refuse with [`WriteError::Stale`] (naming the file) if a list now holds an item of one
    /// of the parents that was not loaded. The caller holds the lock.
    pub(super) fn check_families<'a>(
        &self,
        families: impl IntoIterator<Item = &'a super::journal::FamilyGuard>,
    ) -> Result<(), WriteError> {
        super::journal::check_families(&self.vdir, families).map_err(|err| match err {
            super::journal::ApplyError::Conflict { path } => {
                WriteError::Stale(self.vdir.join(path))
            }
            super::journal::ApplyError::Io(err) => err.into(),
            err => super::io_error(std::io::ErrorKind::InvalidInput, err.to_string()),
        })
    }
}
