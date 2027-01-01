//! Rebuilding from backups end to end: a CalDAV server, real vdirsyncer and two devices, each
//! with its own configuration, state, socket and vdir. Content is synthetic. Every test skips
//! when vdirsyncer is not installed.

mod common;

use std::collections::BTreeMap;
use std::fs;
use std::io::Read;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

use twydo_core::backup::copy::copy_uid;
use twydo_core::conflicts::ConflictStore;
use twydo_core::sync::running::Running;
use twydo_core::sync::vdirsyncer;
use twydo_testdav::{FakeDav, add_collection, add_resource, collections, flag_value, resources};

type Files = BTreeMap<String, String>;

fn vdirsyncer_installed() -> bool {
    Command::new("vdirsyncer")
        .arg("--version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

macro_rules! require_vdirsyncer {
    () => {
        if !vdirsyncer_installed() {
            eprintln!("skipping: vdirsyncer not installed");
            return;
        }
    };
}

fn task(uid: &str, title: &str, more: &str) -> String {
    format!(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//twydo test//EN\r\nBEGIN:VTODO\r\nUID:{uid}\r\n\
         DTSTAMP:20261201T080000Z\r\nLAST-MODIFIED:20261201T080000Z\r\nSUMMARY:{title}\r\n\
         {more}END:VTODO\r\nEND:VCALENDAR\r\n"
    )
}

struct Server {
    dav: FakeDav,
    root: tempfile::TempDir,
}

impl Server {
    /// An account with these lists, each an id and a name.
    fn new(lists: &[(&str, &str)]) -> Server {
        let root = tempfile::tempdir().unwrap();
        let dav = FakeDav::start(root.path());
        twydo_testdav::flag(root.path(), "sync_updates");
        for (id, name) in lists {
            add_collection(root.path(), id, name, "#112233");
        }
        Server { dav, root }
    }

    fn at(&self) -> &Path {
        self.root.path()
    }

    fn put(&self, list: &str, uid: &str, text: &str) {
        add_resource(self.at(), list, &format!("{uid}.ics"), "\"first\"", text);
    }

    fn files(&self, list: &str) -> Files {
        resources(self.at(), list).into_iter().collect()
    }

    fn empty(&self, list: &str) {
        let c = &collections(self.at())[list];
        add_collection(self.at(), list, &c.0.clone().unwrap(), "#112233");
        assert!(self.files(list).is_empty());
    }
}

struct Device {
    root: tempfile::TempDir,
    sock_dir: tempfile::TempDir,
}

impl Drop for Device {
    fn drop(&mut self) {
        common::stop_daemon_at(&self.sock_dir.path().join("tdo.sock"));
    }
}

impl Device {
    /// A new device of the account. It syncs only when told to.
    fn new(server: &Server) -> Device {
        let d = Device {
            root: tempfile::tempdir().unwrap(),
            sock_dir: common::short_socket_dir(),
        };
        fs::create_dir_all(d.vdir()).unwrap();
        d.configure(server);
        let state = twydo_core::store::bind_vdir_state(&d.state(), &d.vdir()).unwrap();
        fs::create_dir_all(state.join("sync")).unwrap();
        fs::write(state.join("sync/off"), "").unwrap();
        d
    }

    fn configure(&self, server: &Server) {
        let dir = self.root.path().join("config/twydo");
        fs::create_dir_all(&dir).unwrap();
        let text = format!(
            "vdir = \"{}\"\ntimezone = \"UTC\"\n[storage]\nformat = \"new\"\n[sync]\nurl = \"{}\"\n\
             username = \"alice\"\npassword_command = [\"echo\", \"secret\"]\n\
             timeout_secs = 300\n[backup]\nenabled = false\n",
            self.vdir().display(),
            server.dav.url(),
        );
        fs::write(dir.join("config.toml"), text).unwrap();
    }

    fn vdir(&self) -> PathBuf {
        self.root.path().join("vdir")
    }

    fn state(&self) -> PathBuf {
        self.root.path().join("state/twydo")
    }

    fn vdir_state(&self) -> PathBuf {
        twydo_core::store::vdir_state_dir(&self.state(), &self.vdir()).unwrap()
    }

    fn cmd(&self, args: &[&str]) -> Command {
        let mut c = common::tdo_bin(
            &self.sock_dir.path().join("tdo.sock"),
            &self.root.path().join("config"),
            &self.root.path().join("state"),
        );
        c.args(args)
            .env("PATH", common::path_with_tdo())
            .env(
                "VDIRSYNCER_CONFIG",
                vdirsyncer::config_path(&self.vdir_state()),
            )
            .env("XDG_RUNTIME_DIR", self.sock_dir.path().join("run"))
            .env("HOME", self.root.path())
            .env("TWYDO_NOTIFIER", "off")
            .stdin(Stdio::null());
        c
    }

    fn daemon(&self) -> common::Proc {
        let mut c = self.cmd(&["daemon"]);
        c.stdout(Stdio::null()).stderr(Stdio::null());
        let child = common::Proc(c.spawn().unwrap());
        let end = Instant::now() + common::WAIT;
        let sock = self.sock_dir.path().join("tdo.sock");
        while std::os::unix::net::UnixStream::connect(&sock).is_err() {
            assert!(Instant::now() < end, "daemon never listened");
            std::thread::sleep(Duration::from_millis(10));
        }
        child
    }

    /// Runs `tdo` with a daemon of its own, so each call is also a restart.
    fn run(&self, args: &[&str]) -> Output {
        let mut daemon = self.daemon();
        let o = self.cmd(args).output().unwrap();
        common::stop_daemon_at(&self.sock_dir.path().join("tdo.sock"));
        let _ = common::wait_exit(&mut daemon);
        o
    }

    fn ok(&self, args: &[&str]) -> String {
        let o = self.run(args);
        assert_eq!(o.status.code(), Some(0), "{args:?}: {o:?}");
        String::from_utf8(o.stdout).unwrap()
    }

    fn sync(&self) {
        self.ok(&["sync"]);
    }

    /// A sync that has something to report.
    fn sync_held(&self) {
        let o = self.run(&["sync"]);
        assert_eq!(o.status.code(), Some(1), "{o:?}");
    }

    /// A sync cut off while it sends, as a timeout does it: once `list` has `sent` files on the
    /// server and another upload hangs there, vdirsyncer is killed. A slow machine is cut off at
    /// the same place; only the limit of every sync here applies, far above what it needs.
    fn sync_cut_off(&self, server: &Server, list: &str, sent: usize) {
        let puts = || {
            let all = twydo_testdav::requests(server.at());
            all.iter().filter(|r| r.starts_with("PUT ")).count()
        };
        // Longer than a sync may take here: no upload is answered or dropped before the kill.
        flag_value(server.at(), "hang_seconds", "600");
        flag_value(server.at(), "hang_puts_after", &sent.to_string());
        let before = puts();
        let mut daemon = self.daemon();
        let mut sync = self.cmd(&["sync"]);
        sync.stdout(Stdio::null()).stderr(Stdio::piped());
        let mut sync = common::Proc(sync.spawn().unwrap());
        let mut stderr = sync.0.stderr.take().unwrap();
        let mut said = String::new();
        while puts() - before <= sent || server.files(list).len() < sent {
            if let Some(status) = sync.0.try_wait().unwrap() {
                stderr.read_to_string(&mut said).unwrap();
                panic!("not cut off, {status}: {said}");
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let record = fs::read(self.vdir_state().join("sync/running.json")).unwrap();
        let record: Running = serde_json::from_slice(&record).unwrap();
        let group = format!("-{}", record.child_pgid.unwrap());
        let kill = Command::new("kill").args(["-KILL", "--", &group]).status();
        assert!(kill.unwrap().success());
        stderr.read_to_string(&mut said).unwrap();
        let status = sync.0.wait().unwrap();
        common::stop_daemon_at(&self.sock_dir.path().join("tdo.sock"));
        let _ = common::wait_exit(&mut daemon);
        assert_eq!(status.code(), Some(1), "{said}");
        assert!(said.contains("sync was killed"), "{said}");
        for flag in ["hang_seconds", "hang_puts_after"] {
            fs::remove_file(server.at().join("flags").join(flag)).unwrap();
        }
    }

    /// Makes a backup; its id.
    fn back_up(&self) -> String {
        let said = self.ok(&["backup", "now"]);
        said.split_whitespace().nth(1).unwrap().to_string()
    }

    fn restore(&self, args: &[&str]) -> String {
        self.ok(&[&["backup", "restore"], args, &["--yes"]].concat())
    }

    fn files(&self, list: &str) -> Files {
        let Ok(dir) = fs::read_dir(self.vdir().join(list)) else {
            return Files::new();
        };
        let ics = dir.map(|e| e.unwrap().path());
        ics.filter(|p| p.extension().is_some_and(|e| e == "ics"))
            .map(|p| {
                let name = p.file_name().unwrap().to_string_lossy().into_owned();
                (name, fs::read_to_string(p).unwrap())
            })
            .collect()
    }

    fn conflicts(&self) -> Vec<twydo_core::conflicts::Conflict> {
        let store = ConflictStore::open(&self.vdir_state()).unwrap();
        store.list().unwrap()
    }
}

fn copy_tree(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for e in fs::read_dir(from).unwrap() {
        let e = e.unwrap();
        let to = to.join(e.file_name());
        match e.file_type().unwrap().is_dir() {
            true => copy_tree(&e.path(), &to),
            false => drop(fs::copy(e.path(), to).unwrap()),
        }
    }
}

/// Every path below `dir`, `dir` last.
fn below(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for e in fs::read_dir(dir).unwrap() {
        let e = e.unwrap();
        match e.file_type().unwrap().is_dir() {
            true => out.extend(below(&e.path())),
            false => out.push(e.path()),
        }
    }
    out.push(dir.to_path_buf());
    out
}

/// A copy of a device's backups that nobody can write to, and what is in it.
struct Kept(tempfile::TempDir);

impl Kept {
    fn of(d: &Device) -> Kept {
        let kept = Kept(tempfile::tempdir().unwrap());
        let mut stores = fs::read_dir(d.state().join("backups")).unwrap();
        copy_tree(&stores.next().unwrap().unwrap().path(), &kept.path());
        kept.mode(0o555, 0o444);
        kept
    }

    fn path(&self) -> PathBuf {
        self.0.path().join("backups")
    }

    fn mode(&self, dir: u32, file: u32) {
        for p in below(&self.path()) {
            let mode = if p.is_dir() { dir } else { file };
            fs::set_permissions(&p, fs::Permissions::from_mode(mode)).unwrap();
        }
    }

    fn content(&self) -> BTreeMap<PathBuf, Vec<u8>> {
        let files = below(&self.path()).into_iter().filter(|p| p.is_file());
        files.map(|p| (p.clone(), fs::read(p).unwrap())).collect()
    }
}

impl Drop for Kept {
    fn drop(&mut self) {
        self.mode(0o755, 0o644);
    }
}

/// What the files of a list become in list `to`: each of the ids is another, nothing else.
fn copied(files: &Files, uids: &[&str], to: &str) -> Files {
    let mut out = Files::new();
    for (name, text) in files {
        let mut text = text.clone();
        for uid in uids {
            let new = copy_uid(uid, to);
            for key in ["UID:", "RELATED-TO;RELTYPE=PARENT:"] {
                text = text.replace(&format!("{key}{uid}\r\n"), &format!("{key}{new}\r\n"));
            }
        }
        let uid = name.strip_suffix(".ics").unwrap();
        out.insert(format!("{}.ics", copy_uid(uid, to)), text);
    }
    out
}

fn many(server: &Server, list: &str, n: usize) {
    for i in 0..n {
        let uid = format!("t{i}");
        server.put(list, &uid, &task(&uid, &format!("Task {i}"), ""));
    }
}

#[test]
fn an_empty_account_is_rebuilt_from_a_copy_of_the_backups() {
    require_vdirsyncer!();
    let old = Server::new(&[("home", "Home"), ("other", "Home"), ("empty", "Empty")]);
    let parent = "RELATED-TO;RELTYPE=PARENT:p1\r\n";
    for (list, uid, title, more) in [
        (
            "home",
            "p1",
            "Paint the fence",
            "PRIORITY:1\r\nCATEGORIES:garden\r\n",
        ),
        ("home", "s1", "Buy paint", parent),
        ("home", "s2", "Zażółć gęślą jaźń", parent),
        (
            "home",
            "done",
            "Old",
            "STATUS:COMPLETED\r\nCOMPLETED:20261202T080000Z\r\nPERCENT-COMPLETE:100\r\n",
        ),
        (
            "other",
            "r1",
            "Water the plants",
            "DTSTART;VALUE=DATE:20270104\r\nDUE;VALUE=DATE:20270104\r\nRRULE:FREQ=WEEKLY\r\n\
             BEGIN:VALARM\r\nACTION:DISPLAY\r\nDESCRIPTION:Water\r\nTRIGGER:-PT15M\r\nEND:VALARM\r\n",
        ),
        // Twydo shows this one and cannot edit it.
        (
            "other",
            "odd",
            "Two dates",
            "DUE;VALUE=DATE:20270105\r\nDUE;VALUE=DATE:20270106\r\n",
        ),
        ("other", "plain", "Plain", ""),
    ] {
        old.put(list, uid, &task(uid, title, more));
    }
    let first = Device::new(&old);
    first.sync();
    let id = first.back_up();
    let (home, other) = (first.files("home"), first.files("other"));
    assert_eq!((home.len(), other.len()), (4, 3));
    let kept = Kept::of(&first);
    let content = kept.content();
    drop((first, old));

    let new = Server::new(&[("n1", "Home"), ("n2", "Home")]);
    let (a, b) = (Device::new(&new), Device::new(&new));
    a.sync();
    b.sync();
    let from = kept.path();
    let from = ["--from", from.to_str().unwrap()];
    let lists = a.ok(&["backup", "list", &id, from[0], from[1]]);
    assert!(lists.contains("home") && lists.contains("other"), "{lists}");
    let pairs = [("home", "n1"), ("other", "n2")];
    for (list, to) in pairs {
        let args = [&[id.as_str(), "--list", list, "--to", to], &from[..]].concat();
        let said = a.restore(&args);
        assert!(said.contains(&format!("into Home ({to})")), "{said}");
    }
    a.sync();
    b.sync();
    let want = [
        ("n1", copied(&home, &["p1", "s1", "s2", "done"], "n1")),
        ("n2", copied(&other, &["r1", "odd", "plain"], "n2")),
    ];
    for (list, want) in &want {
        assert_eq!(&a.files(list), want);
        assert_eq!(&new.files(list), want);
        assert_eq!(&b.files(list), want);
    }

    // Once more, also from the second device, changes nothing.
    let calls = twydo_testdav::requests(new.at()).len();
    for d in [&a, &b] {
        for (list, to) in pairs {
            let args = [&[id.as_str(), "--list", list, "--to", to], &from[..]].concat();
            let said = d.restore(&args);
            assert!(said.contains("nothing to restore"), "{said}");
        }
        d.sync();
    }
    let later = twydo_testdav::requests(new.at()).split_off(calls);
    assert!(
        !later
            .iter()
            .any(|r| r.starts_with("PUT") || r.starts_with("DELETE"))
    );
    for (list, want) in &want {
        assert_eq!(&b.files(list), want);
        assert_eq!(&new.files(list), want);
    }
    assert!(a.conflicts().is_empty() && b.conflicts().is_empty());
    assert_eq!(kept.content(), content, "the copy is only read");
}

#[test]
fn lists_emptied_all_at_once_are_copied_into_a_new_list_and_lose_nothing_here() {
    require_vdirsyncer!();
    let server = Server::new(&[("a", "A"), ("b", "B")]);
    for (list, uid) in [("a", "a1"), ("a", "a2"), ("b", "b1"), ("b", "b2")] {
        server.put(list, uid, &task(uid, &format!("Task {uid}"), ""));
    }
    let (here, second) = (Device::new(&server), Device::new(&server));
    here.sync();
    second.sync();
    let id = here.back_up();
    let backed_up = here.files("a");
    second.ok(&["op", "edit", "b1", "--title", "Newer than the backup"]);
    second.sync();
    here.sync();
    let (a, b) = (here.files("a"), here.files("b"));
    assert!(b["b1.ics"].contains("Newer than the backup"));

    server.empty("a");
    server.empty("b");
    here.sync_held();
    add_collection(server.at(), "fresh", "Fresh", "#112233");
    here.sync_held();
    let args = [&id, "--list", "A", "--to", "Fresh"];
    let said = here.restore(&args);
    assert!(said.contains("2 still in your tasks"), "{said}");
    let want = copied(&backed_up, &["a1", "a2"], "fresh");
    for _ in 0..3 {
        here.sync_held();
        assert_eq!(here.files("fresh"), want);
        assert_eq!(server.files("fresh"), want);
        assert_eq!((here.files("a"), here.files("b")), (a.clone(), b.clone()));
    }
}

#[test]
fn a_sync_cut_off_while_it_sends_restored_tasks_ends_with_each_of_them_once() {
    require_vdirsyncer!();
    let old = Server::new(&[("home", "Home")]);
    many(&old, "home", 300);
    let first = Device::new(&old);
    first.sync();
    let id = first.back_up();
    let kept = Kept::of(&first);
    let uids: Vec<String> = (0..300).map(|i| format!("t{i}")).collect();
    let uids: Vec<&str> = uids.iter().map(String::as_str).collect();
    let want = copied(&first.files("home"), &uids, "new");
    assert_eq!(want.len(), 300);

    let server = Server::new(&[("new", "New")]);
    let (here, second) = (Device::new(&server), Device::new(&server));
    here.sync();
    let from = kept.path();
    let args = [
        &id,
        "--list",
        "home",
        "--to",
        "New",
        "--from",
        from.to_str().unwrap(),
    ];
    let said = here.restore(&args);
    assert_eq!(here.files("new"), want);
    // As a daemon that died in the middle leaves it: some files, and the operation still open.
    let op = said.split("tdo op undo ").nth(1).unwrap().trim();
    let entry = here.vdir_state().join(format!("journal/{op}.json"));
    let text = fs::read_to_string(&entry).unwrap();
    let mut v: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(v["stage"], "applied");
    v["stage"] = "prepared".into();
    fs::write(&entry, v.to_string()).unwrap();
    for name in want.keys().skip(20) {
        fs::remove_file(here.vdir().join("new").join(name)).unwrap();
    }
    assert_eq!(here.files("new").len(), 20);
    let said = here.restore(&args);
    assert!(said.contains("nothing to restore"), "{said}");
    assert_eq!(here.files("new"), want);

    here.sync_cut_off(&server, "new", 120);
    assert_eq!(server.files("new").len(), 120);
    assert_eq!(here.files("new"), want);
    here.sync();
    second.sync();
    for files in [here.files("new"), server.files("new"), second.files("new")] {
        assert_eq!(files, want);
    }
    assert!(here.conflicts().is_empty());
}

#[test]
fn a_copy_edited_on_another_device_and_put_back_here_is_a_conflict_with_both_versions() {
    require_vdirsyncer!();
    let server = Server::new(&[("a", "A"), ("r", "R")]);
    server.put("a", "a1", &task("a1", "In the backup", ""));
    let (here, second) = (Device::new(&server), Device::new(&server));
    here.sync();
    let id = here.back_up();
    let args = [id.as_str(), "--task", "a1", "--to", "R"];
    here.restore(&args);
    let copy = copy_uid("a1", "r");
    here.ok(&["op", "edit", &copy, "--title", "Edited here"]);
    here.sync();
    second.sync();
    second.ok(&["op", "edit", &copy, "--title", "Edited there"]);
    second.sync();
    here.restore(&[&args[..], &["--changed"]].concat());
    let file = format!("{copy}.ics");
    assert!(here.files("r")[&file].contains("In the backup"));
    here.sync_held();
    assert!(server.files("r")[&file].contains("Edited there"));
    let kept = here.conflicts();
    assert_eq!(kept.len(), 1, "{kept:?}");
    let shown = here.ok(&["conflicts", "show", &kept[0].id]);
    for title in ["In the backup", "Edited there"] {
        assert!(shown.contains(title), "{title}: {shown}");
    }
}

#[test]
fn a_restored_task_stays_here_when_the_server_empties_its_list_before_the_sync() {
    require_vdirsyncer!();
    let server = Server::new(&[("a", "A"), ("b", "B")]);
    for (list, uid) in [("a", "a1"), ("a", "a2"), ("b", "b1")] {
        server.put(list, uid, &task(uid, &format!("Task {uid}"), ""));
    }
    let here = Device::new(&server);
    here.sync();
    let id = here.back_up();
    let all = here.files("a");
    here.ok(&["op", "delete", "a1"]);
    here.sync();
    assert_eq!(server.files("a").len(), 1);
    here.restore(&[&id, "--task", "a1"]);
    server.empty("a");
    for _ in 0..2 {
        here.sync_held();
        assert_eq!(here.files("a"), all);
    }
    assert_eq!(server.files("b"), here.files("b"));
}

#[test]
fn a_list_another_device_emptied_comes_back_on_every_device() {
    require_vdirsyncer!();
    let server = Server::new(&[("a", "A"), ("b", "B")]);
    for (list, uid) in [("a", "a1"), ("a", "a2"), ("b", "b1")] {
        server.put(list, uid, &task(uid, &format!("Task {uid}"), ""));
    }
    let (here, second) = (Device::new(&server), Device::new(&server));
    here.sync();
    second.sync();
    let id = here.back_up();
    let all = here.files("a");
    server.empty("a");
    here.sync();
    second.sync();
    assert!(here.files("a").is_empty() && second.files("a").is_empty());
    here.restore(&[&id, "--list", "A"]);
    here.sync();
    second.sync();
    for files in [here.files("a"), server.files("a"), second.files("a")] {
        assert_eq!(files, all);
    }
}

#[test]
fn an_only_list_another_device_emptied_comes_back_on_every_device() {
    require_vdirsyncer!();
    let server = Server::new(&[("a", "A")]);
    for uid in ["a1", "a2"] {
        server.put("a", uid, &task(uid, &format!("Task {uid}"), ""));
    }
    let (here, second) = (Device::new(&server), Device::new(&server));
    here.sync();
    second.sync();
    let id = here.back_up();
    let all = here.files("a");
    server.empty("a");
    here.sync();
    second.sync();
    assert!(here.files("a").is_empty() && second.files("a").is_empty());
    here.restore(&[&id, "--all"]);
    here.sync();
    second.sync();
    for files in [here.files("a"), server.files("a"), second.files("a")] {
        assert_eq!(files, all);
    }
}
