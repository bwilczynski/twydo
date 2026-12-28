//! What an operation changes on the new format (`own::effects`).

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use chrono::{DateTime, TimeZone, Utc};
use chrono_tz::Tz;
use twydo_core::config::{Config, StorageFormat};
use twydo_core::edit::{Change, NewTask, Op, Placement};
use twydo_core::own::{Completion, Effects, Head, Member, Role, Slot, Subject, effects};
use twydo_core::vdir::load_as;
use twydo_core::views::Snapshot;

const WARSAW: Tz = Tz::Europe__Warsaw;

fn now() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2027, 3, 1, 10, 0, 0).unwrap()
}

fn snap_at(root: &Path) -> Snapshot {
    let report = load_as(root, StorageFormat::New, WARSAW).unwrap();
    assert!(report.errors.is_empty(), "{:?}", report.errors);
    let mut cfg = Config::with_vdir(root.to_path_buf());
    cfg.storage.format = StorageFormat::New;
    cfg.timezone = Some("Europe/Warsaw".to_string());
    Snapshot::new(report, cfg)
}

fn family() -> Snapshot {
    snap_at(Path::new(&format!(
        "{}/tests/data/own/effects/family",
        env!("CARGO_MANIFEST_DIR")
    )))
}

/// Builds a vdir from `(list, uid, property lines)`; the lines are the whole VTODO body after
/// the UID and SUMMARY.
fn snap_of(files: &[(&str, &str, &str)]) -> Snapshot {
    let dir = tempfile::tempdir().unwrap();
    for (list, uid, body) in files {
        let d = dir.path().join(list);
        fs::create_dir_all(&d).unwrap();
        let text = format!(
            "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//twydo test//EN\r\nBEGIN:VTODO\r\nUID:{uid}\r\nSUMMARY:{uid}\r\n{}END:VTODO\r\nEND:VCALENDAR\r\n",
            body.replace('\n', "\r\n")
        );
        fs::write(d.join(format!("{uid}.ics")), text).unwrap();
    }
    snap_at(dir.path())
}

fn blocked(s: &Snapshot, op: &Op) -> String {
    effects(s, op, now()).unwrap_err().0
}

fn ok(s: &Snapshot, op: &Op) -> Effects {
    effects(s, op, now()).unwrap_or_else(|e| panic!("refused: {e}"))
}

fn changed(s: &Snapshot, e: &Effects) -> Vec<(String, Role)> {
    e.changed
        .iter()
        .map(|m: &Member| (s.tasks[m.idx].uid.clone(), m.role))
        .collect()
}

fn uids(s: &Snapshot, idx: &[usize]) -> Vec<String> {
    idx.iter().map(|&i| s.tasks[i].uid.clone()).collect()
}

fn pairs(v: &[(&str, Role)]) -> Vec<(String, Role)> {
    v.iter().map(|(u, r)| (u.to_string(), *r)).collect()
}

fn sorted(mut v: Vec<(String, Role)>) -> Vec<(String, Role)> {
    v.sort_by(|a, b| a.0.cmp(&b.0));
    v
}

fn complete(uid: &str) -> Op {
    Op::Complete { uid: uid.into() }
}

fn reopen(uid: &str) -> Op {
    Op::Reopen { uid: uid.into() }
}

fn new_in(list: &str, summary: &str, parent: Option<&str>) -> NewTask {
    let mut t = NewTask::plain(list, summary);
    t.parent = parent.map(str::to_string);
    t
}

// ---- refusals ----

#[test]
fn a_blocked_target_returns_its_reason_first() {
    let s = snap_of(&[("work", "a", "STATUS:IN-PROCESS\n")]);
    let why = "status in progress is not supported";
    assert_eq!(blocked(&s, &reopen("a")), why);
    assert_eq!(
        blocked(&s, &complete("a")),
        why,
        "the reason, not a lifecycle refusal"
    );
}

#[test]
fn a_malformed_repeating_target_returns_its_reason_not_a_recurrence_error() {
    let s = snap_of(&[(
        "work",
        "a",
        "DUE;VALUE=DATE:20270310\nRRULE:FREQ=SECONDLY\n",
    )]);
    let why = blocked(&s, &complete("a"));
    assert!(why.starts_with("repeat rule not supported"), "{why}");
}

#[test]
fn unknown_task() {
    let s = family();
    assert_eq!(blocked(&s, &complete("nobody")), "task not found");
}

#[test]
fn complete_only_an_open_task() {
    let s = family();
    assert_eq!(
        blocked(&s, &complete("done")),
        "only an open task can be completed"
    );
}

#[test]
fn reopen_only_a_closed_task() {
    let s = family();
    assert_eq!(
        blocked(&s, &reopen("open")),
        "only a completed or cancelled task can be reopened"
    );
}

#[test]
fn no_self_link() {
    let s = family();
    let op = Op::Reparent {
        uid: "plain".into(),
        collection: "work".into(),
        parent: Some("plain".into()),
    };
    assert_eq!(blocked(&s, &op), "a task cannot be its own parent");
}

#[test]
fn a_move_to_the_same_list() {
    let s = family();
    let op = Op::Move {
        uid: "top".into(),
        to: "work".into(),
    };
    assert_eq!(blocked(&s, &op), "the task is already in that list");
}

#[test]
fn a_subtask_moves_alone() {
    let s = family();
    let op = Op::Move {
        uid: "open".into(),
        to: "other".into(),
    };
    let e = ok(&s, &op);
    assert_eq!(changed(&s, &e), pairs(&[("open", Role::Target)]));
    assert!(e.heads.iter().any(|h| matches!(
        h,
        Head::Allocated { slot: Slot::Moved(u), collection } if u == "open" && collection == "other"
    )));
    assert!(
        e.heads
            .iter()
            .any(|h| matches!(h, Head::Existing { uid, .. } if uid == "top"))
    );
}

#[test]
fn creating_under_a_subtask() {
    let s = family();
    let op = Op::Create(new_in("work", "x", Some("open")));
    assert_eq!(blocked(&s, &op), "subtasks cannot have subtasks");
}

#[test]
fn indenting_under_a_subtask() {
    let s = family();
    let op = Op::Reparent {
        uid: "plain".into(),
        collection: "work".into(),
        parent: Some("open".into()),
    };
    assert_eq!(blocked(&s, &op), "subtasks cannot have subtasks");
}

#[test]
fn indenting_a_task_that_has_subtasks() {
    let s = snap_of(&[
        ("work", "p", "\n"),
        ("work", "q", "\n"),
        ("work", "c", "RELATED-TO:q\n"),
    ]);
    let op = Op::Reparent {
        uid: "q".into(),
        collection: "work".into(),
        parent: Some("p".into()),
    };
    assert_eq!(
        blocked(&s, &op),
        "a task with subtasks cannot become a subtask"
    );
}

#[test]
fn a_parent_in_another_list() {
    let s = family();
    let create = Op::Create(new_in("other", "x", Some("top")));
    assert_eq!(
        blocked(&s, &create),
        "a subtask must be in its parent's list"
    );
    let indent = Op::Reparent {
        uid: "far".into(),
        collection: "other".into(),
        parent: Some("top".into()),
    };
    assert_eq!(
        blocked(&s, &indent),
        "a subtask must be in its parent's list"
    );
}

#[test]
fn anchors_must_be_live_siblings() {
    let s = family();
    let reorder = |uid: &str, anchor: &str| Op::Reorder {
        uid: uid.into(),
        anchor: anchor.into(),
        placement: Placement::After,
    };
    let msg = "can only reorder among siblings";
    assert_eq!(blocked(&s, &reorder("open", "plain")), msg);
    assert_eq!(
        blocked(&s, &reorder("open", "copy")),
        msg,
        "a copy is not live"
    );
    assert_eq!(blocked(&s, &reorder("open", "open")), msg);
    assert_eq!(
        blocked(&s, &reorder("plain", "top")),
        msg,
        "top level has no ranks"
    );
    let at = Op::CreateAt {
        task: new_in("work", "x", None),
        anchor: "plain".into(),
        placement: Placement::Before,
    };
    assert_eq!(blocked(&s, &at), msg);
}

#[test]
fn an_invalid_edit_fails_in_check() {
    // A repeat anchored on the due date: clearing it leaves the repeat without a date.
    let s = snap_of(&[("work", "a", "DUE;VALUE=DATE:20270310\nRRULE:FREQ=WEEKLY\n")]);
    let op = Op::Edit {
        uid: "a".into(),
        changes: vec![Change::Due(None)],
    };
    assert!(!blocked(&s, &op).is_empty());
    let empty = Op::Edit {
        uid: "a".into(),
        changes: vec![Change::Summary("  ".into())],
    };
    assert_eq!(blocked(&s, &empty), "title must not be empty");
}

#[test]
fn an_invalid_create_fails_in_check() {
    let s = family();
    assert_eq!(
        blocked(&s, &Op::Create(NewTask::plain("work", " "))),
        "title must not be empty"
    );
    let mut t = NewTask::plain("work", "x");
    t.repeat = Some(twydo_core::repeatinput::RepeatSpec {
        rule: twydo_core::recur::parse_strict("FREQ=DAILY").unwrap(),
        from_completion: false,
    });
    assert!(
        !blocked(&s, &Op::Create(t)).is_empty(),
        "a repeat needs a date"
    );
}

#[test]
fn a_save_checks_the_edit_and_the_move() {
    let s = family();
    let bad = Op::Save {
        uid: "plain".into(),
        changes: vec![Change::Summary(String::new())],
        to: Some("other".into()),
    };
    assert_eq!(blocked(&s, &bad), "title must not be empty");
    let sub = Op::Save {
        uid: "open".into(),
        changes: vec![],
        to: Some("other".into()),
    };
    let e = ok(&s, &sub);
    assert_eq!(changed(&s, &e), pairs(&[("open", Role::Target)]));
}

// ---- changed, per table cell ----

#[test]
fn completing_a_plain_task_changes_only_it() {
    let s = family();
    let e = ok(&s, &complete("plain"));
    assert_eq!(changed(&s, &e), pairs(&[("plain", Role::Target)]));
    assert_eq!(e.completion, Some(Completion::OneTime));
}

#[test]
fn completing_a_parent_completes_only_its_open_subtasks() {
    let s = snap_of(&[
        ("work", "p", "\n"),
        ("work", "o", "RELATED-TO:p\n"),
        ("work", "d", "RELATED-TO:p\nSTATUS:COMPLETED\n"),
        ("work", "x", "RELATED-TO:p\nSTATUS:CANCELLED\n"),
        (
            "work",
            "k",
            "RELATED-TO:p\nSTATUS:COMPLETED\nX-TWYDO-COPY-OF:o\n",
        ),
    ]);
    let e = ok(&s, &complete("p"));
    assert_eq!(
        sorted(changed(&s, &e)),
        sorted(pairs(&[("p", Role::Target), ("o", Role::OpenSub)]))
    );
    assert_eq!(e.completion, Some(Completion::OneTime));
}

#[test]
fn reopening_a_parent_reopens_completed_and_ended_subtasks() {
    let s = snap_of(&[
        ("work", "p", "STATUS:COMPLETED\n"),
        ("work", "o", "RELATED-TO:p\n"),
        ("work", "d", "RELATED-TO:p\nSTATUS:COMPLETED\n"),
        (
            "work",
            "r",
            "RELATED-TO:p\nSTATUS:COMPLETED\nDUE;VALUE=DATE:20270301\nRRULE:FREQ=DAILY;COUNT=1\n",
        ),
        ("work", "x", "RELATED-TO:p\nSTATUS:CANCELLED\n"),
        (
            "work",
            "k",
            "RELATED-TO:p\nSTATUS:COMPLETED\nX-TWYDO-COPY-OF:o\n",
        ),
    ]);
    let e = ok(&s, &reopen("p"));
    assert_eq!(
        sorted(changed(&s, &e)),
        sorted(pairs(&[
            ("p", Role::Target),
            ("d", Role::CompletedSub),
            ("r", Role::ExhaustedSub)
        ]))
    );
    assert_eq!(e.completion, None);
}

#[test]
fn completing_a_repeating_parent_copies_and_shifts_its_live_members() {
    let s = family();
    let e = ok(&s, &complete("top"));
    assert_eq!(e.completion, Some(Completion::Advances));
    assert_eq!(
        sorted(changed(&s, &e)),
        sorted(pairs(&[
            ("top", Role::Target),
            ("open", Role::OpenSub),
            ("done", Role::CompletedSub),
            ("ended", Role::ExhaustedSub),
            ("cancelled", Role::CancelledSub),
        ]))
    );
    // The copy's head does not exist yet.
    assert!(e.heads.contains(&Head::Allocated {
        slot: Slot::Copy,
        collection: "work".into()
    }));
    let existing: Vec<&Head> = e
        .heads
        .iter()
        .filter(|h| matches!(h, Head::Existing { .. }))
        .collect();
    let [Head::Existing { uid, members }] = existing.as_slice() else {
        panic!("{:?}", e.heads)
    };
    assert_eq!(uid, "top");
    let want: BTreeSet<String> = ["open", "done", "ended", "cancelled", "copy"]
        .map(String::from)
        .into();
    assert_eq!(*members, want, "the sibling link is not a member");
}

#[test]
fn a_repeating_series_ending_completes_in_place() {
    let s = snap_of(&[
        (
            "work",
            "p",
            "DUE;VALUE=DATE:20270310\nRRULE:FREQ=WEEKLY;COUNT=1\n",
        ),
        ("work", "o", "RELATED-TO:p\n"),
        ("work", "d", "RELATED-TO:p\nSTATUS:COMPLETED\n"),
    ]);
    let e = ok(&s, &complete("p"));
    assert_eq!(e.completion, Some(Completion::EndsInPlace));
    assert_eq!(
        sorted(changed(&s, &e)),
        sorted(pairs(&[("p", Role::Target), ("o", Role::OpenSub)]))
    );
    assert!(
        !e.heads.iter().any(|h| matches!(h, Head::Allocated { .. })),
        "no copy is made"
    );
}

#[test]
fn deleting_a_parent_deletes_every_member() {
    let s = family();
    let e = ok(&s, &Op::Delete { uid: "top".into() });
    assert_eq!(
        sorted(changed(&s, &e)),
        sorted(pairs(&[
            ("top", Role::Target),
            ("open", Role::OpenSub),
            ("done", Role::CompletedSub),
            ("ended", Role::ExhaustedSub),
            ("cancelled", Role::CancelledSub),
            ("copy", Role::Copy),
        ]))
    );
}

#[test]
fn moving_a_parent_moves_every_member_and_names_the_destination_head() {
    let s = family();
    let e = ok(
        &s,
        &Op::Move {
            uid: "top".into(),
            to: "other".into(),
        },
    );
    assert_eq!(e.changed.len(), 6);
    assert!(e.heads.contains(&Head::Allocated {
        slot: Slot::Moved("top".into()),
        collection: "other".into()
    }));
    let saved = ok(
        &s,
        &Op::Save {
            uid: "top".into(),
            changes: vec![Change::Summary("renamed".into())],
            to: Some("other".into()),
        },
    );
    assert_eq!(saved.changed.len(), 6);
}

#[test]
fn an_edit_changes_only_its_target() {
    let s = family();
    let e = ok(
        &s,
        &Op::Edit {
            uid: "top".into(),
            changes: vec![Change::Summary("renamed".into())],
        },
    );
    assert_eq!(changed(&s, &e), pairs(&[("top", Role::Target)]));
    assert_eq!(e.target, Subject::Existing(s.find("top").unwrap()));
    assert!(e.holds.is_empty() && e.heads.is_empty() && e.completion.is_none());
}

// ---- ranks ----

#[test]
fn a_new_subtask_holds_its_parent_and_every_live_sibling() {
    let s = family();
    let e = ok(&s, &Op::Create(new_in("work", "x", Some("top"))));
    assert_eq!(
        e.target,
        Subject::New {
            collection: "work".into(),
            parent: s.find("top")
        }
    );
    assert!(e.changed.is_empty());
    let mut held = uids(&s, &e.holds);
    held.sort();
    // The copy (order 9) is not live and not held; every live sibling is.
    let want = ["cancelled", "done", "ended", "open", "top"].map(String::from);
    assert_eq!(held, want);
    assert!(e.heads.contains(&Head::Allocated {
        slot: Slot::Created,
        collection: "work".into()
    }));
    assert!(e.heads.iter().any(
        |h| matches!(h, Head::Existing { uid, members } if uid == "top" && members.len() == 5)
    ));
}

#[test]
fn a_create_in_an_empty_vdir_has_no_parent_and_no_holds() {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir_all(dir.path().join("work")).unwrap();
    let s = snap_at(dir.path());
    let e = ok(&s, &Op::Create(NewTask::plain("work", "first")));
    assert_eq!(
        blocked(&s, &Op::Create(NewTask::plain("nowhere", "first"))),
        "no such list"
    );
    assert_eq!(
        e.target,
        Subject::New {
            collection: "work".into(),
            parent: None
        }
    );
    assert!(e.changed.is_empty() && e.holds.is_empty());
    assert_eq!(
        e.heads,
        vec![Head::Allocated {
            slot: Slot::Created,
            collection: "work".into()
        }]
    );
}

#[test]
fn an_unrelated_broken_link_never_vetoes_a_create() {
    let s = snap_of(&[
        ("work", "p", "\n"),
        ("work", "broken", "RELATED-TO:nobody\nRELATED-TO:other\n"),
    ]);
    ok(&s, &Op::Create(new_in("work", "x", Some("p"))));
    ok(&s, &Op::Create(new_in("work", "y", None)));
}

#[test]
fn reordering_rewrites_only_the_siblings_whose_rank_changes() {
    let s = snap_of(&[
        ("work", "p", "\n"),
        ("work", "a", "RELATED-TO:p\nX-TWYDO-ORDER:1\n"),
        ("work", "b", "RELATED-TO:p\nX-TWYDO-ORDER:2\n"),
        ("work", "c", "RELATED-TO:p\nX-TWYDO-ORDER:3\n"),
        ("work", "d", "RELATED-TO:p\nX-TWYDO-ORDER:4\n"),
        (
            "work",
            "k",
            "RELATED-TO:p\nSTATUS:COMPLETED\nX-TWYDO-COPY-OF:a\n",
        ),
    ]);
    // b moves after c: a and d keep their ranks.
    let e = ok(
        &s,
        &Op::Reorder {
            uid: "b".into(),
            anchor: "c".into(),
            placement: Placement::After,
        },
    );
    assert_eq!(
        sorted(changed(&s, &e)),
        sorted(pairs(&[("b", Role::Target), ("c", Role::Sibling)]))
    );
    let mut held = uids(&s, &e.holds);
    held.sort();
    assert_eq!(held, vec!["a", "d", "p"]);
}

#[test]
fn inserting_renumbers_the_siblings_after_it() {
    let s = snap_of(&[
        ("work", "p", "\n"),
        ("work", "a", "RELATED-TO:p\nX-TWYDO-ORDER:1\n"),
        ("work", "b", "RELATED-TO:p\nX-TWYDO-ORDER:2\n"),
        ("work", "c", "RELATED-TO:p\nX-TWYDO-ORDER:3\n"),
    ]);
    let e = ok(
        &s,
        &Op::CreateAt {
            task: new_in("work", "x", None),
            anchor: "a".into(),
            placement: Placement::After,
        },
    );
    assert_eq!(
        e.target,
        Subject::New {
            collection: "work".into(),
            parent: s.find("p")
        }
    );
    assert_eq!(
        sorted(changed(&s, &e)),
        sorted(pairs(&[("b", Role::Sibling), ("c", Role::Sibling)]))
    );
}

#[test]
fn a_rank_past_the_range_is_refused() {
    let s = snap_of(&[
        ("work", "p", "\n"),
        (
            "work",
            "a",
            &format!("RELATED-TO:p\nX-TWYDO-ORDER:{}\n", i64::MAX),
        ),
    ]);
    let why = blocked(&s, &Op::Create(new_in("work", "x", Some("p"))));
    assert_eq!(why, "no room to number another subtask");
}

// ---- reading the original links ----

#[test]
fn membership_reads_the_links_as_written_not_the_display_repair() {
    // `leaf` sits on the third level, so `classify` shows it under `top`; its file says `mid`.
    let s = snap_of(&[
        ("work", "top", "\n"),
        ("work", "mid", "RELATED-TO:top\n"),
        ("work", "leaf", "RELATED-TO:mid\n"),
    ]);
    let leaf = s.find("leaf").unwrap();
    assert_eq!(
        s.tasks[leaf].parent.as_deref(),
        Some("top"),
        "display repair"
    );
    // `mid` has a member by its file, `leaf`; completing `top` does not touch it.
    let e = ok(&s, &complete("top"));
    assert_eq!(
        sorted(changed(&s, &e)),
        sorted(pairs(&[("top", Role::Target), ("mid", Role::OpenSub)]))
    );
    assert!(
        e.heads
            .iter()
            .any(|h| matches!(h, Head::Existing { uid, members }
                if uid == "top" && members.len() == 1 && members.contains("mid")))
    );
}

#[test]
fn a_bare_related_to_counts_and_a_sibling_link_does_not() {
    let s = family();
    let e = ok(&s, &Op::Delete { uid: "top".into() });
    let names: Vec<String> = changed(&s, &e).into_iter().map(|(u, _)| u).collect();
    assert!(names.contains(&"done".to_string()), "bare RELATED-TO");
    assert!(names.contains(&"open".to_string()), "RELTYPE=PARENT");
    assert!(!names.contains(&"sibling".to_string()));
}

// ---- the completion instant ----

fn local(y: i32, m: u32, d: u32, h: u32, mi: u32) -> DateTime<Utc> {
    WARSAW
        .with_ymd_and_hms(y, m, d, h, mi, 0)
        .unwrap()
        .with_timezone(&Utc)
}

fn completion(s: &Snapshot, uid: &str, at: DateTime<Utc>) -> Completion {
    effects(s, &complete(uid), at).unwrap().completion.unwrap()
}

#[test]
fn completion_for_count_until_and_one_time() {
    let s = snap_of(&[
        (
            "work",
            "once",
            "DUE;VALUE=DATE:20270310\nRRULE:FREQ=DAILY;COUNT=1\n",
        ),
        (
            "work",
            "twice",
            "DUE;VALUE=DATE:20270310\nRRULE:FREQ=DAILY;COUNT=2\n",
        ),
        (
            "work",
            "ended",
            "DUE;VALUE=DATE:20270310\nRRULE:FREQ=DAILY;UNTIL=20270310\n",
        ),
        (
            "work",
            "open",
            "DUE;VALUE=DATE:20270310\nRRULE:FREQ=DAILY;UNTIL=20270311\n",
        ),
        ("work", "plain", "\n"),
    ]);
    assert_eq!(completion(&s, "once", now()), Completion::EndsInPlace);
    assert_eq!(completion(&s, "twice", now()), Completion::Advances);
    assert_eq!(completion(&s, "ended", now()), Completion::EndsInPlace);
    assert_eq!(completion(&s, "open", now()), Completion::Advances);
    assert_eq!(completion(&s, "plain", now()), Completion::OneTime);
}

#[test]
fn a_queued_completion_follows_the_planning_instant_across_local_midnight() {
    // After done, daily, UNTIL 2027-03-02: done on the 1st the next day is the 2nd (kept);
    // done after midnight, on the 2nd, the next day is the 3rd (past UNTIL).
    let s = snap_of(&[(
        "work",
        "a",
        "DUE;VALUE=DATE:20270301\nRRULE:FREQ=DAILY;UNTIL=20270302\nX-TWYDO-REPEAT-FROM:COMPLETION\n",
    )]);
    let before = local(2027, 3, 1, 23, 59);
    let after = local(2027, 3, 2, 0, 1);
    assert_eq!(completion(&s, "a", before), Completion::Advances);
    assert_eq!(completion(&s, "a", after), Completion::EndsInPlace);
}

#[test]
fn a_folded_related_to_still_makes_a_member() {
    // The parent UID is split across a line break, so no byte run of the file names it.
    let dir = tempfile::tempdir().unwrap();
    let w = dir.path().join("work");
    fs::create_dir_all(&w).unwrap();
    let file = |uid: &str, extra: &str| {
        format!(
            "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//twydo test//EN\r\nBEGIN:VTODO\r\n\
             UID:{uid}\r\nSUMMARY:{uid}\r\n{extra}END:VTODO\r\nEND:VCALENDAR\r\n"
        )
    };
    fs::write(w.join("parent-task.ics"), file("parent-task", "")).unwrap();
    fs::write(
        w.join("kid.ics"),
        file("kid", "RELATED-TO;RELTYPE=PARENT:parent\r\n -task\r\n"),
    )
    .unwrap();
    let s = snap_at(dir.path());
    let e = ok(
        &s,
        &Op::Delete {
            uid: "parent-task".into(),
        },
    );
    assert_eq!(
        changed(&s, &e),
        pairs(&[("parent-task", Role::Target), ("kid", Role::OpenSub)])
    );
}

#[test]
fn outdenting_a_top_level_task() {
    let s = family();
    let op = Op::Reparent {
        uid: "plain".into(),
        collection: "work".into(),
        parent: None,
    };
    assert_eq!(blocked(&s, &op), "a top-level task cannot be outdented");
    let sub = Op::Reparent {
        uid: "open".into(),
        collection: "work".into(),
        parent: None,
    };
    assert!(effects(&s, &sub, now()).is_ok());
}

#[test]
fn outdenting_into_another_list() {
    // Outdenting rewrites the link in place: naming another list is refused, not ignored.
    let s = family();
    let op = Op::Reparent {
        uid: "open".into(),
        collection: "elsewhere".into(),
        parent: None,
    };
    assert_eq!(
        blocked(&s, &op),
        "outdenting keeps a task in its list; move it to change lists"
    );
}

fn copy_family() -> Snapshot {
    snap_of(&[
        ("work", "src", ""),
        ("work", "cp", "STATUS:COMPLETED\nX-TWYDO-COPY-OF:src\n"),
        ("work", "cp-kid", "RELATED-TO;RELTYPE=PARENT:cp\n"),
        ("work", "done-parent", "STATUS:COMPLETED\n"),
        (
            "work",
            "done-kid",
            "RELATED-TO;RELTYPE=PARENT:done-parent\n",
        ),
        ("work", "loose", ""),
    ])
}

const NO_COPY_SUBTASKS: &str = "a completed copy takes no subtasks";

#[test]
fn a_completed_copy_takes_no_subtasks() {
    let s = copy_family();
    assert_eq!(
        s.tasks[s.find("cp").unwrap()].copy_of.as_deref(),
        Some("src")
    );
    let create = Op::Create(new_in("work", "New", Some("cp")));
    assert_eq!(blocked(&s, &create), NO_COPY_SUBTASKS);
    let beside = Op::CreateAt {
        task: new_in("work", "Beside", None),
        anchor: "cp-kid".into(),
        placement: Placement::After,
    };
    assert_eq!(blocked(&s, &beside), NO_COPY_SUBTASKS);
    let onto = Op::Reparent {
        uid: "loose".into(),
        collection: "work".into(),
        parent: Some("cp".into()),
    };
    assert_eq!(blocked(&s, &onto), NO_COPY_SUBTASKS);
}

#[test]
fn a_completed_parent_still_takes_subtasks() {
    let s = copy_family();
    ok(&s, &Op::Create(new_in("work", "New", Some("done-parent"))));
    ok(
        &s,
        &Op::CreateAt {
            task: new_in("work", "Beside", None),
            anchor: "done-kid".into(),
            placement: Placement::After,
        },
    );
    ok(
        &s,
        &Op::Reparent {
            uid: "loose".into(),
            collection: "work".into(),
            parent: Some("done-parent".into()),
        },
    );
}

#[test]
fn a_moved_occurrence_ends_by_the_series_date() {
    // Counted from the changed due, 31 December would still be to come.
    let s = snap_of(&[(
        "work",
        "a",
        "DUE;VALUE=DATE:20261228\nRRULE:FREQ=MONTHLY;BYMONTHDAY=-1;UNTIL=20261231\n\
         X-TWYDO-SERIES-DUE;VALUE=DATE;X-TWYDO-FOR=20261228:20261231\n",
    )]);
    assert_eq!(completion(&s, "a", now()), Completion::EndsInPlace);
}
