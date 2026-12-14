//! `tdo import` through the real binary, against two fake CalDAV servers. All content is
//! synthetic: the fixtures come from `fixtures/`, the rest is written here.

mod common;

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

use common::{short_socket_dir, stop_daemon_at, tdo_bin};
use std::hash::{Hash, Hasher};
use twydo_core::config::{Config, StorageFormat};
use twydo_core::store::{DAEMON_LOCK_FILE, bind_vdir_state};
use twydo_core::sync::lock::LockFile;
use twydo_core::sync::status::{CollState, SyncStatus};
use twydo_testdav::{
    FakeDav, add_collection, add_resource, calls, collections, flag, requests, resources,
};

fn vdirsyncer_installed() -> bool {
    Command::new("vdirsyncer")
        .arg("--version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// Returns early from the test when vdirsyncer is missing.
macro_rules! require_vdirsyncer {
    () => {
        if !vdirsyncer_installed() {
            eprintln!("skipping: vdirsyncer not installed");
            return;
        }
    };
}

const FIXTURE_LIST: &str = "fixtures/complete/family-lifecycle/complete-child/list1";
/// A task of the fixture list with an alert at its due time.
const ALERT_UID: &str = "094c6d401ec74cfd848329c3359e2283";

struct Server {
    root: tempfile::TempDir,
    dav: FakeDav,
}

fn server() -> Server {
    let root = tempfile::tempdir().unwrap();
    let dav = FakeDav::start(root.path());
    Server { root, dav }
}

fn fixture_bodies() -> Vec<(String, String)> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join(FIXTURE_LIST);
    let mut out: Vec<(String, String)> = fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|x| x == "ics"))
        .map(|p| {
            (
                p.file_name().unwrap().to_string_lossy().into_owned(),
                fs::read_to_string(&p).unwrap(),
            )
        })
        .collect();
    out.sort();
    out
}

fn task(uid: &str) -> String {
    format!(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//t//t//EN\r\nBEGIN:VTODO\r\nUID:{uid}\r\n\
         SUMMARY:{uid}\r\nEND:VTODO\r\nEND:VCALENDAR\r\n"
    )
}

struct World {
    root: tempfile::TempDir,
    sock: tempfile::TempDir,
    old: Server,
    new: Server,
    /// How many resources the old account holds.
    tasks: usize,
}

impl World {
    fn new() -> World {
        let old = server();
        add_collection(old.root.path(), "list1", "Home", "#112233FF");
        let mut tasks = 0;
        for (n, (name, body)) in fixture_bodies().iter().enumerate() {
            add_resource(old.root.path(), "list1", name, &format!("\"e{n}\""), body);
            tasks += 1;
        }
        add_collection(old.root.path(), "list2", "Errands", "#44556680");
        add_resource(
            old.root.path(),
            "list2",
            "a.ics",
            "\"a\"",
            &task("synthetic-a"),
        );
        tasks += 1;
        let w = World {
            root: tempfile::tempdir().unwrap(),
            sock: short_socket_dir(),
            old,
            new: server(),
            tasks,
        };
        w.write_old_side();
        w.write_new_config("");
        w
    }

    fn path(&self, rel: &str) -> PathBuf {
        self.root.path().join(rel)
    }

    fn old_config(&self) -> PathBuf {
        self.path("old/config.toml")
    }

    fn new_config(&self) -> PathBuf {
        self.path("xdg-config/twydo/config.toml")
    }

    /// A frozen old side: vdir with two lists, a state whose last sync is clean.
    fn write_old_side(&self) {
        let vdir = self.path("old/vdir");
        for l in ["list1", "list2"] {
            fs::create_dir_all(vdir.join(l)).unwrap();
        }
        fs::write(vdir.join("list1/x.ics"), "old bytes").unwrap();
        fs::write(
            self.old_config(),
            format!(
                "vdir = \"{}\"\nstate_dir = \"{}\"\ntimezone = \"Europe/Warsaw\"\n\
                 default_list = \"list1\"\n[storage]\nformat = \"legacy\"\n\
                 [lists.list1]\n[lists.list2]\n[sync]\nurl = \"{}\"\nusername = \"alice\"\n\
                 password_command = [\"printf\", \"secret\"]\nmetasync = false\n",
                vdir.display(),
                self.path("old/state").display(),
                self.old.dav.url()
            ),
        )
        .unwrap();
        let state = bind_vdir_state(&self.path("old/state"), &vdir).unwrap();
        drop(LockFile::take(&state.join(DAEMON_LOCK_FILE), true).unwrap());
        let cfg = Config::load(&self.old_config()).unwrap();
        common::write_released_pairing(&state, &cfg);
        let now = chrono::Utc::now();
        SyncStatus {
            last_attempt: Some(now),
            last_success: Some(now),
            collections: BTreeMap::from([
                ("list1".to_string(), CollState::Ok),
                ("list2".to_string(), CollState::Ok),
            ]),
            ..SyncStatus::default()
        }
        .save(&state)
        .unwrap();
    }

    fn old_lock(&self) -> LockFile {
        let vdir = self.path("old/vdir");
        let state = bind_vdir_state(&self.path("old/state"), &vdir).unwrap();
        LockFile::take(&state.join(DAEMON_LOCK_FILE), true)
            .unwrap()
            .expect("free")
    }

    /// The new configuration: `extra` goes after the base tables.
    fn write_new_config(&self, top: &str) {
        let text = self.merged(top, "");
        fs::create_dir_all(self.new_config().parent().unwrap()).unwrap();
        fs::write(self.new_config(), text).unwrap();
    }

    fn merged(&self, printed_top: &str, printed_tables: &str) -> String {
        format!(
            "{printed_top}vdir = \"{}\"\nstate_dir = \"{}\"\ntimezone = \"Europe/Warsaw\"\n\
             [storage]\nformat = \"new\"\n[sync]\nurl = \"{}\"\nusername = \"alice\"\n\
             password_command = [\"printf\", \"secret\"]\nmetasync = false\n{printed_tables}",
            self.path("new-vdir").display(),
            self.path("new-state").display(),
            self.new.dav.url()
        )
    }

    /// Applies the printed configuration to the new configuration file.
    fn apply_printed(&self, printed: &str) {
        let at = printed
            .lines()
            .scan(0, |pos, l| {
                let here = *pos;
                *pos += l.len() + 1;
                Some((here, l))
            })
            .find(|(_, l)| l.starts_with('['))
            .map_or(printed.len(), |(p, _)| p);
        let (top, tables) = printed.split_at(at);
        fs::write(self.new_config(), self.merged(top, tables)).unwrap();
    }

    fn socket(&self) -> PathBuf {
        self.sock.path().join("tdo.sock")
    }

    fn tdo(&self) -> Command {
        let mut c = tdo_bin(
            &self.socket(),
            &self.path("xdg-config"),
            &self.path("xdg-state"),
        );
        c.env("HOME", self.root.path())
            .env("XDG_RUNTIME_DIR", self.sock.path().join("run"))
            .current_dir(self.root.path());
        c
    }

    fn import(&self, snapshot: &str, extra: &[&str]) -> Output {
        self.tdo()
            .args(["import", "--snapshot", snapshot, "--old-config"])
            .arg(self.old_config())
            .args(extra)
            .output()
            .unwrap()
    }

    /// The new account's per-vdir state.
    fn new_state(&self) -> PathBuf {
        fs::create_dir_all(self.path("new-vdir")).unwrap();
        bind_vdir_state(&self.path("new-state"), &self.path("new-vdir")).unwrap()
    }

    fn new_resources(&self) -> usize {
        collections(self.new.root.path())
            .keys()
            .map(|id| resources(self.new.root.path(), id).len())
            .sum()
    }
}

impl Drop for World {
    fn drop(&mut self) {
        stop_daemon_at(&self.socket());
    }
}

fn out(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn err(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

fn code(o: &Output) -> Option<i32> {
    o.status.code()
}

/// A hash of every file name and content below `path`.
fn tree_hash(path: &Path) -> String {
    fn walk(p: &Path, h: &mut std::collections::hash_map::DefaultHasher) {
        let mut entries: Vec<_> = fs::read_dir(p)
            .unwrap()
            .map(|e| e.unwrap().path())
            .collect();
        entries.sort();
        for e in entries {
            e.to_string_lossy().hash(h);
            if e.is_dir() {
                walk(&e, h);
            } else {
                fs::read(&e).unwrap().hash(h);
            }
        }
    }
    let mut h = std::collections::hash_map::DefaultHasher::new();
    if path.is_dir() {
        walk(path, &mut h);
    } else {
        fs::read(path).unwrap().hash(&mut h);
    }
    format!("{:x}", h.finish())
}

fn only_reads(root: &Path) {
    let sent = calls(root);
    assert!(
        sent.iter().all(|c| c == "PROPFIND" || c == "GET"),
        "{sent:?}"
    );
}

#[test]
fn dry_run_downloads_and_prints_the_report_and_named_config() {
    let w = World::new();
    let snap = w.path("snap");
    let o = w.import(snap.to_str().unwrap(), &["--dry-run"]);
    assert_eq!(code(&o), Some(0), "{}{}", out(&o), err(&o));
    let text = out(&o);
    assert!(text.contains("Lists"), "{text}");
    assert!(text.contains("default_list = \"Home\""), "{text}");
    assert!(text.contains("[lists.Home]"), "{text}");
    assert!(!snap.exists(), "a dry run keeps no snapshot");
    assert!(!w.path(".snap.partial").exists());
    assert!(collections(w.new.root.path()).is_empty());
    only_reads(w.new.root.path());
    only_reads(w.old.root.path());
}

#[test]
fn dry_run_exits_one_on_an_unaccepted_quarantine_and_the_printed_key_accepts_it() {
    let w = World::new();
    add_resource(
        w.old.root.path(),
        "list2",
        "bad.ics",
        "\"b\"",
        "not a calendar",
    );
    let o = w.import(w.path("snap1").to_str().unwrap(), &["--dry-run"]);
    assert_eq!(code(&o), Some(1), "{}{}", out(&o), err(&o));
    assert!(!w.path("snap1").exists(), "a blocked run keeps no snapshot");
    assert!(
        err(&o).contains("--accept-quarantine") && !err(&o).contains("new snapshot"),
        "{}",
        err(&o)
    );
    let line = err(&o)
        .lines()
        .find(|l| l.contains(": quarantined"))
        .unwrap_or_else(|| panic!("no quarantine line: {}", err(&o)))
        .to_string();
    let key = line
        .trim()
        .split(": quarantined")
        .next()
        .unwrap()
        .to_string();
    let o = w.import(
        w.path("snap2").to_str().unwrap(),
        &["--dry-run", "--accept-quarantine", &key],
    );
    assert_eq!(code(&o), Some(0), "{}{}", out(&o), err(&o));
    // A key that names nothing does not accept it.
    let o = w.import(
        w.path("snap3").to_str().unwrap(),
        &["--dry-run", "--accept-quarantine", "nothing/here"],
    );
    assert_eq!(code(&o), Some(1), "{}{}", out(&o), err(&o));
}

#[test]
fn a_running_old_daemon_fails_the_freeze_check() {
    let w = World::new();
    let _held = w.old_lock();
    let o = w.import(w.path("snap").to_str().unwrap(), &["--dry-run"]);
    assert_eq!(code(&o), Some(1), "{}{}", out(&o), err(&o));
    assert!(err(&o).contains("still running"), "{}", err(&o));
    assert!(!w.path("snap").exists());
    assert!(calls(w.old.root.path()).is_empty());
}

#[test]
fn a_clean_sync_of_another_account_stops_the_import_before_the_download() {
    let w = World::new();
    let state = bind_vdir_state(&w.path("old/state"), &w.path("old/vdir")).unwrap();
    let path = twydo_core::sync::vdirsyncer::config_path(&state);
    let pairing = fs::read_to_string(&path).unwrap();
    fs::write(
        &path,
        pairing.replace(&w.old.dav.url(), "http://127.0.0.1:1/other/"),
    )
    .unwrap();
    let o = w.import(w.path("snap").to_str().unwrap(), &["--dry-run"]);
    assert_ne!(code(&o), Some(0), "{}{}", out(&o), err(&o));
    let text = format!("{}{}", out(&o), err(&o));
    assert!(text.contains("run a clean sync with 0.7.x"), "{text}");
    assert!(calls(w.old.root.path()).is_empty());
    assert!(!w.path("snap").exists());
}

#[test]
fn relative_paths_work_and_a_snapshot_inside_a_vdir_is_refused() {
    let w = World::new();
    fs::create_dir_all(w.path("sub")).unwrap();
    let o = w
        .tdo()
        .args([
            "import",
            "--snapshot",
            "sub/../snap",
            "--old-config",
            "old/config.toml",
        ])
        .arg("--dry-run")
        .output()
        .unwrap();
    assert_eq!(code(&o), Some(0), "{}{}", out(&o), err(&o));
    assert!(!w.path("snap").exists());
    assert!(calls(w.old.root.path()).iter().any(|c| c == "GET"));
    let old_state = bind_vdir_state(&w.path("old/state"), &w.path("old/vdir")).unwrap();
    for inside in [
        w.path("old/vdir/snap"),
        w.path("new-vdir/snap"),
        old_state.join("snap"),
    ] {
        let o = w.import(inside.to_str().unwrap(), &["--dry-run"]);
        assert_eq!(code(&o), Some(2), "{}{}", out(&o), err(&o));
        assert!(err(&o).contains("inside"), "{}", err(&o));
        assert!(!inside.exists());
    }
    // The snapshot directory may not be the vdir itself either.
    let o = w.import(w.path("old/vdir").to_str().unwrap(), &["--dry-run"]);
    assert_eq!(code(&o), Some(2), "{}{}", out(&o), err(&o));
}

#[cfg(debug_assertions)]
#[test]
fn a_kill_after_each_server_write_resumes_without_duplicates() {
    let mut aborted = 0;
    let mut tasks = 0;
    for n in 1..=60 {
        let w = World::new();
        tasks = w.tasks;
        let snap = w.path("snap");
        let first = w
            .tdo()
            .args(["import", "--snapshot"])
            .arg(&snap)
            .arg("--old-config")
            .arg(w.old_config())
            .env("TWYDO_TEST_IMPORT_ABORT", n.to_string())
            .output()
            .unwrap();
        if first.status.success() {
            break;
        }
        assert_eq!(
            code(&first),
            None,
            "write {n}: {}{}",
            out(&first),
            err(&first)
        );
        {
            use std::os::unix::process::ExitStatusExt;
            assert_eq!(first.status.signal(), Some(6), "write {n}: not a SIGABRT");
        }
        // The first two writes create the lists, the rest upload one resource each.
        assert_eq!(collections(w.new.root.path()).len(), n.min(2), "write {n}");
        assert_eq!(w.new_resources(), n.saturating_sub(2), "write {n}");
        aborted += 1;
        assert!(
            snap.is_dir(),
            "write {n}: a saved record keeps its snapshot"
        );
        // A normal daemon start refuses while the import is unfinished.
        let d = w.tdo().arg("daemon").output().unwrap();
        assert_eq!(code(&d), Some(11), "write {n}: {}", err(&d));
        let again = w.import(snap.to_str().unwrap(), &[]);
        assert_eq!(
            code(&again),
            Some(0),
            "write {n}: {}{}",
            out(&again),
            err(&again)
        );
        assert_eq!(collections(w.new.root.path()).len(), 2, "write {n}");
        assert_eq!(w.new_resources(), w.tasks, "write {n}");
        let mk = calls(w.new.root.path())
            .iter()
            .filter(|c| *c == "MKCALENDAR")
            .count();
        assert_eq!(mk, 2, "write {n}");
    }
    assert_eq!(aborted, 2 + tasks, "every write was a kill point");
}

#[cfg(debug_assertions)]
#[test]
fn a_rerun_refuses_a_vdir_that_gained_data_since_the_interruption() {
    let w = World::new();
    let first = w
        .tdo()
        .args(["import", "--snapshot"])
        .arg(w.path("snap"))
        .arg("--old-config")
        .arg(w.old_config())
        .env("TWYDO_TEST_IMPORT_ABORT", "1")
        .output()
        .unwrap();
    assert_eq!(code(&first), None);
    fs::create_dir_all(w.path("new-vdir/inbox")).unwrap();
    let o = w.import(w.path("snap").to_str().unwrap(), &[]);
    assert_eq!(code(&o), Some(2), "{}{}", out(&o), err(&o));
    assert!(err(&o).contains("not empty"), "{}", err(&o));
    assert_eq!(w.new_resources(), 0);
    assert!(w.path("snap").is_dir());
}

#[test]
fn a_rerun_must_name_the_snapshot_the_import_started_with() {
    let w = World::new();
    let first = w
        .tdo()
        .args(["import", "--snapshot"])
        .arg(w.path("snap"))
        .arg("--old-config")
        .arg(w.old_config())
        .env("TWYDO_TEST_IMPORT_ABORT", "1")
        .output()
        .unwrap();
    assert_eq!(code(&first), None);
    let o = w.import(w.path("other").to_str().unwrap(), &[]);
    assert_eq!(code(&o), Some(2), "{}{}", out(&o), err(&o));
    assert!(err(&o).contains("started with snapshot"), "{}", err(&o));
    let o = w.import(w.path("snap").to_str().unwrap(), &["--dry-run"]);
    assert_eq!(code(&o), Some(2), "{}{}", out(&o), err(&o));
    assert!(err(&o).contains("without --dry-run"), "{}", err(&o));
}

fn wait_for_daemon(w: &World) -> bool {
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        if twydo_daemon::client::Client::connect_raw(&w.socket()).is_ok() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    false
}

#[test]
fn import_leaves_the_old_side_untouched_and_a_normal_start_is_allowed() {
    let w = World::new();
    let before = (
        tree_hash(&w.old_config()),
        tree_hash(&w.path("old/vdir")),
        tree_hash(&w.path("old/state")),
    );
    let o = w.import(w.path("snap").to_str().unwrap(), &[]);
    assert_eq!(code(&o), Some(0), "{}{}", out(&o), err(&o));
    let after = (
        tree_hash(&w.old_config()),
        tree_hash(&w.path("old/vdir")),
        tree_hash(&w.path("old/state")),
    );
    assert_eq!(before, after);
    only_reads(w.old.root.path());
    assert_eq!(collections(w.new.root.path()).len(), 2);
    assert_eq!(w.new_resources(), w.tasks);

    // Printed configuration merged: the daemon starts (and is not refused with 11).
    let printed = out(&o);
    let at = printed.find("start the daemon.").expect("config text");
    w.apply_printed(printed[at + "start the daemon.".len()..].trim_start());
    let cfg = Config::load(&w.new_config()).expect("the merged configuration loads");
    assert_eq!(cfg.storage.format, StorageFormat::New);
    assert!(
        cfg.default_list.is_some() && !cfg.lists.is_empty(),
        "{cfg:?}"
    );
    // No automatic sync during this check.
    let state = w.new_state();
    fs::create_dir_all(state.join("sync")).unwrap();
    fs::write(state.join("sync/off"), "").unwrap();
    let mut daemon = w
        .tdo()
        .arg("daemon")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let up = wait_for_daemon(&w);
    let exited = daemon.try_wait().unwrap();
    assert!(up, "the daemon never answered (exit {exited:?})");
    stop_daemon_at(&w.socket());
    let _ = daemon.wait();
}

#[test]
fn the_second_desktops_final_upload_is_in_the_frozen_snapshot() {
    require_vdirsyncer!();
    let w = World::new();
    let freeze = |config: &std::path::Path, expected| {
        let output = w
            .tdo()
            .args(["status", "--freeze-check", "--config"])
            .arg(config)
            .output()
            .unwrap();
        assert_eq!(
            code(&output),
            Some(expected),
            "{}{}",
            out(&output),
            err(&output)
        );
        out(&output)
    };
    freeze(&w.old_config(), 0);
    let cfg = Config::load(&w.old_config()).unwrap();
    let vdir = w.path("second/vdir");
    let state_base = w.path("second/state");
    for collection in ["list1", "list2"] {
        fs::create_dir_all(vdir.join(collection)).unwrap();
    }
    let config = w.path("second/config.toml");
    let source = fs::read_to_string(w.old_config())
        .unwrap()
        .replace(&cfg.vdir.display().to_string(), &vdir.display().to_string())
        .replace(
            &cfg.state_dir().display().to_string(),
            &state_base.display().to_string(),
        );
    fs::write(&config, source).unwrap();
    let state = bind_vdir_state(&state_base, &vdir).unwrap();
    drop(LockFile::take(&state.join(DAEMON_LOCK_FILE), true).unwrap());
    let second_cfg = Config::load(&config).unwrap();
    let generated = common::write_released_pairing(&state, &second_cfg);
    let run = |subcommand| {
        let output = Command::new("vdirsyncer")
            .env("HOME", w.root.path())
            .arg("-c")
            .arg(&generated)
            .args([subcommand, "twydo"])
            .output()
            .unwrap();
        assert!(output.status.success(), "{}{}", out(&output), err(&output));
    };
    run("discover");
    run("sync");
    let task_path = fs::read_dir(vdir.join("list2"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .find(|path| path.extension().is_some_and(|ext| ext == "ics"))
        .unwrap();
    let edit = fs::read_to_string(&task_path)
        .unwrap()
        .replace("SUMMARY:synthetic-a", "SUMMARY:Second desktop final edit");
    assert!(edit.contains("Second desktop final edit"));
    fs::write(&task_path, &edit).unwrap();
    flag(w.old.root.path(), "sync_updates");
    let at = calls(w.old.root.path()).len();
    run("sync");
    assert!(calls(w.old.root.path())[at..].iter().any(|m| m == "PUT"));
    assert!(freeze(&config, 1).contains("no successful sync"));
    let now = chrono::Utc::now();
    SyncStatus {
        last_attempt: Some(now),
        last_success: Some(now),
        collections: BTreeMap::from([
            ("list1".into(), CollState::Ok),
            ("list2".into(), CollState::Ok),
        ]),
        ..Default::default()
    }
    .save(&state)
    .unwrap();
    freeze(&config, 0);
    flag(w.old.root.path(), "read_only");
    assert_eq!(
        fs::read_to_string(w.path("old/vdir/list1/x.ics")).unwrap(),
        "old bytes"
    );
    assert_eq!(fs::read_dir(w.path("old/vdir/list2")).unwrap().count(), 0);

    let at = calls(w.old.root.path()).len();
    let snap_dir = w.path("snap");
    let output = w.import(snap_dir.to_str().unwrap(), &[]);
    assert_eq!(code(&output), Some(0), "{}{}", out(&output), err(&output));
    let (snap, _) = twydo_core::import::snapshot::SourceSnapshot::load(&snap_dir).unwrap();
    let collection = snap.collections.iter().find(|c| c.id == "list2").unwrap();
    let body = collection
        .resources
        .iter()
        .find(|r| r.href.ends_with("/list2/a.ics"))
        .unwrap();
    assert_eq!(
        snap.body(&snap_dir, &collection.key(body)).unwrap(),
        edit.as_bytes()
    );
    assert!(collections(w.new.root.path()).keys().any(|id| {
        resources(w.new.root.path(), id)
            .iter()
            .any(|(_, body)| body.contains("SUMMARY:Second desktop final edit"))
    }));
    let methods = calls(w.old.root.path());
    assert!(methods[at..].iter().any(|m| m == "GET"));
    assert!(
        methods[at..]
            .iter()
            .all(|m| matches!(m.as_str(), "PROPFIND" | "GET"))
    );
}

#[test]
fn the_first_normal_sync_reads_the_imported_tasks_and_reminders() {
    require_vdirsyncer!();
    let w = World::new();
    // A task whose alarm is 15 minutes before its due time, apart from the fixture's alarm at
    // the due time.
    add_resource(
        w.old.root.path(),
        "list2",
        "alarm.ics",
        "\"alarm\"",
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//t//t//EN\r\nBEGIN:VTODO\r\n\
         UID:synthetic-alarm\r\nSUMMARY:synthetic-alarm\r\nDUE:20270121T090000\r\n\
         BEGIN:VALARM\r\nACTION:DISPLAY\r\nDESCRIPTION:x\r\nTRIGGER:-PT15M\r\nEND:VALARM\r\n\
         END:VTODO\r\nEND:VCALENDAR\r\n",
    );
    let o = w.import(w.path("snap").to_str().unwrap(), &[]);
    assert_eq!(code(&o), Some(0), "{}{}", out(&o), err(&o));
    let printed = out(&o);
    let at = printed.find("start the daemon.").unwrap();
    w.apply_printed(printed[at + "start the daemon.".len()..].trim_start());

    // Only the explicit sync below runs vdirsyncer.
    let state = w.new_state();
    fs::create_dir_all(state.join("sync")).unwrap();
    fs::write(state.join("sync/off"), "").unwrap();
    assert_eq!(fs::read_dir(w.path("new-vdir")).unwrap().count(), 0);
    let at = requests(w.new.root.path()).len();
    let before = w.new_resources();
    let o = w.tdo().arg("sync").output().unwrap();
    assert_eq!(code(&o), Some(0), "{}{}", out(&o), err(&o));
    let requests = requests(w.new.root.path());
    let first_sync = &requests[at..];
    assert!(
        first_sync.iter().any(|r| r == "PROPFIND /dav/alice/"),
        "{first_sync:?}"
    );
    assert!(
        first_sync
            .iter()
            .any(|r| r.starts_with("REPORT /dav/alice/")),
        "{first_sync:?}"
    );
    assert!(
        !first_sync.iter().any(|r| r.starts_with("PUT ")),
        "{first_sync:?}"
    );
    assert_eq!(w.new_resources(), before);

    let cfg = Config::load(&w.new_config()).unwrap();
    let tz = cfg.tz();
    let report = twydo_core::vdir::load_as(&cfg.vdir, StorageFormat::New, tz).unwrap();
    let snap = twydo_core::views::Snapshot::new(report, cfg.clone());

    use twydo_core::import::record;
    let record_dir = record::dir_of(&state);
    let record = record::load(&record_dir).unwrap().unwrap();
    let expected: std::collections::BTreeMap<_, _> = record
        .resources
        .iter()
        .map(|r| {
            let body = record::payload(&record_dir, &r.sha256).unwrap();
            let uid = body
                .lines()
                .find_map(|line| line.strip_prefix("UID:"))
                .unwrap();
            (uid.to_string(), r.list.clone())
        })
        .collect();
    let found: std::collections::BTreeMap<_, _> = snap
        .tasks
        .iter()
        .map(|t| (t.uid.clone(), t.collection.clone()))
        .collect();
    assert_eq!(found["synthetic-a"], found["synthetic-alarm"]);
    assert_ne!(found["synthetic-a"], found[ALERT_UID]);
    for (_, body) in fixture_bodies() {
        let uid = body
            .lines()
            .find_map(|line| line.strip_prefix("UID:"))
            .unwrap();
        assert_eq!(found[uid], found[ALERT_UID]);
    }
    assert_eq!(found, expected);
    assert_eq!(snap.tasks.len(), record.resources.len());
    let status = SyncStatus::load(&state).unwrap();
    assert!(status.last_success.is_some());
    assert_eq!(status.collections.len(), record.lists.len());
    assert!(
        status
            .collections
            .values()
            .all(|c| matches!(c, CollState::Ok))
    );

    // Each reminder is planned at its exact instant: the fixture's alarm at its due time
    // (09:00 in Warsaw), the synthetic one 15 minutes before its due time.
    let keys = |now: chrono::DateTime<chrono::Utc>| -> Vec<String> {
        twydo_core::remind::plan(
            &snap,
            &Default::default(),
            now,
            &twydo_core::remind::Settings::from_config(&cfg),
        )
        .due
        .into_iter()
        .map(|d| d.key)
        .filter(|k| k.starts_with("t:"))
        .collect()
    };
    let at = |y, m, d, h, min, sec| {
        chrono::NaiveDate::from_ymd_opt(y, m, d)
            .unwrap()
            .and_hms_opt(h, min, sec)
            .unwrap()
            .and_local_timezone(tz)
            .unwrap()
            .with_timezone(&chrono::Utc)
    };
    let fixture_key = format!("t:{ALERT_UID}@2027-01-20T08:00:00Z");
    let alarm_key = "t:synthetic-alarm@2027-01-21T07:45:00Z".to_string();
    assert!(
        keys(at(2027, 1, 20, 9, 0, 30)).contains(&fixture_key),
        "{:?}",
        keys(at(2027, 1, 20, 9, 0, 30))
    );
    assert!(
        keys(at(2027, 1, 21, 8, 45, 30)).contains(&alarm_key),
        "{:?}",
        keys(at(2027, 1, 21, 8, 45, 30))
    );
}

#[test]
fn a_snapshot_reached_through_a_symlink_into_a_vdir_is_refused() {
    let w = World::new();
    fs::create_dir_all(w.path("new-vdir")).unwrap();
    std::os::unix::fs::symlink(w.path("new-vdir"), w.path("link")).unwrap();
    let o = w.import(w.path("link/snap").to_str().unwrap(), &["--dry-run"]);
    assert_eq!(code(&o), Some(2), "{}{}", out(&o), err(&o));
    assert!(err(&o).contains("inside"), "{}", err(&o));
    assert!(!w.path("new-vdir/snap").exists());
    // `link/../x` is next to the link's target's parent... which is the root: allowed.
    let o = w.import(
        w.path("link/../viaparent").to_str().unwrap(),
        &["--dry-run"],
    );
    assert_eq!(code(&o), Some(0), "{}{}", out(&o), err(&o));
    assert!(!w.path("viaparent").exists());
    assert!(out(&o).contains("Dry run"), "{}", out(&o));
    // `..` inside a missing path cannot be resolved.
    let o = w.import(w.path("missing/../x").to_str().unwrap(), &["--dry-run"]);
    assert_eq!(code(&o), Some(2), "{}{}", out(&o), err(&o));
}

#[cfg(debug_assertions)]
#[test]
fn a_rerun_repeats_the_recorded_accept_keys() {
    let w = World::new();
    add_resource(
        w.old.root.path(),
        "list2",
        "bad.ics",
        "\"b\"",
        "not a calendar",
    );
    let o = w.import(w.path("probe").to_str().unwrap(), &["--dry-run"]);
    let key = err(&o)
        .lines()
        .find(|l| l.contains(": quarantined"))
        .unwrap()
        .trim()
        .split(": quarantined")
        .next()
        .unwrap()
        .to_string();
    let snap = w.path("snap");
    let first = w
        .tdo()
        .args(["import", "--snapshot"])
        .arg(&snap)
        .arg("--old-config")
        .arg(w.old_config())
        .args(["--accept-quarantine", &key])
        .env("TWYDO_TEST_IMPORT_ABORT", "1")
        .output()
        .unwrap();
    assert_eq!(code(&first), None, "{}{}", out(&first), err(&first));
    let o = w.import(snap.to_str().unwrap(), &[]);
    assert_eq!(code(&o), Some(1), "{}{}", out(&o), err(&o));
    assert!(err(&o).contains(&key), "{}", err(&o));
    assert!(err(&o).contains("exactly the recorded keys"), "{}", err(&o));
    let o = w.import(snap.to_str().unwrap(), &["--accept-quarantine", &key]);
    assert_eq!(code(&o), Some(0), "{}{}", out(&o), err(&o));
}

#[test]
fn a_done_import_with_a_lost_payload_still_lets_the_daemon_start() {
    let w = World::new();
    let o = w.import(w.path("snap").to_str().unwrap(), &[]);
    assert_eq!(code(&o), Some(0), "{}{}", out(&o), err(&o));
    let printed = out(&o);
    let at = printed.find("start the daemon.").expect("config text");
    w.apply_printed(printed[at + "start the daemon.".len()..].trim_start());
    let state = w.new_state();
    fs::remove_dir_all(state.join("import/payloads")).unwrap();
    fs::create_dir_all(state.join("sync")).unwrap();
    fs::write(state.join("sync/off"), "").unwrap();
    let mut daemon = w
        .tdo()
        .arg("daemon")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let up = wait_for_daemon(&w);
    let exited = daemon.try_wait().unwrap();
    assert!(up, "the daemon never answered (exit {exited:?})");
    stop_daemon_at(&w.socket());
    let _ = daemon.wait();
}

#[test]
fn a_refusal_before_the_download_exits_two_and_downloads_nothing() {
    let w = World::new();
    // A new configuration that is still legacy.
    let text = fs::read_to_string(w.new_config()).unwrap();
    fs::write(
        w.new_config(),
        text.replace("format = \"new\"", "format = \"legacy\""),
    )
    .unwrap();
    let o = w.import(w.path("snap").to_str().unwrap(), &["--dry-run"]);
    assert_eq!(code(&o), Some(2), "{}{}", out(&o), err(&o));
    assert!(err(&o).contains("format = \"new\""), "{}", err(&o));
    assert!(calls(w.old.root.path()).is_empty());
    assert!(!w.path("snap").exists());

    // A new vdir that is not empty.
    w.write_new_config("");
    fs::create_dir_all(w.path("new-vdir/inbox")).unwrap();
    let o = w.import(w.path("snap").to_str().unwrap(), &["--dry-run"]);
    assert_eq!(code(&o), Some(2), "{}{}", out(&o), err(&o));
    assert!(err(&o).contains("not empty"), "{}", err(&o));
    assert!(calls(w.old.root.path()).is_empty());
    assert!(!w.path("snap").exists());
}

#[test]
fn a_dry_run_after_a_finished_import_says_it_is_done() {
    let w = World::new();
    let snap = w.path("snap");
    let o = w.import(snap.to_str().unwrap(), &[]);
    assert_eq!(code(&o), Some(0), "{}{}", out(&o), err(&o));
    assert!(snap.is_dir());
    let o = w.import(snap.to_str().unwrap(), &["--dry-run"]);
    assert_eq!(code(&o), Some(2), "{}{}", out(&o), err(&o));
    assert!(err(&o).contains("is done"), "{}", err(&o));
    assert!(!err(&o).contains("unfinished"), "{}", err(&o));
}

#[test]
fn a_new_state_inside_the_old_vdirs_state_is_refused_and_writes_nothing() {
    let w = World::new();
    let old_state = bind_vdir_state(&w.path("old/state"), &w.path("old/vdir")).unwrap();
    let before = tree_hash(&old_state);
    let text = fs::read_to_string(w.new_config()).unwrap();
    fs::write(
        w.new_config(),
        text.replace(
            &w.path("new-state").display().to_string(),
            &old_state.join("sub").display().to_string(),
        ),
    )
    .unwrap();
    let o = w.import(w.path("snap").to_str().unwrap(), &["--dry-run"]);
    assert_eq!(code(&o), Some(2), "{}{}", out(&o), err(&o));
    assert!(err(&o).contains("old vdir's state"), "{}", err(&o));
    assert!(calls(w.old.root.path()).is_empty());
    assert!(!w.path("snap").exists());
    assert_eq!(tree_hash(&old_state), before, "the old state was written");
    assert!(!w.path("new-vdir").exists(), "the new vdir was created");
}

#[test]
fn an_old_state_reached_through_a_symlink_still_counts() {
    let w = World::new();
    let old_state = bind_vdir_state(&w.path("old/state"), &w.path("old/vdir")).unwrap();
    // The hash directory becomes a symlink to a directory elsewhere.
    let real = w.path("old/real");
    fs::rename(&old_state, &real).unwrap();
    std::os::unix::fs::symlink(&real, &old_state).unwrap();
    let before = tree_hash(&real);
    let text = fs::read_to_string(w.new_config()).unwrap();
    fs::write(
        w.new_config(),
        text.replace(
            &w.path("new-state").display().to_string(),
            &real.join("sub").display().to_string(),
        ),
    )
    .unwrap();
    let o = w.import(w.path("snap").to_str().unwrap(), &["--dry-run"]);
    assert_eq!(code(&o), Some(2), "{}{}", out(&o), err(&o));
    assert!(err(&o).contains("old vdir's state"), "{}", err(&o));
    assert_eq!(tree_hash(&real), before, "the old state was written");
    assert!(!w.path("new-vdir").exists(), "the new vdir was created");
}

#[test]
fn a_daemon_running_for_the_new_vdir_refuses_the_import() {
    let w = World::new();
    let held = LockFile::take(&w.new_state().join(DAEMON_LOCK_FILE), true)
        .unwrap()
        .expect("free");
    let o = w.import(w.path("snap").to_str().unwrap(), &["--dry-run"]);
    assert_eq!(code(&o), Some(2), "{}{}", out(&o), err(&o));
    assert!(
        err(&o).contains("a daemon is running for the new vdir"),
        "{}",
        err(&o)
    );
    assert!(calls(w.old.root.path()).is_empty());
    drop(held);
}
