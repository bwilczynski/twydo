//! The store: a folder with one subfolder per backup, each complete from the moment it is
//! visible. Bytes are hashed as they are read, so what a caller gets is what was checked.
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::CString;
use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io::{self, Read as _, Write as _};
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::{DirBuilderExt as _, MetadataExt as _, OpenOptionsExt as _};
use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::retention::Health;
use crate::config::StorageFormat;
use crate::store::fsio::{create_dirs_durable, sync_dir};

const FORMAT: u32 = 1;
const STORE_FILE: &str = "store.json";
const NEW_STORE_FILE: &str = ".store.json.new";
const LOCK_FILE: &str = ".lock";
const MANIFEST: &str = "manifest.json";
const SUMS: &str = "SHA256SUMS";
const PARTIAL: &str = ".partial-";
const DELETING: &str = ".deleting-";

/// The most bytes one backup may hold: it is captured and read in memory.
pub const MAX_BYTES: u64 = 256 * 1024 * 1024;

/// Why a backup was made.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
#[schemars(transform = crate::schema::open_enum)]
#[schemars(rename = "BackupReason")]
pub enum Reason {
    Auto,
    Upgrade,
    BeforeRestore,
    Manual,
    /// Written by a newer Twydo. Never removed automatically.
    #[serde(other)]
    #[schemars(skip)]
    Unknown,
}

/// A task file an unfinished operation may have left half changed.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema)]
#[schemars(rename = "BackupAffected")]
pub struct Affected {
    /// `<collection>/<file>`, as in the vdir.
    pub path: String,
    pub why: String,
}

impl Affected {
    /// Whether `path` (`<collection>/<file>`) is what is in doubt, or part of it.
    pub fn concerns(&self, path: &str) -> bool {
        match self.path.strip_suffix('*') {
            Some(list) => path.starts_with(list),
            None => self.path == path,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileInfo {
    pub size: u64,
    pub sha256: String,
}

/// `manifest.json`. Unknown fields are ignored: an older version must read newer backups.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Manifest {
    pub format: u32,
    pub id: String,
    /// One higher than any other in the store when it was made: "newest" never asks the clock.
    pub sequence: u64,
    pub created: DateTime<Utc>,
    pub reason: Reason,
    pub version: String,
    pub storage: StorageFormat,
    /// Task files per collection.
    #[serde(deserialize_with = "unique")]
    pub lists: BTreeMap<String, u32>,
    #[serde(deserialize_with = "unique")]
    pub files: BTreeMap<String, FileInfo>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub incomplete: Vec<Affected>,
    /// What was suddenly gone, in words.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub drop: Option<String>,
}

/// A map whose keys are each there once; JSON itself lets the last one win.
fn unique<'de, D, V>(d: D) -> Result<BTreeMap<String, V>, D::Error>
where
    D: serde::Deserializer<'de>,
    V: Deserialize<'de>,
{
    struct Unique<V>(std::marker::PhantomData<V>);
    impl<'de, V: Deserialize<'de>> serde::de::Visitor<'de> for Unique<V> {
        type Value = BTreeMap<String, V>;
        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("a map")
        }
        fn visit_map<A: serde::de::MapAccess<'de>>(
            self,
            mut m: A,
        ) -> Result<Self::Value, A::Error> {
            let mut out = BTreeMap::new();
            while let Some((k, v)) = m.next_entry::<String, V>()? {
                if out.contains_key(&k) {
                    return Err(serde::de::Error::custom(format!("{k} is listed twice")));
                }
                out.insert(k, v);
            }
            Ok(out)
        }
    }
    d.deserialize_map(Unique(std::marker::PhantomData))
}

impl Manifest {
    /// How many task files the backup holds.
    pub fn tasks(&self) -> u32 {
        self.lists.values().sum()
    }
}

/// What to publish. File names are `data/<collection>/<file>` or `evidence/<kind>/<file>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Draft {
    pub created: DateTime<Utc>,
    pub reason: Reason,
    pub version: String,
    pub storage: StorageFormat,
    pub lists: BTreeMap<String, u32>,
    pub files: BTreeMap<String, Vec<u8>>,
    pub incomplete: Vec<Affected>,
    pub drop: Option<String>,
    /// The new backup's sequence is higher than this, also after the newest ones were deleted.
    pub after: u64,
    /// A backup in use: making this one does not remove it.
    pub keeps: Option<String>,
}

impl Draft {
    pub fn new(reason: Reason, created: DateTime<Utc>) -> Draft {
        Draft {
            created,
            reason,
            version: env!("CARGO_PKG_VERSION").to_string(),
            storage: StorageFormat::New,
            lists: BTreeMap::new(),
            files: BTreeMap::new(),
            incomplete: Vec::new(),
            drop: None,
            after: 0,
            keeps: None,
        }
    }
}

/// Where publishing can be interrupted, for tests.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Files,
    Sums,
    Verified,
    BeforeRename,
}

/// A backup as `list` finds it: only its manifest was read and checked.
#[derive(Debug)]
pub struct Listed {
    pub id: String,
    pub manifest: io::Result<Manifest>,
}

/// A backup whose every byte was checked while it was read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Verified {
    pub manifest: Manifest,
    /// Of the file itself, which may say more than this version understands.
    pub manifest_sha256: String,
    pub files: BTreeMap<String, Vec<u8>>,
}

#[derive(Debug, Serialize, Deserialize)]
struct StoreFile {
    format: u32,
    id: String,
}

#[derive(Debug, Clone)]
pub struct Store {
    dir: PathBuf,
    id: String,
}

fn invalid(m: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, m.into())
}

/// Lowercase hex SHA-256.
pub fn sha256(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// One plain visible path component that fits a line of `SHA256SUMS`.
fn plain(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('.')
        && !name.contains(['/', '\\', '\0'])
        && !name.chars().any(char::is_control)
}

/// `data/<collection>/<file>` or `evidence/<kind>/<file>`.
fn check_name(name: &str) -> io::Result<()> {
    let parts: Vec<&str> = name.split('/').collect();
    match parts.as_slice() {
        ["data" | "evidence", dir, file] if plain(dir) && plain(file) => Ok(()),
        _ => Err(invalid(format!("not a plain backup file name: {name:?}"))),
    }
}

fn check_id(id: &str) -> io::Result<()> {
    if plain(id) && id != STORE_FILE {
        Ok(())
    } else {
        Err(invalid(format!("not a backup id: {id:?}")))
    }
}

fn private_dir(dir: &Path) -> io::Result<()> {
    DirBuilder::new().mode(0o700).create(dir)
}

fn write_new(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut f = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
        .map_err(|e| at(path, e))?;
    f.write_all(bytes).map_err(|e| at(path, e))?;
    f.sync_all().map_err(|e| at(path, e))
}

/// In a new folder only the names themselves can be the trouble: too long for the disk, or two
/// that it takes for the same, such as `A.ics` and `a.ics`. Another try would end the same way.
fn refused_name(e: io::Error) -> io::Error {
    match e.kind() {
        io::ErrorKind::AlreadyExists | io::ErrorKind::InvalidFilename => io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("the backup disk cannot hold a file name: {e}"),
        ),
        _ => e,
    }
}

fn at(path: &Path, e: io::Error) -> io::Error {
    io::Error::new(e.kind(), format!("{}: {e}", path.display()))
}

/// A file that is there, but not with the bytes that were backed up.
#[derive(Debug)]
struct Altered(String);

impl std::fmt::Display for Altered {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Altered {}

fn altered(what: String) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, Altered(what))
}

/// Whether an error passed to `bad` (see [`read_backup`]) says that a file is lost or has other
/// bytes. Any other one may come from the disk, or from a folder that is no backup any more.
pub fn is_damage(e: &io::Error) -> bool {
    e.kind() == io::ErrorKind::NotFound || e.get_ref().is_some_and(|x| x.is::<Altered>())
}

/// Whether two paths lead to the same folder on disk.
pub fn same_folder(a: &Path, b: &Path) -> io::Result<bool> {
    let id = |p: &Path| {
        fs::metadata(p)
            .map(|m| (m.dev(), m.ino()))
            .map_err(|e| at(p, e))
    };
    Ok(id(a)? == id(b)?)
}

/// Reads a plain file with one name, through a handle that was checked, never a link.
fn read_plain(path: &Path, max: u64) -> io::Result<Vec<u8>> {
    let f = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .map_err(|e| at(path, e))?;
    let meta = f.metadata()?;
    if !meta.is_file() || meta.nlink() != 1 {
        return Err(invalid(format!("{}: not a plain file", path.display())));
    }
    let mut bytes = Vec::new();
    f.take(max.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(|e| at(path, e))?;
    if bytes.len() as u64 > max {
        return Err(altered(format!("{}: too large", path.display())));
    }
    Ok(bytes)
}

fn plain_dir(path: &Path) -> io::Result<()> {
    let meta = fs::symlink_metadata(path).map_err(|e| at(path, e))?;
    if meta.is_dir() {
        Ok(())
    } else {
        Err(invalid(format!("{}: not a plain folder", path.display())))
    }
}

/// Renames folder `from` to `to`, which must not exist. File systems without such a rename
/// get a check and an ordinary one: rename(2) never replaces a folder that is not empty.
pub(crate) fn rename_new(from: &Path, to: &Path) -> io::Result<()> {
    let c = |p: &Path| CString::new(p.as_os_str().as_bytes()).map_err(io::Error::other);
    let (a, b) = (c(from)?, c(to)?);
    #[cfg(target_os = "linux")]
    // SAFETY: both paths are NUL-terminated and outlive the call.
    let r = unsafe {
        libc::syscall(
            libc::SYS_renameat2,
            libc::AT_FDCWD,
            a.as_ptr(),
            libc::AT_FDCWD,
            b.as_ptr(),
            1u32, // RENAME_NOREPLACE
        )
    };
    #[cfg(target_os = "macos")]
    // SAFETY: both paths are NUL-terminated and outlive the call.
    let r = unsafe { libc::renamex_np(a.as_ptr(), b.as_ptr(), libc::RENAME_EXCL) };
    if r == 0 {
        return Ok(());
    }
    let e = io::Error::last_os_error();
    match e.raw_os_error() {
        Some(n) if [libc::EINVAL, libc::ENOSYS, libc::ENOTSUP].contains(&n) => {
            if fs::symlink_metadata(to).is_ok() {
                return Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    format!("{} exists", to.display()),
                ));
            }
            fs::rename(from, to)
        }
        _ => Err(at(to, e)),
    }
}

/// The lines of `SHA256SUMS`: name to hash. Each name once.
fn parse_sums(bytes: &[u8]) -> io::Result<BTreeMap<String, String>> {
    let text = std::str::from_utf8(bytes).map_err(|_| invalid("SHA256SUMS is not text"))?;
    let mut out = BTreeMap::new();
    for line in text.lines() {
        let (hash, name) = line
            .split_once("  ")
            .filter(|(h, _)| h.len() == 64 && h.bytes().all(|b| b.is_ascii_hexdigit()))
            .ok_or_else(|| invalid("SHA256SUMS has a line that cannot be read"))?;
        if name != MANIFEST {
            check_name(name)?;
        }
        if out.insert(name.to_string(), hash.to_string()).is_some() {
            return Err(invalid(format!("SHA256SUMS lists {name} twice")));
        }
    }
    Ok(out)
}

/// The manifest of the backup folder `dir`, checked against its hash, with that hash and those
/// of the other files.
fn read_manifest(dir: &Path) -> io::Result<(Manifest, String, BTreeMap<String, String>)> {
    plain_dir(dir)?;
    let mut sums = parse_sums(&read_plain(&dir.join(SUMS), MAX_BYTES)?)?;
    let bytes = read_plain(&dir.join(MANIFEST), MAX_BYTES)?;
    let hash = sha256(&bytes);
    if sums.remove(MANIFEST).as_deref() != Some(hash.as_str()) {
        return Err(invalid("manifest.json does not match its hash"));
    }
    let m: Manifest =
        serde_json::from_slice(&bytes).map_err(|e| invalid(format!("manifest.json: {e}")))?;
    if m.format != FORMAT {
        return Err(invalid(format!(
            "backup format {} needs a newer Twydo",
            m.format
        )));
    }
    let mut tasks: BTreeMap<String, u32> = m.lists.keys().map(|c| (c.clone(), 0)).collect();
    for name in m.files.keys() {
        let Some((list, file)) = name.strip_prefix("data/").and_then(|r| r.split_once('/')) else {
            continue;
        };
        let n = tasks
            .get_mut(list)
            .ok_or_else(|| invalid(format!("manifest.json: {name} is in no list")))?;
        *n += u32::from(file.ends_with(".ics"));
    }
    if tasks != m.lists {
        return Err(invalid("manifest.json counts other tasks than it lists"));
    }
    Ok((m, hash, sums))
}

/// Reads the backup folder `dir`; every file is hashed as it is read. What is damaged, lost or
/// does not belong there is passed to `bad`, which may let the rest go on.
pub fn read_backup(
    dir: &Path,
    bad: &mut dyn FnMut(&str, io::Error) -> io::Result<()>,
) -> io::Result<Verified> {
    let (manifest, manifest_sha256, sums) = read_manifest(dir)?;
    let listed: BTreeMap<&String, &String> =
        manifest.files.iter().map(|(n, f)| (n, &f.sha256)).collect();
    if listed != sums.iter().collect() {
        return Err(invalid("manifest.json and SHA256SUMS list different files"));
    }
    let mut folders: BTreeSet<String> =
        manifest.lists.keys().map(|c| format!("data/{c}")).collect();
    for name in manifest.files.keys() {
        check_name(name)?;
        folders.insert(name.rsplit_once('/').expect("checked").0.to_string());
    }
    let mut roots: BTreeSet<&str> = BTreeSet::from(["data"]);
    for f in &folders {
        let (root, sub) = f.split_once('/').expect("two parts");
        if !plain(sub) {
            return Err(invalid(format!("not a plain folder name: {f:?}")));
        }
        roots.insert(root);
    }
    let names = |p: &Path| -> io::Result<BTreeSet<String>> {
        plain_dir(p)?;
        fs::read_dir(p)
            .map_err(|e| at(p, e))?
            .map(|e| {
                e?.file_name()
                    .into_string()
                    .map_err(|n| invalid(format!("unexpected name {n:?}")))
            })
            .collect()
    };
    // Links and the like: nothing below them is read.
    let unsafe_folders: RefCell<BTreeSet<String>> = RefCell::default();
    // Compares a folder, `rel` below `dir`, with what it should hold. A lost file is reported
    // once, when it is read below; a lost folder without files only here.
    let mut same = |rel: &str, want: &BTreeSet<String>| -> io::Result<()> {
        let have = match names(&dir.join(rel)) {
            Ok(have) => have,
            // Its files are reported one by one below.
            Err(e)
                if e.kind() == io::ErrorKind::NotFound
                    && manifest
                        .files
                        .keys()
                        .any(|n| n.starts_with(&format!("{rel}/"))) =>
            {
                return Ok(());
            }
            Err(e) => {
                unsafe_folders.borrow_mut().insert(rel.to_string());
                return bad(rel, e);
            }
        };
        let sub = |n: &str| {
            if rel.is_empty() {
                n.to_string()
            } else {
                format!("{rel}/{n}")
            }
        };
        for n in have.difference(want) {
            bad(&sub(n), invalid(format!("{} does not belong here", sub(n))))?;
        }
        Ok(())
    };
    let mut top: BTreeSet<String> = roots.iter().map(|r| r.to_string()).collect();
    top.extend([MANIFEST.to_string(), SUMS.to_string()]);
    same("", &top)?;
    for root in &roots {
        let want = folders
            .iter()
            .filter_map(|f| f.strip_prefix(&format!("{root}/")).map(str::to_string))
            .collect();
        same(root, &want)?;
    }
    for folder in &folders {
        let root = folder.split('/').next().unwrap_or_default();
        if unsafe_folders.borrow().contains(root) {
            unsafe_folders.borrow_mut().insert(folder.clone());
            continue;
        }
        let want = manifest
            .files
            .keys()
            .filter_map(|n| n.strip_prefix(&format!("{folder}/")).map(str::to_string))
            .collect();
        same(folder, &want)?;
    }
    let mut files = BTreeMap::new();
    let mut left = MAX_BYTES;
    for (name, info) in &manifest.files {
        let folder = name.rsplit_once('/').expect("checked").0;
        if unsafe_folders.borrow().contains(folder) {
            bad(name, invalid(format!("{folder} is not a plain folder")))?;
            continue;
        }
        if info.size > left {
            return Err(invalid("more than 256 MB of task files"));
        }
        let read = read_plain(&dir.join(name), info.size).and_then(|b| {
            if b.len() as u64 == info.size && sha256(&b) == info.sha256 {
                Ok(b)
            } else {
                Err(altered(format!("{name} does not match its hash")))
            }
        });
        match read {
            Ok(b) => {
                left -= b.len() as u64;
                files.insert(name.clone(), b);
            }
            Err(e) => bad(name, e)?,
        }
    }
    Ok(Verified {
        manifest,
        manifest_sha256,
        files,
    })
}

impl Store {
    /// Makes the new or empty folder `dir` a store.
    pub fn create(dir: &Path) -> io::Result<Store> {
        Self::create_as(dir, &Self::new_id())
    }

    pub(super) fn new_id() -> String {
        uuid::Uuid::new_v4().simple().to_string()
    }

    /// Whether `dir` can become a store: new, empty, or left by a [`Store::create`] cut off
    /// before it was one.
    pub(super) fn check_free(dir: &Path) -> io::Result<()> {
        let entries = match fs::read_dir(dir) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
            r => r?,
        };
        for e in entries {
            let name = e?.file_name();
            if name != LOCK_FILE && name != NEW_STORE_FILE {
                return Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    format!("{} is not empty; choose a new folder", dir.display()),
                ));
            }
        }
        Ok(())
    }

    /// [`Store::create`] with an id noted down before.
    pub(super) fn create_as(dir: &Path, id: &str) -> io::Result<Store> {
        Self::check_free(dir)?;
        create_dirs_durable(dir)?;
        fs::set_permissions(dir, std::os::unix::fs::PermissionsExt::from_mode(0o700))?;
        let file = StoreFile {
            format: FORMAT,
            id: id.to_string(),
        };
        let lock = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .open(dir.join(LOCK_FILE))?;
        lock.lock()?;
        // Another device may have set it up while this one waited.
        Self::check_free(dir)?;
        // Whole or not there: half a file would be neither a store nor a free folder.
        let new = dir.join(NEW_STORE_FILE);
        match fs::remove_file(&new) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(at(&new, e)),
            _ => {}
        }
        let text = serde_json::to_vec_pretty(&file).map_err(io::Error::other)?;
        write_new(&new, &text)?;
        fs::rename(&new, dir.join(STORE_FILE))?;
        sync_dir(dir)?;
        Ok(Store {
            dir: dir.to_path_buf(),
            id: file.id,
        })
    }

    /// Opens the store in `dir` for writing; it must be the one with id `id`.
    pub fn open(dir: &Path, id: &str) -> io::Result<Store> {
        let s = Store {
            dir: dir.to_path_buf(),
            id: id.to_string(),
        };
        s.check_id_on_disk()?;
        Ok(s)
    }

    /// Opens any store, to read it.
    pub fn open_read_only(dir: &Path) -> io::Result<Store> {
        let id = Self::id_at(dir)
            .map_err(|e| invalid(format!("{} is not a backup folder: {e}", dir.display())))?;
        Ok(Store {
            dir: dir.to_path_buf(),
            id,
        })
    }

    fn id_at(dir: &Path) -> io::Result<String> {
        let f: StoreFile = serde_json::from_slice(&read_plain(&dir.join(STORE_FILE), 64 * 1024)?)
            .map_err(|e| invalid(e.to_string()))?;
        if f.format != FORMAT {
            return Err(invalid("it needs a newer Twydo"));
        }
        Ok(f.id)
    }

    /// Its error says nothing about the backups: the disk may only be unplugged.
    fn check_id_on_disk(&self) -> io::Result<()> {
        match Self::id_at(&self.dir) {
            Ok(id) if id == self.id => Ok(()),
            _ => Err(io::Error::new(
                io::ErrorKind::NotConnected,
                format!(
                    "backup folder {} is not the expected one; is its disk mounted?",
                    self.dir.display()
                ),
            )),
        }
    }

    pub fn path(&self) -> &Path {
        &self.dir
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    fn write_lock(&self) -> io::Result<File> {
        let f = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .open(self.dir.join(LOCK_FILE))?;
        f.lock()?;
        // The wait may have been long: the folder must still be the one that was opened, and
        // the lock the one in it.
        self.check_id_on_disk()?;
        let there = fs::metadata(self.dir.join(LOCK_FILE))?;
        let held = f.metadata()?;
        if (there.dev(), there.ino()) != (held.dev(), held.ino()) {
            return Err(invalid(format!(
                "backup folder {} was replaced meanwhile",
                self.dir.display()
            )));
        }
        Ok(f)
    }

    /// Keeps removals away while reading. A copy without a usable lock is read without one:
    /// a file that vanishes is then an error, never a wrong result.
    pub fn read_lock(&self) -> Option<File> {
        let f = File::open(self.dir.join(LOCK_FILE)).ok()?;
        f.lock_shared().ok()?;
        Some(f)
    }

    /// Every visible backup, newest first; those whose manifest cannot be read come last.
    pub fn list(&self) -> io::Result<Vec<Listed>> {
        let _lock = self.read_lock();
        // The wait may have been long.
        self.check_id_on_disk()?;
        let all = self.list_locked()?;
        let errors = all.iter().filter_map(|l| l.manifest.as_ref().err());
        for e in errors {
            self.still_there(e)?;
        }
        Ok(all)
    }

    /// A backup that looks damaged may have gone with its disk while it was read.
    fn still_there(&self, e: &io::Error) -> io::Result<()> {
        match Health::of_error(e) {
            Health::Damaged => self.check_id_on_disk(),
            _ => Ok(()),
        }
    }

    fn list_locked(&self) -> io::Result<Vec<Listed>> {
        let mut out = Vec::new();
        for e in fs::read_dir(&self.dir).map_err(|e| at(&self.dir, e))? {
            let e = e?;
            let id = e.file_name().to_string_lossy().into_owned();
            // Hidden are the lock and unfinished work.
            if id.starts_with('.') || id == STORE_FILE {
                continue;
            }
            let read = check_id(&id).and_then(|()| read_manifest(&e.path()));
            let manifest = read.and_then(|(m, _, _)| {
                if m.id == id {
                    Ok(m)
                } else {
                    Err(invalid("the manifest names another backup"))
                }
            });
            out.push(Listed { id, manifest });
        }
        let key = |l: &Listed| l.manifest.as_ref().map_or(0, |m| m.sequence);
        out.sort_by(|a, b| (key(b), &b.id).cmp(&(key(a), &a.id)));
        Ok(out)
    }

    /// Reads and checks backup `id` completely.
    pub fn read(&self, id: &str) -> io::Result<Verified> {
        self.read_with(id, &mut |_, e| Err(e))
    }

    /// [`Store::read`], with a say about each file that fails (see [`read_backup`]).
    pub fn read_with(
        &self,
        id: &str,
        bad: &mut dyn FnMut(&str, io::Error) -> io::Result<()>,
    ) -> io::Result<Verified> {
        check_id(id)?;
        let _lock = self.read_lock();
        self.check_id_on_disk()?;
        let mut failed = false;
        let mut bad = |file: &str, e: io::Error| {
            failed = true;
            bad(file, e)
        };
        let v = match read_backup(&self.dir.join(id), &mut bad) {
            Err(e) => {
                self.still_there(&e)?;
                return Err(e);
            }
            Ok(v) => v,
        };
        // What was lost may have gone with the disk.
        if failed {
            self.check_id_on_disk()?;
        }
        if v.manifest.id != id {
            return Err(invalid("the manifest names another backup"));
        }
        Ok(v)
    }

    pub fn publish(&self, draft: &Draft) -> io::Result<Manifest> {
        self.publish_with(draft, &|_| Ok(()))
    }

    /// [`Store::publish`], calling `step` at each point where it can be interrupted.
    #[doc(hidden)]
    pub fn publish_with(
        &self,
        draft: &Draft,
        step: &dyn Fn(Step) -> io::Result<()>,
    ) -> io::Result<Manifest> {
        let lists = draft.lists.keys().map(|c| format!("data/{c}/x"));
        for name in draft.files.keys().cloned().chain(lists) {
            check_name(&name)
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e.to_string()))?;
        }
        if draft.files.values().map(|b| b.len() as u64).sum::<u64>() > MAX_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "more than 256 MB of task files; no backup was made",
            ));
        }
        self.check_id_on_disk()?;
        let _lock = self.write_lock()?;
        self.clean()?;
        let sequence = self
            .list_locked()?
            .iter()
            .filter_map(|l| l.manifest.as_ref().ok())
            .map(|m| m.sequence)
            .max()
            .unwrap_or(0)
            .max(draft.after)
            + 1;
        let manifest = Manifest {
            format: FORMAT,
            id: crate::store::journal::new_op_id(draft.created),
            sequence,
            created: draft.created,
            reason: draft.reason,
            version: draft.version.clone(),
            storage: draft.storage,
            lists: draft.lists.clone(),
            files: draft
                .files
                .iter()
                .map(|(n, b)| {
                    let info = FileInfo {
                        size: b.len() as u64,
                        sha256: sha256(b),
                    };
                    (n.clone(), info)
                })
                .collect(),
            incomplete: draft.incomplete.clone(),
            drop: draft.drop.clone(),
        };
        let partial = self.dir.join(format!("{PARTIAL}{}", manifest.id));
        let done = self.write_partial(&partial, draft, &manifest, step);
        if done.is_err() {
            // Best effort: the next backup cleans up whatever is left.
            let _ = fs::remove_dir_all(&partial);
        }
        done.map(|()| manifest)
    }

    fn write_partial(
        &self,
        partial: &Path,
        draft: &Draft,
        manifest: &Manifest,
        step: &dyn Fn(Step) -> io::Result<()>,
    ) -> io::Result<()> {
        private_dir(partial)?;
        let mut folders = BTreeSet::from(["data".to_string()]);
        folders.extend(draft.lists.keys().map(|c| format!("data/{c}")));
        for name in draft.files.keys() {
            let folder = name.rsplit_once('/').expect("checked").0;
            folders.insert(folder.split_once('/').expect("checked").0.to_string());
            folders.insert(folder.to_string());
        }
        // Sorted, so a folder comes before what is in it.
        for f in &folders {
            private_dir(&partial.join(f)).map_err(refused_name)?;
        }
        for (name, bytes) in &draft.files {
            write_new(&partial.join(name), bytes).map_err(refused_name)?;
        }
        step(Step::Files)?;
        let text = serde_json::to_vec_pretty(manifest).map_err(io::Error::other)?;
        write_new(&partial.join(MANIFEST), &text)?;
        let mut sums = format!("{}  {MANIFEST}\n", sha256(&text));
        for (name, info) in &manifest.files {
            sums.push_str(&format!("{}  {name}\n", info.sha256));
        }
        write_new(&partial.join(SUMS), sums.as_bytes())?;
        for f in folders.iter().rev() {
            sync_dir(&partial.join(f))?;
        }
        sync_dir(partial)?;
        step(Step::Sums)?;
        let back = read_backup(partial, &mut |_, e| Err(e))?;
        if back.files != draft.files || back.manifest != *manifest {
            return Err(invalid("the backup does not read back as it was written"));
        }
        step(Step::Verified)?;
        step(Step::BeforeRename)?;
        self.check_id_on_disk()?;
        rename_new(partial, &self.dir.join(&manifest.id))?;
        sync_dir(&self.dir)
    }

    /// Removes what an interrupted run left. The caller holds the write lock.
    fn clean(&self) -> io::Result<()> {
        for e in fs::read_dir(&self.dir)? {
            let e = e?;
            let name = e.file_name().to_string_lossy().into_owned();
            if (name.starts_with(PARTIAL) || name.starts_with(DELETING)) && e.file_type()?.is_dir()
            {
                fs::remove_dir_all(e.path())?;
            }
        }
        Ok(())
    }

    pub fn remove(&self, id: &str) -> io::Result<()> {
        self.remove_with(id, &|| Ok(()))
    }

    /// [`Store::remove`]; `hidden` runs once the backup is no longer visible.
    #[doc(hidden)]
    pub fn remove_with(&self, id: &str, hidden: &dyn Fn() -> io::Result<()>) -> io::Result<()> {
        check_id(id)?;
        self.check_id_on_disk()?;
        let _lock = self.write_lock()?;
        let to = self.dir.join(format!("{DELETING}{id}"));
        rename_new(&self.dir.join(id), &to)?;
        sync_dir(&self.dir)?;
        hidden()?;
        fs::remove_dir_all(&to)
    }
}
