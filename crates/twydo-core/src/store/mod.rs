//! Crash-safe storage: atomic file writes, the vdir lock, the operation journal with
//! recovery (see `docs/architecture.md`), the [`Writer`] that applies operations through them
//! and the per-session [`History`].
//!
//! An operation runs only when the gate allows it and every file it touches still holds
//! the bytes the caller loaded. It is recorded in the journal before the vdir is touched,
//! so a crash leaves it to be rolled forward by recovery, never half applied.

mod bulk_plan;
pub mod fsio;
pub mod history;
pub mod journal;
mod own_plan;
pub mod plan;
pub mod queue;
mod retired;
pub mod writer;

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::admission::Blocked;
use crate::edit::{EditError, Op};
use crate::ical;
use crate::views::Snapshot;
use journal::{Entry, FORMAT, Stage, new_op_id};
use queue::Item;

pub use history::{Access, History, Step, StepState};
pub use journal::RecoveryReport;
pub use retired::recover_list;
pub use writer::{Ctx, Fence, Locked, Writer};

#[derive(thiserror::Error, Debug)]
pub enum WriteError {
    #[error("{0}")]
    Blocked(Blocked),
    #[error("{0}")]
    Edit(#[from] EditError),
    #[error("{} changed on disk; reload and try again", .0.display())]
    Stale(PathBuf),
    #[error("journal has unfinished operations: {0}")]
    Stuck(String),
    #[error("nothing to undo")]
    NothingToUndo,
    #[error("nothing to redo")]
    NothingToRedo,
    /// The vdir lock is held (a sync is running) and the call was told not to wait, or a
    /// drainer is mid-commit while an undo looks for its entry.
    #[error("a sync is running; try again in a moment")]
    Busy,
    #[error(transparent)]
    Io(#[from] io::Error),
}

fn io_error(kind: io::ErrorKind, msg: impl Into<String>) -> WriteError {
    WriteError::Io(io::Error::new(kind, msg.into()))
}

/// Name of the identity file in a per-vdir state directory: the canonical vdir path.
pub const VDIR_ID_FILE: &str = "vdir";

/// The single-instance lock of a vdir's state directory, taken by the daemon.
pub const DAEMON_LOCK_FILE: &str = "daemon.lock";

/// FNV-1a 64 of `bytes`.
fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in bytes {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

fn canonical_vdir(vdir: &Path) -> io::Result<PathBuf> {
    fs::canonicalize(vdir).map_err(|e| {
        io::Error::new(
            e.kind(),
            format!("cannot resolve vdir {}: {e}", vdir.display()),
        )
    })
}

fn state_dir_for(state_dir: &Path, canonical: &Path) -> PathBuf {
    let id = fnv1a64(canonical.as_os_str().as_encoded_bytes());
    state_dir.join("vdirs").join(format!("{id:016x}"))
}

fn identity_bytes(canonical: &Path) -> Vec<u8> {
    let mut b = canonical.as_os_str().as_encoded_bytes().to_vec();
    b.push(b'\n');
    b
}

/// Checks the identity file in `dir` names `canonical`. A missing file is accepted.
/// Returns whether the file exists.
fn check_identity(dir: &Path, canonical: &Path) -> io::Result<bool> {
    let found = match fs::read(dir.join(VDIR_ID_FILE)) {
        Ok(b) => b,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e),
    };
    if found == identity_bytes(canonical) {
        return Ok(true);
    }
    let named = String::from_utf8_lossy(&found);
    Err(io::Error::new(
        io::ErrorKind::InvalidData,
        format!(
            "state dir {} belongs to vdir {}, not {}; refusing to use its journal",
            dir.display(),
            named.trim_end_matches('\n'),
            canonical.display()
        ),
    ))
}

/// Where `path` leads: its nearest existing ancestor, canonicalized, and the full path with the
/// missing components appended (the same path when nothing is missing). Fails when that is not
/// known: a dangling symlink, or `..` below a missing directory.
fn resolve_missing(path: &Path) -> io::Result<(PathBuf, PathBuf)> {
    let path = std::path::absolute(path)?;
    let error =
        |e: &io::Error| io::Error::new(e.kind(), format!("cannot resolve {}: {e}", path.display()));
    let mut missing = Vec::new();
    let mut dir = path.as_path();
    loop {
        match fs::canonicalize(dir) {
            Ok(existing) => {
                let mut full = existing.clone();
                full.extend(missing.iter().rev());
                return Ok((existing, full));
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                let (Some(name), Some(parent)) = (dir.file_name(), dir.parent()) else {
                    return Err(error(&e));
                };
                if dir.is_symlink() {
                    return Err(io::Error::new(
                        e.kind(),
                        format!("{} is a symlink to a missing path", dir.display()),
                    ));
                }
                missing.push(name);
                dir = parent;
            }
            Err(e) => return Err(error(&e)),
        }
    }
}

/// Whether this user may create entries in `dir`. Uses `access(2)`, so nothing is written.
fn check_writable(dir: &Path) -> io::Result<()> {
    use std::os::unix::ffi::OsStrExt;
    let c = std::ffi::CString::new(dir.as_os_str().as_bytes())?;
    // SAFETY: `c` is a valid NUL-terminated path for the duration of the call.
    if unsafe { libc::access(c.as_ptr(), libc::W_OK | libc::X_OK) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// The canonical path at which the configured `vdir` may be created empty, or `None` when it is
/// there. Creates nothing. Fails when the path is not a directory or cannot be created, and when
/// `state_dir` already holds state for it or for a parent that is missing too: a vdir that was in
/// use has gone (deleted, or its disk is not mounted), and an empty one paired with the old sync
/// state would look as if every list was emptied here.
pub fn missing_vdir(state_dir: &Path, vdir: &Path) -> io::Result<Option<PathBuf>> {
    match fs::metadata(vdir) {
        Ok(m) if m.is_dir() => return Ok(None),
        Ok(_) => {
            return Err(io::Error::new(
                io::ErrorKind::NotADirectory,
                format!("vdir {} is not a directory", vdir.display()),
            ));
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => {
            return Err(io::Error::new(
                e.kind(),
                format!("cannot resolve vdir {}: {e}", vdir.display()),
            ));
        }
    }
    let (existing, target) = resolve_missing(vdir)?;
    for dir in target.ancestors().take_while(|d| *d != existing) {
        // Resolved, links inside it included: a state dir reached through the missing vdir
        // (`<vdir>/../state`) would look absent now and appear once the vdir is created.
        let state = state_dir_for(state_dir, dir);
        if resolve_missing(&state)?.1.try_exists()? {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                format!(
                    "vdir {} is missing but was in use before; restore or mount it, or move its \
                     state {} away to start again with an empty one",
                    dir.display(),
                    state.display()
                ),
            ));
        }
    }
    check_writable(&existing).map_err(|e| {
        io::Error::new(
            e.kind(),
            format!(
                "cannot create vdir {} in {}: {e}",
                vdir.display(),
                existing.display()
            ),
        )
    })?;
    Ok(Some(target))
}

/// Creates the configured `vdir`, with missing parents, when [`missing_vdir`] allows it.
/// Returns whether it was created.
pub fn create_missing_vdir(state_dir: &Path, vdir: &Path) -> io::Result<bool> {
    // The checked canonical path, not `vdir`: a symlink changed since must not lead elsewhere.
    let Some(target) = missing_vdir(state_dir, vdir)? else {
        return Ok(false);
    };
    fs::create_dir_all(&target).map_err(|e| {
        io::Error::new(
            e.kind(),
            format!("cannot create vdir {}: {e}", target.display()),
        )
    })?;
    Ok(true)
}

/// [`vdir_state_dir`] for a vdir path that is already canonical, even one that does not exist
/// yet. Creates nothing.
pub fn vdir_state_path(state_dir: &Path, canonical_vdir: &Path) -> PathBuf {
    state_dir_for(state_dir, canonical_vdir)
}

/// The state directory for `vdir` under `state_dir`: `<state_dir>/vdirs/<id>`, where `<id>`
/// is the 16-hex-digit FNV-1a 64 hash of the canonical vdir path. The journal and the vdir
/// lock live there, so each vdir has its own. Creates nothing; fails if `vdir` cannot be
/// canonicalized.
pub fn vdir_state_dir(state_dir: &Path, vdir: &Path) -> io::Result<PathBuf> {
    Ok(state_dir_for(state_dir, &canonical_vdir(vdir)?))
}

/// For writers: [`vdir_state_dir`], created, with its identity file written if missing.
/// Fails with `InvalidData` if the identity file names another vdir (a hash collision or
/// manual tampering): its journal must not be replayed into this one.
pub fn bind_vdir_state(state_dir: &Path, vdir: &Path) -> io::Result<PathBuf> {
    let canonical = canonical_vdir(vdir)?;
    let dir = state_dir_for(state_dir, &canonical);
    if !check_identity(&dir, &canonical)? {
        fs::create_dir_all(&dir)?;
        fsio::write_atomic(&dir.join(VDIR_ID_FILE), &identity_bytes(&canonical))?;
    }
    Ok(dir)
}

/// For readers: [`vdir_state_dir`] if it exists, else `None`. A vdir that does not exist has
/// no state either (`None`), so the caller reports the unreadable vdir itself. Creates
/// nothing. Fails with `InvalidData` if its identity file names another vdir.
pub fn existing_vdir_state(state_dir: &Path, vdir: &Path) -> io::Result<Option<PathBuf>> {
    let canonical = match canonical_vdir(vdir) {
        Ok(c) => c,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    let dir = state_dir_for(state_dir, &canonical);
    if !dir.is_dir() {
        return Ok(None);
    }
    check_identity(&dir, &canonical)?;
    Ok(Some(dir))
}

/// What a write became: applied now, queued, or withdrawn.
#[derive(Debug)]
// Items carry whole tasks; one is built per write, never in bulk.
#[allow(clippy::large_enum_variant)]
pub enum Submitted {
    /// Committed now; the journal entry id.
    Applied(String),
    /// A sync holds the vdir: waiting in the queue for the next lock holder.
    Queued(Item),
    /// An undo removed a queued item before anything committed it.
    Cancelled,
}

/// A queued item a drain dealt with.
#[derive(Debug, Clone)]
pub struct Drained {
    pub item: Item,
    pub outcome: DrainOutcome,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DrainOutcome {
    /// Committed; the journal entry id.
    Applied(String),
    /// A journal entry already named the item (a crash before its claim was removed).
    AlreadyApplied(String),
    /// Not committed; why.
    Refused(String),
}

/// A drained item and, for a refusal, the error behind it.
pub(crate) struct DrainStep {
    pub(crate) drained: Drained,
    pub(crate) error: Option<WriteError>,
}

impl DrainStep {
    pub(crate) fn new(item: Item, outcome: DrainOutcome) -> DrainStep {
        DrainStep {
            drained: Drained { item, outcome },
            error: None,
        }
    }
}

pub(crate) fn no_entry(id: &str) -> WriteError {
    io_error(io::ErrorKind::NotFound, format!("no journal entry {id}"))
}

/// What became of `item` among the `steps` a drain dealt with: committed, refused (the error
/// behind it) or still queued.
pub(crate) fn drained_outcome(steps: Vec<DrainStep>, item: Item) -> Result<Submitted, WriteError> {
    for step in steps {
        if step.drained.item.id != item.id {
            continue;
        }
        return match (step.drained.outcome, step.error) {
            (DrainOutcome::Applied(id) | DrainOutcome::AlreadyApplied(id), _) => {
                Ok(Submitted::Applied(id))
            }
            (DrainOutcome::Refused(reason), error) => Err(match error {
                Some(e) => e,
                None => WriteError::Blocked(Blocked(reason)),
            }),
        };
    }
    Ok(Submitted::Queued(item))
}
