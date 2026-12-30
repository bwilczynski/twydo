//! The keys named by the list picker and the status line fit what is selected and typed.
//! All content is synthetic.

use std::fs;
use std::path::PathBuf;

use chrono::TimeZone;
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use tdo::app::{App, Pane};
use tdo::ui::draw;
use twydo_core::config::Config;
use twydo_core::views::{Snapshot, View};

/// A vdir with the lists `alpha` and `beta`; `tasks` go into `alpha`.
fn app_with(tasks: &[(&str, &str)]) -> (tempfile::TempDir, App) {
    let dir = tempfile::tempdir().unwrap();
    for list in ["alpha", "beta"] {
        let at = dir.path().join(list);
        fs::create_dir(&at).unwrap();
        fs::write(at.join("displayname"), list).unwrap();
    }
    for (uid, props) in tasks {
        let body = format!(
            "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VTODO\r\nUID:{uid}\r\nSUMMARY:Synthetic {uid}\r\n\
             {props}END:VTODO\r\nEND:VCALENDAR\r\n"
        );
        fs::write(dir.path().join("alpha").join(format!("{uid}.ics")), body).unwrap();
    }
    let report = twydo_core::vdir::load(dir.path()).unwrap();
    let mut cfg = Config::with_vdir(PathBuf::from("unused"));
    cfg.timezone = Some("America/New_York".into());
    let now = chrono_tz::America::New_York
        .with_ymd_and_hms(2026, 11, 4, 10, 0, 0)
        .unwrap();
    let mut app = App::new(Snapshot::new(report, cfg), now);
    app.view = View::All;
    app.focus = Pane::Tasks;
    (dir, app)
}

const LEAF: (&str, &str) = ("leaf", "DUE;VALUE=DATE:20261105\r\n");

fn screen(app: &mut App, w: u16, h: u16) -> Vec<String> {
    app.resize(w, h);
    let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
    term.draw(|f| draw(f, app)).unwrap();
    let buf = term.backend().buffer().clone();
    (0..h)
        .map(|y| (0..w).map(|x| buf[(x, y)].symbol()).collect())
        .collect()
}

fn text(app: &mut App, w: u16) -> String {
    screen(app, w, 24).join("\n")
}

fn status(app: &mut App, w: u16) -> String {
    screen(app, w, 24).pop().unwrap()
}

fn press(app: &mut App, code: KeyCode) {
    app.handle_key(KeyEvent::new(code, KeyModifiers::NONE));
}

fn picker() -> (tempfile::TempDir, App) {
    let (dir, mut app) = app_with(&[LEAF]);
    screen(&mut app, 80, 24);
    press(&mut app, KeyCode::Char('m'));
    assert!(app.picker.is_some());
    (dir, app)
}

#[test]
fn the_picker_names_jk_until_a_filter_is_typed() {
    let (_dir, mut app) = picker();
    let t = text(&mut app, 80);
    assert!(
        t.contains("j/k move  / filter (j/k too)  Enter move here  Esc cancel"),
        "{t}"
    );
    press(&mut app, KeyCode::Char('b'));
    let t = text(&mut app, 80);
    assert!(t.contains("↑/↓ move  Enter move here  Esc cancel"), "{t}");
    assert!(!t.contains("j/k move  Enter"), "{t}");
    assert!(!t.contains("(j/k too)"), "{t}");
}

#[test]
fn slash_starts_a_filter_that_takes_j() {
    let (_dir, mut app) = picker();
    press(&mut app, KeyCode::Char('/'));
    let t = text(&mut app, 80);
    assert!(t.contains("↑/↓ move  Enter move here"), "{t}");
    press(&mut app, KeyCode::Char('j'));
    assert_eq!(app.picker.as_ref().unwrap().query, "j");
}

#[test]
fn a_filter_that_matches_nothing_says_so_and_how_to_leave() {
    let (_dir, mut app) = picker();
    press(&mut app, KeyCode::Char('b'));
    press(&mut app, KeyCode::Char('j'));
    let t = text(&mut app, 80);
    assert!(t.contains("no match"), "{t}");
    assert!(t.contains("Filter: bj"), "{t}");
    assert!(t.contains("Backspace edit  Esc cancel"), "{t}");
    assert!(!t.contains("Enter move here"), "{t}");
}

#[test]
fn a_narrow_picker_keeps_the_movement_keys_and_the_way_out() {
    let (_dir, mut app) = picker();
    let t = text(&mut app, 40);
    assert!(t.contains("j/k move  Enter select  Esc cancel"), "{t}");
    let t = text(&mut app, 30);
    assert!(t.contains("Esc cancel"), "{t}");
    press(&mut app, KeyCode::Char('b'));
    let t = text(&mut app, 40);
    assert!(t.contains("↑/↓ move  Enter select  Esc cancel"), "{t}");
}

#[test]
fn a_short_empty_picker_still_says_how_to_leave() {
    let (_dir, mut app) = picker();
    press(&mut app, KeyCode::Char('z'));
    let t = screen(&mut app, 80, 4).join("\n");
    assert!(t.contains("no match  Backspace edit  Esc cancel"), "{t}");
    assert!(t.contains("Filter: z"), "{t}");
    for (w, said) in [(16, "no match Esc"), (20, "no match  Esc")] {
        let t = screen(&mut app, w, 4).join("\n");
        assert!(t.contains(said), "{w}: {t}");
    }
}

#[test]
fn an_empty_picker_is_no_taller_than_its_filter_and_hint() {
    let (_dir, mut app) = picker();
    press(&mut app, KeyCode::Char('z'));
    let s = screen(&mut app, 80, 24);
    let top = s.iter().position(|l| l.contains("Move to")).unwrap();
    assert!(s[top + 1].contains("Filter: z"), "{s:?}");
    assert!(s[top + 2].contains("no match"), "{s:?}");
    assert!(s[top + 3].contains('╰'), "{s:?}");
}

#[test]
fn the_footer_tells_the_filter_from_the_search() {
    let (_dir, mut app) = app_with(&[LEAF]);
    let l = status(&mut app, 120);
    assert!(
        l.contains(
            "j/k move  x done  t today  ] +1d  o new  / filter  f search all  : cmd  ? help"
        ),
        "{l}"
    );
    let l = status(&mut app, 80);
    assert!(
        l.contains("j/k move  x done  t today  o new  / filter  f search all  : cmd  ? help"),
        "{l}"
    );
    app.focus = Pane::Sidebar;
    let l = status(&mut app, 120);
    assert!(l.contains("/ find"), "{l}");
    assert!(!l.contains("f search all"), "{l}");
}

const PARENT: [(&str, &str); 2] = [
    ("parent", "DUE;VALUE=DATE:20261105\r\n"),
    ("child", "RELATED-TO;RELTYPE=PARENT:parent\r\n"),
];

#[test]
fn a_parent_shows_how_to_open_it_and_add_to_it() {
    let (_dir, mut app) = app_with(&PARENT);
    for w in [80, 120] {
        let l = status(&mut app, w);
        assert!(l.contains("Enter expand  a subtask"), "{w}: {l}");
        assert!(l.contains("x done"), "{w}: {l}");
        assert!(l.contains("? help"), "{w}: {l}");
    }
    press(&mut app, KeyCode::Enter);
    let l = status(&mut app, 120);
    assert!(l.contains("Enter collapse  a subtask"), "{l}");
}

#[test]
fn a_leaf_names_neither_key_of_a_parent() {
    let (_dir, mut app) = app_with(&[LEAF]);
    let l = status(&mut app, 120);
    assert!(!l.contains("Enter"), "{l}");
    assert!(!l.contains("a subtask"), "{l}");
    assert!(!l.contains("X skip"), "{l}");
}

#[test]
fn a_repeat_with_another_occurrence_shows_skip() {
    let (_dir, mut app) = app_with(&[(
        "bill",
        "DUE;VALUE=DATE:20261105\r\nRRULE:FREQ=MONTHLY;BYMONTHDAY=5\r\n",
    )]);
    for w in [80, 120] {
        let l = status(&mut app, w);
        assert!(l.contains("X skip  x done"), "{w}: {l}");
    }
}

#[test]
fn the_last_occurrence_of_a_repeat_shows_no_skip() {
    let (_dir, mut app) = app_with(&[(
        "bill",
        "DUE;VALUE=DATE:20261105\r\nRRULE:FREQ=MONTHLY;BYMONTHDAY=5;COUNT=1\r\n",
    )]);
    let l = status(&mut app, 120);
    assert!(!l.contains("X skip"), "{l}");
}

#[test]
fn the_search_view_shows_the_keys_of_its_selected_parent() {
    let (_dir, mut app) = app_with(&PARENT);
    press(&mut app, KeyCode::Char('f'));
    for c in "Synthetic parent".chars() {
        press(&mut app, KeyCode::Char(c));
    }
    press(&mut app, KeyCode::Enter);
    let l = status(&mut app, 140);
    assert!(l.contains("Enter expand  a subtask"), "{l}");
    assert!(l.contains("f query  ^s save  / filter"), "{l}");
}

#[test]
fn a_very_narrow_line_keeps_the_keys_of_the_selected_task_and_help() {
    let (_dir, mut app) = app_with(&PARENT);
    let l = status(&mut app, 50);
    assert!(l.contains("Enter expand  a subtask"), "{l}");
    assert!(l.contains("? help"), "{l}");
}

#[test]
fn a_message_still_takes_the_place_of_the_hints() {
    let (_dir, mut app) = app_with(&PARENT);
    app.message = Some("synthetic refusal".into());
    let l = status(&mut app, 80);
    assert!(l.contains("synthetic refusal"), "{l}");
    assert!(!l.contains("a subtask"), "{l}");
}

#[test]
fn an_empty_view_names_no_key_of_a_task() {
    let (_dir, mut app) = app_with(&[LEAF]);
    app.view = View::Done;
    let l = status(&mut app, 120);
    for key in ["x done", "t today", "] +1d"] {
        assert!(!l.contains(key), "{l}");
    }
    assert!(l.contains("j/k move  o new  / filter"), "{l}");
}

#[test]
fn a_read_only_task_names_no_key_that_writes_it() {
    let (_dir, mut app) = app_with(&[("orphan", "RELATED-TO;RELTYPE=PARENT:gone\r\n")]);
    let l = status(&mut app, 120);
    for key in ["x done", "t today", "] +1d"] {
        assert!(!l.contains(key), "{l}");
    }
}

#[test]
fn a_completed_task_offers_to_reopen_it() {
    let (_dir, mut app) =
        app_with(&[("old", "STATUS:COMPLETED\r\nCOMPLETED:20261103T120000Z\r\n")]);
    app.view = View::Done;
    let l = status(&mut app, 120);
    assert!(l.contains("x reopen"), "{l}");
    assert!(!l.contains("x done"), "{l}");
}

#[test]
fn an_empty_search_offers_nothing_to_save() {
    let (_dir, mut app) = app_with(&[LEAF]);
    press(&mut app, KeyCode::Char('f'));
    press(&mut app, KeyCode::Enter);
    assert_eq!(app.view, View::Search);
    let l = status(&mut app, 120);
    assert!(l.contains("f query"), "{l}");
    assert!(!l.contains("^s save"), "{l}");
}
