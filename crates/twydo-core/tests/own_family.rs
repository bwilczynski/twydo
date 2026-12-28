//! Family operations on the new format (design sections 5 and 7): completing, reopening and
//! deleting a parent, a parent that repeats, and the worked example. Synthetic, dated 2027.

mod common;

use chrono::{DateTime, TimeZone, Utc};
use common::own::OwnEnv;
use twydo_core::admission;
use twydo_core::edit::{Change, Due, Op};
use twydo_core::store::fsio::VdirLock;
use twydo_core::store::{DrainOutcome, WriteError};

fn now() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2027, 1, 12, 8, 0, 0).unwrap()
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

fn complete(uid: &str) -> Op {
    Op::Complete { uid: uid.into() }
}

fn reopen(uid: &str) -> Op {
    Op::Reopen { uid: uid.into() }
}

fn delete(uid: &str) -> Op {
    Op::Delete { uid: uid.into() }
}

/// The value of the first line named `name`, after its parameters.
fn line(text: &str, name: &str) -> Option<String> {
    text.lines()
        .find(|l| l.starts_with(&format!("{name}:")) || l.starts_with(&format!("{name};")))
        .map(|l| l.split_once(':').unwrap().1.to_string())
}

/// A subtask of `p`.
fn sub(order: u32, body: &str) -> String {
    format!("RELATED-TO;RELTYPE=PARENT:p\nX-TWYDO-ORDER:{order}\n{body}")
}

const DONE: &str = "STATUS:COMPLETED\nCOMPLETED:20270102T090000Z\nPERCENT-COMPLETE:100\n";

fn every_file(env: &OwnEnv) -> Vec<(String, String)> {
    env.files()
        .into_iter()
        .map(|f| (f.clone(), env.file(&f)))
        .collect()
}

/// Every resource, as text, that is a completed copy of `of`.
fn copies_of(env: &OwnEnv, of: &str) -> Vec<String> {
    env.files()
        .into_iter()
        .map(|f| env.file(&f))
        .filter(|t| line(t, "X-TWYDO-COPY-OF").as_deref() == Some(of))
        .collect()
}

/// The one copy of `of`, whose parent link is `under` (none for a top-level one).
fn copy_under(env: &OwnEnv, of: &str, under: Option<&str>) -> String {
    let mut found: Vec<String> = copies_of(env, of)
        .into_iter()
        .filter(|t| line(t, "RELATED-TO").as_deref() == under)
        .collect();
    assert_eq!(found.len(), 1, "copies of {of} under {under:?}: {found:?}");
    found.remove(0)
}

fn apply(env: &OwnEnv, store: &mut common::store::Store, op: &Op, at: DateTime<Utc>) -> String {
    admission::check(&env.snap(), op, at).unwrap_or_else(|e| panic!("{op:?}: {e:?}"));
    store.apply(&env.snap(), op, at).unwrap()
}

/// A parent `p` with one subtask of each state: open, completed, completed with a rule,
/// cancelled and a completed copy.
fn every_state(parent: &str) -> OwnEnv {
    let exhausted = format!("{DONE}DUE;VALUE=DATE:20270105\nRRULE:FREQ=WEEKLY;COUNT=1;BYDAY=TU\n");
    OwnEnv::from_files(&[
        ("work", "p", &ics("p", parent)),
        (
            "work",
            "open",
            &ics("open", &sub(1, "DUE;VALUE=DATE:20270120\n")),
        ),
        (
            "work",
            "done",
            &ics("done", &sub(2, &format!("{DONE}DUE;VALUE=DATE:20270110\n"))),
        ),
        ("work", "ended", &ics("ended", &sub(3, &exhausted))),
        (
            "work",
            "cancelled",
            &ics(
                "cancelled",
                &sub(4, "STATUS:CANCELLED\nDUE;VALUE=DATE:20270111\n"),
            ),
        ),
        (
            "work",
            "copy",
            &ics("copy", &sub(5, &format!("{DONE}X-TWYDO-COPY-OF:open\n"))),
        ),
    ])
}

fn unchanged(env: &OwnEnv, before: &[(String, String)], uids: &[&str]) {
    for u in uids {
        let f = format!("work/{u}.ics");
        let was = &before.iter().find(|(p, _)| *p == f).unwrap().1;
        assert_eq!(&env.file(&f), was, "{u} must not change");
    }
}

// ---- complete parent ----

#[test]
fn complete_parent_completes_open_subtasks_only() {
    let env = every_state("DUE;VALUE=DATE:20270105\n");
    let before = every_file(&env);
    let mut store = env.store();
    apply(&env, &mut store, &complete("p"), later(1));
    assert_eq!(
        line(&env.file("work/p.ics"), "STATUS").as_deref(),
        Some("COMPLETED")
    );
    let open = env.file("work/open.ics");
    assert_eq!(line(&open, "STATUS").as_deref(), Some("COMPLETED"));
    assert_eq!(
        line(&open, "COMPLETED").as_deref(),
        Some("20270112T080100Z")
    );
    assert_eq!(line(&open, "DUE").as_deref(), Some("20270120"));
    unchanged(&env, &before, &["done", "ended", "cancelled", "copy"]);
    assert_eq!(env.files().len(), before.len(), "no file appears");
}

#[test]
fn parent_series_end_completes_open_subtasks_in_place() {
    let env = every_state("DUE;VALUE=DATE:20270105\nRRULE:FREQ=MONTHLY;BYMONTHDAY=5;COUNT=1\n");
    // An open repeating subtask is completed in place too, keeping its rule.
    std::fs::write(
        env.vdir.join("work/weekly.ics"),
        ics(
            "weekly",
            &sub(6, "DUE;VALUE=DATE:20270119\nRRULE:FREQ=WEEKLY;BYDAY=TU\n"),
        ),
    )
    .unwrap();
    let before = every_file(&env);
    let mut store = env.store();
    apply(&env, &mut store, &complete("p"), later(1));
    let p = env.file("work/p.ics");
    assert_eq!(line(&p, "STATUS").as_deref(), Some("COMPLETED"));
    assert_eq!(
        line(&p, "RRULE").as_deref(),
        Some("FREQ=MONTHLY;BYMONTHDAY=5;COUNT=1")
    );
    assert_eq!(line(&p, "DUE").as_deref(), Some("20270105"));
    for u in ["open", "weekly"] {
        assert_eq!(
            line(&env.file(&format!("work/{u}.ics")), "STATUS").as_deref(),
            Some("COMPLETED")
        );
    }
    let weekly = env.file("work/weekly.ics");
    assert_eq!(
        line(&weekly, "RRULE").as_deref(),
        Some("FREQ=WEEKLY;BYDAY=TU")
    );
    assert_eq!(line(&weekly, "DUE").as_deref(), Some("20270119"));
    unchanged(&env, &before, &["done", "ended", "cancelled", "copy"]);
    assert_eq!(env.files().len(), before.len(), "no copy is written");
}

// ---- reopen parent ----

#[test]
fn reopening_a_parent_reopens_every_completed_subtask() {
    let env = every_state(&format!("{DONE}DUE;VALUE=DATE:20270105\n"));
    let before = every_file(&env);
    let mut store = env.store();
    apply(&env, &mut store, &reopen("p"), later(1));
    assert_eq!(
        line(&env.file("work/p.ics"), "STATUS").as_deref(),
        Some("NEEDS-ACTION")
    );
    let done = env.file("work/done.ics");
    assert_eq!(line(&done, "STATUS").as_deref(), Some("NEEDS-ACTION"));
    assert_eq!(line(&done, "COMPLETED"), None);
    // The series that ended in place reopens with its rule and its COUNT.
    let ended = env.file("work/ended.ics");
    assert_eq!(line(&ended, "STATUS").as_deref(), Some("NEEDS-ACTION"));
    assert_eq!(line(&ended, "COMPLETED"), None);
    assert_eq!(
        line(&ended, "RRULE").as_deref(),
        Some("FREQ=WEEKLY;COUNT=1;BYDAY=TU")
    );
    assert_eq!(line(&ended, "DUE").as_deref(), Some("20270105"));
    unchanged(&env, &before, &["open", "cancelled", "copy"]);
}

#[test]
fn reopening_a_parent_with_only_open_subtasks_changes_only_the_parent() {
    let env = OwnEnv::from_files(&[
        ("work", "p", &ics("p", DONE)),
        ("work", "open", &ics("open", &sub(1, ""))),
    ]);
    let before = every_file(&env);
    let mut store = env.store();
    apply(&env, &mut store, &reopen("p"), later(1));
    unchanged(&env, &before, &["open"]);
    assert_eq!(
        line(&env.file("work/p.ics"), "STATUS").as_deref(),
        Some("NEEDS-ACTION")
    );
}

// ---- the parent repeats ----

#[test]
fn parent_repeats_per_member_state() {
    let env = every_state("DUE;VALUE=DATE:20270105\nRRULE:FREQ=MONTHLY;BYMONTHDAY=5\n");
    let before = every_file(&env);
    let mut store = env.store();
    apply(&env, &mut store, &complete("p"), later(1));
    let p = env.file("work/p.ics");
    assert_eq!(line(&p, "DUE").as_deref(), Some("20270205"));
    assert_eq!(line(&p, "STATUS"), None, "the parent is open");
    let p_copy = copy_under(&env, "p", None);
    let pc = line(&p_copy, "UID").unwrap();
    assert_eq!(line(&p_copy, "STATUS").as_deref(), Some("COMPLETED"));

    // Open: copied (completed now) and stays open, shifted by one month.
    let open = env.file("work/open.ics");
    assert_eq!(line(&open, "STATUS"), None, "still open");
    assert_eq!(line(&open, "DUE").as_deref(), Some("20270220"));
    let c = copy_under(&env, "open", Some(&pc));
    assert_eq!(line(&c, "STATUS").as_deref(), Some("COMPLETED"));
    assert_eq!(line(&c, "COMPLETED").as_deref(), Some("20270112T080100Z"));
    assert_eq!(line(&c, "DUE").as_deref(), Some("20270120"));
    assert_eq!(line(&c, "RRULE"), None);

    // Completed: copied (completion time kept), reopened and shifted.
    let done = env.file("work/done.ics");
    assert_eq!(line(&done, "STATUS").as_deref(), Some("NEEDS-ACTION"));
    assert_eq!(line(&done, "COMPLETED"), None);
    assert_eq!(line(&done, "DUE").as_deref(), Some("20270210"));
    let c = copy_under(&env, "done", Some(&pc));
    assert_eq!(line(&c, "STATUS").as_deref(), Some("COMPLETED"));
    assert_eq!(line(&c, "COMPLETED").as_deref(), Some("20270102T090000Z"));
    assert_eq!(line(&c, "DUE").as_deref(), Some("20270110"));

    // A completed series with a rule: copied, the live one stays completed.
    unchanged(&env, &before, &["ended", "copy"]);
    let c = copy_under(&env, "ended", Some(&pc));
    assert_eq!(line(&c, "STATUS").as_deref(), Some("COMPLETED"));
    assert_eq!(line(&c, "COMPLETED").as_deref(), Some("20270102T090000Z"));
    assert_eq!(line(&c, "RRULE"), None);
    assert_eq!(line(&c, "DUE").as_deref(), Some("20270105"));
    // Cancelled: copied as it is, reopened and shifted.
    let cancelled = env.file("work/cancelled.ics");
    assert_eq!(line(&cancelled, "STATUS").as_deref(), Some("NEEDS-ACTION"));
    assert_eq!(line(&cancelled, "DUE").as_deref(), Some("20270211"));
    let c = copy_under(&env, "cancelled", Some(&pc));
    assert_eq!(line(&c, "STATUS").as_deref(), Some("CANCELLED"));
    // The completed copy is not copied.
    assert!(copies_of(&env, "copy").is_empty());
    assert_eq!(env.files().len(), before.len() + 5);
    // The old copy keeps its place under the live parent.
    assert_eq!(
        line(&env.file("work/copy.ics"), "RELATED-TO").as_deref(),
        Some("p")
    );
}

#[test]
fn completed_repeating_child_in_both_parent_ops() {
    let child = format!("{DONE}DUE;VALUE=DATE:20270105\nRRULE:FREQ=WEEKLY;BYDAY=TU;COUNT=5\n");
    let env = OwnEnv::from_files(&[
        (
            "work",
            "p",
            &ics(
                "p",
                "DUE;VALUE=DATE:20270105\nRRULE:FREQ=MONTHLY;BYMONTHDAY=5\n",
            ),
        ),
        ("work", "c", &ics("c", &sub(1, &child))),
    ]);
    let was = env.file("work/c.ics");
    let mut store = env.store();
    apply(&env, &mut store, &complete("p"), later(1));
    assert_eq!(
        env.file("work/c.ics"),
        was,
        "stays completed when the parent repeats"
    );
    let copy = copy_under(
        &env,
        "c",
        Some(&line(&copy_under(&env, "p", None), "UID").unwrap()),
    );
    assert_eq!(line(&copy, "STATUS").as_deref(), Some("COMPLETED"));
    // A parent that is only completed and then reopened reopens it.
    let env = OwnEnv::from_files(&[
        ("work", "p", &ics("p", DONE)),
        ("work", "c", &ics("c", &sub(1, &child))),
    ]);
    let mut store = env.store();
    apply(&env, &mut store, &reopen("p"), later(1));
    let c = env.file("work/c.ics");
    assert_eq!(line(&c, "STATUS").as_deref(), Some("NEEDS-ACTION"));
    assert_eq!(
        line(&c, "RRULE").as_deref(),
        Some("FREQ=WEEKLY;BYDAY=TU;COUNT=5")
    );
}

#[test]
fn start_only_parent_shifts_dated_children() {
    let env = OwnEnv::from_files(&[
        (
            "work",
            "p",
            &ics(
                "p",
                "DTSTART;VALUE=DATE:20270105\nRRULE:FREQ=MONTHLY;BYMONTHDAY=5\n",
            ),
        ),
        (
            "work",
            "due",
            &ics("due", &sub(1, "DUE;VALUE=DATE:20270120\n")),
        ),
        (
            "work",
            "start",
            &ics("start", &sub(2, "DTSTART;VALUE=DATE:20270118\n")),
        ),
        ("work", "undated", &ics("undated", &sub(3, ""))),
    ]);
    let undated = env.file("work/undated.ics");
    let mut store = env.store();
    apply(&env, &mut store, &complete("p"), later(1));
    assert_eq!(
        line(&env.file("work/p.ics"), "DTSTART").as_deref(),
        Some("20270205")
    );
    assert_eq!(
        line(&env.file("work/due.ics"), "DUE").as_deref(),
        Some("20270220")
    );
    assert_eq!(
        line(&env.file("work/start.ics"), "DTSTART").as_deref(),
        Some("20270218")
    );
    // An undated step does not move: only the edit stamps and the occurrence stamp change.
    let kept = |t: &str| -> Vec<String> {
        t.lines()
            .filter(|l| {
                !["DTSTAMP:", "LAST-MODIFIED:", "X-TWYDO-OCCURRENCE:"]
                    .iter()
                    .any(|p| l.starts_with(p))
            })
            .map(str::to_string)
            .collect()
    };
    let now_undated = env.file("work/undated.ics");
    assert_eq!(kept(&now_undated), kept(&undated));
    // The undated step is still copied, and gets a stamp of its own.
    assert_eq!(copies_of(&env, "undated").len(), 1);
    let stamp = line(&now_undated, "X-TWYDO-OCCURRENCE");
    assert!(stamp.is_some());
    assert_ne!(stamp, line(&env.file("work/p.ics"), "X-TWYDO-OCCURRENCE"));
}

#[test]
fn second_tuesday_parent_shifts_a_member_by_one_month() {
    let env = OwnEnv::from_files(&[
        (
            "work",
            "p",
            &ics(
                "p",
                "DUE;VALUE=DATE:20270112\nRRULE:FREQ=MONTHLY;BYDAY=2TU\n",
            ),
        ),
        ("work", "m", &ics("m", &sub(1, "DUE;VALUE=DATE:20270120\n"))),
    ]);
    let mut store = env.store();
    apply(&env, &mut store, &complete("p"), later(1));
    assert_eq!(
        line(&env.file("work/p.ics"), "DUE").as_deref(),
        Some("20270209")
    );
    assert_eq!(
        line(&env.file("work/m.ics"), "DUE").as_deref(),
        Some("20270220")
    );
}

#[test]
fn a_member_keeps_its_remembered_start_day_through_the_step() {
    let body = "DUE;VALUE=DATE:20270131\nRRULE:FREQ=MONTHLY;BYMONTHDAY=-1\n";
    let m = sub(1, "DTSTART;VALUE=DATE:20270130\nDUE;VALUE=DATE:20270131\n");
    let env = OwnEnv::from_files(&[("work", "p", &ics("p", body)), ("work", "m", &ics("m", &m))]);
    let mut store = env.store();
    apply(&env, &mut store, &complete("p"), later(1));
    let m = env.file("work/m.ics");
    assert_eq!(line(&m, "DUE").as_deref(), Some("20270228"));
    assert_eq!(line(&m, "DTSTART").as_deref(), Some("20270227"));
    assert_eq!(line(&m, "X-TWYDO-START-DAY").as_deref(), Some("30"));
}

#[test]
fn weekly_parent_removes_the_remembered_start_day_of_a_member() {
    // A step by days moves the member by days, so a day remembered for month ends is dropped.
    let p = "DUE;VALUE=DATE:20270105\nRRULE:FREQ=WEEKLY;BYDAY=TU\n";
    let m = sub(
        1,
        "DTSTART;VALUE=DATE:20270130\nDUE;VALUE=DATE:20270131\nX-TWYDO-START-DAY:30\n",
    );
    let env = OwnEnv::from_files(&[("work", "p", &ics("p", p)), ("work", "m", &ics("m", &m))]);
    let mut store = env.store();
    apply(&env, &mut store, &complete("p"), later(1));
    let m = env.file("work/m.ics");
    assert_eq!(line(&m, "DUE").as_deref(), Some("20270207"));
    assert_eq!(line(&m, "DTSTART").as_deref(), Some("20270206"));
    assert_eq!(line(&m, "X-TWYDO-START-DAY"), None, "{m}");
}

#[test]
fn an_untouched_read_only_member_does_not_veto_the_op() {
    // A completed member with an RDATE is read-only, but a one-time parent's completion
    // leaves completed members alone.
    let ro = sub(2, &format!("{DONE}RDATE:20270401T100000Z\n"));
    let env = OwnEnv::from_files(&[
        ("work", "p", &ics("p", "DUE;VALUE=DATE:20270105\n")),
        (
            "work",
            "ok",
            &ics("ok", &sub(1, "DUE;VALUE=DATE:20270120\n")),
        ),
        ("work", "ro", &ics("ro", &ro)),
    ]);
    assert!(env.task("ro").blocked.is_some());
    let before = every_file(&env);
    let mut store = env.store();
    apply(&env, &mut store, &complete("p"), later(1));
    assert_eq!(
        line(&env.file("work/p.ics"), "STATUS").as_deref(),
        Some("COMPLETED")
    );
    assert_eq!(
        line(&env.file("work/ok.ics"), "STATUS").as_deref(),
        Some("COMPLETED")
    );
    unchanged(&env, &before, &["ro"]);
}

#[test]
fn repeating_parent_copies_every_live_subtask() {
    let env = every_state("DUE;VALUE=DATE:20270105\nRRULE:FREQ=MONTHLY;BYMONTHDAY=5\n");
    let mut store = env.store();
    apply(&env, &mut store, &complete("p"), later(1));
    let pc = line(&copy_under(&env, "p", None), "UID").unwrap();
    let under: Vec<String> = env
        .files()
        .into_iter()
        .map(|f| env.file(&f))
        .filter(|t| line(t, "RELATED-TO").as_deref() == Some(&pc))
        .collect();
    let mut of: Vec<String> = under
        .iter()
        .map(|t| line(t, "X-TWYDO-COPY-OF").unwrap())
        .collect();
    of.sort();
    assert_eq!(of, ["cancelled", "done", "ended", "open"]);
    for t in &under {
        let skipped = line(t, "X-TWYDO-COPY-OF").as_deref() == Some("cancelled");
        let want = if skipped { "CANCELLED" } else { "COMPLETED" };
        assert_eq!(line(t, "STATUS").as_deref(), Some(want));
        assert_eq!(line(t, "RELTYPE"), None);
    }
}

// ---- delete parent ----

#[test]
fn delete_parent_deletes_every_member_and_nothing_else() {
    let env = every_state("DUE;VALUE=DATE:20270105\n");
    let history = format!("{DONE}X-TWYDO-COPY-OF:p\n");
    std::fs::write(env.vdir.join("work/p1.ics"), ics("p1", &history)).unwrap();
    std::fs::write(
        env.vdir.join("work/p1c.ics"),
        ics(
            "p1c",
            &format!("RELATED-TO;RELTYPE=PARENT:p1\n{DONE}X-TWYDO-COPY-OF:open\n"),
        ),
    )
    .unwrap();
    let mut store = env.store();
    apply(&env, &mut store, &delete("p"), later(1));
    assert_eq!(env.files(), ["work/p1.ics", "work/p1c.ics"]);
}

#[test]
fn delete_parent_is_one_entry_and_undo_restores_every_byte() {
    let env = every_state("DUE;VALUE=DATE:20270105\n");
    let before = every_file(&env);
    let mut store = env.store();
    apply(&env, &mut store, &delete("p"), later(1));
    assert!(env.files().is_empty());
    store.undo_last(later(2)).unwrap();
    assert_eq!(every_file(&env), before);
    store.redo_last(later(3)).unwrap();
    assert!(env.files().is_empty());
}

// ---- refusals ----

#[test]
fn read_only_member_refuses_the_whole_op() {
    let ro = sub(2, "RDATE:20270401T100000Z\n");
    for op in [complete("p"), delete("p")] {
        let env = OwnEnv::from_files(&[
            (
                "work",
                "p",
                &ics(
                    "p",
                    "DUE;VALUE=DATE:20270105\nRRULE:FREQ=MONTHLY;BYMONTHDAY=5\n",
                ),
            ),
            ("work", "ok", &ics("ok", &sub(1, ""))),
            ("work", "ro", &ics("ro", &ro)),
        ]);
        let before = every_file(&env);
        let snap = env.snap();
        let c = admission::check(&snap, &op, now());
        let p = env.store().writer.plan(&snap, &op, now());
        // A repeating parent shifts and copies every open member, and a delete removes every
        // member, so the open read-only member is in the way of both.
        match (&op, c, p) {
            (Op::Delete { .. }, Err(c), Err(WriteError::Blocked(p))) => {
                assert!(c.0.contains("\"ro\""), "{}", c.0);
                assert_eq!(c.0, p.0);
            }
            (Op::Complete { .. }, Err(c), Err(WriteError::Blocked(p))) => {
                assert!(c.0.contains("\"ro\""), "{}", c.0);
                assert_eq!(c.0, p.0);
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(every_file(&env), before);
    }
}

#[test]
fn undo_after_a_child_was_added_to_the_copy_head() {
    let env = OwnEnv::from_files(&[
        (
            "work",
            "p",
            &ics(
                "p",
                "DUE;VALUE=DATE:20270105\nRRULE:FREQ=MONTHLY;BYMONTHDAY=5\n",
            ),
        ),
        ("work", "m", &ics("m", &sub(1, ""))),
    ]);
    let mut store = env.store();
    let id = apply(&env, &mut store, &complete("p"), later(1));
    let pc = line(&copy_under(&env, "p", None), "UID").unwrap();
    std::fs::write(
        env.vdir.join("work/late.ics"),
        ics(
            "late",
            &format!("RELATED-TO;RELTYPE=PARENT:{pc}\nX-TWYDO-ORDER:9\n"),
        ),
    )
    .unwrap();
    let files = every_file(&env);
    let err = store.undo(&id, later(2)).unwrap_err();
    assert!(matches!(err, WriteError::Stale(_)), "{err:?}");
    assert_eq!(every_file(&env), files);
}

// ---- the worked example (section 7) ----

#[test]
fn the_worked_example() {
    let env = OwnEnv::from_files(&[
        (
            "work",
            "p",
            &ics(
                "p",
                "DUE;VALUE=DATE:20270105\nRRULE:FREQ=MONTHLY;BYMONTHDAY=5\n",
            ),
        ),
        (
            "work",
            "s",
            &ics(
                "s",
                &sub(1, "DUE;VALUE=DATE:20270105\nRRULE:FREQ=WEEKLY;BYDAY=TU\n"),
            ),
        ),
    ]);
    let mut store = env.store();

    // 1. S completed twice: S'1 and S'2 under P, S advanced twice.
    apply(&env, &mut store, &complete("s"), later(1));
    apply(&env, &mut store, &complete("s"), later(2));
    let s = env.file("work/s.ics");
    assert_eq!(line(&s, "DUE").as_deref(), Some("20270119"));
    assert_eq!(copies_of(&env, "s").len(), 2);
    for c in copies_of(&env, "s") {
        assert_eq!(line(&c, "RELATED-TO").as_deref(), Some("p"));
        assert_eq!(line(&c, "STATUS").as_deref(), Some("COMPLETED"));
    }
    let after_1 = every_file(&env);
    let history_1: Vec<(String, String)> = after_1
        .iter()
        .filter(|(_, t)| line(t, "X-TWYDO-COPY-OF").as_deref() == Some("s"))
        .cloned()
        .collect();
    assert_eq!(history_1.len(), 2);

    // 2. P completed: P'1 with S'' under it, P advanced, S shifted by one month, S'1 and S'2
    //    stay under P.
    apply(&env, &mut store, &complete("p"), later(3));
    let p1 = line(&copy_under(&env, "p", None), "UID").unwrap();
    assert_eq!(
        line(&env.file("work/p.ics"), "DUE").as_deref(),
        Some("20270205")
    );
    assert_eq!(
        line(&env.file("work/s.ics"), "DUE").as_deref(),
        Some("20270219")
    );
    assert_eq!(line(&env.file("work/s.ics"), "STATUS"), None, "S is open");
    let s_under_p1 = copy_under(&env, "s", Some(&p1));
    assert_eq!(line(&s_under_p1, "DUE").as_deref(), Some("20270119"));
    assert_eq!(
        line(&s_under_p1, "COMPLETED").as_deref(),
        Some("20270112T080300Z"),
        "S'' is completed at the time of the operation"
    );
    assert_eq!(copy_under_count(&env, "s", "p"), 2);
    // S'1 and S'2 are byte for byte what they were.
    for (path, text) in &history_1 {
        assert_eq!(&env.file(path), text, "{path} must not change");
    }
    let after_2 = every_file(&env);

    // 3. P completed again: P'2 with S''' under it; nothing else changes.
    apply(&env, &mut store, &complete("p"), later(4));
    assert_eq!(
        line(&env.file("work/p.ics"), "DUE").as_deref(),
        Some("20270305")
    );
    assert_eq!(
        line(&env.file("work/s.ics"), "DUE").as_deref(),
        Some("20270319")
    );
    assert_eq!(copies_of(&env, "p").len(), 2);
    assert_eq!(copies_of(&env, "s").len(), 4);
    assert_eq!(copy_under_count(&env, "s", "p"), 2);
    // S'1, S'2, P'1 and S'' are byte for byte what they were after step 2.
    let p1_path = after_2
        .iter()
        .find(|(_, t)| line(t, "UID").as_deref() == Some(p1.as_str()))
        .unwrap()
        .0
        .clone();
    let s2_path = after_2
        .iter()
        .find(|(_, t)| *t == s_under_p1)
        .unwrap()
        .0
        .clone();
    let kept: Vec<&(String, String)> = after_2
        .iter()
        .filter(|(f, _)| f != "work/p.ics" && f != "work/s.ics")
        .collect();
    assert_eq!(kept.len(), 4, "S'1, S'2, P'1 and S''");
    assert!(kept.iter().any(|(f, _)| *f == p1_path) && kept.iter().any(|(f, _)| *f == s2_path));
    for (path, text) in kept {
        assert_eq!(&env.file(path), text, "{path} must not change");
    }
    let after_3 = every_file(&env);

    // 4. Undo of step 3, then step 2: P and S come back byte for byte.
    store.undo_last(later(5)).unwrap();
    assert_eq!(every_file(&env), after_2);
    store.undo_last(later(6)).unwrap();
    assert_eq!(every_file(&env), after_1);
    // Redo both.
    store.redo_last(later(7)).unwrap();
    assert_eq!(every_file(&env), after_2);
    store.redo_last(later(8)).unwrap();
    assert_eq!(every_file(&env), after_3);

    // 5. Delete P: S, S'1 and S'2 go; P'1, P'2 and their children stay.
    let p2 = copies_of(&env, "p")
        .into_iter()
        .map(|t| line(&t, "UID").unwrap())
        .find(|u| *u != p1)
        .unwrap();
    apply(&env, &mut store, &delete("p"), later(9));
    let rest: Vec<String> = env
        .files()
        .into_iter()
        .map(|f| line(&env.file(&f), "UID").unwrap())
        .collect();
    assert_eq!(rest.len(), 4, "{rest:?}");
    assert!(rest.contains(&p1) && rest.contains(&p2));
    for uid in [&p1, &p2] {
        let kids = env
            .files()
            .into_iter()
            .filter(|f| line(&env.file(f), "RELATED-TO").as_deref() == Some(uid.as_str()))
            .count();
        assert_eq!(kids, 1, "{uid} keeps its child");
    }
}

/// How many copies of `of` hang from `under`.
fn copy_under_count(env: &OwnEnv, of: &str, under: &str) -> usize {
    copies_of(env, of)
        .into_iter()
        .filter(|t| line(t, "RELATED-TO").as_deref() == Some(under))
        .count()
}

// ---- move, reparent and save with a move ----

fn mv(uid: &str, to: &str) -> Op {
    Op::Move {
        uid: uid.into(),
        to: to.into(),
    }
}

fn journal_len(env: &OwnEnv) -> usize {
    twydo_core::store::journal::Journal::open(&env.state)
        .unwrap()
        .list()
        .unwrap()
        .len()
}

/// A family `p` in "work" with an open subtask `s`, its completed copy `sc`, a cancelled
/// subtask `c`, a bare-parent child `b` that `s` names as a sibling, a top-level copy `pc` of
/// `p`, and a link to a task outside the family. "home" is empty.
fn family() -> OwnEnv {
    let env = OwnEnv::from_files(&[
        ("work", "p", &ics("p", "DUE;VALUE=DATE:20270105\n")),
        (
            "work",
            "s",
            &ics(
                "s",
                &sub(
                    1,
                    "RELATED-TO;RELTYPE=SIBLING:b\nRELATED-TO;RELTYPE=SIBLING:outside\n",
                ),
            ),
        ),
        (
            "work",
            "sc",
            &ics("sc", &sub(2, &format!("{DONE}X-TWYDO-COPY-OF:s\n"))),
        ),
        ("work", "c", &ics("c", &sub(3, "STATUS:CANCELLED\n"))),
        ("work", "b", &ics("b", "RELATED-TO:p\nX-TWYDO-ORDER:4\n")),
        (
            "work",
            "pc",
            &ics("pc", &format!("{DONE}X-TWYDO-COPY-OF:p\n")),
        ),
        ("work", "outside", &ics("outside", "")),
    ]);
    std::fs::create_dir_all(env.vdir.join("home")).unwrap();
    env
}

/// The resource in `list` whose summary (the UID it had) is `was`.
fn moved_file(env: &OwnEnv, list: &str, was: &str) -> String {
    let found: Vec<String> = env
        .files()
        .into_iter()
        .filter(|f| f.starts_with(&format!("{list}/")))
        .map(|f| env.file(&f))
        .filter(|t| line(t, "SUMMARY").as_deref() == Some(was))
        .collect();
    assert_eq!(found.len(), 1, "{was} in {list}: {found:?}");
    found.into_iter().next().unwrap()
}

#[test]
fn move_family_relinks_inside_the_set() {
    let env = family();
    let before = journal_len(&env);
    let outside = env.file("work/outside.ics");
    let pc = env.file("work/pc.ics");
    let mut store = env.store();
    apply(&env, &mut store, &mv("p", "home"), later(1));
    assert_eq!(journal_len(&env), before + 1, "one entry");
    // The family moved; only the history copy and the unrelated task stayed.
    assert_eq!(
        env.files()
            .iter()
            .filter(|f| f.starts_with("home/"))
            .count(),
        5
    );
    assert_eq!(
        env.files()
            .iter()
            .filter(|f| f.starts_with("work/"))
            .collect::<Vec<_>>(),
        ["work/outside.ics", "work/pc.ics"]
    );
    assert_eq!(env.file("work/outside.ics"), outside);
    assert_eq!(env.file("work/pc.ics"), pc, "its earlier copy is untouched");
    let uid = |was: &str| line(&moved_file(&env, "home", was), "UID").unwrap();
    let (p, s, sc, c, b) = (uid("p"), uid("s"), uid("sc"), uid("c"), uid("b"));
    for (was, new) in [("p", &p), ("s", &s), ("sc", &sc), ("c", &c), ("b", &b)] {
        assert_ne!(new, was, "{was} gets a new UID");
    }
    let rel = |was: &str| line(&moved_file(&env, "home", was), "RELATED-TO");
    for was in ["s", "sc", "c", "b"] {
        assert_eq!(rel(was).as_deref(), Some(p.as_str()), "{was} follows p");
    }
    let text = moved_file(&env, "home", "s");
    assert!(
        text.contains(&format!("RELATED-TO;RELTYPE=SIBLING:{b}\r\n")),
        "{text}"
    );
    assert!(
        text.contains("RELATED-TO;RELTYPE=SIBLING:outside\r\n"),
        "a link to a file outside the set is kept: {text}"
    );
    assert!(
        text.contains(&format!("RELATED-TO;RELTYPE=PARENT:{p}\r\n")),
        "{text}"
    );
    assert_eq!(
        line(&moved_file(&env, "home", "sc"), "X-TWYDO-COPY-OF").as_deref(),
        Some(s.as_str()),
        "a subtask copy follows its subtask"
    );
    // The family still reads as one.
    let snap = env.snap();
    assert_eq!(snap.children(snap.find(&p).unwrap()).len(), 4);
}

#[test]
fn move_subtask_alone() {
    let env = family();
    let mut store = env.store();
    apply(&env, &mut store, &mv("s", "home"), later(1));
    assert!(!env.exists("work/s.ics"));
    let text = moved_file(&env, "home", "s");
    assert_ne!(line(&text, "UID").as_deref(), Some("s"));
    assert_eq!(line(&text, "X-TWYDO-ORDER"), None, "no rank");
    assert!(!text.contains("RELTYPE=PARENT"), "no parent link: {text}");
    assert!(
        text.contains("RELATED-TO;RELTYPE=SIBLING:b\r\n"),
        "other links stay: {text}"
    );
    // Its copy stays under the old parent as history.
    assert_eq!(
        line(&env.file("work/sc.ics"), "X-TWYDO-COPY-OF").as_deref(),
        Some("s")
    );
    assert_eq!(
        line(&env.file("work/sc.ics"), "RELATED-TO").as_deref(),
        Some("p")
    );
    let t = env.task(&line(&text, "UID").unwrap());
    assert!(t.parent.is_none());
    assert_eq!(t.collection, "home");
}

#[test]
fn an_orphan_is_read_only_and_is_not_moved() {
    // Section 10: a missing parent is shown top-level and read-only, so the task cannot
    // be moved alone to shed its dangling link; the check and the planner both refuse it.
    let env = OwnEnv::from_files(&[(
        "work",
        "o",
        &ics("o", "RELATED-TO;RELTYPE=PARENT:gone\nX-TWYDO-ORDER:3\n"),
    )]);
    std::fs::create_dir_all(env.vdir.join("home")).unwrap();
    assert!(env.task("o").parent.is_none(), "shown at the top level");
    let before = every_file(&env);
    let op = mv("o", "home");
    let c = admission::check(&env.snap(), &op, now()).unwrap_err();
    assert_eq!(c.0, "parent not found");
    let Err(WriteError::Blocked(p)) = env.store().writer.plan(&env.snap(), &op, now()) else {
        panic!("the planner must refuse as well");
    };
    assert_eq!(p.0, c.0);
    assert_eq!(every_file(&env), before);
}

#[test]
fn undo_of_a_subtask_moved_alone_is_guarded_by_the_old_parent() {
    let env = family();
    let before = every_file(&env);
    let mut store = env.store();
    apply(&env, &mut store, &mv("s", "home"), later(1));
    // A subtask arrived under the old parent: the undo would reorder a changed family.
    std::fs::write(
        env.vdir.join("work/late.ics"),
        ics("late", "RELATED-TO;RELTYPE=PARENT:p\nX-TWYDO-ORDER:9\n"),
    )
    .unwrap();
    let files = every_file(&env);
    let err = store.undo_last(later(2)).unwrap_err();
    assert!(matches!(err, WriteError::Stale(_)), "{err:?}");
    assert_eq!(every_file(&env), files, "a refused undo writes nothing");
    // Without it the undo restores the subtask byte for byte, and redo moves it again.
    std::fs::remove_file(env.vdir.join("work/late.ics")).unwrap();
    store.undo_last(later(3)).unwrap();
    assert_eq!(every_file(&env), before);
    store.redo_last(later(4)).unwrap();
    assert!(!env.exists("work/s.ics"));
    assert_eq!(
        env.files()
            .iter()
            .filter(|f| f.starts_with("home/"))
            .count(),
        1
    );
}

#[test]
fn same_list_move_refused() {
    let env = family();
    let err = admission::check(&env.snap(), &mv("p", "work"), now()).unwrap_err();
    assert!(err.0.contains("already in that list"), "{err:?}");
    assert!(admission::check(&env.snap(), &mv("p", "nowhere"), now()).is_err());
}

#[test]
fn indent_and_outdent_keep_the_uid() {
    let env = OwnEnv::from_files(&[
        ("work", "p", &ics("p", "")),
        (
            "work",
            "s",
            &ics(
                "s",
                &sub(1, "DUE;VALUE=DATE:20270120\nRELATED-TO;RELTYPE=SIBLING:q\n"),
            ),
        ),
        (
            "work",
            "q",
            &ics(
                "q",
                "DUE;VALUE=DATE:20270121\nRELATED-TO;RELTYPE=SIBLING:s\n",
            ),
        ),
        ("work", "p2", &ics("p2", "")),
    ]);
    let mut store = env.store();
    let reparent = |uid: &str, parent: Option<&str>| Op::Reparent {
        uid: uid.into(),
        collection: "work".into(),
        parent: parent.map(String::from),
    };
    // Indent q under p: it becomes the last subtask, its UID and due date kept.
    apply(&env, &mut store, &reparent("q", Some("p")), later(1));
    let q = env.file("work/q.ics");
    assert_eq!(line(&q, "UID").as_deref(), Some("q"));
    assert!(q.contains("RELATED-TO;RELTYPE=PARENT:p\r\n"), "{q}");
    assert!(
        q.contains("RELATED-TO;RELTYPE=SIBLING:s\r\n"),
        "indenting keeps the other link: {q}"
    );
    assert_eq!(line(&q, "X-TWYDO-ORDER").as_deref(), Some("2"));
    assert_eq!(line(&q, "DUE").as_deref(), Some("20270121"));
    // Outdent s: the parent link and the rank go, the sibling link stays.
    apply(&env, &mut store, &reparent("s", None), later(2));
    let s = env.file("work/s.ics");
    assert_eq!(line(&s, "UID").as_deref(), Some("s"));
    assert!(!s.contains("RELTYPE=PARENT"), "{s}");
    assert_eq!(line(&s, "X-TWYDO-ORDER"), None);
    assert!(s.contains("RELATED-TO;RELTYPE=SIBLING:q\r\n"), "{s}");
    assert_eq!(line(&s, "DUE").as_deref(), Some("20270120"));
    // Indent s under p2: the link is replaced where it was, rank 1.
    apply(&env, &mut store, &reparent("s", Some("p2")), later(3));
    let s = env.file("work/s.ics");
    assert!(s.contains("RELATED-TO;RELTYPE=PARENT:p2\r\n"), "{s}");
    assert_eq!(line(&s, "X-TWYDO-ORDER").as_deref(), Some("1"));
    // Moving it between parents replaces the link in place, a bare one stays bare.
    let env = OwnEnv::from_files(&[
        ("work", "p", &ics("p", "")),
        ("work", "p2", &ics("p2", "")),
        ("work", "b", &ics("b", "RELATED-TO:p\nX-TWYDO-ORDER:1\n")),
    ]);
    let mut store = env.store();
    apply(&env, &mut store, &reparent("b", Some("p2")), later(1));
    let b = env.file("work/b.ics");
    assert_eq!(line(&b, "RELATED-TO").as_deref(), Some("p2"));
    assert!(!b.contains("RELTYPE"), "{b}");
    assert_eq!(line(&b, "X-TWYDO-ORDER").as_deref(), Some("1"));
}

#[test]
fn save_with_move() {
    let env = family();
    let before = journal_len(&env);
    let mut store = env.store();
    let op = Op::Save {
        uid: "p".into(),
        changes: vec![twydo_core::edit::Change::Summary("renamed".into())],
        to: Some("home".into()),
    };
    apply(&env, &mut store, &op, later(1));
    assert_eq!(journal_len(&env), before + 1, "one entry");
    assert!(!env.exists("work/p.ics"));
    let text = moved_file(&env, "home", "renamed");
    let p = line(&text, "UID").unwrap();
    assert_ne!(p, "p");
    assert_eq!(
        line(&moved_file(&env, "home", "s"), "RELATED-TO").as_deref(),
        Some(p.as_str())
    );
    // One undo puts everything back, the edit included.
    store.undo_last(later(2)).unwrap();
    assert!(env.exists("work/p.ics"));
    assert_eq!(
        line(&env.file("work/p.ics"), "SUMMARY").as_deref(),
        Some("p")
    );
    assert!(env.files().iter().all(|f| !f.starts_with("home/")));
}

#[test]
fn undo_of_a_family_move_restores_every_file() {
    let env = family();
    let before = every_file(&env);
    let mut store = env.store();
    apply(&env, &mut store, &mv("p", "home"), later(1));
    store.undo_last(later(2)).unwrap();
    for (f, text) in &before {
        assert_eq!(&env.file(f), text, "{f}");
    }
    assert!(env.files().iter().all(|f| !f.starts_with("home/")));
}

#[test]
fn a_move_killed_mid_apply_is_rolled_forward_to_one_copy_of_each_task() {
    let start = family();
    let planned = start
        .store()
        .writer
        .plan(&start.snap(), &mv("p", "home"), later(1))
        .unwrap()
        .entry;
    let n = planned.writes.len();
    assert!(n >= 10, "five creates and five removes: {n}");
    for k in 0..=n {
        let env = family();
        let id = env.crash_during(&planned, k, later(1));
        if k > 0 && k < n {
            // Mid-way the family really is half there: some task exists twice or not at all.
            let names = summaries(&env);
            assert!(
                names.len() != 7 || has_duplicate(&names),
                "k={k}: {names:?}"
            );
        }
        let (_store, report) = common::store::Store::open(&env.cfg).unwrap();
        assert_eq!(report.resumed, [id], "k={k}: {:?}", report.stuck);
        let names = summaries(&env);
        assert!(!has_duplicate(&names), "k={k}: {names:?}");
        assert_eq!(names.len(), 7, "k={k}: {names:?}");
        // Exactly what a clean move writes.
        for w in &planned.writes {
            match &w.after {
                Some(text) => assert_eq!(&env.file(&w.path), text, "k={k} {}", w.path),
                None => assert!(!env.exists(&w.path), "k={k} {}", w.path),
            }
        }
    }
}

fn summaries(env: &OwnEnv) -> Vec<String> {
    let mut v: Vec<String> = env
        .files()
        .into_iter()
        .map(|f| line(&env.file(&f), "SUMMARY").unwrap())
        .collect();
    v.sort();
    v
}

fn has_duplicate(sorted: &[String]) -> bool {
    sorted.windows(2).any(|w| w[0] == w[1])
}

// ---- a moved occurrence in a family ----

const LAST_DAY: &str = "RRULE:FREQ=MONTHLY;BYMONTHDAY=-1\n";

/// A series due of 31 December 2026 kept for the due written `due`.
fn series(due: &str) -> String {
    format!("X-TWYDO-SERIES-DUE;VALUE=DATE;X-TWYDO-FOR={due}:20261231\n")
}

/// A property left behind by a due that changed again: it does not count.
const STALE: &str = "X-TWYDO-SERIES-DUE;VALUE=DATE;X-TWYDO-FOR=20200101:20261231\n";

#[test]
fn subtasks_step_from_the_series() {
    let parent = format!("DUE;VALUE=DATE:20270102\n{LAST_DAY}{}", series("20270102"));
    let env = OwnEnv::from_files(&[
        ("work", "p", &ics("p", &parent)),
        ("work", "s", &ics("s", &sub(1, "DUE;VALUE=DATE:20261220\n"))),
    ]);
    let mut store = env.store();
    apply(&env, &mut store, &complete("p"), later(1));
    assert_eq!(
        line(&env.file("work/p.ics"), "DUE").as_deref(),
        Some("20270131")
    );
    assert_eq!(
        line(&env.file("work/s.ics"), "DUE").as_deref(),
        Some("20270120")
    );
}

#[test]
fn a_moved_subtask_returns_then_steps() {
    let weekly = "DUE;VALUE=DATE:20261227\nRRULE:FREQ=WEEKLY;BYDAY=FR;COUNT=5\n\
                  X-TWYDO-SERIES-DUE;VALUE=DATE;X-TWYDO-FOR=20261227:20261225\n";
    let env = OwnEnv::from_files(&[
        (
            "work",
            "p",
            &ics("p", &format!("DUE;VALUE=DATE:20261231\n{LAST_DAY}")),
        ),
        ("work", "s", &ics("s", &sub(1, weekly))),
    ]);
    let mut store = env.store();
    apply(&env, &mut store, &complete("p"), later(1));
    let s = env.file("work/s.ics");
    assert_eq!(line(&s, "DUE").as_deref(), Some("20270125"));
    assert_eq!(line(&s, "X-TWYDO-SERIES-DUE"), None);
    assert_eq!(
        line(&s, "RRULE").as_deref(),
        Some("FREQ=WEEKLY;BYDAY=FR;COUNT=5")
    );
    let copy = copy_under(
        &env,
        "s",
        Some(&line(&copy_under(&env, "p", None), "UID").unwrap()),
    );
    assert_eq!(line(&copy, "DUE").as_deref(), Some("20261227"));
    assert_eq!(line(&copy, "X-TWYDO-SERIES-DUE"), None);
}

/// A due off the rule's day: the next one is in the same month, a step of no months.
const ZERO_STEP: &str = "DUE;VALUE=DATE:20270105\nRRULE:FREQ=MONTHLY;BYMONTHDAY=20\n";

#[test]
fn a_moved_subtask_returns_even_when_the_step_is_zero() {
    let weekly = "DTSTART:20261221T000000\nDUE:20261227T170000\nRRULE:FREQ=WEEKLY;BYDAY=FR\n\
                  X-TWYDO-SERIES-DUE;VALUE=DATE;X-TWYDO-FOR=20261227T170000:20261225\n";
    let env = OwnEnv::from_files(&[
        ("work", "p", &ics("p", ZERO_STEP)),
        ("work", "s", &ics("s", &sub(1, weekly))),
    ]);
    let mut store = env.store();
    apply(&env, &mut store, &complete("p"), later(1));
    let s = env.file("work/s.ics");
    assert!(s.contains("DTSTART;VALUE=DATE:20261221\r\n"), "{s}");
    assert!(s.contains("DUE;VALUE=DATE:20261225\r\n"), "{s}");
    assert_eq!(line(&s, "X-TWYDO-SERIES-DUE"), None);
}

#[test]
fn ignored_properties_go_on_completion() {
    let stale_due = format!("DUE;VALUE=DATE:20270110\n{STALE}");
    // A one-time task, a series that ends in place and a subtask completed with its parent.
    let env = OwnEnv::from_files(&[
        ("work", "once", &ics("once", &stale_due)),
        (
            "work",
            "last",
            &ics("last", &format!("{stale_due}RRULE:FREQ=DAILY;COUNT=1\n")),
        ),
        ("work", "p", &ics("p", "")),
        (
            "work",
            "s",
            &ics("s", &sub(1, &format!("{stale_due}RRULE:FREQ=DAILY\n"))),
        ),
    ]);
    let mut store = env.store();
    for uid in ["once", "last", "p"] {
        apply(&env, &mut store, &complete(uid), later(1));
    }
    for uid in ["once", "last", "s"] {
        let t = env.file(&format!("work/{uid}.ics"));
        assert_eq!(line(&t, "STATUS").as_deref(), Some("COMPLETED"), "{uid}");
        assert_eq!(line(&t, "X-TWYDO-SERIES-DUE"), None, "{uid}");
    }

    // A member the step does not move; an ended one keeps its bytes.
    let ended = format!("{DONE}{stale_due}RRULE:FREQ=DAILY;COUNT=1\n");
    let env = OwnEnv::from_files(&[
        ("work", "p", &ics("p", ZERO_STEP)),
        ("work", "still", &ics("still", &sub(1, &stale_due))),
        ("work", "ended", &ics("ended", &sub(2, &ended))),
    ]);
    let before = every_file(&env);
    let mut store = env.store();
    apply(&env, &mut store, &complete("p"), later(1));
    let still = env.file("work/still.ics");
    assert_eq!(line(&still, "DUE").as_deref(), Some("20270110"));
    assert_eq!(line(&still, "X-TWYDO-SERIES-DUE"), None);
    unchanged(&env, &before, &["ended"]);
}

#[test]
fn a_moved_subtask_completed_in_place_reopens_with_both_dates() {
    let moved = format!("DUE;VALUE=DATE:20261228\n{LAST_DAY}{}", series("20261228"));
    let env = OwnEnv::from_files(&[
        ("work", "p", &ics("p", "")),
        ("work", "s", &ics("s", &sub(1, &moved))),
    ]);
    let kept = |t: &str| {
        assert_eq!(line(t, "DUE").as_deref(), Some("20261228"), "{t}");
        assert_eq!(
            line(t, "X-TWYDO-SERIES-DUE").as_deref(),
            Some("20261231"),
            "{t}"
        );
    };
    let mut store = env.store();
    apply(&env, &mut store, &complete("p"), later(1));
    let s = env.file("work/s.ics");
    assert_eq!(line(&s, "STATUS").as_deref(), Some("COMPLETED"));
    kept(&s);
    apply(&env, &mut store, &reopen("p"), later(2));
    let s = env.file("work/s.ics");
    assert_eq!(line(&s, "STATUS").as_deref(), Some("NEEDS-ACTION"));
    kept(&s);
}

#[test]
fn a_zero_step_keeps_the_date_line() {
    // Completed early, seven days from today is the due the parent already has.
    let p = "DUE;VALUE=DATE:20270119\nRRULE:FREQ=WEEKLY\nX-TWYDO-REPEAT-FROM:COMPLETION\n";
    let line = "DUE;VALUE=DATE-TIME:20270120T090000";
    let m = sub(1, &format!("{line}\n"));
    let env = OwnEnv::from_files(&[("work", "p", &ics("p", p)), ("work", "m", &ics("m", &m))]);
    let mut store = env.store();
    apply(&env, &mut store, &complete("p"), later(1));
    let m = env.file("work/m.ics");
    assert!(m.contains(&format!("{line}\r\n")), "{m}");
    assert!(m.contains("X-TWYDO-OCCURRENCE:"), "{m}");

    // The parameter stays with another time, goes with a date and is not added back.
    let at = |day| chrono::NaiveDate::from_ymd_opt(2027, 1, day).unwrap();
    for (due, want) in [
        (
            Due::Time(at(21).and_hms_opt(10, 0, 0).unwrap()),
            "DUE;VALUE=DATE-TIME:20270121T100000",
        ),
        (Due::Date(at(22)), "DUE;VALUE=DATE:20270122"),
        (
            Due::Time(at(23).and_hms_opt(11, 0, 0).unwrap()),
            "DUE:20270123T110000",
        ),
    ] {
        let op = Op::Edit {
            uid: "m".into(),
            changes: vec![Change::Due(Some(due))],
        };
        apply(&env, &mut store, &op, later(2));
        let m = env.file("work/m.ics");
        assert!(m.contains(&format!("{want}\r\n")), "{want}: {m}");
    }
}

// ---- a subtask whose state changed before the write ----

/// Give `uid` the state lines `body`, as a sync would.
fn resync(env: &OwnEnv, uid: &str, order: u32, body: &str) {
    let path = env.vdir.join(format!("work/{uid}.ics"));
    std::fs::write(path, ics(uid, &sub(order, body))).unwrap();
}

#[test]
fn a_subtask_that_another_device_reopened_is_not_left_open_under_a_completed_parent() {
    for parent in ["", "DUE;VALUE=DATE:20270105\nRRULE:FREQ=WEEKLY;COUNT=1\n"] {
        let env = every_state(parent);
        let snap = env.snap();
        resync(&env, "done", 2, "");
        let before = every_file(&env);
        let err = env.store().apply(&snap, &complete("p"), now()).unwrap_err();
        assert!(matches!(err, WriteError::Stale(_)), "{err:?}");
        assert_eq!(every_file(&env), before);
    }
}

#[test]
fn a_waiting_family_write_is_refused_when_a_sync_changes_what_it_passes_over() {
    let open_parent = every_state("");
    let done_parent = every_state(DONE);
    for (env, op, uid, state) in [
        (&open_parent, complete("p"), "done", ""),
        (&done_parent, reopen("p"), "open", DONE),
    ] {
        let mut store = env.store();
        let held = VdirLock::exclusive(&env.state).unwrap();
        store.submit(&env.snap(), &op, "p", "test", now()).unwrap();
        resync(env, uid, 1, state);
        let before = every_file(env);
        drop(held);
        let drained = store.drain(later(1)).unwrap();
        let refused = matches!(drained[0].outcome, DrainOutcome::Refused(_));
        assert!(refused, "{op:?}: {drained:?}");
        assert_eq!(every_file(env), before, "{op:?}");
    }
}

#[test]
fn other_changes_to_a_subtask_that_is_passed_over_do_not_refuse_the_write() {
    let env = every_state("");
    let snap = env.snap();
    resync(&env, "done", 2, &format!("{DONE}DESCRIPTION:a new note\n"));
    std::fs::remove_file(env.vdir.join("work/ended.ics")).unwrap();
    env.store().apply(&snap, &complete("p"), now()).unwrap();
    assert_eq!(
        line(&env.file("work/open.ics"), "STATUS").as_deref(),
        Some("COMPLETED")
    );
}
