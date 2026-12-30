//! The operation journal and crash recovery. See `docs/architecture.md` (The operation journal).

use std::collections::{BTreeSet, HashMap};
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use super::fsio::{VdirLock, remove_durable, sync_dir, write_atomic, write_atomic_if};

/// The kind of an entry that brings tasks back from a backup.
pub const RESTORE: &str = "restore";

/// Current journal entry format.
pub const FORMAT: u32 = 1;

/// Lifecycle stage of a journal entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Stage {
    /// Recorded before any vdir write; recovery rolls it forward.
    Prepared,
    /// Every write is on disk.
    Applied,
    /// Given up on; recovery ignores it.
    Abandoned,
}

/// One operation: the full before/after content of every file it touches.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    pub format: u32,
    pub id: String,
    pub created: DateTime<Utc>,
    pub kind: String,
    pub uids: Vec<String>,
    pub stage: Stage,
    pub inverse_of: Option<String>,
    /// When a sync confirmed the server holds this entry's result.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub synced: Option<DateTime<Utc>>,
    pub writes: Vec<Write>,
    /// Read dependencies (vdir-relative path, exact contents), never sync mutations.
    /// Optional for older entries. Revalidated on recovery and retained by inverses.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub holds: Vec<(String, String)>,
    /// Family membership dependency, retained by inverses and checked on recovery.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub family: Option<FamilyGuard>,
    /// Additional membership dependencies, including both sides of relocation.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub families: Vec<FamilyGuard>,
    /// The queued item this entry was drained from, so it is applied at most once.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_queue: Option<FromQueue>,
    /// The client request that produced this entry (the daemon's idempotency record).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request: Option<RequestRef>,
    /// The storage format the entry was made under; absent means legacy. An entry is only
    /// ever applied, undone or synced by a daemon bound to the same format.
    #[serde(
        default,
        skip_serializing_if = "crate::config::StorageFormat::is_legacy"
    )]
    pub storage: crate::config::StorageFormat,
    /// What the write changed from what was asked (`edit::own::Notice` display texts), kept so
    /// a retried request gets them back. Empty on the legacy format.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notices: Vec<String>,
    /// Deleting a list took some of its writes away (see [`Journal::retire_collection`]). What
    /// is left can no longer be reverted: undoing half a move would lose the task.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub cut: bool,
    /// Set on an edit of several tasks, never on its inverse: what became of them, so that a
    /// retried request gets the same answer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bulk: Option<BulkDone>,
}

/// What an edit of several tasks did. The numbers count the tasks it was asked for.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BulkDone {
    /// The old and the new UID of every task that changed lists, subtasks included.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub moved: Vec<(String, String)>,
    pub changed: usize,
    pub unchanged: usize,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skipped: Vec<BulkSkip>,
}

/// A task that an edit of several left out.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BulkSkip {
    pub uid: String,
    pub kind: SkipKind,
    pub reason: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SkipKind {
    ReadOnly,
    TooManyTags,
}

impl BulkDone {
    /// `skipped 3 (2 read-only, 1 with too many tags)`; `None` when nothing was.
    pub fn skipped_text(&self) -> Option<String> {
        let of = |kind| self.skipped.iter().filter(|s| s.kind == kind).count();
        let kinds = [
            (of(SkipKind::ReadOnly), "read-only"),
            (of(SkipKind::TooManyTags), "with too many tags"),
        ];
        let kinds: Vec<_> = kinds.into_iter().filter(|(n, _)| *n > 0).collect();
        let why = match kinds.as_slice() {
            [] => return None,
            [(_, word)] => word.to_string(),
            all => {
                let each: Vec<String> = all.iter().map(|(n, w)| format!("{n} {w}")).collect();
                each.join(", ")
            }
        };
        Some(format!("skipped {} ({why})", self.skipped.len()))
    }
}

impl Entry {
    /// The task that an operation planned as this entry leaves: its UID after the write and the
    /// revision of its file. A move, and a save that changed the list, give it a new UID. `None`
    /// for a delete, an inverse, an edit of several tasks, and an operation that does not write
    /// the task itself.
    pub fn task_after(&self) -> Option<(&str, String)> {
        if self.inverse_of.is_some() || self.bulk.is_some() {
            return None;
        }
        let at = match self.kind.as_str() {
            // The old UID, then the new one; the files are made before the old ones go.
            "move" => 1,
            "save" if self.writes.first()?.before.is_none() => 1,
            "create" | "insert" | "clone" | "edit" | "save" | "reparent" | "reorder"
            | "complete" | "cancel" | "reopen" => 0,
            _ => return None,
        };
        let uid = self.uids.get(at)?;
        self.writes.iter().find_map(|w| {
            let text = w.after.as_ref()?;
            let cal = crate::ical::parse(text.as_bytes()).ok()?;
            let mut tasks = cal.root.children_named("VTODO");
            tasks
                .any(|t| t.prop("UID").is_some_and(|p| p.value.trim() == uid))
                .then(|| (uid.as_str(), crate::views::rev_of(text.as_bytes())))
        })
    }
}

/// Names the client request behind an entry or queued item: the session and the request id
/// it chose, so a retried request finds its earlier result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RequestRef {
    pub session: String,
    pub request_id: String,
}

/// Names the write-queue item an entry came from, and when it was queued.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FromQueue {
    pub id: String,
    pub queued: DateTime<Utc>,
}

/// Loaded family paths. The operation's own paths may be absent after a deletion;
/// byte dependencies guard existing members while this guard rejects new members.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FamilyGuard {
    pub collection: String,
    pub parent_uid: String,
    pub loaded: BTreeSet<String>,
    /// More parents of the same list guarded with the same loaded paths: one guard for all of
    /// them keeps the entry of a large restore small.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub parent_aliases: BTreeSet<String>,
}

/// One file write. `path` is relative to the vdir (`<collection>/<file>.ics`);
/// `None` means the file is absent.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Write {
    pub path: String,
    pub before: Option<String>,
    pub after: Option<String>,
}

/// Why an entry could not be applied.
#[derive(Debug, thiserror::Error)]
pub enum ApplyError {
    /// The file holds neither the `before` nor the `after` content.
    #[error("conflict: {path} holds neither the expected before nor after content")]
    Conflict { path: String },
    /// The write path is absolute or escapes the vdir.
    #[error("invalid write path: {0}")]
    InvalidPath(String),
    #[error(transparent)]
    Io(#[from] io::Error),
}

/// Returns a new operation id, `<YYYYMMDDTHHMMSSZ>-<8 hex>`.
pub fn new_op_id(now: DateTime<Utc>) -> String {
    let rand = uuid::Uuid::new_v4().simple().to_string();
    format!("{}-{}", now.format("%Y%m%dT%H%M%SZ"), &rand[..8])
}

/// The journal directory, `<state>/journal/`, one `<id>.json` per entry.
#[derive(Debug, Clone)]
pub struct Journal {
    dir: PathBuf,
}

fn valid_id(id: &str) -> io::Result<()> {
    if id.is_empty()
        || id.starts_with('.')
        || !id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("invalid journal entry id: {id:?}"),
        ));
    }
    Ok(())
}

impl Journal {
    /// The state directory this journal lives in.
    pub fn state_dir(&self) -> &Path {
        self.dir.parent().expect("journal state directory")
    }

    /// Opens the journal under `state_dir`, creating `<state>/journal/` if needed.
    pub fn open(state_dir: &Path) -> io::Result<Journal> {
        let dir = state_dir.join("journal");
        if !dir.is_dir() {
            fs::create_dir_all(&dir)?;
            sync_dir(state_dir)?;
        }
        Ok(Journal { dir })
    }

    /// The journal if its directory exists; creates nothing.
    pub fn existing(state_dir: &Path) -> Option<Journal> {
        let dir = state_dir.join("journal");
        dir.is_dir().then_some(Journal { dir })
    }

    fn path(&self, id: &str) -> io::Result<PathBuf> {
        valid_id(id)?;
        Ok(self.dir.join(format!("{id}.json")))
    }

    fn store(&self, e: &Entry) -> io::Result<()> {
        let bytes = serde_json::to_vec_pretty(e).map_err(io::Error::other)?;
        write_atomic(&self.path(&e.id)?, &bytes)
    }

    /// Records `e` durably. Call before touching the vdir. An entry for a client request is
    /// also indexed by it (`by-request/`, see [`Journal::by_request`]), before the entry
    /// itself: a crash in between leaves an index naming no entry, which reads as a miss. If
    /// the index cannot be written the call fails and nothing is stored: an indexed journal
    /// does not scan on a miss, so an unindexed entry would let a resend apply twice. (A
    /// journal whose index cannot be built at all is scanned instead, and needs no index.)
    pub fn prepare(&self, e: &Entry) -> io::Result<()> {
        if let Some(r) = &e.request
            && self.ensure_indexed()
        {
            self.index_request(&r.request_id, &e.id)?;
        }
        self.store(e)
    }

    fn index_dir(&self) -> PathBuf {
        self.dir.join("by-request")
    }

    /// Is the request index complete (built from every entry that existed, and kept since)?
    fn indexed(&self) -> bool {
        self.index_dir().join(".complete").is_file()
    }

    /// Builds the request index once for a journal that has none (one from before it): a
    /// scan of the entries that parse, then a marker. Returns whether the index is usable.
    fn ensure_indexed(&self) -> bool {
        if self.indexed() {
            return true;
        }
        let build = || -> io::Result<()> {
            for (_, parsed) in self.list_raw()? {
                if let Ok(e) = parsed
                    && let Some(r) = &e.request
                {
                    self.index_request(&r.request_id, &e.id)?;
                }
            }
            self.index_request_marker()
        };
        build().is_ok()
    }

    fn index_request_marker(&self) -> io::Result<()> {
        let dir = self.index_dir();
        fs::create_dir_all(&dir)?;
        sync_dir(&self.dir)?;
        write_atomic(&dir.join(".complete"), b"")
    }

    fn request_index_path(&self, request_id: &str) -> PathBuf {
        use sha2::{Digest, Sha256};
        let digest = Sha256::digest(request_id.as_bytes());
        let name: String = digest[..8].iter().map(|b| format!("{b:02x}")).collect();
        self.index_dir().join(name)
    }

    fn index_request(&self, request_id: &str, entry_id: &str) -> io::Result<()> {
        let path = self.request_index_path(request_id);
        fs::create_dir_all(self.index_dir())?;
        write_atomic(&path, entry_id.as_bytes())
    }

    /// Retire source-list intent without claiming it synced. The full originals live in
    /// the published list backup; surviving writes of cross-list operations stay active.
    pub(crate) fn retire_collection(&self, collection: &str) -> io::Result<()> {
        for mut e in self.list()? {
            let remaining: Vec<_> = e
                .writes
                .iter()
                .filter(|w| !crate::retired::in_collection(&w.path, collection))
                .cloned()
                .collect();
            e.cut |= remaining.len() < e.writes.len();
            if remaining.is_empty() && !e.writes.is_empty() {
                e.stage = Stage::Abandoned;
            } else {
                e.writes = remaining;
            }
            e.holds
                .retain(|(p, _)| !crate::retired::in_collection(p, collection));
            if e.family
                .as_ref()
                .is_some_and(|f| f.collection == collection)
            {
                e.family = None;
            }
            e.families.retain(|f| f.collection != collection);
            self.store(&e)?;
        }
        Ok(())
    }

    /// Rewrites the stage of entry `id`; `NotFound` if there is no such entry.
    pub fn set_stage(&self, id: &str, s: Stage) -> io::Result<()> {
        let mut e = self.get(id)?.ok_or_else(|| {
            io::Error::new(io::ErrorKind::NotFound, format!("no journal entry {id}"))
        })?;
        e.stage = s;
        self.store(&e)
    }

    /// Records that a sync confirmed the server holds entry `id`'s result;
    /// `NotFound` if there is no such entry.
    pub fn mark_synced(&self, id: &str, at: DateTime<Utc>) -> io::Result<()> {
        let mut e = self.get(id)?.ok_or_else(|| {
            io::Error::new(io::ErrorKind::NotFound, format!("no journal entry {id}"))
        })?;
        e.synced = Some(at);
        self.store(&e)
    }

    /// Applied entries not yet confirmed by a sync, in commit order (creation time, then id
    /// for older entries whose timestamps tie).
    pub fn pending(&self) -> io::Result<Vec<Entry>> {
        let mut pending: Vec<Entry> = self
            .list()?
            .into_iter()
            .filter(|e| e.stage == Stage::Applied && e.synced.is_none())
            .collect();
        pending.sort_by(|a, b| (a.created, &a.id).cmp(&(b.created, &b.id)));
        Ok(pending)
    }

    /// Removes Applied entries confirmed before `before`; returns their ids.
    /// Prepared and Abandoned entries are never pruned.
    pub fn prune(&self, before: DateTime<Utc>) -> io::Result<Vec<String>> {
        let mut gone = Vec::new();
        for e in self.list()? {
            if e.kind != "recover"
                && e.stage == Stage::Applied
                && e.synced.is_some_and(|t| t < before)
            {
                remove_durable(&self.path(&e.id)?)?;
                if let Some(r) = &e.request {
                    // Only the index naming this entry: a later entry may own the id's slot.
                    let index = self.request_index_path(&r.request_id);
                    if fs::read(&index).is_ok_and(|b| b == e.id.as_bytes()) {
                        remove_durable(&index)?;
                    }
                }
                gone.push(e.id);
            }
        }
        Ok(gone)
    }

    /// Reads entry `id`; `None` if absent, `InvalidData` if it does not parse.
    pub fn get(&self, id: &str) -> io::Result<Option<Entry>> {
        match fs::read(self.path(id)?) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .map(Some)
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// The entry drained from queue item `id`, if any.
    pub fn by_queue_id(&self, id: &str) -> io::Result<Option<Entry>> {
        Ok(self
            .list()?
            .into_iter()
            .find(|e| e.from_queue.as_ref().is_some_and(|q| q.id == id)))
    }

    /// The entry a client request produced, if any. Served from the index `prepare` writes
    /// (`by-request/<sha256(request id)[..16 hex]>`, holding the entry id). A journal with no
    /// index yet (from before it) is indexed by one scan, the first time it is asked; after
    /// that a miss is a miss, without a scan. If the index cannot be built (a read-only state
    /// directory) every lookup scans.
    pub fn by_request(&self, request_id: &str) -> io::Result<Option<Entry>> {
        if self.ensure_indexed() {
            if let Ok(id) = fs::read_to_string(self.request_index_path(request_id))
                && let Ok(Some(e)) = self.get(id.trim())
                && e.request
                    .as_ref()
                    .is_some_and(|r| r.request_id == request_id)
            {
                return Ok(Some(e));
            }
            return Ok(None);
        }
        Ok(self.list()?.into_iter().find(|e| {
            e.request
                .as_ref()
                .is_some_and(|r| r.request_id == request_id)
        }))
    }

    /// Every entry, sorted by id. Fails if any entry does not parse.
    pub fn list(&self) -> io::Result<Vec<Entry>> {
        self.list_raw()?
            .into_iter()
            .map(|(id, r)| {
                r.map_err(|err| io::Error::new(io::ErrorKind::InvalidData, format!("{id}: {err}")))
            })
            .collect()
    }

    /// Every `<id>.json` (temp files skipped), sorted by id, parsed or not.
    pub(crate) fn list_raw(&self) -> io::Result<Vec<(String, Result<Entry, String>)>> {
        let mut out = Vec::new();
        for dent in fs::read_dir(&self.dir)? {
            let dent = dent?;
            let name = dent.file_name();
            let Some(name) = name.to_str() else { continue };
            if name.starts_with('.') {
                continue;
            }
            let Some(id) = name.strip_suffix(".json") else {
                continue;
            };
            let parsed = fs::read(dent.path())
                .map_err(|e| e.to_string())
                .and_then(|b| serde_json::from_slice::<Entry>(&b).map_err(|e| e.to_string()));
            out.push((id.to_string(), parsed));
        }
        out.sort_by(|a, b| a.0.cmp(&b.0));
        Ok(out)
    }
}

/// Resolves a vdir-relative write path, rejecting absolute paths and `..`.
fn resolve(vdir: &Path, rel: &str) -> Result<PathBuf, ApplyError> {
    let p = Path::new(rel);
    let ok = !rel.is_empty() && p.components().all(|c| matches!(c, Component::Normal(_)));
    if !ok {
        return Err(ApplyError::InvalidPath(rel.to_string()));
    }
    Ok(vdir.join(p))
}

fn read_opt(path: &Path) -> io::Result<Option<Vec<u8>>> {
    match fs::read(path) {
        Ok(b) => Ok(Some(b)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

fn same(current: &Option<Vec<u8>>, want: &Option<String>) -> bool {
    current.as_deref() == want.as_ref().map(String::as_bytes)
}

/// Whether the resource `rel` joined the family of `f` after it was recorded: `f` did not load
/// it, and `parse` does not show it is unrelated (`None`: it cannot be read).
pub(super) fn newly_joined<C: std::borrow::Borrow<crate::ical::Calendar>>(
    f: &FamilyGuard,
    rel: &str,
    parse: impl FnOnce() -> Option<C>,
) -> bool {
    !f.loaded.contains(rel)
        && parse().is_none_or(|cal| {
            std::iter::once(&f.parent_uid)
                .chain(&f.parent_aliases)
                .any(|p| crate::model::own::joins_family(cal.borrow(), p))
        })
}

/// Reject resources newly joined to one of the recorded families. Call under the vdir lock.
/// One pass over the files, however many families there are.
pub(super) fn check_families<'a>(
    vdir: &Path,
    families: impl IntoIterator<Item = &'a FamilyGuard>,
) -> Result<(), ApplyError> {
    let families: Vec<&FamilyGuard> = families.into_iter().collect();
    if families.is_empty() {
        return Ok(());
    }
    for f in &families {
        if f.parent_uid.is_empty() {
            return Err(ApplyError::InvalidPath("empty family parent UID".into()));
        }
        let expected_dir = resolve(vdir, &f.collection)?;
        fs::read_dir(expected_dir)?;
    }
    // Membership references can arrive in another list too. They are malformed,
    // but must still prevent a stale operation from orphaning or bypassing them.
    for collection in fs::read_dir(vdir)? {
        let dir = collection?.path();
        if !dir.is_dir() {
            continue;
        }
        let collection = dir.file_name().unwrap().to_string_lossy();
        for e in fs::read_dir(&dir)? {
            let path = e?.path();
            if path.extension().is_none_or(|x| x != "ics") {
                continue;
            }
            let rel = format!(
                "{}/{}",
                collection,
                path.file_name().unwrap().to_string_lossy()
            );
            if families.iter().all(|f| f.loaded.contains(&rel)) {
                continue;
            }
            let bytes = match fs::read(&path) {
                Ok(b) => b,
                Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                Err(e) => return Err(e.into()),
            };
            // Parse before comparing links: valid folding can split a parent UID
            // across physical lines. An unreadable resource cannot be excluded from
            // a family safely, so it also refuses the operation.
            let cal = crate::ical::parse(&bytes).ok();
            if families
                .iter()
                .any(|f| newly_joined(f, &rel, || cal.as_ref()))
            {
                return Err(ApplyError::Conflict { path: rel });
            }
        }
    }
    Ok(())
}

/// A resource create may not duplicate an identity under a different filename.
/// Check before journaling and again on recovery, including partially applied creates.
pub(super) fn check_create_identities(vdir: &Path, e: &Entry) -> Result<(), ApplyError> {
    let creates: Vec<_> = e
        .writes
        .iter()
        .filter(|w| w.before.is_none())
        .filter_map(|w| {
            let cal = crate::ical::parse(w.after.as_ref()?.as_bytes()).ok()?;
            let uid = cal
                .root
                .children_named("VTODO")
                .next()?
                .prop("UID")?
                .value
                .clone();
            Some((&w.path, uid))
        })
        .collect();
    if creates.is_empty() {
        return Ok(());
    }
    for collection in fs::read_dir(vdir)? {
        let dir = collection?.path();
        if !dir.is_dir() {
            continue;
        }
        for file in fs::read_dir(&dir)? {
            let path = file?.path();
            if path.extension().is_none_or(|x| x != "ics") {
                continue;
            }
            let rel = format!(
                "{}/{}",
                dir.file_name().unwrap().to_string_lossy(),
                path.file_name().unwrap().to_string_lossy()
            );
            let bytes = match fs::read(&path) {
                Ok(b) => b,
                Err(err) if err.kind() == io::ErrorKind::NotFound => continue,
                Err(err) => return Err(err.into()),
            };
            let Ok(cal) = crate::ical::parse(&bytes) else {
                continue;
            };
            for todo in cal.root.children_named("VTODO") {
                if todo.props_named("UID").any(|p| {
                    creates
                        .iter()
                        .any(|(target, uid)| **target != rel && *uid == p.value)
                }) {
                    return Err(ApplyError::Conflict { path: rel });
                }
            }
        }
    }
    Ok(())
}

/// Applies the writes of `e` to `vdir`, in order. Per write: if the file
/// already equals `after` it is skipped; if it equals `before` it becomes
/// `after` (written atomically, or removed when `after` is `None`); otherwise
/// the entry fails with `Conflict`. Every write is checked before any is
/// made, so a conflict leaves the vdir untouched, unless another program changes a file while
/// the others are written: then those already written stay.
pub fn apply_entry(vdir: &Path, e: &Entry) -> Result<(), ApplyError> {
    check_create_identities(vdir, e)?;
    check_families(vdir, e.family.iter().chain(&e.families))?;
    for (rel, content) in &e.holds {
        let path = resolve(vdir, rel)?;
        if read_opt(&path)?.as_deref() != Some(content.as_bytes()) {
            return Err(ApplyError::Conflict { path: rel.clone() });
        }
    }
    // Check pass: simulate the writes in order so repeated paths are handled.
    let mut overlay: HashMap<PathBuf, Option<Vec<u8>>> = HashMap::new();
    let mut todo = Vec::with_capacity(e.writes.len());
    for w in &e.writes {
        let path = resolve(vdir, &w.path)?;
        let current = match overlay.get(&path) {
            Some(c) => c.clone(),
            None => read_opt(&path)?,
        };
        if same(&current, &w.after) {
            todo.push(None);
        } else if same(&current, &w.before) {
            todo.push(Some(path.clone()));
        } else {
            return Err(ApplyError::Conflict {
                path: w.path.clone(),
            });
        }
        overlay.insert(path, w.after.as_ref().map(|s| s.as_bytes().to_vec()));
    }
    for (w, path) in e.writes.iter().zip(todo) {
        let Some(path) = path else { continue };
        // Hundreds of files take a while, and other programs do not know the lock.
        let unchanged = || {
            if same(&read_opt(&path)?, &w.before) {
                return Ok(());
            }
            Err(ApplyError::Conflict {
                path: w.path.clone(),
            })
        };
        match &w.after {
            Some(after) => write_atomic_if(&path, after.as_bytes(), unchanged)?,
            None => {
                unchanged()?;
                remove_durable(&path)?
            }
        }
    }
    Ok(())
}

/// Outcome of recovery.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct RecoveryReport {
    /// Ids of Prepared entries rolled forward to Applied.
    pub resumed: Vec<String>,
    /// Entries left in place, with the reason (conflict, invalid path, unreadable).
    pub stuck: Vec<(String, String)>,
}

/// Takes the exclusive lock and rolls every Prepared entry forward. A no-op
/// that creates nothing when `<state>/journal` does not exist.
pub fn recover(vdir: &Path, state_dir: &Path) -> io::Result<RecoveryReport> {
    if !state_dir.join("journal").is_dir() {
        return Ok(RecoveryReport::default());
    }
    let _lock = VdirLock::exclusive(state_dir)?;
    let journal = Journal::open(state_dir)?;
    recover_locked(vdir, &journal)
}

/// [`recover`], unless another process holds the vdir lock: then `None`, without waiting.
/// For opening `tdo` during a sync: the runner recovers before vdirsyncer starts, and every
/// write recovers again under the lock, so nothing is skipped for good.
pub fn try_recover(vdir: &Path, state_dir: &Path) -> io::Result<Option<RecoveryReport>> {
    try_recover_as(vdir, state_dir, crate::config::StorageFormat::New)
}

/// [`try_recover`] for a vdir in `format` (see [`recover_locked_as`]).
pub fn try_recover_as(
    vdir: &Path,
    state_dir: &Path,
    format: crate::config::StorageFormat,
) -> io::Result<Option<RecoveryReport>> {
    if !state_dir.join("journal").is_dir() {
        return Ok(Some(RecoveryReport::default()));
    }
    let Some(_lock) = VdirLock::try_exclusive(state_dir)? else {
        return Ok(None);
    };
    let journal = Journal::open(state_dir)?;
    recover_locked_as(vdir, &journal, format).map(Some)
}

/// Like [`recover`], for callers that already hold the exclusive lock.
///
/// Prepared entries are applied in id order; each that applies is marked
/// Applied. A conflicting, invalid or unparseable entry is left as it is and
/// reported as stuck. I/O errors abort recovery.
// Normal recovery holds pending work made under the legacy format.
pub fn recover_locked(vdir: &Path, journal: &Journal) -> io::Result<RecoveryReport> {
    recover_locked_as(vdir, journal, crate::config::StorageFormat::New)
}

/// The pending records of a state directory, by the storage format they were made under.
#[derive(Debug, Default)]
pub struct PendingScan {
    /// Records made under a format other than the bound one: their format and what they are.
    pub foreign: Vec<(crate::config::StorageFormat, String)>,
    /// Records made under the bound format.
    pub own: Vec<String>,
    /// Records that cannot be read, so whose format is unknown.
    pub unreadable: Vec<String>,
}

/// What the pending work of a state directory means for a daemon bound to one format.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Foreign {
    /// Nothing made under the other format.
    None,
    /// Work made under this one format, and none under the bound format: held.
    One(crate::config::StorageFormat),
    /// Records of both formats: corrupt, reported with the stuck diagnostics.
    Mixed(Vec<String>),
    /// No foreign record, but these cannot be read (the stuck diagnostics report them).
    Unreadable(Vec<String>),
}

/// Why records made under `origin` block work under the bound format.
pub fn pending_refusal(origin: crate::config::StorageFormat) -> String {
    if origin.is_legacy() {
        return "pending work made under the legacy format is held, untouched: use the previous binary with [storage] format = \"legacy\" first".into();
    }
    format!(
        "pending work made under the {o} format is held, untouched: finish it with \
         [storage] format = \"{o}\" first",
        o = origin.name()
    )
}

impl PendingScan {
    fn put(
        &mut self,
        bound: crate::config::StorageFormat,
        tags: &[crate::config::StorageFormat],
        what: String,
    ) {
        if let Some(tag) = tags.iter().copied().find(|t| *t != bound) {
            self.foreign.push((tag, what.clone()));
        }
        if tags.contains(&bound) {
            self.own.push(what);
        }
    }
}

/// Sorts every pending record (call 9: prepared and applied-but-unsynced entries, queue items,
/// unfinished retirements and list operations, open or chosen conflicts, and the sync
/// manifest's held-list evidence) by the format it was made under.
pub fn scan_pending(state: &Path, bound: crate::config::StorageFormat) -> io::Result<PendingScan> {
    let mut scan = PendingScan::default();
    if state.join("journal").is_dir() {
        for (id, parsed) in Journal::open(state)?.list_raw()? {
            match parsed {
                Ok(e)
                    if e.stage == Stage::Prepared
                        || (e.stage == Stage::Applied && e.synced.is_none()) =>
                {
                    let what = if e.stage == Stage::Applied {
                        format!("journal entry {id} (applied, not yet synced)")
                    } else {
                        format!("journal entry {id}")
                    };
                    scan.put(bound, &[e.storage], what);
                }
                Ok(_) => {}
                Err(_) => scan.unreadable.push(format!("journal entry {id}")),
            }
        }
    }
    if let Some(queue) = crate::store::queue::Queue::existing(state) {
        for item in queue.list()? {
            let mut tags = vec![item.storage];
            if let crate::store::queue::Kind::Op { prepared, .. } = &item.kind {
                tags.push(prepared.entry.storage);
            }
            scan.put(bound, &tags, format!("queued edit {}", item.id));
        }
        for path in queue.unreadable()? {
            #[derive(serde::Deserialize)]
            struct QueueHeader {
                #[serde(default)]
                storage: crate::config::StorageFormat,
            }
            // An obsolete operation may fail to decode even though its format tag is intact.
            let what = format!("queued edit {}", path.display());
            let header = fs::read(&path)
                .ok()
                .and_then(|bytes| serde_json::from_slice::<QueueHeader>(&bytes).ok());
            if let Some(header) = header {
                scan.put(bound, &[header.storage], what.clone());
            }
            scan.unreadable.push(what);
        }
    }
    match crate::retired::list_state(state) {
        Ok(backups) => {
            for b in backups.iter().filter(|b| !b.retired) {
                scan.put(
                    bound,
                    &[b.storage],
                    format!("retirement of list {} ({})", b.collection, b.id),
                );
            }
        }
        Err(_) => scan.unreadable.push("list retirement".into()),
    }
    match crate::lists::operation::pending_tag(state) {
        Ok(Some((id, tag))) => scan.put(bound, &[tag], format!("list operation {id}")),
        Ok(None) => {}
        Err(_) => scan.unreadable.push("list operation".into()),
    }
    match crate::conflicts::ConflictStore::existing(state) {
        Ok(Some(store)) => match store.unresolved_records() {
            Ok(all) => {
                for c in &all {
                    scan.put(bound, &[c.storage], format!("conflict {}", c.id));
                }
            }
            Err(_) => scan.unreadable.push("conflicts".into()),
        },
        Ok(None) => {}
        Err(_) => scan.unreadable.push("conflicts".into()),
    }
    match crate::sync::manifest::Manifest::load(state) {
        Ok(m) if !m.held.is_empty() => scan.put(
            bound,
            &[m.storage],
            "sync manifest (lists emptied on the server)".into(),
        ),
        Ok(_) => {}
        // The run warns and replaces an unreadable manifest itself; here it is only listed.
        Err(_) => scan.unreadable.push("sync manifest".into()),
    }
    Ok(scan)
}

/// Whether the state directory holds pending work made under the other format (call 9).
pub fn foreign_pending(state: &Path, bound: crate::config::StorageFormat) -> io::Result<Foreign> {
    let scan = scan_pending(state, bound)?;
    Ok(foreign_of(&scan))
}

fn foreign_of(scan: &PendingScan) -> Foreign {
    if let Some((first, _)) = scan.foreign.first() {
        if scan.own.is_empty() {
            return Foreign::One(*first);
        }
        return Foreign::Mixed(
            scan.foreign
                .iter()
                .map(|(_, d)| d.clone())
                .chain(scan.own.iter().cloned())
                .collect(),
        );
    }
    if scan.unreadable.is_empty() {
        Foreign::None
    } else {
        Foreign::Unreadable(scan.unreadable.clone())
    }
}

/// Why pending work blocks the bound format, with each held record and its remedy; `None`
/// when nothing is held. A mixed state names both sets of records.
pub fn held_message(
    state: &Path,
    bound: crate::config::StorageFormat,
) -> io::Result<Option<String>> {
    let scan = scan_pending(state, bound)?;
    Ok(match foreign_of(&scan) {
        Foreign::One(origin) => {
            let list: Vec<&str> = scan.foreign.iter().map(|(_, d)| d.as_str()).collect();
            let o = origin.name();
            let binary = if origin.is_legacy() {
                "previous binary"
            } else {
                "current binary"
            };
            let mut remedies = String::new();
            if list.iter().any(|d| d.starts_with("sync manifest")) {
                remedies.push_str(&format!(
                    ". For the held manifest evidence: start with `[storage] format = \"{o}\"`, \
                     fix the reported list or sync error, and let one sync succeed before \
                     switching back"
                ));
            }
            if list.iter().any(|d| d.contains("(applied, not yet synced)")) {
                remedies.push_str(&format!(
                    ". For the applied entries: they are confirmed only by a successful sync \
                     under {o}; switching back before that keeps them held"
                ));
            }
            Some(format!(
                "{}; held records: {}. Start the daemon using the {binary} with [storage] format = \"{o}\" and let \
                 recovery, drain and list reconciliation finish (an applied edit also needs a \
                 sync; an open conflict also needs a chosen version, tdo conflicts, and a sync), \
                 then switch back{}",
                pending_refusal(origin),
                list.join(", "),
                remedies,
                o = o
            ))
        }
        Foreign::Mixed(all) => Some(format!(
            "pending records of both storage formats were found ({}); nothing is applied or \
             discarded: resolve them with the stuck-operation procedure",
            all.join(", ")
        )),
        Foreign::None | Foreign::Unreadable(_) => None,
    })
}

/// [`recover_locked`] for a vdir in `format`. Pending work made under the other format is
/// held: recovery fails ([`pending_refusal`]) before touching any file and leaves every
/// record durable. Otherwise the entries made under `format` are rolled forward.
pub fn recover_locked_as(
    vdir: &Path,
    journal: &Journal,
    format: crate::config::StorageFormat,
) -> io::Result<RecoveryReport> {
    let state = journal.dir.parent().expect("journal state directory");
    match foreign_pending(state, format)? {
        Foreign::One(origin) => {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                pending_refusal(origin),
            ));
        }
        Foreign::Mixed(all) => {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!(
                    "pending records of both storage formats were found ({}); nothing is \
                     applied or discarded: resolve them with the stuck-operation procedure",
                    all.join(", ")
                ),
            ));
        }
        Foreign::None | Foreign::Unreadable(_) => {}
    }
    crate::lists::operation::ensure_idle(journal.dir.parent().expect("journal state directory"))?;
    crate::retired::resume_locked(vdir, journal.dir.parent().expect("journal state directory"))?;
    let mut report = RecoveryReport::default();
    for (id, parsed) in journal.list_raw()? {
        let e = match parsed {
            Ok(e) => e,
            Err(err) => {
                report
                    .stuck
                    .push((id, format!("unreadable journal entry: {err}")));
                continue;
            }
        };
        if e.stage != Stage::Prepared || e.storage != format {
            continue;
        }
        if e.id != id {
            report.stuck.push((
                id.clone(),
                format!("entry id {:?} does not match its file name", e.id),
            ));
            continue;
        }
        match apply_entry(vdir, &e) {
            Ok(()) => {
                journal.set_stage(&id, Stage::Applied)?;
                report.resumed.push(id);
            }
            Err(ApplyError::Io(err)) => return Err(err),
            Err(err) => report.stuck.push((id, err.to_string())),
        }
    }
    Ok(report)
}
