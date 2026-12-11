//! The TUI on the new storage format: an `App` over a snapshot that went through
//! `to_wire`/`from_wire`, as the live TUI's does, so the family facts come off the wire. The
//! fixtures are the synthetic ones in `twydo-core/tests/data/own`; the clock is the shared
//! 2027-01-15 10:00 in Warsaw.

mod common;

use std::fs;
use std::path::{Path, PathBuf};

use chrono::{DateTime, TimeZone};
use chrono_tz::Tz;
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::buffer::Buffer;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use tdo::app::{App, Mode, Outcome};
use tdo::ui::draw;
use tdo::write::{Request, result_text};
use twydo_core::config::{Config, StorageFormat};
use twydo_core::edit::Op;
use twydo_core::views::{Snapshot, View};
use twydo_daemon::protocol::methods::{WriteOutcome, WriteResult};
use twydo_daemon::protocol::wire::{from_wire, to_wire};

const WARSAW: Tz = chrono_tz::Europe::Warsaw;

fn now() -> DateTime<Tz> {
    WARSAW.with_ymd_and_hms(2027, 1, 15, 10, 0, 0).unwrap()
}

fn fixture(case: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(format!("../twydo-core/tests/data/own/{case}"))
}

/// The client's snapshot of the vdir at `root`: built as the daemon builds it, then sent
/// over the wire, which leaves it without source bytes.
fn snapshot_of(root: &Path) -> Snapshot {
    let mut cfg = Config::with_vdir(root.to_path_buf());
    cfg.timezone = Some("Europe/Warsaw".into());
    cfg.storage.format = StorageFormat::New;
    let daemon_side = Snapshot::new(
        twydo_core::vdir::load_as(root, StorageFormat::New, WARSAW).unwrap(),
        cfg,
    );
    from_wire(to_wire(&daemon_side, 1))
}

fn app_on(case: &str) -> App {
    App::new(snapshot_of(&fixture(case)), now())
}

/// A vdir of list `work` with these `(uid, parent)` tasks, all open.
fn family(tasks: &[(&str, Option<&str>)]) -> (tempfile::TempDir, App) {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir_all(dir.path().join("work")).unwrap();
    for (uid, parent) in tasks {
        let rel = parent.map_or(String::new(), |p| format!("RELATED-TO:{p}\r\n"));
        fs::write(
            dir.path().join(format!("work/{uid}.ics")),
            format!(
                "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//twydo test//EN\r\nBEGIN:VTODO\r\n\
                 UID:{uid}\r\nSUMMARY:{uid}\r\n{rel}END:VTODO\r\nEND:VCALENDAR\r\n"
            ),
        )
        .unwrap();
    }
    let app = App::new(snapshot_of(dir.path()), now());
    (dir, app)
}

fn key(c: char) -> KeyEvent {
    KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE)
}

fn code(c: KeyCode) -> KeyEvent {
    KeyEvent::new(c, KeyModifiers::NONE)
}

fn press(a: &mut App, keys: &str) -> Outcome {
    let mut last = Outcome::Continue;
    for c in keys.chars() {
        last = a.handle_key(key(c));
    }
    last
}

fn titles(a: &App) -> Vec<String> {
    a.visible_rows()
        .iter()
        .map(|r| a.snapshot.tasks[r.task].summary.clone())
        .collect()
}

fn select(a: &mut App, title: &str) {
    a.cursor = titles(a)
        .iter()
        .position(|t| t == title)
        .unwrap_or_else(|| panic!("no row {title}: {:?}", titles(a)));
}

/// The `work` list, with every parent expanded.
fn open_work(a: &mut App) {
    press(a, ":list work");
    a.handle_key(code(KeyCode::Enter));
    assert_eq!(a.view, View::List("work".into()));
}

fn render(app: &mut App, w: u16, h: u16) -> String {
    app.resize(w, h);
    let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
    term.draw(|f| draw(f, app)).unwrap();
    let buf: &Buffer = term.backend().buffer();
    (0..buf.area.height)
        .map(|y| {
            (0..buf.area.width)
                .map(|x| buf[(x, y)].symbol())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn write_op(o: Outcome) -> Op {
    match o {
        Outcome::Write(Request::Apply(op)) => op,
        o => panic!("not a write: {o:?}"),
    }
}

#[test]
fn number_keys_skip_scheduled() {
    let mut a = app_on("views");
    press(&mut a, "2");
    assert_eq!(a.view, View::All);
    press(&mut a, "3");
    assert_eq!(a.view, View::Done);
    press(&mut a, "4");
    assert_eq!(a.view, View::Next3Days);
    press(&mut a, "5");
    assert_eq!(a.view, View::Next3Days, "no fifth view");
    press(&mut a, "1");
    assert_eq!(a.view, View::Today);
    press(&mut a, "?");
    let help = render(&mut a, 120, 60);
    assert!(help.contains("0-4"), "{help}");
    assert!(!help.contains("Scheduled"), "{help}");
}

#[test]
fn a_opens_a_subtask_row() {
    let mut a = app_on("views");
    press(&mut a, "2");
    select(&mut a, "parent");
    press(&mut a, "a");
    assert_eq!(a.message, None, "no question about a type");
    assert_eq!(a.mode, Mode::Insert);
    let row = a.new_row.as_ref().expect("a subtask row");
    assert_eq!(row.target.parent.as_deref(), Some("parent"));
    press(&mut a, "wire");
    let op = write_op(a.handle_key(code(KeyCode::Enter)));
    let Op::Create(task) = op else {
        panic!("not a create: {op:?}")
    };
    assert_eq!(task.parent.as_deref(), Some("parent"));
    assert_eq!(task.summary, "wire");
    assert_eq!(task.collection, "work");
}

#[test]
fn a_on_a_subtask_adds_a_sibling() {
    let mut a = app_on("views");
    press(&mut a, "2");
    select(&mut a, "parent");
    a.handle_key(code(KeyCode::Enter));
    select(&mut a, "sub-undated");
    press(&mut a, "a");
    assert_eq!(a.message, None);
    let row = a.new_row.as_ref().expect("a sibling row");
    assert_eq!(row.target.parent.as_deref(), Some("parent"));
}

#[test]
fn a_on_the_orphan_is_refused() {
    let mut a = app_on("orphan");
    press(&mut a, "2");
    select(&mut a, "orphan");
    press(&mut a, "a");
    assert_eq!(
        a.message.as_deref(),
        Some("\"orphan\" is read-only: parent not found")
    );
    assert!(a.new_row.is_none());
    assert_eq!(a.mode, Mode::Normal);
}

#[test]
fn type_keys_are_refused() {
    let mut a = app_on("views");
    press(&mut a, "2");
    select(&mut a, "parent");
    for k in ["ct", "cp", "cc"] {
        let o = press(&mut a, k);
        assert_eq!(o, Outcome::Continue, "{k}");
        assert_eq!(
            a.message.as_deref(),
            Some("the new format has no task types"),
            "{k}"
        );
        a.message = None;
    }
    // The pending `c` is gone: the next key is a plain key again.
    assert_eq!(press(&mut a, "j"), Outcome::Continue);
}

#[test]
fn indent_under_a_plain_task() {
    let (_dir, mut a) = family(&[("alpha", None), ("beta", None), ("gamma", Some("beta"))]);
    open_work(&mut a);
    // beta has a subtask, so it cannot move.
    select(&mut a, "beta");
    press(&mut a, ">>");
    assert_eq!(
        a.message.as_deref(),
        Some("indent/outdent needs one open plain leaf")
    );
    // A plain task goes under the plain task above it: no type to prepare.
    let (_dir, mut b) = family(&[("alpha", None), ("beta", None)]);
    open_work(&mut b);
    select(&mut b, "beta");
    assert_eq!(
        write_op(press(&mut b, ">>")),
        Op::Reparent {
            uid: "beta".into(),
            collection: "work".into(),
            parent: Some("alpha".into()),
        }
    );
    // A subtask goes back to the top.
    let (_dir, mut c) = family(&[("alpha", None), ("beta", Some("alpha"))]);
    open_work(&mut c);
    c.expansion.open("alpha");
    select(&mut c, "beta");
    assert_eq!(
        write_op(press(&mut c, "<<")),
        Op::Reparent {
            uid: "beta".into(),
            collection: "work".into(),
            parent: None,
        }
    );
}

#[test]
fn indent_skips_a_parent_that_takes_no_subtask() {
    let mut a = app_on("orphan");
    open_work(&mut a);
    select(&mut a, "orphan");
    press(&mut a, ">>");
    assert_eq!(
        a.message.as_deref(),
        Some("indent/outdent needs one open plain leaf"),
        "a blocked task cannot move"
    );
}

#[test]
fn confirm_uses_family_facts() {
    let mut a = app_on("views");
    press(&mut a, "2");
    select(&mut a, "parent");
    let o = press(&mut a, "x");
    assert_eq!(o, Outcome::Continue);
    assert_eq!(
        a.message.as_deref(),
        Some("complete \"parent\" and its 2 open subtasks? x to confirm")
    );
    let op = write_op(press(&mut a, "x"));
    assert_eq!(
        op,
        Op::Complete {
            uid: "parent".into()
        }
    );

    // The files say top has one subtask; the repaired display shows two children.
    let (_dir, mut b) = family(&[("top", None), ("mid", Some("top")), ("deep", Some("mid"))]);
    press(&mut b, "2");
    let top = b.snapshot.find("top").unwrap();
    assert_eq!(b.snapshot.children(top).len(), 2, "display repaired");
    select(&mut b, "top");
    press(&mut b, "x");
    assert_eq!(
        b.message.as_deref(),
        Some("complete \"top\" and its 1 open subtask? x to confirm")
    );

    // A task without subtasks completes at once.
    let (_dir, mut c) = family(&[("solo", None)]);
    press(&mut c, "2");
    let op = write_op(press(&mut c, "x"));
    assert_eq!(op, Op::Complete { uid: "solo".into() });
}

#[test]
fn row_shows_count_and_start_hint() {
    let mut a = app_on("views");
    press(&mut a, "2");
    let t = render(&mut a, 140, 40);
    let line = |name: &str| {
        t.lines()
            .find(|l| l.contains(name))
            .unwrap_or_else(|| panic!("no row {name}:\n{t}"))
            .to_string()
    };
    assert!(line("parent").contains("[1/3]"), "{}", line("parent"));
    assert!(!line("parent").contains("▤"));
    let hinted = line("future-start-due-5d");
    assert!(hinted.contains("starts Mon"), "{hinted}");
    assert!(hinted.contains("Wed"), "{hinted}");
    // A start-only row shows its start once, with no hint.
    let only = line("future-start-undated");
    assert!(!only.contains("starts"), "{only}");
    assert_eq!(only.matches("Mon").count(), 1, "{only}");
}

#[test]
fn details_and_card_show_read_only_reason() {
    let mut a = app_on("orphan");
    press(&mut a, "2");
    select(&mut a, "orphan");
    let t = render(&mut a, 140, 30);
    assert!(t.contains("Read-only: parent not found"), "{t}");
    assert!(!t.contains("Type"), "no type line: {t}");
    press(&mut a, "i");
    let form = a.form.as_ref().expect("the card opens");
    assert_eq!(form.error.as_deref(), Some("Read-only: parent not found"));
    let t = render(&mut a, 140, 30);
    assert!(t.contains("Read-only: parent not found"), "{t}");

    let mut b = app_on("views");
    press(&mut b, "2");
    select(&mut b, "parent");
    let t = render(&mut b, 140, 40);
    assert!(t.contains("Subtasks 1/3"), "{t}");
    // The completed line agrees: no completed copy, no cancelled subtask.
    assert!(t.contains("+ 1 completed"), "{t}");
    assert!(!t.contains("Type"), "{t}");
}

fn result(message: &str, notices: &[&str]) -> WriteResult {
    WriteResult {
        outcome: WriteOutcome::Applied,
        op_id: "op".into(),
        revision: 2,
        message: message.into(),
        created: None,
        undid: None,
        notices: notices.iter().map(|s| s.to_string()).collect(),
    }
}

#[test]
fn notices_reach_the_status_line() {
    assert_eq!(result_text(&result("saved", &[])), "saved");
    let text = result_text(&result("saved", &["start dropped", "due moved"]));
    assert_eq!(text, "saved · start dropped; due moved");
    let mut a = app_on("views");
    a.write_finished(Ok(text.clone()));
    assert_eq!(a.message.as_deref(), Some(text.as_str()));
}
