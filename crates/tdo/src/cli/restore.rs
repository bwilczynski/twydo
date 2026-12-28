//! `tdo backup restore`: shows what a restore would do, asks, and waits for the daemon's job
//! (task backups design, section 8.4).

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use chrono::{DateTime, Utc};
use chrono_tz::Tz;
use clap::Args;
use twydo_core::backup::restore::{Asked, Item, Preview, Selection, State};
use twydo_daemon::protocol::backup::{RestoreParams, RestorePreviewParams};
use twydo_daemon::protocol::jobs::{JobResult, JobStarted, JobState};
use twydo_daemon::protocol::methods::SubscribeResult;

use super::backup::{as_json, ask, empty, fail, tz};
use super::config::prompt::{Prompter, TerminalPrompter};
use super::query::print;
use super::sync::{await_job, change, client_error, connect};
use crate::backups::{Hints, cautions, count, groups, outdated, unusable, when};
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
    /// Copy the tasks into this list (id or name) under new ids, for a list that is gone or an
    /// account that is new. A task that still exists is copied only with --task
    #[arg(long, value_name = "LIST", conflicts_with = "all", add = super::completions::lists())]
    to: Option<String>,
    /// Read this backup folder instead, as the daemon sees it. Nothing is written to it
    #[arg(long, value_name = "FOLDER")]
    from: Option<PathBuf>,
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
        to: args.to,
    };
    // The daemon has another working directory.
    let from = match args.from {
        Some(dir) => Some(std::path::absolute(dir).map_err(fail)?),
        None => None,
    };
    let p = RestorePreviewParams {
        id: args.id,
        selection: selection.clone(),
        from: from.clone(),
    };
    let preview: Preview = ask(target, "backup.preview", p)?;
    // An older daemon ignores what it does not know and would do something else.
    let asked = Asked {
        to: selection.to.clone(),
        from: from.clone(),
    };
    if asked != Asked::default() && preview.asked.as_ref() != Some(&asked) {
        return Err(fail(
            "nothing was restored: the daemon is older than this tdo and ignores --to or --from; \
             restart it with tdo daemon stop",
        ));
    }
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
    let result = carry_out(target, &preview, selection, from)?;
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

fn carry_out(
    target: &Target,
    p: &Preview,
    selection: Selection,
    from: Option<PathBuf>,
) -> Result<JobResult, i32> {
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
        from,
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

fn preview_text(p: &Preview, sel: &Selection, verbose: bool, now: DateTime<Utc>, tz: Tz) -> String {
    let list = match &sel.list {
        Some(l) => format!(", list {}", flatten(l)),
        None => String::new(),
    };
    let hints = Hints {
        changed: "--changed puts the old version back".into(),
        moved_on: "--changed with --rewind or --task puts the old version back".into(),
        damaged: "--replace-damaged puts the old version back".into(),
        maybe_moved: "--task restores one anyway".into(),
        still_here: "--task copies one anyway".into(),
    };
    let into = match &p.to {
        // By its id: another list may have the same name.
        Some(d) if sel.to.as_ref() != Some(&d.name) => {
            format!(", into {} ({})", flatten(&d.name), flatten(&d.id))
        }
        Some(d) => format!(", into {}", flatten(&d.name)),
        None => String::new(),
    };
    let folder = p.store.as_ref().map(|f| {
        let path = f.path.display().to_string();
        let own = if f.own { ", your own backups" } else { "" };
        format!(" in {}{own}", flatten(&path))
    });
    let mut out = vec![
        format!("From {}{list}{into}:", when(p.created, now, tz)),
        format!("  backup {}{}", p.backup, folder.unwrap_or_default()),
    ];
    let mut lists: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    for i in &p.items {
        lists.entry(&i.list).or_default().insert(list_of(i));
    }
    let several = p.to.is_some() && lists.values().map(BTreeSet::len).sum::<usize>() > 1;
    // With its id where another one has the same name.
    let named = |i: &Item| match lists[i.list.as_str()].len() {
        _ if !several => None,
        1 => Some(flatten(&i.list).to_string()),
        _ => Some(format!("{}, {}", flatten(&i.list), flatten(list_of(i)))),
    };
    for (what, words, items) in groups(&p.items, sel, &hints) {
        out.push(format!("  {what:<12} {words}"));
        // What stays as it is needs no names, unless asked for.
        let unchanged = items[0].state == State::Same;
        // Neither what is not restored nor an old version beside a newer one goes unsaid.
        let always = items[0].state == State::Blocked || outdated(items[0]);
        let shown = match verbose || always {
            true => items.len(),
            false if unchanged => 0,
            false => SHOWN,
        };
        for i in items.iter().take(shown) {
            out.push(format!("                 {}", item_line(i, named(i))));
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
    out.extend(unusable(p).into_iter().map(|l| format!("  {l}")));
    out.extend(cautions(p));
    out.join("\n")
}

/// The id of the list a task has in the backup.
fn list_of(i: &Item) -> &str {
    i.path.split('/').next().unwrap_or_default()
}

/// A task's title, its list if that needs saying, and what is wrong with it.
fn item_line(i: &Item, list: Option<String>) -> String {
    let mut out = flatten(&i.title).to_string();
    if let Some(list) = list {
        out.push_str(&format!(" ({list})"));
    }
    if let Some(why) = &i.why {
        out.push_str(&format!(": {}", flatten(why)));
    }
    if i.state == State::Blocked {
        out.push_str(&format!(" [{}]", flatten(&i.path)));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use twydo_core::backup::restore::Item;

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
            copy: None,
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
            histories: Vec::new(),
            to: None,
            store: None,
            asked: None,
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
