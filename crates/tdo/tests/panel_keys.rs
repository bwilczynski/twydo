//! The `:errors` and `:conflicts` panels own the keys: what they do not take changes nothing
//! behind them. All content is synthetic.

mod common;

use std::path::PathBuf;

use chrono::{DateTime, TimeZone};
use chrono_tz::Tz;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use tdo::app::{App, Mode, Outcome, Pane};
use twydo_core::config::Config;
use twydo_core::conflicts::{Conflict, ConflictKind, ConflictState, Side};
use twydo_core::sync::resolve::Keep;
use twydo_core::views::{Snapshot, View};

const NY: Tz = chrono_tz::America::New_York;

const ERRORS: &str = ":errors";
const CONFLICTS: &str = ":conflicts";

fn now() -> DateTime<Tz> {
    NY.with_ymd_and_hms(2026, 11, 4, 10, 0, 0).unwrap()
}

fn key(c: char) -> KeyEvent {
    KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE)
}

fn code(c: KeyCode) -> KeyEvent {
    KeyEvent::new(c, KeyModifiers::NONE)
}

fn ctrl(c: char) -> KeyEvent {
    KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL)
}

fn conflict(id: &str) -> Conflict {
    Conflict {
        operation: None,
        id: id.into(),
        uid: id.into(),
        collection: "c".into(),
        path: "c/x.ics".into(),
        kind: ConflictKind::BothChanged,
        held: true,
        vdir_holds: Side::Local,
        detected: chrono::Utc.with_ymd_and_hms(2026, 11, 1, 0, 0, 0).unwrap(),
        state: ConflictState::Open,
        choice: None,
        resolved: None,
        resolved_by: None,
        earlier: Vec::new(),
        local: None,
        remote: None,
        storage: Default::default(),
    }
}

/// The All view with its first task selected; `populated` gives both panels two entries.
fn app(populated: bool) -> App {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/data/standard-vdir");
    let mut report = twydo_core::vdir::load(&root).unwrap();
    report.errors.clear();
    if populated {
        for name in ["a", "b"] {
            report.errors.push((
                PathBuf::from(format!("bills/{name}.ics")),
                "synthetic parse error".into(),
            ));
        }
    }
    let mut cfg = Config::with_vdir(PathBuf::from("unused"));
    cfg.timezone = Some("America/New_York".into());
    let mut a = App::new(Snapshot::new(report, cfg), now());
    if populated {
        a.set_sync(Some(common::client_sync(&twydo_core::sync::SyncSummary {
            status: Default::default(),
            pending: 0,
            conflicts: vec![conflict("a"), conflict("b")],
            off: false,
            queued: 0,
        })));
    }
    a.view = View::All;
    a.focus = Pane::Tasks;
    a
}

fn run(a: &mut App, command: &str) {
    for c in command.chars() {
        a.handle_key(key(c));
    }
    a.handle_key(code(KeyCode::Enter));
}

fn is_open(a: &App, panel: &str) -> bool {
    match panel {
        ERRORS => a.show_errors,
        _ => a.show_conflicts,
    }
}

/// What a key behind a panel must leave alone.
fn behind(a: &App) -> impl PartialEq + std::fmt::Debug + use<> {
    (
        (a.view.clone(), a.focus, a.mode, a.cursor, a.sidebar_cursor),
        (a.selected(), a.details_offset(), a.search.clone()),
        (a.form.is_some(), a.picker.is_some(), a.new_row.is_some()),
        (a.confirmation.is_some(), a.message.clone()),
    )
}

/// Keys neither panel takes.
fn unhandled() -> Vec<KeyEvent> {
    let mut keys: Vec<KeyEvent> = "AFxX tT[]{}ddduimoOaJK>><<#0123456789hnNggGv/sq"
        .chars()
        .map(key)
        .collect();
    keys.extend([KeyCode::Enter, KeyCode::Tab, KeyCode::BackTab].map(code));
    keys.extend(['r', 's', 'd', 'u'].map(ctrl));
    keys
}

#[test]
fn a_panel_leaves_what_is_behind_it_alone() {
    for panel in [ERRORS, CONFLICTS] {
        for populated in [false, true] {
            for focus in [Pane::Tasks, Pane::Details, Pane::Sidebar] {
                let mut a = app(populated);
                a.handle_key(key('j'));
                a.focus = focus;
                run(&mut a, panel);
                let before = behind(&a);
                let mut keys = unhandled();
                // `/` in the sidebar is one of the panel's commands.
                if focus == Pane::Sidebar {
                    keys.retain(|k| k.code != KeyCode::Char('/'));
                }
                // With nothing to choose, the choice keys do nothing either.
                if panel == ERRORS || !populated {
                    keys.extend("lrc".chars().map(key));
                }
                if panel == CONFLICTS {
                    keys.extend([KeyCode::Up, KeyCode::Down].map(code));
                }
                for k in keys {
                    let case = format!("{panel}, populated: {populated}, {focus:?}, {k:?}");
                    assert_eq!(a.handle_key(k), Outcome::Continue, "{case}");
                    assert_eq!(behind(&a), before, "{case}");
                    assert!(is_open(&a, panel), "{case}");
                }
            }
        }
    }
}

#[test]
fn half_a_key_pair_does_not_outlive_its_panel() {
    for panel in [ERRORS, CONFLICTS] {
        let mut a = app(true);
        run(&mut a, panel);
        a.handle_key(key('d'));
        a.handle_key(code(KeyCode::Esc));
        assert_eq!(a.handle_key(key('d')), Outcome::Continue, "{panel}");
    }
}

#[test]
fn esc_closes_the_panel_and_keeps_the_filter() {
    for panel in [ERRORS, CONFLICTS] {
        let mut a = app(true);
        for c in "/a".chars() {
            a.handle_key(key(c));
        }
        a.handle_key(code(KeyCode::Enter));
        a.focus = Pane::Details;
        run(&mut a, panel);
        a.handle_key(code(KeyCode::Esc));
        assert!(!is_open(&a, panel), "{panel}");
        assert_eq!(a.search.as_deref(), Some("a"), "{panel}");
        assert_eq!(a.focus, Pane::Details, "{panel}");
        a.handle_key(code(KeyCode::Esc));
        assert_eq!(a.search, None, "{panel}");
    }
}

#[test]
fn opening_one_panel_closes_the_other() {
    for (first, second) in [(ERRORS, CONFLICTS), (CONFLICTS, ERRORS)] {
        let mut a = app(true);
        run(&mut a, first);
        run(&mut a, second);
        assert!(!is_open(&a, first), "{second} over {first}");
        assert!(is_open(&a, second), "{second} over {first}");
    }
}

#[test]
fn a_panel_keeps_its_own_commands() {
    for panel in [ERRORS, CONFLICTS] {
        let mut a = app(true);
        run(&mut a, panel);
        assert_eq!(a.handle_key(ctrl('c')), Outcome::Quit, "{panel}");
        a.handle_key(key('?'));
        assert!(a.show_help, "{panel}");
        a.handle_key(code(KeyCode::Esc));
        assert!(is_open(&a, panel), "{panel}");
        a.handle_key(key(':'));
        assert_eq!(a.mode, Mode::Command, "{panel}");
        a.handle_key(code(KeyCode::Esc));
        assert!(is_open(&a, panel), "{panel}");
        // The command that opened it closes it.
        run(&mut a, panel);
        assert!(!is_open(&a, panel), "{panel}");
    }
}

#[test]
fn the_errors_panel_scrolls() {
    let mut a = app(true);
    run(&mut a, ERRORS);
    for k in [key('j'), code(KeyCode::Down)] {
        a.handle_key(k);
    }
    assert_eq!(a.errors_scroll, 2);
    for k in [key('k'), code(KeyCode::Up)] {
        a.handle_key(k);
    }
    assert_eq!(a.errors_scroll, 0);
}

#[test]
fn the_conflicts_panel_chooses_for_the_conflict_under_its_cursor() {
    let mut a = app(true);
    run(&mut a, CONFLICTS);
    a.handle_key(key('j'));
    for (c, keep) in [
        ('l', Keep::Local),
        ('r', Keep::Remote),
        ('c', Keep::Current),
    ] {
        let id = "b".into();
        assert_eq!(a.handle_key(key(c)), Outcome::Resolve { id, keep });
    }
}

#[test]
fn an_unhandled_key_says_nothing_about_a_row_that_changed_behind_the_panel() {
    for panel in [ERRORS, CONFLICTS] {
        let mut a = app(true);
        run(&mut a, panel);
        let drawn = a.drawn();
        a.cursor = 1;
        for k in [key('x'), key('A'), code(KeyCode::Enter)] {
            assert_eq!(a.key_drawn(k, now(), &drawn), Outcome::Continue);
            assert_eq!(a.message, None, "{panel}, {k:?}");
        }
    }
}

#[test]
fn a_modified_character_is_no_panel_command() {
    let mut a = app(true);
    run(&mut a, CONFLICTS);
    let alt = |c| KeyEvent::new(KeyCode::Char(c), KeyModifiers::ALT);
    for c in "lrcj:?fq".chars() {
        assert_eq!(a.handle_key(alt(c)), Outcome::Continue, "{c:?}");
        assert!(a.show_conflicts && !a.show_help, "{c:?}");
        assert_eq!(a.mode, Mode::Normal, "{c:?}");
    }
    assert_eq!(a.conflict_cursor, 0);
}
