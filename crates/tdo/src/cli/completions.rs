//! `tdo completions` and the answers its scripts ask for on each `Tab` (completion design,
//! section 6). clap knows the subcommands and flags; lists and tags come from a daemon that is
//! already running. Nothing here starts, replaces or logs anything.

use std::ffi::OsString;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::mpsc;
use std::time::Duration;

use clap_complete::CompleteEnv;
use clap_complete::engine::{ArgValueCandidates, CompletionCandidate};
use clap_complete::env::{Bash, EnvCompleter, Fish, Shells, Zsh};
use twydo_core::model::nameindex::NameIndex;
use twydo_core::model::tags::typed_name;
use twydo_core::views::{Snapshot, list_name, lists_in_order};
use twydo_daemon::client::Client;
use twydo_daemon::protocol::wire::{WireSnapshot, from_wire};

use super::EXIT_ERROR;
use crate::client::{Target, hello_params};

/// Set by the script, to its shell, when it asks for an answer. Not clap's own `COMPLETE`, which
/// may be set for another program.
const ASKED: &str = "TWYDO_COMPLETE";

/// How long the shell waits for lists and tags, from connecting to the last answer.
const LIMIT: Duration = Duration::from_millis(500);

#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum Shell {
    Zsh,
    Bash,
    Fish,
}

impl Shell {
    fn completer(self) -> &'static dyn EnvCompleter {
        match self {
            Shell::Zsh => &Zsh,
            Shell::Bash => &PlainBash,
            Shell::Fish => &Fish,
        }
    }
}

/// clap's bash script inserts a value as it comes, unquoted, and bash splits words at more than
/// spaces: a file called `a;b` would run `b`. So only values that need no quotes are answered.
struct PlainBash;

impl EnvCompleter for PlainBash {
    fn name(&self) -> &'static str {
        Bash.name()
    }

    fn is(&self, name: &str) -> bool {
        Bash.is(name)
    }

    fn write_registration(
        &self,
        var: &str,
        name: &str,
        bin: &str,
        completer: &str,
        buf: &mut dyn Write,
    ) -> std::io::Result<()> {
        Bash.write_registration(var, name, bin, completer, buf)
    }

    fn write_complete(
        &self,
        command: &mut clap::Command,
        words: Vec<OsString>,
        dir: Option<&Path>,
        buf: &mut dyn Write,
    ) -> std::io::Result<()> {
        let env = |name| std::env::var(name).ok();
        let at = env("_CLAP_COMPLETE_INDEX").and_then(|i| i.parse().ok());
        let at = at.unwrap_or(0);
        // A path typed from `~/` is to stay in the home directory; any other `~` is a name.
        let typed: Option<&OsString> = words.get(at);
        let home = typed.is_some_and(|w| w.to_string_lossy().starts_with("~/"));
        let found = clap_complete::engine::complete(command, words, at, dir)?;
        let values = found.iter().filter_map(|c| c.get_value().to_str());
        let plain: Vec<&str> = values
            .filter(|v| {
                needs_no_quotes(if home {
                    v.strip_prefix("~/").unwrap_or(v)
                } else {
                    v
                })
            })
            .collect();
        let between = env("_CLAP_IFS").unwrap_or_else(|| "\n".into());
        write!(buf, "{}", plain.join(&between))
    }
}

fn needs_no_quotes(value: &str) -> bool {
    let plain = |c: char| c.is_alphanumeric() || "_-./%+".contains(c);
    value.chars().all(plain)
}

/// The words of the line: clap does not pass them on to the functions that make the values.
static WORDS: OnceLock<Vec<OsString>> = OnceLock::new();

/// Answers a script and exits; returns at once when none asked. Runs before anything else.
pub fn answer(command: fn() -> clap::Command) {
    if std::env::var_os(ASKED).is_none() {
        return;
    }
    let words = std::env::args_os().skip_while(|a| a != "--").skip(1);
    let _ = WORDS.set(words.collect());
    CompleteEnv::with_factory(command)
        .var(ASKED)
        .shells(Shells(&[&Zsh, &PlainBash, &Fish]))
        .complete();
}

/// `tdo completions <shell>`: prints the script. It calls `tdo` as this one was called, so that
/// a plain `tdo` is looked up again each time.
pub fn print(shell: Shell) -> i32 {
    let called = std::env::args_os().next().unwrap_or_else(|| "tdo".into());
    let mut called = PathBuf::from(called);
    if called.components().count() > 1
        && let Ok(dir) = std::env::current_dir()
    {
        called = dir.join(called);
    }
    let script = script(shell, &called.to_string_lossy());
    match script.and_then(|s| std::io::stdout().write_all(s.as_bytes())) {
        Ok(()) => 0,
        Err(e) if e.kind() == std::io::ErrorKind::BrokenPipe => 0,
        Err(e) => {
            eprintln!("tdo: {e}");
            EXIT_ERROR
        }
    }
}

/// The script of `shell`, which calls `tdo`. clap fills in its bash and zsh scripts by replacing
/// words, also those inside a path, and bash gets the path quoted twice: so the path goes in here.
fn script(shell: Shell, tdo: &str) -> std::io::Result<String> {
    const HERE: &str = "tdo_as_called";
    let given = if shell == Shell::Fish { tdo } else { HERE };
    let mut script = Vec::new();
    let completer = shell.completer();
    completer.write_registration(ASKED, "tdo", "tdo", given, &mut script)?;
    let script = String::from_utf8_lossy(&script);
    let quoted = format!("'{}'", tdo.replace('\'', r"'\''"));
    Ok(match shell {
        Shell::Zsh => script.replace(HERE, &quoted),
        Shell::Bash => script.replace(&format!("\"{HERE}\""), &quoted),
        Shell::Fish => script.into_owned(),
    })
}

/// The ids of the lists, each with its name.
pub(super) fn lists() -> ArgValueCandidates {
    ArgValueCandidates::new(|| {
        let Some(snap) = snapshot() else {
            return Vec::new();
        };
        let ids = lists_in_order(&snap).into_iter();
        ids.filter(|id| insertable(id))
            .map(|id| {
                let name = list_name(&snap, &id).replace(char::is_control, " ");
                CompletionCandidate::new(id).help(Some(name.into()))
            })
            .collect()
    })
}

/// The tags a task can be given.
pub(super) fn new_tags() -> ArgValueCandidates {
    ArgValueCandidates::new(|| tags(true))
}

/// The tags that can be taken off a task.
pub(super) fn used_tags() -> ArgValueCandidates {
    ArgValueCandidates::new(|| tags(false))
}

fn tags(writable: bool) -> Vec<CompletionCandidate> {
    let Some(snap) = snapshot() else {
        return Vec::new();
    };
    let index = NameIndex::tags(snap.tasks.iter().map(|t| t.tags.as_slice()));
    let names = index.entries().iter().filter_map(|e| {
        let name = if writable {
            e.writable.as_ref()?
        } else {
            &e.name
        };
        // `#paid` would be read as `paid`.
        let same = typed_name(name) == name.as_str();
        (same && insertable(name)).then(|| {
            let tasks = match e.tasks {
                1 => "1 task".to_string(),
                n => format!("{n} tasks"),
            };
            CompletionCandidate::new(name).help(Some(tasks.into()))
        })
    });
    names.collect()
}

/// Whether the name `value` can stand on the line, and not as a flag, a home directory or two
/// lines.
fn insertable(value: &str) -> bool {
    !value.is_empty() && !value.starts_with(['-', '~']) && !value.contains(char::is_control)
}

/// The snapshot of the running daemon, or nothing: also when the line is about another setup,
/// whose names these are not.
fn snapshot() -> Option<Snapshot> {
    let words = WORDS.get()?;
    let elsewhere = words.iter().any(|w| {
        let word = w.to_string_lossy();
        let flag = word.split('=').next();
        matches!(flag, Some("--vdir" | "--socket"))
    });
    if elsewhere {
        return None;
    }
    // One limit for connecting, hello and the answer: whatever hangs is left behind, and ends
    // with the process.
    let (done, answer) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = done.send(fetch());
    });
    answer.recv_timeout(LIMIT).ok()?
}

/// Not `client::connect`, which starts a missing daemon and replaces an older one.
fn fetch() -> Option<Snapshot> {
    let target = Target::from_flags(None, None);
    let hello = hello_params(&target, "tdo", None).ok()?;
    let client = Client::connect_raw(&target.socket).ok()?;
    client.hello_on(hello).ok()?;
    let got: WireSnapshot = client
        .caller()
        .call("snapshot.get", serde_json::json!({}))
        .ok()?;
    Some(from_wire(got))
}
