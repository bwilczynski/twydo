mod common;

#[test]
fn version_flag_prints_name() {
    let none = tempfile::tempdir().unwrap();
    let out = common::tdo_bin(&none.path().join("none.sock"), none.path(), none.path())
        .arg("--version")
        .output()
        .expect("run tdo");
    assert!(out.status.success());
    let stdout = String::from_utf8(out.stdout).unwrap();
    assert!(stdout.starts_with("tdo "), "stdout was {stdout:?}");
}

#[test]
fn compatibility_commands_and_flags_are_gone() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("missing.sock");
    for args in [
        &["check"][..],
        &["daemon", "--matrix", "absent.toml"],
        &["op", "check", "uid", "--matrix", "absent.toml"],
        &[
            "op", "add", "--list", "x", "--title", "x", "--kind", "project",
        ],
        &["op", "edit", "uid", "--kind", "checklist"],
    ] {
        let o = common::tdo_bin(&socket, dir.path(), dir.path())
            .args(args)
            .output()
            .unwrap();
        assert_eq!(o.status.code(), Some(2), "{args:?}");
        assert!(
            String::from_utf8_lossy(&o.stderr).contains("unexpected")
                || String::from_utf8_lossy(&o.stderr).contains("unrecognized"),
            "{o:?}"
        );
        assert!(!socket.exists());
    }
}

mod export {
    use std::path::PathBuf;
    use std::process::Output;

    fn root() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
    }

    fn sample() -> &'static str {
        "crates/twydo-core/tests/data/sample-vdir"
    }

    fn stdout(o: &Output) -> String {
        String::from_utf8(o.stdout.clone()).unwrap()
    }

    /// An environment for the sample vdir (absolute, so the daemon finds it from anywhere).
    fn sample_env() -> crate::common::VdirEnv {
        crate::common::VdirEnv::new(&root().join(sample()))
    }

    #[test]
    fn export_json_sample() {
        let env = sample_env();
        let cfg = env.config_dir().join("twydo");
        std::fs::create_dir_all(&cfg).unwrap();
        std::fs::write(
            cfg.join("config.toml"),
            "vdir = \"/nonexistent/overridden\"\ntimezone = \"America/New_York\"\n[storage]\nformat = \"new\"\n",
        )
        .unwrap();
        let o = env.tdo(&["export-json"]);
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        let v: serde_json::Value = serde_json::from_str(&stdout(&o)).unwrap();
        assert_eq!(v["schema"], 2);
        assert_eq!(v["collections"].as_array().unwrap().len(), 3);
        let tasks = v["tasks"].as_array().unwrap();
        assert_eq!(tasks.len(), 16);
    }

    #[test]
    fn config_supplies_vdir_and_timezone() {
        let env = crate::common::TestEnv::new("");
        let sample = root().join(sample());
        std::fs::write(
            env.config_path(),
            format!(
                "vdir = \"{}\"\nstate_dir = \"{}\"\ntimezone = \"Asia/Tokyo\"\n[storage]\nformat = \"new\"\n",
                sample.display(),
                env.root.path().join("state").display()
            ),
        )
        .unwrap();
        let o = env.tdo_cmd().arg("export-json").output().unwrap();
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        let v: serde_json::Value = serde_json::from_str(&stdout(&o)).unwrap();
        let t = v["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["summary"] == "Pay water bill")
            .unwrap();
        assert_eq!(t["due"], "2026-11-06T09:00:00-05:00");
    }

    #[test]
    fn invalid_config_exits_2() {
        let env = sample_env();
        let cfg = env.config_dir();
        std::fs::create_dir_all(cfg.join("twydo")).unwrap();
        std::fs::write(cfg.join("twydo/config.toml"), "bogus = 1\n").unwrap();
        let o = env.tdo(&["export-json"]);
        assert_eq!(o.status.code(), Some(2));
        let err = String::from_utf8_lossy(&o.stderr);
        assert!(
            err.contains("config.toml") || err.contains("bogus"),
            "{err}"
        );
    }
}

#[cfg(unix)]
mod sync {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::path::{Path, PathBuf};
    use std::process::{Command, Output};
    use std::time::{Duration, Instant};

    /// A temp dir holding `xdg/twydo/config.toml`, `vdir/c1/` and `state/`.
    struct Fx {
        dir: tempfile::TempDir,
        /// Holds the socket of the daemon the commands start on demand.
        sock_dir: tempfile::TempDir,
    }

    impl Drop for Fx {
        fn drop(&mut self) {
            crate::common::stop_daemon_at(&self.socket());
        }
    }

    impl Fx {
        /// `sync` is the `[sync]` table body, or `None` for no `[sync]`.
        fn new(sync: Option<&str>) -> Fx {
            let fx = Fx {
                dir: tempfile::tempdir().unwrap(),
                sock_dir: crate::common::short_socket_dir(),
            };
            fs::create_dir_all(fx.path("vdir/c1")).unwrap();
            fs::create_dir_all(fx.path("xdg/twydo")).unwrap();
            fx.configure(sync);
            fx
        }

        /// `[sync]` whose command is a fake `sh` script (`metasync` off); `body` gets the
        /// fixture so the script can name files in it.
        fn with_fake(body: impl FnOnce(&Fx) -> String) -> Fx {
            let fx = Fx::new(None);
            let fake = fx.path("fake.sh");
            write_script(&fake, &body(&fx));
            fx.configure(Some(&format!(
                "command = \"{}\"\nmetasync = false",
                fake.display()
            )));
            fx.auto_off();
            // As after a first sync: the generated vdirsyncer config exists, so the fake sees
            // only the calls a test asks for.
            let cfg = twydo_core::config::Config::load(&fx.config_path()).unwrap();
            let state = twydo_core::store::bind_vdir_state(&cfg.state_dir(), &cfg.vdir).unwrap();
            twydo_core::sync::vdirsyncer::ensure(&cfg, cfg.sync.as_ref().unwrap(), &state).unwrap();
            let _ = fs::remove_file(state.join("sync/rediscover"));
            fx
        }

        fn configure(&self, sync: Option<&str>) {
            let mut text = format!(
                "vdir = \"{}\"\nstate_dir = \"{}\"\n",
                self.path("vdir").display(),
                self.path("state").display()
            );
            text.push_str("[storage]\nformat = \"new\"\n");
            if let Some(body) = sync {
                text.push_str(&format!("\n[sync]\n{}{body}\n", crate::common::SYNC_KEYS));
            }
            fs::write(self.config_path(), text).unwrap();
        }

        /// Switches automatic sync off on disk: the daemon's own syncs (startup, periodic)
        /// would race the explicit ones.
        fn auto_off(&self) {
            let state = twydo_core::store::bind_vdir_state(&self.path("state"), &self.path("vdir"))
                .unwrap();
            fs::create_dir_all(state.join("sync")).unwrap();
            fs::write(state.join("sync/off"), "").unwrap();
        }

        fn socket(&self) -> PathBuf {
            self.sock_dir.path().join("tdo.sock")
        }

        fn path(&self, rel: &str) -> PathBuf {
            self.dir.path().join(rel)
        }

        fn config_path(&self) -> PathBuf {
            self.path("xdg/twydo/config.toml")
        }

        fn tdo(&self, args: &[&str]) -> Output {
            crate::common::tdo_bin(&self.socket(), &self.path("xdg"), &self.path("xdg-state"))
                .args(args)
                .env("XDG_RUNTIME_DIR", self.sock_dir.path().join("run"))
                .env("HOME", self.dir.path())
                .output()
                .expect("run tdo")
        }
    }

    fn stderr(o: &Output) -> String {
        String::from_utf8_lossy(&o.stderr).into_owned()
    }

    fn stdout(o: &Output) -> String {
        String::from_utf8_lossy(&o.stdout).into_owned()
    }

    /// Writes an executable `sh` script and waits until it can be executed (a script
    /// written while another test thread forks can briefly fail with ETXTBSY). Every
    /// script answers `__probe` by exiting at once.
    fn write_script(path: &Path, body: &str) {
        fs::write(
            path,
            format!("#!/bin/sh\n[ \"$1\" = __probe ] && exit 0\n{body}\n"),
        )
        .unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            match Command::new(path).arg("__probe").status() {
                Ok(st) => {
                    assert!(st.success(), "probe of {} failed", path.display());
                    return;
                }
                Err(e) if e.raw_os_error() == Some(26) && Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(e) => panic!("cannot run {}: {e}", path.display()),
            }
        }
    }

    #[test]
    fn sync_without_config_exits_2() {
        let fx = Fx::new(None);
        let o = fx.tdo(&["sync"]);
        assert_eq!(o.status.code(), Some(2));
        assert!(
            stderr(&o).contains("sync is not configured: add a [sync] table (docs/sync.md)"),
            "{}",
            stderr(&o)
        );
    }

    #[test]
    fn status_without_sync_exits_2() {
        let fx = Fx::new(None);
        let o = fx.tdo(&["status"]);
        assert_eq!(o.status.code(), Some(2), "{}", stderr(&o));
        assert!(
            stderr(&o).contains("tdo: sync is not configured: add a [sync] table (docs/sync.md)"),
            "{}",
            stderr(&o)
        );
    }

    #[test]
    fn status_prints_never_synced() {
        let fx = Fx::new(Some("command = \"/nonexistent/vdirsyncer\""));
        let o = fx.tdo(&["status"]);
        assert!(o.status.success(), "{}", stderr(&o));
        let out = stdout(&o);
        assert!(out.contains("last sync: never"), "{out}");
        assert!(out.contains("pending: 0"), "{out}");
        assert!(out.contains("conflicts: 0"), "{out}");
    }

    #[test]
    fn status_prints_the_notifiers_error_text_as_is() {
        let fx = Fx::new(Some("command = \"/nonexistent/vdirsyncer\""));
        // A reminder an hour overdue and a command that cannot run: the delivery fails.
        let due = (chrono::Utc::now() - chrono::Duration::hours(1)).format("%Y%m%dT%H%M%SZ");
        fs::write(
            fx.path("vdir/c1/u1.ics"),
            format!(
                "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//synthetic//EN\r\nBEGIN:VTODO\r\n\
                 UID:u1\r\nSUMMARY:Ping\r\nDUE:{due}\r\nBEGIN:VALARM\r\n\
                 ACTION:DISPLAY\r\nTRIGGER;RELATED=END:PT0S\r\nEND:VALARM\r\n\
                 END:VTODO\r\nEND:VCALENDAR\r\n"
            ),
        )
        .unwrap();
        let mut text = fs::read_to_string(fx.config_path()).unwrap();
        text.push_str("\n[notifications]\ncommand = [\"/nonexistent/notify\"]\n");
        fs::write(fx.config_path(), text).unwrap();
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            let o = fx.tdo(&["status"]);
            assert!(o.status.success(), "{}", stderr(&o));
            let out = stdout(&o);
            if let Some(line) = out
                .lines()
                .find(|l| l.starts_with("cannot deliver reminders"))
            {
                assert!(!line.contains("reminders not delivered"), "{line}");
                assert!(!line.contains("Ping"), "{line}");
                return;
            }
            assert!(Instant::now() < deadline, "no notifier error line: {out}");
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    #[test]
    fn normal_start_refuses_an_old_config_before_sync_or_recovery() {
        for storage in ["", "[storage]\nformat = \"legacy\"\n"] {
            let (fx, state) = stopped_source();
            let text = fs::read_to_string(fx.config_path()).unwrap() + storage;
            fs::write(fx.config_path(), &text).unwrap();
            let status = state.join("sync/status.json");
            let before = fs::read(&status).unwrap();
            let o = fx.tdo(&["daemon", "ping"]);
            assert!(!o.status.success(), "{o:?}");
            assert!(stderr(&o).contains("import"), "{}", stderr(&o));
            assert_eq!(fs::read_to_string(fx.config_path()).unwrap(), text);
            assert_eq!(fs::read(&status).unwrap(), before);
            assert!(!state.join("journal").exists());
            assert!(!fx.socket().exists());
        }
    }

    fn stopped_source() -> (Fx, PathBuf) {
        use twydo_core::sync::status::{CollState, SyncStatus};
        let fx = Fx::with_fake(|_| "exit 1".into());
        let old = fs::read_to_string(fx.config_path())
            .unwrap()
            .replace("[storage]\nformat = \"new\"\n", "");
        fs::write(fx.config_path(), old).unwrap();
        let cfg = twydo_core::config::Config::load(&fx.config_path()).unwrap();
        let state = twydo_core::store::bind_vdir_state(&cfg.state_dir(), &cfg.vdir).unwrap();
        fs::write(state.join("daemon.lock"), "").unwrap();
        crate::common::write_released_pairing(&state, &cfg);
        let now = chrono::Utc::now();
        SyncStatus {
            last_attempt: Some(now),
            last_success: Some(now),
            collections: [("c1".to_string(), CollState::Ok)].into(),
            ..SyncStatus::default()
        }
        .save(&state)
        .unwrap();
        (fx, state)
    }

    fn frozen(fx: &Fx) -> Output {
        fx.tdo(&[
            "status",
            "--freeze-check",
            "--config",
            fx.config_path().to_str().unwrap(),
        ])
    }

    #[test]
    fn freeze_check_accepts_clean_released_state_without_a_daemon() {
        let (fx, state) = stopped_source();
        let task = fx.path("vdir/c1/broken.ics");
        fs::write(&task, "broken").unwrap();
        let status = state.join("sync/status.json");
        let before = fs::read(&status).unwrap();
        let o = frozen(&fx);
        assert_eq!(o.status.code(), Some(0), "{}{}", stdout(&o), stderr(&o));
        assert_eq!(fs::read(&status).unwrap(), before);
        assert_eq!(fs::read_to_string(task).unwrap(), "broken");
        assert!(!fx.socket().exists());
        let lock = state.join("daemon.lock");
        fs::remove_file(&lock).unwrap();
        assert_eq!(frozen(&fx).status.code(), Some(1));
        assert!(!lock.exists());
        fs::remove_dir_all(&state).unwrap();
        assert_eq!(frozen(&fx).status.code(), Some(1));
        assert_eq!(fx.tdo(&["status", "--freeze-check"]).status.code(), Some(2));
    }

    #[test]
    fn freeze_check_never_runs_the_password_command() {
        let (fx, _) = stopped_source();
        let marker = fx.path("password-ran");
        let path = fx.config_path();
        let config = fs::read_to_string(&path)
            .unwrap()
            .lines()
            .map(|line| {
                if line.starts_with("password_command") {
                    format!("password_command = [\"touch\", {:?}]", marker)
                } else {
                    line.to_string()
                }
            })
            .collect::<Vec<_>>()
            .join("\n");
        fs::write(path, config).unwrap();
        let o = frozen(&fx);
        assert_eq!(o.status.code(), Some(0), "{}{}", stdout(&o), stderr(&o));
        assert!(!marker.exists());
    }

    #[test]
    fn freeze_check_exits_one_and_names_the_pending_edit() {
        let (fx, state) = stopped_source();
        let entry = twydo_core::store::journal::Entry {
            bulk: None,
            cut: false,
            notices: Vec::new(),
            format: 1,
            id: "20991231T000000Z-0000ffff".to_string(),
            created: chrono::Utc::now() + chrono::Duration::hours(1),
            kind: "edit".to_string(),
            uids: vec!["uid-a".to_string()],
            stage: twydo_core::store::journal::Stage::Applied,
            inverse_of: None,
            from_queue: None,
            request: None,
            synced: None,
            holds: Vec::new(),
            family: None,
            families: Vec::new(),
            writes: Vec::new(),
            storage: Default::default(),
        };
        twydo_core::store::journal::Journal::open(&state)
            .unwrap()
            .prepare(&entry)
            .unwrap();
        let o = frozen(&fx);
        assert_eq!(o.status.code(), Some(1), "{}{}", stdout(&o), stderr(&o));
        assert!(stdout(&o).contains("1 journal entr"), "{}", stdout(&o));
    }

    #[test]
    fn clean_sync_exits_0_and_status_shows_it() {
        let fx = Fx::with_fake(|_| "echo 'Syncing twydo/c1' >&2".into());
        let o = fx.tdo(&["sync"]);
        assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
        let o = fx.tdo(&["sync", "--background"]);
        assert_eq!(o.status.code(), Some(0));
        assert!(o.stdout.is_empty() && o.stderr.is_empty(), "{o:?}");
        let out = stdout(&fx.tdo(&["status"]));
        assert!(!out.contains("last sync: never"), "{out}");
        assert!(
            out.contains("  c1: ok"),
            "no display name: the id alone: {out}"
        );
        // #70: a named list shows its name next to the id.
        fs::write(fx.path("vdir/c1/displayname"), "Errands\n").unwrap();
        let o = fx.tdo(&["sync"]);
        assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
        let out = stdout(&fx.tdo(&["status"]));
        assert!(out.contains("  c1 (Errands): ok"), "{out}");
    }

    #[test]
    fn failed_sync_exits_1() {
        let fx = Fx::with_fake(|_| "echo 'error: Connection refused' >&2\nexit 1".into());
        let o = fx.tdo(&["sync"]);
        assert_eq!(o.status.code(), Some(1));
        assert!(stderr(&o).contains("Connection refused"), "{}", stderr(&o));
        let out = stdout(&fx.tdo(&["status"]));
        assert!(out.contains("failures: 1"), "{out}");
    }

    #[test]
    fn force_delete_resolves_display_name() {
        let fx = Fx::with_fake(|fx| format!("echo \"$@\" >> '{}'", fx.path("args.txt").display()));
        fs::write(fx.path("vdir/c1/displayname"), "Errands\n").unwrap();
        let o = fx.tdo(&["sync", "--force-delete", "Errands"]);
        assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
        assert_eq!(
            fs::read_to_string(fx.path("args.txt")).unwrap(),
            "sync --force-delete twydo/c1\n"
        );
        let o = fx.tdo(&["sync", "--force-delete", "nope"]);
        assert_eq!(o.status.code(), Some(2));
        assert!(stderr(&o).contains("nope"), "{}", stderr(&o));
    }

    #[test]
    fn discover_flag_conflicts_with_switch_and_background() {
        let fx = Fx::with_fake(|_| "exit 0".into());
        let o = fx.tdo(&["sync", "--discover", "on"]);
        assert_eq!(o.status.code(), Some(2));
        assert!(stderr(&o).contains("cannot be used with"), "{}", stderr(&o));
        let o = fx.tdo(&["sync", "--discover", "--background"]);
        assert_eq!(o.status.code(), Some(2));
    }

    /// `--discover` asks the daemon to discover first: the test pair is not a CalDAV pair,
    /// so the helper refuses, which makes the run a problem (exit 1) while the ordinary
    /// sync still runs. A plain `tdo sync` never discovers.
    #[test]
    fn discover_flag_sends_discovery_and_plain_sync_does_not() {
        let fx = Fx::with_fake(|fx| format!("echo \"$@\" >> '{}'", fx.path("args.txt").display()));
        let o = fx.tdo(&["sync"]);
        assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
        let o = fx.tdo(&["sync", "--discover"]);
        assert_eq!(o.status.code(), Some(1), "{}", stderr(&o));
        assert!(stderr(&o).contains("discover"), "{}", stderr(&o));
        assert_eq!(
            fs::read_to_string(fx.path("args.txt")).unwrap(),
            "sync twydo\nsync twydo\n"
        );
        let out = stdout(&fx.tdo(&["status"]));
        assert!(out.contains("discovery error: "), "{out}");
    }

    #[test]
    fn sync_off_and_on_switch_automatic_sync() {
        let fx = Fx::with_fake(|fx| format!("touch '{}'", fx.path("marker").display()));
        let o = fx.tdo(&["sync", "off"]);
        assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
        assert!(stdout(&o).contains("automatic sync off"), "{}", stdout(&o));
        let out = stdout(&fx.tdo(&["status"]));
        assert!(out.contains("automatic sync: off"), "{out}");
        let o = fx.tdo(&["sync", "--background"]);
        assert_eq!(o.status.code(), Some(0));
        assert!(
            !fx.path("marker").exists(),
            "a background sync ran while off"
        );

        let o = fx.tdo(&["sync", "on"]);
        assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
        assert!(stdout(&o).contains("automatic sync on"), "{}", stdout(&o));
        let out = stdout(&fx.tdo(&["status"]));
        assert!(out.contains("automatic sync: on"), "{out}");
    }

    /// Final review: once the switch is on, an error reading the unsynced edits starts a
    /// sync (which checks again) rather than reporting the switch as failed.
    #[test]
    fn sync_on_succeeds_when_the_edits_cannot_be_read() {
        let fx = Fx::with_fake(|_| "exit 0".into());
        let o = fx.tdo(&["sync", "off"]);
        assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
        let state = twydo_core::store::vdir_state_dir(&fx.path("state"), &fx.path("vdir")).unwrap();
        fs::create_dir_all(state.join("journal")).unwrap();
        fs::write(state.join("sync/status.json"), "not json").unwrap();
        let o = fx.tdo(&["sync", "on"]);
        assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
        assert!(stdout(&o).contains("automatic sync on"), "{}", stdout(&o));
    }

    #[test]
    fn sync_waits_behind_a_running_sync_instead_of_failing() {
        let fx =
            Fx::with_fake(|fx| format!("echo run >> '{}'\nsleep 2", fx.path("runs.txt").display()));
        // Start the daemon first, so both commands find it.
        assert_eq!(fx.tdo(&["sync", "off"]).status.code(), Some(0));
        let spawn = || {
            crate::common::tdo_bin(&fx.socket(), &fx.path("xdg"), &fx.path("xdg-state"))
                .arg("sync")
                .env("XDG_RUNTIME_DIR", fx.sock_dir.path().join("run"))
                .env("HOME", fx.dir.path())
                .stdin(std::process::Stdio::null())
                .spawn()
                .unwrap()
        };
        let (mut a, mut b) = (spawn(), spawn());
        assert!(a.wait().unwrap().success());
        assert!(b.wait().unwrap().success());
        let runs = fs::read_to_string(fx.path("runs.txt")).unwrap();
        assert_eq!(runs.lines().count(), 2, "{runs}");
    }

    #[test]
    fn background_flag_only_keeps_the_daemon_alive() {
        let fx = Fx::with_fake(|fx| format!("echo run >> '{}'", fx.path("runs.txt").display()));
        let o = fx.tdo(&["sync", "--background"]);
        assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
        assert!(o.stdout.is_empty() && o.stderr.is_empty(), "{o:?}");
        let o = fx.tdo(&["sync", "--background", "--when-due"]);
        assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
        assert!(o.stdout.is_empty() && o.stderr.is_empty(), "{o:?}");
        let c = twydo_daemon::client::Client::connect_raw(&fx.socket()).expect("daemon answers");
        let _: twydo_daemon::protocol::methods::DaemonInfo = c
            .caller()
            .call_timeout("daemon.info", serde_json::json!({}), Duration::from_secs(5))
            .unwrap();
        std::thread::sleep(Duration::from_secs(1));
        assert!(!fx.path("runs.txt").exists(), "a sync ran");
    }

    #[test]
    fn sync_switch_goes_through_the_daemon() {
        let fx = Fx::with_fake(|_| "exit 0".into());
        let auto = || {
            let hello = twydo_daemon::protocol::methods::HelloParams {
                client: "test".into(),
                version: "0".into(),
                protocol: twydo_daemon::PROTOCOL,

                session: None,
                instance: twydo_daemon::paths::instance_for(&fx.config_path(), None).unwrap(),
            };
            let (c, _) =
                twydo_daemon::client::Client::connect(&fx.socket(), hello).expect("daemon");
            let s: twydo_daemon::protocol::methods::StatusView = c
                .caller()
                .call_timeout("status.get", serde_json::json!({}), Duration::from_secs(5))
                .unwrap();
            s.sync.expect("sync is configured").auto
        };
        assert_eq!(fx.tdo(&["sync", "on"]).status.code(), Some(0));
        assert!(auto());
        let o = fx.tdo(&["sync", "off"]);
        assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
        assert!(!auto());
    }

    /// A refusal for a queued edit-titled `label`, not yet shown.
    fn record_refusal(fx: &Fx, label: &str) {
        use chrono::Utc;
        use twydo_core::edit::Op;
        use twydo_core::store::journal::{Entry, Stage};
        use twydo_core::store::queue::{FORMAT, Item, Kind, Prepared, Queue, new_id, origin};
        let at = Utc::now();
        let item = Item {
            format: FORMAT,
            id: new_id(at),
            created: at,
            origin: origin("op"),
            label: label.to_string(),
            request: None,
            kind: Kind::Op {
                op: Op::Complete {
                    uid: "uid-a".into(),
                },
                prepared: Prepared {
                    notices: Vec::new(),
                    entry: Entry {
                        bulk: None,
                        cut: false,
                        notices: Vec::new(),
                        format: 1,
                        id: "x".into(),
                        created: at,
                        kind: "edit".into(),
                        uids: vec!["uid-a".into()],
                        stage: Stage::Prepared,
                        inverse_of: None,
                        from_queue: None,
                        request: None,
                        synced: None,
                        holds: Vec::new(),
                        family: None,
                        families: Vec::new(),
                        writes: Vec::new(),
                        storage: Default::default(),
                    },
                    holds: Vec::new(),
                    family: None,
                    families: Vec::new(),
                    standings: Default::default(),
                },
            },
            storage: Default::default(),
        };
        let state = twydo_core::store::vdir_state_dir(&fx.path("state"), &fx.path("vdir")).unwrap();
        let q = Queue::open(&state).unwrap();
        q.push(&item).unwrap();
        assert!(q.claim(&item.id).unwrap());
        q.refuse(&item, "changed on disk", true, at).unwrap();
    }

    #[test]
    fn sync_prints_unshown_refusals_once() {
        let fx = Fx::with_fake(|_| "exit 0".into());
        record_refusal(&fx, "Synthetic task");
        let o = fx.tdo(&["sync"]);
        assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
        assert!(
            stderr(&o).contains("Not saved: \"Synthetic task\" changed on another device"),
            "{}",
            stderr(&o)
        );
        let o = fx.tdo(&["sync"]);
        assert!(!stderr(&o).contains("Not saved"), "{}", stderr(&o));
    }

    #[test]
    fn sync_off_without_config_exits_2() {
        let fx = Fx::new(None);
        for arg in ["off", "on"] {
            let o = fx.tdo(&["sync", arg]);
            assert_eq!(o.status.code(), Some(2));
            assert!(
                stderr(&o).contains("sync is not configured: add a [sync] table (docs/sync.md)"),
                "{}",
                stderr(&o)
            );
        }
    }
}

mod conflicts {
    use chrono::Utc;
    use twydo_core::conflicts::{ConflictKind, ConflictStore, NewConflict, Side};

    fn version(amount: &str, extra: &str) -> String {
        format!(
            "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VTODO\r\nUID:u1\r\nSUMMARY:Synthetic bill\r\n\
             X-TWYDO-FIELD;X-NAME=Amount;X-PER=OCCURRENCE:{amount}\r\n{extra}\
             END:VTODO\r\nEND:VCALENDAR\r\n"
        )
    }

    fn shown(local: String, remote: String) -> String {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("work")).unwrap();
        let env = crate::common::VdirEnv::new(dir.path());
        let config = env.config_dir().join("twydo");
        std::fs::create_dir_all(&config).unwrap();
        let toml = format!("vdir = {:?}\n[storage]\nformat = \"new\"\n", dir.path());
        std::fs::write(config.join("config.toml"), toml).unwrap();
        let state_dir = env.config_dir().with_file_name("state").join("twydo");
        let state = twydo_core::store::bind_vdir_state(&state_dir, dir.path()).unwrap();
        let conflict = ConflictStore::open(&state)
            .unwrap()
            .record(
                NewConflict {
                    uid: "u1".into(),
                    collection: "work".into(),
                    path: "work/u1.ics".into(),
                    kind: ConflictKind::BothChanged,
                    held: false,
                    vdir_holds: Side::Local,
                    local: Some(local),
                    remote: Some(remote),
                },
                Utc::now(),
            )
            .unwrap();
        let o = env.tdo(&["conflicts", "show", &conflict.id]);
        assert!(o.status.success(), "{o:?}");
        String::from_utf8(o.stdout).unwrap()
    }

    #[test]
    fn versions_that_differ_only_in_an_amount_show_both_amounts() {
        let out = shown(version("198.20 PLN", ""), version("214.50 PLN", ""));
        assert!(
            out.contains(
                "fields that differ:\n  Amount: local 198.20 PLN · remote 214.50 PLN\ncurrent:\n"
            ),
            "{out}"
        );
    }

    #[test]
    fn a_field_on_one_side_only_is_said_to_be_not_there() {
        let extra = "X-TWYDO-FIELD;X-NAME=Ref;X-PER=SERIES:a\tb\r\n";
        let out = shown(version("1", ""), version("1", extra));
        assert!(
            out.contains("fields that differ:\n  Ref: local not there · remote a b\ncurrent:\n"),
            "{out}"
        );
    }

    #[test]
    fn a_changed_kind_is_said_on_both_sides() {
        let remote = version("1", "").replace("X-PER=OCCURRENCE", "X-PER=SERIES");
        let out = shown(version("1", ""), remote);
        assert!(
            out.contains("  Amount: local 1 (this time) · remote 1 (every time)\n"),
            "{out}"
        );
    }

    #[test]
    fn versions_with_the_same_fields_list_none() {
        let out = shown(version("1", ""), version("1", ""));
        assert!(!out.contains("differ"), "{out}");
    }

    #[test]
    fn tags_are_shown_for_every_version_and_where_they_differ() {
        let local = version("1", "CATEGORIES:home,pay later\r\n");
        let remote = version("2", "CATEGORIES:Home,a\\nb\r\n");
        let out = shown(local, remote);
        assert!(out.contains("  TAGS: #home #\"pay later\"\n"), "{out}");
        assert!(out.contains("  TAGS: #Home #\"a b\"\n"), "{out}");
        assert!(
            out.contains(
                "Tags: only local #\"pay later\" · only remote #\"a b\"\n\
                 fields that differ:\n  Amount: local 1 · remote 2\n"
            ),
            "{out}"
        );
    }

    #[test]
    fn a_version_without_tags_prints_no_tags_line() {
        let out = shown(version("1", ""), version("1", "CATEGORIES:work\r\n"));
        assert_eq!(out.matches("  TAGS: ").count(), 1, "{out}");
        assert!(out.contains("Tags: only remote #work\ncurrent:\n"), "{out}");
    }
}

#[cfg(unix)]
mod query {
    use std::fs;
    use std::io::{BufRead, BufReader, Write};
    use std::os::fd::OwnedFd;
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::path::Path;
    use std::process::{Output, Stdio};

    use serde_json::{Value, json};
    use twydo_core::config::Config;
    use twydo_core::search;
    use twydo_core::views::Snapshot;

    use crate::common::TestEnv;

    /// Writes the task `uid` of the list `inbox` with `extra` lines.
    fn add(env: &TestEnv, uid: &str, summary: &str, extra: &str) {
        fs::write(
            env.vdir().join(format!("inbox/{uid}.ics")),
            format!(
                "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//synthetic//EN\r\nBEGIN:VTODO\r\n\
                 UID:{uid}\r\nSUMMARY:{summary}\r\n{extra}END:VTODO\r\nEND:VCALENDAR\r\n"
            ),
        )
        .unwrap();
    }

    fn env() -> TestEnv {
        let env = TestEnv::new("");
        add(&env, "u1", "Pay water", "DUE;VALUE=DATE:20270105\r\n");
        env
    }

    fn run(env: &TestEnv, args: &[&str]) -> Output {
        env.tdo_cmd().arg("query").args(args).output().unwrap()
    }

    fn stderr(o: &Output) -> String {
        String::from_utf8_lossy(&o.stderr).into_owned()
    }

    fn answer(o: &Output) -> Value {
        assert_eq!(o.status.code(), Some(0), "{}", stderr(o));
        assert!(o.stdout.ends_with(b"}\n"), "{o:?}");
        serde_json::from_slice(&o.stdout).unwrap()
    }

    fn found(answer: &Value) -> Vec<&str> {
        let tasks = answer["tasks"].as_array().unwrap();
        tasks.iter().map(|t| t["uid"].as_str().unwrap()).collect()
    }

    fn fails(o: &Output, message: &str) {
        assert_eq!(o.status.code(), Some(2), "{o:?}");
        assert!(o.stdout.is_empty(), "{o:?}");
        assert!(stderr(o).contains(message), "{}", stderr(o));
    }

    #[test]
    fn query_prints_json() {
        let env = env();
        let o = run(&env, &["water is:open"]);
        let v = answer(&o);
        assert!(o.stdout.starts_with(b"{\n  \"schema\": 1,"), "{o:?}");
        assert!(o.stderr.is_empty(), "{}", stderr(&o));
        assert_eq!(v["schema"], 1);
        assert_eq!(v["healthy"], true);
        assert_eq!(v["problems"], json!([]));
        assert_eq!(v["pending"], 0);
        assert_eq!(v["conflicts"], 0);
        assert_eq!(found(&v), ["u1"]);
        assert_eq!(v["tasks"][0]["due"], "2027-01-05");
        assert_eq!(v["tasks"][0]["completed"], Value::Null);
    }

    #[test]
    fn query_prints_tags_and_finds_by_them() {
        let env = env();
        add(&env, "u2", "Pay rent", "CATEGORIES:invoice,pay later\r\n");
        let v = answer(&run(&env, &["#invoice"]));
        assert_eq!(found(&v), ["u2"]);
        assert_eq!(v["tasks"][0]["tags"], json!(["invoice", "pay later"]));
        let v = answer(&run(&env, &["tag:none"]));
        assert_eq!(found(&v), ["u1"]);
        assert_eq!(v["tasks"][0]["tags"], json!([]));
    }

    fn tags(env: &TestEnv, args: &[&str]) -> Output {
        env.tdo_cmd().arg("tags").args(args).output().unwrap()
    }

    #[test]
    fn tags_lists_each_tag_with_the_tasks_a_query_finds() {
        let env = env();
        add(&env, "u2", "Pay rent", "CATEGORIES:invoice,pay later\r\n");
        add(
            &env,
            "u3",
            "Pay gas",
            "STATUS:COMPLETED\r\nCATEGORIES:Invoice\r\n",
        );
        add(&env, "u4", "Pay phone", "CATEGORIES:invoice\r\n");
        let o = tags(&env, &[]);
        assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
        assert_eq!(
            String::from_utf8_lossy(&o.stdout),
            "3  #invoice\n1  #\"pay later\"\n"
        );
        assert!(o.stderr.is_empty(), "{}", stderr(&o));

        let v = answer(&tags(&env, &["--json"]));
        assert_eq!(
            v,
            json!({"schema": 1, "healthy": true, "problems": [], "tags": [
                {"name": "invoice", "tasks": 3}, {"name": "pay later", "tasks": 1}
            ]})
        );
        assert_eq!(found(&answer(&run(&env, &["#invoice"]))).len(), 3);
        assert_eq!(found(&answer(&run(&env, &["#\"pay later\""]))).len(), 1);
    }

    #[test]
    fn tags_without_any_says_so_on_stderr() {
        let env = env();
        let o = tags(&env, &[]);
        assert_eq!(o.status.code(), Some(0), "{o:?}");
        assert!(o.stdout.is_empty(), "{o:?}");
        assert_eq!(stderr(&o), "no tags\n");
        assert_eq!(answer(&tags(&env, &["--json"]))["tags"], json!([]));
    }

    #[test]
    fn tags_of_an_unhealthy_answer_come_with_its_problems() {
        let env = env();
        add(&env, "u2", "Pay rent", "CATEGORIES:invoice\r\n");
        fs::write(env.vdir().join("inbox/broken.ics"), "BEGIN:VCALENDAR\r\n").unwrap();
        let o = tags(&env, &[]);
        assert_eq!(o.status.code(), Some(0), "{o:?}");
        assert_eq!(o.stdout, b"1  #invoice\n");
        assert_eq!(stderr(&o), "tdo: A task file cannot be read.\n");
        let v = answer(&tags(&env, &["--json"]));
        assert_eq!(v["healthy"], false);
        assert_eq!(v["problems"], json!(["A task file cannot be read."]));
        assert_eq!(v["tags"][0]["name"], "invoice");
    }

    #[test]
    fn tags_needs_a_daemon_that_can_be_reached() {
        let env = env();
        let file = env.root.path().join("not-a-directory");
        fs::write(&file, "").unwrap();
        let socket = file.join("tdo.sock");
        let mut cmd = env.tdo_cmd();
        let o = cmd.env("TWYDO_SOCKET", socket).arg("tags").output();
        fails(&o.unwrap(), "tdo: ");
    }

    #[test]
    fn a_closed_stdout_ends_quietly() {
        let env = env();
        // A pipe whose reader left, as after `| head -c1`.
        let (reader, writer) = UnixStream::pair().unwrap();
        drop(reader);
        let o = env
            .tdo_cmd()
            .args(["query", "water"])
            .stdout(OwnedFd::from(writer))
            .stderr(Stdio::piped())
            .spawn()
            .unwrap()
            .wait_with_output()
            .unwrap();
        assert_eq!(o.status.code(), Some(0), "{}", stderr(&o));
        assert!(o.stderr.is_empty(), "{}", stderr(&o));
    }

    #[test]
    fn quotes_backslashes_and_newlines_reach_the_parser_unchanged() {
        let env = env();
        add(&env, "u2", "say \"hi\" a\\\\b\\nend", "");
        let v = answer(&run(&env, &["\"say \\\"hi\\\" a\\\\b\nend\""]));
        assert_eq!(found(&v), ["u2"]);
    }

    #[test]
    fn no_match_exits_0() {
        let v = answer(&run(&env(), &["electricity"]));
        assert_eq!(v["tasks"], json!([]));
    }

    #[test]
    fn unhealthy_exits_0_with_json() {
        let env = env();
        fs::write(env.vdir().join("inbox/broken.ics"), "BEGIN:VCALENDAR\r\n").unwrap();
        let v = answer(&run(&env, &["water"]));
        assert_eq!(v["healthy"], false);
        assert_eq!(v["problems"], json!(["A task file cannot be read."]));
        assert_eq!(found(&v), ["u1"]);
    }

    #[test]
    fn wrong_and_empty_query_exit_2_with_empty_stdout() {
        let env = env();
        fails(&run(&env, &["is:maybe"]), "unknown is:maybe");
        fails(&run(&env, &[""]), "empty query");
    }

    #[test]
    fn leading_dash_reaches_the_parser() {
        let env = env();
        for query in ["-water", "-is:open", "-has:Amount", "-h", "--water"] {
            fails(&run(&env, &[query]), "write not ");
        }
        let help = run(&env, &["--help"]);
        assert_eq!(help.status.code(), Some(0), "{help:?}");
    }

    #[test]
    fn two_arguments_are_a_usage_error() {
        let env = env();
        fails(&run(&env, &["pay", "water"]), "unexpected argument");
        fails(&run(&env, &[]), "required");
        assert!(!env.socket().exists(), "a daemon was started");
    }

    #[test]
    fn unreachable_daemon_exits_2() {
        let env = env();
        let file = env.root.path().join("not-a-directory");
        fs::write(&file, "").unwrap();
        let o = env
            .tdo_cmd()
            .env("TWYDO_SOCKET", file.join("tdo.sock"))
            .args(["query", "water"])
            .output()
            .unwrap();
        fails(&o, "tdo: ");
    }

    /// Forwards to the daemon at `target`, as a daemon that lacks `tasks.query` would answer.
    fn without_the_method(target: &Path, at: &Path) {
        let listener = UnixListener::bind(at).unwrap();
        let target = target.to_path_buf();
        std::thread::spawn(move || {
            for client in listener.incoming() {
                let Ok(client) = client else { return };
                let Ok(daemon) = UnixStream::connect(&target) else {
                    continue;
                };
                let from_client = BufReader::new(client.try_clone().unwrap());
                let mut to_daemon = daemon.try_clone().unwrap();
                std::thread::spawn(move || {
                    for line in from_client.lines() {
                        let Ok(line) = line else { break };
                        let line = line.replace("\"tasks.query\"", "\"tasks.absent\"");
                        if writeln!(to_daemon, "{line}").is_err() {
                            break;
                        }
                    }
                });
                let mut to_client = client;
                std::thread::spawn(move || {
                    let _ = std::io::copy(&mut BufReader::new(daemon), &mut to_client);
                });
            }
        });
    }

    #[test]
    fn daemon_without_the_method_is_named() {
        let env = env();
        // Starts the daemon.
        answer(&run(&env, &["water"]));
        let proxy = env.sock_dir.path().join("old.sock");
        without_the_method(&env.socket(), &proxy);
        let o = env
            .tdo_cmd()
            .env("TWYDO_SOCKET", &proxy)
            .args(["query", "water"])
            .output()
            .unwrap();
        fails(
            &o,
            "the daemon does not know this command; restart it with tdo daemon stop",
        );
    }

    #[test]
    fn order_equals_the_search_view() {
        let env = env();
        add(&env, "a-none", "Pay later", "");
        add(&env, "b-late", "Pay rent", "DUE;VALUE=DATE:20270301\r\n");
        add(
            &env,
            "c-done",
            "Pay gas",
            "STATUS:COMPLETED\r\nCOMPLETED:20261201T100000Z\r\nDUE;VALUE=DATE:20261130\r\n",
        );
        add(
            &env,
            "d-sub",
            "Pay deposit",
            "RELATED-TO;RELTYPE=PARENT:b-late\r\nDUE;VALUE=DATE:20200101\r\n",
        );
        add(&env, "e-dropped", "Pay phone", "STATUS:CANCELLED\r\n");

        let cfg = Config::load(&env.config_path()).unwrap();
        let report = twydo_core::vdir::load_as(&env.vdir(), cfg.storage.format, cfg.tz()).unwrap();
        let now = chrono::Utc::now().with_timezone(&cfg.tz());
        let snap = Snapshot::new(report, cfg);
        let query = search::parse("pay", &snap, now.date_naive())
            .unwrap()
            .unwrap();
        let expected: Vec<&str> = query
            .hits(&snap)
            .ordered(&snap, now)
            .into_iter()
            .map(|i| snap.tasks[i].uid.as_str())
            .collect();
        assert_eq!(expected.len(), 6);
        assert!(!expected.is_sorted(), "{expected:?}");

        assert_eq!(found(&answer(&run(&env, &["pay"]))), expected);
    }
}
