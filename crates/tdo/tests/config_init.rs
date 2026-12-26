//! `tdo config init` through the binary: synthetic values, every path in a tempdir.
mod common;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::process::{Command, Output, Stdio};

use common::tdo_bin;

struct Env {
    dir: tempfile::TempDir,
}

impl Env {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir_all(dir.path().join("home")).unwrap();
        Env { dir }
    }

    fn cfg(&self) -> std::path::PathBuf {
        self.dir.path().join("config/twydo/config.toml")
    }

    /// A directory of fake `vdirsyncer` and `tdo` executables, so the check that
    /// `init` ends with does not depend on what the host has installed.
    fn fake_bin(&self) -> std::path::PathBuf {
        let bin = self.dir.path().join("fakebin");
        fs::create_dir_all(&bin).unwrap();
        for (name, body) in [
            ("vdirsyncer", "echo 'vdirsyncer, version 0.21.0'"),
            ("tdo", ""),
        ] {
            let p = bin.join(name);
            fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
            fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap();
        }
        bin
    }

    fn run_with_fakes(&self, args: &[&str]) -> Output {
        let d = self.dir.path();
        let path = format!("{}:/usr/bin:/bin", self.fake_bin().display());
        let mut c: Command = tdo_bin(&d.join("no-socket"), &d.join("config"), &d.join("state"));
        c.env("HOME", d.join("home"))
            .env("PATH", path)
            .args(args)
            .stdin(Stdio::null())
            .output()
            .unwrap()
    }

    fn run(&self, args: &[&str]) -> Output {
        let d = self.dir.path();
        let mut c: Command = tdo_bin(&d.join("no-socket"), &d.join("config"), &d.join("state"));
        c.env("HOME", d.join("home"))
            .args(args)
            .stdin(Stdio::null())
            .output()
            .unwrap()
    }
}

#[test]
fn non_interactive_missing_url_writes_nothing() {
    let e = Env::new();
    let o = e.run(&[
        "config",
        "init",
        "--username",
        "alice",
        "--password-command",
        "true",
    ]);
    assert_eq!(o.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&o.stderr).contains("--url"));
    assert!(!e.cfg().exists());
}

#[test]
fn init_runs_check() {
    let e = Env::new();
    let v = e.dir.path().join("v");
    let o = e.run(&["--vdir", v.to_str().unwrap(), "config", "init", "--no-sync"]);
    assert_eq!(
        o.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&o.stderr)
    );
    let out = String::from_utf8_lossy(&o.stdout);
    assert!(out.contains("sync off"), "{out}");
    assert!(String::from_utf8_lossy(&o.stderr).contains("wrote "));
    assert!(v.is_dir());
    assert!(fs::read_to_string(e.cfg()).unwrap().contains("vdir = "));
}

#[test]
fn non_interactive_with_flags_writes_sync() {
    let e = Env::new();
    let o = e.run_with_fakes(&[
        "config",
        "init",
        "--url",
        "https://dav.example.test/a/",
        "--username",
        "alice",
        "--password-command",
        "echo pw",
    ]);
    assert_eq!(
        o.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&o.stderr)
    );
    let t = fs::read_to_string(e.cfg()).unwrap();
    assert!(t.contains("vdir = \"~/.local/share/twydo/vdir\""), "{t}");
    assert!(t.contains("password_command = [\"echo\", \"pw\"]"), "{t}");
    assert!(e.dir.path().join("home/.local/share/twydo/vdir").is_dir());
}

#[test]
fn empty_flag_values_are_rejected_and_write_nothing() {
    for (flag, args) in [
        (
            "--url",
            [
                "--url",
                "",
                "--username",
                "alice",
                "--password-command",
                "true",
            ],
        ),
        (
            "--username",
            [
                "--url",
                "https://dav.example.test/a/",
                "--username",
                " ",
                "--password-command",
                "true",
            ],
        ),
        (
            "--password-command",
            [
                "--url",
                "https://dav.example.test/a/",
                "--username",
                "alice",
                "--password-command",
                "",
            ],
        ),
    ] {
        let e = Env::new();
        let mut full = vec!["config", "init"];
        full.extend(args);
        let o = e.run(&full);
        assert_eq!(o.status.code(), Some(2), "{flag}");
        assert!(
            String::from_utf8_lossy(&o.stderr).contains(flag),
            "{flag}: {}",
            String::from_utf8_lossy(&o.stderr)
        );
        assert!(!e.cfg().exists(), "{flag}");
    }
}

/// Sets up a vdir with state, as the daemon leaves it, then deletes the vdir. Returns its path
/// and state directory.
fn vanished_vdir(e: &Env, state_dir: &std::path::Path) -> (std::path::PathBuf, std::path::PathBuf) {
    let v = e.dir.path().join("home/tasks");
    fs::create_dir_all(&v).unwrap();
    let state = twydo_core::store::bind_vdir_state(state_dir, &v).unwrap();
    fs::remove_dir(&v).unwrap();
    (v, state)
}

#[test]
fn a_vanished_vdir_is_not_recreated_and_the_config_stays() {
    for own_state_dir in [false, true] {
        let e = Env::new();
        let (state_dir, key) = if own_state_dir {
            (e.dir.path().join("home/st"), "state_dir = \"~/st\"\n")
        } else {
            (e.dir.path().join("state/twydo"), "")
        };
        let (v, state) = vanished_vdir(&e, &state_dir);
        let text = format!(
            "vdir = \"~/tasks\"\n{key}\n[storage]\nformat = \"new\"\n\n[sync]\n\
             url = \"https://dav.example.test/a/\"\nusername = \"alice\"\n\
             password_command = [\"true\"]\n"
        );
        fs::create_dir_all(e.cfg().parent().unwrap()).unwrap();
        fs::write(e.cfg(), &text).unwrap();

        // `--no-sync` would remove the [sync] table if anything were written.
        let o = e.run(&["config", "init", "--no-sync"]);
        let err = String::from_utf8_lossy(&o.stderr);
        assert_eq!(o.status.code(), Some(2), "{err}");
        assert!(err.contains("is missing but was in use before"), "{err}");
        assert!(err.contains("nothing was written"), "{err}");
        assert!(!v.exists());
        assert_eq!(fs::read_to_string(e.cfg()).unwrap(), text);

        // With the state moved away it starts again with an empty vdir.
        fs::rename(&state, e.dir.path().join("old-state")).unwrap();
        let o = e.run(&["config", "init", "--no-sync"]);
        let err = String::from_utf8_lossy(&o.stderr);
        assert_eq!(o.status.code(), Some(0), "{err}");
        assert!(v.is_dir());
    }
}

#[test]
fn a_vanished_vdir_given_as_a_flag_is_refused_and_another_is_created() {
    let e = Env::new();
    let (v, _) = vanished_vdir(&e, &e.dir.path().join("state/twydo"));
    let init = |v: &std::path::Path| {
        e.run(&["--vdir", v.to_str().unwrap(), "config", "init", "--no-sync"])
    };
    assert_eq!(init(&v).status.code(), Some(2));
    assert!(!v.exists());
    assert!(!e.cfg().exists());

    let other = e.dir.path().join("home/other");
    assert_eq!(init(&other).status.code(), Some(0));
    assert!(other.is_dir());
}
