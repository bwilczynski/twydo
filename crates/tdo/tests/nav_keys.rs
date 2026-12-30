//! Arrows mirror `h j k l`, `Shift+Tab` cycles the panes backwards and `q` quits, all only in
//! the ordinary main view. All content is synthetic.

use std::fs;
use std::path::PathBuf;

use chrono::{DateTime, TimeZone};
use chrono_tz::Tz;
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use tdo::app::{App, Mode, Outcome, Pane};
use tdo::ui::draw;
use twydo_core::config::Config;
use twydo_core::views::{Snapshot, View};

fn now() -> DateTime<Tz> {
    chrono_tz::America::New_York
        .with_ymd_and_hms(2026, 11, 4, 10, 0, 0)
        .unwrap()
}

/// The list `alpha` holding two tasks, open in All with Tasks focused.
fn app() -> (tempfile::TempDir, App) {
    app_where("")
}

/// The same, with `two` given `props`.
fn app_where(props: &str) -> (tempfile::TempDir, App) {
    let dir = tempfile::tempdir().unwrap();
    let at = dir.path().join("alpha");
    fs::create_dir(&at).unwrap();
    fs::write(at.join("displayname"), "alpha").unwrap();
    for uid in ["one", "two"] {
        let body = format!(
            "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VTODO\r\nUID:{uid}\r\n\
             SUMMARY:Synthetic {uid}\r\nDESCRIPTION:a\\nb\\nc\\nd\\ne\\nf\\ng\\nh\\ni\\nj\r\n\
             {}END:VTODO\r\nEND:VCALENDAR\r\n",
            if uid == "two" { props } else { "" }
        );
        fs::write(at.join(format!("{uid}.ics")), body).unwrap();
    }
    let report = twydo_core::vdir::load(dir.path()).unwrap();
    let mut cfg = Config::with_vdir(PathBuf::from("unused"));
    cfg.timezone = Some("America/New_York".into());
    let mut app = App::new(Snapshot::new(report, cfg), now());
    app.view = View::All;
    app.focus = Pane::Tasks;
    frame(&mut app, 120);
    (dir, app)
}

fn frame(app: &mut App, w: u16) -> String {
    frame_of(app, w, 24)
}

fn frame_of(app: &mut App, w: u16, h: u16) -> String {
    app.resize(w, h);
    let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
    term.draw(|f| draw(f, app)).unwrap();
    let buf = term.backend().buffer().clone();
    (0..h)
        .flat_map(|y| (0..w).map(move |x| (x, y)))
        .map(|at| buf[at].symbol())
        .collect()
}

fn with(app: &mut App, code: KeyCode, mods: KeyModifiers) -> Outcome {
    app.handle_key(KeyEvent::new(code, mods))
}

fn press(app: &mut App, code: KeyCode) -> Outcome {
    with(app, code, KeyModifiers::NONE)
}

fn key(app: &mut App, c: char) -> Outcome {
    press(app, KeyCode::Char(c))
}

fn quits(o: Outcome) -> bool {
    matches!(o, Outcome::Quit)
}

#[test]
fn up_and_down_move_in_tasks_and_the_sidebar_as_k_and_j_do() {
    let (_dir, mut app) = app();
    press(&mut app, KeyCode::Down);
    assert_eq!(app.cursor, 1);
    press(&mut app, KeyCode::Up);
    assert_eq!(app.cursor, 0);

    app.focus = Pane::Sidebar;
    app.sidebar_cursor = 0;
    press(&mut app, KeyCode::Down);
    assert_eq!(app.sidebar_cursor, 1);
    let opened = app.view.clone();
    press(&mut app, KeyCode::Up);
    assert_eq!(app.sidebar_cursor, 0);
    assert_ne!(app.view, opened);
}

#[test]
fn up_and_down_scroll_details() {
    let (_dir, mut app) = app();
    frame_of(&mut app, 120, 10);
    app.focus = Pane::Details;
    press(&mut app, KeyCode::Down);
    assert_eq!(app.details_offset(), 1);
    press(&mut app, KeyCode::Up);
    assert_eq!(app.details_offset(), 0);
    assert_eq!(app.cursor, 0);
}

#[test]
fn left_and_right_move_between_panes_on_both_sides_of_the_details_width() {
    use Pane::{Details, Sidebar, Tasks};
    for (w, last) in [(120, Details), (100, Tasks)] {
        let (_dir, mut app) = app();
        frame(&mut app, w);
        app.focus = Sidebar;
        for want in [Tasks, last] {
            press(&mut app, KeyCode::Right);
            assert_eq!(app.focus, want, "right at {w}");
        }
        app.focus = last;
        let back: &[Pane] = if last == Details {
            &[Tasks, Sidebar, Sidebar]
        } else {
            &[Sidebar, Sidebar]
        };
        for want in back {
            press(&mut app, KeyCode::Left);
            assert_eq!(app.focus, *want, "left at {w}");
        }
    }
}

#[test]
fn shift_tab_cycles_the_visible_panes_backwards() {
    use Pane::{Details, Sidebar, Tasks};
    let cases: [(u16, &[Pane]); 2] = [
        (110, &[Details, Tasks, Sidebar, Details]),
        (109, &[Tasks, Sidebar, Tasks]),
    ];
    for (w, order) in cases {
        let (_dir, mut app) = app();
        frame(&mut app, w);
        app.focus = Sidebar;
        for want in order {
            with(&mut app, KeyCode::BackTab, KeyModifiers::SHIFT);
            assert_eq!(app.focus, *want, "at {w}");
        }
    }
}

#[test]
fn arrows_with_a_modifier_are_not_the_letters() {
    let (_dir, mut app) = app();
    for mods in [
        KeyModifiers::ALT,
        KeyModifiers::CONTROL,
        KeyModifiers::SHIFT,
        KeyModifiers::SUPER,
    ] {
        with(&mut app, KeyCode::Down, mods);
        with(&mut app, KeyCode::Left, mods);
        assert_eq!((app.cursor, app.focus), (0, Pane::Tasks), "{mods:?}");
    }
}

#[test]
fn an_arrow_ends_a_waiting_d_as_any_key_does() {
    let (_dir, mut app) = app();
    key(&mut app, 'd');
    press(&mut app, KeyCode::Down);
    assert!(matches!(key(&mut app, 'd'), Outcome::Continue));
}

#[test]
fn q_quits_from_each_pane_and_so_do_colon_q_and_ctrl_c() {
    let (_dir, mut app) = app();
    for pane in [Pane::Sidebar, Pane::Tasks, Pane::Details] {
        app.focus = pane;
        assert!(quits(key(&mut app, 'q')), "{pane:?}");
    }
    key(&mut app, ':');
    assert!(!quits(key(&mut app, 'q')));
    assert!(quits(press(&mut app, KeyCode::Enter)));
    let (_dir, mut app) = self::app();
    assert!(quits(with(
        &mut app,
        KeyCode::Char('c'),
        KeyModifiers::CONTROL
    )));
}

#[test]
fn q_with_a_modifier_does_not_quit() {
    let (_dir, mut app) = app();
    for mods in [
        KeyModifiers::ALT,
        KeyModifiers::CONTROL,
        KeyModifiers::SUPER,
    ] {
        assert!(!quits(with(&mut app, KeyCode::Char('q'), mods)), "{mods:?}");
    }
}

#[test]
fn q_does_not_quit_from_panels_prompts_forms_or_pickers() {
    for open in [
        "?",
        "/",
        ":",
        "f",
        "i",
        "o",
        "m",
        ":errors\n",
        ":conflicts\n",
    ] {
        let (_dir, mut app) = app();
        for c in open.chars() {
            match c {
                '\n' => press(&mut app, KeyCode::Enter),
                c => key(&mut app, c),
            };
        }
        assert!(!quits(key(&mut app, 'q')), "{open:?}");
    }
    let (_dir, mut app) = app();
    app.focus = Pane::Sidebar;
    app.sidebar_cursor = app
        .sidebar_items()
        .iter()
        .position(|v| *v == View::List("alpha".into()))
        .unwrap();
    key(&mut app, 'm');
    assert!(!quits(key(&mut app, 'q')), "moving a list");
    press(&mut app, KeyCode::Esc);
    assert_eq!(app.mode, Mode::Normal);
}

/// An app where `two` is an open subtask of `one`, which is selected.
fn parent() -> (tempfile::TempDir, App) {
    let (dir, mut app) = app_where("RELATED-TO;RELTYPE=PARENT:one\r\n");
    app.cursor = 0;
    assert_eq!(
        app.selected().map(|i| app.snapshot.tasks[i].uid.as_str()),
        Some("one")
    );
    frame(&mut app, 120);
    (dir, app)
}

#[test]
fn q_dismisses_a_question_about_the_task_instead_of_quitting() {
    for keys in [&['x'][..], &['d', 'd']] {
        let (_dir, mut app) = parent();
        for &c in keys {
            key(&mut app, c);
        }
        assert!(frame(&mut app, 120).contains('?'), "{keys:?}");
        assert!(!quits(key(&mut app, 'q')), "{keys:?}");
        assert_eq!(app.message, None);
        assert!(quits(key(&mut app, 'q')));
    }
}

#[test]
fn q_drops_a_waiting_d_instead_of_quitting() {
    let (_dir, mut app) = app();
    key(&mut app, 'd');
    assert!(!quits(key(&mut app, 'q')));
    assert!(!frame(&mut app, 120).contains("delete task"));
    assert!(quits(key(&mut app, 'q')));
}

#[test]
fn q_in_a_confirmation_does_not_quit() {
    let (_dir, mut app) = app();
    app.focus = Pane::Sidebar;
    app.sidebar_cursor = app
        .sidebar_items()
        .iter()
        .position(|v| *v == View::List("alpha".into()))
        .unwrap();
    for c in ['d', 'd'] {
        key(&mut app, c);
    }
    assert!(!quits(key(&mut app, 'q')));
}

#[test]
fn q_pressed_while_a_question_or_a_d_was_shown_never_quits() {
    // The question is replaced by a message, or dropped by a reload, after the frame.
    let (_dir, mut app) = parent();
    key(&mut app, 'x');
    let drawn = app.drawn();
    app.sync_finished("Synthetic sync failure".into());
    let k = KeyEvent::new(KeyCode::Char('q'), KeyModifiers::NONE);
    assert!(!quits(app.key_drawn(k, now(), &drawn)));
    assert_eq!(app.message.as_deref(), Some("Synthetic sync failure"));

    for keys in [&['x'][..], &['d']] {
        let (_dir, mut app) = parent();
        for &c in keys {
            key(&mut app, c);
        }
        let drawn = app.drawn();
        app.reload(parent().1.snapshot);
        assert!(!quits(app.key_drawn(k, now(), &drawn)), "{keys:?}");
    }
}

#[test]
fn q_typed_before_a_closed_panel_left_the_screen_does_not_quit() {
    let (_dir, mut app) = app();
    key(&mut app, '?');
    let drawn = app.drawn();
    press(&mut app, KeyCode::Esc);
    let k = KeyEvent::new(KeyCode::Char('q'), KeyModifiers::NONE);
    assert!(!quits(app.key_drawn(k, now(), &drawn)));
}
