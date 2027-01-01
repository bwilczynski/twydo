//! What a backup holds and what it admits it cannot vouch for: crashes halfway through an
//! operation, abandoned entries, edits still queued.
mod common;

use std::fs;
use std::os::unix::fs::PermissionsExt;

use chrono::{DateTime, Duration, TimeZone, Utc};
use common::own::OwnEnv;
use twydo_core::backup::capture::{capture, check_mounted, settle, unclear};
use twydo_core::backup::store::{Draft, Reason, Store};
use twydo_core::conflicts::{ConflictStore, Side};
use twydo_core::store::journal::{Entry, FORMAT, Journal, Stage, Write, new_op_id};

fn now() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 12, 27, 6, 0, 0).unwrap()
}

fn ics(uid: &str, title: &str) -> String {
    format!(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Twydo//Test//EN\r\nBEGIN:VTODO\r\nUID:{uid}\r\n\
         DTSTAMP:20261201T080000Z\r\nCREATED:20261201T080000Z\r\nSUMMARY:{title}\r\nEND:VTODO\r\nEND:VCALENDAR\r\n"
    )
}

fn env() -> OwnEnv {
    OwnEnv::from_files(&[
        ("home", "a", &ics("a", "Synthetic A")),
        ("home", "b", &ics("b", "Synthetic B")),
        ("home", "c", &ics("c", "Synthetic C")),
        ("work", "d", &ics("d", "Synthetic D")),
    ])
}

/// An operation that retitles A and B.
fn retitle(env: &OwnEnv) -> Entry {
    let write = |uid: &str| Write {
        path: format!("home/{uid}.ics"),
        before: Some(env.file(&format!("home/{uid}.ics"))),
        after: Some(ics(uid, "Changed")),
    };
    Entry {
        bulk: None,
        cut: false,
        notices: Vec::new(),
        format: FORMAT,
        id: new_op_id(now()),
        created: now(),
        kind: "edit".into(),
        uids: vec!["a".into(), "b".into()],
        stage: Stage::Prepared,
        inverse_of: None,
        synced: None,
        writes: vec![write("a"), write("b")],
        holds: Vec::new(),
        family: None,
        families: Vec::new(),
        from_queue: None,
        request: None,
        storage: env.cfg.storage.format,
    }
}

/// What the daemon does for an ordinary backup: recover, then capture, under one lock.
fn backup(env: &OwnEnv) -> Draft {
    let writer = twydo_core::store::Writer::open(&env.cfg).unwrap();
    let locked = writer.lock_waiting().unwrap();
    locked.recover().unwrap();
    capture(&locked, Reason::Auto, now()).unwrap()
}

fn affected(d: &Draft) -> Vec<&str> {
    d.incomplete.iter().map(|a| a.path.as_str()).collect()
}

fn publishes(env: &OwnEnv, d: &Draft) {
    let dir = env.vdir.with_file_name("store");
    let store = Store::create(&dir).unwrap();
    let m = store.publish(d).unwrap();
    assert_eq!(store.read(&m.id).unwrap().files, d.files);
}

#[test]
fn every_list_and_file_is_copied_byte_for_byte() {
    let env = env();
    fs::write(env.vdir.join("home/displayname"), "Home").unwrap();
    fs::write(env.vdir.join("home/broken.ics"), [0xff, 0x00, b'x']).unwrap();
    fs::write(env.vdir.join("home/.a.ics.tdo-tmp"), "half").unwrap();
    fs::create_dir(env.vdir.join("empty")).unwrap();
    let d = backup(&env);
    assert_eq!(d.files["data/home/broken.ics"], [0xff, 0x00, b'x']);
    assert_eq!(d.files["data/home/displayname"], b"Home");
    assert_eq!(
        d.files["data/work/d.ics"],
        ics("d", "Synthetic D").as_bytes()
    );
    assert_eq!(d.files.len(), 6);
    let lists: Vec<_> = d.lists.iter().map(|(c, n)| (c.as_str(), *n)).collect();
    assert_eq!(lists, [("empty", 0), ("home", 4), ("work", 1)]);
    assert!(d.incomplete.is_empty());
    publishes(&env, &d);
}

#[test]
fn an_unreadable_file_fails_the_backup() {
    let env = env();
    let f = env.vdir.join("home/a.ics");
    fs::set_permissions(&f, fs::Permissions::from_mode(0o000)).unwrap();
    if fs::read(&f).is_ok() {
        return; // root reads everything
    }
    let writer = twydo_core::store::Writer::open(&env.cfg).unwrap();
    let locked = writer.lock_waiting().unwrap();
    let err = capture(&locked, Reason::Auto, now()).unwrap_err();
    assert!(err.to_string().contains("a.ics"), "{err}");
}

#[test]
fn a_vdir_that_lost_all_its_lists_looks_unmounted() {
    let env = env();
    let before = backup(&env);
    for list in ["home", "work"] {
        fs::remove_dir_all(env.vdir.join(list)).unwrap();
    }
    let after = backup(&env);
    assert!(check_mounted(&after, 2).is_err());
    assert!(check_mounted(&after, 0).is_ok());
    assert!(check_mounted(&before, 2).is_ok());
}

#[test]
fn an_operation_cut_short_by_a_crash_is_finished_before_the_backup() {
    let env = env();
    env.crash_during(&retitle(&env), 1, now());
    let d = backup(&env);
    assert_eq!(d.files["data/home/a.ics"], ics("a", "Changed").as_bytes());
    assert_eq!(d.files["data/home/b.ics"], ics("b", "Changed").as_bytes());
    assert!(d.incomplete.is_empty());
}

#[test]
fn an_upgrade_backup_keeps_the_files_as_they_were_and_the_operation_as_evidence() {
    let env = env();
    let id = env.crash_during(&retitle(&env), 1, now());
    let writer = twydo_core::store::Writer::open(&env.cfg).unwrap();
    let locked = writer.lock_waiting().unwrap();
    let d = capture(&locked, Reason::Upgrade, now()).unwrap();
    assert_eq!(
        d.files["data/home/b.ics"],
        ics("b", "Synthetic B").as_bytes()
    );
    assert_eq!(affected(&d), ["home/a.ics", "home/b.ics"]);
    assert!(d.files.contains_key(&format!("evidence/journal/{id}.json")));
    publishes(&env, &d);
}

/// A crash after the first write, then another program changes the second file.
fn stuck(env: &OwnEnv) -> String {
    let id = env.crash_during(&retitle(env), 1, now());
    fs::write(env.vdir.join("home/b.ics"), ics("b", "Elsewhere")).unwrap();
    id
}

#[test]
fn a_stuck_operation_marks_its_files_and_only_those() {
    let env = env();
    let id = stuck(&env);
    let d = backup(&env);
    assert_eq!(affected(&d), ["home/a.ics", "home/b.ics"]);
    assert!(d.files.contains_key(&format!("evidence/journal/{id}.json")));
}

fn abandoned(env: &OwnEnv) -> String {
    let id = stuck(env);
    let writer = twydo_core::store::Writer::open(&env.cfg).unwrap();
    writer.lock_waiting().unwrap().abandon(&id).unwrap();
    id
}

#[test]
fn an_abandoned_half_operation_stays_marked_until_the_user_settles_it() {
    let env = env();
    let id = abandoned(&env);
    assert_eq!(affected(&backup(&env)), ["home/a.ics", "home/b.ics"]);
    // A later edit leaves a file that holds neither version of the operation.
    fs::write(env.vdir.join("home/a.ics"), ics("a", "Later")).unwrap();
    assert_eq!(affected(&backup(&env)), ["home/a.ics", "home/b.ics"]);
    assert_eq!(
        unclear(&env.vdir, &env.state).unwrap(),
        std::slice::from_ref(&id)
    );
    settle(&env.vdir, &env.state, &id).unwrap();
    assert!(affected(&backup(&env)).is_empty());
    assert!(unclear(&env.vdir, &env.state).unwrap().is_empty());
}

#[test]
fn only_an_unclear_operation_can_be_settled() {
    let env = env();
    assert!(settle(&env.vdir, &env.state, "20261227T060000Z-00000000").is_err());
}

#[test]
fn an_abandoned_operation_settles_itself_once_its_files_are_whole_and_stays_settled() {
    for title in ["Changed", "Synthetic"] {
        let env = env();
        abandoned(&env);
        let text = |uid: &str| match title {
            "Changed" => ics(uid, "Changed"),
            _ => ics(uid, &format!("Synthetic {}", uid.to_uppercase())),
        };
        for uid in ["a", "b"] {
            fs::write(env.vdir.join(format!("home/{uid}.ics")), text(uid)).unwrap();
        }
        assert!(affected(&backup(&env)).is_empty(), "{title}");
        fs::write(env.vdir.join("home/a.ics"), ics("a", "Later")).unwrap();
        assert!(affected(&backup(&env)).is_empty(), "{title}");
    }
}

#[test]
fn a_parked_operation_is_marked_until_its_conflicts_are_resolved() {
    let env = env();
    let id = stuck(&env);
    // What a sync does with a stuck entry.
    let conflicts = ConflictStore::open(&env.state).unwrap();
    let c = conflicts
        .record_for(
            twydo_core::conflicts::NewConflict {
                uid: "b".into(),
                collection: "home".into(),
                path: "home/b.ics".into(),
                kind: twydo_core::conflicts::ConflictKind::Journal,
                held: false,
                vdir_holds: Side::Remote,
                local: Some(ics("b", "Changed")),
                remote: Some(ics("b", "Elsewhere")),
            },
            now(),
            &id,
        )
        .unwrap();
    Journal::open(&env.state)
        .unwrap()
        .set_stage(&id, Stage::Abandoned)
        .unwrap();
    let d = backup(&env);
    assert_eq!(affected(&d), ["home/a.ics", "home/b.ics"]);
    for f in ["json", "local.ics", "remote.ics"] {
        let name = format!("evidence/conflicts/{}.{f}", c.id);
        assert!(d.files.contains_key(&name), "{name}");
    }
    conflicts
        .mark_resolved(&c.id, now() + Duration::seconds(1))
        .unwrap();
    assert!(affected(&backup(&env)).is_empty());
}

#[test]
fn an_edit_queued_behind_a_stuck_operation_is_kept_as_evidence() {
    let env = env();
    stuck(&env);
    let writer = twydo_core::store::Writer::open(&env.cfg).unwrap();
    let ctx = twydo_core::store::Ctx {
        now: now(),
        request: None,
        config: &env.cfg,
    };
    let op = twydo_core::edit::Op::Delete { uid: "d".into() };
    let prepared = writer.plan(&env.snap(), &op, now()).unwrap();
    let kind = twydo_core::store::queue::Kind::Op { op, prepared };
    writer
        .enqueue(kind, "delete", "test", twydo_core::store::Fence::Now, &ctx)
        .unwrap();
    let d = backup(&env);
    assert_eq!(affected(&d), ["home/a.ics", "home/b.ics", "work/d.ics"]);
    assert_eq!(
        d.files
            .keys()
            .filter(|n| n.starts_with("evidence/queue/"))
            .count(),
        1
    );
}

#[test]
fn a_journal_file_that_cannot_be_read_puts_every_task_in_doubt() {
    let env = env();
    fs::create_dir_all(env.state.join("journal")).unwrap();
    fs::write(
        env.state.join("journal/20261227T060000Z-0000000a.json"),
        "{",
    )
    .unwrap();
    let writer = twydo_core::store::Writer::open(&env.cfg).unwrap();
    let locked = writer.lock_waiting().unwrap();
    let d = capture(&locked, Reason::Auto, now()).unwrap();
    assert_eq!(affected(&d), ["*"]);
}

#[test]
fn a_list_removal_cut_short_puts_the_list_in_doubt() {
    use twydo_core::retired;
    let env = env();
    let p = retired::preview(&env.cfg, "home").unwrap();
    let b = retired::forget(&env.cfg, &p, now()).unwrap();
    // As a crash halfway leaves it: some files are gone, the record says unfinished.
    let record = find(&env.state, &b.id).join("backup.json");
    let text = fs::read_to_string(&record).unwrap();
    assert!(text.contains("\"retired\": true"), "{text}");
    fs::write(
        &record,
        text.replace("\"retired\": true", "\"retired\": false"),
    )
    .unwrap();
    fs::create_dir(env.vdir.join("home")).unwrap();
    fs::write(env.vdir.join("home/a.ics"), ics("a", "Synthetic A")).unwrap();
    let writer = twydo_core::store::Writer::open(&env.cfg).unwrap();
    let d = capture(&writer.lock_waiting().unwrap(), Reason::Upgrade, now()).unwrap();
    assert_eq!(affected(&d), ["home/*"]);
}

/// The folder called `name` below `root`.
fn find(root: &std::path::Path, name: &str) -> std::path::PathBuf {
    let mut todo = vec![root.to_path_buf()];
    while let Some(d) = todo.pop() {
        for e in fs::read_dir(&d).unwrap() {
            let p = e.unwrap().path();
            if p.file_name().unwrap() == name {
                return p;
            }
            if p.is_dir() {
                todo.push(p);
            }
        }
    }
    panic!("no {name}");
}

#[test]
fn records_that_cannot_be_read_put_every_task_in_doubt_and_stop_no_backup() {
    let env = env();
    // Recovery refuses such a record; the backup goes on without it.
    let read = |env: &OwnEnv| {
        let writer = twydo_core::store::Writer::open(&env.cfg).unwrap();
        capture(&writer.lock_waiting().unwrap(), Reason::Auto, now()).unwrap()
    };
    fs::create_dir_all(env.state.join("lists/op1")).unwrap();
    fs::write(env.state.join("lists/active"), "op1").unwrap();
    let d = read(&env);
    assert_eq!(affected(&d), ["*"]);
    fs::remove_dir_all(env.state.join("lists")).unwrap();
    fs::create_dir_all(env.state.join("conflicts/c1")).unwrap();
    fs::write(env.state.join("conflicts/c1/conflict.json"), "{").unwrap();
    let d = read(&env);
    assert_eq!(affected(&d), ["*"]);
    assert!(d.incomplete[0].why.contains("c1"), "{:?}", d.incomplete);
}

#[test]
fn a_newer_conflict_in_place_of_the_operations_own_settles_nothing() {
    use twydo_core::conflicts::{ConflictKind, NewConflict};
    let env = env();
    let id = abandoned(&env);
    let store = ConflictStore::open_as(&env.state, env.cfg.storage.format).unwrap();
    let new = |kind| NewConflict {
        uid: "b".into(),
        collection: "home".into(),
        path: "home/b.ics".into(),
        kind,
        held: false,
        vdir_holds: Side::Local,
        local: Some(ics("b", "Mine")),
        remote: Some(ics("b", "Theirs")),
    };
    store
        .record_for(new(ConflictKind::Journal), now(), &id)
        .unwrap();
    let c = store.record(new(ConflictKind::BothChanged), now()).unwrap();
    assert!(affected(&backup(&env)).contains(&"home/a.ics"));
    store.mark_resolved(&c.id, now()).unwrap();
    assert!(affected(&backup(&env)).is_empty());
}

#[test]
fn an_abandoned_operation_with_a_path_outside_the_tasks_reads_nothing_there() {
    let env = env();
    let mut e = retitle(&env);
    let fifo = env.vdir.with_file_name("fifo");
    let c = std::ffi::CString::new(fifo.to_str().unwrap()).unwrap();
    // SAFETY: a NUL-terminated path.
    assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
    e.writes[0].path = "../fifo".into();
    e.stage = Stage::Abandoned;
    Journal::open(&env.state).unwrap().prepare(&e).unwrap();
    Journal::open(&env.state)
        .unwrap()
        .set_stage(&e.id, Stage::Abandoned)
        .unwrap();
    // Would wait for ever for a writer.
    assert!(affected(&backup(&env)).contains(&"home/b.ics"));
}

#[test]
fn an_unreadable_conflict_settles_no_operation_for_good() {
    use twydo_core::conflicts::{ConflictKind, NewConflict};
    let env = env();
    let id = abandoned(&env);
    let store = ConflictStore::open_as(&env.state, env.cfg.storage.format).unwrap();
    let c = store
        .record_for(
            NewConflict {
                uid: "b".into(),
                collection: "home".into(),
                path: "home/b.ics".into(),
                kind: ConflictKind::Journal,
                held: false,
                vdir_holds: Side::Local,
                local: Some(ics("b", "Mine")),
                remote: Some(ics("b", "Theirs")),
            },
            now(),
            &id,
        )
        .unwrap();
    store.mark_resolved(&c.id, now()).unwrap();
    let other = env.state.join("conflicts/unreadable");
    fs::create_dir_all(&other).unwrap();
    fs::write(other.join("conflict.json"), "{").unwrap();
    let writer = twydo_core::store::Writer::open(&env.cfg).unwrap();
    let read = || capture(&writer.lock_waiting().unwrap(), Reason::Auto, now()).unwrap();
    assert!(affected(&read()).contains(&"home/a.ics"));
    fs::remove_dir_all(&other).unwrap();
    assert!(affected(&read()).is_empty());
}

#[test]
fn a_record_nobody_may_read_marks_everything_and_stops_no_backup() {
    use std::os::unix::fs::PermissionsExt;
    let env = env();
    fs::create_dir_all(env.state.join("journal")).unwrap();
    let file = env.state.join("journal/bad.json");
    fs::write(&file, "{").unwrap();
    fs::set_permissions(&file, fs::Permissions::from_mode(0o000)).unwrap();
    let writer = twydo_core::store::Writer::open(&env.cfg).unwrap();
    let d = capture(&writer.lock_waiting().unwrap(), Reason::Auto, now()).unwrap();
    assert!(affected(&d).contains(&"*"));
}

/// Applies [`retitle`], as an ordinary edit does.
fn applied(env: &OwnEnv) -> String {
    let id = env.crash_during(&retitle(env), 2, now());
    let writer = twydo_core::store::Writer::open(&env.cfg).unwrap();
    writer.lock_waiting().unwrap().recover().unwrap();
    assert_eq!(stage(env, &id), Stage::Applied);
    id
}

fn stage(env: &OwnEnv, id: &str) -> Stage {
    let journal = Journal::open(&env.state).unwrap();
    journal.get(id).unwrap().unwrap().stage
}

fn delete_list(env: &OwnEnv, list: &str) -> twydo_core::retired::Backup {
    let p = twydo_core::retired::preview(&env.cfg, list).unwrap();
    twydo_core::retired::forget(&env.cfg, &p, now()).unwrap()
}

#[test]
fn a_synced_edit_is_not_in_doubt_after_its_list_is_deleted() {
    let env = env();
    let id = applied(&env);
    let journal = Journal::open(&env.state).unwrap();
    journal.mark_synced(&id, now()).unwrap();
    let b = delete_list(&env, "home");
    assert_eq!(stage(&env, &id), Stage::Abandoned);
    // The entry itself says so, also without the copy of the list.
    fs::remove_dir_all(env.state.join("retired").join(&b.id)).unwrap();
    assert!(affected(&backup(&env)).is_empty());
    assert!(unclear(&env.vdir, &env.state).unwrap().is_empty());
}

#[test]
fn an_applied_edit_that_never_synced_is_not_in_doubt_after_its_list_is_deleted() {
    let env = env();
    let id = applied(&env);
    let b = delete_list(&env, "home");
    assert_eq!(stage(&env, &id), Stage::Abandoned);
    assert!(affected(&backup(&env)).is_empty());
    // Remembered: the copy of the list is not needed again.
    fs::remove_dir_all(env.state.join("retired").join(&b.id)).unwrap();
    assert!(affected(&backup(&env)).is_empty());
}

#[test]
fn an_operation_abandoned_halfway_stays_in_doubt_after_its_list_is_deleted() {
    let env = env();
    let id = abandoned(&env);
    delete_list(&env, "home");
    assert_eq!(affected(&backup(&env)), ["home/a.ics", "home/b.ics"]);
    settle(&env.vdir, &env.state, &id).unwrap();
    assert!(affected(&backup(&env)).is_empty());
}

#[test]
fn an_operation_unfinished_when_its_list_was_deleted_stays_in_doubt() {
    // An edit, and a create: without the list, its files look like none was ever written.
    for create in [false, true] {
        let env = env();
        let mut e = retitle(&env);
        if create {
            for (w, uid) in e.writes.iter_mut().zip(["x", "y"]) {
                w.path = format!("home/{uid}.ics");
                w.before = None;
            }
        }
        let b = delete_list(&env, "home");
        // As a crash during the removal leaves it, with the operation still open.
        let record = env.state.join("retired").join(&b.id).join("backup.json");
        let text = fs::read_to_string(&record).unwrap();
        let text = text.replace("\"retired\": true", "\"retired\": false");
        fs::write(&record, text).unwrap();
        let id = env.crash_during(&e, 0, now());
        let d = backup(&env);
        assert_eq!(stage(&env, &id), Stage::Abandoned);
        let paths: Vec<_> = e.writes.iter().map(|w| w.path.as_str()).collect();
        assert_eq!(affected(&d), paths, "create: {create}");
        assert!(d.files.contains_key(&format!("evidence/journal/{id}.json")));
    }
}

#[test]
fn a_move_abandoned_halfway_stays_in_doubt_after_its_old_list_is_deleted() {
    // Entries written before `cut` existed have only the copy of the list to say so.
    for marked in [true, false] {
        let env = env();
        let text = env.file("home/a.ics");
        let mut e = retitle(&env);
        e.kind = "move".into();
        e.writes = vec![
            Write {
                path: "work/x.ics".into(),
                before: None,
                after: Some(ics("x", "Synthetic A")),
            },
            Write {
                path: "home/a.ics".into(),
                before: Some(text),
                after: None,
            },
        ];
        let id = env.crash_during(&e, 1, now());
        let writer = twydo_core::store::Writer::open(&env.cfg).unwrap();
        writer.lock_waiting().unwrap().abandon(&id).unwrap();
        delete_list(&env, "home");
        if !marked {
            let file = env.state.join(format!("journal/{id}.json"));
            let mut raw: serde_json::Value =
                serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
            assert!(raw.as_object_mut().unwrap().remove("cut").is_some());
            fs::write(&file, serde_json::to_vec(&raw).unwrap()).unwrap();
        }
        // A copy that cannot be read for a while settles nothing for good.
        let other = env.state.join("retired/unreadable");
        fs::create_dir(&other).unwrap();
        fs::write(other.join("backup.json"), "{").unwrap();
        let writer = twydo_core::store::Writer::open(&env.cfg).unwrap();
        let d = capture(&writer.lock_waiting().unwrap(), Reason::Auto, now()).unwrap();
        assert_eq!(affected(&d), ["*", "work/x.ics"], "marked: {marked}");
        fs::remove_dir_all(&other).unwrap();
        assert_eq!(affected(&backup(&env)), ["work/x.ics"], "marked: {marked}");
    }
}

#[test]
fn a_list_removal_resumed_after_a_crash_keeps_what_was_in_doubt_and_only_that() {
    for finished in [true, false] {
        let env = env();
        let id = if finished {
            applied(&env)
        } else {
            abandoned(&env)
        };
        let entry = env.state.join(format!("journal/{id}.json"));
        let entry_then = fs::read(&entry).unwrap();
        let home = ["a", "b", "c"].map(|u| format!("home/{u}.ics"));
        let files_then = home.each_ref().map(|f| env.file(f));
        let b = delete_list(&env, "home");
        // Back to where the copy was published and nothing removed yet.
        fs::write(&entry, entry_then).unwrap();
        fs::create_dir(env.vdir.join("home")).unwrap();
        for (f, text) in home.iter().zip(files_then) {
            fs::write(env.vdir.join(f), text).unwrap();
        }
        let record = env.state.join("retired").join(&b.id).join("backup.json");
        let text = fs::read_to_string(&record).unwrap();
        assert!(text.contains("\"retired\": true"), "{text}");
        let text = text.replace("\"retired\": true", "\"retired\": false");
        fs::write(&record, text).unwrap();
        let d = backup(&env);
        assert!(!env.vdir.join("home").exists());
        assert_eq!(stage(&env, &id), Stage::Abandoned);
        let expected: &[&str] = if finished {
            &[]
        } else {
            &["home/a.ics", "home/b.ics"]
        };
        assert_eq!(affected(&d), expected, "finished: {finished}");
        let evidence = format!("evidence/journal/{id}.json");
        assert_eq!(d.files.contains_key(&evidence), !finished);
    }
}
