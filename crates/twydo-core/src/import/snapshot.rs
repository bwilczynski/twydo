//! The on-disk snapshot of a 2Do-format account: `<dir>/snapshot.json` and
//! `<dir>/files/<collection id>/r<n>.ics`, with a SHA-256 of every body.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::account::Binding;
use super::{ImportError, ResourceKey};

const MANIFEST: &str = "snapshot.json";
const FILES: &str = "files";
/// The manifest format; the first one was never released.
pub const FORMAT: u32 = 2;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceSnapshot {
    pub format: u32,
    pub source_url: String,
    pub username: String,
    /// The account the snapshot was downloaded from.
    pub binding: Binding,
    pub downloaded: DateTime<Utc>,
    pub collections: Vec<SourceCollection>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceCollection {
    pub id: String,
    pub href: String,
    pub name: Option<String>,
    pub color: Option<String>,
    pub resources: Vec<SourceResource>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceResource {
    pub href: String,
    pub etag: String,
    /// `r<n>.ics` by position in the collection.
    pub file: String,
    /// Hex SHA-256 of the body.
    pub sha256: String,
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Hex SHA-256 of `bytes`.
pub fn sha256_hex(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes))
}

fn refused(msg: impl Into<String>) -> ImportError {
    ImportError::Refused(msg.into())
}

fn safe_id(id: &str) -> bool {
    !id.is_empty() && !id.starts_with('.') && !id.contains(['/', '\\', '\0'])
}

impl SourceCollection {
    pub fn key(&self, r: &SourceResource) -> ResourceKey {
        ResourceKey {
            collection: self.id.clone(),
            href: r.href.clone(),
        }
    }
}

impl SourceSnapshot {
    /// Format, ids, hrefs and file names, without touching the disk.
    fn validate(&self) -> Result<(), ImportError> {
        if self.format != FORMAT {
            return Err(refused(format!(
                "unsupported snapshot format {}",
                self.format
            )));
        }
        let mut ids = BTreeSet::new();
        let mut hrefs = BTreeSet::new();
        for c in &self.collections {
            if !safe_id(&c.id) {
                return Err(refused(format!("unsafe collection id {:?}", c.id)));
            }
            if !ids.insert(c.id.as_str()) {
                return Err(refused(format!("duplicate collection id {}", c.id)));
            }
            for (n, r) in c.resources.iter().enumerate() {
                if !hrefs.insert(r.href.as_str()) {
                    return Err(refused(format!("duplicate href {}", r.href)));
                }
                if r.file != format!("r{n}.ics") {
                    return Err(refused(format!("unexpected file name {}/{}", c.id, r.file)));
                }
            }
        }
        Ok(())
    }

    /// Reads and verifies the snapshot in `dir`; also returns the hex SHA-256 of `snapshot.json`.
    pub fn load(dir: &Path) -> Result<(SourceSnapshot, String), ImportError> {
        real(dir, true)?;
        real(&dir.join(MANIFEST), false)?;
        let raw = fs::read(dir.join(MANIFEST))?;
        let snap: SourceSnapshot = serde_json::from_slice(&raw)
            .map_err(|e| refused(format!("unreadable {MANIFEST}: {e}")))?;
        snap.validate()?;
        snap.check_files(dir)?;
        Ok((snap, sha256_hex(&raw)))
    }

    fn check_files(&self, dir: &Path) -> Result<(), ImportError> {
        let top = names(dir)?;
        if let Some(extra) = top.iter().find(|n| *n != MANIFEST && *n != FILES) {
            return Err(refused(format!("unexpected file {extra}")));
        }
        let files = dir.join(FILES);
        if self.collections.is_empty() && fs::symlink_metadata(&files).is_err() {
            return Ok(());
        }
        real(&files, true)?;
        let ids: BTreeSet<&str> = self.collections.iter().map(|c| c.id.as_str()).collect();
        for name in names(&files)? {
            if !ids.contains(name.as_str()) {
                return Err(refused(format!("unexpected file {FILES}/{name}")));
            }
        }
        for c in &self.collections {
            let cdir = files.join(&c.id);
            let expected: BTreeSet<&str> = c.resources.iter().map(|r| r.file.as_str()).collect();
            if fs::symlink_metadata(&cdir).is_ok() {
                real(&cdir, true)?;
                for name in names(&cdir)? {
                    if !expected.contains(name.as_str()) {
                        return Err(refused(format!("unexpected file {}/{name}", c.id)));
                    }
                }
            }
            for r in &c.resources {
                let label = format!("{}/{}", c.id, r.file);
                let path = cdir.join(&r.file);
                let meta = fs::symlink_metadata(&path)
                    .map_err(|_| ImportError::Changed(format!("{label} is missing")))?;
                if !meta.is_file() {
                    return Err(refused(format!("{label} is not a regular file")));
                }
                if sha256_hex(&fs::read(&path)?) != r.sha256 {
                    return Err(ImportError::Changed(format!("{label} differs")));
                }
            }
        }
        Ok(())
    }

    /// Writes the bodies, then `snapshot.json` (temp file, fsync, rename); returns the hex
    /// SHA-256 of `snapshot.json`.
    pub fn save(
        &self,
        dir: &Path,
        bodies: &BTreeMap<ResourceKey, Vec<u8>>,
    ) -> Result<String, ImportError> {
        self.validate()?;
        for c in &self.collections {
            let cdir = dir.join(FILES).join(&c.id);
            fs::create_dir_all(&cdir)?;
            for d in [&cdir, &dir.join(FILES), &dir.to_path_buf()] {
                sync_dir(d)?;
            }
            for r in &c.resources {
                let body = bodies
                    .get(&c.key(r))
                    .ok_or_else(|| refused(format!("no body for {}", c.key(r))))?;
                if sha256_hex(body) != r.sha256 {
                    return Err(refused(format!("body of {} does not match", c.key(r))));
                }
                write_synced(&cdir.join(&r.file), body)?;
            }
            sync_dir(&cdir)?;
        }
        let json = serde_json::to_vec_pretty(self).expect("a snapshot serialises");
        let tmp = dir.join(format!("{MANIFEST}.tmp"));
        write_synced(&tmp, &json)?;
        fs::rename(&tmp, dir.join(MANIFEST))?;
        sync_dir(dir)?;
        Ok(sha256_hex(&json))
    }

    /// The verified body of the resource `key`.
    pub fn body(&self, dir: &Path, key: &ResourceKey) -> Result<Vec<u8>, ImportError> {
        let (c, r) = self
            .collections
            .iter()
            .filter(|c| c.id == key.collection)
            .flat_map(|c| c.resources.iter().map(move |r| (c, r)))
            .find(|(_, r)| r.href == key.href)
            .ok_or_else(|| refused(format!("unknown resource {key}")))?;
        let label = format!("{}/{}", c.id, r.file);
        let bytes = fs::read(dir.join(FILES).join(&c.id).join(&r.file))
            .map_err(|_| ImportError::Changed(format!("{label} is missing")))?;
        if sha256_hex(&bytes) != r.sha256 {
            return Err(ImportError::Changed(format!("{label} differs")));
        }
        Ok(bytes)
    }

    /// Writes a vdir under `into` (`<id>/<file>`, with `displayname` and `color` files when
    /// known) for `vdir::load_as`. A resource whose `bodies` is `None` is left out.
    pub fn stage(
        &self,
        _dir: &Path,
        into: &Path,
        bodies: impl Fn(&ResourceKey) -> Option<Vec<u8>>,
    ) -> std::io::Result<()> {
        for c in &self.collections {
            let cdir: PathBuf = into.join(&c.id);
            fs::create_dir_all(&cdir)?;
            if let Some(name) = &c.name {
                fs::write(cdir.join("displayname"), name)?;
            }
            if let Some(color) = &c.color {
                fs::write(cdir.join("color"), color)?;
            }
            for r in &c.resources {
                if let Some(body) = bodies(&c.key(r)) {
                    fs::write(cdir.join(&r.file), body)?;
                }
            }
        }
        Ok(())
    }
}

/// Entry names of `dir`, sorted; a symlink is an entry like any other.
fn names(dir: &Path) -> std::io::Result<Vec<String>> {
    let mut out = Vec::new();
    for e in fs::read_dir(dir)? {
        out.push(e?.file_name().to_string_lossy().into_owned());
    }
    out.sort();
    Ok(out)
}

/// Flushes a directory's entries to disk.
pub(super) fn sync_dir(dir: &Path) -> std::io::Result<()> {
    File::open(dir)?.sync_all()
}

/// Refuses a symlink, and anything that is not a directory (`dir`) or a regular file.
fn real(path: &Path, dir: bool) -> Result<(), ImportError> {
    let meta = fs::symlink_metadata(path)?;
    if meta.file_type().is_symlink() {
        return Err(refused(format!("{} is a symlink", path.display())));
    }
    if (dir && !meta.is_dir()) || (!dir && !meta.is_file()) {
        return Err(refused(format!(
            "{} is not a regular entry",
            path.display()
        )));
    }
    Ok(())
}

fn write_synced(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut f = File::create(path)?;
    f.write_all(bytes)?;
    f.sync_all()
}
