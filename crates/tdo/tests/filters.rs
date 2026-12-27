//! Saved filters in the TUI: the sidebar, the view, and saving, changing and moving them.
mod common;

use std::path::PathBuf;

use chrono::{DateTime, Duration, TimeZone};
use chrono_tz::Tz;
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use tdo::app::{App, Mode, Outcome, Pane, SidebarEntry};
use tdo::write::Request;
use twydo_core::config::Config;
use twydo_core::edit::Op;
use twydo_core::filters::Filter;
use twydo_core::model::Status;
use twydo_core::views::{Snapshot, View};

const NY: Tz = chrono_tz::America::New_York;

fn now() -> DateTime<Tz> {
    NY.with_ymd_and_hms(2026, 11, 4, 10, 0, 0).unwrap()
}

fn f(name: &str, query: &str) -> Filter {
    Filter {
        name: name.into(),
        query: query.into(),
    }
}

fn snapshot(filters: &[Filter]) -> Snapshot {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/data/standard-vdir");
    let mut cfg = Config::with_vdir(PathBuf::from("unused"));
    cfg.timezone = Some("America/New_York".into());
    cfg.filters.list = filters.to_vec();
    Snapshot::new(twydo_core::vdir::load(&root).unwrap(), cfg)
}

fn app(filters: &[Filter]) -> App {
    let mut a = App::new(snapshot(filters), now());
    a.focus = Pane::Sidebar;
    a
}

fn key(c: char) -> KeyEvent {
    KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE)
}

fn code(c: KeyCode) -> KeyEvent {
    KeyEvent::new(c, KeyModifiers::NONE)
}

fn press(a: &mut App, keys: &str) -> Outcome {
    let mut out = Outcome::Continue;
    for c in keys.chars() {
        out = a.handle_key(key(c));
    }
    out
}

fn view(name: &str) -> View {
    View::Filter(name.into())
}

/// Put the sidebar cursor on filter `name` with the keys, which opens it.
fn select(a: &mut App, name: &str) {
    a.focus = Pane::Sidebar;
    press(a, "gg");
    while a.view != view(name) {
        let at = a.sidebar_cursor;
        press(a, "j");
        assert_ne!(a.sidebar_cursor, at, "no filter {name}");
    }
}

fn titles(a: &App) -> Vec<String> {
    let rows = a.visible_rows();
    let title = |i: usize| a.snapshot.tasks[i].summary.clone();
    rows.iter().map(|r| title(r.task)).collect()
}

fn screen(a: &mut App, w: u16, h: u16) -> Vec<String> {
    let mut t = Terminal::new(TestBackend::new(w, h)).unwrap();
    a.resize(w, h);
    t.draw(|frame| tdo::ui::draw(frame, a)).unwrap();
    let b = t.backend().buffer();
    let line = |y| (0..w).map(|x| b[(x, y)].symbol()).collect::<String>();
    (0..h).map(line).collect()
}

fn line_with(a: &mut App, text: &str) -> String {
    let lines = screen(a, 100, 40);
    let found = lines.iter().find(|l| l.contains(text));
    found
        .unwrap_or_else(|| panic!("no {text:?} in\n{}", lines.join("\n")))
        .clone()
}

#[test]
fn filters_have_a_heading_after_search_and_none_without_filters() {
    let a = app(&[f("B", "is:open"), f("A", "is:done")]);
    let entries = a.sidebar_entries();
    let at = entries
        .iter()
        .position(|e| *e == SidebarEntry::Item(View::Search))
        .unwrap();
    assert_eq!(
        entries[at + 1..at + 4],
        [
            SidebarEntry::Heading("Filters".into()),
            SidebarEntry::Item(view("B")),
            SidebarEntry::Item(view("A")),
        ]
    );
    let heading = SidebarEntry::Heading("Filters".into());
    assert!(!app(&[]).sidebar_entries().contains(&heading));
}

#[test]
fn a_filter_opens_at_once_with_the_tasks_of_the_same_search() {
    for query in ["is:open", "due:<7d", "is:done", "list:bills", "not is:open"] {
        let mut a = app(&[f("F", query)]);
        select(&mut a, "F");
        assert_eq!(a.focus, Pane::Sidebar);
        let found = titles(&a);
        assert!(!found.is_empty(), "{query}");
        press(&mut a, "f");
        a.handle_key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
        press(&mut a, query);
        a.handle_key(code(KeyCode::Enter));
        assert_eq!(a.view, View::Search);
        assert_eq!(titles(&a), found, "{query}");
    }
}

#[test]
fn the_count_follows_edits_and_the_clock() {
    let mut a = app(&[f("F", "is:open"), f("Done", "is:done"), f("T", "due:today")]);
    let all = a.filter_counts("F").unwrap();
    assert!(all.total > all.due_or_overdue && all.due_or_overdue > 0);
    assert!(line_with(&mut a, "⌕ F ").contains(&format!("{}│{}", all.due_or_overdue, all.total)));
    assert_eq!(a.filter_counts("Done").unwrap().total, 0);
    let mut s = snapshot(&[f("F", "is:open")]);
    let i = s
        .tasks
        .iter()
        .position(|t| t.status == Status::Open)
        .unwrap();
    s.tasks[i].status = Status::Completed;
    let mut b = app(&[f("F", "is:open")]);
    b.reload(s);
    assert_eq!(b.filter_counts("F").unwrap().total, all.total - 1);
    // Another day: the words of the query mean other tasks.
    let today = a.filter_counts("T").unwrap().total;
    assert!(today > 0);
    a.tick(now() + Duration::days(400));
    assert_eq!(a.filter_counts("T").unwrap().total, 0);
    let later = a.filter_counts("F").unwrap();
    assert!(later.due_or_overdue > all.due_or_overdue);
}

#[test]
fn a_broken_filter_says_why_and_comes_back_with_its_list() {
    let filters = [f("Bills", "list:bills"), f("Empty", " ")];
    let mut a = app(&filters);
    press(&mut a, "f");
    press(&mut a, "is:open");
    a.handle_key(code(KeyCode::Enter));
    let mut s = snapshot(&filters);
    s.collections.retain(|c| c.id != "bills");
    a.reload(s);
    select(&mut a, "Bills");
    assert!(titles(&a).is_empty(), "the hits of another query");
    assert_eq!(a.filter_counts("Bills"), None);
    assert!(line_with(&mut a, "⌕ Bills").contains('!'));
    line_with(&mut a, "unknown list: bills · i in the sidebar to edit");
    // The view stays the filter's, whatever moves the keys.
    press(&mut a, "l");
    assert_eq!((a.mode, a.focus), (Mode::Normal, Pane::Tasks));
    press(&mut a, "/x");
    a.handle_key(code(KeyCode::Enter));
    assert_eq!((a.mode, a.view.clone()), (Mode::Normal, view("Bills")));
    let short = screen(&mut a, 100, 6);
    assert!(short[5].contains("unknown list"), "{short:?}");
    a.message = Some("sync done".into());
    let short = screen(&mut a, 100, 6);
    assert!(
        short[5].contains("unknown list"),
        "over a message: {short:?}"
    );
    a.reload(snapshot(&filters));
    a.handle_key(code(KeyCode::Esc));
    assert!(!titles(&a).is_empty());
    select(&mut a, "Empty");
    line_with(&mut a, "the query is empty");
}

#[test]
fn a_filter_taken_from_the_config_gives_way_to_today() {
    let mut a = app(&[f("F", "is:open")]);
    select(&mut a, "F");
    press(&mut a, "l/pay");
    a.reload(snapshot(&[]));
    assert_eq!((a.view.clone(), a.mode), (View::Today, Mode::Normal));
    assert_eq!(a.search, None);
    assert_eq!(a.sidebar_items()[a.sidebar_cursor], View::Today);
    let said = a.message.clone().unwrap();
    assert!(said.contains("\"F\" is no longer in the config"), "{said}");
}

#[test]
fn a_task_that_stops_matching_leaves_and_a_new_one_goes_to_the_default_list() {
    let filters = [f("F", "list:bills is:open")];
    let mut a = app(&filters);
    select(&mut a, "F");
    press(&mut a, "l");
    let uid = a.snapshot.tasks[a.selected().unwrap()].uid.clone();
    let Outcome::Write(Request::Apply(Op::Complete { uid: done })) = press(&mut a, "x") else {
        panic!("not completed")
    };
    assert_eq!(done, uid);
    let before = titles(&a).len();
    let mut s = snapshot(&filters);
    let i = s.find(&uid).unwrap();
    s.tasks[i].status = Status::Completed;
    a.reload(s);
    assert_eq!(titles(&a).len(), before - 1);
    press(&mut a, "o");
    let target = &a.new_row.as_ref().unwrap().target;
    assert_ne!(target.collection, "bills");
    assert!(!target.due_today);
}

#[test]
fn a_narrow_screen_keeps_the_mark_and_cuts_the_name() {
    let mut a = app(&[f("A very long name of a filter", "list:gone")]);
    let lines = screen(&mut a, 60, 30);
    let line = lines.iter().find(|l| l.contains("⌕ A very")).unwrap();
    assert!(line.contains('…') && line.contains('!'), "{line}");
}
