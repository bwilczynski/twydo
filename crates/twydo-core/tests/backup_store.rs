//! The backup store on disk: publishing, listing, verified reading and removal.
use std::cell::Cell;
use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};

use chrono::{DateTime, TimeZone, Utc};
use twydo_core::backup::store::{Draft, Reason, Step, Store};

fn now() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 12, 27, 6, 0, 12).unwrap()
}

fn draft(files: &[(&str, &str)]) -> Draft {
    let mut d = Draft::new(Reason::Manual, now());
    d.lists = BTreeMap::from([("home".to_string(), 1)]);
    for (name, text) in files {
        d.files.insert(name.to_string(), text.as_bytes().to_vec());
    }
    d
}

fn two_files() -> Draft {
    draft(&[
        ("data/home/a.ics", "synthetic a"),
        ("data/home/displayname", "Home"),
    ])
}

fn store() -> (tempfile::TempDir, Store) {
    let tmp = tempfile::tempdir().unwrap();
    let store = Store::create(&tmp.path().join("store")).unwrap();
    (tmp, store)
}

fn visible(store: &Store) -> Vec<String> {
    store.list().unwrap().into_iter().map(|b| b.id).collect()
}

fn backup_dir(store: &Store, id: &str) -> PathBuf {
    store.path().join(id)
}

fn mode(p: &Path) -> u32 {
    fs::metadata(p).unwrap().permissions().mode() & 0o777
}

#[test]
fn a_published_backup_reads_back_with_the_same_bytes() {
    let (_tmp, store) = store();
    let m = store.publish(&two_files()).unwrap();
    let back = store.read(&m.id).unwrap();
    assert_eq!(back.files, two_files().files);
    assert_eq!(back.manifest, m);
    assert_eq!(m.tasks(), 1);
}

#[test]
fn backups_are_private_to_the_user() {
    let (_tmp, store) = store();
    let m = store.publish(&two_files()).unwrap();
    let dir = backup_dir(&store, &m.id);
    assert_eq!(mode(store.path()), 0o700);
    assert_eq!(mode(&dir.join("data/home")), 0o700);
    assert_eq!(mode(&dir.join("data/home/a.ics")), 0o600);
    assert_eq!(mode(&dir.join("manifest.json")), 0o600);
}

#[test]
fn the_newest_backup_has_the_highest_number_even_when_the_clock_went_back() {
    let (_tmp, store) = store();
    let first = store.publish(&two_files()).unwrap();
    let mut earlier = two_files();
    earlier.created = now() - chrono::Duration::days(3);
    let second = store.publish(&earlier).unwrap();
    assert!(second.sequence > first.sequence);
    assert_eq!(visible(&store), [second.id, first.id]);
}

#[test]
fn checksums_are_in_the_form_sha256sum_reads() {
    let (_tmp, store) = store();
    let m = store.publish(&two_files()).unwrap();
    let ok = std::process::Command::new("sha256sum")
        .args(["-c", "--strict", "SHA256SUMS"])
        .current_dir(backup_dir(&store, &m.id))
        .output();
    match ok {
        Ok(out) => assert!(out.status.success(), "{out:?}"),
        // macOS has no sha256sum.
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => panic!("{e}"),
    }
}

#[test]
fn an_interruption_at_any_step_leaves_no_listed_backup_and_the_next_one_cleans_up() {
    for stop in [Step::Files, Step::Sums, Step::Verified, Step::BeforeRename] {
        let (_tmp, store) = store();
        let old = store.publish(&two_files()).unwrap();
        let err = store
            .publish_with(&two_files(), &|s| {
                if s == stop {
                    Err(io::Error::other("stopped here"))
                } else {
                    Ok(())
                }
            })
            .unwrap_err();
        assert!(err.to_string().contains("stopped here"), "{err}");
        assert_eq!(visible(&store), std::slice::from_ref(&old.id), "{stop:?}");
        let new = store.publish(&two_files()).unwrap();
        assert_eq!(visible(&store), [new.id, old.id], "{stop:?}");
        assert!(hidden(&store).is_empty(), "{stop:?}: {:?}", hidden(&store));
    }
}

fn hidden(store: &Store) -> Vec<String> {
    fs::read_dir(store.path())
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .filter(|n| n.starts_with(".partial-") || n.starts_with(".deleting-"))
        .collect()
}

#[test]
fn leftovers_of_a_killed_run_are_never_listed_and_get_cleaned_up() {
    let (_tmp, store) = store();
    let m = store.publish(&two_files()).unwrap();
    fs::rename(
        backup_dir(&store, &m.id),
        store.path().join(format!(".deleting-{}", m.id)),
    )
    .unwrap();
    fs::create_dir(store.path().join(".partial-x")).unwrap();
    assert!(visible(&store).is_empty());
    store.publish(&two_files()).unwrap();
    assert!(hidden(&store).is_empty());
}

#[test]
fn bytes_that_changed_on_disk_before_publishing_are_an_error() {
    let (_tmp, store) = store();
    let err = store
        .publish_with(&two_files(), &|s| {
            if s == Step::Sums {
                let partial = hidden(&store).pop().unwrap();
                fs::write(store.path().join(partial).join("data/home/a.ics"), "x")?;
            }
            Ok(())
        })
        .unwrap_err();
    assert!(err.to_string().contains("a.ics"), "{err}");
    assert!(visible(&store).is_empty());
}

#[test]
fn a_store_that_disappears_before_the_rename_gets_nothing() {
    let (_tmp, store) = store();
    let other = store.path().with_extension("unmounted");
    let err = store.publish_with(&two_files(), &|s| {
        if s == Step::BeforeRename {
            fs::rename(store.path(), &other)?;
            fs::create_dir(store.path())?;
        }
        Ok(())
    });
    assert!(err.is_err());
    assert_eq!(fs::read_dir(store.path()).unwrap().count(), 0);
}

#[test]
fn only_a_new_or_empty_folder_becomes_a_store() {
    let tmp = tempfile::tempdir().unwrap();
    Store::create(tmp.path()).unwrap();
    assert!(Store::create(tmp.path()).is_err());
    let used = tmp.path().join("used");
    fs::create_dir(&used).unwrap();
    fs::write(used.join("note"), "x").unwrap();
    assert!(Store::create(&used).is_err());
}

#[test]
fn a_folder_that_is_not_the_expected_store_is_refused() {
    let (tmp, store) = store();
    assert!(Store::open(store.path(), store.id()).is_ok());
    let other = Store::create(&tmp.path().join("other")).unwrap();
    let empty = tmp.path().join("empty");
    fs::create_dir(&empty).unwrap();
    for dir in [other.path(), &empty, &tmp.path().join("missing")] {
        let err = Store::open(dir, store.id()).unwrap_err();
        assert!(err.to_string().contains("is its disk mounted?"), "{err}");
    }
}

/// Publishes a backup, lets `harm` change it on disk, and returns the error of reading it.
fn refused(harm: impl FnOnce(&Path)) -> String {
    let (_tmp, store) = store();
    let m = store.publish(&two_files()).unwrap();
    harm(&backup_dir(&store, &m.id));
    store.read(&m.id).unwrap_err().to_string()
}

/// Rewrites `SHA256SUMS` after the manifest text was changed, so only the names are wrong.
/// Writes manifest `new` with a matching hash.
fn edit_manifest_to(dir: &Path, new: &str) {
    use twydo_core::backup::store::sha256;
    let path = dir.join("manifest.json");
    let old = fs::read_to_string(&path).unwrap();
    fs::write(&path, new).unwrap();
    let sums = fs::read_to_string(dir.join("SHA256SUMS")).unwrap();
    let sums = sums.replace(&sha256(old.as_bytes()), &sha256(new.as_bytes()));
    fs::write(dir.join("SHA256SUMS"), sums).unwrap();
}

fn edit_manifest(dir: &Path, from: &str, to: &str) {
    let path = dir.join("manifest.json");
    let old = fs::read_to_string(&path).unwrap();
    let new = old.replace(from, to);
    assert_ne!(old, new);
    fs::write(&path, &new).unwrap();
    let sums = fs::read_to_string(dir.join("SHA256SUMS")).unwrap();
    let sums = sums
        .replace(
            &twydo_core::backup::store::sha256(old.as_bytes()),
            &twydo_core::backup::store::sha256(new.as_bytes()),
        )
        .replace(from, to);
    fs::write(dir.join("SHA256SUMS"), sums).unwrap();
}

#[test]
fn damage_to_a_published_backup_is_found() {
    let a = "data/home/a.ics";
    for (what, message) in [
        (
            "changed",
            refused(|d| fs::write(d.join(a), "other").unwrap()),
        ),
        ("missing", refused(|d| fs::remove_file(d.join(a)).unwrap())),
        (
            "extra",
            refused(|d| fs::write(d.join("data/home/b.ics"), "x").unwrap()),
        ),
        (
            "extra folder",
            refused(|d| fs::create_dir(d.join("data/more")).unwrap()),
        ),
        (
            "bad manifest",
            refused(|d| fs::write(d.join("manifest.json"), "{").unwrap()),
        ),
        (
            "no sums",
            refused(|d| fs::remove_file(d.join("SHA256SUMS")).unwrap()),
        ),
        (
            "symlink",
            refused(|d| {
                fs::rename(d.join(a), d.join("../../moved")).unwrap();
                symlink(d.join("../../moved"), d.join(a)).unwrap();
            }),
        ),
        (
            "hard link",
            refused(|d| fs::hard_link(d.join(a), d.join("../../linked")).unwrap()),
        ),
        (
            "linked folder",
            refused(|d| {
                fs::rename(d.join("data/home"), d.join("../../home")).unwrap();
                symlink(d.join("../../home"), d.join("data/home")).unwrap();
            }),
        ),
        (
            "dot dot",
            refused(|d| edit_manifest(d, "data/home/a.ics", "data/../a.ics")),
        ),
        (
            "absolute",
            refused(|d| edit_manifest(d, "data/home/a.ics", "/data/a.ics")),
        ),
    ] {
        assert!(!message.is_empty(), "{what}");
    }
}

#[test]
fn a_damaged_backup_is_listed_with_its_error_and_does_not_hide_the_others() {
    let (_tmp, store) = store();
    let good = store.publish(&two_files()).unwrap();
    let bad = store.publish(&two_files()).unwrap();
    fs::write(backup_dir(&store, &bad.id).join("manifest.json"), "{").unwrap();
    let list = store.list().unwrap();
    assert_eq!(list.len(), 2);
    assert!(list.iter().any(|b| b.id == bad.id && b.manifest.is_err()));
    assert!(list.iter().any(|b| b.id == good.id && b.manifest.is_ok()));
}

#[test]
fn names_that_could_leave_the_backup_are_never_published() {
    for names in [
        vec!["data/../x"],
        vec!["/data/home/a.ics"],
        vec!["data/home/sub/a.ics"],
        vec!["other/home/a.ics"],
        vec!["data/home/a\nb.ics"],
        vec!["data/home/.hidden"],
    ] {
        let (_tmp, store) = store();
        let files: Vec<_> = names.iter().map(|n| (*n, "x")).collect();
        assert!(store.publish(&draft(&files)).is_err(), "{names:?}");
        assert!(visible(&store).is_empty());
    }
}

#[test]
fn a_newer_manifest_with_unknown_fields_is_still_read() {
    let (_tmp, store) = store();
    let m = store.publish(&two_files()).unwrap();
    edit_manifest(
        &backup_dir(&store, &m.id),
        "\"format\": 1,",
        "\"format\": 1,\n  \"from_the_future\": {\"x\": [1]},",
    );
    assert_eq!(store.read(&m.id).unwrap().files, two_files().files);
}

#[test]
fn a_removed_backup_is_gone_and_a_removal_cut_short_is_finished_later() {
    let (_tmp, store) = store();
    let a = store.publish(&two_files()).unwrap();
    let b = store.publish(&two_files()).unwrap();
    store.remove(&a.id).unwrap();
    assert_eq!(visible(&store), std::slice::from_ref(&b.id));
    assert!(store.remove("../store").is_err());
    let calls = Cell::new(0);
    let stopped = store.remove_with(&b.id, &|| {
        calls.set(calls.get() + 1);
        Err(io::Error::other("killed"))
    });
    assert!(stopped.is_err());
    assert_eq!(calls.get(), 1);
    assert!(visible(&store).is_empty());
    store.publish(&two_files()).unwrap();
    assert!(hidden(&store).is_empty());
}

#[test]
fn a_read_only_copy_of_a_store_can_be_read() {
    let (_tmp, store) = store();
    let m = store.publish(&two_files()).unwrap();
    fs::remove_file(store.path().join(".lock")).unwrap();
    fs::set_permissions(store.path(), fs::Permissions::from_mode(0o500)).unwrap();
    let read = Store::open_read_only(store.path()).and_then(|s| s.read(&m.id));
    fs::set_permissions(store.path(), fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(read.unwrap().files, two_files().files);
}

#[test]
fn a_folder_swapped_while_waiting_for_the_lock_is_not_touched() {
    let (tmp, store) = store();
    let id = store.publish(&two_files()).unwrap().id;
    for remove in [false, true] {
        let lock = fs::File::open(store.path().join(".lock")).unwrap();
        lock.lock().unwrap();
        let other = store.clone();
        let backup = id.clone();
        let h = std::thread::spawn(move || {
            if remove {
                other.remove(&backup)
            } else {
                other.publish(&two_files()).map(|_| ())
            }
        });
        std::thread::sleep(std::time::Duration::from_millis(150));
        // A copy in its place: the same store id and the same backup.
        let aside = tmp.path().join(format!("aside-{remove}"));
        fs::rename(store.path(), &aside).unwrap();
        fs::create_dir_all(store.path().join(".partial-theirs")).unwrap();
        fs::create_dir_all(store.path().join(&id)).unwrap();
        fs::copy(aside.join("store.json"), store.path().join("store.json")).unwrap();
        lock.unlock().unwrap();
        assert!(h.join().unwrap().is_err(), "{remove}");
        assert!(store.path().join(".partial-theirs").exists(), "{remove}");
        assert!(store.path().join(&id).exists(), "{remove}");
        fs::remove_dir_all(store.path()).unwrap();
        fs::rename(&aside, store.path()).unwrap();
    }
}

#[test]
fn anything_else_in_place_of_a_backup_is_listed_as_damaged() {
    let (tmp, store) = store();
    let a = store.publish(&two_files()).unwrap().id;
    let b = store.publish(&two_files()).unwrap().id;
    fs::rename(backup_dir(&store, &a), tmp.path().join("moved")).unwrap();
    symlink(tmp.path().join("moved"), backup_dir(&store, &a)).unwrap();
    fs::remove_dir_all(backup_dir(&store, &b)).unwrap();
    fs::write(backup_dir(&store, &b), "x").unwrap();
    let list = store.list().unwrap();
    assert_eq!(list.len(), 2);
    assert!(list.iter().all(|l| l.manifest.is_err()));
}

#[test]
fn a_manifest_that_contradicts_itself_is_refused() {
    let (_tmp, store) = store();
    let mut d = two_files();
    d.lists.insert("home".into(), 7);
    assert!(store.publish(&d).is_err());
    let mut d = two_files();
    d.files.insert("data/other/x.ics".into(), b"x".to_vec());
    assert!(store.publish(&d).is_err());
    // The same file named twice, with matching sums.
    let e = refused(|dir| {
        let text = fs::read_to_string(dir.join("manifest.json")).unwrap();
        let at = text.find("\"data/home/a.ics\"").unwrap();
        let end = at + text[at..].find('}').unwrap() + 1;
        let twice = format!("{}{},{}", &text[..at], &text[at..end], &text[at..]);
        edit_manifest_to(dir, &twice);
    });
    assert!(e.contains("twice"), "{e}");
}

#[test]
fn latest_is_not_guessed_while_a_newer_backup_cannot_be_read() {
    use twydo_core::backup::overview::verify;
    let (_tmp, store) = store();
    let mut old = two_files();
    old.created = now() - chrono::Duration::hours(1);
    store.publish(&old).unwrap();
    let b = store.publish(&two_files()).unwrap().id;
    assert!(verify(&store, Some("latest")).unwrap()[0].error.is_none());
    fs::remove_file(backup_dir(&store, &b).join("SHA256SUMS")).unwrap();
    let e = verify(&store, Some("latest")).unwrap_err();
    assert!(e.to_string().contains(&b), "{e}");
}

#[test]
fn a_reader_that_waited_does_not_take_another_store_for_its_own() {
    let (tmp, store) = store();
    store.publish(&two_files()).unwrap();
    let dir = store.path().to_path_buf();
    let lock = fs::File::open(dir.join(".lock")).unwrap();
    lock.lock().unwrap();
    let reader = std::thread::spawn(move || store.list().map(|l| l.len()));
    std::thread::sleep(std::time::Duration::from_millis(100));
    fs::rename(&dir, tmp.path().join("aside")).unwrap();
    Store::create(&dir).unwrap();
    lock.unlock().unwrap();
    assert!(reader.join().unwrap().is_err());
}

#[test]
fn a_backup_on_a_disk_that_went_away_is_not_damaged() {
    use twydo_core::backup::retention::Health;
    let (tmp, store) = store();
    let m = store.publish(&two_files()).unwrap();
    let dir = store.path().to_path_buf();
    fs::rename(&dir, tmp.path().join("aside")).unwrap();
    assert_eq!(Health::of(&store.read(&m.id)), Health::Unsure);
    // What an unmounted disk leaves is an empty folder.
    fs::create_dir(&dir).unwrap();
    assert_eq!(Health::of(&store.read(&m.id)), Health::Unsure);
    assert_eq!(Health::of(&store.list()), Health::Unsure);
}

#[test]
fn a_folder_two_programs_set_up_at_once_becomes_one_store() {
    let tmp = tempfile::tempdir().unwrap();
    let (dir, other) = (tmp.path().join("disk"), tmp.path().join("other"));
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join(".lock"), "").unwrap();
    let lock = fs::File::open(dir.join(".lock")).unwrap();
    lock.lock().unwrap();
    let second = {
        let dir = dir.clone();
        std::thread::spawn(move || Store::create(&dir).map(|s| s.id().to_string()))
    };
    std::thread::sleep(std::time::Duration::from_millis(100));
    // The first one finishes.
    let first = Store::create(&other).unwrap().id().to_string();
    fs::copy(other.join("store.json"), dir.join("store.json")).unwrap();
    lock.unlock().unwrap();
    assert!(second.join().unwrap().is_err());
    assert_eq!(Store::open_read_only(&dir).unwrap().id(), first);
}
