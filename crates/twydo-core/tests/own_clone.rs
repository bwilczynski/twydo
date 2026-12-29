//! Cloning a task (clone design): what a clone holds, which subtasks it gets, when it is
//! refused, and what its undo depends on. Synthetic content, dated 2027.

mod common;

use std::fs;

use chrono::{DateTime, TimeZone, Utc};
use common::own::OwnEnv;
use twydo_core::edit::Op;
use twydo_core::edit::describe::success_message;
use twydo_core::model::{Status, Task};
use twydo_core::store::fsio::VdirLock;
use twydo_core::store::{DrainOutcome, Submitted, WriteError};

fn now() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2027, 3, 1, 10, 0, 0).unwrap()
}

fn later(minutes: i64) -> DateTime<Utc> {
    now() + chrono::Duration::minutes(minutes)
}

fn ics(uid: &str, body: &str) -> String {
    format!(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Synthetic//EN\r\nBEGIN:VTODO\r\nUID:{uid}\r\n\
         SUMMARY:{uid}\r\n{}END:VTODO\r\nEND:VCALENDAR\r\n",
        body.replace('\n', "\r\n")
    )
}

/// A subtask of `parent`.
fn sub(uid: &str, parent: &str, body: &str) -> String {
    ics(uid, &format!("RELATED-TO;RELTYPE=PARENT:{parent}\n{body}"))
}

const DONE: &str = "STATUS:COMPLETED\nPERCENT-COMPLETE:100\n";

fn done(at: &str) -> String {
    format!("{DONE}COMPLETED:{at}\n")
}

/// Every file is `work/<uid>.ics`.
fn env(files: &[(&str, String)]) -> OwnEnv {
    let list: Vec<(&str, &str, &str)> = files.iter().map(|(s, t)| ("work", *s, &t[..])).collect();
    OwnEnv::from_files(&list)
}

fn op(uid: &str) -> Op {
    Op::Clone { uid: uid.into() }
}

fn every_file(env: &OwnEnv) -> Vec<(String, String)> {
    let files = env.files().into_iter();
    files.map(|f| (f.clone(), env.file(&f))).collect()
}

/// Clone `uid` and give the file of the clone and those of its subtasks, in their order. The
/// files that were there keep their bytes.
fn cloned(env: &OwnEnv, uid: &str) -> (String, Vec<String>) {
    let before = every_file(env);
    env.store().apply(&env.snap(), &op(uid), now()).unwrap();
    for (path, text) in &before {
        assert_eq!(&env.file(path), text, "{path} is left as it was");
    }
    let mut new: Vec<(i64, String)> = every_file(env)
        .into_iter()
        .filter(|f| !before.contains(f))
        .map(|(_, text)| {
            let rank = value(&text, "X-TWYDO-ORDER").map_or(0, |r| r.parse().unwrap());
            (rank, text)
        })
        .collect();
    new.sort();
    let mut texts = new.into_iter().map(|(_, t)| t);
    (texts.next().expect("a clone"), texts.collect())
}

fn value(text: &str, name: &str) -> Option<String> {
    text.lines()
        .find(|l| l.starts_with(&format!("{name}:")) || l.starts_with(&format!("{name};")))
        .map(|l| l.split_once(':').unwrap().1.to_string())
}

fn titles(texts: &[String]) -> Vec<String> {
    texts.iter().map(|t| value(t, "SUMMARY").unwrap()).collect()
}

fn refused(env: &OwnEnv, uid: &str) -> String {
    let before = every_file(env);
    let err = env.store().apply(&env.snap(), &op(uid), now()).unwrap_err();
    assert_eq!(every_file(env), before, "nothing is written");
    err.to_string()
}

/// Everything a clone keeps, then everything it clears.
const FULL: &str = "\
DESCRIPTION:Two bags\n\
CATEGORIES;LANGUAGE=en:travel,winter\n\
X-OTHER-APP;X-P=1:kept as it is\n\
RELATED-TO;RELTYPE=SIBLING:elsewhere\n\
X-TWYDO-FIELD;X-NAME=Airline;X-PER=SERIES:Example Air\n\
X-TWYDO-FIELD;X-NAME=Ticket;X-PER=OCCURRENCE:ABC123\n\
X-TWYDO-FIELD;X-NAME=Odd:unclear\n\
CREATED:20260101T080000Z\n\
DTSTAMP:20260102T080000Z\n\
LAST-MODIFIED:20260102T080000Z\n\
SEQUENCE:7\n\
DTSTART;VALUE=DATE:20270128\n\
DUE;VALUE=DATE:20270201\n\
RRULE:FREQ=MONTHLY;BYMONTHDAY=-1\n\
X-TWYDO-START-DAY:28\n\
X-TWYDO-SERIES-DUE;VALUE=DATE;X-TWYDO-FOR=20270201:20270131\n\
X-TWYDO-OCCURRENCE:5aae6b3e8744417c8bbe0488fb83dce5\n\
BEGIN:VALARM\nACTION:DISPLAY\nDESCRIPTION:x\nTRIGGER;RELATED=END:-PT15M\nEND:VALARM\n\
BEGIN:VALARM\nACTION:DISPLAY\nDESCRIPTION:x\nTRIGGER;VALUE=DATE-TIME:20270131T080000Z\nEND:VALARM\n";

fn holds_what_a_clone_holds(text: &str, original: &str) {
    for kept in [
        "DESCRIPTION:Two bags",
        "CATEGORIES;LANGUAGE=en:travel,winter",
        "X-OTHER-APP;X-P=1:kept as it is",
        "RELATED-TO;RELTYPE=SIBLING:elsewhere",
        "X-TWYDO-FIELD;X-NAME=Airline;X-PER=SERIES:Example Air",
        "X-TWYDO-FIELD;X-NAME=Ticket;X-PER=OCCURRENCE:",
        "X-TWYDO-FIELD;X-NAME=Odd:unclear",
        "STATUS:NEEDS-ACTION",
        "CREATED:20270301T100000Z",
        "DTSTAMP:20270301T100000Z",
        "LAST-MODIFIED:20270301T100000Z",
        "SEQUENCE:0",
    ] {
        assert!(text.lines().any(|l| l == kept), "{kept} in\n{text}");
    }
    for gone in [
        "DTSTART",
        "DUE",
        "RRULE",
        "COMPLETED",
        "X-TWYDO-START-DAY",
        "X-TWYDO-SERIES-DUE",
        "X-TWYDO-REPEAT-FROM",
        "X-TWYDO-OCCURRENCE",
        "X-TWYDO-COPY-OF",
        "BEGIN:VALARM",
    ] {
        assert!(
            !text.lines().any(|l| l.starts_with(gone)),
            "{gone} in\n{text}"
        );
    }
    assert_ne!(value(text, "UID").unwrap(), original);
}

#[test]
fn a_clone_keeps_the_content_and_loses_dates_repeat_and_alerts() {
    let env = env(&[
        ("trip", ics("trip", FULL)),
        ("bag", sub("bag", "trip", FULL)),
    ]);
    let (head, subs) = cloned(&env, "trip");
    holds_what_a_clone_holds(&head, "trip");
    assert_eq!(value(&head, "SUMMARY").as_deref(), Some("trip"));
    assert_eq!(value(&head, "X-TWYDO-ORDER"), None);
    let [bag] = &subs[..] else { panic!("{subs:?}") };
    holds_what_a_clone_holds(bag, "bag");
    let parent = format!("RELATED-TO;RELTYPE=PARENT:{}", value(&head, "UID").unwrap());
    assert!(bag.lines().any(|l| l == parent), "{bag}");
    let snap = env.snap();
    assert!(snap.tasks.iter().all(|t| t.blocked.is_none()));
}

#[test]
fn links_inside_the_family_follow_the_clones() {
    let env = env(&[
        ("trip", ics("trip", "")),
        ("a", sub("a", "trip", "X-TWYDO-ORDER:1\n")),
        (
            "b",
            sub(
                "b",
                "trip",
                "X-TWYDO-ORDER:2\nRELATED-TO;RELTYPE=SIBLING:a\n",
            ),
        ),
    ]);
    let (_, subs) = cloned(&env, "trip");
    let a = value(&subs[0], "UID").unwrap();
    let link = format!("RELATED-TO;RELTYPE=SIBLING:{a}");
    assert!(subs[1].lines().any(|l| l == link), "{}", subs[1]);
}

/// Open, completed and cancelled subtasks, finished in another order than theirs; two share a
/// number and one has none.
#[test]
fn every_subtask_is_open_and_in_the_order_of_the_checklist() {
    let at = |d: &str| format!("CREATED:202601{d}T080000Z\n");
    let env = env(&[
        ("trip", ics("trip", &done("20270210T080000Z"))),
        (
            "z",
            sub(
                "z",
                "trip",
                &format!("{}{}", at("05"), done("20270201T080000Z")),
            ),
        ),
        (
            "y",
            sub(
                "y",
                "trip",
                &format!("X-TWYDO-ORDER:1\n{}{}", at("01"), done("20270209T080000Z")),
            ),
        ),
        (
            "x",
            sub(
                "x",
                "trip",
                &format!("X-TWYDO-ORDER:1\n{}STATUS:CANCELLED\n", at("02")),
            ),
        ),
        (
            "w",
            sub("w", "trip", &format!("X-TWYDO-ORDER:4\n{}", at("03"))),
        ),
    ]);
    let (head, subs) = cloned(&env, "trip");
    assert_eq!(titles(&subs), ["z", "y", "x", "w"]);
    let ranks: Vec<_> = subs
        .iter()
        .map(|t| value(t, "X-TWYDO-ORDER").unwrap())
        .collect();
    assert_eq!(ranks, ["1", "2", "3", "4"]);
    for t in subs.iter().chain([&head]) {
        assert_eq!(value(t, "STATUS").as_deref(), Some("NEEDS-ACTION"));
        assert_eq!(value(t, "COMPLETED"), None);
    }
}

#[test]
fn a_cancelled_task_is_cloned_as_open() {
    let env = env(&[(
        "trip",
        ics(
            "trip",
            "STATUS:CANCELLED\nX-TWYDO-CANCELLED:20270201T080000Z\n",
        ),
    )]);
    let (head, _) = cloned(&env, "trip");
    assert_eq!(value(&head, "STATUS").as_deref(), Some("NEEDS-ACTION"));
    assert_eq!(value(&head, "X-TWYDO-CANCELLED"), None);
}

// ---- repeating checklists ----

/// A monthly checklist with an ordinary step, completed once. Gives the finished round.
fn finished_round() -> (OwnEnv, String) {
    let env = env(&[
        (
            "trip",
            ics(
                "trip",
                "DUE;VALUE=DATE:20270305\nRRULE:FREQ=MONTHLY;BYMONTHDAY=5\n",
            ),
        ),
        ("a", sub("a", "trip", "X-TWYDO-ORDER:1\n")),
        ("b", sub("b", "trip", "X-TWYDO-ORDER:2\n")),
    ]);
    env.store()
        .apply(&env.snap(), &Op::Complete { uid: "trip".into() }, now())
        .unwrap();
    let copy = |t: &&Task| t.copy_of.as_deref() == Some("trip");
    let uid = env.snap().tasks.iter().find(copy).unwrap().uid.clone();
    (env, uid)
}

#[test]
fn a_finished_round_is_cloned_with_all_its_steps() {
    let (env, round) = finished_round();
    let (head, subs) = cloned(&env, &round);
    assert_eq!(value(&head, "RRULE"), None);
    assert_eq!(titles(&subs), ["a", "b"]);
    assert!(subs.iter().all(|t| value(t, "X-TWYDO-COPY-OF").is_none()));
}

/// Reopening takes the link from the parent only; its steps still are copies.
#[test]
fn a_reopened_round_is_cloned_with_all_its_steps() {
    let (env, round) = finished_round();
    let reopen = Op::Reopen { uid: round.clone() };
    env.store().apply(&env.snap(), &reopen, now()).unwrap();
    assert!(env.task(&round).copy_of.is_none());
    let (_, subs) = cloned(&env, &round);
    assert_eq!(titles(&subs), ["a", "b"]);
}

/// A plain checklist with a weekly step that was done twice, once as `old` and once as `new`.
fn weekly_step(live: bool) -> OwnEnv {
    let copy = |title: &str, at: &str| {
        sub("x", "trip", &format!("X-TWYDO-COPY-OF:water\n{}", done(at)))
            .replace("UID:x", &format!("UID:{title}"))
            .replace("SUMMARY:x", &format!("SUMMARY:{title}"))
    };
    let mut files = vec![
        ("trip", ics("trip", "")),
        ("new", copy("new", "20270215T080000Z")),
        ("old", copy("old", "20270208T080000Z")),
    ];
    if live {
        let rule = "DUE;VALUE=DATE:20270222\nRRULE:FREQ=WEEKLY\n";
        files.push(("water", sub("water", "trip", rule)));
    }
    env(&files)
}

#[test]
fn the_history_of_a_repeating_step_is_not_cloned_beside_it() {
    let (_, subs) = cloned(&weekly_step(true), "trip");
    assert_eq!(titles(&subs), ["water"]);
}

#[test]
fn history_without_its_step_gives_one_step() {
    let (_, subs) = cloned(&weekly_step(false), "trip");
    assert_eq!(titles(&subs), ["new"]);
}

/// Only what Twydo left behind is history: a step that another program cancelled may carry the
/// link too.
#[test]
fn a_cancelled_step_with_a_copy_link_is_cloned() {
    let env = env(&[
        ("trip", ics("trip", "")),
        ("a", sub("a", "trip", "X-TWYDO-ORDER:1\n")),
        (
            "b",
            sub(
                "b",
                "trip",
                "X-TWYDO-ORDER:2\nSTATUS:CANCELLED\nX-TWYDO-COPY-OF:a\n",
            ),
        ),
    ]);
    let (_, subs) = cloned(&env, "trip");
    assert_eq!(titles(&subs), ["a", "b"]);
}

// ---- a single subtask ----

fn checklist() -> OwnEnv {
    env(&[
        ("trip", ics("trip", "")),
        ("a", sub("a", "trip", "X-TWYDO-ORDER:1\n")),
        ("b", sub("b", "trip", "X-TWYDO-ORDER:2\n")),
    ])
}

#[test]
fn a_subtask_is_cloned_alone_as_the_last_one() {
    let env = checklist();
    let (one, more) = cloned(&env, "a");
    assert!(more.is_empty());
    assert_eq!(value(&one, "SUMMARY").as_deref(), Some("a"));
    assert_eq!(value(&one, "X-TWYDO-ORDER").as_deref(), Some("3"));
    assert_eq!(value(&one, "RELATED-TO").as_deref(), Some("trip"));
}

/// A subtask without a number is shown as if it had 0, so the clone comes after it.
#[test]
fn a_single_clone_is_last_among_negative_and_missing_numbers() {
    let env = env(&[
        ("trip", ics("trip", "")),
        ("a", sub("a", "trip", "X-TWYDO-ORDER:-2\n")),
        ("b", sub("b", "trip", "")),
    ]);
    let mut store = env.store();
    store.apply(&env.snap(), &op("a"), now()).unwrap();
    let new = |t: &&Task| t.parent.is_some() && t.uid != "a" && t.uid != "b";
    assert_eq!(env.snap().tasks.iter().find(new).unwrap().order, Some(1));
}

#[test]
fn a_step_of_a_finished_round_is_not_cloned_alone() {
    let (env, round) = finished_round();
    let step = |t: &&Task| t.parent.as_deref() == Some(round.as_str());
    let uid = env.snap().tasks.iter().find(step).unwrap().uid.clone();
    assert_eq!(refused(&env, &uid), "a completed copy takes no subtasks");
}

// ---- refusals ----

#[test]
fn a_read_only_task_or_subtask_refuses_the_clone() {
    const RDATE: &str = "RDATE:20270401T100000Z\n";
    const WHY: &str = "recurrence overrides or extra dates are not supported";
    let alone = env(&[("trip", ics("trip", RDATE))]);
    assert_eq!(refused(&alone, "trip"), WHY);
    let member = env(&[
        ("trip", ics("trip", "")),
        ("a", sub("a", "trip", "")),
        ("b", sub("b", "trip", RDATE)),
    ]);
    assert_eq!(
        refused(&member, "trip"),
        format!("subtask \"b\" is read-only: {WHY}")
    );
}

#[test]
fn a_cancelled_task_with_another_defect_refuses_the_clone() {
    let twice = "STATUS:CANCELLED\nRRULE:FREQ=HOURLY\nDUE;VALUE=DATE:20270305\n";
    let alone = env(&[("trip", ics("trip", twice))]);
    let why = refused(&alone, "trip");
    assert!(why.contains("repeat rule not supported"), "{why}");
    let member = env(&[("trip", ics("trip", "")), ("a", sub("a", "trip", twice))]);
    let why = refused(&member, "trip");
    assert!(why.contains("repeat rule not supported"), "{why}");
}

#[test]
fn a_third_level_refuses_the_clone() {
    for status in ["", "STATUS:CANCELLED\n"] {
        let env = env(&[
            ("trip", ics("trip", "")),
            ("packing", sub("packing", "trip", "")),
            ("deep", sub("deep", "packing", status)),
        ]);
        assert!(refused(&env, "trip").contains("do not match the task files"));
        assert!(refused(&env, "packing").contains("do not match the task files"));
    }
}

#[test]
fn an_unreadable_file_in_any_list_refuses_the_clone() {
    for list in ["work", "home"] {
        let env = checklist();
        let snap = env.snap();
        fs::create_dir_all(env.vdir.join(list)).unwrap();
        fs::write(
            env.vdir.join(list).join("broken.ics"),
            "BEGIN:VCALENDAR\r\n",
        )
        .unwrap();
        let before = every_file(&env);
        for uid in ["trip", "a"] {
            env.store().apply(&snap, &op(uid), now()).unwrap_err();
        }
        assert_eq!(every_file(&env), before, "{list}");
    }
}

// ---- the original changes ----

fn add_step(env: &OwnEnv, parent: &str) {
    fs::write(env.vdir.join("work/late.ics"), sub("late", parent, "")).unwrap();
}

fn change(env: &OwnEnv, uid: &str) {
    let path = env.vdir.join(format!("work/{uid}.ics"));
    let text = fs::read_to_string(&path).unwrap();
    fs::write(
        &path,
        text.replace("END:VTODO", "LOCATION:Here\r\nEND:VTODO"),
    )
    .unwrap();
}

#[test]
fn an_original_that_changed_before_the_write_refuses_the_clone() {
    type Happens = fn(&OwnEnv);
    let changes: [(&str, Happens); 5] = [
        ("trip", |e| add_step(e, "trip")),
        ("trip", |e| change(e, "trip")),
        ("trip", |e| change(e, "b")),
        ("a", |e| change(e, "a")),
        ("a", |e| add_step(e, "a")),
    ];
    for (n, (uid, happen)) in changes.into_iter().enumerate() {
        let env = checklist();
        let snap = env.snap();
        happen(&env);
        let before = every_file(&env);
        let err = env.store().apply(&snap, &op(uid), now()).unwrap_err();
        assert!(matches!(err, WriteError::Stale(_)), "{n}: {err:?}");
        assert_eq!(every_file(&env), before, "{n}");
    }
}

/// History that is not cloned decides what is: a step reopened from it is one more step.
#[test]
fn history_that_changed_before_the_drain_refuses_the_clone() {
    let reopen = |env: &OwnEnv| {
        let at = env.vdir.join("work/old.ics");
        let text = fs::read_to_string(&at).unwrap();
        let gone = ["STATUS", "COMPLETED", "X-TWYDO-COPY-OF"];
        let kept = text
            .split_inclusive("\r\n")
            .filter(|l| !gone.iter().any(|p| l.starts_with(p)));
        let open: String = kept.collect();
        assert_ne!(open, text);
        fs::write(at, open).unwrap();
    };
    let remove = |env: &OwnEnv| fs::remove_file(env.vdir.join("work/old.ics")).unwrap();
    let changes: [&dyn Fn(&OwnEnv); 2] = [&reopen, &remove];
    for live in [true, false] {
        for happen in changes {
            let env = weekly_step(live);
            let mut store = env.store();
            let planned = store.writer.plan(&env.snap(), &op("trip"), now()).unwrap();
            assert!(
                planned.entry.holds.is_empty(),
                "an undo does not depend on it"
            );
            let held = VdirLock::exclusive(&env.state).unwrap();
            let queued = store
                .submit(&env.snap(), &op("trip"), "trip", "test", now())
                .unwrap();
            assert!(matches!(queued, Submitted::Queued(_)), "{queued:?}");
            happen(&env);
            let before = every_file(&env);
            let format = env.cfg.storage.format;
            let report = twydo_core::vdir::load_as(&env.vdir, format, env.cfg.tz()).unwrap();
            let shown = twydo_core::store::queue::view(report, env.cfg.clone());
            assert_eq!(shown.tasks.len(), env.files().len(), "no clone is shown");
            drop(held);
            let drained = store.drain(later(1)).unwrap();
            assert!(
                matches!(drained[0].outcome, DrainOutcome::Refused(_)),
                "{drained:?}"
            );
            assert_eq!(every_file(&env), before);
        }
    }
}

#[test]
fn a_first_subtask_that_arrives_before_the_write_refuses_the_clone() {
    let env = env(&[("trip", ics("trip", ""))]);
    let snap = env.snap();
    add_step(&env, "trip");
    let err = env.store().apply(&snap, &op("trip"), now()).unwrap_err();
    assert!(matches!(err, WriteError::Stale(_)), "{err:?}");
}

/// A clone queued behind a sync shows at once, and is refused when the sync changed the original.
#[test]
fn a_queued_clone_is_written_or_refused_by_the_drain() {
    for changed in [false, true] {
        let env = checklist();
        let mut store = env.store();
        let held = VdirLock::exclusive(&env.state).unwrap();
        let queued = store
            .submit(&env.snap(), &op("trip"), "trip", "test", now())
            .unwrap();
        assert!(matches!(queued, Submitted::Queued(_)), "{queued:?}");
        let report =
            || twydo_core::vdir::load_as(&env.vdir, env.cfg.storage.format, env.cfg.tz()).unwrap();
        let shown = || {
            twydo_core::store::queue::view(report(), env.cfg.clone())
                .tasks
                .len()
        };
        assert_eq!(
            shown(),
            6,
            "the clone and its subtasks are shown as pending"
        );
        if changed {
            add_step(&env, "trip");
            assert_eq!(shown(), 4, "it will be refused");
        }
        drop(held);
        let drained = store.drain(later(1)).unwrap();
        let [step] = &drained[..] else {
            panic!("{drained:?}")
        };
        match (&step.outcome, changed) {
            (DrainOutcome::Applied(_), false) => assert_eq!(env.files().len(), 6),
            (DrainOutcome::Refused(_), true) => assert_eq!(env.files().len(), 4),
            other => panic!("{other:?}"),
        }
    }
}

// ---- undo, redo and recovery ----

#[test]
fn undo_and_redo_work_after_the_original_changed() {
    for uid in ["trip", "a"] {
        let env = checklist();
        let mut store = env.store();
        let start = every_file(&env);
        store.apply(&env.snap(), &op(uid), now()).unwrap();
        let made = every_file(&env);
        store.undo_last(later(1)).unwrap();
        assert_eq!(every_file(&env), start, "{uid}: an undo right away");
        store.redo_last(later(2)).unwrap();
        assert_eq!(every_file(&env), made, "{uid}");
        change(&env, "a");
        store.undo_last(later(3)).unwrap();
        assert_eq!(env.files().len(), 3, "{uid}: an undo after a change");
        store.redo_last(later(4)).unwrap();
        assert_eq!(env.files().len(), made.len(), "{uid}");
    }
}

/// As after adding a subtask: its place among the others was taken from them.
#[test]
fn undo_of_a_single_subtask_is_refused_after_a_sibling_changed() {
    let changes: [fn(&OwnEnv); 2] = [|e| change(e, "b"), |e| add_step(e, "trip")];
    for happen in changes {
        let env = checklist();
        let mut store = env.store();
        store.apply(&env.snap(), &op("a"), now()).unwrap();
        happen(&env);
        let before = every_file(&env);
        let err = store.undo_last(later(1)).unwrap_err();
        assert!(matches!(err, WriteError::Stale(_)), "{err:?}");
        assert_eq!(every_file(&env), before);
    }
}

#[test]
fn undo_is_refused_after_a_subtask_joined_the_clone() {
    let env = checklist();
    let mut store = env.store();
    store.apply(&env.snap(), &op("trip"), now()).unwrap();
    let new = |t: &&Task| t.summary == "trip" && t.uid != "trip";
    let clone = env.snap().tasks.iter().find(new).unwrap().uid.clone();
    add_step(&env, &clone);
    let before = every_file(&env);
    let err = store.undo_last(later(1)).unwrap_err();
    assert!(matches!(err, WriteError::Stale(_)), "{err:?}");
    assert_eq!(every_file(&env), before);
}

#[test]
fn an_interrupted_clone_is_finished() {
    let planned = |env: &OwnEnv| {
        let snap = env.snap();
        env.store().writer.plan(&snap, &op("trip"), now()).unwrap()
    };
    for k in 0..=3 {
        let env = checklist();
        let entry = planned(&env).entry;
        assert_eq!(entry.writes.len(), 3);
        let id = env.crash_during(&entry, k, now());
        // The original may have moved on since.
        change(&env, "a");
        let (_store, report) = common::store::Store::open(&env.cfg).unwrap();
        assert_eq!(report.resumed, [id], "k={k}: {:?}", report.stuck);
        assert_eq!(env.files().len(), 6, "k={k}");
    }
}

// ---- the words ----

#[test]
fn the_message_counts_the_cloned_subtasks() {
    let said = |env: &OwnEnv, uid: &str| {
        let snap = env.snap();
        let planned = twydo_core::store::plan::plan(&snap, &op(uid), now()).unwrap();
        success_message(&snap, &op(uid), &planned.entry, now())
    };
    let env = checklist();
    assert_eq!(
        said(&env, "trip"),
        "cloned: \"trip\" and 2 items · u to undo"
    );
    assert_eq!(said(&env, "a"), "cloned · u to undo");
    assert_eq!(
        said(&weekly_step(true), "trip"),
        "cloned: \"trip\" and 1 item · u to undo",
        "history does not count"
    );
}

#[test]
fn a_clone_is_an_open_task_like_any_other() {
    let env = checklist();
    env.store().apply(&env.snap(), &op("trip"), now()).unwrap();
    let snap = env.snap();
    let i = snap
        .tasks
        .iter()
        .position(|t| t.summary == "trip" && t.uid != "trip")
        .unwrap();
    assert_eq!(snap.tasks[i].status, Status::Open);
    assert_eq!(snap.children(i).len(), 2);
    let uid = snap.tasks[i].uid.clone();
    env.store()
        .apply(&snap, &Op::Complete { uid }, later(1))
        .unwrap();
}
