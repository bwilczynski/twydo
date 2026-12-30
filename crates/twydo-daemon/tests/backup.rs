//! Backups in the daemon: when they are made, what waits for them, and the methods.
//! Synthetic fixture content; the stores are in the fixture's own state directory.

mod common;

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use chrono::Utc;
use common::{FakeClock, Fixture, TestDaemon, edit_title, empty, submit, todo_ics, wait_event};
use serde_json::json;
use twydo_core::backup::compare::Kind;
use twydo_core::backup::overview::{Checked, Entry};
use twydo_core::backup::store::{Reason, Store, Verified};
use twydo_core::config::{Config, StorageFormat};
use twydo_core::store::journal::{self, FORMAT, Journal, Stage, Write, new_op_id};
use twydo_daemon::client::{Client, ClientError};
use twydo_daemon::protocol::backup::{BackupMade, BackupStatus};
use twydo_daemon::protocol::events::Event;
use twydo_daemon::protocol::jobs::JobStarted;
use twydo_daemon::protocol::methods::{StatusView, WriteOutcome};
use twydo_daemon::protocol::sync::SyncRunParams;
use twydo_daemon::server::DaemonOptions;
use twydo_daemon::server::lane::LongKind;

const BOUND: Duration = Duration::from_secs(10);

fn fx() -> Fixture {
    let names: Vec<String> = (0..12).map(|i| format!("u{i}")).collect();
    let tasks: Vec<_> = names
        .iter()
        .map(|n| ("c1", n.as_str(), n.as_str(), None))
        .collect();
    Fixture::new(&tasks)
}

fn until(what: &str, f: impl Fn() -> bool) {
    let end = Instant::now() + BOUND;
    while !f() {
        assert!(Instant::now() < end, "never: {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn store_dir(fx: &Fixture) -> PathBuf {
    let id = fx.state().file_name().unwrap().to_owned();
    fx.config().state_dir().join("backups").join(id)
}

/// Every backup in the default store, newest first.
fn backups(fx: &Fixture) -> Vec<Verified> {
    let Ok(s) = Store::open_read_only(&store_dir(fx)) else {
        return Vec::new();
    };
    let all = s.list().unwrap();
    all.iter().map(|l| s.read(&l.id).unwrap()).collect()
}

fn reasons(fx: &Fixture) -> Vec<Reason> {
    backups(fx).iter().map(|b| b.manifest.reason).collect()
}

fn start(
    fx: &Fixture,
    cfg: Config,
    clock: &Arc<FakeClock>,
    f: impl FnOnce(&mut DaemonOptions),
) -> TestDaemon {
    TestDaemon::start_scheduled_with(fx, cfg, Arc::clone(clock), f)
}

fn status(c: &Client) -> BackupStatus {
    c.call("backup.status", empty()).unwrap()
}

fn make(c: &Client) -> BackupMade {
    c.call("backup.create", empty()).unwrap()
}

/// Deletes ten of the twelve tasks, as a sync that brings a mass deletion.
fn deleting(fx: &Fixture) -> Config {
    let vdir = fx.vdir();
    fx.with_sync(&format!(
        "[ \"$1\" = sync ] || exit 0\nrm -f '{0}'/c1/u?.ics\necho 'Syncing twydo/c1' >&2",
        vdir.display()
    ))
}

#[test]
fn a_new_version_backs_up_before_it_touches_anything() {
    let fx = fx();
    // The version before left an operation half done.
    let new = todo_ics("u0", "Changed", None);
    let second = todo_ics("u1", "Changed too", None);
    let write = |uid: &str, after: &str| Write {
        path: format!("c1/{uid}.ics"),
        before: Some(fx.read(&format!("c1/{uid}.ics"))),
        after: Some(after.to_string()),
    };
    let entry = journal::Entry {
        bulk: None,
        cut: false,
        notices: Vec::new(),
        format: FORMAT,
        id: new_op_id(Utc::now()),
        created: Utc::now(),
        kind: "edit".into(),
        uids: vec!["u0".into(), "u1".into()],
        stage: Stage::Prepared,
        inverse_of: None,
        synced: None,
        writes: vec![write("u0", &new), write("u1", &second)],
        holds: Vec::new(),
        family: None,
        families: Vec::new(),
        from_queue: None,
        request: None,
        storage: StorageFormat::New,
    };
    Journal::open(&fx.state()).unwrap().prepare(&entry).unwrap();
    fx.write("c1/u0.ics", &new);

    let clock = FakeClock::new();
    let td = start(&fx, fx.config(), &clock, |o| {
        o.version_for_test = Some("9.0.0".into())
    });
    until("the first backup", || backups(&fx).len() == 1);
    let b = backups(&fx).remove(0);
    assert_eq!(
        (b.manifest.reason, b.manifest.version.as_str()),
        (Reason::Upgrade, "9.0.0")
    );
    assert_eq!(b.files["data/c1/u0.ics"], new.as_bytes());
    assert_eq!(
        b.files["data/c1/u1.ics"],
        todo_ics("u1", "u1", None).as_bytes()
    );
    assert_eq!(b.manifest.incomplete.len(), 2);
    assert!(b.files.keys().any(|n| n.starts_with("evidence/journal/")));
    // Recovery ran afterwards.
    assert_eq!(fx.read("c1/u1.ics"), second);
    drop(td);

    // The same version again: no second one, and nothing new to back up within the hour.
    let td = start(&fx, fx.config(), &clock, |o| {
        o.version_for_test = Some("9.0.0".into())
    });
    td.handle().poke_backups();
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(reasons(&fx), [Reason::Upgrade]);
}

#[test]
fn an_hour_later_a_change_is_backed_up_and_no_change_is_not() {
    let fx = fx();
    let clock = FakeClock::new();
    let td = start(&fx, fx.config(), &clock, |_| {});
    let c = td.client();
    until("upgrade", || status(&c).brief.last.is_some());
    let hour = Duration::from_secs(3601);
    let checked = || status(&c).brief.checked.unwrap();
    let first = checked();
    clock.advance(hour);
    td.handle().poke_backups();
    until("a check", || checked() > first);
    assert_eq!(reasons(&fx), [Reason::Upgrade]);

    assert_eq!(
        submit(&c, edit_title("u1", "Changed")).unwrap().outcome,
        WriteOutcome::Applied
    );
    let second = checked();
    td.handle().poke_backups();
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(checked(), second, "not before the hour is over");
    clock.advance(hour);
    td.handle().poke_backups();
    until("a backup", || backups(&fx).len() == 2);
    let newest = backups(&fx).remove(0);
    assert_eq!(newest.manifest.reason, Reason::Auto);
    assert!(String::from_utf8_lossy(&newest.files["data/c1/u1.ics"]).contains("Changed"));
    let last: StatusView = c.call("status.get", empty()).unwrap();
    assert!(last.backup.is_some());
}

#[test]
fn the_first_sync_after_start_or_wake_waits_for_the_overdue_backup() {
    let fx = fx();
    let clock = FakeClock::new();
    {
        let td = start(&fx, fx.config(), &clock, |_| {});
        until("upgrade", || status(&td.client()).brief.last.is_some());
    }
    // A week off, with edits from outside; the server deletes most tasks.
    fx.write("c1/new.ics", &todo_ics("new", "New", None));
    clock.advance(Duration::from_secs(7 * 86400));
    let td = start(&fx, deleting(&fx), &clock, |_| {});
    let c = td.client();
    until("the sync", || !fx.vdir().join("c1/u1.ics").exists());
    let b = backups(&fx).remove(0);
    assert_eq!(b.manifest.reason, Reason::Auto);
    assert_eq!(b.manifest.tasks(), 13);

    // Sleep: more tasks came meanwhile, and the next sync deletes them.
    until("idle", || {
        let s: StatusView = c.call("status.get", empty()).unwrap();
        s.sync.is_some_and(|s| s.last_success.is_some())
    });
    for i in 0..9 {
        fx.write(
            &format!("c1/u{i}.ics"),
            &todo_ics(&format!("u{i}"), "Again", None),
        );
    }
    clock.advance(Duration::from_secs(8 * 3600));
    td.handle().poke_scheduler();
    until("the sync after wake", || {
        !fx.vdir().join("c1/u1.ics").exists()
    });
    let b = backups(&fx).remove(0);
    assert!(String::from_utf8_lossy(&b.files["data/c1/u1.ics"]).contains("Again"));
}

#[test]
fn forgetting_a_list_syncs_only_after_the_overdue_backup() {
    let fx = fx();
    fx.write("c2/x.ics", &todo_ics("x", "X", None));
    let clock = FakeClock::new();
    let cfg = deleting(&fx);
    // Automatic sync is off: only the sync of the list job can delete anything.
    fs::create_dir_all(fx.state().join("sync")).unwrap();
    fs::write(fx.state().join("sync/off"), "").unwrap();
    let td = start(&fx, cfg, &clock, |_| {});
    let c = td.client();
    until("upgrade", || status(&c).brief.last.is_some());
    fx.write("c1/u1.ics", &todo_ics("u1", "Again", None));
    clock.advance(Duration::from_secs(8 * 3600));
    let p = json!({"collection": "c2", "name": "c2", "request_id": c.next_request_id()});
    let _: JobStarted = c.call("lists.forget", p).unwrap();
    until("its sync", || !fx.vdir().join("c1/u1.ics").exists());
    let again = |b: &Verified| {
        b.files
            .get("data/c1/u1.ics")
            .is_some_and(|t| String::from_utf8_lossy(t).contains("Again"))
    };
    assert!(backups(&fx).iter().any(again));
}

#[test]
fn an_empty_mount_point_at_the_start_does_not_stop_later_backups() {
    let fx = fx();
    let clock = FakeClock::new();
    {
        let td = start(&fx, fx.config(), &clock, |_| {});
        until("upgrade", || status(&td.client()).brief.last.is_some());
    }
    let aside = fx.vdir().with_file_name("aside");
    fs::rename(fx.vdir().join("c1"), &aside).unwrap();
    clock.advance(Duration::from_secs(7200));
    let td = start(&fx, fx.config(), &clock, |o| {
        o.version_for_test = Some("9.0.0".into())
    });
    let c = td.client();
    until("an error", || status(&c).brief.error.is_some());
    let w = status(&c).brief.warnings;
    assert!(w[0].text.contains("9.0.0"), "{w:?}");
    fs::rename(&aside, fx.vdir().join("c1")).unwrap();
    fx.write("c1/new.ics", &todo_ics("new", "New", None));
    assert_eq!(make(&c).entry.tasks, 13);
    // The files are no longer what the version before left: none is called that.
    clock.advance(Duration::from_secs(7200));
    fx.write("c1/new2.ics", &todo_ics("new2", "New", None));
    td.handle().poke_backups();
    until("the next one", || backups(&fx).len() == 3);
    assert_eq!(
        reasons(&fx),
        [Reason::Auto, Reason::Manual, Reason::Upgrade]
    );
}

#[test]
fn another_disk_in_the_place_of_the_backups_is_not_read() {
    let fx = fx();
    let td = TestDaemon::start(&fx);
    let c = td.client();
    make(&c);
    fs::rename(store_dir(&fx), store_dir(&fx).with_file_name("aside")).unwrap();
    Store::create(&store_dir(&fx)).unwrap();
    for (method, p) in [
        ("backup.list", json!({})),
        ("backup.verify", json!({})),
        ("backup.find", json!({"text": "u"})),
        ("backup.diff", json!({"id": "latest"})),
    ] {
        let e = c.call::<_, serde_json::Value>(method, p).unwrap_err();
        assert!(
            e.to_string().contains("not the expected one"),
            "{method}: {e}"
        );
    }
}

#[test]
fn a_hanging_disk_is_reported_without_any_sync() {
    let fx = fx();
    let clock = FakeClock::new();
    let td = start(&fx, fx.config(), &clock, |o| {
        o.backup_wait = Duration::from_millis(20)
    });
    let c = td.client();
    until("upgrade", || status(&c).brief.last.is_some());
    let lock = fs::File::open(store_dir(&fx).join(".lock")).unwrap();
    lock.lock().unwrap();
    fx.write("c1/new.ics", &todo_ics("new", "New", None));
    clock.advance(Duration::from_secs(7200));
    td.handle().poke_backups();
    let error = || {
        let s: StatusView = c.call("status.get", empty()).unwrap();
        let b = s.backup.unwrap();
        b.error.map(|e| (e, b.error_since))
    };
    until("a report", || error().is_some());
    let (e, since) = error().unwrap();
    assert!(e.contains("does not answer") && since.is_some(), "{e}");
    lock.unlock().unwrap();
    until("no report", || error().is_none());
}

#[test]
fn what_startup_read_does_not_pass_for_a_backup_of_today() {
    let fx = fx();
    let dir = fx.vdir().with_file_name("disk");
    let mut cfg = fx.config();
    cfg.backup.dir = Some(dir.clone());
    let clock = FakeClock::new();
    let td = start(&fx, cfg, &clock, |_| {});
    let c = td.client();
    until("an error", || status(&c).brief.error.is_some());
    fx.write("c1/new.ics", &todo_ics("new", "New", None));
    clock.advance(Duration::from_secs(5 * 3600));
    let _: serde_json::Value = c.call("backup.init", empty()).unwrap();
    let all = || Store::open_read_only(&dir).unwrap().list().unwrap();
    until("both", || all().len() == 2);
    let made: Vec<_> = all().into_iter().map(|l| l.manifest.unwrap()).collect();
    assert_eq!((made[0].reason, made[0].tasks()), (Reason::Auto, 13));
    assert_eq!((made[1].reason, made[1].tasks()), (Reason::Upgrade, 12));
    until("no warning", || status(&c).brief.warnings.is_empty());
}

#[test]
fn a_hanging_backup_disk_delays_the_first_sync_only() {
    let fx = fx();
    let clock = FakeClock::new();
    {
        let td = start(&fx, fx.config(), &clock, |_| {});
        until("upgrade", || status(&td.client()).brief.last.is_some());
    }
    fx.write("c1/new.ics", &todo_ics("new", "New", None));
    clock.advance(Duration::from_secs(86400));
    // Stands in for the disk: publishing waits for the store's lock.
    let lock = fs::File::open(store_dir(&fx).join(".lock")).unwrap();
    lock.lock().unwrap();
    let limit = Duration::from_millis(700);
    let begun = Instant::now();
    let td = start(&fx, deleting(&fx), &clock, |o| o.backup_wait = limit);
    let c = td.client();
    // A save does not wait for the disk.
    submit(&c, edit_title("u11", "Saved")).unwrap();
    assert!(begun.elapsed() < limit, "{:?}", begun.elapsed());
    until("the sync", || !fx.vdir().join("c1/u1.ics").exists());
    assert!(begun.elapsed() >= limit);
    until("a report", || status(&c).brief.error.is_some());
    // Further syncs do not wait again.
    let _: serde_json::Value = c.call("events.subscribe", empty()).unwrap();
    let again = Instant::now();
    let p = SyncRunParams {
        request_id: c.next_request_id(),
        force_delete: vec![],
        discover: false,
    };
    let _: JobStarted = c.call("sync.run", p).unwrap();
    wait_event(&c, BOUND, |e| matches!(e, Event::SyncFinished { .. }));
    assert!(again.elapsed() < limit, "{:?}", again.elapsed());

    // The disk answers: what was read before the sync is still written.
    lock.unlock().unwrap();
    until("the late backup", || {
        Store::open_read_only(&store_dir(&fx))
            .unwrap()
            .list()
            .unwrap()
            .len()
            == 2
    });
    assert_eq!(backups(&fx)[0].manifest.tasks(), 13);
    until("no report", || status(&c).brief.error.is_none());
}

#[test]
fn a_backup_waits_for_a_sync_and_holds_what_was_edited_meanwhile() {
    let fx = fx();
    let td = TestDaemon::start(&fx);
    let c = td.client();
    let long = td.handle().hold_long(LongKind::Sync);
    assert_eq!(
        submit(&c, edit_title("u1", "Queued")).unwrap().outcome,
        WriteOutcome::Queued
    );
    let other = td.client();
    let h = std::thread::spawn(move || make(&other));
    std::thread::sleep(Duration::from_millis(200));
    assert!(!h.is_finished());
    drop(long);
    let made = h.join().unwrap();
    let b = backups(&fx).remove(0);
    assert_eq!(
        (b.manifest.id.as_str(), b.manifest.reason),
        (made.entry.id.as_str(), Reason::Manual)
    );
    assert!(String::from_utf8_lossy(&b.files["data/c1/u1.ics"]).contains("Queued"));
    assert!(b.manifest.incomplete.is_empty());
}

#[test]
fn a_backup_can_be_listed_searched_compared_and_checked() {
    let fx = fx();
    fx.write("c1/displayname", "Home");
    let td = TestDaemon::start(&fx);
    let c = td.client();
    let none: Result<Vec<Entry>, ClientError> = c.call("backup.list", empty());
    assert_eq!(none.unwrap(), []);
    let first = make(&c).entry.id;
    submit(&c, edit_title("u1", "Changed")).unwrap();
    fx.remove("c1/u2.ics");
    td.handle()
        .reload_for_test(twydo_daemon::protocol::events::Cause::Outside)
        .unwrap();
    let second = make(&c).entry.id;

    let list: Vec<Entry> = c.call("backup.list", empty()).unwrap();
    assert_eq!(
        list.iter().map(|e| (&e.id, e.tasks)).collect::<Vec<_>>(),
        [(&second, 11), (&first, 12)]
    );

    let r: twydo_core::backup::find::FindResult =
        c.call("backup.find", json!({"text": "U2"})).unwrap();
    assert_eq!(r.found.len(), 1);
    assert_eq!(
        (&r.found[0].last_in.id, r.found[0].here),
        (&first, Some(false))
    );

    let kinds = |p: serde_json::Value| -> BTreeMap<String, Kind> {
        let d: twydo_core::backup::compare::Diff = c.call("backup.diff", p).unwrap();
        d.tasks.into_iter().map(|t| (t.uid, t.kind)).collect()
    };
    let both = BTreeMap::from([
        ("u1".to_string(), Kind::Changed),
        ("u2".to_string(), Kind::Missing),
    ]);
    assert_eq!(kinds(json!({"id": first})), both);
    assert_eq!(kinds(json!({"id": first, "against": "latest"})), both);
    assert_eq!(kinds(json!({"id": "latest"})), BTreeMap::new());
    assert_eq!(
        kinds(json!({"id": first, "list": "Home", "task": "u2"})).len(),
        1
    );
    assert!(
        c.call::<_, serde_json::Value>("backup.diff", json!({"id": "../x"}))
            .is_err()
    );

    fs::write(store_dir(&fx).join(&first).join("data/c1/u1.ics"), "x").unwrap();
    let checked: Vec<Checked> = c.call("backup.verify", json!({})).unwrap();
    assert_eq!(
        checked
            .iter()
            .filter(|c| c.error.is_some())
            .map(|c| &c.id)
            .collect::<Vec<_>>(),
        [&first]
    );
    assert_eq!(status(&c).damaged, [first]);
    let one: Vec<Checked> = c.call("backup.verify", json!({"id": "latest"})).unwrap();
    assert_eq!((one.len(), &one[0].error), (1, &None));
}

#[test]
fn a_sudden_loss_is_in_the_status_until_it_is_dismissed() {
    let fx = fx();
    let td = TestDaemon::start(&fx);
    let c = td.client();
    make(&c);
    for i in 0..9 {
        fx.remove(&format!("c1/u{i}.ics"));
    }
    let id = make(&c).entry.id;
    let warnings = || {
        let s: StatusView = c.call("status.get", empty()).unwrap();
        s.backup.unwrap().warnings
    };
    until("a warning", || warnings().len() == 1);
    assert!(warnings()[0].text.contains("12 tasks before, 3 now"));
    let _: serde_json::Value = c.call("backup.dismiss", json!({"id": id})).unwrap();
    until("no warning", || warnings().is_empty());
    assert!(
        c.call::<_, serde_json::Value>("backup.dismiss", json!({"id": id}))
            .is_err()
    );
}

#[test]
fn a_configured_folder_works_only_after_init() {
    let fx = fx();
    let dir = fx.vdir().with_file_name("disk");
    let mut cfg = fx.config();
    cfg.backup.dir = Some(dir.clone());
    let clock = FakeClock::new();
    let td = start(&fx, cfg, &clock, |_| {});
    let c = td.client();
    until("an error", || status(&c).brief.error.is_some());
    assert!(status(&c).brief.error.unwrap().contains("tdo backup init"));
    assert!(!dir.exists());
    let e = c
        .call::<_, serde_json::Value>("backup.create", empty())
        .unwrap_err();
    assert!(e.to_string().contains("tdo backup init"), "{e}");
    let _: serde_json::Value = c.call("backup.init", empty()).unwrap();
    // The automatic backup follows at once, the one this version still owes.
    until("a backup", || {
        Store::open_read_only(&dir).unwrap().list().unwrap().len() == 1
    });
    until("no error", || status(&c).brief.error.is_none());
    assert_eq!(status(&c).store, Some(dir));
}

#[test]
fn switched_off_only_the_commands_make_backups() {
    let fx = fx();
    let mut cfg = fx.config();
    cfg.backup.enabled = false;
    let clock = FakeClock::new();
    let td = start(&fx, cfg, &clock, |_| {});
    let c = td.client();
    clock.advance(Duration::from_secs(7200));
    td.handle().poke_backups();
    std::thread::sleep(Duration::from_millis(200));
    assert!(backups(&fx).is_empty());
    let s = status(&c);
    assert!(!s.brief.enabled && s.brief.error.is_none());
    make(&c);
    assert_eq!(reasons(&fx), [Reason::Manual]);
}

#[test]
fn an_old_failure_does_not_put_off_the_backup_before_a_new_version() {
    let fx = fx();
    let clock = FakeClock::new();
    let disk = fx.vdir().with_file_name("disk");
    let mut cfg = fx.config();
    cfg.backup.dir = Some(disk.clone());
    {
        let td = start(&fx, cfg.clone(), &clock, |_| {});
        let c = td.client();
        let _: serde_json::Value = c.call("backup.init", empty()).unwrap();
        until("a backup", || status(&c).brief.checked.is_some());
        fs::rename(&disk, disk.with_file_name("aside")).unwrap();
        clock.advance(Duration::from_secs(7200));
        td.handle().poke_backups();
        until("a failure", || status(&c).brief.error.is_some());
    }
    fs::rename(disk.with_file_name("aside"), &disk).unwrap();
    let td = start(&fx, cfg, &clock, |o| {
        o.version_for_test = Some("9.0.0".into())
    });
    let b = status(&td.client()).brief;
    let missed = b.warnings.iter().any(|w| w.text.contains("9.0.0"));
    assert!(!missed, "{:?}", b.warnings);
    let made = Store::open_read_only(&disk).unwrap().list().unwrap();
    let newest = made[0].manifest.as_ref().unwrap();
    assert_eq!(
        (newest.reason, newest.version.as_str()),
        (Reason::Upgrade, "9.0.0")
    );
}

#[test]
fn verify_reports_a_loss_that_a_crash_kept_from_being_noted() {
    let fx = fx();
    let td = TestDaemon::start(&fx);
    make(&td.client());
    drop(td);
    let state = fx.state().join("backup/state.json");
    let before = fs::read(&state).unwrap();
    for i in 0..9 {
        fx.remove(&format!("c1/u{i}.ics"));
    }
    let td = TestDaemon::start(&fx);
    make(&td.client());
    drop(td);
    fs::write(&state, before).unwrap();
    let td = TestDaemon::start(&fx);
    let c = td.client();
    assert!(status(&c).brief.warnings.is_empty());
    let _: Vec<Checked> = c.call("backup.verify", json!({})).unwrap();
    assert_eq!(status(&c).brief.warnings.len(), 1);
}
