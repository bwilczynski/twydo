//! `tdo completions` and what its scripts ask (completion design, section 6). Every `tdo` here
//! has its own config, state and socket. All content is synthetic.

mod common;

use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::fd::{FromRawFd, OwnedFd};
use std::os::unix::net::UnixListener;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use common::TestEnv;
use serde_json::{Value, json};
use twydo_core::views::Snapshot;
use twydo_daemon::protocol::wire::to_wire;

fn write_list(env: &TestEnv, id: &str, name: &str, tags: &[&[&str]]) {
    let dir = env.vdir().join(id);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("displayname"), name).unwrap();
    for (i, tags) in tags.iter().enumerate() {
        let escaped: Vec<String> = tags
            .iter()
            .map(|t| {
                t.replace('\\', "\\\\")
                    .replace(';', "\\;")
                    .replace(',', "\\,")
            })
            .collect();
        let ics = format!(
            "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//test//EN\r\nBEGIN:VTODO\r\nUID:{id}-{i}\r\n\
             DTSTAMP:20261101T100000Z\r\nSUMMARY:Task {i}\r\nCATEGORIES:{}\r\nEND:VTODO\r\nEND:VCALENDAR\r\n",
            escaped.join(",")
        );
        fs::write(dir.join(format!("{id}-{i}.ics")), ics).unwrap();
    }
}

fn environment() -> TestEnv {
    let env = TestEnv::new("");
    write_list(&env, "a1", "Bills", &[&["pay later", "paid"], &["paid"]]);
    write_list(&env, "b2", "Garden", &[&["#odd", "x;y"]]);
    env
}

/// What the script of `shell` runs for `words`, the last of them under the cursor.
fn ask(env: &TestEnv, shell: &str, words: &[&str]) -> (Output, Duration) {
    let mut c = env.tdo_cmd();
    c.env("TWYDO_COMPLETE", shell)
        .env("_CLAP_IFS", "\n")
        .env("_CLAP_COMPLETE_INDEX", words.len().to_string())
        .arg("--")
        .arg("tdo")
        .args(words);
    let start = Instant::now();
    let out = c.output().unwrap();
    (out, start.elapsed())
}

/// The answer, line by line, which must come without a word on stderr.
fn answer(env: &TestEnv, shell: &str, words: &[&str]) -> Vec<String> {
    let (out, _) = ask(env, shell, words);
    assert!(out.status.success(), "{words:?}: {out:?}");
    assert!(out.stderr.is_empty(), "{words:?}: {out:?}");
    let text = String::from_utf8(out.stdout).unwrap();
    text.lines().map(str::to_string).collect()
}

fn values(env: &TestEnv, shell: &str, words: &[&str]) -> Vec<String> {
    let lines = answer(env, shell, words).into_iter();
    lines
        .map(|l| l.split(['\t', ':']).next().unwrap().to_string())
        .collect()
}

#[test]
fn completions_prints_a_script_for_each_shell_without_a_setup() {
    let dir = tempfile::tempdir().unwrap();
    let nowhere = dir.path().join("none");
    for shell in ["zsh", "bash", "fish"] {
        let out = common::tdo_bin(&nowhere, &nowhere, &nowhere)
            .args(["completions", shell])
            .output()
            .unwrap();
        let script = String::from_utf8(out.stdout).unwrap();
        assert!(out.status.success() && out.stderr.is_empty(), "{shell}");
        assert!(
            script.contains(&format!("TWYDO_COMPLETE=\"{shell}\""))
                || script.contains(&format!("TWYDO_COMPLETE={shell}")),
            "{script}"
        );
        assert!(script.contains(common::tdo_path()), "{script}");
    }
    let out = common::tdo_bin(&nowhere, &nowhere, &nowhere)
        .args(["completions", "csh"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert!(out.stdout.is_empty() && !nowhere.exists());
}

#[test]
fn a_tdo_on_the_path_is_called_by_its_name() {
    let dir = tempfile::tempdir().unwrap();
    let mut c = common::tdo_bin(dir.path(), dir.path(), dir.path());
    let out = c.arg0("tdo").args(["completions", "zsh"]).output().unwrap();
    let script = String::from_utf8(out.stdout).unwrap();
    assert!(
        script.contains("\n        'tdo' -- \"${words[@]}\""),
        "{script}"
    );
}

#[test]
fn subcommands_flags_values_and_paths_need_no_daemon_and_start_none() {
    let env = environment();
    let subcommands = values(&env, "zsh", &["o"]);
    assert_eq!(subcommands, ["op"]);
    assert!(values(&env, "zsh", &[""]).contains(&"completions".to_string()));
    assert_eq!(
        values(&env, "bash", &["op", "edit", "u", "--remove-t"]),
        ["--remove-tag"]
    );
    assert_eq!(
        values(&env, "fish", &["completions", ""])[..3],
        ["zsh", "bash", "fish"]
    );
    assert_eq!(values(&env, "zsh", &["sync", "o"]), ["on", "off"]);
    fs::write(env.root.path().join("old.toml"), "").unwrap();
    let typed = env.root.path().join("ol").display().to_string();
    let paths = values(&env, "zsh", &["import", "--old-config", &typed]);
    assert_eq!(
        paths,
        [env.root.path().join("old.toml").display().to_string()]
    );
    // The help comes along where the shell can show it.
    let with_help = answer(&env, "zsh", &["op", "comp"]);
    assert_eq!(with_help, ["complete:Complete a task"]);

    assert!(values(&env, "zsh", &["op", "add", "--list", ""]).is_empty());
    assert!(values(&env, "zsh", &["op", "add", "--tag", ""]).is_empty());
    assert!(!env.socket().exists());
    assert!(!env.xdg_state().exists() && !env.root.path().join("state").exists());
}

#[test]
fn lists_and_tags_come_from_the_running_daemon() {
    let env = environment();
    let _daemon = env.spawn(&[]);
    drop(env.connect(&env.socket()));
    for words in [
        &["op", "add", "--list", ""][..],
        &["op", "move", "u", "--to", ""],
        &["op", "reparent", "u", "--list", ""],
    ] {
        assert_eq!(
            answer(&env, "fish", words),
            ["inbox\tinbox", "a1\tBills", "b2\tGarden"],
            "{words:?}"
        );
    }
    assert_eq!(values(&env, "zsh", &["op", "add", "--list", "b"]), ["b2"]);
    // In the sidebar's order above; here by use, then by name: "#odd" would be read as "odd".
    for words in [
        &["op", "add", "--tag", ""][..],
        &["op", "edit", "u", "--tag", ""],
        &["op", "edit", "u", "--remove-tag", ""],
    ] {
        assert_eq!(
            values(&env, "zsh", words),
            ["paid", "pay later", "x;y"],
            "{words:?}"
        );
        // Bash would insert these two unquoted.
        assert_eq!(values(&env, "bash", words), ["paid"], "{words:?}");
    }
    // A forced sync asks nothing before it empties a list, so it is not made easy.
    assert!(values(&env, "zsh", &["sync", "--force-delete", ""]).is_empty());
}

#[test]
fn another_setup_on_the_line_gets_no_names_of_this_one() {
    let env = environment();
    let _daemon = env.spawn(&[]);
    drop(env.connect(&env.socket()));
    for other in ["--vdir", "--socket"] {
        let joined = format!("{other}=/tmp/other");
        for before in [&[other, "/tmp/other"][..], &[joined.as_str()]] {
            let words = [before, &["op", "add", "--tag", ""]].concat();
            assert!(values(&env, "zsh", &words).is_empty(), "{words:?}");
        }
        // Behind the cursor, as zsh and bash pass it.
        let mut c = env.tdo_cmd();
        c.env("TWYDO_COMPLETE", "bash")
            .env("_CLAP_COMPLETE_INDEX", "4");
        c.args(["--", "tdo", "op", "add", "--tag", "", &joined]);
        assert!(c.output().unwrap().stdout.is_empty(), "{joined}");
    }
}

/// Stands in for a daemon until it is dropped, which takes its socket away: the environment
/// would wait for it to stop.
struct FakeDaemon {
    socket: PathBuf,
    asked: Arc<Mutex<Vec<String>>>,
}

impl FakeDaemon {
    fn asked(&self) -> Vec<String> {
        self.asked.lock().unwrap().clone()
    }
}

impl Drop for FakeDaemon {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.socket);
    }
}

/// A daemon that answers each request with what `reply` makes of its method, and keeps the
/// methods it was asked.
fn fake_daemon(
    env: &TestEnv,
    reply: impl Fn(&str) -> Option<Value> + Send + 'static,
) -> FakeDaemon {
    fs::create_dir_all(env.socket().parent().unwrap()).unwrap();
    let listener = UnixListener::bind(env.socket()).unwrap();
    let asked = Arc::new(Mutex::new(Vec::new()));
    let seen = asked.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut out = stream.unwrap();
            for line in BufReader::new(out.try_clone().unwrap()).lines() {
                let Ok(line) = line else { break };
                let request: Value = serde_json::from_str(&line).unwrap();
                let method = request["method"].as_str().unwrap().to_string();
                seen.lock().unwrap().push(method.clone());
                let Some(mut answer) = reply(&method) else {
                    continue;
                };
                answer["jsonrpc"] = json!("2.0");
                answer["id"] = request["id"].clone();
                if writeln!(out, "{answer}").is_err() {
                    break;
                }
            }
        }
    });
    FakeDaemon {
        socket: env.socket(),
        asked,
    }
}

fn hello(version: &str) -> Value {
    json!({"result": {
        "daemon": version, "protocol": twydo_daemon::PROTOCOL, "epoch": "e", "session": "s",
        "vdir": "/unused",
    }})
}

fn snapshot(env: &TestEnv) -> Value {
    let cfg = twydo_core::config::Config::load(&env.config_path()).unwrap();
    let report = twydo_core::vdir::load(&env.vdir()).unwrap();
    json!({"result": to_wire(&Snapshot::new(report, cfg), 1)})
}

const TAGS: [&str; 4] = ["op", "add", "--tag", ""];

#[test]
fn an_older_daemon_is_asked_and_left_running() {
    let env = environment();
    let data = snapshot(&env);
    let daemon = fake_daemon(&env, move |method| {
        Some(if method == "hello" {
            hello("0.0.1")
        } else {
            data.clone()
        })
    });
    assert_eq!(values(&env, "zsh", &TAGS), ["paid", "pay later", "x;y"]);
    assert_eq!(daemon.asked(), ["hello", "snapshot.get"]);
    assert!(!env.xdg_state().exists(), "something was logged");
}

#[test]
fn a_daemon_of_another_protocol_gives_nothing_and_is_left_running() {
    let env = environment();
    let daemon = fake_daemon(&env, |_| {
        Some(
            json!({"error": {"code": -32000, "message": "another protocol",
            "data": {"kind": "protocol", "daemon": "0.0.1", "protocol": 1}}}),
        )
    });
    assert!(values(&env, "zsh", &TAGS).is_empty());
    assert_eq!(daemon.asked(), ["hello"]);
    assert!(!env.xdg_state().exists());
}

#[test]
fn one_time_limit_holds_for_all_the_steps() {
    // Never an answer, then each answer late enough that only their sum is too long.
    for late in [None, Some(Duration::from_millis(300))] {
        let env = environment();
        let data = snapshot(&env);
        let _daemon = fake_daemon(&env, move |method| {
            std::thread::sleep(late?);
            Some(if method == "hello" {
                hello("0.0.1")
            } else {
                data.clone()
            })
        });
        let (out, took) = ask(&env, "zsh", &TAGS);
        assert!(out.status.success(), "{out:?}");
        assert!(
            out.stdout.is_empty() && out.stderr.is_empty(),
            "{late:?} {out:?}"
        );
        // Half a second, and room for a busy machine to start the process.
        assert!(took >= Duration::from_millis(500), "{late:?} {took:?}");
        assert!(took < Duration::from_secs(4), "{late:?} {took:?}");
    }
}

#[test]
fn clap_s_own_variable_changes_nothing() {
    let env = environment();
    let out = env
        .tdo_cmd()
        .env("COMPLETE", "zsh")
        .arg("--version")
        .output()
        .unwrap();
    assert!(String::from_utf8(out.stdout).unwrap().starts_with("tdo "));
}

/// The two ends of a new terminal.
fn terminal() -> (OwnedFd, OwnedFd) {
    let (mut main, mut other) = (0, 0);
    // SAFETY: both pointers are valid, and the call fills in two descriptors that nothing
    // else owns.
    unsafe {
        let none = std::ptr::null_mut();
        assert_eq!(
            libc::openpty(&mut main, &mut other, none, none.cast(), none.cast()),
            0
        );
        (OwnedFd::from_raw_fd(main), OwnedFd::from_raw_fd(other))
    }
}

/// Each of `typed`, completed with `Tab` in an interactive `shell` and run: the words that
/// arrive at `tdo`. `None` when the shell is not installed.
fn typed_in(
    env: &TestEnv,
    tdo: &Path,
    shell: &str,
    args: &[&str],
    typed: &[&str],
) -> Option<Vec<Vec<String>>> {
    let home = env.root.path().join("home");
    let empty = env.root.path().join("empty");
    fs::create_dir_all(&home).unwrap();
    fs::create_dir_all(&empty).unwrap();
    let got = env.root.path().join("got");
    let _ = fs::remove_file(&got);

    let (main, other) = terminal();
    let mut c = Command::new(shell);
    for (key, value) in env.tdo_cmd().get_envs() {
        match value {
            Some(v) => c.env(key, v),
            None => c.env_remove(key),
        };
    }
    c.args(args)
        .current_dir(&empty)
        .env("HOME", &home)
        .env("ZDOTDIR", &home)
        .env("TERM", "xterm")
        .env_remove("ENV")
        .env_remove("BASH_ENV")
        .stdin(Stdio::from(other.try_clone().unwrap()))
        .stdout(Stdio::from(other.try_clone().unwrap()))
        .stderr(Stdio::from(other));
    // SAFETY: both calls are async-signal-safe; the terminal is already standard input.
    unsafe {
        c.pre_exec(|| {
            if libc::setsid() < 0 || libc::ioctl(0, libc::TIOCSCTTY as _, 0) < 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let Ok(mut child) = c.spawn() else {
        eprintln!("{shell} is not installed: skipped");
        return None;
    };
    drop(c);
    let mut keys = fs::File::from(main);
    let mut screen = keys.try_clone().unwrap();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let shown = seen.clone();
    // Read what it draws, or it would stop writing.
    std::thread::spawn(move || {
        let mut buf = [0; 4096];
        while let Ok(n @ 1..) = screen.read(&mut buf) {
            shown.lock().unwrap().extend_from_slice(&buf[..n]);
        }
    });
    let setup = if shell == "zsh" {
        "autoload -U compinit; compinit -u -D; "
    } else {
        ""
    };
    let ready = env.root.path().join("ready");
    let _ = fs::remove_file(&ready);
    // The script calls the real binary by its path; the lines typed below reach this function.
    writeln!(
        keys,
        "{setup}eval \"$('{}' completions {shell})\"; tdo() {{ printf '%s\\n' \"$@\" . >> {}; }}; echo > {}",
        tdo.display().to_string().replace('\'', r"'\''"),
        got.display(),
        ready.display()
    )
    .unwrap();
    let wait = |what: &str, done: &dyn Fn() -> bool| {
        let limit = Instant::now() + Duration::from_secs(20);
        while !done() {
            let screen = String::from_utf8_lossy(&seen.lock().unwrap()).into_owned();
            assert!(Instant::now() < limit, "{shell}: {what}:\n{screen}");
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    let calls = |path: &Path| -> Vec<Vec<String>> {
        let text = fs::read_to_string(path).unwrap_or_default();
        let lines: Vec<&str> = text.lines().collect();
        lines
            .split(|l| *l == ".")
            .map(|call| call.iter().map(|w| w.to_string()).collect::<Vec<_>>())
            .filter(|call| !call.is_empty())
            .collect()
    };
    wait("not ready", &|| ready.exists());
    for (i, line) in typed.iter().enumerate() {
        write!(keys, "{line}\t").unwrap();
        // The next key must find the word completed.
        std::thread::sleep(Duration::from_millis(200));
        writeln!(keys).unwrap();
        wait(line, &|| calls(&got).len() > i);
    }
    let _ = child.kill();
    let _ = child.wait();
    Some(calls(&got))
}

const ZSH: [&str; 2] = ["-f", "-i"];
const BASH: [&str; 3] = ["--norc", "--noprofile", "-i"];

/// The binary under a path that needs quotes, with words that clap's scripts replace.
fn spaced(env: &TestEnv) -> PathBuf {
    let dir = env.root.path().join("My $Tools; it's BIN VAR");
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join("tdo");
    std::os::unix::fs::symlink(common::tdo_path(), &path).unwrap();
    path
}

const HARD_TAGS: [&str; 7] = [
    "aa b",
    "bb;touch pwned",
    "cc*",
    "dd$HOME",
    "ee'f",
    "gg\"h`i`",
    "hh-i.j",
];

#[test]
fn a_completed_tag_arrives_in_zsh_as_one_argument() {
    let env = TestEnv::new("");
    write_list(&env, "a1", "Bills", &[&HARD_TAGS]);
    let _daemon = env.spawn(&[]);
    drop(env.connect(&env.socket()));
    let typed =
        ["aa", "bb", "cc", "dd", "ee", "gg", "hh"].map(|t| format!("tdo op edit u --tag {t}"));
    let typed: Vec<&str> = typed.iter().map(String::as_str).collect();
    let Some(calls) = typed_in(&env, &spaced(&env), "zsh", &ZSH, &typed) else {
        return;
    };
    for (call, tag) in calls.iter().zip(HARD_TAGS) {
        assert_eq!(call[..], ["op", "edit", "u", "--tag", tag]);
    }
    assert_eq!(calls.len(), HARD_TAGS.len());
}

#[test]
fn bash_completes_plain_names_and_leaves_the_others_as_typed() {
    let env = TestEnv::new("");
    write_list(&env, "a1", "Bills", &[&HARD_TAGS]);
    let _daemon = env.spawn(&[]);
    drop(env.connect(&env.socket()));
    let typed =
        ["aa", "bb", "cc", "dd", "ee", "gg", "hh"].map(|t| format!("tdo op edit u --tag {t}"));
    let mut typed: Vec<&str> = typed.iter().map(String::as_str).collect();
    typed.push("tdo op add --list a");
    let Some(calls) = typed_in(&env, &spaced(&env), "bash", &BASH, &typed) else {
        return;
    };
    let last: Vec<&str> = calls.iter().map(|c| c.last().unwrap().as_str()).collect();
    assert_eq!(last, ["aa", "bb", "cc", "dd", "ee", "gg", "hh-i.j", "a1"]);
    assert!(calls[..7].iter().all(|c| c.len() == 5), "{calls:?}");
}

#[test]
fn a_completed_path_arrives_as_one_argument() {
    let env = TestEnv::new("");
    let dir = env.root.path().join("empty");
    fs::create_dir_all(&dir).unwrap();
    for name in ["old;touch pwned", "new config", "plain.toml"] {
        fs::write(dir.join(name), "").unwrap();
    }
    let typed = ["ol", "ne", "pl"].map(|t| format!("tdo import --old-config {t}"));
    let typed: Vec<&str> = typed.iter().map(String::as_str).collect();
    for (shell, args) in [("zsh", &ZSH[..]), ("bash", &BASH)] {
        let Some(calls) = typed_in(&env, Path::new(common::tdo_path()), shell, args, &typed) else {
            continue;
        };
        // Bash would insert the first two unquoted, so it leaves them as typed.
        let paths = match shell {
            "zsh" => ["old;touch pwned", "new config", "plain.toml"],
            _ => ["ol", "ne", "plain.toml"],
        };
        let expected = paths.map(|p| ["import", "--old-config", p]);
        assert_eq!(calls, expected, "{shell}");
        assert!(!dir.join("pwned").exists(), "{shell}");
    }
}

#[test]
fn bash_expands_a_home_path_but_no_name_that_looks_like_one() {
    let env = TestEnv::new("");
    write_list(&env, "a1", "Bills", &[&["~/paid"]]);
    let _daemon = env.spawn(&[]);
    drop(env.connect(&env.socket()));
    let home = env.root.path().join("home");
    fs::create_dir_all(&home).unwrap();
    fs::write(home.join("old.toml"), "").unwrap();
    // A directory called "~" would be read as the home directory.
    fs::create_dir_all(env.root.path().join("empty/~")).unwrap();
    let typed = [
        "tdo op edit u --remove-tag ",
        "tdo import --old-config ",
        "tdo import --old-config ~/ol",
    ];
    let tdo = Path::new(common::tdo_path());
    let Some(calls) = typed_in(&env, tdo, "bash", &BASH, &typed) else {
        return;
    };
    assert_eq!(calls[0], ["op", "edit", "u", "--remove-tag"]);
    let inside = home.display().to_string();
    assert!(
        !calls[1].iter().any(|w| w.starts_with(&inside)),
        "{calls:?}"
    );
    let file = home.join("old.toml").display().to_string();
    assert_eq!(calls[2], ["import", "--old-config", &file]);
}
