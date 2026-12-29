//! Cancelling tasks (cancel design): what is written to a task and its family, what a repeating
//! one leaves behind, reopening, and the write that waits for a sync. Synthetic, dated 2027.

mod common;

use std::fs;

use chrono::{DateTime, TimeZone, Utc};
use common::own::OwnEnv;
use twydo_core::edit::describe::success_message;
use twydo_core::edit::{Change, Op, Placement};
use twydo_core::ical::value::IcalDateTime;
use twydo_core::model::Status;
use twydo_core::store::fsio::VdirLock;
use twydo_core::store::{DrainOutcome, WriteError};
use twydo_core::views::{DateGroup, Expansion, View, build_view};

fn now() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2027, 1, 12, 8, 0, 0).unwrap()
}

fn later(minutes: i64) -> DateTime<Utc> {
    now() + chrono::Duration::minutes(minutes)
}

const NOW: &str = "20270112T080000Z";

fn ics(uid: &str, body: &str) -> String {
    format!(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Synthetic//EN\r\nBEGIN:VTODO\r\nUID:{uid}\r\n\
         SUMMARY:{uid}\r\n{}END:VTODO\r\nEND:VCALENDAR\r\n",
        body.replace('\n', "\r\n")
    )
}

/// A subtask of `p`.
fn sub(uid: &str, order: u32, body: &str) -> String {
    ics(
        uid,
        &format!("RELATED-TO;RELTYPE=PARENT:p\nX-TWYDO-ORDER:{order}\n{body}"),
    )
}

const DONE: &str = "STATUS:COMPLETED\nCOMPLETED:20270102T090000Z\nPERCENT-COMPLETE:100\n";
const SKIPPED: &str = "STATUS:CANCELLED\nX-TWYDO-CANCELLED:20270103T090000Z\n";
const MONTHLY: &str = "DUE;VALUE=DATE:20270105\nRRULE:FREQ=MONTHLY;BYMONTHDAY=5\n";

/// Every file is `work/<uid>.ics`.
fn env(files: &[(&str, String)]) -> OwnEnv {
    let list: Vec<(&str, &str, &str)> = files.iter().map(|(s, t)| ("work", *s, &t[..])).collect();
    OwnEnv::from_files(&list)
}

/// `p` with one subtask of each state, an ended series and a copy among them.
fn family(parent: &str) -> OwnEnv {
    let ended = "DUE;VALUE=DATE:20270105\nRRULE:FREQ=DAILY;COUNT=1\n";
    env(&[
        ("p", ics("p", parent)),
        ("open", sub("open", 1, "")),
        ("done", sub("done", 2, DONE)),
        ("skipped", sub("skipped", 3, SKIPPED)),
        ("ended", sub("ended", 4, &format!("{DONE}{ended}"))),
        ("stopped", sub("stopped", 5, &format!("{SKIPPED}{ended}"))),
        (
            "copy",
            sub("copy", 6, &format!("{DONE}X-TWYDO-COPY-OF:open\n")),
        ),
    ])
}

fn cancel(uid: &str) -> Op {
    Op::Cancel { uid: uid.into() }
}

fn cancel_rest(uid: &str) -> Op {
    Op::CompleteCancelRest { uid: uid.into() }
}

fn complete(uid: &str) -> Op {
    Op::Complete { uid: uid.into() }
}

fn reopen(uid: &str) -> Op {
    Op::Reopen { uid: uid.into() }
}

fn file(env: &OwnEnv, uid: &str) -> String {
    env.file(&format!("work/{uid}.ics"))
}

fn line(text: &str, name: &str) -> Option<String> {
    text.lines()
        .find(|l| l.starts_with(&format!("{name}:")) || l.starts_with(&format!("{name};")))
        .map(|l| l.split_once(':').unwrap().1.to_string())
}

fn status(env: &OwnEnv, uid: &str) -> Status {
    env.task(uid).status
}

fn every_file(env: &OwnEnv) -> Vec<(String, String)> {
    let files = env.files().into_iter();
    files.map(|f| (f.clone(), env.file(&f))).collect()
}

/// The closed copies under the copy of `p`: what each is a copy of and its state, sorted.
fn round(env: &OwnEnv) -> Vec<(String, Status)> {
    let s = env.snap();
    let head = s
        .tasks
        .iter()
        .find(|t| t.copy_of.as_deref() == Some("p"))
        .expect("a copy of the parent");
    let mut out: Vec<(String, Status)> = s
        .tasks
        .iter()
        .filter(|t| t.parent.as_deref() == Some(&head.uid))
        .map(|t| (t.copy_of.clone().unwrap(), t.status))
        .collect();
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

use Status::{Cancelled, Completed, Open};

// ---- one task ----

#[test]
fn cancelling_and_reopening_change_the_state_lines_only() {
    let env = env(&[(
        "a",
        ics(
            "a",
            "X-OTHER;P=1:kept\nDUE;VALUE=DATE:20270120\nPERCENT-COMPLETE:40\n",
        ),
    )]);
    let mut store = env.store();
    store.apply(&env.snap(), &cancel("a"), now()).unwrap();
    let a = file(&env, "a");
    assert_eq!(line(&a, "STATUS").as_deref(), Some("CANCELLED"));
    assert_eq!(line(&a, "X-TWYDO-CANCELLED").as_deref(), Some(NOW));
    assert_eq!(line(&a, "PERCENT-COMPLETE").as_deref(), Some("40"));
    assert!(a.contains("X-OTHER;P=1:kept\r\n"), "{a}");
    assert!(a.contains("DUE;VALUE=DATE:20270120\r\n"), "{a}");
    store.apply(&env.snap(), &reopen("a"), later(1)).unwrap();
    let a = file(&env, "a");
    assert_eq!(status(&env, "a"), Open);
    assert_eq!(line(&a, "X-TWYDO-CANCELLED"), None);
}

#[test]
fn the_two_times_are_never_both_kept() {
    // Lines another program left behind.
    let odd = format!("COMPLETED:20270101T090000Z\nX-TWYDO-CANCELLED:{NOW}\nSTATUS:NEEDS-ACTION\n");
    for (op, kept, gone) in [
        (cancel("a"), "X-TWYDO-CANCELLED", "COMPLETED"),
        (complete("a"), "COMPLETED", "X-TWYDO-CANCELLED"),
    ] {
        let env = env(&[("a", ics("a", &odd))]);
        env.store().apply(&env.snap(), &op, later(1)).unwrap();
        let a = file(&env, "a");
        assert_eq!(line(&a, kept).as_deref(), Some("20270112T080100Z"), "{a}");
        assert_eq!(line(&a, gone), None, "{a}");
    }
}

#[test]
fn only_an_open_task_is_cancelled() {
    let env = env(&[("d", ics("d", DONE)), ("c", ics("c", SKIPPED))]);
    let before = every_file(&env);
    for uid in ["d", "c"] {
        let err = env
            .store()
            .apply(&env.snap(), &cancel(uid), now())
            .unwrap_err();
        assert_eq!(err.to_string(), "only an open task can be cancelled");
    }
    assert!(
        env.store()
            .apply(&env.snap(), &complete("c"), now())
            .is_err()
    );
    assert_eq!(every_file(&env), before);
}

#[test]
fn a_task_cancelled_elsewhere_keeps_its_time_when_it_is_edited_or_moved() {
    let at = |s: &str| IcalDateTime::Utc(DateTime::parse_from_rfc3339(s).unwrap().to_utc());
    for (body, want) in [
        (
            "COMPLETED:20261201T080000Z\nLAST-MODIFIED:20261205T080000Z\n",
            "2026-12-01T08:00:00Z",
        ),
        ("LAST-MODIFIED:20261205T080000Z\n", "2026-12-05T08:00:00Z"),
        (
            "X-TWYDO-CANCELLED:soon\nLAST-MODIFIED:20261205T080000Z\n",
            "2026-12-05T08:00:00Z",
        ),
        // Unknown until the first write.
        ("", "2027-01-12T08:00:00Z"),
    ] {
        let env = env(&[
            ("a", ics("a", &format!("STATUS:CANCELLED\n{body}"))),
            ("other", ics("other", "")),
        ]);
        fs::create_dir_all(env.vdir.join("home")).unwrap();
        assert_eq!(
            env.task("a").cancelled,
            (!body.is_empty()).then(|| at(want))
        );
        let mut store = env.store();
        let title = Op::Edit {
            uid: "a".into(),
            changes: vec![Change::Summary("new".into())],
        };
        store.apply(&env.snap(), &title, now()).unwrap();
        assert_eq!(env.task("a").cancelled, Some(at(want)), "{body}");
        let away = Op::Move {
            uid: "a".into(),
            to: "home".into(),
        };
        store.apply(&env.snap(), &away, later(5)).unwrap();
        let s = env.snap();
        let moved = s.tasks.iter().find(|t| t.collection == "home").unwrap();
        assert_eq!(moved.cancelled, Some(at(want)), "{body}");
    }
}

// ---- a family ----

#[test]
fn closing_a_parent_touches_its_open_subtasks_only() {
    for (op, parent, rest) in [
        (complete("p"), Completed, Completed),
        (cancel_rest("p"), Completed, Cancelled),
        (cancel("p"), Cancelled, Cancelled),
    ] {
        // Not repeating, and on the last occurrence of a series.
        for body in ["", "DUE;VALUE=DATE:20270105\nRRULE:FREQ=WEEKLY;COUNT=1\n"] {
            let env = family(body);
            let before = every_file(&env);
            let mut store = env.store();
            store.apply(&env.snap(), &op, now()).unwrap();
            assert_eq!(
                (status(&env, "p"), status(&env, "open")),
                (parent, rest),
                "{op:?}"
            );
            for (path, was) in &before {
                if !["work/p.ics", "work/open.ics"].contains(&path.as_str()) {
                    assert_eq!(&env.file(path), was, "{op:?}: {path}");
                }
            }
            assert_eq!(env.files().len(), before.len());
            store.undo_last(later(1)).unwrap();
            assert_eq!(every_file(&env), before, "one undo step");
            store.redo_last(later(2)).unwrap();
            assert_eq!(status(&env, "open"), rest);
        }
    }
}

#[test]
fn an_open_repeating_subtask_is_closed_with_its_parent() {
    let env = env(&[
        ("p", ics("p", "")),
        (
            "s",
            sub(
                "s",
                1,
                "DUE;VALUE=DATE:20270112\nRRULE:FREQ=DAILY;COUNT=3\n",
            ),
        ),
    ]);
    let mut store = env.store();
    store.apply(&env.snap(), &cancel("p"), now()).unwrap();
    let s = file(&env, "s");
    assert_eq!(status(&env, "s"), Cancelled);
    assert!(s.contains("RRULE:FREQ=DAILY;COUNT=3"), "{s}");
    store.apply(&env.snap(), &reopen("p"), later(1)).unwrap();
    assert_eq!(status(&env, "s"), Open);
}

#[test]
fn reopening_a_parent_reopens_what_was_closed_as_it_was() {
    for (body, reopened) in [(DONE, ["done", "ended"]), (SKIPPED, ["skipped", "stopped"])] {
        let env = family(body);
        let before = env.snap();
        env.store().apply(&before, &reopen("p"), now()).unwrap();
        for t in &before.tasks {
            let opened = t.uid == "p" || reopened.contains(&t.uid.as_str());
            let want = if opened { Open } else { t.status };
            assert_eq!(status(&env, &t.uid), want, "{}", t.uid);
        }
    }
}

#[test]
fn a_read_only_subtask_refuses_the_whole_operation() {
    let env = env(&[
        ("p", ics("p", "")),
        ("a", sub("a", 1, "")),
        (
            "b",
            sub("b", 2, "DUE;VALUE=DATE:20270105\nRRULE:FREQ=HOURLY\n"),
        ),
    ]);
    let before = every_file(&env);
    for op in [cancel("p"), cancel_rest("p")] {
        let err = env.store().apply(&env.snap(), &op, now()).unwrap_err();
        assert!(err.to_string().contains("\"b\" is read-only"), "{err}");
    }
    assert_eq!(every_file(&env), before);
}

#[test]
fn a_cancelled_step_keeps_its_place() {
    let env = env(&[
        ("p", ics("p", "")),
        ("a", sub("a", 1, "")),
        ("b", sub("b", 2, SKIPPED)),
        ("c", sub("c", 3, "")),
    ]);
    let up = Op::Reorder {
        uid: "c".into(),
        anchor: "a".into(),
        placement: Placement::Before,
    };
    env.store().apply(&env.snap(), &up, now()).unwrap();
    let ranks = ["c", "a", "b"].map(|u| env.task(u).order.unwrap());
    assert!(ranks.is_sorted_by(|a, b| a < b), "{ranks:?}");
}

// ---- repeating ----

#[test]
fn cancelling_a_repeating_task_skips_one_occurrence() {
    let body = "DUE;VALUE=DATE:20270112\nRRULE:FREQ=WEEKLY;COUNT=2\n\
                X-TWYDO-FIELD;X-NAME=Amount;X-PER=OCCURRENCE:10\n";
    let env = env(&[("a", ics("a", body))]);
    let mut store = env.store();
    let said = |env: &OwnEnv| said(env, &cancel("a"), now());
    assert_eq!(said(&env), "Skipped · \"a\" · Next Tue 19 Jan · u undo");
    store.apply(&env.snap(), &cancel("a"), now()).unwrap();
    let live = file(&env, "a");
    assert_eq!(status(&env, "a"), Open);
    assert_eq!(line(&live, "DUE").as_deref(), Some("20270119"));
    assert!(live.contains("COUNT=1"), "{live}");
    assert_eq!(line(&live, "X-TWYDO-FIELD").as_deref(), Some(""));
    let s = env.snap();
    let copy = s.tasks.iter().find(|t| t.copy_of.is_some()).unwrap();
    let text = env.file(&format!("work/{}.ics", copy.uid));
    assert_eq!(copy.status, Cancelled);
    assert_eq!(line(&text, "DUE").as_deref(), Some("20270112"));
    assert_eq!(line(&text, "X-TWYDO-CANCELLED").as_deref(), Some(NOW));
    assert_eq!(line(&text, "X-TWYDO-FIELD").as_deref(), Some("10"));
    assert_eq!(line(&text, "RRULE"), None);

    // The last one is cancelled where it is.
    assert_eq!(said(&env), "Cancelled · \"a\" · Series ended · u undo");
    store.apply(&env.snap(), &cancel("a"), later(1)).unwrap();
    assert_eq!(status(&env, "a"), Cancelled);
    assert!(file(&env, "a").contains("RRULE:"));
    assert_eq!(env.files().len(), 2);
}

#[test]
fn a_skip_counts_an_after_done_repeat_from_that_day() {
    let body =
        "DUE;VALUE=DATE:20270105\nRRULE:FREQ=DAILY;INTERVAL=3\nX-TWYDO-REPEAT-FROM:COMPLETION\n";
    let env = env(&[("a", ics("a", body))]);
    env.store().apply(&env.snap(), &cancel("a"), now()).unwrap();
    assert_eq!(line(&file(&env, "a"), "DUE").as_deref(), Some("20270115"));
}

#[test]
fn a_skipped_copy_reopens_as_an_ordinary_task() {
    let env = env(&[(
        "a",
        ics("a", "DUE;VALUE=DATE:20270112\nRRULE:FREQ=WEEKLY\n"),
    )]);
    let mut store = env.store();
    store.apply(&env.snap(), &cancel("a"), now()).unwrap();
    let live = file(&env, "a");
    let copy = env
        .snap()
        .tasks
        .iter()
        .find(|t| t.copy_of.is_some())
        .unwrap()
        .uid
        .clone();
    store.apply(&env.snap(), &reopen(&copy), later(1)).unwrap();
    let t = env.task(&copy);
    assert_eq!((t.status, t.copy_of, t.rrule), (Open, None, None));
    assert_eq!(file(&env, "a"), live, "the series does not move back");
}

#[test]
fn every_step_is_open_in_the_next_round() {
    for (op, open) in [
        (complete("p"), Completed),
        (cancel_rest("p"), Cancelled),
        (cancel("p"), Cancelled),
    ] {
        let env = family(MONTHLY);
        env.store().apply(&env.snap(), &op, now()).unwrap();
        for uid in ["p", "open", "done", "skipped"] {
            assert_eq!(status(&env, uid), Open, "{op:?}: {uid}");
        }
        assert_eq!(status(&env, "ended"), Completed, "a series that ended");
        assert_eq!(status(&env, "stopped"), Cancelled, "a series that ended");
        let want = [
            ("done", Completed),
            ("ended", Completed),
            ("open", open),
            ("skipped", Cancelled),
            ("stopped", Cancelled),
        ];
        assert_eq!(round(&env), want.map(|(u, s)| (u.to_string(), s)), "{op:?}");
        let s = env.snap();
        let kept = s
            .tasks
            .iter()
            .find(|t| t.copy_of.as_deref() == Some("skipped"));
        let at = kept.unwrap().cancelled.clone();
        let was = Utc.with_ymd_and_hms(2027, 1, 3, 9, 0, 0).unwrap();
        assert_eq!(at, Some(IcalDateTime::Utc(was)), "its own time");
    }
}

/// What a write of `op` says.
fn said(env: &OwnEnv, op: &Op, now: DateTime<Utc>) -> String {
    let snap = env.snap();
    let planned = twydo_core::store::plan::plan(&snap, op, now).unwrap();
    success_message(&snap, op, &planned.entry, now)
}

#[test]
fn messages_count_the_steps_that_change() {
    let say = |body: &str, op: Op| said(&family(body), &op, now());
    assert_eq!(say("", complete("p")), "done: \"p\" and 1 item");
    assert_eq!(say("", cancel("p")), "cancelled: \"p\" and 1 item");
    assert_eq!(say("", cancel_rest("p")), "done: \"p\", 1 item cancelled");
    let last = "DUE;VALUE=DATE:20270105\nRRULE:FREQ=WEEKLY;COUNT=1\n";
    for (op, want) in [
        (complete("p"), "Done · \"p\" and 1 item"),
        (cancel("p"), "Cancelled · \"p\" and 1 item"),
        (cancel_rest("p"), "Done · \"p\", 1 item cancelled"),
    ] {
        assert_eq!(say(last, op), format!("{want} · Series ended · u undo"));
    }
    // All but the copy go to the next round.
    for (op, want) in [
        (complete("p"), "Done · \"p\" and 5 items"),
        (cancel("p"), "Skipped · \"p\" and 5 items"),
        (cancel_rest("p"), "Done · \"p\", 1 item cancelled"),
    ] {
        assert_eq!(
            say(MONTHLY, op),
            format!("{want} · Next Fri 5 Feb · u undo")
        );
    }
    assert_eq!(say(DONE, reopen("p")), "reopened: \"p\" and 2 items");
    assert_eq!(say(SKIPPED, reopen("p")), "reopened: \"p\" and 2 items");
}

#[test]
fn a_repeating_task_says_the_date_that_was_written() {
    for (body, next) in [
        // Weekly and overdue: the next one may still be behind.
        ("DUE;VALUE=DATE:20270101\nRRULE:FREQ=WEEKLY\n", "Fri 8 Jan"),
        (
            "DUE;TZID=Europe/Warsaw:20270112T093000\nRRULE:FREQ=WEEKLY\n",
            "Tue 19 Jan 09:30",
        ),
        // Counted from the completion, on 12 Jan.
        (
            "DUE;VALUE=DATE:20270101\nRRULE:FREQ=DAILY;INTERVAL=3\nX-TWYDO-REPEAT-FROM:COMPLETION\n",
            "Fri 15 Jan",
        ),
        // Without a due the start repeats.
        (
            "DTSTART;VALUE=DATE:20270112\nRRULE:FREQ=DAILY\n",
            "Wed 13 Jan",
        ),
        // The year is said once the day alone could mean another one.
        (
            "DUE;VALUE=DATE:20270112\nRRULE:FREQ=YEARLY;BYMONTH=1;BYMONTHDAY=12\n",
            "Wed 12 Jan 2028",
        ),
    ] {
        for (op, how) in [(complete("a"), "Done"), (cancel("a"), "Skipped")] {
            let env = env(&[("a", ics("a", body))]);
            let want = format!("{how} · \"a\" · Next {next} · u undo");
            assert_eq!(said(&env, &op, now()), want, "{body}");
        }
    }
}

#[test]
fn a_next_date_in_the_new_year_needs_no_year() {
    let at = Utc.with_ymd_and_hms(2026, 12, 29, 8, 0, 0).unwrap();
    let body = "DUE;VALUE=DATE:20261229\nRRULE:FREQ=WEEKLY\n";
    let env = env(&[("a", ics("a", body))]);
    let want = "Done · \"a\" · Next Tue 5 Jan · u undo";
    assert_eq!(said(&env, &complete("a"), at), want);
}

// ---- cancelled by another program ----

/// A step that another program cancelled, though it has the link of a copy.
const FOREIGN: &str = "STATUS:CANCELLED\nX-TWYDO-COPY-OF:a\n";

#[test]
fn a_foreign_cancelled_step_with_a_copy_link_moves_on_with_its_parent() {
    let two = |parent: &str| {
        env(&[
            ("p", ics("p", parent)),
            ("a", sub("a", 1, "")),
            ("b", sub("b", 2, FOREIGN)),
        ])
    };
    let env = two(MONTHLY);
    env.store()
        .apply(&env.snap(), &complete("p"), now())
        .unwrap();
    assert_eq!(status(&env, "b"), Open);
    assert_eq!(line(&file(&env, "b"), "X-TWYDO-COPY-OF"), None);
    let want = [("a", Completed), ("b", Cancelled)];
    assert_eq!(round(&env), want.map(|(u, s)| (u.to_string(), s)));

    let env = two(SKIPPED);
    env.store().apply(&env.snap(), &reopen("p"), now()).unwrap();
    assert_eq!(status(&env, "b"), Open);
}

#[test]
fn a_foreign_cancelled_step_is_still_a_step_after_an_edit() {
    for (body, step) in [
        (FOREIGN.to_string(), true),
        // Neither a note nor a time that cannot be read is Twydo's record.
        (
            format!("{FOREIGN}DESCRIPTION:Check X-TWYDO-CANCELLED\n"),
            true,
        ),
        (format!("{FOREIGN}X-TWYDO-CANCELLED:soon\n"), true),
        (
            format!("{FOREIGN}x-twydo-cancelled:20270103T090000Z\n"),
            false,
        ),
    ] {
        for edit in [false, true] {
            let env = env(&[
                ("p", ics("p", "")),
                ("a", sub("a", 1, "")),
                ("b", sub("b", 2, &body)),
            ]);
            let mut store = env.store();
            if edit {
                let title = Op::Edit {
                    uid: "b".into(),
                    changes: vec![Change::Summary("new".into())],
                };
                store.apply(&env.snap(), &title, now()).unwrap();
            }
            let before = env.files().len();
            let op = Op::Clone { uid: "p".into() };
            store.apply(&env.snap(), &op, later(1)).unwrap();
            let steps = env.files().len() - before - 1;
            assert_eq!(steps, if step { 2 } else { 1 }, "{edit} {body}");
        }
    }
}

#[test]
fn writing_a_cancelled_task_leaves_one_time() {
    let done = "COMPLETED:20261201T080000Z\n";
    for body in [
        format!("STATUS:CANCELLED\n{done}"),
        format!("{SKIPPED}{done}"),
    ] {
        let env = env(&[("p", ics("p", MONTHLY)), ("b", sub("b", 1, &body))]);
        let at = env.task("b").cancelled;
        let mut store = env.store();
        let title = Op::Edit {
            uid: "b".into(),
            changes: vec![Change::Summary("b2".into())],
        };
        store.apply(&env.snap(), &title, now()).unwrap();
        assert_eq!(line(&file(&env, "b"), "COMPLETED"), None);
        assert_eq!(env.task("b").cancelled, at);
        fs::write(env.vdir.join("work/b.ics"), sub("b", 1, &body)).unwrap();
        store.apply(&env.snap(), &complete("p"), now()).unwrap();
        let s = env.snap();
        let copy = s.tasks.iter().find(|t| t.copy_of.as_deref() == Some("b"));
        let copy = copy.unwrap();
        assert_eq!((copy.completed.clone(), copy.cancelled.clone()), (None, at));
    }
}

#[test]
fn a_clone_of_a_skipped_round_has_each_step_once() {
    // A repeating step skipped once and completed once, beside the live one.
    let copy = |uid: &str, body: &str| sub(uid, 1, &format!("{body}X-TWYDO-COPY-OF:water\n"));
    let env = env(&[
        ("p", ics("p", "")),
        (
            "water",
            sub("water", 1, "DUE;VALUE=DATE:20270119\nRRULE:FREQ=WEEKLY\n"),
        ),
        ("once", copy("once", DONE)),
        ("twice", copy("twice", SKIPPED)),
    ]);
    for steps in [1, 1] {
        let before = env.files();
        let op = Op::Clone { uid: "p".into() };
        env.store().apply(&env.snap(), &op, now()).unwrap();
        let new = env.files().iter().filter(|f| !before.contains(f)).count();
        assert_eq!(new, 1 + steps);
        // Without the live step, the latest copy of either kind stands for it.
        if env.exists("work/water.ics") {
            fs::remove_file(env.vdir.join("work/water.ics")).unwrap();
        }
    }
    let s = env.snap();
    let from_copy = s
        .tasks
        .iter()
        .filter(|t| t.summary == "twice" && t.status == Open);
    assert_eq!(from_copy.count(), 1);
}

// ---- waiting for a sync ----

/// The tasks with the waiting writes laid over them.
fn shown(env: &OwnEnv) -> twydo_core::views::Snapshot {
    let format = env.cfg.storage.format;
    let report = twydo_core::vdir::load_as(&env.vdir, format, env.cfg.tz()).unwrap();
    twydo_core::store::queue::view(report, env.cfg.clone())
}

#[test]
fn a_waiting_cancel_shows_at_once_and_is_refused_when_a_step_was_reopened() {
    for reopened in [false, true] {
        let env = family("");
        let mut store = env.store();
        let held = VdirLock::exclusive(&env.state).unwrap();
        store
            .submit(&env.snap(), &cancel("p"), "p", "test", now())
            .unwrap();
        if reopened {
            fs::write(env.vdir.join("work/done.ics"), sub("done", 2, "")).unwrap();
        }
        let shown = shown(&env);
        let i = shown.find("p").unwrap();
        assert_eq!(shown.tasks[i].status == Cancelled, !reopened);
        assert_eq!(
            shown.is_completing("open"),
            !reopened,
            "its reminders are held"
        );
        drop(held);
        let drained = store.drain(later(1)).unwrap();
        let refused = matches!(drained[0].outcome, DrainOutcome::Refused(_));
        assert_eq!(refused, reopened, "{drained:?}");
        assert_eq!(status(&env, "open") == Cancelled, !reopened);
    }
}

/// Earlier versions planned without the states of the subtasks they passed over.
#[test]
fn a_waiting_plan_without_states_is_not_shown_when_a_step_changed() {
    for (parent, op, other, now_is) in
        [("", complete("p"), DONE, ""), (DONE, reopen("p"), "", DONE)]
    {
        for changed in [false, true] {
            let env = env(&[
                ("p", ics("p", parent)),
                ("a", sub("a", 1, parent)),
                ("b", sub("b", 2, other)),
            ]);
            let was = status(&env, "p");
            let mut store = env.store();
            let held = VdirLock::exclusive(&env.state).unwrap();
            store.submit(&env.snap(), &op, "p", "test", now()).unwrap();
            let files = fs::read_dir(env.state.join("queue")).unwrap();
            let item = files
                .map(|e| e.unwrap().path())
                .find(|p| p.extension().is_some_and(|x| x == "json"))
                .unwrap();
            let mut json: serde_json::Value =
                serde_json::from_slice(&fs::read(&item).unwrap()).unwrap();
            let prepared = json["prepared"].as_object_mut().unwrap();
            prepared.remove("standings").expect("the state of b");
            fs::write(&item, json.to_string()).unwrap();
            if changed {
                fs::write(env.vdir.join("work/b.ics"), sub("b", 2, now_is)).unwrap();
            }
            let shown = shown(&env);
            let p = &shown.tasks[shown.find("p").unwrap()];
            assert_eq!(p.status == was, changed, "{op:?}");
            drop(held);
            let drained = store.drain(later(1)).unwrap();
            let refused = matches!(drained[0].outcome, DrainOutcome::Refused(_));
            assert_eq!(refused, changed, "{drained:?}");
        }
    }
}

/// While it waits for a sync, a redo holds the reminders of what it closes; an undo does not.
#[test]
fn a_waiting_redo_holds_reminders_and_a_waiting_undo_does_not() {
    let daily = "DUE;VALUE=DATE:20270112\nRRULE:FREQ=DAILY\n";
    for body in ["DUE;VALUE=DATE:20270112\n", daily] {
        for op in [cancel("p"), complete("p")] {
            // The skipped step is open in the next round, so an undo closes it again.
            let env = env(&[("p", ics("p", body)), ("s", sub("s", 1, SKIPPED))]);
            let mut store = env.store();
            store.apply(&env.snap(), &op, now()).unwrap();
            store.set_vdir_busy(true);
            store.undo_last(later(1)).unwrap();
            assert!(!shown(&env).is_completing("p"), "undo of {op:?}, {body}");
            store.set_vdir_busy(false);
            store.drain(later(2)).unwrap();
            assert_eq!(status(&env, "p"), Open);

            let env = family(body);
            let mut store = env.store();
            store.apply(&env.snap(), &op, now()).unwrap();
            store.undo_last(later(1)).unwrap();
            store.set_vdir_busy(true);
            store.redo_last(later(2)).unwrap();
            assert!(shown(&env).is_completing("p"), "redo of {op:?}, {body}");
        }
    }
}

/// The reader takes the first component that is not an override; so must the check at the write.
#[test]
fn a_step_replaced_by_an_open_one_behind_an_override_refuses_the_write() {
    let env = family("");
    let snap = env.snap();
    let todo = |body: &str| {
        let text = sub("done", 2, body);
        let (from, to) = (text.find("BEGIN:VTODO"), text.find("END:VCALENDAR"));
        text[from.unwrap()..to.unwrap()].to_string()
    };
    let first = todo(&format!("RECURRENCE-ID;VALUE=DATE:20270105\n{DONE}"));
    let both = format!(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\n{first}{}END:VCALENDAR\r\n",
        todo("")
    );
    fs::write(env.vdir.join("work/done.ics"), both).unwrap();
    let before = every_file(&env);
    let err = env.store().apply(&snap, &cancel("p"), now()).unwrap_err();
    assert!(matches!(err, WriteError::Stale(_)), "{err:?}");
    assert_eq!(every_file(&env), before);
}

/// A version that left cancelled subtasks alone planned this completion.
#[test]
fn a_waiting_completion_that_passes_over_a_cancelled_step_is_refused() {
    let env = env(&[("p", ics("p", MONTHLY)), ("a", sub("a", 1, ""))]);
    let mut store = env.store();
    let held = VdirLock::exclusive(&env.state).unwrap();
    store
        .submit(&env.snap(), &complete("p"), "p", "test", now())
        .unwrap();
    let queue = env.state.join("queue");
    let item = fs::read_dir(&queue)
        .unwrap()
        .map(|e| e.unwrap().path())
        .find(|p| p.extension().is_some_and(|x| x == "json"))
        .unwrap();
    // The step is in the family the plan knows, but the plan does nothing with it.
    let mut json: serde_json::Value = serde_json::from_slice(&fs::read(&item).unwrap()).unwrap();
    let writes = json["prepared"]["entry"]["writes"].as_array_mut().unwrap();
    writes.retain(|w| w["path"] != "work/a.ics");
    fs::write(&item, json.to_string()).unwrap();
    fs::write(env.vdir.join("work/a.ics"), sub("a", 1, SKIPPED)).unwrap();
    let before = every_file(&env);
    // It is not shown as done until then, so its reminders are not held.
    let shown = shown(&env);
    assert_eq!(shown.tasks[shown.find("p").unwrap()].due, env.task("p").due);
    assert!(!shown.is_completing("p"));
    drop(held);
    let drained = store.drain(later(1)).unwrap();
    assert!(
        matches!(drained[0].outcome, DrainOutcome::Refused(_)),
        "{drained:?}"
    );
    assert_eq!(every_file(&env), before);
}

#[test]
fn a_cancel_killed_mid_apply_is_finished_by_recovery() {
    let env = family("");
    let planned = env
        .store()
        .writer
        .plan(&env.snap(), &cancel("p"), now())
        .unwrap();
    for applied in 0..=planned.entry.writes.len() {
        let env = family("");
        let plan = env
            .store()
            .writer
            .plan(&env.snap(), &cancel("p"), now())
            .unwrap();
        env.crash_during(&plan.entry, applied, now());
        env.store();
        assert_eq!(
            (status(&env, "p"), status(&env, "open")),
            (Cancelled, Cancelled)
        );
    }
}

#[test]
fn a_subtask_that_joined_before_the_write_refuses_it() {
    let env = family("");
    let snap = env.snap();
    fs::write(env.vdir.join("work/new.ics"), sub("new", 9, "")).unwrap();
    let err = env.store().apply(&snap, &cancel("p"), now()).unwrap_err();
    assert!(matches!(err, WriteError::Stale(_)), "{err:?}");
}

// ---- where it shows ----

#[test]
fn cancelled_tasks_show_with_the_completed_ones() {
    let old = SKIPPED.replace("20270103", "20261101");
    let env = env(&[
        ("new", ics("new", SKIPPED)),
        ("old", ics("old", &old)),
        ("unknown", ics("unknown", "STATUS:CANCELLED\n")),
        ("done", ics("done", DONE)),
        (
            "due",
            ics("due", &format!("{SKIPPED}DUE;VALUE=DATE:20270112\n")),
        ),
    ]);
    let s = env.snap();
    let local = now().with_timezone(&s.tz());
    let shown = |v: &View| -> Vec<(DateGroup, Vec<String>)> {
        let r = build_view(&s, v, local, &Expansion::default());
        let names = |rows: &[twydo_core::views::Row]| -> Vec<String> {
            rows.iter().map(|r| s.tasks[r.task].uid.clone()).collect()
        };
        r.groups.iter().map(|(g, rows)| (*g, names(rows))).collect()
    };
    let day = |d: &str| DateGroup::CompletedOn(d.parse().unwrap());
    let list = |names: &[&str]| -> Vec<String> { names.iter().map(|n| n.to_string()).collect() };
    let done = shown(&View::Done);
    let find = |g: DateGroup| done.iter().find(|(k, _)| *k == g).map(|(_, r)| r.clone());
    let mut third = find(day("2027-01-03")).unwrap();
    third.sort();
    assert_eq!(third, list(&["due", "new"]));
    assert_eq!(find(day("2026-11-01")), Some(list(&["old"])));
    assert_eq!(find(DateGroup::Ungrouped), Some(list(&["unknown"])));
    let total = build_view(&s, &View::Done, local, &Expansion::default())
        .counts
        .total;
    assert_eq!(total, 5);
    for v in [View::All, View::List("work".into())] {
        let [(DateGroup::Done, rows)] = &shown(&v)[..] else {
            panic!("{v:?}: {:?}", shown(&v))
        };
        let mut rows = rows.clone();
        rows.sort();
        assert_eq!(rows, list(&["done", "due", "new"]), "30 days back");
    }
    assert!(shown(&View::Today).is_empty());
    assert!(shown(&View::NextDays(7)).is_empty());
}
