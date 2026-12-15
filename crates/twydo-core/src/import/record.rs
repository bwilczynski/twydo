//! The durable import record under `<new vdir state>/import/`: what the import will create on
//! the new account, written completely before the first server write.

use std::collections::BTreeSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use super::ImportError;
use super::account::Binding;
use super::snapshot::sha256_hex;
use crate::store::fsio::{create_dirs_durable, sync_dir, write_atomic};

/// The record format.
pub const FORMAT: u32 = 1;
const RECORD: &str = "record.json";
const PAYLOADS: &str = "payloads";
const QUARANTINE: &str = "quarantine";

/// The record directory of the new vdir state `state`.
pub fn dir_of(state: &Path) -> PathBuf {
    state.join("import")
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlannedList {
    /// The collection id in the old account.
    pub old_id: String,
    /// The collection id in the new account.
    pub new_id: String,
    /// The href the collection gets, with a trailing slash.
    pub href: String,
    pub name: String,
    /// `#RRGGBB`.
    pub color: String,
    pub alpha_dropped: bool,
    /// The old list had no usable colour; a default was written.
    #[serde(default)]
    pub color_defaulted: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlannedResource {
    /// The collection id and href of the resource in the snapshot.
    pub collection: String,
    pub source_href: String,
    /// The new list the resource goes to.
    pub list: String,
    /// The name below the list's href.
    pub file: String,
    /// Hex SHA-256 of the payload.
    pub sha256: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportRecord {
    pub format: u32,
    pub snapshot_dir: PathBuf,
    pub snapshot_hash: String,
    pub old: Binding,
    pub new: Binding,
    /// Calendars the new account already had, as `(id, href)`.
    pub existing: Vec<(String, String)>,
    pub now: DateTime<Utc>,
    pub accept: BTreeSet<String>,
    /// A digest of the formats, the reminder settings and the old list preferences.
    pub inputs_digest: String,
    pub lists: Vec<PlannedList>,
    pub resources: Vec<PlannedResource>,
    pub report: String,
    /// The printed configuration with the new ids.
    pub config: String,
    pub done: bool,
}

fn refused(msg: impl Into<String>) -> ImportError {
    ImportError::Refused(msg.into())
}

fn write_file(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        create_dirs_durable(parent)?;
    }
    write_atomic(path, bytes)
}

fn text(bytes: Vec<u8>, what: &str) -> io::Result<Vec<u8>> {
    if std::str::from_utf8(&bytes).is_err() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("{what} is not UTF-8"),
        ));
    }
    Ok(bytes)
}

/// Archives the original body of a quarantined resource: `quarantine/<collection>/<file>`.
pub fn save_quarantined(dir: &Path, collection: &str, file: &str, body: &[u8]) -> io::Result<()> {
    write_file(&dir.join(QUARANTINE).join(collection).join(file), body)
}

/// Writes the payloads, then the record, which is written last: a record that exists is
/// complete. A payload that is not UTF-8 is refused.
pub fn save(dir: &Path, rec: &ImportRecord, payloads: &[(String, String)]) -> io::Result<()> {
    create_dirs_durable(dir)?;
    // A directory that already existed (a failed attempt's `import/`) may not be durable yet.
    sync_dir(dir)?;
    if let Some(parent) = dir.parent() {
        sync_dir(parent)?;
    }
    for (sha, body) in payloads {
        let bytes = text(body.clone().into_bytes(), "a payload")?;
        if &sha256_hex(&bytes) != sha {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "a payload does not match its hash",
            ));
        }
        write_file(&dir.join(PAYLOADS).join(format!("{sha}.ics")), &bytes)?;
    }
    let json = serde_json::to_vec_pretty(rec).map_err(io::Error::other)?;
    write_file(&dir.join(RECORD), &json)
}

/// The record in `dir`, `None` when there is none. An unreadable record, or a missing or
/// changed payload, is an error.
pub fn load(dir: &Path) -> Result<Option<ImportRecord>, ImportError> {
    let raw = match fs::read(dir.join(RECORD)) {
        Ok(raw) => raw,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    let rec: ImportRecord = serde_json::from_slice(&raw)
        .map_err(|e| refused(format!("the import record is unreadable: {e}")))?;
    if rec.format != FORMAT {
        return Err(refused(format!(
            "unsupported import record format {}",
            rec.format
        )));
    }
    for r in &rec.resources {
        payload(dir, &r.sha256)?;
    }
    Ok(Some(rec))
}

/// Whether `dir` holds a `record.json` at all, readable or not. Only `NotFound` means no; any
/// other error is an error.
pub fn exists(dir: &Path) -> io::Result<bool> {
    match dir.join(RECORD).symlink_metadata() {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

/// Whether `dir` holds an import record that is not done. Only `record.json` is read (no
/// payload); a missing record is `false`, an unreadable one an error.
pub fn unfinished(dir: &Path) -> Result<bool, ImportError> {
    let raw = match fs::read(dir.join(RECORD)) {
        Ok(raw) => raw,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e.into()),
    };
    let rec: ImportRecord = serde_json::from_slice(&raw)
        .map_err(|e| refused(format!("the import record is unreadable: {e}")))?;
    if rec.format != FORMAT {
        return Err(refused(format!(
            "unsupported import record format {}",
            rec.format
        )));
    }
    Ok(!rec.done)
}

/// The verified payload with hash `sha256`.
pub fn payload(dir: &Path, sha256: &str) -> Result<String, ImportError> {
    if sha256.is_empty() || !sha256.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(refused("the import record names an invalid payload"));
    }
    let path = dir.join(PAYLOADS).join(format!("{sha256}.ics"));
    let bytes = fs::read(&path)
        .map_err(|e| refused(format!("import payload {sha256} is unreadable: {e}")))?;
    if sha256_hex(&bytes) != sha256 {
        return Err(refused(format!("import payload {sha256} has changed")));
    }
    String::from_utf8(bytes).map_err(|_| refused(format!("import payload {sha256} is not UTF-8")))
}

/// Marks the record done, atomically.
pub fn mark_done(dir: &Path) -> io::Result<()> {
    let raw = fs::read(dir.join(RECORD))?;
    let mut rec: ImportRecord =
        serde_json::from_slice(&raw).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    rec.done = true;
    let json = serde_json::to_vec_pretty(&rec).map_err(io::Error::other)?;
    write_atomic(&dir.join(RECORD), &json)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_missing_record_counts_as_absent() {
        let tmp = tempfile::tempdir().unwrap();
        assert!(!exists(tmp.path()).unwrap());
        fs::write(tmp.path().join(RECORD), "{").unwrap();
        assert!(exists(tmp.path()).unwrap());
        // A directory that is a file: looking inside fails with something other than NotFound.
        let file = tmp.path().join("file");
        fs::write(&file, "x").unwrap();
        assert!(exists(&file).is_err());
    }
}
