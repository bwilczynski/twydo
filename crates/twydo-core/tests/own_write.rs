//! Writes on the new format: creation, field edits, sibling order and leaf deletion, through
//! the planner, the journal and the queue. Synthetic fixtures under `tests/data/own/`.

mod common;

use chrono::{DateTime, TimeZone, Utc};
use chrono_tz::Tz;
use common::own::OwnEnv;
use twydo_core::admission;
use twydo_core::edit::own::{self as edit, Closing, Notice, Repeated};
use twydo_core::edit::{Change, Due, NewTask, Op, Placement};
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

/// A subtask without a number is shown as if it had 0, so the new one comes after it.
#[test]
fn create_subtask_is_last_among_negative_and_missing_numbers() {
    let env = OwnEnv::from_files(&[
        ("work", "p", &ics("p", "")),
        (
            "work",
            "a",
            &ics("a", "RELATED-TO;RELTYPE=PARENT:p\nX-TWYDO-ORDER:-2\n"),
        ),
        ("work", "b", &ics("b", "RELATED-TO;RELTYPE=PARENT:p\n")),
    ]);
    env.store()
        .apply(&env.snap(), &create(Some("p"), "new"), now())
        .unwrap();
    assert_eq!(shown_children(&env, "p"), ["a", "b", "new"]);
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
        let check = admission::check(&snap, &op, now()).unwrap_err().0;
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
        changes: vec![Change::Summary(" ".into())],
    };
    assert_eq!(
        refusal(store.apply(&env.snap(), &bad, now())),
        "title must not be empty"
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
                Op::Complete {
                    uid: "sub-3".into(),
                },
                Op::Reopen {
                    uid: "sub-3".into(),
                },
                Op::Reopen {
                    uid: "sub-2".into(),
                },
                Op::Complete {
                    uid: "parent-1".into(),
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
                Op::Move {
                    uid: "sub-2".into(),
                    to: "home".into(),
                },
                Op::Move {
                    uid: "parent-1".into(),
                    to: "work".into(),
                },
                Op::Move {
                    uid: "parent-1".into(),
                    to: "nowhere".into(),
                },
                Op::Reparent {
                    uid: "parent-1".into(),
                    collection: "work".into(),
                    parent: None,
                },
                Op::Reparent {
                    uid: "sub-2".into(),
                    collection: "work".into(),
                    parent: Some("sub-3".into()),
                },
                Op::Save {
                    uid: "sub-2".into(),
                    changes: vec![Change::Summary("z".into())],
                    to: Some("home".into()),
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
                complete("p"),
                reopen("p"),
                Op::Delete { uid: "p".into() },
            ],
        ),
        (
            OwnEnv::new(),
            vec![
                complete("parent-1"),
                reopen("parent-1"),
                Op::Delete {
                    uid: "parent-1".into(),
                },
            ],
        ),
        (
            OwnEnv::from_files(&[
                (
                    "work",
                    "ends",
                    &ics(
                        "ends",
                        &moved_occurrence("RRULE:FREQ=MONTHLY;BYMONTHDAY=-1;UNTIL=20261231\n"),
                    ),
                ),
                ("work", "goes", &ics("goes", &moved_occurrence(LAST_DAY))),
                (
                    "work",
                    "sub",
                    &ics(
                        "sub",
                        &format!(
                            "RELATED-TO;RELTYPE=PARENT:goes\n{}",
                            moved_occurrence(LAST_DAY)
                        ),
                    ),
                ),
            ]),
            vec![complete("ends"), complete("goes"), complete("sub")],
        ),
    ];
    for (env, ops) in cases {
        let store = env.store();
        let snap: Snapshot = env.snap();
        for op in ops {
            let check = admission::check(&snap, &op, now());
            let plan = store.writer.plan(&snap, &op, now());
            match (check, plan) {
                (Ok(()), Ok(_)) => {}
                (Err(c), Err(WriteError::Blocked(p))) => assert_eq!(c.0, p.0, "{op:?}"),
                (Err(c), Err(WriteError::Edit(e))) => assert_eq!(c.0, e.to_string(), "{op:?}"),
                (c, p) => panic!("{op:?}: check {c:?}, plan {p:?}"),
            }
        }
    }
}

// ---- completion ----

/// The UID of the copy a completion of `live` wrote: the entry's other UID.
fn copy_uid(store: &common::store::Store, id: &str, live: &str) -> String {
    let entry = Journal::open(store.state_dir())
        .unwrap()
        .get(id)
        .unwrap()
        .unwrap();
    entry
        .uids
        .iter()
        .find(|u| *u != live)
        .expect("a copy")
        .clone()
}

fn complete(uid: &str) -> Op {
    Op::Complete { uid: uid.into() }
}

fn reopen(uid: &str) -> Op {
    Op::Reopen { uid: uid.into() }
}

fn warsaw() -> Tz {
    "Europe/Warsaw".parse().unwrap()
}

fn cal_of(body: &str) -> twydo_core::ical::Calendar {
    twydo_core::ical::parse(ics("t", body).as_bytes()).unwrap()
}

fn text_of(cal: &twydo_core::ical::Calendar) -> String {
    String::from_utf8(twydo_core::ical::serialize(cal)).unwrap()
}

/// The first line named `name`, after its parameters; none when absent.
fn line(text: &str, name: &str) -> Option<String> {
    text.lines()
        .find(|l| l.starts_with(&format!("{name}:")) || l.starts_with(&format!("{name};")))
        .map(|l| l.split_once(':').unwrap().1.to_string())
}

/// Complete the repeating task `body` at `at`: the live text and the copy's.
fn advance_at(body: &str, at: DateTime<Utc>) -> (String, String) {
    match edit::close_repeating(&cal_of(body), Closing::Done, at, warsaw(), "copy-1").unwrap() {
        Repeated::Advanced { live, copy } => (text_of(&live), text_of(&copy)),
        Repeated::Ended(_) => panic!("the series ended"),
    }
}

/// The body of a repeating task after its dates are replaced by those of a completion.
fn rebody(live: &str) -> String {
    let mut out = String::new();
    for l in live.lines() {
        if !matches!(
            l.split([':', ';']).next().unwrap(),
            "BEGIN" | "END" | "VERSION" | "PRODID" | "UID" | "SUMMARY"
        ) {
            out.push_str(l);
            out.push('\n');
        }
    }
    out
}

#[test]
fn head_advancement_keeps_the_start_on_the_calendar_step() {
    let last_day = "DTSTART;VALUE=DATE:20270101\nDUE;VALUE=DATE:20270131\n\
                    RRULE:FREQ=MONTHLY;BYMONTHDAY=-1\n";
    let (feb, _) = advance_at(last_day, now());
    assert_eq!(line(&feb, "DTSTART").as_deref(), Some("20270201"));
    assert_eq!(line(&feb, "DUE").as_deref(), Some("20270228"));
    let (mar, _) = advance_at(&rebody(&feb), now());
    assert_eq!(line(&mar, "DTSTART").as_deref(), Some("20270301"));
    assert_eq!(line(&mar, "DUE").as_deref(), Some("20270331"));

    let tenth = "DTSTART;VALUE=DATE:20270101\nDUE;VALUE=DATE:20270110\n\
                 RRULE:FREQ=MONTHLY;BYMONTHDAY=10\n";
    let (feb, _) = advance_at(tenth, now());
    assert_eq!(line(&feb, "DTSTART").as_deref(), Some("20270201"));
    assert_eq!(line(&feb, "DUE").as_deref(), Some("20270210"));

    // The start is corrected against the new due, and the day it should be on is remembered.
    let clamped = "DTSTART;VALUE=DATE:20270130\nDUE;VALUE=DATE:20270131\n\
                   RRULE:FREQ=MONTHLY;BYMONTHDAY=-1\n";
    let (feb, _) = advance_at(clamped, now());
    assert_eq!(line(&feb, "DTSTART").as_deref(), Some("20270227"));
    assert_eq!(line(&feb, "DUE").as_deref(), Some("20270228"));
    assert_eq!(line(&feb, "X-TWYDO-START-DAY").as_deref(), Some("30"));
    let (mar, _) = advance_at(&rebody(&feb), now());
    assert_eq!(line(&mar, "DTSTART").as_deref(), Some("20270330"));
    assert_eq!(line(&mar, "DUE").as_deref(), Some("20270331"));
    assert_eq!(line(&mar, "X-TWYDO-START-DAY"), None, "no longer clamped");

    let friday = "DTSTART;VALUE=DATE:20270106\nDUE;VALUE=DATE:20270108\n\
                  RRULE:FREQ=WEEKLY;BYDAY=FR\n";
    let (next, _) = advance_at(friday, now());
    assert_eq!(line(&next, "DTSTART").as_deref(), Some("20270113"));
    assert_eq!(line(&next, "DUE").as_deref(), Some("20270115"));

    // The start is corrected against the due the rule selected, not the day it would reach.
    let tuesday = "DTSTART;VALUE=DATE:20270109\nDUE;VALUE=DATE:20270112\n\
                   RRULE:FREQ=MONTHLY;BYDAY=2TU\n";
    let (next, _) = advance_at(tuesday, now());
    assert_eq!(line(&next, "DUE").as_deref(), Some("20270209"));
    assert_eq!(line(&next, "DTSTART").as_deref(), Some("20270208"));
}

#[test]
fn monthly_selector_changes_the_day() {
    let body = "DTSTART;VALUE=DATE:20270306\nDUE;VALUE=DATE:20270309\n\
                RRULE:FREQ=MONTHLY;BYDAY=2TU\n";
    let (next, copy) = advance_at(body, now());
    assert_eq!(line(&next, "DUE").as_deref(), Some("20270413"));
    assert_eq!(line(&next, "DTSTART").as_deref(), Some("20270406"));
    assert_eq!(line(&copy, "DUE").as_deref(), Some("20270309"));
    assert_eq!(line(&copy, "DTSTART").as_deref(), Some("20270306"));
}

#[test]
fn yearly_after_done() {
    let body = "DTSTART;VALUE=DATE:20270301\nDUE;VALUE=DATE:20270310\n\
                RRULE:FREQ=YEARLY\nX-TWYDO-REPEAT-FROM:COMPLETION\n";
    let done = Utc.with_ymd_and_hms(2027, 5, 10, 8, 0, 0).unwrap();
    let (next, _) = advance_at(body, done);
    assert_eq!(line(&next, "DUE").as_deref(), Some("20280510"));
    assert_eq!(line(&next, "DTSTART").as_deref(), Some("20280301"));
}

#[test]
fn after_done_uses_the_local_completion_day() {
    let body = "DUE;VALUE=DATE:20270105\nRRULE:FREQ=MONTHLY\nX-TWYDO-REPEAT-FROM:COMPLETION\n";
    // 23:30 UTC on 31 January is 00:30 on 1 February in Warsaw.
    let done = Utc.with_ymd_and_hms(2027, 1, 31, 23, 30, 0).unwrap();
    let (next, _) = advance_at(body, done);
    assert_eq!(line(&next, "DUE").as_deref(), Some("20270301"));
}

#[test]
fn the_effects_and_the_editor_decide_the_end_alike() {
    let ends = |body: &str| {
        matches!(
            edit::close_repeating(&cal_of(body), Closing::Done, now(), warsaw(), "copy-1").unwrap(),
            Repeated::Ended(_)
        )
    };
    let bodies = [
        ("RRULE:FREQ=MONTHLY;BYMONTHDAY=-1;COUNT=1\n", true),
        ("RRULE:FREQ=MONTHLY;BYMONTHDAY=-1;COUNT=2\n", false),
        ("RRULE:FREQ=MONTHLY;BYMONTHDAY=-1;UNTIL=20270215\n", true),
        ("RRULE:FREQ=MONTHLY;BYMONTHDAY=-1;UNTIL=20270228\n", false),
    ];
    for (rule, ended) in bodies {
        let body = format!("DUE;VALUE=DATE:20270131\n{rule}");
        assert_eq!(ends(&body), ended, "{rule}");
        let env = OwnEnv::from_files(&[("work", "t", &ics("t", &body))]);
        let store = env.store();
        let plan = store
            .writer
            .plan(&env.snap(), &complete("t"), now())
            .unwrap();
        assert_eq!(plan.entry.uids.len(), if ended { 1 } else { 2 }, "{rule}");
    }
}

#[test]
fn count_and_until_end_in_place() {
    let body = "DUE;VALUE=DATE:20270131\nRRULE:FREQ=MONTHLY;BYMONTHDAY=-1;COUNT=1\n";
    let Repeated::Ended(done) =
        edit::close_repeating(&cal_of(body), Closing::Done, now(), warsaw(), "copy-1").unwrap()
    else {
        panic!("COUNT=1 ends the series");
    };
    let t = text_of(&done);
    assert_eq!(line(&t, "STATUS").as_deref(), Some("COMPLETED"));
    assert_eq!(line(&t, "DUE").as_deref(), Some("20270131"));
    assert_eq!(
        line(&t, "RRULE").as_deref(),
        Some("FREQ=MONTHLY;BYMONTHDAY=-1;COUNT=1")
    );
    // A series with occurrences left counts down.
    let body = "DUE;VALUE=DATE:20270131\nRRULE:FREQ=MONTHLY;BYMONTHDAY=-1;COUNT=3\n";
    let (live, copy) = advance_at(body, now());
    assert_eq!(
        line(&live, "RRULE").as_deref(),
        Some("FREQ=MONTHLY;BYMONTHDAY=-1;COUNT=2")
    );
    assert_eq!(line(&copy, "RRULE"), None);
}

#[test]
fn complete_one_time_and_reopen() {
    let env = OwnEnv::from_files(&[(
        "work",
        "a",
        &ics(
            "a",
            "DUE;VALUE=DATE:20270310\nX-TWYDO-ORDER:2\nBEGIN:VALARM\nACTION:DISPLAY\nDESCRIPTION:r\nTRIGGER;RELATED=END:-PT10M\nEND:VALARM\n",
        ),
    )]);
    let mut store = env.store();
    let id = store.apply(&env.snap(), &complete("a"), now()).unwrap();
    let entry = Journal::open(store.state_dir())
        .unwrap()
        .get(&id)
        .unwrap()
        .unwrap();
    assert_eq!(entry.kind, "complete");
    assert_eq!(entry.storage, twydo_core::config::StorageFormat::New);
    assert_eq!(
        env.file("work/a.ics"),
        EXPECTED_COMPLETED.replace('\n', "\r\n")
    );
    let id = store.apply(&env.snap(), &reopen("a"), later(5)).unwrap();
    assert_eq!(
        Journal::open(store.state_dir())
            .unwrap()
            .get(&id)
            .unwrap()
            .unwrap()
            .kind,
        "reopen"
    );
    assert_eq!(
        env.file("work/a.ics"),
        EXPECTED_REOPENED.replace('\n', "\r\n")
    );
}

const EXPECTED_COMPLETED: &str = "BEGIN:VCALENDAR\nVERSION:2.0\nPRODID:-//Synthetic//EN\nBEGIN:VTODO\nUID:a\nSUMMARY:a\nSTATUS:COMPLETED\nPERCENT-COMPLETE:100\nCOMPLETED:20270301T100000Z\nDUE;VALUE=DATE:20270310\nX-TWYDO-ORDER:2\nDTSTAMP:20270301T100000Z\nLAST-MODIFIED:20270301T100000Z\nBEGIN:VALARM\nACTION:DISPLAY\nDESCRIPTION:r\nTRIGGER;RELATED=END:-PT10M\nEND:VALARM\nEND:VTODO\nEND:VCALENDAR\n";
const EXPECTED_REOPENED: &str = "BEGIN:VCALENDAR\nVERSION:2.0\nPRODID:-//Synthetic//EN\nBEGIN:VTODO\nUID:a\nSUMMARY:a\nSTATUS:NEEDS-ACTION\nPERCENT-COMPLETE:0\nDUE;VALUE=DATE:20270310\nX-TWYDO-ORDER:2\nDTSTAMP:20270301T100500Z\nLAST-MODIFIED:20270301T100500Z\nBEGIN:VALARM\nACTION:DISPLAY\nDESCRIPTION:r\nTRIGGER;RELATED=END:-PT10M\nEND:VALARM\nEND:VTODO\nEND:VCALENDAR\n";

#[test]
fn close_repeating_copies_and_advances() {
    let body = "DTSTART;VALUE=DATE:20270101\nDUE;VALUE=DATE:20270131\n\
                RRULE:FREQ=MONTHLY;BYMONTHDAY=-1\nX-TWYDO-START-DAY:1\n\
                BEGIN:VALARM\nACTION:DISPLAY\nDESCRIPTION:r\nTRIGGER;RELATED=END:-PT10M\nEND:VALARM\n";
    let env = OwnEnv::from_files(&[("work", "live", &ics("live", body))]);
    let mut store = env.store();
    let id = store.apply(&env.snap(), &complete("live"), now()).unwrap();
    let entry = Journal::open(store.state_dir())
        .unwrap()
        .get(&id)
        .unwrap()
        .unwrap();
    assert_eq!(entry.kind, "complete");
    let [live, copy] = &entry.uids[..] else {
        panic!("{:?}", entry.uids)
    };
    assert_eq!(live, "live");
    let live_text = env.file("work/live.ics");
    assert_eq!(line(&live_text, "DTSTART").as_deref(), Some("20270201"));
    assert_eq!(line(&live_text, "DUE").as_deref(), Some("20270228"));
    assert_eq!(line(&live_text, "COMPLETED"), None);
    assert!(
        live_text.contains("TRIGGER;RELATED=END:-PT10M"),
        "{live_text}"
    );
    let c = env.file(&format!("work/{copy}.ics"));
    assert_eq!(line(&c, "UID").as_deref(), Some(copy.as_str()));
    assert_eq!(line(&c, "X-TWYDO-COPY-OF").as_deref(), Some("live"));
    assert_eq!(line(&c, "STATUS").as_deref(), Some("COMPLETED"));
    assert_eq!(line(&c, "COMPLETED").as_deref(), Some("20270301T100000Z"));
    assert_eq!(line(&c, "DTSTART").as_deref(), Some("20270101"));
    assert_eq!(line(&c, "DUE").as_deref(), Some("20270131"));
    for gone in ["RRULE", "X-TWYDO-REPEAT-FROM", "X-TWYDO-START-DAY"] {
        assert_eq!(line(&c, gone), None, "{gone}");
    }
    assert!(c.contains("TRIGGER;RELATED=END:-PT10M"), "{c}");
    assert_eq!(env.task(copy).copy_of.as_deref(), Some("live"));
}

#[test]
fn reopen_ended_keeps_the_rule() {
    let body = "DUE;VALUE=DATE:20270131\nRRULE:FREQ=MONTHLY;BYMONTHDAY=-1;COUNT=1\n";
    let env = OwnEnv::from_files(&[("work", "t", &ics("t", body))]);
    let mut store = env.store();
    store.apply(&env.snap(), &complete("t"), now()).unwrap();
    assert_eq!(env.task("t").status, twydo_core::model::Status::Completed);
    store.apply(&env.snap(), &reopen("t"), later(1)).unwrap();
    let t = env.file("work/t.ics");
    assert_eq!(line(&t, "STATUS").as_deref(), Some("NEEDS-ACTION"));
    assert_eq!(line(&t, "COMPLETED"), None);
    assert_eq!(line(&t, "PERCENT-COMPLETE").as_deref(), Some("0"));
    assert_eq!(
        line(&t, "RRULE").as_deref(),
        Some("FREQ=MONTHLY;BYMONTHDAY=-1;COUNT=1")
    );
}

#[test]
fn reopening_a_copy_makes_it_ordinary() {
    let env = OwnEnv::new();
    let mut store = env.store();
    assert_eq!(env.task("sub-3").copy_of.as_deref(), Some("sub-1"));
    store.apply(&env.snap(), &reopen("sub-3"), now()).unwrap();
    let t = env.task("sub-3");
    assert_eq!(t.copy_of, None);
    assert_eq!(t.status, twydo_core::model::Status::Open);
    assert_eq!(t.order, Some(3), "its order is kept");
    assert_eq!(t.parent.as_deref(), Some("parent-1"));
}

#[test]
fn completing_a_completed_task_is_refused() {
    let env = OwnEnv::new();
    let store = env.store();
    let why = refusal(
        store
            .writer
            .plan(&env.snap(), &complete("sub-3"), now())
            .map(|_| String::new()),
    );
    assert_eq!(why, "only an open task can be completed");
    let mut done = cal_of("STATUS:COMPLETED\n");
    assert!(edit::close(&mut done, Closing::Done, now()).is_err());
    let mut open = cal_of("");
    assert!(edit::reopen(&mut open, now()).is_err());
}

#[test]
fn an_invalid_remembered_day_is_read_as_the_model_reads_it() {
    for raw in ["0", "45"] {
        let body = format!(
            "DTSTART;VALUE=DATE:20270130\nDUE;VALUE=DATE:20270131\n\
             RRULE:FREQ=MONTHLY;BYMONTHDAY=-1\nX-TWYDO-START-DAY:{raw}\n"
        );
        let env = OwnEnv::from_files(&[("work", "t", &ics("t", &body))]);
        let snap = env.snap();
        let op = complete("t");
        let check = admission::check(&snap, &op, now());
        let plan = env.store().writer.plan(&snap, &op, now());
        assert!(check.is_ok() && plan.is_ok(), "{raw}: {check:?}");
        // Read as no remembered day: the start keeps its own day, 30, clamped to 28 and then
        // corrected before the due, and 30 is remembered from the start's own day.
        let mut store = env.store();
        store.apply(&snap, &op, now()).unwrap();
        let t = env.file("work/t.ics");
        assert_eq!(line(&t, "DUE").as_deref(), Some("20270228"), "{raw}");
        assert_eq!(line(&t, "DTSTART").as_deref(), Some("20270227"), "{raw}");
        assert_eq!(
            line(&t, "X-TWYDO-START-DAY").as_deref(),
            Some("30"),
            "{raw}"
        );
    }
}

#[test]
fn undo_and_redo_of_a_repeating_completion() {
    let body = "DTSTART;VALUE=DATE:20270101\nDUE;VALUE=DATE:20270131\n\
                RRULE:FREQ=MONTHLY;BYMONTHDAY=-1\n";
    let env = OwnEnv::from_files(&[("work", "live", &ics("live", body))]);
    let before = env.file("work/live.ics");
    let mut store = env.store();
    let id = store.apply(&env.snap(), &complete("live"), now()).unwrap();
    let after = env.file("work/live.ics");
    let copy = copy_uid(&store, &id, "live");
    assert_ne!(copy, "live");
    let copy_file = format!("work/{copy}.ics");
    assert!(env.exists(&copy_file));
    store.undo_last(later(1)).unwrap();
    assert!(!env.exists(&copy_file), "the copy is gone");
    assert_eq!(env.file("work/live.ics"), before);
    store.redo_last(later(2)).unwrap();
    assert!(env.exists(&copy_file));
    assert_eq!(env.file("work/live.ics"), after);
}

#[test]
fn undo_of_a_repeating_subtask_completion_guards_its_parent() {
    let sub = "RELATED-TO;RELTYPE=PARENT:p\nX-TWYDO-ORDER:1\nDUE;VALUE=DATE:20270105\n\
               RRULE:FREQ=WEEKLY;BYDAY=TU\n";
    let env = OwnEnv::from_files(&[("work", "p", &ics("p", "")), ("work", "s", &ics("s", sub))]);
    let before = env.file("work/s.ics");
    let mut store = env.store();
    let id = store.apply(&env.snap(), &complete("s"), now()).unwrap();
    let copy = copy_uid(&store, &id, "s");
    let copy_file = format!("work/{copy}.ics");
    assert_eq!(
        line(&env.file(&copy_file), "RELATED-TO").as_deref(),
        Some("p")
    );
    assert_eq!(
        line(&env.file("work/s.ics"), "DUE").as_deref(),
        Some("20270112")
    );
    let copy_before = env.file(&copy_file);
    let after = env.file("work/s.ics");
    store.undo_last(later(1)).unwrap();
    assert!(!env.exists(&copy_file));
    assert_eq!(env.file("work/s.ics"), before);
    // The redo writes the copy again under the guard of the parent head.
    store.redo_last(later(2)).unwrap();
    assert!(env.exists(&copy_file));
    assert_eq!(env.file(&copy_file), copy_before);
    assert_eq!(env.file("work/s.ics"), after);
}

/// A repeating subtask completed through the store: the entry id, the copy's file and the
/// state of every file.
fn completed_subtask() -> (OwnEnv, common::store::Store, String, String) {
    let sub = "RELATED-TO;RELTYPE=PARENT:p\nX-TWYDO-ORDER:1\nDUE;VALUE=DATE:20270105\n\
               RRULE:FREQ=WEEKLY;BYDAY=TU\n";
    let env = OwnEnv::from_files(&[("work", "p", &ics("p", "")), ("work", "s", &ics("s", sub))]);
    let mut store = env.store();
    let id = store.apply(&env.snap(), &complete("s"), now()).unwrap();
    let copy = copy_uid(&store, &id, "s");
    (env, store, id, format!("work/{copy}.ics"))
}

fn every_file(env: &OwnEnv) -> Vec<(String, String)> {
    env.files()
        .into_iter()
        .map(|f| (env.file(&f), f))
        .map(|(t, f)| (f, t))
        .collect()
}

#[test]
fn undo_of_a_completion_is_refused_once_its_copy_changed() {
    let (env, mut store, id, copy_file) = completed_subtask();
    let copy = copy_file
        .trim_start_matches("work/")
        .trim_end_matches(".ics")
        .to_string();
    store
        .apply(&env.snap(), &retitle(&copy, "Renamed copy"), later(1))
        .unwrap();
    let files = every_file(&env);
    let err = store.undo(&id, later(2)).unwrap_err();
    assert!(matches!(err, WriteError::Stale(_)), "{err:?}");
    assert_eq!(every_file(&env), files, "nothing was reverted");
}

#[test]
fn undo_of_a_completion_is_refused_once_a_sibling_arrived() {
    let (env, mut store, id, _) = completed_subtask();
    // A sync brings a new subtask of the parent.
    std::fs::write(
        env.vdir.join("work/late.ics"),
        ics("late", "RELATED-TO;RELTYPE=PARENT:p\nX-TWYDO-ORDER:2\n"),
    )
    .unwrap();
    let files = every_file(&env);
    let r = store.undo(&id, later(2));
    assert_eq!(every_file(&env), files);
    assert!(matches!(r, Err(WriteError::Stale(_))), "{r:?}");
}

#[test]
fn completing_a_parent_whose_subtasks_are_all_completed_is_allowed() {
    let done = "RELATED-TO;RELTYPE=PARENT:p\nSTATUS:COMPLETED\nX-TWYDO-ORDER:1\n";
    let env = OwnEnv::from_files(&[("work", "p", &ics("p", "")), ("work", "s", &ics("s", done))]);
    let snap = env.snap();
    let op = complete("p");
    admission::check(&snap, &op, now()).unwrap();
    env.store().apply(&snap, &op, now()).unwrap();
    assert_eq!(env.task("p").status, twydo_core::model::Status::Completed);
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
fn legacy_metadata_refuses_direct_and_family_writes() {
    let child = ics(
        "c",
        "RELATED-TO;RELTYPE=PARENT:p\nX-2DOAPP-METADATA:@startdate:20270117\n",
    );
    let env = OwnEnv::from_files(&[("work", "p", &ics("p", "")), ("work", "c", &child)]);
    let mut store = env.store();
    let before = every_file(&env);
    for op in [retitle("c", "Changed"), Op::Delete { uid: "p".into() }] {
        assert!(refusal(store.apply(&env.snap(), &op, now())).contains("2Do format"));
        assert_eq!(every_file(&env), before);
    }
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

// ---- COPY-OF is TEXT: written escaped, matched unescaped ----

fn uid_cal(uid: &str, extra: &str) -> twydo_core::ical::Calendar {
    let body = format!(
        "BEGIN:VCALENDAR\nVERSION:2.0\nPRODID:-//t//t//EN\nBEGIN:VTODO\nUID:{uid}\nSUMMARY:x\n\
         {extra}END:VTODO\nEND:VCALENDAR\n"
    );
    twydo_core::ical::parse(body.as_bytes()).unwrap()
}

#[test]
fn a_copy_of_a_uid_with_escapes_reads_back_as_that_uid() {
    for uid in [r"a\,b", r"a\;b", r"a\\b"] {
        let cal = uid_cal(uid, "DUE:20270310T090000\nRRULE:FREQ=DAILY\n");
        match edit::close_repeating(&cal, Closing::Done, now(), warsaw(), "copy-1").unwrap() {
            Repeated::Advanced { copy, .. } => {
                let todo = copy.root.children_named("VTODO").next().unwrap();
                let p = todo.prop("X-TWYDO-COPY-OF").unwrap();
                assert_eq!(
                    twydo_core::ical::value::unescape_text(&p.value).trim(),
                    uid,
                    "{}",
                    p.value
                );
            }
            Repeated::Ended(_) => panic!("ended"),
        }
    }
}

#[test]
fn a_family_move_remaps_a_copy_of_naming_an_escaped_uid() {
    for (old, new) in [(r"a\,b", "n1"), (r"a\;b", r"n\,2")] {
        let esc = twydo_core::ical::value::escape_text(old);
        let cal = uid_cal("copy", &format!("X-TWYDO-COPY-OF:{esc}\n"));
        let map = std::collections::BTreeMap::from([
            ("copy".to_string(), "copy-new".to_string()),
            (old.to_string(), new.to_string()),
        ]);
        let moved = edit::moved(&cal, &map, now()).unwrap();
        let todo = moved.root.children_named("VTODO").next().unwrap();
        let p = todo.prop("X-TWYDO-COPY-OF").unwrap();
        assert_eq!(
            twydo_core::ical::value::unescape_text(&p.value).trim(),
            new,
            "{}",
            p.value
        );
    }
}

#[test]
fn a_member_copy_of_a_uid_with_escapes_reads_back_as_that_uid() {
    let cal = uid_cal(
        r"m\,1",
        "DUE:20270310T090000\nRELATED-TO:parent\nRRULE:FREQ=DAILY\n",
    );
    let step = twydo_core::recur::Step::Days(1);
    let adv = edit::advance_member(
        &cal,
        Closing::Done,
        "copy-m",
        "parent",
        "parent-copy",
        step,
        None,
        warsaw(),
        now(),
    )
    .unwrap();
    let todo = adv.copy.root.children_named("VTODO").next().unwrap();
    let p = todo.prop("X-TWYDO-COPY-OF").unwrap();
    assert_eq!(
        twydo_core::ical::value::unescape_text(&p.value).trim(),
        r"m\,1",
        "{}",
        p.value
    );
}

// ---- a moved occurrence ----

const LAST_DAY: &str = "RRULE:FREQ=MONTHLY;BYMONTHDAY=-1\n";

/// Due 28 December 2026 in place of the series' 31 December.
fn moved_occurrence(rule: &str) -> String {
    format!(
        "DUE;VALUE=DATE:20261228\n{rule}\
         X-TWYDO-SERIES-DUE;VALUE=DATE;X-TWYDO-FOR=20261228:20261231\n"
    )
}

/// The whole line of the series due.
fn series_line(text: &str) -> Option<String> {
    text.lines()
        .find(|l| l.starts_with("X-TWYDO-SERIES-DUE"))
        .map(str::to_string)
}

fn once(uid: &str, due: Due) -> Op {
    Op::Edit {
        uid: uid.into(),
        changes: vec![Change::DueOnce(due)],
    }
}

fn date(y: i32, m: u32, d: u32) -> chrono::NaiveDate {
    chrono::NaiveDate::from_ymd_opt(y, m, d).unwrap()
}

#[test]
fn completing_a_moved_occurrence() {
    let (live, copy) = advance_at(&moved_occurrence(LAST_DAY), now());
    assert_eq!(line(&live, "DUE").as_deref(), Some("20270131"));
    assert_eq!(
        line(&live, "RRULE").as_deref(),
        Some("FREQ=MONTHLY;BYMONTHDAY=-1")
    );
    assert_eq!(series_line(&live), None);
    assert_eq!(line(&copy, "DUE").as_deref(), Some("20261228"));
    assert_eq!(line(&copy, "RRULE"), None);
    assert_eq!(series_line(&copy), None);
}

#[test]
fn a_date_only_series_returns_to_dates() {
    let body = format!("DTSTART;VALUE=DATE:20261201\nDUE;VALUE=DATE:20261231\n{LAST_DAY}");
    let env = OwnEnv::from_files(&[("work", "t", &ics("t", &body))]);
    let mut store = env.store();
    let due = Due::Time(date(2027, 1, 2).and_hms_opt(17, 0, 0).unwrap());
    store.apply(&env.snap(), &once("t", due), now()).unwrap();
    let moved = env.file("work/t.ics");
    assert_eq!(line(&moved, "DTSTART").as_deref(), Some("20261201T000000"));
    store.apply(&env.snap(), &complete("t"), later(1)).unwrap();
    let t = env.file("work/t.ics");
    assert!(t.contains("DTSTART;VALUE=DATE:20270101\r\n"), "{t}");
    assert!(t.contains("DUE;VALUE=DATE:20270131\r\n"), "{t}");
    assert_eq!(series_line(&t), None);
}

#[test]
fn a_moved_last_occurrence_ends_in_place() {
    let body = moved_occurrence("RRULE:FREQ=MONTHLY;BYMONTHDAY=-1;COUNT=1\n");
    let env = OwnEnv::from_files(&[("work", "t", &ics("t", &body))]);
    let before = env.file("work/t.ics");
    let mut store = env.store();
    store.apply(&env.snap(), &complete("t"), now()).unwrap();
    let done = env.file("work/t.ics");
    assert_eq!(line(&done, "STATUS").as_deref(), Some("COMPLETED"));
    assert_eq!(series_line(&done), series_line(&before));
    assert_eq!(env.files().len(), 1);
    store.apply(&env.snap(), &reopen("t"), later(1)).unwrap();
    let t = env.task("t");
    assert_eq!(
        line(&env.file("work/t.ics"), "DUE").as_deref(),
        Some("20261228")
    );
    assert_eq!(
        t.series_anchor(),
        Some(&twydo_core::ical::value::IcalDateTime::Date(date(
            2026, 12, 31
        )))
    );
}

#[test]
fn a_count_drops_by_one() {
    let body = "DUE;VALUE=DATE:20270205\nRRULE:FREQ=MONTHLY;BYMONTHDAY=-1;COUNT=10\n\
                X-TWYDO-SERIES-DUE;VALUE=DATE;X-TWYDO-FOR=20270205:20261231\n";
    let (live, _) = advance_at(body, now());
    assert_eq!(line(&live, "DUE").as_deref(), Some("20270228"));
    assert_eq!(
        line(&live, "RRULE").as_deref(),
        Some("FREQ=MONTHLY;BYMONTHDAY=-1;COUNT=9")
    );
}

#[test]
fn a_utc_series_near_midnight() {
    let body = format!(
        "DUE;VALUE=DATE:20270101\n{LAST_DAY}\
         X-TWYDO-SERIES-DUE;X-TWYDO-FOR=20270101:20261231T233000Z\n"
    );
    let (live, _) = advance_at(&body, now());
    assert_eq!(line(&live, "DUE").as_deref(), Some("20270131T233000Z"));
    // A changed time is compared by its day in the series' zone: 00:30 on 2 January in Warsaw
    // is still 1 January in UTC.
    let body = "DUE:20270102T003000\nRRULE:FREQ=DAILY\n\
                X-TWYDO-SERIES-DUE;X-TWYDO-FOR=20270102T003000:20261231T233000Z\n";
    let (live, _) = advance_at(body, now());
    assert_eq!(line(&live, "DUE").as_deref(), Some("20270102T233000Z"));
}

#[test]
fn reopening_the_copy_is_ordinary() {
    let env = OwnEnv::from_files(&[("work", "t", &ics("t", &moved_occurrence(LAST_DAY)))]);
    let mut store = env.store();
    let id = store.apply(&env.snap(), &complete("t"), now()).unwrap();
    let copy = copy_uid(&store, &id, "t");
    store.apply(&env.snap(), &reopen(&copy), later(1)).unwrap();
    let text = env.file(&format!("work/{copy}.ics"));
    assert_eq!(line(&text, "STATUS").as_deref(), Some("NEEDS-ACTION"));
    assert_eq!(line(&text, "DUE").as_deref(), Some("20261228"));
    assert_eq!(line(&text, "RRULE"), None);
    assert_eq!(series_line(&text), None);
}

#[test]
fn undo_and_redo_restore_the_property() {
    let body = format!("DUE;VALUE=DATE:20261231\n{LAST_DAY}");
    let env = OwnEnv::from_files(&[("work", "t", &ics("t", &body))]);
    let mut store = env.store();
    let ops = [once("t", Due::Date(date(2026, 12, 28))), complete("t")];
    for (n, op) in (0i64..).zip(ops) {
        let before = every_file(&env);
        store.apply(&env.snap(), &op, later(3 * n)).unwrap();
        let after = every_file(&env);
        assert_ne!(before, after, "{op:?}");
        store.undo_last(later(3 * n + 1)).unwrap();
        assert_eq!(every_file(&env), before, "{op:?}");
        store.redo_last(later(3 * n + 2)).unwrap();
        assert_eq!(every_file(&env), after, "{op:?}");
    }
}

#[test]
fn moving_lists_keeps_the_property() {
    let env = OwnEnv::from_files(&[
        ("work", "t", &ics("t", &moved_occurrence(LAST_DAY))),
        ("home", "other", &ics("other", "")),
    ]);
    let before = series_line(&env.file("work/t.ics"));
    let mut store = env.store();
    let op = Op::Move {
        uid: "t".into(),
        to: "home".into(),
    };
    store.apply(&env.snap(), &op, now()).unwrap();
    let moved = env
        .files()
        .into_iter()
        .filter(|f| f != "home/other.ics")
        .map(|f| env.file(&f))
        .collect::<Vec<_>>();
    let [text] = &moved[..] else {
        panic!("{moved:?}")
    };
    assert_ne!(line(text, "UID").as_deref(), Some("t"));
    assert_eq!(series_line(text), before);
}

#[test]
fn a_start_cleared_with_a_one_off_date_goes_first() {
    let body = format!("DTSTART:20261230T090000\nDUE:20261231T170000\n{LAST_DAY}");
    let due = Change::DueOnce(Due::Date(date(2026, 12, 28)));
    for changes in [
        vec![due.clone(), Change::Start(None)],
        vec![Change::Start(None), due.clone()],
    ] {
        let env = OwnEnv::from_files(&[("work", "t", &ics("t", &body))]);
        let mut store = env.store();
        let op = Op::Edit {
            uid: "t".into(),
            changes,
        };
        store.apply(&env.snap(), &op, now()).unwrap();
        let t = env.file("work/t.ics");
        assert_eq!(line(&t, "DTSTART"), None);
        assert!(t.contains("DUE;VALUE=DATE:20261228\r\n"), "{t}");
        assert_eq!(
            series_line(&t).as_deref(),
            Some("X-TWYDO-SERIES-DUE;X-TWYDO-FOR=20261228:20261231T170000")
        );
    }
}
