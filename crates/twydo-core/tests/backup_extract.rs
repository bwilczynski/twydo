//! Getting files out of a backup without a daemon, state or configuration.
use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use chrono::{TimeZone, Utc};
use twydo_core::backup::compare::Filter;
use twydo_core::backup::extract::{Request, extract, extract_with};
use twydo_core::backup::store::{Draft, Reason, Store};

struct Env {
    tmp: tempfile::TempDir,
    backup: PathBuf,
    files: BTreeMap<String, Vec<u8>>,
}

fn ics(uid: &str) -> Vec<u8> {
    format!(
        "BEGIN:VCALENDAR\r\nBEGIN:VTODO\r\nUID:{uid}\r\nSUMMARY:S\r\nEND:VTODO\r\nEND:VCALENDAR\r\n"
    )
    .into_bytes()
}

fn env() -> Env {
    let tmp = tempfile::tempdir().unwrap();
    let store = Store::create(&tmp.path().join("store")).unwrap();
    let mut d = Draft::new(
        Reason::Manual,
        Utc.with_ymd_and_hms(2026, 12, 27, 6, 0, 0).unwrap(),
    );
    d.lists = BTreeMap::from([("home".into(), 2), ("work".into(), 1), ("empty".into(), 0)]);
    d.files = BTreeMap::from([
        ("data/home/displayname".into(), b"Home".to_vec()),
        ("data/home/a.ics".into(), ics("a")),
        ("data/home/b.ics".into(), vec![0xff, 0x00]),
        ("data/work/c.ics".into(), ics("c")),
    ]);
    let m = store.publish(&d).unwrap();
    let backup = store.path().join(m.id);
    fs::create_dir(tmp.path().join("out")).unwrap();
    Env {
        tmp,
        backup,
        files: d.files,
    }
}

impl Env {
    fn out(&self) -> PathBuf {
        self.tmp.path().join("out/tasks")
    }
    fn request(&self) -> Request {
        Request {
            backup: self.backup.clone(),
            filter: Filter::default(),
            out: self.out(),
            skip_damaged: false,
            live: Vec::new(),
        }
    }
    /// Nothing may be left of a failed extraction.
    fn nothing_left(&self) {
        let left: Vec<_> = fs::read_dir(self.out().parent().unwrap())
            .unwrap()
            .collect();
        assert!(left.is_empty(), "{left:?}");
    }
}

fn tree(root: &Path) -> BTreeMap<String, Vec<u8>> {
    let mut out = BTreeMap::new();
    for list in fs::read_dir(root).unwrap() {
        let list = list.unwrap().path();
        if list.is_file() {
            out.insert(name(&list), fs::read(&list).unwrap());
            continue;
        }
        for f in fs::read_dir(&list).unwrap() {
            let f = f.unwrap().path();
            out.insert(
                format!("{}/{}", name(&list), name(&f)),
                fs::read(&f).unwrap(),
            );
        }
    }
    out
}

fn name(p: &Path) -> String {
    p.file_name().unwrap().to_str().unwrap().to_string()
}

#[test]
fn every_file_comes_back_from_a_read_only_copy_with_nothing_else_left() {
    let env = env();
    // Only a read-only copy of the backup survives.
    let copy = env.tmp.path().join("copy");
    assert!(
        std::process::Command::new("cp")
            .arg("-R")
            .arg(&env.backup)
            .arg(&copy)
            .status()
            .unwrap()
            .success()
    );
    fs::remove_dir_all(env.backup.parent().unwrap()).unwrap();
    fs::set_permissions(&copy, fs::Permissions::from_mode(0o500)).unwrap();
    let done = extract(&Request {
        backup: copy.clone(),
        ..env.request()
    })
    .unwrap();
    fs::set_permissions(&copy, fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(done.files, 4);
    let want: BTreeMap<_, _> = env
        .files
        .iter()
        .map(|(n, b)| (n.strip_prefix("data/").unwrap().to_string(), b.clone()))
        .collect();
    assert_eq!(tree(&env.out()), want);
    assert!(env.out().join("empty").is_dir());
    assert_eq!(
        fs::metadata(env.out()).unwrap().permissions().mode() & 0o777,
        0o700
    );
}

#[test]
fn a_list_by_name_or_one_task_can_be_taken() {
    let env = env();
    let filter = |list: Option<&str>, task: Option<&str>| Filter {
        list: list.map(Into::into),
        task: task.map(Into::into),
    };
    extract(&Request {
        filter: filter(Some("Home"), None),
        ..env.request()
    })
    .unwrap();
    assert_eq!(tree(&env.out()).len(), 3);
    let one = env.tmp.path().join("out/one");
    extract(&Request {
        filter: filter(None, Some("c")),
        out: one.clone(),
        ..env.request()
    })
    .unwrap();
    assert_eq!(tree(&one).into_keys().collect::<Vec<_>>(), ["work/c.ics"]);
    let none = Request {
        filter: filter(None, Some("zz")),
        out: env.tmp.path().join("out/no"),
        ..env.request()
    };
    assert!(extract(&none).is_err());
}

#[test]
fn a_damaged_file_stops_the_extraction_unless_it_may_be_skipped() {
    let env = env();
    fs::write(env.backup.join("data/home/a.ics"), "changed").unwrap();
    assert!(extract(&env.request()).is_err());
    env.nothing_left();
    let done = extract(&Request {
        skip_damaged: true,
        ..env.request()
    })
    .unwrap();
    assert_eq!(
        (done.files, done.skipped.as_slice()),
        (3, &["home/a.ics".to_string()][..])
    );
    assert!(
        String::from_utf8(tree(&env.out())["SKIPPED"].clone())
            .unwrap()
            .contains("home/a.ics")
    );
    // A damaged manifest says nothing about any file.
    fs::write(env.backup.join("manifest.json"), "{}").unwrap();
    let r = Request {
        skip_damaged: true,
        out: env.tmp.path().join("out/two"),
        ..env.request()
    };
    assert!(extract(&r).is_err());
}

#[test]
fn a_destination_that_exists_or_appears_meanwhile_is_not_touched() {
    let env = env();
    fs::create_dir(env.out()).unwrap();
    assert!(extract(&env.request()).is_err());
    fs::remove_dir(env.out()).unwrap();
    let out = env.out();
    let r = extract_with(&env.request(), &|| fs::create_dir(&out));
    assert!(r.is_err());
    assert_eq!(fs::read_dir(&out).unwrap().count(), 0);
    fs::remove_dir(&out).unwrap();
    env.nothing_left();
}

#[test]
fn an_error_midway_leaves_nothing_behind() {
    let env = env();
    let r = extract_with(&env.request(), &|| Err(std::io::Error::other("disk full")));
    assert!(r.is_err());
    env.nothing_left();
}

#[test]
fn live_data_is_never_a_destination() {
    let env = env();
    let root = env.tmp.path();
    let make = |rel: &str, file: Option<&str>| {
        let dir = root.join(rel);
        fs::create_dir_all(&dir).unwrap();
        if let Some(f) = file {
            fs::write(dir.join(f), "x").unwrap();
        }
        dir
    };
    make("vdir/home", Some("displayname"));
    make("list-only", Some("a.ics"));
    make("state/vdirs", None);
    let known = make("known/deep", None);
    for parent in [
        root.join("vdir"),
        root.join("vdir/home"),
        root.join("list-only"),
        root.join("state"),
        root.join("state/vdirs"),
        env.backup.clone(),
        env.backup.parent().unwrap().to_path_buf(),
        env.backup.join("data"),
        known,
    ] {
        let r = Request {
            out: parent.join("new"),
            live: vec![root.join("known")],
            ..env.request()
        };
        assert!(extract(&r).is_err(), "{}", parent.display());
        assert!(!parent.join("new").exists());
    }
}

#[test]
fn nothing_is_put_into_another_backup_or_store() {
    let e = env();
    let store = e.backup.parent().unwrap();
    let mut r = e.request();
    // An empty list of a backup carries no mark of its own.
    let other = e.tmp.path().join("copy");
    std::process::Command::new("cp")
        .arg("-R")
        .arg(store)
        .arg(&other)
        .status()
        .unwrap();
    r.out = other
        .join(e.backup.file_name().unwrap())
        .join("data/empty/new");
    assert!(extract(&r).is_err());
    assert!(!r.out.exists());
}

#[test]
fn whatever_is_lost_or_damaged_is_skipped_and_named() {
    let e = env();
    fs::remove_dir_all(e.backup.join("data/home")).unwrap();
    assert!(extract(&e.request()).is_err());
    let r = Request {
        skip_damaged: true,
        ..e.request()
    };
    let done = extract(&r).unwrap();
    assert_eq!(
        done.skipped,
        ["home/a.ics", "home/b.ics", "home/displayname"]
    );
    assert_eq!(tree(&e.out())["work/c.ics"], e.files["data/work/c.ics"]);
}

#[test]
fn a_linked_folder_inside_a_backup_is_not_followed() {
    for part in ["data", "data/home"] {
        let e = env();
        let away = e.tmp.path().join("away");
        fs::rename(e.backup.join(part), &away).unwrap();
        std::os::unix::fs::symlink(&away, e.backup.join(part)).unwrap();
        let mut r = Request {
            skip_damaged: true,
            ..e.request()
        };
        r.filter.list = Some("home".into());
        let done = extract(&r).unwrap();
        assert_eq!(done.files, 0, "{part}");
        assert!(
            done.skipped.contains(&"home/a.ics".to_string()),
            "{part}: {:?}",
            done.skipped
        );
    }
}

#[test]
fn the_place_of_missing_live_data_is_refused_too() {
    let e = env();
    for live in [e.out(), e.out().join("deeper")] {
        let r = Request {
            live: vec![live],
            ..e.request()
        };
        assert!(extract(&r).is_err());
        e.nothing_left();
    }
}
