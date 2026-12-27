//! Which store is used, and what each backup run writes, skips, warns about and removes.
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::PathBuf;

use chrono::{DateTime, Duration, TimeZone, Utc};
use twydo_core::backup::keeper::{Keeper, Outcome};
use twydo_core::backup::store::{Affected, Draft, Reason, Store};

struct Env {
    tmp: tempfile::TempDir,
}

fn t0() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 12, 1, 6, 0, 0).unwrap()
}

fn draft(reason: Reason, at: DateTime<Utc>, tasks: usize) -> Draft {
    let mut d = Draft::new(reason, at);
    d.version = "1.0.0".into();
    d.lists.insert("home".into(), tasks as u32);
    d.files
        .insert("data/home/displayname".into(), b"Home".to_vec());
    for i in 0..tasks {
        let text = format!(
            "BEGIN:VCALENDAR\r\nBEGIN:VTODO\r\nUID:{i}\r\nSUMMARY:S{i}\r\nEND:VTODO\r\nEND:VCALENDAR\r\n"
        );
        d.files
            .insert(format!("data/home/{i}.ics"), text.into_bytes());
    }
    d
}

impl Env {
    fn new() -> Env {
        let env = Env {
            tmp: tempfile::tempdir().unwrap(),
        };
        fs::create_dir_all(env.path("vdir/home")).unwrap();
        fs::create_dir_all(env.vdir_state()).unwrap();
        env
    }
    fn path(&self, rel: &str) -> PathBuf {
        fs::canonicalize(self.tmp.path()).unwrap().join(rel)
    }
    fn vdir_state(&self) -> PathBuf {
        self.path("state/vdirs/abc")
    }
    fn keeper(&self) -> Keeper {
        Keeper::open(
            &self.path("vdir"),
            &self.vdir_state(),
            &self.path("state"),
            chrono_tz::Tz::UTC,
        )
        .unwrap()
    }
    fn default(&self) -> PathBuf {
        self.path("state/backups/abc")
    }
}

fn made(o: Outcome) -> String {
    match o {
        Outcome::Made(m) => m.id,
        Outcome::Unchanged => panic!("nothing was written"),
    }
}

fn ids(dir: &std::path::Path) -> Vec<String> {
    let s = Store::open_read_only(dir).unwrap();
    s.list().unwrap().into_iter().map(|l| l.id).collect()
}

#[test]
fn the_default_store_is_made_once_and_remembered() {
    let env = Env::new();
    let k = env.keeper();
    let a = made(k.save(None, draft(Reason::Auto, t0(), 3), t0()).unwrap());
    // Another start of the program.
    let k = env.keeper();
    let b = made(k.save(None, draft(Reason::Auto, t0(), 4), t0()).unwrap());
    assert_eq!(ids(&env.default()), [b.clone(), a]);
    let r = k.record();
    assert_eq!((r.last.unwrap().id, r.count), (b, 2));
    assert_eq!(r.checked, Some(t0()));

    // Gone: nothing is written anywhere, until the user starts again.
    assert!(k.other_stores(None).is_empty());
    assert_eq!(k.other_stores(Some(&env.path("disk"))), [env.default()]);
    fs::rename(env.default(), env.path("elsewhere")).unwrap();
    let e = k
        .save(None, draft(Reason::Auto, t0(), 5), t0())
        .unwrap_err();
    assert!(e.to_string().contains("not the expected one"), "{e}");
    assert!(!env.default().exists());
    k.init(None).unwrap();
    k.save(None, draft(Reason::Auto, t0(), 5), t0()).unwrap();
    assert_eq!(ids(&env.default()).len(), 1);
}

#[test]
fn an_unknown_store_in_the_default_place_is_left_alone() {
    let env = Env::new();
    env.keeper()
        .save(None, draft(Reason::Auto, t0(), 3), t0())
        .unwrap();
    let old = ids(&env.default());
    fs::remove_dir_all(env.vdir_state()).unwrap();
    fs::create_dir_all(env.vdir_state()).unwrap();
    let k = env.keeper();
    made(k.save(None, draft(Reason::Auto, t0(), 9), t0()).unwrap());
    assert_eq!(ids(&env.default()), old);
    let own = k.store_dir(None).unwrap();
    assert_eq!(ids(&own).len(), 1);
    assert!(
        own.file_name()
            .unwrap()
            .to_str()
            .unwrap()
            .starts_with("abc-")
    );
    assert_eq!(k.other_stores(None), [env.default()]);
}

#[test]
fn a_configured_folder_needs_init_and_must_not_hold_live_data() {
    let env = Env::new();
    let k = env.keeper();
    let dir = env.path("disk/twydo");
    fs::create_dir_all(env.path("disk")).unwrap();
    let e = k
        .save(Some(&dir), draft(Reason::Auto, t0(), 3), t0())
        .unwrap_err();
    assert!(e.to_string().contains("tdo backup init"), "{e}");
    assert!(!dir.exists());
    k.init(Some(&dir)).unwrap();
    k.save(Some(&dir), draft(Reason::Auto, t0(), 3), t0())
        .unwrap();
    assert!(k.other_stores(Some(&dir)).is_empty());
    // Already set up, with backups in it.
    assert!(k.init(Some(&dir)).is_err());
    // The disk is not mounted, or another one is.
    fs::rename(&dir, env.path("disk/x")).unwrap();
    assert!(
        k.save(Some(&dir), draft(Reason::Auto, t0(), 4), t0())
            .is_err()
    );
    Store::create(&dir).unwrap();
    assert!(
        k.save(Some(&dir), draft(Reason::Auto, t0(), 4), t0())
            .is_err()
    );
    assert!(ids(&dir).is_empty());

    std::os::unix::fs::symlink(env.path("vdir"), env.path("link")).unwrap();
    for bad in [
        "vdir/backups",
        "vdir/home",
        "state/vdirs/b",
        "link/b",
        ".",
        "disk/x/inner",
    ] {
        assert!(k.init(Some(&env.path(bad))).is_err(), "{bad}");
    }
    assert!(!env.path("vdir/backups").exists());
}

#[test]
fn an_unchanged_hour_writes_nothing_unless_the_last_copy_is_damaged() {
    let env = Env::new();
    let k = env.keeper();
    let later = t0() + Duration::hours(1);
    let a = made(k.save(None, draft(Reason::Auto, t0(), 3), t0()).unwrap());
    let r = k.save(None, draft(Reason::Auto, later, 3), later).unwrap();
    assert!(matches!(r, Outcome::Unchanged));
    assert_eq!(k.record().checked, Some(later));
    // Every other reason writes its own copy.
    let m = made(
        k.save(None, draft(Reason::Manual, later, 3), later)
            .unwrap(),
    );
    fs::write(env.default().join(&m).join("data/home/0.ics"), "x").unwrap();
    let c = made(k.save(None, draft(Reason::Auto, later, 3), later).unwrap());
    assert_eq!(k.record().damaged, BTreeSet::from([m.clone()]));
    assert_eq!(ids(&env.default()), [c, m.clone(), a]);
    // Removed by hand: no longer reported.
    fs::remove_dir_all(env.default().join(&m)).unwrap();
    k.save(None, draft(Reason::Auto, later, 3), later).unwrap();
    assert!(k.record().damaged.is_empty());
}

#[test]
fn an_ended_doubt_is_a_change() {
    let env = Env::new();
    let k = env.keeper();
    let mut d = draft(Reason::Auto, t0(), 3);
    d.incomplete = vec![Affected {
        path: "home/1.ics".into(),
        why: "x".into(),
    }];
    let first = made(k.save(None, d, t0()).unwrap());
    assert!(k.record().complete.is_none());
    assert_eq!(k.record().last.unwrap().id, first);
    let b = made(k.save(None, draft(Reason::Auto, t0(), 3), t0()).unwrap());
    assert_eq!(k.record().complete.unwrap().id, b);
}

#[test]
fn a_sudden_loss_warns_once_and_keeps_the_copy_from_before() {
    let env = Env::new();
    let k = env.keeper();
    let full = made(k.save(None, draft(Reason::Auto, t0(), 20), t0()).unwrap());
    let next = t0() + Duration::hours(1);
    let small = made(k.save(None, draft(Reason::Auto, next, 5), next).unwrap());
    let w = k.record().warnings;
    assert_eq!(w.len(), 1);
    assert_eq!((&w[0].id, w[0].protects.as_ref()), (&small, Some(&full)));
    assert!(
        w[0].text.contains("20 tasks before, 5 now"),
        "{}",
        w[0].text
    );

    // Rotation would remove it otherwise.
    let mut now = next;
    let hours = |k: &Keeper, now: &mut DateTime<Utc>, from: usize, n: usize| {
        for i in 0..n {
            *now += Duration::hours(12);
            k.save(None, draft(Reason::Auto, *now, from + i % 2), *now)
                .unwrap();
        }
    };
    hours(&k, &mut now, 5, 90);
    assert_eq!(k.record().warnings.len(), 1);
    assert!(ids(&env.default()).contains(&full));
    assert!(k.dismiss("nothing").is_err());
    k.dismiss(&small).unwrap();
    assert!(k.record().warnings.is_empty());
    hours(&k, &mut now, 5, 2);
    // Nothing keeps it any more: its month has newer ones.
    let left = ids(&env.default());
    assert!(!left.contains(&full), "still protected");
}

#[test]
fn a_vdir_without_lists_after_a_full_one_is_no_backup() {
    let env = Env::new();
    let k = env.keeper();
    k.save(None, draft(Reason::Auto, t0(), 3), t0()).unwrap();
    let mut d = Draft::new(Reason::Auto, t0());
    d.lists = BTreeMap::new();
    assert!(k.save(None, d, t0()).is_err());
    assert_eq!(ids(&env.default()).len(), 1);
}

#[test]
fn checks_are_due_hourly_and_failures_are_tried_again_ever_later() {
    let env = Env::new();
    let k = env.keeper();
    assert!(k.due(None, t0()));
    k.save(None, draft(Reason::Auto, t0(), 3), t0()).unwrap();
    assert!(!k.due(None, t0() + Duration::minutes(59)));
    assert!(k.due(None, t0() + Duration::hours(1)));
    // A clock set back must not stop the checks.
    assert!(k.due(None, t0() - Duration::days(1)));

    let mut now = t0() + Duration::hours(1);
    for minutes in [5, 10, 20, 40, 60, 60] {
        k.failed(None, "disk full", now).unwrap();
        assert!(!k.due(
            None,
            now + Duration::minutes(minutes) - Duration::seconds(1)
        ));
        now += Duration::minutes(minutes);
        assert!(k.due(None, now));
    }
    let f = env.keeper().record().failure.unwrap();
    assert_eq!(
        (f.since, f.message.as_str()),
        (t0() + Duration::hours(1), "disk full")
    );
    k.save(None, draft(Reason::Auto, now, 3), now).unwrap();
    assert!(k.record().failure.is_none());
}

#[test]
fn each_version_makes_one_upgrade_backup() {
    let env = Env::new();
    let k = env.keeper();
    assert!(k.upgrade_wanted("1.0.0"));
    k.save(None, draft(Reason::Upgrade, t0(), 3), t0()).unwrap();
    assert!(!k.upgrade_wanted("1.0.0"));
    assert!(env.keeper().upgrade_wanted("1.1.0"));
}

#[test]
fn an_unreadable_record_is_an_error_not_a_fresh_start() {
    let env = Env::new();
    env.keeper()
        .save(None, draft(Reason::Auto, t0(), 3), t0())
        .unwrap();
    fs::write(env.vdir_state().join("backup/state.json"), "{").unwrap();
    let r = Keeper::open(
        &env.path("vdir"),
        &env.vdir_state(),
        &env.path("state"),
        chrono_tz::Tz::UTC,
    );
    assert!(r.is_err());
}

#[test]
fn a_loss_is_still_reported_and_protected_after_a_crash_right_after_publishing() {
    let env = Env::new();
    let k = env.keeper();
    let full = made(k.save(None, draft(Reason::Auto, t0(), 20), t0()).unwrap());
    let state = env.vdir_state().join("backup/state.json");
    let before = fs::read(&state).unwrap();
    let next = t0() + Duration::hours(1);
    let small = made(k.save(None, draft(Reason::Auto, next, 5), next).unwrap());
    // The state was never written.
    fs::write(&state, before).unwrap();
    let k = env.keeper();
    k.save(None, draft(Reason::Auto, next, 5), next).unwrap();
    let r = k.record();
    assert_eq!(r.warnings.len(), 1);
    assert_eq!(
        (&r.warnings[0].id, r.warnings[0].protects.as_ref()),
        (&small, Some(&full))
    );
    assert_eq!(r.last.unwrap().id, small);
    // Dismissed is not the same as unknown.
    k.dismiss(&small).unwrap();
    k.save(None, draft(Reason::Auto, next, 5), next).unwrap();
    assert!(env.keeper().record().warnings.is_empty());
}

#[test]
fn a_store_is_never_made_inside_the_tasks_or_another_store() {
    let env = Env::new();
    fs::create_dir_all(env.path("other")).unwrap();
    Store::create(&env.path("other/store")).unwrap();
    for target in ["vdir", "other/store"] {
        let link = env.path("state/backups");
        std::os::unix::fs::symlink(env.path(target), &link).unwrap();
        let before = fs::read_dir(env.path(target)).unwrap().count();
        assert!(
            env.keeper()
                .save(None, draft(Reason::Auto, t0(), 3), t0())
                .is_err(),
            "{target}"
        );
        assert!(env.keeper().init(None).is_err(), "{target}");
        assert_eq!(fs::read_dir(env.path(target)).unwrap().count(), before);
        fs::remove_file(link).unwrap();
    }
}

#[test]
fn a_backup_counts_as_checked_from_when_the_tasks_were_read() {
    let env = Env::new();
    let k = env.keeper();
    let late = t0() + Duration::hours(5);
    k.save(None, draft(Reason::Upgrade, t0(), 3), late).unwrap();
    assert_eq!(k.record().checked, Some(t0()));
}

#[test]
fn a_failure_shows_even_when_it_cannot_be_written_down() {
    use std::os::unix::fs::PermissionsExt;
    let env = Env::new();
    let k = env.keeper();
    k.save(None, draft(Reason::Auto, t0(), 3), t0()).unwrap();
    let dir = env.vdir_state().join("backup");
    let mode = |m| fs::set_permissions(&dir, fs::Permissions::from_mode(m)).unwrap();
    mode(0o500);
    if fs::write(dir.join("probe"), "").is_ok() {
        return; // root writes everywhere
    }
    let later = t0() + Duration::hours(1);
    let written = k.failed(None, "disk full", later);
    mode(0o700);
    assert!(written.is_err());
    assert_eq!(k.record().failure.unwrap().message, "disk full");
    assert!(!k.due(None, later));
}

#[test]
fn a_newest_backup_without_a_readable_manifest_is_replaced() {
    let env = Env::new();
    let k = env.keeper();
    k.save(None, draft(Reason::Auto, t0(), 3), t0()).unwrap();
    let next = t0() + Duration::hours(1);
    let b = made(k.save(None, draft(Reason::Manual, next, 3), next).unwrap());
    fs::remove_file(env.default().join(&b).join("SHA256SUMS")).unwrap();
    let later = next + Duration::hours(1);
    made(k.save(None, draft(Reason::Auto, later, 3), later).unwrap());
}

#[test]
fn the_last_complete_backup_is_one_that_is_there_and_intact() {
    let env = Env::new();
    let k = env.keeper();
    let a = made(k.save(None, draft(Reason::Auto, t0(), 3), t0()).unwrap());
    let b = made(k.save(None, draft(Reason::Auto, t0(), 4), t0()).unwrap());
    assert_eq!(k.record().complete.unwrap().id, b);
    fs::write(env.default().join(&b).join("data/home/0.ics"), "x").unwrap();
    let mut c = draft(Reason::Auto, t0(), 4);
    c.incomplete = vec![Affected {
        path: "home/1.ics".into(),
        why: "x".into(),
    }];
    let c = made(k.save(None, c, t0()).unwrap());
    let r = k.record();
    assert_eq!((r.complete.unwrap().id, r.last.unwrap().id), (a, c));
}

/// Publishes like the keeper, and stops before anything is written down.
fn crash_after(env: &Env, save: impl FnOnce(&Keeper)) {
    let state = env.vdir_state().join("backup/state.json");
    let before = fs::read(&state).unwrap();
    save(&env.keeper());
    fs::write(&state, before).unwrap();
}

#[test]
fn a_deleted_newest_backup_does_not_hide_the_next_loss_after_a_crash() {
    let env = Env::new();
    let k = env.keeper();
    let full = made(k.save(None, draft(Reason::Auto, t0(), 20), t0()).unwrap());
    let copy = made(k.save(None, draft(Reason::Manual, t0(), 20), t0()).unwrap());
    fs::remove_dir_all(env.default().join(copy)).unwrap();
    let next = t0() + Duration::hours(1);
    crash_after(&env, |k| {
        made(k.save(None, draft(Reason::Auto, next, 5), next).unwrap());
    });
    let k = env.keeper();
    k.save(None, draft(Reason::Auto, next, 5), next).unwrap();
    let r = k.record();
    assert_eq!(r.warnings.len(), 1);
    assert_eq!(r.warnings[0].protects.as_ref(), Some(&full));
}

#[test]
fn a_file_that_cannot_be_read_for_a_moment_loses_neither_warning_nor_protection() {
    use std::os::unix::fs::PermissionsExt;
    let env = Env::new();
    let k = env.keeper();
    let full = made(k.save(None, draft(Reason::Auto, t0(), 20), t0()).unwrap());
    let file = env.default().join(&full).join("data/home/0.ics");
    let mode = |m| fs::set_permissions(&file, fs::Permissions::from_mode(m)).unwrap();
    let next = t0() + Duration::hours(1);
    mode(0o000);
    if fs::read(&file).is_ok() {
        return; // root reads everything
    }
    // The only one to compare with: no backup that would pass for a healthy one.
    assert!(k.save(None, draft(Reason::Auto, next, 5), next).is_err());
    assert!(k.record().damaged.is_empty());
    mode(0o600);
    crash_after(&env, |k| {
        made(k.save(None, draft(Reason::Auto, next, 5), next).unwrap());
    });
    mode(0o000);
    let k = env.keeper();
    k.save(None, draft(Reason::Auto, next, 5), next).unwrap();
    mode(0o600);
    assert_eq!(k.record().warnings[0].protects.as_ref(), Some(&full));
}

#[test]
fn what_one_store_says_never_counts_for_another() {
    let env = Env::new();
    let k = env.keeper();
    let (a, b) = (env.path("a"), env.path("b"));
    for d in [&a, &b] {
        k.init(Some(d)).unwrap();
        k.save(Some(d), draft(Reason::Auto, t0(), 3), t0()).unwrap();
    }
    let now = t0() + Duration::days(7);
    k.save(Some(&a), draft(Reason::Auto, now, 3), now).unwrap();
    assert!(!k.due(Some(&a), now));
    assert!(k.due(Some(&b), now));
    // Looking through the other one is no check of the tasks.
    k.summarize(&k.store(Some(&b)).unwrap()).unwrap();
    assert!(k.due(Some(&b), now));
}

#[test]
fn backups_go_on_while_the_record_of_them_cannot_be_written() {
    use std::os::unix::fs::PermissionsExt;
    let env = Env::new();
    let k = env.keeper();
    let disk = env.path("disk");
    k.init(Some(&disk)).unwrap();
    let dir = env.vdir_state().join("backup");
    let mode = |m| fs::set_permissions(&dir, fs::Permissions::from_mode(m)).unwrap();
    mode(0o500);
    if fs::write(dir.join("probe"), "").is_ok() {
        return; // root writes everywhere
    }
    let one = k.save(Some(&disk), draft(Reason::Auto, t0(), 3), t0());
    let two = k.save(Some(&disk), draft(Reason::Auto, t0(), 4), t0());
    let failure = k.record().failure;
    mode(0o700);
    made(one.unwrap());
    made(two.unwrap());
    assert_eq!(ids(&disk).len(), 2);
    assert!(failure.is_some(), "but it shows");
}

#[test]
fn a_name_no_backup_can_hold_makes_the_draft_unusable() {
    let env = Env::new();
    let mut d = draft(Reason::Upgrade, t0(), 1);
    d.files.insert("data/home/a\\b.ics".into(), b"x".to_vec());
    let e = env.keeper().save(None, d, t0()).unwrap_err();
    assert!(twydo_core::backup::keeper::is_unusable(&e), "{e}");
}

#[test]
fn a_missed_upgrade_is_known_even_when_it_cannot_be_written_down() {
    let env = Env::new();
    let k = env.keeper();
    fs::write(env.vdir_state().join("backup"), "in the way").unwrap();
    assert!(k.missed_upgrade("2.0.0", "locked", t0()).is_err());
    assert_eq!(k.record().warnings.len(), 1);
    fs::remove_file(env.vdir_state().join("backup")).unwrap();
    k.save(None, draft(Reason::Auto, t0(), 3), t0()).unwrap();
    let k = env.keeper();
    assert!(!k.upgrade_wanted("2.0.0"));
    assert_eq!(k.record().warnings.len(), 1);
    // Said too late: the backup was made after all.
    k.save(None, draft(Reason::Upgrade, t0(), 4), t0()).unwrap();
    k.missed_upgrade("1.0.0", "slow", t0()).unwrap();
    assert_eq!(k.record().warnings.len(), 1);
}

#[test]
fn an_interrupted_init_can_be_done_again() {
    let env = Env::new();
    let disk = env.path("disk");
    fs::create_dir(&disk).unwrap();
    fs::write(disk.join(".lock"), "").unwrap();
    env.keeper().init(Some(&disk)).unwrap();
    // Everything is there before the folder becomes a store.
    let state = fs::read_to_string(env.vdir_state().join("backup/state.json")).unwrap();
    let id = Store::open_read_only(&disk).unwrap().id().to_string();
    assert!(state.contains(&id));
    let other = env.path("other");
    fs::create_dir(&other).unwrap();
    fs::write(other.join("mine.txt"), "x").unwrap();
    assert!(env.keeper().init(Some(&other)).is_err());
}

#[test]
fn an_unreadable_newer_backup_is_waited_for_once_and_not_skipped_silently() {
    use std::os::unix::fs::PermissionsExt;
    for part in ["SHA256SUMS", "data/home/0.ics"] {
        let env = Env::new();
        let k = env.keeper();
        k.save(None, draft(Reason::Auto, t0(), 5), t0()).unwrap();
        let next = t0() + Duration::hours(1);
        let full = made(k.save(None, draft(Reason::Auto, next, 20), next).unwrap());
        let file = env.default().join(&full).join(part);
        let mode = |m| fs::set_permissions(&file, fs::Permissions::from_mode(m)).unwrap();
        mode(0o000);
        if fs::read(&file).is_ok() {
            return; // root reads everything
        }
        let last = next + Duration::hours(1);
        let e = k.save(None, draft(Reason::Auto, last, 6), last);
        assert!(e.is_err(), "{part}");
        // A bad disk must not stop backups for good, also not those made by hand.
        made(k.save(None, draft(Reason::Auto, last, 6), last).unwrap());
        mode(0o600);
    }
}

#[test]
fn a_failure_in_one_folder_does_not_put_off_another() {
    let env = Env::new();
    let k = env.keeper();
    k.save(None, draft(Reason::Auto, t0(), 3), t0()).unwrap();
    let now = t0() + Duration::days(7);
    let gone = env.path("gone");
    k.failed(Some(&gone), "not there", now).unwrap();
    assert!(!k.due(Some(&gone), now));
    assert!(k.due(None, now));
    assert!(k.current(None).failure.is_none());
}

#[test]
fn a_loss_found_twice_at_once_is_reported_once() {
    let env = Env::new();
    let k = env.keeper();
    k.save(None, draft(Reason::Auto, t0(), 20), t0()).unwrap();
    let next = t0() + Duration::hours(1);
    crash_after(&env, |k| {
        made(k.save(None, draft(Reason::Auto, next, 5), next).unwrap());
    });
    let k = env.keeper();
    let store = k.store(None).unwrap();
    let lock = fs::File::open(store.path().join(".lock")).unwrap();
    lock.lock().unwrap();
    std::thread::scope(|s| {
        for _ in 0..2 {
            s.spawn(|| k.replay(&store).unwrap());
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
        lock.unlock().unwrap();
    });
    assert_eq!(k.record().warnings.len(), 1);
}

#[test]
fn a_folder_left_with_half_a_store_file_can_be_set_up() {
    let env = Env::new();
    let disk = env.path("disk");
    fs::create_dir(&disk).unwrap();
    fs::write(disk.join(".lock"), "").unwrap();
    fs::write(disk.join(".store.json.new"), "{\"for").unwrap();
    env.keeper().init(Some(&disk)).unwrap();
    assert!(Store::open_read_only(&disk).is_ok());
    assert!(!disk.join(".store.json.new").exists());
}

#[test]
fn a_name_the_backup_disk_does_not_take_makes_the_draft_unusable() {
    let env = Env::new();
    let mut d = draft(Reason::Upgrade, t0(), 1);
    let name = format!("data/home/{}.ics", "x".repeat(300));
    d.files.insert(name, b"x".to_vec());
    let e = env.keeper().save(None, d, t0()).unwrap_err();
    // Or it would hold up every later backup.
    assert!(twydo_core::backup::keeper::is_unusable(&e), "{e}");
}

#[test]
fn a_backup_in_use_outlives_the_one_made_meanwhile() {
    let env = Env::new();
    let k = env.keeper();
    let mut all = vec![];
    for h in 0..3 {
        let at = t0() + Duration::hours(h);
        let d = draft(Reason::Auto, at, 20 - h as usize);
        all.push(made(k.save(None, d, at).unwrap()));
    }
    let now = t0() + Duration::days(4);
    let mut d = draft(Reason::BeforeRestore, now, 18);
    d.keeps = Some(all[1].clone());
    made(k.save(None, d, now).unwrap());
    let left = ids(&env.default());
    assert!(left.contains(&all[1]), "{left:?}");
    assert!(!left.contains(&all[0]), "the others go as always");
}
