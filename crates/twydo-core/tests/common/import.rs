//! Helpers shared by the import tests. All content is synthetic.
#![allow(dead_code)]

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use chrono::{TimeZone, Utc};
use twydo_core::config::{Config, ListPrefs, StorageFormat};
use twydo_core::import::ResourceKey;
use twydo_core::import::account::Binding;
use twydo_core::import::snapshot::{SourceCollection, SourceResource, SourceSnapshot, sha256_hex};

/// `<collection>/<last href segment>`: how the tests name a resource.
pub fn short(k: &ResourceKey) -> String {
    format!("{}/{}", k.collection, k.href.rsplit('/').next().unwrap())
}

/// A state directory under the repository's `fixtures/`, e.g. `complete/recurrence-profiles/seed`.
pub fn fixture(rel: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures")
        .join(rel)
}

/// A snapshot directory of `(collection id, list folder)` pairs, saved with
/// `SourceSnapshot::save`; hrefs are synthetic and etags `"e<n>"`.
pub fn snapshot_from(lists: &[(&str, &Path)]) -> tempfile::TempDir {
    let tmp = tempfile::tempdir().unwrap();
    let mut bodies = BTreeMap::new();
    let mut collections = Vec::new();
    let mut n = 0;
    for (id, folder) in lists {
        let mut names: Vec<String> = fs::read_dir(folder)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|f| f.ends_with(".ics"))
            .collect();
        names.sort();
        let read = |f: &str| {
            fs::read_to_string(folder.join(f))
                .ok()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
        };
        let mut resources = Vec::new();
        for (pos, name) in names.iter().enumerate() {
            let body = fs::read(folder.join(name)).unwrap();
            let href = format!("https://dav.example.test/dav/alice/{id}/{name}");
            bodies.insert(
                ResourceKey {
                    collection: id.to_string(),
                    href: href.clone(),
                },
                body.clone(),
            );
            resources.push(SourceResource {
                href,
                etag: format!("\"e{n}\""),
                file: format!("r{pos}.ics"),
                sha256: sha256_hex(&body),
            });
            n += 1;
        }
        collections.push(SourceCollection {
            id: id.to_string(),
            href: format!("https://dav.example.test/dav/alice/{id}/"),
            name: read("displayname"),
            color: read("color"),
            resources,
        });
    }
    let snap = SourceSnapshot {
        format: 2,
        source_url: "https://dav.example.test/dav/".to_string(),
        username: "alice".to_string(),
        binding: binding(),
        downloaded: Utc.with_ymd_and_hms(2027, 3, 1, 12, 0, 0).unwrap(),
        collections,
    };
    snap.save(tmp.path(), &bodies).unwrap();
    tmp
}

/// A CRLF VCALENDAR with one VTODO of `uid` and the extra property `lines`.
pub fn synthetic(uid: &str, lines: &[&str]) -> Vec<u8> {
    let mut s = format!(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//t//t//EN\r\nBEGIN:VTODO\r\nUID:{uid}\r\n\
         SUMMARY:{uid}\r\n"
    );
    for l in lines {
        s.push_str(l);
        s.push_str("\r\n");
    }
    s.push_str("END:VTODO\r\nEND:VCALENDAR\r\n");
    s.into_bytes()
}

/// A legacy-format configuration with one `[lists.<id>]` entry per id.
pub fn old_config(lists: &[&str]) -> Config {
    let mut cfg = Config::with_vdir(PathBuf::new());
    cfg.timezone = Some("Europe/Warsaw".to_string());
    cfg.storage.format = StorageFormat::Legacy;
    for id in lists {
        cfg.lists.insert(id.to_string(), ListPrefs::default());
    }
    cfg
}

/// [`old_config`]'s settings with `storage.format = New`.
pub fn new_config() -> Config {
    let mut cfg = old_config(&[]);
    cfg.storage.format = StorageFormat::New;
    cfg
}

/// The account binding of the synthetic snapshots.
pub fn binding() -> Binding {
    Binding {
        url: "https://dav.example.test/dav/alice/".into(),
        username: "alice".into(),
        principal: "https://dav.example.test/dav/principals/alice/".into(),
        home: "https://dav.example.test/dav/alice/".into(),
    }
}
