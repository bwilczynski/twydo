//! `tdo backup`: the daemon makes and reads the backups. With `--from`, a backup folder is read
//! here, without a daemon, state or configuration (task backups design, section 10).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use chrono::Utc;
use chrono_tz::Tz;
use clap::Subcommand;
use serde::Serialize;
use serde::de::DeserializeOwned;
use twydo_core::backup::compare::{Diff, FieldChange, Filter, Kind};
use twydo_core::backup::extract::{Request, extract};
use twydo_core::backup::find::{FindResult, find};
use twydo_core::backup::overview::{self, Checked, Entry};
use twydo_core::backup::store::{Affected, Reason, Store};
use twydo_core::config::Config;
use twydo_daemon::client::ClientError;
use twydo_daemon::protocol::backup::{
    BackupDiffParams, BackupDismissParams, BackupFindParams, BackupInitResult, BackupMade,
    BackupSettleParams, BackupStatus, BackupVerifyParams,
};
use twydo_daemon::protocol::rpc::METHOD_NOT_FOUND;

use super::EXIT_ERROR;
use super::query::print;
use super::restore::RestoreArgs;
use super::sync::{client_error, connect};
use crate::backups::{count, problems, when};
use crate::client::{self, Target};
use crate::ui::flatten;

/// How long a call waits for a daemon that is still starting.
const STARTUP_WAIT: Duration = Duration::from_secs(30);
/// Reading every backup of a slow disk takes a while, and so may a sync that goes first.
const ANSWER_WAIT: Duration = Duration::from_secs(600);
/// The version of the printed JSON.
const SCHEMA: u32 = 1;

#[derive(Subcommand)]
pub enum BackupCommand {
    /// Make a backup now; it is kept until you remove it
    Now {
        #[arg(long)]
        json: bool,
    },
    /// List the backups, newest first
    List {
        /// Read this backup folder, without the daemon
        #[arg(long, value_name = "FOLDER")]
        from: Option<PathBuf>,
        #[arg(long)]
        json: bool,
    },
    /// Find a task in all backups by its title or notes
    Find {
        text: String,
        /// List every version of each task
        #[arg(long)]
        versions: bool,
        #[arg(long, value_name = "FOLDER")]
        from: Option<PathBuf>,
        #[arg(long)]
        json: bool,
    },
    /// Compare a backup with the current tasks, or with another backup
    Diff {
        /// A backup id, or latest
        id: String,
        /// The other backup, or latest
        #[arg(long, value_name = "ID")]
        against: Option<String>,
        /// Only this list (id or name)
        #[arg(long, add = super::completions::lists())]
        list: Option<String>,
        /// Only the task with this UID
        #[arg(long, value_name = "UID")]
        task: Option<String>,
        #[arg(long, value_name = "FOLDER", requires = "against")]
        from: Option<PathBuf>,
        #[arg(long)]
        json: bool,
    },
    /// Show whether backups work, where they are and what needs attention
    Status {
        #[arg(long)]
        json: bool,
    },
    /// Read backups in full and check them. Exit 1 when one is damaged
    Verify {
        /// A backup id, or latest (default: all)
        #[arg(conflicts_with = "all")]
        id: Option<String>,
        /// Check every backup
        #[arg(long)]
        all: bool,
        /// A backup folder, or one backup in it, without the daemon
        #[arg(long, value_name = "FOLDER")]
        from: Option<PathBuf>,
        #[arg(long)]
        json: bool,
    },
    /// Put missing tasks back. Shows them and asks first
    Restore(RestoreArgs),
    /// Say that the sudden loss a backup reported is right
    Dismiss { id: String },
    /// Say that an abandoned operation has been looked at (see status)
    Settle { operation: String },
    /// Set up the configured backup folder, or start again after it was lost
    Init,
    /// Copy task files out of a backup into a new folder, without the daemon
    Extract {
        /// The folder of one backup
        #[arg(long, value_name = "FOLDER")]
        from: PathBuf,
        /// Only this list (id or name)
        #[arg(long, conflicts_with = "task")]
        list: Option<String>,
        /// Only the task with this UID
        #[arg(long, value_name = "UID")]
        task: Option<String>,
        /// The folder to make; it must not exist
        #[arg(long, value_name = "FOLDER")]
        out: PathBuf,
        /// Leave damaged files out and name them. Exit 1 when there are any
        #[arg(long)]
        skip_damaged: bool,
    },
}

/// Exit codes: 0, 1 when something is damaged, 2 on an error.
pub fn run(target: &Target, command: BackupCommand) -> i32 {
    match carry_out(target, command) {
        Ok(code) | Err(code) => code,
    }
}

pub(super) fn fail(e: impl std::fmt::Display) -> i32 {
    eprintln!("tdo: {e}");
    EXIT_ERROR
}

pub(super) fn ask<P: Serialize, R: DeserializeOwned>(
    target: &Target,
    method: &str,
    p: P,
) -> Result<R, i32> {
    let client = connect(target)?;
    match client::call_ready(&client.caller(), method, &p, ANSWER_WAIT, STARTUP_WAIT) {
        Ok(r) => Ok(r),
        Err(ClientError::Rpc(e)) if e.code == METHOD_NOT_FOUND => Err(fail(
            "the daemon does not know this command; restart it with tdo daemon stop",
        )),
        Err(e) => Err(client_error(&e)),
    }
}

pub(super) fn empty() -> serde_json::Value {
    serde_json::json!({})
}

/// The time zone of the configuration when there is one, else the system's.
pub(super) fn tz() -> Tz {
    Config::load(&Config::path())
        .unwrap_or_else(|_| Config::with_vdir(PathBuf::new()))
        .tz()
}

pub(super) fn as_json(v: impl Serialize) -> Result<i32, i32> {
    #[derive(Serialize)]
    struct Printed<T> {
        schema: u32,
        #[serde(flatten)]
        answer: T,
    }
    let text = serde_json::to_string_pretty(&Printed {
        schema: SCHEMA,
        answer: v,
    });
    Ok(print(&text.map_err(fail)?))
}

fn backups(rows: impl Serialize) -> serde_json::Value {
    serde_json::json!({ "backups": rows })
}

fn carry_out(target: &Target, command: BackupCommand) -> Result<i32, i32> {
    match command {
        BackupCommand::Now { json } => {
            let made: BackupMade = ask(target, "backup.create", empty())?;
            if json {
                return as_json(made);
            }
            let e = made.entry;
            println!(
                "backup {} made: {} in {}",
                e.id,
                count(e.tasks as usize, "task"),
                count(e.lists, "list")
            );
            marks(&e);
            Ok(0)
        }
        BackupCommand::List { from, json } => {
            let rows: Vec<Entry> = match &from {
                Some(dir) => {
                    overview::entries(&Store::open_read_only(dir).map_err(fail)?).map_err(fail)?
                }
                None => ask(target, "backup.list", empty())?,
            };
            if json {
                return as_json(backups(rows));
            }
            Ok(list(&rows))
        }
        BackupCommand::Find {
            text,
            versions,
            from,
            json,
        } => {
            let r: FindResult = match &from {
                Some(dir) => {
                    find(&Store::open_read_only(dir).map_err(fail)?, &text).map_err(fail)?
                }
                None => ask(target, "backup.find", BackupFindParams { text })?,
            };
            if json {
                return as_json(r);
            }
            Ok(found(&r, versions))
        }
        BackupCommand::Diff {
            id,
            against,
            list,
            task,
            from,
            json,
        } => {
            let d: Diff = match (&from, &against) {
                (Some(dir), Some(other)) => {
                    let store = Store::open_read_only(dir).map_err(fail)?;
                    let filter = Filter { list, task };
                    overview::diff_backups(&store, &id, other, &filter, tz()).map_err(fail)?
                }
                _ => {
                    let p = BackupDiffParams {
                        id,
                        against,
                        list,
                        task,
                    };
                    ask(target, "backup.diff", p)?
                }
            };
            if json {
                return as_json(d);
            }
            Ok(print(&diff_text(&d)))
        }
        BackupCommand::Status { json } => {
            let s: BackupStatus = ask(target, "backup.status", empty())?;
            if json {
                return as_json(s);
            }
            Ok(print(&status_text(&s, tz())))
        }
        BackupCommand::Verify { id, from, json, .. } => {
            let checked: Vec<Checked> = match &from {
                Some(dir) => overview::verify_folder(dir, id.as_deref()).map_err(fail)?,
                None => ask(target, "backup.verify", BackupVerifyParams { id })?,
            };
            let bad = checked.iter().any(|c| c.error.is_some());
            if json {
                as_json(backups(&checked))?;
            } else {
                for c in &checked {
                    match &c.error {
                        None => println!("{}  ok", c.id),
                        Some(e) if c.unsure => {
                            println!("{}  cannot be read now: {}", c.id, flatten(e))
                        }
                        Some(e) => println!("{}  damaged: {}", c.id, flatten(e)),
                    }
                }
            }
            Ok(i32::from(bad))
        }
        BackupCommand::Restore(args) => super::restore::run(target, args),
        BackupCommand::Dismiss { id } => {
            let _: serde_json::Value = ask(target, "backup.dismiss", BackupDismissParams { id })?;
            Ok(0)
        }
        BackupCommand::Settle { operation } => {
            let p = BackupSettleParams { operation };
            let _: serde_json::Value = ask(target, "backup.settle", p)?;
            Ok(0)
        }
        BackupCommand::Init => {
            let r: BackupInitResult = ask(target, "backup.init", empty())?;
            println!("backups go to {}", r.store.display());
            Ok(0)
        }
        BackupCommand::Extract {
            from,
            list,
            task,
            out,
            skip_damaged,
        } => {
            let done = extract(&Request {
                backup: from,
                filter: Filter { list, task },
                live: live_folders(target.vdir.as_deref()),
                skip_damaged,
                out: out.clone(),
            })
            .map_err(fail)?;
            println!("{} copied to {}", count(done.files, "file"), out.display());
            for a in &done.doubts {
                eprintln!("tdo: {}", doubt(a));
            }
            for s in &done.skipped {
                eprintln!("tdo: left out, damaged: {s}");
            }
            Ok(i32::from(!done.skipped.is_empty()))
        }
    }
}

/// Where live data is, when a configuration can be read. Only to keep out of there.
fn live_folders(vdir: Option<&Path>) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = vdir.map(Path::to_path_buf).into_iter().collect();
    if let Ok(cfg) = Config::load(&Config::path()) {
        out.push(cfg.state_dir());
        out.push(cfg.vdir);
        out.extend(cfg.backup.dir);
    }
    out
}

fn reason(r: Option<Reason>) -> &'static str {
    match r {
        Some(Reason::Auto) => "auto",
        Some(Reason::Upgrade) => "upgrade",
        Some(Reason::BeforeRestore) => "before-restore",
        Some(Reason::Manual) => "manual",
        Some(Reason::Unknown) => "other",
        None => "",
    }
}

fn mark_words(e: &Entry) -> Vec<String> {
    let mut out = Vec::new();
    if !e.incomplete.is_empty() {
        out.push(format!("incomplete ({} in doubt)", e.incomplete.len()));
    }
    if let Some(d) = &e.drop {
        out.push(format!("sudden loss: {}", flatten(d)));
    }
    if let Some(e) = &e.error {
        out.push(format!("damaged: {}", flatten(e)));
    }
    out
}

fn marks(e: &Entry) {
    for m in mark_words(e) {
        println!("  {m}");
    }
}

fn list(rows: &[Entry]) -> i32 {
    if rows.is_empty() {
        eprintln!("no backups");
        return 0;
    }
    let (now, tz) = (Utc::now(), tz());
    let id = rows.iter().map(|e| e.id.len()).max().unwrap_or(0);
    let mut lines = vec![format!(
        "{:id$}  {:16}  {:14}  {:>5}  {:>5}",
        "ID", "MADE", "REASON", "LISTS", "TASKS"
    )];
    for e in rows {
        let made = e.created.map(|t| when(t, now, tz)).unwrap_or_default();
        let marks = mark_words(e).join("; ");
        let line = format!(
            "{:id$}  {made:16}  {:14}  {:>5}  {:>5}  {marks}",
            e.id,
            reason(e.reason),
            e.lists,
            e.tasks
        );
        lines.push(line.trim_end().to_string());
    }
    print(&lines.join("\n"))
}

fn found(r: &FindResult, versions: bool) -> i32 {
    for id in &r.damaged {
        eprintln!("tdo: backup {id} is damaged and was not searched");
    }
    if r.found.is_empty() {
        eprintln!("not found");
        return 0;
    }
    let (now, tz) = (Utc::now(), tz());
    let mut lines = Vec::new();
    for f in &r.found {
        let mut here = match f.here {
            Some(false) => "   not in your tasks now".to_string(),
            _ => String::new(),
        };
        if let Some(why) = &f.doubt {
            here.push_str(&format!("   in doubt: {}", flatten(why)));
        }
        lines.push(format!(
            "{}   {}   last in {} ({}){here}",
            flatten(&f.title),
            flatten(&f.list),
            f.last_in.id,
            when(f.last_in.created, now, tz)
        ));
        lines.push(format!("  uid {}", flatten(&f.uid)));
        for v in f.versions.iter().filter(|_| versions) {
            let doubt = v
                .doubt
                .as_deref()
                .map(|w| format!("   in doubt: {}", flatten(w)));
            lines.push(format!(
                "  {}   {} to {}{}",
                flatten(&v.title),
                v.first.id,
                v.last.id,
                doubt.unwrap_or_default()
            ));
        }
    }
    print(&lines.join("\n"))
}

const KINDS: [(Kind, &str); 5] = [
    (Kind::Missing, "missing"),
    (Kind::Added, "added"),
    (Kind::Changed, "changed"),
    (Kind::MaybeMoved, "maybe moved"),
    (Kind::Unreadable, "unreadable"),
];

fn kind_word(k: Kind) -> &'static str {
    KINDS.iter().find(|(o, _)| *o == k).map_or("other", |k| k.1)
}

/// `before -> after`; for text of several lines only how many differ.
fn change(f: &FieldChange) -> String {
    let (Some(b), Some(a)) = (&f.before, &f.after) else {
        return match (&f.before, &f.after) {
            (None, None) => "changed".into(),
            (Some(b), None) => format!("{} -> none", short(b)),
            (_, Some(a)) => format!("none -> {}", short(a)),
        };
    };
    if f.name != "notes" && !a.contains('\n') && !b.contains('\n') {
        return format!("{} -> {}", short(b), short(a));
    }
    let only = |x: &str, y: &str| {
        let mut left: Vec<&str> = y.lines().collect();
        x.lines()
            .filter(|l| match left.iter().position(|o| o == l) {
                Some(i) => {
                    left.swap_remove(i);
                    false
                }
                None => true,
            })
            .count()
    };
    format!("changed (+{} -{} lines)", only(a, b), only(b, a))
}

fn short(s: &str) -> String {
    const MOST: usize = 60;
    let s = flatten(s);
    match s.char_indices().nth(MOST) {
        Some((i, _)) => format!("{}…", &s[..i]),
        None => s.to_string(),
    }
}

fn diff_text(d: &Diff) -> String {
    if d.tasks.is_empty() {
        return "no differences".into();
    }
    let mut lists: BTreeMap<&str, Vec<_>> = BTreeMap::new();
    for t in &d.tasks {
        lists.entry(&t.list).or_default().push(t);
    }
    let mut lines: Vec<String> = d.incomplete.iter().map(doubt).collect();
    for (name, tasks) in lists {
        let of = |k: Kind| tasks.iter().filter(|t| t.kind == k).count();
        let counts: Vec<String> = KINDS
            .iter()
            .map(|(k, word)| format!("{} {word}", of(*k)))
            .collect();
        lines.push(format!("{}: {}", flatten(name), counts.join(", ")));
        for t in tasks {
            let word = kind_word(t.kind);
            lines.push(format!("  {word:8}  {}", flatten(&t.title)));
            let width = t.fields.iter().map(|f| f.name.len()).max().unwrap_or(0);
            for f in &t.fields {
                lines.push(format!(
                    "            {:width$}  {}",
                    flatten(&f.name),
                    change(f)
                ));
            }
            if let Some(why) = &t.read_only {
                lines.push(format!("            now read-only: {}", flatten(why)));
            }
        }
    }
    lines.join("\n")
}

fn doubt(a: &Affected) -> String {
    format!("in doubt in the backup: {}: {}", flatten(&a.path), a.why)
}

fn size(bytes: u64) -> String {
    match bytes {
        0..1_000_000 => format!("{} KB", bytes.div_ceil(1000)),
        _ => format!("{:.1} MB", bytes as f64 / 1e6),
    }
}

fn status_text(s: &BackupStatus, tz: Tz) -> String {
    let now = Utc::now();
    let at = |t| when(t, now, tz);
    let brief = |b: &twydo_core::backup::keeper::Brief| {
        format!(
            "{} ({})  {}",
            at(b.created),
            count(b.tasks as usize, "task"),
            b.id
        )
    };
    let on = if s.brief.enabled { "on" } else { "off" };
    let mut lines = vec![format!("automatic backups: {on}")];
    if let Some(dir) = &s.store {
        lines.push(format!("folder: {}", dir.display()));
    }
    lines.push(format!("backups: {}, {}", s.count, size(s.bytes)));
    lines.push(match &s.brief.last {
        Some(b) => format!("last backup: {}", brief(b)),
        None => "last backup: never".into(),
    });
    if let Some(b) = &s.complete
        && s.brief.last.as_ref() != Some(b)
    {
        lines.push(format!("last complete backup: {}", brief(b)));
    }
    if let Some(t) = s.brief.checked {
        lines.push(format!("last check: {}", at(t)));
    }
    if let Some(t) = s.next_check {
        lines.push(format!(
            "next check: {}",
            t.with_timezone(&tz).format("%Y-%m-%d %H:%M")
        ));
    }
    lines.extend(problems(&s.brief, now, tz));
    lines.extend(s.damaged.iter().map(|id| format!("damaged: {id}")));
    lines.extend(
        s.incomplete
            .iter()
            .map(|a| format!("in doubt: {}: {}", flatten(&a.path), a.why)),
    );
    lines.extend(s.unclear.iter().map(|id| {
        format!(
            "operation {id} was abandoned halfway; once you have looked: tdo backup settle {id}"
        )
    }));
    lines.extend(
        s.other_stores
            .iter()
            .map(|p: &PathBuf| format!("another backup folder, left alone: {}", Path::display(p))),
    );
    lines.join("\n")
}
