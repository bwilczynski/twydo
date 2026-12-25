//! Read-only loader for a vdirsyncer-style vdir: one directory per collection, one `.ics` per task.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use chrono_tz::Tz;

use crate::config::StorageFormat;
use crate::ical;
use crate::model::{Task, own, tasks_from_calendar};
use crate::store::journal::Write;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Collection {
    /// Directory name.
    pub id: String,
    pub path: PathBuf,
    pub display_name: Option<String>,
    pub color: Option<(u8, u8, u8)>,
    /// The synced list order (`order` file); a non-integer value reads as absent.
    pub order: Option<i64>,
}

#[derive(Debug, Clone)]
pub struct LoadReport {
    pub collections: Vec<Collection>,
    pub tasks: Vec<Task>,
    /// Files that could not be read or parsed, with the reason.
    pub errors: Vec<(PathBuf, String)>,
    /// The bytes of every `.ics` file that was read, keyed by its path, so a writer can
    /// check that a file has not changed since it was loaded.
    pub sources: HashMap<PathBuf, Vec<u8>>,
    /// UIDs found in more than one file, in any `VTODO` of it.
    pub duplicates: HashSet<String>,
    /// Original parent links for each parseable master task.
    pub parent_links: HashMap<PathBuf, Vec<String>>,
    /// The storage format the tasks were read as.
    pub format: StorageFormat,
    /// The configured timezone used for classification.
    pub tz: Tz,
}

impl Default for LoadReport {
    fn default() -> Self {
        Self {
            collections: Vec::new(),
            tasks: Vec::new(),
            errors: Vec::new(),
            sources: HashMap::new(),
            parent_links: HashMap::new(),
            duplicates: HashSet::new(),
            format: StorageFormat::default(),
            tz: Tz::UTC,
        }
    }
}

/// Parse `#RRGGBB` or `#RRGGBBAA` (alpha ignored).
pub fn parse_color(s: &str) -> Option<(u8, u8, u8)> {
    let hex = s.trim().strip_prefix('#')?;
    if !(hex.len() == 6 || hex.len() == 8) || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let byte = |i: usize| u8::from_str_radix(&hex[i..i + 2], 16).ok();
    Some((byte(0)?, byte(2)?, byte(4)?))
}

fn read_trimmed(path: &Path) -> Option<String> {
    let s = fs::read_to_string(path).ok()?;
    let s = s.trim();
    (!s.is_empty()).then(|| s.to_string())
}

fn is_hidden(name: &std::ffi::OsStr) -> bool {
    name.to_string_lossy().starts_with('.')
}

/// Sorted non-hidden entries of `dir` with their metadata, following symlinks.
/// A dangling symlink carries its error.
fn entries(dir: &Path) -> io::Result<Vec<(String, PathBuf, io::Result<fs::Metadata>)>> {
    let mut out = Vec::new();
    for e in fs::read_dir(dir)? {
        let e = e?;
        let name = e.file_name();
        if is_hidden(&name) {
            continue;
        }
        let path = e.path();
        let meta = fs::metadata(&path);
        out.push((name.to_string_lossy().into_owned(), path, meta));
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(out)
}

/// The collection in `dir`: its metadata files only.
fn collection_at(id: &str, dir: &Path) -> Collection {
    Collection {
        display_name: read_trimmed(&dir.join("displayname")),
        color: read_trimmed(&dir.join("color")).and_then(|c| parse_color(&c)),
        order: read_trimmed(&dir.join("order")).and_then(|s| crate::lists::order::parse(&s)),
        id: id.to_string(),
        path: dir.to_path_buf(),
    }
}

/// The collections under `root` with their metadata, reading no task. An unreadable entry
/// is skipped. Fails only when `root` itself cannot be read.
pub fn collections(root: &Path) -> io::Result<Vec<Collection>> {
    Ok(entries(root)?
        .into_iter()
        .filter(|(_, _, meta)| meta.as_ref().is_ok_and(fs::Metadata::is_dir))
        .map(|(id, dir, _)| collection_at(&id, &dir))
        .collect())
}

/// Load every collection under `root`. Fails only when `root` itself cannot be read.
/// Never writes: files are opened for reading only.
pub fn load(root: &Path) -> io::Result<LoadReport> {
    load_as(root, StorageFormat::New, Tz::UTC)
}

/// [`load`] with the configured timezone used for floating or unknown-zone times.
pub fn load_as(root: &Path, format: StorageFormat, tz: Tz) -> io::Result<LoadReport> {
    let mut report = LoadReport {
        format,
        tz,
        ..LoadReport::default()
    };
    for (id, dir, meta) in entries(root)? {
        match meta {
            Ok(m) if m.is_dir() => {}
            Ok(_) => continue,
            Err(e) => {
                report.errors.push((dir, e.to_string()));
                continue;
            }
        }
        report.collections.push(collection_at(&id, &dir));
        let files = match entries(&dir) {
            Ok(f) => f,
            Err(e) => {
                report.errors.push((dir.clone(), e.to_string()));
                continue;
            }
        };
        for (name, path, meta) in files {
            if !name.ends_with(".ics") {
                continue;
            }
            match meta {
                Ok(m) if m.is_file() => {}
                Ok(_) => continue,
                Err(e) => {
                    report.errors.push((path, e.to_string()));
                    continue;
                }
            }
            match fs::read(&path) {
                Err(e) => report.errors.push((path, e.to_string())),
                Ok(bytes) => {
                    report.add_resource(&id, path, bytes);
                }
            }
        }
    }
    classify(&mut report);
    Ok(report)
}

/// Cross-file structural checks on the standard resources.
pub(crate) fn classify(report: &mut LoadReport) {
    (report.parent_links, report.duplicates) =
        own::classify(&mut report.tasks, &report.sources, report.tz);
}

impl LoadReport {
    pub(crate) fn add_resource(&mut self, collection: &str, path: PathBuf, bytes: Vec<u8>) {
        match ical::parse(&bytes) {
            Err(e) => self.errors.push((path.clone(), e.to_string())),
            Ok(cal) => self
                .tasks
                .extend(tasks_from_calendar(&cal, collection, &path)),
        }
        self.sources.insert(path, bytes);
    }

    /// Lays `writes` (vdir-relative `<collection>/<file>.ics`) over what was loaded, as if they
    /// were on disk: a written file replaces its tasks and source, a deleted one disappears.
    pub fn overlay_writes(&mut self, vdir: &Path, writes: &[Write]) {
        for w in writes {
            let path = vdir.join(&w.path);
            self.tasks.retain(|t| t.path != path);
            self.errors.retain(|(p, _)| *p != path);
            self.sources.remove(&path);
            let Some(after) = &w.after else { continue };
            let collection = w.path.split('/').next().unwrap_or_default();
            self.add_resource(collection, path, after.as_bytes().to_vec());
        }
        // Load order is by path; a stable sort keeps tasks of one file together.
        self.tasks.sort_by(|a, b| a.path.cmp(&b.path));
        classify(self);
    }
}
