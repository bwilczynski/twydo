//! Admission on the new format (`gate::check` on a new-format snapshot).

use std::fs;
use std::path::Path;

use chrono::{DateTime, TimeZone, Utc};
use chrono_tz::Tz;
use twydo_core::compat::Matrix;
use twydo_core::config::{Config, StorageFormat, WriteMode};
use twydo_core::edit::{Change, Op};
use twydo_core::gate;
use twydo_core::vdir::load_as;
use twydo_core::views::Snapshot;

const WARSAW: Tz = Tz::Europe__Warsaw;

fn now() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2027, 3, 1, 10, 0, 0).unwrap()
}

fn snap_at(root: &Path) -> Snapshot {
    let report = load_as(root, StorageFormat::New, WARSAW).unwrap();
    let mut cfg = Config::with_vdir(root.to_path_buf());
    cfg.storage.format = StorageFormat::New;
    cfg.timezone = Some("Europe/Warsaw".to_string());
    Snapshot::new(report, cfg)
}

/// `(list, file stem, uid, body)`; the body follows the UID and SUMMARY (the summary is the
/// UID).
fn snap_of(files: &[(&str, &str, &str, &str)]) -> Snapshot {
    let dir = tempfile::tempdir().unwrap();
    for (list, stem, uid, body) in files {
        let d = dir.path().join(list);
        fs::create_dir_all(&d).unwrap();
        let text = format!(
            "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//twydo test//EN\r\nBEGIN:VTODO\r\nUID:{uid}\r\nSUMMARY:{uid}\r\n{}END:VTODO\r\nEND:VCALENDAR\r\n",
            body.replace('\n', "\r\n")
        );
        fs::write(d.join(format!("{stem}.ics")), text).unwrap();
    }
    let s = snap_at(dir.path());
    std::mem::forget(dir);
    s
}

fn verdict(s: &Snapshot, op: &Op) -> Result<(), String> {
    // These tests are about the admission rules. What the planner does not plan yet is
    // reported last, after the rules allowed the operation, so it counts as admitted here.
    match gate::check_at(s, Matrix::embedded(), WriteMode::Verified, op, now()) {
        Err(b) if b.0 == "not yet supported on the new format" => Ok(()),
        other => other.map_err(|b| b.0),
    }
}

fn delete(uid: &str) -> Op {
    Op::Delete { uid: uid.into() }
}

fn mv(uid: &str, to: &str) -> Op {
    Op::Move {
        uid: uid.into(),
        to: to.into(),
    }
}

fn complete(uid: &str) -> Op {
    Op::Complete { uid: uid.into() }
}

fn retitle(uid: &str) -> Op {
    Op::Edit {
        uid: uid.into(),
        changes: vec![Change::Summary("new".into())],
    }
}

const RDATE: &str = "RDATE:20270401T100000Z\n";
const RDATE_REASON: &str = "recurrence overrides or extra dates are not supported";

// ---- the target's own reasons ----

#[test]
fn each_reason_of_the_target_surfaces_through_the_gate() {
    for (body, want) in [
        ("STATUS:CANCELLED\n", "cancelled"),
        ("STATUS:IN-PROCESS\n", "status in progress is not supported"),
        (RDATE, RDATE_REASON),
        (
            "DUE:20270310T100000Z\nDUE:20270311T100000Z\n",
            "repeated DUE",
        ),
        ("RELATED-TO:x\nRELATED-TO:y\n", "more than one parent"),
        ("RELATED-TO:nobody\n", "parent not found"),
        (
            "DUE;VALUE=DATE:20270310\nRRULE:FREQ=SECONDLY\n",
            "repeat rule not supported",
        ),
    ] {
        let s = snap_of(&[("work", "a", "a", body)]);
        for op in [retitle("a"), delete("a"), complete("a")] {
            let why = verdict(&s, &op).unwrap_err();
            assert!(why.starts_with(want), "{body:?}: {why}");
        }
    }
}

#[test]
fn a_duplicate_uid_target_is_refused() {
    let s = snap_of(&[("work", "a1", "a", "\n"), ("work", "a2", "a", "\n")]);
    assert_eq!(verdict(&s, &retitle("a")).unwrap_err(), "duplicate UID");
}

#[test]
fn an_unknown_task_is_refused() {
    let s = snap_of(&[("work", "a", "a", "\n")]);
    assert_eq!(
        verdict(&s, &delete("nobody")).unwrap_err(),
        "task not found"
    );
}

#[test]
fn a_plain_task_is_admitted() {
    let s = snap_of(&[("work", "a", "a", "\n"), ("other", "o", "o", "\n")]);
    for op in [retitle("a"), delete("a"), complete("a"), mv("a", "other")] {
        assert_eq!(verdict(&s, &op), Ok(()), "{op:?}");
    }
}

// ---- Review Focus 1: a family operation meeting a read-only member ----

#[test]
fn a_read_only_subtask_refuses_its_parents_delete_and_move() {
    let s = snap_of(&[
        ("work", "p", "p", "\n"),
        ("work", "c", "c", &format!("RELATED-TO:p\n{RDATE}")),
        ("other", "o", "o", "\n"),
    ]);
    let want = format!("subtask \"c\" is read-only: {RDATE_REASON}");
    assert_eq!(verdict(&s, &delete("p")).unwrap_err(), want);
    assert_eq!(verdict(&s, &mv("p", "other")).unwrap_err(), want);
}

#[test]
fn a_duplicate_uid_child_refuses_its_parents_delete() {
    let s = snap_of(&[
        ("work", "p", "p", "\n"),
        ("work", "c1", "c", "RELATED-TO:p\n"),
        ("work", "c2", "c", "RELATED-TO:p\n"),
    ]);
    assert_eq!(
        verdict(&s, &delete("p")).unwrap_err(),
        "subtask \"c\" is read-only: duplicate UID"
    );
}

#[test]
fn a_cancelled_only_subtask_goes_with_its_parent() {
    let s = snap_of(&[
        ("work", "p", "p", "\n"),
        ("work", "c", "c", "RELATED-TO:p\nSTATUS:CANCELLED\n"),
        ("other", "o", "o", "\n"),
    ]);
    assert_eq!(verdict(&s, &delete("p")), Ok(()));
    assert_eq!(verdict(&s, &mv("p", "other")), Ok(()));
    let save = Op::Save {
        uid: "p".into(),
        changes: vec![],
        to: Some("other".into()),
    };
    assert_eq!(verdict(&s, &save), Ok(()));
}

#[test]
fn a_cancelled_subtask_with_another_defect_refuses_with_that_defect() {
    for (extra, want) in [
        (RDATE, RDATE_REASON),
        ("RELATED-TO:q\n", "more than one parent"),
    ] {
        let s = snap_of(&[
            ("work", "p", "p", "\n"),
            ("work", "q", "q", "\n"),
            (
                "work",
                "c",
                "c",
                &format!("RELATED-TO:p\nSTATUS:CANCELLED\n{extra}"),
            ),
            ("other", "o", "o", "\n"),
        ]);
        let why = format!("subtask \"c\" is read-only: {want}");
        assert_eq!(verdict(&s, &delete("p")).unwrap_err(), why);
        assert_eq!(verdict(&s, &mv("p", "other")).unwrap_err(), why);
    }
}

#[test]
fn a_cancelled_duplicate_uid_subtask_refuses() {
    let s = snap_of(&[
        ("work", "p", "p", "\n"),
        ("work", "c1", "c", "RELATED-TO:p\nSTATUS:CANCELLED\n"),
        ("work", "c2", "c", "RELATED-TO:p\n"),
    ]);
    assert_eq!(
        verdict(&s, &delete("p")).unwrap_err(),
        "subtask \"c\" is read-only: duplicate UID"
    );
}

#[test]
fn an_untouched_read_only_completed_child_does_not_veto_a_completion() {
    let s = snap_of(&[
        ("work", "p", "p", "\n"),
        (
            "work",
            "c",
            "c",
            &format!("RELATED-TO:p\nSTATUS:COMPLETED\n{RDATE}"),
        ),
    ]);
    assert_eq!(verdict(&s, &complete("p")), Ok(()));
}

#[test]
fn a_read_only_child_does_not_veto_an_edit_of_the_parent() {
    let s = snap_of(&[
        ("work", "p", "p", "\n"),
        ("work", "c", "c", &format!("RELATED-TO:p\n{RDATE}")),
    ]);
    assert_eq!(verdict(&s, &retitle("p")), Ok(()));
}

// ---- the instant ----

#[test]
fn the_checker_takes_the_operation_instant() {
    let s = snap_of(&[("work", "a", "a", "\n")]);
    let c = gate::Checker::at(&s, Matrix::embedded(), WriteMode::Verified, now());
    assert_eq!(c.check(&retitle("a")), Ok(()));
}

// ---- the operation instant ----

#[test]
fn a_new_format_check_needs_the_operation_instant() {
    let s = snap_of(&[("work", "a", "a", "\n")]);
    let day = now().date_naive();
    let m = Matrix::embedded();
    // `check_at` decides; a checker built from a date alone, whose midnight could differ from
    // the instant, refuses to.
    assert_eq!(verdict(&s, &retitle("a")), Ok(()));
    for refused in [
        gate::check(&s, m, WriteMode::Verified, &retitle("a"), day).unwrap_err(),
        gate::Checker::new(&s, m, WriteMode::Verified, day)
            .check(&retitle("a"))
            .unwrap_err(),
    ] {
        assert!(refused.0.contains("operation instant"), "{refused}");
    }
}

fn verdict_at(s: &Snapshot, op: &Op, t: DateTime<Utc>) -> Result<(), String> {
    match gate::check_at(s, Matrix::embedded(), WriteMode::Verified, op, t) {
        Err(b) if b.0 == "not yet supported on the new format" => Ok(()),
        other => other.map_err(|b| b.0),
    }
}

#[test]
fn the_completion_decision_depends_on_the_instant() {
    // Completing a task that repeats from its completion day: the day is the instant's day in
    // the configured zone, so the same operation ends the series on one instant and advances
    // it on another. Both are admitted, each by the instant it is given.
    let s = snap_of(&[(
        "work",
        "a",
        "a",
        "DUE;VALUE=DATE:20270301\nRRULE:FREQ=DAILY;UNTIL=20270305\nX-TWYDO-REPEAT-FROM:COMPLETION\n",
    )]);
    let at = |d, h| Utc.with_ymd_and_hms(2027, 3, d, h, 0, 0).unwrap();
    let completion = |t| {
        twydo_core::own::effects(&s, &complete("a"), t)
            .unwrap()
            .completion
    };
    assert_eq!(
        completion(at(1, 10)),
        Some(twydo_core::own::Completion::Advances)
    );
    assert_eq!(
        completion(at(10, 10)),
        Some(twydo_core::own::Completion::EndsInPlace)
    );
    // Only an instant decides the check: 23:30 UTC on 4 March is already 5 March in Warsaw.
    let late = Utc.with_ymd_and_hms(2027, 3, 4, 23, 30, 0).unwrap();
    assert_eq!(
        completion(late),
        Some(twydo_core::own::Completion::EndsInPlace)
    );
    for t in [at(1, 10), late] {
        assert_eq!(verdict_at(&s, &complete("a"), t), Ok(()));
    }
}
