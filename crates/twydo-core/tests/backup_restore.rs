//! Restoring missing tasks: what is chosen, what is refused, and one operation that can be undone.
mod common;

use std::collections::BTreeMap;
use std::fs;

use chrono::{DateTime, TimeZone, Utc};
use common::own::OwnEnv;
use twydo_core::backup::capture::capture;
use twydo_core::backup::restore::{Now, Plan, Selection, Source, State, commit, plan};
use twydo_core::backup::store::{Affected, Reason, Store};
use twydo_core::store::journal::{FORMAT, Journal, Stage, new_op_id};
use twydo_core::store::{Ctx, WriteError, Writer};

fn now() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 12, 27, 6, 0, 0).unwrap()
}

/// `CREATED` differs between tasks: it is what recognises a moved one.
fn ics(uid: &str, title: &str, extra: &str) -> String {
    let n: u32 = uid.bytes().map(u32::from).sum::<u32>() % 60;
    format!(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Twydo//Test//EN\r\nBEGIN:VTODO\r\nUID:{uid}\r\n\
         DTSTAMP:20261201T080000Z\r\nCREATED:20261201T0800{n:02}Z\r\nSUMMARY:{title}\r\n{extra}END:VTODO\r\nEND:VCALENDAR\r\n"
    )
}

const CHILD: &str = "RELATED-TO:p\r\n";

fn env() -> OwnEnv {
    OwnEnv::from_files(&[
        ("home", "a", &ics("a", "Alpha", "")),
        (
            "home",
            "b",
            &ics("b", "Beta", "DUE;VALUE=DATE:20261230\r\n"),
        ),
        ("home", "p", &ics("p", "Parent", "")),
        ("home", "s1", &ics("s1", "First step", CHILD)),
        ("home", "s2", &ics("s2", "Second step", CHILD)),
        ("work", "w", &ics("w", "Work", "")),
    ])
}

fn writer(env: &OwnEnv) -> Writer {
    Writer::open(&env.cfg).unwrap()
}

/// Makes a backup of `env` as it is; its content as the planner takes it.
fn backup(env: &OwnEnv) -> Source {
    let w = writer(env);
    let draft = capture(&w.lock_waiting().unwrap(), Reason::Manual, now()).unwrap();
    let dir = env.vdir.with_file_name("store");
    let store = Store::open_read_only(&dir)
        .or_else(|_| Store::create(&dir))
        .unwrap();
    let m = store.publish(&draft).unwrap();
    Source::read(&store, &m.id).unwrap()
}

fn rm(env: &OwnEnv, names: &[&str]) {
    for n in names {
        fs::remove_file(env.vdir.join(format!("{n}.ics"))).unwrap();
    }
}

fn all() -> Selection {
    Selection {
        all: true,
        ..Selection::default()
    }
}

fn tasks(uids: &[&str]) -> Selection {
    Selection {
        tasks: uids.iter().map(|u| u.to_string()).collect(),
        ..Selection::default()
    }
}

fn planned(env: &OwnEnv, src: &Source, sel: &Selection) -> Plan {
    let current = Now::read(&env.vdir, &env.state).unwrap();
    plan(src, &current, sel, now(), env.cfg.tz()).unwrap()
}

fn restored(p: &Plan) -> Vec<&str> {
    p.preview
        .items
        .iter()
        .filter(|i| i.restore)
        .map(|i| i.uid.as_str())
        .collect()
}

fn state(p: &Plan, uid: &str) -> (State, String) {
    let i = p.preview.items.iter().find(|i| i.uid == uid).unwrap();
    (i.state, i.why.clone().unwrap_or_default())
}

fn run(env: &OwnEnv, p: &Plan) -> Result<String, WriteError> {
    let w = writer(env);
    let ctx = Ctx {
        now: now(),
        request: None,
        config: &env.cfg,
    };
    let locked = w.lock_waiting().unwrap();
    commit(&locked, p, &ctx)
}

fn files(env: &OwnEnv) -> BTreeMap<String, Vec<u8>> {
    Now::read(&env.vdir, &env.state).unwrap().files
}

#[test]
fn missing_tasks_come_back_byte_for_byte_in_one_operation_and_undo_removes_them() {
    let env = env();
    let src = backup(&env);
    let before = files(&env);
    rm(&env, &["home/a", "home/p", "home/s1", "home/s2"]);
    let without = files(&env);
    let p = planned(&env, &src, &all());
    assert_eq!(restored(&p), ["a", "p", "s1", "s2"]);
    let id = run(&env, &p).unwrap();
    assert_eq!(files(&env), before);
    let e = Journal::open(&env.state)
        .unwrap()
        .get(&id)
        .unwrap()
        .unwrap();
    assert_eq!(
        (e.kind.as_str(), e.stage, e.writes.len()),
        ("restore", Stage::Applied, 4)
    );
    // Everything is there now: a second restore has nothing to do.
    let again = planned(&env, &src, &all());
    assert!(restored(&again).is_empty() && again.writes.is_empty());

    let w = writer(&env);
    let ctx = Ctx {
        now: now(),
        request: None,
        config: &env.cfg,
    };
    w.lock_waiting().unwrap().revert(&id, &ctx).unwrap();
    assert_eq!(files(&env), without);
}

#[test]
fn a_selection_takes_only_what_it_names_and_what_belongs_to_it() {
    let env = env();
    let src = backup(&env);
    rm(&env, &["home/a", "home/b", "home/s1", "home/s2", "work/w"]);
    assert_eq!(restored(&planned(&env, &src, &tasks(&["a"]))), ["a"]);
    // The parent is still there: only the subtask that was named.
    assert_eq!(restored(&planned(&env, &src, &tasks(&["s1"]))), ["s1"]);
    let list = Selection {
        list: Some("work".into()),
        ..Selection::default()
    };
    assert_eq!(restored(&planned(&env, &src, &list)), ["w"]);
    // Without its parent a subtask brings the whole family.
    rm(&env, &["home/p"]);
    let p = planned(&env, &src, &tasks(&["s1"]));
    assert_eq!(restored(&p), ["p", "s1", "s2"]);
    let added: Vec<&str> = p
        .preview
        .items
        .iter()
        .filter(|i| i.added)
        .map(|i| i.uid.as_str())
        .collect();
    assert_eq!(added, ["p", "s2"]);
}

#[test]
fn a_selection_must_be_one_kind_and_name_something_in_the_backup() {
    let env = env();
    let src = backup(&env);
    let current = Now::read(&env.vdir, &env.state).unwrap();
    let both = Selection {
        all: true,
        ..tasks(&["a"])
    };
    for bad in [Selection::default(), both, tasks(&["nope"])] {
        assert!(
            plan(&src, &current, &bad, now(), env.cfg.tz()).is_err(),
            "{bad:?}"
        );
    }
    let list = Selection {
        list: Some("nope".into()),
        ..Selection::default()
    };
    assert!(plan(&src, &current, &list, now(), env.cfg.tz()).is_err());
}

#[test]
fn existing_tasks_are_never_touched() {
    let mut files = vec![];
    for (uid, extra) in [
        ("same", ""),
        ("edited", ""),
        ("done", ""),
        ("locked", ""),
        ("broken", ""),
        ("other", ""),
    ] {
        files.push((uid, ics(uid, uid, extra)));
    }
    let list: Vec<(&str, &str, &str)> = files
        .iter()
        .map(|(u, t)| ("home", *u, t.as_str()))
        .collect();
    let env = OwnEnv::from_files(&list);
    fs::create_dir_all(env.vdir.join("work")).unwrap();
    let src = backup(&env);
    let put = |n: &str, t: &str| fs::write(env.vdir.join(format!("{n}.ics")), t).unwrap();
    put("home/edited", &ics("edited", "Another title", ""));
    put(
        "home/done",
        &ics(
            "done",
            "done",
            "STATUS:COMPLETED\r\nCOMPLETED:20261226T080000Z\r\n",
        ),
    );
    put(
        "home/locked",
        &ics(
            "locked",
            "locked",
            "DUE;VALUE=DATE:20261230\r\nDUE;VALUE=DATE:20261231\r\n",
        ),
    );
    put("home/broken", "BEGIN:VCAL");
    fs::rename(
        env.vdir.join("home/other.ics"),
        env.vdir.join("work/other.ics"),
    )
    .unwrap();
    let before = self::files(&env);
    let p = planned(&env, &src, &all());
    let got: BTreeMap<&str, State> = p
        .preview
        .items
        .iter()
        .map(|i| (i.uid.as_str(), i.state))
        .collect();
    assert_eq!(
        got,
        BTreeMap::from([
            ("same", State::Same),
            ("edited", State::Changed),
            ("done", State::MovedOn),
            ("locked", State::ReadOnly),
            ("broken", State::Unidentified),
            ("other", State::Elsewhere),
        ])
    );
    assert!(p.writes.is_empty());
    assert_eq!(self::files(&env), before);
}

#[test]
fn a_task_that_may_have_moved_comes_back_only_when_named() {
    let env = env();
    let src = backup(&env);
    let text = env.file("home/a.ics").replace("UID:a\r\n", "UID:fresh\r\n");
    fs::write(env.vdir.join("work/fresh.ics"), text).unwrap();
    rm(&env, &["home/a", "home/b"]);
    let p = planned(&env, &src, &all());
    assert_eq!(restored(&p), ["b"]);
    assert_eq!(state(&p, "a").0, State::MaybeMoved);
    assert_eq!(restored(&planned(&env, &src, &tasks(&["a"]))), ["a"]);
}

#[test]
fn a_task_in_doubt_stops_its_family_and_nothing_else() {
    let env = env();
    let mut src = backup(&env);
    src.backup.manifest.incomplete = vec![Affected {
        path: "home/s2.ics".into(),
        why: "half done".into(),
    }];
    rm(&env, &["home/a", "home/p", "home/s1", "home/s2"]);
    let p = planned(&env, &src, &all());
    assert_eq!(restored(&p), ["a"]);
    assert!(state(&p, "s2").1.contains("half done"));
    assert_eq!(state(&p, "p").0, State::Blocked);
    // A whole list, and everything.
    for (path, left) in [
        ("home/*", vec![]),
        ("work/*", vec!["a", "p", "s1", "s2"]),
        ("*", vec![]),
    ] {
        src.backup.manifest.incomplete[0].path = path.into();
        assert_eq!(restored(&planned(&env, &src, &all())), left, "{path}");
    }
}

#[test]
fn a_damaged_file_in_the_backup_is_named_and_a_lost_parent_stops_its_subtasks() {
    let env = env();
    let src = backup(&env);
    let store = Store::open_read_only(&env.vdir.with_file_name("store")).unwrap();
    let id = src.backup.manifest.id.clone();
    fs::write(
        env.vdir
            .with_file_name("store")
            .join(&id)
            .join("data/home/s1.ics"),
        "x",
    )
    .unwrap();
    rm(&env, &["home/a", "home/p", "home/s1", "home/s2"]);
    let src = Source::read(&store, &id).unwrap();
    let p = planned(&env, &src, &all());
    // Whose subtask it was is unknown now; the preview names the file.
    assert_eq!(restored(&p), ["a", "p", "s2"]);
    assert_eq!(p.preview.damaged, ["home/s1.ics"]);
    fs::write(
        env.vdir
            .with_file_name("store")
            .join(&id)
            .join("data/home/p.ics"),
        "x",
    )
    .unwrap();
    let src = Source::read(&store, &id).unwrap();
    let p = planned(&env, &src, &all());
    assert_eq!(restored(&p), ["a"]);
    assert!(
        state(&p, "s2").1.contains("parent"),
        "{:?}",
        state(&p, "s2")
    );
}

#[test]
fn taken_paths_and_doubled_ids_are_refused() {
    let env = env();
    let src = backup(&env);
    rm(&env, &["home/a", "home/b"]);
    fs::write(env.vdir.join("home/a.ics"), ics("intruder", "Intruder", "")).unwrap();
    fs::write(env.vdir.join("work/x.ics"), ics("b", "Copy", "")).unwrap();
    fs::write(env.vdir.join("work/y.ics"), ics("b", "Copy", "")).unwrap();
    let p = planned(&env, &src, &all());
    assert!(restored(&p).is_empty());
    assert_eq!(state(&p, "a").0, State::Blocked);
    assert!(
        state(&p, "a").1.contains("another task"),
        "{:?}",
        state(&p, "a")
    );
    assert_eq!(state(&p, "b").0, State::Blocked);
    assert!(
        state(&p, "b").1.contains("more than once"),
        "{:?}",
        state(&p, "b")
    );
}

#[test]
fn a_result_that_would_break_a_task_is_refused_and_the_rest_goes_on() {
    let env = env();
    let src = backup(&env);
    rm(&env, &["home/a", "home/s1", "home/s2"]);
    // The old parent is itself a subtask now, so its old subtasks would be on a second level.
    fs::write(
        env.vdir.join("home/p.ics"),
        ics("p", "Parent", "RELATED-TO:b\r\n"),
    )
    .unwrap();
    let p = planned(&env, &src, &all());
    assert_eq!(restored(&p), ["a"]);
    assert_eq!(state(&p, "s1").0, State::Blocked);
    assert!(
        state(&p, "s1").1.contains("read-only"),
        "{:?}",
        state(&p, "s1")
    );
}

#[test]
fn a_task_that_was_read_only_in_the_backup_comes_back_as_it_was() {
    let odd = ics(
        "odd",
        "Odd",
        "DUE;VALUE=DATE:20261230\r\nDUE;VALUE=DATE:20261231\r\n",
    );
    let env = OwnEnv::from_files(&[("home", "odd", &odd), ("home", "a", &ics("a", "A", ""))]);
    let src = backup(&env);
    rm(&env, &["home/odd"]);
    let p = planned(&env, &src, &all());
    assert_eq!(restored(&p), ["odd"]);
    run(&env, &p).unwrap();
    assert_eq!(env.file("home/odd.ics"), odd);
}

#[test]
fn a_change_after_the_preview_changes_the_digest_and_stops_the_commit() {
    let env = env();
    let src = backup(&env);
    rm(&env, &["home/p", "home/s1", "home/s2"]);
    let sel = tasks(&["p"]);
    let p = planned(&env, &src, &sel);
    assert_eq!(p.preview.digest, planned(&env, &src, &sel).preview.digest);
    // A new subtask of the missing parent, made in between.
    fs::write(env.vdir.join("home/new.ics"), ics("new", "New step", CHILD)).unwrap();
    assert_ne!(p.preview.digest, planned(&env, &src, &sel).preview.digest);
    assert!(matches!(run(&env, &p), Err(WriteError::Stale(_))));
    assert!(!env.vdir.join("home/p.ics").exists());
    // Another selection of the same files is another digest too.
    assert_ne!(
        planned(&env, &src, &all()).preview.digest,
        planned(&env, &src, &sel).preview.digest
    );
}

#[test]
fn an_unreadable_file_elsewhere_does_not_stop_a_restore() {
    let env = env();
    let src = backup(&env);
    rm(&env, &["home/p", "home/s1"]);
    fs::write(env.vdir.join("work/w.ics"), "BEGIN:VCAL").unwrap();
    let p = planned(&env, &src, &tasks(&["p"]));
    assert_eq!(restored(&p), ["p", "s1"]);
    run(&env, &p).unwrap();
}

#[test]
fn undo_is_refused_once_a_subtask_joined_a_restored_parent() {
    let env = env();
    let src = backup(&env);
    rm(&env, &["home/p", "home/s1", "home/s2"]);
    let id = run(&env, &planned(&env, &src, &all())).unwrap();
    fs::write(env.vdir.join("home/new.ics"), ics("new", "New step", CHILD)).unwrap();
    let w = writer(&env);
    let ctx = Ctx {
        now: now(),
        request: None,
        config: &env.cfg,
    };
    assert!(w.lock_waiting().unwrap().revert(&id, &ctx).is_err());
    assert!(env.vdir.join("home/p.ics").exists());
}

fn sync_state(env: &OwnEnv, list: &str, state: &str, files: &[&str]) {
    fs::create_dir_all(env.state.join("sync")).unwrap();
    let files: Vec<String> = files.iter().map(|f| format!("{list}/{f}.ics")).collect();
    let status = serde_json::json!({
        "last_attempt": null, "last_success": null, "failures": 0, "next_attempt": null,
        "last_error": null, "collections": { list: { "state": state } }, "metasync_error": null,
    });
    fs::write(env.state.join("sync/status.json"), status.to_string()).unwrap();
    let manifest = serde_json::json!({ "lists": { list: files }, "held": [], "storage": "new" });
    fs::write(env.state.join("sync/manifest.json"), manifest.to_string()).unwrap();
}

#[test]
fn a_list_emptied_on_the_server_is_not_written_to() {
    let env = env();
    let src = backup(&env);
    rm(&env, &["home/a", "work/w"]);
    sync_state(&env, "home", "emptied-remote", &["b", "p", "s1", "s2"]);
    let p = planned(&env, &src, &all());
    assert_eq!(restored(&p), ["w"]);
    assert!(
        state(&p, "a").1.contains("emptied on the server"),
        "{:?}",
        state(&p, "a")
    );
}

#[test]
fn a_list_whose_files_vanished_here_comes_back_whole_or_not_at_all() {
    let env = env();
    let src = backup(&env);
    let home = ["home/a", "home/b", "home/p", "home/s1", "home/s2"];
    rm(&env, &home);
    let known = ["a", "b", "p", "s1", "s2"];
    // Also before a sync has noticed it.
    for seen in ["ok", "emptied-local"] {
        sync_state(&env, "home", seen, &known);
        assert_eq!(restored(&planned(&env, &src, &all())), known, "{seen}");
        // The next sync would delete the others on the server.
        let p = planned(&env, &src, &tasks(&["a"]));
        assert!(restored(&p).is_empty(), "{seen}");
        assert!(state(&p, "a").1.contains("4 more"), "{:?}", state(&p, "a"));
    }
    // One task made after the backup.
    sync_state(
        &env,
        "home",
        "emptied-local",
        &["a", "b", "p", "s1", "s2", "late"],
    );
    let p = planned(&env, &src, &all());
    assert!(restored(&p).is_empty());
    assert!(state(&p, "a").1.contains("1 more"), "{:?}", state(&p, "a"));
}

#[test]
fn a_list_that_is_gone_is_refused() {
    let env = env();
    let src = backup(&env);
    fs::remove_dir_all(env.vdir.join("work")).unwrap();
    let p = planned(&env, &src, &all());
    assert!(restored(&p).is_empty());
    assert!(
        state(&p, "w").1.contains("no longer exists"),
        "{:?}",
        state(&p, "w")
    );
}

#[test]
fn the_preview_warns_about_reminders_and_repeats() {
    let alarm = "DUE:20261227T050000Z\r\nBEGIN:VALARM\r\nACTION:DISPLAY\r\nDESCRIPTION:x\r\nTRIGGER;VALUE=DATE-TIME:20261227T050000Z\r\nEND:VALARM\r\n";
    let env = OwnEnv::from_files(&[
        ("home", "r", &ics("r", "Rings", alarm)),
        (
            "home",
            "q",
            &ics(
                "q",
                "Waters",
                "DUE;VALUE=DATE:20261230\r\nRRULE:FREQ=WEEKLY\r\n",
            ),
        ),
        ("home", "n", &ics("n", "Quiet", "")),
    ]);
    let src = backup(&env);
    rm(&env, &["home/r", "home/q", "home/n"]);
    let done = "STATUS:COMPLETED\r\nCOMPLETED:20261226T080000Z\r\nX-TWYDO-COPY-OF:q\r\n";
    fs::write(env.vdir.join("home/c.ics"), ics("c", "Waters", done)).unwrap();
    let p = planned(&env, &src, &all());
    assert_eq!(restored(&p).len(), 3);
    assert_eq!(p.preview.reminders, 1);
    assert_eq!(p.preview.repeats, ["Waters"]);
}

#[test]
fn an_interrupted_restore_is_finished_by_recovery() {
    let env = env();
    let src = backup(&env);
    let before = files(&env);
    rm(&env, &["home/a", "home/p", "home/s1", "home/s2"]);
    let p = planned(&env, &src, &all());
    // Killed after the journal entry and the first file.
    let mut e = p.entry(new_op_id(now()), now());
    assert_eq!((e.format, e.stage), (FORMAT, Stage::Prepared));
    e.storage = env.cfg.storage.format;
    Journal::open(&env.state).unwrap().prepare(&e).unwrap();
    fs::write(
        env.vdir.join(&e.writes[0].path),
        e.writes[0].after.as_ref().unwrap(),
    )
    .unwrap();
    let w = writer(&env);
    let r = w.lock_waiting().unwrap().recover().unwrap();
    assert_eq!(r.resumed, [e.id]);
    assert_eq!(files(&env), before);
}

#[test]
fn the_journal_entry_grows_with_the_tasks_and_guards_every_parent() {
    let env = env();
    for i in 0..200 {
        let uid = format!("many{i}");
        fs::write(
            env.vdir.join(format!("home/{uid}.ics")),
            ics(&uid, &uid, ""),
        )
        .unwrap();
    }
    let src = backup(&env);
    let names: Vec<String> = (0..200).map(|i| format!("home/many{i}")).collect();
    rm(&env, &names.iter().map(String::as_str).collect::<Vec<_>>());
    let p = planned(&env, &src, &all());
    assert!(p.writes.len() >= 200);
    let entry = serde_json::to_vec(&p.entry("op-x".into(), now())).unwrap();
    let tasks: usize = p
        .writes
        .iter()
        .map(|w| w.after.as_ref().unwrap().len())
        .sum();
    assert!(entry.len() < 3 * tasks, "{} for {tasks}", entry.len());
    for parent in ["many0", "many77", "many199"] {
        let sub = ics("sub", "Sub", &format!("RELATED-TO:{parent}\r\n"));
        fs::write(env.vdir.join("home/sub.ics"), sub).unwrap();
        assert!(run(&env, &p).is_err(), "{parent}");
        rm(&env, &["home/sub"]);
    }
    run(&env, &p).unwrap();
}

#[test]
fn a_failed_sync_does_not_make_a_vanished_list_look_free() {
    use twydo_core::sync::manifest::Manifest;
    use twydo_core::sync::status::CollState;
    let env = env();
    let src = backup(&env);
    let known = ["a", "b", "p", "s1", "s2"];
    sync_state(&env, "home", "ok", &known);
    rm(
        &env,
        &known
            .map(|n| format!("home/{n}"))
            .each_ref()
            .map(|s| s.as_str()),
    );
    let error = CollState::Error {
        message: "no network".into(),
    };
    let states = BTreeMap::from([("home".to_string(), error)]);
    for uncertain in [false, true] {
        let mut m = Manifest::load(&env.state).unwrap();
        m.update(&env.vdir, &states, uncertain).unwrap();
        assert!(!m.emptied_by("home", &[]));
        // The next run starts with this, and may be killed.
        m.held_only().save(&env.state).unwrap();
        let p = planned(&env, &src, &tasks(&["a"]));
        assert!(restored(&p).is_empty());
        assert!(state(&p, "a").1.contains("4 more"), "{:?}", state(&p, "a"));
        assert_eq!(restored(&planned(&env, &src, &all())), known);
    }
    // Without any record nobody knows what the server would lose.
    fs::remove_file(env.state.join("sync/manifest.json")).unwrap();
    let p = planned(&env, &src, &all());
    assert!(restored(&p).is_empty());
    assert!(
        state(&p, "a").1.contains("not known"),
        "{:?}",
        state(&p, "a")
    );
}

#[test]
fn a_list_held_for_the_server_stays_so_through_a_failed_sync() {
    let env = env();
    let src = backup(&env);
    rm(&env, &["home/a"]);
    sync_state(&env, "home", "emptied-remote", &["b", "p", "s1", "s2"]);
    let path = env.state.join("sync/manifest.json");
    let text = fs::read_to_string(&path).unwrap();
    fs::write(&path, text.replace(r#""held":[]"#, r#""held":["home"]"#)).unwrap();
    let status = env.state.join("sync/status.json");
    let text = fs::read_to_string(&status).unwrap();
    fs::write(&status, text.replace("\"emptied-remote\"", "\"ok\"")).unwrap();
    let p = planned(&env, &src, &all());
    assert!(!restored(&p).contains(&"a"));
    assert!(state(&p, "a").1.contains("emptied on the server"));
}

#[test]
fn undoing_a_restore_is_no_wish_to_empty_the_list_on_the_server() {
    use twydo_core::sync::manifest::Manifest;
    let env = env();
    let src = backup(&env);
    sync_state(&env, "work", "emptied-local", &["w"]);
    rm(&env, &["work/w"]);
    let emptied = || {
        let pending = Journal::open(&env.state).unwrap().pending().unwrap();
        let m = Manifest::load(&env.state).unwrap();
        m.emptied_by("work", &pending)
    };
    let id = run(&env, &planned(&env, &src, &tasks(&["w"]))).unwrap();
    let undo = |id: &str| {
        let ctx = Ctx {
            now: now(),
            request: None,
            config: &env.cfg,
        };
        let w = writer(&env);
        w.lock_waiting().unwrap().revert(id, &ctx).unwrap()
    };
    let undone = undo(&id);
    assert!(!emptied());
    // Undone and done again, the task is there; gone once more, that was not Twydo either.
    undo(&undone);
    rm(&env, &["work/w"]);
    assert!(!emptied());
}

#[test]
fn a_task_deleted_in_twydo_counts_as_deleted_after_a_restore_was_undone() {
    use twydo_core::sync::manifest::Manifest;
    let env = env();
    let src = backup(&env);
    sync_state(&env, "work", "ok", &["w"]);
    let ctx = Ctx {
        now: now(),
        request: None,
        config: &env.cfg,
    };
    let w = writer(&env);
    let text = env.file("work/w.ics");
    {
        let locked = w.lock_waiting().unwrap();
        let gone = locked.restore("work/w.ics", Some(&text), None, vec!["w".into()], &ctx);
        gone.unwrap();
    }
    let id = run(&env, &planned(&env, &src, &tasks(&["w"]))).unwrap();
    w.lock_waiting().unwrap().revert(&id, &ctx).unwrap();
    let pending = Journal::open(&env.state).unwrap().pending().unwrap();
    let m = Manifest::load(&env.state).unwrap();
    assert!(m.emptied_by("work", &pending));
}

#[test]
fn every_old_task_that_one_new_one_may_stand_for_waits_to_be_named() {
    let twin = |uid: &str, note: &str| {
        ics("x", "Twin", &format!("DESCRIPTION:{note}\r\n"))
            .replace("UID:x\r\n", &format!("UID:{uid}\r\n"))
    };
    let env = OwnEnv::from_files(&[
        ("home", "one", &twin("one", "1")),
        ("work", "two", &twin("two", "2")),
        ("play", "z", &ics("z", "Else", "")),
    ]);
    let src = backup(&env);
    rm(&env, &["home/one", "work/two"]);
    fs::write(env.vdir.join("play/new.ics"), twin("new", "2")).unwrap();
    let p = planned(&env, &src, &all());
    assert!(restored(&p).is_empty());
    assert_eq!(state(&p, "one").0, State::MaybeMoved);
    assert_eq!(state(&p, "two").0, State::MaybeMoved);
}

#[test]
fn a_file_with_a_second_task_is_not_restored_under_the_name_of_the_first() {
    let two = ics("a", "Alpha", "").replace(
        "END:VTODO\r\n",
        "END:VTODO\r\nBEGIN:VTODO\r\nUID:hidden\r\nSUMMARY:Hidden\r\nEND:VTODO\r\n",
    );
    let env = OwnEnv::from_files(&[("home", "a", &two), ("home", "b", &ics("b", "Beta", ""))]);
    let src = backup(&env);
    rm(&env, &["home/a"]);
    let p = planned(&env, &src, &all());
    assert!(restored(&p).is_empty());
    assert!(
        state(&p, "a").1.contains("more than one task"),
        "{:?}",
        state(&p, "a")
    );
}

#[test]
fn an_open_question_about_one_task_stops_its_whole_family() {
    use twydo_core::conflicts::{ConflictKind, ConflictStore, NewConflict, Side};
    let env = env();
    let mut src = backup(&env);
    rm(&env, &["home/a", "home/s1"]);
    // The parent is there, and in doubt only in the backup.
    src.backup.manifest.incomplete = vec![Affected {
        path: "home/p.ics".into(),
        why: "half done".into(),
    }];
    let p = planned(&env, &src, &all());
    assert_eq!(restored(&p), ["a"]);
    assert_eq!(state(&p, "s1").0, State::Blocked);
    src.backup.manifest.incomplete.clear();
    assert_eq!(restored(&planned(&env, &src, &all())), ["a", "s1"]);
    let conflict = NewConflict {
        uid: "p".into(),
        collection: "home".into(),
        path: "home/p.ics".into(),
        kind: ConflictKind::Journal,
        held: false,
        vdir_holds: Side::Local,
        local: Some(env.file("home/p.ics")),
        remote: Some(ics("p", "Theirs", "")),
    };
    let store = ConflictStore::open_as(&env.state, env.cfg.storage.format).unwrap();
    store.record_for(conflict, now(), "op-x").unwrap();
    let p = planned(&env, &src, &all());
    assert_eq!(restored(&p), ["a"]);
    assert!(
        state(&p, "s1").1.contains("conflict"),
        "{:?}",
        state(&p, "s1")
    );
}

#[test]
fn a_sibling_link_makes_no_family() {
    let env = OwnEnv::from_files(&[
        (
            "home",
            "a",
            &ics("a", "Alpha", "RELATED-TO;RELTYPE=SIBLING:b\r\n"),
        ),
        ("home", "b", &ics("b", "Beta", "")),
        ("home", "c", &ics("c", "Gamma", "")),
    ]);
    let src = backup(&env);
    rm(&env, &["home/a", "home/b"]);
    assert_eq!(restored(&planned(&env, &src, &tasks(&["a"]))), ["a"]);
}

#[test]
fn a_copy_completed_after_the_preview_changes_the_digest() {
    let weekly = "DUE;VALUE=DATE:20261230\r\nRRULE:FREQ=WEEKLY\r\n";
    let env = OwnEnv::from_files(&[
        ("home", "q", &ics("q", "Waters", weekly)),
        ("home", "n", &ics("n", "Quiet", "")),
    ]);
    let src = backup(&env);
    rm(&env, &["home/q"]);
    let before = planned(&env, &src, &all()).preview;
    let done = "STATUS:COMPLETED\r\nCOMPLETED:20261226T080000Z\r\nX-TWYDO-COPY-OF:q\r\n";
    fs::write(env.vdir.join("home/c.ics"), ics("c", "Waters", done)).unwrap();
    let after = planned(&env, &src, &all()).preview;
    assert_eq!(after.repeats, ["Waters"]);
    assert_ne!(before.digest, after.digest);
}

#[test]
fn a_file_that_was_unreadable_when_it_was_backed_up_is_named() {
    let env = env();
    let path = env.vdir.join("home/cut.ics");
    fs::write(&path, b"BEGIN:VCALENDAR\r\nSUMMARY:\xc5").unwrap();
    let src = backup(&env);
    assert!(planned(&env, &src, &all()).preview.unreadable.is_empty());
    rm(&env, &["home/cut", "work/w"]);
    assert_eq!(
        planned(&env, &src, &all()).preview.unreadable,
        ["home/cut.ics"]
    );
    // Nothing that was asked for.
    assert!(
        planned(&env, &src, &tasks(&["w"]))
            .preview
            .unreadable
            .is_empty()
    );
}

#[test]
fn a_file_another_program_makes_during_a_restore_is_not_overwritten() {
    let env = env();
    for i in 0..300 {
        let uid = format!("many{i:03}");
        fs::write(
            env.vdir.join(format!("home/{uid}.ics")),
            ics(&uid, &uid, ""),
        )
        .unwrap();
    }
    let src = backup(&env);
    let names: Vec<String> = (0..300).map(|i| format!("home/many{i:03}")).collect();
    rm(&env, &names.iter().map(String::as_str).collect::<Vec<_>>());
    let p = planned(&env, &src, &all());
    let (first, last) = (&p.writes[0].path, &p.writes.last().unwrap().path);
    let (first, last) = (env.vdir.join(first), env.vdir.join(last));
    std::thread::scope(|s| {
        s.spawn(|| {
            while !first.exists() {
                std::thread::yield_now();
            }
            fs::write(&last, "of another program").unwrap();
        });
        assert!(run(&env, &p).is_err());
    });
    assert_eq!(fs::read_to_string(&last).unwrap(), "of another program");
}

#[test]
fn an_id_beside_another_task_in_a_second_file_is_ambiguous() {
    let two = |uid: &str, other: &str| {
        let more =
            format!("BEGIN:VTODO\r\nUID:{other}\r\nSUMMARY:Other\r\nEND:VTODO\r\nEND:VCALENDAR");
        ics(uid, "Beta", "").replace("END:VCALENDAR", &more)
    };
    // In the backup.
    let env = OwnEnv::from_files(&[
        ("home", "a", &ics("a", "Alpha", "")),
        ("home", "b", &two("b", "a")),
    ]);
    let src = backup(&env);
    rm(&env, &["home/a", "home/b"]);
    let p = planned(&env, &src, &tasks(&["a"]));
    assert!(restored(&p).is_empty());
    assert!(state(&p, "a").1.contains("more than once"));
    // Now.
    let env = self::env();
    let src = backup(&env);
    rm(&env, &["home/a"]);
    fs::write(env.vdir.join("home/b.ics"), two("b", "a")).unwrap();
    let p = planned(&env, &src, &tasks(&["a"]));
    assert!(restored(&p).is_empty());
    assert!(state(&p, "a").1.contains("another file"));
}

#[test]
fn a_conflict_about_a_subtask_added_since_stops_the_family() {
    use twydo_core::conflicts::{ConflictKind, ConflictStore, NewConflict, Side};
    let env = env();
    let src = backup(&env);
    rm(&env, &["home/a", "home/s1"]);
    fs::write(env.vdir.join("home/new.ics"), ics("new", "New", CHILD)).unwrap();
    let conflict = NewConflict {
        uid: "new".into(),
        collection: "home".into(),
        path: "home/new.ics".into(),
        kind: ConflictKind::Journal,
        held: false,
        vdir_holds: Side::Local,
        local: Some(env.file("home/new.ics")),
        remote: Some(ics("new", "Theirs", CHILD)),
    };
    let store = ConflictStore::open_as(&env.state, env.cfg.storage.format).unwrap();
    store.record_for(conflict, now(), "op-x").unwrap();
    let p = planned(&env, &src, &all());
    assert_eq!(restored(&p), ["a"]);
    assert!(state(&p, "s1").1.contains("conflict"));
}
