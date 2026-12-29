//! The `:backups` panel: with made-up answers for its rows, keys and questions, and against an
//! in-process daemon for restoring. All content is synthetic.

mod common;

use std::collections::BTreeMap;
use std::fs;
use std::io::{Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use chrono::{DateTime, TimeZone, Utc};
use chrono_tz::Tz;
use common::{TestEnv, link_to};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::crossterm::event::{Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use serde_json::json;
use tdo::app::{App, BackupAnswer, BackupAsk, Outcome, RestoreCall, RestoreEnd};
use tdo::term::{Session, first_app, step};
use twydo_core::backup::compare::Diff;
use twydo_core::backup::overview::Entry;
use twydo_core::backup::restore::Preview;
use twydo_core::config::Config;
use twydo_core::views::Snapshot;
use twydo_daemon::protocol::backup::BackupMade;
use twydo_daemon::server::{Daemon, DaemonHandle, DaemonOptions};

const BOUND: Duration = Duration::from_secs(20);

fn now() -> DateTime<Tz> {
    Utc.with_ymd_and_hms(2026, 12, 27, 9, 0, 0)
        .unwrap()
        .with_timezone(&Tz::UTC)
}

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn screen(app: &App, w: u16, h: u16) -> String {
    let mut t = Terminal::new(TestBackend::new(w, h)).unwrap();
    t.draw(|f| tdo::ui::draw(f, app)).unwrap();
    let b = t.backend().buffer();
    (0..h)
        .map(|y| (0..w).map(|x| b[(x, y)].symbol()).collect::<String>() + "\n")
        .collect()
}

// ---------------------------------------------------------------------------------------------
// Made-up answers
// ---------------------------------------------------------------------------------------------

/// An app with the panel open on `entries`.
fn opened(entries: serde_json::Value) -> (tempfile::TempDir, App) {
    let dir = tempfile::tempdir().unwrap();
    let vdir = dir.path().join("vdir");
    fs::create_dir_all(vdir.join("inbox")).unwrap();
    let path = dir.path().join("config.toml");
    let text = format!(
        "vdir = {vdir:?}\nstate_dir = {:?}\ntimezone = \"UTC\"\n[storage]\nformat = \"new\"\n",
        dir.path().join("state")
    );
    fs::write(&path, text).unwrap();
    let cfg = Config::load(&path).unwrap();
    let snap = Snapshot::new(twydo_core::vdir::load(&vdir).unwrap(), cfg);
    let mut app = App::new(snap, now());
    app.resize(100, 30);
    typed(&mut app, ":backups");
    app.handle_key(key(KeyCode::Enter));
    let entries: Vec<Entry> = serde_json::from_value(entries).unwrap();
    answer(&mut app, BackupAnswer::List(entries));
    (dir, app)
}

fn typed(app: &mut App, text: &str) {
    for c in text.chars() {
        app.handle_key(key(KeyCode::Char(c)));
    }
}

fn ask(app: &mut App) -> (u64, BackupAsk) {
    let mut asks = app.backup_asks();
    assert_eq!(asks.len(), 1, "{asks:?}");
    asks.remove(0)
}

fn answer(app: &mut App, a: BackupAnswer) -> BackupAsk {
    let (n, asked) = ask(app);
    app.backup_answer(n, Ok(a));
    asked
}

fn entries() -> serde_json::Value {
    json!([
        {"id": "b3", "created": "2026-12-27T07:00:00Z", "reason": "auto", "lists": 6, "tasks": 90,
         "drop": "214 tasks an hour ago, 90 now"},
        {"id": "b2", "created": "2026-12-27T06:00:00Z", "reason": "auto", "lists": 6, "tasks": 214},
        {"id": "b1", "created": "2026-12-26T18:20:00Z", "reason": "before-restore", "lists": 6,
         "tasks": 213, "incomplete": [{"path": "c1/x.ics", "why": "a conflict"}]},
        {"id": "b0", "lists": 0, "tasks": 0, "error": "bad manifest"},
    ])
}

fn task(kind: &str, list: &str, path: &str, title: &str) -> serde_json::Value {
    let uid = path.rsplit('/').next().unwrap().trim_end_matches(".ics");
    json!({"kind": kind, "uid": uid, "title": title, "list": list, "path": path})
}

fn diff(tasks: Vec<serde_json::Value>) -> BackupAnswer {
    let d: Diff = serde_json::from_value(json!({ "tasks": tasks })).unwrap();
    BackupAnswer::Diff(d)
}

/// The panel on the changes since `b2`.
fn on_changes(tasks: Vec<serde_json::Value>) -> (tempfile::TempDir, App) {
    let (dir, mut app) = opened(entries());
    screen(&app, 100, 30);
    typed(&mut app, "j");
    app.handle_key(key(KeyCode::Enter));
    let asked = answer(&mut app, diff(tasks));
    assert_eq!(asked, BackupAsk::Diff { id: "b2".into() });
    screen(&app, 100, 30);
    (dir, app)
}

fn shown_preview(items: serde_json::Value) -> (tempfile::TempDir, App) {
    let (dir, mut app) = on_changes(vec![task("missing", "Home", "c1/a.ics", "Gone")]);
    typed(&mut app, "R");
    let p = json!({"backup": "b2", "created": "2026-12-27T06:00:00Z", "digest": "d",
                   "items": items, "reminders": 0});
    answer(
        &mut app,
        BackupAnswer::Preview(Box::new(serde_json::from_value(p).unwrap())),
    );
    (dir, app)
}

fn preview_of(n: usize) -> BackupAnswer {
    let items: Vec<_> = (0..n)
        .map(|i| {
            json!({"state": "missing", "uid": format!("u{i}"), "title": format!("Task {i}"),
                   "list": "Home", "path": format!("c1/u{i}.ics"), "restore": true})
        })
        .collect();
    let p: Preview = serde_json::from_value(json!({
        "backup": "b2", "created": "2026-12-27T06:00:00Z", "digest": "d", "items": items,
        "reminders": 0
    }))
    .unwrap();
    BackupAnswer::Preview(Box::new(p))
}

fn read_it() {
    std::thread::sleep(Duration::from_millis(1050));
}

#[test]
fn the_backups_show_when_why_how_many_and_what_is_wrong() {
    let (_d, mut app) = opened(entries());
    let s = screen(&app, 100, 30);
    for part in [
        "today 07:00",
        "yesterday 18:20",
        "before-restore",
        "214 tasks",
        "sudden loss: 214 tasks an hour ago, 90 now",
        "incomplete",
        "b0  damaged",
    ] {
        assert!(s.contains(part), "{part}\n{s}");
    }
    // A damaged one cannot be opened, and nothing is asked.
    typed(&mut app, "G");
    app.handle_key(key(KeyCode::Enter));
    assert!(app.backup_asks().is_empty());
    assert!(screen(&app, 100, 30).contains("this backup is damaged: bad manifest"));
    typed(&mut app, "R");
    assert!(app.backup_asks().is_empty());
    app.handle_key(key(KeyCode::Esc));
    assert!(app.backups.is_none());
}

#[test]
fn without_a_backup_the_panel_says_so() {
    let (_d, mut app) = opened(json!([]));
    assert!(screen(&app, 100, 30).contains("No backups yet"));
    typed(&mut app, "rR");
    app.handle_key(key(KeyCode::Enter));
    assert!(app.backup_asks().is_empty());
}

#[test]
fn a_task_comes_back_as_far_as_its_row_says_and_lists_only_what_is_missing() {
    let mut locked = task("changed", "Home", "c1/e.ics", "Locked");
    locked["read_only"] = json!("two due dates");
    let (_d, mut app) = on_changes(vec![
        task("missing", "Home", "c1/a.ics", "Gone"),
        task("maybe_moved", "Home", "c1/b.ics", "Moved"),
        task("changed", "Home", "c1/c.ics", "Edited"),
        task("unreadable", "Home", "c1/d.ics", "Broken"),
        locked,
        task("added", "Home", "c1/f.ics", "New"),
        task("changed", "Work", "c2/g.ics", "Other"),
    ]);
    let mut asked = |keys: &str| {
        typed(&mut app, keys);
        let got = app.backup_asks().pop().map(|(n, a)| {
            app.backup_answer(n, Err("no".into()));
            match a {
                BackupAsk::Preview { id, selection } => {
                    assert_eq!(id, "b2");
                    serde_json::to_value(selection).unwrap()
                }
                other => panic!("{other:?}"),
            }
        });
        got.ok_or_else(|| app.backups.as_ref().unwrap().notice.clone().unwrap())
    };
    assert_eq!(asked("r"), Ok(json!({"list": "c1"})));
    assert_eq!(asked("jr"), Ok(json!({"tasks": ["a"]})));
    assert_eq!(asked("jr"), Ok(json!({"tasks": ["b"]})));
    assert_eq!(asked("jr"), Ok(json!({"tasks": ["c"], "changed": true})));
    let damaged = |uid: &str| Ok(json!({"tasks": [uid], "replace_damaged": true}));
    assert_eq!(asked("jr"), damaged("d"));
    assert_eq!(asked("jr"), damaged("e"));
    assert_eq!(asked("jr"), Err("this task is not in the backup".into()));
    assert!(asked("jr").unwrap_err().contains("nothing is missing"));
    assert_eq!(asked("R"), Ok(json!({"all": true})));
}

#[test]
fn lists_with_one_name_stay_apart() {
    let (_d, mut app) = on_changes(vec![
        task("missing", "Home", "c1/a.ics", "First"),
        task("missing", "Home", "c2/b.ics", "Second"),
        task("added", "c1", "c3/c.ics", "Third"),
    ]);
    let s = screen(&app, 100, 30);
    assert!(s.contains("Home (c1): 1 missing"), "{s}");
    assert!(s.contains("Home (c2): 1 missing"), "{s}");
    assert!(s.contains("c1: 1 added"), "{s}");
    // Sorted by name: c1 (the third), Home (c1), Home (c2).
    typed(&mut app, "Gkr");
    let (_, asked) = ask(&mut app);
    let BackupAsk::Preview { selection, .. } = asked else {
        panic!("{asked:?}")
    };
    assert_eq!(selection.list.as_deref(), Some("c2"));
}

#[test]
fn the_selected_row_stays_in_sight_and_titles_cannot_break_the_screen() {
    let tasks = (0..60)
        .map(|i| {
            let mut t = task(
                "changed",
                "Home",
                &format!("c1/u{i}.ics"),
                &format!("T\n\u{1b}{i}."),
            );
            t["fields"] = json!([{"name": "due", "before": "2026-12-28", "after": "2027-01-04"}]);
            t
        })
        .collect();
    let (_d, mut app) = on_changes(tasks);
    for (w, h) in [(100, 30), (30, 12), (24, 9)] {
        app.resize(w, h);
        typed(&mut app, "gg");
        assert!(screen(&app, w, h).contains("Home:"), "{w}x{h}");
        typed(&mut app, "G");
        let s = screen(&app, w, h);
        assert!(s.contains("T  5"), "{w}x{h}\n{s}");
        assert!(!s.contains('\u{1b}'));
    }
    // No room for any row: nothing to act on.
    app.resize(40, 6);
    screen(&app, 40, 6);
    typed(&mut app, "r");
    assert!(app.backup_asks().is_empty());
}

#[test]
fn only_y_restores_and_only_once_the_whole_preview_was_there_to_read() {
    let (_d, mut app) = on_changes(vec![task("missing", "Home", "c1/a.ics", "Gone")]);
    typed(&mut app, "R");
    answer(&mut app, preview_of(80));
    let s = screen(&app, 100, 30);
    assert!(
        s.contains("Restore 80 tasks from today 06:00: 80 in Home"),
        "{s}"
    );
    assert!(s.contains("sync to all your devices"), "{s}");
    assert!(
        s.contains("G to the end") && !s.contains("y restore ·"),
        "{s}"
    );
    read_it();
    let y = |app: &mut App| app.handle_key(key(KeyCode::Char('y')));
    assert_eq!(y(&mut app), Outcome::Continue);
    typed(&mut app, "G");
    // At its end, but not drawn there yet.
    assert_eq!(y(&mut app), Outcome::Continue);
    let s = screen(&app, 100, 30);
    assert!(
        s.contains("Task 79") && s.contains("Restore 80 tasks? y restore"),
        "{s}"
    );
    // Typed before anyone could read the question.
    assert_eq!(y(&mut app), Outcome::Continue);
    read_it();
    assert_eq!(app.handle_key(key(KeyCode::Enter)), Outcome::Continue);
    let mut held = key(KeyCode::Char('y'));
    held.kind = KeyEventKind::Repeat;
    assert_eq!(app.handle_key(held), Outcome::Continue);
    // On a screen without room for a line of it, there is no question.
    app.resize(100, 7);
    screen(&app, 100, 7);
    assert_eq!(y(&mut app), Outcome::Continue);
    app.resize(100, 30);
    screen(&app, 100, 30);
    read_it();
    let Outcome::Restore(RestoreCall::Restore {
        id,
        digest,
        selection,
    }) = y(&mut app)
    else {
        panic!("no restore")
    };
    assert_eq!(
        (id.as_str(), digest.as_str(), selection.all),
        ("b2", "d", true)
    );
    assert!(screen(&app, 100, 30).contains("restoring…"));
    // One at a time.
    typed(&mut app, "R");
    assert!(app.backup_asks().is_empty());
    assert!(app.backups.as_ref().unwrap().preview.is_none());
}

#[test]
fn nothing_is_asked_on_a_screen_that_shows_nothing() {
    let item = json!([{"state": "missing", "uid": "u", "title": "One", "list": "Home",
                       "path": "c1/u.ics", "restore": true}]);
    let (_d, mut app) = shown_preview(item);
    let y = key(KeyCode::Char('y'));
    for (w, h) in [(4, 20), (3, 20), (100, 5)] {
        screen(&app, w, h);
        read_it();
        assert_eq!(app.handle_key(y), Outcome::Continue, "{w}x{h}");
    }
    screen(&app, 100, 30);
    read_it();
    // It was there to read, but is not any more.
    screen(&app, 4, 20);
    assert_eq!(app.handle_key(y), Outcome::Continue);
    screen(&app, 100, 30);
    read_it();
    assert!(matches!(app.handle_key(y), Outcome::Restore(_)));
}

#[test]
fn a_held_y_that_comes_as_presses_does_not_confirm() {
    let (_d, mut app) = on_changes(vec![task("missing", "Home", "c1/a.ics", "Gone")]);
    typed(&mut app, "R");
    typed(&mut app, "y");
    answer(&mut app, preview_of(1));
    screen(&app, 100, 30);
    // The first repeat of a slow keyboard, then the rest.
    std::thread::sleep(Duration::from_millis(660));
    for _ in 0..30 {
        assert_eq!(app.handle_key(key(KeyCode::Char('y'))), Outcome::Continue);
        std::thread::sleep(Duration::from_millis(33));
    }
    read_it();
    assert!(matches!(
        app.handle_key(key(KeyCode::Char('y'))),
        Outcome::Restore(_)
    ));
}

#[test]
fn a_preview_longer_than_a_paragraph_can_scroll_shows_its_end_before_it_asks() {
    let notes: String = (0..70_000).map(|i| format!("{i}\n")).collect();
    let (_d, mut app) = shown_preview(json!([
        {"state": "changed", "uid": "u", "title": "One", "list": "Home", "path": "c1/u.ics",
         "restore": true, "fields": [{"name": "notes", "before": "short", "after": notes + "last"}]}
    ]));
    assert!(!screen(&app, 100, 30).contains("? y restore"));
    typed(&mut app, "G");
    let s = screen(&app, 100, 30);
    assert!(
        s.contains("+ last") && s.contains("Replace 1 task? y restore"),
        "{s}"
    );
    typed(&mut app, "k");
    assert!(!screen(&app, 100, 30).contains("+ last"));
}

#[test]
fn the_preview_tells_lists_and_tasks_of_one_name_apart() {
    let item = |uid: &str, title: &str, list: &str, id: &str| {
        json!({"state": "missing", "uid": uid, "title": title, "list": list,
               "path": format!("{id}/{uid}.ics"), "restore": true})
    };
    let (_d, app) = shown_preview(json!([
        item("a", "Pay", "Home", "c1"),
        item("b", "Pay", "Home", "c2"),
        item("c", "Call", "Work", "c3"),
        item("d", "Call", "Work", "c3"),
        // The list with this name today is another one.
        item("e", "Sweep", "inbox", "c4"),
        item("f", "Mop", "Old", "inbox"),
    ]));
    let s = screen(&app, 100, 30);
    for part in [
        "Pay · Home (c1)",
        "Pay · Home (c2)",
        "Call · Work (c3/c.ics)",
        "Call · Work (c3/d.ics)",
        "Sweep · inbox (c4)",
        "Mop · Old, now inbox",
        "1 in Home (c1), 1 in Home (c2)",
    ] {
        assert!(s.contains(part), "{part}\n{s}");
    }
}

#[test]
fn a_task_with_a_namesake_shows_its_file_before_and_in_its_own_preview() {
    let (_d, mut app) = on_changes(vec![
        task("missing", "Home", "c1/a.ics", "Call"),
        task("missing", "Home", "c1/b.ics", "Call"),
        task("missing", "Home", "c1/c.ics", "Sweep"),
    ]);
    let s = screen(&app, 100, 30);
    assert!(
        s.contains("file  c1/a.ics") && s.contains("file  c1/b.ics"),
        "{s}"
    );
    assert!(!s.contains("c1/c.ics"), "{s}");
    typed(&mut app, "jjr");
    let item = json!([{"state": "missing", "uid": "b", "title": "Call", "list": "Home",
                       "path": "c1/b.ics", "restore": true}]);
    let p = json!({"backup": "b2", "created": "2026-12-27T06:00:00Z", "digest": "d",
                   "items": item, "reminders": 0});
    answer(
        &mut app,
        BackupAnswer::Preview(Box::new(serde_json::from_value(p).unwrap())),
    );
    assert!(screen(&app, 100, 30).contains("Call · Home (c1/b.ics)"));
}

#[test]
fn a_failed_read_does_not_take_the_place_of_a_result() {
    let (_d, mut app) = on_changes(vec![task("missing", "Home", "c1/a.ics", "Gone")]);
    typed(&mut app, "R");
    answer(&mut app, preview_of(2));
    screen(&app, 100, 30);
    read_it();
    app.handle_key(key(KeyCode::Char('y')));
    // Back to the list and into a backup again, while the restore runs.
    app.handle_key(key(KeyCode::Esc));
    let l = serde_json::from_value(entries()).unwrap();
    answer(&mut app, BackupAnswer::List(l));
    app.handle_key(key(KeyCode::Enter));
    let (n, _) = ask(&mut app);
    app.restore_ended(RestoreEnd::Restored {
        op_id: "op1".into(),
        tasks: 2,
    });
    // Asked again, because the first answer may be from before the restore.
    app.backup_answer(n, Err("no luck".into()));
    for (n, _) in app.backup_asks() {
        app.backup_answer(n, Err("no luck".into()));
    }
    let s = screen(&app, 100, 30);
    assert!(
        s.contains("restored 2 tasks from today 06:00 · u takes it back"),
        "{s}"
    );
    assert!(app.message.as_deref().unwrap().contains("no luck"));
    let u = app.handle_key(key(KeyCode::Char('u')));
    assert!(matches!(u, Outcome::Restore(RestoreCall::Undo { .. })));
}

#[test]
fn a_question_asked_again_waits_for_a_newer_answer() {
    let (_d, mut app) = on_changes(vec![task("missing", "Home", "c1/a.ics", "Gone")]);
    typed(&mut app, "R");
    let (old, _) = ask(&mut app);
    app.handle_key(key(KeyCode::Esc));
    typed(&mut app, "R");
    assert!(app.backup_asks().is_empty());
    app.backup_answer(old, Ok(preview_of(7)));
    assert!(screen(&app, 100, 30).contains("reading…"));
    answer(&mut app, preview_of(1));
    assert!(screen(&app, 100, 30).contains("Restore 1 task from"));
}

#[test]
fn a_list_that_could_not_be_read_is_asked_for_again() {
    let (_d, mut app) = opened(entries());
    // Four that never end.
    for keys in ["", "j", "R", "kR"] {
        screen(&app, 100, 30);
        typed(&mut app, keys);
        if !keys.contains('R') {
            app.handle_key(key(KeyCode::Enter));
        }
        app.handle_key(key(KeyCode::Esc));
        for (n, a) in app.backup_asks() {
            if a == BackupAsk::List {
                let l = serde_json::from_value(entries()).unwrap();
                app.backup_answer(n, Ok(BackupAnswer::List(l)));
            }
        }
    }
    app.handle_key(key(KeyCode::Esc));
    assert!(app.backups.is_none());
    typed(&mut app, ":backups");
    app.handle_key(key(KeyCode::Enter));
    let s = screen(&app, 100, 30);
    assert!(
        s.contains("still open") && s.contains("Enter tries again"),
        "{s}"
    );
    app.handle_key(key(KeyCode::Enter));
    assert!(app.backup_asks().is_empty());
    app.backup_answer(2, Err("late".into()));
    app.handle_key(key(KeyCode::Enter));
    let (n, asked) = ask(&mut app);
    assert_eq!(asked, BackupAsk::List);
    app.backup_answer(n, Err("no luck".into()));
    assert!(screen(&app, 100, 30).contains("no luck · Enter tries again"));
}

/// The panel on the changes after a restore of two tasks ended.
fn restored_two() -> (tempfile::TempDir, App) {
    let (dir, mut app) = on_changes(vec![task("missing", "Home", "c1/a.ics", "Gone")]);
    typed(&mut app, "R");
    answer(&mut app, preview_of(2));
    screen(&app, 100, 30);
    read_it();
    let y = app.handle_key(key(KeyCode::Char('y')));
    assert!(matches!(y, Outcome::Restore(_)));
    app.restore_ended(RestoreEnd::Restored {
        op_id: "op1".into(),
        tasks: 2,
    });
    (dir, app)
}

#[test]
fn u_works_only_where_the_screen_offers_it() {
    let (_d, mut app) = restored_two();
    let u = key(KeyCode::Char('u'));
    for (w, h) in [(24, 7), (4, 20), (100, 5)] {
        let s = screen(&app, w, h);
        assert!(
            !s.replace([' ', '│', '\n'], "").contains("utakesitback"),
            "{w}x{h}\n{s}"
        );
        assert_eq!(app.handle_key(u), Outcome::Continue, "{w}x{h}");
    }
    // Rather than the keys.
    assert!(screen(&app, 80, 8).contains("u takes it back"));
    let undo = RestoreCall::Undo {
        op_id: "op1".into(),
    };
    assert_eq!(app.handle_key(u), Outcome::Restore(undo));
}

#[test]
fn an_end_nobody_saw_in_the_panel_is_told_on_the_status_line() {
    let line = "restored 2 tasks from today 06:00; to take it back: tdo op undo op1";
    let (_d, mut app) = restored_two();
    app.handle_key(key(KeyCode::Esc));
    assert_eq!(app.message.as_deref(), Some(line));
    // Once it was there to read, it is not told again.
    let (_d, mut app) = restored_two();
    screen(&app, 100, 30);
    app.handle_key(key(KeyCode::Esc));
    assert_eq!(app.message, None);
}

#[test]
fn a_y_meant_for_an_earlier_frame_and_n_and_esc_restore_nothing() {
    let (_d, mut app) = on_changes(vec![task("missing", "Home", "c1/a.ics", "Gone")]);
    for back in [KeyCode::Char('n'), KeyCode::Esc] {
        typed(&mut app, "R");
        screen(&app, 100, 30);
        let before = app.drawn();
        answer(&mut app, preview_of(1));
        screen(&app, 100, 30);
        read_it();
        let y = key(KeyCode::Char('y'));
        assert_eq!(app.key_drawn(y, now(), &before), Outcome::Continue);
        assert!(app.backups.as_ref().unwrap().preview.is_some());
        app.handle_key(key(back));
        assert!(app.backups.as_ref().unwrap().preview.is_none());
        assert_eq!(app.handle_key(y), Outcome::Continue);
    }
}

#[test]
fn an_answer_nobody_waits_for_changes_nothing_and_few_wait_at_once() {
    let (_d, mut app) = opened(entries());
    screen(&app, 100, 30);
    app.handle_key(key(KeyCode::Enter));
    let (late, _) = ask(&mut app);
    app.handle_key(key(KeyCode::Esc));
    let (list, asked) = ask(&mut app);
    assert_eq!(asked, BackupAsk::List);
    typed(&mut app, "j");
    app.handle_key(key(KeyCode::Enter));
    let (wanted, _) = ask(&mut app);
    app.backup_answer(
        late,
        Ok(diff(vec![task("missing", "Home", "c1/a.ics", "Late")])),
    );
    app.backup_answer(list, Ok(BackupAnswer::List(vec![])));
    assert!(screen(&app, 100, 30).contains("reading…"));
    app.backup_answer(wanted, Ok(diff(vec![])));
    assert!(screen(&app, 100, 30).contains("nothing changed since"));
    // The same question again waits for the first answer; a fifth different one is refused.
    app.handle_key(key(KeyCode::Esc));
    let mut asks = 0;
    for keys in ["", "k", "jj"] {
        typed(&mut app, keys);
        app.handle_key(key(KeyCode::Enter));
        app.handle_key(key(KeyCode::Esc));
        app.handle_key(key(KeyCode::Enter));
        app.handle_key(key(KeyCode::Esc));
        asks += app.backup_asks().len();
    }
    assert_eq!(asks, 4, "the list and three backups");
    typed(&mut app, "R");
    assert!(app.backup_asks().is_empty());
    assert!(screen(&app, 100, 30).contains("earlier questions are still open"));
}

#[test]
fn the_result_goes_to_the_status_line_once_the_panel_is_closed() {
    let (_d, mut app) = on_changes(vec![task("missing", "Home", "c1/a.ics", "Gone")]);
    typed(&mut app, "R");
    answer(&mut app, preview_of(2));
    screen(&app, 100, 30);
    read_it();
    assert!(matches!(
        app.handle_key(key(KeyCode::Char('y'))),
        Outcome::Restore(_)
    ));
    app.handle_key(key(KeyCode::Esc));
    app.handle_key(key(KeyCode::Esc));
    assert!(app.backups.is_none());
    let end = RestoreEnd::Restored {
        op_id: "op1".into(),
        tasks: 2,
    };
    app.restore_ended(end);
    assert_eq!(
        app.message.as_deref(),
        Some("restored 2 tasks from today 06:00; to take it back: tdo op undo op1")
    );
}

// ---------------------------------------------------------------------------------------------
// With a daemon
// ---------------------------------------------------------------------------------------------

fn ics(uid: &str, title: &str, extra: &str) -> String {
    format!(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//test//EN\r\nBEGIN:VTODO\r\nUID:{uid}\r\n\
         DTSTAMP:20261101T100000Z\r\nSUMMARY:{title}\r\n{extra}END:VTODO\r\nEND:VCALENDAR\r\n"
    )
}

struct Tui {
    app: App,
    session: Session,
    _daemon: DaemonHandle,
    env: TestEnv,
}

/// A daemon with three tasks and a backup of them, and the TUI on it.
fn tui(env: TestEnv, opts: impl FnOnce(&mut DaemonOptions)) -> Tui {
    let daemon = served(&env, opts);
    let socket = env.socket();
    tui_at(env, daemon, socket)
}

fn served(env: &TestEnv, opts: impl FnOnce(&mut DaemonOptions)) -> DaemonHandle {
    for (uid, title, extra) in [
        ("a", "Alpha", "DESCRIPTION:one\\ntwo\r\n"),
        ("b", "Beta", ""),
        ("c", "Gamma", ""),
    ] {
        fs::write(file(env, uid), ics(uid, title, extra)).unwrap();
    }
    fs::write(env.vdir().join("inbox/displayname"), "Home").unwrap();
    let mut o = DaemonOptions::new(env.socket());
    o.schedule = false;
    opts(&mut o);
    let cfg = Config::load(&env.config_path()).unwrap();
    let daemon = Daemon::start(cfg, env.instance(), o).unwrap();
    assert!(daemon.wait_ready(BOUND));
    let _: BackupMade = env
        .connect(&env.socket())
        .call("backup.create", json!({}))
        .unwrap();
    daemon
}

fn tui_at(env: TestEnv, daemon: DaemonHandle, socket: PathBuf) -> Tui {
    let link = link_to(socket, env.instance());
    let mut app = first_app(&link, None, BOUND);
    app.resize(100, 30);
    let session = Session::new(link, &app);
    Tui {
        app,
        session,
        _daemon: daemon,
        env,
    }
}

fn file(env: &TestEnv, uid: &str) -> PathBuf {
    env.vdir().join(format!("inbox/{uid}.ics"))
}

fn files(env: &TestEnv) -> BTreeMap<String, String> {
    fs::read_dir(env.vdir().join("inbox"))
        .unwrap()
        .map(|e| e.unwrap())
        .map(|e| {
            (
                e.file_name().to_string_lossy().into_owned(),
                fs::read_to_string(e.path()).unwrap(),
            )
        })
        .collect()
}

impl Tui {
    fn turn(&mut self, event: Option<Event>) -> String {
        step(
            &mut self.app,
            &mut self.session,
            event,
            Utc::now().with_timezone(&Tz::UTC),
        );
        screen(&self.app, 100, 30)
    }

    fn press(&mut self, keys: &str) {
        for c in keys.chars() {
            let code = match c {
                '\n' => KeyCode::Enter,
                '\u{1b}' => KeyCode::Esc,
                c => KeyCode::Char(c),
            };
            self.turn(Some(Event::Key(key(code))));
        }
    }

    /// Turns until the screen shows `text`.
    fn see(&mut self, text: &str) -> String {
        let end = Instant::now() + BOUND;
        loop {
            let s = self.turn(None);
            if s.contains(text) {
                return s;
            }
            assert!(Instant::now() < end, "no {text:?} in\n{s}");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// Opens the newest backup, whose changes show `text`.
    fn changes(&mut self, text: &str) {
        self.press(":backups\n");
        self.see("manual");
        self.press("\n");
        self.see(text);
    }

    fn yes(&mut self) {
        self.see("? y restore");
        read_it();
        self.press("y");
    }
}

#[test]
fn a_missing_task_comes_back_and_u_takes_only_that_back() {
    let mut t = tui(TestEnv::new(""), |_| {});
    let whole = files(&t.env);
    fs::remove_file(file(&t.env, "b")).unwrap();
    let lost = files(&t.env);
    t.changes("Home: 1 missing");
    t.press("jr");
    let s = t.see("? y restore");
    assert!(s.contains("Restore 1 task from today"), "{s}");
    assert_eq!(files(&t.env), lost);
    t.yes();
    let s = t.see("restored 1 task from today");
    assert!(s.contains("u takes it back"), "{s}");
    assert_eq!(files(&t.env), whole);
    t.see("nothing changed since");
    t.press("u");
    t.see("the restore is undone");
    assert_eq!(files(&t.env), lost);
    t.see("Home: 1 missing");
    // Used up.
    t.press("u");
    t.see("the restore is undone");
    assert_eq!(files(&t.env), lost);
}

#[test]
fn the_preview_shows_all_of_what_an_old_version_replaces() {
    let mut t = tui(TestEnv::new(""), |_| {});
    let whole = files(&t.env);
    fs::write(
        file(&t.env, "a"),
        ics("a", "Renamed", "DESCRIPTION:one\\nnew\r\n"),
    )
    .unwrap();
    t.changes("Home: 1 changed");
    t.press("j");
    // Changed once more after the changes were read: the preview has the newest.
    fs::write(
        file(&t.env, "a"),
        ics("a", "Newest", "DESCRIPTION:one\\nnewer\r\n"),
    )
    .unwrap();
    t.press("r");
    let s = t.see("Replace 1 task? y restore");
    for part in ["title: Newest -> Alpha", "- newer", "+ two"] {
        assert!(s.contains(part), "{part}\n{s}");
    }
    t.yes();
    t.see("restored 1 task");
    assert_eq!(files(&t.env), whole);
}

#[test]
fn a_task_that_came_back_meanwhile_is_not_replaced() {
    let mut t = tui(TestEnv::new(""), |_| {});
    fs::remove_file(file(&t.env, "b")).unwrap();
    t.changes("Home: 1 missing");
    fs::write(file(&t.env, "b"), ics("b", "Newer", "")).unwrap();
    t.press("jr");
    let s = t.see("nothing to restore");
    assert!(s.contains("changed after you chose it"), "{s}");
    read_it();
    t.press("y");
    assert!(files(&t.env)["b.ics"].contains("Newer"));
}

#[test]
fn an_edit_after_the_preview_stops_the_restore() {
    let mut t = tui(TestEnv::new(""), |_| {});
    fs::remove_file(file(&t.env, "b")).unwrap();
    t.changes("Home: 1 missing");
    t.press("R");
    t.see("? y restore");
    fs::write(file(&t.env, "b"), ics("other", "Other", "")).unwrap();
    let edited = files(&t.env);
    t.yes();
    let s = t.see("your tasks changed since the preview");
    assert!(!s.contains("u takes it back"), "{s}");
    assert_eq!(files(&t.env), edited);
}

#[test]
fn a_damaged_file_in_the_backup_does_not_keep_the_others_away() {
    let mut t = tui(TestEnv::new(""), |_| {});
    fs::remove_file(file(&t.env, "b")).unwrap();
    let store = t.env.root.path().join("state/backups");
    let mut hit = 0;
    each_file(&store, &mut |p| {
        if p.ends_with("data/inbox/a.ics") {
            fs::write(p, "cut").unwrap();
            hit += 1;
        }
    });
    assert_eq!(hit, 1);
    t.press(":backups\n");
    t.see("manual");
    t.press("\n");
    t.see("only some of its files are damaged");
    t.press("R");
    t.see("damaged in the backup: inbox/a.ics");
    t.yes();
    t.see("restored 1 task");
    assert!(files(&t.env).contains_key("b.ics"));
}

fn each_file(dir: &Path, f: &mut impl FnMut(&Path)) {
    for e in fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        if p.is_dir() {
            each_file(&p, f);
        } else {
            f(&p);
        }
    }
}

#[test]
fn keys_work_during_a_long_restore_and_its_end_is_told_without_the_panel() {
    let (at, hold) = (
        Arc::new(AtomicBool::new(false)),
        Arc::new(AtomicBool::new(true)),
    );
    let (reached, gate) = (Arc::clone(&at), Arc::clone(&hold));
    let mut t = tui(TestEnv::new(""), move |o| {
        o.test_point = Some(Arc::new(move |p: &str| {
            if p == "restore:saved" {
                reached.store(true, Ordering::SeqCst);
                while gate.load(Ordering::SeqCst) {
                    std::thread::sleep(Duration::from_millis(5));
                }
            }
        }));
    });
    fs::remove_file(file(&t.env, "b")).unwrap();
    t.changes("Home: 1 missing");
    t.press("R");
    t.yes();
    t.see("restoring…");
    while !at.load(Ordering::SeqCst) {
        std::thread::sleep(Duration::from_millis(5));
    }
    let begun = Instant::now();
    // Closed and opened again: it is still running. The changes wait for it, the list does not.
    t.press("\u{1b}\u{1b}");
    assert!(t.app.backups.is_none());
    t.press(":backups\n");
    let s = t.see("before-restore");
    assert!(s.contains("restoring…"), "{s}");
    t.press("\u{1b}");
    assert!(begun.elapsed() < Duration::from_secs(5));
    hold.store(false, Ordering::SeqCst);
    t.see("to take it back: tdo op undo");
    assert!(files(&t.env).contains_key("b.ics"));
}

/// Passes one socket on to another, until told to swallow the answers or to cut the lines.
struct Proxy {
    lines: Arc<Mutex<Vec<UnixStream>>>,
    swallow: Arc<AtomicBool>,
    /// Makes the daemon refuse every `job.get`.
    no_jobs: Arc<AtomicBool>,
    /// Hides that a job ended.
    no_ends: Arc<AtomicBool>,
}

impl Proxy {
    fn new(at: &Path, to: PathBuf) -> Proxy {
        let listener = UnixListener::bind(at).unwrap();
        let p = Proxy {
            lines: Arc::default(),
            swallow: Arc::default(),
            no_jobs: Arc::default(),
            no_ends: Arc::default(),
        };
        let (lines, swallow) = (Arc::clone(&p.lines), Arc::clone(&p.swallow));
        let (no_jobs, no_ends) = (Arc::clone(&p.no_jobs), Arc::clone(&p.no_ends));
        std::thread::spawn(move || {
            for c in listener.incoming() {
                let (client, daemon) = (c.unwrap(), UnixStream::connect(&to).unwrap());
                let mut kept = lines.lock().unwrap();
                kept.push(client.try_clone().unwrap());
                kept.push(daemon.try_clone().unwrap());
                let back = (daemon.try_clone().unwrap(), client.try_clone().unwrap());
                let no_jobs = Arc::clone(&no_jobs);
                pass(client, daemon, move |b| {
                    if no_jobs.load(Ordering::SeqCst) {
                        put(b, b"job.get", b"job.not");
                    }
                    true
                });
                let (swallow, no_ends) = (Arc::clone(&swallow), Arc::clone(&no_ends));
                pass(back.0, back.1, move |b| {
                    if no_ends.load(Ordering::SeqCst) {
                        put(b, b"job.finished", b"job.progress");
                    }
                    !swallow.load(Ordering::SeqCst)
                });
            }
        });
        p
    }

    fn cut(&self) {
        for s in self.lines.lock().unwrap().drain(..) {
            let _ = s.shutdown(std::net::Shutdown::Both);
        }
    }
}

/// Replaces `old` with the equally long `new`.
fn put(b: &mut [u8], old: &[u8], new: &[u8]) {
    if let Some(i) = b.windows(old.len()).position(|w| w == old) {
        b[i..i + old.len()].copy_from_slice(new);
    }
}

/// Passes on what `f` accepts.
fn pass(mut from: UnixStream, mut to: UnixStream, f: impl Fn(&mut [u8]) -> bool + Send + 'static) {
    std::thread::spawn(move || {
        let mut buf = [0u8; 65536];
        while let Ok(n @ 1..) = from.read(&mut buf) {
            if f(&mut buf[..n]) && to.write_all(&buf[..n]).is_err() {
                break;
            }
        }
    });
}

#[test]
fn a_failed_question_about_a_running_restore_does_not_end_it() {
    let env = TestEnv::new("");
    let daemon = served(&env, |_| {});
    let at = env.sock_dir.path().join("proxy.sock");
    let proxy = Proxy::new(&at, env.socket());
    let mut t = tui_at(env, daemon, at);
    fs::remove_file(file(&t.env, "b")).unwrap();
    t.changes("Home: 1 missing");
    t.press("R");
    t.see("? y restore");
    read_it();
    proxy.no_jobs.store(true, Ordering::SeqCst);
    t.press("y");
    let s = t.see("restored 1 task");
    assert!(s.contains("u takes it back"), "{s}");
}

#[test]
fn a_restore_whose_end_got_lost_is_asked_about_until_the_daemon_can_say() {
    let env = TestEnv::new("");
    let daemon = served(&env, |_| {});
    let at = env.sock_dir.path().join("proxy.sock");
    let proxy = Proxy::new(&at, env.socket());
    let mut t = tui_at(env, daemon, at);
    fs::remove_file(file(&t.env, "b")).unwrap();
    t.changes("Home: 1 missing");
    t.press("R");
    t.see("? y restore");
    read_it();
    proxy.no_jobs.store(true, Ordering::SeqCst);
    proxy.no_ends.store(true, Ordering::SeqCst);
    t.press("y");
    let s = t.see("nothing changed since");
    assert!(s.contains("restoring…"), "{s}");
    proxy.no_jobs.store(false, Ordering::SeqCst);
    t.see("restored 1 task");
}

#[test]
fn an_undo_the_disk_stopped_is_not_called_refused() {
    use std::os::unix::fs::PermissionsExt;
    let mut t = tui(TestEnv::new(""), |_| {});
    fs::remove_file(file(&t.env, "b")).unwrap();
    t.changes("Home: 1 missing");
    t.press("R");
    t.yes();
    t.see("u takes it back");
    let list = t.env.vdir().join("inbox");
    let mode = |m| fs::set_permissions(&list, fs::Permissions::from_mode(m)).unwrap();
    mode(0o555);
    t.press("u");
    let s = t.see("the undo may not be complete");
    mode(0o755);
    assert!(s.contains("tdo op journal"), "{s}");
}

#[test]
fn a_restore_whose_answer_got_lost_is_done_once_and_told_after_the_reconnect() {
    let env = TestEnv::new("");
    let daemon = served(&env, |_| {});
    let at = env.sock_dir.path().join("proxy.sock");
    let proxy = Proxy::new(&at, env.socket());
    let mut t = tui_at(env, daemon, at);
    fs::remove_file(file(&t.env, "b")).unwrap();
    t.changes("Home: 1 missing");
    t.press("R");
    t.see("? y restore");
    read_it();
    proxy.swallow.store(true, Ordering::SeqCst);
    t.press("y");
    let end = Instant::now() + BOUND;
    while !file(&t.env, "b").exists() {
        assert!(Instant::now() < end, "never restored");
        std::thread::sleep(Duration::from_millis(10));
    }
    proxy.swallow.store(false, Ordering::SeqCst);
    proxy.cut();
    t.see("restored 1 task");
    let list: Vec<Entry> = t
        .env
        .connect(&t.env.socket())
        .call("backup.list", json!({}))
        .unwrap();
    assert_eq!(list.len(), 2, "one backup before one restore");
    // The changes are read again; a key pressed just before they arrive is refused.
    t.see("nothing changed since");
    // By name, so it needs nothing of the old connection.
    t.press("u");
    t.see("the restore is undone");
    assert!(!file(&t.env, "b").exists());
}

#[test]
fn an_undo_during_a_sync_is_told_when_it_is_done() {
    let gate = "d=$(dirname \"$0\"); touch \"$d/started\"\n\
                while [ -e \"$d/busy\" ]; do sleep 0.05; done";
    let mut t = tui(TestEnv::with_sync(gate), |_| {});
    fs::remove_file(file(&t.env, "b")).unwrap();
    t.changes("Home: 1 missing");
    t.press("R");
    t.yes();
    t.see("u takes it back");
    let busy = t.env.root.path().join("busy");
    fs::write(&busy, "").unwrap();
    let c = t.env.connect(&t.env.socket());
    let _: serde_json::Value = c.call("sync.run", json!({"request_id": "s"})).unwrap();
    let started = t.env.root.path().join("started");
    let end = Instant::now() + BOUND;
    while !started.exists() {
        assert!(Instant::now() < end, "no sync");
        std::thread::sleep(Duration::from_millis(10));
    }
    t.press("u");
    t.see("the undo waits for the sync");
    assert!(file(&t.env, "b").exists());
    fs::remove_file(&busy).unwrap();
    t.see("the restore is undone");
    assert!(!file(&t.env, "b").exists());
}

#[test]
fn a_modified_character_restores_nothing() {
    let (_d, mut app) = shown_preview(json!([
        {"state": "missing", "uid": "a", "title": "Gone", "list": "Home", "path": "c1/a.ics",
         "restore": true}
    ]));
    screen(&app, 100, 30);
    read_it();
    let alt = |c| KeyEvent::new(KeyCode::Char(c), KeyModifiers::ALT);
    for c in "ynurRq:".chars() {
        assert_eq!(app.handle_key(alt(c)), Outcome::Continue, "{c:?}");
    }
    assert!(app.backups.as_ref().unwrap().preview.is_some());
    assert!(app.backup_asks().is_empty());
    read_it();
    assert!(matches!(
        app.handle_key(key(KeyCode::Char('y'))),
        Outcome::Restore(_)
    ));
}

#[test]
fn a_y_held_with_alt_and_then_without_it_does_not_confirm() {
    let (_d, mut app) = shown_preview(json!([
        {"state": "missing", "uid": "a", "title": "Gone", "list": "Home", "path": "c1/a.ics",
         "restore": true}
    ]));
    screen(&app, 100, 30);
    read_it();
    // Held down, its repeats arriving as presses, and only Alt let go.
    let alt = KeyEvent::new(KeyCode::Char('y'), KeyModifiers::ALT);
    for k in [alt, alt, key(KeyCode::Char('y'))] {
        assert_eq!(app.handle_key(k), Outcome::Continue);
        std::thread::sleep(Duration::from_millis(33));
    }
}
