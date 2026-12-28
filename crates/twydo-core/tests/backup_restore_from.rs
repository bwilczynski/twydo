//! Reading a backup to restore from it: what may be damaged and what stops.
mod common;

use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};

use common::own::OwnEnv;
use common::restore::*;
use twydo_core::backup::restore::Source;
use twydo_core::backup::store::Store;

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
