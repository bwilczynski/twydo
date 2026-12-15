//! Downloads the frozen account into a snapshot directory. Only PROPFIND and GET are sent.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use chrono::Utc;

use super::account::{binding_of, client, holds_tasks, refusal};
use super::snapshot::{FORMAT, SourceCollection, SourceResource, SourceSnapshot, sync_dir};
use super::{ImportError, ResourceKey};
use crate::config::SyncConfig;
use crate::lists::dav::{Dav, Listed};

fn refused(msg: impl Into<String>) -> ImportError {
    ImportError::Refused(msg.into())
}

/// Downloads every task calendar of the account into `dir`, which must not exist yet; returns
/// the hex SHA-256 of the snapshot manifest.
pub fn download(sync: &SyncConfig, dir: &Path) -> Result<String, ImportError> {
    download_with_hook(sync, dir, &|| {})
}

/// [`download`], calling `between` after the capture and before the account is listed again.
#[doc(hidden)]
pub fn download_with_hook(
    sync: &SyncConfig,
    dir: &Path,
    between: &dyn Fn(),
) -> Result<String, ImportError> {
    match fs::symlink_metadata(dir) {
        Ok(_) => return Err(refused(format!("{} already exists", dir.display()))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e.into()),
    }
    let name = dir
        .file_name()
        .ok_or_else(|| refused("the snapshot directory has no name"))?
        .to_string_lossy()
        .into_owned();
    let parent = dir.parent().filter(|p| !p.as_os_str().is_empty());
    let parent: PathBuf = parent.map_or_else(|| PathBuf::from("."), Path::to_path_buf);
    let partial = parent.join(format!(".{name}.partial"));
    match fs::create_dir(&partial) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            return Err(refused(format!("{} already exists", partial.display())));
        }
        Err(e) => return Err(e.into()),
    }
    let mut renamed = false;
    let done = fetch(sync, &partial, between).and_then(|hash| {
        sync_dir(&partial)?;
        fs::rename(&partial, dir)?;
        renamed = true;
        sync_dir(&parent)?;
        Ok(hash)
    });
    if done.is_err() {
        // What this call created is removed: the staging directory, or the snapshot it became.
        let _ = fs::remove_dir_all(if renamed { dir } else { &partial });
    }
    done
}

fn changed() -> ImportError {
    refused("the old account changed during the download")
}

fn fetch(sync: &SyncConfig, into: &Path, between: &dyn Fn()) -> Result<String, ImportError> {
    let what = "cannot download the old account";
    let dav = client(sync, what)?;
    let (binding, listed) = binding_of(&dav, sync, what)?;
    let mut tasks = Vec::new();
    for item in &listed {
        let collection = dav
            .collection(&item.url, &item.id)
            .map_err(|e| refusal(what, e))?;
        let components = collection.components().map_err(|e| refusal(what, e))?;
        if holds_tasks(&components) {
            tasks.push(item);
        }
    }
    if tasks.is_empty() {
        return Err(refused("the old account lists no task calendars"));
    }
    let mut collections = Vec::new();
    let mut bodies = BTreeMap::new();
    for item in tasks {
        let collection = dav
            .collection(&item.url, &item.id)
            .map_err(|e| refusal(what, e))?;
        let props = collection.properties_any().map_err(|e| refusal(what, e))?;
        let captured = collection.capture().map_err(|e| {
            if e.code == "stale" {
                changed()
            } else {
                refusal(what, e)
            }
        })?;
        let mut resources = Vec::new();
        for (n, r) in captured.resources.iter().enumerate() {
            let body = STANDARD
                .decode(&r.bytes)
                .map_err(|_| refused("a resource body is not valid"))?;
            bodies.insert(
                ResourceKey {
                    collection: item.id.clone(),
                    href: r.href.clone(),
                },
                body,
            );
            resources.push(SourceResource {
                href: r.href.clone(),
                etag: r.etag.clone(),
                file: format!("r{n}.ics"),
                sha256: r.sha256.clone(),
            });
        }
        collections.push(SourceCollection {
            id: item.id.clone(),
            href: item.url.clone(),
            name: props.name,
            color: props.color,
            resources,
        });
    }
    let snapshot = SourceSnapshot {
        format: FORMAT,
        source_url: sync.url.clone(),
        username: sync.username.clone(),
        binding,
        downloaded: Utc::now(),
        collections,
    };
    let hash = snapshot.save(into, &bodies)?;
    between();
    verify_unchanged(&dav, &listed, &snapshot)?;
    Ok(hash)
}

/// Lists the account again and compares the calendars and every href and etag.
fn verify_unchanged(
    dav: &Dav,
    before: &[Listed],
    snapshot: &SourceSnapshot,
) -> Result<(), ImportError> {
    let what = "cannot download the old account";
    let (_, now) = dav.list_home_exact().map_err(|e| refusal(what, e))?;
    if now != before {
        return Err(changed());
    }
    // The calendars that hold tasks must be the ones that were downloaded.
    let mut qualifying = Vec::new();
    for item in &now {
        let collection = dav
            .collection(&item.url, &item.id)
            .map_err(|e| refusal(what, e))?;
        let components = collection.components().map_err(|e| refusal(what, e))?;
        if holds_tasks(&components) {
            qualifying.push(item.id.as_str());
        }
    }
    let mut taken: Vec<&str> = snapshot.collections.iter().map(|c| c.id.as_str()).collect();
    qualifying.sort();
    taken.sort();
    if qualifying != taken {
        return Err(changed());
    }
    for c in &snapshot.collections {
        let collection = dav
            .collection(&c.href, &c.id)
            .map_err(|e| refusal(what, e))?;
        let entries = collection.entries().map_err(|e| refusal(what, e))?;
        let mut recorded: Vec<(&str, &str)> = c
            .resources
            .iter()
            .map(|r| (r.href.as_str(), r.etag.as_str()))
            .collect();
        recorded.sort();
        let current: Vec<(&str, &str)> = entries
            .iter()
            .map(|e| (e.href.as_str(), e.etag.as_str()))
            .collect();
        if recorded != current {
            return Err(changed());
        }
    }
    Ok(())
}
