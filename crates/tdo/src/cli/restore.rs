//! `tdo backup restore`: shows what a restore would do, asks, and waits for the daemon's job
//! (task backups design, section 8.4).

use chrono::{DateTime, Utc};
use chrono_tz::Tz;
use clap::Args;
use twydo_core::backup::restore::{Item, Preview, Selection, State};
use twydo_daemon::protocol::backup::{RestoreParams, RestorePreviewParams};
use twydo_daemon::protocol::jobs::{JobResult, JobStarted, JobState};
use twydo_daemon::protocol::methods::SubscribeResult;

use super::backup::{as_json, ask, empty, fail, tz};
use super::config::prompt::{Prompter, TerminalPrompter};
use super::query::print;
use super::sync::{await_job, change, client_error, connect};
use crate::backups::{count, when};
use crate::client::{self, CLI_TIMEOUT, Target};
use crate::ui::flatten;

/// How many titles of a group are shown without `--verbose`.
const SHOWN: usize = 10;

#[derive(Args)]
pub struct RestoreArgs {
    /// A backup id, or latest
    id: String,
    #[command(flatten)]
    what: What,
    /// Show what would be restored and stop
    #[arg(long, conflicts_with = "yes")]
    dry_run: bool,
    /// Do not ask
    #[arg(long, short)]
    yes: bool,
    /// List every task
    #[arg(long, short)]
    verbose: bool,
    #[arg(long)]
    json: bool,
}

#[derive(Args)]
#[group(required = true, multiple = false)]
struct What {
    /// The task with this UID and its family; can be repeated
    #[arg(long, value_name = "UID")]
    task: Vec<String>,
    /// The missing tasks of this list (id or name)
    #[arg(long)]
    list: Option<String>,
    /// The missing tasks of all lists
    #[arg(long)]
    all: bool,
}

/// Exit codes: 0, 1 when a chosen task is blocked or the answer was no, 2 on an error.
pub fn run(target: &Target, args: RestoreArgs) -> Result<i32, i32> {
    let selection = Selection {
        tasks: args.what.task,
        list: args.what.list,
        all: args.what.all,
    };
    let p = RestorePreviewParams {
        id: args.id,
        selection: selection.clone(),
    };
    let preview: Preview = ask(target, "backup.preview", p)?;
    let blocked = preview.items.iter().any(|i| i.state == State::Blocked);
    let left_out =
        i32::from(blocked || !preview.damaged.is_empty() || !preview.unreadable.is_empty());
    let n = preview.items.iter().filter(|i| i.restore).count();
    let answer = |restored: Option<&JobResult>| {
        as_json(serde_json::json!({ "preview": preview, "result": restored }))
    };
    if !args.json {
        print(&preview_text(
            &preview,
            &selection,
            args.verbose,
            Utc::now(),
            tz(),
        ));
    }
    if n == 0 || args.dry_run {
        if args.json {
            answer(None)?;
        } else if n == 0 {
            println!("nothing to restore");
        }
        return Ok(left_out);
    }
    if !args.yes {
        let mut prompt = TerminalPrompter;
        if args.json || !prompt.interactive() {
            return Err(fail(
                "nothing was restored: add --yes, there is no terminal to ask on",
            ));
        }
        let question = format!("Restore {}?", count(n, "task"));
        if prompt.confirm(&question, false).map_err(fail)? != Some(true) {
            println!("nothing was restored");
            return Ok(1);
        }
    }
    let result = carry_out(target, &preview, selection)?;
    if args.json {
        answer(Some(&result))?;
        return Ok(left_out);
    }
    let JobResult::Restored { op_id, tasks, .. } = &result else {
        return Err(fail("the daemon gave an answer this tdo does not know"));
    };
    println!(
        "restored {}; to take it back: tdo op undo {op_id}",
        count(*tasks, "task")
    );
    Ok(left_out)
}

fn carry_out(target: &Target, p: &Preview, selection: Selection) -> Result<JobResult, i32> {
    let mut client = connect(target)?;
    let _: SubscribeResult = client
        .caller()
        .call_timeout("events.subscribe", empty(), CLI_TIMEOUT)
        .map_err(|e| client_error(&e))?;
    let rid = format!("restore-{}", client.next_request_id());
    let params = RestoreParams {
        request_id: rid.clone(),
        id: p.backup.clone(),
        selection,
        digest: p.digest.clone(),
    };
    let started: JobStarted = change(
        target,
        &mut client,
        "backup.restore",
        &rid,
        &params,
        client::Unknown::Change,
    )?;
    match await_job(target, client, &started.job_id)?.1 {
        JobState::Finished { result } => Ok(result),
        JobState::Failed { message, .. } => Err(fail(message)),
        _ => Err(fail(
            "the daemon stopped before it restored anything; run it again",
        )),
    }
}

/// What is done with some tasks, which, and how to say how many.
type Group<'a> = (&'static str, Vec<&'a Item>, fn(usize) -> String);

/// The groups in the order they are shown, with what is said of each.
fn groups(items: &[Item]) -> Vec<(&'static str, String, Vec<&Item>)> {
    let of = |f: &dyn Fn(&Item) -> bool| items.iter().filter(|i| f(i)).collect::<Vec<_>>();
    let left = |s: State| of(&|i| i.state == s && !i.restore);
    let words: [Group; 11] = [
        (
            "restore",
            of(&|i| i.restore && !i.added && i.state != State::MaybeMoved),
            |n| count(n, "missing task"),
        ),
        (
            "restore",
            of(&|i| i.restore && i.state == State::MaybeMoved),
            |n| format!("{n} maybe moved to another list, so you may get a second copy"),
        ),
        (
            "restore",
            of(&|i| i.restore && i.added && i.state != State::MaybeMoved),
            |n| format!("{n} more of the same families"),
        ),
        ("leave alone", left(State::Changed), |n| {
            format!("{n} changed since")
        }),
        ("leave alone", left(State::MovedOn), |n| {
            format!("{n} completed, reopened or repeated since")
        }),
        ("leave alone", left(State::ReadOnly), |n| {
            format!("{n} that Twydo can no longer edit")
        }),
        ("leave alone", left(State::Unidentified), |n| {
            format!("{n} whose file cannot be read now")
        }),
        ("leave alone", left(State::Elsewhere), |n| {
            format!("{n} in another place")
        }),
        ("leave alone", left(State::MaybeMoved), |n| {
            format!("{n} maybe moved to another list (--task restores one anyway)")
        }),
        ("leave alone", left(State::Same), |n| {
            format!("{n} unchanged")
        }),
        ("blocked", left(State::Blocked), |n| count(n, "task")),
    ];
    words
        .into_iter()
        .filter(|(_, items, _)| !items.is_empty())
        .map(|(what, items, say)| (what, say(items.len()), items))
        .collect()
}

fn preview_text(p: &Preview, sel: &Selection, verbose: bool, now: DateTime<Utc>, tz: Tz) -> String {
    let list = match &sel.list {
        Some(l) => format!(", list {}", flatten(l)),
        None => String::new(),
    };
    let mut out = vec![format!("From {}{list}:", when(p.created, now, tz))];
    for (what, words, items) in groups(&p.items) {
        out.push(format!("  {what:<12} {words}"));
        // What stays as it is needs no names, unless asked for.
        let unchanged = items[0].state == State::Same;
        let shown = match verbose {
            true => items.len(),
            false if unchanged => 0,
            false => SHOWN,
        };
        for i in items.iter().take(shown) {
            let why = i.why.as_deref().map(|w| format!(": {}", flatten(w)));
            out.push(format!(
                "                 {}{}",
                flatten(&i.title),
                why.unwrap_or_default()
            ));
        }
        if items.len() > shown && shown > 0 {
            let more = items.len() - shown;
            out.push(format!(
                "                 … {more} more (--verbose lists all)"
            ));
        }
    }
    for d in &p.damaged {
        out.push(format!("  damaged in the backup: {}", flatten(d)));
    }
    for f in &p.unreadable {
        out.push(format!(
            "  not readable when it was backed up (tdo backup extract gives you the file): {}",
            flatten(f)
        ));
    }
    if !p.items.iter().any(|i| i.restore) {
        return out.join("\n");
    }
    let mut note = "These will sync to all your devices.".to_string();
    match p.reminders {
        0 => {}
        1 => note.push_str(" 1 has a reminder that can notify again."),
        n => note.push_str(&format!(" {n} have reminders that can notify again.")),
    }
    out.push(note);
    if !p.repeats.is_empty() {
        out.push(
            "Repeating, with copies completed since; completing one again makes a second copy:"
                .into(),
        );
        out.extend(p.repeats.iter().map(|t| format!("  {}", flatten(t))));
    }
    out.join("\n")
}
