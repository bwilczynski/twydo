//! "When did I last have this?": a search in every backup of a store.
use std::collections::{BTreeMap, HashMap};
use std::io;

use chrono::{DateTime, Utc};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::store::{Manifest, Store};
use crate::model::tasks_from_calendar;

/// Names a backup.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct BackupRef {
    pub id: String,
    pub created: DateTime<Utc>,
}

impl BackupRef {
    pub fn of(m: &Manifest) -> BackupRef {
        BackupRef {
            id: m.id.clone(),
            created: m.created,
        }
    }
}

/// A run of backups that hold the same bytes for a task.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[schemars(rename = "BackupTaskVersion")]
pub struct Version {
    pub title: String,
    pub first: BackupRef,
    pub last: BackupRef,
    /// Why no backup vouches for it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub doubt: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[schemars(rename = "BackupFound")]
pub struct Found {
    pub uid: String,
    /// As in the newest backup that has it.
    pub title: String,
    pub list: String,
    pub last_in: BackupRef,
    /// Why that backup does not vouch for it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub doubt: Option<String>,
    /// Newest first.
    pub versions: Vec<Version>,
    /// Whether the task is in the current tasks; absent when that was not looked at.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub here: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[schemars(rename = "BackupFindResult")]
pub struct FindResult {
    pub found: Vec<Found>,
    /// Backups that could not be searched.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub damaged: Vec<String>,
}

struct Parsed {
    uid: String,
    title: String,
    matches: bool,
}

/// Searches titles and notes, ignoring case. A task is found when any of its versions matches.
pub fn find(store: &Store, needle: &str) -> io::Result<FindResult> {
    let needle = needle.to_lowercase();
    // The same bytes are in many backups: each is parsed once.
    let mut parsed: HashMap<String, Vec<Parsed>> = HashMap::new();
    let mut tasks: BTreeMap<String, (Found, String, bool)> = BTreeMap::new();
    let mut damaged = Vec::new();
    for listed in store.list()? {
        let backup = match listed.manifest.and_then(|_| store.read(&listed.id)) {
            Ok(b) => b,
            Err(_) => {
                damaged.push(listed.id);
                continue;
            }
        };
        let here = BackupRef::of(&backup.manifest);
        let why = |rel: &str| {
            let mut doubts = backup.manifest.incomplete.iter();
            doubts.find(|a| a.concerns(rel)).map(|a| a.why.clone())
        };
        for (name, bytes) in &backup.files {
            let Some(rel) = name.strip_prefix("data/").filter(|r| r.ends_with(".ics")) else {
                continue;
            };
            let hash = &backup.manifest.files[name].sha256;
            let versions = parsed
                .entry(hash.clone())
                .or_insert_with(|| parse(bytes, &needle));
            let list = rel.split('/').next().unwrap_or_default();
            for p in versions.iter() {
                match tasks.get_mut(&p.uid) {
                    Some((found, last_hash, matched)) => {
                        let doubt = why(rel);
                        *matched |= p.matches;
                        if last_hash == hash {
                            let v = found.versions.last_mut().expect("one");
                            v.first = here.clone();
                            // One backup that vouches for these bytes is enough.
                            v.doubt = v.doubt.take().filter(|_| doubt.is_some());
                        } else {
                            *last_hash = hash.clone();
                            found.versions.push(Version {
                                title: p.title.clone(),
                                first: here.clone(),
                                last: here.clone(),
                                doubt,
                            });
                        }
                    }
                    None => {
                        let shown = backup
                            .files
                            .get(&format!("data/{list}/displayname"))
                            .map(|b| String::from_utf8_lossy(b).trim().to_string())
                            .filter(|n| !n.is_empty())
                            .unwrap_or_else(|| list.to_string());
                        let found = Found {
                            uid: p.uid.clone(),
                            title: p.title.clone(),
                            list: shown,
                            last_in: here.clone(),
                            doubt: why(rel),
                            versions: vec![Version {
                                title: p.title.clone(),
                                first: here.clone(),
                                last: here.clone(),
                                doubt: why(rel),
                            }],
                            here: None,
                        };
                        tasks.insert(p.uid.clone(), (found, hash.clone(), p.matches));
                    }
                }
            }
        }
    }
    let mut found: Vec<Found> = tasks
        .into_values()
        .filter(|(_, _, matched)| *matched)
        .map(|(f, _, _)| f)
        .collect();
    found.sort_by(|a, b| {
        (b.last_in.created, &a.title, &a.uid).cmp(&(a.last_in.created, &b.title, &b.uid))
    });
    Ok(FindResult { found, damaged })
}

fn parse(bytes: &[u8], needle: &str) -> Vec<Parsed> {
    let Ok(cal) = crate::ical::parse(bytes) else {
        return Vec::new();
    };
    tasks_from_calendar(&cal, "", std::path::Path::new(""))
        .into_iter()
        .filter(|t| !t.uid.is_empty())
        .map(|t| Parsed {
            matches: t.summary.to_lowercase().contains(needle)
                || t.description
                    .as_deref()
                    .is_some_and(|d| d.to_lowercase().contains(needle)),
            uid: t.uid,
            title: t.summary,
        })
        .collect()
}
