//! A character typed with Alt, or with another modifier nothing binds, is no command and no
//! answer. The keys are events, so no terminal encoding is involved. All content is synthetic.

use std::path::PathBuf;

use chrono::{DateTime, TimeZone};
use chrono_tz::Tz;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use tdo::app::{App, Mode, Outcome, Pane};
use tdo::write::Request;
use twydo_core::config::Config;
use twydo_core::edit::Op;
use twydo_core::views::{Snapshot, View};

const NY: Tz = chrono_tz::America::New_York;

const UNBOUND: [KeyModifiers; 5] = [
    KeyModifiers::ALT,
    KeyModifiers::SUPER,
    KeyModifiers::META,
    KeyModifiers::HYPER,
    KeyModifiers::CONTROL.union(KeyModifiers::ALT),
];

fn now() -> DateTime<Tz> {
    NY.with_ymd_and_hms(2026, 11, 4, 10, 0, 0).unwrap()
}

fn with(c: char, mods: KeyModifiers) -> KeyEvent {
    KeyEvent::new(KeyCode::Char(c), mods)
}

fn key(c: char) -> KeyEvent {
    with(c, KeyModifiers::NONE)
}

fn alt(c: char) -> KeyEvent {
    with(c, KeyModifiers::ALT)
}

fn shift(c: char) -> KeyEvent {
    with(c, KeyModifiers::SHIFT)
}

fn ctrl(c: char) -> KeyEvent {
    with(c, KeyModifiers::CONTROL)
}

fn code(c: KeyCode) -> KeyEvent {
    KeyEvent::new(c, KeyModifiers::NONE)
}

fn app() -> App {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/data/standard-vdir");
    let report = twydo_core::vdir::load(&root).unwrap();
    let mut cfg = Config::with_vdir(PathBuf::from("unused"));
    cfg.timezone = Some("America/New_York".into());
    App::new(Snapshot::new(report, cfg), now())
}

/// The All view with the task called `title` selected.
fn on(title: &str) -> App {
    let mut a = app();
    a.handle_key(key('3'));
    a.cursor = a
        .visible_rows()
        .iter()
        .position(|r| a.snapshot.tasks[r.task].summary == title)
        .unwrap();
    a
}

/// A parent with two open subtasks.
fn on_parent() -> App {
    on("Prepare tax return")
}

fn op(out: Outcome) -> Op {
    match out {
        Outcome::Write(Request::Apply(op)) => op,
        other => panic!("no write: {other:?}"),
    }
}

/// Every command that writes, and each first half of a sequence.
const COMMANDS: &str = "xX tT[]{}cduJK";

#[test]
fn a_modified_character_writes_nothing() {
    for mods in UNBOUND {
        for c in COMMANDS.chars() {
            let mut a = on("Prepare tax return");
            for _ in 0..2 {
                let out = a.handle_key(with(c, mods));
                assert_eq!(out, Outcome::Continue, "{mods:?} {c:?}");
            }
            assert_eq!(a.message, None, "{mods:?} {c:?}");
        }
    }
}

#[test]
fn a_modified_d_is_neither_half_of_dd() {
    for keys in [
        [alt('d'), alt('d')],
        [key('d'), alt('d')],
        [alt('d'), key('d')],
    ] {
        let mut a = on("Prepare tax return");
        for k in keys {
            assert_eq!(a.handle_key(k), Outcome::Continue, "{keys:?}");
        }
        assert_eq!(a.message, None, "{keys:?}");
    }
}

#[test]
fn a_modified_character_answers_no_parent_prompt() {
    for (ask, answers) in [
        (vec!['x'], vec!['x', ' ', 'X']),
        (vec!['X'], vec!['X']),
        (vec!['d', 'd'], vec!['d']),
    ] {
        for answer in answers {
            for mods in UNBOUND {
                let mut a = on_parent();
                for c in &ask {
                    a.handle_key(key(*c));
                }
                assert!(a.message.is_some(), "{ask:?}");
                let out = a.handle_key(with(answer, mods));
                assert_eq!(out, Outcome::Continue, "{ask:?} {mods:?} {answer:?}");
                assert_eq!(a.message, None, "{ask:?} {mods:?} {answer:?}");
                // The question is gone: the plain answer now starts over.
                let out = a.handle_key(key(answer));
                assert_eq!(out, Outcome::Continue, "{ask:?} {mods:?} {answer:?}");
            }
        }
    }
}

#[test]
fn a_modified_key_ends_a_pair() {
    let mut a = on("Prepare tax return");
    a.handle_key(key('G'));
    let bottom = a.cursor;
    for k in [key('g'), alt('g'), key('g')] {
        a.handle_key(k);
        assert_eq!(a.cursor, bottom, "{k:?}");
    }
}

#[test]
fn a_modified_character_moves_and_opens_nothing() {
    for mods in UNBOUND {
        let mut a = on("Prepare tax return");
        let before = (a.cursor, a.focus, a.view.clone(), a.mode);
        for c in "jkGghl012345/fnN:?oOaiArF#m<<>>q".chars() {
            assert_eq!(a.handle_key(with(c, mods)), Outcome::Continue);
            assert_eq!(
                (a.cursor, a.focus, a.view.clone(), a.mode),
                before,
                "{mods:?} {c:?}"
            );
        }
        assert!(a.form.is_none() && a.picker.is_none() && a.new_row.is_none());
        assert!(!a.show_help);
    }
}

#[test]
fn a_modified_character_leaves_the_sidebar_alone() {
    let mut a = app();
    a.focus = Pane::Sidebar;
    a.sidebar_cursor = a
        .sidebar_items()
        .iter()
        .position(|v| matches!(v, View::List(_)))
        .unwrap();
    for c in "ddoim/l".chars() {
        assert_eq!(a.handle_key(alt(c)), Outcome::Continue);
    }
    assert!(a.list_form.is_none() && a.list_move.is_none() && a.confirmation.is_none());
    assert_eq!((a.focus, a.mode), (Pane::Sidebar, Mode::Normal));
}

#[test]
fn a_control_key_nothing_binds_is_no_plain_one() {
    let mut a = app();
    a.focus = Pane::Sidebar;
    a.sidebar_cursor = a
        .sidebar_items()
        .iter()
        .rposition(|v| matches!(v, View::List(_)))
        .unwrap();
    a.handle_key(key('m'));
    let order = a.list_move.as_ref().unwrap().order.clone();
    for k in [ctrl('j'), ctrl('k'), ctrl('G'), alt('j'), alt('G')] {
        a.handle_key(k);
        assert_eq!(a.list_move.as_ref().unwrap().order, order, "{k:?}");
    }
}

#[test]
fn plain_shifted_and_control_keys_still_work() {
    let uid = |a: &App| a.snapshot.tasks[a.selected().unwrap()].uid.clone();
    let mut a = on_parent();
    let parent = uid(&a);
    a.handle_key(key('x'));
    assert_eq!(
        op(a.handle_key(key('x'))),
        Op::Complete {
            uid: parent.clone()
        }
    );
    a.handle_key(shift('X'));
    assert_eq!(
        op(a.handle_key(shift('X'))),
        Op::Cancel {
            uid: parent.clone()
        }
    );
    a.handle_key(key('d'));
    a.handle_key(key('d'));
    assert_eq!(op(a.handle_key(key('d'))), Op::Delete { uid: parent });
    assert!(matches!(a.handle_key(shift('}')), Outcome::Write(_)));
    a.handle_key(shift('?'));
    assert!(a.show_help);
    a.handle_key(shift('?'));
    a.handle_key(shift(':'));
    assert_eq!(a.mode, Mode::Command);
    a.handle_key(code(KeyCode::Esc));
    assert_eq!(a.handle_key(ctrl('r')), Outcome::Write(Request::Redo));
    a.page = 1;
    let at = a.cursor;
    a.handle_key(ctrl('d'));
    assert_eq!(a.cursor, at + 1);
    a.handle_key(ctrl('u'));
    assert_eq!(a.cursor, at);
    assert_eq!(a.handle_key(ctrl('c')), Outcome::Quit);
}

#[test]
fn text_fields_keep_word_movement() {
    for open in [':', '/', 'f', 'i', 'o'] {
        let mut a = on("Prepare tax return");
        a.handle_key(key(open));
        if open == 'i' || open == 'o' {
            // Past whatever the field holds.
            a.handle_key(ctrl('u'));
        }
        for c in "one two".chars() {
            a.handle_key(key(c));
        }
        for k in [alt('b'), key('X'), alt('f'), key('Y')] {
            a.handle_key(k);
        }
        let text = match open {
            ':' | '/' => a.input.clone(),
            'f' => a.query.text.clone(),
            'i' => a.form.as_ref().unwrap().title.clone(),
            _ => a.new_row.as_ref().unwrap().title.clone(),
        };
        assert_eq!(text, "one XtwoY", "{open:?}");
    }
}

#[test]
fn a_modified_character_says_nothing_about_a_row_that_changed() {
    let mut a = on("Prepare tax return");
    let drawn = a.drawn();
    a.cursor = 0;
    a.message = Some("synced".into());
    for c in ['x', 'd'] {
        assert_eq!(a.key_drawn(alt(c), now(), &drawn), Outcome::Continue);
        assert_eq!(a.message.as_deref(), Some("synced"), "{c:?}");
    }
}
