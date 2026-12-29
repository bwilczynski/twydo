//! `/` in the sidebar: narrowing its entries by name and opening one.
use std::path::PathBuf;

use chrono::{DateTime, TimeZone};
use chrono_tz::Tz;
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::style::Color;
use tdo::app::{App, Mode, Outcome, Pane};
use twydo_core::config::Config;
use twydo_core::filters::Filter;
use twydo_core::views::{Snapshot, View};

const CHANGED: &str = "the view changed; check the selection and try again";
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

/// [`snapshot`] with the list Bills called `name`.
fn bills_named(name: &str) -> Snapshot {
    let mut s = snapshot(&some());
    let bills = s.collections.iter_mut().find(|c| c.id == "bills");
    bills.unwrap().display_name = Some(name.into());
    s
}

fn some() -> Vec<Filter> {
    vec![
        f("Due soon", "is:open due:<7d"),
        f("Invoices", "is:open"),
        f("Paid invoices", "is:done"),
    ]
}

fn app() -> App {
    let mut a = App::new(snapshot(&some()), now());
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

fn list(id: &str) -> View {
    View::List(id.into())
}

/// The sidebar's rows as drawn, without the counts' padding, and the highlighted one.
fn sidebar(a: &mut App, w: u16, h: u16) -> (Vec<String>, Option<String>) {
    let mut t = Terminal::new(TestBackend::new(w, h)).unwrap();
    a.resize(w, h);
    t.draw(|frame| tdo::ui::draw(frame, a)).unwrap();
    let b = t.backend().buffer();
    let edge = (1..w).find(|x| b[(*x, 0)].symbol() == "╮").unwrap();
    let (mut rows, mut selected) = (Vec::new(), None);
    for y in 1..h - 2 {
        let text: String = (1..edge).map(|x| b[(x, y)].symbol()).collect();
        let text = text.trim().to_string();
        if text.is_empty() {
            continue;
        }
        if b[(edge - 1, y)].bg == Color::DarkGray {
            assert_eq!(selected, None, "two rows are highlighted");
            selected = Some(text.clone());
        }
        rows.push(text);
    }
    (rows, selected)
}

fn shown(a: &mut App) -> Vec<String> {
    sidebar(a, 120, 40).0
}

fn selected(a: &mut App) -> String {
    sidebar(a, 120, 40).1.unwrap_or_default()
}

fn status(a: &mut App, w: u16) -> String {
    let mut t = Terminal::new(TestBackend::new(w, 30)).unwrap();
    a.resize(w, 30);
    t.draw(|frame| tdo::ui::draw(frame, a)).unwrap();
    let b = t.backend().buffer();
    (0..w).map(|x| b[(x, 29)].symbol()).collect()
}

/// `Enter` pressed while the screen was as before `s` arrived.
fn enter_after(a: &mut App, s: Snapshot) {
    let drawn = a.drawn();
    a.reload(s);
    a.key_drawn(code(KeyCode::Enter), now(), &drawn);
}

#[test]
fn a_few_letters_and_enter_open_a_filters_tasks() {
    let mut a = app();
    press(&mut a, "/INV");
    let rows = shown(&mut a);
    assert_eq!(rows.len(), 3, "{rows:?}");
    assert!(rows[0].starts_with("─ Filters"), "{rows:?}");
    assert!(rows[1].contains("Invoices"), "{rows:?}");
    assert!(rows[2].contains("Paid invoices"), "{rows:?}");
    assert!(selected(&mut a).contains("Invoices"));
    assert_eq!(a.view, View::Today, "nothing opens while typing");
    a.handle_key(code(KeyCode::Enter));
    assert_eq!(a.view, view("Invoices"));
    assert_eq!((a.focus, a.mode), (Pane::Tasks, Mode::Normal));
    assert_eq!(a.sidebar_items()[a.sidebar_cursor], a.view);
    assert!(shown(&mut a).len() > 8, "the whole sidebar is back");
}

#[test]
fn views_and_lists_are_found_too_and_headings_are_not() {
    for (text, found) in [
        ("done", View::Done),
        ("bil", list("bills")),
        ("sear", View::Search),
    ] {
        let mut a = app();
        press(&mut a, "/");
        press(&mut a, text);
        a.handle_key(code(KeyCode::Enter));
        assert_eq!(a.view, found, "{text}");
    }
    let mut a = app();
    press(&mut a, "/filters");
    assert_eq!(shown(&mut a), ["No matches"]);
}

#[test]
fn a_name_is_matched_where_the_screen_cuts_it() {
    let mut a = App::new(
        snapshot(&[f("Everything that waits for an answer", "is:open")]),
        now(),
    );
    a.focus = Pane::Sidebar;
    press(&mut a, "/answer");
    let (rows, selected) = sidebar(&mut a, 80, 30);
    assert_eq!(rows.len(), 2, "{rows:?}");
    assert!(!rows[1].contains("answer"), "{rows:?}");
    assert!(selected.is_some());
}

#[test]
fn without_a_match_enter_leaves_the_prompt_open() {
    let mut a = app();
    press(&mut a, "/zzz");
    assert_eq!(sidebar(&mut a, 120, 40), (vec!["No matches".into()], None));
    a.handle_key(code(KeyCode::Down));
    a.handle_key(code(KeyCode::Enter));
    assert_eq!((a.mode, a.view.clone()), (Mode::Find, View::Today));
    assert_eq!(a.input, "zzz");
}

#[test]
fn arrows_move_between_matches_and_letters_are_typed() {
    let mut a = app();
    press(&mut a, "/inv");
    a.handle_key(code(KeyCode::Up));
    assert!(selected(&mut a).contains("Invoices"));
    a.handle_key(code(KeyCode::Down));
    a.handle_key(code(KeyCode::Down));
    assert!(selected(&mut a).contains("Paid invoices"));
    a.handle_key(code(KeyCode::Up));
    assert!(selected(&mut a).contains("Invoices"));
    press(&mut a, "jknN");
    assert_eq!(a.input, "invjknN");
}

#[test]
fn a_change_of_the_text_selects_the_first_match_and_none_the_starting_entry() {
    let mut a = app();
    press(&mut a, "/");
    assert!(selected(&mut a).contains("Today"));
    assert!(shown(&mut a).len() > 8);
    press(&mut a, "inv");
    a.handle_key(code(KeyCode::Down));
    press(&mut a, "o");
    assert!(selected(&mut a).contains("Invoices"));
    a.handle_key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
    assert_eq!(a.input, "");
    assert!(selected(&mut a).contains("Today"));
    a.paste("paid\n");
    assert!(selected(&mut a).contains("Paid invoices"));
    assert_eq!(a.search, None, "the tasks are not filtered");

    let mut a = app();
    press(&mut a, "/inv");
    a.handle_key(code(KeyCode::Down));
    assert!(selected(&mut a).contains("Paid invoices"));
    a.paste("o");
    assert!(selected(&mut a).contains("⌕ Invoices"));
}

#[test]
fn esc_leaves_the_tasks_as_they_were() {
    let mut a = app();
    press(&mut a, "3l/a");
    a.handle_key(code(KeyCode::Enter));
    press(&mut a, "j");
    let before = (a.view.clone(), a.cursor, a.search.clone());
    assert_eq!(before, (View::All, 1, Some("a".into())));
    let rows = a.visible_rows().len();
    press(&mut a, "h/inv");
    a.handle_key(code(KeyCode::Down));
    a.handle_key(code(KeyCode::Esc));
    assert_eq!((a.view.clone(), a.cursor, a.search.clone()), before);
    assert_eq!(a.visible_rows().len(), rows);
    assert_eq!((a.focus, a.mode), (Pane::Sidebar, Mode::Normal));
    assert!(selected(&mut a).contains("All"));

    // Opening the entry that is open keeps them too.
    press(&mut a, "/all");
    a.handle_key(code(KeyCode::Enter));
    assert_eq!((a.view.clone(), a.cursor, a.search.clone()), before);
    assert_eq!(a.focus, Pane::Tasks);
}

#[test]
fn an_empty_search_view_opens_in_its_line() {
    let mut a = app();
    press(&mut a, "/search");
    a.handle_key(code(KeyCode::Enter));
    assert_eq!((a.view.clone(), a.mode), (View::Search, Mode::Query));
}

#[test]
fn slash_closes_what_covers_the_sidebar() {
    let mut a = app();
    a.show_errors = true;
    press(&mut a, "/");
    assert!(!a.show_errors);
    assert_eq!(a.mode, Mode::Find);
}

#[test]
fn slash_on_tasks_and_details_still_filters_tasks() {
    for pane in [Pane::Tasks, Pane::Details] {
        let mut a = app();
        a.focus = pane;
        press(&mut a, "/pay");
        assert_eq!((a.mode, a.search.as_deref()), (Mode::Search, Some("pay")));
        assert!(shown(&mut a).len() > 8);
    }
}

#[test]
fn the_selection_follows_its_entry_when_the_filters_are_reordered() {
    let mut a = app();
    press(&mut a, "/inv");
    let mut filters = some();
    filters.reverse();
    a.reload(snapshot(&filters));
    assert!(selected(&mut a).contains("Invoices"));
    a.handle_key(code(KeyCode::Enter));
    assert_eq!(a.view, view("Invoices"));
}

#[test]
fn a_selected_entry_that_goes_leaves_none_selected() {
    let mut a = app();
    press(&mut a, "/inv");
    a.reload(snapshot(&[
        f("Paid invoices", "is:done"),
        f("Invoices new", ""),
    ]));
    let (rows, highlighted) = sidebar(&mut a, 120, 40);
    assert_eq!((rows.len(), highlighted), (3, None), "{rows:?}");
    a.handle_key(code(KeyCode::Enter));
    assert_eq!((a.mode, a.view.clone()), (Mode::Find, View::Today));
    for arrow in [KeyCode::Up, KeyCode::Down] {
        let mut a = app();
        press(&mut a, "/inv");
        a.reload(snapshot(&[
            f("Paid invoices", "is:done"),
            f("Invoices new", ""),
        ]));
        a.handle_key(code(arrow));
        assert!(selected(&mut a).contains("Paid invoices"), "{arrow:?}");
    }
}

#[test]
fn enter_opens_only_what_was_on_the_screen() {
    let gone = snapshot(&some()[2..]);
    let mut other_query = some();
    other_query[1].query = "is:done".into();
    for (text, s, second) in [
        ("inv", gone, None),
        ("inv", snapshot(&other_query), Some(view("Invoices"))),
        ("bill", bills_named("Old bills"), Some(list("bills"))),
    ] {
        let mut a = app();
        press(&mut a, "/");
        press(&mut a, text);
        enter_after(&mut a, s);
        assert_eq!((a.mode, a.view.clone()), (Mode::Find, View::Today));
        assert_eq!(a.input, text);
        let line = status(&mut a, 120);
        assert!(line.contains(&format!("/{text}")), "{line}");
        assert!(line.contains(CHANGED), "{line}");
        let narrow = status(&mut a, 40);
        assert!(narrow.contains(&format!("/{text}")), "{narrow}");
        // Seen now: the second Enter opens it, if it is still there.
        a.key_at(code(KeyCode::Enter), now());
        assert!(!status(&mut a, 120).contains(CHANGED));
        assert_eq!(a.view, second.unwrap_or(View::Today));
    }
}

#[test]
fn a_selected_entry_that_comes_back_is_not_selected_again() {
    let mut other_query = some();
    other_query[1].query = "is:done".into();
    let mut a = app();
    press(&mut a, "/inv");
    a.reload(snapshot(&some()[2..]));
    a.reload(snapshot(&other_query));
    assert_eq!(sidebar(&mut a, 120, 40).1, None);
    a.handle_key(code(KeyCode::Enter));
    assert_eq!((a.mode, a.view.clone()), (Mode::Find, View::Today));

    let mut a = app();
    press(&mut a, "/bill");
    a.reload(bills_named("Rent"));
    a.reload(snapshot(&some()));
    a.handle_key(code(KeyCode::Enter));
    assert_eq!(a.mode, Mode::Find);
}

#[test]
fn the_warning_and_another_message_do_not_replace_each_other() {
    let mut a = app();
    press(&mut a, "/inv");
    a.message = Some("sync failed".into());
    enter_after(&mut a, snapshot(&some()[2..]));
    assert_eq!(a.message.as_deref(), Some("sync failed"));
    a.message = Some("sync failed again".into());
    assert!(status(&mut a, 120).contains(CHANGED));
    a.handle_key(code(KeyCode::Esc));
    let line = status(&mut a, 120);
    assert!(line.contains("sync failed again"), "{line}");
}

#[test]
fn losing_the_open_filter_keeps_the_prompt_and_its_selection() {
    let without = || snapshot(&some()[1..]);
    let on_due = || {
        let mut a = app();
        while a.view != view("Due soon") {
            press(&mut a, "j");
        }
        press(&mut a, "/");
        a
    };
    let mut a = on_due();
    press(&mut a, "inv");
    a.reload(without());
    assert_eq!((a.mode, a.view.clone()), (Mode::Find, View::Today));
    assert!(selected(&mut a).contains("Invoices"));
    // Without text the selection is where Esc goes.
    for _ in 0..3 {
        a.handle_key(code(KeyCode::Backspace));
    }
    assert!(selected(&mut a).contains("Today"));
    press(&mut a, "inv");
    a.handle_key(code(KeyCode::Enter));
    assert_eq!(a.view, view("Invoices"));

    let mut a = on_due();
    press(&mut a, "due");
    a.reload(without());
    assert_eq!(a.mode, Mode::Find);
    assert_eq!(shown(&mut a), ["No matches"]);
    a.handle_key(code(KeyCode::Esc));
    assert!(selected(&mut a).contains("Today"));
}

#[test]
fn a_short_sidebar_scrolls_to_the_match_and_one_without_rows_opens_nothing() {
    let filters: Vec<Filter> = (0..12).map(|i| f(&format!("Set {i}"), "is:open")).collect();
    let mut a = App::new(snapshot(&filters), now());
    a.focus = Pane::Sidebar;
    press(&mut a, "/set");
    for _ in 0..11 {
        a.handle_key(code(KeyCode::Down));
    }
    let (_, highlighted) = sidebar(&mut a, 120, 8);
    assert!(highlighted.unwrap().contains("Set 11"));
    for (w, h) in [(120, 3), (0, 0)] {
        sidebar(&mut a, 120, 8);
        draw(&mut a, w, h);
        a.handle_key(code(KeyCode::Enter));
        assert_eq!(a.mode, Mode::Find, "{w}x{h}");
    }
    sidebar(&mut a, 120, 8);
    a.handle_key(code(KeyCode::Enter));
    assert_eq!(a.view, view("Set 11"));
}

fn draw(a: &mut App, w: u16, h: u16) {
    let mut t = Terminal::new(TestBackend::new(w, h)).unwrap();
    a.resize(w, h);
    t.draw(|frame| tdo::ui::draw(frame, a)).unwrap();
}

#[test]
fn esc_keeps_an_expanded_parent_open() {
    let mut a = app();
    press(&mut a, "3l");
    let collapsed = a.visible_rows().len();
    while a.visible_rows().len() == collapsed {
        let at = a.cursor;
        let parent = a.visible_rows()[at].task;
        if !a.snapshot.children(parent).is_empty() {
            a.handle_key(code(KeyCode::Enter));
        } else {
            press(&mut a, "j");
            assert_ne!(a.cursor, at, "no parent in All");
        }
    }
    let expanded = a.visible_rows();
    press(&mut a, "h/inv");
    a.handle_key(code(KeyCode::Down));
    a.handle_key(code(KeyCode::Esc));
    assert_eq!(a.visible_rows(), expanded);
}
