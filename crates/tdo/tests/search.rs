//! The Search view: the query line, its results and the keys that act on them.

use std::path::PathBuf;

use chrono::{DateTime, TimeZone};
use chrono_tz::Tz;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use tdo::app::{App, ListAction, ListCompletion, Mode, Outcome, Pane, SidebarEntry};
use tdo::write::Request;
use twydo_core::config::Config;
use twydo_core::edit::Op;
use twydo_core::lists::{ListResult, backup::DeletePreview};
use twydo_core::model::Status;
use twydo_core::vdir::LoadReport;
use twydo_core::views::{Snapshot, View};

const NY: Tz = chrono_tz::America::New_York;

fn now() -> DateTime<Tz> {
    NY.with_ymd_and_hms(2026, 11, 4, 10, 0, 0).unwrap()
}

fn report() -> LoadReport {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/data/standard-vdir");
    twydo_core::vdir::load(&root).unwrap()
}

fn snapshot_of(report: LoadReport) -> Snapshot {
    let mut cfg = Config::with_vdir(PathBuf::from("unused"));
    cfg.timezone = Some("America/New_York".into());
    Snapshot::new(report, cfg)
}

fn app() -> App {
    App::new(snapshot_of(report()), now())
}

fn without_bills() -> Snapshot {
    let mut r = report();
    r.collections.retain(|c| c.id != "bills");
    r.tasks.retain(|t| t.collection != "bills");
    snapshot_of(r)
}

fn key(c: char) -> KeyEvent {
    KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE)
}

fn code(c: KeyCode) -> KeyEvent {
    KeyEvent::new(c, KeyModifiers::NONE)
}

fn type_str(a: &mut App, s: &str) {
    for c in s.chars() {
        assert_eq!(a.handle_key(key(c)), Outcome::Continue, "typing {c:?}");
    }
}

fn enter(a: &mut App) -> Outcome {
    a.handle_key(code(KeyCode::Enter))
}

fn esc(a: &mut App) {
    a.handle_key(code(KeyCode::Esc));
}

/// Open Search, type `query` and go to its results.
fn search(a: &mut App, query: &str) {
    a.handle_key(key('f'));
    a.handle_key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
    type_str(a, query);
    enter(a);
    assert_eq!(a.mode, Mode::Normal, "{query}: {:?}", a.query.error);
}

fn titles(a: &App) -> Vec<String> {
    a.visible_rows()
        .iter()
        .map(|r| a.snapshot.tasks[r.task].summary.clone())
        .collect()
}

fn selected_title(a: &App) -> Option<String> {
    a.selected().map(|i| a.snapshot.tasks[i].summary.clone())
}

fn select(a: &mut App, title: &str) {
    a.cursor = titles(a)
        .iter()
        .position(|t| t == title)
        .unwrap_or_else(|| panic!("no row {title}: {:?}", titles(a)));
}

fn created(o: Outcome) -> twydo_core::edit::NewTask {
    match o {
        Outcome::Write(Request::Apply(Op::Create(t) | Op::CreateAt { task: t, .. })) => t,
        o => panic!("not a create: {o:?}"),
    }
}

const PAY: [&str; 3] = ["Pay electricity bill", "Pay water bill", "Pay rent"];

#[test]
fn f_opens_from_every_pane() {
    for pane in [Pane::Sidebar, Pane::Tasks, Pane::Details] {
        let mut a = app();
        a.focus = pane;
        a.handle_key(key('f'));
        assert_eq!(a.view, View::Search, "{pane:?}");
        assert_eq!(a.focus, Pane::Tasks);
        assert_eq!(a.mode, Mode::Query);
        assert_eq!(a.sidebar_items()[a.sidebar_cursor], View::Search);
        assert!(a.visible_rows().is_empty(), "an empty query shows no task");
        esc(&mut a);
        assert_eq!((a.mode, a.view), (Mode::Normal, View::Search));
    }
}

#[test]
fn search_is_in_the_sidebar_after_done() {
    let a = app();
    let entries = a.sidebar_entries();
    let done = entries
        .iter()
        .position(|e| *e == SidebarEntry::Item(View::Done))
        .unwrap();
    assert_eq!(entries[done + 1], SidebarEntry::Item(View::Search));
}

#[test]
fn sidebar_opens_the_line_or_the_results() {
    for k in [code(KeyCode::Enter), key('l')] {
        let mut a = app();
        a.handle_key(key('h'));
        while a.view != View::Search {
            a.handle_key(key('j'));
        }
        assert_eq!((a.focus, a.mode), (Pane::Sidebar, Mode::Normal));
        a.handle_key(k);
        assert_eq!((a.focus, a.mode), (Pane::Tasks, Mode::Query));
        type_str(&mut a, "pay");
        enter(&mut a);

        a.handle_key(key('h'));
        a.handle_key(k);
        assert_eq!((a.focus, a.mode), (Pane::Tasks, Mode::Normal));
        assert_eq!(titles(&a), PAY);
    }
}

#[test]
fn results_follow_typing() {
    let mut a = app();
    a.handle_key(key('f'));
    type_str(&mut a, "pay");
    assert_eq!(titles(&a), PAY);
    type_str(&mut a, " list:inbox");
    assert_eq!(titles(&a), ["Pay electricity bill"]);
    for _ in 0..11 {
        a.handle_key(code(KeyCode::Backspace));
    }
    assert_eq!(a.query.text, "pay");
    assert_eq!(titles(&a), PAY);
    // A caret key changes no text.
    a.handle_key(code(KeyCode::Home));
    type_str(&mut a, "not ");
    assert_eq!(a.query.text, "not pay");
    assert!(!titles(&a).contains(&"Pay rent".to_string()));
}

#[test]
fn notices_go_with_the_results() {
    let mut a = app();
    search(&mut a, "suplier: x");
    assert_eq!(a.query.notices.len(), 1);
    assert!(a.visible_rows().is_empty());
}

#[test]
fn enter_stays_on_a_wrong_query() {
    let mut a = app();
    a.handle_key(key('f'));
    type_str(&mut a, "pay (");
    assert!(a.query.error.is_some());
    assert!(a.query_wrong());
    assert_eq!(titles(&a), PAY, "the last good results stay");
    assert_eq!(a.selected(), None);
    assert_eq!(enter(&mut a), Outcome::Continue);
    assert_eq!(a.mode, Mode::Query);
}

#[test]
fn esc_restores_the_last_good_query() {
    let mut a = app();
    a.handle_key(key('f'));
    type_str(&mut a, "pay (x");
    esc(&mut a);
    assert_eq!(a.mode, Mode::Normal);
    assert_eq!(a.query.text, "pay ");
    assert_eq!(a.query.error, None);
    assert_eq!(titles(&a), PAY);
    assert_eq!(selected_title(&a).as_deref(), Some(PAY[0]));
    // A valid line is left as it is.
    a.handle_key(key('f'));
    type_str(&mut a, "rent");
    esc(&mut a);
    assert_eq!(a.query.text, "pay rent");
    assert_eq!(a.mode, Mode::Normal);
}

#[test]
fn no_key_writes_while_the_query_is_wrong() {
    let mut a = app();
    // In the line every key is text.
    a.handle_key(key('f'));
    type_str(&mut a, "pay ( x dd t oOa");
    assert!(a.new_row.is_none() && a.form.is_none());

    let mut a = app();
    search(&mut a, "list:bills");
    a.reload(without_bills());
    assert!(a.query_wrong());
    assert_eq!(a.mode, Mode::Normal, "the rows keep the keys");
    assert_eq!(a.selected(), None);
    for c in "x t]dd o O a i r A F m J K >> <<".chars() {
        assert_eq!(a.handle_key(key(c)), Outcome::Continue, "{c:?}");
        assert!(a.new_row.is_none() && a.form.is_none() && a.picker.is_none());
        assert_eq!(a.mode, Mode::Normal, "{c:?}");
    }
    assert_eq!(enter(&mut a), Outcome::Continue);
    assert!(a.form.is_none());
}

#[test]
fn a_key_pressed_on_rows_of_a_query_that_turned_wrong_is_dropped() {
    let mut a = app();
    search(&mut a, "list:bills");
    let drawn = a.drawn();
    a.reload(without_bills());
    assert_eq!(a.key_drawn(key('x'), now(), &drawn), Outcome::Continue);
    assert_eq!(
        a.message.as_deref(),
        Some("the view changed; check the selection and try again")
    );
}

#[test]
fn keys_act_on_a_result() {
    let mut a = app();
    search(&mut a, "pay");
    select(&mut a, "Pay rent");
    let out = a.key_at(key('x'), now());
    let Outcome::Write(Request::Apply(Op::Complete { uid })) = out else {
        panic!("{out:?}");
    };
    assert_eq!(uid, "sv-bills-1");
    a.handle_key(key('J'));
    assert_eq!(
        a.message.as_deref(),
        Some("J/K reorder nested items in the Tasks pane")
    );
    a.handle_key(key('>'));
    a.handle_key(key('>'));
    assert_eq!(
        a.message.as_deref(),
        Some(">>/<< require the Tasks pane in a list view")
    );
    assert_eq!(a.handle_key(key('u')), Outcome::Write(Request::Undo));
    a.handle_key(key('m'));
    assert!(a.picker.is_some());
}

#[test]
fn reload_keeps_the_selected_uid_when_tasks_reorder() {
    let mut a = app();
    search(&mut a, "pay");
    select(&mut a, "Pay rent");
    let mut r = report();
    let due = r
        .tasks
        .iter()
        .find(|t| t.uid == "sv-inbox-2")
        .unwrap()
        .due
        .clone();
    // Another order of tasks, so that the old indexes would point elsewhere.
    r.tasks.reverse();
    r.tasks
        .iter_mut()
        .find(|t| t.uid == "sv-bills-1")
        .unwrap()
        .due = due;
    a.reload(snapshot_of(r));
    assert_eq!(
        titles(&a),
        ["Pay rent", "Pay electricity bill", "Pay water bill"]
    );
    assert_eq!(selected_title(&a).as_deref(), Some("Pay rent"));
}

#[test]
fn midnight_moves_due_today() {
    let mut a = app();
    search(&mut a, "due:today");
    assert_eq!(titles(&a), ["Call the dentist", "Water plants"]);
    a.tick(NY.with_ymd_and_hms(2026, 11, 5, 0, 1, 0).unwrap());
    assert_eq!(titles(&a), ["Pay electricity bill"]);
    assert_eq!(selected_title(&a).as_deref(), Some("Pay electricity bill"));
}

#[test]
fn today_is_that_of_the_configured_zone() {
    let mut a = App::new(snapshot_of(report()), now());
    a.now = NY
        .with_ymd_and_hms(2026, 11, 4, 23, 0, 0)
        .unwrap()
        .with_timezone(&chrono_tz::Asia::Tokyo);
    search(&mut a, "due:today");
    // Rows are ordered in the zone of `now`, which is not what this is about.
    let mut found = titles(&a);
    found.sort();
    assert_eq!(found, ["Call the dentist", "Water plants"]);
}

#[test]
fn paste_with_newline_stays_in_the_line() {
    let mut a = app();
    a.handle_key(key('f'));
    assert_eq!(a.paste("pay\nrent\n"), Outcome::Continue);
    assert_eq!(a.mode, Mode::Query);
    assert_eq!(a.query.text, "pay rent");
    assert_eq!(titles(&a), ["Pay rent"]);
}

#[test]
fn deleted_list_leaves_no_rows_and_esc_empties_the_line() {
    let mut a = app();
    search(&mut a, "list:bills");
    assert!(!a.visible_rows().is_empty());
    a.reload(without_bills());
    assert!(a.visible_rows().is_empty());
    assert_eq!(a.query.error.as_deref(), Some("unknown list: bills"));
    a.handle_key(key('f'));
    esc(&mut a);
    assert_eq!((a.mode, a.query.text.as_str()), (Mode::Normal, ""));
    assert_eq!(a.query.error, None);
    assert!(a.visible_rows().is_empty());
}

#[test]
fn query_works_again_when_the_list_returns() {
    let mut a = app();
    search(&mut a, "list:bills");
    let rows = titles(&a);
    a.reload(without_bills());
    a.reload(snapshot_of(report()));
    assert_eq!(a.query.error, None);
    assert_eq!(titles(&a), rows);
}

#[test]
fn reload_recomputes_while_another_view_is_open() {
    let mut a = app();
    search(&mut a, "pay");
    a.handle_key(key('3'));
    let mut r = report();
    r.tasks.retain(|t| t.uid != "sv-inbox-5");
    a.reload(snapshot_of(r));
    a.handle_key(key('f'));
    assert_eq!(titles(&a), &PAY[1..]);
}

#[test]
fn editing_the_query_clears_the_slash_filter() {
    let mut a = app();
    search(&mut a, "pay");
    a.handle_key(key('/'));
    type_str(&mut a, "rent");
    enter(&mut a);
    a.handle_key(key('f'));
    a.handle_key(code(KeyCode::Left));
    assert_eq!(a.search.as_deref(), Some("rent"), "no text changed");
    type_str(&mut a, " ");
    assert_eq!(a.search, None);
}

#[test]
fn search_starts_collapsed_whatever_other_views_show() {
    let mut a = app();
    a.handle_key(key('3'));
    select(&mut a, "Packing list");
    enter(&mut a);
    let all = titles(&a);
    assert!(all.contains(&"Passport".to_string()));

    search(&mut a, "packing");
    assert_eq!(titles(&a), ["Packing list"]);
    enter(&mut a);
    assert_eq!(a.visible_rows().len(), 4, "its subtasks are context");
    enter(&mut a);
    assert_eq!(titles(&a), ["Packing list"]);
    enter(&mut a);

    a.handle_key(key('f'));
    type_str(&mut a, " ");
    assert_eq!(titles(&a), ["Packing list"], "a changed text starts afresh");
    esc(&mut a);
    a.handle_key(key('3'));
    assert_eq!(titles(&a), all, "other views keep their own state");
}

#[test]
fn a_opens_the_parent_in_search_only() {
    let mut a = app();
    search(&mut a, "packing");
    a.handle_key(key('a'));
    assert!(a.new_row.is_some());
    assert_eq!(a.visible_rows().len(), 4);
    assert!(a.expansion.expanded.is_empty());
}

#[test]
fn completing_the_last_match_leaves_no_rows() {
    let mut a = app();
    search(&mut a, "rent is:open");
    assert!(matches!(a.handle_key(key('x')), Outcome::Write(_)));
    let mut r = report();
    let t = r.tasks.iter_mut().find(|t| t.uid == "sv-bills-1").unwrap();
    t.status = Status::Completed;
    a.reload(snapshot_of(r));
    a.write_finished(Ok("saved".into()));
    assert!(a.visible_rows().is_empty());
    assert_eq!(a.cursor, 0);
    assert_eq!(a.handle_key(key('x')), Outcome::Continue);
}

#[test]
fn slash_filters_results_as_plain_text() {
    let mut a = app();
    search(&mut a, "pay");
    a.handle_key(key('/'));
    type_str(&mut a, "bill");
    enter(&mut a);
    assert_eq!(titles(&a), &PAY[..2]);
    a.handle_key(key('n'));
    assert_eq!(a.cursor, 1);
    a.handle_key(key('n'));
    assert_eq!(a.cursor, 0, "n goes round the filtered rows");
    a.handle_key(key('/'));
    type_str(&mut a, "is:open");
    assert!(a.visible_rows().is_empty());
}

#[test]
fn query_survives_other_views() {
    let mut a = app();
    search(&mut a, "pay");
    select(&mut a, "Pay rent");
    a.handle_key(key('f'));
    esc(&mut a);
    assert_eq!(selected_title(&a).as_deref(), Some("Pay rent"));
    a.handle_key(key('1'));
    assert_eq!(a.view, View::Today);
    a.handle_key(key('f'));
    assert_eq!(a.query.text, "pay");
    assert_eq!(titles(&a), PAY);
}

#[test]
fn a_queued_task_out_of_view_says_that_it_waits() {
    let mut a = app();
    search(&mut a, "rent");
    a.handle_key(key('o'));
    type_str(&mut a, "Buy envelopes");
    let task = created(enter(&mut a));
    let mut r = report();
    let inbox = r.tasks.iter().find(|t| t.uid == "sv-inbox-2");
    let mut new = inbox.unwrap().clone();
    new.uid = "new".into();
    new.summary = task.summary.clone();
    r.tasks.push(new);
    // The row arrives before the answer.
    a.reload(snapshot_of(r).with_pending(["new".to_string()].into()));
    a.write_finished(Ok("added · queued (a sync is running)".into()));
    assert_eq!(
        a.message.as_deref(),
        Some("Added \"Buy envelopes\" to Inbox · queued (a sync is running)")
    );
}

#[test]
fn the_list_of_an_added_task_stays_whole_whatever_the_names_hold() {
    use ratatui::{Terminal, backend::TestBackend};
    let tail = format!("{}\" to Inbox", "A".repeat(60));
    let long = format!("Rake {}", "A".repeat(60));
    // The name of its own list, and of another that reads like the end of the message.
    // Without a list called Inbox the first one is the default.
    for (id, own, other) in [
        ("bills", "A\" to B", "Other"),
        ("inbox", "Inbox", &tail[..]),
    ] {
        let named = |mut r: LoadReport| {
            for c in &mut r.collections {
                let name = if c.id == id { own } else { other };
                c.display_name = Some(name.into());
            }
            r
        };
        let mut a = App::new(snapshot_of(named(report())), now());
        search(&mut a, "rent");
        a.handle_key(key('o'));
        type_str(&mut a, &long);
        let task = created(enter(&mut a));
        assert_eq!(task.collection, id);
        let mut r = named(report());
        let inbox = r.tasks.iter().find(|t| t.uid == "sv-inbox-2");
        let mut new = inbox.unwrap().clone();
        new.uid = "new".into();
        new.collection = id.into();
        new.summary = task.summary.clone();
        r.tasks.push(new);
        a.reload(snapshot_of(r));
        a.write_finished(Ok("added".into()));
        a.resize(80, 20);
        let mut term = Terminal::new(TestBackend::new(80, 20)).unwrap();
        term.draw(|f| tdo::ui::draw(f, &a)).unwrap();
        let buf = term.backend().buffer();
        let line: String = (0..80).map(|x| buf[(x, 19)].symbol()).collect();
        assert!(line.contains("Added \"Rake"), "{line}");
        assert!(line.contains(&format!("…\" to {own}")), "{line}");
    }
}

#[test]
fn new_task_follows_the_rules_of_today() {
    let mut a = app();
    search(&mut a, "rent");
    a.handle_key(key('o'));
    type_str(&mut a, "Buy envelopes");
    let task = created(enter(&mut a));
    assert_eq!((task.collection.as_str(), &task.parent), ("inbox", &None));
    assert_eq!(task.due, None);

    // The results do not show it, so the status line says where it went.
    let mut r = report();
    let mut new = r
        .tasks
        .iter()
        .find(|t| t.uid == "sv-inbox-2")
        .unwrap()
        .clone();
    new.uid = "new".into();
    new.summary = task.summary.clone();
    r.tasks.push(new);
    a.reload(snapshot_of(r));
    a.write_finished(Ok("saved".into()));
    assert_eq!(
        a.message.as_deref(),
        Some("Added \"Buy envelopes\" to Inbox")
    );

    // Beside a subtask it is a sibling.
    search(&mut a, "passport");
    a.handle_key(key('o'));
    type_str(&mut a, "Tickets");
    let task = created(enter(&mut a));
    assert_eq!(task.parent.as_deref(), Some("sv-personal-2"));
    assert_eq!(task.due, None);
}

#[test]
fn list_deleted_during_a_slash_search() {
    let mut a = app();
    search(&mut a, "list:bills");
    a.handle_key(key('/'));
    type_str(&mut a, "pay");
    a.reload(without_bills());
    assert_eq!(a.mode, Mode::Search, "the prompt keeps the keys");
    assert!(a.visible_rows().is_empty());
    type_str(&mut a, " x");
    assert_eq!(a.input, "pay x");
    enter(&mut a);
    assert_eq!(a.mode, Mode::Query);
    esc(&mut a);
    assert_eq!((a.mode, a.query.text.as_str()), (Mode::Normal, ""));
}

/// The answer to deleting the list `bills`.
fn bills_deleted() -> ListCompletion {
    ListCompletion {
        action: ListAction::Delete(DeletePreview {
            backup: "synthetic-backup".into(),
            collection: "bills".into(),
            name: "Bills".into(),
            resources: 1,
            local_files: 1,
        }),
        result: Ok(ListResult::Deleted {
            operation: "op".into(),
            collection: "bills".into(),
            name: "Bills".into(),
            backup: "synthetic-backup".into(),
            retired: "retired".into(),
        }),
        pending: None,
        server_values: None,
    }
}

/// Search with the rows holding the keys and a query that turned wrong under them.
fn wrong_in_the_rows() -> App {
    let mut a = app();
    search(&mut a, "list:bills");
    a.reload(without_bills());
    assert!(a.query_wrong());
    assert_eq!((a.focus, a.mode), (Pane::Tasks, Mode::Normal));
    a
}

#[test]
fn f_closes_what_covers_the_line() {
    for open in [":errors", ":conflicts"] {
        let mut a = app();
        type_str(&mut a, open);
        if open.starts_with(':') {
            enter(&mut a);
        }
        assert!(a.show_errors || a.show_conflicts, "{open}");
        a.handle_key(key('f'));
        assert!(!(a.show_errors || a.show_conflicts), "{open}");
        assert_eq!(a.mode, Mode::Query);
    }
}

#[test]
fn slash_from_the_sidebar_over_a_wrong_query_ends_in_the_line() {
    let mut a = wrong_in_the_rows();
    a.handle_key(key('h'));
    a.handle_key(key('/'));
    enter(&mut a);
    assert_eq!((a.focus, a.mode), (Pane::Tasks, Mode::Query));
}

#[test]
fn a_deleted_list_makes_its_query_wrong_at_once() {
    let mut a = app();
    search(&mut a, "list:bills");
    a.list_finished(bills_deleted());
    assert_eq!(a.query.error.as_deref(), Some("unknown list: bills"));
    assert!(a.visible_rows().is_empty());
    assert_eq!(a.selected(), None);
}

#[test]
fn coming_to_the_tasks_pane_of_a_wrong_query_goes_to_the_line() {
    // Tab and `l` from the sidebar.
    for k in [code(KeyCode::Tab), key('l'), code(KeyCode::Enter)] {
        let mut a = wrong_in_the_rows();
        a.handle_key(key('h'));
        assert_eq!((a.focus, a.mode), (Pane::Sidebar, Mode::Normal));
        a.handle_key(k);
        assert_eq!((a.focus, a.mode), (Pane::Tasks, Mode::Query), "{k:?}");
    }
    // `h` from Details.
    let mut a = wrong_in_the_rows();
    a.focus = Pane::Details;
    a.handle_key(key('h'));
    assert_eq!((a.focus, a.mode), (Pane::Tasks, Mode::Query));
    // Details goes away on a narrow terminal.
    let mut a = wrong_in_the_rows();
    a.focus = Pane::Details;
    a.resize(80, 24);
    assert_eq!((a.focus, a.mode), (Pane::Tasks, Mode::Query));
}

#[test]
fn a_view_opened_by_a_list_answer_leaves_the_query_line() {
    let mut a = app();
    // No key leads here: the line is only open over Search.
    a.view = View::List("bills".into());
    a.mode = Mode::Query;
    a.list_finished(bills_deleted());
    assert_eq!((a.view, a.mode), (View::Today, Mode::Normal));
}

#[test]
fn coming_to_the_tasks_pane_under_a_panel_leaves_it_open() {
    for panel in ["help", "errors", "conflicts"] {
        for by_resize in [false, true] {
            // Help keeps the keys to itself.
            if panel == "help" && !by_resize {
                continue;
            }
            let mut a = wrong_in_the_rows();
            a.focus = if by_resize {
                Pane::Details
            } else {
                Pane::Sidebar
            };
            match panel {
                "help" => a.show_help = true,
                "errors" => a.show_errors = true,
                _ => a.show_conflicts = true,
            }
            if by_resize {
                a.resize(80, 24);
            } else {
                a.handle_key(code(KeyCode::Tab));
            }
            let case = format!("{panel}, resize: {by_resize}");
            assert_eq!((a.focus, a.mode), (Pane::Tasks, Mode::Normal), "{case}");
            assert!(a.show_help || a.show_errors || a.show_conflicts, "{case}");
        }
    }
}

#[test]
fn a_short_pane_says_why_a_wrong_query_dropped_the_key() {
    let mut a = app();
    search(&mut a, "list:bills");
    a.resize(140, 6);
    let drawn = a.drawn();
    a.reload(without_bills());
    assert_eq!(a.key_drawn(key('x'), now(), &drawn), Outcome::Continue);
    let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(140, 6)).unwrap();
    term.draw(|f| tdo::ui::draw(f, &a)).unwrap();
    let buffer = term.backend().buffer();
    let status: String = (0..140).map(|x| buffer[(x, 5)].symbol()).collect();
    let error = a.query.error.clone().unwrap();
    assert!(status.contains(&error), "{status}");
}
