//! Retiring a list and restoring it on the new storage format (design sections 9 and 12).
//! Synthetic content.

mod common;

use std::fs;

use chrono::{DateTime, TimeZone, Utc};
use common::own::OwnEnv;
use twydo_core::config::StorageFormat;
use twydo_core::edit::Op;
use twydo_core::retired;
use twydo_core::store::journal::{Journal, Stage};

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

fn line(text: &str, name: &str) -> Option<String> {
    text.lines()
        .find(|l| l.starts_with(&format!("{name}:")) || l.starts_with(&format!("{name};")))
        .map(|l| l.split_once(':').unwrap().1.to_string())
}

const DONE: &str = "STATUS:COMPLETED\nCOMPLETED:20270102T090000Z\nPERCENT-COMPLETE:100\n";

/// A list "old" with two families, a subtask copy, a top-level copy whose series root is the
/// other family, and a link to a task that is not in the archive; and a list "work".
fn env() -> OwnEnv {
    OwnEnv::from_files(&[
        ("old", "a", &ics("a", "")),
        (
            "old",
            "a1",
            &ics("a1", "RELATED-TO;RELTYPE=PARENT:a\nX-TWYDO-ORDER:1\n"),
        ),
        (
            "old",
            "a1c",
            &ics(
                "a1c",
                &format!("RELATED-TO:a\nX-TWYDO-ORDER:2\n{DONE}X-TWYDO-COPY-OF:a1\n"),
            ),
        ),
        (
            "old",
            "ac",
            &ics("ac", &format!("{DONE}X-TWYDO-COPY-OF:a\n")),
        ),
        (
            "old",
            "b",
            &ics("b", "RELATED-TO;RELTYPE=SIBLING:elsewhere\n"),
        ),
        ("work", "w", &ics("w", "")),
    ])
}

fn retire(env: &OwnEnv) -> retired::Backup {
    let preview = retired::preview(&env.cfg, "old").unwrap();
    retired::forget(&env.cfg, &preview, now()).unwrap()
}

/// The restored resource in "work" whose summary is `was`.
fn restored(env: &OwnEnv, was: &str) -> String {
    let found: Vec<String> = env
        .files()
        .into_iter()
        .filter(|f| f.starts_with("work/"))
        .map(|f| env.file(&f))
        .filter(|t| line(t, "SUMMARY").as_deref() == Some(was))
        .collect();
    assert_eq!(found.len(), 1, "{was}: {found:?}");
    found.into_iter().next().unwrap()
}

fn uid(env: &OwnEnv, was: &str) -> String {
    line(&restored(env, was), "UID").unwrap()
}

#[test]
fn retiring_a_list_on_the_new_format_keeps_its_archive_with_the_tag() {
    let env = env();
    let before = fs::read(env.vdir.join("old/a.ics")).unwrap();
    let backup = retire(&env);
    assert_eq!(backup.storage, StorageFormat::New);
    assert!(backup.retired);
    assert!(!env.vdir.join("old").exists());
    assert_eq!(
        fs::read(
            retired::data_dir(&env.cfg, &backup.id)
                .unwrap()
                .join("old/a.ics")
        )
        .unwrap(),
        before
    );
    // The archive reads back in its own format.
    let archive = retired::snapshot(&env.cfg, &backup.id).unwrap();
    assert_eq!(archive.storage_format(), StorageFormat::New);
    assert_eq!(archive.tasks.len(), 5);
}

#[test]
fn retire_and_restore_relinks_copies() {
    let env = env();
    let backup = retire(&env);
    let mut store = env.store();
    let before = Journal::open(&env.state).unwrap().list().unwrap().len();
    let (id, written) = store
        .recover_list(&env.snap(), &backup.id, "work", now())
        .unwrap();
    assert!(written);
    let journal = Journal::open(&env.state).unwrap();
    assert_eq!(journal.list().unwrap().len(), before + 1, "one entry");
    let entry = journal.get(&id).unwrap().unwrap();
    assert_eq!(entry.kind, "recover");
    assert_eq!(entry.storage, StorageFormat::New);

    let (a, a1, a1c, ac) = (
        uid(&env, "a"),
        uid(&env, "a1"),
        uid(&env, "a1c"),
        uid(&env, "ac"),
    );
    for (was, new) in [("a", &a), ("a1", &a1), ("a1c", &a1c), ("ac", &ac)] {
        assert_ne!(new, was);
    }
    assert_eq!(line(&restored(&env, "a1"), "RELATED-TO"), Some(a.clone()));
    assert_eq!(line(&restored(&env, "a1c"), "RELATED-TO"), Some(a.clone()));
    assert_eq!(line(&restored(&env, "a1c"), "X-TWYDO-COPY-OF"), Some(a1));
    assert_eq!(
        line(&restored(&env, "ac"), "X-TWYDO-COPY-OF"),
        Some(a.clone()),
        "a top-level copy follows the family it is the history of"
    );
    assert!(
        restored(&env, "b").contains("RELATED-TO;RELTYPE=SIBLING:elsewhere\r\n"),
        "a reference outside the archive is kept"
    );
    let snap = env.snap();
    assert_eq!(snap.children(snap.find(&a).unwrap()).len(), 2);
    assert!(snap.tasks.iter().all(|t| t.blocked.is_none()));

    // Retrying changes nothing; undo takes the whole set away again, redo brings it back.
    let (again, written) = store
        .recover_list(&env.snap(), &backup.id, "work", now())
        .unwrap();
    assert_eq!((again, written), (id, false));
    store.undo_last(now()).unwrap();
    assert_eq!(env.files(), ["work/w.ics"]);
    store.redo_last(now()).unwrap();
    assert_eq!(uid(&env, "a"), a);
    assert_eq!(env.files().len(), 6);
}

#[test]
fn restore_retry_after_a_crash_reuses_its_identities() {
    let env = env();
    let backup = retire(&env);
    let mut store = env.store();
    let (id, _) = store
        .recover_list(&env.snap(), &backup.id, "work", now())
        .unwrap();
    let first: Vec<(String, String)> = env
        .files()
        .into_iter()
        .map(|f| (f.clone(), env.file(&f)))
        .collect();
    // The crash: the archive remembers the operation, but nothing it wrote survived.
    for (f, _) in &first {
        if f != "work/w.ics" {
            fs::remove_file(env.vdir.join(f)).unwrap();
        }
    }
    fs::remove_file(env.state.join("journal").join(format!("{id}.json"))).unwrap();
    let (again, written) = store
        .recover_list(&env.snap(), &backup.id, "work", now())
        .unwrap();
    assert_eq!((again, written), (id, true));
    for (f, text) in &first {
        assert_eq!(&env.file(f), text, "{f}");
    }
}

#[test]
fn restore_killed_mid_apply_is_rolled_forward_and_a_retry_writes_nothing() {
    for k in 0..=5 {
        let env = env();
        let backup = retire(&env);
        let mut store = env.store();
        let (id, _) = store
            .recover_list(&env.snap(), &backup.id, "work", now())
            .unwrap();
        let journal = Journal::open(&env.state).unwrap();
        let entry = journal.get(&id).unwrap().unwrap();
        assert_eq!(entry.writes.len(), 5);
        let done: Vec<(String, String)> = env
            .files()
            .into_iter()
            .map(|f| (f.clone(), env.file(&f)))
            .collect();
        // The kill: only the first k writes reached the vdir, and the entry is still Prepared.
        for w in &entry.writes[k..] {
            fs::remove_file(env.vdir.join(&w.path)).unwrap();
        }
        journal.set_stage(&id, Stage::Prepared).unwrap();
        drop(store);

        let (mut store, report) = common::store::Store::open(&env.cfg).unwrap();
        assert_eq!(
            report.resumed,
            std::slice::from_ref(&id),
            "k={k}: {:?}",
            report.stuck
        );
        let now_files: Vec<(String, String)> = env
            .files()
            .into_iter()
            .map(|f| (f.clone(), env.file(&f)))
            .collect();
        assert_eq!(
            now_files, done,
            "k={k}: one copy of each task, as a clean restore"
        );
        assert_eq!(journal.get(&id).unwrap().unwrap().stage, Stage::Applied);
        // The retry finds everything in place.
        let (again, written) = store
            .recover_list(&env.snap(), &backup.id, "work", now())
            .unwrap();
        assert_eq!((again, written), (id, false), "k={k}");
        assert_eq!(env.files().len(), 6, "k={k}");
    }
}

#[test]
fn a_saved_recovery_of_the_other_format_is_refused_before_any_write() {
    let env = env();
    let backup = retire(&env);
    let mut store = env.store();
    let (id, _) = store
        .recover_list(&env.snap(), &backup.id, "work", now())
        .unwrap();
    // Undo the restore, then tag the saved recovery as made by a legacy daemon.
    store.undo_last(now()).unwrap();
    assert_eq!(env.files(), ["work/w.ics"]);
    let mut saved = retired::get(&env.cfg, &backup.id).unwrap();
    let recovery = saved.recovery.as_mut().expect("the recovery is kept");
    assert_eq!(recovery.id, id);
    recovery.storage = StorageFormat::Legacy;
    let manifest = env
        .state
        .join("retired")
        .join(&backup.id)
        .join("backup.json");
    fs::write(&manifest, serde_json::to_vec_pretty(&saved).unwrap()).unwrap();
    let journal_before = Journal::open(&env.state).unwrap().list().unwrap().len();
    let err = store
        .recover_list(&env.snap(), &backup.id, "work", now())
        .unwrap_err()
        .to_string();
    assert!(
        err.contains("saved recovery") && err.contains("legacy"),
        "{err}"
    );
    assert_eq!(env.files(), ["work/w.ics"], "nothing was written");
    assert_eq!(
        Journal::open(&env.state).unwrap().list().unwrap().len(),
        journal_before
    );
}

#[test]
fn restore_is_all_or_nothing() {
    let env = env();
    let backup = retire(&env);
    // An archive made before unreadable resources were refused.
    let data = retired::data_dir(&env.cfg, &backup.id).unwrap();
    fs::write(data.join("old/broken.ics"), "not a calendar").unwrap();
    let mut store = env.store();
    assert!(
        store
            .recover_list(&env.snap(), &backup.id, "work", now())
            .is_err()
    );
    assert_eq!(env.files(), ["work/w.ics"]);
}

#[test]
fn legacy_archive_under_new_is_held() {
    let env = env();
    let backup = retire(&env);
    // The archive was made by a legacy daemon.
    let mut tagged = retired::get(&env.cfg, &backup.id).unwrap();
    tagged.storage = StorageFormat::Legacy;
    let manifest = env
        .state
        .join("retired")
        .join(&backup.id)
        .join("backup.json");
    fs::write(&manifest, serde_json::to_vec_pretty(&tagged).unwrap()).unwrap();
    let mut store = env.store();
    let err = store
        .recover_list(&env.snap(), &backup.id, "work", now())
        .unwrap_err()
        .to_string();
    assert!(err.contains("legacy format"), "{err}");
    assert_eq!(env.files(), ["work/w.ics"]);
    // Nothing new is retired beside an unfinished legacy retirement either.
    let mut open = tagged;
    open.retired = false;
    fs::write(&manifest, serde_json::to_vec_pretty(&open).unwrap()).unwrap();
    fs::create_dir_all(env.vdir.join("other")).unwrap();
    fs::write(env.vdir.join("other/t.ics"), ics("t", "")).unwrap();
    let preview = retired::preview(&env.cfg, "other").unwrap();
    let held = retired::forget(&env.cfg, &preview, now())
        .unwrap_err()
        .to_string();
    assert!(held.contains("legacy"), "{held}");
    assert!(env.vdir.join("other/t.ics").exists());
}

#[test]
fn retire_refused_with_a_read_only_task() {
    let env = OwnEnv::from_files(&[
        ("old", "a", &ics("a", "")),
        ("old", "p", &ics("p", "STATUS:IN-PROCESS\n")),
        ("work", "w", &ics("w", "")),
    ]);
    let preview = retired::preview(&env.cfg, "old").unwrap();
    let before = env.files();
    let err = retired::forget(&env.cfg, &preview, now())
        .unwrap_err()
        .to_string();
    assert!(err.starts_with("\"p\" is read-only: "), "{err}");
    assert!(err.ends_with("; fix or delete it first"), "{err}");
    assert_eq!(env.files(), before);
    assert!(retired::list(&env.cfg).unwrap().is_empty());
}

#[test]
fn retire_allows_a_cancelled_only_subtask_of_a_writable_parent() {
    let env = OwnEnv::from_files(&[
        ("old", "a", &ics("a", "")),
        (
            "old",
            "a1",
            &ics(
                "a1",
                "RELATED-TO;RELTYPE=PARENT:a\nX-TWYDO-ORDER:1\nSTATUS:CANCELLED\n",
            ),
        ),
        ("work", "w", &ics("w", "")),
    ]);
    let backup = retire(&env);
    assert!(backup.retired);
    assert_eq!(env.files(), ["work/w.ics"]);
}

#[test]
fn retire_refused_with_an_unreadable_resource() {
    let env = OwnEnv::from_files(&[
        ("old", "a", &ics("a", "")),
        ("old", "bad", "BEGIN:VCALENDAR\r\nBEGIN:VTODO\r\n"),
        ("work", "w", &ics("w", "")),
    ]);
    let preview = retired::preview(&env.cfg, "old").unwrap();
    let before = env.files();
    let err = retired::forget(&env.cfg, &preview, now())
        .unwrap_err()
        .to_string();
    assert!(err.contains("bad.ics"), "{err}");
    assert!(err.contains("unreadable"), "{err}");
    assert_eq!(env.files(), before);
    assert!(retired::list(&env.cfg).unwrap().is_empty());
}

#[test]
fn retire_refused_with_a_resource_that_has_no_task() {
    let env = OwnEnv::from_files(&[
        ("old", "a", &ics("a", "")),
        (
            "old",
            "event",
            "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Synthetic//EN\r\nBEGIN:VEVENT\r\n\
             UID:e\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n",
        ),
        ("work", "w", &ics("w", "")),
    ]);
    let preview = retired::preview(&env.cfg, "old").unwrap();
    let before = env.files();
    let err = retired::forget(&env.cfg, &preview, now())
        .unwrap_err()
        .to_string();
    assert!(err.contains("event.ics"), "{err}");
    assert_eq!(env.files(), before);
}

/// Undoing what is left of a move would take the task away without bringing it back.
#[test]
fn a_move_out_of_a_deleted_list_is_not_undone() {
    let env = env();
    let mut store = env.store();
    let op = Op::Move {
        uid: "a".into(),
        to: "work".into(),
    };
    store.apply(&env.snap(), &op, now()).unwrap();
    retire(&env);
    let files = env.files();
    let err = store.undo_last(now()).unwrap_err().to_string();
    assert!(err.contains("list") && err.contains("deleted"), "{err}");
    assert_eq!(env.files(), files, "nothing was removed");
}

#[test]
fn an_undone_move_into_a_deleted_list_is_not_redone() {
    let env = env();
    let mut store = env.store();
    let op = Op::Move {
        uid: "w".into(),
        to: "old".into(),
    };
    store.apply(&env.snap(), &op, now()).unwrap();
    store.undo_last(now()).unwrap();
    retire(&env);
    let files = env.files();
    let err = store.redo_last(now()).unwrap_err().to_string();
    assert!(err.contains("list") && err.contains("deleted"), "{err}");
    assert_eq!(env.files(), files, "nothing was removed");
}
