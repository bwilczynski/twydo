//! `tdo backup`, with a daemon and without one. Every `tdo` here has its own config, state and
//! socket. All content is synthetic.

mod common;

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Output;

use common::TestEnv;
use serde_json::Value;

fn ics(uid: &str, title: &str, extra: &str) -> String {
    format!(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//test//EN\r\nBEGIN:VTODO\r\nUID:{uid}\r\n\
         DTSTAMP:20261101T100000Z\r\nSUMMARY:{title}\r\n{extra}END:VTODO\r\nEND:VCALENDAR\r\n"
    )
}

fn env(config: &str) -> TestEnv {
    let env = TestEnv::new(config);
    let list = env.vdir().join("inbox");
    fs::write(list.join("displayname"), "Home").unwrap();
    for i in 0..8 {
        fs::write(
            list.join(format!("u{i}.ics")),
            ics(&format!("u{i}"), &format!("Task {i}"), ""),
        )
        .unwrap();
    }
    fs::write(
        list.join("filter.ics"),
        ics(
            "filter",
            "Replace water filter",
            "DUE;VALUE=DATE:20261228\r\nDESCRIPTION:one\\ntwo\r\n",
        ),
    )
    .unwrap();
    env
}

fn run(env: &TestEnv, args: &[&str]) -> Output {
    env.tdo_cmd().arg("backup").args(args).output().unwrap()
}

fn out(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn ok(env: &TestEnv, args: &[&str]) -> String {
    let o = run(env, args);
    assert_eq!(o.status.code(), Some(0), "{args:?}: {o:?}");
    out(&o)
}

fn json(env: &TestEnv, args: &[&str]) -> Value {
    serde_json::from_str(&ok(env, args)).unwrap()
}

/// Makes a backup; its id and folder.
fn now(env: &TestEnv) -> (String, PathBuf) {
    let id = json(env, &["now", "--json"])["entry"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let store = json(env, &["status", "--json"])["store"]
        .as_str()
        .unwrap()
        .to_string();
    let dir = Path::new(&store).join(&id);
    (id, dir)
}

#[test]
fn a_lost_task_is_found_compared_and_taken_out() {
    // Automatic backups off, so that the ids are only these.
    let env = env("[backup]\nenabled = false\n");
    let made = ok(&env, &["now"]);
    assert!(made.contains("9 tasks in 1 list"), "{made}");
    let (id, dir) = now(&env);
    let file = env.vdir().join("inbox/filter.ics");
    let original = fs::read(&file).unwrap();
    fs::write(
        &file,
        ics(
            "filter",
            "Replace water filter",
            "DUE;VALUE=DATE:20270104\r\nDESCRIPTION:one\\nthree\\nfour\r\n",
        ),
    )
    .unwrap();
    fs::remove_file(env.vdir().join("inbox/u3.ics")).unwrap();

    let list = ok(&env, &["list"]);
    let lines: Vec<&str> = list.lines().collect();
    assert_eq!(lines.len(), 3, "{list}");
    assert!(
        lines[1].starts_with(&id) && lines[1].contains("today ") && lines[1].contains("manual"),
        "{list}"
    );

    let found = ok(&env, &["find", "TASK 3"]);
    assert!(
        found.contains("Task 3") && found.contains(&format!("last in {id}")),
        "{found}"
    );
    let diff = ok(&env, &["diff", &id, "--list", "Home"]);
    assert!(
        diff.starts_with("Home: 1 missing, 0 added, 1 changed"),
        "{diff}"
    );
    assert!(diff.contains("missing   Task 3"), "{diff}");
    assert!(diff.contains("due    2026-12-28 -> 2027-01-04"), "{diff}");
    assert!(diff.contains("notes  changed (+2 -1 lines)"), "{diff}");
    assert_eq!(
        json(&env, &["diff", "latest", "--task", "u3", "--json"])["tasks"][0]["kind"],
        "missing"
    );

    let to = env.root.path().join("taken");
    let said = ok(
        &env,
        &[
            "extract",
            "--from",
            dir.to_str().unwrap(),
            "--task",
            "filter",
            "--out",
            to.to_str().unwrap(),
        ],
    );
    assert!(said.contains("1 file"), "{said}");
    assert_eq!(fs::read(to.join("inbox/filter.ics")).unwrap(), original);
    // Never into live data.
    let bad = env.vdir().join("new");
    let o = run(
        &env,
        &[
            "extract",
            "--from",
            dir.to_str().unwrap(),
            "--out",
            bad.to_str().unwrap(),
        ],
    );
    assert_eq!(o.status.code(), Some(2));
    assert!(!bad.exists());
}

#[test]
fn a_read_only_copy_gives_everything_back_when_nothing_else_is_left() {
    let env = env("");
    let (_, dir) = now(&env);
    env.stop_daemon();
    let mut before = BTreeMap::new();
    for f in fs::read_dir(env.vdir().join("inbox")).unwrap() {
        let p = f.unwrap().path();
        before.insert(p.file_name().unwrap().to_owned(), fs::read(&p).unwrap());
    }
    let copy = env.root.path().join("copy");
    assert!(
        std::process::Command::new("cp")
            .arg("-R")
            .arg(&dir)
            .arg(&copy)
            .status()
            .unwrap()
            .success()
    );
    assert!(
        std::process::Command::new("chmod")
            .args(["-R", "a-w"])
            .arg(&copy)
            .status()
            .unwrap()
            .success()
    );
    for gone in ["config", "state", "vdir"] {
        fs::remove_dir_all(env.root.path().join(gone)).unwrap();
    }
    let from = copy.to_str().unwrap();
    assert!(ok(&env, &["verify", "--from", from]).contains("ok"));
    let to = env.root.path().join("back");
    ok(
        &env,
        &["extract", "--from", from, "--out", to.to_str().unwrap()],
    );
    let mut after = BTreeMap::new();
    for f in fs::read_dir(to.join("inbox")).unwrap() {
        let p = f.unwrap().path();
        after.insert(p.file_name().unwrap().to_owned(), fs::read(&p).unwrap());
    }
    assert_eq!(after, before);
    assert!(!env.socket().exists(), "a daemon was started");
    // So that the folder can be removed.
    let _ = std::process::Command::new("chmod")
        .args(["-R", "u+w"])
        .arg(&copy)
        .status();
}

#[test]
fn a_store_is_read_without_a_daemon_even_with_a_broken_configuration() {
    let env = env("[backup]\nenabled = false\n");
    let (first, _) = now(&env);
    fs::remove_file(env.vdir().join("inbox/u3.ics")).unwrap();
    let (second, dir) = now(&env);
    env.stop_daemon();
    fs::write(env.config_path(), "nonsense = [").unwrap();
    let store = dir.parent().unwrap().to_str().unwrap();
    assert_eq!(
        json(&env, &["list", "--from", store, "--json"])["backups"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert!(ok(&env, &["find", "task 3", "--from", store]).contains(&first));
    let d = ok(
        &env,
        &["diff", &first, "--against", &second, "--from", store],
    );
    assert!(d.contains("1 missing"), "{d}");
    let o = run(&env, &["diff", &first, "--from", store]);
    assert_eq!(o.status.code(), Some(2), "nothing to compare with");

    fs::write(dir.join("data/inbox/u1.ics"), "x").unwrap();
    let o = run(&env, &["verify", "--from", store]);
    assert_eq!(o.status.code(), Some(1));
    assert!(out(&o).contains(&format!("{second}  damaged")), "{o:?}");
    let to = env.root.path().join("rest");
    let args = [
        "extract",
        "--from",
        dir.to_str().unwrap(),
        "--out",
        to.to_str().unwrap(),
    ];
    assert_eq!(run(&env, &args).status.code(), Some(2));
    assert!(!to.exists());
    let o = run(&env, &[&args[..], &["--skip-damaged"]].concat());
    assert_eq!(o.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&o.stderr).contains("inbox/u1.ics"),
        "{o:?}"
    );
    assert!(to.join("inbox/u2.ics").exists());
    assert!(!env.socket().exists());
}

#[test]
fn status_shows_the_last_backup_losses_and_errors() {
    let env = env("[backup]\nenabled = false\n");
    now(&env);
    for i in 0..7 {
        fs::remove_file(env.vdir().join(format!("inbox/u{i}.ics"))).unwrap();
    }
    let (id, _) = now(&env);
    let s = ok(&env, &["status"]);
    for part in [
        "automatic backups: off",
        "last backup: today ",
        "(2 tasks)",
        "9 tasks before, 2 now",
        &format!("tdo backup dismiss {id}"),
    ] {
        assert!(s.contains(part), "{part}: {s}");
    }
    let o = env.tdo_cmd().arg("status").output().unwrap();
    let short = out(&o);
    assert!(short.contains("last backup: today "), "{o:?}");
    assert!(short.contains("9 tasks before, 2 now"), "{o:?}");
    ok(&env, &["dismiss", &id]);
    assert!(!ok(&env, &["status"]).contains("9 tasks before"));
    assert_eq!(run(&env, &["dismiss", &id]).status.code(), Some(2));
    assert_eq!(run(&env, &["settle", "nothing"]).status.code(), Some(2));
}

#[test]
fn a_configured_folder_is_set_up_by_init() {
    let env = TestEnv::with_config_tail(|root| {
        format!(
            "[backup]\nenabled = false\ndir = \"{}/disk\"\n",
            root.display()
        )
    });
    let o = run(&env, &["now"]);
    assert_eq!(o.status.code(), Some(2));
    assert!(
        String::from_utf8_lossy(&o.stderr).contains("tdo backup init"),
        "{o:?}"
    );
    let said = ok(&env, &["init"]);
    assert!(said.contains("disk"), "{said}");
    ok(&env, &["now"]);
}

fn lose(env: &TestEnv, names: &[&str]) {
    for n in names {
        fs::remove_file(env.vdir().join(format!("inbox/{n}.ics"))).unwrap();
    }
}

#[test]
fn a_restore_shows_what_it_would_do_does_it_once_and_can_be_undone() {
    let env = env("[backup]\nenabled = false\n");
    let (id, _) = now(&env);
    let original = fs::read(env.vdir().join("inbox/filter.ics")).unwrap();
    lose(&env, &["filter", "u1", "u2"]);
    fs::write(env.vdir().join("inbox/u3.ics"), ics("u3", "Renamed", "")).unwrap();
    let there = || env.vdir().join("inbox/filter.ics").exists();

    let shown = ok(&env, &["restore", "latest", "--all", "--dry-run"]);
    assert!(shown.contains("From today "), "{shown}");
    assert!(shown.contains("restore      3 missing tasks"), "{shown}");
    assert!(shown.contains("Replace water filter"), "{shown}");
    assert!(shown.contains("leave alone  1 changed since"), "{shown}");
    assert!(shown.contains("sync to all your devices"), "{shown}");
    assert!(!there());

    // No terminal to ask on.
    let o = run(&env, &["restore", &id, "--all"]);
    assert_eq!(o.status.code(), Some(2));
    assert!(
        String::from_utf8_lossy(&o.stderr).contains("--yes"),
        "{o:?}"
    );
    assert!(!there());

    let done = ok(&env, &["restore", &id, "--all", "--yes"]);
    let line = done
        .lines()
        .find(|l| l.starts_with("restored 3 tasks"))
        .unwrap();
    let op = line.split("tdo op undo ").nth(1).expect(line).trim();
    assert_eq!(
        fs::read(env.vdir().join("inbox/filter.ics")).unwrap(),
        original
    );
    assert!(ok(&env, &["list"]).contains("before-restore"));

    let again = ok(&env, &["restore", &id, "--all", "--yes"]);
    assert!(again.contains("nothing to restore"), "{again}");

    let undo = env.tdo_cmd().args(["op", "undo", op]).output().unwrap();
    assert!(undo.status.success(), "{undo:?}");
    assert!(!there());
}

#[test]
fn a_restore_needs_one_selection_and_names_what_is_blocked() {
    let env = env("[backup]\nenabled = false\n");
    let (id, _) = now(&env);
    lose(&env, &["u1", "u2"]);
    for bad in [
        vec!["restore", "latest"],
        vec!["restore", "latest", "--all", "--list", "Home"],
    ] {
        assert_eq!(run(&env, &bad).status.code(), Some(2), "{bad:?}");
    }
    // Something else is where u1 was.
    fs::write(env.vdir().join("inbox/u1.ics"), ics("other", "Other", "")).unwrap();
    let args = ["restore", "latest", "--task", "u1", "--task", "u2", "--yes"];
    let o = run(&env, &args);
    assert_eq!(o.status.code(), Some(1), "one was left out: {o:?}");
    let shown = out(&o);
    assert!(
        shown.contains("blocked      1 task") && shown.contains("Task 1: "),
        "{shown}"
    );
    assert!(shown.contains("restored 1 task"), "{shown}");
    let r = json(
        &env,
        &["restore", &id, "--task", "u2", "--dry-run", "--json"],
    );
    assert_eq!(r["preview"]["items"][0]["state"], "same");
}

#[test]
fn a_repair_names_each_kind_of_damage_and_how_to_undo_it() {
    let env = env("[backup]\nenabled = false\n");
    let (id, _) = now(&env);
    let put = |n: &str, text: String| {
        fs::write(env.vdir().join(format!("inbox/{n}.ics")), text).unwrap();
    };
    put("u1", ics("u1", "Renamed", ""));
    put("u2", ics("u2", "Task 2", "STATUS:COMPLETED\r\n"));
    let two = "DUE;VALUE=DATE:20261230\r\nDUE;VALUE=DATE:20261231\r\n";
    put("u3", ics("u3", "Task 3", two));
    put("u4", "BEGIN:VCAL".into());
    lose(&env, &["u5"]);

    // Every group says which option would bring it back.
    let shown = ok(&env, &["restore", &id, "--all", "--dry-run"]);
    for line in [
        "restore      1 missing task",
        "leave alone  1 changed since (--changed puts the old version back)",
        "leave alone  1 completed, reopened or repeated since (--changed with --rewind or --task",
        "leave alone  1 that Twydo can no longer edit (--replace-damaged",
        "leave alone  1 whose file cannot be read now (--replace-damaged",
    ] {
        assert!(shown.contains(line), "{line}: {shown}");
    }
    let o = run(&env, &["restore", &id, "--all", "--rewind", "--dry-run"]);
    assert_eq!(o.status.code(), Some(2), "{o:?}");

    let all = [
        "restore",
        &id,
        "--all",
        "--changed",
        "--rewind",
        "--replace-damaged",
        "--yes",
    ];
    let done = ok(&env, &all);
    for line in [
        "restore      1 missing task",
        "put back     1 changed since",
        "put back     1 completed, reopened or repeated since",
        "replace      1 that Twydo can no longer edit",
        "replace      1 whose file cannot be read now",
        "restored 5 tasks",
    ] {
        assert!(done.contains(line), "{line}: {done}");
    }
    assert!(done.contains("Task 3: "), "the reason: {done}");
    let op = done.split("tdo op undo ").nth(1).unwrap().trim();
    let undo = env.tdo_cmd().args(["op", "undo", op]).output().unwrap();
    assert!(undo.status.success(), "{undo:?}");
    let u4 = fs::read_to_string(env.vdir().join("inbox/u4.ics")).unwrap();
    assert_eq!(u4, "BEGIN:VCAL");
}
