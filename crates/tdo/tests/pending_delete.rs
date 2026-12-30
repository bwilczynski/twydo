//! The status line says that a first `d` waits for a second one, and what that would delete.
//! All content is synthetic.

use std::fs;
use std::path::{Path, PathBuf};

use chrono::{DateTime, TimeDelta, TimeZone};
use chrono_tz::Tz;
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use tdo::app::{App, Outcome, Pane};
use tdo::ui::draw;
use tdo::write::Request;
use twydo_core::config::Config;
use twydo_core::edit::Op;
use twydo_core::filters::Filter;
use twydo_core::views::{Snapshot, View};

const HINT: &str = "d … delete task · Esc cancel";

fn now() -> DateTime<Tz> {
    chrono_tz::America::New_York
        .with_ymd_and_hms(2026, 11, 4, 10, 0, 0)
        .unwrap()
}

fn todo(dir: &Path, uid: &str, props: &str) {
    let body = format!(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VTODO\r\nUID:{uid}\r\nSUMMARY:Synthetic {uid}\r\n\
         {props}END:VTODO\r\nEND:VCALENDAR\r\n"
    );
    fs::write(dir.join("alpha").join(format!("{uid}.ics")), body).unwrap();
}

/// The list `alpha` holding `uids`, and the saved filter `Mine`.
fn snapshot(uids: &[(&str, &str)]) -> (tempfile::TempDir, Snapshot) {
    let dir = tempfile::tempdir().unwrap();
    let at = dir.path().join("alpha");
    fs::create_dir(&at).unwrap();
    fs::write(at.join("displayname"), "alpha").unwrap();
    for (uid, props) in uids {
        todo(dir.path(), uid, props);
    }
    let report = twydo_core::vdir::load(dir.path()).unwrap();
    let mut cfg = Config::with_vdir(PathBuf::from("unused"));
    cfg.timezone = Some("America/New_York".into());
    cfg.filters.list = vec![Filter {
        name: "Mine".into(),
        query: "list:alpha".into(),
    }];
    (dir, Snapshot::new(report, cfg))
}

fn app_with(uids: &[(&str, &str)]) -> (tempfile::TempDir, App) {
    let (dir, snap) = snapshot(uids);
    let mut app = App::new(snap, now());
    app.view = View::All;
    app.focus = Pane::Tasks;
    (dir, app)
}

fn app() -> (tempfile::TempDir, App) {
    app_with(&[("one", ""), ("two", "")])
}

fn status(app: &mut App, w: u16) -> String {
    app.resize(w, 24);
    let mut term = Terminal::new(TestBackend::new(w, 24)).unwrap();
    term.draw(|f| draw(f, app)).unwrap();
    let buf = term.backend().buffer().clone();
    (0..w).map(|x| buf[(x, 23)].symbol()).collect()
}

fn press(app: &mut App, code: KeyCode) -> Outcome {
    app.handle_key(KeyEvent::new(code, KeyModifiers::NONE))
}

fn key(app: &mut App, c: char) -> Outcome {
    press(app, KeyCode::Char(c))
}

fn deletes(out: &Outcome) -> Option<&str> {
    match out {
        Outcome::Write(Request::Apply(Op::Delete { uid })) => Some(uid),
        _ => None,
    }
}

fn sidebar_on(app: &mut App, view: &View) {
    app.focus = Pane::Sidebar;
    app.sidebar_cursor = app.sidebar_items().iter().position(|v| v == view).unwrap();
}

#[test]
fn a_first_d_says_what_a_second_one_deletes_however_long_it_waits() {
    let (_dir, mut app) = app();
    assert!(!status(&mut app, 100).contains("delete"));
    assert!(matches!(key(&mut app, 'd'), Outcome::Continue));
    assert!(status(&mut app, 100).contains(HINT));
    let later = now() + TimeDelta::minutes(30);
    app.expire_message(later);
    app.tick(later);
    assert!(status(&mut app, 100).contains(HINT));
    assert_eq!(deletes(&key(&mut app, 'd')), Some("one"));
    assert!(!status(&mut app, 100).contains(HINT));
}

#[test]
fn two_quick_ds_delete_without_a_frame_between_them() {
    let (_dir, mut app) = app();
    key(&mut app, 'd');
    assert_eq!(deletes(&key(&mut app, 'd')), Some("one"));
}

#[test]
fn esc_drops_only_the_first_d() {
    let (_dir, mut app) = app();
    key(&mut app, '/');
    for c in "Synthetic".chars() {
        key(&mut app, c);
    }
    press(&mut app, KeyCode::Enter);
    key(&mut app, 'j');
    app.message = Some("Synthetic notice".into());
    key(&mut app, 'd');
    press(&mut app, KeyCode::Esc);
    assert_eq!(app.search.as_deref(), Some("Synthetic"));
    assert_eq!(app.cursor, 1);
    assert_eq!(app.message.as_deref(), Some("Synthetic notice"));
    let line = status(&mut app, 100);
    assert!(!line.contains("Esc cancel"), "{line}");
    assert!(line.contains("Synthetic notice"), "{line}");
    assert!(deletes(&key(&mut app, 'd')).is_none());
}

#[test]
fn another_key_takes_the_first_d_and_its_line() {
    let (_dir, mut app) = app();
    for c in ['j', 'k', 'g', '?'] {
        key(&mut app, 'd');
        key(&mut app, c);
        press(&mut app, KeyCode::Esc);
        assert!(!status(&mut app, 100).contains("delete"), "{c}");
    }
    key(&mut app, 'd');
    press(&mut app, KeyCode::Tab);
    assert!(!status(&mut app, 100).contains("delete"));
}

#[test]
fn an_unassigned_key_takes_the_first_d_by_itself() {
    for c in ['n', 'N'] {
        let (_dir, mut app) = app();
        key(&mut app, 'd');
        key(&mut app, c);
        assert!(!status(&mut app, 100).contains("delete"), "{c}");
        assert!(deletes(&key(&mut app, 'd')).is_none(), "{c}");
        assert!(status(&mut app, 100).contains(HINT), "{c}");
    }
}

#[test]
fn the_line_names_a_list_or_a_saved_filter_in_the_sidebar() {
    let (_dir, mut app) = app();
    sidebar_on(&mut app, &View::List("alpha".into()));
    key(&mut app, 'd');
    assert!(status(&mut app, 120).contains("d … delete list · Esc cancel"));
    press(&mut app, KeyCode::Esc);
    assert!(!status(&mut app, 120).contains("delete"));

    sidebar_on(&mut app, &View::Filter("Mine".into()));
    key(&mut app, 'd');
    assert!(status(&mut app, 120).contains("d … delete filter · Esc cancel"));
}

#[test]
fn nothing_to_delete_is_not_announced() {
    let (_dir, mut app) = app();
    sidebar_on(&mut app, &View::Today);
    key(&mut app, 'd');
    assert!(!status(&mut app, 120).contains("delete"));

    let (_dir, mut empty) = app_with(&[]);
    key(&mut empty, 'd');
    assert!(!status(&mut empty, 120).contains("delete"));
}

#[test]
fn a_message_that_arrives_meanwhile_waits_behind_the_line() {
    let (_dir, mut app) = app();
    key(&mut app, 'd');
    app.sync_finished("Synthetic sync failure".into());
    let line = status(&mut app, 100);
    assert!(line.contains(HINT), "{line}");
    assert!(!line.contains("Synthetic sync failure"), "{line}");
    press(&mut app, KeyCode::Esc);
    assert!(status(&mut app, 100).contains("Synthetic sync failure"));
}

#[test]
fn a_narrow_line_still_says_that_d_waits_to_delete() {
    let (dir, snap) = snapshot(&[("one", "")]);
    fs::write(dir.path().join("alpha").join("bad.ics"), "not a calendar").unwrap();
    let mut app = App::new(snap, now());
    app.reload({
        let report = twydo_core::vdir::load(dir.path()).unwrap();
        Snapshot::new(report, app.snapshot.config.clone())
    });
    app.view = View::All;
    app.focus = Pane::Tasks;
    key(&mut app, 'd');
    for (w, says) in [
        (60, HINT),
        (37, HINT),
        (32, "d … delete task · Esc"),
        (26, "d … delete task"),
        (21, "d … delete"),
    ] {
        let line = status(&mut app, w);
        assert!(line.contains(says), "{w}: {line}");
    }
}

#[test]
fn a_refresh_that_drops_the_first_d_drops_its_line_too() {
    let (dir, mut app) = app();
    key(&mut app, 'd');
    fs::remove_file(dir.path().join("alpha").join("one.ics")).unwrap();
    let report = twydo_core::vdir::load(dir.path()).unwrap();
    app.reload(Snapshot::new(report, app.snapshot.config.clone()));
    assert!(!status(&mut app, 100).contains("delete"));
    assert!(deletes(&key(&mut app, 'd')).is_none());
    assert!(status(&mut app, 100).contains(HINT));
}

#[test]
fn a_parent_asks_its_question_after_the_second_d() {
    let (_dir, mut app) = app_with(&[("head", ""), ("part", "RELATED-TO;RELTYPE=PARENT:head\r\n")]);
    key(&mut app, 'd');
    assert!(status(&mut app, 120).contains(HINT));
    assert!(deletes(&key(&mut app, 'd')).is_none());
    let line = status(&mut app, 120);
    assert!(line.contains("d to confirm"), "{line}");
    assert!(!line.contains("d … delete"), "{line}");
}

#[test]
fn a_tiny_terminal_still_shows_that_d_waits() {
    let (_dir, mut app) = app();
    status(&mut app, 100);
    status(&mut app, 9);
    key(&mut app, 'd');
    for w in [9, 10, 14] {
        let line = status(&mut app, w);
        assert!(line.contains("d …"), "{w}: {line}");
    }
}

#[test]
fn a_d_with_no_row_to_delete_is_not_kept_for_one_that_appears() {
    let (_dir, mut app) = app();
    app.resize(80, 3);
    let mut term = Terminal::new(TestBackend::new(80, 3)).unwrap();
    term.draw(|f| draw(f, &app)).unwrap();
    assert!(app.selected().is_none(), "no room for a row");
    key(&mut app, 'd');
    assert!(!status(&mut app, 80).contains("delete"));
    assert!(deletes(&key(&mut app, 'd')).is_none());
}

#[test]
fn a_success_note_is_not_used_up_behind_the_line() {
    let (_dir, mut app) = app();
    key(&mut app, 'd');
    app.notice("Synthetic note");
    app.expire_message(now());
    app.expire_message(now() + TimeDelta::seconds(60));
    press(&mut app, KeyCode::Esc);
    assert!(status(&mut app, 100).contains("Synthetic note"));
}

#[test]
fn the_filter_title_does_not_give_esc_to_the_filter_while_d_waits() {
    let (_dir, mut app) = app();
    key(&mut app, '/');
    for c in "Synthetic".chars() {
        key(&mut app, c);
    }
    press(&mut app, KeyCode::Enter);
    let top = |app: &mut App| {
        app.resize(100, 24);
        let mut term = Terminal::new(TestBackend::new(100, 24)).unwrap();
        term.draw(|f| draw(f, app)).unwrap();
        let buf = term.backend().buffer().clone();
        (0..100)
            .map(|x| buf[(x, 0)].symbol().to_string())
            .collect::<String>()
    };
    assert!(top(&mut app).contains("Esc clear"));
    key(&mut app, 'd');
    assert!(!top(&mut app).contains("Esc clear"));
    press(&mut app, KeyCode::Esc);
    assert!(top(&mut app).contains("Esc clear"));
}

#[test]
fn a_frame_of_no_size_arms_no_d() {
    for (w, h) in [(80, 0), (0, 24)] {
        let (_dir, mut app) = app();
        status(&mut app, 80);
        app.resize(w, h);
        let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
        term.draw(|f| draw(f, &app)).unwrap();
        key(&mut app, 'd');
        assert!(deletes(&key(&mut app, 'd')).is_none(), "{w}x{h}");
    }
}
