//! `tdo backup restore`: shows what a restore would do, asks, and waits for the daemon's job
//! (task backups design, section 8.4).

use std::collections::BTreeMap;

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
    /// Also put back the old version of tasks that changed since
    #[arg(long)]
    changed: bool,
    /// With --changed: also of tasks completed, reopened or repeated since
    #[arg(long, requires = "changed")]
    rewind: bool,
    /// Also replace files that cannot be read now, and tasks that can no longer be edited
    #[arg(long)]
    replace_damaged: bool,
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
    /// The task with this UID, and what is missing of its family; can be repeated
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
        changed: args.changed,
        rewind: args.rewind,
        replace_damaged: args.replace_damaged,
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

/// The groups in the order they are shown, with what is said of each.
fn groups<'a>(items: &'a [Item], sel: &Selection) -> Vec<(&'static str, String, Vec<&'a Item>)> {
    let since = |n: usize| format!("{n} changed since");
    let moved_on = |n: usize| format!("{n} completed, reopened or repeated since");
    let locked = |n: usize| format!("{n} that Twydo can no longer edit");
    let broken = |n: usize| format!("{n} whose file cannot be read now");
    let mut out = Vec::new();
    let mut add = |what, items: Vec<&'a Item>, say: &dyn Fn(usize) -> String| {
        if !items.is_empty() {
            out.push((what, say(items.len()), items));
        }
    };
    let of = |s: State, restore: bool, added: bool| {
        let it = items.iter();
        it.filter(|i| i.state == s && i.restore == restore && (!i.restore || i.added == added))
            .collect::<Vec<_>>()
    };
    add("restore", of(State::Missing, true, false), &|n| {
        count(n, "missing task")
    });
    add("restore", of(State::MaybeMoved, true, false), &|n| {
        format!("{n} maybe moved to another list, so you may get a second copy")
    });
    add("put back", of(State::Changed, true, false), &since);
    add("put back", of(State::MovedOn, true, false), &moved_on);
    add("replace", of(State::ReadOnly, true, false), &locked);
    add("replace", of(State::Unidentified, true, false), &broken);
    let added = items.iter().filter(|i| i.restore && i.added).collect();
    add("restore", added, &|n| {
        format!("{n} more of the same families")
    });
    // What stays, and which option would change that.
    let how = |text: String, off: bool, option: &str| match off {
        true => format!("{text} ({option} back)"),
        false => text,
    };
    let left = |s| of(s, false, false);
    let damaged = "--replace-damaged puts the old version";
    add("leave alone", left(State::Changed), &|n| {
        how(since(n), !sel.changed, "--changed puts the old version")
    });
    add("leave alone", left(State::MovedOn), &|n| {
        let option = "--changed with --rewind or --task puts the old version";
        how(moved_on(n), true, option)
    });
    add("leave alone", left(State::ReadOnly), &|n| {
        how(locked(n), !sel.replace_damaged, damaged)
    });
    add("leave alone", left(State::Unidentified), &|n| {
        how(broken(n), !sel.replace_damaged, damaged)
    });
    add("leave alone", left(State::Elsewhere), &|n| {
        format!("{n} in another place")
    });
    add("leave alone", left(State::MaybeMoved), &|n| {
        format!("{n} maybe moved to another list (--task restores one anyway)")
    });
    add("leave alone", left(State::Same), &|n| {
        format!("{n} unchanged")
    });
    add("blocked", left(State::Blocked), &|n| count(n, "task"));
    out
}

fn preview_text(p: &Preview, sel: &Selection, verbose: bool, now: DateTime<Utc>, tz: Tz) -> String {
    let list = match &sel.list {
        Some(l) => format!(", list {}", flatten(l)),
        None => String::new(),
    };
    let mut out = vec![format!("From {}{list}:", when(p.created, now, tz))];
    for (what, words, items) in groups(&p.items, sel) {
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
            // What is wrong may be there on purpose, so none of it is replaced unsaid.
            let mut reasons: BTreeMap<&str, usize> = BTreeMap::new();
            for i in items[shown..].iter().filter(|_| what == "replace") {
                *reasons.entry(i.why.as_deref().unwrap_or("?")).or_default() += 1;
            }
            for (why, n) in reasons {
                out.push(format!("                   {n} with: {}", flatten(why)));
            }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_reason_for_a_replacement_shows_even_when_the_task_does_not() {
        let item = |n: usize, why: &str| Item {
            state: State::ReadOnly,
            uid: format!("u{n}"),
            title: format!("Task {n}"),
            list: "Home".into(),
            path: format!("home/u{n}.ics"),
            restore: true,
            added: false,
            why: Some(why.into()),
            fields: Vec::new(),
        };
        let mut items: Vec<Item> = (0..13).map(|n| item(n, "two due dates")).collect();
        items.push(item(13, "status X is not supported"));
        let p = Preview {
            backup: "b".into(),
            created: Utc::now(),
            digest: String::new(),
            items,
            damaged: Vec::new(),
            unreadable: Vec::new(),
            reminders: 0,
            repeats: Vec::new(),
        };
        let shown = preview_text(&p, &Selection::default(), false, Utc::now(), Tz::UTC);
        assert!(shown.contains("4 more"), "{shown}");
        assert!(shown.contains("3 with: two due dates"), "{shown}");
        assert!(
            shown.contains("1 with: status X is not supported"),
            "{shown}"
        );
    }
}
