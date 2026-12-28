//! Restoring missing tasks through the daemon: preview, one job, undo, retries and crashes.

mod common;

use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use common::{
    Fixture, Points, TestDaemon, edit_title, empty, redo, submit, todo_ics, undo, wait_event,
};
use serde_json::json;
use twydo_core::backup::overview::Entry;
use twydo_core::backup::restore::Preview;
use twydo_core::backup::store::Reason;
use twydo_core::store::journal::Journal;
use twydo_daemon::client::Client;
use twydo_daemon::protocol::backup::BackupMade;
use twydo_daemon::protocol::events::Event;
use twydo_daemon::protocol::jobs::{JobResult, JobStarted, JobState, JobView};
use twydo_daemon::protocol::methods::{WriteOutcome, WriteResult};

const BOUND: Duration = Duration::from_secs(10);

fn fx() -> Fixture {
    let names: Vec<String> = (0..12).map(|i| format!("u{i}")).collect();
    let tasks: Vec<_> = names
        .iter()
        .map(|n| ("c1", n.as_str(), n.as_str(), None))
        .collect();
    Fixture::new(&tasks)
}

fn files(fx: &Fixture) -> BTreeMap<String, Vec<u8>> {
    let dir = fs::read_dir(fx.vdir().join("c1")).unwrap();
    dir.map(|e| e.unwrap().path())
        .map(|p| {
            (
                p.file_name().unwrap().to_string_lossy().into_owned(),
                fs::read(&p).unwrap(),
            )
        })
        .collect()
}

fn client(td: &TestDaemon) -> Client {
    let c = td.client();
    let _: serde_json::Value = c.call("events.subscribe", empty()).unwrap();
    c
}

fn make(c: &Client) -> String {
    let m: BackupMade = c.call("backup.create", empty()).unwrap();
    m.entry.id
}

fn preview(c: &Client, id: &str) -> Preview {
    c.call(
        "backup.preview",
        json!({"id": id, "selection": {"all": true}}),
    )
    .unwrap()
}

fn params(rid: &str, p: &Preview) -> serde_json::Value {
    json!({"request_id": rid, "id": p.backup, "selection": {"all": true}, "digest": p.digest})
}

fn finished(c: &Client, job: &str) -> JobState {
    let is_it = |e: &Event| matches!(e, Event::JobFinished { job_id, .. } if job_id == job);
    match wait_event(c, BOUND, is_it) {
        Event::JobFinished { state, .. } => state,
        other => panic!("{other:?}"),
    }
}

fn restore(c: &Client, p: &Preview) -> JobState {
    let j: JobStarted = c
        .call("backup.restore", params(&c.next_request_id(), p))
        .unwrap();
    finished(c, &j.job_id)
}

fn restored(s: JobState) -> (String, usize) {
    match s {
        JobState::Finished {
            result: JobResult::Restored { op_id, tasks, .. },
        } => (op_id, tasks),
        other => panic!("{other:?}"),
    }
}

fn failure(s: JobState) -> String {
    match s {
        JobState::Failed { message, .. } => message,
        other => panic!("{other:?}"),
    }
}

fn lose(fx: &Fixture, n: usize) {
    for i in 0..n {
        fx.remove(&format!("c1/u{i}.ics"));
    }
}

fn reasons(c: &Client) -> Vec<Reason> {
    let l: Vec<Entry> = c.call("backup.list", empty()).unwrap();
    l.into_iter().filter_map(|e| e.reason).collect()
}

#[test]
fn a_restore_backs_up_first_brings_everything_back_and_can_be_undone() {
    let fx = fx();
    let before = files(&fx);
    let td = TestDaemon::start(&fx);
    let c = client(&td);
    let id = make(&c);
    lose(&fx, 9);
    let lost = files(&fx);
    let p = preview(&c, "latest");
    assert_eq!(
        (&p.backup, p.items.iter().filter(|i| i.restore).count()),
        (&id, 9)
    );
    assert_eq!(files(&fx), lost, "a preview writes nothing");
    let (op, n) = restored(restore(&c, &p));
    assert_eq!(n, 9);
    assert_eq!(files(&fx), before);
    assert_eq!(reasons(&c), [Reason::BeforeRestore, Reason::Manual]);
    let snap: serde_json::Value = c.call("snapshot.get", empty()).unwrap();
    assert_eq!(snap["tasks"].as_array().unwrap().len(), 12);
    // Another program's session undoes it, by its id.
    let other = td.client();
    let _: serde_json::Value = other
        .call(
            "journal.revert",
            json!({"op_id": op, "session": other.session().unwrap(), "request_id": other.next_request_id()}),
        )
        .unwrap();
    assert_eq!(files(&fx), lost);
}

#[test]
fn a_change_since_the_preview_stops_the_restore() {
    let fx = fx();
    let td = TestDaemon::start(&fx);
    let c = client(&td);
    let id = make(&c);
    lose(&fx, 3);
    let p = preview(&c, &id);
    fx.write("c1/u0.ics", &todo_ics("other", "Other", None));
    let lost = files(&fx);
    assert!(failure(restore(&c, &p)).contains("changed since the preview"));
    assert_eq!(files(&fx), lost);
    assert_eq!(reasons(&c), [Reason::Manual], "not even a backup");
}

#[test]
fn a_change_during_the_safety_backup_stops_the_restore() {
    let fx = fx();
    let vdir = fx.vdir();
    let td = TestDaemon::start_with(&fx, move |o| {
        o.test_point = Some(Arc::new(move |p: &str| {
            if p == "restore:saved" {
                fs::write(vdir.join("c1/u0.ics"), todo_ics("other", "Other", None)).unwrap();
            }
        }));
    });
    let c = client(&td);
    let id = make(&c);
    lose(&fx, 3);
    let p = preview(&c, &id);
    assert!(failure(restore(&c, &p)).contains("changed since the preview"));
    assert!(!fx.vdir().join("c1/u1.ics").exists());
}

#[test]
fn the_same_request_restores_once_and_a_new_one_finds_nothing_to_do() {
    let fx = fx();
    let td = TestDaemon::start(&fx);
    let c = client(&td);
    let id = make(&c);
    lose(&fx, 3);
    let p = preview(&c, &id);
    let send = |c: &Client| -> JobStarted { c.call("backup.restore", params("same", &p)).unwrap() };
    let first = send(&c).job_id;
    let (op, _) = restored(finished(&c, &first));
    // The connection was lost and the client asks again.
    let c = client(&td);
    assert_eq!(send(&c).job_id, first);
    let v: JobView = c.call("job.get", json!({"job_id": first})).unwrap();
    assert_eq!(restored(v.state).0, op);
    assert_eq!(Journal::open(&fx.state()).unwrap().list().unwrap().len(), 1);
    let p = preview(&c, &id);
    assert!(p.items.iter().all(|i| !i.restore));
    assert!(failure(restore(&c, &p)).contains("nothing to restore"));
}

/// A daemon whose restores stop at `point` until the second flag is cleared; the first tells
/// that one is there.
fn held_at(fx: &Fixture, point: &'static str) -> (TestDaemon, Arc<AtomicBool>, Arc<AtomicBool>) {
    let (at, hold) = (
        Arc::new(AtomicBool::new(false)),
        Arc::new(AtomicBool::new(true)),
    );
    let (reached, gate) = (Arc::clone(&at), Arc::clone(&hold));
    let td = TestDaemon::start_with(fx, move |o| {
        o.test_point = Some(Arc::new(move |p: &str| {
            if p == point {
                reached.store(true, Ordering::SeqCst);
                while gate.load(Ordering::SeqCst) {
                    std::thread::sleep(Duration::from_millis(5));
                }
            }
        }));
    });
    (td, at, hold)
}

fn until(what: &str, f: impl Fn() -> bool) {
    let end = Instant::now() + BOUND;
    while !f() {
        assert!(Instant::now() < end, "{what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn a_backup_asked_for_during_a_restore_does_not_hold_it_up() {
    let fx = fx();
    let (td, at, hold) = held_at(&fx, "restore:read");
    let c = client(&td);
    let id = make(&c);
    lose(&fx, 3);
    let p = preview(&c, &id);
    let j: JobStarted = c.call("backup.restore", params("r", &p)).unwrap();
    until("the restore", || at.load(Ordering::SeqCst));
    let e = td
        .client()
        .call::<_, BackupMade>("backup.create", empty())
        .unwrap_err();
    assert!(e.to_string().contains("restore is running"), "{e}");
    hold.store(false, Ordering::SeqCst);
    assert_eq!(restored(finished(&c, &j.job_id)).1, 3);
}

#[test]
fn an_edit_during_a_restore_is_queued_and_applied_after_it() {
    let fx = fx();
    let (td, at, hold) = held_at(&fx, "restore:saved");
    let c = client(&td);
    let id = make(&c);
    lose(&fx, 3);
    let p = preview(&c, &id);
    let j: JobStarted = c.call("backup.restore", params("r", &p)).unwrap();
    until("the restore", || at.load(Ordering::SeqCst));
    let other = td.client();
    assert_eq!(
        submit(&other, edit_title("u5", "Edited")).unwrap().outcome,
        WriteOutcome::Queued
    );
    hold.store(false, Ordering::SeqCst);
    assert_eq!(restored(finished(&c, &j.job_id)).1, 3);
    until("the edit", || fx.read("c1/u5.ics").contains("Edited"));
}

#[test]
fn undo_takes_back_the_restore_first_and_then_the_edit_before_it() {
    let fx = fx();
    let td = TestDaemon::start(&fx);
    let c = client(&td);
    let id = make(&c);
    submit(&c, edit_title("u5", "Edited")).unwrap();
    lose(&fx, 3);
    let lost = files(&fx);
    let p = preview(&c, &id);
    restored(restore(&c, &p));
    let back = files(&fx);
    let r = undo(&c).unwrap();
    assert_eq!(r.message, "undone: restored 3 tasks");
    assert_eq!(files(&fx), lost);
    redo(&c).unwrap();
    assert_eq!(files(&fx), back);
    undo(&c).unwrap();
    undo(&c).unwrap();
    assert!(fx.read("c1/u5.ics").contains("SUMMARY:u5"));
}

#[test]
fn an_edit_of_the_same_session_during_a_restore_is_undone_after_it() {
    let fx = fx();
    let (td, at, hold) = held_at(&fx, "restore:saved");
    let c = client(&td);
    let id = make(&c);
    lose(&fx, 3);
    let p = preview(&c, &id);
    let j: JobStarted = c.call("backup.restore", params("r", &p)).unwrap();
    until("the restore", || at.load(Ordering::SeqCst));
    // The session is free while the job runs.
    let queued = submit(&c, edit_title("u5", "Edited")).unwrap();
    assert_eq!(queued.outcome, WriteOutcome::Queued);
    hold.store(false, Ordering::SeqCst);
    restored(finished(&c, &j.job_id));
    until("the edit", || fx.read("c1/u5.ics").contains("Edited"));
    assert_eq!(undo(&c).unwrap().message, "undone: restored 3 tasks");
    assert!(fx.read("c1/u5.ics").contains("Edited"));
}

#[test]
fn a_restore_undone_by_name_is_no_step_of_the_session_any_more() {
    let fx = fx();
    let td = TestDaemon::start(&fx);
    let c = client(&td);
    let id = make(&c);
    submit(&c, edit_title("u5", "Edited")).unwrap();
    lose(&fx, 3);
    let lost = files(&fx);
    let (op, _) = restored(restore(&c, &preview(&c, &id)));
    let by_name =
        json!({"session": c.session().unwrap(), "request_id": c.next_request_id(), "op_id": op});
    let _: serde_json::Value = c.call("journal.revert", by_name).unwrap();
    assert_eq!(files(&fx), lost);
    undo(&c).unwrap();
    assert!(fx.read("c1/u5.ics").contains("SUMMARY:u5"));
}

/// Starts a restore of the changed task `uid` that stops at `restore:saved` and holds the lane.
fn long_job(c: &Client, points: &Points, id: &str, uid: &str) -> String {
    points.arm("restore:saved");
    let sel = json!({"tasks": [uid], "changed": true});
    let p: Preview = c
        .call("backup.preview", json!({"id": id, "selection": sel}))
        .unwrap();
    let mut params = params(&c.next_request_id(), &p);
    params["selection"] = sel;
    let j: JobStarted = c.call("backup.restore", params).unwrap();
    points.wait("restore:saved");
    j.job_id
}

fn revert(c: &Client, op: &str) -> WriteResult {
    let p =
        json!({"session": c.session().unwrap(), "request_id": c.next_request_id(), "op_id": op});
    c.call("journal.revert", p).unwrap()
}

fn op_state(c: &Client, op: &str) -> String {
    let s: serde_json::Value = c.call("op.get", json!({"op_id": op})).unwrap();
    s.to_string()
}

#[test]
fn a_refused_undo_by_name_leaves_the_restore_the_next_to_undo() {
    let fx = fx();
    let points = Arc::<Points>::default();
    let td = TestDaemon::start_with(&fx, |o| o.test_point = Some(points.hook()));
    let (c, c2) = (client(&td), client(&td));
    let id = make(&c);
    submit(&c, edit_title("u5", "Edited")).unwrap();
    fx.write("c1/u8.ics", &todo_ics("u8", "Outside", None));
    lose(&fx, 3);
    let (op, _) = restored(restore(&c, &preview(&c, &id)));
    // An edit after it that is refused: undo passes that by, but not the restore.
    let job = long_job(&c2, &points, &id, "u5");
    let edit = submit(&c, edit_title("u6", "Refused")).unwrap();
    fx.write("c1/u6.ics", &todo_ics("u6", "Outside", None));
    points.release("restore:saved");
    finished(&c2, &job);
    until("the refusal", || {
        op_state(&c, &edit.op_id).contains("refused")
    });
    let job = long_job(&c2, &points, &id, "u8");
    let r = revert(&c, &op);
    assert_eq!(r.outcome, WriteOutcome::Queued);
    let e = undo(&c).unwrap_err().to_string();
    assert!(e.contains("being undone already"), "{e}");
    // A restored file changes, so the revert is refused.
    let was = fx.read("c1/u0.ics");
    fx.write("c1/u0.ics", &was.replace("SUMMARY:u0", "SUMMARY:u0 again"));
    points.release("restore:saved");
    finished(&c2, &job);
    until("the refusal", || op_state(&c, &r.op_id).contains("refused"));
    fx.write("c1/u0.ics", &was);
    assert_eq!(undo(&c).unwrap().message, "undone: restored 3 tasks");
}

#[test]
fn a_queued_undo_that_is_applied_while_it_is_looked_up_is_not_called_cancelled() {
    let fx = fx();
    let points = Arc::<Points>::default();
    let td = TestDaemon::start_with(&fx, |o| o.test_point = Some(points.hook()));
    let (c, c2) = (client(&td), client(&td));
    let id = make(&c);
    fx.write("c1/u8.ics", &todo_ics("u8", "Outside", None));
    lose(&fx, 3);
    let (op, _) = restored(restore(&c, &preview(&c, &id)));
    let job = long_job(&c2, &points, &id, "u8");
    let r = revert(&c, &op);
    points.arm("op:journal-read");
    let state = std::thread::scope(|s| {
        let (c3, item) = (client(&td), r.op_id.clone());
        let asked = s.spawn(move || op_state(&c3, &item));
        points.wait("op:journal-read");
        points.release("restore:saved");
        finished(&c2, &job);
        until("the undo", || !fx.vdir().join("c1/u0.ics").exists());
        // The item goes right after its entry is written.
        let queue = fx.state().join("queue");
        until("the drain", || {
            fs::read_dir(&queue).is_ok_and(|d| {
                d.flatten()
                    .all(|e| !e.file_name().to_string_lossy().contains(&r.op_id))
            })
        });
        points.release("op:journal-read");
        asked.join().unwrap()
    });
    assert!(state.contains("applied"), "{state}");
    let e = undo(&c).unwrap_err().to_string();
    assert!(e.contains("nothing to undo"), "{e}");
}

#[test]
fn without_a_safety_backup_nothing_is_restored() {
    let fx = fx();
    let td = TestDaemon::start_with(&fx, |o| o.backup_wait = Duration::from_millis(50));
    let c = client(&td);
    let id = make(&c);
    lose(&fx, 3);
    let p = preview(&c, &id);
    let store = fx
        .config()
        .state_dir()
        .join("backups")
        .join(fx.state().file_name().unwrap());
    let lock = fs::File::open(store.join(".lock")).unwrap();
    // Shared: the backup can still be read, but none can be written.
    lock.lock_shared().unwrap();
    assert!(failure(restore(&c, &p)).contains("nothing was restored"));
    assert!(!fx.vdir().join("c1/u0.ics").exists());
    // The daemon is not stuck.
    assert_eq!(
        submit(&c, edit_title("u5", "Edited")).unwrap().outcome,
        WriteOutcome::Applied
    );
    lock.unlock().unwrap();
}

#[test]
fn a_restore_of_hundreds_of_tasks_is_one_operation() {
    let names: Vec<String> = (0..600).map(|i| format!("u{i}")).collect();
    let tasks: Vec<_> = names
        .iter()
        .map(|n| ("c1", n.as_str(), n.as_str(), None))
        .collect();
    let fx = Fixture::new(&tasks);
    let before = files(&fx);
    let td = TestDaemon::start(&fx);
    let c = client(&td);
    let id = make(&c);
    let begun = Instant::now();
    submit(&c, edit_title("u5", "Earlier")).unwrap();
    println!("a save before takes {:?}", begun.elapsed());
    fx.write("c1/u5.ics", std::str::from_utf8(&before["u5.ics"]).unwrap());
    lose(&fx, 500);
    let p = preview(&c, &id);
    let begun = Instant::now();
    assert_eq!(restored(restore(&c, &p)).1, 500);
    println!("restored 500 of 600 in {:?}", begun.elapsed());
    assert_eq!(files(&fx), before);
    let begun = Instant::now();
    submit(&c, edit_title("u5", "Edited")).unwrap();
    println!("a save afterwards takes {:?}", begun.elapsed());
    let begun = Instant::now();
    submit(&c, edit_title("u5", "Again")).unwrap();
    println!("the next one takes {:?}", begun.elapsed());
}

/// Sets the job's record back to running and its operation back to prepared, with one of its
/// files not written yet: what a crash in the middle of the restore leaves.
fn cut_off(fx: &Fixture, job: &str, op: Option<&str>) {
    let edit = |path: std::path::PathBuf, f: &dyn Fn(&mut serde_json::Value)| {
        let mut v = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        f(&mut v);
        fs::write(&path, v.to_string()).unwrap();
    };
    edit(fx.state().join(format!("daemon/jobs/{job}.json")), &|v| {
        let v = if v.get("view").is_some() {
            &mut v["view"]
        } else {
            v
        };
        v["state"] = json!({"state": "running"});
        v.as_object_mut().unwrap().remove("ended");
    });
    if let Some(op) = op {
        edit(fx.state().join(format!("journal/{op}.json")), &|v| {
            assert_eq!(v["stage"], "applied");
            v["stage"] = json!("prepared");
        });
        fx.remove("c1/u1.ics");
    }
}

#[test]
fn a_restore_cut_off_in_the_middle_is_finished_at_the_next_start() {
    let fx = fx();
    let before = files(&fx);
    let (p, job, op) = {
        let td = TestDaemon::start(&fx);
        let c = client(&td);
        let id = make(&c);
        lose(&fx, 3);
        let p = preview(&c, &id);
        let j: JobStarted = c.call("backup.restore", params("r", &p)).unwrap();
        let op = restored(finished(&c, &j.job_id)).0;
        (p, j.job_id, op)
    };
    cut_off(&fx, &job, Some(&op));
    let td = TestDaemon::start(&fx);
    let c = client(&td);
    let j: JobStarted = c.call("backup.restore", params("r", &p)).unwrap();
    assert_eq!(j.job_id, job);
    let v: JobView = c.call("job.get", json!({"job_id": job})).unwrap();
    assert_eq!(restored(v.state), (op, 3));
    assert_eq!(files(&fx), before);
}

#[test]
fn a_restore_cut_off_before_it_wrote_anything_says_so() {
    let fx = fx();
    let job = {
        let td = TestDaemon::start(&fx);
        let c = client(&td);
        let id = make(&c);
        let p = preview(&c, &id);
        let j: JobStarted = c.call("backup.restore", params("r", &p)).unwrap();
        failure(finished(&c, &j.job_id));
        j.job_id
    };
    cut_off(&fx, &job, None);
    let td = TestDaemon::start(&fx);
    let v: JobView = td.client().call("job.get", json!({"job_id": job})).unwrap();
    assert_eq!(v.state, JobState::Interrupted);
}

#[test]
fn a_backup_folder_that_does_not_answer_ends_the_restore_and_not_the_daemon() {
    let fx = fx();
    let td = TestDaemon::start_with(&fx, |o| o.backup_wait = Duration::from_millis(50));
    let c = client(&td);
    let id = make(&c);
    lose(&fx, 3);
    let p = preview(&c, &id);
    let store = fx
        .config()
        .state_dir()
        .join("backups")
        .join(fx.state().file_name().unwrap());
    let lock = fs::File::open(store.join(".lock")).unwrap();
    lock.lock().unwrap();
    assert!(failure(restore(&c, &p)).contains("does not answer"));
    let again = json!({"id": id, "selection": {"all": true}});
    assert!(c.call::<_, Preview>("backup.preview", again).is_err());
    let edit = submit(&c, edit_title("u5", "Edited")).unwrap();
    assert_eq!(edit.outcome, WriteOutcome::Applied);
    let t = Instant::now();
    drop(td);
    assert!(t.elapsed() < BOUND);
    lock.unlock().unwrap();
}

#[test]
fn a_restore_the_disk_stopped_says_that_it_goes_on_and_how_to_take_it_back() {
    let fx = fx();
    let before = files(&fx);
    let td = TestDaemon::start(&fx);
    let c = client(&td);
    let id = make(&c);
    lose(&fx, 3);
    let p = preview(&c, &id);
    // Writing the second file fails.
    let in_the_way = fx.vdir().join("c1/.u1.ics.tdo-tmp");
    fs::create_dir(&in_the_way).unwrap();
    let why = failure(restore(&c, &p));
    assert!(
        why.contains("not finished") && why.contains("tdo op undo "),
        "{why}"
    );
    fs::remove_dir(&in_the_way).unwrap();
    // Any later write finishes it first.
    submit(&c, edit_title("u5", "Edited")).unwrap();
    let now = files(&fx);
    assert_eq!(now["u1.ics"], before["u1.ics"]);
    let op = why.split("tdo op undo ").nth(1).unwrap();
    let op = op.split_whitespace().next().unwrap();
    let e = Journal::open(&fx.state())
        .unwrap()
        .get(op)
        .unwrap()
        .unwrap();
    assert_eq!(e.writes.len(), 3);
}

// ---------------------------------------------------------------------------------------------
// Another backup folder, and another list
// ---------------------------------------------------------------------------------------------

/// The backup folder of a fixture's daemon.
fn own_store(fx: &Fixture) -> PathBuf {
    let base = fx.config().state_dir().join("backups");
    base.join(fx.state().file_name().unwrap())
}

fn copy_tree(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for e in fs::read_dir(from).unwrap() {
        let p = e.unwrap().path();
        let dest = to.join(p.file_name().unwrap());
        if p.is_dir() {
            copy_tree(&p, &dest);
        } else {
            fs::copy(&p, dest).unwrap();
        }
    }
}

/// Every file and folder below `dir` with its bytes.
fn tree(dir: &Path) -> BTreeMap<PathBuf, Option<Vec<u8>>> {
    let mut out = BTreeMap::new();
    let mut todo = vec![dir.to_path_buf()];
    while let Some(d) = todo.pop() {
        for e in fs::read_dir(d).unwrap() {
            let p = e.unwrap().path();
            let bytes = (!p.is_dir()).then(|| fs::read(&p).unwrap());
            if p.is_dir() {
                todo.push(p.clone());
            }
            out.insert(p, bytes);
        }
    }
    out
}

/// The backup folder of another machine with all tasks of [`fx`], and the id of its backup.
fn another_machine(at: &Path) -> (PathBuf, String) {
    let theirs = fx();
    let td = TestDaemon::start(&theirs);
    let id = make(&td.client());
    drop(td);
    copy_tree(&own_store(&theirs), at);
    // As on a disk of its own: without the lock file.
    let _ = fs::remove_file(at.join(".lock"));
    (at.canonicalize().unwrap(), id)
}

fn ask_for(id: &str, from: Option<&Path>, sel: serde_json::Value) -> serde_json::Value {
    json!({"id": id, "from": from, "selection": sel})
}

fn preview_of(c: &Client, params: &serde_json::Value) -> Result<Preview, String> {
    c.call("backup.preview", params.clone())
        .map_err(|e| e.to_string())
}

fn start_restore(c: &Client, params: &serde_json::Value, p: &Preview) -> JobState {
    let mut v = params.clone();
    v["request_id"] = json!(c.next_request_id());
    v["id"] = json!(p.backup);
    v["digest"] = json!(p.digest);
    let j: JobStarted = c.call("backup.restore", v).unwrap();
    finished(c, &j.job_id)
}

/// A new account: no tasks, one empty list and no backup yet.
fn new_account() -> (Fixture, tempfile::TempDir, PathBuf, String) {
    let fx = Fixture::new(&[]);
    fs::create_dir_all(fx.vdir().join("new")).unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let (theirs, id) = another_machine(&tmp.path().join("theirs"));
    (fx, tmp, theirs, id)
}

#[test]
fn a_new_account_gets_its_tasks_from_the_folder_of_another_machine() {
    let (fx, _tmp, theirs, id) = new_account();
    let before = tree(&theirs);
    let td = TestDaemon::start(&fx);
    let c = client(&td);
    let what = ask_for("latest", Some(&theirs), json!({"list": "c1", "to": "new"}));
    let p = preview_of(&c, &what).unwrap();
    assert_eq!(p.backup, id);
    let folder = p.store.as_ref().unwrap();
    assert_eq!((&folder.path, folder.own), (&theirs, false));
    let asked = p.asked.as_ref().unwrap();
    assert_eq!(asked.to.as_deref(), Some("new"));
    assert_eq!(asked.from.as_ref(), Some(&theirs));
    assert!(!own_store(&fx).exists(), "a preview makes no store");
    assert!(reasons(&c).is_empty());

    let (_, n) = restored(start_restore(&c, &what, &p));
    assert_eq!(n, 12);
    assert_eq!(fs::read_dir(fx.vdir().join("new")).unwrap().count(), 12);
    // The backup made first is this machine's own.
    assert_eq!(reasons(&c), [Reason::BeforeRestore]);
    assert!(own_store(&fx).is_dir());
    assert_eq!(tree(&theirs), before);
    let again = preview_of(&c, &what).unwrap();
    assert!(again.items.iter().all(|i| !i.restore));
}

#[test]
fn a_plain_preview_repeats_that_nothing_special_was_asked_for() {
    let fx = fx();
    let td = TestDaemon::start(&fx);
    let c = client(&td);
    let id = make(&c);
    let p = preview(&c, &id);
    assert_eq!(p.asked, Some(Default::default()));
    assert_eq!((p.store, p.to), (None, None));
}

#[test]
fn a_link_to_the_own_folder_is_an_ordinary_restore() {
    let fx = fx();
    let before = files(&fx);
    let tmp = tempfile::tempdir().unwrap();
    let link = tmp.path().join("link");
    let td = TestDaemon::start(&fx);
    let c = client(&td);
    let id = make(&c);
    symlink(own_store(&fx), &link).unwrap();
    lose(&fx, 3);
    let what = ask_for(&id, Some(&link), json!({"all": true}));
    let p = preview_of(&c, &what).unwrap();
    let folder = p.store.as_ref().unwrap();
    assert!(folder.own);
    assert_eq!(folder.path, own_store(&fx).canonicalize().unwrap());
    assert_eq!(p.asked.as_ref().unwrap().from.as_ref(), Some(&link));
    assert_eq!(restored(start_restore(&c, &what, &p)).1, 3);
    assert_eq!(files(&fx), before);
    assert_eq!(reasons(&c), [Reason::BeforeRestore, Reason::Manual]);
}

#[test]
fn a_folder_that_cannot_be_used_says_so_and_changes_nothing() {
    let (fx, tmp, theirs, id) = new_account();
    let td = TestDaemon::start(&fx);
    let c = client(&td);
    let no = |from: &Path| {
        preview_of(
            &c,
            &ask_for(&id, Some(from), json!({"list": "c1", "to": "new"})),
        )
        .unwrap_err()
    };
    let missing = tmp.path().join("missing");
    let why = no(&missing);
    assert!(
        why.contains("cannot open") && why.contains("missing"),
        "{why}"
    );
    assert!(no(tmp.path()).contains("is not a backup folder"));
    assert!(no(Path::new("theirs")).contains("whole path"));
    // Without a folder, there is nothing to restore from yet.
    let plain = preview_of(&c, &ask_for(&id, None, json!({"list": "c1", "to": "new"})));
    assert!(plain.unwrap_err().contains("no backup yet"));
    // Another folder than this machine's, and one that is configured but not set up.
    drop(td);
    let mut cfg = fx.config();
    cfg.backup.dir = Some(tmp.path().join("later"));
    let td = TestDaemon::start_cfg(&fx, cfg, |_| {});
    let c = client(&td);
    let what = ask_for(&id, Some(&theirs), json!({"list": "c1", "to": "new"}));
    let p = preview_of(&c, &what).unwrap();
    assert!(failure(start_restore(&c, &what, &p)).contains("tdo backup init"));
    assert_eq!(fs::read_dir(fx.vdir().join("new")).unwrap().count(), 0);
}

#[test]
fn a_named_folder_that_does_not_answer_holds_up_nothing() {
    let (fx, _tmp, theirs, id) = new_account();
    let td = TestDaemon::start_with(&fx, |o| o.backup_wait = Duration::from_millis(50));
    let c = client(&td);
    let what = ask_for(&id, Some(&theirs), json!({"list": "c1", "to": "new"}));
    let p = preview_of(&c, &what).unwrap();
    let lock = fs::File::create(theirs.join(".lock")).unwrap();
    lock.lock().unwrap();
    assert!(
        preview_of(&c, &what)
            .unwrap_err()
            .contains("does not answer")
    );
    assert!(failure(start_restore(&c, &what, &p)).contains("does not answer"));
    let t = Instant::now();
    drop(td);
    assert!(t.elapsed() < BOUND);
    lock.unlock().unwrap();
}

/// What `change` does after the preview stops the restore before it writes anything.
fn stopped_by(change: impl FnOnce(&Path, &Path)) {
    let (fx, tmp, theirs, id) = new_account();
    let link = tmp.path().join("link");
    symlink(&theirs, &link).unwrap();
    let td = TestDaemon::start(&fx);
    let c = client(&td);
    let what = ask_for(&id, Some(&link), json!({"list": "c1", "to": "new"}));
    let p = preview_of(&c, &what).unwrap();
    change(&theirs, &link);
    let why = failure(start_restore(&c, &what, &p));
    assert!(!why.is_empty());
    assert_eq!(fs::read_dir(fx.vdir().join("new")).unwrap().count(), 0);
    assert!(reasons(&c).is_empty(), "not even a backup: {why}");
}

#[test]
fn a_folder_that_changed_after_the_preview_stops_the_restore() {
    // The same backup elsewhere.
    stopped_by(|theirs, link| {
        let other = theirs.with_file_name("other");
        copy_tree(theirs, &other);
        fs::remove_file(link).unwrap();
        symlink(&other, link).unwrap();
    });
    let file = |theirs: &Path| {
        let backup = fs::read_dir(theirs).unwrap().map(|e| e.unwrap().path());
        let backup = backup.into_iter().find(|p| p.is_dir()).unwrap();
        backup.join("data/c1/u0.ics")
    };
    stopped_by(|theirs, _| fs::write(file(theirs), "x").unwrap());
    stopped_by(|theirs, _| {
        fs::remove_file(file(theirs)).unwrap();
        fs::create_dir(file(theirs)).unwrap();
    });
}

/// The folder is read, and becomes the one for this machine's backups before the first is made.
#[test]
fn the_backup_made_first_never_goes_to_the_folder_that_is_read() {
    let fx = fx();
    let tmp = tempfile::tempdir().unwrap();
    let theirs = tmp.path().join("theirs");
    let (own, swapped) = (own_store(&fx), theirs.clone());
    let td = TestDaemon::start_with(&fx, move |o| {
        o.test_point = Some(Arc::new(move |p: &str| {
            if p == "restore:read" {
                fs::rename(&own, own.with_extension("away")).unwrap();
                symlink(&swapped, &own).unwrap();
            }
        }));
    });
    let c = client(&td);
    let id = make(&c);
    copy_tree(&own_store(&fx), &theirs);
    let before = tree(&theirs);
    lose(&fx, 3);
    let lost = files(&fx);
    let what = ask_for(&id, Some(&theirs), json!({"all": true}));
    let p = preview_of(&c, &what).unwrap();
    assert!(!p.store.as_ref().unwrap().own, "a copy is another folder");
    let why = failure(start_restore(&c, &what, &p));
    assert!(why.contains("your own backups"), "{why}");
    assert_eq!(files(&fx), lost);
    assert_eq!(tree(&theirs), before);
}

#[test]
fn the_same_request_copies_once() {
    let (fx, _tmp, theirs, id) = new_account();
    let td = TestDaemon::start(&fx);
    let c = client(&td);
    let mut what = ask_for(&id, Some(&theirs), json!({"list": "c1", "to": "new"}));
    let p = preview_of(&c, &what).unwrap();
    what["request_id"] = json!("same");
    what["digest"] = json!(p.digest);
    let first: JobStarted = c.call("backup.restore", what.clone()).unwrap();
    restored(finished(&c, &first.job_id));
    let again: JobStarted = c.call("backup.restore", what).unwrap();
    assert_eq!(again.job_id, first.job_id);
    assert_eq!(Journal::open(&fx.state()).unwrap().list().unwrap().len(), 1);
}

#[test]
fn the_lists_of_a_backup_can_be_asked_for() {
    let fx = fx();
    fs::create_dir_all(fx.vdir().join("empty")).unwrap();
    fs::write(fx.vdir().join("c1/displayname"), "First").unwrap();
    let td = TestDaemon::start(&fx);
    let c = client(&td);
    make(&c);
    let l: serde_json::Value = c.call("backup.lists", json!({"id": "latest"})).unwrap();
    assert_eq!(
        l,
        json!([
            {"id": "c1", "name": "First", "tasks": 12},
            {"id": "empty", "name": "empty", "tasks": 0}
        ])
    );
}
