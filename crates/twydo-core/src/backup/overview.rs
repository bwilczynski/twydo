//! What a store holds, for the user: the list, checks, and a backup by name.
use std::io;
use std::path::Path;

use chrono::{DateTime, Utc};
use chrono_tz::Tz;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::compare::{Diff, Filter, Side, diff};
use super::retention::Health;
use super::store::{Affected, Listed, Manifest, Reason, Store, is_damage, read_backup};

/// One line of `tdo backup list`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[schemars(rename = "BackupEntry")]
pub struct Entry {
    pub id: String,
    /// Absent, like what follows, when the backup's manifest is damaged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<Reason>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    pub lists: usize,
    pub tasks: u32,
    /// What is in doubt in it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub incomplete: Vec<Affected>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub drop: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl Entry {
    pub fn of(m: Manifest) -> Entry {
        Entry {
            tasks: m.tasks(),
            lists: m.lists.len(),
            id: m.id,
            created: Some(m.created),
            reason: Some(m.reason),
            version: Some(m.version),
            incomplete: m.incomplete,
            drop: m.drop,
            error: None,
        }
    }
}

/// Every backup, newest first; damaged ones last.
pub fn entries(store: &Store) -> io::Result<Vec<Entry>> {
    Ok(store
        .list()?
        .into_iter()
        .map(|l| match l.manifest {
            Ok(m) => Entry::of(m),
            Err(e) => Entry {
                id: l.id,
                created: None,
                reason: None,
                version: None,
                lists: 0,
                tasks: 0,
                incomplete: Vec::new(),
                drop: None,
                error: Some(e.to_string()),
            },
        })
        .collect())
}

/// The id that `name` stands for: itself, or the newest backup for `latest`.
pub fn resolve(store: &Store, name: &str) -> io::Result<String> {
    if name != "latest" {
        return Ok(name.to_string());
    }
    let all = store.list()?;
    let newest = all
        .iter()
        .find_map(|l| l.manifest.as_ref().ok())
        .map(|m| m.id.clone())
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "there is no readable backup"))?;
    let failed = |l: &Listed| {
        let e = l.manifest.as_ref().err();
        e.is_some_and(|e| Health::of_error(e) != Health::Damaged)
    };
    if let Some(l) = all.iter().find(|l| failed(l)) {
        return Err(io::Error::other(format!(
            "backup {} cannot be read now and may be the latest; name the one you mean",
            l.id
        )));
    }
    // Ids begin with the second they were made; the rest is random.
    let second = |id: &str| id.split('-').next().unwrap_or(id).to_string();
    let newer = |l: &Listed| second(&l.id) >= second(&newest);
    match all.iter().find(|l| l.manifest.is_err() && newer(l)) {
        Some(l) => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "backup {} is damaged and may be the latest; name the one you mean",
                l.id
            ),
        )),
        None => Ok(newest),
    }
}

/// One list of a backup.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[schemars(rename = "BackupList")]
pub struct ListEntry {
    pub id: String,
    /// The id when it had none; absent when its name in the backup is damaged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub tasks: u32,
}

/// The lists of backup `name`, empty ones included, also when task files are damaged.
pub fn lists(store: &Store, name: &str) -> io::Result<Vec<ListEntry>> {
    let mut unknown = std::collections::BTreeSet::new();
    let b = store.read_with(&resolve(store, name)?, &mut |file, e| {
        let list = file.strip_prefix("data/");
        match list.and_then(|f| f.strip_suffix("/displayname")) {
            Some(list) if is_damage(&e) => {
                unknown.insert(list.to_string());
                Ok(())
            }
            Some(_) => Err(e),
            None if Health::of_error(&e) == Health::Unsure => Err(e),
            None => Ok(()),
        }
    })?;
    let name = |id: &String| {
        let file = b.files.get(&format!("data/{id}/displayname"));
        let text = file.map(|f| String::from_utf8_lossy(f).trim().to_string());
        text.filter(|t| !t.is_empty()).unwrap_or_else(|| id.clone())
    };
    let all = b.manifest.lists.iter();
    Ok(all
        .map(|(id, tasks)| ListEntry {
            name: (!unknown.contains(id)).then(|| name(id)),
            id: id.clone(),
            tasks: *tasks,
        })
        .collect())
}

/// The result of reading one backup in full.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[schemars(rename = "BackupChecked")]
pub struct Checked {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// It could not be read now, which does not say that it is damaged.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unsure: bool,
}

impl Checked {
    fn of<T>(id: String, read: io::Result<T>) -> Checked {
        Checked {
            id,
            unsure: Health::of(&read) == Health::Unsure,
            error: read.err().map(|e| e.to_string()),
        }
    }

    pub fn health(&self) -> Health {
        match &self.error {
            None => Health::Good,
            Some(_) if self.unsure => Health::Unsure,
            Some(_) => Health::Damaged,
        }
    }
}

/// Checks backup `name`, or all.
pub fn verify(store: &Store, name: Option<&str>) -> io::Result<Vec<Checked>> {
    let ids = match name {
        Some(n) => vec![resolve(store, n)?],
        None => store.list()?.into_iter().map(|l| l.id).collect(),
    };
    Ok(ids
        .into_iter()
        .map(|id| {
            let read = store.read(&id);
            Checked::of(id, read)
        })
        .collect())
}

/// Checks a store, or one backup's own folder.
pub fn verify_folder(dir: &Path, name: Option<&str>) -> io::Result<Vec<Checked>> {
    let store = match Store::open_read_only(dir) {
        Ok(s) => s,
        Err(e) if name.is_some() || !dir.join("manifest.json").exists() => return Err(e),
        Err(_) => {
            let id = dir.file_name().unwrap_or_default().to_string_lossy();
            let read = read_backup(dir, &mut |_, e| Err(e));
            return Ok(vec![Checked::of(id.into_owned(), read)]);
        }
    };
    verify(&store, name)
}

/// Backup `name` as one side of a comparison, with what is in doubt in it.
pub fn side(store: &Store, name: &str, tz: Tz) -> io::Result<(Side, Vec<Affected>)> {
    let b = store.read(&resolve(store, name)?)?;
    let mut s = Side::new(&b.files, tz);
    for id in b.manifest.lists.keys() {
        s.names.entry(id.clone()).or_insert_with(|| id.clone());
    }
    Ok((s, b.manifest.incomplete))
}

/// Compares two backups of a store.
pub fn diff_backups(store: &Store, a: &str, b: &str, filter: &Filter, tz: Tz) -> io::Result<Diff> {
    let (a, mut doubts) = side(store, a, tz)?;
    let (b, more) = side(store, b, tz)?;
    let mut d = diff(&a, &b, filter).map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))?;
    doubts.extend(more);
    d.doubt(doubts);
    Ok(d)
}
