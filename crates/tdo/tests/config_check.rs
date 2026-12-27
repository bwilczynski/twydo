//! `tdo config check`: synthetic config in temp dirs, fake executables written by the tests.
mod common;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Output;

use common::tdo_bin;

struct Env {
    dir: tempfile::TempDir,
}

impl Env {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir_all(dir.path().join("vdir")).unwrap();
        fs::create_dir_all(dir.path().join("config/twydo")).unwrap();
        Env { dir }
    }

    fn p(&self, rel: &str) -> std::path::PathBuf {
        self.dir.path().join(rel)
    }

    fn script(&self, name: &str, body: &str) -> String {
        let p = self.p(name);
        fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
        fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap();
        p.display().to_string()
    }

    /// Write config.toml with the vdir plus `extra` (a `[sync]` table, say).
    fn config(&self, extra: &str) {
        fs::write(
            self.p("config/twydo/config.toml"),
            format!("vdir = \"{}\"\n{extra}", self.p("vdir").display()),
        )
        .unwrap();
    }

    /// A `[sync]` table with a good fake vdirsyncer and a password command.
    fn sync(&self, password: &str, more: &str) -> String {
        let vd = self.script("vds", "echo 'vdirsyncer, version 0.21.1'");
        format!(
            "[sync]\nurl = \"https://dav.example.test/alice/\"\nusername = \"alice\"\n\
             password_command = [\"{password}\"]\ncommand = \"{vd}\"\n{more}"
        )
    }

    /// Run with a PATH holding only a fake `tdo` (when `with_tdo`) or nothing useful.
    fn run_path(&self, with_tdo: bool) -> Output {
        let bin = self.p("bin");
        fs::create_dir_all(&bin).unwrap();
        if with_tdo {
            let t = bin.join("tdo");
            fs::write(&t, "#!/bin/sh\n").unwrap();
            fs::set_permissions(&t, fs::Permissions::from_mode(0o755)).unwrap();
        }
        tdo_bin(&self.p("none.sock"), &self.p("config"), &self.p("state"))
            .env("PATH", &bin)
            .args(["config", "check"])
            .output()
            .unwrap()
    }

    fn run(&self) -> Output {
        self.run_path(true)
    }
}

fn text(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn line<'a>(out: &'a str, prefix: &str) -> &'a str {
    out.lines()
        .find(|l| l.starts_with(prefix))
        .unwrap_or_else(|| panic!("no line starting {prefix:?} in:\n{out}"))
}

#[test]
fn sync_off_passes() {
    let e = Env::new();
    e.config("");
    let o = e.run();
    let out = text(&o);
    assert_eq!(o.status.code(), Some(0), "{out}");
    for n in ["✓ config", "✓ vdir", "✓ sync"] {
        line(&out, n);
    }
    let v = line(&out, "– vdirsyncer");
    assert!(v.contains("sync off"), "{v}");
    assert!(line(&out, "– ca file").contains("sync off"));
}

#[test]
fn leftover_list_python_fails_config_step_and_no_list_helper_step() {
    let e = Env::new();
    e.config("[sync]\nlist_python = \"python3\"\n");
    let o = e.run();
    let out = text(&o);
    assert_eq!(o.status.code(), Some(1), "{out}");
    line(&out, "✗ config");
    assert!(out.contains("list_python"), "{out}");
    assert!(out.contains("hint: run tdo config init"), "{out}");
    assert!(
        !out.lines()
            .any(|l| l[l.char_indices().nth(2).map_or(0, |c| c.0)..].starts_with("list helper")),
        "{out}"
    );
}

#[test]
fn removed_key_fails_config_step() {
    let e = Env::new();
    e.config("[sync]\npair = \"x\"\n");
    let o = e.run();
    let out = text(&o);
    assert_eq!(o.status.code(), Some(1), "{out}");
    line(&out, "✗ config");
    assert!(out.contains("hint: run tdo config init"), "{out}");
    line(&out, "– vdir");
    assert!(line(&out, "– vdirsyncer").contains("skipped: config failed"));
}

#[test]
fn unsupported_vdirsyncer_version_fails() {
    let e = Env::new();
    let vd = e.script("old", "echo 'vdirsyncer, version 0.20.1'");
    let pw = e.script("pw", "echo s3cret");
    e.config(&e.sync(&pw, "").replace(
        &format!("command = \"{}\"", e.p("vds").display()),
        &format!("command = \"{vd}\""),
    ));
    let o = e.run();
    let out = text(&o);
    assert_eq!(o.status.code(), Some(1), "{out}");
    let l = line(&out, "✗ vdirsyncer");
    assert!(l.contains("0.20.1"), "{l}");
    assert!(out.contains("[sync].command"), "{out}");
    // Independent steps still run.
    line(&out, "✓ password");
}

#[test]
fn missing_vdirsyncer_names_the_key() {
    let e = Env::new();
    e.config(&e.sync("true", "").replace(
        &format!("command = \"{}\"", e.p("vds").display()),
        "command = \"/nonexistent/vdirsyncer\"",
    ));
    let out = text(&e.run());
    assert!(line(&out, "✗ vdirsyncer").contains("not found"), "{out}");
}

#[test]
fn password_failure_hides_stdout() {
    let e = Env::new();
    let pw = e.script("pw", "echo s3cret; echo 'no such entry' >&2; exit 1");
    e.config(&e.sync(&pw, ""));
    let o = e.run();
    let out = text(&o);
    assert_eq!(o.status.code(), Some(1), "{out}");
    line(&out, "✗ password");
    assert!(out.contains("no such entry"), "{out}");
    assert!(!out.contains("s3cret"), "{out}");
    assert!(!String::from_utf8_lossy(&o.stderr).contains("s3cret"));
}

#[test]
fn password_hint_depends_on_the_failure() {
    let e = Env::new();
    e.config(&e.sync("/nonexistent/pass", ""));
    let out = text(&e.run());
    line(&out, "✗ password");
    assert!(out.contains("run the command yourself"), "{out}");
    assert!(!out.contains("whole output"), "{out}");

    let pw = e.script("pw2", "echo one; echo two");
    e.config(&e.sync(&pw, ""));
    let out = text(&e.run());
    assert!(out.contains("more than one line"), "{out}");
    assert!(out.contains("uses the whole output"), "{out}");
    assert!(!out.contains("run the command yourself"), "{out}");
}

#[test]
fn password_success_hides_secret() {
    let e = Env::new();
    let pw = e.script("pw", "echo s3cret");
    e.config(&e.sync(&pw, ""));
    let o = e.run();
    let out = text(&o);
    assert_eq!(o.status.code(), Some(0), "{out}");
    line(&out, "✓ password");
    assert!(!out.contains("s3cret"), "{out}");
    assert!(!String::from_utf8_lossy(&o.stderr).contains("s3cret"));
}

#[test]
fn check_creates_no_state() {
    let e = Env::new();
    let pw = e.script("pw", "echo s3cret");
    e.config(&e.sync(&pw, ""));
    let out = text(&e.run());
    assert!(
        line(&out, "✓ generated config").contains("written on first sync"),
        "{out}"
    );
    let state = e.p("state");
    assert!(
        !state.exists() || fs::read_dir(&state).unwrap().next().is_none(),
        "state was created"
    );
    assert!(!Path::new(&e.p("state")).join("twydo").exists());
}

#[test]
fn missing_ca_file_fails() {
    let e = Env::new();
    let pw = e.script("pw", "echo s3cret");
    let none = e.p("none.pem");
    e.config(&e.sync(&pw, &format!("ca_file = \"{}\"\n", none.display())));
    let o = e.run();
    let out = text(&o);
    assert_eq!(o.status.code(), Some(1), "{out}");
    line(&out, "✗ ca file");
}

#[test]
fn a_missing_vdir_passes_and_is_not_created() {
    let e = Env::new();
    let pw = e.script("pw", "echo s3cret");
    e.config(&e.sync(&pw, ""));
    fs::remove_dir(e.p("vdir")).unwrap();
    let out = text(&e.run());
    assert!(
        line(&out, "✓ vdir").contains("the daemon creates it"),
        "{out}"
    );
    line(&out, "✓ generated config");
    assert!(!e.p("vdir").exists());
}

#[test]
fn a_missing_vdir_in_a_read_only_directory_fails() {
    if unsafe { libc::geteuid() } == 0 {
        return;
    }
    let e = Env::new();
    let parent = e.p("vdir");
    e.config("");
    let cfg = fs::read_to_string(e.p("config/twydo/config.toml")).unwrap();
    let below = parent.join("tasks");
    fs::write(
        e.p("config/twydo/config.toml"),
        cfg.replace(parent.to_str().unwrap(), below.to_str().unwrap()),
    )
    .unwrap();
    fs::set_permissions(&parent, fs::Permissions::from_mode(0o555)).unwrap();
    let o = e.run();
    fs::set_permissions(&parent, fs::Permissions::from_mode(0o755)).unwrap();
    let out = text(&o);
    assert_eq!(o.status.code(), Some(1), "{out}");
    assert!(line(&out, "✗ vdir").contains("ermission denied"), "{out}");
    assert!(!below.exists());
}

#[test]
fn vdir_failure_skips_only_generated_config() {
    let e = Env::new();
    let pw = e.script("pw", "echo s3cret");
    e.config(&e.sync(&pw, ""));
    fs::remove_dir(e.p("vdir")).unwrap();
    fs::write(e.p("vdir"), "").unwrap();
    let out = text(&e.run());
    assert!(line(&out, "✗ vdir").contains("is not a directory"), "{out}");
    assert!(line(&out, "– generated config").contains("skipped: vdir failed"));
    line(&out, "✓ vdirsyncer");
    line(&out, "✓ password");
}

#[test]
fn tdo_on_path_is_checked() {
    let e = Env::new();
    let pw = e.script("pw", "echo s3cret");
    e.config(&e.sync(&pw, ""));
    let o = e.run_path(false);
    let out = text(&o);
    assert_eq!(o.status.code(), Some(1), "{out}");
    line(&out, "✗ tdo on PATH");
    assert!(
        out.contains("the conflict hook runs `tdo` by name"),
        "{out}"
    );
    // Independent steps still run.
    line(&out, "✓ password");

    let o = e.run_path(true);
    let out = text(&o);
    assert_eq!(o.status.code(), Some(0), "{out}");
    assert!(
        line(&out, "✓ tdo on PATH").contains(&e.p("bin/tdo").display().to_string()),
        "{out}"
    );
}

#[test]
fn tdo_on_path_skipped_when_sync_off() {
    let e = Env::new();
    e.config("");
    let out = text(&e.run_path(false));
    assert!(line(&out, "– tdo on PATH").contains("sync off"), "{out}");
}

#[test]
fn password_kept_by_grandchild_pipe_still_counts() {
    let e = Env::new();
    // The background sleep inherits stdout and keeps the pipe open past the command's exit.
    let pw = e.script("pw", "echo s3cret; sleep 5 &");
    e.config(&e.sync(&pw, ""));
    let o = e.run();
    let out = text(&o);
    assert_eq!(o.status.code(), Some(0), "{out}");
    line(&out, "✓ password");
}

#[test]
fn password_with_extra_lines_fails_without_leaking() {
    let e = Env::new();
    let pw = e.script("pw", "echo s3cret; echo 'username: alice'");
    e.config(&e.sync(&pw, ""));
    let o = e.run();
    let out = text(&o);
    assert_eq!(o.status.code(), Some(1), "{out}");
    line(&out, "✗ password");
    assert!(out.contains("whole output"), "{out}");
    assert!(!out.contains("s3cret"), "{out}");
    assert!(!out.contains("alice\n"), "{out}");
    assert!(!String::from_utf8_lossy(&o.stderr).contains("s3cret"));
}

#[test]
fn read_only_state_dir_fails_generated_config() {
    if unsafe { libc::geteuid() } == 0 {
        return;
    }
    let e = Env::new();
    let pw = e.script("pw", "echo s3cret");
    let state = e.p("custom-state");
    fs::create_dir_all(&state).unwrap();
    e.config(&format!(
        "state_dir = \"{}\"\n{}",
        state.display(),
        e.sync(&pw, "")
    ));
    let vstate = twydo_core::store::bind_vdir_state(&state, &e.p("vdir")).unwrap();
    fs::set_permissions(&vstate, fs::Permissions::from_mode(0o555)).unwrap();
    let o = e.run();
    fs::set_permissions(&vstate, fs::Permissions::from_mode(0o755)).unwrap();
    let out = text(&o);
    assert_eq!(o.status.code(), Some(1), "{out}");
    let l = line(&out, "✗ generated config");
    assert!(l.contains("ermission denied"), "{l}");
}

#[test]
fn a_filter_left_out_is_named_and_does_not_fail() {
    let e = Env::new();
    e.config("[[filters]]\nname = \"A\"\n");
    let o = e.run();
    assert!(o.status.success(), "{}", text(&o));
    assert!(text(&o).contains("filter 1 is left out: query is missing"));
}
