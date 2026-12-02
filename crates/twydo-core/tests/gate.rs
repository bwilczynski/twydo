//! Typed admission requirements and structural refusals on synthetic tasks.

mod common;

use std::path::Path;

use chrono::NaiveDate;

use twydo_core::compat::Matrix;
use twydo_core::config::{Config, WriteMode};
use twydo_core::edit::{Change, Due, NewTask, Op};
use twydo_core::gate::{Blocked, Cases, check, task_cases};
use twydo_core::ical::{parse, serialize};
use twydo_core::model::meta_edit::MetaJson;
use twydo_core::views::Snapshot;

#[test]
fn missing_contracts_refuse_even_stamp_only_edits() {
    let s = snap();
    let empty = Matrix::from_toml_str("matrix_version = 2").unwrap();
    for changes in [
        vec![],
        vec![Change::Kind(twydo_core::model::TaskKind::Task)],
    ] {
        assert!(
            check(
                &s,
                &empty,
                WriteMode::Verified,
                &edit("gate-date", changes),
                today()
            )
            .is_err()
        );
    }
}

#[test]
fn same_kind_field_in_mixed_edit_requires_its_own_contract() {
    let s = snap();
    let policy = common::only(
        &[twydo_core::compat::ContractId::EditTitleResource],
        "pass",
        "pass",
    );
    let op = edit(
        "gate-date",
        vec![
            Change::Summary("Synthetic title".into()),
            Change::Kind(twydo_core::model::TaskKind::Task),
        ],
    );
    assert!(check(&s, &policy, WriteMode::Verified, &op, today()).is_err());
}

// Affirmative observations isolate structural gate checks from evidence policy.
fn full() -> Matrix {
    common::matrix("pass", &[])
}
fn with_offsets() -> Matrix {
    let mut m = full();
    common::set_contract(
        &mut m,
        twydo_core::compat::ContractId::CompleteStartOffsets,
        twydo_core::compat::Verdict::Pass,
    );
    m
}

fn today() -> NaiveDate {
    NaiveDate::from_ymd_opt(2026, 11, 4).unwrap()
}

fn snap() -> Snapshot {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/gate");
    let report = twydo_core::vdir::load(&root).unwrap();
    assert!(report.errors.is_empty(), "{:?}", report.errors);
    let mut cfg = Config::with_vdir(root);
    cfg.timezone = Some("America/New_York".to_string());
    Snapshot::new(report, cfg)
}

// A matrix where every listed (case, op) has `baseline`, and the twydo columns are `twydo`;
// the listed rule classes pass all three columns. Unlisted rows are missing (unverified).

// Every op on the given cases has `baseline` and the twydo columns `twydo`.

// Everything a monthly/yearly/one-time task can need, fully verified.

fn complete(uid: &str) -> Op {
    Op::Complete { uid: uid.into() }
}

fn reopen(uid: &str) -> Op {
    Op::Reopen { uid: uid.into() }
}

fn edit(uid: &str, changes: Vec<Change>) -> Op {
    Op::Edit {
        uid: uid.to_string(),
        changes,
    }
}

fn blocked(r: &str) -> Result<(), Blocked> {
    Err(Blocked(r.to_string()))
}

fn idx(s: &Snapshot, uid: &str) -> usize {
    s.tasks.iter().position(|t| t.uid == uid).unwrap()
}

fn date(y: i32, m: u32, d: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(y, m, d).unwrap()
}

// `m` plus the rows of `extra`.

// `m` plus a `[[rule]]` row for `class`.

fn repeat(text: &str) -> twydo_core::repeatinput::RepeatSpec {
    twydo_core::repeatinput::parse(text, today(), &[])
        .unwrap()
        .unwrap()
}

fn item(parent: &str) -> NewTask {
    NewTask {
        parent: Some(parent.into()),
        ..NewTask::plain("inbox", "Synthetic item")
    }
}

#[test]
fn create_item_under_plain_task_is_refused() {
    let s = snap();
    let m = full();
    let at = |parent: &str| check(&s, &m, WriteMode::Test, &Op::Create(item(parent)), today());
    assert_eq!(
        at("gate-date"),
        blocked("subtasks of a plain task are not verified yet")
    );
    assert_eq!(
        at("gate-plain-parent"),
        blocked("subtasks of a plain task are not verified yet")
    );
    assert_eq!(at("gate-checklist-item"), blocked(NESTED));
    assert_eq!(at("nope"), blocked("no task with UID nope"));
    assert!(at("gate-monthly-checklist").is_err());
    // An item is a task, in its parent's list.
    let op = Op::Create(NewTask {
        kind: twydo_core::model::TaskKind::Checklist,
        ..item("gate-project")
    });
    assert_eq!(
        check(&s, &m, WriteMode::Test, &op, today()),
        blocked(NESTED)
    );
    let op = Op::Create(NewTask {
        collection: "errands".into(),
        ..item("gate-project")
    });
    assert_eq!(
        check(&s, &m, WriteMode::Test, &op, today()),
        blocked("an item must be in the list of its checklist or project")
    );
}

#[test]
fn checklist_item_with_date_is_refused() {
    let s = snap();
    let m = full();
    let shapes = [
        NewTask {
            due: Some(Due::Date(date(2026, 11, 9))),
            ..item("gate-checklist")
        },
        NewTask {
            start: Some(Due::Date(date(2026, 11, 9))),
            ..item("gate-checklist")
        },
        NewTask {
            due: Some(Due::Date(date(2026, 11, 9))),
            repeat: Some(repeat("daily")),
            ..item("gate-checklist")
        },
    ];
    for n in shapes {
        assert_eq!(
            check(&s, &m, WriteMode::Test, &Op::Create(n.clone()), today()),
            blocked(ITEM_DATES),
            "{n:?}"
        );
    }
}

#[test]
fn target_lookup_reasons() {
    let s = snap();
    let m = full();
    assert_eq!(
        check(&s, &m, WriteMode::Verified, &complete("nope"), today()),
        blocked("no task with UID nope")
    );
    assert_eq!(
        check(&s, &m, WriteMode::Verified, &complete("gate-dup"), today()),
        blocked("duplicate UID")
    );
    let mv = Op::Move {
        uid: "gate-date".into(),
        to: "nope".into(),
    };
    assert_eq!(
        check(&s, &m, WriteMode::Verified, &mv, today()),
        blocked("no list nope")
    );
    let mv = Op::Move {
        uid: "gate-date".into(),
        to: "errands".into(),
    };
    assert_eq!(check(&s, &m, WriteMode::Verified, &mv, today()), Ok(()));
}

#[test]
fn task_blocked_reason_wins() {
    let mut s = snap();
    let i = idx(&s, "gate-date");
    s.tasks[i].blocked = Some("recurrence overrides are not supported".into());
    assert_eq!(
        check(
            &s,
            &full(),
            WriteMode::Verified,
            &complete("gate-date"),
            today()
        ),
        blocked("recurrence overrides are not supported")
    );
}

// `full()` plus every family case, fully verified.

fn cs(own: &'static str, family: Option<&'static str>) -> Result<Cases, Blocked> {
    Ok(Cases { own, family })
}

#[test]
fn family_cases() {
    let s = snap();
    let at = |uid: &str| task_cases(&s, idx(&s, uid));
    assert_eq!(at("gate-date"), cs("one-time", None));
    assert_eq!(at("gate-monthly"), cs("monthly", None));
    assert_eq!(at("gate-yearly"), cs("yearly", None));
    assert_eq!(at("gate-checklist"), cs("one-time", Some("checklist")));
    assert_eq!(at("gate-checklist-item"), cs("one-time", Some("checklist")));
    assert_eq!(at("gate-project"), cs("one-time", Some("project")));
    assert_eq!(at("gate-project-child"), cs("one-time", Some("project")));
    assert_eq!(
        at("gate-project-repeating-child"),
        cs("monthly", Some("project-recurring-child"))
    );
    assert_eq!(
        at("gate-monthly-project"),
        cs("monthly", Some("recurring-project"))
    );
    assert_eq!(
        at("gate-monthly-project-child"),
        cs("one-time", Some("recurring-project"))
    );
    // A completed project without RRULE (like a recurring project's copy) is a plain project.
    assert_eq!(at("gate-done-project"), cs("one-time", Some("project")));
    assert_eq!(
        at("gate-monthly-checklist"),
        cs("monthly", Some("recurring-checklist"))
    );
    assert_eq!(
        at("gate-monthly-checklist-item"),
        cs("one-time", Some("recurring-checklist"))
    );
}

const NESTED: &str = "nested projects and checklists are not verified yet";

#[test]
fn family_refusals() {
    let s = snap();
    let m = full();
    let refused = [
        ("gate-nested", NESTED),
        ("gate-nested-child", NESTED),
        ("gate-nested-grandchild", NESTED),
        (
            "gate-checklist-repeating-item",
            "checklist items take their date from the checklist",
        ),
        (
            "gate-recurring-repeating-child",
            "a repeating task inside a repeating project is not verified yet \
             (project-child-own-recurrence)",
        ),
        (
            "gate-plain-parent",
            "subtasks of a plain task are not verified yet",
        ),
        (
            "gate-plain-child",
            "subtasks of a plain task are not verified yet",
        ),
    ];
    for (uid, reason) in refused {
        assert_eq!(
            task_cases(&s, idx(&s, uid)),
            Err(Blocked(reason.into())),
            "{uid}"
        );
        assert_eq!(
            check(&s, &m, WriteMode::Test, &complete(uid), today()),
            blocked(reason),
            "{uid}"
        );
    }
}

#[test]
fn parent_op_refused_when_child_blocked() {
    let s = snap();
    let m = full();
    // A second task with a child's UID.
    let mut dup = s.clone();
    let child = dup.tasks[idx(&s, "gate-project-child")].clone();
    dup.tasks.push(child);
    let mv = Op::Move {
        uid: "gate-project".into(),
        to: "errands".into(),
    };
    for op in [
        complete("gate-project"),
        reopen("gate-project"),
        mv.clone(),
        Op::Delete {
            uid: "gate-project".into(),
        },
    ] {
        assert_eq!(
            check(&dup, &m, WriteMode::Test, &op, today()),
            blocked("duplicate UID"),
            "{op:?}"
        );
    }
    // Text preservation still needs unambiguous family identities.
    let op = edit("gate-project", vec![Change::Summary("Renamed".into())]);
    assert_eq!(
        check(&dup, &m, WriteMode::Test, &op, today()),
        blocked("duplicate UID")
    );

    let mut bad = s.clone();
    let i = idx(&s, "gate-checklist-item");
    bad.tasks[i].blocked = Some("unreadable 2Do metadata".into());
    assert_eq!(
        check(
            &bad,
            &m,
            WriteMode::Test,
            &complete("gate-checklist"),
            today()
        ),
        blocked("unreadable 2Do metadata")
    );
    assert_eq!(check(&s, &m, WriteMode::Test, &mv, today()), Ok(()));
}

#[test]
fn parent_op_refused_when_child_has_no_case() {
    let s = snap();
    let m = full();
    assert_eq!(
        check(
            &s,
            &m,
            WriteMode::Test,
            &complete("gate-checklist-mixed"),
            today()
        ),
        blocked("checklist items take their date from the checklist")
    );
    assert_eq!(
        check(
            &s,
            &m,
            WriteMode::Test,
            &complete("gate-monthly-project-mixed"),
            today()
        ),
        blocked(
            "a repeating task inside a repeating project is not verified yet \
             (project-child-own-recurrence)"
        )
    );
    let mv = Op::Move {
        uid: "gate-project-weekly".into(),
        to: "errands".into(),
    };
    assert_eq!(check(&s, &m, WriteMode::Test, &mv, today()), Ok(()));
    // Editing the parent alone does not look at its children.
    let op = edit(
        "gate-project-weekly",
        vec![Change::Summary("Renamed".into())],
    );
    assert_eq!(check(&s, &m, WriteMode::Test, &op, today()), Ok(()));
}

// The real matrix: family baselines pass, the twydo columns and the recurring-project edit
// row do not.

#[test]
fn unknown_task_type_and_broken_link_refused() {
    let s = snap();
    let m = full();
    let typed = "this 2Do task type is not verified yet";
    for (uid, reason) in [
        ("gate-typed", typed),
        ("gate-typed-child", typed),
        ("gate-broken-child", "broken parent link"),
    ] {
        assert_eq!(
            task_cases(&s, idx(&s, uid)),
            Err(Blocked(reason.into())),
            "{uid}"
        );
        assert_eq!(
            check(&s, &m, WriteMode::Test, &complete(uid), today()),
            blocked(reason),
            "{uid}"
        );
    }
    // The typed child refuses its parent's family ops too.
    assert_eq!(
        check(
            &s,
            &m,
            WriteMode::Test,
            &complete("gate-typed-project"),
            today()
        ),
        blocked(typed)
    );
}

// `m` plus an `[[edge_case]]` row.

#[test]
fn unusual_start_date_blocked() {
    let s = snap();
    let m = with_offsets();
    let i = idx(&s, "gate-monthly-start");
    // 0 and negative. A value off a UTC midnight is a start time (`gate_start.rs`).
    for secs in ["0", "-86400"] {
        let mut bad = s.clone();
        let raw = bad.tasks[i].meta.raw.clone().unwrap();
        let changed = raw.replace(
            "StartDate%22%3A1762560000",
            &format!("StartDate%22%3A{secs}"),
        );
        assert_ne!(raw, changed);
        bad.tasks[i].meta.raw = Some(changed);
        assert_eq!(
            check(
                &bad,
                &m,
                WriteMode::Test,
                &complete("gate-monthly-start"),
                today()
            ),
            blocked("completing a repeating task with an unusual start date is not verified yet"),
            "{secs}"
        );
    }
}

#[test]
fn zoned_due_blocked() {
    let s = snap();
    let m = with_offsets();
    assert_eq!(
        check(
            &s,
            &m,
            WriteMode::Test,
            &complete("gate-monthly-zoned"),
            today()
        ),
        blocked("completing a repeating task with a zoned due time is not verified yet")
    );
}

#[test]
fn absolute_alert_stays_blocked() {
    let s = snap();
    let m = with_offsets();
    assert_eq!(
        check(
            &s,
            &m,
            WriteMode::Test,
            &complete("gate-monthly-absolute"),
            today()
        ),
        blocked("completing a repeating task with an absolute alert is not verified yet")
    );
}

#[test]
fn start_day_delay_stays_blocked() {
    let s = snap();
    let m = with_offsets();
    assert_eq!(
        check(
            &s,
            &m,
            WriteMode::Test,
            &complete("gate-monthly-delay"),
            today()
        ),
        blocked("completing a repeating task with a start-day delay is not verified yet")
    );
}

#[test]
fn recurring_due_removal_blocked() {
    let s = snap();
    let m = full();
    let op = edit("gate-monthly", vec![Change::Due(None)]);
    assert_eq!(
        check(&s, &m, WriteMode::Test, &op, today()),
        blocked("removing the due date of a repeating task is not verified yet")
    );
    let op = edit("gate-date", vec![Change::Due(None)]);
    assert_eq!(check(&s, &m, WriteMode::Test, &op, today()), Ok(()));
}

// Rule 6 uses the mode-aware row check: verified mode needs the monthly or yearly reopen
// row's twydo columns too; test mode needs only the baseline.

#[test]
fn blocked_displays_reason() {
    assert_eq!(Blocked("duplicate UID".into()).to_string(), "duplicate UID");
}

const ITEM_DATES: &str = "checklist items take their date from the checklist";

#[test]
fn a_new_repeat_needs_a_due_date() {
    let s = snap();
    let m = full();
    let daily = full();
    let why = "a repeating task needs a due date";
    let op = edit(
        "gate-date",
        vec![Change::Repeat(Some(repeat("daily"))), Change::Due(None)],
    );
    assert_eq!(
        check(&s, &daily, WriteMode::Test, &op, today()),
        blocked(why)
    );
    let op = edit(
        "gate-date",
        vec![Change::Repeat(Some(repeat("monthly"))), Change::Due(None)],
    );
    assert_eq!(check(&s, &m, WriteMode::Test, &op, today()), blocked(why));
    let op = edit("gate-nodue", vec![Change::Repeat(Some(repeat("monthly")))]);
    assert_eq!(check(&s, &m, WriteMode::Test, &op, today()), blocked(why));
    let op = Op::Create(NewTask {
        repeat: Some(repeat("monthly")),
        ..NewTask::plain("inbox", "Synthetic repeat")
    });
    assert_eq!(check(&s, &m, WriteMode::Test, &op, today()), blocked(why));
    // With a due date it passes.
    let op = edit(
        "gate-nodue",
        vec![
            Change::Due(Some(Due::Date(date(2026, 11, 10)))),
            Change::Repeat(Some(repeat("monthly"))),
        ],
    );
    assert_eq!(check(&s, &m, WriteMode::Test, &op, today()), Ok(()));
}

#[test]
fn no_new_item_under_a_closed_parent() {
    let s = snap();
    let why = "adding an item to a completed or cancelled project or checklist is not verified yet";
    for parent in ["gate-done-project", "gate-cancelled-checklist"] {
        assert_eq!(
            check(
                &s,
                &full(),
                WriteMode::Test,
                &Op::Create(item(parent)),
                today()
            ),
            blocked(why),
            "{parent}"
        );
    }
}

// Setting, removing or reshaping a repeat (not only its interval) needs the `repeat` rows
// of the cases before and after, and the before case's `edit` row. With the shipped matrix
// these repeat writes are verified.

// Daily/yearly repeat transitions now pass; uncaptured anchor/family changes stay refused.
#[test]
fn embedded_verified_keeps_uncaptured_repeat_contexts_refused() {
    let s = snap();
    let m = &crate::pre_round();
    let due = Change::Due(Some(Due::Date(date(2026, 11, 10))));
    let at = |op: &Op| check(&s, m, WriteMode::Verified, op, today());
    for (uid, text) in [
        ("gate-weekly", "yearly"),
        ("gate-date", "yearly"),
        ("gate-date", "daily"),
        ("gate-monthly", "yearly"),
        ("gate-monthly", "monthly after done"),
    ] {
        assert_eq!(
            at(&edit(uid, vec![Change::Repeat(Some(repeat(text)))])),
            Ok(())
        );
    }
    let op = edit(
        "gate-monthly",
        vec![Change::Repeat(Some(repeat("monthly after done 3 times")))],
    );
    assert!(at(&op).is_err());
    // A repeat on a project makes it a recurring project.
    let op = edit(
        "gate-empty-project",
        vec![due, Change::Repeat(Some(repeat("monthly")))],
    );
    let Err(Blocked(why)) = at(&op) else {
        panic!("allowed")
    };
    assert!(
        why.ends_with("(set-repeat.project: iphone_baseline)"),
        "{why}"
    );
}

// The three kinds 2Do 3.91 on the iPhone misreads (rule `edit` = `fail`): Twydo reads them
// but never writes them, and the refusal says so rather than "not verified yet".
#[test]
fn embedded_verified_never_writes_the_kinds_the_phone_misreads() {
    let s = snap();
    let m = Matrix::embedded();
    let due = Some(Due::Date(date(2026, 11, 10)));
    for (text, class) in [
        ("last day", "months-last-day"),
        ("last weekday", "months-nth-workday"),
        ("1st weekend day", "months-nth-weekend-day"),
    ] {
        let want = blocked(&format!(
            "{class} repeats are not supported by 2Do on the iPhone"
        ));
        let create = Op::Create(NewTask {
            due,
            repeat: Some(repeat(text)),
            ..NewTask::plain("inbox", "Synthetic repeat")
        });
        assert_eq!(
            check(&s, m, WriteMode::Verified, &create, today()),
            want,
            "create {text}"
        );
        let set = edit("gate-date", vec![Change::Repeat(Some(repeat(text)))]);
        assert_eq!(
            check(&s, m, WriteMode::Verified, &set, today()),
            want,
            "edit {text}"
        );
        // The rule verdict applies in test mode too.
        assert_eq!(
            check(&s, m, WriteMode::Test, &create, today()),
            want,
            "test create {text}"
        );
        assert_eq!(
            check(&s, m, WriteMode::Test, &set, today()),
            want,
            "test edit {text}"
        );
    }
    // A context that is merely unverified keeps the old wording.
    let op = edit(
        "gate-date",
        vec![Change::Repeat(Some(repeat("monthly after done")))],
    );
    let Err(Blocked(why)) = check(&s, m, WriteMode::Verified, &op, today()) else {
        panic!("allowed")
    };
    assert!(!why.contains("not supported by 2Do on the iPhone"), "{why}");
}

// Task 14: the gate lets every repeat kind Twydo can create through to completion once its
// rule's `execute` verdict and the case's `complete` row pass; since Plan 7 session C the
// real matrix passes them, so verified mode allows it.

// A vdir with the given fixture steps, each as its own list.
fn steps_snap(steps: &[(&str, &str)]) -> (tempfile::TempDir, Snapshot) {
    let tmp = tempfile::tempdir().unwrap();
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures");
    for (list, step) in steps {
        let dir = tmp.path().join(list);
        std::fs::create_dir_all(&dir).unwrap();
        for e in std::fs::read_dir(fixtures.join(step)).unwrap() {
            let p = e.unwrap().path();
            if p.extension().is_some_and(|x| x == "ics") {
                std::fs::copy(&p, dir.join(p.file_name().unwrap())).unwrap();
            }
        }
    }
    let snap = load_snap(tmp.path());
    (tmp, snap)
}

// The last occurrence of an ended series, completed in place by the phone (`C1a` in session
// C's `01-phone-complete`), keeps its RRULE. Reopening it is refused with the reason, before
// the matrix rows (whose `reopen` verdicts would otherwise be cited), in every mode.
#[test]
fn reopening_an_ended_series_says_why_before_the_rows() {
    let (_tmp, mut s) = steps_snap(&[("c", "complete/recurrence-profiles/phone-complete/list1")]);
    let uid = by_title(&s, "c", "C1a");
    // A monthly COUNT=1 task maps to its own row (see the unlock round); daily has none.
    let i = idx(&s, &uid);
    s.tasks[i].rrule = Some("FREQ=DAILY;COUNT=1".into());
    let why = "reopening the last occurrence of an ended repeat is not supported; use undo";
    for mode in [WriteMode::Verified, WriteMode::Test] {
        assert_eq!(
            check(&s, Matrix::embedded(), mode, &reopen(&uid), today()),
            blocked(why),
            "{mode:?}"
        );
    }
}

// A vdir with the session C seed (`complete/recurrence-profiles/seed/list1`, list `c`) and session B's
// first round (`set-repeat/encoding-roundtrip/twydo-create/list1`, list `b`), as Twydo wrote them.
fn session_snap() -> (tempfile::TempDir, Snapshot) {
    steps_snap(&[
        ("c", "complete/recurrence-profiles/seed/list1"),
        ("b", "set-repeat/encoding-roundtrip/twydo-create/list1"),
    ])
}

fn load_snap(root: &Path) -> Snapshot {
    let report = twydo_core::vdir::load(root).unwrap();
    assert!(report.errors.is_empty(), "{:?}", report.errors);
    let mut cfg = Config::with_vdir(root.to_path_buf());
    cfg.timezone = Some("America/New_York".to_string());
    Snapshot::new(report, cfg)
}

fn by_title(s: &Snapshot, list: &str, title: &str) -> String {
    s.tasks
        .iter()
        .find(|t| t.collection == list && t.summary == title)
        .unwrap_or_else(|| panic!("{list}/{title}"))
        .uid
        .clone()
}

// Plan 7 session C: in verified mode with the shipped matrix, completing each kind the
// phone and Twydo completed alike is allowed (the `b` twins as seeded), and the session's
// edits of existing daily and weekly tasks too. What no session verified stays refused.
#[test]
fn embedded_verified_completes_every_kind_session_c_verified() {
    let (_tmp, s) = session_snap();
    let m = Matrix::embedded();
    let at = |op: &Op| check(&s, m, WriteMode::Verified, op, today());
    // Classes: days (D1, D3), weeks (W1, W2), weekdays-set (WD, WK, OR), months-nth-weekday
    // (N2, LF), months-day-29-31 (M31), years-feb-29 (Y29); modifiers from-completion (FC,
    // FS with a start date) and count (C1).
    for kind in [
        "D1", "D3", "W1", "W2", "WD", "WK", "OR", "N2", "LF", "M31", "Y29", "FC", "FS", "C1",
    ] {
        let uid = by_title(&s, "c", &format!("{kind}b"));
        assert_eq!(at(&complete(&uid)), Ok(()), "{kind}");
    }
    // Plan 8 also verifies this top-level date-only monthly UNTIL shape.
    let uid = by_title(&s, "c", "UNb");
    assert_eq!(at(&complete(&uid)), Ok(()));
    // Session C's edits (03-twydo-edit), which the phone showed right.
    let e = |t: &str| by_title(&s, "c", t);
    let due = Change::Due(Some(Due::Date(date(2026, 12, 8))));
    for (uid, changes) in [
        (e("E1"), vec![due, Change::Summary("E1x".into())]),
        (e("E2"), vec![Change::RepeatInterval(2)]),
        (e("E3"), vec![Change::Repeat(Some(repeat("monthly")))]),
        (e("E4"), vec![Change::Repeat(None)]),
    ] {
        assert_eq!(at(&edit(&uid, changes.clone())), Ok(()), "{changes:?}");
    }

    // Still refused: the kinds the phone misreads (session B), even to complete.
    for (title, class) in [
        ("LD", "months-last-day"),
        ("LW", "months-nth-workday"),
        ("WE", "months-nth-weekend-day"),
    ] {
        let uid = by_title(&s, "b", title);
        assert_eq!(
            at(&complete(&uid)),
            blocked(&format!("{class} repeats are not verified yet")),
            "{title}"
        );
    }
    // Plain daily/yearly reshaping is now covered by Plan 8.
    for text in ["yearly", "daily"] {
        assert_eq!(
            at(&edit(&e("E3"), vec![Change::Repeat(Some(repeat(text)))])),
            Ok(())
        );
    }
    let op = edit(
        &e("E3"),
        vec![Change::Repeat(Some(repeat("monthly after done 3 times")))],
    );
    assert!(at(&op).is_err());
    // Reopening a history copy of a daily or weekly repeat rests on the monthly/yearly rows;
    // reopening a daily or weekly task itself has no Twydo evidence.
    let op = reopen(&e("E1"));
    assert!(at(&op).is_err());
}

// Session B's recurring project `RP` (monthly, with item `r1`).
const RP: &str = "c3e14351e7f745b4a713b0c5e64bb8fd";

// Completing a recurring project is verified for a plain rule only: no capture shows 2Do
// completing one that ends (count or until) or repeats from completion.
#[test]
fn embedded_verified_refuses_completing_a_recurring_project_with_an_end_or_from_completion() {
    let (tmp, s) = session_snap();
    let m = &crate::pre_round();
    assert_eq!(
        check(&s, m, WriteMode::Verified, &complete(RP), today()),
        Ok(())
    );
    let path = tmp.path().join("b").join(format!("{RP}.ics"));
    let original = std::fs::read(&path).unwrap();
    let why = "completing a recurring project that ends or repeats from completion is not \
               verified yet";
    for (name, rrule, meta) in [
        (
            "count",
            "FREQ=MONTHLY;COUNT=3",
            &[
                ("RecurrenceEndType", 2),
                ("RecurrenceEndRepetitions", 3),
                ("RecurrenceEndRepetitionsOrig", 3),
            ][..],
        ),
        (
            "until",
            "FREQ=MONTHLY;UNTIL=20270630",
            &[
                ("RecurrenceEndType", 1),
                ("RecurrenceEndDate", 1_814_356_800),
            ][..],
        ),
        (
            "from completion",
            "FREQ=MONTHLY",
            &[("RecurrenceFrom", 2)][..],
        ),
    ] {
        let mut cal = parse(&original).unwrap();
        {
            let t = cal.root.children_named_mut("VTODO").next().unwrap();
            t.prop_mut("RRULE").unwrap().set_value(rrule);
            let p = t.prop_mut("X-2DOAPP-METADATA").unwrap();
            let mut j = MetaJson::parse(&p.value).unwrap();
            for (k, v) in meta {
                j.set_i64(k, *v);
            }
            p.set_value(&j.encode());
        }
        std::fs::write(&path, serialize(&cal)).unwrap();
        let s = load_snap(tmp.path());
        for mode in [WriteMode::Verified, WriteMode::Test] {
            assert_eq!(
                check(&s, m, mode, &complete(RP), today()),
                blocked(why),
                "{name} {mode:?}"
            );
        }
    }
}

// An Nth-weekday repeat has no interval in 2Do (`RecurrenceValue` is the ordinal), so
// changing its interval is refused in every mode, by `RepeatInterval` or by an interval-only
// `Change::Repeat`. Setting the same rule again passes.
#[test]
fn interval_of_an_nth_weekday_repeat_is_refused() {
    let (_tmp, s) = session_snap();
    let m = Matrix::embedded();
    let uid = by_title(&s, "c", "N2b");
    let why = blocked("changing the interval of an Nth-weekday repeat is not supported");
    let mut every_2 = repeat("2nd tue");
    every_2.rule.interval = 2;
    for mode in [WriteMode::Verified, WriteMode::Test] {
        for changes in [
            vec![Change::RepeatInterval(2)],
            vec![Change::RepeatInterval(1)],
            vec![Change::Repeat(Some(every_2.clone()))],
        ] {
            let op = edit(&uid, changes.clone());
            assert_eq!(
                check(&s, m, mode, &op, today()),
                why,
                "{mode:?} {changes:?}"
            );
        }
        let same = edit(&uid, vec![Change::Repeat(Some(repeat("2nd tue")))]);
        assert_eq!(check(&s, m, mode, &same, today()), Ok(()), "{mode:?}");
    }
}

// A weekday set (`FREQ=WEEKLY;BYDAY=MO,TH`) completes only every week, so no op may give it
// another interval, in any mode: by `RepeatInterval`, an interval-only `Change::Repeat`, a
// reshape or a create. Interval 1 (the same rule) passes.
#[test]
fn interval_on_a_weekday_set_repeat_is_refused() {
    let (_tmp, s) = session_snap();
    let m = Matrix::embedded();
    let wd = by_title(&s, "c", "WDb");
    let monthly = by_title(&s, "c", "E3");
    let why = blocked("an interval is not supported on a repeat on set weekdays");
    let mut every_2 = repeat("mon thu");
    every_2.rule.interval = 2;
    let due = Due::Date(date(2026, 12, 7));
    for mode in [WriteMode::Verified, WriteMode::Test] {
        for op in [
            edit(&wd, vec![Change::RepeatInterval(2)]),
            edit(&wd, vec![Change::Repeat(Some(every_2.clone()))]),
            edit(
                &wd,
                vec![
                    Change::Repeat(Some(repeat("mon thu"))),
                    Change::RepeatInterval(3),
                ],
            ),
            edit(&monthly, vec![Change::Repeat(Some(every_2.clone()))]),
            Op::Create(NewTask {
                due: Some(due),
                repeat: Some(every_2.clone()),
                ..NewTask::plain("c", "Synthetic")
            }),
        ] {
            assert_eq!(check(&s, m, mode, &op, today()), why, "{mode:?} {op:?}");
        }
    }
    // The same interval, or an interval the next `Repeat` replaces, passes.
    for op in [
        edit(&wd, vec![Change::RepeatInterval(1)]),
        edit(
            &wd,
            vec![
                Change::RepeatInterval(2),
                Change::Repeat(Some(repeat("mon thu"))),
            ],
        ),
    ] {
        assert_eq!(
            check(&s, m, WriteMode::Test, &op, today()),
            Ok(()),
            "{op:?}"
        );
    }
}

// Sessions B/C already supply fixture-comparison tests for these edges in edit_complete.rs.
// Keep the summary records aligned without promoting the only partially captured edges.

// Native phone round trips; see the capture log's regression-test map.
mod recurrence_phone_captures {
    use crate::common::recurrence::*;
    use crate::common::{Env, dtstamp, todo};
    use twydo_core::compat::{Matrix, Verdict};
    use twydo_core::config::WriteMode;
    use twydo_core::edit::{Change, Op};

    #[test]
    fn captured_until_reopen_is_gated_by_its_specific_operation_row() {
        let env = Env::new(WriteMode::Verified, &format!("{SCENARIO}/{END}"));
        let snap = env.snap();
        for (uid, case) in [(U1, "ended-until-daily"), (U2, "ended-until-monthly")] {
            let op = Op::Reopen { uid: uid.into() };
            let mut matrix = Matrix::embedded().clone();
            assert!(
                twydo_core::gate::check(
                    &snap,
                    &matrix,
                    WriteMode::Verified,
                    &op,
                    dtstamp(&cal(END, uid)).date_naive()
                )
                .is_ok()
            );
            matrix
                .contract
                .iter_mut()
                .find(|r| {
                    r.id == if case == "ended-until-daily" {
                        twydo_core::compat::ContractId::ReopenEndedDaily
                    } else {
                        twydo_core::compat::ContractId::ReopenEndedMonthly
                    }
                })
                .unwrap()
                .twydo_to_iphone = Verdict::Unverified;
            assert!(
                twydo_core::gate::check(
                    &snap,
                    &matrix,
                    WriteMode::Verified,
                    &op,
                    dtstamp(&cal(END, uid)).date_naive()
                )
                .is_err()
            );
        }
    }

    #[test]
    fn baseline_only_matrix_does_not_enable_unchecked_writes() {
        for (step, uid, op) in [
            (SET, FC, Op::Complete { uid: FC.into() }),
            (SEED, U1, Op::Complete { uid: U1.into() }),
            (END, U1, Op::Reopen { uid: U1.into() }),
        ] {
            let env = Env::new(WriteMode::Verified, &format!("{SCENARIO}/{step}"));
            let mut matrix = Matrix::embedded().clone();
            for row in &mut matrix.contract {
                row.twydo_to_iphone = Verdict::Unverified;
            }
            let mut store = env.store(matrix);
            let before = env.files();
            assert!(
                store
                    .apply(&env.snap(), &op, dtstamp(&cal(step, uid)))
                    .is_err()
            );
            assert_eq!(env.files(), before);
            assert!(env.journal().is_empty());
        }
    }

    #[test]
    fn checklist_repeat_only_reshape_uses_repeat_evidence_and_mixed_edits_still_need_edit() {
        const STEP: &str = "phone-second-round-followup/list1";
        let env = Env::new(WriteMode::Verified, &format!("{SCENARIO}/{STEP}"));
        let snap = env.snap();
        let uid = step_files(STEP)
            .iter()
            .find(|(_, c)| {
                todo(c).prop("SUMMARY").unwrap().value == "FCb" && todo(c).prop("RRULE").is_some()
            })
            .unwrap()
            .0
            .clone();
        let mut matrix = crate::pre_round();
        matrix
            .contract
            .iter_mut()
            .find(|r| r.id == twydo_core::compat::ContractId::SetRepeatChecklist)
            .unwrap()
            .twydo_to_iphone = Verdict::Pass;
        // Retain a baseline-only matrix to test pure repeat evidence independently.
        matrix
            .contract
            .retain(|r| r.id != twydo_core::compat::ContractId::EditTitleResource);
        let now = dtstamp(&cal(STEP, &uid));
        let change = Change::Repeat(
            twydo_core::repeatinput::parse("weekly", now.date_naive(), &[]).unwrap(),
        );
        let op = Op::Edit {
            uid: uid.clone(),
            changes: vec![change.clone()],
        };
        assert!(
            twydo_core::gate::check(&snap, &matrix, WriteMode::Verified, &op, now.date_naive())
                .is_ok(),
            "a pure reshape needs its dedicated repeat row, not an ordinary-edit row"
        );
        for changes in [
            vec![
                change.clone(),
                Change::Description(Some("Synthetic mixed edit".into())),
            ],
            vec![
                change,
                Change::Summary("Synthetic renamed checklist".into()),
            ],
            vec![Change::Repeat(
                twydo_core::repeatinput::parse("2m", now.date_naive(), &[]).unwrap(),
            )],
        ] {
            let op = Op::Edit {
                uid: uid.clone(),
                changes,
            };
            let before = env.files();
            let mut store = env.store(matrix.clone());
            let result = store.apply(&snap, &op, now);
            assert!(
                result.is_err(),
                "mixed changes and interval-only edits still need edit evidence"
            );
            assert_eq!(env.files(), before, "refused saves write nothing");
            assert!(env.journal().is_empty());
        }
        matrix
            .contract
            .iter_mut()
            .find(|r| r.id == twydo_core::compat::ContractId::SetRepeatChecklist)
            .unwrap()
            .twydo_to_iphone = Verdict::Unverified;
        assert!(
            twydo_core::gate::check(&snap, &matrix, WriteMode::Verified, &op, now.date_naive())
                .is_err(),
            "unverified repeat changes remain refused"
        );
    }
}

// Effective permissions for captured recurrence shapes, including uncaptured neighbors.
mod verified_recurrence_shapes {
    use crate::common::Env;
    use chrono::{Duration, TimeZone, Utc};
    use twydo_core::compat::Matrix;
    use twydo_core::config::WriteMode;
    use twydo_core::edit::{Change, Op};
    use twydo_core::gate;
    use twydo_core::ical::value::IcalDateTime;
    use twydo_core::model::meta_edit::MetaJson;
    use twydo_core::model::{Alarm, Trigger};

    const FC: &str = "61ed74be3ba34212ab7476b698de1263";
    const U1: &str = "91fb1d1636754afda633eb2bda234417";
    const U2: &str = "be99b147d81b4df6a63dc134e559dab6";
    const RD: &str = "db95528b16fb4aa2b6a47e56a0a1000b";
    const RY: &str = "033d6526b6ba46999f3f510edecf888b";
    const SEED: &str = "after-upload/list1";
    const SET: &str = "first-phone-actions/list1";
    const BOUNDARY: &str = "boundary-and-checklist-complete/list1";
    const END: &str = "end-series-and-items/list1";
    const REOPEN: &str = "reopen-ended-and-complete-parent/list1";

    fn env(step: &str) -> Env {
        Env::new(
            WriteMode::Verified,
            &format!("complete/checklist-and-until/{step}"),
        )
    }
    fn now() -> chrono::DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 11, 4, 18, 0, 0).unwrap()
    }
    fn repeat(uid: &str, text: &str) -> Op {
        Op::Edit {
            uid: uid.into(),
            changes: vec![Change::Repeat(
                twydo_core::repeatinput::parse(text, now().date_naive(), &[]).unwrap(),
            )],
        }
    }
    // The boundaries pinned here predate the repeat round, which widened checklist rules.
    fn promoted() -> Matrix {
        crate::pre_round()
    }

    #[test]
    fn embedded_verified_operations_match_supported_phone_shapes() {
        let mut cases = Vec::new();
        for (step, uid, rule) in [
            (SEED, RD, "daily"),
            (SET, RD, "weekly"),
            (REOPEN, RD, "none"),
            (SEED, RY, "yearly"),
            (BOUNDARY, RY, "monthly"),
            (REOPEN, RY, "none"),
            (SEED, FC, "monthly"),
            (SET, FC, "weekly"),
            (SET, FC, "none"),
        ] {
            cases.push((step, repeat(uid, rule), 1));
        }
        for step in [SET, END] {
            cases.push((step, Op::Complete { uid: FC.into() }, 8));
        }
        for (step, uid, writes) in [
            (SEED, U1, 2),
            (SET, U1, 2),
            (BOUNDARY, U1, 1),
            (SEED, U2, 2),
            (SET, U2, 2),
            (BOUNDARY, U2, 1),
        ] {
            cases.push((step, Op::Complete { uid: uid.into() }, writes));
        }
        for uid in [U1, U2] {
            cases.push((END, Op::Reopen { uid: uid.into() }, 1));
        }
        cases.push((
            "remove-repeat-and-refinish/list1",
            Op::Reopen {
                uid: "7435cbd64d9443888f9eb8ebc84518f4".into(),
            },
            1,
        ));
        for (step, op, writes) in cases {
            let e = env(step);
            let mut store = e.store(Matrix::embedded().clone());
            store
                .apply(&e.snap(), &op, now())
                .unwrap_or_else(|err| panic!("{step} {op:?}: {err}"));
            assert_eq!(e.journal()[0].writes.len(), writes, "{step} {op:?}");
        }
    }

    #[test]
    fn promoted_until_and_checklist_verdicts_do_not_admit_uncaptured_contexts() {
        for (uid, step, op) in [
            (U1, SET, Op::Complete { uid: U1.into() }),
            (FC, SET, Op::Complete { uid: FC.into() }),
            (U1, END, Op::Reopen { uid: U1.into() }),
        ] {
            for shape in ["timed", "start", "alarm", "start-delay", "interval"] {
                let e = env(step);
                let mut snap = e.snap();
                let i = snap.find(uid).unwrap();
                let t = &mut snap.tasks[i];
                match shape {
                    "timed" => t.due = Some(IcalDateTime::Floating(now().naive_utc())),
                    "start" => t.start = Some(IcalDateTime::Date(now().date_naive())),
                    "alarm" => t.alarms.push(Alarm {
                        trigger: Trigger::Relative {
                            offset: Duration::minutes(-5),
                            related_end: true,
                        },
                        index: 0,
                    }),
                    "start-delay" => {
                        let mut m = MetaJson::parse(t.meta.raw.as_deref().unwrap()).unwrap();
                        m.set_i64("StartDayDelay", 1);
                        t.meta.raw = Some(m.encode());
                    }
                    "interval" => {
                        t.rrule = Some(
                            t.rrule
                                .as_ref()
                                .unwrap()
                                .replace("FREQ=", "INTERVAL=2;FREQ="),
                        )
                    }
                    _ => unreachable!(),
                }
                assert!(
                    gate::check(
                        &snap,
                        &promoted(),
                        WriteMode::Verified,
                        &op,
                        now().date_naive()
                    )
                    .is_err(),
                    "{uid} {shape}"
                );
            }
        }
        for (uid, step) in [(U1, SET), (FC, SET), (U1, END)] {
            for (text, raw) in [
                ("weekly until", "FREQ=WEEKLY;UNTIL=20261120"),
                ("yearly until", "FREQ=YEARLY;UNTIL=20281120"),
                ("interval until", "FREQ=DAILY;INTERVAL=2;UNTIL=20261120"),
            ] {
                let e = env(step);
                let mut snap = e.snap();
                let i = snap.find(uid).unwrap();
                snap.tasks[i].rrule = Some(raw.into());
                let op = if step == END {
                    Op::Reopen { uid: uid.into() }
                } else {
                    Op::Complete { uid: uid.into() }
                };
                assert!(
                    gate::check(
                        &snap,
                        &promoted(),
                        WriteMode::Verified,
                        &op,
                        now().date_naive()
                    )
                    .is_err(),
                    "{uid} {step} {text}"
                );
            }
        }
    }

    #[test]
    fn timed_until_is_refused_for_completion_and_reopening() {
        for (uid, step, op) in [
            (U1, SET, Op::Complete { uid: U1.into() }),
            (U2, SET, Op::Complete { uid: U2.into() }),
            (U1, END, Op::Reopen { uid: U1.into() }),
            (U2, END, Op::Reopen { uid: U2.into() }),
        ] {
            let mut snap = env(step).snap();
            assert!(
                gate::check(
                    &snap,
                    Matrix::embedded(),
                    WriteMode::Verified,
                    &op,
                    now().date_naive()
                )
                .is_ok(),
                "baseline {uid} {step}"
            );
            let i = snap.find(uid).unwrap();
            let rule = snap.tasks[i].rrule.as_mut().unwrap();
            let start = rule.find("UNTIL=").unwrap() + "UNTIL=".len();
            let end = rule[start..].find(';').map_or(rule.len(), |n| start + n);
            rule.replace_range(start..end, "20261120T120000Z");
            assert!(
                gate::check(
                    &snap,
                    Matrix::embedded(),
                    WriteMode::Verified,
                    &op,
                    now().date_naive()
                )
                .is_err(),
                "timed until {uid} {step}"
            );
        }
    }

    #[test]
    fn checklist_repeat_permissions_cover_only_the_captured_rules() {
        for step in [SEED, SET] {
            for text in [
                "daily",
                "yearly",
                "2w",
                "2m",
                "2nd tue",
                "monthly after done",
                "monthly 3 times",
                "monthly until 2027-03-10",
            ] {
                let e = env(step);
                let op = repeat(FC, text);
                assert!(
                    gate::check(
                        &e.snap(),
                        &promoted(),
                        WriteMode::Verified,
                        &op,
                        now().date_naive()
                    )
                    .is_err(),
                    "{step} {text}"
                );
            }
        }
    }
    #[test]
    fn newly_verified_daily_yearly_changes_do_not_enable_end_or_ordinal_edits() {
        for uid in [RD, RY] {
            for text in [
                "daily 3 times",
                "yearly until 2028-12-07",
                "mon thu",
                "2nd tue",
                "monthly after done",
            ] {
                let e = env(SET);
                assert!(
                    gate::check(
                        &e.snap(),
                        Matrix::embedded(),
                        WriteMode::Verified,
                        &repeat(uid, text),
                        now().date_naive()
                    )
                    .is_err(),
                    "{uid} {text}"
                );
            }
        }
    }
    #[test]
    fn review_regression_plain_checklist_mixed_repeat_save_needs_destination_edit() {
        let e = env(SEED);
        let mut op = repeat(FC, "monthly");
        if let Op::Edit { changes, .. } = &mut op {
            changes.push(Change::Summary("Synthetic renamed checklist".into()));
        }
        let before = e.files();
        let mut store = e.store(Matrix::embedded().clone());
        assert!(store.apply(&e.snap(), &op, now()).is_err());
        assert_eq!(e.files(), before);
        assert!(e.journal().is_empty());
    }

    #[test]
    fn review_regression_existing_until_interval_apis_remain_equivalent() {
        let e = env(SEED);
        for op in [
            repeat(U1, "2d until 2026-11-20"),
            Op::Edit {
                uid: U1.into(),
                changes: vec![Change::RepeatInterval(2)],
            },
        ] {
            assert!(
                gate::check(
                    &e.snap(),
                    Matrix::embedded(),
                    WriteMode::Verified,
                    &op,
                    now().date_naive()
                )
                .is_ok(),
                "{op:?}"
            );
        }
    }
    #[test]
    fn weekly_checklist_completion_refused_but_history_preservation_admitted() {
        let e = env("remove-repeat-and-refinish/list1");
        let snap = e.snap();
        assert!(
            gate::check(
                &snap,
                &crate::pre_round(),
                WriteMode::Verified,
                &Op::Complete { uid: FC.into() },
                now().date_naive()
            )
            .is_err(),
            "phone-captured weekly checklist still lacks completion evidence"
        );
        let history = "7435cbd64d9443888f9eb8ebc84518f4";
        for shape in ["timed", "start", "alarm"] {
            let mut snap = e.snap();
            let i = snap.find(history).unwrap();
            match shape {
                "timed" => snap.tasks[i].due = Some(IcalDateTime::Floating(now().naive_utc())),
                "start" => snap.tasks[i].start = Some(IcalDateTime::Date(now().date_naive())),
                _ => snap.tasks[i].alarms.push(Alarm {
                    trigger: Trigger::Relative {
                        offset: Duration::minutes(-5),
                        related_end: true,
                    },
                    index: 0,
                }),
            }
            assert!(
                gate::check(
                    &snap,
                    &crate::pre_round(),
                    WriteMode::Verified,
                    &Op::Reopen {
                        uid: history.into()
                    },
                    now().date_naive()
                )
                .is_ok(),
                "{shape}"
            );
        }
        let family = Env::new(
            WriteMode::Verified,
            "complete/family-lifecycle/complete-parent/list1",
        );
        assert!(
            gate::check(
                &family.snap(),
                &crate::pre_round(),
                WriteMode::Verified,
                &Op::Reopen {
                    uid: "14b5a37a52224e8c959b5002e2275fc9".into()
                },
                now().date_naive()
            )
            .is_ok(),
            "the dedicated family history row admits H7"
        );
    }
}

#[test]
fn verified_from_completion_edit_rows_do_not_enable_uncaptured_shapes() {
    let dir = tempfile::tempdir().unwrap();
    let list = dir.path().join("list");
    std::fs::create_dir(&list).unwrap();
    let seed = Path::new(env!("CARGO_MANIFEST_DIR")).join(
        "../../fixtures/set-due/from-completion/seeded-after-upload/list1/twydo-p8-rfra-fields-p.ics",
    );
    std::fs::copy(seed, list.join("fields.ics")).unwrap();
    let m = pre_unlock();
    let uid = "twydo-p8-rfra-fields-p";
    for (text, allowed) in [
        ("monthly after done", true),
        ("weekly after done", true),
        ("weekly", false),
        ("daily after done", false),
        ("yearly after done", false),
        ("monthly after done 3 times", false),
        ("3m after done", true),
        ("every 3 months after done", true),
        ("2w after done", true),
        ("3d after done", false),
        ("2y after done", false),
        ("3m after done until 2027-06-01", false),
    ] {
        let s = load_snap(dir.path());
        let op = Op::Edit {
            uid: uid.into(),
            changes: vec![Change::Repeat(Some(repeat(text)))],
        };
        assert_eq!(
            check(&s, &m, WriteMode::Verified, &op, today()).is_ok(),
            allowed,
            "{text}"
        );
    }
    for (rule, change, allowed) in [
        ("FREQ=MONTHLY", Change::Summary("changed".into()), true),
        ("FREQ=WEEKLY", Change::Summary("changed".into()), true),
        ("FREQ=YEARLY", Change::Summary("changed".into()), true),
        (
            "FREQ=MONTHLY;INTERVAL=2",
            Change::Summary("changed".into()),
            true,
        ),
        ("FREQ=MONTHLY", Change::RepeatInterval(2), true),
        ("FREQ=MONTHLY", Change::RepeatInterval(3), true),
        ("FREQ=WEEKLY", Change::RepeatInterval(3), true),
    ] {
        let mut s = load_snap(dir.path());
        let i = s.find(uid).unwrap();
        s.tasks[i].rrule = Some(rule.into());
        s.tasks[i].from_completion = true;
        let op = Op::Edit {
            uid: uid.into(),
            changes: vec![change],
        };
        assert_eq!(
            check(&s, &m, WriteMode::Verified, &op, today()).is_ok(),
            allowed,
            "{rule}: {op:?}"
        );
    }
}

#[test]
fn verified_from_completion_repeat_changes_require_captured_transitions() {
    let dir = tempfile::tempdir().unwrap();
    let list = dir.path().join("list");
    std::fs::create_dir(&list).unwrap();
    let seed = Path::new(env!("CARGO_MANIFEST_DIR")).join(
        "../../fixtures/set-due/from-completion/seeded-after-upload/list1/twydo-p8-rfra-fields-p.ics",
    );
    std::fs::copy(seed, list.join("fields.ics")).unwrap();
    let uid = "twydo-p8-rfra-fields-p";
    for (old, from_completion, new, allowed) in [
        (None, false, Some("monthly after done"), true),
        (None, false, Some("weekly after done"), false),
        (
            Some("FREQ=MONTHLY"),
            false,
            Some("monthly after done"),
            true,
        ),
        (
            Some("FREQ=MONTHLY"),
            false,
            Some("weekly after done"),
            false,
        ),
        (Some("FREQ=WEEKLY"), false, Some("weekly after done"), false),
        (
            Some("FREQ=WEEKLY"),
            false,
            Some("monthly after done"),
            false,
        ),
        (Some("FREQ=MONTHLY"), true, Some("weekly after done"), true),
        (Some("FREQ=MONTHLY"), true, Some("weekly"), false),
        (Some("FREQ=MONTHLY"), true, Some("monthly"), false),
        (Some("FREQ=MONTHLY"), true, None, true),
        (Some("FREQ=WEEKLY"), true, Some("monthly after done"), false),
        (Some("FREQ=WEEKLY"), true, Some("weekly"), true),
        (Some("FREQ=WEEKLY"), true, None, true),
        (None, false, Some("3m after done"), true),
        (Some("FREQ=MONTHLY"), false, Some("3m after done"), true),
        (
            Some("FREQ=MONTHLY;INTERVAL=2"),
            true,
            Some("monthly after done"),
            true,
        ),
        (Some("FREQ=WEEKLY;INTERVAL=2"), true, Some("weekly"), true),
        (Some("FREQ=WEEKLY"), false, Some("2w after done"), false),
    ] {
        let mut s = load_snap(dir.path());
        let i = s.find(uid).unwrap();
        s.tasks[i].rrule = old.map(str::to_owned);
        s.tasks[i].from_completion = from_completion;
        let op = Op::Edit {
            uid: uid.into(),
            changes: vec![Change::Repeat(new.map(repeat))],
        };
        assert_eq!(
            check(&s, Matrix::embedded(), WriteMode::Verified, &op, today()).is_ok(),
            allowed,
            "{old:?} from_completion={from_completion} -> {new:?}"
        );
    }
}

#[test]
fn verified_from_completion_due_edits_refuse_custom_zero_offset_alarms_atomically() {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join(
        "../../fixtures/set-due/from-completion/phone-time-added/list1/twydo-p8-rfra-fields-p.ics",
    );
    let original = std::fs::read_to_string(fixture).unwrap();
    let m = Matrix::embedded().clone();
    for variant in ["automatic", "custom", "related-end"] {
        let dir = tempfile::tempdir().unwrap();
        let list = dir.path().join("list");
        std::fs::create_dir(&list).unwrap();
        let text = match variant {
            "custom" => original.replace(
                "X-2DOAPP-ISAUTO;SHARE-SCOPE=GLOBAL:1",
                "X-2DOAPP-ISAUTO;SHARE-SCOPE=GLOBAL:0",
            ),
            "related-end" => original.replace("TRIGGER:PT0S", "TRIGGER;RELATED=END:PT0S"),
            _ => original.clone(),
        };
        let path = list.join("fields.ics");
        std::fs::write(&path, &text).unwrap();
        let s = load_snap(dir.path());
        let op = Op::Save {
            uid: "twydo-p8-rfra-fields-p".into(),
            changes: vec![
                Change::Summary("retained".into()),
                Change::Due(Some(Due::Time(today().and_hms_opt(11, 0, 0).unwrap()))),
            ],
            to: None,
        };
        assert_eq!(
            check(&s, &m, WriteMode::Verified, &op, today()).is_ok(),
            variant == "automatic",
            "{variant}"
        );
        assert_eq!(std::fs::read_to_string(path).unwrap(), text);
    }
}

#[test]
fn verified_from_completion_setting_refuses_reopened_history_but_keeps_live_foreign_series_ids() {
    use twydo_core::edit::reopen_one_time;
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/set-due/from-completion");
    let history = std::fs::read_dir(root.join("phone-fields-live-note/list1"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "ics"))
        .map(|p| parse(&std::fs::read(p).unwrap()).unwrap())
        .find(|c| {
            c.root
                .children_named("VTODO")
                .next()
                .unwrap()
                .prop("STATUS")
                .is_some_and(|p| p.value == "COMPLETED")
        })
        .unwrap();
    let mut reopened = history;
    reopen_one_time(
        &mut reopened,
        chrono::DateTime::parse_from_rfc3339("2026-11-04T21:00:00Z")
            .unwrap()
            .to_utc(),
    )
    .unwrap();
    let history_uid = reopened
        .root
        .children_named("VTODO")
        .next()
        .unwrap()
        .prop("UID")
        .unwrap()
        .value
        .clone();
    let dir = tempfile::tempdir().unwrap();
    let list = dir.path().join("list");
    std::fs::create_dir(&list).unwrap();
    std::fs::write(list.join("history.ics"), serialize(&reopened)).unwrap();
    let s = load_snap(dir.path());
    let op = Op::Edit {
        uid: history_uid,
        changes: vec![Change::Repeat(Some(repeat("monthly after done")))],
    };
    assert!(
        check(&s, Matrix::embedded(), WriteMode::Verified, &op, today()).is_err(),
        "reopened history must not become a second series with the old RUID"
    );

    let mut live = parse(
        &std::fs::read(root.join("seeded-after-upload/list1/twydo-p8-rfra-fields-p.ics")).unwrap(),
    )
    .unwrap();
    let p = live
        .root
        .children_named_mut("VTODO")
        .next()
        .unwrap()
        .prop_mut("X-2DOAPP-METADATA")
        .unwrap();
    let mut meta = MetaJson::parse(&p.value).unwrap();
    meta.set_str("RUID", "synthetic-phone-live-series-id");
    p.set_value(&meta.encode());
    std::fs::write(list.join("live.ics"), serialize(&live)).unwrap();
    let s = load_snap(dir.path());
    for change in [
        Change::Summary("safe live edit".into()),
        Change::Repeat(Some(repeat("weekly after done"))),
    ] {
        let op = Op::Edit {
            uid: "twydo-p8-rfra-fields-p".into(),
            changes: vec![change],
        };
        assert!(
            check(&s, Matrix::embedded(), WriteMode::Verified, &op, today()).is_ok(),
            "live opaque series IDs are supported"
        );
    }
}

mod recurring_checklist_writes {
    use super::*;
    use crate::common::{Env, recurrence::*};

    use twydo_core::model::TaskKind;

    fn env(step: &str) -> Env {
        Env::new(WriteMode::Verified, &format!("{CHECKLIST_B}/{step}"))
    }

    fn parent() -> NewTask {
        NewTask {
            kind: TaskKind::Checklist,
            due: Some(Due::Date(date(2026, 12, 10))),
            repeat: Some(repeat("monthly")),
            ..NewTask::plain("list1", "c")
        }
    }

    #[test]
    fn verified_checklist_rows_allow_only_captured_creation_and_text_conversion() {
        let e = env("phone-create-convert/list1");
        let s = e.snap();
        let m = crate::pre_round();
        for op in [
            Op::Create(parent()),
            Op::Create(NewTask {
                parent: Some(CHECKLIST_A_UID.into()),
                ..NewTask::plain("list1", "x")
            }),
            edit(
                CHECKLIST_A_UID,
                vec![
                    Change::Summary("A".into()),
                    Change::Description(Some("x".into())),
                ],
            ),
            edit("twydo-p8-c29-d", vec![Change::Kind(TaskKind::Checklist)]),
        ] {
            assert!(
                check(&s, &m, WriteMode::Verified, &op, today()).is_ok(),
                "{op:?}"
            );
            let mut baseline_only = m.clone();
            for row in &mut baseline_only.contract {
                row.twydo_to_iphone = twydo_core::compat::Verdict::Unverified;
            }
            assert!(
                check(&s, &baseline_only, WriteMode::Verified, &op, today()).is_err(),
                "baseline-only evidence cannot bypass phone acceptance"
            );
        }
        for change in [
            Change::Due(Some(Due::Date(date(2026, 12, 29)))),
            Change::Start(Some(Due::Date(date(2026, 12, 9)))),
            Change::RepeatInterval(2),
            Change::Kind(TaskKind::Project),
        ] {
            assert!(
                check(
                    &s,
                    &m,
                    WriteMode::Verified,
                    &edit(CHECKLIST_A_UID, vec![change.clone()]),
                    today()
                )
                .is_err(),
                "{change:?}"
            );
        }
        for text in [
            "weekly",
            "yearly",
            "2m",
            "monthly after done",
            "monthly 2 times",
        ] {
            let mut n = parent();
            if let Ok(Some(spec)) = twydo_core::repeatinput::parse(text, today(), &[]) {
                n.repeat = Some(spec);
                assert!(
                    check(&s, &m, WriteMode::Verified, &Op::Create(n), today()).is_err(),
                    "{text}"
                );
            } else {
                panic!("invalid negative repeat: {text}");
            }
        }
        for n in [
            NewTask {
                start: Some(Due::Date(date(2026, 12, 9))),
                ..parent()
            },
            NewTask {
                due: Some(Due::Time(date(2026, 12, 10).and_hms_opt(9, 0, 0).unwrap())),
                ..parent()
            },
            NewTask {
                due: Some(Due::Date(date(2026, 12, 31))),
                ..parent()
            },
        ] {
            assert!(
                check(&s, &m, WriteMode::Verified, &Op::Create(n.clone()), today()).is_err(),
                "{n:?}"
            );
        }
    }

    fn due(uid: &str, y: i32, m: u32, d: u32) -> Op {
        edit(uid, vec![Change::Due(Some(Due::Date(date(y, m, d))))])
    }

    fn set_meta_i64(t: &mut twydo_core::model::Task, key: &str, value: i64) {
        let mut meta = MetaJson::parse(t.meta.raw.as_deref().expect("JSON metadata")).unwrap();
        meta.set_i64(key, value);
        t.meta.raw = Some(meta.encode());
    }

    #[test]
    fn checklist_due_capability_changes_parent_and_cleans_inherited_items() {
        let e = Env::new(
            WriteMode::Verified,
            "complete/checklist-and-until/first-phone-actions/list1",
        );
        let s = e.snap();
        let m = Matrix::embedded().clone();
        let op = due(FC, 2026, 12, 11);
        assert_eq!(
            check(&s, &m, WriteMode::Verified, &op, today()),
            Ok(()),
            "shipping due row"
        );
        // Text fields keep their existing contract and compose with the scheduling contract.
        let mixed = edit(
            FC,
            vec![
                Change::Summary("FCa renamed".into()),
                Change::Description(Some("synthetic note".into())),
                Change::Due(Some(Due::Date(date(2026, 12, 11)))),
            ],
        );
        assert_eq!(check(&s, &m, WriteMode::Verified, &mixed, today()), Ok(()));

        let mut no_text_evidence = m.clone();
        no_text_evidence.contract.retain(|r| {
            !matches!(
                r.id,
                twydo_core::compat::ContractId::EditTitleResource
                    | twydo_core::compat::ContractId::EditNotesResource
            )
        });
        assert_eq!(
            check(&s, &no_text_evidence, WriteMode::Verified, &op, today()),
            Ok(())
        );
        assert!(
            check(&s, &no_text_evidence, WriteMode::Verified, &mixed, today()).is_err(),
            "mixed text needs its independent contract"
        );

        // An empty checklist has the same parent contract, without child cleanup.
        let p = s.find(FC).unwrap();
        for &c in s.children(p) {
            std::fs::remove_file(&s.tasks[c].path).unwrap();
        }
        let empty = e.snap();
        assert!(empty.children(empty.find(FC).unwrap()).is_empty());
        assert_eq!(
            check(&empty, &m, WriteMode::Verified, &op, today()),
            Ok(()),
            "empty checklist"
        );
    }

    #[test]
    fn checklist_due_capability_refuses_negative_neighbors() {
        use twydo_core::edit::Due;
        use twydo_core::ical::value::IcalDateTime;
        use twydo_core::model::{Alarm, Status, Trigger};

        let e = Env::new(
            WriteMode::Verified,
            "complete/checklist-and-until/first-phone-actions/list1",
        );
        let base = e.snap();
        let m = Matrix::embedded().clone();
        let p = base.find(FC).unwrap();
        let child = base.children(p)[0];
        let check_due = |s: &Snapshot, op: &Op, why: &str| {
            assert!(
                check(s, &m, WriteMode::Verified, op, today()).is_err(),
                "{why}"
            );
        };

        for d in [29, 31] {
            check_due(&base, &due(FC, 2026, 12, d), "day > 28");
        }
        check_due(&base, &edit(FC, vec![Change::Due(None)]), "missing due");
        let mut s = base.clone();
        s.tasks[p].due = Some(IcalDateTime::Floating(
            date(2026, 12, 10).and_hms_opt(9, 0, 0).unwrap(),
        ));
        check_due(&s, &due(FC, 2026, 12, 11), "timed current due");
        let mut s = base.clone();
        s.tasks[p].due = Some(IcalDateTime::Zoned {
            local: date(2026, 12, 10).and_hms_opt(9, 0, 0).unwrap(),
            tzid: "America/New_York".into(),
        });
        check_due(&s, &due(FC, 2026, 12, 11), "zoned current due");
        let mut s = base.clone();
        s.tasks[p].start = Some(IcalDateTime::Date(date(2026, 12, 9)));
        check_due(&s, &due(FC, 2026, 12, 11), "current start");
        let mut s = base.clone();
        s.tasks[p].alarms.push(Alarm {
            trigger: Trigger::Relative {
                offset: chrono::Duration::zero(),
                related_end: false,
            },
            index: 0,
        });
        check_due(&s, &due(FC, 2026, 12, 11), "current alarm");
        for rule in ["FREQ=MONTHLY;UNTIL=20270110", "FREQ=MONTHLY;COUNT=2"] {
            let mut s = base.clone();
            s.tasks[p].rrule = Some(rule.into());
            check_due(&s, &due(FC, 2026, 12, 11), rule);
        }
        let mut s = base.clone();
        s.tasks[p].from_completion = true;
        check_due(&s, &due(FC, 2026, 12, 11), "from completion");
        for (key, value) in [
            ("StartDayDelay", 1),
            ("StartDate", 1_800_000_000),
            ("duetime", 900),
        ] {
            let mut s = base.clone();
            set_meta_i64(&mut s.tasks[p], key, value);
            check_due(&s, &due(FC, 2026, 12, 11), key);
        }

        for target in [p, child] {
            for key in ["StartDayDelay", "StartDate", "duetime"] {
                let mut malformed = base.clone();
                let mut meta =
                    MetaJson::parse(malformed.tasks[target].meta.raw.as_deref().unwrap()).unwrap();
                meta.set_str(key, "unreadable-scheduling-value");
                malformed.tasks[target].meta.raw = Some(meta.encode());
                check_due(&malformed, &due(FC, 2026, 12, 11), key);
            }
        }
        let mut s = base.clone();
        s.tasks[child].rrule = Some("FREQ=WEEKLY".into());
        check_due(&s, &due(FC, 2026, 12, 11), "repeating item");
        let mut s = base.clone();
        s.tasks[child].kind = TaskKind::Checklist;
        check_due(&s, &due(FC, 2026, 12, 11), "nested item");
        let mut s = base.clone();
        s.tasks[child].meta.unreadable = true;
        check_due(&s, &due(FC, 2026, 12, 11), "unreadable item metadata");
        let mut s = base.clone();
        s.tasks[child].due = Some(IcalDateTime::Date(date(2026, 12, 9)));
        check_due(&s, &due(FC, 2026, 12, 11), "child-owned due");
        let mut s = base.clone();
        s.tasks[child].start = Some(IcalDateTime::Date(date(2026, 12, 9)));
        check_due(&s, &due(FC, 2026, 12, 11), "child start");
        let mut s = base.clone();
        s.tasks[child].status = Status::Cancelled;
        check_due(&s, &due(FC, 2026, 12, 11), "cancelled item");
        let mut s = base.clone();
        s.tasks[child].alarms.push(Alarm {
            trigger: Trigger::Relative {
                offset: chrono::Duration::zero(),
                related_end: false,
            },
            index: 0,
        });
        check_due(&s, &due(FC, 2026, 12, 11), "child alarm");
        let mut s = base.clone();
        let mut meta = MetaJson::parse(s.tasks[child].meta.raw.as_deref().unwrap()).unwrap();
        meta.set_str("parentuid", "synthetic-other-parent");
        s.tasks[child].meta.raw = Some(meta.encode());
        check_due(&s, &due(FC, 2026, 12, 11), "mismatched child link");
        let mut s = base.clone();
        s.tasks[p].meta.unreadable = true;
        check_due(&s, &due(FC, 2026, 12, 11), "unreadable parent metadata");

        for changes in [
            vec![
                Change::Due(Some(Due::Date(date(2026, 12, 11)))),
                Change::Start(Some(Due::Date(date(2026, 12, 9)))),
            ],
            vec![
                Change::Due(Some(Due::Date(date(2026, 12, 11)))),
                Change::RepeatInterval(2),
            ],
            vec![
                Change::Due(Some(Due::Date(date(2026, 12, 11)))),
                Change::Kind(TaskKind::Project),
            ],
            vec![
                Change::Due(Some(Due::Date(date(2026, 12, 11)))),
                Change::Repeat(twydo_core::repeatinput::parse("weekly", today(), &[]).unwrap()),
            ],
        ] {
            check_due(
                &base,
                &edit(FC, changes.clone()),
                "unsupported mixed change",
            );
        }

        let mut missing = m.clone();
        missing
            .contract
            .retain(|r| r.id != twydo_core::compat::ContractId::SetDueChecklist);
        assert!(
            check(
                &base,
                &missing,
                WriteMode::Verified,
                &due(FC, 2026, 12, 11),
                today()
            )
            .is_err(),
            "dedicated evidence is required"
        );
    }

    #[test]
    fn checklist_interval_capability_cli_and_card_are_equivalent() {
        use twydo_core::compat::Verdict;

        let e = Env::new(
            WriteMode::Verified,
            "complete/checklist-and-until/first-phone-actions/list1",
        );
        let s = e.snap();
        let mut candidate = crate::pre_round();
        let row = candidate
            .contract
            .iter_mut()
            .find(|r| r.id == twydo_core::compat::ContractId::SetRepeatChecklistInterval)
            .expect("dedicated interval row");
        row.iphone_baseline = Verdict::Pass;
        row.twydo_to_iphone = Verdict::Pass;
        row.iphone_to_twydo = Verdict::Pass;

        let cli = edit(FC, vec![Change::RepeatInterval(2)]);
        let card = edit(
            FC,
            vec![Change::Repeat(Some(
                twydo_core::repeatinput::parse("2m", today(), &[])
                    .unwrap()
                    .expect("2m"),
            ))],
        );
        assert_eq!(
            check(&s, &candidate, WriteMode::Verified, &cli, today()),
            Ok(()),
            "CLI interval 2"
        );
        assert_eq!(
            check(&s, &candidate, WriteMode::Verified, &card, today()),
            Ok(()),
            "card interval 2"
        );
        // The shipping matrix has no interval evidence and refuses both representations.
        assert!(
            check(&s, &crate::pre_round(), WriteMode::Verified, &cli, today()).is_err(),
            "shipping CLI interval"
        );
        assert!(
            check(&s, &crate::pre_round(), WriteMode::Verified, &card, today()).is_err(),
            "shipping card interval"
        );

        for changes in [
            vec![Change::Repeat(Some(
                twydo_core::repeatinput::parse("monthly 2 times", today(), &[])
                    .unwrap()
                    .expect("count"),
            ))],
            vec![Change::Repeat(Some(
                twydo_core::repeatinput::parse("monthly until 2027-01-10", today(), &[])
                    .unwrap()
                    .expect("until"),
            ))],
            vec![Change::RepeatInterval(3)],
            vec![
                Change::Due(Some(Due::Date(date(2026, 12, 11)))),
                Change::RepeatInterval(2),
            ],
        ] {
            assert!(
                check(
                    &s,
                    &candidate,
                    WriteMode::Verified,
                    &edit(FC, changes.clone()),
                    today()
                )
                .is_err(),
                "unsupported interval neighbor: {changes:?}"
            );
        }
        let mut missing = candidate.clone();
        missing
            .contract
            .retain(|r| r.id != twydo_core::compat::ContractId::SetRepeatChecklistInterval);
        assert!(
            check(&s, &missing, WriteMode::Verified, &cli, today()).is_err(),
            "dedicated interval evidence is required"
        );
    }
    #[test]
    fn checklist_interval_capability_rejects_anchor_end_and_class_changes() {
        use twydo_core::compat::Verdict;
        let e = Env::new(
            WriteMode::Verified,
            "complete/checklist-and-until/first-phone-actions/list1",
        );
        let s = e.snap();
        let mut candidate = crate::pre_round();
        let row = candidate
            .contract
            .iter_mut()
            .find(|r| r.id == twydo_core::compat::ContractId::SetRepeatChecklistInterval)
            .unwrap();
        row.iphone_baseline = Verdict::Pass;
        row.twydo_to_iphone = Verdict::Pass;
        row.iphone_to_twydo = Verdict::Pass;
        for text in [
            "2m after done",
            "2m 2 times",
            "2m until 2027-01-10",
            "mon thu",
            "2nd tue",
        ] {
            let repeat = twydo_core::repeatinput::parse(text, today(), &[]).unwrap();
            let op = edit(FC, vec![Change::Repeat(repeat)]);
            assert!(
                check(&s, &candidate, WriteMode::Verified, &op, today()).is_err(),
                "{text}"
            );
        }
        // Class changes never use the interval capability. Monthly -> weekly has
        // its own independently verified legacy contract and remains available.
        let weekly = edit(
            FC,
            vec![Change::Repeat(
                twydo_core::repeatinput::parse("weekly", today(), &[]).unwrap(),
            )],
        );
        assert_eq!(
            check(&s, &candidate, WriteMode::Verified, &weekly, today()),
            Ok(())
        );
        assert_eq!(
            check(
                &s,
                &crate::pre_round(),
                WriteMode::Verified,
                &weekly,
                today()
            ),
            Ok(())
        );
        for mode in [WriteMode::Verified, WriteMode::Test] {
            assert!(
                check(
                    &s,
                    &crate::pre_round(),
                    mode,
                    &edit(FC, vec![Change::RepeatInterval(2)]),
                    today()
                )
                .is_err()
            );
        }
        for key in [
            "RecurrenceValue",
            "RecurrenceType",
            "RecurrenceFrom",
            "RecurrenceEndType",
        ] {
            let mut malformed = s.clone();
            let p = malformed.find(FC).unwrap();
            set_meta_i64(&mut malformed.tasks[p], key, 99);
            for change in [
                Change::RepeatInterval(2),
                Change::Repeat(twydo_core::repeatinput::parse("2m", today(), &[]).unwrap()),
            ] {
                assert!(
                    check(
                        &malformed,
                        &candidate,
                        WriteMode::Verified,
                        &edit(FC, vec![change]),
                        today()
                    )
                    .is_err(),
                    "unrecognized source metadata {key}"
                );
            }
        }
        candidate
            .contract
            .iter_mut()
            .find(|r| r.id == twydo_core::compat::ContractId::SetRepeatChecklistInterval)
            .unwrap()
            .twydo_to_iphone = Verdict::Unverified;
        for change in [
            Change::RepeatInterval(2),
            Change::Repeat(twydo_core::repeatinput::parse("2m", today(), &[]).unwrap()),
        ] {
            assert!(
                check(
                    &s,
                    &candidate,
                    WriteMode::Verified,
                    &edit(FC, vec![change]),
                    today()
                )
                .is_err()
            );
        }
    }
}

mod individual_item_deletion {
    use super::*;
    use common::item_deletion as evidence;
    use twydo_core::compat::Verdict;
    use twydo_core::ical::value::IcalDateTime;
    use twydo_core::model::{Alarm, Status, Trigger};

    #[test]
    fn delete_uses_item_evidence_for_open_completed_last_and_repeating_items() {
        let matrix = evidence::matrix("pass");
        for (step, targets) in [
            (evidence::SEED, vec!["twydo-i27-c-a-q", "twydo-i27-p-a-q"]),
            (
                evidence::CLOSED,
                vec![
                    "twydo-i27-c-a-x",
                    "twydo-i27-p-a-x",
                    "twydo-i27-m-a-q",
                    "twydo-i27-w-a-q",
                ],
            ),
        ] {
            let e = evidence::env(step);
            let s = e.snap();
            for uid in targets {
                let op = Op::Delete { uid: uid.into() };
                assert_eq!(
                    check(&s, &matrix, WriteMode::Verified, &op, today()),
                    Ok(()),
                    "{uid}"
                );
                assert_eq!(
                    check(&s, Matrix::embedded(), WriteMode::Verified, &op, today()),
                    Ok(()),
                    "shipping matrix: {uid}"
                );
            }
        }
    }

    #[test]
    fn delete_has_its_own_bidirectional_verdict_and_does_not_authorize_other_operations() {
        let e = evidence::env(evidence::SEED);
        let s = e.snap();
        let op = Op::Delete {
            uid: "twydo-i27-c-a-q".into(),
        };
        let baseline = evidence::matrix("unverified");
        assert!(check(&s, &baseline, WriteMode::Verified, &op, today()).is_err());
        assert_eq!(check(&s, &baseline, WriteMode::Test, &op, today()), Ok(()));
        let m = evidence::matrix("pass");
        for other in [
            Op::Delete {
                uid: "twydo-i27-m-a".into(),
            },
            Op::Move {
                uid: "twydo-i27-c-a-q".into(),
                to: "list2".into(),
            },
            complete("twydo-i27-w-a"),
            reopen("twydo-i27-c-a-x"),
        ] {
            assert!(
                check(&s, &m, WriteMode::Verified, &other, today()).is_err(),
                "{other:?}"
            );
        }
        for column in ["baseline", "outbound", "inbound"] {
            let mut m = evidence::matrix("pass");
            let row = &mut m.contract[0];
            match column {
                "baseline" => row.iphone_baseline = Verdict::Unverified,
                "outbound" => row.twydo_to_iphone = Verdict::Unverified,
                _ => row.iphone_to_twydo = Verdict::Unverified,
            }
            assert!(
                check(&s, &m, WriteMode::Verified, &op, today()).is_err(),
                "{column}"
            );
        }
    }

    #[test]
    fn delete_preserves_recognized_schedules_without_execution_or_field_edit_verdicts() {
        let e = evidence::env(evidence::SEED);
        let base = e.snap();
        let matrix = evidence::matrix("pass");
        let q = base.find("twydo-i27-c-a-q").unwrap();
        let parent = base.parent(q).unwrap();
        let sibling = base.find("twydo-i27-c-a-x").unwrap();
        for rule in [
            "FREQ=DAILY",
            "FREQ=WEEKLY;INTERVAL=3",
            "FREQ=WEEKLY;BYDAY=MO,WE,FR",
            "FREQ=MONTHLY;INTERVAL=2",
            "FREQ=MONTHLY;BYMONTHDAY=-1",
            "FREQ=MONTHLY;BYDAY=2TU",
            "FREQ=MONTHLY;BYDAY=MO,TU,WE,TH,FR;BYSETPOS=-1",
            "FREQ=MONTHLY;BYDAY=SA,SU;BYSETPOS=1",
            "FREQ=YEARLY",
            "FREQ=MONTHLY;COUNT=3",
            "FREQ=MONTHLY;UNTIL=20270210",
        ] {
            let mut s = base.clone();
            s.tasks[parent].rrule = Some(rule.into());
            s.tasks[q].rrule = Some(rule.into());
            s.tasks[sibling].rrule = Some(rule.into());
            s.tasks[parent].from_completion = true;
            s.tasks[parent].status = Status::Cancelled;
            s.tasks[q].status = Status::Completed;
            s.tasks[sibling].status = Status::Cancelled;
            s.tasks[parent].start = Some(IcalDateTime::Date(date(2026, 12, 1)));
            s.tasks[parent].alarms.push(Alarm {
                trigger: Trigger::Absolute("2026-12-10T08:00:00Z".parse().unwrap()),
                index: 0,
            });
            assert_eq!(
                check(
                    &s,
                    &matrix,
                    WriteMode::Verified,
                    &Op::Delete {
                        uid: s.tasks[q].uid.clone()
                    },
                    today()
                ),
                Ok(()),
                "{rule}"
            );
        }
    }
}

mod capability_deletion {
    use super::*;
    use std::fs;

    use chrono::{DateTime, TimeZone, Utc};

    use common::Env;
    use twydo_core::compat::Matrix;
    use twydo_core::config::WriteMode;
    use twydo_core::edit::{Change, Op};
    use twydo_core::gate::{Blocked, check};
    use twydo_core::ical::value::IcalDateTime;
    use twydo_core::model::meta_edit::MetaJson;
    use twydo_core::model::{Alarm, Trigger};
    use twydo_core::views::Snapshot;

    const E: &str = "44123b09407c4ea1adae8f2ecdb64d49";
    const R: &str = "8f603cfaa41f4c229b9adcd6223e7393";
    const R1: &str = "35baad226105494080416dc20825f49c";
    const R2: &str = "72e9476833d14a77a76c64cafeedfa97";
    const R3: &str = "a8e8de2d00a24a8596cdd171fc971d4c";

    const CHECKLIST_A: &str = "12d762a5639e406c8ec865517882f130";
    const A_Q: &str = "2cb7991c71624ddda29877c098acad43";
    const A_Z: &str = "3199749e2ea64f10bdaebc00197768ca";
    const CHECKLIST_B: &str = "twydo-p8-c29-b";
    const B_Q: &str = "96ee97f3cc8c403391c57ec8b8e5d192";
    const D: &str = "twydo-p8-c29-d";

    const CA: &str = "twydo-i27-c-a";
    const CA_Q: &str = "twydo-i27-c-a-q";
    const PA: &str = "twydo-i27-p-a";
    const PLAIN_D: &str = "855a275473c34da9840a6a76c5f18385";

    fn instant() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 11, 4, 15, 0, 0).unwrap()
    }

    fn key(uid: &str) -> String {
        format!("list1/{uid}.ics")
    }

    fn check_uid(s: &Snapshot, m: &Matrix, uid: &str) -> Result<(), Blocked> {
        check(
            s,
            m,
            WriteMode::Verified,
            &Op::Delete { uid: uid.into() },
            today(),
        )
    }

    fn weekly(env: &Env, uid: &str) {
        let path = env.file(uid);
        let text = fs::read_to_string(&path)
            .unwrap()
            .replace("RRULE:FREQ=MONTHLY", "RRULE:FREQ=WEEKLY");
        fs::write(path, text).unwrap();
    }

    fn set_meta(s: &mut Snapshot, idx: usize, key: &str, value: &str) {
        let raw = s.tasks[idx]
            .meta
            .raw
            .clone()
            .expect("fixture has JSON metadata");
        let mut meta = MetaJson::parse(&raw).expect("fixture has JSON metadata");
        meta.set_str(key, value);
        s.tasks[idx].meta.raw = Some(meta.encode());
    }

    fn set_meta_i64(s: &mut Snapshot, idx: usize, key: &str, value: i64) {
        let raw = s.tasks[idx]
            .meta
            .raw
            .clone()
            .expect("fixture has JSON metadata");
        let mut meta = MetaJson::parse(&raw).expect("fixture has JSON metadata");
        meta.set_i64(key, value);
        s.tasks[idx].meta.raw = Some(meta.encode());
    }

    fn capability_matrix(verdict: &str) -> Matrix {
        crate::common::only(
            &[
                twydo_core::compat::ContractId::DeleteResource,
                twydo_core::compat::ContractId::DeleteFamily,
            ],
            "pass",
            verdict,
        )
    }

    fn baseline_matrix(baseline: &str) -> Matrix {
        crate::common::only(
            &[
                twydo_core::compat::ContractId::DeleteResource,
                twydo_core::compat::ContractId::DeleteFamily,
            ],
            baseline,
            "pass",
        )
    }

    #[test]
    fn capability_delete_removes_only_selected_resource_or_flat_family() {
        // A standalone weekly resource.
        let e = Env::new(
            WriteMode::Verified,
            "complete/standalone-lifecycle/edit/list1",
        );
        weekly(&e, E);
        let s = e.snap();
        assert_eq!(
            check_uid(&s, Matrix::embedded(), E),
            Ok(()),
            "standalone weekly"
        );
        // An empty weekly project.
        let e = Env::new(
            WriteMode::Verified,
            "complete/family-lifecycle/complete-parent/list1",
        );
        for child in [R1, R2, R3] {
            fs::remove_file(e.file(child)).unwrap();
        }
        weekly(&e, R);
        let s = e.snap();
        assert_eq!(
            check_uid(&s, Matrix::embedded(), R),
            Ok(()),
            "empty weekly project"
        );
        let before = e.files();
        let mut store = e.store(Matrix::embedded().clone());
        store
            .apply(&s, &Op::Delete { uid: R.into() }, instant())
            .unwrap();
        let after = e.files();
        assert!(!after.contains_key(&key(R)));
        for (path, bytes) in before {
            if path != key(R) {
                assert_eq!(after[&path], bytes, "{path}");
            }
        }

        // A nonempty recurring checklist.
        let e = Env::new(
            WriteMode::Verified,
            "complete/checklist-reset/phone-items-and-text/list1",
        );
        let s = e.snap();
        assert_eq!(
            check_uid(&s, Matrix::embedded(), CHECKLIST_A),
            Ok(()),
            "nonempty recurring checklist"
        );
        // The same checklist with no items.
        let e = Env::new(
            WriteMode::Verified,
            "complete/checklist-reset/phone-items-and-text/list1",
        );
        for child in [A_Q, A_Z] {
            fs::remove_file(e.file(child)).unwrap();
        }
        let s = e.snap();
        assert_eq!(
            check_uid(&s, Matrix::embedded(), CHECKLIST_A),
            Ok(()),
            "empty recurring checklist"
        );

        // Completed flat families: a project and a checklist.
        let e = Env::new(
            WriteMode::Verified,
            "delete/family-items/phone-complete-project/list1",
        );
        let s = e.snap();
        for uid in [PA, CA] {
            assert_eq!(
                check_uid(&s, Matrix::embedded(), uid),
                Ok(()),
                "completed {uid}"
            );
        }
    }

    #[test]
    fn capability_delete_preserves_series_history_and_other_resources() {
        let e = Env::new(
            WriteMode::Verified,
            "complete/family-lifecycle/complete-parent/list1",
        );
        let s = e.snap();
        let mut payload = s.clone();
        let r = payload.find(R).unwrap();
        payload.tasks[r].rrule = Some("FREQ=MONTHLY;COUNT=3".into());
        payload.tasks[r].from_completion = true;
        payload.tasks[r].start = Some(IcalDateTime::Date(date(2026, 12, 1)));
        payload.tasks[r].alarms.push(Alarm {
            trigger: Trigger::Relative {
                offset: chrono::Duration::minutes(-30),
                related_end: false,
            },
            index: 0,
        });
        payload.tasks[r].alarms.push(Alarm {
            trigger: Trigger::Absolute("2026-12-10T08:00:00Z".parse().unwrap()),
            index: 1,
        });
        assert_eq!(
            check_uid(&payload, Matrix::embedded(), R),
            Ok(()),
            "recognized date, start, alarm, count and completion metadata"
        );
    }

    #[test]
    fn capability_delete_rejects_unsafe_membership() {
        let m = Matrix::embedded();
        let s = snap();
        for uid in [
            "gate-broken-child",
            "gate-nested",
            "gate-plain-parent",
            "gate-dup",
        ] {
            assert!(s.find(uid).is_some(), "missing negative fixture {uid}");
            assert!(check_uid(&s, m, uid).is_err(), "{uid}");
        }

        let e = Env::new(WriteMode::Verified, "delete/family-items/seeded/list1");
        let base = e.snap();
        let parent = base.find(CA).unwrap();
        let child = base.find(CA_Q).unwrap();

        let mut s = base.clone();
        s.tasks.push(s.tasks[parent].clone());
        assert!(check_uid(&s, m, CA).is_err(), "duplicate target UID");

        let mut s = base.clone();
        s.tasks.push(s.tasks[child].clone());
        assert!(check_uid(&s, m, CA).is_err(), "duplicate child UID");

        let mut s = base.clone();
        s.tasks[child].blocked = Some("multiple parent links are not supported".into());
        assert!(check_uid(&s, m, CA).is_err(), "blocked child link");

        let mut s = base.clone();
        s.tasks[parent].parent = Some("unresolved-parent".into());
        assert!(check_uid(&s, m, CA).is_err(), "broken parent");

        let mut s = base.clone();
        s.tasks[child].collection = "list2".into();
        assert!(check_uid(&s, m, CA).is_err(), "cross-list child");

        let mut s = base.clone();
        s.tasks[child].meta.unreadable = true;
        assert!(check_uid(&s, m, CA).is_err(), "unreadable child metadata");

        let mut s = base.clone();
        s.tasks[child].rrule = Some("FREQ=HOURLY".into());
        assert!(check_uid(&s, m, CA).is_err(), "unrecognized child rule");

        let mut s = base.clone();
        set_meta_i64(&mut s, child, "TaskType", 9);
        assert!(check_uid(&s, m, CA).is_err(), "unknown child type");

        let e = Env::new(
            WriteMode::Verified,
            "complete/checklist-reset/phone-items-and-text/list1",
        );
        let mut s = e.snap();
        let b_child = s.find(B_Q).unwrap();
        set_meta(&mut s, b_child, "parentuid", "disagreeing-parent");
        assert!(
            check_uid(&s, m, CHECKLIST_B).is_err(),
            "disagreeing JSON link"
        );
        let mut s = e.snap();
        let b = s.find(CHECKLIST_B).unwrap();
        set_meta(&mut s, b, "parentuid", "synthetic-other-parent");
        assert!(
            check_uid(&s, m, CHECKLIST_B).is_err(),
            "JSON-only parent link"
        );
        assert!(s.find(D).is_some(), "fixture sanity");

        // Raw duplicate identities and multiple parent links are refused before use.
        for (target, extra) in [
            (CA, "UID:another-synthetic-identity"),
            (CA_Q, "RELATED-TO:twydo-i27-p-a"),
        ] {
            let e = Env::new(WriteMode::Verified, "delete/family-items/seeded/list1");
            let path = e.file(target);
            let raw = fs::read_to_string(&path)
                .unwrap()
                .replace("END:VTODO", &format!("{extra}\r\nEND:VTODO"));
            fs::write(path, raw).unwrap();
            let s = e.snap();
            assert!(s.find(CA).is_some(), "unsupported resource stays readable");
            assert!(check_uid(&s, m, CA).is_err(), "{extra}");
        }

        // Raw malformed TaskType values are refused, not treated as an absent type.
        let e = Env::new(
            WriteMode::Verified,
            "complete/standalone-lifecycle/edit/list1",
        );
        let path = e.file(PLAIN_D);
        let original = fs::read_to_string(&path).unwrap();
        assert!(original.contains("%22TaskType%22%3A0"));
        for value in [
            "%22TaskType%22%3A9",
            "%22TaskType%22%3A%229%22",
            "%22TaskType%22%3Atrue",
            "%22TaskType%22%3A1.5",
            "%22TaskType%22%3A%22checklist%22",
        ] {
            fs::write(&path, original.replace("%22TaskType%22%3A0", value)).unwrap();
            let s = e.snap();
            assert!(
                s.find(PLAIN_D).is_some(),
                "malformed resource stays readable"
            );
            assert!(check_uid(&s, m, PLAIN_D).is_err(), "{value}");
        }
        fs::write(&path, original).unwrap();
    }

    #[test]
    fn capability_delete_requires_its_own_evidence() {
        let e = Env::new(
            WriteMode::Verified,
            "complete/standalone-lifecycle/edit/list1",
        );
        weekly(&e, E);
        let s = e.snap();

        let empty = Matrix::from_toml_str("matrix_version = 2\n").unwrap();
        assert!(
            check_uid(&s, &empty, E).is_err(),
            "missing row keeps legacy refusal"
        );

        let m = capability_matrix("pass");
        assert_eq!(check_uid(&s, &m, E), Ok(()), "own row admits standalone");

        let unverified = capability_matrix("unverified");
        assert!(
            check_uid(&s, &unverified, E).is_err(),
            "unverified row refuses"
        );
        assert_eq!(
            check(
                &s,
                &unverified,
                WriteMode::Test,
                &Op::Delete { uid: E.into() },
                today()
            ),
            Ok(()),
            "test mode still needs the baseline"
        );

        let unsupported = baseline_matrix("unsupported");
        assert!(
            check_uid(&s, &unsupported, E).is_err(),
            "unsupported baseline refuses"
        );

        // Rule execution/edit verdicts neither authorize nor block resource removal.
        let e = Env::new(
            WriteMode::Verified,
            "complete/checklist-reset/phone-items-and-text/list1",
        );
        assert_eq!(
            check_uid(&e.snap(), &m, CHECKLIST_A),
            Ok(()),
            "family removal ignores failing rule verdicts"
        );

        // The matching case's row is required; a different new row does not dispatch.
        let only_standalone = crate::common::only(
            &[twydo_core::compat::ContractId::DeleteResource],
            "pass",
            "pass",
        );
        assert!(
            check_uid(&e.snap(), &only_standalone, CHECKLIST_A).is_err(),
            "flat family needs its own row"
        );

        let only_family = crate::common::only(
            &[twydo_core::compat::ContractId::DeleteFamily],
            "pass",
            "pass",
        );
        assert!(
            check_uid(&s, &only_family, E).is_err(),
            "standalone needs its own row"
        );

        // No other operation is admitted by these rows.
        let e = Env::new(
            WriteMode::Verified,
            "complete/family-lifecycle/complete-parent/list1",
        );
        let s = e.snap();
        for op in [
            Op::Move {
                uid: R.into(),
                to: "list2".into(),
            },
            Op::Complete { uid: R.into() },
            Op::Edit {
                uid: R.into(),
                changes: vec![Change::Summary("changed".into())],
            },
        ] {
            assert!(
                check(&s, &m, WriteMode::Verified, &op, today()).is_err(),
                "{op:?}"
            );
        }
    }
}

#[test]
fn individual_delete_refuses_ambiguous_malformed_cross_list_and_nested_families() {
    let e = common::item_deletion::env(common::item_deletion::SEED);
    let base = e.snap();
    let m = common::item_deletion::matrix("pass");
    let q = base.find("twydo-i27-c-a-q").unwrap();
    let parent = base.parent(q).unwrap();
    let sibling = base.find("twydo-i27-c-a-x").unwrap();
    let op = Op::Delete {
        uid: base.tasks[q].uid.clone(),
    };
    for member in [q, parent, sibling] {
        let mut s = base.clone();
        s.tasks[member].blocked = Some("synthetic unsupported resource".into());
        assert!(check(&s, &m, WriteMode::Verified, &op, today()).is_err());
        let mut s = base.clone();
        s.tasks[member].meta.unreadable = true;
        assert!(check(&s, &m, WriteMode::Verified, &op, today()).is_err());
        let mut s = base.clone();
        s.tasks[member].rrule = Some("FREQ=HOURLY".into());
        assert!(check(&s, &m, WriteMode::Verified, &op, today()).is_err());
        let mut s = base.clone();
        s.tasks.push(s.tasks[member].clone());
        assert!(check(&s, &m, WriteMode::Verified, &op, today()).is_err());
    }
    let mut s = base.clone();
    s.tasks[sibling].collection = "list2".into();
    assert!(check(&s, &m, WriteMode::Verified, &op, today()).is_err());
    let mut s = base.clone();
    s.tasks[parent].parent = Some("unresolved-parent".into());
    assert!(check(&s, &m, WriteMode::Verified, &op, today()).is_err());
    let s = snap();
    for uid in [
        "gate-broken-child",
        "gate-nested-child",
        "gate-nested-grandchild",
        "gate-plain-child",
        "gate-dup",
    ] {
        assert!(s.find(uid).is_some(), "missing negative fixture {uid}");
        assert!(
            check(
                &s,
                &m,
                WriteMode::Verified,
                &Op::Delete { uid: uid.into() },
                today()
            )
            .is_err(),
            "{uid}"
        );
    }
}

#[test]
fn history_task_capability_preserves_schedule_and_series() {
    let mut s = snap();
    let i = idx(&s, "gate-history");
    s.tasks[i].start = Some(twydo_core::ical::value::IcalDateTime::Date(today()));
    let m = crate::common::only(
        &[twydo_core::compat::ContractId::ReopenHistoryTask],
        "pass",
        "pass",
    );
    assert_eq!(
        check(
            &s,
            &m,
            WriteMode::Verified,
            &reopen("gate-history"),
            today()
        ),
        Ok(())
    );
}

#[test]
fn history_task_capability_refuses_live_cancelled_and_ended_series() {
    let m = crate::common::only(
        &[twydo_core::compat::ContractId::ReopenHistoryTask],
        "pass",
        "pass",
    );
    for uid in ["gate-done", "gate-monthly", "gate-cancelled-checklist-item"] {
        assert!(check(&snap(), &m, WriteMode::Verified, &reopen(uid), today()).is_err());
    }
    let mut s = snap();
    let i = idx(&s, "gate-history");
    s.tasks[i].rrule = Some("FREQ=MONTHLY;COUNT=1".into());
    assert!(
        check(
            &s,
            &m,
            WriteMode::Verified,
            &reopen("gate-history"),
            today()
        )
        .is_err()
    );
}

#[test]
fn history_task_capability_refuses_ambiguous_recurrence_metadata() {
    for field in [
        "RecurrenceType",
        "RecurrenceFrom",
        "RecurrenceValue",
        "RecurrenceEndType",
        "RecurrenceEndRepetitions",
        "RecurrenceEndRepetitionsOrig",
    ] {
        let mut s = snap();
        let i = idx(&s, "gate-history");
        let mut meta = MetaJson::parse(s.tasks[i].meta.raw.as_ref().unwrap()).unwrap();
        meta.set_str(field, "synthetic-malformed");
        s.tasks[i].meta.raw = Some(meta.encode());
        assert!(
            check(
                &s,
                Matrix::embedded(),
                WriteMode::Verified,
                &reopen("gate-history"),
                today()
            )
            .is_err(),
            "{field}"
        );
    }
}

#[test]
fn live_parent_with_foreign_series_identity_does_not_use_history_item_policy() {
    let env = common::Env::new(
        WriteMode::Verified,
        "complete/family-lifecycle/reopen-parent/list1",
    );
    let mut s = env.snap();
    let parent = s.find("14b5a37a52224e8c959b5002e2275fc9").unwrap();
    let child = "780885dd967342ec8953c6824f1d674b";
    let i = s.find(child).unwrap();
    s.tasks[parent].rrule = Some("FREQ=MONTHLY".into());
    s.tasks[i].status = twydo_core::model::Status::Completed;
    let m = common::matrix("pass", &[]);
    assert_eq!(
        check(&s, &m, WriteMode::Verified, &reopen(child), today()),
        Ok(())
    );
}

#[test]
fn capability_move_gate_is_independent_of_schedule_execution() {
    let s = snap();
    let m = crate::common::only(
        &[
            twydo_core::compat::ContractId::MoveResource,
            twydo_core::compat::ContractId::MoveFamily,
        ],
        "pass",
        "pass",
    );
    for uid in ["gate-weekly", "gate-yearly", "gate-monthly-alarm"] {
        let op = Op::Move {
            uid: uid.into(),
            to: "errands".into(),
        };
        assert_eq!(
            check(&s, &m, WriteMode::Verified, &op, today()),
            Ok(()),
            "{uid}"
        );
    }
    for uid in [
        "gate-project-child",
        "gate-broken-child",
        "gate-nested",
        "gate-dup",
    ] {
        let op = Op::Move {
            uid: uid.into(),
            to: "errands".into(),
        };
        assert!(
            check(&s, &m, WriteMode::Verified, &op, today()).is_err(),
            "{uid}"
        );
    }
    for to in ["inbox", "missing"] {
        assert!(
            check(
                &s,
                &m,
                WriteMode::Verified,
                &Op::Move {
                    uid: "gate-yearly".into(),
                    to: to.into()
                },
                today()
            )
            .is_err()
        );
    }
    let legacy = crate::common::only(&[], "pass", "pass");
    assert!(
        check(
            &s,
            &legacy,
            WriteMode::Verified,
            &Op::Move {
                uid: "gate-weekly".into(),
                to: "errands".into()
            },
            today()
        )
        .is_err()
    );
}

#[test]
fn capability_move_save_revalidates_permitted_transition_without_legacy_move_rows() {
    let env = common::Env::new(
        WriteMode::Verified,
        "complete/standalone-lifecycle/edit/list1",
    );
    let s = env.snap();
    let m = Matrix::embedded().clone();
    let op = Op::Save {
        uid: "0a04f22aeb294b719633c978fe1975e5".into(),
        changes: vec![Change::Kind(twydo_core::model::TaskKind::Project)],
        to: Some("list2".into()),
    };
    assert_eq!(check(&s, &m, WriteMode::Verified, &op, today()), Ok(()));
}

#[test]
fn reparent_candidate_refuses_ambiguous_links_nesting_and_closed_targets() {
    use common::Env;
    let e = Env::new(
        WriteMode::Verified,
        "complete/family-lifecycle/reopen-child/list1",
    );
    let k = "a8dcf93bcaa14211a07481eb87af8f11";
    let child = "c57dfd30e9574d6ba195117e73dcc6d9";
    let p = "09c49c2cd76f483498fc2ff3a0f66160";
    let m = crate::common::only(
        &[
            twydo_core::compat::ContractId::ReparentProject,
            twydo_core::compat::ContractId::ReparentChecklist,
            twydo_core::compat::ContractId::ReparentOutdent,
        ],
        "pass",
        "pass",
    );
    let make = |uid: &str, parent: Option<&str>, collection: &str| Op::Reparent {
        uid: uid.into(),
        parent: parent.map(str::to_owned),
        collection: collection.into(),
    };
    for op in [
        make(k, Some(p), "list1"),
        make(child, Some(child), "list1"),
        make(child, Some(k), "list1"),
        make(child, Some(p), "list2"),
    ] {
        assert!(
            check(&e.snap(), &m, WriteMode::Verified, &op, today()).is_err(),
            "{op:?}"
        );
    }
    let op = make(child, Some(p), "list1");
    assert!(check(&e.snap(), &m, WriteMode::Verified, &op, today()).is_ok());
    let original = std::fs::read(e.file(child)).unwrap();
    for malformed in ["json-link", "duplicate-link", "closed"] {
        let mut cal = parse(&original).unwrap();
        let t = cal.root.children_named_mut("VTODO").next().unwrap();
        match malformed {
            "json-link" => {
                let prop = t.prop_mut("X-2DOAPP-METADATA").unwrap();
                let mut meta = MetaJson::parse(&prop.value).unwrap();
                meta.set_str("parentuid", "unrelated");
                prop.set_value(&meta.encode());
            }
            "duplicate-link" => t.props.push(t.prop("RELATED-TO").unwrap().clone()),
            _ => t.prop_mut("STATUS").unwrap().set_value("COMPLETED"),
        }
        std::fs::write(e.file(child), serialize(&cal)).unwrap();
        assert!(
            check(&e.snap(), &m, WriteMode::Verified, &op, today()).is_err(),
            "{malformed}"
        );
    }
}

#[test]
fn reparent_refuses_hidden_descendant_of_selected_leaf() {
    let e = common::Env::new(
        WriteMode::Verified,
        "complete/family-lifecycle/reopen-child/list1",
    );
    let uid = "c57dfd30e9574d6ba195117e73dcc6d9";
    let source = std::fs::read(e.file(uid)).unwrap();
    let mut cal = parse(&source).unwrap();
    let t = cal.root.children_named_mut("VTODO").next().unwrap();
    t.prop_mut("UID")
        .unwrap()
        .set_value("synthetic-hidden-descendant");
    t.remove_props("RELATED-TO");
    let prop = t.prop_mut("X-2DOAPP-METADATA").unwrap();
    let mut meta = MetaJson::parse(&prop.value).unwrap();
    meta.set_str("parentuid", uid);
    prop.set_value(&meta.encode());
    std::fs::write(e.file("synthetic-hidden-descendant"), serialize(&cal)).unwrap();
    let m = crate::common::only(
        &[twydo_core::compat::ContractId::ReparentProject],
        "pass",
        "pass",
    );
    let op = Op::Reparent {
        uid: uid.into(),
        collection: "list1".into(),
        parent: Some("09c49c2cd76f483498fc2ff3a0f66160".into()),
    };
    assert!(check(&e.snap(), &m, WriteMode::Verified, &op, today()).is_err());
}

#[test]
fn resource_capabilities_refuse_duplicate_metadata() {
    for (fixture, uid, op) in [
        (
            "complete/family-lifecycle/reopen-child/list1",
            "a8dcf93bcaa14211a07481eb87af8f11",
            "delete",
        ),
        (
            "complete/family-lifecycle/reopen-child/list1",
            "a8dcf93bcaa14211a07481eb87af8f11",
            "move",
        ),
        (
            "complete/family-lifecycle/complete-parent/list1",
            "14b5a37a52224e8c959b5002e2275fc9",
            "reopen",
        ),
    ] {
        let e = common::Env::new(WriteMode::Verified, fixture);
        let mut cal = parse(&std::fs::read(e.file(uid)).unwrap()).unwrap();
        let t = cal.root.children_named_mut("VTODO").next().unwrap();
        t.props.push(t.prop("X-2DOAPP-METADATA").unwrap().clone());
        std::fs::write(e.file(uid), serialize(&cal)).unwrap();
        let op = match op {
            "delete" => Op::Delete { uid: uid.into() },
            "move" => Op::Move {
                uid: uid.into(),
                to: "list2".into(),
            },
            _ => Op::Reopen { uid: uid.into() },
        };
        assert!(
            check(
                &e.snap(),
                Matrix::embedded(),
                WriteMode::Verified,
                &op,
                today()
            )
            .is_err(),
            "{op:?}"
        );
    }
}

#[test]
fn history_reopen_refuses_ambiguous_lifecycle_properties() {
    let uid = "14b5a37a52224e8c959b5002e2275fc9";
    for name in ["STATUS", "COMPLETED", "PERCENT-COMPLETE"] {
        let e = common::Env::new(
            WriteMode::Verified,
            "complete/family-lifecycle/complete-parent/list1",
        );
        let mut cal = parse(&std::fs::read(e.file(uid)).unwrap()).unwrap();
        let t = cal.root.children_named_mut("VTODO").next().unwrap();
        t.props.push(t.prop(name).unwrap().clone());
        std::fs::write(e.file(uid), serialize(&cal)).unwrap();
        assert!(
            check(
                &e.snap(),
                Matrix::embedded(),
                WriteMode::Verified,
                &Op::Reopen { uid: uid.into() },
                today()
            )
            .is_err(),
            "{name}"
        );
    }
}

#[test]
fn resource_capabilities_refuse_internal_identity_collisions() {
    let head = "a8dcf93bcaa14211a07481eb87af8f11";
    let other = "09c49c2cd76f483498fc2ff3a0f66160";
    let e = common::Env::new(
        WriteMode::Verified,
        "complete/family-lifecycle/reopen-child/list1",
    );
    let mut cal = parse(&std::fs::read(e.file(other)).unwrap()).unwrap();
    let t = cal.root.children_named_mut("VTODO").next().unwrap();
    let prop = t.prop_mut("X-2DOAPP-METADATA").unwrap();
    let mut m = MetaJson::parse(&prop.value).unwrap();
    m.set_str("uid", head);
    prop.set_value(&m.encode());
    std::fs::write(e.file(other), serialize(&cal)).unwrap();
    for op in [
        Op::Delete { uid: head.into() },
        Op::Move {
            uid: head.into(),
            to: "list2".into(),
        },
    ] {
        assert!(
            check(
                &e.snap(),
                Matrix::embedded(),
                WriteMode::Verified,
                &op,
                today()
            )
            .is_err(),
            "{op:?}"
        );
    }
}

#[test]
fn reused_gate_facts_are_scoped_to_their_immutable_snapshot() {
    let env = common::Env::new(
        WriteMode::Verified,
        "complete/family-lifecycle/reopen-child/list1",
    );
    let parent = "a8dcf93bcaa14211a07481eb87af8f11";
    let member = "4a706b9a22b14576af63d06d9dc7db2e";
    let before = env.snap();
    let op = Op::Delete { uid: parent.into() };
    let checker =
        twydo_core::gate::Checker::new(&before, Matrix::embedded(), WriteMode::Verified, today());
    assert!(checker.check(&op).is_ok());
    // A JSON-only reference appears after the original snapshot's facts were built.
    let child = before.children(before.find(parent).unwrap())[0];
    let mut cal = parse(before.source(&before.tasks[child].path).unwrap()).unwrap();
    let todo = cal.root.children_named_mut("VTODO").next().unwrap();
    todo.prop_mut("UID").unwrap().set_value(member);
    todo.remove_props("RELATED-TO");
    let prop = todo.prop_mut("X-2DOAPP-METADATA").unwrap();
    let mut meta = MetaJson::parse(&prop.value).unwrap();
    meta.set_str("parentuid", parent);
    prop.set_value(&meta.encode());
    std::fs::write(env.file(member), serialize(&cal)).unwrap();
    let after = env.snap();
    let reloaded =
        twydo_core::gate::Checker::new(&after, Matrix::embedded(), WriteMode::Verified, today());
    assert!(
        reloaded
            .check(&op)
            .unwrap_err()
            .0
            .contains("agreeing standard and JSON")
    );
    // Reusing the old immutable snapshot does not import another snapshot's facts.
    assert!(checker.check(&op).is_ok());
    assert_eq!(
        reloaded.check(&op),
        check(
            &after,
            Matrix::embedded(),
            WriteMode::Verified,
            &op,
            today()
        )
    );
}

#[test]
fn text_capability_admits_closed_checklists_without_schedule_permissions() {
    use common::text_edit as text;
    let env = text::closed();
    let s = env.snap();
    let p = s.find(text::PARENT).unwrap();
    let m = crate::common::only(
        &[
            twydo_core::compat::ContractId::EditTitleResource,
            twydo_core::compat::ContractId::EditNotesResource,
        ],
        "pass",
        "pass",
    );
    for i in std::iter::once(p).chain(s.children(p).iter().copied()) {
        for change in [
            Change::Summary("New title".into()),
            Change::Description(Some("New notes".into())),
            Change::Description(None),
        ] {
            let op = edit(&s.tasks[i].uid, vec![change]);
            assert_eq!(
                check(&s, &m, WriteMode::Verified, &op, today()),
                Ok(()),
                "{op:?}"
            );
            assert_eq!(
                check(&s, Matrix::embedded(), WriteMode::Verified, &op, today()),
                Ok(())
            );
        }
    }
}

#[test]
fn text_capability_has_its_own_evidence_and_keeps_nontext_restrictions() {
    use common::text_edit as text;
    let env = text::closed();
    let s = env.snap();
    let title = edit(text::PARENT, vec![Change::Summary("New title".into())]);
    let absent = crate::common::only(&[], "pass", "pass");
    assert!(check(&s, &absent, WriteMode::Verified, &title, today()).is_err());
    let baseline = crate::common::only(
        &[
            twydo_core::compat::ContractId::EditTitleResource,
            twydo_core::compat::ContractId::EditNotesResource,
        ],
        "pass",
        "unverified",
    );
    assert!(check(&s, &baseline, WriteMode::Verified, &title, today()).is_err());
    assert!(check(&s, &baseline, WriteMode::Test, &title, today()).is_ok());
    let missing_baseline = crate::common::only(
        &[
            twydo_core::compat::ContractId::EditTitleResource,
            twydo_core::compat::ContractId::EditNotesResource,
        ],
        "unverified",
        "pass",
    );
    assert!(check(&s, &missing_baseline, WriteMode::Test, &title, today()).is_err());
    for changes in [
        vec![],
        vec![Change::RepeatInterval(2)],
        vec![
            Change::Summary("New".into()),
            Change::Due(Some(Due::Date(today()))),
        ],
        vec![
            Change::Summary("New".into()),
            Change::Kind(twydo_core::model::TaskKind::Project),
        ],
    ] {
        assert!(
            check(
                &s,
                Matrix::embedded(),
                WriteMode::Verified,
                &edit(text::PARENT, changes),
                today()
            )
            .is_err()
        );
    }
}

#[test]
fn text_capability_preserves_structural_refusals() {
    use common::text_edit as text;
    use twydo_core::ical::Property;
    for variant in [
        "uid",
        "summary",
        "description",
        "metadata",
        "unreadable",
        "type",
        "link",
        "json-link",
        "cross-list",
        "nested",
    ] {
        let env = text::closed();
        let s = env.snap();
        let child = s.tasks[s.children(s.find(text::PARENT).unwrap())[0]]
            .uid
            .clone();
        match variant {
            "uid" | "summary" | "description" | "metadata" => {
                text::mutate(&env, text::PARENT, |t| {
                    let name = match variant {
                        "uid" => "UID",
                        "summary" => "SUMMARY",
                        "description" => "DESCRIPTION",
                        _ => "X-2DOAPP-METADATA",
                    };
                    let p = t.prop(name).unwrap().clone();
                    t.insert_prop(p, None);
                })
            }
            "unreadable" => text::mutate(&env, text::PARENT, |t| {
                t.prop_mut("X-2DOAPP-METADATA")
                    .unwrap()
                    .set_value("<2Do Meta>%invalid")
            }),
            "type" | "json-link" => text::mutate(
                &env,
                if variant == "type" {
                    text::PARENT
                } else {
                    &child
                },
                |t| {
                    let prop = t.prop_mut("X-2DOAPP-METADATA").unwrap();
                    let mut meta = MetaJson::parse(&prop.value).unwrap();
                    if variant == "type" {
                        meta.set_i64("TaskType", 99);
                    } else {
                        meta.set_str("parentuid", "missing-parent");
                    }
                    prop.set_value(&meta.encode());
                },
            ),
            "link" => text::mutate(&env, &child, |t| {
                t.remove_props("RELATED-TO");
            }),
            "cross-list" => {
                std::fs::rename(
                    env.file(&child),
                    env.vdir.join("list2").join(format!("{child}.ics")),
                )
                .unwrap();
            }
            "nested" => text::mutate(&env, text::PARENT, |t| {
                t.insert_prop(Property::new("RELATED-TO", vec![], "missing-parent"), None)
            }),
            _ => unreachable!(),
        }
        let s = env.snap();
        assert!(
            check(
                &s,
                Matrix::embedded(),
                WriteMode::Verified,
                &edit(text::PARENT, vec![Change::Summary("New title".into())]),
                today()
            )
            .is_err(),
            "{variant}"
        );
    }
}

#[test]
fn text_capability_ignores_unchanged_schedule_and_lifecycle_shapes() {
    use common::text_edit as text;
    use twydo_core::ical::Property;
    for status in ["NEEDS-ACTION", "COMPLETED", "CANCELLED"] {
        for rule in [
            "FREQ=MONTHLY;INTERVAL=2",
            "FREQ=YEARLY;COUNT=3",
            "FREQ=WEEKLY;UNTIL=20271210",
            "FREQ=MONTHLY;BYMONTHDAY=-1",
        ] {
            let env = text::env();
            text::mutate(&env, text::PARENT, |t| {
                t.prop_mut("STATUS").unwrap().set_value(status);
                t.prop_mut("RRULE").unwrap().set_value(rule);
                t.prop_mut("DUE").unwrap().set_params(vec![]);
                t.prop_mut("DUE").unwrap().set_value("20261210T090000");
                let p = t.prop_mut("X-2DOAPP-METADATA").unwrap();
                let mut meta = MetaJson::parse(&p.value).unwrap();
                meta.set_i64("StartDate", 1796806800);
                meta.set_i64("RecurrenceFrom", 2);
                p.set_value(&meta.encode());
                t.insert_prop(Property::new("X-SYNTHETIC-OPAQUE", vec![], "keep"), None);
            });
            let s = env.snap();
            let op = edit(
                text::PARENT,
                vec![
                    Change::Summary("Text only".into()),
                    Change::Description(Some("Notes".into())),
                ],
            );
            assert_eq!(
                check(&s, Matrix::embedded(), WriteMode::Verified, &op, today()),
                Ok(()),
                "{status} {rule}"
            );
        }
    }
}

#[test]
fn text_capability_refuses_ambiguous_member_aliases_and_hidden_descendants() {
    use common::text_edit as text;
    for variant in ["alias-collision", "numeric-alias", "hidden-child"] {
        let env = text::closed();
        let s = env.snap();
        let child = s.tasks[s.children(s.find(text::PARENT).unwrap())[0]]
            .uid
            .clone();
        text::mutate(&env, &child, |todo| {
            let p = todo.prop_mut("X-2DOAPP-METADATA").unwrap();
            let mut meta = MetaJson::parse(&p.value).unwrap();
            if variant == "numeric-alias" {
                meta.set_i64("uid", 42);
            } else {
                meta.set_str("uid", "synthetic-child-alias");
            }
            p.set_value(&meta.encode());
        });
        if variant == "alias-collision" {
            std::fs::write(env.file("collision"), "BEGIN:VCALENDAR\nBEGIN:VTODO\nUID:synthetic-child-alias\nSUMMARY:Collision\nEND:VTODO\nEND:VCALENDAR\n").unwrap();
        } else if variant == "hidden-child" {
            let mut cal = parse(&std::fs::read(env.file(&child)).unwrap()).unwrap();
            let todo = cal.root.children_named_mut("VTODO").next().unwrap();
            todo.prop_mut("UID")
                .unwrap()
                .set_value("synthetic-hidden-child");
            todo.remove_props("RELATED-TO");
            let p = todo.prop_mut("X-2DOAPP-METADATA").unwrap();
            let mut meta = MetaJson::parse(&p.value).unwrap();
            meta.set_str("uid", "synthetic-hidden-child");
            meta.set_str("parentuid", "synthetic-child-alias");
            p.set_value(&meta.encode());
            std::fs::write(env.file("hidden"), serialize(&cal)).unwrap();
        }
        for uid in [text::PARENT, &child] {
            assert!(
                check(
                    &env.snap(),
                    Matrix::embedded(),
                    WriteMode::Verified,
                    &edit(uid, vec![Change::Summary("New".into())]),
                    today()
                )
                .is_err(),
                "{variant} {uid}"
            );
        }
    }
}

/// Completed repeating tasks are handled by the ended-series rule. A cancelled one is not an
/// ended last occurrence, which is all the unlock round observed: its reopen stays refused on
/// the shipped matrix even though the repeating-reopen rows now pass.
#[test]
fn reopening_a_cancelled_monthly_task_stays_refused() {
    let env = common::Env::new(
        WriteMode::Verified,
        "complete/recurrence-profiles/seed/list1",
    );
    let mut s = env.snap();
    let uid = "0c6980e28e1d4b0ea8b1d7ed1edb5d34";
    let i = s.tasks.iter().position(|t| t.uid == uid).unwrap();
    s.tasks[i].status = twydo_core::model::Status::Cancelled;
    let op = Op::Reopen { uid: uid.into() };
    for m in [Matrix::embedded(), &pre_unlock()] {
        assert_eq!(
            check(&s, m, WriteMode::Verified, &op, today())
                .unwrap_err()
                .to_string(),
            "reopening a repeating task that is not a completed, ended last occurrence is not \
             verified yet"
        );
    }
}

/// The shipped matrix before the unlock round, with the repeat round's candidate rows passing:
/// what the branch daemon wrote with during that round, and what its rows became.
fn candidate() -> Matrix {
    use twydo_core::compat::{ContractId as C, Verdict};
    let mut m = pre_unlock();
    for id in [
        C::SetRepeatProject,
        C::SetRepeatChecklistInterval,
        C::CompleteRecurringProjectFromCompletion,
        C::CreateRecurringChecklistVariant,
        C::CompleteRecurringChecklistVariant,
        C::SetRepeatFromCompletionStart,
    ] {
        common::set_contract(&mut m, id, Verdict::Pass);
    }
    m
}

/// The shipped matrix as it was before the repeat round and the unlock round: their rows
/// unverified. Tests of the boundaries those rounds moved keep their earlier statement on it.
fn pre_round() -> Matrix {
    use twydo_core::compat::{ContractId as C, Verdict};
    let mut m = pre_unlock();
    for id in [
        C::SetRepeatProject,
        C::SetRepeatChecklistInterval,
        C::CompleteRecurringProjectFromCompletion,
        C::CreateRecurringChecklistVariant,
        C::CompleteRecurringChecklistVariant,
        C::SetRepeatFromCompletionStart,
    ] {
        common::set_contract(&mut m, id, Verdict::Unverified);
    }
    m
}

/// Session B's `RP` with `rrule` (none for a plain project) and its completion anchor.
fn rp_with(rrule: Option<&str>, from_completion: bool) -> (tempfile::TempDir, Snapshot) {
    let (tmp, mut s) = session_snap();
    let i = idx(&s, RP);
    s.tasks[i].rrule = rrule.map(str::to_owned);
    s.tasks[i].from_completion = from_completion;
    (tmp, s)
}

mod project_repeat_round {
    use super::*;

    const PROJECT_FC_END: &str =
        "completing a recurring project that ends or repeats from completion is not verified yet";

    #[test]
    fn project_repeat_transitions_follow_the_captured_table() {
        for (old, fc, new, allowed) in [
            (Some("FREQ=MONTHLY"), false, Some("3m after done"), true),
            (
                Some("FREQ=MONTHLY;INTERVAL=3"),
                true,
                Some("2m after done"),
                true,
            ),
            (Some("FREQ=MONTHLY;INTERVAL=3"), true, None, true),
            (None, false, Some("monthly after done"), true),
            (Some("FREQ=MONTHLY"), false, Some("weekly"), true),
            (
                Some("FREQ=MONTHLY;INTERVAL=3"),
                true,
                Some("monthly"),
                false,
            ),
            (Some("FREQ=WEEKLY"), false, Some("2w after done"), false),
            (
                Some("FREQ=MONTHLY"),
                false,
                Some("monthly after done until 2027-06-01"),
                false,
            ),
        ] {
            let (_tmp, s) = rp_with(old, fc);
            let op = edit(RP, vec![Change::Repeat(new.map(repeat))]);
            let ctx = format!("{old:?} fc={fc} -> {new:?}");
            assert_eq!(
                check(&s, &candidate(), WriteMode::Verified, &op, today()).is_ok(),
                allowed,
                "{ctx}"
            );
            let shipped = check(&s, &crate::pre_round(), WriteMode::Verified, &op, today());
            assert!(shipped.is_err(), "shipped matrix admits {ctx}");
        }
    }

    #[test]
    fn project_repeat_mixed_save_with_refused_rule_refuses_whole_save() {
        let (_tmp, s) = rp_with(Some("FREQ=WEEKLY"), false);
        let op = Op::Save {
            uid: RP.into(),
            changes: vec![
                Change::Summary("RP renamed".into()),
                Change::Repeat(Some(repeat("2w after done"))),
            ],
            to: None,
        };
        assert!(check(&s, &candidate(), WriteMode::Verified, &op, today()).is_err());
    }

    #[test]
    fn after_done_project_completion_needs_its_contract() {
        let (_tmp, s) = rp_with(Some("FREQ=MONTHLY;INTERVAL=3"), true);
        assert_eq!(
            check(
                &s,
                &crate::pre_round(),
                WriteMode::Verified,
                &complete(RP),
                today()
            ),
            blocked(PROJECT_FC_END)
        );
        assert_eq!(
            check(
                &s,
                &candidate(),
                WriteMode::Verified,
                &complete(RP),
                today()
            ),
            Ok(())
        );
        let (_tmp, s) = rp_with(Some("FREQ=MONTHLY;COUNT=3"), true);
        for m in [&crate::pre_round(), &candidate()] {
            assert_eq!(
                check(&s, m, WriteMode::Verified, &complete(RP), today()),
                blocked(PROJECT_FC_END)
            );
        }
    }

    #[test]
    fn after_done_project_with_cancelled_item_refuses_completion() {
        let (_tmp, mut s) = rp_with(Some("FREQ=MONTHLY;INTERVAL=3"), true);
        let i = idx(&s, RP);
        let child = s.children(i)[0];
        s.tasks[child].status = twydo_core::model::Status::Cancelled;
        assert_eq!(
            check(
                &s,
                &candidate(),
                WriteMode::Verified,
                &complete(RP),
                today()
            ),
            blocked("completing a recurring project with cancelled items is not verified yet")
        );
    }
}

mod project_ending_boundaries {
    use super::*;

    /// Projects that end were not captured: no project repeat edit may write an end.
    #[test]
    fn project_repeat_refuses_ending_rules() {
        for text in ["monthly 3 times", "monthly until 2027-06-01"] {
            let (_tmp, s) = rp_with(Some("FREQ=MONTHLY"), false);
            let op = edit(RP, vec![Change::Repeat(Some(repeat(text)))]);
            assert!(
                check(&s, Matrix::embedded(), WriteMode::Verified, &op, today()).is_err(),
                "{text}"
            );
        }
    }
}

mod checklist_variant_round {
    use super::*;
    use crate::common::{Env, recurrence::*};
    use twydo_core::compat::Verdict;
    use twydo_core::ical::value::IcalDateTime;
    use twydo_core::model::{Status, TaskKind};

    fn convert_env() -> Env {
        Env::new(
            WriteMode::Verified,
            &format!("{CHECKLIST_B}/phone-create-convert/list1"),
        )
    }

    /// `FC`: a plain monthly checklist due 10 December with items.
    fn family_env() -> Env {
        Env::new(
            WriteMode::Verified,
            "complete/checklist-and-until/first-phone-actions/list1",
        )
    }

    fn checklist(text: &str, day: u32) -> NewTask {
        NewTask {
            kind: TaskKind::Checklist,
            due: Some(Due::Date(date(2026, 12, day))),
            repeat: Some(repeat(text)),
            ..NewTask::plain("list1", "c")
        }
    }

    fn set_meta(t: &mut twydo_core::model::Task, pairs: &[(&str, i64)]) {
        let mut meta = MetaJson::parse(t.meta.raw.as_deref().unwrap()).unwrap();
        for (k, v) in pairs {
            meta.set_i64(k, *v);
        }
        t.meta.raw = Some(meta.encode());
    }

    /// `uid` given `rrule` and anchor, with matching 2Do codes.
    fn reshaped(s: &mut Snapshot, uid: &str, rrule: &str, fc: bool) {
        let i = idx(s, uid);
        let r = twydo_core::model::repeat::parse_rrule(rrule).unwrap();
        s.tasks[i].rrule = Some(rrule.into());
        s.tasks[i].from_completion = fc;
        let kind = match r.freq {
            twydo_core::model::repeat::Freq::Weekly => 257,
            _ => 258,
        };
        set_meta(
            &mut s.tasks[i],
            &[
                ("RecurrenceType", kind),
                ("RecurrenceValue", i64::from(r.interval)),
                ("RecurrenceFrom", if fc { 2 } else { 1 }),
            ],
        );
    }

    #[test]
    fn checklist_variants_admit_only_the_composed_shapes() {
        let s = convert_env().snap();
        for (text, day, ok) in [
            ("monthly", 10, true),
            ("2w", 10, true),
            ("monthly after done", 10, true),
            ("3m after done", 10, true),
            ("monthly until 2026-12-10", 10, true),
            ("2m", 10, true),
            ("yearly", 10, false),
            ("3d", 10, false),
            ("2w", 30, false),
            ("2w until 2027-01-10", 10, false),
        ] {
            let op = Op::Create(checklist(text, day));
            assert_eq!(
                check(&s, &candidate(), WriteMode::Verified, &op, today()).is_ok(),
                ok,
                "{text} day {day}"
            );
            assert_eq!(
                check(&s, &crate::pre_round(), WriteMode::Verified, &op, today()).is_ok(),
                text == "monthly",
                "shipped {text} day {day}"
            );
        }
        // The unlock round admitted plain yearly on the shipped matrix.
        let yearly = Op::Create(checklist("yearly", 10));
        assert!(
            check(
                &s,
                Matrix::embedded(),
                WriteMode::Verified,
                &yearly,
                today()
            )
            .is_ok()
        );
        // C2: an after-done task converted to a checklist.
        let mut s = convert_env().snap();
        reshaped(&mut s, "twydo-p8-c29-d", "FREQ=MONTHLY;INTERVAL=3", true);
        let op = edit("twydo-p8-c29-d", vec![Change::Kind(TaskKind::Checklist)]);
        assert_eq!(
            check(&s, &candidate(), WriteMode::Verified, &op, today()),
            Ok(())
        );
        assert!(check(&s, &crate::pre_round(), WriteMode::Verified, &op, today()).is_err());
    }

    #[test]
    fn checklist_variant_completion_needs_its_contract() {
        for (rrule, fc) in [
            ("FREQ=WEEKLY;INTERVAL=2", false),
            ("FREQ=MONTHLY;INTERVAL=3", true),
            ("FREQ=MONTHLY;UNTIL=20261210", false),
        ] {
            let mut s = family_env().snap();
            reshaped(&mut s, FC, rrule, fc);
            let op = complete(FC);
            assert_eq!(
                check(&s, &candidate(), WriteMode::Verified, &op, today()),
                Ok(()),
                "{rrule}"
            );
            assert!(
                check(&s, &crate::pre_round(), WriteMode::Verified, &op, today()).is_err(),
                "shipped {rrule}"
            );
            let p = idx(&s, FC);
            let child = s.children(p)[0];
            s.tasks[child].status = Status::Cancelled;
            assert!(
                check(&s, &candidate(), WriteMode::Verified, &op, today()).is_err(),
                "cancelled item {rrule}"
            );
        }
    }

    #[test]
    fn checklist_interval_edit_needs_the_interval_contract() {
        let mut s = family_env().snap();
        reshaped(&mut s, FC, "FREQ=WEEKLY;INTERVAL=2", false);
        let op = edit(FC, vec![Change::RepeatInterval(3)]);
        assert!(check(&s, &crate::pre_round(), WriteMode::Verified, &op, today()).is_err());
        assert_eq!(
            check(&s, &candidate(), WriteMode::Verified, &op, today()),
            Ok(())
        );
        let mut no_interval = candidate();
        common::set_contract(
            &mut no_interval,
            twydo_core::compat::ContractId::SetRepeatChecklistInterval,
            Verdict::Unverified,
        );
        assert!(check(&s, &no_interval, WriteMode::Verified, &op, today()).is_err());
    }

    #[test]
    fn after_done_with_start_needs_its_contract() {
        let mut s = convert_env().snap();
        let i = idx(&s, "twydo-p8-c29-d");
        s.tasks[i].start = Some(IcalDateTime::Date(date(2026, 12, 7)));
        // 2026-12-07T00:00:00Z
        set_meta(&mut s.tasks[i], &[("StartDate", 1_796_601_600)]);
        let op = edit(
            "twydo-p8-c29-d",
            vec![Change::Repeat(Some(repeat("3m after done")))],
        );
        assert!(check(&s, &crate::pre_round(), WriteMode::Verified, &op, today()).is_err());
        assert_eq!(
            check(&s, &candidate(), WriteMode::Verified, &op, today()),
            Ok(())
        );
        s.tasks[i].start = Some(IcalDateTime::Floating(
            date(2026, 12, 7).and_hms_opt(9, 0, 0).unwrap(),
        ));
        set_meta(&mut s.tasks[i], &[("StartDate", 1_796_634_000)]);
        for m in [&crate::pre_round(), &candidate()] {
            assert!(check(&s, m, WriteMode::Verified, &op, today()).is_err());
        }
    }
}

mod project_round_boundaries {
    use super::*;
    use twydo_core::ical::value::IcalDateTime;

    /// The round observed after-done projects with a date-only due and no start or alert.
    #[test]
    fn after_done_project_completion_needs_a_date_only_schedule() {
        let (_tmp, s0) = rp_with(Some("FREQ=MONTHLY;INTERVAL=3"), true);
        let i = idx(&s0, RP);
        let mut timed = s0.clone();
        timed.tasks[i].due = Some(IcalDateTime::Floating(
            date(2026, 12, 15).and_hms_opt(9, 0, 0).unwrap(),
        ));
        let mut started = s0.clone();
        started.tasks[i].start = Some(IcalDateTime::Date(date(2026, 12, 12)));
        for (name, s) in [("timed due", timed), ("start", started)] {
            assert!(
                check(
                    &s,
                    Matrix::embedded(),
                    WriteMode::Verified,
                    &complete(RP),
                    today()
                )
                .is_err(),
                "{name}"
            );
        }
    }

    /// Projects take repeat changes only; their due/start edits were not captured.
    #[test]
    fn after_done_project_refuses_due_edits() {
        let (_tmp, s) = rp_with(Some("FREQ=MONTHLY"), true);
        let op = edit(RP, vec![Change::Due(Some(Due::Date(date(2026, 12, 16))))]);
        assert!(check(&s, Matrix::embedded(), WriteMode::Verified, &op, today()).is_err());
    }
}
mod checklist_and_start_boundaries {
    use super::*;
    use crate::common::{Env, recurrence::*};
    use twydo_core::ical::value::IcalDateTime;

    fn set_meta(t: &mut twydo_core::model::Task, pairs: &[(&str, i64)]) {
        let mut meta = MetaJson::parse(t.meta.raw.as_deref().unwrap()).unwrap();
        for (k, v) in pairs {
            meta.set_i64(k, *v);
        }
        t.meta.raw = Some(meta.encode());
    }

    /// Back from every 2 months to monthly: both shapes are admitted checklist rules.
    #[test]
    fn checklist_interval_can_return_to_one() {
        let e = Env::new(
            WriteMode::Verified,
            "complete/checklist-and-until/first-phone-actions/list1",
        );
        for change in [
            Change::RepeatInterval(1),
            Change::Repeat(Some(repeat("monthly"))),
        ] {
            let mut s = e.snap();
            let i = idx(&s, FC);
            s.tasks[i].rrule = Some("FREQ=MONTHLY;INTERVAL=2".into());
            set_meta(&mut s.tasks[i], &[("RecurrenceValue", 2)]);
            let op = edit(FC, vec![change.clone()]);
            assert_eq!(
                check(&s, &candidate(), WriteMode::Verified, &op, today()),
                Ok(()),
                "{change:?}"
            );
        }
    }

    /// T1 covered a date-only start; a timed start on an after-done task stays refused.
    #[test]
    fn after_done_completion_refuses_a_timed_start() {
        let e = Env::new(
            WriteMode::Verified,
            &format!("{CHECKLIST_B}/phone-create-convert/list1"),
        );
        let uid = "twydo-p8-c29-d";
        let mut s = e.snap();
        let i = idx(&s, uid);
        s.tasks[i].rrule = Some("FREQ=MONTHLY;INTERVAL=3".into());
        s.tasks[i].from_completion = true;
        set_meta(
            &mut s.tasks[i],
            &[
                ("RecurrenceValue", 3),
                ("RecurrenceFrom", 2),
                ("StartDate", 1_796_601_600),
            ],
        );
        s.tasks[i].start = Some(IcalDateTime::Date(date(2026, 12, 7)));
        assert_eq!(
            check(
                &s,
                Matrix::embedded(),
                WriteMode::Verified,
                &complete(uid),
                today()
            ),
            Ok(()),
            "date-only start (T1)"
        );
        s.tasks[i].start = Some(IcalDateTime::Floating(
            date(2026, 12, 7).and_hms_opt(9, 0, 0).unwrap(),
        ));
        set_meta(&mut s.tasks[i], &[("StartDate", 1_796_634_000)]);
        assert!(
            check(
                &s,
                Matrix::embedded(),
                WriteMode::Verified,
                &complete(uid),
                today()
            )
            .is_err(),
            "timed start"
        );
    }
}

mod unlock_round {
    use super::*;
    use crate::common::{Env, recurrence::*};
    use twydo_core::ical::value::IcalDateTime;

    /// A plain yearly date-only task due 2026-12-10.
    pub(super) fn yearly_snap() -> Snapshot {
        let mut s = snap();
        let i = idx(&s, "gate-yearly");
        s.tasks[i].due = Some(IcalDateTime::Date(date(2026, 12, 10)));
        s
    }

    #[test]
    fn user_refusals_reproduce_before_the_unlock_round() {
        let m = &pre_unlock();

        // Plain yearly, edited to "yearly after done": refused until the contract passes.
        let s = yearly_snap();
        let op = edit(
            "gate-yearly",
            vec![Change::Repeat(Some(repeat("yearly after done")))],
        );
        let err = check(&s, m, WriteMode::Verified, &op, today()).unwrap_err();
        assert!(err.to_string().contains("yearly-from-completion"), "{err}");

        // Creating a yearly after-done task, and completing one: both need the contract.
        let create = Op::Create(NewTask {
            due: Some(Due::Date(date(2026, 12, 10))),
            repeat: Some(repeat("yearly after done")),
            ..NewTask::plain("inbox", "Synthetic yearly after done")
        });
        let created = check(&s, m, WriteMode::Verified, &create, today()).unwrap_err();
        assert!(
            created.to_string().contains("yearly-from-completion"),
            "{created}"
        );
        let mut done = yearly_snap();
        let i = idx(&done, "gate-yearly");
        done.tasks[i].from_completion = true;
        let completed = check(
            &done,
            m,
            WriteMode::Verified,
            &complete("gate-yearly"),
            today(),
        )
        .unwrap_err();
        assert!(
            completed.to_string().contains("yearly-from-completion"),
            "{completed}"
        );
        let candidate = unlock_candidate();
        assert_eq!(
            check(&s, &candidate, WriteMode::Verified, &create, today()),
            Ok(())
        );
        assert_eq!(
            check(
                &done,
                &candidate,
                WriteMode::Verified,
                &complete("gate-yearly"),
                today()
            ),
            Ok(())
        );

        // A start date on a plain monthly checklist: refused.
        let e = Env::new(
            WriteMode::Verified,
            &format!("{CHECKLIST_B}/phone-create-convert/list1"),
        );
        let s = e.snap();
        let op = edit(
            CHECKLIST_A_UID,
            vec![Change::Start(Some(Due::Date(date(2026, 12, 7))))],
        );
        let err = check(&s, m, WriteMode::Verified, &op, today()).unwrap_err();
        assert!(
            err.to_string().contains("set-start.recurring-checklist"),
            "{err}"
        );
    }

    /// A standalone open task due 2026-12-10, date-only and without a start, as if its rule
    /// were `rrule` (`None`: a one-time task), anchored on completion when `fc`.
    pub(super) fn ad_snap(rrule: Option<&str>, fc: bool) -> Snapshot {
        let mut s = yearly_snap();
        let i = idx(&s, "gate-yearly");
        s.tasks[i].start = None;
        s.tasks[i].rrule = rrule.map(Into::into);
        s.tasks[i].from_completion = fc;
        s
    }

    fn ad_edit(s: &Snapshot, m: &Matrix, changes: Vec<Change>) -> Result<(), Blocked> {
        check(
            s,
            m,
            WriteMode::Verified,
            &edit("gate-yearly", changes),
            today(),
        )
    }

    fn to(text: &str) -> Vec<Change> {
        vec![Change::Repeat(Some(repeat(text)))]
    }

    #[test]
    fn yearly_after_done_follows_the_observed_transitions() {
        let m = unlock_candidate();
        let y = Some("FREQ=YEARLY");
        type Row<'a> = (Option<&'a str>, bool, Vec<Change>, bool, &'a str);
        let cases: [Row; 11] = [
            (
                None,
                false,
                to("yearly after done"),
                true,
                "none to after done",
            ),
            (
                y,
                false,
                to("yearly after done"),
                true,
                "yearly to after done",
            ),
            (
                y,
                true,
                vec![Change::Repeat(None)],
                true,
                "after done to none",
            ),
            (y, true, to("2y after done"), true, "after done to 2y"),
            (
                y,
                true,
                vec![Change::RepeatInterval(2)],
                true,
                "to interval 2",
            ),
            (
                y,
                false,
                to("2y after done"),
                true,
                "yearly to 2y after done",
            ),
            (
                Some("FREQ=MONTHLY"),
                true,
                to("yearly after done"),
                false,
                "monthly after done",
            ),
            (
                y,
                true,
                to("weekly after done"),
                false,
                "to weekly after done",
            ),
            (
                None,
                false,
                to("yearly after done until 2027-06-01"),
                false,
                "ending",
            ),
            (
                Some("FREQ=DAILY"),
                false,
                to("yearly after done"),
                false,
                "daily",
            ),
            (y, false, to("yearly after done 3 times"), false, "count"),
        ];
        for (rrule, fc, changes, ok, what) in cases {
            let s = ad_snap(rrule, fc);
            let r = ad_edit(&s, &m, changes.clone());
            assert_eq!(r.is_ok(), ok, "{what}: {r:?}");
            if ok {
                let r = ad_edit(&s, &pre_unlock(), changes.clone());
                assert!(r.is_err(), "{what}: refused before the unlock round");
                let r = ad_edit(&s, Matrix::embedded(), changes);
                assert!(r.is_ok(), "{what}: admitted on the shipped matrix: {r:?}");
            }
        }
    }

    #[test]
    fn yearly_after_done_with_a_start_stays_refused() {
        let m = unlock_candidate();
        let mut s = ad_snap(None, false);
        let i = idx(&s, "gate-yearly");
        s.tasks[i].start = Some(IcalDateTime::Date(date(2026, 12, 7)));
        assert!(ad_edit(&s, &m, to("yearly after done")).is_err());
        let mut s = ad_snap(Some("FREQ=YEARLY"), true);
        s.tasks[i].start = Some(IcalDateTime::Date(date(2026, 12, 7)));
        assert!(ad_edit(&s, &m, to("2y after done")).is_err());
    }

    #[test]
    fn yearly_after_done_on_a_project_stays_refused() {
        let m = unlock_candidate();
        let mut s = ad_snap(Some("FREQ=YEARLY"), false);
        let i = idx(&s, "gate-yearly");
        s.tasks[i].kind = twydo_core::model::TaskKind::Project;
        assert!(ad_edit(&s, &m, to("yearly after done")).is_err());
    }

    #[test]
    fn completing_other_series_does_not_need_the_yearly_contract() {
        let m = Matrix::embedded();
        for (rrule, fc) in [("FREQ=MONTHLY", true), ("FREQ=YEARLY", false)] {
            let s = ad_snap(Some(rrule), fc);
            let r = check(
                &s,
                m,
                WriteMode::Verified,
                &complete("gate-yearly"),
                today(),
            );
            let reason = r.err().map(|e| e.to_string()).unwrap_or_default();
            assert!(
                !reason.contains("yearly-from-completion"),
                "{rrule}: {reason}"
            );
        }
    }

    #[test]
    fn yearly_after_done_outside_the_captured_shape_is_refused_on_create_and_complete() {
        let m = unlock_candidate();
        let s = yearly_snap();
        let create = |f: &dyn Fn(&mut NewTask), text: &str| {
            let mut n = NewTask {
                due: Some(Due::Date(date(2026, 12, 10))),
                repeat: Some(repeat(text)),
                ..NewTask::plain("inbox", "Synthetic yearly after done")
            };
            f(&mut n);
            check(&s, &m, WriteMode::Verified, &Op::Create(n), today())
        };
        assert_eq!(create(&|_| {}, "yearly after done"), Ok(()));
        let r = create(&|_| {}, "yearly after done");
        assert!(r.is_ok());
        type NewFix = Box<dyn Fn(&mut NewTask)>;
        let bad: [(&str, NewFix, &str); 6] = [
            (
                "project",
                Box::new(|n| n.kind = twydo_core::model::TaskKind::Project),
                "yearly after done",
            ),
            (
                "start",
                Box::new(|n| n.start = Some(Due::Date(date(2026, 12, 7)))),
                "yearly after done",
            ),
            (
                "timed due",
                Box::new(|n| {
                    n.due = Some(Due::Time(date(2026, 12, 10).and_hms_opt(9, 0, 0).unwrap()))
                }),
                "yearly after done",
            ),
            (
                "day 29",
                Box::new(|n| n.due = Some(Due::Date(date(2026, 12, 29)))),
                "yearly after done",
            ),
            (
                "until",
                Box::new(|_| {}),
                "yearly after done until 2027-12-10",
            ),
            ("count", Box::new(|_| {}), "yearly after done 3 times"),
        ];
        for (what, f, text) in &bad {
            assert!(create(f, text).is_err(), "create {what}");
        }
        // Selectors are refused on create as on edit; another interval is admitted as on edit.
        let selector = |f: &dyn Fn(&mut twydo_core::model::repeat::RRule)| {
            let mut n = NewTask {
                due: Some(Due::Date(date(2026, 12, 10))),
                repeat: Some(repeat("yearly after done")),
                ..NewTask::plain("inbox", "Synthetic yearly after done")
            };
            f(&mut n.repeat.as_mut().unwrap().rule);
            check(&s, &m, WriteMode::Verified, &Op::Create(n), today())
        };
        assert!(selector(&|r| r.by_month = vec![3]).is_err(), "BYMONTH");
        assert!(
            selector(&|r| r.by_day = vec![(None, chrono::Weekday::Mon)]).is_err(),
            "BYDAY"
        );
        assert!(
            selector(&|r| r.by_month_day = vec![5]).is_err(),
            "BYMONTHDAY"
        );
        assert_eq!(create(&|_| {}, "2y after done"), Ok(()), "2y after done");
        let plain_create = Op::Create(NewTask {
            due: Some(Due::Date(date(2026, 12, 10))),
            repeat: Some(repeat("yearly after done")),
            ..NewTask::plain("inbox", "x")
        });
        assert!(
            check(
                &s,
                &pre_unlock(),
                WriteMode::Verified,
                &plain_create,
                today()
            )
            .is_err(),
            "refused before the unlock round"
        );
        assert_eq!(
            check(
                &s,
                Matrix::embedded(),
                WriteMode::Verified,
                &plain_create,
                today()
            ),
            Ok(()),
            "admitted on the shipped matrix"
        );

        let done = |f: &dyn Fn(&mut twydo_core::model::Task), rule: &str| {
            let mut s = ad_snap(Some(rule), true);
            let i = idx(&s, "gate-yearly");
            f(&mut s.tasks[i]);
            check(
                &s,
                &m,
                WriteMode::Verified,
                &complete("gate-yearly"),
                today(),
            )
        };
        assert_eq!(done(&|_| {}, "FREQ=YEARLY"), Ok(()));
        type TaskFix = Box<dyn Fn(&mut twydo_core::model::Task)>;
        let bad: [(&str, TaskFix, &str); 5] = [
            (
                "project",
                Box::new(|t| t.kind = twydo_core::model::TaskKind::Project),
                "FREQ=YEARLY",
            ),
            (
                "start",
                Box::new(|t| t.start = Some(IcalDateTime::Date(date(2026, 12, 7)))),
                "FREQ=YEARLY",
            ),
            (
                "timed due",
                Box::new(|t| {
                    t.due = Some(IcalDateTime::Floating(
                        date(2026, 12, 10).and_hms_opt(9, 0, 0).unwrap(),
                    ))
                }),
                "FREQ=YEARLY",
            ),
            ("until", Box::new(|_| {}), "FREQ=YEARLY;UNTIL=20271210"),
            ("count", Box::new(|_| {}), "FREQ=YEARLY;COUNT=3"),
        ];
        for (what, f, rule) in &bad {
            assert!(done(f, rule).is_err(), "complete {what}");
        }
        // The plain case: refused before the round, admitted on the shipped matrix.
        let s = ad_snap(Some("FREQ=YEARLY"), true);
        let done = complete("gate-yearly");
        assert!(check(&s, &pre_unlock(), WriteMode::Verified, &done, today()).is_err());
        assert_eq!(
            check(&s, Matrix::embedded(), WriteMode::Verified, &done, today()),
            Ok(())
        );
    }
}

mod checklist_start_round {
    use super::*;
    use crate::common::{Env, recurrence::*};
    use twydo_core::ical::value::IcalDateTime;
    use twydo_core::model::TaskKind;

    /// 2026-12-07T00:00:00Z.
    const DEC_7: i64 = 1_796_601_600;

    /// A recurring checklist due 2026-12-10 with its undated items, as if its rule were `rrule`
    /// (anchored on completion when `fc`) and, if `start`, started on 2026-12-07.
    pub(super) fn checklist(rrule: &str, fc: bool, start: bool) -> Snapshot {
        checklist_items(rrule, fc, start, None)
    }

    /// [`checklist`] with its first item dated on `first_item` (`YYYYMMDD`, written to the
    /// item's own resource as `DUE` with its `DTSTART` mirror) and the others undated: the
    /// items are rewritten on disk, so the model and the resources agree.
    pub(super) fn checklist_items(
        rrule: &str,
        fc: bool,
        start: bool,
        first_item: Option<&str>,
    ) -> Snapshot {
        let env = Env::new(
            WriteMode::Verified,
            "complete/checklist-and-until/first-phone-actions/list1",
        );
        let before = env.snap();
        let i = idx(&before, FC);
        for (n, &c) in before.children(i).iter().enumerate() {
            let path = env.file(&before.tasks[c].uid);
            let mut text: String = std::fs::read_to_string(&path)
                .unwrap()
                .split_inclusive('\n')
                .filter(|l| !l.starts_with("DUE") && !l.starts_with("DTSTART"))
                .collect();
            if n == 0
                && let Some(d) = first_item
            {
                text = text.replacen(
                    "\nSTATUS:",
                    &format!("\nDTSTART;VALUE=DATE:{d}\nDUE;VALUE=DATE:{d}\nSTATUS:"),
                    1,
                );
            }
            std::fs::write(&path, text).unwrap();
        }
        let mut s = env.snap();
        let i = idx(&s, FC);
        let r = twydo_core::model::repeat::parse_rrule(rrule).unwrap();
        let t = &mut s.tasks[i];
        t.rrule = Some(rrule.into());
        t.from_completion = fc;
        let mut meta = MetaJson::parse(t.meta.raw.as_deref().unwrap()).unwrap();
        meta.set_i64("RecurrenceValue", i64::from(r.interval));
        meta.set_i64("RecurrenceFrom", if fc { 2 } else { 1 });
        if start {
            meta.set_i64("StartDate", DEC_7);
            t.start = Some(IcalDateTime::Date(date(2026, 12, 7)));
        }
        t.meta.raw = Some(meta.encode());
        s
    }

    pub(super) fn start(d: u32) -> Change {
        Change::Start(Some(Due::Date(date(2026, 12, d))))
    }

    pub(super) fn run(s: &Snapshot, m: &Matrix, changes: Vec<Change>) -> Result<(), Blocked> {
        check(s, m, WriteMode::Verified, &edit(FC, changes), today())
    }

    const MONTHLY: (&str, bool) = ("FREQ=MONTHLY", false);
    const AFTER_DONE: (&str, bool) = ("FREQ=MONTHLY;INTERVAL=3", true);

    #[test]
    fn checklist_start_admits_only_date_only_starts_before_due() {
        let m = unlock_candidate();
        for (rule, fc) in [MONTHLY, AFTER_DONE] {
            let bare = checklist(rule, fc, false);
            let started = checklist(rule, fc, true);
            let title = || Change::Summary("Synthetic renamed".into());
            for (what, s, changes) in [
                ("set the start", &bare, vec![start(7)]),
                ("start with a title", &bare, vec![start(7), title()]),
                ("change the start", &started, vec![start(5)]),
                ("remove the start", &started, vec![Change::Start(None)]),
                ("title with a start", &started, vec![title()]),
            ] {
                assert_eq!(run(s, &m, changes), Ok(()), "{rule}: {what}");
            }
            let item = Op::Create(NewTask {
                parent: Some(FC.into()),
                ..NewTask::plain("list1", "Synthetic item")
            });
            assert_eq!(
                check(&started, &m, WriteMode::Verified, &item, today()),
                Ok(()),
                "{rule}: item added to a started checklist"
            );
            let timed = Change::Start(Some(Due::Time(
                date(2026, 12, 7).and_hms_opt(9, 0, 0).unwrap(),
            )));
            for (what, changes) in [
                ("start on the due", vec![start(10)]),
                ("start after the due", vec![start(12)]),
                ("timed start", vec![timed]),
                ("start with an alert", vec![start(7), Change::Alert(None)]),
                (
                    "due edit under a start",
                    vec![Change::Due(Some(Due::Date(date(2026, 12, 6))))],
                ),
                (
                    "interval edit under a start",
                    vec![Change::RepeatInterval(2)],
                ),
            ] {
                let s = if what.ends_with("under a start") {
                    &started
                } else {
                    &bare
                };
                assert!(run(s, &m, changes).is_err(), "{rule}: {what}");
            }
        }
        for (what, rule, fc) in [
            ("every 2 weeks", "FREQ=WEEKLY;INTERVAL=2", false),
            ("until", "FREQ=MONTHLY;UNTIL=20261210", false),
            ("count", "FREQ=MONTHLY;COUNT=2", false),
            ("yearly", "FREQ=YEARLY", false),
            ("every 2 months", "FREQ=MONTHLY;INTERVAL=2", false),
            (
                "after done with an end",
                "FREQ=MONTHLY;INTERVAL=3;COUNT=2",
                true,
            ),
        ] {
            let s = checklist(rule, fc, false);
            assert!(run(&s, &m, vec![start(7)]).is_err(), "{what}");
        }
        // A project's start keeps its own verdict: the round changes nothing for it.
        let (_tmp, project) = rp_with(Some("FREQ=MONTHLY"), false);
        let op = edit(RP, vec![start(7)]);
        assert_eq!(
            check(&project, &m, WriteMode::Verified, &op, today()),
            check(
                &project,
                Matrix::embedded(),
                WriteMode::Verified,
                &op,
                today()
            ),
            "project"
        );
        let mut task = snap();
        let i = idx(&task, "gate-yearly");
        task.tasks[i].kind = TaskKind::Task;
        assert!(
            check(
                &task,
                &m,
                WriteMode::Verified,
                &edit("gate-yearly", vec![start(7)]),
                today()
            )
            .is_ok(),
            "a plain task start is untouched"
        );
    }

    /// The start is written as a positive UTC midnight in `StartDate`: 1970-01-01 would be
    /// written as `0`, which reads back as no start, and earlier dates are negative. Both are
    /// refused; removing the start stays admitted.
    #[test]
    fn checklist_start_refuses_the_epoch_and_earlier() {
        let m = unlock_candidate();
        let on = |y, mo, d| Change::Start(Some(Due::Date(date(y, mo, d))));
        for (rule, fc) in [MONTHLY, AFTER_DONE] {
            let bare = checklist(rule, fc, false);
            for (what, change) in [
                ("1970-01-01", on(1970, 1, 1)),
                ("1969-12-31", on(1969, 12, 31)),
            ] {
                assert!(run(&bare, &m, vec![change]).is_err(), "{rule}: {what}");
            }
            assert_eq!(
                run(&bare, &m, vec![on(1970, 1, 2)]),
                Ok(()),
                "{rule}: 1970-01-02"
            );
            let started = checklist(rule, fc, true);
            assert_eq!(
                run(&started, &m, vec![Change::Start(None)]),
                Ok(()),
                "{rule}: removal"
            );
        }
    }

    /// Items that carry the checklist's date (2Do's own encoding) make a start change drop
    /// their dates; that cleanup was captured for a due edit only. Setting a first start on a
    /// checklist with such items stays refused.
    #[test]
    fn checklist_start_with_dated_items_stays_refused() {
        let s = checklist_items(MONTHLY.0, MONTHLY.1, false, Some("20261210"));
        assert!(run(&s, &unlock_candidate(), vec![start(7)]).is_err());
    }

    /// The round had no cancelled items: a start set, change or removal on a checklist with
    /// one is refused.
    #[test]
    fn checklist_start_refuses_a_cancelled_item() {
        let m = unlock_candidate();
        for (rule, fc) in [MONTHLY, AFTER_DONE] {
            for (started, change) in [
                (false, start(7)),
                (true, start(5)),
                (true, Change::Start(None)),
            ] {
                let mut s = checklist(rule, fc, started);
                let p = idx(&s, FC);
                let c = s.children(p)[0];
                assert_eq!(
                    run(&s, &m, vec![change.clone()]),
                    Ok(()),
                    "{rule}: {change:?}"
                );
                s.tasks[c].status = twydo_core::model::Status::Cancelled;
                assert!(
                    run(&s, &m, vec![change.clone()]).is_err(),
                    "{rule}: cancelled, {change:?}"
                );
            }
        }
    }

    /// Once a checklist has a start, an item carrying only the checklist's due (as Twydo's
    /// item add writes it) does not stop the start from being changed or removed: the start
    /// never touches the items (K2). An item with a date of its own still does.
    #[test]
    fn started_checklist_start_change_with_inherited_items() {
        let m = unlock_candidate();
        for (rule, fc) in [MONTHLY, AFTER_DONE] {
            let inherited = checklist_items(rule, fc, true, Some("20261210"));
            for change in [start(5), Change::Start(None)] {
                assert_eq!(
                    run(&inherited, &m, vec![change.clone()]),
                    Ok(()),
                    "{rule}: {change:?}"
                );
            }
            let own = checklist_items(rule, fc, true, Some("20261211"));
            for change in [start(5), Change::Start(None)] {
                assert!(
                    run(&own, &m, vec![change.clone()]).is_err(),
                    "{rule}: own {change:?}"
                );
            }
        }
    }

    #[test]
    fn checklist_start_is_refused_before_the_unlock_round() {
        let bare = checklist(MONTHLY.0, MONTHLY.1, false);
        let started = checklist(MONTHLY.0, MONTHLY.1, true);
        for (s, change) in [
            (&bare, start(7)),
            (&started, start(5)),
            (&started, Change::Start(None)),
        ] {
            let err = run(s, &pre_unlock(), vec![change.clone()]).unwrap_err();
            assert!(
                err.to_string().contains("set-start.recurring-checklist"),
                "{err}"
            );
            // The round passed: the shipped matrix admits the same edits.
            assert_eq!(run(s, Matrix::embedded(), vec![change]), Ok(()));
        }
    }

    /// The started checklists (K1-K3) were captured with undated items; an item Twydo added
    /// carries the checklist's due, which completion drops as inherited (verified cleanup). An
    /// item with a date of its own is refused on completion.
    #[test]
    fn completing_a_started_checklist_refuses_items_dated_on_their_own() {
        let m = unlock_candidate();
        for (rule, fc) in [MONTHLY, AFTER_DONE] {
            let at = |s: &Snapshot| check(s, &m, WriteMode::Verified, &complete(FC), today());
            assert_eq!(
                at(&checklist(rule, fc, true)),
                Ok(()),
                "{rule}: undated items"
            );
            assert_eq!(
                at(&checklist_items(rule, fc, true, Some("20261210"))),
                Ok(()),
                "{rule}: an item dated like the checklist"
            );
            assert!(
                at(&checklist_items(rule, fc, true, Some("20261211"))).is_err(),
                "{rule}: an item with its own date"
            );
        }
    }

    #[test]
    fn completing_a_checklist_with_a_start_needs_its_contract() {
        for (rule, fc) in [MONTHLY, AFTER_DONE] {
            let s = checklist(rule, fc, true);
            assert!(
                check(
                    &s,
                    &pre_unlock(),
                    WriteMode::Verified,
                    &complete(FC),
                    today()
                )
                .is_err(),
                "{rule} before the unlock round"
            );
            assert_eq!(
                check(
                    &s,
                    Matrix::embedded(),
                    WriteMode::Verified,
                    &complete(FC),
                    today()
                ),
                Ok(()),
                "{rule} on the shipped matrix"
            );
            assert_eq!(
                check(
                    &s,
                    &unlock_candidate(),
                    WriteMode::Verified,
                    &complete(FC),
                    today()
                ),
                Ok(()),
                "{rule} on the candidate"
            );
        }
    }
}

mod ending_round {
    use super::checklist_start_round::{checklist, checklist_items, run, start};
    use super::unlock_round::{ad_snap, yearly_snap};
    use super::*;
    use crate::common::recurrence::FC;
    use twydo_core::ical::value::IcalDateTime;
    use twydo_core::model::TaskKind;

    /// Session B's `RP` project as if its rule were `rrule`, due 2026-12-10, date-only and
    /// without a start.
    fn ending_project(rrule: &str, fc: bool) -> (tempfile::TempDir, Snapshot) {
        let (tmp, mut s) = rp_with(Some(rrule), fc);
        let i = idx(&s, RP);
        let t = &mut s.tasks[i];
        t.due = Some(IcalDateTime::Date(date(2026, 12, 10)));
        t.start = None;
        t.alarms.clear();
        let mut meta = MetaJson::parse(t.meta.raw.as_deref().unwrap()).unwrap();
        meta.remove("StartDate");
        meta.remove("duetime");
        t.meta.raw = Some(meta.encode());
        (tmp, s)
    }

    const PROJECT_ENDS: &str =
        "completing a recurring project that ends or repeats from completion is not verified yet";

    fn complete_with(s: &Snapshot, m: &Matrix, uid: &str) -> Result<(), Blocked> {
        check(s, m, WriteMode::Verified, &complete(uid), today())
    }

    #[test]
    fn ending_projects_complete_behind_their_contract() {
        let candidate = unlock_candidate();
        for rule in ["FREQ=MONTHLY;UNTIL=20261220", "FREQ=MONTHLY;COUNT=1"] {
            let (_tmp, s) = ending_project(rule, false);
            assert_eq!(complete_with(&s, &candidate, RP), Ok(()), "{rule}");
            assert_eq!(
                complete_with(&s, Matrix::embedded(), RP),
                Ok(()),
                "{rule} on the shipped matrix"
            );
            assert_eq!(
                complete_with(&s, &pre_unlock(), RP),
                blocked(PROJECT_ENDS),
                "{rule} before the round"
            );
        }
        for (what, rule, fc) in [
            (
                "an UNTIL with a next date",
                "FREQ=MONTHLY;UNTIL=20270320",
                false,
            ),
            ("2 times", "FREQ=MONTHLY;COUNT=2", false),
            ("after done 1 time", "FREQ=MONTHLY;COUNT=1", true),
            (
                "every 2 months, 1 time",
                "FREQ=MONTHLY;INTERVAL=2;COUNT=1",
                false,
            ),
        ] {
            let (_tmp, s) = ending_project(rule, fc);
            for m in [&candidate, &pre_unlock()] {
                assert!(complete_with(&s, m, RP).is_err(), "{what}");
            }
        }
        let (_tmp, mut base) = ending_project("FREQ=MONTHLY;COUNT=1", false);
        let i = idx(&base, RP);
        let mut started = base.clone();
        started.tasks[i].start = Some(IcalDateTime::Date(date(2026, 12, 7)));
        let mut timed = base.clone();
        timed.tasks[i].due = Some(IcalDateTime::Floating(
            date(2026, 12, 10).and_hms_opt(9, 0, 0).unwrap(),
        ));
        let child = base.children(i)[0];
        base.tasks[child].status = twydo_core::model::Status::Cancelled;
        for (what, s) in [
            ("a start", &started),
            ("a timed due", &timed),
            ("a cancelled item", &base),
        ] {
            for m in [&candidate, &pre_unlock()] {
                assert!(complete_with(s, m, RP).is_err(), "{what}");
            }
        }
    }

    /// The checklist as if its rule were `rrule`, due on `due` (day of December 2026).
    fn checklist_due(rrule: &str, fc: bool, due: u32) -> Snapshot {
        let mut s = checklist(rrule, fc, false);
        let i = idx(&s, FC);
        s.tasks[i].due = Some(IcalDateTime::Date(date(2026, 12, due)));
        s
    }

    fn create_checklist(text: &str, due: u32) -> Op {
        Op::Create(NewTask {
            kind: TaskKind::Checklist,
            due: Some(Due::Date(date(2026, 12, due))),
            repeat: Some(repeat(text)),
            ..NewTask::plain("inbox", "Synthetic checklist")
        })
    }

    #[test]
    fn yearly_and_count_checklists_follow_their_contracts() {
        let candidate = unlock_candidate();
        let at = |op: &Op, s: &Snapshot, m: &Matrix| check(s, m, WriteMode::Verified, op, today());
        let blank = yearly_snap();
        for text in ["yearly", "monthly 2 times"] {
            let op = create_checklist(text, 10);
            assert_eq!(at(&op, &blank, &candidate), Ok(()), "create {text}");
            assert_eq!(
                at(&op, &blank, Matrix::embedded()),
                Ok(()),
                "create {text} on the shipped matrix"
            );
            assert!(
                at(&op, &blank, &pre_unlock()).is_err(),
                "create {text} before"
            );
        }
        for (what, text, due) in [
            ("weekly 2 times", "weekly 2 times", 10),
            ("2y", "2y", 10),
            ("yearly after done", "yearly after done", 10),
            ("yearly until", "yearly until 2030-01-01", 10),
            (
                "monthly after done 2 times",
                "monthly after done 2 times",
                10,
            ),
            ("yearly on the 29th", "yearly", 29),
        ] {
            for m in [&candidate, &pre_unlock()] {
                assert!(
                    at(&create_checklist(text, due), &blank, m).is_err(),
                    "create {what}"
                );
            }
        }
        // Converting a yearly task, and completing each shape.
        let mut task = yearly_snap();
        let i = idx(&task, "gate-yearly");
        task.tasks[i].start = None;
        let convert = edit("gate-yearly", vec![Change::Kind(TaskKind::Checklist)]);
        assert_eq!(at(&convert, &task, &candidate), Ok(()), "convert yearly");
        assert_eq!(
            at(&convert, &task, Matrix::embedded()),
            Ok(()),
            "convert yearly on the shipped matrix"
        );
        assert!(
            at(&convert, &task, &pre_unlock()).is_err(),
            "convert before"
        );
        for (rule, fc, ok) in [
            ("FREQ=YEARLY", false, true),
            ("FREQ=MONTHLY;COUNT=2", false, true),
            ("FREQ=WEEKLY;COUNT=2", false, false),
            ("FREQ=YEARLY;INTERVAL=2", false, false),
            ("FREQ=YEARLY", true, false),
            ("FREQ=YEARLY;UNTIL=20300101", false, false),
            ("FREQ=MONTHLY;INTERVAL=3;COUNT=2", true, false),
        ] {
            let s = checklist(rule, fc, false);
            let done = complete_with(&s, &candidate, FC);
            assert_eq!(done.is_ok(), ok, "complete {rule} fc={fc}: {done:?}");
            if ok {
                assert!(
                    complete_with(&s, &pre_unlock(), FC).is_err(),
                    "complete {rule} before"
                );
                assert_eq!(
                    complete_with(&s, Matrix::embedded(), FC),
                    Ok(()),
                    "complete {rule} on the shipped matrix"
                );
            }
        }
        let s = checklist_due("FREQ=YEARLY", false, 29);
        assert!(
            complete_with(&s, &candidate, FC).is_err(),
            "due on the 29th"
        );
        // A start on one of these checklists is not admitted.
        for rule in ["FREQ=YEARLY", "FREQ=MONTHLY;COUNT=2"] {
            let s = checklist(rule, false, false);
            assert!(
                run(&s, &candidate, vec![start(7)]).is_err(),
                "start on {rule}"
            );
        }
        // Plain monthly still passes where the round changed nothing.
        let plain = checklist("FREQ=MONTHLY", false, false);
        for m in [&candidate, &pre_unlock()] {
            assert_eq!(complete_with(&plain, m, FC), Ok(()), "plain monthly");
        }
    }

    /// Yearly and count-ended checklists were captured with items undated or dated like the
    /// checklist: an item with a date or start of its own, open or completed, is refused.
    #[test]
    fn checklist_completion_refuses_items_dated_on_their_own() {
        use twydo_core::model::Status;
        let candidate = unlock_candidate();
        let with_item = |rule: &str, start: bool, f: &dyn Fn(&mut twydo_core::model::Task)| {
            let mut s = checklist(rule, false, start);
            let p = idx(&s, FC);
            let c = s.children(p)[0];
            f(&mut s.tasks[c]);
            complete_with(&s, &candidate, FC)
        };
        let dec = |d: u32| Some(IcalDateTime::Date(date(2026, 12, d)));
        for rule in ["FREQ=YEARLY", "FREQ=MONTHLY;COUNT=2"] {
            assert_eq!(with_item(rule, false, &|_| {}), Ok(()), "{rule}: undated");
            assert_eq!(
                complete_with(
                    &checklist_items(rule, false, false, Some("20261210")),
                    &candidate,
                    FC
                ),
                Ok(()),
                "{rule}: dated like the checklist"
            );
            assert!(
                complete_with(
                    &checklist_items(rule, false, false, Some("20261211")),
                    &candidate,
                    FC
                )
                .is_err(),
                "{rule}: dated on its own in its resource"
            );
            for (what, f) in [
                (
                    "own due",
                    &(|t: &mut twydo_core::model::Task| t.due = dec(11)) as &dyn Fn(&mut _),
                ),
                ("own start", &|t: &mut twydo_core::model::Task| {
                    t.start = dec(7)
                }),
                (
                    "completed with its own due",
                    &|t: &mut twydo_core::model::Task| {
                        t.status = Status::Completed;
                        t.due = dec(11);
                    },
                ),
            ] {
                assert!(with_item(rule, false, f).is_err(), "{rule}: {what}");
            }
        }
        // A plain monthly checklist keeps its earlier verdict for items dated like it.
        assert_eq!(
            with_item("FREQ=MONTHLY", false, &|t| t.due = dec(10)),
            Ok(()),
            "plain monthly"
        );
    }

    /// The monthly count shape was captured with `COUNT=2`: a zero count, which the parser
    /// accepts and the writer would treat as ended, is refused whether it was imported with
    /// matching metadata or typed as a request.
    #[test]
    fn monthly_count_checklists_refuse_a_zero_count() {
        use twydo_core::model::repeat::End;
        let candidate = unlock_candidate();
        let at = |op: &Op, s: &Snapshot| check(s, &candidate, WriteMode::Verified, op, today());
        // Imported: the rule and its metadata agree on zero repetitions.
        let mut s = checklist("FREQ=MONTHLY;COUNT=0", false, false);
        let i = idx(&s, FC);
        let t = &mut s.tasks[i];
        let mut meta = MetaJson::parse(t.meta.raw.as_deref().unwrap()).unwrap();
        meta.set_i64("RecurrenceEndType", 2);
        meta.set_i64("RecurrenceEndRepetitions", 0);
        meta.set_i64("RecurrenceEndRepetitionsOrig", 0);
        t.meta.raw = Some(meta.encode());
        assert!(
            at(&complete(FC), &s).is_err(),
            "imported COUNT=0 completion"
        );
        assert_eq!(
            at(
                &complete(FC),
                &checklist("FREQ=MONTHLY;COUNT=2", false, false)
            ),
            Ok(()),
            "COUNT=2 completion"
        );
        // Typed: a request built without the text parser.
        let mut zero = repeat("monthly 2 times");
        zero.rule.end = End::Count(0);
        let blank = yearly_snap();
        let create = |spec: &twydo_core::repeatinput::RepeatSpec| {
            Op::Create(NewTask {
                kind: TaskKind::Checklist,
                due: Some(Due::Date(date(2026, 12, 10))),
                repeat: Some(spec.clone()),
                ..NewTask::plain("inbox", "Synthetic checklist")
            })
        };
        assert_eq!(at(&create(&repeat("monthly 2 times")), &blank), Ok(()));
        assert!(at(&create(&zero), &blank).is_err(), "typed COUNT=0 create");
        let plain = checklist("FREQ=MONTHLY", false, false);
        let set = edit(FC, vec![Change::Repeat(Some(zero.clone()))]);
        assert!(at(&set, &plain).is_err(), "typed COUNT=0 repeat change");
    }

    /// The UID of the completed series under test: the project or the standalone task.
    fn ended_uid(s: &Snapshot) -> String {
        let done = twydo_core::model::Status::Completed;
        s.tasks
            .iter()
            .find(|t| t.status == done && (t.uid == RP || t.uid == "gate-yearly"))
            .unwrap()
            .uid
            .clone()
    }

    /// A completed series of `kind` at its last occurrence.
    fn ended(kind: TaskKind, rrule: &str, fc: bool) -> Snapshot {
        let mut s = ad_snap(Some(rrule), fc);
        let i = idx(&s, "gate-yearly");
        let t = &mut s.tasks[i];
        t.kind = kind;
        t.status = twydo_core::model::Status::Completed;
        let r = twydo_core::model::repeat::parse_rrule(rrule).unwrap();
        let mut meta = MetaJson::parse(t.meta.raw.as_deref().unwrap()).unwrap();
        meta.set_i64("RecurrenceValue", i64::from(r.interval));
        meta.set_i64("RecurrenceFrom", if fc { 2 } else { 1 });
        meta.set_i64("TaskType", if kind == TaskKind::Checklist { 1 } else { 0 });
        t.meta.raw = Some(meta.encode());
        s
    }

    #[test]
    fn ended_series_reopen_maps_to_its_row() {
        use twydo_core::compat::ContractId as C;
        let candidate = unlock_candidate();
        let row = |id: C| id.as_str().to_owned();
        let cases: [(&str, Snapshot, C); 6] = [
            (
                "monthly checklist",
                ended(TaskKind::Checklist, "FREQ=MONTHLY;COUNT=1", false),
                C::ReopenEndedChecklist,
            ),
            (
                "monthly task after done",
                ended(TaskKind::Task, "FREQ=MONTHLY;COUNT=1", true),
                C::ReopenFromCompletion,
            ),
            (
                "monthly task",
                ended(TaskKind::Task, "FREQ=MONTHLY;COUNT=1", false),
                C::ReopenRepeatingCalendar,
            ),
            (
                "yearly task",
                ended(TaskKind::Task, "FREQ=YEARLY;COUNT=1", false),
                C::ReopenRepeatingCalendar,
            ),
            (
                "weekly task",
                ended(TaskKind::Task, "FREQ=WEEKLY;COUNT=1", false),
                C::ReopenRepeatingOther,
            ),
            (
                "daily until task",
                ended(TaskKind::Task, "FREQ=DAILY;UNTIL=20261205", false),
                C::ReopenEndedDaily,
            ),
        ];
        let mut cases = Vec::from(cases);
        let (_tmp, mut project) = ending_project("FREQ=MONTHLY;COUNT=1", false);
        let i = idx(&project, RP);
        project.tasks[i].status = twydo_core::model::Status::Completed;
        cases.push(("monthly project", project, C::ReopenEndedProject));
        let (_tmp2, mut until) = ending_project("FREQ=MONTHLY;UNTIL=20261220", false);
        until.tasks[i].status = twydo_core::model::Status::Completed;
        cases.push(("project at its last until", until, C::ReopenEndedProject));
        cases.push((
            "monthly until task",
            ended(TaskKind::Task, "FREQ=MONTHLY;UNTIL=20261220", false),
            C::ReopenEndedMonthly,
        ));
        for (what, s, id) in &cases {
            let uid = ended_uid(s);
            for mode in [WriteMode::Verified, WriteMode::Test] {
                assert_eq!(
                    check(s, &candidate, mode, &reopen(&uid), today()),
                    Ok(()),
                    "{what} {mode:?}"
                );
                if matches!(
                    id,
                    C::ReopenEndedProject
                        | C::ReopenEndedChecklist
                        | C::ReopenRepeatingCalendar
                        | C::ReopenRepeatingOther
                ) {
                    assert_eq!(
                        check(s, Matrix::embedded(), mode, &reopen(&uid), today()),
                        Ok(()),
                        "{what} {mode:?} on the shipped matrix"
                    );
                }
                if matches!(id, C::ReopenEndedDaily | C::ReopenEndedMonthly) {
                    continue; // the two legacy rows are verified before the round
                }
                let err = check(s, &pre_unlock(), mode, &reopen(&uid), today()).unwrap_err();
                assert!(
                    err.to_string().contains(&row(*id)),
                    "{what} {mode:?}: {err}"
                );
            }
        }
        for (what, s) in [
            (
                "daily COUNT=1",
                ended(TaskKind::Task, "FREQ=DAILY;COUNT=1", false),
            ),
            (
                "weekly until",
                ended(TaskKind::Task, "FREQ=WEEKLY;UNTIL=20261205", false),
            ),
            (
                "yearly until",
                ended(TaskKind::Task, "FREQ=YEARLY;UNTIL=20261205", false),
            ),
            (
                "after done until",
                ended(TaskKind::Task, "FREQ=MONTHLY;UNTIL=20261205", true),
            ),
            (
                "after done checklist",
                ended(TaskKind::Checklist, "FREQ=MONTHLY;COUNT=1", true),
            ),
            (
                "COUNT=2",
                ended(TaskKind::Task, "FREQ=MONTHLY;COUNT=2", false),
            ),
        ] {
            let uid = ended_uid(&s);
            for mode in [WriteMode::Verified, WriteMode::Test] {
                assert_eq!(
                    check(&s, &candidate, mode, &reopen(&uid), today()),
                    blocked(twydo_core::edit::REOPEN_ENDED),
                    "{what} {mode:?}"
                );
            }
        }
    }

    #[test]
    fn reopening_one_item_of_an_open_recurring_checklist_stays_refused() {
        use twydo_core::model::Status;
        let mut m = Matrix::embedded().clone();
        common::set_contract(
            &mut m,
            twydo_core::compat::ContractId::ReopenEndedChecklist,
            twydo_core::compat::Verdict::Pass,
        );
        let mut s = checklist("FREQ=MONTHLY", false, false);
        let p = idx(&s, FC);
        let item = s.children(p)[0];
        s.tasks[item].status = Status::Completed;
        let uid = s.tasks[item].uid.clone();
        for mode in [WriteMode::Verified, WriteMode::Test] {
            assert!(
                check(&s, &m, mode, &reopen(&uid), today()).is_err(),
                "item of an open checklist {mode:?}"
            );
        }
        // The ended COUNT=1 checklist passes on the same matrix.
        let ended = ended(TaskKind::Checklist, "FREQ=MONTHLY;COUNT=1", false);
        let uid = ended_uid(&ended);
        assert_eq!(
            check(&ended, &m, WriteMode::Verified, &reopen(&uid), today()),
            Ok(())
        );
    }

    #[test]
    fn ended_checklist_reopen_refuses_items_with_their_own_schedule() {
        use twydo_core::model::{Alarm, Status, Trigger};
        let candidate = unlock_candidate();
        let ended_with = |f: &dyn Fn(&mut Snapshot, usize)| {
            let mut s = checklist("FREQ=MONTHLY;COUNT=1", false, false);
            let p = idx(&s, FC);
            s.tasks[p].status = Status::Completed;
            let item = s.children(p)[0];
            s.tasks[item].status = Status::Open;
            f(&mut s, item);
            check(&s, &candidate, WriteMode::Verified, &reopen(FC), today())
        };
        assert_eq!(ended_with(&|_, _| {}), Ok(()), "plain items");
        assert!(
            ended_with(&|s, c| s.tasks[c].alarms.push(Alarm {
                trigger: Trigger::Relative {
                    offset: chrono::Duration::minutes(-5),
                    related_end: true,
                },
                index: 0,
            }))
            .is_err(),
            "item alarm"
        );
        assert!(
            ended_with(&|s, c| s.tasks[c].start = Some(IcalDateTime::Date(date(2026, 12, 7))))
                .is_err(),
            "open item start"
        );
        assert!(
            ended_with(&|s, c| s.tasks[c].due = Some(IcalDateTime::Date(date(2026, 12, 11))))
                .is_err(),
            "item own due"
        );
        assert_eq!(
            ended_with(&|s, c| s.tasks[c].status = Status::Completed),
            Ok(()),
            "completed undated item"
        );
        // The round's ended checklists had undated items only: an item dated like the
        // checklist, or a completed item with dates of its own, would reopen as an open item
        // with a schedule the captures never showed.
        assert!(
            ended_with(&|s, c| s.tasks[c].due = Some(IcalDateTime::Date(date(2026, 12, 10))))
                .is_err(),
            "open item dated like the checklist"
        );
        for (what, f) in [
            (
                "completed item with its own start and due",
                &(|s: &mut Snapshot, c: usize| {
                    s.tasks[c].status = Status::Completed;
                    s.tasks[c].start = Some(IcalDateTime::Date(date(2026, 12, 7)));
                    s.tasks[c].due = Some(IcalDateTime::Date(date(2026, 12, 8)));
                }) as &dyn Fn(&mut Snapshot, usize),
            ),
            ("completed item with its own due", &|s, c| {
                s.tasks[c].status = Status::Completed;
                s.tasks[c].due = Some(IcalDateTime::Date(date(2026, 12, 8)));
            }),
        ] {
            assert!(ended_with(f).is_err(), "{what}");
        }
        assert!(
            ended_with(&|s, c| s.tasks[c].status = Status::Cancelled).is_err(),
            "cancelled item"
        );
    }

    /// The round's ended projects (PU, PC) had undated, uncancelled items, open or completed:
    /// an item with a schedule of its own, or a cancelled item, is refused on reopen (and an
    /// item with a schedule of its own on completion of the last occurrence).
    #[test]
    fn ended_project_reopen_refuses_items_with_their_own_schedule() {
        use twydo_core::model::Status;
        let candidate = unlock_candidate();
        let with_item = |done: bool, f: &dyn Fn(&mut twydo_core::model::Task)| {
            let (_tmp, mut s) = ending_project("FREQ=MONTHLY;COUNT=1", false);
            let p = idx(&s, RP);
            for c in s.children(p).to_vec() {
                s.tasks[c].due = None;
                s.tasks[c].start = None;
            }
            let c = s.children(p)[0];
            f(&mut s.tasks[c]);
            if done {
                s.tasks[p].status = Status::Completed;
                check(&s, &candidate, WriteMode::Verified, &reopen(RP), today())
            } else {
                complete_with(&s, &candidate, RP)
            }
        };
        let dec = |d: u32| Some(IcalDateTime::Date(date(2026, 12, d)));
        for done in [false, true] {
            assert_eq!(with_item(done, &|_| {}), Ok(()), "undated items {done}");
            for (what, f) in [
                (
                    "own due",
                    &(|t: &mut twydo_core::model::Task| t.due = dec(11))
                        as &dyn Fn(&mut twydo_core::model::Task),
                ),
                ("due like the project", &|t| t.due = dec(10)),
                ("own start", &|t| t.start = dec(7)),
                ("completed with its own due", &|t| {
                    t.status = Status::Completed;
                    t.due = dec(11);
                }),
            ] {
                assert!(with_item(done, f).is_err(), "{what} {done}");
            }
        }
        assert!(
            with_item(true, &|t| t.status = Status::Cancelled).is_err(),
            "reopen with a cancelled item"
        );
    }

    fn set_task_type(t: &mut twydo_core::model::Task, v: i64) {
        let mut meta = MetaJson::parse(t.meta.raw.as_deref().unwrap()).unwrap();
        meta.set_i64("TaskType", v);
        t.meta.raw = Some(meta.encode());
    }

    #[test]
    fn ended_reopen_of_a_plain_task_with_children_is_refused() {
        let candidate = unlock_candidate();
        // A completed, ended COUNT=1 task whose items still hang under it.
        let mut s = checklist("FREQ=MONTHLY;COUNT=1", false, false);
        let p = idx(&s, FC);
        let t = &mut s.tasks[p];
        t.kind = TaskKind::Task;
        t.status = twydo_core::model::Status::Completed;
        set_task_type(t, 0);
        assert!(!s.children(p).is_empty());
        for mode in [WriteMode::Verified, WriteMode::Test] {
            let err = check(&s, &candidate, mode, &reopen(FC), today()).unwrap_err();
            assert!(
                err.to_string().contains("subtasks of a plain task"),
                "{mode:?}: {err}"
            );
        }
    }

    #[test]
    fn reopening_a_repeating_calendar_task_needs_its_writing_direction_in_test_mode() {
        use twydo_core::compat::{ContractId as C, Verdict};
        let s = ended(TaskKind::Task, "FREQ=MONTHLY;COUNT=1", false);
        let uid = ended_uid(&s);
        let mut m = Matrix::embedded().clone();
        let row = m
            .contract
            .iter_mut()
            .find(|r| r.id == C::ReopenRepeatingCalendar)
            .unwrap();
        row.iphone_baseline = Verdict::Pass;
        row.iphone_to_twydo = Verdict::Pass;
        row.twydo_to_iphone = Verdict::Unverified;
        let err = check(&s, &m, WriteMode::Test, &reopen(&uid), today()).unwrap_err();
        assert!(err.to_string().contains("twydo_to_iphone"), "{err}");
    }
}

const UNLOCK_ROWS: [twydo_core::compat::ContractId; 10] = {
    use twydo_core::compat::ContractId as C;
    [
        C::SetRepeatYearlyFromCompletion,
        C::SetStartRecurringChecklist,
        C::CompleteRecurringProjectEnded,
        C::CreateRecurringChecklistYearlyCount,
        C::CompleteRecurringChecklistYearlyCount,
        C::ReopenEndedProject,
        C::ReopenEndedChecklist,
        C::ReopenRepeatingCalendar,
        C::ReopenRepeatingOther,
        C::ReopenFromCompletion,
    ]
};

/// The shipped matrix with the unlock round's ten rows passing: what the branch daemon writes
/// with during the round, and what the rows become when their shapes match.
fn unlock_candidate() -> Matrix {
    let mut m = Matrix::embedded().clone();
    for id in UNLOCK_ROWS {
        common::set_contract(&mut m, id, twydo_core::compat::Verdict::Pass);
    }
    m
}

/// The shipped matrix as it was before the unlock round: the six new rows unverified and the
/// four reopen rows at their earlier verdicts. Boundary tests keep their meaning on it.
fn pre_unlock() -> Matrix {
    use twydo_core::compat::Verdict::*;
    let mut m = Matrix::embedded().clone();
    for (id, verdicts) in UNLOCK_ROWS.into_iter().zip([
        [Unverified; 3],
        [Unverified; 3],
        [Unverified; 3],
        [Unverified; 3],
        [Unverified; 3],
        [Unverified; 3],
        [Unverified; 3],
        [Pass, Unverified, Pass],
        [Unverified; 3],
        [Unverified; 3],
    ]) {
        let row = m.contract.iter_mut().find(|r| r.id == id).unwrap();
        [
            row.iphone_baseline,
            row.twydo_to_iphone,
            row.iphone_to_twydo,
        ] = verdicts;
    }
    m
}
