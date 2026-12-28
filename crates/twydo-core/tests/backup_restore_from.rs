//! Reading a backup to restore from it, in this store or another: what may be damaged, what
//! stops, and what a damaged list name does.
mod common;

use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};

use common::own::OwnEnv;
use common::restore::*;
use twydo_core::backup::capture::capture;
use twydo_core::backup::overview::{ListEntry, lists, resolve};
use twydo_core::backup::restore::{Folder, Now, Selection, Source, plan};
use twydo_core::backup::store::{Reason, Store, same_folder};

/// Tasks with a named list, a backup of them, and that backup's folder.
fn saved() -> (OwnEnv, Store, String, PathBuf) {
    let env = env();
    fs::write(env.vdir.join("home/displayname"), "Home").unwrap();
    fs::create_dir_all(env.vdir.join("empty")).unwrap();
    let id = backup(&env).backup.manifest.id;
    let dir = env.vdir.with_file_name("store");
    let store = Store::open_read_only(&dir).unwrap();
    let folder = dir.join(&id);
    (env, store, id, folder)
}

fn read_after(harm: impl FnOnce(&Path)) -> Result<Vec<String>, String> {
    let (_env, store, id, folder) = saved();
    harm(&folder);
    let read = Source::read(&store, &id);
    read.map(|s| s.damaged).map_err(|e| e.to_string())
}

#[test]
fn a_restore_goes_on_past_a_lost_or_altered_file_only() {
    let a = "data/home/a.ics";
    let left_out = Ok(vec!["home/a.ics".to_string()]);
    assert_eq!(
        read_after(|d| fs::remove_file(d.join(a)).unwrap()),
        left_out
    );
    for text in ["", "other", &"longer ".repeat(1000)] {
        assert_eq!(
            read_after(|d| fs::write(d.join(a), text).unwrap()),
            left_out
        );
    }
    let all = read_after(|d| fs::remove_dir_all(d.join("data/work")).unwrap());
    assert_eq!(all, Ok(vec!["work/w.ics".to_string()]));

    let locked = |d: &Path| {
        let no = fs::Permissions::from_mode(0o000);
        fs::set_permissions(d.join(a), no).unwrap();
        // Root reads it all the same.
        if fs::read(d.join(a)).is_ok() {
            fs::remove_file(d.join(a)).unwrap();
            fs::create_dir(d.join(a)).unwrap();
        }
    };
    let linked = |d: &Path| {
        fs::rename(d.join("data/home"), d.join("../../moved")).unwrap();
        symlink(d.join("../../moved"), d.join("data/home")).unwrap();
    };
    let link = |d: &Path| {
        fs::rename(d.join(a), d.join("../../moved")).unwrap();
        symlink(d.join("../../moved"), d.join(a)).unwrap();
    };
    let more = |d: &Path| fs::write(d.join("data/home/more.ics"), "x").unwrap();
    for (what, read) in [
        ("cannot be read", read_after(locked)),
        ("a linked folder", read_after(linked)),
        ("a linked file", read_after(link)),
        ("does not belong there", read_after(more)),
    ] {
        assert!(read.is_err(), "{what}: {read:?}");
    }
}

/// Files that are gone because the disk is are not damaged ones.
#[test]
fn a_store_that_goes_away_while_it_is_read_stops_the_restore() {
    let read = read_after(|d| {
        fs::remove_dir_all(d.join("data")).unwrap();
        fs::remove_file(d.join("../store.json")).unwrap();
    });
    assert!(read.unwrap_err().contains("mounted"));
}

#[test]
fn a_damaged_list_name_leaves_only_the_ids() {
    for harm in [
        (|f: &Path| fs::write(f, "Work").unwrap()) as fn(&Path),
        |f| fs::remove_file(f).unwrap(),
    ] {
        let (env, store, id, folder) = saved();
        harm(&folder.join("data/home/displayname"));
        fs::remove_file(folder.join("data/home/a.ics")).unwrap();
        let src = Source::read(&store, &id).unwrap();
        assert!(src.names_damaged);
        rm(&env, &["home/b", "work/w"]);
        let now_ = Now::read(&env.vdir, &env.state).unwrap();
        let of = |name: &str, to: Option<&str>| {
            let sel = Selection {
                list: Some(name.into()),
                to: to.map(Into::into),
                ..Selection::default()
            };
            plan(&src, &now_, &sel, now(), env.cfg.tz()).map(|p| restored(&p).len())
        };
        assert_eq!(of("home", None), Ok(1));
        assert_eq!(of("home", Some("empty")), Ok(1));
        for to in [None, Some("empty")] {
            let why = of("Home", to).unwrap_err();
            assert!(
                why.contains("damaged") && why.contains("empty, home, work"),
                "{why}"
            );
        }
        let entry = |id: &str, name: Option<&str>, tasks| ListEntry {
            id: id.into(),
            name: name.map(Into::into),
            tasks,
        };
        assert_eq!(
            lists(&store, &id).unwrap(),
            [
                entry("empty", Some("empty"), 0),
                entry("home", None, 5),
                entry("work", Some("work"), 1)
            ]
        );
    }
}

#[test]
fn the_lists_of_a_backup_are_shown_with_names_and_counts_also_of_the_latest() {
    let (env, store, id, folder) = saved();
    fs::write(env.vdir.join("work/displayname"), "Home").unwrap();
    backup(&env);
    let named = |v: Vec<ListEntry>| -> Vec<(String, Option<String>, u32)> {
        v.into_iter().map(|l| (l.id, l.name, l.tasks)).collect()
    };
    let home = Some("Home".to_string());
    let empty = ("empty".to_string(), Some("empty".to_string()), 0);
    assert_eq!(
        named(lists(&store, "latest").unwrap()),
        [
            empty.clone(),
            ("home".into(), home.clone(), 5),
            ("work".into(), home.clone(), 1)
        ]
    );
    // What the tasks look like does not matter for that.
    fs::write(folder.join("data/home/more.ics"), "x").unwrap();
    fs::write(folder.join("data/home/a.ics"), "x").unwrap();
    assert_eq!(
        named(lists(&store, &id).unwrap()),
        [
            empty,
            ("home".into(), home, 5),
            ("work".into(), Some("work".into()), 1)
        ]
    );
}

#[test]
fn a_folder_is_the_same_through_a_link_and_a_copy_is_another() {
    let (env, store, ..) = saved();
    let link = env.vdir.with_file_name("link");
    symlink(store.path(), &link).unwrap();
    assert!(same_folder(store.path(), &link).unwrap());
    assert!(!same_folder(store.path(), &env.vdir).unwrap());
    assert!(same_folder(store.path(), &env.vdir.with_file_name("none")).is_err());
}

#[test]
fn the_folder_and_what_is_damaged_in_it_change_the_digest() {
    let (env, store, id, folder) = saved();
    let current = Now::read(&env.vdir, &env.state).unwrap();
    let digest = |src: &Source| {
        let p = plan(src, &current, &tasks(&["b"]), now(), env.cfg.tz()).unwrap();
        assert_eq!(p.preview.store, src.store);
        p.preview.digest
    };
    let mut src = Source::read(&store, &id).unwrap();
    let mut seen = vec![digest(&src)];
    for (path, own) in [("/one", false), ("/two", false), ("/two", true)] {
        src.store = Some(Folder {
            path: path.into(),
            own,
        });
        seen.push(digest(&src));
    }
    fs::remove_file(folder.join("data/home/a.ics")).unwrap();
    seen.push(digest(&Source::read(&store, &id).unwrap()));
    let n = seen.len();
    seen.sort();
    seen.dedup();
    assert_eq!(seen.len(), n);
}

/// Two backups, the second one hour before the first by the clock.
fn clock_set_back() -> (OwnEnv, Store, PathBuf, String) {
    let (env, store, first, _) = saved();
    let w = writer(&env);
    let early = now() - chrono::Duration::hours(1);
    let draft = capture(&w.lock_waiting().unwrap(), Reason::Manual, early).unwrap();
    let second = store.publish(&draft).unwrap().id;
    assert!(second < first);
    let folder = env.vdir.with_file_name("store").join(second);
    (env, store, folder, first)
}

#[test]
fn latest_is_not_an_older_backup_while_one_cannot_be_read() {
    let (_env, store, folder, first) = clock_set_back();
    let file = folder.join("manifest.json");
    fs::set_permissions(&file, fs::Permissions::from_mode(0o000)).unwrap();
    // Root reads it all the same.
    if fs::read(&file).is_ok() {
        return;
    }
    let e = resolve(&store, "latest").unwrap_err().to_string();
    assert!(e.contains("cannot be read"), "{e}");
    assert_eq!(resolve(&store, &first).unwrap(), first);
}

#[test]
fn a_damaged_backup_stops_latest_only_when_it_may_be_newer() {
    let (_env, store, folder, first) = clock_set_back();
    fs::write(folder.join("manifest.json"), "{}").unwrap();
    assert_eq!(resolve(&store, "latest").unwrap(), first);

    // Made in the same second: the rest of the id says nothing about the order.
    let (env, store, id, folder) = saved();
    let other = backup(&env).backup.manifest.id;
    for damaged in [&id, &other] {
        let file = folder.with_file_name(damaged).join("manifest.json");
        let good = fs::read(&file).unwrap();
        fs::write(&file, "{}").unwrap();
        let e = resolve(&store, "latest").unwrap_err().to_string();
        assert!(e.contains(damaged.as_str()), "{e}");
        fs::write(&file, good).unwrap();
    }
    assert_eq!(resolve(&store, "latest").unwrap(), other);
}

#[test]
fn a_change_of_the_manifest_that_this_version_does_not_know_changes_the_digest() {
    let (env, store, id, folder) = saved();
    let current = Now::read(&env.vdir, &env.state).unwrap();
    let digest = || {
        let src = Source::read(&store, &id).unwrap();
        let p = plan(&src, &current, &tasks(&["b"]), now(), env.cfg.tz()).unwrap();
        p.preview.digest
    };
    let before = digest();
    let (file, sums) = (folder.join("manifest.json"), folder.join("SHA256SUMS"));
    let old = fs::read(&file).unwrap();
    let mut v: serde_json::Value = serde_json::from_slice(&old).unwrap();
    v["from_a_newer_version"] = serde_json::json!(true);
    fs::write(&file, v.to_string()).unwrap();
    let hash = |b: &[u8]| twydo_core::backup::store::sha256(b);
    let text = fs::read_to_string(&sums).unwrap();
    fs::write(
        &sums,
        text.replace(&hash(&old), &hash(v.to_string().as_bytes())),
    )
    .unwrap();
    assert_ne!(digest(), before);
}
