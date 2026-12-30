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
use tdo::app::{App, Follow, Mode, Outcome};
use tdo::ui::draw;
use tdo::write::{Request, result_text};
use twydo_core::config::{Config, StorageFormat};
use twydo_core::edit::Op;
use twydo_core::model::Status;
use twydo_core::views::{NEXT_7_DAYS, Snapshot, View};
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
    assert_eq!(a.view, NEXT_7_DAYS);
    press(&mut a, "3");
    assert_eq!(a.view, View::All);
    press(&mut a, "4");
    assert_eq!(a.view, View::Done);
    press(&mut a, "5");
    assert_eq!(a.view, View::Done, "no fifth view");
    press(&mut a, "1");
    assert_eq!(a.view, View::Today);
    press(&mut a, "?");
    let help = render(&mut a, 120, 100);
    assert!(help.contains("0-4"), "{help}");
    assert!(help.contains("Inbox Today Next 7 Days All Done"), "{help}");
    assert!(!help.contains("Scheduled"), "{help}");
}

#[test]
fn a_opens_a_subtask_row() {
    let mut a = app_on("views");
    press(&mut a, "3");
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
    press(&mut a, "3");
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
    press(&mut a, "3");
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
    press(&mut a, "3");
    select(&mut a, "parent");
    let o = press(&mut a, "x");
    assert_eq!(o, Outcome::Continue);
    assert_eq!(
        a.message.as_deref(),
        Some("complete \"parent\"? 2 open subtasks: x complete them · X cancel them")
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
    press(&mut b, "3");
    let top = b.snapshot.find("top").unwrap();
    assert_eq!(b.snapshot.children(top).len(), 2, "display repaired");
    select(&mut b, "top");
    press(&mut b, "x");
    assert_eq!(
        b.message.as_deref(),
        Some("complete \"top\"? 1 open subtask: x complete it · X cancel it")
    );

    // A task without subtasks completes at once.
    let (_dir, mut c) = family(&[("solo", None)]);
    press(&mut c, "3");
    let op = write_op(press(&mut c, "x"));
    assert_eq!(op, Op::Complete { uid: "solo".into() });
}

#[test]
fn a_parent_asks_what_to_do_with_its_open_subtasks() {
    let uid = || "parent".to_string();
    let first = "complete \"parent\"? 2 open subtasks: x complete them · X cancel them";
    let second = "cancel \"parent\" and its 2 open subtasks? press X again";
    for (keys, asked, want) in [
        (
            ["x", "X"],
            first,
            Some(Op::CompleteCancelRest { uid: uid() }),
        ),
        (["x", " "], first, Some(Op::Complete { uid: uid() })),
        (["X", "X"], second, Some(Op::Cancel { uid: uid() })),
        // Another key in between answers no.
        (["x", "g"], first, None),
        (["X", "g"], second, None),
    ] {
        let mut a = app_on("views");
        press(&mut a, "3");
        select(&mut a, "parent");
        assert_eq!(press(&mut a, keys[0]), Outcome::Continue);
        assert_eq!(a.message.as_deref(), Some(asked));
        let got = press(&mut a, keys[1]);
        match want {
            Some(op) => assert_eq!(write_op(got), op, "{keys:?}"),
            None => {
                assert_eq!(got, Outcome::Continue);
                assert_eq!(a.message, None, "{keys:?}");
            }
        }
    }
    // After the second question `x` starts over with the first.
    let mut a = app_on("views");
    press(&mut a, "3");
    select(&mut a, "parent");
    press(&mut a, "X");
    assert_eq!(press(&mut a, "x"), Outcome::Continue);
    assert_eq!(a.message.as_deref(), Some(first));
}

#[test]
fn the_answers_stay_on_a_narrow_line() {
    let long = "A trip with a title that is far longer than the line can hold";
    let mut a = app_on("views");
    press(&mut a, "3");
    let i = a.snapshot.find("parent").unwrap();
    a.snapshot.tasks[i].summary = long.into();
    select(&mut a, long);
    press(&mut a, "x");
    for width in [80, 60, 44] {
        let t = render(&mut a, width, 20);
        let last = t.lines().last().unwrap();
        assert!(
            last.contains("x complete them · X cancel them"),
            "{width}: {last}"
        );
        assert_eq!(last.contains("complete \"A tr"), width == 80, "{last}");
    }
}

/// The answer to a question that a reload took away must not act as a command of its own.
#[test]
fn an_answer_whose_question_is_gone_is_dropped() {
    let (_dir, mut a) = family(&[("top", None), ("step", Some("top"))]);
    press(&mut a, "3");
    select(&mut a, "top");
    press(&mut a, "x");
    let drawn = a.drawn();
    // The step was completed elsewhere; the parent's own file is the same.
    let mut wire = to_wire(&a.snapshot, 2);
    let step = wire
        .tasks
        .iter_mut()
        .find(|t| t.task.uid == "step")
        .unwrap();
    step.task.status = Status::Completed;
    let top = wire.tasks.iter_mut().find(|t| t.task.uid == "top").unwrap();
    top.family.as_mut().unwrap().open_subtasks = 0;
    a.reload(from_wire(wire));
    let key = KeyEvent::new(KeyCode::Char('X'), KeyModifiers::NONE);
    assert_eq!(a.key_drawn(key, a.now, &drawn), Outcome::Continue);
    let said = "the view changed; check the selection and try again";
    assert_eq!(a.message.as_deref(), Some(said));
}

/// A parent with an open step, asked about with `keys`.
fn asked_with(keys: &str) -> (tempfile::TempDir, App) {
    let (dir, mut a) = family(&[("top", None), ("step", Some("top"))]);
    press(&mut a, "3");
    select(&mut a, "top");
    press(&mut a, keys);
    assert!(a.message.as_deref().unwrap().contains("\"top\""));
    (dir, a)
}

/// The keys that ask about a parent, and each key that answers.
const QUESTIONS: [(&str, char); 5] = [("dd", 'd'), ("x", 'x'), ("x", ' '), ("x", 'X'), ("X", 'X')];

#[test]
fn a_message_in_place_of_a_question_takes_its_answer_away() {
    let messages: [fn(&mut App); 4] = [
        |a| a.message = Some("Configuration changed".into()),
        |a| a.sync_finished("sync failed: no server".into()),
        |a| a.daemon_restarted(),
        |a| a.reload_failed("no such file"),
    ];
    for (keys, answer) in QUESTIONS {
        for say in messages {
            let (_dir, mut a) = asked_with(keys);
            let question = a.message.clone();
            say(&mut a);
            let key = KeyEvent::new(KeyCode::Char(answer), KeyModifiers::NONE);
            // Pressed with the message in sight, the key starts afresh: it writes nothing.
            assert_eq!(a.handle_key(key), Outcome::Continue, "{keys} {answer}");
            if keys == "dd" {
                assert_eq!(a.handle_key(key), Outcome::Continue);
                assert_eq!(a.message, question);
            }
            // The question is back in sight, and can be answered.
            assert!(a.message.as_deref().unwrap().contains("\"top\""));
            assert!(matches!(a.handle_key(key), Outcome::Write(_)), "{keys}");
        }
    }
}

#[test]
fn an_answer_that_crosses_a_message_leaves_it_in_sight() {
    for (keys, answer) in QUESTIONS {
        let (_dir, mut a) = asked_with(keys);
        let drawn = a.drawn();
        a.message = Some("Configuration changed".into());
        let key = KeyEvent::new(KeyCode::Char(answer), KeyModifiers::NONE);
        assert_eq!(a.key_drawn(key, a.now, &drawn), Outcome::Continue);
        assert_eq!(a.message.as_deref(), Some("Configuration changed"));
    }
}

#[test]
fn esc_for_a_question_leaves_a_message_that_has_just_replaced_it() {
    let (_dir, mut a) = asked_with("x");
    let drawn = a.drawn();
    a.message = Some("Configuration changed".into());
    let esc = KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE);
    a.key_drawn(esc, a.now, &drawn);
    assert_eq!(a.message.as_deref(), Some("Configuration changed"));
    // Pressed again, with the message in sight, it clears it.
    let drawn = a.drawn();
    a.key_drawn(esc, a.now, &drawn);
    assert_eq!(a.message, None);
}

#[test]
fn a_question_without_room_is_not_answered() {
    for (keys, answer) in QUESTIONS {
        let key = KeyEvent::new(KeyCode::Char(answer), KeyModifiers::NONE);
        for (width, height) in [(9, 20), (20, 20), (80, 0)] {
            let (_dir, mut a) = asked_with(keys);
            a.resize(width, height);
            for _ in 0..4 {
                assert_eq!(a.handle_key(key), Outcome::Continue, "{keys} {width}");
            }
        }
        let (_dir, mut a) = asked_with(keys);
        // Every choice in full, or none: each names what the others do.
        let whole = 9 + match keys {
            "dd" => "d to confirm".len(),
            "X" => "press X again".len(),
            _ => "x complete it · X cancel it".chars().count(),
        } as u16;
        a.resize(whole, 20);
        assert!(matches!(a.handle_key(key), Outcome::Write(_)), "{keys}");
        let (_dir, mut a) = asked_with(keys);
        a.resize(whole - 1, 20);
        assert_eq!(a.handle_key(key), Outcome::Continue, "{keys}");
    }
}

#[test]
fn the_choices_of_a_question_are_drawn_whole_after_any_title() {
    // Pairs that join into one cell when measured together and are drawn in two.
    let title = "\u{644}\u{627}".repeat(15);
    let (_dir, mut a) = family(&[(&title, None), ("step", Some(&title))]);
    press(&mut a, "3");
    select(&mut a, &title);
    press(&mut a, "x");
    let t = render(&mut a, 80, 20);
    let line = t.lines().last().unwrap();
    assert!(line.contains("x complete it · X cancel it"), "{line}");
}

#[test]
fn another_key_does_not_clear_the_message_that_replaced_a_question() {
    let (_dir, mut a) = asked_with("x");
    a.message = Some("Configuration changed".into());
    press(&mut a, "j");
    assert_eq!(a.message.as_deref(), Some("Configuration changed"));
}

/// The status line after `title` left the view for `list`, with or without a failed sync.
#[allow(clippy::field_reassign_with_default)]
fn added_on(width: u16, title: &str, list: &str, waits: bool, failed: bool) -> String {
    let mut follow = Follow::default();
    follow.title = title.into();
    follow.what = format!("Added to {list}");
    follow.follows = true;
    follow.waits = waits;
    follow_on(width, follow, failed)
}

fn follow_on(width: u16, follow: Follow, failed: bool) -> String {
    let mut a = app_on("views");
    a.message = Some(follow.text());
    a.follow = Some(follow);
    if failed {
        a.set_sync(Some(common::client_sync(&twydo_core::sync::SyncSummary {
            status: twydo_core::sync::status::SyncStatus {
                last_error: Some("the server is not there and will not be back".into()),
                ..Default::default()
            },
            pending: 0,
            conflicts: Vec::new(),
            off: false,
            queued: 1,
        })));
    }
    let t = render(&mut a, width, 20);
    t.lines().last().unwrap().to_string()
}

#[test]
#[allow(clippy::field_reassign_with_default)]
fn the_line_about_a_task_that_left_keeps_its_start_and_the_key() {
    let long = "Compare \"the\" prices · of garden furniture for the terrace and the balcony before spring";
    // One that fits is left alone.
    let line = added_on(80, "Rake", "Inbox", false, false);
    assert!(
        line.contains(" Rake · Added to Inbox · gf follow · u undo"),
        "{line}"
    );
    for failed in [false, true] {
        let line = added_on(80, long, "Inbox", false, failed);
        assert!(line.contains("Compare \"th"), "{line}");
        assert!(
            line.contains("… · Added to Inbox · gf follow · u undo"),
            "{line}"
        );
    }
    let line = added_on(80, long, "Inbox", true, true);
    assert!(
        line.contains("… · Added to Inbox · gf follow · queued"),
        "{line}"
    );
    // Wide characters and a long list name are measured as drawn.
    let line = added_on(80, &"買い物👩‍👩‍👧".repeat(12), "Inbox", false, false);
    assert!(
        line.contains("… · Added to Inbox · gf follow · u undo"),
        "{line}"
    );
    let line = added_on(80, "Rake", &"Garden ".repeat(20), true, false);
    assert!(line.contains(" Rake · Added to Garden"), "{line}");
    assert!(line.contains("… · gf follow · queued"), "{line}");
    let line = added_on(40, long, "Inbox", false, true);
    assert!(line.contains("Compare \"th… "), "{line}");
    assert!(line.contains(" · gf follow"), "{line}");
    // What the daemon adds stays while the title can give way, and the subtasks go before both.
    let noted = |width, notes: &str| {
        let mut follow = Follow::default();
        follow.title = long.into();
        follow.what = "Moved to Travel".into();
        follow.family = " with 3 subtasks".into();
        follow.notes = notes.into();
        follow.follows = true;
        follow_on(width, follow, false)
    };
    let line = noted(90, "start dropped");
    assert!(
        line.contains("… · Moved to Travel · start dropped · gf follow · u undo"),
        "{line}"
    );
    let line = noted(80, &"start dropped ".repeat(9));
    assert!(line.contains("· start dropped"), "{line}");
    assert!(line.contains("… · gf follow"), "{line}");
    for list in ["A\" · gf follow", "", "Inbox · queued (a sync is running)"] {
        for width in 1..100 {
            for waits in [false, true] {
                let line = added_on(width, long, list, waits, width % 2 == 0);
                // Whole, or `gf` does not take it (see `follow.rs`).
                assert_eq!(line.contains(" · gf follow"), width >= 33, "{line}");
                let queued = waits && width >= 42;
                assert_eq!(line.contains("gf follow · queued"), queued, "{line}");
            }
        }
    }
}

#[test]
fn a_question_goes_before_the_sync_state_on_a_narrow_line() {
    let mut a = app_on("views");
    press(&mut a, "3");
    select(&mut a, "parent");
    a.set_sync(Some(common::client_sync(&twydo_core::sync::SyncSummary {
        status: twydo_core::sync::status::SyncStatus {
            last_success: Some(a.now.to_utc()),
            ..Default::default()
        },
        pending: 0,
        conflicts: Vec::new(),
        off: false,
        queued: 0,
    })));
    let before = render(&mut a, 80, 20);
    assert!(
        before.lines().last().unwrap().contains("synced"),
        "{before}"
    );
    press(&mut a, "x");
    for width in [80, 60, 44] {
        let t = render(&mut a, width, 20);
        let last = t.lines().last().unwrap();
        assert!(
            last.contains("x complete them · X cancel them"),
            "{width}: {last}"
        );
    }
}

#[test]
fn a_long_title_gives_way_to_the_next_date() {
    let mut a = app_on("views");
    let long = "Water \"big\" plants · Next to the window on the second floor, then the others";
    let mut last = |message: String, sync: bool| {
        a.message = Some(message);
        a.set_sync(sync.then(|| {
            common::client_sync(&twydo_core::sync::SyncSummary {
                status: twydo_core::sync::status::SyncStatus {
                    last_error: Some("the server is not there and will not be back".into()),
                    ..Default::default()
                },
                pending: 0,
                conflicts: Vec::new(),
                off: false,
                queued: 1,
            })
        }));
        render(&mut a, 80, 20).lines().last().unwrap().to_string()
    };
    for (how, then) in [
        ("Done", " · Next Tue 5 Jan 09:00"),
        ("Skipped", " and 5 items · Next Tue 5 Jan 09:00"),
        ("Done", ", 1 item cancelled · Next Tue 5 Jan"),
        ("Cancelled", " · Series ended"),
    ] {
        let said = |title: &str| format!("{how} · \"{title}\"{then} · u undo");
        let line = last(said(long), false);
        assert!(line.contains(&format!("{how} · \"Wat")), "{line}");
        assert!(line.contains(&format!("…\"{then} · u undo")), "{line}");
        // The sync state gives way too, and a queued write still says so.
        let line = last(said(long), true);
        assert!(line.contains(&format!("{how} · \"")), "{line}");
        assert!(line.contains(then), "{line}");
        let line = last(said(long) + " · queued (a sync is running)", true);
        assert!(
            line.contains(&format!("{then} · u undo · queued")),
            "{line}"
        );
        // One that fits is left alone.
        assert!(last(said("Plants"), false).contains(&said("Plants")));
    }
}

/// The status line saying `message`, with or without a failed sync before it.
fn said_on(width: u16, message: &str, failed: bool) -> String {
    let error = "the server is not there and will not be back";
    said_after(width, message, failed.then_some(error))
}

/// The status line saying `message` after the sync error `failed`.
fn said_after(width: u16, message: &str, failed: Option<&str>) -> String {
    let mut a = app_on("views");
    a.message = Some(message.into());
    a.set_sync(failed.map(|error| {
        common::client_sync(&twydo_core::sync::SyncSummary {
            status: twydo_core::sync::status::SyncStatus {
                last_error: Some(error.into()),
                ..Default::default()
            },
            pending: 0,
            conflicts: Vec::new(),
            off: false,
            queued: 1,
        })
    }));
    let t = render(&mut a, width, 20);
    t.lines().last().unwrap().to_string()
}

#[test]
fn a_queued_outcome_keeps_its_date_and_says_it_waits() {
    let next = "Next Tue 15 Jan 2030 09:00";
    let said = format!(
        "Done · \"Trip to the coast\", 1 item cancelled · {next} · u undo · queued (a sync is running)"
    );
    for failed in [false, true] {
        let line = said_on(80, &said, failed);
        assert!(line.contains(&format!("{next} · queued")), "{line}");
        // Too narrow for all of it, but drawn.
        for width in 1..80 {
            said_on(width, &said, failed);
            said_on(width, "Done · \"Plants\" · Next Tue 5 Jan · u undo", failed);
        }
    }
}

#[test]
fn a_question_is_drawn_on_any_width() {
    let mut a = app_on("views");
    press(&mut a, "3");
    select(&mut a, "parent");
    press(&mut a, "x");
    for width in 1..80 {
        render(&mut a, width, 20);
    }
}

#[test]
fn a_title_is_measured_as_it_is_drawn() {
    let then = " · Next Tue 5 Jan · u undo";
    for (title, shown) in [
        // Two letters that join into one cell when measured together.
        ("\u{644}\u{627}".repeat(32), "…\""),
        ("\u{644}\u{627}".repeat(18), "\""),
        ("水やり".repeat(20), "…\""),
        ("Water\nplants".into(), "\"Water plants\""),
    ] {
        let line = said_on(80, &format!("Done · \"{title}\"{then}"), false);
        assert!(line.contains(&format!("{shown}{then}")), "{line}");
    }
    // So is the warning before it.
    let said = "Done · \"Water plants\" · Next Tue 5 Jan · u undo · queued (a sync is running)";
    let line = said_after(80, said, Some(&"\u{644}\u{627}".repeat(13)));
    assert!(line.contains("Next Tue 5 Jan · u undo · queued"), "{line}");
}

#[test]
fn punctuation_in_a_title_does_not_hide_the_answer() {
    for title in [
        "Trip: Book the train to the coast",
        "Why? Ask \"them\": then go to town",
    ] {
        for (key, answer) in [
            ("x", "x complete them · X cancel them"),
            ("X", "press X again"),
        ] {
            let mut a = app_on("views");
            press(&mut a, "3");
            let i = a.snapshot.find("parent").unwrap();
            a.snapshot.tasks[i].summary = title.into();
            select(&mut a, title);
            press(&mut a, key);
            for width in [80, 60, 44] {
                let t = render(&mut a, width, 20);
                let last = t.lines().last().unwrap();
                assert!(last.contains(answer), "{width}: {last}");
            }
        }
    }
}

#[test]
fn capital_x_cancels_reopens_and_leaves_done_tasks_alone() {
    let (_dir, mut a) = family(&[("solo", None)]);
    press(&mut a, "3");
    select(&mut a, "solo");
    let solo = || "solo".to_string();
    assert_eq!(write_op(press(&mut a, "X")), Op::Cancel { uid: solo() });
    let i = a.snapshot.find("solo").unwrap();
    a.snapshot.tasks[i].status = Status::Cancelled;
    a.snapshot.tasks[i].cancelled =
        Some(twydo_core::ical::value::IcalDateTime::Utc(a.now.to_utc()));
    press(&mut a, "3");
    select(&mut a, "solo");
    for k in ["X", "x", " "] {
        assert_eq!(
            write_op(press(&mut a, k)),
            Op::Reopen { uid: solo() },
            "{k:?}"
        );
    }
    a.snapshot.tasks[i].status = Status::Completed;
    a.snapshot.tasks[i].completed = a.snapshot.tasks[i].cancelled.clone();
    assert_eq!(press(&mut a, "X"), Outcome::Continue);
    let said = a.message.as_deref().unwrap();
    assert_eq!(said, "\"solo\" is done; reopen it before you cancel it");
}

#[test]
fn row_shows_count_and_start_hint() {
    let mut a = app_on("views");
    press(&mut a, "3");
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
    press(&mut a, "3");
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
    press(&mut b, "3");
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
        task: None,
        notices: notices.iter().map(|s| s.to_string()).collect(),
        bulk: None,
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

#[test]
fn delete_of_a_parent_asks_about_open_subtasks() {
    let mut a = app_on("views");
    a.snapshot_based_on.revision = 7;
    press(&mut a, "3");
    select(&mut a, "parent");

    // `dd` alone only asks; any other key then drops the question and writes nothing.
    assert_eq!(press(&mut a, "d"), Outcome::Continue);
    assert_eq!(a.message, None, "the first d is the plain prefix");
    assert_eq!(press(&mut a, "d"), Outcome::Continue);
    assert_eq!(
        a.message.as_deref(),
        Some("delete \"parent\" and its 2 open subtasks? d to confirm")
    );
    assert_eq!(press(&mut a, "j"), Outcome::Continue);
    assert_eq!(a.message, None);
    select(&mut a, "parent");
    assert_eq!(press(&mut a, "dd"), Outcome::Continue, "asks again");

    // Confirm: one Delete, based on the revision the user saw.
    assert_eq!(a.write_based_on().revision, 7);
    let op = write_op(press(&mut a, "d"));
    assert_eq!(
        op,
        Op::Delete {
            uid: "parent".into()
        }
    );
}

#[test]
fn delete_question_goes_stale_when_a_subtask_arrives() {
    let (dir, mut a) = family(&[("top", None), ("one", Some("top"))]);
    press(&mut a, "3");
    select(&mut a, "top");
    press(&mut a, "dd");
    assert_eq!(
        a.message.as_deref(),
        Some("delete \"top\" and its 1 open subtask? d to confirm")
    );
    fs::write(
        dir.path().join("work/two.ics"),
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//twydo test//EN\r\nBEGIN:VTODO\r\n\
         UID:two\r\nSUMMARY:two\r\nRELATED-TO:top\r\nEND:VTODO\r\nEND:VCALENDAR\r\n",
    )
    .unwrap();
    a.reload(snapshot_of(dir.path()));
    assert_eq!(a.message, None, "the old question is gone");
    // The confirming key no longer deletes: dd asks again, with the new count.
    assert_eq!(press(&mut a, "dd"), Outcome::Continue);
    assert_eq!(
        a.message.as_deref(),
        Some("delete \"top\" and its 2 open subtasks? d to confirm")
    );
}

#[test]
fn delete_without_open_subtasks_keeps_dd() {
    let (_dir, mut a) = family(&[("solo", None)]);
    press(&mut a, "3");
    assert_eq!(press(&mut a, "d"), Outcome::Continue);
    let op = write_op(press(&mut a, "d"));
    assert_eq!(op, Op::Delete { uid: "solo".into() });
}

#[test]
fn completion_keys_on_a_blocked_row_write_nothing() {
    let mut a = app_on("orphan");
    press(&mut a, "3");
    select(&mut a, "orphan");
    for k in ["x", " "] {
        a.message = None;
        assert_eq!(press(&mut a, k), Outcome::Continue);
        assert_eq!(
            a.message.as_deref(),
            Some("\"orphan\" is read-only: parent not found")
        );
    }
}

#[test]
fn two_digit_counts_show_in_full() {
    let mut tasks: Vec<(String, Option<&str>)> = vec![("big".into(), None)];
    for i in 0..12 {
        tasks.push((format!("sub{i:02}"), Some("big")));
    }
    let refs: Vec<(&str, Option<&str>)> = tasks.iter().map(|(u, p)| (u.as_str(), *p)).collect();
    let (dir, _) = family(&refs);
    // Ten of the twelve are done.
    for i in 0..10 {
        let f = dir.path().join(format!("work/sub{i:02}.ics"));
        let s = fs::read_to_string(&f).unwrap();
        fs::write(&f, s.replace("SUMMARY", "STATUS:COMPLETED\r\nSUMMARY")).unwrap();
    }
    let mut a = App::new(snapshot_of(dir.path()), now());
    press(&mut a, "3");
    let t = render(&mut a, 140, 40);
    let line = t
        .lines()
        .find(|l| l.contains("big") && l.contains('/'))
        .expect(&t);
    assert!(line.contains("[10/12]"), "{line}");
}
