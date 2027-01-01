//! Saved filters in the TUI: the sidebar, the view, and saving, changing and moving them.
mod common;

use std::path::PathBuf;

use chrono::{DateTime, Duration, TimeZone};
use chrono_tz::Tz;
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use tdo::app::{App, Mode, NotSaved, Outcome, Pane, SidebarEntry};
use tdo::write::Request;
use twydo_core::config::Config;
use twydo_core::edit::Op;
use twydo_core::filters::{Change, Filter};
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
fn esc_clears_a_slash_filter_over_a_saved_one_and_keeps_its_query() {
    let mut a = app(&[f("Open", "is:open")]);
    select(&mut a, "Open");
    press(&mut a, "l");
    let all = titles(&a);
    press(&mut a, "/zzz");
    a.handle_key(code(KeyCode::Enter));
    line_with(&mut a, " Open · /zzz · Esc clear ");
    line_with(&mut a, "No matches for \"zzz\"");
    line_with(
        &mut a,
        &format!("{} tasks hidden · Esc show all", all.len()),
    );

    a.handle_key(code(KeyCode::Esc));
    assert_eq!(a.view, view("Open"));
    assert_eq!(titles(&a), all);
    line_with(&mut a, "  is:open");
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

fn ctrl(c: char) -> KeyEvent {
    KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL)
}

/// Clear the field with the keys and type `text`.
fn fill(a: &mut App, text: &str) {
    a.handle_key(ctrl('u'));
    press(a, text);
}

fn search(a: &mut App, query: &str) {
    a.focus = Pane::Tasks;
    if a.view != View::Search {
        press(a, "f");
    }
    if a.mode != Mode::Query {
        press(a, "f");
    }
    fill(a, query);
}

fn sent(out: Outcome) -> Change {
    match out {
        Outcome::ManageFilter(c) => c,
        o => panic!("not sent: {o:?}"),
    }
}

/// What the loop does with a change that went well: the new snapshot, then the answer.
fn saved(a: &mut App, change: &Change, filters: &[Filter]) {
    a.reload(snapshot(filters));
    a.filter_finished(change, Ok(()));
}

fn card_error(a: &App) -> String {
    let form = a.filter_form.as_ref().expect("the card is open");
    form.said().unwrap_or_default().to_string()
}

#[test]
fn a_search_is_saved_from_its_line_and_from_its_results() {
    for from_results in [false, true] {
        let mut a = app(&[]);
        search(&mut a, "is:open");
        if from_results {
            a.handle_key(code(KeyCode::Enter));
        }
        a.handle_key(ctrl('s'));
        press(&mut a, " Open ones ");
        let change = sent(a.handle_key(code(KeyCode::Enter)));
        assert_eq!(change, Change::Create(f("Open ones", "is:open")));
        // Keys while it is saved change nothing.
        assert_eq!(press(&mut a, "xq"), Outcome::Continue);
        assert_eq!(a.handle_key(code(KeyCode::Enter)), Outcome::Continue);
        saved(&mut a, &change, &[f("Open ones", "is:open")]);
        assert_eq!((a.view.clone(), a.mode), (view("Open ones"), Mode::Normal));
        assert_eq!(a.sidebar_items()[a.sidebar_cursor], view("Open ones"));
        assert_eq!(a.message.as_deref(), Some("Filter \"Open ones\" saved"));
    }
}

#[test]
fn an_empty_or_wrong_search_is_not_saved() {
    let mut a = app(&[]);
    for (query, why) in [("", "type a search"), ("list:gone", "unknown list")] {
        search(&mut a, query);
        a.handle_key(ctrl('s'));
        assert!(a.filter_form.is_none(), "{query}");
        assert!(a.message.clone().unwrap().contains(why), "{query}");
    }
    search(&mut a, "is:open");
    a.handle_key(ctrl('s'));
    assert_eq!(a.handle_key(code(KeyCode::Enter)), Outcome::Continue);
    assert!(card_error(&a).contains("name"), "{}", card_error(&a));
    press(&mut a, "N");
    a.handle_key(code(KeyCode::Tab));
    fill(&mut a, "due:nonsense");
    assert_eq!(a.handle_key(ctrl('s')), Outcome::Continue);
    assert!(!card_error(&a).is_empty());
}

#[test]
fn a_name_in_use_is_replaced_only_after_a_yes() {
    let old = f("Mine", "is:done");
    let mut a = app(std::slice::from_ref(&old));
    search(&mut a, "is:open");
    a.handle_key(ctrl('s'));
    press(&mut a, "mine");
    assert_eq!(a.handle_key(code(KeyCode::Enter)), Outcome::Continue);
    line_with(&mut a, "Replace \"Mine\"?");
    // Enter is no yes; the text is kept.
    assert_eq!(a.handle_key(code(KeyCode::Enter)), Outcome::Continue);
    assert_eq!(a.filter_form.as_ref().unwrap().name, "mine");
    a.handle_key(code(KeyCode::Enter));
    let change = sent(press(&mut a, "y"));
    let new = f("Mine", "is:open");
    assert_eq!(change, Change::Update { expected: old, new });
}

#[test]
fn the_filter_a_search_came_from_is_offered_until_the_line_is_cleared() {
    let mut a = app(&[f("Mine", "is:open")]);
    select(&mut a, "Mine");
    press(&mut a, "l");
    press(&mut a, "f");
    assert_eq!((a.view.clone(), a.mode), (View::Search, Mode::Query));
    assert_eq!(a.query.text, "is:open");
    press(&mut a, " due:<7d");
    a.handle_key(ctrl('s'));
    assert_eq!(a.filter_form.as_ref().unwrap().name, "Mine");
    a.handle_key(code(KeyCode::Esc));
    // Esc closed the untouched card; the search is still there.
    assert_eq!((a.view.clone(), a.mode), (View::Search, Mode::Normal));
    search(&mut a, "is:done");
    a.handle_key(ctrl('s'));
    assert_eq!(a.filter_form.as_ref().unwrap().name, "");
}

#[test]
fn i_edits_a_filter_and_a_broken_one_can_be_renamed() {
    let old = f("Bills", "list:gone");
    let mut a = app(&[old.clone(), f("Other", "is:open")]);
    select(&mut a, "Bills");
    press(&mut a, "i");
    assert_eq!(a.handle_key(code(KeyCode::Enter)), Outcome::Continue);
    assert_eq!(card_error(&a), "no changes");
    fill(&mut a, "other");
    a.handle_key(code(KeyCode::Enter));
    assert!(card_error(&a).contains("exists already"));
    fill(&mut a, "Old bills");
    let change = sent(a.handle_key(code(KeyCode::Enter)));
    let new = f("Old bills", "list:gone");
    assert_eq!(
        change,
        Change::Update {
            expected: old,
            new: new.clone()
        }
    );
    saved(&mut a, &change, &[new, f("Other", "is:open")]);
    assert_eq!(a.view, view("Old bills"));
    assert_eq!(a.message.as_deref(), Some("Filter \"Old bills\" saved"));
}

#[test]
fn a_refused_save_keeps_the_card_and_its_text() {
    let mut a = app(&[f("F", "is:open")]);
    select(&mut a, "F");
    press(&mut a, "i");
    a.handle_key(code(KeyCode::Tab));
    fill(&mut a, "is:done");
    let change = sent(a.handle_key(code(KeyCode::Enter)));
    // The file had another query by then, and the refusal came with it.
    a.reload(snapshot(&[f("F", "due:today")]));
    a.filter_finished(
        &change,
        Err("the filter changed; check it and try again".into()),
    );
    assert!(card_error(&a).contains("changed"), "{}", card_error(&a));
    let form = a.filter_form.as_ref().unwrap();
    assert_eq!(form.query, "is:done");
    assert!(!form.busy);
    // Saving again now replaces what the card said it would.
    let change = sent(a.handle_key(code(KeyCode::Enter)));
    let expected = f("F", "due:today");
    assert_eq!(
        change,
        Change::Update {
            expected,
            new: f("F", "is:done")
        }
    );
}

#[test]
fn a_card_whose_filter_is_gone_saves_a_new_one() {
    let mut a = app(&[f("F", "is:open")]);
    select(&mut a, "F");
    press(&mut a, "i");
    a.reload(snapshot(&[]));
    assert!(card_error(&a).contains("gone"));
    let change = sent(a.handle_key(code(KeyCode::Enter)));
    assert_eq!(change, Change::Create(f("F", "is:open")));
}

#[test]
fn esc_asks_before_it_drops_changes() {
    let mut a = app(&[f("F", "is:open")]);
    select(&mut a, "F");
    press(&mut a, "ix");
    a.handle_key(code(KeyCode::Esc));
    line_with(&mut a, "Discard changes?");
    press(&mut a, "n");
    assert_eq!(a.filter_form.as_ref().unwrap().name, "Fx");
    a.handle_key(code(KeyCode::Esc));
    press(&mut a, "y");
    assert!(a.filter_form.is_none());
    assert_eq!(a.mode, Mode::Normal);
}

#[test]
fn dd_deletes_a_filter_after_a_yes() {
    let old = f("F", "is:open");
    let mut a = app(std::slice::from_ref(&old));
    select(&mut a, "F");
    press(&mut a, "dd");
    line_with(&mut a, "Delete filter \"F\"? Its tasks stay.");
    a.handle_key(code(KeyCode::Enter));
    assert!(a.confirmation.is_none(), "Enter cancels");
    press(&mut a, "dd");
    let change = sent(press(&mut a, "y"));
    assert_eq!(change, Change::Delete(old));
    saved(&mut a, &change, &[]);
    assert_eq!(a.view, View::Today);
    assert_eq!(a.message.as_deref(), Some("Filter \"F\" deleted"));
}

#[test]
fn a_question_about_a_filter_that_changed_is_withdrawn() {
    let mut a = app(&[f("F", "is:open")]);
    select(&mut a, "F");
    press(&mut a, "dd");
    a.reload(snapshot(&[f("F", "is:done")]));
    assert!(a.confirmation.is_none());
    assert_eq!(press(&mut a, "y"), Outcome::Continue);
    let mut b = app(&[f("F", "is:done")]);
    search(&mut b, "is:open");
    b.handle_key(ctrl('s'));
    press(&mut b, "F");
    b.handle_key(code(KeyCode::Enter));
    b.reload(snapshot(&[f("F", "due:today")]));
    // The question is gone, so `y` is text.
    assert_eq!(press(&mut b, "y"), Outcome::Continue);
    assert_eq!(b.filter_form.as_ref().unwrap().name, "Fy");
}

#[test]
fn keys_meant_for_the_filter_on_the_screen_do_not_reach_another() {
    for keys in ["i", "f", "d"] {
        let mut a = app(&[f("F", "is:open")]);
        select(&mut a, "F");
        let drawn = a.drawn();
        a.reload(snapshot(&[f("F", "is:done")]));
        a.key_drawn(key(keys.chars().next().unwrap()), now(), &drawn);
        assert!(a.filter_form.is_none(), "{keys}");
        assert_eq!(a.view, view("F"), "{keys}");
        // Drawn again, the key works.
        a.key_at(key(keys.chars().next().unwrap()), now());
        if keys == "i" {
            assert!(a.filter_form.is_some());
        }
    }
}

#[test]
fn pasted_text_goes_into_the_card_on_one_line() {
    let mut a = app(&[f("F", "is:open")]);
    select(&mut a, "F");
    press(&mut a, "i");
    a.paste("a\nb");
    let name = &a.filter_form.as_ref().unwrap().name;
    assert!(name.starts_with("Fa") && !name.contains('\n'), "{name:?}");
}

#[test]
fn the_card_fits_a_small_screen() {
    let mut a = app(&[f("F", "is:open")]);
    select(&mut a, "F");
    press(&mut a, "i");
    a.handle_key(code(KeyCode::Tab));
    fill(&mut a, "zebra");
    for (w, h) in [(40, 10), (30, 5), (20, 4), (12, 3), (3, 2)] {
        let lines = screen(&mut a, w, h);
        if w >= 20 {
            assert!(
                lines.iter().any(|l| l.contains("zebra")),
                "{w}x{h} {lines:?}"
            );
        }
    }
}

#[test]
fn a_save_does_not_confirm_a_change_the_card_has_not_shown() {
    for save in [code(KeyCode::Enter), ctrl('s')] {
        let mut a = app(&[f("F", "is:open")]);
        select(&mut a, "F");
        press(&mut a, "i");
        a.handle_key(code(KeyCode::Tab));
        fill(&mut a, "due:today");
        let drawn = a.drawn();
        a.reload(snapshot(&[f("F", "is:done")]));
        assert_eq!(a.key_drawn(save, now(), &drawn), Outcome::Continue);
        assert!(card_error(&a).contains("changed meanwhile"));
        sent(a.key_at(save, now()));
    }
}

fn three() -> Vec<Filter> {
    vec![f("A", "is:open"), f("B", "is:done"), f("C", "due:today")]
}

fn order(a: &App) -> String {
    let items = a.sidebar_items();
    let name = |v: &View| match v {
        View::Filter(n) => Some(n.clone()),
        _ => None,
    };
    items.iter().filter_map(name).collect()
}

fn moving(name: &str) -> App {
    let mut a = app(&three());
    select(&mut a, name);
    press(&mut a, "m");
    assert!(a.filter_move.is_some());
    a
}

#[test]
fn a_filter_moves_with_the_keys_of_a_list() {
    let mut a = moving("B");
    for (keys, want) in [
        ("k", "BAC"),
        ("K", "BAC"),
        ("j", "ABC"),
        ("J", "ACB"),
        ("j", "ACB"),
        ("gg", "BAC"),
        ("G", "ACB"),
    ] {
        press(&mut a, keys);
        assert_eq!(order(&a), want, "{keys}");
        assert_eq!(a.sidebar_items()[a.sidebar_cursor], view("B"), "{keys}");
    }
    a.handle_key(code(KeyCode::Up));
    assert_eq!(order(&a), "ABC");
    a.handle_key(code(KeyCode::Down));
    assert_eq!((order(&a), a.view.clone()), ("ACB".into(), view("B")));
    line_with(&mut a, "⌕↕B");
    line_with(&mut a, "move filter: j/k move · Enter save · Esc cancel");
}

#[test]
fn esc_and_an_unmoved_enter_write_nothing() {
    for (keys, end) in [("G", KeyCode::Esc), ("jk", KeyCode::Enter)] {
        let mut a = moving("A");
        press(&mut a, keys);
        assert_eq!(a.handle_key(code(end)), Outcome::Continue);
        assert!(a.filter_move.is_none());
        assert_eq!(order(&a), "ABC");
        assert_eq!(a.sidebar_items()[a.sidebar_cursor], view("A"));
    }
}

#[test]
fn enter_sends_the_order_once_and_the_cursor_stays_on_the_filter() {
    for refused in [false, true] {
        let mut a = moving("A");
        press(&mut a, "G");
        let change = sent(a.handle_key(code(KeyCode::Enter)));
        let names = ["B", "C", "A"].map(String::from).to_vec();
        let expected = three();
        assert_eq!(change, Change::Reorder { expected, names });
        press(&mut a, "gg");
        a.handle_key(code(KeyCode::Enter));
        a.handle_key(code(KeyCode::Esc));
        assert_eq!(order(&a), "BCA", "keys during the save");
        line_with(&mut a, "saving filter order…");
        if refused {
            // Another window took B away: its list shows, whatever was being moved.
            a.reload(snapshot(&[f("A", "is:open"), f("C", "due:today")]));
            assert_eq!(order(&a), "AC");
            a.filter_finished(&change, Err("the filter changed".into()));
            assert_eq!(a.message.as_deref(), Some("the filter changed"));
        } else {
            let mut now = three();
            now.rotate_left(1);
            saved(&mut a, &change, &now);
            assert_eq!(order(&a), "BCA");
            assert_eq!(a.message.as_deref(), Some("Filter order saved"));
        }
        assert!(a.filter_move.is_none());
        assert_eq!(a.sidebar_items()[a.sidebar_cursor], view("A"));
    }
}

#[test]
fn an_idle_move_is_cancelled_when_the_filters_change() {
    let mut a = moving("B");
    press(&mut a, "k");
    a.reload(snapshot(&three()));
    assert_eq!(order(&a), "BAC", "nothing changed");
    let mut other = three();
    other[2].query = "is:done".into();
    a.reload(snapshot(&other));
    assert!(a.filter_move.is_none());
    assert_eq!(order(&a), "ABC");
    assert_eq!(
        a.message.as_deref(),
        Some("filters changed; move cancelled")
    );
}

#[test]
fn the_answer_to_a_delete_leaves_a_card_opened_meanwhile() {
    for result in [Ok(()), Err(NotSaved::from("the filter changed"))] {
        let (one, two) = (f("A", "is:open"), f("B", "is:done"));
        let mut a = app(&[one.clone(), two.clone()]);
        select(&mut a, "A");
        press(&mut a, "dd");
        let change = sent(press(&mut a, "y"));
        select(&mut a, "B");
        press(&mut a, "i");
        a.handle_key(code(KeyCode::Tab));
        fill(&mut a, "due:today");
        // A second change waits for the first, and says so on the card.
        assert_eq!(a.handle_key(code(KeyCode::Enter)), Outcome::Continue);
        assert!(card_error(&a).contains("still being saved"));
        if result.is_ok() {
            a.reload(snapshot(std::slice::from_ref(&two)));
        }
        a.filter_finished(&change, result);
        let form = a.filter_form.as_ref().expect("the card stays");
        assert_eq!((form.query.as_str(), form.busy), ("due:today", false));
        let change = sent(a.handle_key(code(KeyCode::Enter)));
        let new = f("B", "due:today");
        assert_eq!(change, Change::Update { expected: two, new });
    }
}

#[test]
fn a_save_overtaken_by_another_window_is_not_reported_as_kept() {
    // Saved, but by the time the sidebar is read another window has changed or deleted it.
    for (now, says) in [
        (vec![f("F", "due:today")], "saving replaces: due:today"),
        (vec![], "gone"),
    ] {
        let mut a = app(&[f("F", "is:open")]);
        select(&mut a, "F");
        press(&mut a, "i");
        a.handle_key(code(KeyCode::Tab));
        fill(&mut a, "is:done");
        let change = sent(a.handle_key(code(KeyCode::Enter)));
        saved(&mut a, &change, &now);
        assert!(card_error(&a).contains(says), "{}", card_error(&a));
        assert_eq!(a.filter_form.as_ref().unwrap().query, "is:done");
    }
}

#[test]
fn a_save_without_an_answer_that_was_made_is_recognised() {
    let mut a = app(&[f("F", "is:open")]);
    select(&mut a, "F");
    press(&mut a, "ix");
    let change = sent(a.handle_key(code(KeyCode::Enter)));
    a.filter_finished(&change, Err(no_answer()));
    assert!(card_error(&a).contains("may still apply"));
    a.reload(snapshot(&[f("Fx", "is:open")]));
    assert!(card_error(&a).contains("in the config already"));
    a.handle_key(code(KeyCode::Esc));
    assert!(a.filter_form.is_none(), "nothing left to discard");
}

#[test]
fn a_refusal_that_comes_before_the_change_it_is_about_still_shows_that_change() {
    let mut a = app(&[f("F", "is:open")]);
    select(&mut a, "F");
    press(&mut a, "i");
    a.handle_key(code(KeyCode::Tab));
    fill(&mut a, "is:done");
    let change = sent(a.handle_key(code(KeyCode::Enter)));
    a.filter_finished(&change, Err("the filter changed".into()));
    assert_eq!(card_error(&a), "the filter changed");
    a.reload(snapshot(&[f("F", "due:today")]));
    assert!(card_error(&a).contains("saving replaces: due:today"));
    // Typing on does not hide what a save would replace.
    press(&mut a, " #x");
    assert!(card_error(&a).contains("saving replaces: due:today"));
}

#[test]
fn an_unanswered_save_of_a_search_is_recognised_too() {
    let mut a = app(&[]);
    search(&mut a, "is:open");
    a.handle_key(ctrl('s'));
    press(&mut a, "N");
    let change = sent(a.handle_key(code(KeyCode::Enter)));
    a.filter_finished(&change, Err(no_answer()));
    // The text goes on being edited; the save turns out to have been made.
    press(&mut a, "2");
    assert!(card_error(&a).contains("may still apply"));
    a.reload(snapshot(&[f("N", "is:open")]));
    assert!(
        card_error(&a).contains("made after all"),
        "{}",
        card_error(&a)
    );
    let change = sent(a.handle_key(code(KeyCode::Enter)));
    let (expected, new) = (f("N", "is:open"), f("N2", "is:open"));
    assert_eq!(change, Change::Update { expected, new });
}

#[test]
fn a_card_never_turns_to_another_filter_that_looks_like_its_text() {
    let mut a = app(&[f("A", "is:open"), f("B", "is:open")]);
    select(&mut a, "A");
    press(&mut a, "i");
    fill(&mut a, "B");
    a.reload(snapshot(&[f("A", "is:done"), f("B", "is:open")]));
    assert!(card_error(&a).contains("changed meanwhile"));
    assert_eq!(a.handle_key(code(KeyCode::Enter)), Outcome::Continue);
    assert!(card_error(&a).contains("exists already"));
    let form = a.filter_form.as_ref().unwrap();
    assert_eq!(form.original, Some(f("A", "is:done")));
}

#[test]
fn a_move_or_delete_undone_elsewhere_is_not_reported_as_kept() {
    let mut a = moving("A");
    press(&mut a, "G");
    let change = sent(a.handle_key(code(KeyCode::Enter)));
    let mut now = three();
    now.rotate_left(1);
    now[0].query = "due:<7d".into();
    saved(&mut a, &change, &now);
    assert!(a.message.clone().unwrap().contains("changed again"));
    let old = f("F", "is:open");
    let mut a = app(std::slice::from_ref(&old));
    select(&mut a, "F");
    press(&mut a, "dd");
    let change = sent(press(&mut a, "y"));
    saved(&mut a, &change, &[f("F", "is:done")]);
    assert!(a.message.clone().unwrap().contains("added again"));
}

#[test]
fn f_searches_with_the_exact_query_of_the_filter() {
    let query = "  has:\"two\nlines\" ";
    let mut a = app(&[f("F", query)]);
    select(&mut a, "F");
    press(&mut a, "f");
    assert_eq!(a.query.text, query);
    screen(&mut a, 100, 30);
    a.handle_key(ctrl('s'));
    a.handle_key(code(KeyCode::Enter));
    assert!(card_error(&a).contains("has this query already"));
}

#[test]
fn typing_and_pasting_do_not_reach_a_query_the_card_has_not_shown() {
    for k in [code(KeyCode::Backspace), key('x'), ctrl('u')] {
        let mut a = app(&[f("F", "is:open")]);
        select(&mut a, "F");
        press(&mut a, "i");
        a.handle_key(code(KeyCode::Tab));
        let drawn = a.drawn();
        a.reload(snapshot(&[f("F", "is:done")]));
        a.key_drawn(k, now(), &drawn);
        a.paste_drawn("pasted", &drawn);
        assert_eq!(a.filter_form.as_ref().unwrap().query, "is:done", "{k:?}");
        assert!(card_error(&a).contains("changed meanwhile"));
        let drawn = a.drawn();
        a.paste_drawn("!", &drawn);
        assert_eq!(a.filter_form.as_ref().unwrap().query, "is:done!");
    }
}

#[test]
fn a_query_is_kept_as_written() {
    // Padded or over several lines in the file: a new name leaves it alone.
    for query in ["  is:open  ", "is:open\n due:<7d"] {
        let old = f("F", query);
        let mut a = app(std::slice::from_ref(&old));
        select(&mut a, "F");
        press(&mut a, "ix");
        let change = sent(a.handle_key(code(KeyCode::Enter)));
        let new = f("Fx", query);
        assert_eq!(change, Change::Update { expected: old, new });
    }
    let mut a = app(&[]);
    search(&mut a, " is:open ");
    a.handle_key(ctrl('s'));
    press(&mut a, "N");
    let change = sent(a.handle_key(code(KeyCode::Enter)));
    assert_eq!(change, Change::Create(f("N", " is:open ")));
}

#[test]
fn a_very_short_card_shows_the_field_or_the_question() {
    let mut a = app(&[f("F", "is:open")]);
    select(&mut a, "F");
    press(&mut a, "i");
    a.handle_key(code(KeyCode::Tab));
    fill(&mut a, "list:zebra");
    let has = |lines: &[String], text: &str| lines.iter().any(|l| l.contains(text));
    let lines = screen(&mut a, 60, 3);
    assert!(has(&lines, "list:zebra"), "{lines:?}");
    let lines = screen(&mut a, 60, 4);
    assert!(
        has(&lines, "list:zebra") && has(&lines, "unknown list"),
        "{lines:?}"
    );
    a.handle_key(code(KeyCode::Esc));
    assert!(has(&screen(&mut a, 60, 3), "Discard changes?"));
}

fn no_answer() -> NotSaved {
    NotSaved {
        why: "no answer; it may still apply".into(),
        unsure: true,
    }
}

#[test]
fn a_refused_save_is_not_taken_for_a_filter_made_elsewhere() {
    // Another window made the very filter the refused rename asked for, and changed this one.
    let now = [f("A", "is:done"), f("B", "is:open")];
    for snapshot_first in [false, true] {
        let mut a = app(&[f("A", "is:open")]);
        select(&mut a, "A");
        press(&mut a, "i");
        fill(&mut a, "B");
        let change = sent(a.handle_key(code(KeyCode::Enter)));
        if snapshot_first {
            a.reload(snapshot(&now));
        }
        a.filter_finished(&change, Err("the filter changed".into()));
        a.reload(snapshot(&now));
        assert!(
            card_error(&a).contains("changed meanwhile"),
            "{}",
            card_error(&a)
        );
        let form = a.filter_form.as_ref().unwrap();
        assert_eq!(form.original, Some(now[0].clone()), "{snapshot_first}");
    }
}

#[test]
fn news_about_the_filter_does_not_hide_that_a_save_may_still_apply() {
    for (field, now, says) in [
        (0, vec![f("F", "due:today")], "query was changed"),
        (1, vec![f("F", "due:today")], "saving replaces: due:today"),
        (0, vec![], "gone"),
    ] {
        let mut a = app(&[f("F", "is:open")]);
        select(&mut a, "F");
        press(&mut a, "i");
        for _ in 0..field {
            a.handle_key(code(KeyCode::Tab));
        }
        fill(&mut a, "is:done");
        let change = sent(a.handle_key(code(KeyCode::Enter)));
        a.filter_finished(&change, Err(no_answer()));
        a.reload(snapshot(&now));
        let said = card_error(&a);
        assert!(
            said.contains("may still apply") && said.contains(says),
            "{said}"
        );
    }
}

fn command(a: &mut App, line: &str) {
    press(a, ":");
    press(a, line);
    a.handle_key(code(KeyCode::Enter));
}

fn is_tree(a: &mut App, name: &str) -> bool {
    select(a, name);
    line_with(a, name);
    screen(a, 100, 40)
        .join("\n")
        .contains(&format!("{name} · tree"))
}

#[test]
fn a_refused_rename_leaves_no_layout_to_a_filter_made_elsewhere() {
    for answer_first in [false, true] {
        let mut a = app(&[f("Bills", "is:open")]);
        select(&mut a, "Bills");
        command(&mut a, "view tree");
        press(&mut a, "i");
        a.handle_key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
        press(&mut a, "Costs");
        let change = sent(a.handle_key(code(KeyCode::Enter)));
        // Another client removed Bills and made the same Costs itself.
        let theirs = || snapshot(&[f("Costs", "is:open")]);
        if answer_first {
            a.filter_finished(&change, Err("no".into()));
            a.reload(theirs());
        } else {
            a.reload(theirs());
            a.filter_finished(&change, Err("no".into()));
        }
        for _ in 0..3 {
            if a.filter_form.is_some() {
                a.handle_key(code(KeyCode::Esc));
                press(&mut a, "y");
            }
        }
        assert!(!is_tree(&mut a, "Costs"), "answer first: {answer_first}");
    }
}

#[test]
fn a_layout_goes_with_its_filter_and_not_with_the_name() {
    let (bills, other) = (f("Bills", "is:open"), f("Other", "is:open"));
    let mut a = app(&[bills.clone(), other.clone()]);
    select(&mut a, "Bills");
    command(&mut a, "view tree");
    assert!(is_tree(&mut a, "Bills"));
    assert!(!is_tree(&mut a, "Other"));

    // A refused rename changes nothing.
    let renamed = f("Costs", "is:open");
    let rename = |a: &mut App| {
        select(a, "Bills");
        press(a, "i");
        a.handle_key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
        press(a, "Costs");
        sent(a.handle_key(code(KeyCode::Enter)))
    };
    let change = rename(&mut a);
    a.filter_finished(&change, Err("no".into()));
    while a.filter_form.is_some() {
        a.handle_key(code(KeyCode::Esc));
        press(&mut a, "y");
    }
    assert!(is_tree(&mut a, "Bills"));

    let change = rename(&mut a);
    saved(&mut a, &change, &[renamed.clone(), other.clone()]);
    assert!(is_tree(&mut a, "Costs"));
    // A new filter under the old name starts afresh.
    a.reload(snapshot(&[renamed, other.clone(), bills]));
    assert!(!is_tree(&mut a, "Bills"));
    // Another query keeps the layout; a filter that was gone does not.
    let changed = f("Costs", "is:done");
    a.reload(snapshot(&[changed.clone(), other.clone()]));
    assert!(is_tree(&mut a, "Costs"));
    a.reload(snapshot(std::slice::from_ref(&other)));
    a.reload(snapshot(&[changed, other]));
    assert!(!is_tree(&mut a, "Costs"));
}
