//! One change to several tasks (bulk edit design, sections 4 to 8). Synthetic, dated 2027.

mod common;

use std::collections::BTreeMap;
use std::fs;

use chrono::{DateTime, TimeZone, Utc};
use common::own::OwnEnv;
use twydo_core::edit::describe::success_message;
use twydo_core::edit::{BulkChange, Op};
use twydo_core::own::bulk::reduce;
use twydo_core::store::journal::{BulkDone, Entry, Journal, SkipKind, Stage};
use twydo_core::store::plan::plan;
use twydo_core::store::{DrainOutcome, Submitted};
use twydo_core::views::Snapshot;

fn now() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2027, 1, 12, 8, 0, 0).unwrap()
}

fn ics(uid: &str, body: &str) -> String {
    format!(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Synthetic//EN\r\nBEGIN:VTODO\r\nUID:{uid}\r\n\
         SUMMARY:{uid}\r\n{}END:VTODO\r\nEND:VCALENDAR\r\n",
        body.replace('\n', "\r\n")
    )
}

fn sub(of: &str, order: i64) -> String {
    format!("RELATED-TO;RELTYPE=PARENT:{of}\nX-TWYDO-ORDER:{order}\n")
}

const DONE: &str = "STATUS:COMPLETED\nCOMPLETED:20270102T090000Z\nPERCENT-COMPLETE:100\n";
/// Two parents make a task read-only.
const LOCKED: &str = "RELATED-TO;RELTYPE=PARENT:x\nRELATED-TO;RELTYPE=PARENT:y\n";

fn env(files: &[(&str, &str, String)]) -> OwnEnv {
    let texts: Vec<String> = files.iter().map(|(_, u, b)| ics(u, b)).collect();
    let files: Vec<(&str, &str, &str)> = files
        .iter()
        .zip(&texts)
        .map(|((l, u, _), t)| (*l, *u, t.as_str()))
        .collect();
    OwnEnv::from_files(&files)
}

fn plain(list: &'static str, uid: &'static str) -> (&'static str, &'static str, String) {
    (list, uid, String::new())
}

fn bulk(uids: &[&str], change: BulkChange) -> Op {
    Op::Bulk {
        uids: uids.iter().map(ToString::to_string).collect(),
        change,
    }
}

fn to(uids: &[&str], list: &str) -> Op {
    bulk(uids, BulkChange::MoveTo(list.into()))
}

fn under(uids: &[&str], parent: &str) -> Op {
    bulk(uids, BulkChange::Under(parent.into()))
}

fn tags(uids: &[&str], add: &[&str], remove: &[&str]) -> Op {
    let names = |t: &[&str]| t.iter().map(ToString::to_string).collect();
    bulk(
        uids,
        BulkChange::Tags {
            add: names(add),
            remove: names(remove),
        },
    )
}

fn texts(env: &OwnEnv) -> BTreeMap<String, String> {
    let files = env.files().into_iter();
    files.map(|f| (f.clone(), env.file(&f))).collect()
}

fn line(text: &str, name: &str) -> Option<String> {
    text.lines()
        .find(|l| l.starts_with(&format!("{name}:")) || l.starts_with(&format!("{name};")))
        .map(|l| l.split_once(':').unwrap().1.to_string())
}

/// The file of the task titled `title`: its list and its text.
fn titled(env: &OwnEnv, title: &str) -> (String, String) {
    let mut found = texts(env)
        .into_iter()
        .filter(|(_, t)| line(t, "SUMMARY").as_deref() == Some(title));
    let (file, text) = found.next().unwrap_or_else(|| panic!("no {title}"));
    assert!(found.next().is_none(), "{title} twice");
    (file.split('/').next().unwrap().to_string(), text)
}

fn uid_of(env: &OwnEnv, title: &str) -> String {
    line(&titled(env, title).1, "UID").unwrap()
}

fn parent_of(env: &OwnEnv, title: &str) -> Option<String> {
    line(&titled(env, title).1, "RELATED-TO")
}

fn rank_of(env: &OwnEnv, title: &str) -> Option<String> {
    line(&titled(env, title).1, "X-TWYDO-ORDER")
}

fn reduced(s: &Snapshot, op: &Op) -> (Op, BulkDone) {
    reduce(s, op, now()).unwrap_or_else(|e| panic!("refused: {e}"))
}

fn refused(env: &OwnEnv, op: &Op) -> String {
    reduce(&env.snap(), op, now()).unwrap_err().0
}

/// Reduce, apply, check the undo and the redo byte for byte; leaves it applied.
fn apply(env: &OwnEnv, op: &Op) -> (Entry, BulkDone) {
    let before = texts(env);
    let snap = env.snap();
    let (op, done) = reduced(&snap, op);
    let mut store = env.store();
    let id = store.apply(&snap, &op, now()).unwrap();
    let after = texts(env);
    assert_ne!(before, after);
    store.undo_last(now()).unwrap();
    assert_eq!(texts(env), before, "undo");
    store.redo_last(now()).unwrap();
    assert_eq!(texts(env), after, "redo");
    let entry = Journal::open(&env.state).unwrap().get(&id).unwrap();
    let entry = entry.unwrap();
    let mut paths: Vec<&str> = entry.writes.iter().map(|w| w.path.as_str()).collect();
    let n = paths.len();
    paths.sort_unstable();
    paths.dedup();
    assert_eq!(paths.len(), n, "a path is written twice");
    for (held, _) in &entry.holds {
        assert!(!paths.contains(&held.as_str()), "{held} held and written");
    }
    (entry, done)
}

fn message(env: &OwnEnv, op: &Op) -> String {
    let snap = env.snap();
    let (op, done) = reduced(&snap, op);
    let mut entry = plan(&snap, &op, now()).unwrap().entry;
    entry.bulk = Some(done);
    success_message(&snap, &op, &entry, now())
}

/// Lists home and work: a family p (p1, p2), plain a, b and c, and q in work.
fn lists() -> OwnEnv {
    env(&[
        plain("home", "p"),
        ("home", "p1", sub("p", 1)),
        ("home", "p2", sub("p", 2)),
        plain("home", "a"),
        plain("home", "b"),
        plain("home", "c"),
        plain("work", "q"),
    ])
}

#[test]
fn a_move_takes_families_and_leaves_what_is_there() {
    let env = lists();
    let (entry, done) = apply(&env, &to(&["a", "p", "p1", "q"], "work"));
    assert_eq!((done.changed, done.unchanged), (3, 1));
    assert_eq!(entry.kind, "move");
    for t in ["a", "p", "p1", "p2", "q"] {
        assert_eq!(titled(&env, t).0, "work", "{t}");
    }
    assert_eq!(titled(&env, "b").0, "home");
    assert_eq!(parent_of(&env, "p1"), Some(uid_of(&env, "p")));
    assert_eq!(parent_of(&env, "p2"), Some(uid_of(&env, "p")));
    // Every moved file is named with its new UID, subtasks included.
    let moved = entry.bulk.clone().unwrap().moved;
    let mut olds: Vec<&str> = moved.iter().map(|(o, _)| o.as_str()).collect();
    olds.sort_unstable();
    assert_eq!(olds, ["a", "p", "p1", "p2"]);
    for (old, new) in &moved {
        assert_eq!(&uid_of(&env, old), new);
        assert!(
            entry
                .uids
                .as_chunks::<2>()
                .0
                .contains(&[old.clone(), new.clone()])
        );
    }
    assert!(entry.task_after().is_none(), "no single task is named");
    let first_removal = entry.writes.iter().position(|w| w.after.is_none());
    let last_creation = entry.writes.iter().rposition(|w| w.before.is_none());
    assert!(last_creation < first_removal, "creations go first");
}

#[test]
fn subtasks_leave_their_parent_and_those_in_the_list_keep_their_uid() {
    let env = env(&[
        plain("home", "p"),
        ("home", "p1", sub("p", 1)),
        ("home", "p2", sub("p", 2)),
        plain("work", "q"),
    ]);
    let (entry, done) = apply(&env, &to(&["p1", "p2", "q"], "home"));
    assert_eq!((done.changed, done.unchanged), (3, 0));
    for t in ["p1", "p2", "q"] {
        assert_eq!(titled(&env, t).0, "home");
        assert_eq!((parent_of(&env, t), rank_of(&env, t)), (None, None));
    }
    assert_eq!(
        (uid_of(&env, "p1"), uid_of(&env, "p2")),
        ("p1".into(), "p2".into())
    );
    assert_ne!(uid_of(&env, "q"), "q");
    let pairs = entry.uids.as_chunks::<2>();
    assert!(pairs.1.is_empty());
    assert!(pairs.0.contains(&["p1".into(), "p1".into()]));
}

#[test]
fn a_move_that_only_takes_subtasks_out_is_guarded_like_a_reparent() {
    let env = lists();
    let (entry, _) = apply(&env, &to(&["p1", "p2"], "home"));
    assert_eq!(entry.kind, "reparent");
    assert_eq!(entry.uids, ["p1", "p2"]);
}

#[test]
fn a_subtask_of_a_marked_parent_stays_with_it() {
    let env = lists();
    let err = refused(&env, &to(&["p", "p1"], "home"));
    assert_eq!(err, "nothing to change: 2 are so already");
}

#[test]
fn a_repeating_task_and_its_copy_stay_linked_in_either_order() {
    let series = "DUE;VALUE=DATE:20270115\nRRULE:FREQ=WEEKLY\n";
    for order in [["s", "sc"], ["sc", "s"]] {
        for parent in ["", "RELATED-TO;RELTYPE=PARENT:p\n"] {
            let env = env(&[
                plain("home", "p"),
                ("home", "s", format!("{parent}{series}")),
                ("home", "sc", format!("{parent}{DONE}X-TWYDO-COPY-OF:s\n")),
                plain("work", "q"),
            ]);
            apply(&env, &to(&order, "work"));
            let copy = titled(&env, "sc").1;
            assert_eq!(line(&copy, "X-TWYDO-COPY-OF"), Some(uid_of(&env, "s")));
            let live = titled(&env, "s").1;
            assert_eq!(line(&live, "RRULE").as_deref(), Some("FREQ=WEEKLY"));
            assert_eq!(parent_of(&env, "s"), None);
        }
    }
}

#[test]
fn a_family_with_a_read_only_subtask_is_skipped_whole() {
    let env = env(&[
        plain("home", "p"),
        ("home", "p1", sub("p", 1)),
        (
            "home",
            "bad",
            format!(
                "{}DUE:20270115T100000\nDTSTART:20270116T100000\n",
                sub("p", 2)
            ),
        ),
        plain("home", "a"),
        ("home", "x", LOCKED.into()),
        plain("work", "q"),
    ]);
    assert!(env.task("bad").blocked.is_some() && env.task("x").blocked.is_some());
    let op = to(&["p", "p1", "a", "x"], "work");
    assert_eq!(
        message(&env, &op),
        "skipped 3 (read-only), moved 1 to work · u undo"
    );
    let (_, done) = apply(&env, &op);
    let skipped: Vec<&str> = done.skipped.iter().map(|s| s.uid.as_str()).collect();
    assert_eq!(skipped, ["p", "x", "p1"]);
    assert_eq!(titled(&env, "p").0, "home");
    assert_eq!(
        refused(&env, &to(&["p", "q"], "work")),
        "nothing to change: skipped 1 (read-only), 1 is so already"
    );
}

#[test]
fn a_task_shown_under_another_than_its_file_names_keeps_its_family_in_place() {
    let env = env(&[
        plain("home", "top"),
        ("home", "mid", sub("top", 1)),
        ("home", "leaf", sub("mid", 1)),
        plain("home", "a"),
        plain("work", "q"),
    ]);
    for marked in ["top", "mid"] {
        let (op, done) = reduced(&env.snap(), &to(&[marked, "a"], "work"));
        assert!(
            matches!(&op, Op::Bulk { uids, .. } if uids == &["a"]),
            "{op:?}"
        );
        assert_eq!(done.skipped[0].uid, marked);
    }
}

#[test]
fn several_tasks_go_under_a_parent_after_its_subtasks_in_the_given_order() {
    let env = lists();
    let op = under(&["c", "p1", "a", "b"], "p");
    assert_eq!(
        message(&env, &op),
        "moved 3 under \"p\", 1 already there · u undo"
    );
    let (entry, _) = apply(&env, &op);
    assert_eq!(entry.kind, "reparent");
    let ranks: Vec<_> = ["p1", "p2", "c", "a", "b"]
        .map(|t| rank_of(&env, t).unwrap())
        .into();
    assert_eq!(ranks, ["1", "2", "3", "4", "5"]);
    for t in ["c", "a", "b"] {
        assert_eq!(uid_of(&env, t), t);
        assert_eq!(parent_of(&env, t).as_deref(), Some("p"));
    }
}

#[test]
fn a_parent_is_refused_when_one_task_does_not_qualify() {
    let env = env(&[
        plain("home", "p"),
        ("home", "p1", sub("p", 1)),
        ("home", "p2", format!("{}{DONE}", sub("p", 2))),
        plain("home", "a"),
        ("home", "done", DONE.into()),
        ("home", "locked", LOCKED.into()),
        plain("home", "r"),
        ("home", "r1", sub("r", 1)),
        plain("work", "q"),
    ]);
    for (tasks, parent, why) in [
        (["a", "r"], "p", "\"r\" has subtasks"),
        (["a", "done"], "p", "\"done\" is not open"),
        // Also one that is there already.
        (["a", "p2"], "p", "\"p2\" is not open"),
        (["a", "locked"], "p", "\"locked\" is read-only"),
        (["a", "q"], "p", "\"q\" is in another list than the parent"),
        (["a", "p"], "p", "cannot be its own parent"),
        (["a", "p1"], "done", "\"done\" is not open"),
        (["a", "p1"], "r1", "subtasks cannot have subtasks"),
        (["a", "p1"], "nobody", "parent not found"),
    ] {
        let err = refused(&env, &under(&tasks, parent));
        assert!(err.contains(why), "{err}");
    }
}

#[test]
fn ranks_that_do_not_fit_refuse_the_whole_move() {
    let env = env(&[
        plain("home", "p"),
        ("home", "p1", sub("p", i64::MAX - 1)),
        plain("home", "a"),
        plain("home", "b"),
    ]);
    assert!(reduce(&env.snap(), &under(&["a"], "p"), now()).is_ok());
    assert_eq!(
        refused(&env, &under(&["a", "b"], "p")),
        "no room to number another subtask"
    );
}

#[test]
fn tags_are_added_and_removed_on_the_given_tasks_only() {
    let env = env(&[
        ("home", "p", "CATEGORIES:film,weekend\n".into()),
        ("home", "p1", format!("{}CATEGORIES:film\n", sub("p", 1))),
        ("home", "a", "CATEGORIES:Movie\n".into()),
        ("home", "b", "CATEGORIES:FILM\n".into()),
        plain("work", "q"),
    ]);
    let op = tags(&["p", "a", "b", "q"], &["movie"], &["film"]);
    assert_eq!(
        message(&env, &op),
        "changed tags on 3 tasks, 1 unchanged · u undo"
    );
    let (entry, _) = apply(&env, &op);
    assert_eq!((entry.kind.as_str(), entry.writes.len()), ("edit", 3));
    assert_eq!(env.task("p").tags, ["weekend", "movie"]);
    assert_eq!(env.task("p1").tags, ["film"]);
    assert_eq!(env.task("a").tags, ["Movie"]);
    assert_eq!(env.task("b").tags, ["movie"]);
    assert_eq!(env.task("q").tags, ["movie"]);
}

#[test]
fn tags_that_cannot_be_changed_as_asked_are_refused() {
    let env = env(&[
        ("home", "a", "CATEGORIES:film\n".into()),
        ("home", "locked", format!("{LOCKED}CATEGORIES:old\n")),
        plain("home", "b"),
    ]);
    let all = ["a", "b", "locked"];
    for (add, remove, why) in [
        (&["x"][..], &["flim"][..], "none of the tasks has #flim"),
        (
            &["x"],
            &["old"],
            "only tasks that cannot be changed have #old",
        ),
        (&["film"], &["Film"], "\"film\" is both added and removed"),
        (&["a,b"], &[], "a tag cannot hold a comma"),
        (&[], &[], "no tags given"),
    ] {
        assert_eq!(refused(&env, &tags(&all, add, remove)), why);
    }
    assert_eq!(refused(&env, &tags(&[], &["x"], &[])), "no tasks given");
    assert_eq!(
        refused(&env, &tags(&["gone"], &["x"], &[])),
        "task not found"
    );
}

#[test]
fn a_task_with_too_many_tags_is_skipped_only_when_one_is_added() {
    let names = |n: usize| {
        (0..n)
            .map(|i| format!("t{i}"))
            .collect::<Vec<_>>()
            .join(",")
    };
    let env = env(&[
        ("home", "full", format!("CATEGORIES:{}\n", names(20))),
        ("home", "over", format!("CATEGORIES:{}\n", names(22))),
        plain("home", "a"),
        ("home", "locked", LOCKED.into()),
    ]);
    let op = tags(&["full", "a", "locked"], &["new"], &[]);
    let (_, done) = reduced(&env.snap(), &op);
    let kinds: Vec<SkipKind> = done.skipped.iter().map(|s| s.kind).collect();
    assert_eq!(kinds, [SkipKind::TooManyTags, SkipKind::ReadOnly]);
    assert_eq!(
        message(&env, &op),
        "skipped 2 (1 read-only, 1 with too many tags), changed tags on 1 task · u undo"
    );
    apply(&env, &tags(&["over"], &[], &["t0"]));
    assert_eq!(env.task("over").tags.len(), 21);
}

#[test]
fn a_crash_at_any_write_ends_in_the_complete_result() {
    for op in [
        to(&["p", "a", "p1", "b"], "work"),
        under(&["a", "b"], "p"),
        tags(&["a", "b", "p"], &["x"], &[]),
    ] {
        let clean = lists();
        let snap = clean.snap();
        let entry = plan(&snap, &reduced(&snap, &op).0, now()).unwrap().entry;
        for k in 0..=entry.writes.len() {
            let env = lists();
            let id = env.crash_during(&entry, k, now());
            env.store();
            for w in &entry.writes {
                let now = fs::read_to_string(env.vdir.join(&w.path)).ok();
                assert_eq!(now, w.after, "k={k} {}", w.path);
            }
            let entry = Journal::open(&env.state).unwrap().get(&id).unwrap();
            assert_eq!(entry.unwrap().stage, Stage::Applied);
        }
    }
}

/// Queue `op`, let `change` happen to the files, then drain.
fn queued(env: &OwnEnv, op: &Op, change: impl FnOnce(&OwnEnv)) -> DrainOutcome {
    let snap = env.snap();
    let (op, _) = reduced(&snap, op);
    let mut store = env.store();
    store.set_vdir_busy(true);
    let done = store
        .submit(&snap, &op, "some tasks", "test", now())
        .unwrap();
    assert!(matches!(done, Submitted::Queued(_)));
    change(env);
    let before = texts(env);
    store.set_vdir_busy(false);
    let outcome = store.drain(now()).unwrap().remove(0).outcome;
    match &outcome {
        DrainOutcome::Refused(_) => assert_eq!(texts(env), before, "nothing was written"),
        _ => assert_ne!(texts(env), before),
    }
    outcome
}

fn put(env: &OwnEnv, list: &str, uid: &str, body: &str) {
    fs::write(env.vdir.join(format!("{list}/{uid}.ics")), ics(uid, body)).unwrap();
}

#[test]
fn a_queued_edit_is_applied_whole_or_refused_whole() {
    let ops = [
        to(&["a", "b", "p"], "work"),
        under(&["a", "b"], "p"),
        tags(&["a", "b"], &["x"], &[]),
    ];
    for op in &ops {
        let out = queued(&lists(), op, |_| {});
        assert!(matches!(out, DrainOutcome::Applied(_)), "{out:?}");
        for (what, body) in [("changed", "LOCATION:x\n"), ("locked", LOCKED)] {
            let out = queued(&lists(), op, |e| put(e, "home", "b", body));
            assert!(matches!(out, DrainOutcome::Refused(_)), "{what}: {out:?}");
        }
        let out = queued(&lists(), op, |e| {
            fs::remove_file(e.vdir.join("home/b.ics")).unwrap()
        });
        assert!(matches!(out, DrainOutcome::Refused(_)), "gone: {out:?}");
    }
}

#[test]
fn a_changed_family_refuses_the_queued_move() {
    type Change = fn(&OwnEnv);
    let cases: [(&str, Op, Change); 6] = [
        (
            "a new subtask of a moved task",
            to(&["a", "p"], "work"),
            |e| put(e, "home", "new", &sub("p", 3)),
        ),
        (
            "a subtask of a task without any",
            to(&["a", "p"], "work"),
            |e| put(e, "home", "new", &sub("a", 1)),
        ),
        // It is a member of another moved family, so its file is known.
        (
            "a new sibling of one taken out",
            to(&["p1", "a"], "work"),
            |e| put(e, "home", "new", &sub("p", 3)),
        ),
        (
            "a new subtask of the parent",
            under(&["a", "b"], "p"),
            |e| put(e, "home", "new", &sub("p", 3)),
        ),
        (
            "another order under the parent",
            under(&["a", "b"], "p"),
            |e| put(e, "home", "p1", &sub("p", 3)),
        ),
        ("the parent gone", under(&["a", "b"], "p"), |e| {
            fs::remove_file(e.vdir.join("home/p.ics")).unwrap()
        }),
    ];
    for (what, op, change) in cases {
        let out = queued(&lists(), &op, change);
        assert!(matches!(out, DrainOutcome::Refused(_)), "{what}: {out:?}");
    }
}

#[test]
fn a_completed_copy_reopened_meanwhile_refuses_the_queued_move() {
    let copy = format!("{}{DONE}X-TWYDO-COPY-OF:p1\n", sub("p", 2));
    let env = env(&[
        plain("home", "p"),
        ("home", "p1", sub("p", 1)),
        ("home", "copy", copy),
        plain("home", "a"),
    ]);
    let out = queued(&env, &under(&["a"], "p"), |e| {
        put(e, "home", "copy", &sub("p", 2))
    });
    assert!(matches!(out, DrainOutcome::Refused(_)), "{out:?}");
}

#[test]
fn a_sibling_is_held_by_its_own_file_when_another_has_its_uid() {
    let copy = format!("{}{DONE}X-TWYDO-COPY-OF:p1\n", sub("p", 2));
    let env = env(&[
        plain("alpha", "copy"),
        plain("home", "p"),
        ("home", "p1", sub("p", 1)),
        ("home", "copy", copy),
        plain("home", "a"),
    ]);
    let out = queued(&env, &under(&["a"], "p"), |e| {
        put(e, "home", "copy", &sub("p", 2))
    });
    assert!(matches!(out, DrainOutcome::Refused(_)), "{out:?}");
}

#[test]
fn a_subtask_added_to_a_moved_parent_refuses_the_undo() {
    // Each of the moved heads has its own guard, not only the first.
    for head in ["a", "p"] {
        let env = lists();
        let snap = env.snap();
        let mut store = env.store();
        store.apply(&snap, &to(&["a", "p"], "work"), now()).unwrap();
        put(&env, "work", "new", &sub(&uid_of(&env, head), 9));
        let before = texts(&env);
        assert!(store.undo_last(now()).is_err(), "{head}");
        assert_eq!(texts(&env), before);
    }
}

#[test]
fn a_reduced_operation_refuses_what_a_first_one_skips() {
    let env = env(&[
        plain("home", "a"),
        ("home", "locked", LOCKED.into()),
        plain("work", "q"),
    ]);
    let err = plan(&env.snap(), &to(&["a", "locked"], "work"), now()).unwrap_err();
    assert!(err.to_string().starts_with("\"locked\": "), "{err}");
}
