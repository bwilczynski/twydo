//! The import snapshot directory. All content is synthetic.

mod common;

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

use chrono::{TimeZone, Utc};
use chrono_tz::Tz;
use common::import::{fixture, snapshot_from, synthetic};
use twydo_core::config::StorageFormat;
use twydo_core::import::snapshot::{SourceCollection, SourceResource, SourceSnapshot, sha256_hex};
use twydo_core::import::{ImportError, ResourceKey};
use twydo_core::vdir;

const WARSAW: Tz = chrono_tz::Europe::Warsaw;

fn small(dir: &Path, hrefs: &[&str], id: &str) -> SourceSnapshot {
    let mut bodies = BTreeMap::new();
    let mut resources = Vec::new();
    for (n, href) in hrefs.iter().enumerate() {
        let body = synthetic(&format!("u{n}"), &[]);
        bodies.insert(
            ResourceKey {
                collection: id.to_string(),
                href: href.to_string(),
            },
            body.clone(),
        );
        resources.push(SourceResource {
            href: href.to_string(),
            etag: format!("\"e{n}\""),
            file: format!("r{n}.ics"),
            sha256: sha256_hex(&body),
        });
    }
    let snap = SourceSnapshot {
        format: 1,
        source_url: "https://dav.example.test/dav/".into(),
        username: "alice".into(),
        downloaded: Utc.with_ymd_and_hms(2027, 3, 1, 12, 0, 0).unwrap(),
        collections: vec![SourceCollection {
            id: id.to_string(),
            href: format!("https://dav.example.test/dav/alice/{id}/"),
            name: Some("Home".into()),
            color: None,
            resources,
        }],
    };
    snap.save(dir, &bodies).unwrap();
    snap
}

fn seed() -> std::path::PathBuf {
    fixture("complete/recurrence-profiles/seed/list1")
}

#[test]
fn snapshot_round_trips_and_hash_is_stable() {
    let tmp = snapshot_from(&[("list1", &seed())]);
    let (snap, hash) = SourceSnapshot::load(tmp.path()).unwrap();
    let (again, hash2) = SourceSnapshot::load(tmp.path()).unwrap();
    assert_eq!(snap, again);
    assert_eq!(hash, hash2);
    assert_eq!(
        hash,
        sha256_hex(&fs::read(tmp.path().join("snapshot.json")).unwrap())
    );
    let r = &snap.collections[0].resources[0];
    let key = snap.collections[0].key(r);
    assert_eq!(
        snap.body(tmp.path(), &key).unwrap(),
        fs::read(seed().join(r.href.rsplit('/').next().unwrap())).unwrap()
    );
    assert_eq!(
        key.to_string(),
        format!("list1/{}", r.href.rsplit('/').next().unwrap())
    );
}

#[test]
fn snapshot_load_refuses_a_changed_or_missing_file() {
    let tmp = snapshot_from(&[("list1", &seed())]);
    let file = tmp.path().join("files/list1/r0.ics");
    let mut bytes = fs::read(&file).unwrap();
    bytes[0] ^= 1;
    fs::write(&file, &bytes).unwrap();
    match SourceSnapshot::load(tmp.path()) {
        Err(ImportError::Changed(m)) => assert!(m.contains("list1/r0.ics"), "{m}"),
        other => panic!("{other:?}"),
    }
    fs::remove_file(&file).unwrap();
    match SourceSnapshot::load(tmp.path()) {
        Err(ImportError::Changed(m)) => assert!(m.contains("list1/r0.ics"), "{m}"),
        other => panic!("{other:?}"),
    }
}

#[test]
fn snapshot_load_refuses_unsafe_ids_duplicate_hrefs_symlinks_and_extra_files() {
    for id in ["", ".", "..", ".hidden", "a/b"] {
        let tmp = tempfile::tempdir().unwrap();
        let mut snap = small(tmp.path(), &["https://x.test/a.ics"], "ok");
        snap.collections[0].id = id.to_string();
        let json = serde_json::to_vec(&snap).unwrap();
        fs::write(tmp.path().join("snapshot.json"), json).unwrap();
        assert!(
            matches!(
                SourceSnapshot::load(tmp.path()),
                Err(ImportError::Refused(_))
            ),
            "id {id:?}"
        );
    }

    let tmp = tempfile::tempdir().unwrap();
    let mut snap = small(
        tmp.path(),
        &["https://x.test/a.ics", "https://x.test/b.ics"],
        "ok",
    );
    snap.collections[0].resources[1].href = "https://x.test/a.ics".into();
    fs::write(
        tmp.path().join("snapshot.json"),
        serde_json::to_vec(&snap).unwrap(),
    )
    .unwrap();
    assert!(matches!(
        SourceSnapshot::load(tmp.path()),
        Err(ImportError::Refused(_))
    ));

    let tmp = tempfile::tempdir().unwrap();
    small(tmp.path(), &["https://x.test/a.ics"], "ok");
    let file = tmp.path().join("files/ok/r0.ics");
    let body = fs::read(&file).unwrap();
    fs::remove_file(&file).unwrap();
    fs::write(tmp.path().join("real.ics"), &body).unwrap();
    std::os::unix::fs::symlink(tmp.path().join("real.ics"), &file).unwrap();
    assert!(SourceSnapshot::load(tmp.path()).is_err());

    for extra in ["stray.txt", "files/ok/stray.ics", "files/stray/r0.ics"] {
        let tmp = tempfile::tempdir().unwrap();
        small(tmp.path(), &["https://x.test/a.ics"], "ok");
        let p = tmp.path().join(extra);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, b"x").unwrap();
        assert!(
            matches!(
                SourceSnapshot::load(tmp.path()),
                Err(ImportError::Refused(_))
            ),
            "{extra}"
        );
    }
}

#[test]
fn colliding_hrefs_and_metadata_names_get_distinct_files() {
    let tmp = tempfile::tempdir().unwrap();
    let hrefs = [
        "https://x.test/dav/ok/a%20b.ics",
        "https://x.test/dav/ok/a b.ics",
        "https://x.test/dav/ok/color",
    ];
    let snap = small(tmp.path(), &hrefs, "ok");
    let (loaded, _) = SourceSnapshot::load(tmp.path()).unwrap();
    assert_eq!(loaded, snap);
    let files: Vec<&str> = loaded.collections[0]
        .resources
        .iter()
        .map(|r| r.file.as_str())
        .collect();
    assert_eq!(files, ["r0.ics", "r1.ics", "r2.ics"]);

    let staged = tempfile::tempdir().unwrap();
    loaded
        .stage(tmp.path(), staged.path(), |k| {
            loaded.body(tmp.path(), k).ok()
        })
        .unwrap();
    let names: BTreeSet<String> = fs::read_dir(staged.path().join("ok"))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    let expect: BTreeSet<String> = ["displayname", "r0.ics", "r1.ics", "r2.ics"]
        .map(String::from)
        .into();
    assert_eq!(names, expect);

    // A resource whose body is withheld stays out.
    let partial = tempfile::tempdir().unwrap();
    loaded
        .stage(tmp.path(), partial.path(), |k| {
            (!k.href.ends_with("color")).then(|| vec![b'x'])
        })
        .unwrap();
    assert!(!partial.path().join("ok/r2.ics").exists());
    assert!(partial.path().join("ok/r1.ics").exists());
}

#[test]
fn staged_snapshot_loads_with_the_legacy_reader() {
    let direct = vdir::load_as(seed().parent().unwrap(), StorageFormat::Legacy, WARSAW).unwrap();
    let tmp = snapshot_from(&[("list1", &seed())]);
    let (snap, _) = SourceSnapshot::load(tmp.path()).unwrap();
    let staged = tempfile::tempdir().unwrap();
    snap.stage(tmp.path(), staged.path(), |k| snap.body(tmp.path(), k).ok())
        .unwrap();
    let report = vdir::load_as(staged.path(), StorageFormat::Legacy, WARSAW).unwrap();
    let uids = |r: &vdir::LoadReport| -> BTreeSet<String> {
        r.tasks.iter().map(|t| t.uid.clone()).collect()
    };
    assert!(!uids(&report).is_empty());
    assert_eq!(uids(&report), uids(&direct));
}
