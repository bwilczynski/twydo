//! `tdo op` and startup recovery, driven through the built binary. Content is synthetic
//! (phase-0 fixtures from the isolated test account).

mod common;

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output};
use std::time::{Duration, Instant};

use common::Proc;

const TASK_E: &str = "44123b09407c4ea1adae8f2ecdb64d49";
const TASK_A: &str = "0a04f22aeb294b719633c978fe1975e5";

struct Env {
    dir: tempfile::TempDir,
    sock_dir: tempfile::TempDir,
    /// The isolated daemon, if started.
    daemon: std::cell::RefCell<Option<Proc>>,
}

impl Env {
    fn new() -> Env {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let vdir = root.join("vdir");
        fs::create_dir_all(vdir.join("list1")).unwrap();
        fs::create_dir_all(vdir.join("list2")).unwrap();
        for (uid, title, extra) in [
            (TASK_A, "Synthetic A", ""),
            (
                TASK_E,
                "Synthetic E",
                "DUE;VALUE=DATE:20261205\r\nRRULE:FREQ=MONTHLY;BYMONTHDAY=5\r\n",
            ),
        ] {
            fs::write(
                vdir.join("list1").join(format!("{uid}.ics")),
                synthetic_task(uid, title, extra),
            )
            .unwrap();
        }
        fs::create_dir_all(root.join("config/twydo")).unwrap();
        fs::write(
            root.join("config/twydo/config.toml"),
            format!(
                "vdir = \"{}\"\ntimezone = \"America/New_York\"\n[storage]\nformat = \"new\"\n",
                vdir.display()
            ),
        )
        .unwrap();
        Env {
            dir,
            sock_dir: common::short_socket_dir(),
            daemon: Default::default(),
        }
    }

    /// An env on the new storage format: one plain task `own-1` in `list1`.
    fn on_new_format() -> Env {
        let env = Env::new();
        let list1 = env.vdir().join("list1");
        fs::remove_dir_all(&list1).unwrap();
        fs::create_dir_all(&list1).unwrap();
        fs::write(
            list1.join("own-1.ics"),
            "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Synthetic//EN\r\nBEGIN:VTODO\r\n\
             UID:own-1\r\nSUMMARY:Synthetic plain\r\nEND:VTODO\r\nEND:VCALENDAR\r\n",
        )
        .unwrap();
        env
    }

    fn vdir(&self) -> PathBuf {
        self.dir.path().join("vdir")
    }

    fn state(&self) -> PathBuf {
        self.dir.path().join("state")
    }

    /// The per-vdir state dir `tdo` uses for this env's vdir (journal and lock).
    fn vdir_state(&self) -> PathBuf {
        twydo_core::store::vdir_state_dir(&self.state().join("twydo"), &self.vdir()).unwrap()
    }

    fn socket(&self) -> PathBuf {
        self.sock_dir.path().join("tdo.sock")
    }

    /// A `tdo` command in this env: its own config, state and socket (never the user's).
    fn cmd(&self) -> Command {
        let mut c = common::tdo_bin(
            &self.socket(),
            &self.dir.path().join("config"),
            &self.state(),
        );
        c.env("XDG_RUNTIME_DIR", self.sock_dir.path().join("run"))
            .env("HOME", self.dir.path());
        c
    }

    fn tdo(&self, args: &[&str]) -> Output {
        self.cmd().args(args).output().expect("run tdo")
    }

    /// Starts the isolated daemon unless one answers already, then waits for its socket.
    fn ensure_daemon(&self) {
        self.ensure_daemon_with();
    }

    fn ensure_daemon_with(&self) {
        if std::os::unix::net::UnixStream::connect(self.socket()).is_ok() {
            return;
        }
        let mut c = self.cmd();
        c.arg("daemon");
        c.stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        *self.daemon.borrow_mut() = Some(Proc(c.spawn().unwrap()));
        let deadline = Instant::now() + common::WAIT;
        while std::os::unix::net::UnixStream::connect(self.socket()).is_err() {
            assert!(Instant::now() < deadline, "daemon never listened");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// `tdo op <args>` against the isolated daemon.
    fn op(&self, args: &[&str]) -> Output {
        let mut a = vec!["op"];
        a.extend_from_slice(args);
        self.ensure_daemon();
        self.tdo(&a)
    }

    /// Spawns `tdo op <args>` with piped output.
    fn spawn_op(&self, args: &[&str]) -> std::process::Child {
        self.ensure_daemon();
        self.cmd()
            .arg("op")
            .args(args)
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap()
    }

    /// An in-process daemon so a test can hold its lane.
    fn in_process_daemon(&self) -> twydo_daemon::server::DaemonHandle {
        use twydo_daemon::server::{Daemon, DaemonOptions};
        let mut cfg =
            twydo_core::config::Config::load(&self.dir.path().join("config/twydo/config.toml"))
                .unwrap();
        cfg.state_dir = Some(self.state().join("twydo"));
        let mut opts = DaemonOptions::new(self.socket());
        opts.schedule = false;
        let instance = twydo_daemon::paths::instance_for(
            &self.dir.path().join("config/twydo/config.toml"),
            None,
        )
        .unwrap();
        let h = Daemon::start(cfg, instance, opts).expect("start");
        assert!(h.wait_ready(Duration::from_secs(10)), "not ready");
        h
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        self.stop_daemon();
    }
}

impl Env {
    /// Stops whatever daemon answers on this env's socket and waits for it to go.
    fn stop_daemon(&self) {
        use twydo_daemon::client::Client;
        if let Ok(raw) = Client::connect_raw(&self.socket()) {
            let _ = raw.caller().call_timeout::<_, serde_json::Value>(
                "daemon.shutdown",
                twydo_daemon::protocol::methods::ShutdownParams { when_idle: false },
                Duration::from_secs(5),
            );
            drop(raw);
            let deadline = Instant::now() + Duration::from_secs(5);
            while Client::connect_raw(&self.socket()).is_ok() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(20));
            }
        }
        // The socket closes before the daemon releases its vdir lock. Reap the
        // process we spawned before any caller tries to start a replacement.
        drop(self.daemon.borrow_mut().take());
    }
}

fn out(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn err(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

fn synthetic_task(uid: &str, title: &str, extra: &str) -> String {
    format!(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//synthetic//EN\r\nBEGIN:VTODO\r\n\
         UID:{uid}\r\nSUMMARY:{title}\r\n{extra}END:VTODO\r\nEND:VCALENDAR\r\n"
    )
}

fn list_files(env: &Env) -> std::collections::BTreeMap<String, Vec<u8>> {
    fs::read_dir(env.vdir().join("list1"))
        .unwrap()
        .map(|e| {
            let p = e.unwrap().path();
            (
                p.file_name().unwrap().to_str().unwrap().to_owned(),
                fs::read(p).unwrap(),
            )
        })
        .collect()
}

fn op_id_ok(s: &str) -> bool {
    let b = s.trim().as_bytes();
    b.len() == 25
        && b[..8].iter().all(u8::is_ascii_digit)
        && b[8] == b'T'
        && b[9..15].iter().all(u8::is_ascii_digit)
        && b[15] == b'Z'
        && b[16] == b'-'
        && b[17..]
            .iter()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
}

#[test]
fn op_complete_prints_op_id() {
    let env = Env::new();
    let before = fs::read_dir(env.vdir().join("list1")).unwrap().count();
    let o = env.op(&["complete", TASK_E]);
    assert!(o.status.success(), "{}", err(&o));
    assert!(op_id_ok(&out(&o)), "stdout was {:?}", out(&o));
    let after = fs::read_dir(env.vdir().join("list1")).unwrap().count();
    assert_eq!(after, before + 1, "completion keeps one history copy");

    let j = env.op(&["journal"]);
    assert!(j.status.success(), "{}", err(&j));
    let line = out(&j);
    assert!(line.contains(out(&o).trim()), "{line}");
    assert!(line.contains("complete  applied"), "{line}");
    assert!(line.contains(TASK_E), "{line}");
}

#[test]
fn op_journal_and_recover_run_on_empty_state() {
    let env = Env::new();
    let j = env.op(&["journal"]);
    assert!(j.status.success(), "{}", err(&j));
    assert_eq!(out(&j), "");
    let r = env.op(&["recover"]);
    assert!(r.status.success(), "{}", err(&r));
    assert!(out(&r).contains("resumed: 0"), "{}", out(&r));
    assert!(out(&r).contains("stuck: 0"), "{}", out(&r));
}

#[test]
fn op_edit_without_changes_is_usage_error() {
    let env = Env::new();
    let o = env.op(&["edit", TASK_A]);
    assert_eq!(o.status.code(), Some(2), "{}", err(&o));
}

#[test]
fn recover_runs_before_export() {
    let env = Env::new();
    let rel = format!("list1/{TASK_A}.ics");
    let before = fs::read_to_string(env.vdir().join(&rel)).unwrap();
    let title = before
        .lines()
        .find_map(|l| l.strip_prefix("SUMMARY:"))
        .unwrap()
        .to_string();
    let after = before.replacen(&format!("SUMMARY:{title}"), "SUMMARY:Recovered title", 1);
    assert_ne!(before, after);
    let id = "20261101T120000Z-abcdef12";
    let entry = serde_json::json!({
        "format": 1, "storage": "new",
        "id": id,
        "created": "2026-11-01T12:00:00Z",
        "kind": "edit",
        "uids": [TASK_A],
        "stage": "prepared",
        "inverse_of": null,
        "writes": [{"path": rel, "before": before, "after": after}],
    });
    let jdir = env.vdir_state().join("journal");
    fs::create_dir_all(&jdir).unwrap();
    fs::write(jdir.join(format!("{id}.json")), entry.to_string()).unwrap();

    let o = env.tdo(&["export-json"]);
    assert!(o.status.success(), "{}", err(&o));
    assert!(out(&o).contains("Recovered title"), "{}", out(&o));
    assert_eq!(fs::read_to_string(env.vdir().join(&rel)).unwrap(), after);
}

/// Readers take the shared vdir lock (spec §6): `export-json` waits while a writer holds the
/// exclusive lock.
#[test]
fn export_waits_for_writer_lock() {
    use std::time::{Duration, Instant};
    let env = Env::new();
    let sdir = env.vdir_state();
    fs::create_dir_all(&sdir).unwrap();
    let lock = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(sdir.join("vdir.lock"))
        .unwrap();
    lock.lock().unwrap();
    let mut child = env
        .cmd()
        .arg("export-json")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let start = Instant::now();
    while start.elapsed() < Duration::from_millis(700) {
        assert!(
            child.try_wait().unwrap().is_none(),
            "export-json finished while the exclusive lock was held"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    lock.unlock().unwrap();
    let status = child.wait().unwrap();
    assert!(status.success());
}

/// A Prepared entry whose `before` no longer matches the disk is stuck: readers warn and
/// still read, writes exit 1 until the entry is abandoned.
#[test]
fn stuck_entry_blocks_writes_until_abandoned() {
    let env = Env::new();
    let rel = format!("list1/{TASK_A}.ics");
    let disk = fs::read_to_string(env.vdir().join(&rel)).unwrap();
    let id = "20261101T120000Z-0badf00d";
    let entry = serde_json::json!({
        "format": 1, "storage": "new",
        "id": id,
        "created": "2026-11-01T12:00:00Z",
        "kind": "edit",
        "uids": [TASK_A],
        "stage": "prepared",
        "inverse_of": null,
        "writes": [{"path": rel, "before": "neither before", "after": "nor after"}],
    });
    let jdir = env.vdir_state().join("journal");
    fs::create_dir_all(&jdir).unwrap();
    fs::write(jdir.join(format!("{id}.json")), entry.to_string()).unwrap();

    let o = env.tdo(&["export-json"]);
    assert!(o.status.success(), "{}", err(&o));
    assert!(out(&o).contains(TASK_A), "export missing tasks");
    assert!(
        err(&o).contains("tdo: journal has unfinished operations; run 'tdo op journal'"),
        "{}",
        err(&o)
    );
    assert_eq!(fs::read_to_string(env.vdir().join(&rel)).unwrap(), disk);

    let e_file = env.vdir().join(format!("list1/{TASK_E}.ics"));
    let e_before = fs::read(&e_file).unwrap();
    let c = env.op(&["complete", TASK_E]);
    assert_eq!(c.status.code(), Some(1), "{}", err(&c));
    assert!(
        err(&c).contains("journal has unfinished operations"),
        "{}",
        err(&c)
    );
    assert_eq!(fs::read_to_string(env.vdir().join(&rel)).unwrap(), disk);
    assert_eq!(fs::read(&e_file).unwrap(), e_before);

    let a = env.op(&["abandon", id]);
    assert!(a.status.success(), "{}", err(&a));
    assert_eq!(out(&a).trim(), format!("abandoned {id}"));
    let c = env.op(&["complete", TASK_E]);
    assert!(c.status.success(), "{}", err(&c));
    assert!(op_id_ok(&out(&c)), "stdout was {:?}", out(&c));
    assert_ne!(fs::read(&e_file).unwrap(), e_before);
    // The abandoned entry's file is left as it was.
    assert_eq!(fs::read_to_string(env.vdir().join(&rel)).unwrap(), disk);
}

/// `tdo op` loads its snapshot under the shared vdir lock: `op check` waits while a writer
/// holds the exclusive lock, so it never judges a partly applied operation.
#[test]
fn op_snapshot_waits_for_writer_lock() {
    use std::time::{Duration, Instant};
    use twydo_core::store::fsio::VdirLock;
    let env = Env::new();
    let lock = VdirLock::exclusive(&env.vdir_state()).unwrap();
    let mut child = env
        .cmd()
        .args(["op", "check", TASK_E])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let start = Instant::now();
    while start.elapsed() < Duration::from_millis(300) {
        assert!(
            child.try_wait().unwrap().is_none(),
            "op check finished while the exclusive lock was held"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    drop(lock);
    let status = child.wait().unwrap();
    assert_eq!(status.code(), Some(0));
}

/// A missing vdir is reported as unreadable, not as a journal failure.
#[test]
fn missing_vdir_reports_only_read_error() {
    let env = Env::new();
    let missing = env.dir.path().join("no-such-vdir");
    let o = env.tdo(&["--vdir", missing.to_str().unwrap(), "export-json"]);
    assert_eq!(o.status.code(), Some(2), "{}", err(&o));
    assert!(err(&o).contains("no-such-vdir"), "{}", err(&o));
    assert!(!err(&o).contains("journal recovery failed"), "{}", err(&o));
}

#[test]
fn op_journal_shows_synced() {
    let env = Env::new();
    let id = out(&env.op(&["complete", TASK_E])).trim().to_string();
    let j = out(&env.op(&["journal"]));
    assert!(j.lines().next().unwrap().ends_with("pending"), "{j}");

    let journal = twydo_core::store::journal::Journal::open(&env.vdir_state()).unwrap();
    let at = chrono::DateTime::parse_from_rfc3339("2026-11-02T08:30:00Z")
        .unwrap()
        .with_timezone(&chrono::Utc);
    journal.mark_synced(&id, at).unwrap();
    let j = out(&env.op(&["journal"]));
    assert!(
        j.lines()
            .next()
            .unwrap()
            .ends_with("synced 2026-11-02T08:30:00Z"),
        "{j}"
    );
}

#[test]
fn complete_parent_needs_all_flag() {
    let env = Env::new();
    let task = |uid: &str, title: &str, extra: &str| {
        format!(
            "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//synthetic//EN\r\nBEGIN:VTODO\r\n\
             UID:{uid}\r\nSUMMARY:{title}\r\n{extra}STATUS:NEEDS-ACTION\r\nEND:VTODO\r\nEND:VCALENDAR\r\n"
        )
    };
    let dir = env.vdir().join("list1");
    fs::write(dir.join("fam-p.ics"), task("fam-p", "Synthetic parent", "")).unwrap();
    for n in ["fam-1", "fam-2"] {
        fs::write(
            dir.join(format!("{n}.ics")),
            task(n, "Synthetic item", "RELATED-TO:fam-p\r\n"),
        )
        .unwrap();
    }
    let o = env.op(&["complete", "fam-p"]);
    assert_eq!(o.status.code(), Some(1), "{}", err(&o));
    assert!(
        err(&o)
            .contains("\"Synthetic parent\" has 2 open subtasks; pass --all to complete them too"),
        "{}",
        err(&o)
    );
    let o = env.op(&["complete", "fam-p", "--all"]);
    assert!(o.status.success(), "{}", err(&o));
}

#[test]
fn complete_parent_with_one_item_uses_the_singular() {
    let env = Env::new();
    let dir = env.vdir().join("list1");
    let task = |uid: &str, extra: &str| {
        format!(
            "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//synthetic//EN\r\nBEGIN:VTODO\r\n\
             UID:{uid}\r\nSUMMARY:Synthetic {uid}\r\n{extra}STATUS:NEEDS-ACTION\r\nEND:VTODO\r\nEND:VCALENDAR\r\n"
        )
    };
    fs::write(dir.join("one-p.ics"), task("one-p", "")).unwrap();
    fs::write(dir.join("one-1.ics"), task("one-1", "RELATED-TO:one-p\r\n")).unwrap();
    let o = env.op(&["complete", "one-p"]);
    assert_eq!(o.status.code(), Some(1), "{}", err(&o));
    assert!(
        err(&o).contains("has 1 open subtask; pass --all"),
        "{}",
        err(&o)
    );
}

/// The text of the one vdir file whose summary is `title`.
fn file_titled(env: &Env, title: &str) -> String {
    for e in fs::read_dir(env.vdir().join("list1")).unwrap() {
        let s = fs::read_to_string(e.unwrap().path()).unwrap();
        if s.contains(&format!("SUMMARY:{title}\r\n")) || s.contains(&format!("SUMMARY:{title}\n"))
        {
            return s;
        }
    }
    panic!("no file titled {title}");
}

fn write_checklist(env: &Env) {
    fs::write(
        env.vdir().join("list1/cl-p.ics"),
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//synthetic//EN\r\nBEGIN:VTODO\r\n\
         UID:cl-p\r\nSUMMARY:Synthetic list\r\n\
         STATUS:NEEDS-ACTION\r\nEND:VTODO\r\nEND:VCALENDAR\r\n",
    )
    .unwrap();
}

#[test]
fn clone_prints_the_operation_and_its_undo_removes_it() {
    let env = Env::new();
    write_checklist(&env);
    let before = list_files(&env);
    let o = env.op(&["clone", "cl-p"]);
    assert_eq!(o.status.code(), Some(0), "{}", err(&o));
    assert!(op_id_ok(&out(&o)), "stdout was {:?}", out(&o));
    assert_eq!(list_files(&env).len(), before.len() + 1);
    let o = env.op(&["undo", out(&o).trim()]);
    assert!(o.status.success(), "{}", err(&o));
    assert_eq!(list_files(&env), before);

    let o = env.op(&["clone", "nothing"]);
    assert_eq!(o.status.code(), Some(1));
    assert!(err(&o).contains("task not found"), "{}", err(&o));
}

/// `cl-p` with one open subtask, `cl-s`.
fn write_family(env: &Env) {
    write_checklist(env);
    fs::write(
        env.vdir().join("list1/cl-s.ics"),
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//synthetic//EN\r\nBEGIN:VTODO\r\n\
         UID:cl-s\r\nSUMMARY:Synthetic step\r\nRELATED-TO;RELTYPE=PARENT:cl-p\r\n\
         END:VTODO\r\nEND:VCALENDAR\r\n",
    )
    .unwrap();
}

#[test]
fn cancel_asks_for_all_and_reopen_takes_it_back() {
    let env = Env::new();
    write_family(&env);
    let read = |uid: &str| fs::read_to_string(env.vdir().join(format!("list1/{uid}.ics"))).unwrap();
    let before = [read("cl-p"), read("cl-s")];
    let o = env.op(&["cancel", "cl-p"]);
    assert_eq!(o.status.code(), Some(1));
    let want = "\"Synthetic list\" has 1 open subtask; pass --all to cancel them too";
    assert!(err(&o).contains(want), "{}", err(&o));
    assert_eq!([read("cl-p"), read("cl-s")], before);

    let o = env.op(&["cancel", "cl-p", "--all"]);
    assert!(o.status.success(), "{}", err(&o));
    assert!(op_id_ok(&out(&o)), "stdout was {:?}", out(&o));
    for uid in ["cl-p", "cl-s"] {
        assert!(read(uid).contains("STATUS:CANCELLED"), "{}", read(uid));
        assert!(read(uid).contains("X-TWYDO-CANCELLED:"), "{}", read(uid));
    }
    let o = env.op(&["reopen", "cl-p"]);
    assert!(o.status.success(), "{}", err(&o));
    for uid in ["cl-p", "cl-s"] {
        assert!(!read(uid).contains("CANCELLED"), "{}", read(uid));
    }
}

#[test]
fn complete_can_cancel_the_rest() {
    let env = Env::new();
    write_family(&env);
    let read = |uid: &str| fs::read_to_string(env.vdir().join(format!("list1/{uid}.ics"))).unwrap();
    let o = env.op(&["complete", "cl-p", "--all", "--cancel-rest"]);
    assert_eq!(o.status.code(), Some(2), "{}", err(&o));
    let o = env.op(&["complete", "cl-p", "--cancel-rest"]);
    assert!(o.status.success(), "{}", err(&o));
    assert!(
        read("cl-p").contains("STATUS:COMPLETED"),
        "{}",
        read("cl-p")
    );
    assert!(
        read("cl-s").contains("STATUS:CANCELLED"),
        "{}",
        read("cl-s")
    );
}

/// The clone waits for a sync, and `--wait` for the clone.
#[test]
fn clone_waits_behind_a_sync() {
    use twydo_daemon::server::lane::LongKind;
    let env = Env::new();
    write_checklist(&env);
    let d = env.in_process_daemon();
    let before = list_files(&env).len();
    let lock = d.hold_long(LongKind::Test);
    let child = env.spawn_op(&["clone", "cl-p", "--wait"]);
    std::thread::sleep(Duration::from_millis(1000));
    assert_eq!(list_files(&env).len(), before);
    drop(lock);
    let o = child.wait_with_output().unwrap();
    assert!(op_id_ok(&out(&o)), "{} {}", out(&o), err(&o));
    assert_eq!(list_files(&env).len(), before + 1);
}

#[test]
fn add_item_under_checklist() {
    let env = Env::new();
    write_checklist(&env);
    let o = env.op(&[
        "add",
        "--list",
        "list1",
        "--title",
        "Synthetic item",
        "--parent",
        "cl-p",
    ]);
    assert!(o.status.success(), "{}", err(&o));
    assert!(file_titled(&env, "Synthetic item").contains("RELATED-TO;RELTYPE=PARENT:cl-p"));
}

#[test]
fn add_with_repeat() {
    let env = Env::new();
    let o = env.op(&[
        "add",
        "--list",
        "list1",
        "--title",
        "Synthetic rep",
        "--due",
        "2026-12-05",
        "--repeat",
        "monthly",
    ]);
    assert!(o.status.success(), "{}", err(&o));
    assert!(file_titled(&env, "Synthetic rep").contains("RRULE:FREQ=MONTHLY"));
    // A repeat needs an explicit start or due anchor.
    let o = env.op(&[
        "add",
        "--list",
        "list1",
        "--title",
        "Synthetic undated",
        "--repeat",
        "monthly",
    ]);
    assert_eq!(o.status.code(), Some(1), "{}", err(&o));
}

#[test]
fn edit_repeat_bad_text_exits_2() {
    let env = Env::new();
    let o = env.op(&["edit", TASK_E, "--repeat", "every blue moon"]);
    assert_eq!(o.status.code(), Some(2), "{}", err(&o));
    assert!(err(&o).starts_with("tdo: "), "{}", err(&o));
    assert!(err(&o).len() > 10, "{}", err(&o));
}

/// Changes a task's file by a byte-visible property, as another device's edit would.
fn touch_task_file(env: &Env, uid: &str) {
    let file = env.vdir().join(format!("list1/{uid}.ics"));
    let text = fs::read_to_string(&file).unwrap();
    let changed = text.replacen("END:VTODO", "X-TEST-OTHER-DEVICE:1\r\nEND:VTODO", 1);
    assert_ne!(text, changed);
    fs::write(&file, changed).unwrap();
}

/// Waits until the daemon has recorded `n` refusals nobody has seen.
fn wait_unshown(env: &Env, n: usize) {
    let deadline = Instant::now() + common::WAIT;
    loop {
        if let Some(q) = twydo_core::store::queue::Queue::existing(&env.vdir_state())
            && q.unshown().unwrap().len() == n
        {
            return;
        }
        assert!(Instant::now() < deadline, "no {n} unshown refusals");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn op_during_a_long_job_is_queued() {
    use twydo_daemon::server::lane::LongKind;
    let env = Env::new();
    let d = env.in_process_daemon();
    let lock = d.hold_long(LongKind::Test);
    let start = Instant::now();
    let o = env.op(&["complete", TASK_E]);
    assert!(start.elapsed() < Duration::from_secs(5));
    assert_eq!(o.status.code(), Some(0), "{}", err(&o));
    assert!(
        out(&o).starts_with("queued (a sync is running): "),
        "{}",
        out(&o)
    );
    let queued = fs::read_dir(env.vdir_state().join("queue"))
        .unwrap()
        .filter(|e| {
            e.as_ref()
                .unwrap()
                .path()
                .extension()
                .is_some_and(|x| x == "json")
        })
        .count();
    assert_eq!(queued, 1);
    drop(lock);
}

#[test]
fn op_wait_reports_the_outcome() {
    use twydo_daemon::server::lane::LongKind;
    let env = Env::new();
    let d = env.in_process_daemon();
    let lock = d.hold_long(LongKind::Test);
    let child = env.spawn_op(&["complete", TASK_E, "--wait"]);
    std::thread::sleep(Duration::from_millis(1000));
    drop(lock);
    let o = child.wait_with_output().unwrap();
    assert_eq!(o.status.code(), Some(0), "{}", err(&o));
    assert!(
        err(&o).contains("waiting for the sync to finish (queued "),
        "{}",
        err(&o)
    );
    assert!(op_id_ok(&out(&o)), "stdout was {:?}", out(&o));
    let j = env.op(&["journal"]);
    assert!(out(&j).contains(out(&o).trim()), "{}", out(&j));
}

#[test]
fn op_wait_reports_a_refusal() {
    use twydo_daemon::server::lane::LongKind;
    let env = Env::new();
    let d = env.in_process_daemon();
    let lock = d.hold_long(LongKind::Test);
    let child = env.spawn_op(&["complete", TASK_E, "--wait"]);
    std::thread::sleep(Duration::from_millis(1000));
    touch_task_file(&env, TASK_E);
    drop(lock);
    let o = child.wait_with_output().unwrap();
    assert_eq!(o.status.code(), Some(1), "{}", err(&o));
    assert!(err(&o).contains("Not saved"), "{}", err(&o));
    assert_eq!(out(&o), "");
    // the waiter showed it: nothing is repeated later
    let j = env.op(&["journal"]);
    assert!(!err(&j).contains("Not saved"), "{}", err(&j));
}

#[test]
fn op_prints_unshown_refusals_once() {
    use twydo_daemon::server::lane::LongKind;
    let env = Env::new();
    let d = env.in_process_daemon();
    let lock = d.hold_long(LongKind::Test);
    let o = env.op(&["complete", TASK_E]);
    assert!(out(&o).starts_with("queued"), "{}", out(&o));
    touch_task_file(&env, TASK_E);
    drop(lock);
    wait_unshown(&env, 1);
    let queue = twydo_core::store::queue::Queue::existing(&env.vdir_state()).unwrap();
    let pending = queue.unshown().unwrap();
    let before = serde_json::to_value(&pending).unwrap();
    let private_label = &pending[0].item.label;
    // Permission reports must not disclose task labels or consume the notification.
    {
        let report = env.op(&["check", TASK_E]);
        assert_eq!(report.status.code(), Some(0), "{}", err(&report));
        assert!(!err(&report).contains("Not saved"), "{}", err(&report));
        assert!(!err(&report).contains(private_label), "{}", err(&report));
        assert!(!out(&report).contains(private_label), "{}", out(&report));
        assert_eq!(
            serde_json::to_value(queue.unshown().unwrap()).unwrap(),
            before
        );
    }
    // The next ordinary operation reports it once.
    let first = env.op(&["journal"]);
    assert!(err(&first).contains("Not saved"), "{}", err(&first));
    let second = env.op(&["journal"]);
    assert!(!err(&second).contains("Not saved"), "{}", err(&second));
}

#[test]
fn op_prints_refusals_of_ended_cli_sessions_once() {
    use twydo_daemon::server::lane::LongKind;
    let env = Env::new();
    let d = env.in_process_daemon();
    let lock = d.hold_long(LongKind::Test);
    // This session ends when `tdo` exits; its queued write is refused afterwards.
    let o = env.op(&["edit", TASK_A, "--title", "Renamed"]);
    assert!(out(&o).starts_with("queued"), "{}", out(&o));
    touch_task_file(&env, TASK_A);
    drop(lock);
    wait_unshown(&env, 1);
    let first = env.op(&["edit", TASK_E, "--title", "Other"]);
    assert!(first.status.success(), "{}", err(&first));
    assert_eq!(
        err(&first).matches("Not saved").count(),
        1,
        "{}",
        err(&first)
    );
    let second = env.op(&["journal"]);
    assert!(!err(&second).contains("Not saved"), "{}", err(&second));
}

/// The daemon is killed while a queued write waits behind a sleeping sync; the daemon that
/// replaces it applies the write and the waiting `tdo op --wait` prints the journal id.
#[test]
fn op_wait_survives_a_daemon_restart() {
    use twydo_daemon::client::Client;
    use twydo_daemon::protocol::sync::SyncRunParams;
    let env = Env::new();
    let release = env.dir.path().join("release");
    let running = env.dir.path().join("running");
    let fake = env.dir.path().join("sleeper.sh");
    common::write_script(
        &fake,
        &format!(
            ": > '{}'; while [ ! -f '{}' ]; do sleep 0.1; done",
            running.display(),
            release.display()
        ),
    );
    fs::OpenOptions::new()
        .append(true)
        .open(env.dir.path().join("config/twydo/config.toml"))
        .and_then(|mut f| {
            use std::io::Write;
            write!(
                f,
                "[sync]\n{}command = \"{}\"\nmetasync = false\n",
                common::SYNC_KEYS,
                fake.display()
            )
        })
        .unwrap();
    // Automatic sync off: only the `sync.run` below runs the script.
    let sdir = twydo_core::store::bind_vdir_state(&env.state().join("twydo"), &env.vdir()).unwrap();
    fs::create_dir_all(sdir.join("sync")).unwrap();
    fs::write(sdir.join("sync/off"), "").unwrap();

    env.ensure_daemon_with();
    let cfg_path = env.dir.path().join("config/twydo/config.toml");
    let hello = twydo_daemon::protocol::methods::HelloParams {
        client: "test".into(),
        version: env!("CARGO_PKG_VERSION").into(),
        protocol: twydo_daemon::PROTOCOL,

        session: None,
        instance: twydo_daemon::paths::instance_for(&cfg_path, None).unwrap(),
    };
    let deadline = Instant::now() + common::WAIT;
    let raw = loop {
        match Client::connect(&env.socket(), hello.clone()) {
            Ok((c, _)) => break c,
            Err(e) => {
                assert!(Instant::now() < deadline, "no daemon: {e}");
                std::thread::sleep(Duration::from_millis(50));
            }
        }
    };
    let started = loop {
        let r: Result<serde_json::Value, _> = raw.call(
            "sync.run",
            SyncRunParams {
                request_id: "t-sync".into(),
                force_delete: vec![],
                discover: false,
            },
        );
        match r {
            Ok(v) => break v,
            Err(e) if e.to_string() == "the daemon is starting" => {
                std::thread::sleep(Duration::from_millis(50))
            }
            Err(e) => panic!("sync.run: {e}"),
        }
    };
    let _ = started;
    // `sync.run` answers once the job is recorded, before the runner takes the lane; until
    // the script runs, the edit could still be applied directly instead of queued.
    let deadline = Instant::now() + common::WAIT;
    while !running.exists() {
        assert!(Instant::now() < deadline, "the sync never started");
        std::thread::sleep(Duration::from_millis(20));
    }

    let child = env.spawn_op(&["edit", TASK_A, "--title", "Queued title", "--wait"]);
    let qdir = env.vdir_state().join("queue");
    let deadline = Instant::now() + common::WAIT;
    while !fs::read_dir(&qdir).is_ok_and(|d| {
        d.filter_map(Result::ok)
            .any(|e| e.path().extension().is_some_and(|x| x == "json"))
    }) {
        assert!(Instant::now() < deadline, "the write was never queued");
        std::thread::sleep(Duration::from_millis(20));
    }
    // kill -9 the daemon, let the sync script finish, and bring a daemon back.
    {
        let mut d = env.daemon.borrow_mut();
        let p = d.as_mut().unwrap();
        p.0.kill().unwrap();
        p.0.wait().unwrap();
    }
    drop(raw);
    fs::write(&release, "").unwrap();
    env.ensure_daemon_with();
    let o = child.wait_with_output().unwrap();
    assert_eq!(o.status.code(), Some(0), "{}", err(&o));
    assert!(op_id_ok(&out(&o)), "stdout was {:?}", out(&o));
    let after = fs::read_to_string(env.vdir().join(format!("list1/{TASK_A}.ics"))).unwrap();
    assert!(after.contains("SUMMARY:Queued title"), "{after}");
}

/// `tdo op` never opens `config.toml` itself: with the file unreadable the daemon still
/// serves it.
#[test]
fn op_never_opens_the_config_file() {
    use std::os::unix::fs::PermissionsExt;
    let env = Env::new();
    env.ensure_daemon_with();
    // Wait until the daemon is ready, then take the file away.
    let ready = env.tdo(&["op", "journal"]);
    assert!(ready.status.success(), "{}", err(&ready));
    let cfg = env.dir.path().join("config/twydo/config.toml");
    fs::set_permissions(&cfg, fs::Permissions::from_mode(0o000)).unwrap();
    let o = env.tdo(&["op", "edit", TASK_A, "--title", "Without config"]);
    fs::set_permissions(&cfg, fs::Permissions::from_mode(0o644)).unwrap();
    assert!(o.status.success(), "{}", err(&o));
    assert!(op_id_ok(&out(&o)), "stdout was {:?}", out(&o));
}

/// With `config.toml` unreadable the daemon still serves every read-only command.
#[test]
fn read_only_commands_never_open_the_config_file() {
    use std::os::unix::fs::PermissionsExt;
    let env = Env::new();
    env.ensure_daemon();
    let ready = env.tdo(&["op", "journal"]);
    assert!(ready.status.success(), "{}", err(&ready));
    let cfg = env.dir.path().join("config/twydo/config.toml");
    fs::set_permissions(&cfg, fs::Permissions::from_mode(0o000)).unwrap();
    let outs: Vec<(&str, Output)> = [
        vec!["export-json"],
        vec!["conflicts"],
        vec!["op", "check", TASK_E],
    ]
    .into_iter()
    .map(|a| (a[0], env.tdo(&a)))
    .collect();
    fs::set_permissions(&cfg, fs::Permissions::from_mode(0o644)).unwrap();
    for (name, o) in &outs {
        assert!(o.status.success(), "{name}: {}", err(o));
    }
}

/// `status` needs `[sync]`; its own test checks that it too works without the file.
#[test]
fn status_never_opens_the_config_file() {
    use std::os::unix::fs::PermissionsExt;
    let env = Env::new();
    let cfg = env.dir.path().join("config/twydo/config.toml");
    let mut text = fs::read_to_string(&cfg).unwrap();
    text.push_str("\n[sync]\nurl = \"https://dav.example.test/alice/\"\nusername = \"alice\"\npassword_command = [\"true\"]\ncommand = \"/nonexistent/vdirsyncer\"\n");
    fs::write(&cfg, text).unwrap();
    env.ensure_daemon();
    let ready = env.tdo(&["op", "journal"]);
    assert!(ready.status.success(), "{}", err(&ready));
    fs::set_permissions(&cfg, fs::Permissions::from_mode(0o000)).unwrap();
    let o = env.tdo(&["status"]);
    fs::set_permissions(&cfg, fs::Permissions::from_mode(0o644)).unwrap();
    assert!(o.status.success(), "{}", err(&o));
    assert!(out(&o).contains("last sync: never"), "{}", out(&o));
}

/// `check`, `export-json` and `status` warn on stderr when journal recovery left stuck entries.
#[test]
fn read_only_commands_warn_about_a_stuck_journal() {
    let env = Env::new();
    let cfg = env.dir.path().join("config/twydo/config.toml");
    let mut text = fs::read_to_string(&cfg).unwrap();
    text.push_str("\n[sync]\nurl = \"https://dav.example.test/alice/\"\nusername = \"alice\"\npassword_command = [\"true\"]\ncommand = \"/nonexistent/vdirsyncer\"\n");
    fs::write(&cfg, text).unwrap();
    let rel = format!("list1/{TASK_A}.ics");
    let id = "20261101T120000Z-0badf00d";
    let entry = serde_json::json!({
        "format": 1, "storage": "new", "id": id, "created": "2026-11-01T12:00:00Z", "kind": "edit",
        "uids": [TASK_A], "stage": "prepared", "inverse_of": null,
        "writes": [{"path": rel, "before": "neither before", "after": "nor after"}],
    });
    let jdir = env.vdir_state().join("journal");
    fs::create_dir_all(&jdir).unwrap();
    fs::write(jdir.join(format!("{id}.json")), entry.to_string()).unwrap();
    env.ensure_daemon();
    for args in [vec!["export-json"], vec!["status"]] {
        let o = env.tdo(&args);
        assert!(o.status.success(), "{args:?}: {}", err(&o));
        assert!(
            err(&o).contains("tdo: journal has unfinished operations; run 'tdo op journal'"),
            "{args:?}: {}",
            err(&o)
        );
    }
    let o = env.op(&["check", TASK_E]);
    assert!(!err(&o).contains("journal has unfinished"), "{}", err(&o));
}

#[test]
fn delete_plain_parent_exits_1_without_writing() {
    let env = Env::new();
    // A plain task with a child remains refused and writes no bytes.
    let plain = "synthetic-cap2-plain";
    let plain_child = "synthetic-cap2-plain-child";
    fs::write(
        env.vdir().join(format!("list1/{plain}.ics")),
        synthetic_task(plain, "Synthetic cap2 plain", "STATUS:NEEDS-ACTION\r\n"),
    )
    .unwrap();
    fs::write(
        env.vdir().join(format!("list1/{plain_child}.ics")),
        synthetic_task(
            plain_child,
            "Synthetic cap2 plain child",
            &format!("RELATED-TO:{plain}\r\nSTATUS:NEEDS-ACTION\r\n"),
        ),
    )
    .unwrap();
    let before = list_files(&env);
    let o = env.tdo(&["op", "delete", plain]);
    assert_eq!(o.status.code(), Some(1), "{}", err(&o));
    assert!(err(&o).contains("open subtask"), "{}", err(&o));
    assert_eq!(list_files(&env), before);
}

#[test]
fn move_cli_preserves_repeat_and_maps_destination_flag() {
    let env = Env::new();
    fs::write(
        env.vdir().join("list1/gate-yearly.ics"),
        synthetic_task(
            "gate-yearly",
            "Synthetic yearly",
            "DUE;VALUE=DATE:20261205\r\nRRULE:FREQ=YEARLY;BYMONTH=12;BYMONTHDAY=5\r\n",
        ),
    )
    .unwrap();
    let relocated = env.tdo(&["op", "move", "gate-yearly", "--to", "list2"]);
    assert!(relocated.status.success(), "{}", err(&relocated));
    assert!(!env.vdir().join("list1/gate-yearly.ics").exists());
    let moved = env.tdo(&["op", "move", TASK_A, "--to", "list2"]);
    assert!(moved.status.success(), "{}", err(&moved));
    assert!(!env.vdir().join(format!("list1/{TASK_A}.ics")).exists());
    let files: Vec<_> = fs::read_dir(env.vdir().join("list2")).unwrap().collect();
    assert_eq!(files.len(), 2);
}

#[test]
fn reparent_cli_maps_flags_and_undo_restores_bytes() {
    let e = Env::new();
    let before = list_files(&e);
    let moved = e.op(&["reparent", TASK_A, "--list", "list1", "--parent", TASK_E]);
    assert!(moved.status.success(), "{}", err(&moved));
    let path = e.vdir().join(format!("list1/{TASK_A}.ics"));
    assert!(
        fs::read_to_string(path)
            .unwrap()
            .contains(&format!("RELATED-TO;RELTYPE=PARENT:{TASK_E}"))
    );
    let id = out(&moved).trim().to_owned();
    let undone = e.op(&["undo", &id]);
    assert!(undone.status.success(), "{}", err(&undone));
    assert_eq!(list_files(&e), before);
}

#[test]
fn edit_cli_maps_title_and_notes_on_closed_recurring_checklist() {
    let env = Env::new();
    let list = env.vdir().join("list1");
    fs::remove_dir_all(&list).unwrap();
    fs::create_dir(&list).unwrap();
    let uid = "twydo-p8-c29-b";
    let path = list.join(format!("{uid}.ics"));
    let before = synthetic_task(
        uid,
        "Synthetic recurring",
        "STATUS:COMPLETED\r\nCOMPLETED:20261210T120000Z\r\nDUE;VALUE=DATE:20261205\r\nRRULE:FREQ=MONTHLY;BYMONTHDAY=5\r\n",
    );
    fs::write(&path, &before).unwrap();
    let bad = env.tdo(&["op", "edit", uid, "--title", "   "]);
    assert!(!bad.status.success());
    assert_eq!(fs::read_to_string(&path).unwrap(), before);
    let edited = env.tdo(&[
        "op",
        "edit",
        uid,
        "--title",
        "New title",
        "--notes",
        "New notes",
    ]);
    assert!(edited.status.success(), "{}", err(&edited));
    let after = fs::read_to_string(&path).unwrap();
    assert!(after.contains("SUMMARY:New title"));
    assert!(after.contains("DESCRIPTION:New notes"));
    assert!(after.contains("STATUS:COMPLETED"));
    assert!(after.contains("RRULE:FREQ=MONTHLY"));
    let held = |raw: &str| {
        let mut cal = twydo_core::ical::parse(raw.as_bytes()).unwrap();
        let todo = cal.root.children_named_mut("VTODO").next().unwrap();
        for prop in ["SUMMARY", "DESCRIPTION", "DTSTAMP", "LAST-MODIFIED"] {
            todo.remove_props(prop);
        }
        twydo_core::ical::serialize(&cal)
    };
    assert_eq!(held(&before), held(&after));
}

/// Entries of `op journal`, one line each.
fn journal_lines(env: &Env) -> Vec<String> {
    let j = env.op(&["journal"]);
    assert!(j.status.success(), "{}", err(&j));
    out(&j).lines().map(str::to_string).collect()
}

#[test]
fn op_add_resent_after_a_lost_answer_applies_once() {
    let env = Env::new();
    env.ensure_daemon();
    let (proxy, submitted) =
        common::lossy_proxy(env.socket(), env.sock_dir.path(), common::Lose::First);
    let o = env
        .cmd()
        .env("TWYDO_SOCKET", &proxy)
        .args(["op", "add", "--list", "list1", "--title", "Synthetic lost"])
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", err(&o));
    assert!(op_id_ok(&out(&o)), "stdout was {:?}", out(&o));
    let ids = submitted.lock().unwrap().clone();
    assert_eq!(ids.len(), 2, "{ids:?}");
    assert_eq!(ids[0], ids[1], "the resend must reuse the request id");
    let n = fs::read_dir(env.vdir().join("list1"))
        .unwrap()
        .filter_map(|e| fs::read_to_string(e.unwrap().path()).ok())
        .filter(|t| t.contains("SUMMARY:Synthetic lost"))
        .count();
    assert_eq!(n, 1, "the task was created once");
    let journal = journal_lines(&env);
    assert_eq!(
        journal.iter().filter(|l| l.contains("create")).count(),
        1,
        "{journal:?}"
    );
}

#[test]
fn op_add_with_no_answer_reports_an_unknown_outcome() {
    let env = Env::new();
    env.ensure_daemon();
    let (proxy, submitted) =
        common::lossy_proxy(env.socket(), env.sock_dir.path(), common::Lose::All);
    let o = env
        .cmd()
        .env("TWYDO_SOCKET", &proxy)
        .env("TDO_RECONNECT_FOR_MS", "2000")
        .args([
            "op",
            "add",
            "--list",
            "list1",
            "--title",
            "Synthetic silent",
        ])
        .output()
        .unwrap();
    assert_eq!(o.status.code(), Some(2), "{}", err(&o));
    let e = err(&o);
    assert!(e.contains("may have been applied"), "{e}");
    assert!(e.contains("request "), "{e}");
    assert!(!e.contains("try again"), "{e}");
    assert!(!submitted.lock().unwrap().is_empty());
}

#[test]
fn op_add_lost_before_receipt_then_daemon_restart() {
    let env = Env::new();
    env.ensure_daemon();
    let (proxy, submitted, gate) = common::dropping_proxy(env.socket(), env.sock_dir.path());
    let child = env
        .cmd()
        .env("TWYDO_SOCKET", &proxy)
        .env("TDO_RECONNECT_FOR_MS", "20000")
        .args([
            "op",
            "add",
            "--list",
            "list1",
            "--title",
            "Synthetic restart",
        ])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(20);
    while submitted.lock().unwrap().is_empty() {
        assert!(Instant::now() < deadline, "no submit seen");
        std::thread::sleep(Duration::from_millis(20));
    }
    // The first submit never reached the daemon; restart it (a new epoch and session).
    env.stop_daemon();
    *env.daemon.borrow_mut() = None;
    env.ensure_daemon();
    gate.store(true, std::sync::atomic::Ordering::SeqCst);
    let o = child.wait_with_output().unwrap();
    let e = err(&o);
    assert!(!e.contains("unknown session"), "{e}");
    assert!(!e.contains("reconnect"), "{e}");
    let ids = submitted.lock().unwrap().clone();
    assert!(ids.len() >= 2, "{ids:?}");
    assert!(ids.iter().all(|i| *i == ids[0]), "same request id: {ids:?}");
    let n = fs::read_dir(env.vdir().join("list1"))
        .unwrap()
        .filter_map(|e| fs::read_to_string(e.unwrap().path()).ok())
        .filter(|t| t.contains("SUMMARY:Synthetic restart"))
        .count();
    match o.status.code() {
        Some(0) => assert_eq!(n, 1, "applied once"),
        Some(1) => {
            assert_eq!(n, 0, "a refusal creates nothing");
            assert!(e.contains("reload and try again"), "{e}");
        }
        c => panic!("exit {c:?}: {e}"),
    }
}

#[test]
fn op_status_reports_an_applied_request() {
    let env = Env::new();
    env.ensure_daemon();
    let (proxy, submitted) =
        common::lossy_proxy(env.socket(), env.sock_dir.path(), common::Lose::First);
    let o = env
        .cmd()
        .env("TWYDO_SOCKET", &proxy)
        .args([
            "op",
            "add",
            "--list",
            "list1",
            "--title",
            "Synthetic status",
        ])
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", err(&o));
    let rid = submitted.lock().unwrap()[0].clone();
    let s = env.tdo(&["op", "status", &rid]);
    assert_eq!(s.status.code(), Some(0), "{}", err(&s));
    assert_eq!(out(&s).trim(), format!("applied {}", out(&o).trim()));
}

#[test]
fn op_status_reports_a_queued_request() {
    use twydo_daemon::server::lane::LongKind;
    let env = Env::new();
    let d = env.in_process_daemon();
    let lock = d.hold_long(LongKind::Test);
    let (proxy, submitted) =
        common::lossy_proxy(env.socket(), env.sock_dir.path(), common::Lose::First);
    let o = env
        .cmd()
        .env("TWYDO_SOCKET", &proxy)
        .args(["op", "complete", TASK_E])
        .output()
        .unwrap();
    assert!(out(&o).starts_with("queued"), "{}", out(&o));
    let rid = submitted.lock().unwrap()[0].clone();
    let s = env.tdo(&["op", "status", &rid]);
    assert_eq!(s.status.code(), Some(0), "{}", err(&s));
    assert_eq!(out(&s).trim(), "pending");
    drop(lock);
}

#[test]
fn op_status_reports_a_sync_job() {
    use twydo_daemon::client::Client;
    use twydo_daemon::protocol::sync::SyncRunParams;
    let env = Env::new();
    let fake = env.dir.path().join("quick.sh");
    common::write_script(&fake, "exit 0");
    let cfg_path = env.dir.path().join("config/twydo/config.toml");
    fs::OpenOptions::new()
        .append(true)
        .open(&cfg_path)
        .and_then(|mut f| {
            use std::io::Write;
            write!(
                f,
                "[sync]\n{}command = \"{}\"\nmetasync = false\n",
                common::SYNC_KEYS,
                fake.display()
            )
        })
        .unwrap();
    let sdir = twydo_core::store::bind_vdir_state(&env.state().join("twydo"), &env.vdir()).unwrap();
    fs::create_dir_all(sdir.join("sync")).unwrap();
    fs::write(sdir.join("sync/off"), "").unwrap();
    env.ensure_daemon_with();
    let hello = twydo_daemon::protocol::methods::HelloParams {
        client: "test".into(),
        version: env!("CARGO_PKG_VERSION").into(),
        protocol: twydo_daemon::PROTOCOL,

        session: None,
        instance: twydo_daemon::paths::instance_for(&cfg_path, None).unwrap(),
    };
    let (raw, _) = Client::connect(&env.socket(), hello).unwrap();
    let deadline = Instant::now() + common::WAIT;
    loop {
        let r: Result<serde_json::Value, _> = raw.call(
            "sync.run",
            SyncRunParams {
                request_id: "t-status-sync".into(),
                force_delete: vec![],
                discover: false,
            },
        );
        match r {
            Ok(_) => break,
            Err(e) if e.to_string() == "the daemon is starting" => {
                assert!(Instant::now() < deadline);
                std::thread::sleep(Duration::from_millis(50))
            }
            Err(e) => panic!("sync.run: {e}"),
        }
    }
    let s = env.tdo(&["op", "status", "t-status-sync"]);
    assert_eq!(s.status.code(), Some(0), "{}", err(&s));
    let line = out(&s);
    assert!(
        ["queued", "running", "finished", "failed: ", "interrupted"]
            .iter()
            .any(|p| line.starts_with(p)),
        "{line}"
    );
}

#[test]
fn op_status_of_an_unknown_request_exits_1() {
    let env = Env::new();
    let o = env.op(&["status", "no-such-request"]);
    assert_eq!(o.status.code(), Some(1), "{}", err(&o));
    assert!(
        err(&o).contains(
            "no record of request no-such-request: only task writes and syncs are looked up; it may not have reached the daemon, or may still be applied"
        ),
        "{}",
        err(&o)
    );
    assert!(out(&o).is_empty());
}

/// Runs `args` through a proxy that swallows every answer to `method`; returns stderr.
fn silent_stderr(method: &'static str, args: &[&str]) -> String {
    let env = Env::new();
    env.ensure_daemon();
    let (proxy, submitted) =
        common::lossy_proxy_for(env.socket(), env.sock_dir.path(), common::Lose::All, method);
    let o = env
        .cmd()
        .env("TWYDO_SOCKET", &proxy)
        .env("TDO_RECONNECT_FOR_MS", "1500")
        .args(args)
        .output()
        .unwrap();
    assert_eq!(o.status.code(), Some(2), "{}", err(&o));
    assert!(!submitted.lock().unwrap().is_empty());
    err(&o)
}

#[test]
fn set_auto_with_no_answer_names_tdo_status() {
    let e = silent_stderr("sync.set_auto", &["sync", "off"]);
    assert!(
        e.contains("automatic sync may already be off (request "),
        "{e}"
    );
    assert!(
        e.contains("check with tdo status; running it again is safe"),
        "{e}"
    );
    assert!(!e.contains("tdo op status"), "{e}");
}

#[test]
fn resolve_with_no_answer_names_tdo_conflicts() {
    let e = silent_stderr(
        "conflicts.resolve",
        &["conflicts", "resolve", "c-1", "--keep", "local"],
    );
    assert!(
        e.contains("the choice may have been recorded (request "),
        "{e}"
    );
    assert!(
        e.contains("check with tdo conflicts; choosing again is safe"),
        "{e}"
    );
    assert!(!e.contains("tdo op status"), "{e}");
}

#[test]
fn abandon_with_no_answer_names_op_journal() {
    let e = silent_stderr("journal.abandon", &["op", "abandon", "op-1"]);
    assert!(e.contains("op-1 may already be abandoned (request "), "{e}");
    assert!(
        e.contains("check with tdo op journal; running it again is safe"),
        "{e}"
    );
    assert!(!e.contains("tdo op status"), "{e}");
}

#[test]
fn edit_sets_and_removes_an_alert() {
    let file_of = |env: &Env| env.vdir().join(format!("list1/{TASK_A}.ics"));
    let env = Env::new();
    let o = env.op(&[
        "edit",
        TASK_A,
        "--due",
        "2026-12-05T10:00",
        "--alert",
        "1h30m",
    ]);
    assert!(o.status.success(), "{}", err(&o));
    let f = fs::read_to_string(file_of(&env)).unwrap();
    assert!(f.contains("TRIGGER;RELATED=END:-PT90M"), "{f}");
    assert_eq!(f.matches("BEGIN:VALARM").count(), 1, "{f}");
    let o = env.op(&["edit", TASK_A, "--no-alert"]);
    assert!(o.status.success(), "{}", err(&o));
    let f = fs::read_to_string(file_of(&env)).unwrap();
    assert!(!f.contains("BEGIN:VALARM"), "{f}");
}

#[test]
fn edit_rejects_bad_alert() {
    let env = Env::new();
    let o = env.op(&["edit", TASK_A, "--alert", "15x"]);
    assert_eq!(o.status.code(), Some(2), "{}", err(&o));
    assert!(
        err(&o).contains(twydo_core::alertinput::EXAMPLES),
        "{}",
        err(&o)
    );
    let o = env.op(&["edit", TASK_A, "--alert", "15m", "--no-alert"]);
    assert_eq!(o.status.code(), Some(2), "{}", err(&o));
}

#[test]
fn edit_sets_start_time() {
    let env = Env::new();
    let o = env.op(&["edit", TASK_A, "--start", "2026-11-25T10:00"]);
    assert!(o.status.success(), "{}", err(&o));
    let f = fs::read_to_string(env.vdir().join(format!("list1/{TASK_A}.ics")))
        .unwrap()
        .replace("\r\n ", "");
    // 2Do's encoding: the wall-clock start read as UTC (2026-11-25T10:00:00Z).
    assert!(f.contains("DTSTART:20261125T100000"), "{f}");
}

// ---- the new storage format ----

#[test]
fn new_format_add_keeps_a_start_only_repeat_on_its_start() {
    let env = Env::on_new_format();
    let o = env.op(&[
        "add",
        "--list",
        "list1",
        "--title",
        "Synthetic start only",
        "--start",
        "2027-03-05",
        "--repeat",
        "weekly",
    ]);
    assert!(o.status.success(), "{}", err(&o));
    let f = file_titled(&env, "Synthetic start only");
    assert!(
        f.contains("RRULE:FREQ=WEEKLY") && f.contains("DTSTART"),
        "{f}"
    );
    assert!(!f.contains("DUE"), "no due date is made up: {f}");
}

#[test]
fn new_format_add_with_a_repeat_and_no_date_gets_the_editors_refusal() {
    let env = Env::on_new_format();
    let o = env.op(&[
        "add",
        "--list",
        "list1",
        "--title",
        "Synthetic undated",
        "--repeat",
        "weekly",
    ]);
    assert!(!o.status.success(), "{}", out(&o));
    assert!(
        err(&o).contains("set a due or start date first"),
        "{}",
        err(&o)
    );
    assert!(fs::read_dir(env.vdir().join("list1")).unwrap().count() == 1);
}

#[test]
fn new_format_notices_go_to_stderr_and_the_id_stays_on_stdout() {
    let env = Env::on_new_format();
    let o = env.op(&[
        "edit",
        "own-1",
        "--due",
        "2027-04-01",
        "--start",
        "2027-03-30T09:00",
    ]);
    assert!(o.status.success(), "{}", err(&o));
    assert!(
        err(&o).contains("tdo: The start time was dropped: the due date has no time."),
        "{}",
        err(&o)
    );
    let id = out(&o);
    let id = id.trim();
    assert!(!id.is_empty() && !id.contains(' '), "{id:?}");
}

#[test]
fn complete_without_all_names_subtasks() {
    let env = Env::on_new_format();
    let list1 = env.vdir().join("list1");
    let task = |uid: &str, parent: &str| {
        format!(
            "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Synthetic//EN\r\nBEGIN:VTODO\r\n\
             UID:{uid}\r\nSUMMARY:Synthetic {uid}\r\n{parent}END:VTODO\r\nEND:VCALENDAR\r\n"
        )
    };
    fs::write(list1.join("fam-p.ics"), task("fam-p", "")).unwrap();
    for n in ["fam-1", "fam-2"] {
        fs::write(
            list1.join(format!("{n}.ics")),
            task(n, "RELATED-TO:fam-p\r\n"),
        )
        .unwrap();
    }
    let o = env.op(&["complete", "fam-p"]);
    assert_eq!(o.status.code(), Some(1), "{}", err(&o));
    assert!(
        err(&o)
            .contains("\"Synthetic fam-p\" has 2 open subtasks; pass --all to complete them too"),
        "{}",
        err(&o)
    );
    let o = env.op(&["complete", "fam-p", "--all"]);
    assert!(o.status.success(), "{}", err(&o));
}

#[test]
fn delete_without_all_names_subtasks() {
    let env = Env::on_new_format();
    let list1 = env.vdir().join("list1");
    let task = |uid: &str, parent: &str| {
        format!(
            "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Synthetic//EN\r\nBEGIN:VTODO\r\n\
             UID:{uid}\r\nSUMMARY:Synthetic {uid}\r\n{parent}END:VTODO\r\nEND:VCALENDAR\r\n"
        )
    };
    fs::write(list1.join("fam-p.ics"), task("fam-p", "")).unwrap();
    for n in ["fam-1", "fam-2"] {
        fs::write(
            list1.join(format!("{n}.ics")),
            task(n, "RELATED-TO:fam-p\r\n"),
        )
        .unwrap();
    }
    let o = env.op(&["delete", "fam-p"]);
    assert_eq!(o.status.code(), Some(1), "{}", err(&o));
    assert!(
        err(&o).contains("\"Synthetic fam-p\" has 2 open subtasks; pass --all to delete them too"),
        "{}",
        err(&o)
    );
    assert!(list1.join("fam-p.ics").exists(), "nothing was deleted");
    let o = env.op(&["delete", "fam-p", "--all"]);
    assert!(o.status.success(), "{}", err(&o));
    assert!(!list1.join("fam-p.ics").exists());
}

#[test]
fn op_check_reports_the_structural_reason_without_writing() {
    let env = Env::on_new_format();
    let plain = env.op(&["check", "own-1"]);
    assert!(plain.status.success(), "{}", err(&plain));
    assert_eq!(out(&plain).trim(), "writable");
    env.stop_daemon();
    let path = env.vdir().join("list1/own-1.ics");
    let before = fs::read_to_string(&path).unwrap().replace(
        "END:VTODO",
        "X-2DOAPP-METADATA:@tasktype:checklist\r\nEND:VTODO",
    );
    fs::write(&path, &before).unwrap();
    let blocked = env.op(&["check", "own-1"]);
    assert!(blocked.status.success(), "{}", err(&blocked));
    let line = out(&blocked);
    assert!(line.starts_with("read-only: "), "{line}");
    assert!(line.contains("2Do"), "{line}");
    assert_eq!(fs::read_to_string(path).unwrap(), before);
}

#[test]
fn only_this_moves_one_occurrence() {
    let env = Env::new();
    let file = env.vdir().join(format!("list1/{TASK_E}.ics"));
    let o = env.op(&["edit", TASK_E, "--due", "2026-12-03", "--only-this"]);
    assert!(o.status.success(), "{}", err(&o));
    let s = fs::read_to_string(&file).unwrap();
    assert!(s.contains("BYMONTHDAY=5"), "{s}");
    assert!(s.contains("X-TWYDO-SERIES-DUE"), "{s}");
    // Without the flag the series moves.
    let o = env.op(&["edit", TASK_E, "--due", "2026-12-10"]);
    assert!(o.status.success(), "{}", err(&o));
    let s = fs::read_to_string(&file).unwrap();
    assert!(s.contains("BYMONTHDAY=10"), "{s}");
    assert!(!s.contains("X-TWYDO-SERIES-DUE"), "{s}");
}

#[test]
fn only_this_goes_with_a_new_due_and_no_new_rule() {
    let env = Env::new();
    let before = list_files(&env);
    let due = ["--due", "2026-12-03"];
    for args in [
        vec![],
        vec!["--title", "x"],
        vec!["--clear-due"],
        [&due[..], &["--repeat", "weekly"]].concat(),
        [&due[..], &["--no-repeat"]].concat(),
    ] {
        let o = env.tdo(&[&["op", "edit", TASK_E, "--only-this"], &args[..]].concat());
        assert_eq!(o.status.code(), Some(2), "{args:?}: {}", err(&o));
    }
    assert_eq!(list_files(&env), before);
}

#[test]
fn only_this_goes_with_an_interval() {
    let env = Env::new();
    let o = env.op(&[
        "edit",
        TASK_E,
        "--due",
        "2026-12-03",
        "--only-this",
        "--every",
        "2",
    ]);
    assert!(o.status.success(), "{}", err(&o));
}

#[test]
fn edit_due_reads_the_time_in_the_configured_zone() {
    let env = Env::on_new_format();
    let path = env.vdir().join("list1/own-1.ics");
    let before = fs::read_to_string(&path).unwrap();
    let extra = "DUE;TZID=Europe/Warsaw:20261205T100000\r\nRRULE:FREQ=MONTHLY;BYMONTHDAY=5\r\n";
    fs::write(
        &path,
        before.replace("END:VTODO", &format!("{extra}END:VTODO")),
    )
    .unwrap();
    // New York is configured: 20:00 there is 02:00 the next day in Warsaw.
    let o = env.op(&["edit", "own-1", "--due", "2026-12-07T20:00", "--only-this"]);
    assert!(o.status.success(), "{}", err(&o));
    let s = fs::read_to_string(&path).unwrap();
    assert!(s.contains("DUE;TZID=Europe/Warsaw:20261208T020000"), "{s}");
    assert!(s.contains("BYMONTHDAY=5"), "{s}");
    let o = env.op(&["edit", "own-1", "--due", "2026-12-07T20:00"]);
    assert!(o.status.success(), "{}", err(&o));
    let s = fs::read_to_string(&path).unwrap();
    assert!(s.contains("DUE;TZID=Europe/Warsaw:20261208T020000"), "{s}");
    assert!(s.contains("BYMONTHDAY=8"), "{s}");
    assert!(!s.contains("X-TWYDO-SERIES-DUE"), "{s}");
}

const REPEAT_UID: &str = "own-rep";

/// The new format with a monthly task `own-rep` carrying one field of each kind.
fn with_repeating_fields() -> Env {
    let env = Env::on_new_format();
    fs::write(
        task_path(&env, REPEAT_UID),
        synthetic_task(
            REPEAT_UID,
            "Synthetic bill",
            "DUE;VALUE=DATE:20261205\r\nRRULE:FREQ=MONTHLY;BYMONTHDAY=5\r\n\
             X-TWYDO-FIELD;X-NAME=Supplier;X-PER=SERIES:Synthetic Co\r\n\
             X-TWYDO-FIELD;X-NAME=Amount;X-PER=OCCURRENCE:10\r\n",
        ),
    )
    .unwrap();
    env
}

fn task_path(env: &Env, uid: &str) -> PathBuf {
    env.vdir().join(format!("list1/{uid}.ics"))
}

fn task_text(env: &Env, uid: &str) -> String {
    fs::read_to_string(task_path(env, uid))
        .unwrap()
        .replace("\r\n ", "")
}

fn exported(env: &Env, uid: &str) -> serde_json::Value {
    env.ensure_daemon();
    let o = env.tdo(&["export-json"]);
    assert!(o.status.success(), "{}", err(&o));
    let doc: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    doc["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["uid"] == uid)
        .unwrap_or_else(|| panic!("no task {uid}"))
        .clone()
}

fn journal_len(env: &Env) -> usize {
    out(&env.op(&["journal"])).lines().count()
}

#[test]
fn op_edit_writes_several_fields_as_one_undoable_edit() {
    let env = with_repeating_fields();
    let before = fs::read(task_path(&env, REPEAT_UID)).unwrap();
    let o = env.op(&[
        "edit",
        REPEAT_UID,
        "--this-time",
        "Amount=214.50 PLN",
        "--every-time",
        "Customer no=7",
        "--remove-field",
        "Supplier",
        "--this-time",
        "Invoice=FV 12",
    ]);
    assert!(o.status.success(), "{}", err(&o));
    let id = out(&o).trim().to_string();
    assert!(op_id_ok(&id), "{id}");
    assert_eq!(journal_len(&env), 1);
    assert_eq!(
        exported(&env, REPEAT_UID)["fields"],
        serde_json::json!([
            {"name": "Amount", "value": "214.50 PLN", "per": "occurrence"},
            {"name": "Customer no", "value": "7", "per": "series"},
            {"name": "Invoice", "value": "FV 12", "per": "occurrence"},
        ])
    );
    let o = env.op(&["undo", &id]);
    assert!(o.status.success(), "{}", err(&o));
    assert_eq!(fs::read(task_path(&env, REPEAT_UID)).unwrap(), before);
}

#[test]
fn a_removal_makes_room_for_a_new_field() {
    let env = Env::on_new_format();
    let fields: String = (0..20)
        .map(|i| format!("X-TWYDO-FIELD;X-NAME=F{i};X-PER=SERIES:v\r\n"))
        .collect();
    fs::write(
        task_path(&env, "own-full"),
        synthetic_task("own-full", "Synthetic full", &fields),
    )
    .unwrap();
    let o = env.op(&[
        "edit",
        "own-full",
        "--every-time",
        "New=1",
        "--remove-field",
        "F0",
    ]);
    assert!(o.status.success(), "{}", err(&o));
    let text = task_text(&env, "own-full");
    assert!(
        text.contains("X-NAME=New;") && !text.contains("X-NAME=F0;"),
        "{text}"
    );
}

#[test]
fn op_add_takes_fields() {
    let env = Env::on_new_format();
    let o = env.op(&[
        "add",
        "--list",
        "list1",
        "--title",
        "Synthetic new",
        "--this-time",
        "Amount=1",
        "--every-time",
        "Supplier=Synthetic Co",
    ]);
    assert!(o.status.success(), "{}", err(&o));
    let text = file_titled(&env, "Synthetic new").replace("\r\n ", "");
    let every = text.find("X-NAME=Supplier;X-PER=SERIES:Synthetic Co");
    let this = text.find("X-NAME=Amount;X-PER=OCCURRENCE:1");
    assert!(every.is_some() && every < this, "{text}");
}

#[test]
fn a_value_may_contain_an_equals_sign() {
    let env = Env::on_new_format();
    let o = env.op(&["edit", "own-1", "--this-time", "Query=a=b"]);
    assert!(o.status.success(), "{}", err(&o));
    let task = exported(&env, "own-1");
    assert_eq!(task["fields"][0]["name"], "Query");
    assert_eq!(task["fields"][0]["value"], "a=b");
    assert_eq!(task["occurrence"], serde_json::Value::Null);
}

#[test]
fn field_usage_errors_exit_2() {
    let env = Env::on_new_format();
    let before = list_files(&env);
    let edit = |extra: &[&str]| {
        let mut args = vec!["edit", "own-1"];
        args.extend_from_slice(extra);
        env.op(&args)
    };
    let cases: [&[&str]; 6] = [
        &["--this-time", "Amount"],
        &["--every-time", "Amount"],
        &["--this-time", "Amount=1", "--this-time", "amount=2"],
        &["--this-time", "Amount=1", "--every-time", "AMOUNT =2"],
        &["--every-time", "Amount=1", "--remove-field", "amount"],
        &["--title", "Synthetic other", "--occurrence", "abc"],
    ];
    for args in cases {
        let o = edit(args);
        assert_eq!(o.status.code(), Some(2), "{args:?}: {}", err(&o));
        assert!(err(&o).starts_with("tdo: "), "{args:?}: {}", err(&o));
    }
    let o = env.op(&[
        "add",
        "--list",
        "list1",
        "--title",
        "Synthetic new",
        "--this-time",
        "A=1",
        "--every-time",
        "a=2",
    ]);
    assert_eq!(o.status.code(), Some(2), "{}", err(&o));
    assert_eq!(list_files(&env), before);
}

#[test]
fn an_edit_for_a_completed_occurrence_exits_1() {
    let env = with_repeating_fields();
    // Never advanced: no option needed, and "" says the same.
    let o = env.op(&[
        "edit",
        REPEAT_UID,
        "--this-time",
        "Amount=11",
        "--occurrence",
        "",
    ]);
    assert!(o.status.success(), "{}", err(&o));
    assert!(env.op(&["complete", REPEAT_UID]).status.success());
    let first = exported(&env, REPEAT_UID)["occurrence"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(env.op(&["complete", REPEAT_UID]).status.success());
    let second = exported(&env, REPEAT_UID)["occurrence"]
        .as_str()
        .unwrap()
        .to_string();
    assert_ne!(first, second);
    let before = fs::read(task_path(&env, REPEAT_UID)).unwrap();

    const HINT: &str = "tdo: this task has repeated; pass --occurrence with the \"occurrence\" \
                        from tdo export-json\n";
    let guarded: [&[&str]; 4] = [
        &["--this-time", "Amount=12"],
        &["--this-time", "Invoice=1"],
        &["--every-time", "Amount=12"],
        &["--remove-field", "Amount"],
    ];
    for args in guarded {
        let mut all = vec!["edit", REPEAT_UID];
        all.extend_from_slice(args);
        let o = env.op(&all);
        assert_eq!(o.status.code(), Some(1), "{args:?}: {}", err(&o));
        assert_eq!(err(&o), HINT, "{args:?}");
        for stale in ["", first.as_str()] {
            let mut with = all.clone();
            with.extend_from_slice(&["--occurrence", stale]);
            let o = env.op(&with);
            assert_eq!(o.status.code(), Some(1), "{with:?}: {}", err(&o));
            assert!(err(&o).contains("now completed"), "{with:?}: {}", err(&o));
        }
    }
    assert_eq!(fs::read(task_path(&env, REPEAT_UID)).unwrap(), before);
    assert_eq!(exported(&env, REPEAT_UID)["fields"][1]["value"], "");

    let o = env.op(&[
        "edit",
        REPEAT_UID,
        "--this-time",
        "Amount=12",
        "--occurrence",
        &second,
    ]);
    assert!(o.status.success(), "{}", err(&o));
    assert_eq!(exported(&env, REPEAT_UID)["fields"][1]["value"], "12");
}

#[test]
fn the_stamp_of_another_days_next_occurrence_is_refused() {
    use twydo_core::edit::own::{Closing, Repeated, close_repeating};
    let env = Env::on_new_format();
    let text = synthetic_task(
        REPEAT_UID,
        "Synthetic bill",
        "DUE;VALUE=DATE:20261228\r\nRRULE:FREQ=DAILY\r\nX-TWYDO-REPEAT-FROM:COMPLETION\r\n\
         X-TWYDO-FIELD;X-NAME=Amount;X-PER=OCCURRENCE:10\r\n",
    );
    fs::write(task_path(&env, REPEAT_UID), &text).unwrap();
    // The same completion made on another day elsewhere.
    let then = chrono::DateTime::parse_from_rfc3339("2020-01-01T12:00:00Z").unwrap();
    let other = close_repeating(
        &twydo_core::ical::parse(text.as_bytes()).unwrap(),
        Closing::Done,
        then.to_utc(),
        chrono_tz::America::New_York,
        "copy",
    )
    .unwrap();
    let Repeated::Advanced { live, .. } = other else {
        panic!("{other:?}")
    };
    let live = String::from_utf8(twydo_core::ical::serialize(&live)).unwrap();
    let other = live
        .lines()
        .find_map(|l| l.strip_prefix("X-TWYDO-OCCURRENCE:"))
        .unwrap();
    assert!(env.op(&["complete", REPEAT_UID]).status.success());
    let before = fs::read(task_path(&env, REPEAT_UID)).unwrap();

    let edit = [
        "edit",
        REPEAT_UID,
        "--this-time",
        "Amount=12",
        "--occurrence",
    ];
    let o = env.op(&[&edit[..], &[other]].concat());
    assert_eq!(o.status.code(), Some(1), "{}", err(&o));
    assert!(err(&o).contains("now completed"), "{}", err(&o));
    assert_eq!(fs::read(task_path(&env, REPEAT_UID)).unwrap(), before);
}

#[test]
fn an_every_time_edit_needs_no_occurrence() {
    let env = with_repeating_fields();
    assert!(env.op(&["complete", REPEAT_UID]).status.success());
    for args in [
        ["--every-time", "Supplier=Synthetic Two"],
        ["--every-time", "Customer no=7"],
        ["--remove-field", "supplier"],
    ] {
        let o = env.op(&["edit", REPEAT_UID, args[0], args[1]]);
        assert!(o.status.success(), "{args:?}: {}", err(&o));
    }
}

#[test]
fn a_bad_last_field_writes_nothing() {
    let env = Env::on_new_format();
    let before = list_files(&env);
    let o = env.op(&[
        "edit",
        "own-1",
        "--title",
        "Synthetic renamed",
        "--every-time",
        "Good=1",
        "--this-time",
        "Bad:name=2",
    ]);
    assert_eq!(o.status.code(), Some(1), "{}", err(&o));
    assert!(err(&o).contains("field name"), "{}", err(&o));
    let o = env.op(&[
        "add",
        "--list",
        "list1",
        "--title",
        "Synthetic new",
        "--every-time",
        "Good=1",
        "--this-time",
        "Bad:name=2",
    ]);
    assert_eq!(o.status.code(), Some(1), "{}", err(&o));
    assert!(err(&o).contains("field name"), "{}", err(&o));
    assert_eq!(list_files(&env), before);
    assert_eq!(journal_len(&env), 0);
}

#[test]
fn an_unclear_or_doubled_field_of_a_repeated_task_gets_the_right_refusal() {
    let env = Env::on_new_format();
    fs::write(
        task_path(&env, "own-odd"),
        synthetic_task(
            "own-odd",
            "Synthetic odd",
            "X-TWYDO-FIELD;X-NAME=Odd;X-PER=SOMETIMES:1\r\n\
             X-TWYDO-FIELD;X-NAME=Twice;X-PER=OCCURRENCE:2\r\n\
             X-TWYDO-FIELD;X-NAME=Twice;X-PER=SERIES:3\r\n\
             X-TWYDO-OCCURRENCE:first\r\n",
        ),
    )
    .unwrap();
    let before = list_files(&env);
    // Where the stamp would not help, the daemon's own reason is shown.
    for (option, arg, reason) in [
        ("--remove-field", "Odd", "is unclear"),
        ("--remove-field", "Twice", "is unclear"),
        ("--this-time", "Twice=4", "two fields are named"),
        ("--every-time", "Twice=4", "two fields are named"),
        // A kind given to an unclear field is a change of kind.
        ("--every-time", "Odd=4", "pass --occurrence"),
        ("--this-time", "Odd=4", "pass --occurrence"),
    ] {
        let o = env.op(&["edit", "own-odd", option, arg]);
        assert_eq!(o.status.code(), Some(1), "{option} {arg}: {}", err(&o));
        assert!(err(&o).contains(reason), "{option} {arg}: {}", err(&o));
    }
    assert_eq!(list_files(&env), before);
}

#[test]
fn op_add_and_edit_tags() {
    let env = Env::on_new_format();
    let o = env.op(&[
        "add",
        "--list",
        "list1",
        "--title",
        "Synthetic new",
        "--tag",
        "#invoice",
        "--tag",
        "pay later",
        "--tag",
        "Invoice",
    ]);
    assert!(o.status.success(), "{}", err(&o));
    let text = file_titled(&env, "Synthetic new").replace("\r\n ", "");
    assert!(text.contains("CATEGORIES:invoice,pay later\r\n"), "{text}");

    let edit = |extra: &[&str]| {
        let mut args = vec!["edit", "own-1"];
        args.extend_from_slice(extra);
        env.op(&args)
    };
    let o = edit(&["--tag", "one", "--tag", "ONE", "--tag", "#two"]);
    assert!(o.status.success(), "{}", err(&o));
    assert!(op_id_ok(out(&o).trim()), "{}", out(&o));
    assert_eq!(
        exported(&env, "own-1")["tags"],
        serde_json::json!(["one", "two"])
    );
    let o = edit(&["--remove-tag", "#One", "--tag", "three"]);
    assert!(o.status.success(), "{}", err(&o));
    assert_eq!(
        exported(&env, "own-1")["tags"],
        serde_json::json!(["two", "three"])
    );

    // A tag of another program may start with `#`. One `#` is always dropped, so a repeated
    // command never takes the other tag.
    fs::write(
        task_path(&env, "own-hash"),
        synthetic_task("own-hash", "Synthetic hash", "CATEGORIES:#due,due\r\n"),
    )
    .unwrap();
    env.stop_daemon();
    for left in ["", "no changes"] {
        let o = env.op(&["edit", "own-hash", "--remove-tag", "##due"]);
        assert!(o.status.success(), "{}", err(&o));
        assert!(out(&o).contains(left), "{}", out(&o));
        assert_eq!(
            exported(&env, "own-hash")["tags"],
            serde_json::json!(["due"])
        );
    }
    let o = env.op(&["edit", "own-hash", "--remove-tag", "#due"]);
    assert!(o.status.success(), "{}", err(&o));
    assert_eq!(exported(&env, "own-hash")["tags"], serde_json::json!([]));

    let before = list_files(&env);
    for args in [
        &["--tag", "x", "--remove-tag", "X"],
        &["--tag", "#x", "--remove-tag", "x"],
        &["--tag", "x", "--remove-tag", "#x"],
    ] {
        let o = edit(args);
        assert_eq!(o.status.code(), Some(2), "{args:?}: {}", err(&o));
        assert!(err(&o).contains("is named twice"), "{}", err(&o));
    }
    let o = edit(&["--tag", "a,b"]);
    assert_eq!(o.status.code(), Some(1), "{}", err(&o));
    assert!(err(&o).contains("comma"), "{}", err(&o));
    let o = env.op(&["edit", "own-none", "--remove-tag", "x"]);
    assert!(!o.status.success(), "{}", out(&o));
    assert!(!out(&o).contains("no changes"), "{}", out(&o));
    assert_eq!(list_files(&env), before);
}

#[test]
fn op_takes_a_tag_as_the_list_shows_it() {
    let env = Env::on_new_format();
    let quoted = r##"#"pay later""##;
    let o = env.op(&["edit", "own-1", "--tag", quoted]);
    assert!(o.status.success(), "{}", err(&o));
    assert_eq!(
        exported(&env, "own-1")["tags"],
        serde_json::json!(["pay later"])
    );
    let o = env.op(&["edit", "own-1", "--remove-tag", quoted]);
    assert!(o.status.success(), "{}", err(&o));
    assert_eq!(exported(&env, "own-1")["tags"], serde_json::json!([]));
    let o = env.op(&[
        "add",
        "--list",
        "list1",
        "--title",
        "Synthetic new",
        "--tag",
        quoted,
    ]);
    assert!(o.status.success(), "{}", err(&o));
    let text = file_titled(&env, "Synthetic new").replace("\r\n ", "");
    assert!(text.contains("CATEGORIES:pay later\r\n"), "{text}");
}

#[test]
fn repeated_tag_exits_0_without_an_undo_step() {
    let env = Env::on_new_format();
    let o = env.op(&["edit", "own-1", "--tag", "invoice"]);
    assert!(o.status.success(), "{}", err(&o));
    assert_eq!(journal_len(&env), 1);
    let before = list_files(&env);
    let cases: [&[&str]; 3] = [
        &["--tag", "#Invoice"],
        &["--remove-tag", "other"],
        &["--tag", "invoice", "--remove-tag", "other"],
    ];
    for extra in cases {
        let mut args = vec!["edit", "own-1"];
        args.extend_from_slice(extra);
        let o = env.op(&args);
        assert_eq!(o.status.code(), Some(0), "{args:?}: {}", err(&o));
        assert_eq!(out(&o), "no changes\n", "{args:?}");
    }
    assert_eq!(journal_len(&env), 1);
    assert_eq!(list_files(&env), before);
    // Anything else in the edit is still written.
    let o = env.op(&[
        "edit",
        "own-1",
        "--tag",
        "invoice",
        "--title",
        "Synthetic other",
    ]);
    assert!(o.status.success(), "{}", err(&o));
    assert_eq!(journal_len(&env), 2);
}

#[test]
fn export_has_tags() {
    let env = Env::on_new_format();
    assert_eq!(exported(&env, "own-1")["tags"], serde_json::json!([]));
    let o = env.op(&["edit", "own-1", "--tag", "invoice"]);
    assert!(o.status.success(), "{}", err(&o));
    assert_eq!(
        exported(&env, "own-1")["tags"],
        serde_json::json!(["invoice"])
    );
    let o = env.tdo(&["export-json"]);
    let doc: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(doc["schema"], 2);
}
