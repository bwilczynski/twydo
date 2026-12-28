//! `tdo op`: the core write operations as scriptable commands.
//!
//! Writes go to the daemon over its socket (nothing here reads the vdir or the config file;
//! `op check` asks the daemon too). Exit 0 prints the operation id, `no changes` for an edit
//! without effect, or
//! `queued (a sync is running): <queue id>` when the daemon's lane is busy and the write
//! waits in its queue (`--wait` waits for its outcome instead of returning at once); 1 means
//! blocked, stale or stuck (reason on stderr); 2 is a usage, daemon or edit error.

use std::borrow::Cow;
use std::time::{Duration, Instant};

use chrono::{NaiveDate, NaiveDateTime, Utc};
use clap::{Args, Subcommand};
use twydo_core::config::Config;
use twydo_core::edit::{Change, Due, NewField, NewTask, Op, has_effect};
use twydo_core::model::fields::{check_name, same_name, tied_to_occurrence};
use twydo_core::model::tags::{same_tag, typed_name};
use twydo_core::model::{Per, Task};
use twydo_core::repeatinput::{self, RepeatSpec};
use twydo_daemon::client::{Client, ClientError, Notification};
use twydo_daemon::protocol::admin::{
    AbandonResult, JournalAbandonParams, JournalEntryView, JournalRevertParams, RecoverResult,
};
use twydo_daemon::protocol::events::Event;
use twydo_daemon::protocol::jobs::{JobState, JobView};
use twydo_daemon::protocol::methods::{
    AckParams, BasedOn, OpGetParams, OpState, StatusView, SubmitParams, SubscribeResult,
    WriteOutcome, WriteResult,
};
use twydo_daemon::protocol::rpc::ErrorKind as RpcKind;
use twydo_daemon::protocol::wire::{WireSnapshot, from_wire};

use super::{CliError, EXIT_ERROR, completions};
use crate::client::{self, CLI_TIMEOUT, Target};

/// How often `--wait` asks `op.get` when no event arrives.
const WAIT_POLL: Duration = Duration::from_secs(5);
/// How long to wait for a starting daemon to become ready.
const STARTUP_WAIT: Duration = Duration::from_secs(30);
/// How long `--wait` keeps trying to reach a daemon that went away.
const RECONNECT_FOR: Duration = Duration::from_secs(60);

const WAIT_HELP: &str =
    "If a sync holds the vdir, wait until the queued write is applied or refused";

/// Exit code for blocked, stale or stuck operations.
pub const EXIT_BLOCKED: i32 = 1;

#[derive(Subcommand)]
pub enum OpCommand {
    /// Create a task
    Add {
        #[arg(long, value_name = "ID", add = completions::lists())]
        list: String,
        #[arg(long)]
        title: String,
        #[arg(long)]
        notes: Option<String>,
        /// YYYY-MM-DD or YYYY-MM-DDTHH:MM
        #[arg(long, value_name = "DATE")]
        due: Option<String>,
        /// YYYY-MM-DD or YYYY-MM-DDTHH:MM
        #[arg(long, value_name = "DATE")]
        start: Option<String>,
        /// UID of the parent task
        #[arg(long, value_name = "UID")]
        parent: Option<String>,
        /// Repeat rule in words, e.g. "weekly", "2w", "mon thu" (requires --due or --start)
        #[arg(long, value_name = "TEXT")]
        repeat: Option<String>,
        /// A custom field of this occurrence (repeatable)
        #[arg(long, value_name = "NAME=VALUE")]
        this_time: Vec<String>,
        /// A custom field of the whole series (repeatable)
        #[arg(long, value_name = "NAME=VALUE")]
        every_time: Vec<String>,
        /// Put a tag on the task (repeatable)
        #[arg(long, value_name = "NAME", add = completions::new_tags())]
        tag: Vec<String>,
        #[arg(long, help = WAIT_HELP)]
        wait: bool,
    },
    /// Change fields of a task
    Edit(EditArgs),
    /// Complete a task
    Complete {
        uid: String,
        /// Also complete the open subtasks
        #[arg(long, conflicts_with = "cancel_rest")]
        all: bool,
        /// Cancel the open subtasks
        #[arg(long)]
        cancel_rest: bool,
        #[arg(long, help = WAIT_HELP)]
        wait: bool,
    },
    /// Cancel a task that is not needed; a repeating one skips this occurrence
    Cancel {
        uid: String,
        /// Also cancel the open subtasks
        #[arg(long)]
        all: bool,
        #[arg(long, help = WAIT_HELP)]
        wait: bool,
    },
    /// Reopen a completed or cancelled task
    Reopen {
        uid: String,
        #[arg(long, help = WAIT_HELP)]
        wait: bool,
    },
    /// Make a new open task from a task, with its subtasks and without dates
    Clone {
        uid: String,
        #[arg(long, help = WAIT_HELP)]
        wait: bool,
    },
    /// Delete a task
    Delete {
        uid: String,
        /// Also delete the open subtasks of a parent
        #[arg(long)]
        all: bool,
        #[arg(long, help = WAIT_HELP)]
        wait: bool,
    },
    /// Move a task to another list
    Move {
        uid: String,
        #[arg(long, value_name = "ID", add = completions::lists())]
        to: String,
        #[arg(long, help = WAIT_HELP)]
        wait: bool,
    },
    /// Change one leaf’s parent membership
    Reparent {
        uid: String,
        #[arg(long, value_name = "ID", add = completions::lists())]
        list: String,
        #[arg(long, value_name = "UID")]
        parent: Option<String>,
        #[arg(long, help = WAIT_HELP)]
        wait: bool,
    },
    /// Revert an applied operation
    Undo {
        op_id: String,
        #[arg(long, help = WAIT_HELP)]
        wait: bool,
    },
    /// Show whether a task is structurally writable
    Check { uid: String },
    /// List journal entries
    Journal,
    /// Run journal recovery and report the result
    Recover,
    /// Give up on an unfinished operation
    Abandon { op_id: String },
    /// Show what became of a change, by the request id an unanswered command printed
    Status { request_id: String },
}

#[derive(Args)]
pub struct EditArgs {
    uid: String,
    #[arg(long)]
    title: Option<String>,
    #[arg(long, conflicts_with = "clear_notes")]
    notes: Option<String>,
    #[arg(long)]
    clear_notes: bool,
    /// YYYY-MM-DD or YYYY-MM-DDTHH:MM
    #[arg(long, value_name = "DATE", conflicts_with = "clear_due")]
    due: Option<String>,
    #[arg(long)]
    clear_due: bool,
    /// With --due on a repeating task: move this occurrence only, not the series
    #[arg(long, requires = "due", conflicts_with_all = ["clear_due", "repeat", "no_repeat"])]
    only_this: bool,
    /// YYYY-MM-DD or YYYY-MM-DDTHH:MM
    #[arg(long, value_name = "DATE", conflicts_with = "clear_start")]
    start: Option<String>,
    #[arg(long)]
    clear_start: bool,
    /// Repeat interval
    #[arg(long, value_name = "N")]
    every: Option<u32>,
    /// Repeat rule in words, e.g. "weekly", "2w", "mon thu"
    #[arg(long, value_name = "TEXT", conflicts_with = "no_repeat")]
    repeat: Option<String>,
    /// Remove the repeat rule
    #[arg(long)]
    no_repeat: bool,
    /// Alert before the due time, e.g. "15m", "4h", "1d", "1h30m"
    #[arg(long, value_name = "TEXT", conflicts_with = "no_alert")]
    alert: Option<String>,
    /// Remove the alert
    #[arg(long)]
    no_alert: bool,
    /// Set a custom field of this occurrence (repeatable)
    #[arg(long, value_name = "NAME=VALUE")]
    this_time: Vec<String>,
    /// Set a custom field of the whole series (repeatable)
    #[arg(long, value_name = "NAME=VALUE")]
    every_time: Vec<String>,
    /// Remove a custom field (repeatable)
    #[arg(long, value_name = "NAME")]
    remove_field: Vec<String>,
    /// The "occurrence" from `tdo export-json` that the field options are about
    #[arg(long, value_name = "STAMP")]
    occurrence: Option<String>,
    /// Put a tag on the task (repeatable)
    #[arg(long, value_name = "NAME", add = completions::new_tags())]
    tag: Vec<String>,
    /// Take a tag off the task (repeatable)
    #[arg(long, value_name = "NAME", add = completions::used_tags())]
    remove_tag: Vec<String>,
    #[arg(long, help = WAIT_HELP)]
    wait: bool,
}

/// A failure of an `op` command.
enum Failure {
    /// Exit 1.
    Blocked(String),
    /// Exit 2.
    Error(String),
}

impl From<CliError> for Failure {
    fn from(e: CliError) -> Self {
        Failure::Error(e.to_string())
    }
}

impl From<client::ConnectError> for Failure {
    fn from(e: client::ConnectError) -> Self {
        Failure::Error(e.to_string())
    }
}

impl From<ClientError> for Failure {
    fn from(e: ClientError) -> Self {
        match &e {
            ClientError::Rpc(r) => match r.data.as_ref().map(|d| d.kind) {
                Some(RpcKind::Blocked | RpcKind::Stale | RpcKind::Stuck) => {
                    Failure::Blocked(e.to_string())
                }
                _ => Failure::Error(e.to_string()),
            },
            ClientError::TimedOut(_) => Failure::Error("daemon did not answer".into()),
            _ => Failure::Error(format!("daemon not running: {e}")),
        }
    }
}

impl From<std::io::Error> for Failure {
    fn from(e: std::io::Error) -> Self {
        Failure::Error(e.to_string())
    }
}

fn usage<T>(msg: impl Into<String>) -> Result<T, Failure> {
    Err(Failure::Error(msg.into()))
}

fn parse_date(s: &str) -> Result<NaiveDate, Failure> {
    NaiveDate::parse_from_str(s, "%Y-%m-%d")
        .or_else(|_| usage(format!("invalid date {s:?}; expected YYYY-MM-DD")))
}

fn parse_due(s: &str) -> Result<Due, Failure> {
    parse_when(s, "due")
}

fn parse_start(s: &str) -> Result<Due, Failure> {
    parse_when(s, "start")
}

/// `YYYY-MM-DD` or `YYYY-MM-DDTHH:MM`, for the field named `what` in the error.
fn parse_when(s: &str, what: &str) -> Result<Due, Failure> {
    if s.contains('T') {
        match NaiveDateTime::parse_from_str(s, "%Y-%m-%dT%H:%M") {
            Ok(t) => Ok(Due::Time(t)),
            Err(_) => usage(format!(
                "invalid {what} {s:?}; expected YYYY-MM-DD or YYYY-MM-DDTHH:MM"
            )),
        }
    } else {
        parse_date(s).map(Due::Date)
    }
}

/// Parses `--repeat` text with the config's work days; a parse error is a usage error.
fn parse_repeat(text: &str, today: NaiveDate, cfg: &Config) -> Result<RepeatSpec, Failure> {
    match repeatinput::parse(text, today, &cfg.work_days) {
        Ok(Some(spec)) => Ok(spec),
        Ok(None) => usage(format!("{text:?} is not a repeat rule")),
        Err(e) => usage(format!("invalid repeat {text:?}: {e}")),
    }
}

/// The custom fields of one command, `--every-time` first. A name is used once across these
/// and `removed`.
fn parse_fields(
    every_time: &[String],
    this_time: &[String],
    removed: &[String],
) -> Result<Vec<(String, String, Per)>, Failure> {
    let mut fields = Vec::new();
    for (args, per) in [(every_time, Per::Series), (this_time, Per::Occurrence)] {
        for arg in args {
            let Some((name, value)) = arg.split_once('=') else {
                return usage(format!("invalid field {arg:?}; expected NAME=VALUE"));
            };
            fields.push((name.to_string(), value.to_string(), per));
        }
    }
    let names: Vec<&String> = removed
        .iter()
        .chain(fields.iter().map(|(name, ..)| name))
        .collect();
    for (i, name) in names.iter().enumerate() {
        if names[..i].iter().any(|n| same_name(n, name)) {
            return usage(format!("field {:?} is named twice", name.trim()));
        }
    }
    Ok(fields)
}

/// The names in order, each tag once.
fn each_tag_once<'a>(names: impl Iterator<Item = Cow<'a, str>>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for name in names {
        if !out.iter().any(|o| same_tag(o, &name)) {
            out.push(name.to_string());
        }
    }
    out
}

/// The tag changes of one command, removals first. A name means the same whatever the task
/// holds, so that a repeated command never takes another tag.
fn tag_changes(add: &[String], remove: &[String]) -> Result<Vec<Change>, Failure> {
    let added = each_tag_once(add.iter().map(|n| typed_name(n)));
    let removed = each_tag_once(remove.iter().map(|n| typed_name(n)));
    if let Some(name) = added
        .iter()
        .find(|a| removed.iter().any(|r| same_tag(a, r)))
    {
        return usage(format!("tag {name:?} is named twice"));
    }
    let removals = removed.into_iter().map(|name| Change::RemoveTag { name });
    let additions = added.into_iter().map(|name| Change::AddTag { name });
    Ok(removals.chain(additions).collect())
}

/// Whether the daemon will refuse one of `changes` for naming no occurrence, as far as the
/// snapshot tells. When unsure, no: the daemon has the last word.
fn needs_occurrence(task: &Task, changes: &[Change]) -> bool {
    if task.occurrence.is_none() {
        return false;
    }
    changes.iter().any(|change| {
        // The kind the field gets; none for a removal.
        let (name, result) = match change {
            Change::SetField {
                name,
                per: Some(per),
                ..
            } => (name, Some(*per)),
            Change::RemoveField { name, .. } => (name, None),
            _ => return false,
        };
        if check_name(name).is_err() {
            return false;
        }
        let mut found = task.fields.iter().filter(|f| same_name(&f.name, name));
        let (field, None) = (found.next(), found.next()) else {
            return false;
        };
        // An unclear field cannot be removed by name at all.
        if result.is_none() && field.is_some_and(|f| f.unclear.is_some()) {
            return false;
        }
        tied_to_occurrence(field.map(|f| f.per), result)
    })
}

/// Builds the requested field edits; the daemon validates date and repeat anchors.
fn edit_changes(a: &EditArgs, cfg: &Config, today: NaiveDate) -> Result<Vec<Change>, Failure> {
    let mut changes = Vec::new();
    if let Some(t) = &a.title {
        changes.push(Change::Summary(t.clone()));
    }
    if let Some(n) = &a.notes {
        changes.push(Change::Description(Some(n.clone())));
    } else if a.clear_notes {
        changes.push(Change::Description(None));
    }
    if let Some(d) = &a.due {
        let due = parse_due(d)?;
        changes.push(if a.only_this {
            Change::DueOnce(due)
        } else {
            Change::Due(Some(due))
        });
    } else if a.clear_due {
        changes.push(Change::Due(None));
    }
    if let Some(d) = &a.start {
        changes.push(Change::Start(Some(parse_start(d)?)));
    } else if a.clear_start {
        changes.push(Change::Start(None));
    }
    if let Some(n) = a.every {
        changes.push(Change::RepeatInterval(n));
    }
    if let Some(text) = &a.repeat {
        let spec = parse_repeat(text, today, cfg)?;
        changes.push(Change::Repeat(Some(spec)));
    } else if a.no_repeat {
        changes.push(Change::Repeat(None));
    }
    if let Some(text) = &a.alert {
        let offset = twydo_core::alertinput::parse(text).or_else(usage)?;
        changes.push(Change::Alert(offset));
    } else if a.no_alert {
        changes.push(Change::Alert(None));
    }
    let fields = parse_fields(&a.every_time, &a.this_time, &a.remove_field)?;
    if a.occurrence.is_some() && fields.is_empty() && a.remove_field.is_empty() {
        return usage("--occurrence goes with --this-time, --every-time or --remove-field");
    }
    // Never filled in from the task as it is now: the script may have seen an earlier one.
    let occurrence = a.occurrence.clone().filter(|s| !s.is_empty());
    // Removals go first, so they make room under the field limit.
    changes.extend(a.remove_field.iter().map(|name| Change::RemoveField {
        name: name.clone(),
        occurrence: occurrence.clone(),
    }));
    changes.extend(
        fields
            .into_iter()
            .map(|(name, value, per)| Change::SetField {
                name,
                value: Some(value),
                per: Some(per),
                occurrence: occurrence.clone(),
            }),
    );
    changes.extend(tag_changes(&a.tag, &a.remove_tag)?);
    if changes.is_empty() {
        return usage("nothing to change; pass at least one option");
    }
    Ok(changes)
}

/// Refuses when the task `uid` has open subtasks, naming the flag to `pass`.
fn no_open_subtasks(
    snap: &twydo_core::views::Snapshot,
    uid: &str,
    pass: &str,
) -> Result<(), Failure> {
    let Some(i) = snap.find(uid) else {
        return Ok(());
    };
    // The new format names its subtasks, counted from the files' own links.
    let (open, word) = match snap.family(i) {
        Some(f) => (f.open_subtasks as usize, "subtask"),
        None => (snap.open_items(i), "item"),
    };
    if open == 0 {
        return Ok(());
    }
    Err(Failure::Blocked(format!(
        "\"{}\" has {open} open {word}{}; pass {pass}",
        snap.tasks[i].summary,
        if open == 1 { "" } else { "s" }
    )))
}

fn report(f: Failure) -> i32 {
    match f {
        Failure::Blocked(m) => {
            eprintln!("tdo: {m}");
            EXIT_BLOCKED
        }
        Failure::Error(m) => {
            eprintln!("tdo: {m}");
            EXIT_ERROR
        }
    }
}

/// Run an `op` subcommand; returns the process exit code.
pub fn run(target: &Target, cmd: OpCommand) -> i32 {
    match run_inner(target, cmd) {
        Ok(()) => 0,
        Err(f) => report(f),
    }
}

const CLIENT: &str = "tdo-op";

/// A request id: `op-` marks it as a CLI write, so other CLI runs print its refusal.
fn request_id(c: &Client) -> String {
    format!("op-{}", c.next_request_id())
}

fn rpc<P: serde::Serialize, R: serde::de::DeserializeOwned>(
    c: &Client,
    method: &str,
    params: P,
) -> Result<R, Failure> {
    Ok(c.caller().call_timeout(method, params, CLI_TIMEOUT)?)
}

/// A changing call: resent with the same params (and so the same request id) until answered
/// or the window ends, when the outcome is reported as unknown (never "try again").
fn change<P: serde::Serialize, R: serde::de::DeserializeOwned>(
    target: &Target,
    c: &mut Client,
    method: &str,
    request_id: &str,
    unknown: client::Unknown,
    params: impl Fn(&str) -> P,
) -> Result<R, Failure> {
    match client::call_changing(target, CLIENT, c, method, params, client::reconnect_for()) {
        Ok(r) => Ok(r),
        Err(client::ChangeError::Failed(e)) => Err(e.into()),
        Err(client::ChangeError::NoAnswer) => Err(Failure::Error(client::no_answer_message(
            unknown, request_id,
        ))),
    }
}

/// `tdo op status`: asks `op.get`, then `job.get`, about a request id and prints one line.
/// Exit 0 when the daemon knows the request, 1 when it does not.
fn status(c: &Client, request_id: &str) -> Result<(), Failure> {
    let ask =
        |method: &str, params: serde_json::Value| -> Result<Option<serde_json::Value>, Failure> {
            match client::call_ready::<_, serde_json::Value>(
                &c.caller(),
                method,
                &params,
                CLI_TIMEOUT,
                STARTUP_WAIT,
            ) {
                Ok(v) => Ok(Some(v)),
                Err(ClientError::Rpc(e))
                    if e.data.as_ref().map(|d| d.kind) == Some(RpcKind::NotFound) =>
                {
                    Ok(None)
                }
                Err(e) => Err(e.into()),
            }
        };
    if let Some(v) = ask("op.get", serde_json::json!({ "request_id": request_id }))? {
        let state: OpState = serde_json::from_value(v)
            .map_err(|e| Failure::Error(format!("unreadable reply from the daemon: {e}")))?;
        println!("{}", op_state_line(&state));
        return Ok(());
    }
    if let Some(v) = ask("job.get", serde_json::json!({ "request_id": request_id }))? {
        let job: JobView = serde_json::from_value(v)
            .map_err(|e| Failure::Error(format!("unreadable reply from the daemon: {e}")))?;
        println!("{}", job_state_line(&job.state));
        return Ok(());
    }
    Err(Failure::Blocked(format!(
        "no record of request {request_id}: only task writes and syncs are looked up; it may not have reached the daemon, or may still be applied"
    )))
}

fn op_state_line(s: &OpState) -> String {
    match s {
        OpState::Pending => "pending".into(),
        OpState::Applied { op_id } => format!("applied {op_id}"),
        OpState::Refused { message, .. } => format!("refused: {message}"),
        OpState::Cancelled => "cancelled".into(),
        OpState::Satisfied { op_id } => format!("satisfied {op_id}"),
        OpState::Unknown => "unknown state (a newer daemon)".into(),
    }
}

fn job_state_line(s: &JobState) -> String {
    match s {
        JobState::Queued => "queued".into(),
        JobState::Running => "running".into(),
        JobState::Finished { .. } => "finished".into(),
        JobState::Failed { message, .. } => format!("failed: {message}"),
        JobState::Interrupted => "interrupted".into(),
        JobState::Unknown => "unknown state (a newer daemon)".into(),
    }
}

/// `snapshot.get`, retried while the daemon is still starting (it answers hello first).
fn snapshot(c: &Client) -> Result<WireSnapshot, Failure> {
    Ok(client::call_ready(
        &c.caller(),
        "snapshot.get",
        &serde_json::json!({}),
        CLI_TIMEOUT,
        STARTUP_WAIT,
    )?)
}

fn run_inner(target: &Target, cmd: OpCommand) -> Result<(), Failure> {
    let (mut client, hello) = client::connect(target, CLIENT, None)?;
    if let OpCommand::Status { request_id } = &cmd {
        return status(&client, request_id);
    }
    let wire = snapshot(&client)?;
    let based_on = BasedOn {
        epoch: hello.epoch.clone(),
        revision: wire.revision,
    };
    let snap = from_wire(wire);
    if let OpCommand::Check { uid } = &cmd {
        let i = snap
            .find(uid)
            .ok_or_else(|| Failure::Blocked(format!("no task {uid}")))?;
        match &snap.tasks[i].blocked {
            Some(reason) => println!("read-only: {reason}"),
            None => println!("writable"),
        }
        return Ok(());
    }
    let cfg = &snap.config;
    print_refusals(&client)?;
    let now = Utc::now();
    let today = now.with_timezone(&cfg.tz()).date_naive();

    let wait;
    let op = match cmd {
        OpCommand::Add {
            list,
            title,
            notes,
            due,
            start,
            parent,
            repeat,
            this_time,
            every_time,
            tag,
            wait: w,
        } => {
            wait = w;
            let due = due.as_deref().map(parse_due).transpose()?;
            let repeat = repeat
                .as_deref()
                .map(|t| parse_repeat(t, today, cfg))
                .transpose()?;
            Op::Create(NewTask {
                description: notes,
                due,
                start: start.as_deref().map(parse_start).transpose()?,
                parent,
                repeat,
                fields: parse_fields(&every_time, &this_time, &[])?
                    .into_iter()
                    .map(|(name, value, per)| NewField {
                        name,
                        value,
                        per: Some(per),
                    })
                    .collect(),
                tags: each_tag_once(tag.iter().map(|n| typed_name(n))),
                ..NewTask::plain(&list, &title)
            })
        }
        OpCommand::Edit(a) => {
            wait = a.wait;
            let task = snap.find(&a.uid).map(|i| &snap.tasks[i]);
            let changes = edit_changes(&a, cfg, today)?;
            if let Some(t) = task
                && !has_effect(&t.tags, &changes)
            {
                println!("no changes");
                return Ok(());
            }
            if a.occurrence.is_none()
                && let Some(t) = task
                && needs_occurrence(t, &changes)
            {
                return Err(Failure::Blocked(
                    "this task has repeated; pass --occurrence with the \"occurrence\" from \
                     tdo export-json"
                        .into(),
                ));
            }
            Op::Edit {
                changes,
                uid: a.uid,
            }
        }
        OpCommand::Complete {
            uid,
            cancel_rest: true,
            wait: w,
            ..
        } => {
            wait = w;
            Op::CompleteCancelRest { uid }
        }
        OpCommand::Complete {
            uid, all, wait: w, ..
        } => {
            wait = w;
            if !all {
                no_open_subtasks(&snap, &uid, "--all to complete them too")?;
            }
            Op::Complete { uid }
        }
        OpCommand::Cancel { uid, all, wait: w } => {
            wait = w;
            if !all {
                no_open_subtasks(&snap, &uid, "--all to cancel them too")?;
            }
            Op::Cancel { uid }
        }
        OpCommand::Reopen { uid, wait: w } => {
            wait = w;
            Op::Reopen { uid }
        }
        OpCommand::Clone { uid, wait: w } => {
            wait = w;
            Op::Clone { uid }
        }
        OpCommand::Delete { uid, all, wait: w } => {
            wait = w;
            if !all
                && let Some(i) = snap.find(&uid)
                && let Some(f) = snap.family(i)
                && f.open_subtasks > 0
            {
                let open = f.open_subtasks;
                return Err(Failure::Blocked(format!(
                    "\"{}\" has {open} open subtask{}; pass --all to delete them too",
                    snap.tasks[i].summary,
                    if open == 1 { "" } else { "s" }
                )));
            }
            Op::Delete { uid }
        }
        OpCommand::Move { uid, to, wait: w } => {
            wait = w;
            Op::Move { uid, to }
        }
        OpCommand::Reparent {
            uid,
            list,
            parent,
            wait: w,
        } => {
            wait = w;
            Op::Reparent {
                uid,
                collection: list,
                parent,
            }
        }
        OpCommand::Undo { op_id, wait } => {
            let rid = request_id(&client);
            let r: WriteResult = change(
                target,
                &mut client,
                "journal.revert",
                &rid,
                client::Unknown::Change,
                |session| JournalRevertParams {
                    session: session.to_string(),
                    request_id: rid.clone(),
                    op_id: op_id.clone(),
                },
            )?;
            return finish(target, client, r, wait);
        }
        OpCommand::Abandon { op_id } => {
            let rid = request_id(&client);
            let _: AbandonResult = change(
                target,
                &mut client,
                "journal.abandon",
                &rid,
                client::Unknown::Abandon { op_id: &op_id },
                |_| JournalAbandonParams {
                    request_id: rid.clone(),
                    op_id: op_id.clone(),
                },
            )?;
            println!("abandoned {op_id}");
            return Ok(());
        }
        OpCommand::Recover => {
            let r: RecoverResult = rpc(&client, "journal.recover", serde_json::json!({}))?;
            println!("resumed: {}", r.resumed.len());
            println!("stuck: {}", r.stuck.len());
            for s in &r.stuck {
                println!("  {}: {}", s.id, s.reason);
            }
            return Ok(());
        }
        OpCommand::Journal => {
            let entries: Vec<JournalEntryView> =
                rpc(&client, "journal.list", serde_json::json!({}))?;
            for e in entries {
                println!(
                    "{}  {}  {}  {}  {}  {}",
                    e.id,
                    e.created.to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
                    e.kind,
                    serde_json::to_value(e.stage)
                        .ok()
                        .and_then(|v| v.as_str().map(str::to_string))
                        .unwrap_or_default(),
                    e.uids.join(","),
                    match e.synced {
                        Some(t) => format!(
                            "synced {}",
                            t.to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
                        ),
                        None => "pending".to_string(),
                    }
                );
            }
            return Ok(());
        }
        OpCommand::Check { .. } => unreachable!("handled before planning"),
        OpCommand::Status { .. } => unreachable!("handled before the snapshot"),
    };
    let rid = request_id(&client);
    let r: WriteResult = change(
        target,
        &mut client,
        "op.submit",
        &rid,
        client::Unknown::Change,
        |session| SubmitParams {
            session: session.to_string(),
            request_id: rid.clone(),
            based_on: based_on.clone(),
            op: op.clone(),
        },
    )?;
    finish(target, client, r, wait)
}

/// Prints the refusals of queued writes no screen has shown yet (those of earlier CLI runs,
/// or without a session) once, and acknowledges them.
pub(super) fn print_refusals(c: &Client) -> Result<(), ClientError> {
    let status: StatusView =
        c.caller()
            .call_timeout("status.get", serde_json::json!({}), CLI_TIMEOUT)?;
    let mut ids = Vec::new();
    for r in status.refusals {
        let ours = r.session.is_none()
            || r.request_id
                .as_deref()
                .is_some_and(|id| id.starts_with("op-"));
        if ours {
            eprintln!("tdo: {}", r.message);
            ids.push(r.id);
        }
    }
    if !ids.is_empty() {
        let _: serde_json::Value = c.caller().call_timeout(
            "refusals.ack",
            AckParams {
                request_id: request_id(c),
                ids,
            },
            CLI_TIMEOUT,
        )?;
    }
    Ok(())
}

/// Reports what a submit did. Applied: the journal entry id. Queued: `queued (a sync is
/// running): <queue id>` at once, or with `--wait` the outcome once the item is applied or
/// refused.
fn finish(target: &Target, client: Client, r: WriteResult, wait: bool) -> Result<(), Failure> {
    // What was written differently from what was asked goes to stderr; stdout keeps the id.
    for notice in &r.notices {
        eprintln!("tdo: {notice}");
    }
    match r.outcome {
        WriteOutcome::Queued => {
            if !wait {
                println!("queued (a sync is running): {}", r.op_id);
                return Ok(());
            }
            let id = wait_for(target, client, &r.op_id)?;
            println!("{id}");
        }
        _ => println!("{}", r.op_id),
    }
    Ok(())
}

/// What `op.get` or `op.finished` says about a queued write.
enum Verdict {
    Pending,
    Done(String),
    Failed(Failure),
}

fn verdict(c: &Client, queue_id: &str, state: OpState) -> Verdict {
    match state {
        OpState::Applied { op_id } | OpState::Satisfied { op_id } => Verdict::Done(op_id),
        OpState::Refused { kind, message } => {
            // Shown here, so nothing repeats it later.
            let _: Result<serde_json::Value, _> = rpc(
                c,
                "refusals.ack",
                AckParams {
                    request_id: request_id(c),
                    ids: vec![queue_id.to_string()],
                },
            );
            Verdict::Failed(match kind {
                RpcKind::Blocked | RpcKind::Stale | RpcKind::Stuck => Failure::Blocked(message),
                _ => Failure::Error(message),
            })
        }
        OpState::Cancelled => Verdict::Failed(Failure::Blocked(format!(
            "queued write {queue_id} was cancelled before it was applied"
        ))),
        OpState::Pending | OpState::Unknown => Verdict::Pending,
    }
}

/// Waits for the queued write `id` to be applied or refused, by `op.finished` events, asking
/// `op.get` every 5 s and after `missed` or a reconnect. Returns the journal entry id.
fn wait_for(target: &Target, client: Client, id: &str) -> Result<String, Failure> {
    eprintln!("waiting for the sync to finish (queued {id})");
    let mut client = client;
    let mut subscribed =
        rpc::<_, SubscribeResult>(&client, "events.subscribe", serde_json::json!({})).is_ok();
    let mut gone_since: Option<Instant> = None;
    let mut check_now = true;
    loop {
        if check_now {
            check_now = false;
            let got: Result<OpState, ClientError> = client.caller().call_timeout(
                "op.get",
                OpGetParams {
                    op_id: Some(id.to_string()),
                    request_id: None,
                },
                CLI_TIMEOUT,
            );
            match got {
                Ok(state) => {
                    gone_since = None;
                    match verdict(&client, id, state) {
                        Verdict::Done(op) => return Ok(op),
                        Verdict::Failed(f) => return Err(f),
                        Verdict::Pending => {}
                    }
                }
                Err(ClientError::Rpc(e))
                    if matches!(e.data.as_ref().map(|d| d.kind), Some(RpcKind::Unavailable)) =>
                {
                    // Connected, but the daemon is not ready (or is shutting down): ask
                    // again shortly, for as long as it keeps saying so.
                    let since = *gone_since.get_or_insert_with(Instant::now);
                    if since.elapsed() > RECONNECT_FOR {
                        return Err(Failure::Error(
                            "daemon not running: it did not come back".into(),
                        ));
                    }
                    std::thread::sleep(Duration::from_millis(200));
                    check_now = true;
                    continue;
                }
                Err(ClientError::Rpc(e)) => return Err(ClientError::Rpc(e).into()),
                Err(_) => {
                    // The daemon went away (or is starting): connect again, which starts it
                    // when nobody has. The session is gone; `op.get` needs none.
                    let since = *gone_since.get_or_insert_with(Instant::now);
                    if since.elapsed() > RECONNECT_FOR {
                        return Err(Failure::Error(
                            "daemon not running: it did not come back".into(),
                        ));
                    }
                    match client::connect(target, CLIENT, None) {
                        Ok((c, _)) => {
                            client = c;
                            subscribed = rpc::<_, SubscribeResult>(
                                &client,
                                "events.subscribe",
                                serde_json::json!({}),
                            )
                            .is_ok();
                        }
                        Err(_) => std::thread::sleep(Duration::from_millis(500)),
                    }
                    check_now = true;
                    continue;
                }
            }
            if !subscribed {
                std::thread::sleep(Duration::from_millis(500));
                check_now = true;
                continue;
            }
        }
        match client.notifications().recv_timeout(WAIT_POLL) {
            Ok(Notification::Event(env)) => {
                if let Event::OpFinished { op_id, state, .. } = env.event
                    && op_id == id
                {
                    match verdict(&client, id, state) {
                        Verdict::Done(op) => return Ok(op),
                        Verdict::Failed(f) => return Err(f),
                        Verdict::Pending => check_now = true,
                    }
                }
            }
            Ok(Notification::Missed(_)) => check_now = true,
            Ok(Notification::Heartbeat(_)) => {}
            Err(_) => check_now = true,
        }
    }
}
