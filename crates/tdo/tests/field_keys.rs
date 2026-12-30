//! The direct keys of the card's Due, Start and Notes: `D`, `S` and `e`. All content is
//! synthetic.

use std::path::PathBuf;

use chrono::{DateTime, TimeZone};
use chrono_tz::Tz;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use tdo::app::{App, Mode, Outcome, Pane};
use tdo::form::Field;
use tdo::write::Request;
use twydo_core::config::{Config, StorageFormat};
use twydo_core::edit::Op;
use twydo_core::views::{Snapshot, View};

const NY: Tz = chrono_tz::America::New_York;

fn now() -> DateTime<Tz> {
    NY.with_ymd_and_hms(2026, 11, 4, 10, 0, 0).unwrap()
}

fn key(c: char) -> KeyEvent {
    KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE)
}

fn code(c: KeyCode) -> KeyEvent {
    KeyEvent::new(c, KeyModifiers::NONE)
}

fn type_str(a: &mut App, s: &str) {
    for c in s.chars() {
        a.handle_key(key(c));
    }
}

/// A parent with one subtask, a plain task and a repeating one, each with notes.
const TASKS: &[(&str, &str)] = &[
    ("parent", ""),
    ("sub", "RELATED-TO;RELTYPE=PARENT:parent\r\n"),
    ("plain", ""),
    (
        "repeating",
        "DUE;VALUE=DATE:20261104\r\nRRULE:FREQ=WEEKLY\r\n",
    ),
];

fn snapshot() -> Snapshot {
    let mut report = twydo_core::vdir::LoadReport::default();
    for (uid, extra) in TASKS {
        let raw = format!(
            "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VTODO\r\nUID:{uid}\r\nSUMMARY:Task {uid}\r\n\
             DESCRIPTION:notes of {uid}\r\n{extra}END:VTODO\r\nEND:VCALENDAR\r\n"
        );
        let cal = twydo_core::ical::parse(raw.as_bytes()).unwrap();
        let path = PathBuf::from(format!("list1/{uid}.ics"));
        report
            .tasks
            .extend(twydo_core::model::tasks_from_calendar(&cal, "list1", &path));
        report.sources.insert(path, raw.into_bytes());
    }
    report.collections.push(twydo_core::vdir::Collection {
        id: "list1".into(),
        path: "list1".into(),
        display_name: Some("Synthetic list1".into()),
        color: None,
        order: None,
    });
    let mut cfg = Config::with_vdir(PathBuf::from("unused"));
    cfg.timezone = Some("America/New_York".into());
    cfg.storage.format = StorageFormat::New;
    Snapshot::new(report, cfg)
}

/// The All view with `uid` selected.
fn app_on(uid: &str) -> App {
    let mut a = App::new(snapshot(), now());
    a.view = View::All;
    a.focus = Pane::Tasks;
    let rows = a.visible_rows();
    if rows.iter().all(|r| a.snapshot.tasks[r.task].uid != uid) {
        // A subtask: open its parent first.
        select(&mut a, "parent");
        a.handle_key(code(KeyCode::Enter));
    }
    select(&mut a, uid);
    a
}

fn select(a: &mut App, uid: &str) {
    let rows = a.visible_rows();
    a.cursor = rows
        .iter()
        .position(|r| a.snapshot.tasks[r.task].uid == uid)
        .unwrap_or_else(|| panic!("no row {uid}"));
}

fn card(a: &App) -> (&str, Option<Field>) {
    let f = a.form.as_ref().expect("a card");
    (f.uid.as_deref().unwrap(), f.focus())
}

#[test]
fn d_and_s_open_the_card_on_due_and_start() {
    for pane in [Pane::Tasks, Pane::Details] {
        for uid in ["parent", "sub", "plain", "repeating"] {
            for (c, field) in [('D', Field::Due), ('S', Field::Start)] {
                let mut a = app_on(uid);
                a.focus = pane;
                assert_eq!(a.handle_key(key(c)), Outcome::Continue);
                assert_eq!(card(&a), (uid, Some(field)), "{c} on {uid}");
                assert_eq!(a.mode, Mode::Insert);
                // Opening alone leaves nothing to save.
                assert!(!a.form.as_ref().unwrap().is_dirty());
                assert_eq!(a.handle_key(code(KeyCode::Enter)), Outcome::Continue);
                assert!(a.form.is_none());
            }
        }
    }
}

#[test]
fn e_opens_the_editor_from_the_card_and_saves_nothing() {
    for pane in [Pane::Tasks, Pane::Details] {
        for uid in ["parent", "sub", "plain", "repeating"] {
            let mut a = app_on(uid);
            a.focus = pane;
            assert_eq!(
                a.handle_key(key('e')),
                Outcome::EditNotes(format!("notes of {uid}"))
            );
            assert_eq!(card(&a), (uid, Some(Field::Notes)));
            assert_eq!(a.mode, Mode::Insert);
            a.notes_edited(Ok("new notes".into()));
            assert_eq!(card(&a), (uid, Some(Field::Notes)));
            assert_eq!(a.form.as_ref().unwrap().notes, "new notes");
            // Saving is a step of its own.
            let out = a.handle_key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL));
            assert!(
                matches!(out, Outcome::Write(Request::Apply(Op::Save { .. }))),
                "{uid}: {out:?}"
            );
        }
    }
}

#[test]
fn an_editor_that_changes_nothing_leaves_a_card_that_closes_at_once() {
    let mut a = app_on("plain");
    a.handle_key(key('e'));
    a.notes_edited(Ok("notes of plain".into()));
    assert_eq!(a.handle_key(code(KeyCode::Esc)), Outcome::Continue);
    assert!(a.form.is_none());
}

#[test]
fn notes_from_e_are_discarded_only_after_asking() {
    let mut a = app_on("plain");
    a.handle_key(key('e'));
    a.notes_edited(Ok("new notes".into()));
    a.handle_key(code(KeyCode::Esc));
    assert!(a.form.as_ref().unwrap().discarding);
    assert_eq!(a.handle_key(key('y')), Outcome::Continue);
    assert!(a.form.is_none());
}

#[test]
fn a_new_due_from_d_asks_which_occurrences() {
    let mut a = app_on("repeating");
    a.handle_key(key('D'));
    a.handle_key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
    type_str(&mut a, "2026-11-06");
    assert_eq!(a.handle_key(code(KeyCode::Enter)), Outcome::Continue);
    assert!(a.form.as_ref().unwrap().due_question.is_some());
}

#[test]
fn a_read_only_task_says_why_and_starts_no_editor() {
    for (c, field) in [('D', Field::Due), ('S', Field::Start), ('e', Field::Notes)] {
        let mut a = app_on("plain");
        let i = a.snapshot.find("plain").unwrap();
        a.snapshot.tasks[i].blocked = Some("synthetic reason".into());
        assert_eq!(a.handle_key(key(c)), Outcome::Continue, "{c}");
        assert_eq!(card(&a), ("plain", Some(field)));
        let error = a.form.as_ref().unwrap().error.as_deref().unwrap();
        assert!(error.contains("synthetic reason"), "{c}: {error}");
    }
}

#[test]
fn the_field_keys_do_nothing_without_a_task_or_in_the_sidebar() {
    for c in ['D', 'S', 'e'] {
        let mut a = app_on("plain");
        a.focus = Pane::Sidebar;
        assert_eq!(a.handle_key(key(c)), Outcome::Continue);
        assert!(a.form.is_none(), "{c} in the sidebar");

        let mut a = app_on("plain");
        type_str(&mut a, "/matches nothing");
        a.handle_key(code(KeyCode::Enter));
        assert!(a.visible_rows().is_empty());
        assert_eq!(a.handle_key(key(c)), Outcome::Continue);
        assert!(a.form.is_none(), "{c} on an empty view");
    }
}

#[test]
fn the_field_keys_are_typed_in_text_and_leave_overlays_alone() {
    let mut a = app_on("plain");
    type_str(&mut a, "iDSe");
    let form = a.form.as_ref().unwrap();
    assert_eq!(form.title, "Task plainDSe");
    assert_eq!(form.focus(), Some(Field::Title));

    let mut a = app_on("plain");
    type_str(&mut a, "/DSe");
    assert!(a.form.is_none());

    for open in ["help", "errors", "conflicts"] {
        let mut a = app_on("plain");
        match open {
            "help" => a.show_help = true,
            "errors" => a.show_errors = true,
            _ => a.show_conflicts = true,
        }
        for c in ['D', 'S', 'e'] {
            assert_eq!(a.handle_key(key(c)), Outcome::Continue);
            assert!(a.form.is_none(), "{c} over {open}");
        }
    }
}

#[test]
fn d_after_a_parents_delete_question_opens_due_and_deletes_nothing() {
    let mut a = app_on("parent");
    a.resize(100, 30);
    type_str(&mut a, "dd");
    assert!(a.message.as_deref().unwrap().contains("d to confirm"));
    assert_eq!(a.handle_key(key('D')), Outcome::Continue);
    assert_eq!(card(&a), ("parent", Some(Field::Due)));
    assert_eq!(a.message, None);
    a.handle_key(code(KeyCode::Esc));
    // The question is gone: `d` starts over.
    assert_eq!(a.handle_key(key('d')), Outcome::Continue);
}

/// A sync may replace the selected task between the frame and the key.
#[test]
fn a_field_key_needs_the_drawn_row() {
    for c in ['D', 'S', 'e'] {
        let mut a = app_on("plain");
        let drawn = a.drawn();
        select(&mut a, "repeating");
        assert_eq!(a.key_drawn(key(c), a.now, &drawn), Outcome::Continue);
        assert!(a.form.is_none(), "{c}");
        assert_eq!(
            a.message.as_deref(),
            Some("the view changed; check the selection and try again")
        );
    }
}
