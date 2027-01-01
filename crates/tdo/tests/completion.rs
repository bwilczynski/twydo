//! The hint line and `Tab` on the `:` line and in the query line (completion design). All content is synthetic.

mod common;

use std::fs;
use std::path::PathBuf;

use chrono::{DateTime, TimeZone};
use chrono_tz::Tz;
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::buffer::Buffer;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use tdo::app::{App, Mode, Outcome};
use tdo::ui::draw;
use twydo_core::config::{Config, ListPrefs};
use twydo_core::sync::SyncSummary;
use twydo_core::sync::status::{CollState, SyncStatus};
use twydo_core::views::{Snapshot, View};

fn now() -> DateTime<Tz> {
    chrono_tz::America::New_York
        .with_ymd_and_hms(2026, 11, 4, 10, 0, 0)
        .unwrap()
}

/// Lists as (id, display name); the hidden ones by id.
fn snapshot(dir: &std::path::Path, lists: &[(&str, &str)], hidden: &[&str]) -> Snapshot {
    for (id, name) in lists {
        let list = dir.join(id);
        fs::create_dir_all(&list).unwrap();
        fs::write(list.join("displayname"), name).unwrap();
    }
    let mut cfg = Config::with_vdir(PathBuf::from("unused"));
    cfg.timezone = Some("America/New_York".into());
    for id in hidden {
        let prefs = ListPrefs {
            hidden: true,
            ..Default::default()
        };
        cfg.lists.insert(id.to_string(), prefs);
    }
    Snapshot::new(twydo_core::vdir::load(dir).unwrap(), cfg)
}

fn app(lists: &[(&str, &str)], hidden: &[&str]) -> (tempfile::TempDir, App) {
    let dir = tempfile::tempdir().unwrap();
    let app = App::new(snapshot(dir.path(), lists, hidden), now());
    (dir, app)
}

const LISTS: [(&str, &str); 4] = [
    ("b1", "Bills"),
    ("b2", "Birthdays"),
    ("p1", "Pay bills"),
    ("z9", "Zebra bin"),
];

fn emptied(a: &mut App, ids: &[&str]) {
    let mut status = SyncStatus {
        last_success: Some(now().with_timezone(&chrono::Utc)),
        ..Default::default()
    };
    for id in ids {
        let state = CollState::EmptiedRemote;
        status.collections.insert(id.to_string(), state);
    }
    a.set_sync(Some(common::client_sync(&SyncSummary {
        status,
        pending: 0,
        conflicts: vec![],
        off: false,
        queued: 0,
    })));
}

fn render(a: &mut App, w: u16, h: u16) -> Buffer {
    a.resize(w, h);
    let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
    term.draw(|f| draw(f, a)).unwrap();
    term.backend().buffer().clone()
}

fn row(buf: &Buffer, y: u16) -> String {
    let cells = (0..buf.area.width).map(|x| buf[(x, y)].symbol());
    cells.collect::<String>().trim_end().to_string()
}

fn hit(a: &mut App, c: KeyCode) -> Outcome {
    a.handle_key(KeyEvent::new(c, KeyModifiers::NONE))
}

fn type_keys(a: &mut App, keys: &str) {
    for c in keys.chars() {
        hit(a, KeyCode::Char(c));
    }
}

/// `line` typed after a fresh `:`.
fn command(a: &mut App, line: &str) {
    if a.mode == Mode::Command {
        hit(a, KeyCode::Esc);
    }
    type_keys(a, ":");
    type_keys(a, line);
}

/// What the status line shows behind the typed text, and whether `Tab` stands there.
fn hint_at(a: &mut App, w: u16) -> (String, bool) {
    let shown = row(&render(a, w, 20), 19);
    let typed = format!(":{}", a.input);
    let at = shown
        // The last one: a warning before it may name a command too.
        .rfind(typed.trim_end())
        .unwrap_or_else(|| panic!("{shown}"));
    let rest = shown[at + typed.trim_end().len()..].trim();
    match rest.strip_suffix(" Tab") {
        Some(names) => (names.trim_end().to_string(), true),
        None => (rest.to_string(), false),
    }
}

fn hint(a: &mut App) -> (String, bool) {
    hint_at(a, 200)
}

/// `line` typed, drawn and completed with `Tab`.
fn completed(a: &mut App, line: &str) -> String {
    command(a, line);
    render(a, 200, 20);
    hit(a, KeyCode::Tab);
    a.input.clone()
}

#[test]
fn an_empty_command_line_lists_the_commands_and_tab_does_nothing() {
    let (_dir, mut a) = app(&LISTS, &[]);
    command(&mut a, "");
    let (names, tab) = hint(&mut a);
    assert!(
        names.starts_with("list <name> · lists · view <tree|flat|toggle|reset> · sync [on|off]"),
        "{names}"
    );
    assert!(names.contains("quit") || names.ends_with('…'), "{names}");
    assert!(!tab);
    hit(&mut a, KeyCode::Tab);
    assert_eq!((a.input.as_str(), a.mode), ("", Mode::Command));
}

#[test]
fn a_command_is_completed_with_a_space_when_it_takes_something() {
    let (_dir, mut a) = app(&LISTS, &[]);
    command(&mut a, "li");
    assert_eq!(
        hint(&mut a),
        (
            "list <name> · lists · conflicts · forget-list [list] · deleted-lists · \
             export-deleted-list <backup-id> <directory>"
                .into(),
            true
        )
    );
    for (typed, whole) in [
        ("li", "list "),
        ("list", "list "),
        ("SY", "sync "),
        ("sync", "sync "),
        ("sync!", "sync! "),
        ("del", "deleted-lists"),
        ("back", "backups"),
        ("fo", "forget-list "),
        ("rec", "recover "),
        ("exp", "export-deleted-list "),
        ("dis", "discover"),
        ("q", "quit"),
        ("lists", "lists"),
        ("errors", "errors"),
        ("zz", "zz"),
    ] {
        assert_eq!(completed(&mut a, typed), whole, "{typed}");
    }
    // A whole command that takes nothing has no hint of its own.
    command(&mut a, "errors");
    assert!(!hint(&mut a).1);
}

#[test]
fn every_listed_command_is_known_to_the_command_line() {
    let (_dir, mut a) = app(&LISTS, &[]);
    command(&mut a, "");
    let (names, _) = hint_at(&mut a, 400);
    assert!(!names.ends_with('…'), "{names}");
    let names: Vec<&str> = names.split(" · ").collect();
    assert_eq!(names.len(), 14, "{names:?}");
    for name in names {
        let word = name.split(' ').next().unwrap();
        command(&mut a, word);
        hit(&mut a, KeyCode::Enter);
        let said = a.message.take().unwrap_or_default();
        assert!(!said.contains("unknown command"), "{word}: {said}");
        a.confirmation = None;
        a.picker = None;
        a.list_form = None;
        a.recovery = None;
        a.show_errors = false;
        a.show_conflicts = false;
        let (_d, fresh) = app(&LISTS, &[]);
        a = fresh;
    }
}

#[test]
fn a_list_is_completed_by_the_name_that_opens_it() {
    let (_dir, mut a) = app(&LISTS, &["b1"]);
    command(&mut a, "list ");
    // The sidebar's order, then the hidden one.
    let all = "Birthdays · Pay bills · Zebra bin · Bills";
    assert_eq!(hint(&mut a), (all.into(), false));
    hit(&mut a, KeyCode::Tab);
    assert_eq!(a.input, "list ");

    command(&mut a, "list BI");
    let found = "Birthdays · Bills · Pay bills · Zebra bin";
    assert_eq!(hint(&mut a), (found.into(), true));
    assert_eq!(completed(&mut a, "list pay"), "list Pay bills");
    assert_eq!(hint(&mut a), (String::new(), false));
    hit(&mut a, KeyCode::Enter);
    assert_eq!(a.view, View::List("p1".into()));
    // A whole name in other capitals opens it as well, so there is nothing to add.
    command(&mut a, "list bills");
    assert_eq!(hint(&mut a), (String::new(), false));
}

#[test]
fn a_list_its_name_does_not_open_is_shown_and_written_with_its_id() {
    // "a" and "b" share a name; the name of "c" is the id of "d".
    let lists = [("a", "Same"), ("b", "Same"), ("c", "d"), ("d", "Other")];
    let (_dir, mut a) = app(&lists, &[]);
    command(&mut a, "list ");
    let (names, _) = hint(&mut a);
    for name in names.split(" · ") {
        let (typed, id) = match name.strip_suffix(')').and_then(|n| n.split_once(" (")) {
            Some((_, id)) => (id, id),
            None => (name, lists.iter().find(|l| l.1 == name).unwrap().0),
        };
        command(&mut a, &format!("list {typed}"));
        hit(&mut a, KeyCode::Enter);
        assert_eq!(a.view, View::List(id.into()), "{name} in {names}");
    }
    assert!(names.contains("Same (b)"), "{names}");
    assert_eq!(completed(&mut a, "forget-list sam"), "forget-list a");
}

#[test]
fn the_other_commands_offer_what_they_take() {
    let (_dir, mut a) = app(&LISTS, &[]);
    command(&mut a, "sync ");
    assert_eq!(hint(&mut a), ("on · off".into(), false));
    command(&mut a, "sync o");
    assert_eq!(hint(&mut a), ("on · off".into(), true));
    assert_eq!(completed(&mut a, "sync of"), "sync off");
    assert_eq!(hint(&mut a), (String::new(), false));
    assert_eq!(
        completed(&mut a, "forget-list bir"),
        "forget-list Birthdays"
    );
    for (line, usage) in [
        ("recover ", "recover [<backup-id> <list>]"),
        (
            "export-deleted-list x",
            "export-deleted-list <backup-id> <directory>",
        ),
        ("errors x", ""),
        ("nothing x", ""),
    ] {
        command(&mut a, line);
        assert_eq!(hint(&mut a), (usage.into(), false), "{line}");
    }
}

#[test]
fn a_forced_sync_offers_only_emptied_lists_by_id() {
    let (_dir, mut a) = app(&LISTS, &[]);
    for line in ["sync! ", "sync! bi"] {
        command(&mut a, line);
        assert_eq!(hint(&mut a), ("sync! <list>".into(), false), "{line}");
    }
    emptied(&mut a, &["b2", "gone"]);
    command(&mut a, "sync! ");
    assert_eq!(hint(&mut a), ("Birthdays (b2)".into(), false));
    assert_eq!(completed(&mut a, "sync! bi"), "sync! b2");
    assert_eq!(hint(&mut a), (String::new(), false));
    // Nothing runs before Enter.
    assert_eq!(a.mode, Mode::Command);
    assert!(matches!(
        hit(&mut a, KeyCode::Enter),
        Outcome::Sync { force_delete: Some(id), .. } if id == "b2"
    ));
    // Another list can still be typed.
    command(&mut a, "sync! Bills");
    assert!(matches!(
        hit(&mut a, KeyCode::Enter),
        Outcome::Sync { force_delete: Some(name), .. } if name == "Bills"
    ));
}

#[test]
fn a_forced_sync_never_offers_an_id_the_line_would_change() {
    // The line is trimmed when it runs, so "b2 " would empty the healthy "b2".
    let (_dir, mut a) = app(&[("b2 ", "Bills"), ("b2", "Bikes"), ("c c", "Bids")], &[]);
    emptied(&mut a, &["b2 "]);
    assert_eq!(completed(&mut a, "sync! bi"), "sync! bi");
    emptied(&mut a, &["b2 ", "c c"]);
    command(&mut a, "sync! ");
    assert_eq!(hint(&mut a), ("Bids (c c)".into(), false));
    assert_eq!(completed(&mut a, "sync! bi"), "sync! c c");
}

#[test]
fn tab_replaces_the_part_the_cursor_is_in() {
    let (_dir, mut a) = app(&LISTS, &[]);
    command(&mut a, "lis Birthdays");
    hit(&mut a, KeyCode::Home);
    hit(&mut a, KeyCode::Right);
    render(&mut a, 200, 20);
    hit(&mut a, KeyCode::Tab);
    assert_eq!(a.input, "list Birthdays");

    command(&mut a, "list  zeb x");
    for _ in 0..4 {
        hit(&mut a, KeyCode::Left);
    }
    hit(&mut a, KeyCode::Delete);
    hit(&mut a, KeyCode::Delete);
    hit(&mut a, KeyCode::Delete);
    hit(&mut a, KeyCode::Delete);
    render(&mut a, 200, 20);
    hit(&mut a, KeyCode::Tab);
    assert_eq!(a.input, "list  Zebra bin");
    type_keys(&mut a, "!");
    assert_eq!(a.input, "list  Zebra bin!");
}

#[test]
fn enter_runs_a_part_of_a_command_as_typed() {
    let (_dir, mut a) = app(&LISTS, &[]);
    command(&mut a, "lis");
    render(&mut a, 200, 20);
    hit(&mut a, KeyCode::Enter);
    assert_eq!(a.message.as_deref(), Some("unknown command: lis"));
}

#[test]
fn a_line_or_snapshot_changed_since_the_last_frame_completes_what_was_shown_or_nothing() {
    let (dir, mut a) = app(&LISTS, &[]);
    command(&mut a, "list bi");
    render(&mut a, 200, 20);
    type_keys(&mut a, "r");
    hit(&mut a, KeyCode::Tab);
    assert_eq!(a.input, "list bir");

    // The list was renamed after the frame: its old name no longer opens it.
    render(&mut a, 200, 20);
    a.reload(snapshot(dir.path(), &[("b2", "Parties")], &[]));
    hit(&mut a, KeyCode::Tab);
    assert_eq!(a.input, "list bir");
}

#[test]
fn a_narrow_line_completes_only_what_it_shows_whole() {
    let (_dir, mut a) = app(&[("g1", "Gardening with friends"), ("x1", "Other")], &[]);
    emptied(&mut a, &[]);
    let (mut shown_once, mut hidden_once) = (false, false);
    for w in 20..=140 {
        command(&mut a, "list gar");
        let shown = row(&render(&mut a, w, 20), 19);
        assert!(shown.contains(":list gar") || w < 26, "{w}: {shown}");
        let offered = shown.contains("Gardening with friends") && shown.ends_with(" Tab");
        hit(&mut a, KeyCode::Tab);
        assert_eq!(
            a.input == "list Gardening with friends",
            offered,
            "{w}: {shown}"
        );
        // Never a part of a name.
        assert_eq!(
            shown.contains("Gard"),
            shown.contains("Gardening with friends"),
            "{w}: {shown}"
        );
        shown_once |= offered;
        hidden_once |= !offered;
    }
    assert!(shown_once && hidden_once);
}

#[test]
fn the_typed_command_does_not_move_when_the_hint_goes() {
    let (_dir, mut a) = app(&LISTS, &[]);
    let at = |a: &mut App| {
        let shown = row(&render(a, 120, 20), 19);
        shown.find(':').unwrap()
    };
    command(&mut a, "");
    let start = at(&mut a);
    for c in "list Bills and more".chars() {
        type_keys(&mut a, &c.to_string());
        assert_eq!(at(&mut a), start, "after {c:?}");
    }
}

/// `query` typed into a fresh Search line.
fn search(a: &mut App, query: &str) {
    type_keys(a, "f");
    a.handle_key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
    type_keys(a, query);
}

/// The line under the query, and whether `Tab` stands at its end.
fn under_query(a: &mut App, w: u16) -> (String, bool) {
    let buf = render(a, w, 24);
    let corners: Vec<u16> = (0..w).filter(|&x| buf[(x, 0)].symbol() == "╭").collect();
    let end = *corners.get(2).unwrap_or(&w);
    let cells = (corners[1] + 1..end - 1).map(|x| buf[(x, 2)].symbol());
    let line = cells.collect::<String>().trim().to_string();
    match line.strip_suffix(" Tab") {
        Some(names) => (names.trim_end().to_string(), true),
        None => (line, false),
    }
}

#[test]
fn the_query_line_completes_a_filter_and_then_its_value() {
    let (_dir, mut a) = app(&LISTS, &[]);
    search(&mut a, "is:open li");
    assert_eq!(under_query(&mut a, 120), ("list:".into(), true));
    hit(&mut a, KeyCode::Tab);
    assert_eq!(a.query.text, "is:open list:");
    // The values are listed at once, over the error of the unfinished term.
    assert!(a.query.error.is_some());
    let (names, tab) = under_query(&mut a, 160);
    assert_eq!(
        names,
        "Bills 0 · Birthdays 0 · \"Pay bills\" 0 · \"Zebra bin\" 0"
    );
    assert!(!tab);
    hit(&mut a, KeyCode::Tab);
    assert_eq!(a.query.text, "is:open list:");

    type_keys(&mut a, "pay");
    assert_eq!(under_query(&mut a, 120), ("\"Pay bills\" 0".into(), true));
    hit(&mut a, KeyCode::Tab);
    assert_eq!(a.query.text, "is:open list:\"Pay bills\"");
    assert_eq!((a.query.error.as_deref(), a.mode), (None, Mode::Query));
    assert_eq!(under_query(&mut a, 120), (String::new(), false));
}

#[test]
fn an_error_is_back_once_nothing_can_be_completed() {
    let (_dir, mut a) = app(&LISTS, &[]);
    search(&mut a, "due:to");
    assert_eq!(under_query(&mut a, 120), ("today · tomorrow".into(), true));
    search(&mut a, "due:tox");
    let (line, tab) = under_query(&mut a, 120);
    assert!(line.contains("can't read date") && !tab, "{line}");
}

#[test]
fn a_word_searches_the_same_with_and_without_its_hint() {
    let (_dir, mut a) = app(&LISTS, &[]);
    search(&mut a, "li");
    assert!(under_query(&mut a, 120).1);
    hit(&mut a, KeyCode::Enter);
    assert_eq!(a.query.text, "li");
    assert_eq!((a.query.error.as_deref(), a.mode), (None, Mode::Normal));
}
