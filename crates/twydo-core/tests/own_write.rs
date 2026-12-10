//! Writes on the new format: creation, field edits, sibling order and leaf deletion, through
//! the planner, the journal and the queue. Synthetic fixtures under `tests/data/own/`.

mod common;

use chrono::{DateTime, TimeZone, Utc};
use chrono_tz::Tz;
use common::own::OwnEnv;
use twydo_core::compat::Matrix;
use twydo_core::config::WriteMode;
use twydo_core::edit::own::Notice;
use twydo_core::edit::{Change, Due, NewTask, Op, Placement};
use twydo_core::gate;
use twydo_core::store::journal::{Journal, Stage, new_op_id};
use twydo_core::store::{Submitted, WriteError};
use twydo_core::views::{Expansion, Snapshot, View, build_view};

fn now() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2027, 3, 1, 10, 0, 0).unwrap()
}

fn later(minutes: i64) -> DateTime<Utc> {
    now() + chrono::Duration::minutes(minutes)
}

fn new_in(list: &str, summary: &str, parent: Option<&str>) -> NewTask {
    let mut t = NewTask::plain(list, summary);
    t.parent = parent.map(str::to_string);
    t
}

fn create(parent: Option<&str>, summary: &str) -> Op {
    Op::Create(new_in("work", summary, parent))
}

fn retitle(uid: &str, to: &str) -> Op {
    Op::Edit {
        uid: uid.into(),
        changes: vec![Change::Summary(to.into())],
    }
}

fn reorder(uid: &str, anchor: &str, placement: Placement) -> Op {
    Op::Reorder {
        uid: uid.into(),
        anchor: anchor.into(),
        placement,
    }
}

/// The ranks of `uids`, in the current files.
fn ranks(env: &OwnEnv, uids: &[&str]) -> Vec<Option<i64>> {
    uids.iter().map(|u| env.task(u).order).collect()
}

/// The summaries of the children of `parent` in the order the list view shows them.
fn shown_children(env: &OwnEnv, parent: &str) -> Vec<String> {
    let snap = env.snap();
    let p = snap.find(parent).unwrap();
    let tz: Tz = snap.tz();
    let view = build_view(
        &snap,
        &View::List("work".into()),
        now().with_timezone(&tz),
        &Expansion::from_iter([parent.to_string()]),
    );
    let rows: Vec<_> = view.groups.iter().flat_map(|(_, r)| r.iter()).collect();
    let at = rows.iter().position(|r| r.task == p).expect("parent shown");
    rows[at + 1..]
        .iter()
        .take_while(|r| r.depth > 0)
        .map(|r| snap.tasks[r.task].summary.clone())
        .collect()
}

fn ics(uid: &str, body: &str) -> String {
    format!(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Synthetic//EN\r\nBEGIN:VTODO\r\nUID:{uid}\r\n\
         SUMMARY:{uid}\r\n{}END:VTODO\r\nEND:VCALENDAR\r\n",
        body.replace('\n', "\r\n")
    )
}

fn refusal(r: Result<String, WriteError>) -> String {
    match r {
        Err(WriteError::Blocked(b)) => b.0,
        other => panic!("expected a refusal, got {other:?}"),
    }
}

// ---- creation ----

#[test]
fn create_top_level() {
    let env = OwnEnv::new();
    let mut store = env.store();
    let mut task = new_in("work", "Plain top task", None);
    task.description = Some("notes".into());
    let id = store.apply(&env.snap(), &Op::Create(task), now()).unwrap();
    let entry = Journal::open(store.state_dir())
        .unwrap()
        .get(&id)
        .unwrap()
        .unwrap();
    assert_eq!(entry.kind, "create");
    assert_eq!(entry.storage, twydo_core::config::StorageFormat::New);
    assert_eq!(entry.stage, Stage::Applied);
    let [uid] = &entry.uids[..] else {
        panic!("{:?}", entry.uids)
    };
    let text = env.file(&format!("work/{uid}.ics"));
    assert!(text.contains("SUMMARY:Plain top task"), "{text}");
    assert!(
        !text.contains("RELATED-TO") && !text.contains("X-TWYDO-ORDER"),
        "{text}"
    );
    assert!(!text.contains("X-2DOAPP"), "{text}");
    assert_eq!(env.task(uid).order, None);
}

#[test]
fn create_subtask_appends() {
    let env = OwnEnv::new();
    let mut store = env.store();
    // sub-1 = 1 and sub-2 = 2 are live; sub-3 = 3 is a copy and is ignored.
    let id = store
        .apply(&env.snap(), &create(Some("parent-1"), "Fourth"), now())
        .unwrap();
    let uid = Journal::open(store.state_dir())
        .unwrap()
        .get(&id)
        .unwrap()
        .unwrap()
        .uids[0]
        .clone();
    let made = env.task(&uid);
    assert_eq!(made.order, Some(3), "highest live sibling + 1");
    assert_eq!(made.parent.as_deref(), Some("parent-1"));
    assert!(
        env.file(&format!("work/{uid}.ics"))
            .contains("RELTYPE=PARENT:parent-1")
    );
}

#[test]
fn create_subtask_ranks_with_no_ranked_sibling_ties_and_overflow() {
    // No ranked sibling: the first subtask is 1.
    let env = OwnEnv::from_files(&[
        ("work", "p", &ics("p", "")),
        ("work", "u", &ics("u", "RELATED-TO;RELTYPE=PARENT:p\n")),
    ]);
    let mut store = env.store();
    let id = store
        .apply(&env.snap(), &create(Some("p"), "x"), now())
        .unwrap();
    let uid = journal_uid(&store, &id);
    assert_eq!(env.task(&uid).order, Some(1));
    // Unranked siblings count as 0, so the new subtask is shown last.
    let env2 = OwnEnv::from_files(&[
        ("work", "p", &ics("p", "")),
        ("work", "u1", &ics("u1", "RELATED-TO;RELTYPE=PARENT:p\n")),
        ("work", "u2", &ics("u2", "RELATED-TO;RELTYPE=PARENT:p\n")),
    ]);
    let mut store2 = env2.store();
    store2
        .apply(&env2.snap(), &create(Some("p"), "appended"), now())
        .unwrap();
    assert_eq!(shown_children(&env2, "p").last().unwrap(), "appended");
    assert_eq!(shown_children(&env2, "p").len(), 3);
    // Ties: the highest of two equal ranks, plus one.
    let env = OwnEnv::from_files(&[
        ("work", "p", &ics("p", "")),
        (
            "work",
            "a",
            &ics("a", "RELATED-TO;RELTYPE=PARENT:p\nX-TWYDO-ORDER:2\n"),
        ),
        (
            "work",
            "b",
            &ics("b", "RELATED-TO;RELTYPE=PARENT:p\nX-TWYDO-ORDER:2\n"),
        ),
    ]);
    let mut store = env.store();
    let id = store
        .apply(&env.snap(), &create(Some("p"), "x"), now())
        .unwrap();
    assert_eq!(env.task(&journal_uid(&store, &id)).order, Some(3));
    // Overflow past i64::MAX is refused and nothing is written.
    let env = OwnEnv::from_files(&[
        ("work", "p", &ics("p", "")),
        (
            "work",
            "a",
            &ics(
                "a",
                &format!("RELATED-TO;RELTYPE=PARENT:p\nX-TWYDO-ORDER:{}\n", i64::MAX),
            ),
        ),
    ]);
    let before = env.files();
    let mut store = env.store();
    let why = refusal(store.apply(&env.snap(), &create(Some("p"), "x"), now()));
    assert_eq!(why, "no room to number another subtask");
    assert_eq!(env.files(), before);
}

fn journal_uid(store: &common::store::Store, id: &str) -> String {
    Journal::open(store.state_dir())
        .unwrap()
        .get(id)
        .unwrap()
        .unwrap()
        .uids[0]
        .clone()
}

#[test]
fn create_at_and_reorder_renumber_siblings() {
    // Ranks disagree with both the UID order (a < m < z) and the creation order (a, m, z):
    // z = 1, a = 2, m = 3.
    let env = OwnEnv::from_fixture("ranked");
    assert_eq!(
        shown_children(&env, "top"),
        [
            "Zulu ranked first",
            "Alpha ranked second",
            "Mike ranked third"
        ]
    );
    let mut store = env.store();
    store
        .apply(&env.snap(), &reorder("m", "z", Placement::Before), now())
        .unwrap();
    assert_eq!(ranks(&env, &["m", "z", "a"]), [Some(1), Some(2), Some(3)]);
    assert_eq!(
        shown_children(&env, "top"),
        [
            "Mike ranked third",
            "Zulu ranked first",
            "Alpha ranked second"
        ]
    );
    // CreateAt before `a`: m = 1, z = 2, the new task 3, a = 4.
    let at = Op::CreateAt {
        task: new_in("work", "Inserted", None),
        anchor: "a".into(),
        placement: Placement::Before,
    };
    let id = store.apply(&env.snap(), &at, later(1)).unwrap();
    let uid = journal_uid(&store, &id);
    assert_eq!(
        ranks(&env, &["m", "z", &uid, "a"]),
        [Some(1), Some(2), Some(3), Some(4)]
    );
    assert_eq!(
        shown_children(&env, "top"),
        [
            "Mike ranked third",
            "Zulu ranked first",
            "Inserted",
            "Alpha ranked second"
        ]
    );
    assert_eq!(env.task(&uid).parent.as_deref(), Some("top"));
    // After the last one, and a move that keeps every rank still writes consistently.
    store
        .apply(&env.snap(), &reorder("m", "a", Placement::After), later(2))
        .unwrap();
    assert_eq!(
        shown_children(&env, "top"),
        [
            "Zulu ranked first",
            "Inserted",
            "Alpha ranked second",
            "Mike ranked third"
        ]
    );
    assert_eq!(ranks(&env, &["z", "a", "m"]), [Some(1), Some(3), Some(4)]);
}

#[test]
fn concurrent_appends() {
    let env = OwnEnv::from_fixture("ranked");
    let mut store = env.store();
    let stale = env.snap();
    store
        .apply(&stale, &create(Some("top"), "First"), now())
        .unwrap();
    let before = env.files();
    // Planned on the same snapshot, the second would take the same rank; its commit finds a
    // member the plan did not load.
    let err = store
        .apply(&stale, &create(Some("top"), "Second"), later(1))
        .unwrap_err();
    assert!(matches!(err, WriteError::Stale(_)), "{err:?}");
    assert_eq!(env.files(), before);
    let ranked = ranks(&env, &["z", "a", "m"]);
    assert_eq!(ranked, [Some(1), Some(2), Some(3)]);
}

#[test]
fn invalid_create_refused_by_check_and_submit() {
    let env = OwnEnv::new();
    let snap = env.snap();
    for op in [
        create(Some("sub-1"), "under a subtask"),
        create(Some("nobody"), "under nothing"),
        Op::Create(new_in("other-list", "in no list", None)),
        Op::Create(new_in(
            "home",
            "wrong list for the parent",
            Some("parent-1"),
        )),
    ] {
        let check = gate::check_at(&snap, Matrix::embedded(), WriteMode::Verified, &op, now())
            .unwrap_err()
            .0;
        let before = env.files();
        let mut store = env.store();
        let submitted = store.submit(&snap, &op, "x", "test", now());
        let why = match submitted {
            Err(WriteError::Blocked(b)) => b.0,
            other => panic!("{other:?}"),
        };
        assert_eq!(why, check, "{op:?}");
        assert_eq!(env.files(), before);
    }
}

#[test]
fn undo_of_a_create_after_a_child_arrived() {
    let env = OwnEnv::from_fixture("ranked");
    let mut store = env.store();
    let id = store
        .apply(&env.snap(), &create(Some("top"), "Made"), now())
        .unwrap();
    let uid = journal_uid(&store, &id);
    // A sync brings a task that names the created one as its parent.
    std::fs::write(
        env.vdir.join("work/late.ics"),
        ics("late", &format!("RELATED-TO;RELTYPE=PARENT:{uid}\n")),
    )
    .unwrap();
    let err = store.undo(&id, later(1)).unwrap_err();
    assert!(matches!(err, WriteError::Stale(_)), "{err:?}");
    assert!(env.exists(&format!("work/{uid}.ics")));
}

// ---- undo and recovery ----

#[test]
fn undo_a_single_edit_immediately() {
    let env = OwnEnv::from_fixture("ranked");
    let before = env.file("work/a.ics");
    let mut store = env.store();
    let id = store
        .apply(&env.snap(), &retitle("a", "Retitled"), now())
        .unwrap();
    assert!(env.file("work/a.ics").contains("SUMMARY:Retitled"));
    store.undo(&id, later(1)).unwrap();
    assert_eq!(env.file("work/a.ics"), before);
    // The same for the reorder of a family and for a create.
    let before = [
        env.file("work/z.ics"),
        env.file("work/a.ics"),
        env.file("work/m.ics"),
    ];
    let id = store
        .apply(&env.snap(), &reorder("m", "z", Placement::Before), later(2))
        .unwrap();
    store.undo(&id, later(3)).unwrap();
    assert_eq!(
        [
            env.file("work/z.ics"),
            env.file("work/a.ics"),
            env.file("work/m.ics")
        ],
        before
    );
    let id = store
        .apply(&env.snap(), &create(Some("top"), "Made"), later(4))
        .unwrap();
    let uid = journal_uid(&store, &id);
    store.undo(&id, later(5)).unwrap();
    assert!(!env.exists(&format!("work/{uid}.ics")));
}

#[test]
fn recovery_after_the_first_write_of_a_family_op() {
    let env = OwnEnv::from_fixture("ranked");
    let store = env.store();
    let mut p = store
        .writer
        .plan(&env.snap(), &reorder("m", "z", Placement::Before), now())
        .unwrap();
    assert!(p.entry.writes.len() >= 3, "three files are renumbered");
    p.entry.id = new_op_id(now());
    Journal::open(store.state_dir())
        .unwrap()
        .prepare(&p.entry)
        .unwrap();
    // The crash came after the first write.
    let first = &p.entry.writes[0];
    std::fs::write(env.vdir.join(&first.path), first.after.as_ref().unwrap()).unwrap();
    let (_store, report) = common::store::Store::open(&env.cfg).unwrap();
    assert_eq!(report.resumed, [p.entry.id.clone()], "{:?}", report.stuck);
    assert_eq!(ranks(&env, &["m", "z", "a"]), [Some(1), Some(2), Some(3)]);
}

// ---- notices ----

fn start_without_a_due_time() -> Op {
    Op::Edit {
        uid: "sub-2".into(),
        changes: vec![
            Change::Due(Some(Due::Date(
                chrono::NaiveDate::from_ymd_opt(2027, 4, 1).unwrap(),
            ))),
            Change::Start(Some(Due::Time(
                chrono::NaiveDate::from_ymd_opt(2027, 3, 30)
                    .unwrap()
                    .and_hms_opt(9, 0, 0)
                    .unwrap(),
            ))),
        ],
    }
}

#[test]
fn edit_returns_notices() {
    let env = OwnEnv::new();
    let store = env.store();
    let p = store
        .writer
        .plan(&env.snap(), &start_without_a_due_time(), now())
        .unwrap();
    assert_eq!(p.notices, [Notice::StartTimeDropped.to_string()]);
    // A plain edit has none, and the entry carries nothing for the legacy-shaped reader.
    let p = store
        .writer
        .plan(&env.snap(), &retitle("sub-2", "x"), now())
        .unwrap();
    assert!(p.notices.is_empty());
}

#[test]
fn notices_follow_the_write_into_the_queue_and_the_journal() {
    let env = OwnEnv::new();
    let mut store = env.store();
    store.set_vdir_busy(true);
    let item = match store
        .submit(
            &env.snap(),
            &start_without_a_due_time(),
            "edit",
            "test",
            now(),
        )
        .unwrap()
    {
        Submitted::Queued(i) => i,
        other => panic!("{other:?}"),
    };
    let twydo_core::store::queue::Kind::Op { prepared, .. } = &item.kind else {
        panic!("not an op")
    };
    assert_eq!(prepared.notices, [Notice::StartTimeDropped.to_string()]);
    store.set_vdir_busy(false);
    store.drain(later(1)).unwrap();
    let entry = Journal::open(store.state_dir())
        .unwrap()
        .by_queue_id(&item.id)
        .unwrap()
        .expect("drained");
    assert_eq!(entry.notices, [Notice::StartTimeDropped.to_string()]);
}

// ---- edits, deletes and saves ----

#[test]
fn edit_refusal_writes_nothing() {
    let env = OwnEnv::new();
    let before = env
        .files()
        .into_iter()
        .map(|f| env.file(&f))
        .collect::<Vec<_>>();
    let mut store = env.store();
    let bad = Op::Edit {
        uid: "sub-2".into(),
        changes: vec![Change::Kind(twydo_core::model::TaskKind::Checklist)],
    };
    assert_eq!(
        refusal(store.apply(&env.snap(), &bad, now())),
        "the new format has no task types"
    );
    let after = env
        .files()
        .into_iter()
        .map(|f| env.file(&f))
        .collect::<Vec<_>>();
    assert_eq!(before, after);
    assert!(
        Journal::open(store.state_dir())
            .unwrap()
            .list()
            .unwrap()
            .is_empty()
    );
}

#[test]
fn delete_leaf() {
    let env = OwnEnv::from_fixture("ranked");
    let mut store = env.store();
    store
        .apply(&env.snap(), &Op::Delete { uid: "a".into() }, now())
        .unwrap();
    assert!(!env.exists("work/a.ics"));
    // The remaining siblings keep their ranks.
    assert_eq!(ranks(&env, &["z", "m"]), [Some(1), Some(3)]);
    // A subtask of the shared fixture, and its undo.
    let env = OwnEnv::new();
    let mut store = env.store();
    let id = store
        .apply(
            &env.snap(),
            &Op::Delete {
                uid: "sub-2".into(),
            },
            now(),
        )
        .unwrap();
    assert!(!env.exists("work/sub-undated.ics"));
    store.undo(&id, later(1)).unwrap();
    assert!(env.exists("work/sub-undated.ics"));
}

#[test]
fn delete_leaf_after_a_child_arrived() {
    let env = OwnEnv::from_files(&[("work", "x", &ics("x", ""))]);
    let mut store = env.store();
    let snap = env.snap();
    std::fs::write(
        env.vdir.join("work/kid.ics"),
        ics("kid", "RELATED-TO;RELTYPE=PARENT:x\n"),
    )
    .unwrap();
    let err = store
        .apply(&snap, &Op::Delete { uid: "x".into() }, now())
        .unwrap_err();
    assert!(matches!(err, WriteError::Stale(_)), "{err:?}");
    assert!(env.exists("work/x.ics"));
}

#[test]
fn save_without_a_move() {
    let env = OwnEnv::from_fixture("ranked");
    let mut store = env.store();
    let op = Op::Save {
        uid: "a".into(),
        changes: vec![Change::Summary("Saved".into())],
        to: None,
    };
    let id = store.apply(&env.snap(), &op, now()).unwrap();
    let entry = Journal::open(store.state_dir())
        .unwrap()
        .get(&id)
        .unwrap()
        .unwrap();
    assert_eq!(entry.kind, "save");
    assert_eq!(env.task("a").summary, "Saved");
}

#[test]
fn later_operations_are_not_yet_supported() {
    let env = OwnEnv::new();
    let store = env.store();
    let snap = env.snap();
    for op in [
        Op::Complete {
            uid: "sub-2".into(),
        },
        Op::Reopen {
            uid: "sub-3".into(),
        },
        Op::Move {
            uid: "parent-1".into(),
            to: "home".into(),
        },
        Op::Reparent {
            uid: "sub-2".into(),
            collection: "work".into(),
            parent: None,
        },
        Op::Save {
            uid: "parent-1".into(),
            changes: Vec::new(),
            to: Some("home".into()),
        },
        // Deleting a task that has subtasks is a family operation.
        Op::Delete {
            uid: "parent-1".into(),
        },
    ] {
        match store.writer.plan(&snap, &op, now()) {
            Err(WriteError::Blocked(b)) => {
                assert_eq!(b.0, "not yet supported on the new format", "{op:?}")
            }
            other => panic!("{op:?}: {other:?}"),
        }
    }
}

#[test]
fn check_and_plan_agree() {
    let cases: Vec<(OwnEnv, Vec<Op>)> = vec![
        (
            OwnEnv::new(),
            vec![
                create(None, "t"),
                create(Some("parent-1"), "s"),
                create(Some("sub-1"), "s"),
                create(Some("sub-3"), "s"),
                retitle("sub-1", "x"),
                retitle("nobody", "x"),
                reorder("sub-2", "sub-1", Placement::Before),
                reorder("sub-2", "sub-3", Placement::After),
                reorder("parent-1", "sub-1", Placement::After),
                Op::Delete {
                    uid: "sub-1".into(),
                },
                Op::Delete {
                    uid: "nobody".into(),
                },
                Op::CreateAt {
                    task: new_in("work", "i", None),
                    anchor: "sub-2".into(),
                    placement: Placement::After,
                },
                Op::Save {
                    uid: "sub-1".into(),
                    changes: vec![Change::Summary("y".into())],
                    to: None,
                },
            ],
        ),
        (
            OwnEnv::new(),
            vec![
                Op::Complete {
                    uid: "sub-2".into(),
                },
                Op::Reopen {
                    uid: "sub-3".into(),
                },
                Op::Move {
                    uid: "parent-1".into(),
                    to: "home".into(),
                },
                Op::Reparent {
                    uid: "sub-2".into(),
                    collection: "work".into(),
                    parent: None,
                },
                Op::Save {
                    uid: "parent-1".into(),
                    changes: Vec::new(),
                    to: Some("home".into()),
                },
                Op::Delete {
                    uid: "parent-1".into(),
                },
                // The same operations, refused by the rules before they are unsupported.
                Op::Complete {
                    uid: "nobody".into(),
                },
                Op::Move {
                    uid: "nobody".into(),
                    to: "home".into(),
                },
            ],
        ),
        (
            OwnEnv::from_files(&[
                ("work", "p", &ics("p", "")),
                (
                    "work",
                    "ok",
                    &ics("ok", "RELATED-TO;RELTYPE=PARENT:p\nX-TWYDO-ORDER:1\n"),
                ),
                (
                    "work",
                    "ro",
                    &ics(
                        "ro",
                        "RELATED-TO;RELTYPE=PARENT:p\nX-TWYDO-ORDER:2\nRDATE:20270401T100000Z\n",
                    ),
                ),
                ("work", "dup1", &ics("dup", "")),
                ("work", "dup2", &ics("dup", "")),
            ]),
            vec![
                reorder("ok", "ro", Placement::After),
                retitle("ro", "x"),
                retitle("dup", "x"),
                Op::Delete { uid: "ro".into() },
                create(Some("p"), "s"),
                create(Some("dup"), "s"),
            ],
        ),
    ];
    for (env, ops) in cases {
        let store = env.store();
        let snap: Snapshot = env.snap();
        for op in ops {
            let check = gate::check_at(&snap, Matrix::embedded(), WriteMode::Verified, &op, now());
            let plan = store.writer.plan(&snap, &op, now());
            match (check, plan) {
                (Ok(()), Ok(_)) => {}
                (Err(c), Err(WriteError::Blocked(p))) => assert_eq!(c.0, p.0, "{op:?}"),
                (Err(c), Err(WriteError::Edit(e))) => assert_eq!(c.0, e.to_string(), "{op:?}"),
                (c, p) => panic!("{op:?}: check {c:?}, plan {p:?}"),
            }
        }
    }
    // The unsupported ones give the same plain refusal from both.
    let env = OwnEnv::new();
    let store = env.store();
    let snap = env.snap();
    for op in [
        Op::Complete {
            uid: "sub-2".into(),
        },
        Op::Reopen {
            uid: "sub-3".into(),
        },
        Op::Move {
            uid: "parent-1".into(),
            to: "home".into(),
        },
        Op::Delete {
            uid: "parent-1".into(),
        },
    ] {
        let check = gate::check_at(&snap, Matrix::embedded(), WriteMode::Verified, &op, now());
        assert_eq!(check.unwrap_err().0, "not yet supported on the new format");
        assert!(matches!(
            store.writer.plan(&snap, &op, now()),
            Err(WriteError::Blocked(b)) if b.0 == "not yet supported on the new format"
        ));
    }
}

// ---- bytes ----

#[test]
fn unknown_and_2do_properties_are_untouched() {
    let body = "X-2DOAPP-LIST:abc\nX-2DOAPP-STAR;X-P=1:yes\n\
                X-SYNTH-ODD;X-P=1:value\nX-SYNTH-ODD:again\nRELATED-TO;RELTYPE=SIBLING:other\n";
    let env = OwnEnv::from_files(&[
        ("work", "p", &ics("p", "")),
        (
            "work",
            "k",
            &ics(
                "k",
                &format!("RELATED-TO;RELTYPE=PARENT:p\nX-TWYDO-ORDER:1\n{body}"),
            ),
        ),
        (
            "work",
            "l",
            &ics("l", "RELATED-TO;RELTYPE=PARENT:p\nX-TWYDO-ORDER:2\n"),
        ),
    ]);
    let keep = |text: &str| -> Vec<String> {
        text.lines()
            .filter(|l| {
                l.starts_with("X-2DOAPP") || l.starts_with("X-SYNTH") || l.contains("SIBLING")
            })
            .map(str::to_string)
            .collect()
    };
    let before = keep(&env.file("work/k.ics"));
    assert_eq!(before.len(), 5);
    let mut store = env.store();
    store
        .apply(&env.snap(), &retitle("k", "Edited"), now())
        .unwrap();
    assert!(env.file("work/k.ics").contains("SUMMARY:Edited"));
    assert_eq!(keep(&env.file("work/k.ics")), before);
    // A reorder rewrites the rank and keeps the rest.
    store
        .apply(&env.snap(), &reorder("k", "l", Placement::After), later(1))
        .unwrap();
    assert_eq!(env.task("k").order, Some(2));
    assert_eq!(keep(&env.file("work/k.ics")), before);
    // A new task gets no 2Do property.
    let id = store
        .apply(&env.snap(), &create(Some("p"), "n"), later(2))
        .unwrap();
    let text = env.file(&format!("work/{}.ics", journal_uid(&store, &id)));
    assert!(!text.contains("X-2DOAPP"), "{text}");
}

#[test]
fn the_family_guard_reads_membership_as_the_reader_does() {
    let env = OwnEnv::from_fixture("ranked");
    let mut store = env.store();
    let snap = env.snap();
    // Another relation type and a 2Do identity naming the parent are not membership.
    std::fs::write(
        env.vdir.join("work/sibling.ics"),
        ics(
            "sib",
            "RELATED-TO;RELTYPE=SIBLING:top\nX-2DOAPP-METADATA:{\"parentuid\":\"top\"}\n",
        ),
    )
    .unwrap();
    store
        .apply(&snap, &create(Some("top"), "Fine"), now())
        .unwrap();
    // A parent link folded across lines is, and so is a second resource with the parent's UID.
    let snap = env.snap();
    let folded = "RELATED-TO;RELTYPE=PARENT:t\r\n op\r\n";
    std::fs::write(
        env.vdir.join("work/folded.ics"),
        ics("fold", &folded.replace("\r\n", "\n")),
    )
    .unwrap();
    let err = store
        .apply(&snap, &create(Some("top"), "Refused"), later(1))
        .unwrap_err();
    assert!(matches!(err, WriteError::Stale(_)), "{err:?}");
    std::fs::remove_file(env.vdir.join("work/folded.ics")).unwrap();
    std::fs::write(env.vdir.join("work/twin.ics"), ics("top", "")).unwrap();
    let err = store
        .apply(&snap, &create(Some("top"), "Refused"), later(2))
        .unwrap_err();
    assert!(matches!(err, WriteError::Stale(_)), "{err:?}");
}
