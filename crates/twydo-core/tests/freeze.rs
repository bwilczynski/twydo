use std::fs;
use std::path::PathBuf;

use chrono::{DateTime, TimeZone, Utc};
use twydo_core::config::{Config, SyncConfig};
use twydo_core::store::journal::{Entry, Journal, Stage, Write};
use twydo_core::store::{DAEMON_LOCK_FILE, bind_vdir_state};
use twydo_core::sync::freeze::{FreezeFacts, facts, offline};
use twydo_core::sync::lock::LockFile;
use twydo_core::sync::status::{CollState, SyncStatus};
use twydo_core::sync::vdirsyncer::config_path;

struct Env {
    _d: tempfile::TempDir,
    cfg: Config,
    state: PathBuf,
}

fn at(h: u32) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 12, 1, h, 0, 0).unwrap()
}

/// A vdir with one list "inbox", bound state, a synced entry and a clean sync after it.
fn env() -> Env {
    let d = tempfile::tempdir().unwrap();
    let mut cfg = Config::with_vdir(d.path().join("vdir"));
    fs::create_dir_all(cfg.vdir.join("inbox")).unwrap();
    cfg.state_dir = Some(d.path().join("state"));
    let sync = SyncConfig {
        url: "https://dav.example/alice/".into(),
        username: "alice".into(),
        ..SyncConfig::default()
    };
    let state = bind_vdir_state(&cfg.state_dir(), &cfg.vdir).unwrap();
    let path = config_path(&state);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, include_str!("data/freeze/vdirsyncer-0.7.5.conf")).unwrap();
    cfg.sync = Some(sync);
    let e = Env { _d: d, cfg, state };
    journal(
        &e,
        "20261201T090000Z-00000001",
        Stage::Applied,
        Some(at(10)),
        9,
    );
    sync_status(&e, Some(at(11)), &[("inbox", CollState::Ok)]);
    e
}

fn journal(e: &Env, id: &str, stage: Stage, synced: Option<DateTime<Utc>>, hour: u32) {
    let entry = Entry {
        bulk: None,
        cut: false,
        notices: Vec::new(),
        format: 1,
        id: id.to_string(),
        created: at(hour),
        kind: "edit".to_string(),
        uids: vec!["uid-a".to_string()],
        stage,
        inverse_of: None,
        from_queue: None,
        request: None,
        synced,
        holds: Vec::new(),
        family: None,
        families: Vec::new(),
        writes: Vec::<Write>::new(),
        storage: Default::default(),
    };
    Journal::open(&e.state).unwrap().prepare(&entry).unwrap();
}

fn sync_status(e: &Env, success: Option<DateTime<Utc>>, colls: &[(&str, CollState)]) {
    let s = SyncStatus {
        last_attempt: success,
        last_success: success,
        collections: colls
            .iter()
            .map(|(k, v)| (k.to_string(), v.clone()))
            .collect(),
        ..SyncStatus::default()
    };
    s.save(&e.state).unwrap();
}

fn problems(e: &Env) -> Vec<String> {
    facts(&e.cfg, &e.state).unwrap().problems()
}

#[test]
fn a_synced_idle_state_is_frozen() {
    let e = env();
    assert_eq!(problems(&e), Vec::<String>::new());
}

#[test]
fn an_unsynced_or_prepared_entry_is_not_frozen() {
    let e = env();
    journal(&e, "20261201T080000Z-00000002", Stage::Applied, None, 8);
    let p = problems(&e);
    assert_eq!(p.len(), 1, "{p:?}");
    assert!(p[0].contains("1 journal"), "{p:?}");
    let e = env();
    journal(&e, "20261201T080000Z-00000003", Stage::Prepared, None, 8);
    assert!(problems(&e)[0].contains("1 journal"));
}

#[test]
fn a_journal_entry_newer_than_the_last_success_is_not_frozen() {
    let e = env();
    journal(
        &e,
        "20261201T120000Z-00000004",
        Stage::Applied,
        Some(at(12)),
        12,
    );
    let p = problems(&e);
    assert_eq!(p.len(), 1, "{p:?}");
    assert!(p[0].contains("older than the newest write"), "{p:?}");
}

#[test]
fn a_local_collection_missing_from_the_sync_states_is_not_frozen() {
    let e = env();
    fs::create_dir(e.cfg.vdir.join("errands")).unwrap();
    fs::create_dir(e.cfg.vdir.join(".hidden")).unwrap();
    let p = problems(&e);
    assert_eq!(
        p,
        vec!["list errands (no sync state) is not synced".to_string()]
    );
    sync_status(
        &e,
        Some(at(11)),
        &[("inbox", CollState::Ok), ("errands", CollState::Conflict)],
    );
    assert!(problems(&e)[0].contains("errands (Conflict)"));
}

#[test]
fn discovery_errors_and_unreadable_queue_items_are_named() {
    let e = env();
    let mut s = SyncStatus::load(&e.state).unwrap();
    s.discovery_error = Some("discovery broke".into());
    s.metasync_error = Some("metadata broke".into());
    s.save(&e.state).unwrap();
    let q = e.state.join("queue");
    fs::create_dir_all(q.join("refused")).unwrap();
    fs::write(q.join("bad.json"), "not json").unwrap();
    let p = problems(&e);
    assert!(
        p.iter()
            .any(|l| l.contains("unreadable queue item") && l.contains("bad.json"))
    );
    assert!(p.iter().any(|l| l.contains("discovery broke")));
    assert!(p.iter().any(|l| l.contains("metadata broke")));
}

#[test]
fn queue_conflicts_list_operation_and_failed_attempt_are_each_named() {
    let f = FreezeFacts {
        queued: 2,
        conflicts: 1,
        list_operation: true,
        last_attempt_failed: true,
        sync_running: true,
        last_success: Some(at(1)),
        ..FreezeFacts::default()
    };
    let p = f.problems();
    for needle in [
        "queued edit",
        "conflict",
        "list operation",
        "attempt failed",
        "running",
    ] {
        assert_eq!(
            p.iter().filter(|l| l.contains(needle)).count(),
            1,
            "{needle}: {p:?}"
        );
    }
    assert_eq!(p.len(), 5);
    assert!(
        FreezeFacts::default()
            .problems()
            .iter()
            .any(|l| l.contains("no successful sync"))
    );
}

#[test]
fn offline_refuses_while_the_daemon_runs_and_creates_no_lock_file() {
    let e = env();
    let lock = e.state.join(DAEMON_LOCK_FILE);
    let err = offline(&e.cfg).unwrap_err().to_string();
    assert!(err.contains("no daemon lock"), "{err}");
    assert!(!lock.exists());

    let held = LockFile::take(&lock, true).unwrap().unwrap();
    let err = offline(&e.cfg).unwrap_err().to_string();
    assert!(err.contains("still running"), "{err}");
    drop(held);

    let (f, guard) = offline(&e.cfg).unwrap();
    assert!(f.problems().is_empty());
    assert!(
        LockFile::take(&lock, true).unwrap().is_none(),
        "guard holds it"
    );
    drop(guard);
    assert!(LockFile::take(&lock, true).unwrap().is_some());
}

#[test]
fn offline_without_state_says_so() {
    let d = tempfile::tempdir().unwrap();
    let mut cfg = Config::with_vdir(d.path().join("vdir"));
    fs::create_dir(&cfg.vdir).unwrap();
    cfg.state_dir = Some(d.path().join("state"));
    let err = offline(&cfg).unwrap_err().to_string();
    assert!(err.contains("was a daemon ever run"), "{err}");
    assert!(!d.path().join("state").exists());
}

#[test]
fn an_abandoned_entry_is_not_a_problem_but_counts_as_a_write() {
    let e = env();
    journal(&e, "20261201T080000Z-00000005", Stage::Abandoned, None, 8);
    assert_eq!(problems(&e), Vec::<String>::new());
    journal(&e, "20261201T150000Z-00000006", Stage::Abandoned, None, 15);
    assert!(problems(&e)[0].contains("older than the newest write"));
}

#[test]
fn a_clean_sync_of_the_same_account_is_frozen() {
    let mut e = env();
    e.cfg.sync.as_mut().unwrap().url = "https://DAV.example:443/%61lice".into();
    assert_eq!(problems(&e), Vec::<String>::new());
}

#[test]
fn a_clean_sync_of_another_account_or_of_none_known_is_not_frozen() {
    let mut e = env();
    let path = config_path(&e.state);
    let original = fs::read_to_string(&path).unwrap();
    for invalid in [
        original.replace("/alice/", "/bob/"),
        original.replace("username = \"alice\"", "username = \"bob\""),
        original.replace("caldav", "filesystem"),
        original.replace("url = ", "url = \"bad\"\nurl = "),
        original.replace("username = ", "username = \"bob\"\nusername = "),
        original.replace("url = ", "url = bad"),
        original.replace("twydo_remote", "another"),
        original.replace("/alice/", "/%2561lice/"),
        String::new(),
    ] {
        fs::write(&path, &invalid).unwrap();
        let p = problems(&e);
        assert!(p.iter().any(|m| m.contains("0.7.x")), "{p:?}: {invalid}");
    }
    fs::remove_file(&path).unwrap();
    drop(LockFile::take(&e.state.join(DAEMON_LOCK_FILE), true).unwrap());
    assert!(offline(&e.cfg).unwrap().0.other_account);
    assert!(!path.exists());
    fs::write(&path, original).unwrap();
    fs::write(e.state.join("sync/rediscover"), "").unwrap();
    assert!(offline(&e.cfg).unwrap().0.other_account);
    fs::remove_file(e.state.join("sync/rediscover")).unwrap();
    e.cfg.sync = None;
    assert!(offline(&e.cfg).unwrap().0.other_account);
}

#[test]
fn pairing_written_after_sync_status_is_not_frozen() {
    let e = env();
    let status = e.state.join("sync/status.json");
    let later =
        fs::metadata(status).unwrap().modified().unwrap() + std::time::Duration::from_secs(2);
    fs::File::options()
        .write(true)
        .open(config_path(&e.state))
        .unwrap()
        .set_times(fs::FileTimes::new().set_modified(later))
        .unwrap();
    assert!(facts(&e.cfg, &e.state).unwrap().other_account);
}
