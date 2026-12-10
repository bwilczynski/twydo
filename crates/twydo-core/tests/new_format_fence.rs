//! A held conflict choice is not applied on the new storage format. Synthetic content.

use std::fs;

use chrono::{TimeZone, Utc};
use twydo_core::config::{Config, StorageFormat, SyncConfig};
use twydo_core::conflicts::{ConflictKind, ConflictStore, NewConflict, Side};
use twydo_core::store::bind_vdir_state;
use twydo_core::sync::hook::conflict_hook;
use twydo_core::sync::vdirsyncer::LOCAL_STORAGE;

const LOCAL: &str = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:x\r\nBEGIN:VTODO\r\nUID:u1\r\n\
                     SUMMARY:Local\r\nEND:VTODO\r\nEND:VCALENDAR\r\n";
const REMOTE: &str = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:x\r\nBEGIN:VTODO\r\nUID:u1\r\n\
                      SUMMARY:Remote\r\nEND:VTODO\r\nEND:VCALENDAR\r\n";

fn run(format: StorageFormat) -> (Result<(), String>, String, String) {
    let dir = tempfile::tempdir().unwrap();
    let vdir = dir.path().join("vdir");
    fs::create_dir_all(vdir.join("c1")).unwrap();
    fs::write(vdir.join("c1/u1.ics"), LOCAL).unwrap();
    let mut cfg = Config::with_vdir(vdir);
    cfg.state_dir = Some(dir.path().join("state"));
    cfg.sync = Some(SyncConfig::default());
    cfg.storage.format = format;
    let state = bind_vdir_state(&cfg.state_dir(), &cfg.vdir).unwrap();
    let now = Utc.with_ymd_and_hms(2026, 12, 10, 10, 0, 0).unwrap();
    let store = ConflictStore::open(&state).unwrap();
    let c = store
        .record(
            NewConflict {
                uid: "u1".into(),
                collection: "c1".into(),
                path: "c1/u1.ics".into(),
                kind: ConflictKind::BothChanged,
                held: true,
                vdir_holds: Side::Local,
                local: Some(LOCAL.into()),
                remote: Some(REMOTE.into()),
            },
            now,
        )
        .unwrap();
    store.choose(&c.id, Side::Remote).unwrap();
    let (a, b) = (dir.path().join("a"), dir.path().join("b"));
    fs::create_dir_all(&a).unwrap();
    fs::create_dir_all(&b).unwrap();
    let local = a.join(LOCAL_STORAGE);
    let remote = b.join("twydo_remote");
    fs::write(&local, LOCAL).unwrap();
    fs::write(&remote, REMOTE).unwrap();
    let r = conflict_hook(&cfg, &local, &remote, now)
        .map(|_| ())
        .map_err(|e| e.to_string());
    (
        r,
        fs::read_to_string(&local).unwrap(),
        fs::read_to_string(&remote).unwrap(),
    )
}

#[test]
fn a_chosen_conflict_is_applied_on_the_legacy_format() {
    let (r, local, _) = run(StorageFormat::Legacy);
    r.unwrap();
    assert_eq!(local, REMOTE);
}

#[test]
fn a_chosen_conflict_is_left_untouched_on_the_new_format() {
    let (r, local, remote) = run(StorageFormat::New);
    let err = r.unwrap_err();
    assert!(
        err.contains(twydo_core::config::NEW_FORMAT_REFUSAL),
        "{err}"
    );
    assert_eq!((local.as_str(), remote.as_str()), (LOCAL, REMOTE));
}
