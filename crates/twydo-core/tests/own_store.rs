//! The write path on the new storage format as a whole (design section 12): the queue, undo
//! and redo, an interrupted family operation, and two desktops writing the same task.
//! Synthetic content, dated 2027.

mod common;

use std::fs;

use chrono::{DateTime, TimeZone, Utc};
use common::own::OwnEnv;
use twydo_core::config::{StorageFormat, SyncConfig};
use twydo_core::conflicts::{ConflictKind, ConflictStore, Side};
use twydo_core::edit::{Change, Due, NewTask, Op, Placement};
use twydo_core::ical;
use twydo_core::model::own::tasks_from_calendar;
use twydo_core::remind::{Plan, Sent, Settings, plan_with};
use twydo_core::store::fsio::VdirLock;
use twydo_core::store::journal::Journal;
use twydo_core::store::{DrainOutcome, Submitted, bind_vdir_state};
use twydo_core::sync::hook::{HookOutcome, conflict_hook_as};
use twydo_core::sync::vdirsyncer::LOCAL_STORAGE;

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

fn line(text: &str, name: &str) -> Option<String> {
    text.lines()
        .find(|l| l.starts_with(&format!("{name}:")) || l.starts_with(&format!("{name};")))
        .map(|l| l.split_once(':').unwrap().1.to_string())
}

fn retitle(uid: &str, to: &str) -> Op {
    Op::Edit {
        uid: uid.into(),
        changes: vec![Change::Summary(to.into())],
    }
}

fn complete(uid: &str) -> Op {
    Op::Complete { uid: uid.into() }
}

fn every_file(env: &OwnEnv) -> Vec<(String, String)> {
    env.files()
        .into_iter()
        .map(|f| (f.clone(), env.file(&f)))
        .collect()
}

// ---- the queue ----

/// Submit `op` while another process holds the vdir lock: it is queued, and nothing is written.
fn queued(env: &OwnEnv, store: &mut common::store::Store, op: &Op) -> Submitted {
    let held = VdirLock::exclusive(&env.state).unwrap();
    let before = every_file(env);
    let submitted = store
        .submit(&env.snap(), op, "edit", "test", now())
        .unwrap();
    drop(held);
    assert!(matches!(submitted, Submitted::Queued(_)), "{submitted:?}");
    assert_eq!(every_file(env), before, "a queued op writes nothing");
    submitted
}

#[test]
fn queued_op_is_replayed() {
    let env = OwnEnv::new();
    let mut store = env.store();
    queued(&env, &mut store, &retitle("sub-1", "Renamed"));
    let drained = store.drain(later(1)).unwrap();
    let [step] = &drained[..] else {
        panic!("{drained:?}")
    };
    assert!(matches!(step.outcome, DrainOutcome::Applied(_)), "{step:?}");
    assert_eq!(
        line(&env.file("work/sub-dated.ics"), "SUMMARY").as_deref(),
        Some("Renamed")
    );
    let entry = Journal::open(&env.state)
        .unwrap()
        .by_queue_id(&step.item.id)
        .unwrap()
        .expect("the entry names its queue item");
    assert_eq!(entry.storage, StorageFormat::New);
    assert!(store.drain(later(2)).unwrap().is_empty(), "nothing left");
}

#[test]
fn queued_op_on_a_now_read_only_task_is_refused() {
    let env = OwnEnv::new();
    let mut store = env.store();
    queued(&env, &mut store, &retitle("sub-1", "Renamed"));
    // Another write changed the target after the op was planned: it now has an RDATE.
    let path = env.vdir.join("work/sub-dated.ics");
    let edited = fs::read_to_string(&path)
        .unwrap()
        .replace("END:VTODO", "RDATE:20270401T100000Z\r\nEND:VTODO");
    fs::write(&path, &edited).unwrap();
    assert!(env.task("sub-1").blocked.is_some());
    let drained = store.drain(later(1)).unwrap();
    let [step] = &drained[..] else {
        panic!("{drained:?}")
    };
    let DrainOutcome::Refused(why) = &step.outcome else {
        panic!("{step:?}")
    };
    assert_eq!(
        why, "recurrence overrides or extra dates are not supported",
        "the section 10 reason"
    );
    assert_eq!(fs::read_to_string(&path).unwrap(), edited, "file unchanged");
    assert!(
        Journal::open(&env.state)
            .unwrap()
            .list()
            .unwrap()
            .is_empty(),
        "no entry was written"
    );
}

// ---- undo and redo ----

#[test]
fn undo_redo_each_op_kind() {
    let env = OwnEnv::from_files(&[
        ("work", "par", &ics("par", "")),
        (
            "work",
            "m1",
            &ics("m1", "RELATED-TO;RELTYPE=PARENT:par\nX-TWYDO-ORDER:1\n"),
        ),
        (
            "work",
            "m2",
            &ics("m2", "RELATED-TO;RELTYPE=PARENT:par\nX-TWYDO-ORDER:2\n"),
        ),
        (
            "work",
            "m3",
            &ics("m3", "RELATED-TO;RELTYPE=PARENT:par\nX-TWYDO-ORDER:3\n"),
        ),
        ("work", "once", &ics("once", "DUE;VALUE=DATE:20270310\n")),
        (
            "work",
            "rep",
            &ics(
                "rep",
                "DUE;VALUE=DATE:20270305\nRRULE:FREQ=MONTHLY;BYMONTHDAY=5\n",
            ),
        ),
        ("work", "leaf", &ics("leaf", "")),
        ("work", "mover", &ics("mover", "")),
        ("work", "q", &ics("q", "")),
        ("home", "h", &ics("h", "")),
    ]);
    let ops: Vec<(&str, Op)> = vec![
        ("create", Op::Create(NewTask::plain("work", "Made"))),
        ("edit", retitle("par", "Renamed")),
        ("complete one-time", complete("once")),
        ("reopen", Op::Reopen { uid: "once".into() }),
        ("complete repeating", complete("rep")),
        ("delete", Op::Delete { uid: "leaf".into() }),
        (
            "move",
            Op::Move {
                uid: "mover".into(),
                to: "home".into(),
            },
        ),
        (
            "reorder",
            Op::Reorder {
                uid: "m3".into(),
                anchor: "m1".into(),
                placement: Placement::Before,
            },
        ),
        (
            "reparent",
            Op::Reparent {
                uid: "q".into(),
                collection: "work".into(),
                parent: Some("par".into()),
            },
        ),
    ];
    let mut store = env.store();
    let mut states = vec![every_file(&env)];
    for (i, (name, op)) in ops.iter().enumerate() {
        store
            .apply(&env.snap(), op, later(i as i64 + 1))
            .unwrap_or_else(|e| panic!("{name}: {e:?}"));
        assert_ne!(&every_file(&env), states.last().unwrap(), "{name} wrote");
        states.push(every_file(&env));
    }
    let n = ops.len();
    for i in (0..n).rev() {
        store
            .undo_last(later(100 + i as i64))
            .unwrap_or_else(|e| panic!("undo {}: {e:?}", ops[i].0));
        assert_eq!(every_file(&env), states[i], "undo of {}", ops[i].0);
    }
    for i in 0..n {
        store
            .redo_last(later(200 + i as i64))
            .unwrap_or_else(|e| panic!("redo {}: {e:?}", ops[i].0));
        assert_eq!(every_file(&env), states[i + 1], "redo of {}", ops[i].0);
    }
}

// ---- an interrupted family operation ----

#[test]
fn interrupted_family_op_rolls_forward() {
    let files = [
        (
            "work",
            "p",
            ics(
                "p",
                "DUE;VALUE=DATE:20270305\nRRULE:FREQ=MONTHLY;BYMONTHDAY=5\n",
            ),
        ),
        (
            "work",
            "s1",
            ics(
                "s1",
                "RELATED-TO;RELTYPE=PARENT:p\nX-TWYDO-ORDER:1\nDUE;VALUE=DATE:20270310\n",
            ),
        ),
        (
            "work",
            "s2",
            ics("s2", "RELATED-TO;RELTYPE=PARENT:p\nX-TWYDO-ORDER:2\n"),
        ),
    ];
    let make = || {
        let list: Vec<(&str, &str, &str)> =
            files.iter().map(|(l, s, t)| (*l, *s, t.as_str())).collect();
        OwnEnv::from_files(&list)
    };
    let start = make();
    let planned = start
        .store()
        .writer
        .plan(&start.snap(), &complete("p"), now())
        .unwrap()
        .entry;
    let n = planned.writes.len();
    assert!(n >= 5, "the parent, two members and their copies: {n}");
    for k in 0..=n {
        let env = make();
        let id = env.crash_during(&planned, k, now());
        let (_store, report) = common::store::Store::open(&env.cfg).unwrap();
        assert_eq!(
            report.resumed,
            std::slice::from_ref(&id),
            "k={k}: {:?}",
            report.stuck
        );
        assert!(report.stuck.is_empty());
        for w in &planned.writes {
            match &w.after {
                Some(text) => assert_eq!(&env.file(&w.path), text, "k={k} {}", w.path),
                None => assert!(!env.exists(&w.path), "k={k} {}", w.path),
            }
        }
        assert_eq!(env.files().len(), 6, "k={k}: one copy of each");
        let entry = Journal::open(&env.state)
            .unwrap()
            .get(&id)
            .unwrap()
            .unwrap();
        assert_eq!(entry.stage, twydo_core::store::journal::Stage::Applied);
    }
}

#[test]
fn journal_names_only_the_files_a_repeating_completion_writes() {
    let env = OwnEnv::from_files(&[
        (
            "work",
            "p",
            &ics(
                "p",
                "DUE;VALUE=DATE:20270305\nRRULE:FREQ=MONTHLY;BYMONTHDAY=5\n",
            ),
        ),
        (
            "work",
            "s1",
            &ics(
                "s1",
                "RELATED-TO;RELTYPE=PARENT:p\nX-TWYDO-ORDER:1\nDUE;VALUE=DATE:20270310\n",
            ),
        ),
        (
            "work",
            "s2",
            &ics(
                "s2",
                "RELATED-TO;RELTYPE=PARENT:p\nX-TWYDO-ORDER:2\nDUE;VALUE=DATE:20270308\nSTATUS:COMPLETED\n\
                 COMPLETED:20270301T090000Z\nRRULE:FREQ=DAILY;COUNT=1\n",
            ),
        ),
    ]);
    let entry = env
        .store()
        .writer
        .plan(&env.snap(), &complete("p"), now())
        .unwrap()
        .entry;
    // s2 is copied but its own file is not rewritten, so its UID is not named.
    assert!(!entry.uids.iter().any(|u| u == "s2"), "{:?}", entry.uids);
    for u in ["p", "s1"] {
        assert!(entry.uids.iter().any(|x| x == u), "{u} in {:?}", entry.uids);
    }
    for u in &entry.uids {
        assert!(
            entry
                .writes
                .iter()
                .any(|w| w.path.ends_with(&format!("/{u}.ics"))),
            "{u} is written"
        );
    }
}

#[test]
fn rrule_with_trailing_space_completes_alone_and_as_parent() {
    let alone = OwnEnv::from_files(&[(
        "work",
        "t",
        &ics(
            "t",
            "DUE;VALUE=DATE:20270305\nRRULE:FREQ=MONTHLY;BYMONTHDAY=5 \n",
        ),
    )]);
    let snap = alone.snap();
    assert!(
        snap.tasks.iter().all(|t| t.blocked.is_none()),
        "{:?}",
        snap.tasks.iter().map(|t| &t.blocked).collect::<Vec<_>>()
    );
    alone.store().apply(&snap, &complete("t"), now()).unwrap();
    assert_eq!(copies_of(&alone, "t").len(), 1);
    assert_eq!(
        line(&alone.file("work/t.ics"), "DUE").as_deref(),
        Some("20270405")
    );

    let parent = OwnEnv::from_files(&[
        (
            "work",
            "p",
            &ics(
                "p",
                "DUE;VALUE=DATE:20270305\nRRULE:FREQ=MONTHLY;BYMONTHDAY=5 \n",
            ),
        ),
        (
            "work",
            "s1",
            &ics(
                "s1",
                "RELATED-TO;RELTYPE=PARENT:p\nX-TWYDO-ORDER:1\nDUE;VALUE=DATE:20270310\n",
            ),
        ),
    ]);
    let snap = parent.snap();
    assert!(snap.tasks.iter().all(|t| t.blocked.is_none()));
    parent.store().apply(&snap, &complete("p"), now()).unwrap();
    assert_eq!(copies_of(&parent, "p").len(), 1);
    assert_eq!(
        line(&parent.file("work/s1.ics"), "DUE").as_deref(),
        Some("20270410")
    );
}

// ---- two desktops ----

/// What one sync of desktop `a` against desktop `b` did to a task that changed on both.
struct Desktops {
    a: OwnEnv,
    b: OwnEnv,
    /// The files both desktops had when they last synced.
    base: Vec<(String, String)>,
}

fn desktops(task_body: &str) -> Desktops {
    let file = ics("t", task_body);
    let make = || {
        let mut env = OwnEnv::from_files(&[("work", "t", &file)]);
        env.cfg.sync = Some(SyncConfig::default());
        env
    };
    let (a, b) = (make(), make());
    let base = every_file(&a);
    Desktops { a, b, base }
}

impl Desktops {
    /// A vdirsyncer round without a server: an item changed on one side only, or new, goes
    /// to the other; one changed on both sides differently goes to the conflict hook with
    /// desktop A as the local side. Returns the hook's outcomes.
    fn sync(&self, at: DateTime<Utc>) -> Vec<HookOutcome> {
        let mut conflicts = Vec::new();
        let mut paths: Vec<String> = self.a.files();
        paths.extend(self.b.files());
        paths.sort();
        paths.dedup();
        for p in paths {
            let (ta, tb) = (
                self.a.exists(&p).then(|| self.a.file(&p)),
                self.b.exists(&p).then(|| self.b.file(&p)),
            );
            if ta == tb {
                continue;
            }
            let base = self.base.iter().find(|(f, _)| *f == p).map(|(_, t)| t);
            let (a_changed, b_changed) = (ta.as_ref() != base, tb.as_ref() != base);
            match (ta, tb) {
                (Some(t), None) => fs::write(self.b.vdir.join(&p), t).unwrap(),
                (None, Some(t)) => fs::write(self.a.vdir.join(&p), t).unwrap(),
                (Some(la), Some(_)) if a_changed && !b_changed => {
                    fs::write(self.b.vdir.join(&p), la).unwrap();
                }
                (Some(_), Some(rb)) if b_changed && !a_changed => {
                    fs::write(self.a.vdir.join(&p), rb).unwrap();
                }
                (Some(la), Some(rb)) => {
                    let dir = self.a.vdir.parent().unwrap().join("hook");
                    fs::create_dir_all(&dir).unwrap();
                    let (local, remote) = (dir.join(LOCAL_STORAGE), dir.join("twydo_remote"));
                    fs::write(&local, la).unwrap();
                    fs::write(&remote, rb).unwrap();
                    conflicts.push(
                        conflict_hook_as(&self.a.cfg, StorageFormat::New, &local, &remote, at)
                            .unwrap(),
                    );
                }
                (None, None) => unreachable!(),
            }
        }
        conflicts
    }
}

/// A timed due in Warsaw with an alert 30 minutes before it.
const TIMED: &str = "DUE;TZID=Europe/Warsaw:20270305T090000\nBEGIN:VALARM\nACTION:DISPLAY\n\
                     DESCRIPTION:x\nTRIGGER;RELATED=END:-PT30M\nEND:VALARM\n";

fn parsed(text: &str) -> Vec<twydo_core::model::Task> {
    let cal = ical::parse(text.as_bytes()).unwrap();
    tasks_from_calendar(&cal, "work", std::path::Path::new("work/t.ics"))
}

/// Alert keys for desktop `a`'s snapshot beside `others`, at a clock past every alert.
fn alert_keys(env: &OwnEnv, others: &[&str], clock: DateTime<Utc>) -> Vec<String> {
    let others: Vec<_> = others.iter().flat_map(|t| parsed(t)).collect();
    let s = Settings {
        tz: chrono_tz::Europe::Warsaw,
        // After every instant tested, so no digest interferes.
        morning: chrono::NaiveTime::from_hms_opt(23, 59, 0).unwrap(),
        catch_up: chrono::Duration::hours(24 * 90),
    };
    let plan: Plan = plan_with(&env.snap(), &others, &Sent::new(), clock, &s);
    let mut keys: Vec<_> = plan.due.into_iter().map(|d| d.key).collect();
    keys.sort();
    keys
}

fn copies_of(env: &OwnEnv, of: &str) -> Vec<String> {
    env.files()
        .into_iter()
        .map(|f| env.file(&f))
        .filter(|t| line(t, "X-TWYDO-COPY-OF").as_deref() == Some(of))
        .collect()
}

#[test]
fn identical_completion_on_two_desktops() {
    let d = desktops(&format!("{TIMED}RRULE:FREQ=MONTHLY;BYMONTHDAY=5\n"));
    // Both complete it in the same minute.
    for env in [&d.a, &d.b] {
        env.store()
            .apply(&env.snap(), &complete("t"), now())
            .unwrap();
    }
    assert_eq!(
        d.a.file("work/t.ics"),
        d.b.file("work/t.ics"),
        "advanced alike"
    );
    assert!(d.sync(later(1)).is_empty(), "the advance needs no conflict");
    for env in [&d.a, &d.b] {
        let t = env.file("work/t.ics");
        assert_eq!(
            line(&t, "DUE").as_deref(),
            Some("20270405T090000"),
            "one advance"
        );
        let copies = copies_of(env, "t");
        assert_eq!(copies.len(), 2, "nothing lost");
        assert_ne!(
            line(&copies[0], "UID"),
            line(&copies[1], "UID"),
            "distinct copies"
        );
        for c in &copies {
            assert_eq!(line(c, "STATUS").as_deref(), Some("COMPLETED"));
            assert_eq!(line(c, "DUE").as_deref(), Some("20270305T090000"));
        }
        assert!(env.snap().tasks.iter().all(|t| t.blocked.is_none()));
    }
    assert_eq!(every_file(&d.a), every_file(&d.b));
    // The planner: one key per instant (the 08:30 alert and the 09:00 due, Warsaw) for the one
    // live task, none for the completed copies.
    let clock = now() + chrono::Duration::days(60);
    let keys = alert_keys(&d.a, &[], clock);
    assert_eq!(
        keys,
        ["t:t@2027-04-05T06:30:00Z", "t:t@2027-04-05T07:00:00Z"]
    );
    assert_eq!(alert_keys(&d.a, &[&d.b.file("work/t.ics")], clock), keys);
}

#[test]
fn two_desktops_stamp_an_occurrence_alike() {
    let amount = |value: &str| format!("X-TWYDO-FIELD;X-NAME=Amount;X-PER=OCCURRENCE:{value}\n");
    let sub = "RELATED-TO;RELTYPE=PARENT:p\nX-TWYDO-ORDER";
    let files = [
        (
            "p",
            format!(
                "DUE;VALUE=DATE:20270305\nRRULE:FREQ=MONTHLY;BYMONTHDAY=5\n{}",
                amount("1")
            ),
        ),
        (
            "dated",
            format!("{sub}:1\nDUE;VALUE=DATE:20270310\n{}", amount("2")),
        ),
        ("undated", format!("{sub}:2\n{}", amount("3"))),
    ]
    .map(|(uid, body)| (uid, ics(uid, &body)));
    let files: Vec<(&str, &str, &str)> = files
        .iter()
        .map(|(uid, text)| ("work", *uid, text.as_str()))
        .collect();
    let make = || {
        let mut env = OwnEnv::from_files(&files);
        env.cfg.sync = Some(SyncConfig::default());
        env
    };
    let (a, b) = (make(), make());
    let base = every_file(&a);
    let d = Desktops { a, b, base };
    for env in [&d.a, &d.b] {
        env.store()
            .apply(&env.snap(), &complete("p"), now())
            .unwrap();
    }
    for uid in ["p", "dated", "undated"] {
        let path = format!("work/{uid}.ics");
        let text = d.a.file(&path);
        assert_eq!(text, d.b.file(&path), "{uid}");
        assert!(line(&text, "X-TWYDO-OCCURRENCE").is_some(), "{uid}");
    }
    assert!(d.sync(later(1)).is_empty(), "the advance needs no conflict");
}

#[test]
fn a_due_moved_on_one_desktop_keeps_the_stamp() {
    let d = desktops("DUE;VALUE=DATE:20270305\nRRULE:FREQ=MONTHLY;BYMONTHDAY=5\n");
    let day = chrono::NaiveDate::from_ymd_opt(2027, 3, 9).unwrap();
    let moved = Op::Edit {
        uid: "t".into(),
        changes: vec![Change::DueOnce(Due::Date(day))],
    };
    d.a.store().apply(&d.a.snap(), &moved, now()).unwrap();
    for env in [&d.a, &d.b] {
        env.store()
            .apply(&env.snap(), &complete("t"), now())
            .unwrap();
    }
    let (mine, theirs) = (d.a.file("work/t.ics"), d.b.file("work/t.ics"));
    assert_eq!(line(&mine, "DUE"), line(&theirs, "DUE"));
    assert!(line(&mine, "X-TWYDO-OCCURRENCE").is_some());
    assert_eq!(
        line(&mine, "X-TWYDO-OCCURRENCE"),
        line(&theirs, "X-TWYDO-OCCURRENCE")
    );
}

#[test]
fn divergent_completion_on_two_desktops() {
    let body = format!("{TIMED}RRULE:FREQ=MONTHLY\nX-TWYDO-REPEAT-FROM:COMPLETION\n");
    let d = desktops(&body);
    d.a.store()
        .apply(&d.a.snap(), &complete("t"), now())
        .unwrap();
    let five_days = now() + chrono::Duration::days(5);
    d.b.store()
        .apply(&d.b.snap(), &complete("t"), five_days)
        .unwrap();
    let (mine, theirs) = (d.a.file("work/t.ics"), d.b.file("work/t.ics"));
    assert_ne!(
        line(&mine, "DUE"),
        line(&theirs, "DUE"),
        "completed on different days"
    );

    let outcomes = d.sync(later(1));
    let [HookOutcome::Recorded(id)] = &outcomes[..] else {
        panic!("{outcomes:?}")
    };
    // Both versions are in the conflict store, tagged with the format.
    let state = bind_vdir_state(&d.a.cfg.state_dir(), &d.a.cfg.vdir).unwrap();
    let store = ConflictStore::open_as(&state, StorageFormat::New).unwrap();
    let held = store.unresolved().unwrap();
    let [c] = &held[..] else { panic!("{held:?}") };
    assert_eq!(&c.id, id);
    assert_eq!(c.uid, "t");
    assert_eq!(c.kind, ConflictKind::BothChanged);
    assert!(c.held && c.vdir_holds == Side::Local);
    assert_eq!(c.storage, StorageFormat::New);
    assert_eq!(c.local.as_deref(), Some(mine.as_str()));
    assert_eq!(c.remote.as_deref(), Some(theirs.as_str()));
    // Each desktop keeps its own version until the user chooses, and the task is readable
    // (the conflict is what marks it).
    assert_eq!(d.a.file("work/t.ics"), mine);
    assert_eq!(d.b.file("work/t.ics"), theirs);
    assert!(
        store
            .unresolved_records()
            .unwrap()
            .iter()
            .any(|r| r.uid == "t")
    );
    // Both completed copies are retained on both desktops.
    for env in [&d.a, &d.b] {
        let copies = copies_of(env, "t");
        assert_eq!(copies.len(), 2, "both copies retained");
        let mut stamps: Vec<_> = copies
            .iter()
            .map(|c| (line(c, "COMPLETED"), line(c, "DUE")))
            .collect();
        assert!(stamps.iter().all(|(c, d)| c.is_some() && d.is_some()));
        assert!(
            copies
                .iter()
                .all(|c| line(c, "STATUS").as_deref() == Some("COMPLETED"))
        );
        stamps.sort();
        stamps.dedup();
        assert_eq!(stamps.len(), 2, "the copies differ: {copies:?}");
        assert_ne!(line(&copies[0], "COMPLETED"), line(&copies[1], "COMPLETED"));
        assert!(env.snap().tasks.iter().all(|t| t.blocked.is_none()));
    }
    // Reminders: each version gives its own 08:30 alert and 09:00 due, at different instants
    // (the keys are all for the live UID, none for the copies).
    let clock = now() + chrono::Duration::days(60);
    assert_eq!(
        alert_keys(&d.a, &[&theirs], clock),
        [
            "t:t@2027-04-01T06:30:00Z",
            "t:t@2027-04-01T07:00:00Z",
            "t:t@2027-04-06T06:30:00Z",
            "t:t@2027-04-06T07:00:00Z",
        ]
    );
    assert_eq!(alert_keys(&d.a, &[], clock).len(), 2, "the snapshot alone");
    // A second sync records nothing new.
    let again = d.sync(later(2));
    assert!(
        matches!(&again[..], [HookOutcome::Unchanged(i)] if i == id),
        "{again:?}"
    );
}

// ---- undo after another device added a sibling ----

fn par_family() -> OwnEnv {
    OwnEnv::from_files(&[
        ("work", "par", &ics("par", "")),
        (
            "work",
            "m1",
            &ics("m1", "RELATED-TO;RELTYPE=PARENT:par\nX-TWYDO-ORDER:1\n"),
        ),
        (
            "work",
            "m2",
            &ics("m2", "RELATED-TO;RELTYPE=PARENT:par\nX-TWYDO-ORDER:2\n"),
        ),
        (
            "work",
            "m3",
            &ics("m3", "RELATED-TO;RELTYPE=PARENT:par\nX-TWYDO-ORDER:3\n"),
        ),
    ])
}

/// Another device adds a subtask to `par`.
fn sibling_arrives(env: &OwnEnv) {
    fs::write(
        env.vdir.join("work/late.ics"),
        ics("late", "RELATED-TO;RELTYPE=PARENT:par\nX-TWYDO-ORDER:9\n"),
    )
    .unwrap();
}

#[test]
fn undo_subtask_edit_reorder_and_plain_completion_after_a_sibling_arrived() {
    let ops = [
        retitle("m2", "Renamed"),
        Op::Reorder {
            uid: "m3".into(),
            anchor: "m1".into(),
            placement: Placement::Before,
        },
        complete("m2"),
    ];
    for op in ops {
        let env = par_family();
        let before = every_file(&env);
        let mut store = env.store();
        store.apply(&env.snap(), &op, later(1)).unwrap();
        sibling_arrives(&env);
        store
            .undo_last(later(2))
            .unwrap_or_else(|e| panic!("{op:?}: {e:?}"));
        fs::remove_file(env.vdir.join("work/late.ics")).unwrap();
        assert_eq!(every_file(&env), before, "{op:?}");
    }
}

#[test]
fn completing_a_parent_is_stale_when_a_sibling_arrives_after_the_snapshot() {
    let env = par_family();
    let mut store = env.store();
    let snap = env.snap();
    sibling_arrives(&env);
    let files = every_file(&env);
    let err = store.apply(&snap, &complete("par"), later(1)).unwrap_err();
    assert!(
        matches!(err, twydo_core::store::WriteError::Stale(_)),
        "{err:?}"
    );
    assert_eq!(every_file(&env), files, "a stale write changes nothing");
}

#[test]
fn undo_subtask_create_after_a_sibling_arrived_is_refused() {
    let env = par_family();
    let mut store = env.store();
    let mut task = NewTask::plain("work", "Made");
    task.parent = Some("par".into());
    store
        .apply(&env.snap(), &Op::Create(task), later(1))
        .unwrap();
    sibling_arrives(&env);
    let files = every_file(&env);
    let err = store.undo_last(later(2)).unwrap_err();
    assert!(
        matches!(err, twydo_core::store::WriteError::Stale(_)),
        "{err:?}"
    );
    assert_eq!(every_file(&env), files, "a refused undo writes nothing");
}

#[test]
fn a_roll_forward_of_a_family_op_still_checks_its_guards() {
    let env = par_family();
    let mut task = NewTask::plain("work", "Made");
    task.parent = Some("par".into());
    let planned = env
        .store()
        .writer
        .plan(&env.snap(), &Op::Create(task), now())
        .unwrap()
        .entry;
    assert!(!planned.families.is_empty() || planned.family.is_some());
    let id = env.crash_during(&planned, 0, now());
    sibling_arrives(&env);
    let (_store, report) = common::store::Store::open(&env.cfg).unwrap();
    assert!(report.resumed.is_empty(), "{:?}", report.resumed);
    assert_eq!(report.stuck.len(), 1);
    assert_eq!(report.stuck[0].0, id);
}

// ---- the clock of a drained completion ----

#[test]
fn drain_after_midnight_keeps_the_planned_completion() {
    let env = OwnEnv::from_files(&[(
        "work",
        "r",
        &ics(
            "r",
            "DUE;VALUE=DATE:20270110\nRRULE:FREQ=DAILY;UNTIL=20270116\n\
             X-TWYDO-REPEAT-FROM:COMPLETION\n",
        ),
    )]);
    // 23:59 on Jan 15 in Warsaw, then 00:01 on Jan 16.
    let submitted_at = Utc.with_ymd_and_hms(2027, 1, 15, 22, 59, 0).unwrap();
    let drained_at = Utc.with_ymd_and_hms(2027, 1, 15, 23, 1, 0).unwrap();
    let mut store = env.store();
    let held = VdirLock::exclusive(&env.state).unwrap();
    let submitted = store
        .submit(
            &env.snap(),
            &complete("r"),
            "complete",
            "test",
            submitted_at,
        )
        .unwrap();
    drop(held);
    assert!(matches!(submitted, Submitted::Queued(_)), "{submitted:?}");
    let drained = store.drain(drained_at).unwrap();
    let [step] = &drained[..] else {
        panic!("{drained:?}")
    };
    assert!(matches!(step.outcome, DrainOutcome::Applied(_)), "{step:?}");
    let text = env.file("work/r.ics");
    assert_eq!(line(&text, "DUE").as_deref(), Some("20270116"), "{text}");
    assert!(text.contains("DUE;VALUE=DATE:20270116"), "{text}");
    assert!(!text.contains("STATUS:COMPLETED"), "still open: {text}");
    assert_eq!(copies_of(&env, "r").len(), 1, "one history copy");
}
