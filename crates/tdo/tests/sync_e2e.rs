//! Sync end to end: real vdirsyncer between two filesystem storages, `tdo` as its conflict
//! hook. Content is synthetic. Every test skips when vdirsyncer is not installed.

mod common;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use twydo_core::conflicts::{ConflictKind, ConflictState, ConflictStore, Side};
use twydo_core::sync::hook::{HOOK_LOG_ENV, read_hook_log};
use twydo_core::sync::vdirsyncer;

/// Collection used by [`Pair`].
const COLL: &str = "c1";

/// A synthetic task resource.
fn task(uid: &str, summary: &str) -> String {
    format!(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//twydo test//EN\r\nBEGIN:VTODO\r\n\
         UID:{uid}\r\nSUMMARY:{summary}\r\nEND:VTODO\r\nEND:VCALENDAR\r\n"
    )
}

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

/// A vdirsyncer pair `twydo` between `server/` (storage `twydo_remote`, side a) and `vdir/`
/// (storage `twydo_local`, side b), both holding collection `c1`, with `tdo conflicts hook`
/// as the conflict command, and a tdo config (test write mode) whose `[sync]` has synthetic
/// connection keys; the vdirsyncer config is the one Twydo generates. `new` syncs three tasks `u1`..`u3` once.
struct Pair {
    dir: tempfile::TempDir,
    /// Holds the socket of the short-lived daemons the client commands talk to.
    sock_dir: tempfile::TempDir,
}

impl Drop for Pair {
    /// Stops any daemon a `tdo` call started on demand on this pair's socket, panics included.
    fn drop(&mut self) {
        common::stop_daemon_at(&self.sock_dir.path().join("tdo.sock"));
    }
}

#[allow(dead_code)]
impl Pair {
    fn new() -> Pair {
        Pair::with_sync("")
    }

    /// Like [`Pair::new`], with `extra` lines appended to the `[sync]` table.
    fn with_sync(extra: &str) -> Pair {
        let dir = tempfile::tempdir().unwrap();
        let p = Pair {
            dir,
            sock_dir: common::short_socket_dir(),
        };
        fs::create_dir_all(p.server().join(COLL)).unwrap();
        fs::create_dir_all(p.vdir().join(COLL)).unwrap();
        fs::create_dir_all(p.root().join("config/twydo")).unwrap();
        fs::write(
            p.root().join("config/twydo/config.toml"),
            format!(
                "vdir = \"{}\"\ntimezone = \"UTC\"\n[storage]\nformat = \"new\"\n\
                 [sync]\nurl = \"https://dav.example.test/alice/\"\nusername = \"alice\"\n\
                 password_command = [\"true\"]\n{extra}",
                p.vdir().display(),
            ),
        )
        .unwrap();
        // Each test syncs by hand: no scheduled sync may race it.
        let state =
            twydo_core::store::bind_vdir_state(&p.state().join("twydo"), &p.vdir()).unwrap();
        fs::create_dir_all(state.join("sync")).unwrap();
        fs::write(state.join("sync/off"), "").unwrap();
        for (uid, s) in [("u1", "one"), ("u2", "two"), ("u3", "three")] {
            p.write_vdir(uid, &task(uid, s));
        }
        // No generated vdirsyncer config exists yet: the first sync writes it and discovers.
        let o = p.tdo(&["sync"]);
        assert_eq!(o.status.code(), Some(0), "initial sync: {o:?}");
        assert_eq!(p.read_server("u3"), Some(task("u3", "three")));
        p
    }

    fn root(&self) -> &Path {
        self.dir.path()
    }

    fn server(&self) -> PathBuf {
        self.root().join("server")
    }

    fn vdir(&self) -> PathBuf {
        self.root().join("vdir")
    }

    fn vdirsyncer_config(&self) -> PathBuf {
        twydo_core::sync::vdirsyncer::config_path(&self.vdir_state())
    }

    /// `XDG_STATE_HOME` of `tdo`.
    fn state(&self) -> PathBuf {
        self.root().join("state")
    }

    /// The per-vdir state dir `tdo` uses (journal, lock, conflicts).
    fn vdir_state(&self) -> PathBuf {
        twydo_core::store::vdir_state_dir(&self.state().join("twydo"), &self.vdir()).unwrap()
    }

    fn conflicts(&self) -> ConflictStore {
        ConflictStore::open(&self.vdir_state()).unwrap()
    }

    fn write_server(&self, uid: &str, content: &str) {
        fs::write(self.server().join(COLL).join(format!("{uid}.ics")), content).unwrap();
    }

    fn write_vdir(&self, uid: &str, content: &str) {
        fs::write(self.vdir().join(COLL).join(format!("{uid}.ics")), content).unwrap();
    }

    fn read_server(&self, uid: &str) -> Option<String> {
        fs::read_to_string(self.server().join(COLL).join(format!("{uid}.ics"))).ok()
    }

    fn read_vdir(&self, uid: &str) -> Option<String> {
        fs::read_to_string(self.vdir().join(COLL).join(format!("{uid}.ics"))).ok()
    }

    fn base_cmd(&self) -> Command {
        common::tdo_bin(
            &self.sock_dir.path().join("tdo.sock"),
            &self.root().join("config"),
            &self.state(),
        )
    }

    fn env(&self, cmd: &mut Command) {
        // The generated conflict hook calls `tdo` by name, so its directory leads PATH.
        let hook = env!("CARGO_BIN_EXE_tdo");
        let bin = Path::new(hook).parent().unwrap().to_path_buf();
        let path = std::env::join_paths(std::iter::once(bin).chain(std::env::split_paths(
            &std::env::var_os("PATH").unwrap_or_default(),
        )))
        .unwrap();
        cmd.env("VDIRSYNCER_CONFIG", self.vdirsyncer_config())
            .env("PATH", path)
            .env(vdirsyncer::TEST_REMOTE_ENV, self.server())
            .env("XDG_CONFIG_HOME", self.root().join("config"))
            .env("XDG_STATE_HOME", self.state())
            .env("TWYDO_SOCKET", self.sock_dir.path().join("tdo.sock"))
            .env("XDG_RUNTIME_DIR", self.sock_dir.path().join("run"))
            .env("HOME", self.root())
            .env("TWYDO_NOTIFIER", "off")
            .env_remove(HOOK_LOG_ENV)
            .stdin(Stdio::null());
    }

    /// Runs vdirsyncer with extra environment; returns (exit code, stderr).
    fn vdirsyncer_env(&self, args: &[&str], extra: &[(&str, &Path)]) -> (i32, String) {
        let mut cmd = Command::new("vdirsyncer");
        cmd.args(args);
        self.env(&mut cmd);
        for (k, v) in extra {
            cmd.env(k, v);
        }
        let o = cmd.output().expect("run vdirsyncer");
        (
            o.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&o.stderr).into_owned(),
        )
    }

    fn vdirsyncer(&self, args: &[&str]) -> (i32, String) {
        self.vdirsyncer_env(args, &[])
    }

    fn sync(&self) -> (i32, String) {
        self.vdirsyncer(&["sync", "twydo"])
    }

    fn tdo(&self, args: &[&str]) -> Output {
        // `tdo op`, `tdo sync`, `tdo status`, `tdo backup` and `tdo conflicts` (but not its hook) talk to a daemon. Each call gets a
        // fresh one (test matrix, sync off) that is stopped afterwards: it then starts from
        // what `vdirsyncer` left on disk, with no watcher latency in between.
        let client = matches!(
            args.first(),
            Some(&"op" | &"sync" | &"status" | &"conflicts" | &"backup")
        ) && !args.starts_with(&["conflicts", "hook"]);
        let daemon = client.then(|| self.start_daemon());
        let mut cmd = self.base_cmd();
        cmd.args(args);
        self.env(&mut cmd);
        let out = cmd.output().expect("run tdo");
        drop(daemon);
        out
    }

    fn start_daemon(&self) -> Daemon {
        let mut cmd = self.base_cmd();
        cmd.args(["daemon"])
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        self.env(&mut cmd);
        let child = cmd.spawn().expect("start daemon");
        let sock = self.sock_dir.path().join("tdo.sock");
        let deadline = std::time::Instant::now() + common::WAIT;
        while std::os::unix::net::UnixStream::connect(&sock).is_err() {
            assert!(
                std::time::Instant::now() < deadline,
                "daemon never listened"
            );
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        Daemon {
            child: common::Proc(child),
            sock,
        }
    }

    /// `tdo op args…` against a daemon with the test matrix; asserts success and returns the op id.
    fn op(&self, args: &[&str]) -> String {
        let mut a = vec!["op"];
        a.extend_from_slice(args);
        let o = self.tdo(&a);
        assert!(o.status.success(), "tdo {a:?}: {o:?}");
        String::from_utf8_lossy(&o.stdout).trim().to_string()
    }

    /// `tdo sync`; returns (exit code, stderr).
    fn tdo_sync(&self) -> (i32, String) {
        let o = self.tdo(&["sync"]);
        (
            o.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&o.stderr).into_owned(),
        )
    }

    /// The `tdo op journal` line of entry `id`, if any.
    fn journal_line(&self, id: &str) -> Option<String> {
        let o = self.tdo(&["op", "journal"]);
        assert!(o.status.success(), "{o:?}");
        String::from_utf8_lossy(&o.stdout)
            .lines()
            .find(|l| l.starts_with(id))
            .map(str::to_string)
    }

    fn synced(&self, id: &str) -> bool {
        let line = self.journal_line(id).expect("journal entry");
        assert!(
            line.ends_with("pending") || line.contains("  synced "),
            "{line}"
        );
        line.contains("  synced ")
    }

    fn conflict_dir(&self, id: &str) -> PathBuf {
        self.vdir_state().join("conflicts").join(id)
    }
}

/// A daemon for one `tdo op` call; stopped (and waited for) on drop.
struct Daemon {
    child: common::Proc,
    sock: PathBuf,
}

impl Drop for Daemon {
    fn drop(&mut self) {
        use twydo_daemon::client::Client;
        if let Ok(raw) = Client::connect_raw(&self.sock) {
            let _ = raw.caller().call_timeout::<_, serde_json::Value>(
                "daemon.shutdown",
                twydo_daemon::protocol::methods::ShutdownParams { when_idle: false },
                common::WAIT,
            );
        }
        let _ = common::wait_exit(&mut self.child);
    }
}

/// Edits `u1` on both sides and `u2` on the server only.
fn make_conflict(p: &Pair) -> (String, String) {
    let local = task("u1", "one-local");
    let remote = task("u1", "one-remote");
    p.write_vdir("u1", &local);
    p.write_server("u1", &remote);
    p.write_server("u2", &task("u2", "two-remote"));
    (local, remote)
}

#[test]
fn hook_records_both_versions() {
    require_vdirsyncer!();
    let p = Pair::new();
    let (local, remote) = make_conflict(&p);
    let log = p.root().join("hook.log");
    let (code, err) = p.vdirsyncer_env(&["sync", "twydo"], &[(HOOK_LOG_ENV, &log)]);
    assert_eq!(code, 1, "{err}");

    let open = p.conflicts().unresolved().unwrap();
    assert_eq!(open.len(), 1, "{open:?}");
    let c = &open[0];
    assert_eq!(c.state, ConflictState::Open);
    assert_eq!((c.uid.as_str(), c.collection.as_str()), ("u1", COLL));
    assert_eq!(c.path, format!("{COLL}/u1.ics"));
    assert!(c.held);
    assert_eq!(c.vdir_holds, Side::Local);
    let dir = p.vdir_state().join("conflicts").join(&c.id);
    assert_eq!(fs::read_to_string(dir.join("local.ics")).unwrap(), local);
    assert_eq!(fs::read_to_string(dir.join("remote.ics")).unwrap(), remote);

    // Both sides keep their own version; the other item synced.
    assert_eq!(p.read_vdir("u1"), Some(local));
    assert_eq!(p.read_server("u1"), Some(remote));
    assert_eq!(p.read_vdir("u2"), Some(task("u2", "two-remote")));

    let records = read_hook_log(&log).unwrap();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].uid, "u1");
    assert_eq!(records[0].collection, COLL);
    assert_eq!(records[0].conflict, c.id);
    assert!(!records[0].resolved);
}

#[test]
fn hook_does_not_duplicate_on_rerun() {
    require_vdirsyncer!();
    let p = Pair::new();
    make_conflict(&p);
    assert_eq!(p.sync().0, 1);
    let first = p.conflicts().unresolved().unwrap();
    let log = p.root().join("hook.log");
    let (code, err) = p.vdirsyncer_env(&["sync", "twydo"], &[(HOOK_LOG_ENV, &log)]);
    assert_eq!(code, 1, "{err}");
    let all = p.conflicts().list().unwrap();
    assert_eq!(all.len(), 1, "{all:?}");
    assert_eq!(all[0].id, first[0].id);
    assert_eq!(all[0].state, ConflictState::Open);
    let records = read_hook_log(&log).unwrap();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].conflict, first[0].id);
    assert!(!records[0].resolved);
}

fn chosen_is_applied(side: Side) {
    let p = Pair::new();
    let (local, remote) = make_conflict(&p);
    assert_eq!(p.sync().0, 1);
    let id = p.conflicts().unresolved().unwrap()[0].id.clone();
    p.conflicts().choose(&id, side).unwrap();

    let log = p.root().join("hook.log");
    let (code, err) = p.vdirsyncer_env(&["sync", "twydo"], &[(HOOK_LOG_ENV, &log)]);
    assert_eq!(code, 0, "{err}");
    let kept = match side {
        Side::Local => local,
        Side::Remote => remote,
    };
    // vdirsyncer 0.21.0 reads the hook's files back in Python text mode, so the item it
    // writes has its CRLF line endings turned into LF. The side that already held the chosen
    // version is left alone (vdirsyncer's item hash ignores line endings); only the other
    // side is rewritten.
    let applied = kept.replace("\r\n", "\n");
    let (vdir, server) = match side {
        Side::Local => (kept, applied),
        Side::Remote => (applied, kept),
    };
    assert_eq!(p.read_vdir("u1"), Some(vdir));
    assert_eq!(p.read_server("u1"), Some(server));
    // The hook applies the choice; marking it resolved is the runner's job.
    let c = p.conflicts().get(&id).unwrap().unwrap();
    assert_eq!(c.state, ConflictState::Chosen);
    let records = read_hook_log(&log).unwrap();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].conflict, id);
    assert!(records[0].resolved);
}

#[test]
fn chosen_remote_is_applied_by_hook() {
    require_vdirsyncer!();
    chosen_is_applied(Side::Remote);
}

#[test]
fn chosen_local_is_applied_by_hook() {
    require_vdirsyncer!();
    chosen_is_applied(Side::Local);
}

#[test]
fn remote_changed_again_supersedes() {
    require_vdirsyncer!();
    let p = Pair::new();
    let (local, _) = make_conflict(&p);
    assert_eq!(p.sync().0, 1);
    let old = p.conflicts().unresolved().unwrap()[0].id.clone();
    p.conflicts().choose(&old, Side::Remote).unwrap();
    let newer = task("u1", "one-remote-again");
    p.write_server("u1", &newer);

    let (code, err) = p.sync();
    assert_eq!(code, 1, "{err}");
    let c = p.conflicts().get(&old).unwrap().unwrap();
    assert_eq!(c.state, ConflictState::Superseded);
    let open = p.conflicts().unresolved().unwrap();
    assert_eq!(open.len(), 1, "{open:?}");
    assert_ne!(open[0].id, old);
    assert_eq!(open[0].state, ConflictState::Open);
    assert_eq!(open[0].local.as_deref(), Some(local.as_str()));
    assert_eq!(open[0].remote.as_deref(), Some(newer.as_str()));
    assert_eq!(p.read_vdir("u1"), Some(local));
    assert_eq!(p.read_server("u1"), Some(newer));
}

#[test]
fn unknown_side_exits_2_and_changes_nothing() {
    require_vdirsyncer!();
    let p = Pair::new();
    let x = p.root().join("x");
    let y = p.root().join("y");
    fs::write(&x, task("u1", "x")).unwrap();
    fs::write(&y, task("u1", "y")).unwrap();
    let o = p.tdo(&[
        "conflicts",
        "hook",
        x.to_str().unwrap(),
        y.to_str().unwrap(),
    ]);
    assert_eq!(o.status.code(), Some(2), "{o:?}");
    assert!(
        String::from_utf8_lossy(&o.stderr).contains("twydo_local"),
        "{o:?}"
    );
    assert_eq!(fs::read_to_string(&x).unwrap(), task("u1", "x"));
    assert_eq!(fs::read_to_string(&y).unwrap(), task("u1", "y"));
    assert!(p.conflicts().list().unwrap().is_empty());
}

#[test]
fn edit_is_confirmed_after_sync() {
    require_vdirsyncer!();
    let p = Pair::new();
    let id = p.op(&["edit", "u1", "--title", "one-edited"]);
    assert!(!p.synced(&id));
    let (code, err) = p.tdo_sync();
    assert_eq!(code, 0, "{err}");
    assert!(p.synced(&id));
    let edited = p.read_vdir("u1").unwrap();
    assert!(edited.contains("SUMMARY:one-edited"), "{edited}");
    assert_eq!(p.read_server("u1"), Some(edited));
    assert!(p.conflicts().list().unwrap().is_empty());
}

/// A corrupt manifest costs only the automatic force: the run reconciles, warns, and
/// rewrites the manifest.
#[test]
fn corrupt_manifest_warns_and_sync_completes() {
    require_vdirsyncer!();
    let p = Pair::new();
    assert_eq!(p.tdo_sync().0, 0);
    let manifest = p.vdir_state().join("sync/manifest.json");
    fs::write(&manifest, "{ not json").unwrap();
    let id = p.op(&["edit", "u1", "--title", "one-edited"]);
    let (code, err) = p.tdo_sync();
    assert_eq!(code, 0, "{err}");
    assert!(
        err.contains("tdo: warning: sync/manifest.json is unreadable ("),
        "{err}"
    );
    assert!(
        err.contains(
            "emptied lists will not be applied automatically until the next sync rewrites it"
        ),
        "{err}"
    );
    assert!(p.synced(&id));
    let json: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&manifest).unwrap()).unwrap();
    assert_eq!(
        json["lists"]["c1"].as_array().map(Vec::len),
        Some(3),
        "{json}"
    );
    let (code, err) = p.tdo_sync();
    assert_eq!(code, 0, "{err}");
    assert!(!err.contains("manifest"), "{err}");
}

#[test]
fn local_delete_vs_remote_edit_becomes_conflict() {
    require_vdirsyncer!();
    let p = Pair::new();
    let id = p.op(&["delete", "u2"]);
    let edit = task("u2", "two-remote");
    p.write_server("u2", &edit);
    let (code, err) = p.tdo_sync();
    assert_eq!(code, 1, "{err}");
    let open = p.conflicts().unresolved().unwrap();
    assert_eq!(open.len(), 1, "{open:?}");
    let c = &open[0];
    assert_eq!(c.kind, ConflictKind::LocalDeleteRemoteEdit);
    assert!(!c.held);
    assert_eq!(c.vdir_holds, Side::Remote);
    assert_eq!((c.uid.as_str(), c.path.as_str()), ("u2", "c1/u2.ics"));
    let dir = p.conflict_dir(&c.id);
    assert_eq!(fs::read_to_string(dir.join("remote.ics")).unwrap(), edit);
    assert!(!dir.join("local.ics").exists());
    assert!(p.synced(&id));
}

#[test]
fn remote_delete_vs_local_edit_becomes_conflict() {
    require_vdirsyncer!();
    let p = Pair::new();
    let id = p.op(&["edit", "u3", "--title", "three-local"]);
    let edit = p.read_vdir("u3").unwrap();
    fs::remove_file(p.server().join(COLL).join("u3.ics")).unwrap();
    let (code, err) = p.tdo_sync();
    assert_eq!(code, 1, "{err}");
    let open = p.conflicts().unresolved().unwrap();
    assert_eq!(open.len(), 1, "{open:?}");
    let c = &open[0];
    assert_eq!(c.kind, ConflictKind::RemoteDeleteLocalEdit);
    assert!(!c.held);
    assert_eq!(c.vdir_holds, Side::Local);
    assert_eq!((c.uid.as_str(), c.path.as_str()), ("u3", "c1/u3.ics"));
    let dir = p.conflict_dir(&c.id);
    assert_eq!(fs::read_to_string(dir.join("local.ics")).unwrap(), edit);
    assert!(!dir.join("remote.ics").exists());
    assert!(p.synced(&id));
}

#[test]
fn created_task_upload_is_not_a_conflict() {
    require_vdirsyncer!();
    let p = Pair::new();
    let id = p.op(&["add", "--list", COLL, "--title", "four"]);
    let (code, err) = p.tdo_sync();
    assert_eq!(code, 0, "{err}");
    assert!(p.conflicts().list().unwrap().is_empty());
    assert!(p.synced(&id));
}

/// Twydo edits `u1` and the server edits it too; `tdo sync` holds the conflict.
fn held_conflict(p: &Pair) -> (String, String) {
    let op = p.op(&["edit", "u1", "--title", "one-local"]);
    p.write_server("u1", &task("u1", "one-remote"));
    let (code, err) = p.tdo_sync();
    assert_eq!(code, 1, "{err}");
    let open = p.conflicts().unresolved().unwrap();
    assert_eq!(open.len(), 1, "{open:?}");
    assert!(open[0].held);
    assert!(!p.synced(&op), "a held conflict keeps the entry pending");
    (op, open[0].id.clone())
}

#[test]
fn held_conflict_keeps_entry_pending_until_resolved() {
    require_vdirsyncer!();
    let p = Pair::new();
    let (op, id) = held_conflict(&p);
    // Still held on a rerun.
    assert_eq!(p.tdo_sync().0, 1);
    assert!(!p.synced(&op));
    p.conflicts().choose(&id, Side::Remote).unwrap();
    let (code, err) = p.tdo_sync();
    assert_eq!(code, 0, "{err}");
    assert!(p.synced(&op));
    let c = p.conflicts().get(&id).unwrap().unwrap();
    assert_eq!(c.state, ConflictState::Resolved);
    assert_eq!(
        p.read_vdir("u1"),
        Some(task("u1", "one-remote").replace("\r\n", "\n"))
    );
}

#[test]
fn choice_applied_by_manual_vdirsyncer_resolves() {
    require_vdirsyncer!();
    let p = Pair::new();
    let (op, id) = held_conflict(&p);
    p.conflicts().choose(&id, Side::Remote).unwrap();
    // vdirsyncer by hand: the hook applies the choice but writes no hook log.
    let (code, err) = p.sync();
    assert_eq!(code, 0, "{err}");
    assert_eq!(
        p.conflicts().get(&id).unwrap().unwrap().state,
        ConflictState::Chosen
    );
    let (code, err) = p.tdo_sync();
    assert_eq!(code, 0, "{err}");
    assert_eq!(
        p.conflicts().get(&id).unwrap().unwrap().state,
        ConflictState::Resolved
    );
    assert!(p.synced(&op));
}

#[test]
fn agreeing_sides_resolve_open_conflict() {
    require_vdirsyncer!();
    let p = Pair::new();
    let (op, id) = held_conflict(&p);
    p.write_server("u1", &p.read_vdir("u1").unwrap());
    let (code, err) = p.tdo_sync();
    assert_eq!(code, 0, "{err}");
    let c = p.conflicts().get(&id).unwrap().unwrap();
    assert_eq!(c.state, ConflictState::Resolved);
    assert_eq!(c.choice, None);
    assert!(p.synced(&op));
}

#[test]
fn prune_after_retention() {
    require_vdirsyncer!();
    let p = Pair::with_sync("retention_days = 0\n");
    let id = p.op(&["edit", "u1", "--title", "one-edited"]);
    assert_eq!(p.tdo_sync().0, 0);
    assert!(p.synced(&id));
    std::thread::sleep(std::time::Duration::from_millis(10));
    assert_eq!(p.tdo_sync().0, 0);
    assert_eq!(p.journal_line(&id), None);
}

#[test]
fn server_delete_of_held_item_is_not_lost() {
    require_vdirsyncer!();
    let p = Pair::new();
    let (op, id) = held_conflict(&p);
    let local = p.read_vdir("u1").unwrap();
    // The phone deletes the conflicted task; vdirsyncer re-uploads the local edit (F6).
    fs::remove_file(p.server().join(COLL).join("u1.ics")).unwrap();
    let (code, err) = p.tdo_sync();
    assert_eq!(code, 1, "{err}");
    assert_eq!(
        p.conflicts().get(&id).unwrap().unwrap().state,
        ConflictState::Superseded
    );
    let open = p.conflicts().unresolved().unwrap();
    assert_eq!(open.len(), 1, "{open:?}");
    assert_eq!(open[0].kind, ConflictKind::RemoteDeleteLocalEdit);
    assert_eq!(open[0].local.as_deref(), Some(local.as_str()));
    assert!(p.synced(&op));
}

#[test]
fn twydo_delete_of_held_item_is_not_lost() {
    require_vdirsyncer!();
    let p = Pair::new();
    let (edit, id) = held_conflict(&p);
    let del = p.op(&["delete", "u1"]);
    // vdirsyncer restores the server's edit locally (F6).
    let (code, err) = p.tdo_sync();
    assert_eq!(code, 1, "{err}");
    assert_eq!(
        p.conflicts().get(&id).unwrap().unwrap().state,
        ConflictState::Superseded
    );
    let open = p.conflicts().unresolved().unwrap();
    assert_eq!(open.len(), 1, "{open:?}");
    assert_eq!(open[0].kind, ConflictKind::LocalDeleteRemoteEdit);
    assert_eq!(
        open[0].remote.as_deref(),
        Some(task("u1", "one-remote").as_str())
    );
    assert!(p.synced(&edit));
    assert!(p.synced(&del));
}

/// `tdo sync` with extra args; returns (exit code, stdout, stderr).
fn tdo_sync_args(p: &Pair, extra: &[&str]) -> (i32, String, String) {
    let mut a = vec!["sync"];
    a.extend_from_slice(extra);
    let o = p.tdo(&a);
    (
        o.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&o.stdout).into_owned(),
        String::from_utf8_lossy(&o.stderr).into_owned(),
    )
}

fn coll_state(p: &Pair) -> String {
    let o = p.tdo(&["status"]);
    String::from_utf8_lossy(&o.stdout).into_owned()
}

#[test]
fn twydo_emptying_a_list_is_forced() {
    require_vdirsyncer!();
    let p = Pair::new();
    // A Twydo sync records which tasks the list held.
    assert_eq!(p.tdo_sync().0, 0);
    for u in ["u1", "u2", "u3"] {
        p.op(&["delete", u]);
    }
    let (code, out, err) = tdo_sync_args(&p, &[]);
    assert_eq!(code, 0, "{out}{err}");
    assert!(
        out.contains("applied the emptied list \"c1\" on the server"),
        "{out}"
    );
    for u in ["u1", "u2", "u3"] {
        assert_eq!(p.read_server(u), None);
    }
    assert!(coll_state(&p).contains("c1: ok"), "{}", coll_state(&p));
}

/// One task deleted through Twydo, the others lost some other way: the pending deletion
/// does not account for the whole list, so it is not forced.
#[test]
fn partial_journal_deletion_does_not_force() {
    require_vdirsyncer!();
    let p = Pair::new();
    assert_eq!(p.tdo_sync().0, 0);
    p.op(&["delete", "u1"]);
    for u in ["u2", "u3"] {
        fs::remove_file(p.vdir().join(COLL).join(format!("{u}.ics"))).unwrap();
    }
    let (code, out, err) = tdo_sync_args(&p, &[]);
    assert_eq!(code, 1, "{out}{err}");
    assert!(
        err.contains("was emptied here; to apply that on the server run: tdo sync --force-delete"),
        "{err}"
    );
    assert!(!out.contains("applied the emptied list"), "{out}");
    assert!(coll_state(&p).contains("c1: emptied here"));
    assert_eq!(p.read_server("u2"), Some(task("u2", "two")));
    assert_eq!(p.read_server("u3"), Some(task("u3", "three")));
}

/// A run that fails for the list after downloading a task leaves no evidence: the list is
/// not forced later, even when every task the last clean sync saw was deleted through
/// Twydo, because the downloaded one vanished without a journal entry.
#[test]
fn download_in_failed_run_disables_auto_force() {
    require_vdirsyncer!();
    // vdirsyncer, then an injected failure of c1 while `fail` exists.
    let root = tempfile::tempdir().unwrap();
    let flag = root.path().join("fail");
    let wrapper = root.path().join("vdirsyncer-wrapper");
    fs::write(
        &wrapper,
        format!(
            "#!/bin/sh\nvdirsyncer \"$@\"\nrc=$?\n\
             if [ -e '{}' ] && [ \"$1\" = sync ]; then\n\
             echo 'error: twydo/c1: injected failure' >&2\nexit 1\nfi\nexit $rc\n",
            flag.display()
        ),
    )
    .unwrap();
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&wrapper, fs::Permissions::from_mode(0o755)).unwrap();
    }
    let p = Pair::with_sync(&format!("command = \"{}\"\n", wrapper.display()));
    assert_eq!(p.tdo_sync().0, 0);
    p.write_server("u4", &task("u4", "four"));
    fs::write(&flag, "").unwrap();
    let (code, err) = p.tdo_sync();
    assert_eq!(code, 1, "{err}");
    assert!(err.contains("injected failure"), "{err}");
    assert_eq!(p.read_vdir("u4"), Some(task("u4", "four")), "downloaded");
    fs::remove_file(&flag).unwrap();
    for u in ["u1", "u2", "u3"] {
        p.op(&["delete", u]);
    }
    fs::remove_file(p.vdir().join(COLL).join("u4.ics")).unwrap();
    let (code, out, err) = tdo_sync_args(&p, &[]);
    assert_eq!(code, 1, "{out}{err}");
    assert!(
        err.contains("was emptied here; to apply that on the server run: tdo sync --force-delete"),
        "{err}"
    );
    assert!(!out.contains("applied the emptied list"), "{out}");
    assert_eq!(p.read_server("u4"), Some(task("u4", "four")));
}

/// Without a Twydo sync of the list there is no record of what it held: never forced.
#[test]
fn emptying_before_any_twydo_sync_is_not_forced() {
    require_vdirsyncer!();
    let p = Pair::new();
    // `Pair::new` syncs through Twydo, which records the list; forget that record.
    fs::remove_file(p.vdir_state().join("sync/manifest.json")).unwrap();
    for u in ["u1", "u2", "u3"] {
        p.op(&["delete", u]);
    }
    let (code, out, err) = tdo_sync_args(&p, &[]);
    assert_eq!(code, 1, "{out}{err}");
    assert!(err.contains("was emptied here"), "{err}");
    assert_eq!(p.read_server("u1"), Some(task("u1", "one")));
}

#[test]
fn remote_emptied_is_applied_when_nothing_local_is_lost() {
    require_vdirsyncer!();
    let p = Pair::new();
    for u in ["u1", "u2", "u3"] {
        fs::remove_file(p.server().join(COLL).join(format!("{u}.ics"))).unwrap();
    }
    let (code, out, err) = tdo_sync_args(&p, &[]);
    assert_eq!(code, 0, "{out}{err}");
    assert!(
        out.contains("applied the list \"c1\" emptied on the server"),
        "{out}{err}"
    );
    for u in ["u1", "u2", "u3"] {
        assert_eq!(p.read_vdir(u), None);
    }
}

#[test]
fn remote_emptied_with_a_local_only_task_is_not_forced() {
    require_vdirsyncer!();
    let p = Pair::new();
    for u in ["u1", "u2", "u3"] {
        fs::remove_file(p.server().join(COLL).join(format!("{u}.ics"))).unwrap();
    }
    fs::write(
        p.vdir().join(COLL).join("u9.ics"),
        task("u9", "never synced"),
    )
    .unwrap();
    let (code, out, err) = tdo_sync_args(&p, &[]);
    assert_eq!(code, 1, "{out}{err}");
    assert!(
        err.contains(
            "list \"c1\" was emptied on the server; to apply that here run: tdo sync --force-delete \"c1\""
        ),
        "{err}"
    );
    assert!(p.read_vdir("u1").is_some());
    assert!(coll_state(&p).contains("c1: emptied on the server"));
    let (code, out, err) = tdo_sync_args(&p, &["--force-delete", "c1"]);
    assert_eq!(code, 0, "{out}{err}");
    for u in ["u1", "u2", "u3"] {
        assert_eq!(p.read_vdir(u), None);
    }
    assert!(p.read_vdir("u9").is_some());
    assert!(!out.contains("applied the"), "{out}");
}

#[test]
fn local_emptied_without_journal_is_not_forced() {
    require_vdirsyncer!();
    let p = Pair::new();
    for u in ["u1", "u2", "u3"] {
        fs::remove_file(p.vdir().join(COLL).join(format!("{u}.ics"))).unwrap();
    }
    let (code, out, err) = tdo_sync_args(&p, &[]);
    assert_eq!(code, 1, "{out}{err}");
    assert!(
        err.contains("was emptied here; to apply that on the server run: tdo sync --force-delete"),
        "{err}"
    );
    assert!(coll_state(&p).contains("c1: emptied here"));
    assert_eq!(p.read_server("u1"), Some(task("u1", "one")));
}

/// Local delete of `u2` against a remote edit; returns the open conflict id.
fn local_delete_conflict(p: &Pair) -> String {
    p.op(&["delete", "u2"]);
    p.write_server("u2", &task("u2", "two-remote"));
    assert_eq!(p.tdo_sync().0, 1);
    p.conflicts().unresolved().unwrap()[0].id.clone()
}

/// Server delete of `u3` against a local edit; returns the open conflict id.
fn remote_delete_conflict(p: &Pair) -> String {
    p.op(&["edit", "u3", "--title", "three-local"]);
    fs::remove_file(p.server().join(COLL).join("u3.ics")).unwrap();
    assert_eq!(p.tdo_sync().0, 1);
    p.conflicts().unresolved().unwrap()[0].id.clone()
}

fn stdout(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

#[test]
fn keep_deletion_deletes_everywhere() {
    require_vdirsyncer!();
    let p = Pair::new();
    let id = local_delete_conflict(&p);
    assert!(
        p.read_vdir("u2").is_some(),
        "the vdir holds the remote edit"
    );
    let o = p.tdo(&["conflicts", "resolve", &id, "--keep", "local"]);
    assert!(o.status.success(), "{o:?}");
    assert!(p.read_vdir("u2").is_none());
    assert_eq!(
        p.conflicts().get(&id).unwrap().unwrap().state,
        ConflictState::Resolved
    );
    let (code, err) = p.tdo_sync();
    assert_eq!(code, 0, "{err}");
    assert!(p.read_vdir("u2").is_none());
    assert!(p.read_server("u2").is_none());
}

#[test]
fn keep_edit_after_remote_delete_is_noop() {
    require_vdirsyncer!();
    let p = Pair::new();
    let id = remote_delete_conflict(&p);
    let edit = p.read_vdir("u3").unwrap();
    let o = p.tdo(&["conflicts", "resolve", &id, "--keep", "local"]);
    assert!(o.status.success(), "{o:?}");
    assert!(stdout(&o).contains("already in place"), "{}", stdout(&o));
    assert_eq!(p.read_vdir("u3"), Some(edit.clone()));
    assert_eq!(
        p.conflicts().get(&id).unwrap().unwrap().state,
        ConflictState::Resolved
    );
    let (code, err) = p.tdo_sync();
    assert_eq!(code, 0, "{err}");
    assert_eq!(p.read_vdir("u3"), Some(edit.clone()));
    assert_eq!(p.read_server("u3"), Some(edit));
}

#[test]
fn keep_remote_deletion_removes_local() {
    require_vdirsyncer!();
    let p = Pair::new();
    let id = remote_delete_conflict(&p);
    let o = p.tdo(&["conflicts", "resolve", &id, "--keep", "remote"]);
    assert!(o.status.success(), "{o:?}");
    assert!(p.read_vdir("u3").is_none());
    let (code, err) = p.tdo_sync();
    assert_eq!(code, 0, "{err}");
    assert!(p.read_vdir("u3").is_none());
    assert!(p.read_server("u3").is_none());
}

/// The server deleted the task after the conflict was recorded: the vdir no longer holds the
/// remote edit, so keeping it is not "already in place".
#[test]
fn keep_remote_after_server_delete_is_refused() {
    require_vdirsyncer!();
    let p = Pair::new();
    let id = local_delete_conflict(&p);
    fs::remove_file(p.server().join(COLL).join("u2.ics")).unwrap();
    let (code, err) = p.tdo_sync();
    // An open conflict that is not held is no failure.
    assert_eq!(code, 0, "{err}");
    assert!(p.read_vdir("u2").is_none(), "the server's deletion synced");
    let journal = p.tdo(&["op", "journal"]);
    let o = p.tdo(&["conflicts", "resolve", &id, "--keep", "remote"]);
    assert!(!o.status.success(), "{o:?}");
    assert!(!stdout(&o).contains("already in place"), "{}", stdout(&o));
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(
        err.contains("changed since the conflict was recorded"),
        "{err}"
    );
    assert_eq!(
        p.conflicts().get(&id).unwrap().unwrap().state,
        ConflictState::Open
    );
    assert!(p.read_vdir("u2").is_none(), "nothing written");
    assert_eq!(p.tdo(&["op", "journal"]).stdout, journal.stdout);
}

/// The server edited the task again after a local-delete/remote-edit conflict: the vdir
/// holds a third version, so neither side can be kept, but the task as it is now can.
#[test]
fn keep_current_closes_a_conflict_whose_task_changed() {
    require_vdirsyncer!();
    let p = Pair::new();
    let id = local_delete_conflict(&p);
    let third = task("u2", "two-third");
    p.write_server("u2", &third);
    assert_eq!(p.tdo_sync().0, 0);
    assert_eq!(p.read_vdir("u2"), Some(third.clone()));
    for side in ["local", "remote"] {
        let o = p.tdo(&["conflicts", "resolve", &id, "--keep", side]);
        assert_eq!(o.status.code(), Some(2), "{o:?}");
        let err = String::from_utf8_lossy(&o.stderr);
        assert!(err.contains(&format!("tdo conflicts show {id}")), "{err}");
        assert!(err.contains("--keep current"), "{err}");
    }
    let o = p.tdo(&["conflicts", "show", &id]);
    let shown = stdout(&o);
    assert!(shown.contains("current:\n  SUMMARY: two-third"), "{shown}");
    let o = p.tdo(&["conflicts", "resolve", &id, "--keep", "current"]);
    assert!(o.status.success(), "{o:?}");
    assert!(
        stdout(&o).contains("kept as it is now; conflict resolved"),
        "{}",
        stdout(&o)
    );
    assert_eq!(p.read_vdir("u2"), Some(third.clone()));
    assert_eq!(
        p.conflicts().get(&id).unwrap().unwrap().state,
        ConflictState::Resolved
    );
    let (code, err) = p.tdo_sync();
    assert_eq!(code, 0, "{err}");
    assert_eq!(p.read_server("u2"), Some(third));
}

#[test]
fn keep_current_is_refused_for_a_held_conflict() {
    require_vdirsyncer!();
    let p = Pair::new();
    let (_, id) = held_conflict(&p);
    let o = p.tdo(&["conflicts", "resolve", &id, "--keep", "current"]);
    assert_eq!(o.status.code(), Some(2), "{o:?}");
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(err.contains("keep local or remote"), "{err}");
    assert_eq!(
        p.conflicts().get(&id).unwrap().unwrap().state,
        ConflictState::Open
    );
}

#[test]
fn show_prints_absent_current_file() {
    require_vdirsyncer!();
    let p = Pair::new();
    let id = local_delete_conflict(&p);
    fs::remove_file(p.vdir().join(COLL).join("u2.ics")).unwrap();
    let o = p.tdo(&["conflicts", "show", &id]);
    assert!(o.status.success(), "{o:?}");
    assert!(
        stdout(&o).contains("current:\n  (absent)"),
        "{}",
        stdout(&o)
    );
}

#[test]
fn resolve_held_via_cli() {
    require_vdirsyncer!();
    let p = Pair::new();
    let (op, id) = held_conflict(&p);
    // The later choice wins while the conflict is held.
    let o = p.tdo(&["conflicts", "resolve", &id, "--keep", "local"]);
    assert!(o.status.success(), "{o:?}");
    assert!(stdout(&o).contains("next sync"), "{}", stdout(&o));
    let o = p.tdo(&["conflicts", "resolve", &id, "--keep", "remote"]);
    assert!(o.status.success(), "{o:?}");
    let c = p.conflicts().get(&id).unwrap().unwrap();
    assert_eq!(
        (c.state, c.choice),
        (ConflictState::Chosen, Some(Side::Remote))
    );
    let o = p.tdo(&["conflicts", "resolve", &id, "--keep", "local"]);
    assert!(o.status.success(), "{o:?}");
    let c = p.conflicts().get(&id).unwrap().unwrap();
    assert_eq!(
        (c.state, c.choice),
        (ConflictState::Chosen, Some(Side::Local))
    );
    let (code, err) = p.tdo_sync();
    assert_eq!(code, 0, "{err}");
    assert!(p.synced(&op));
    let c = p.conflicts().get(&id).unwrap().unwrap();
    assert_eq!(c.state, ConflictState::Resolved);
    for side in [p.read_vdir("u1"), p.read_server("u1")] {
        assert!(side.unwrap().contains("SUMMARY:one-local"));
    }
    // Resolved conflicts cannot be resolved again.
    let o = p.tdo(&["conflicts", "resolve", &id, "--keep", "local"]);
    assert!(!o.status.success());
}

#[test]
fn conflicts_show_unknown_id_exits_2() {
    require_vdirsyncer!();
    let p = Pair::new();
    let o = p.tdo(&["conflicts", "show", "nope"]);
    assert_eq!(o.status.code(), Some(2), "{o:?}");
    assert_eq!(
        String::from_utf8_lossy(&o.stderr).trim(),
        "tdo: no conflict nope"
    );
}

#[test]
fn conflicts_lists_kind_in_words() {
    require_vdirsyncer!();
    let p = Pair::new();
    let o = p.tdo(&["conflicts"]);
    assert!(o.status.success(), "{o:?}");
    assert!(stdout(&o).contains("no conflicts"), "{}", stdout(&o));
    let id = local_delete_conflict(&p);
    let o = p.tdo(&["conflicts"]);
    assert!(o.status.success(), "{o:?}");
    let out = stdout(&o);
    assert!(out.contains(&id), "{out}");
    assert!(out.contains("two-remote"), "{out}");
    assert!(
        out.contains("deleted here, edited on another device"),
        "{out}"
    );
    assert!(out.contains("open"), "{out}");
    let o = p.tdo(&["conflicts", "show", &id]);
    assert!(o.status.success(), "{o:?}");
    let out = stdout(&o);
    assert!(out.contains("SUMMARY"), "{out}");
    assert!(out.contains("two-remote"), "{out}");
    assert!(out.contains("deleted"), "{out}");
    assert!(out.contains("remote.ics"), "{out}");
    // `tdo status` words the kind too.
    let o = p.tdo(&["status"]);
    assert!(
        stdout(&o).contains("deleted here, edited on another device"),
        "{}",
        stdout(&o)
    );
}

#[test]
fn hook_uses_the_vdir_of_tdo_sync() {
    // `tdo --vdir <dir> sync` against a config whose vdir is another directory: the hook,
    // started by vdirsyncer without `--vdir`, must record the conflict for `<dir>`.
    require_vdirsyncer!();
    let p = Pair::new();
    let decoy = p.root().join("decoy");
    fs::create_dir_all(decoy.join(COLL)).unwrap();
    let cfg = p.root().join("config/twydo/config.toml");
    let text = fs::read_to_string(&cfg).unwrap().replace(
        &format!("vdir = \"{}\"", p.vdir().display()),
        &format!("vdir = \"{}\"", decoy.display()),
    );
    fs::write(&cfg, text).unwrap();
    let (local, remote) = make_conflict(&p);
    let vdir = p.vdir();
    let o = p.tdo(&["--vdir", vdir.to_str().unwrap(), "sync"]);
    // `--vdir` makes this the one call that starts its own daemon on demand; `Pair`'s Drop
    // stops it.
    let err = String::from_utf8_lossy(&o.stderr);
    assert_eq!(o.status.code(), Some(1), "{err}");
    assert!(err.contains("\"c1\": conflict"), "{err}");
    let open = p.conflicts().unresolved().unwrap();
    assert_eq!(open.len(), 1, "{open:?}");
    assert!(open[0].held);
    assert_eq!(open[0].local.as_deref(), Some(local.as_str()));
    assert_eq!(open[0].remote.as_deref(), Some(remote.as_str()));
}

/// The backstop behind discovery: Twydo never gives vdirsyncer a way to create a list on the
/// server. A local folder without a remote one makes the real `vdirsyncer discover` ask
/// whether to create it; with no input it must give up and create nothing.
#[test]
fn real_vdirsyncer_discover_without_input_creates_nothing() {
    require_vdirsyncer!();
    let p = Pair::new();
    fs::create_dir_all(p.vdir().join("orphan")).unwrap();
    // `vdirsyncer_env` runs the command with no stdin: it reads end of file.
    let (code, stderr) = p.vdirsyncer(&["discover", "twydo"]);
    assert_ne!(code, 0, "discover must fail: {stderr}");
    assert!(
        !p.server().join("orphan").exists(),
        "the remote list was created: {stderr}"
    );
    assert!(p.server().join(COLL).is_dir());
}

#[test]
fn forgetting_a_remote_deleted_collection_refreshes_real_vdirsyncer_cache() {
    require_vdirsyncer!();
    let p = Pair::new();
    fs::create_dir_all(p.server().join("c2")).unwrap();
    fs::create_dir_all(p.vdir().join("c2")).unwrap();
    fs::write(p.server().join("c2/keep.ics"), task("keep", "Keep syncing")).unwrap();
    assert_eq!(p.vdirsyncer(&["discover", "twydo"]).0, 0);
    assert_eq!(p.tdo_sync().0, 0);
    fs::remove_dir_all(p.server().join(COLL)).unwrap();
    let mut cfg =
        twydo_core::config::Config::load(&p.root().join("config/twydo/config.toml")).unwrap();
    cfg.state_dir = Some(p.state().join("twydo"));
    let preview = twydo_core::retired::preview(&cfg, COLL).unwrap();
    let b = twydo_core::retired::forget(&cfg, &preview, chrono::Utc::now()).unwrap();
    let (code, error) = p.tdo_sync();
    assert_eq!(code, 0, "{error}");
    assert!(
        !p.server().join(COLL).exists(),
        "must not recreate the deleted server list"
    );
    assert!(!p.vdir().join(COLL).exists());
    assert!(p.vdir().join("c2/keep.ics").exists());
    assert_eq!(twydo_core::retired::get(&cfg, &b.id).unwrap().tasks, 3);
    assert_eq!(p.tdo_sync().0, 0, "cached list set must stay usable");
}

#[test]
fn forgetting_the_last_collection_does_not_resurrect_it() {
    require_vdirsyncer!();
    let p = Pair::new();
    fs::remove_dir_all(p.server().join(COLL)).unwrap();
    let mut cfg =
        twydo_core::config::Config::load(&p.root().join("config/twydo/config.toml")).unwrap();
    cfg.state_dir = Some(p.state().join("twydo"));
    twydo_core::retired::forget(
        &cfg,
        &twydo_core::retired::preview(&cfg, COLL).unwrap(),
        chrono::Utc::now(),
    )
    .unwrap();
    let (code, error) = p.tdo_sync();
    assert_eq!(code, 0, "{error}");
    assert!(!p.server().join(COLL).exists());
    assert!(!p.vdir().join(COLL).exists());
}

#[test]
fn forgetting_one_of_several_deleted_lists_keeps_remaining_list_guidance() {
    require_vdirsyncer!();
    let p = Pair::new();
    for id in ["c2", "c3"] {
        fs::create_dir_all(p.server().join(id)).unwrap();
        fs::create_dir_all(p.vdir().join(id)).unwrap();
        fs::write(
            p.server().join(id).join("keep.ics"),
            task(id, "Synthetic task"),
        )
        .unwrap();
    }
    assert_eq!(p.vdirsyncer(&["discover", "twydo"]).0, 0);
    assert_eq!(p.tdo_sync().0, 0);
    let c2_path = fs::read_dir(p.vdir().join("c2"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|path| path.extension().is_some_and(|ext| ext == "ics"))
        .expect("downloaded synthetic c2 task");
    fs::remove_dir_all(p.server().join(COLL)).unwrap();
    fs::remove_dir_all(p.server().join("c2")).unwrap();
    let mut cfg =
        twydo_core::config::Config::load(&p.root().join("config/twydo/config.toml")).unwrap();
    cfg.state_dir = Some(p.state().join("twydo"));
    twydo_core::retired::forget(
        &cfg,
        &twydo_core::retired::preview(&cfg, COLL).unwrap(),
        chrono::Utc::now(),
    )
    .unwrap();
    let (code, error) = p.tdo_sync();
    assert_ne!(code, 0, "rediscovery must not recreate c2");
    let status = twydo_core::sync::status::SyncStatus::load(&p.vdir_state()).unwrap();
    assert!(
        status.collections.contains_key("c2"),
        "remaining list lost: {status:?}; {error}"
    );
    assert!(!status.collections.contains_key(COLL));
    assert!(error.contains(":forget-list"), "{error}");
    assert!(!p.server().join("c2").exists());
    assert_eq!(
        fs::read_to_string(&c2_path).unwrap(),
        task("c2", "Synthetic task")
    );
    assert!(
        matches!(status.collections.get("c2"), Some(twydo_core::sync::status::CollState::Error { message }) if message.ends_with("Not Found"))
    );
    twydo_core::retired::forget(
        &cfg,
        &twydo_core::retired::preview(&cfg, "c2").unwrap(),
        chrono::Utc::now(),
    )
    .unwrap();
    let (code, error) = p.tdo_sync();
    assert_eq!(
        code, 0,
        "sync should resume after both confirmations: {error}"
    );
    for id in [COLL, "c2"] {
        assert!(!p.server().join(id).exists(), "must not recreate {id}");
        assert!(!p.vdir().join(id).exists());
    }
    let status = twydo_core::sync::status::SyncStatus::load(&p.vdir_state()).unwrap();
    assert_eq!(
        status.collections.get("c3"),
        Some(&twydo_core::sync::status::CollState::Ok)
    );
    assert!(!status.collections.contains_key("c2"));
    assert!(status.last_error.is_none());
}

/// The vdirsyncer metadata status file of the pair's collection.
fn metadata_status(p: &Pair) -> PathBuf {
    p.vdir_state()
        .join("vdirsyncer/status")
        .join(vdirsyncer::PAIR)
        .join(format!("{COLL}.metadata"))
}

/// A confirmed list save: `order` is on the server and here, and the metadata baseline says so.
fn confirmed_order_save(p: &Pair, order: &str) {
    fs::write(p.vdir().join(COLL).join("order"), order).unwrap();
    vdirsyncer::set_metadata_baseline(&p.vdir_state(), COLL, &[("order", Some(order))]).unwrap();
}

fn order_of(dir: PathBuf) -> Option<String> {
    fs::read_to_string(dir.join(COLL).join("order")).ok()
}

#[test]
fn metasync_adopts_another_devices_order_after_a_confirmed_save() {
    require_vdirsyncer!();
    let p = Pair::new();
    // Both devices hold 1024; this one saves 2048 (the server holds that too), the other then
    // saves 3072 before this device syncs again.
    fs::write(p.server().join(COLL).join("order"), "1024").unwrap();
    fs::write(p.vdir().join(COLL).join("order"), "1024").unwrap();
    let (code, err) = p.vdirsyncer(&["metasync", "twydo"]);
    assert_eq!(code, 0, "{err}");
    confirmed_order_save(&p, "2048");
    fs::write(p.server().join(COLL).join("order"), "3072").unwrap();
    let (code, err) = p.vdirsyncer(&["metasync", "twydo"]);
    assert_eq!(code, 0, "{err}");
    assert!(!err.contains("onflict"), "{err}");
    assert_eq!(order_of(p.vdir()).as_deref(), Some("3072"));
    assert_eq!(order_of(p.server()).as_deref(), Some("3072"));
}

#[test]
fn without_the_baseline_the_same_history_is_a_metadata_conflict() {
    require_vdirsyncer!();
    let p = Pair::new();
    fs::write(p.server().join(COLL).join("order"), "1024").unwrap();
    fs::write(p.vdir().join(COLL).join("order"), "1024").unwrap();
    assert_eq!(p.vdirsyncer(&["metasync", "twydo"]).0, 0);
    // The local save did not touch the baseline: what this test guards the fix against.
    fs::write(p.vdir().join(COLL).join("order"), "2048").unwrap();
    fs::write(p.server().join(COLL).join("order"), "3072").unwrap();
    let (code, _) = p.vdirsyncer(&["metasync", "twydo"]);
    assert_ne!(code, 0);
    assert_eq!(order_of(p.vdir()).as_deref(), Some("2048"));
}

#[test]
fn the_first_reorder_without_any_status_file_adopts_a_later_remote_order() {
    require_vdirsyncer!();
    let p = Pair::new();
    let _ = fs::remove_file(metadata_status(&p));
    confirmed_order_save(&p, "2048");
    assert!(metadata_status(&p).exists());
    // The server still holds no order of its own for the list until the other device saves.
    fs::write(p.server().join(COLL).join("order"), "3072").unwrap();
    let (code, err) = p.vdirsyncer(&["metasync", "twydo"]);
    assert_eq!(code, 0, "{err}");
    assert_eq!(order_of(p.vdir()).as_deref(), Some("3072"));
}

/// Makes a backup; its id.
fn back_up(p: &Pair) -> String {
    let o = p.tdo(&["backup", "now"]);
    assert_eq!(o.status.code(), Some(0), "{o:?}");
    stdout(&o).split_whitespace().nth(1).unwrap().to_string()
}

fn restore(p: &Pair, id: &str, what: &[&str]) {
    let args = [&["backup", "restore", id, "--yes"], what].concat();
    let o = p.tdo(&args);
    assert_eq!(o.status.code(), Some(0), "{o:?}");
    assert!(stdout(&o).contains("\nrestored "), "{o:?}");
}

fn sync_ok(p: &Pair) {
    let (code, text) = p.tdo_sync();
    assert_eq!(code, 0, "{text}");
}

#[test]
fn a_restored_task_goes_back_to_the_server_after_its_deletion_was_synced() {
    require_vdirsyncer!();
    let p = Pair::new();
    let id = back_up(&p);
    // One deleted here, one by another device.
    p.op(&["delete", "u1"]);
    fs::remove_file(p.server().join(COLL).join("u2.ics")).unwrap();
    sync_ok(&p);
    assert_eq!((p.read_server("u1"), p.read_vdir("u2")), (None, None));
    restore(&p, &id, &["--task", "u1", "--task", "u2"]);
    sync_ok(&p);
    sync_ok(&p);
    for (uid, title) in [("u1", "one"), ("u2", "two"), ("u3", "three")] {
        assert_eq!(p.read_server(uid), Some(task(uid, title)));
        assert_eq!(p.read_vdir(uid), Some(task(uid, title)));
    }
}

#[test]
fn the_only_list_comes_back_whole_after_its_files_vanished_here() {
    require_vdirsyncer!();
    let p = Pair::new();
    let id = back_up(&p);
    for uid in ["u1", "u2", "u3"] {
        fs::remove_file(p.vdir().join(COLL).join(format!("{uid}.ics"))).unwrap();
    }
    let (code, _) = p.tdo_sync();
    assert_eq!(code, 1);
    assert!(coll_state(&p).contains("c1: emptied here"));
    // Only a part would tell the next sync that the rest was deleted on purpose.
    let o = p.tdo(&["backup", "restore", &id, "--task", "u1", "--yes"]);
    assert_eq!(o.status.code(), Some(1), "{o:?}");
    assert_eq!(p.read_vdir("u1"), None);
    restore(&p, &id, &["--all"]);
    sync_ok(&p);
    assert!(coll_state(&p).contains("c1: ok"), "{}", coll_state(&p));
    for (uid, title) in [("u1", "one"), ("u2", "two"), ("u3", "three")] {
        assert_eq!(p.read_server(uid), Some(task(uid, title)));
        assert_eq!(p.read_vdir(uid), Some(task(uid, title)));
    }
}

#[test]
fn a_list_emptied_in_twydo_comes_back_on_the_server() {
    require_vdirsyncer!();
    let p = Pair::new();
    let id = back_up(&p);
    for uid in ["u1", "u2", "u3"] {
        p.op(&["delete", uid]);
    }
    sync_ok(&p);
    assert_eq!(p.read_server("u2"), None);
    restore(&p, &id, &["--list", COLL]);
    sync_ok(&p);
    for (uid, title) in [("u1", "one"), ("u2", "two"), ("u3", "three")] {
        assert_eq!(p.read_server(uid), Some(task(uid, title)));
    }
}

#[test]
fn an_edit_from_another_device_survives_a_restore_of_the_old_version() {
    require_vdirsyncer!();
    let p = Pair::new();
    let id = back_up(&p);
    fs::remove_file(p.vdir().join(COLL).join("u1.ics")).unwrap();
    p.write_server("u1", &task("u1", "edited elsewhere"));
    restore(&p, &id, &["--task", "u1"]);
    let _ = p.tdo_sync();
    let edited = Some(task("u1", "edited elsewhere"));
    let kept = p.conflicts().list().unwrap();
    let in_conflict = kept.iter().any(|c| c.uid == "u1");
    assert!(p.read_server("u1") == edited, "{:?}", p.read_server("u1"));
    assert!(
        p.read_vdir("u1") == edited || in_conflict,
        "{:?}",
        p.read_vdir("u1")
    );
}

#[test]
fn a_restore_before_the_deletion_was_synced_leaves_the_server_as_it_was() {
    require_vdirsyncer!();
    let p = Pair::new();
    let id = back_up(&p);
    p.op(&["delete", "u1"]);
    restore(&p, &id, &["--task", "u1"]);
    sync_ok(&p);
    assert_eq!(p.read_server("u1"), Some(task("u1", "one")));
    assert_eq!(p.read_vdir("u1"), Some(task("u1", "one")));
}

#[test]
fn a_list_the_server_empties_after_a_restore_keeps_the_restored_task_here() {
    require_vdirsyncer!();
    let p = Pair::new();
    let id = back_up(&p);
    p.op(&["delete", "u1"]);
    sync_ok(&p);
    restore(&p, &id, &["--task", "u1"]);
    for uid in ["u2", "u3"] {
        fs::remove_file(p.server().join(COLL).join(format!("{uid}.ics"))).unwrap();
    }
    let _ = p.tdo_sync();
    assert_eq!(p.read_vdir("u1"), Some(task("u1", "one")));
}

#[test]
fn undoing_a_restore_of_a_vanished_list_leaves_the_server_copies_alone() {
    require_vdirsyncer!();
    let p = Pair::new();
    let id = back_up(&p);
    for uid in ["u1", "u2", "u3"] {
        fs::remove_file(p.vdir().join(COLL).join(format!("{uid}.ics"))).unwrap();
    }
    assert_eq!(p.tdo_sync().0, 1);
    let o = p.tdo(&["backup", "restore", &id, "--all", "--yes"]);
    let op = stdout(&o);
    let op = op.split("tdo op undo ").nth(1).unwrap().trim();
    p.op(&["undo", op]);
    let _ = p.tdo_sync();
    let _ = p.tdo_sync();
    for uid in ["u1", "u2", "u3"] {
        assert!(p.read_server(uid).is_some(), "{uid}");
    }
}

#[test]
fn a_failed_sync_does_not_let_part_of_a_vanished_list_back() {
    require_vdirsyncer!();
    let p = Pair::new();
    let id = back_up(&p);
    for uid in ["u1", "u2", "u3"] {
        fs::remove_file(p.vdir().join(COLL).join(format!("{uid}.ics"))).unwrap();
    }
    assert_eq!(p.tdo_sync().0, 1);
    let list = p.server().join(COLL);
    let away = p.server().with_file_name("away");
    fs::rename(&list, &away).unwrap();
    fs::write(&list, "no folder").unwrap();
    let _ = p.tdo_sync();
    fs::remove_file(&list).unwrap();
    fs::rename(&away, &list).unwrap();
    assert!(coll_state(&p).contains("c1: error"), "{}", coll_state(&p));
    let o = p.tdo(&["backup", "restore", &id, "--task", "u1", "--yes"]);
    assert_eq!(o.status.code(), Some(1), "{o:?}");
    assert_eq!(p.read_vdir("u1"), None);
    restore(&p, &id, &["--all"]);
    let _ = p.tdo_sync();
    for uid in ["u1", "u2", "u3"] {
        assert!(p.read_server(uid).is_some(), "{uid}");
    }
}

/// The order of docs/backup.md, "After a faulty release".
#[test]
fn damage_that_was_synced_is_repaired_on_both_sides() {
    require_vdirsyncer!();
    let p = Pair::new();
    for i in 4..10 {
        let uid = format!("u{i}");
        let more = match i {
            6 => "DUE;VALUE=DATE:20261228\r\nRRULE:FREQ=DAILY\r\nEND:VTODO",
            8 => "RELATED-TO:u7\r\nEND:VTODO",
            _ => "END:VTODO",
        };
        let text = task(&uid, &format!("task {i}")).replace("END:VTODO", more);
        p.write_server(&uid, &text);
    }
    sync_ok(&p);
    let files = |dir: std::path::PathBuf| -> std::collections::BTreeMap<String, String> {
        let list = fs::read_dir(dir.join(COLL))
            .unwrap()
            .map(|e| e.unwrap().path());
        list.filter(|p| p.extension().is_some_and(|x| x == "ics"))
            .map(|p| {
                let name = p.file_name().unwrap().to_string_lossy().into_owned();
                (name, fs::read_to_string(&p).unwrap())
            })
            .collect()
    };
    let good = files(p.vdir().to_path_buf());
    assert_eq!(good.len(), 9);
    let id = back_up(&p);

    // A faulty version changes, breaks, finishes and deletes tasks, and all of it is synced.
    let put = |uid: &str, text: String| {
        fs::write(p.vdir().join(COLL).join(format!("{uid}.ics")), text).unwrap()
    };
    put("u1", task("u1", "garbled"));
    let two = "DUE;VALUE=DATE:20261230\r\nDUE;VALUE=DATE:20261231\r\nEND:VTODO";
    put("u2", task("u2", "two").replace("END:VTODO", two));
    let half = task("u3", "three");
    put("u3", half[..half.find("SUMMARY").unwrap() + 9].to_string());
    let done = "STATUS:COMPLETED\r\nCOMPLETED:20261226T080000Z\r\nEND:VTODO";
    put("u4", task("u4", "task 4").replace("END:VTODO", done));
    fs::remove_file(p.vdir().join(COLL).join("u5.ics")).unwrap();
    // A repeating task ran ahead, and a family lost its subtask and broke its parent.
    let ahead = good["u6.ics"].replace("20261228", "20270105").replace(
        "END:VTODO",
        "X-TWYDO-OCCURRENCE:20261227T060000Z\r\nEND:VTODO",
    );
    put("u6", ahead);
    put("u7", good["u7.ics"].replace("END:VTODO", two));
    fs::remove_file(p.vdir().join(COLL).join("u8.ics")).unwrap();
    let _ = p.tdo_sync();
    let bad = files(p.server().to_path_buf());
    assert!(bad["u1.ics"].contains("garbled") && bad["u6.ics"].contains("20270105"));
    assert!(!bad.contains_key("u5.ics") && !bad.contains_key("u8.ics"));

    assert_eq!(p.tdo(&["sync", "off"]).status.code(), Some(0));
    let o = p.tdo(&["backup", "diff", &id]);
    assert!(stdout(&o).contains("garbled"), "{o:?}");
    let repair = ["--all", "--changed", "--rewind", "--replace-damaged"];
    restore(&p, &id, &repair);
    assert_eq!(files(p.vdir().to_path_buf()), good);
    assert_eq!(p.tdo(&["sync", "on"]).status.code(), Some(0));
    let _ = p.tdo_sync();
    sync_ok(&p);
    assert_eq!(files(p.vdir().to_path_buf()), good);
    assert_eq!(files(p.server().to_path_buf()), good);
    assert!(p.conflicts().unresolved().unwrap().is_empty());
}
