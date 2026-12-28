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

// ---------------------------------------------------------------------------------------------
// Another list, and another backup folder
// ---------------------------------------------------------------------------------------------

const OFF: &str = "[backup]\nenabled = false\n";

fn add_list(env: &TestEnv, id: &str, name: &str) {
    fs::create_dir_all(env.vdir().join(id)).unwrap();
    fs::write(env.vdir().join(id).join("displayname"), name).unwrap();
}

fn stderr(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

fn ics_in(env: &TestEnv, list: &str) -> usize {
    let files = fs::read_dir(env.vdir().join(list)).unwrap();
    files
        .filter(|e| e.as_ref().unwrap().path().extension().is_some())
        .count()
}

#[test]
fn a_restore_into_another_list_says_where_and_what_stays() {
    let env = env(OFF);
    add_list(&env, "r1", "Recovered");
    let (id, _) = now(&env);
    lose(&env, &["u1", "u2"]);
    fs::write(env.vdir().join("inbox/u3.ics"), ics("u3", "Renamed", "")).unwrap();
    let args = ["restore", &id, "--list", "Home", "--to", "Recovered"];
    let shown = ok(&env, &[&args[..], &["--dry-run"]].concat());
    for line in [
        ", list Home, into Recovered:",
        &format!("backup {id}\n"),
        "restore      2 missing tasks",
        "leave alone  7 still in your tasks (--task copies one anyway)",
    ] {
        assert!(shown.contains(line), "{line}: {shown}");
    }
    assert_eq!(ics_in(&env, "r1"), 0);
    let done = ok(&env, &[&args[..], &["--yes"]].concat());
    assert!(done.contains("restored 2 tasks"), "{done}");
    assert_eq!(ics_in(&env, "r1"), 2);
    assert_eq!(ics_in(&env, "inbox"), 7);

    // Surviving tasks that are named: those changed since are told apart.
    let args = ["restore", &id, "--task", "u3", "--task", "u4", "--to", "r1"];
    let shown = ok(&env, &[&args[..], &["--yes"]].concat());
    for line in [
        ", into Recovered (r1):",
        "copy         1 still in your tasks, so you get a second one\n                 Task 4",
        "copy         1 as in the backup; the newer version stays where it is\n                 Task 3",
        "restored 2 tasks",
    ] {
        assert!(shown.contains(line), "{line}: {shown}");
    }
    let mine = fs::read_to_string(env.vdir().join("inbox/u3.ics")).unwrap();
    assert!(mine.contains("Renamed"));

    let o = run(&env, &["restore", &id, "--all", "--to", "Recovered"]);
    assert_eq!(o.status.code(), Some(2), "{o:?}");
}

#[test]
fn a_task_selection_from_several_lists_shows_the_list_of_each_and_every_blocked_task() {
    let env = env(OFF);
    add_list(&env, "r1", "Recovered");
    add_list(&env, "work", "Work");
    for i in 0..12 {
        let uid = format!("w{i}");
        let text = ics(&uid, &format!("Job {i}"), "");
        fs::write(env.vdir().join(format!("work/{uid}.ics")), text).unwrap();
    }
    let (id, dir) = now(&env);
    lose(&env, &["u1"]);
    fs::remove_file(env.vdir().join("work/w1.ics")).unwrap();
    let args = [
        "--task",
        "u1",
        "--task",
        "w1",
        "--to",
        "Recovered",
        "--dry-run",
    ];
    let shown = ok(&env, &[&["restore", id.as_str()], &args[..]].concat());
    assert!(shown.contains("Task 1 (Home)"), "{shown}");
    assert!(shown.contains("Job 1 (Work)"), "{shown}");

    // All tasks of the list have their file names taken.
    let mut store = dir.clone();
    store.pop();
    fs::remove_dir_all(env.vdir().join("work")).unwrap();
    add_list(&env, "work", "Work");
    for i in 0..12 {
        let text = ics(&format!("other{i}"), "Other", "");
        fs::write(env.vdir().join(format!("work/w{i}.ics")), text).unwrap();
    }
    let o = run(&env, &["restore", &id, "--list", "Work", "--dry-run"]);
    assert_eq!(o.status.code(), Some(1));
    let shown = out(&o);
    for i in 0..12 {
        assert!(shown.contains(&format!("Job {i}: another task")), "{shown}");
        assert!(shown.contains(&format!("[work/w{i}.ics]")), "{shown}");
    }
}

#[test]
fn a_new_account_is_rebuilt_from_a_folder_of_backups() {
    let old = env(OFF);
    add_list(&old, "empty", "Empty");
    let (id, dir) = now(&old);
    let store = dir.parent().unwrap().to_str().unwrap().to_string();

    let new = TestEnv::new(OFF);
    add_list(&new, "n1", "Home");
    for f in fs::read_dir(new.vdir().join("inbox")).unwrap() {
        fs::remove_file(f.unwrap().path()).unwrap();
    }
    let lists = ok(&new, &["list", &id, "--from", &store]);
    let lines: Vec<Vec<&str>> = lists
        .lines()
        .map(|l| l.split_whitespace().collect())
        .collect();
    assert_eq!(
        lines,
        [
            vec!["ID", "TASKS", "NAME"],
            vec!["empty", "0", "Empty"],
            vec!["inbox", "9", "Home"]
        ]
    );
    let args = ["restore", &id, "--list", "inbox", "--to", "Home"];
    let o = run(&new, &[&args[..], &["--dry-run"]].concat());
    assert!(stderr(&o).contains("no backup yet"), "{o:?}");

    let args = [&args[..], &["--from", &store]].concat();
    let shown = ok(&new, &[&args[..], &["--yes"]].concat());
    let real = fs::canonicalize(&store).unwrap();
    let place = format!("backup {id} in {}\n", real.display());
    assert!(shown.contains(&place), "{shown}");
    assert!(shown.contains("restored 9 tasks"), "{shown}");
    assert_eq!(ics_in(&new, "n1"), 9);

    // A path from where the command runs; the daemon runs elsewhere.
    let mut c = new.tdo_cmd();
    c.current_dir(dir.parent().unwrap().parent().unwrap());
    let name = dir.parent().unwrap().file_name().unwrap();
    let o = c.arg("backup").args(&args[..6]).arg("--from").arg(name);
    let o = o.output().unwrap();
    assert!(out(&o).contains("nothing to restore"), "{o:?}");
}

#[test]
fn the_lists_of_a_backup_are_shown_by_the_daemon_and_without_one() {
    let env = env(OFF);
    let (id, dir) = now(&env);
    let store = dir.parent().unwrap().to_str().unwrap().to_string();
    let by_daemon = json(&env, &["list", "latest", "--json"]);
    assert_eq!(by_daemon["lists"][0]["name"], "Home");
    assert_eq!(
        by_daemon,
        json(&env, &["list", &id, "--from", &store, "--json"])
    );
    env.stop_daemon();
    fs::write(env.config_path(), "broken = [").unwrap();
    fs::write(dir.join("data/inbox/displayname"), "Else").unwrap();
    let shown = ok(&env, &["list", &id, "--from", &store]);
    assert!(
        shown.contains("inbox") && shown.contains("its name is damaged"),
        "{shown}"
    );
}

/// Passes requests on to the daemon without the field `key`, as a daemon that ignores it sees
/// them, and answers without `asked` when that is the key.
fn older(env: &TestEnv, key: &'static str) -> PathBuf {
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::{UnixListener, UnixStream};
    let at = env.sock_dir.path().join(format!("older-{key}.sock"));
    let (listener, to) = (UnixListener::bind(&at).unwrap(), env.socket());
    std::thread::spawn(move || {
        for client in listener.incoming() {
            let (mut client, mut daemon) = (client.unwrap(), UnixStream::connect(&to).unwrap());
            let lines = BufReader::new(client.try_clone().unwrap()).lines();
            let back = BufReader::new(daemon.try_clone().unwrap()).lines();
            std::thread::spawn(move || {
                for mut line in back.map_while(Result::ok) {
                    if key == "asked" {
                        line = line.replace("\"asked\"", "\"unknown\"");
                    }
                    if writeln!(client, "{line}").is_err() {
                        break;
                    }
                }
            });
            std::thread::spawn(move || {
                for line in lines.map_while(Result::ok) {
                    let mut v: Value = serde_json::from_str(&line).unwrap();
                    if let Some(p) = v["params"].as_object_mut() {
                        p.remove(key);
                        if let Some(Value::Object(s)) = p.get_mut("selection") {
                            s.remove(key);
                        }
                    }
                    writeln!(daemon, "{v}").unwrap();
                }
            });
        }
    });
    at
}

#[test]
fn nothing_is_restored_by_a_daemon_that_ignores_what_was_asked() {
    let env = env(OFF);
    add_list(&env, "r1", "Recovered");
    let (id, dir) = now(&env);
    let store = dir.parent().unwrap().to_str().unwrap().to_string();
    lose(&env, &["u1"]);
    let sockets = ["to", "from", "asked"].map(|k| (k, older(&env, k)));
    let through = |key: &str, args: &[&str]| {
        let mut c = env.tdo_cmd();
        c.env(
            "TWYDO_SOCKET",
            &sockets.iter().find(|s| s.0 == key).unwrap().1,
        );
        c.args(["backup", "restore", &id]).args(args);
        c.output().unwrap()
    };
    let both = ["--list", "Home", "--to", "Recovered", "--from", &store];
    for (key, args) in [
        ("to", &both[..4]),
        ("from", &[&both[..2], &both[4..]].concat()),
    ] {
        for how in [&["--yes"][..], &["--dry-run"], &["--dry-run", "--json"]] {
            let o = through(key, &[args, how].concat());
            assert_eq!(o.status.code(), Some(2), "{key} {how:?}: {o:?}");
            assert!(stderr(&o).contains("older than this tdo"), "{o:?}");
            assert_eq!(out(&o), "", "nothing is shown that would mislead");
        }
    }
    assert!(!env.vdir().join("inbox/u1.ics").exists());
    assert_eq!(ics_in(&env, "r1"), 0);
    // With both asked for, one that is known does not make up for the other.
    for key in ["to", "from", "asked"] {
        let o = through(key, &[&both[..], &["--yes"]].concat());
        assert!(stderr(&o).contains("older than this tdo"), "{key}: {o:?}");
    }
    assert_eq!(ics_in(&env, "r1"), 0);
    // It has no such answer at all, but a plain restore needs none.
    let o = through("asked", &["--all", "--yes"]);
    assert!(out(&o).contains("restored 1 task"), "{o:?}");
}

#[test]
fn a_link_to_the_own_backups_is_said_and_works() {
    let env = env(OFF);
    let (id, dir) = now(&env);
    let link = env.root.path().join("link");
    std::os::unix::fs::symlink(dir.parent().unwrap(), &link).unwrap();
    lose(&env, &["u1"]);
    let link = link.to_str().unwrap();
    let done = ok(&env, &["restore", &id, "--all", "--from", link, "--yes"]);
    assert!(done.contains(", your own backups"), "{done}");
    assert!(done.contains("restored 1 task"), "{done}");
    assert!(ok(&env, &["list"]).contains("before-restore"));
}

#[test]
fn every_newer_original_is_named_also_when_its_copy_is_replaced() {
    let env = TestEnv::new(OFF);
    add_list(&env, "r1", "Recovered");
    for i in 0..12 {
        let text = ics(&format!("m{i}"), &format!("Many {i}"), "");
        fs::write(env.vdir().join(format!("inbox/m{i}.ics")), text).unwrap();
    }
    let (id, _) = now(&env);
    let mut args = vec!["restore".to_string(), id];
    for i in 0..12 {
        args.extend(["--task".into(), format!("m{i}")]);
    }
    args.extend(["--to", "Recovered", "--changed", "--replace-damaged"].map(String::from));
    let mut yes: Vec<&str> = args.iter().map(String::as_str).collect();
    yes.push("--yes");
    ok(&env, &yes);
    for (i, f) in fs::read_dir(env.vdir().join("r1")).unwrap().enumerate() {
        let path = f.unwrap().path();
        if path.extension().is_none() {
            continue;
        }
        let text = fs::read_to_string(&path).unwrap();
        // One copy is damaged, the others were edited.
        let text = match i {
            3 => "BEGIN:VCAL".to_string(),
            _ => text.replace("SUMMARY:", "SUMMARY:Copy of "),
        };
        fs::write(&path, text).unwrap();
    }
    for i in 0..12 {
        let text = ics(&format!("m{i}"), &format!("Newer {i}"), "");
        fs::write(env.vdir().join(format!("inbox/m{i}.ics")), text).unwrap();
    }
    *yes.last_mut().unwrap() = "--dry-run";
    let shown = ok(&env, &yes);
    let (_, rest) = shown
        .split_once("leave alone  12 newer in your tasks than what is put back")
        .unwrap_or_else(|| panic!("{shown}"));
    for i in 0..12 {
        let name = format!("Many {i}");
        let mut lines = rest.lines().map(|l| l.trim().split(':').next().unwrap());
        assert!(lines.any(|l| l == name), "{i}: {shown}");
    }
}

#[test]
fn tasks_from_two_lists_with_one_name_are_told_apart_by_the_id() {
    let env = env(OFF);
    add_list(&env, "r1", "Recovered");
    add_list(&env, "second", "Home");
    fs::write(env.vdir().join("second/x.ics"), ics("x", "Task 1", "")).unwrap();
    let (id, _) = now(&env);
    lose(&env, &["u1"]);
    fs::remove_file(env.vdir().join("second/x.ics")).unwrap();
    let args = [
        "--task",
        "u1",
        "--task",
        "x",
        "--to",
        "Recovered",
        "--dry-run",
    ];
    let shown = ok(&env, &[&["restore", id.as_str()], &args[..]].concat());
    for line in ["Task 1 (Home, inbox)", "Task 1 (Home, second)"] {
        assert!(shown.contains(line), "{line}: {shown}");
    }
}
