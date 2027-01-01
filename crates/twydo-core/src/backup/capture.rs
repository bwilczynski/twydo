//! Reading the vdir into a [`Draft`], with what an unfinished operation leaves in doubt.
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io;
use std::path::{Component, Path};

use chrono::{DateTime, Utc};

use super::store::{Affected, Draft, MAX_BYTES, Reason};
use crate::conflicts::{Conflict, ConflictKind, ConflictState, ConflictStore};
use crate::lists::operation::fenced_collection;
use crate::store::Locked;
use crate::store::fsio::{create_dirs_durable, write_atomic};
use crate::store::journal::{Entry, Journal, Stage, Write};
use crate::store::queue::Queue;

/// The path that stands for every task, when what is in doubt cannot be told; after
/// `<collection>/`, for every task of that list.
pub const EVERYTHING: &str = "*";

/// How much of the records of unfinished operations goes into a backup. The marks do not
/// depend on them.
const MAX_EVIDENCE: u64 = 32 * 1024 * 1024;

const PROPERTIES: [&str; 3] = ["displayname", "color", "order"];

fn at(path: &Path, e: io::Error) -> io::Error {
    io::Error::new(e.kind(), format!("{}: {e}", path.display()))
}

/// Visible entries of `dir` as `(name, path)`, sorted.
fn entries(dir: &Path) -> io::Result<Vec<(String, std::path::PathBuf)>> {
    let mut out = Vec::new();
    for e in fs::read_dir(dir).map_err(|e| at(dir, e))? {
        let e = e.map_err(|e| at(dir, e))?;
        let name = e.file_name().into_string().map_err(|n| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("{}: {n:?} is not a readable name", dir.display()),
            )
        })?;
        if !name.starts_with('.') {
            out.push((name, e.path()));
        }
    }
    out.sort();
    Ok(out)
}

/// Copies the vdir into memory. The caller has done what the reason asks for first: recovery
/// and the drain for an ordinary backup, neither for an upgrade. `locked` keeps every sync and
/// write out while the files are read.
pub fn capture(locked: &Locked<'_>, reason: Reason, now: DateTime<Utc>) -> io::Result<Draft> {
    let writer = locked.writer();
    let mut draft = Draft::new(reason, now);
    draft.storage = writer.storage();
    (draft.lists, draft.files) = read_vdir(writer.vdir())?;
    doubts(writer.vdir(), writer.state_dir(), &mut draft)?;
    Ok(draft)
}

/// Task files per collection, and all files under a backup's names.
pub type Contents = (BTreeMap<String, u32>, BTreeMap<String, Vec<u8>>);

/// Every list, task file and list property of the vdir. Call under the vdir lock.
pub fn read_vdir(vdir: &Path) -> io::Result<Contents> {
    let (mut lists, mut files) = Contents::default();
    let mut total = 0;
    for (list, dir) in entries(vdir)? {
        if !fs::metadata(&dir).map_err(|e| at(&dir, e))?.is_dir() {
            continue;
        }
        let mut tasks = 0;
        for (name, path) in entries(&dir)? {
            let task = name.ends_with(".ics");
            if !task && !PROPERTIES.contains(&name.as_str()) {
                continue;
            }
            let meta = fs::metadata(&path).map_err(|e| at(&path, e))?;
            if !meta.is_file() {
                continue;
            }
            total += meta.len();
            if total > MAX_BYTES {
                return Err(io::Error::other(
                    "more than 256 MB of task files; no backup was made",
                ));
            }
            let bytes = fs::read(&path).map_err(|e| at(&path, e))?;
            files.insert(format!("data/{list}/{name}"), bytes);
            tasks += u32::from(task);
        }
        lists.insert(list, tasks);
    }
    Ok((lists, files))
}

/// Refuses a capture without any list when the backup before it had `lists_before`: that is
/// what a disk that is not mounted looks like.
pub fn check_mounted(draft: &Draft, lists_before: usize) -> io::Result<()> {
    if draft.lists.is_empty() && lists_before > 0 {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "the vdir has no lists any more; is its disk mounted? No backup was made",
        ));
    }
    Ok(())
}

fn doubts(vdir: &Path, state: &Path, draft: &mut Draft) -> io::Result<()> {
    // One reason per path, the first found.
    let mut affected: BTreeMap<String, String> = BTreeMap::new();
    let mut mark = |path: &str, why: &str| {
        affected
            .entry(path.to_string())
            .or_insert_with(|| why.to_string());
    };
    match fenced_collection(state) {
        Ok(Some(list)) => mark(
            &format!("{list}/{EVERYTHING}"),
            "a change of this list is unfinished",
        ),
        Ok(None) => {}
        Err(e) => mark(
            EVERYTHING,
            &format!("the record of a list change cannot be read: {e}"),
        ),
    }
    match crate::retired::unfinished(state) {
        Ok(lists) => {
            for list in lists {
                mark(
                    &format!("{list}/{EVERYTHING}"),
                    "the removal of this list is unfinished",
                );
            }
        }
        Err(e) => mark(
            EVERYTHING,
            &format!("the record of a removed list cannot be read: {e}"),
        ),
    }
    let mut evidence: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    let tasks: u64 = draft.files.values().map(|b| b.len() as u64).sum();
    let mut left = MAX_EVIDENCE.min(MAX_BYTES.saturating_sub(tasks));
    let mut keep = |name: String, bytes: Vec<u8>| {
        if let Some(rest) = left.checked_sub(bytes.len() as u64) {
            left = rest;
            evidence.insert(name, bytes);
        }
    };
    let judged = judge(vdir, state)?;
    for id in judged.unreadable {
        mark(EVERYTHING, "a journal entry cannot be read");
        let path = state.join("journal").join(format!("{id}.json"));
        if let Some(raw) = read_small(&path) {
            keep(format!("evidence/journal/{id}.json"), raw);
        }
    }
    for id in &judged.unreadable_conflicts {
        mark(
            EVERYTHING,
            &format!("the record of conflict {id} cannot be read"),
        );
    }
    for (e, why) in &judged.open {
        for w in &e.writes {
            mark(&w.path, why);
        }
        let text = serde_json::to_vec_pretty(e).map_err(io::Error::other)?;
        keep(format!("evidence/journal/{}.json", e.id), text);
    }
    let journal = |c: &&Conflict| c.kind == ConflictKind::Journal && c.unresolved();
    for c in judged.conflicts.iter().filter(journal) {
        mark(&c.path, "an interrupted change waits for your choice");
        let dir = state.join("conflicts").join(&c.id);
        for (from, to) in [
            ("conflict.json", "json"),
            ("local.ics", "local.ics"),
            ("remote.ics", "remote.ics"),
        ] {
            if let Some(b) = read_small(&dir.join(from)) {
                keep(format!("evidence/conflicts/{}.{to}", c.id), b);
            }
        }
    }
    if let Some(q) = Queue::existing(state) {
        for item in q.list()? {
            for w in item.writes() {
                mark(&w.path, "an edit was still waiting");
            }
            let text = serde_json::to_vec_pretty(&item).map_err(io::Error::other)?;
            keep(format!("evidence/queue/{}.json", item.id), text);
        }
        for path in q.unreadable()? {
            mark(EVERYTHING, "a waiting edit cannot be read");
            if let Some(name) = path.file_name().and_then(|n| n.to_str())
                && let Some(raw) = read_small(&path)
            {
                keep(format!("evidence/queue/{name}"), raw);
            }
        }
    }
    draft.files.extend(evidence);
    draft.incomplete = affected
        .into_iter()
        .map(|(path, why)| Affected { path, why })
        .collect();
    Ok(())
}

/// The plain file `path`; `None` when it is something else, cannot be read or is too large to
/// keep. Evidence is an extra: without it the task files are still backed up, and marked.
fn read_small(path: &Path) -> Option<Vec<u8>> {
    let m = fs::metadata(path).ok()?;
    if !m.is_file() || m.len() > MAX_EVIDENCE {
        return None;
    }
    fs::read(path).ok()
}

/// What the journal leaves open.
struct Judged {
    /// Entries that may be half applied, with the reason.
    open: Vec<(Entry, &'static str)>,
    unreadable: Vec<String>,
    conflicts: Vec<Conflict>,
    unreadable_conflicts: Vec<String>,
}

fn settled_path(state: &Path) -> std::path::PathBuf {
    state.join("backup/settled.json")
}

fn load_settled(state: &Path) -> io::Result<BTreeSet<String>> {
    match fs::read(settled_path(state)) {
        // Unreadable, it settles nothing: more is marked, and no backup is stopped.
        Ok(b) => Ok(serde_json::from_slice(&b).unwrap_or_default()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(BTreeSet::new()),
        Err(e) => Err(e),
    }
}

fn save_settled(state: &Path, ids: &BTreeSet<String>) -> io::Result<()> {
    create_dirs_durable(&state.join("backup"))?;
    let text = serde_json::to_vec_pretty(ids).map_err(io::Error::other)?;
    write_atomic(&settled_path(state), &text)
}

/// Sorts the journal's entries. An abandoned entry that was applied before its list was
/// deleted, found whole (none of its writes applied, or all of them), or whose conflicts are
/// all resolved, is remembered as settled: abandoned entries are never pruned, and a later
/// edit must not put it in doubt again.
fn judge(vdir: &Path, state: &Path) -> io::Result<Judged> {
    let (conflicts, unreadable_conflicts) = match ConflictStore::existing(state)? {
        Some(s) => s.list_lenient()?,
        None => Default::default(),
    };
    let mut out = Judged {
        open: Vec::new(),
        unreadable: Vec::new(),
        conflicts,
        unreadable_conflicts,
    };
    let Some(journal) = Journal::existing(state) else {
        return Ok(out);
    };
    let before = load_settled(state)?;
    let mut settled = before.clone();
    let mut archived = None;
    for (id, parsed) in journal.list_raw()? {
        let e = match parsed {
            Ok(e) => e,
            Err(_) => {
                out.unreadable.push(id);
                continue;
            }
        };
        match e.stage {
            Stage::Applied => {}
            Stage::Prepared => out.open.push((e, "an operation is unfinished")),
            Stage::Abandoned if settled.contains(&e.id) => {}
            Stage::Abandoned => {
                // An unreadable conflict may be one of its own, still open.
                let known = out.unreadable_conflicts.is_empty();
                // Files that went with a deleted list say nothing about its operations.
                let lists = archived.get_or_insert_with(|| Archived::read(state));
                let applied = e.synced.is_some() || lists.applied.contains(&e.id);
                let cut = e.cut || lists.unreadable || lists.cut.contains(&e.id);
                if applied || !cut && whole(vdir, &e)? || known && decided(&out.conflicts, &e) {
                    settled.insert(e.id);
                } else {
                    out.open.push((e, "an operation was abandoned halfway"));
                }
            }
        }
    }
    if settled != before {
        save_settled(state, &settled)?;
    }
    Ok(out)
}

/// What the copies of deleted lists say about journal entries: they hold them as they were
/// before the deletion.
#[derive(Default)]
struct Archived {
    /// Applied then, so every write was on disk. (So was it for an entry with `synced`: a sync
    /// confirms only applied ones.)
    applied: BTreeSet<String>,
    /// Lost writes to the deletion. Older entries have no `cut` of their own.
    cut: BTreeSet<String>,
    /// A copy cannot be read: any entry may have lost writes, and none is settled by its files.
    unreadable: bool,
}

impl Archived {
    fn read(state: &Path) -> Archived {
        let mut out = Archived::default();
        // `doubts` reports an unreadable one.
        let Ok(lists) = crate::retired::list_state(state) else {
            out.unreadable = true;
            return out;
        };
        for b in lists {
            for e in b.journal {
                let gone = |w: &Write| crate::retired::in_collection(&w.path, &b.collection);
                if e.writes.iter().any(gone) {
                    out.cut.insert(e.id.clone());
                }
                if e.stage == Stage::Applied {
                    out.applied.insert(e.id);
                }
            }
        }
        out
    }
}

/// Whether the files hold none of the entry's writes, or all of them.
fn whole(vdir: &Path, e: &Entry) -> io::Result<bool> {
    let (mut before, mut after) = (true, true);
    for w in &e.writes {
        let plain = Path::new(&w.path).components().count() == 2
            && Path::new(&w.path)
                .components()
                .all(|c| matches!(c, Component::Normal(_)));
        let path = vdir.join(&w.path);
        // Such an entry was never applied, and nothing outside the vdir is read for it.
        if !plain || fs::metadata(&path).is_ok_and(|m| !m.is_file()) {
            return Ok(false);
        }
        let now = match fs::read(&path) {
            Ok(b) => Some(b),
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            Err(e) => return Err(e),
        };
        let holds = |t: &Option<String>| now.as_deref() == t.as_ref().map(String::as_bytes);
        before &= holds(&w.before);
        after &= holds(&w.after);
    }
    Ok(before || after)
}

/// Whether the entry's writes became conflicts and each was resolved. One that a newer
/// conflict on the same file took the place of is resolved with that one.
fn decided(conflicts: &[Conflict], e: &Entry) -> bool {
    let resolved = |c: &Conflict| {
        c.state == ConflictState::Resolved
            || c.state == ConflictState::Superseded
                && conflicts.iter().any(|o| {
                    o.path == c.path
                        && o.detected >= c.detected
                        && o.state == ConflictState::Resolved
                })
    };
    let mut own = conflicts
        .iter()
        .filter(|c| c.operation.as_deref() == Some(&e.id))
        .peekable();
    own.peek().is_some()
        && own.all(resolved)
        && !conflicts
            .iter()
            .any(|c| c.unresolved() && e.writes.iter().any(|w| w.path == c.path))
}

/// The abandoned operations that keep marking backups. Call under the vdir lock.
pub fn unclear(vdir: &Path, state: &Path) -> io::Result<Vec<String>> {
    Ok(judge(vdir, state)?
        .open
        .into_iter()
        .filter(|(e, _)| e.stage == Stage::Abandoned)
        .map(|(e, _)| e.id)
        .collect())
}

/// The user has looked at abandoned operation `id`. Call under the vdir lock.
pub fn settle(vdir: &Path, state: &Path, id: &str) -> io::Result<()> {
    if !unclear(vdir, state)?.iter().any(|u| u == id) {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("no unclear operation {id}"),
        ));
    }
    let mut ids = load_settled(state)?;
    ids.insert(id.to_string());
    save_settled(state, &ids)
}
