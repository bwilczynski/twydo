//! Family operations on the new format (design sections 5 and 7): completing, reopening and
//! deleting a parent, a parent that repeats, and the worked example. Synthetic, dated 2027.

mod common;

use chrono::{DateTime, TimeZone, Utc};
use common::own::OwnEnv;
use twydo_core::compat::Matrix;
use twydo_core::config::WriteMode;
use twydo_core::edit::Op;
use twydo_core::gate;
use twydo_core::store::WriteError;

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
    gate::check_at(&env.snap(), Matrix::embedded(), WriteMode::Verified, op, at)
        .unwrap_or_else(|e| panic!("{op:?}: {e:?}"));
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
    unchanged(&env, &before, &["ended", "cancelled", "copy"]);
    let c = copy_under(&env, "ended", Some(&pc));
    assert_eq!(line(&c, "STATUS").as_deref(), Some("COMPLETED"));
    assert_eq!(line(&c, "COMPLETED").as_deref(), Some("20270102T090000Z"));
    assert_eq!(line(&c, "RRULE"), None);
    assert_eq!(line(&c, "DUE").as_deref(), Some("20270105"));
    // The completed copy and the cancelled subtask are not copied.
    assert!(copies_of(&env, "copy").is_empty());
    assert!(copies_of(&env, "cancelled").is_empty());
    assert_eq!(env.files().len(), before.len() + 4);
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
    assert_eq!(
        env.file("work/undated.ics"),
        undated,
        "an undated step does not move"
    );
    // The undated step is still copied.
    assert_eq!(copies_of(&env, "undated").len(), 1);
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
    assert_eq!(of, ["done", "ended", "open"]);
    for t in &under {
        assert_eq!(line(t, "STATUS").as_deref(), Some("COMPLETED"));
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
        let c = gate::check_at(&snap, Matrix::embedded(), WriteMode::Verified, &op, now());
        let p = env.store().writer.plan(&snap, &op, now());
        // Completing leaves a read-only member that is not changed alone; a delete never does.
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
    assert_eq!(copy_under_count(&env, "s", "p"), 2);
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
