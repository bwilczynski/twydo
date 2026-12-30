mod common;

use std::path::PathBuf;

use chrono::{DateTime, TimeZone};
use chrono_tz::Tz;
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use tdo::app::{App, Mode, Outcome, Pane, SidebarEntry, default_list, inbox_list};
use tdo::form::{Field, NewTarget, Spot};
use tdo::ui::draw;
use tdo::write::Request;
use twydo_core::config::{Config, StorageFormat};
use twydo_core::dateinput::{DueShift, shift_due};
use twydo_core::edit::{Change, Due, NewTask, Op};
use twydo_core::ical::value::IcalDateTime;
use twydo_core::model::Status;
use twydo_core::sync::resolve::Keep;
use twydo_core::views::{NEXT_7_DAYS, Snapshot, View};

const NY: Tz = chrono_tz::America::New_York;

fn now() -> DateTime<Tz> {
    NY.with_ymd_and_hms(2026, 11, 4, 10, 0, 0).unwrap()
}

fn report() -> twydo_core::vdir::LoadReport {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/data/standard-vdir");
    twydo_core::vdir::load(&root).unwrap()
}

fn snapshot_of(report: twydo_core::vdir::LoadReport) -> Snapshot {
    let mut cfg = Config::with_vdir(PathBuf::from("unused"));
    cfg.timezone = Some("America/New_York".into());
    Snapshot::new(report, cfg)
}

fn app() -> App {
    App::new(snapshot_of(report()), now())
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

fn type_str(a: &mut App, s: &str) {
    for c in s.chars() {
        a.handle_key(key(c));
    }
}

fn titles(a: &App) -> Vec<String> {
    a.visible_rows()
        .iter()
        .map(|r| a.snapshot.tasks[r.task].summary.clone())
        .collect()
}

#[test]
#[allow(non_snake_case)]
fn jk_gg_G_move_and_clamp() {
    let mut a = app();
    assert_eq!(a.visible_rows().len(), 3); // overdue, later today, today
    a.handle_key(key('k'));
    assert_eq!(a.cursor, 0);
    for _ in 0..5 {
        a.handle_key(key('j'));
    }
    assert_eq!(a.cursor, 2);
    a.handle_key(key('k'));
    assert_eq!(a.cursor, 1);
    a.handle_key(key('G'));
    assert_eq!(a.cursor, 2);
    a.handle_key(key('g'));
    assert_eq!(a.cursor, 2, "a single g only arms the pending key");
    a.handle_key(key('g'));
    assert_eq!(a.cursor, 0);
    a.page = 2;
    a.handle_key(ctrl('d'));
    assert_eq!(a.cursor, 2);
    a.handle_key(ctrl('d'));
    assert_eq!(a.cursor, 2);
    a.handle_key(ctrl('u'));
    assert_eq!(a.cursor, 0);
}

#[test]
fn number_keys_switch_views() {
    let mut a = app();
    for (key_number, view) in [
        ('2', NEXT_7_DAYS),
        ('4', View::Done),
        ('3', View::All),
        ('1', View::Today),
    ] {
        a.handle_key(key(key_number));
        assert_eq!(a.view, view);
    }
}

#[test]
fn enter_toggles_parent() {
    let mut a = app();
    a.handle_key(key('3'));
    let before = a.visible_rows().len();
    let pos = titles(&a)
        .iter()
        .position(|t| t == "Prepare tax return")
        .unwrap();
    a.cursor = pos;
    let uid = a.snapshot.tasks[a.selected().unwrap()].uid.clone();
    a.handle_key(code(KeyCode::Enter));
    assert!(a.expansion.expanded.contains(&uid));
    assert!(
        a.form.is_none(),
        "Enter on a parent toggles, it does not edit"
    );
    assert_eq!(a.visible_rows().len(), before + 2);
    assert!(a.message.is_none());
    a.handle_key(code(KeyCode::Enter));
    assert!(!a.expansion.expanded.contains(&uid));
    assert_eq!(a.visible_rows().len(), before);
}

#[test]
fn enter_toggles_parents_in_date_views() {
    // A project and a checklist due today; the project's tasks fall on later days.
    let mut r = report();
    for t in r.tasks.iter_mut() {
        if t.uid == "sv-bills-4" || t.uid == "sv-personal-2" {
            t.due = Some(twydo_core::ical::value::IcalDateTime::Date(
                now().date_naive(),
            ));
        }
    }
    let mut a = App::new(snapshot_of(r), now());
    a.handle_key(key('1'));
    assert_eq!(a.view, View::Today);
    let select = |a: &mut App, title: &str| {
        a.cursor = titles(a).iter().position(|t| t == title).unwrap();
    };

    let before = titles(&a);
    assert!(!before.contains(&"Collect receipts".to_string()));
    select(&mut a, "Prepare tax return");
    a.handle_key(code(KeyCode::Enter));
    assert!(
        a.form.is_none(),
        "Enter on a parent toggles, it does not edit"
    );
    let open = titles(&a);
    let p = open.iter().position(|t| t == "Prepare tax return").unwrap();
    assert_eq!(open.len(), before.len() + 2);
    assert!(open[p + 1..p + 3].contains(&"Collect receipts".to_string()));
    // The expansion carries into All, where the project's tasks nest beneath it.
    a.handle_key(key('3'));
    let all = titles(&a);
    let p = all.iter().position(|t| t == "Prepare tax return").unwrap();
    assert!(all[p + 1..p + 3].contains(&"Collect receipts".to_string()));
    a.handle_key(key('1'));
    select(&mut a, "Prepare tax return");
    a.handle_key(code(KeyCode::Enter));
    assert_eq!(titles(&a), before);

    // Checklists in Today start open; Enter collapses them.
    assert!(before.contains(&"Passport".to_string()));
    select(&mut a, "Packing list");
    a.handle_key(code(KeyCode::Enter));
    assert!(!titles(&a).contains(&"Passport".to_string()));
    assert_eq!(
        a.snapshot.tasks[a.selected().unwrap()].summary,
        "Packing list"
    );
    a.handle_key(code(KeyCode::Enter));
    assert_eq!(titles(&a), before);
}

#[test]
fn enter_on_leaf_opens_form() {
    let mut a = app();
    let uid = selected_uid(&a);
    a.handle_key(code(KeyCode::Enter));
    assert_eq!(a.form.as_ref().and_then(|f| f.uid.clone()), Some(uid));
    assert_eq!(a.mode, Mode::Insert);
}

#[test]
fn reorder_keys_explain_the_required_nested_item_context() {
    let mut a = app();
    for k in [key('J'), key('K')] {
        a.message = None;
        assert_eq!(a.handle_key(k), Outcome::Continue);
        assert_eq!(
            a.message,
            Some("J/K reorder nested items in the Tasks pane".into())
        );
    }
    a.handle_key(code(KeyCode::Esc));
    assert!(a.message.is_none());
}

fn write_op(o: Outcome) -> Op {
    match o {
        Outcome::Write(Request::Apply(op)) => op,
        other => panic!("expected a write, got {other:?}"),
    }
}

fn selected_uid(a: &App) -> String {
    a.snapshot.tasks[a.selected().unwrap()].uid.clone()
}

#[test]
fn x_requests_complete_or_reopen() {
    let mut a = app();
    let uid = selected_uid(&a);
    assert_eq!(write_op(a.handle_key(key('x'))), Op::Complete { uid });
    a.handle_key(key('4'));
    let uid = selected_uid(&a);
    assert_eq!(
        a.snapshot.tasks[a.selected().unwrap()].status,
        twydo_core::model::Status::Completed
    );
    assert_eq!(write_op(a.handle_key(key(' '))), Op::Reopen { uid });
}

#[test]
fn date_keys_request_due_edits() {
    let today = now().date_naive();
    for (c, shift) in [
        ('t', DueShift::Today),
        ('T', DueShift::Tomorrow),
        (']', DueShift::Days(1)),
        ('[', DueShift::Days(-1)),
        ('}', DueShift::Days(7)),
        ('{', DueShift::Days(-7)),
    ] {
        let mut a = app();
        let task = a.snapshot.tasks[a.selected().unwrap()].clone();
        let want = shift_due(task.due.as_ref(), NY, today, shift);
        assert_eq!(
            write_op(a.handle_key(key(c))),
            Op::Edit {
                uid: task.uid.clone(),
                changes: vec![Change::Due(Some(want))],
            },
            "key {c}"
        );
    }
}

#[test]
fn dd_requests_delete_and_single_d_does_not() {
    let mut a = app();
    let uid = selected_uid(&a);
    assert_eq!(a.handle_key(key('d')), Outcome::Continue);
    assert_eq!(write_op(a.handle_key(key('d'))), Op::Delete { uid });
}

#[test]
fn u_and_ctrl_r_request_undo_redo() {
    let mut a = app();
    assert_eq!(a.handle_key(key('u')), Outcome::Write(Request::Undo));
    assert_eq!(a.handle_key(ctrl('r')), Outcome::Write(Request::Redo));
    a.focus = Pane::Sidebar;
    assert_eq!(a.handle_key(key('u')), Outcome::Write(Request::Undo));
    let mut empty = App::new(snapshot_of(empty_report()), now());
    assert_eq!(empty.handle_key(ctrl('r')), Outcome::Write(Request::Redo));
}

fn empty_report() -> twydo_core::vdir::LoadReport {
    let mut r = report();
    r.tasks.clear();
    r
}

#[test]
fn write_keys_on_empty_view_do_nothing() {
    let mut a = App::new(snapshot_of(empty_report()), now());
    for k in ["x", "t", "]", "dd"] {
        assert!(
            type_keys(&mut a, k).iter().all(|o| *o == Outcome::Continue),
            "{k}"
        );
        assert!(a.message.is_none(), "{k}");
    }
    let mut a = app();
    a.focus = Pane::Sidebar;
    for k in ["x", "t", "]", "dd"] {
        assert!(
            type_keys(&mut a, k).iter().all(|o| *o == Outcome::Continue),
            "{k}"
        );
        assert!(a.message.is_none(), "{k}");
    }
}

fn type_keys(a: &mut App, s: &str) -> Vec<Outcome> {
    s.chars().map(|c| a.handle_key(key(c))).collect()
}

#[test]
fn cursor_stays_in_place_after_row_leaves() {
    let mut a = app();
    let before = titles(&a);
    assert_eq!(before.len(), 3);
    a.cursor = 1;
    let mut r = report();
    r.tasks.retain(|t| t.summary != before[1]);
    a.reload(snapshot_of(r));
    assert_eq!(a.cursor, 1);
    assert_eq!(titles(&a)[1], before[2]);

    let mut a = app();
    a.cursor = 2;
    let mut r = report();
    r.tasks.retain(|t| t.summary != before[2]);
    a.reload(snapshot_of(r));
    assert_eq!(a.cursor, 1);
}

#[test]
fn write_finished_shows_message() {
    let mut a = app();
    a.write_finished(Err("projects and checklists cannot be edited yet".into()));
    assert_eq!(
        a.message.as_deref(),
        Some("projects and checklists cannot be edited yet")
    );
    a.write_finished(Ok("done".into()));
    assert_eq!(a.message.as_deref(), Some("done"));
}

fn conflict(id: &str, uid: &str) -> twydo_core::conflicts::Conflict {
    use twydo_core::conflicts::*;
    Conflict {
        operation: None,
        id: id.into(),
        uid: uid.into(),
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

fn with_conflicts(a: &mut App, cs: Vec<twydo_core::conflicts::Conflict>) {
    a.set_sync(Some(common::client_sync(&twydo_core::sync::SyncSummary {
        status: Default::default(),
        pending: 0,
        conflicts: cs,
        off: false,
        queued: 0,
    })));
}

fn run_cmd(a: &mut App, s: &str) -> Outcome {
    type_str(a, s);
    a.handle_key(code(KeyCode::Enter))
}

#[test]
fn sync_command_returns_sync_outcome() {
    let mut a = app();
    assert_eq!(
        run_cmd(&mut a, ":sync"),
        Outcome::Sync {
            force_delete: None,
            discover: false
        }
    );
    assert_eq!(a.mode, Mode::Normal);
}

#[test]
fn discover_command_syncs_with_discovery() {
    let mut a = app();
    assert_eq!(
        run_cmd(&mut a, ":discover"),
        Outcome::Sync {
            force_delete: None,
            discover: true
        }
    );
    assert_eq!(run_cmd(&mut a, ":discover x"), Outcome::Continue);
    assert_eq!(a.message.as_deref(), Some("usage: :discover"));
}

#[test]
fn colon_sync_off_and_on() {
    let mut a = app();
    assert_eq!(run_cmd(&mut a, ":sync off"), Outcome::SyncSwitch(false));
    assert_eq!(run_cmd(&mut a, ":sync on"), Outcome::SyncSwitch(true));
    assert_eq!(run_cmd(&mut a, ":sync bogus"), Outcome::Continue);
    assert_eq!(a.message.as_deref(), Some("usage: :sync [on|off]"));
}

#[test]
fn sync_bang_passes_list() {
    let mut a = app();
    assert_eq!(
        run_cmd(&mut a, ":sync! Groceries"),
        Outcome::Sync {
            force_delete: Some("Groceries".into()),
            discover: false
        }
    );
    assert_eq!(run_cmd(&mut a, ":sync!"), Outcome::Continue);
}

#[test]
fn conflicts_overlay_keys_return_resolve() {
    let mut a = app();
    with_conflicts(&mut a, vec![conflict("a", "u1"), conflict("b", "u2")]);
    run_cmd(&mut a, ":conflicts");
    assert!(a.show_conflicts);
    a.handle_key(key('j'));
    assert_eq!(a.conflict_cursor, 1);
    assert_eq!(
        a.handle_key(key('l')),
        Outcome::Resolve {
            id: "b".into(),
            keep: Keep::Local
        }
    );
    a.handle_key(key('k'));
    assert_eq!(
        a.handle_key(key('r')),
        Outcome::Resolve {
            id: "a".into(),
            keep: Keep::Remote
        }
    );
}

#[test]
fn conflicts_overlay_c_keeps_current() {
    let mut a = app();
    with_conflicts(&mut a, vec![conflict("a", "u1")]);
    run_cmd(&mut a, ":conflicts");
    assert_eq!(
        a.handle_key(key('c')),
        Outcome::Resolve {
            id: "a".into(),
            keep: Keep::Current
        }
    );
}

#[test]
fn esc_closes_conflicts() {
    let mut a = app();
    run_cmd(&mut a, ":conflicts");
    assert!(a.show_conflicts);
    a.handle_key(code(KeyCode::Esc));
    assert!(!a.show_conflicts);
}

#[test]
fn a_filter_keeps_j_and_k_between_its_ends() {
    let mut a = app();
    a.handle_key(key('3'));
    let all = a.visible_rows().len();
    a.handle_key(key('/'));
    assert_eq!(a.mode, Mode::Search);
    type_str(&mut a, "PAY");
    for t in ["Pay water bill", "Pay rent", "Pay electricity bill"] {
        assert!(titles(&a).contains(&t.to_string()), "{:?}", titles(&a));
    }
    a.handle_key(code(KeyCode::Enter));
    assert_eq!(a.mode, Mode::Normal);
    assert_eq!(a.search.as_deref(), Some("PAY"));
    let n = a.visible_rows().len();
    assert!(n >= 3 && n < all);
    for (down, up) in [
        (key('j'), key('k')),
        (code(KeyCode::Down), code(KeyCode::Up)),
    ] {
        a.cursor = 0;
        a.handle_key(up);
        assert_eq!(a.cursor, 0, "stops at the first row");
        for _ in 0..n {
            a.handle_key(down);
        }
        assert_eq!(a.cursor, n - 1, "stops at the last row");
        a.handle_key(up);
        assert_eq!(a.cursor, n - 2, "goes up one row");
    }
    a.handle_key(key('g'));
    a.handle_key(key('g'));
    assert_eq!(a.cursor, 0);
    a.handle_key(key('G'));
    assert_eq!(a.cursor, n - 1);
    a.handle_key(code(KeyCode::Esc));
    assert!(a.search.is_none());
    assert_eq!(a.visible_rows().len(), all);
}

/// What a key that does nothing has to leave as it was.
fn place(a: &App) -> (Pane, usize, usize, u16, View, Option<String>) {
    (
        a.focus,
        a.cursor,
        a.sidebar_cursor,
        a.details_offset(),
        a.view.clone(),
        a.search.clone(),
    )
}

#[test]
fn n_and_shift_n_move_nothing_in_any_pane() {
    for filter in [None, Some("pay")] {
        for pane in [Pane::Sidebar, Pane::Tasks, Pane::Details] {
            let mut a = app();
            a.handle_key(key('3'));
            if let Some(text) = filter {
                a.handle_key(key('/'));
                type_str(&mut a, text);
                a.handle_key(code(KeyCode::Enter));
            }
            a.handle_key(key('j'));
            // Short enough for Details to scroll.
            let mut term = Terminal::new(TestBackend::new(120, 6)).unwrap();
            a.resize(120, 6);
            term.draw(|f| draw(f, &a)).unwrap();
            a.focus = Pane::Details;
            a.handle_key(key('j'));
            term.draw(|f| draw(f, &a)).unwrap();
            a.focus = pane;
            let before = place(&a);
            assert_eq!((before.1, before.3), (1, 1), "{pane:?} {filter:?}");
            for c in ['n', 'N'] {
                assert_eq!(a.handle_key(key(c)), Outcome::Continue);
                term.draw(|f| draw(f, &a)).unwrap();
                assert_eq!(place(&a), before, "{c} in {pane:?} {filter:?}");
            }
        }
    }
}

#[test]
fn search_matches_notes_and_esc_clears() {
    let mut a = app();
    a.handle_key(key('3'));
    a.handle_key(key('/'));
    type_str(&mut a, "zzzz-no-such");
    assert!(a.visible_rows().is_empty());
    assert_eq!(a.selected(), None);
    a.handle_key(code(KeyCode::Esc));
    assert_eq!(a.mode, Mode::Normal);
    assert!(a.search.is_none());
    assert!(!a.visible_rows().is_empty());
}

#[test]
fn command_list_and_quit() {
    let mut a = app();
    type_str(&mut a, ":list bills");
    assert_eq!(a.mode, Mode::Command);
    assert_eq!(a.handle_key(code(KeyCode::Enter)), Outcome::Continue);
    assert_eq!(a.view, View::List("bills".into()));
    assert_eq!(a.mode, Mode::Normal);
    type_str(&mut a, ":list nope");
    a.handle_key(code(KeyCode::Enter));
    assert_eq!(a.message.as_deref(), Some("unknown list: nope"));
    assert_eq!(a.view, View::List("bills".into()));
    type_str(&mut a, ":q");
    assert_eq!(a.handle_key(code(KeyCode::Enter)), Outcome::Quit);
}

#[test]
fn sidebar_navigation_opens_views() {
    let mut a = app();
    let items = a.sidebar_items();
    assert_eq!(
        items,
        vec![
            View::List("inbox".into()),
            View::Today,
            NEXT_7_DAYS,
            View::All,
            View::Done,
            View::Search,
            View::List("bills".into()),
            View::List("personal".into()),
        ]
    );
    assert_eq!(items[a.sidebar_cursor], View::Today, "opens on Today");
    a.handle_key(key('h'));
    assert_eq!(a.focus, tdo::app::Pane::Sidebar);
    a.handle_key(key('j'));
    a.handle_key(code(KeyCode::Enter));
    assert_eq!(a.view, NEXT_7_DAYS);
    assert_eq!(a.focus, tdo::app::Pane::Tasks);
}

/// #68: the Inbox heads the focus lists: the config's `default_list`, else the list named
/// Inbox, never an arbitrary first list; a hidden or archived Inbox stays out.
#[test]
fn inbox_heads_the_focus_lists() {
    let focus = |s: Snapshot| {
        let a = App::new(s, now());
        a.sidebar_entries()
            .into_iter()
            .take_while(|e| *e != SidebarEntry::Heading("Lists".into()))
            .collect::<Vec<_>>()
    };
    let item = |v: View| SidebarEntry::Item(v);
    assert_eq!(
        focus(snapshot_of(report())),
        vec![
            item(View::List("inbox".into())),
            item(View::Today),
            item(NEXT_7_DAYS),
            item(View::All),
            item(View::Done),
            item(View::Search),
        ]
    );

    let mut s = snapshot_of(report());
    s.config.default_list = Some("personal".into());
    assert_eq!(inbox_list(&s).as_deref(), Some("personal"));
    let a = App::new(s, now());
    assert_eq!(a.sidebar_items()[0], View::List("personal".into()));
    assert_eq!(
        a.sidebar_items()
            .iter()
            .filter(|v| **v == View::List("personal".into()))
            .count(),
        1,
        "not repeated under Lists"
    );
    assert!(a.sidebar_items().contains(&View::List("inbox".into())));

    let mut s = snapshot_of(report());
    s.config.default_list = Some("gone".into());
    assert_eq!(
        inbox_list(&s).as_deref(),
        Some("inbox"),
        "an unknown default_list falls back to the list named Inbox"
    );

    let mut r = report();
    r.collections.retain(|c| c.id != "inbox");
    r.tasks.retain(|t| t.collection != "inbox");
    let s = snapshot_of(r);
    assert_eq!(inbox_list(&s), None, "no first-list fallback");
    assert_eq!(App::new(s, now()).sidebar_items()[0], View::Today);

    for archived in [false, true] {
        let mut s = snapshot_of(report());
        let prefs = s.config.lists.entry("inbox".into()).or_default();
        if archived {
            prefs.archived = true;
        } else {
            prefs.hidden = true;
        }
        let mut a = App::new(s, now());
        assert_eq!(a.sidebar_items()[0], View::Today, "archived: {archived}");
        assert!(!a.sidebar_items().contains(&View::List("inbox".into())));
        // Like `:list`, `0` still opens it.
        a.handle_key(key('0'));
        assert_eq!(a.view, View::List("inbox".into()));
    }
}

#[test]
fn zero_opens_the_inbox() {
    let mut a = app();
    a.handle_key(key('0'));
    assert_eq!(a.view, View::List("inbox".into()));

    let mut r = report();
    r.collections.retain(|c| c.id != "inbox");
    r.tasks.retain(|t| t.collection != "inbox");
    let mut a = App::new(snapshot_of(r), now());
    a.handle_key(key('0'));
    assert_eq!(a.view, View::Today);
    assert_eq!(a.message.as_deref(), Some("no Inbox list"));
}

#[test]
fn tick_recomputes_view_on_new_day() {
    let mut a = app();
    assert!(!titles(&a).contains(&"Pay electricity bill".to_string()));
    a.tick(NY.with_ymd_and_hms(2026, 11, 5, 0, 1, 0).unwrap());
    assert!(titles(&a).contains(&"Pay electricity bill".to_string()));
}

#[test]
fn reload_keeps_selection_by_uid() {
    let mut a = app();
    a.cursor = 1;
    let uid = a.snapshot.tasks[a.selected().unwrap()].uid.clone();
    let mut r = report();
    r.tasks.retain(|t| t.summary != "Renew library books");
    a.reload(snapshot_of(r));
    assert_eq!(a.cursor, 0);
    assert_eq!(a.snapshot.tasks[a.selected().unwrap()].uid, uid);
}

#[test]
fn sidebar_j_from_done_passes_search_to_the_first_list() {
    let mut a = app();
    a.handle_key(key('h'));
    for _ in 0..3 {
        a.handle_key(key('j'));
    }
    assert_eq!(a.sidebar_items()[a.sidebar_cursor], View::Done);
    a.handle_key(key('j'));
    assert_eq!(a.view, View::Search);
    a.handle_key(key('j'));
    a.handle_key(code(KeyCode::Enter));
    assert_eq!(a.view, View::List("bills".into()));
}

#[test]
fn sidebar_movement_keys_open_the_view_under_the_cursor() {
    let mut a = app();
    a.handle_key(key('3'));
    a.cursor = 1;
    a.handle_key(key('h'));
    let opened = |a: &App| {
        assert_eq!(a.view, a.sidebar_items()[a.sidebar_cursor]);
        assert_eq!(a.cursor, 0, "task cursor starts at the top");
        assert_eq!(a.focus, Pane::Sidebar);
    };
    a.handle_key(key('j'));
    assert_eq!(a.view, View::Done);
    opened(&a);
    a.handle_key(key('k'));
    assert_eq!(a.view, View::All);
    opened(&a);
    let last = a.sidebar_items().len() - 1;
    a.handle_key(key('G'));
    assert_eq!(a.sidebar_cursor, last);
    opened(&a);
    type_str(&mut a, "gg");
    assert_eq!(a.sidebar_cursor, 0);
    opened(&a);
    a.cursor = 1;
    a.handle_key(key('k'));
    assert_eq!(
        a.cursor, 1,
        "no move at the top: the open view keeps its cursor"
    );
    a.page = 3;
    a.handle_key(ctrl('d'));
    assert_eq!(a.sidebar_cursor, 3);
    a.handle_key(ctrl('d'));
    assert_eq!(a.sidebar_cursor, 6);
    a.handle_key(ctrl('d'));
    assert_eq!(a.sidebar_cursor, last);
    a.handle_key(ctrl('u'));
    assert_eq!(a.sidebar_cursor, last - 3);
    opened(&a);
}

#[test]
fn reopening_the_open_view_keeps_its_search_and_cursor() {
    let mut a = app();
    a.handle_key(key('3'));
    a.handle_key(key('/'));
    type_str(&mut a, "pay");
    a.handle_key(code(KeyCode::Enter));
    a.cursor = 1;
    let kept = |a: &App, how: &str| {
        assert_eq!(a.view, View::All, "{how}");
        assert_eq!(a.search.as_deref(), Some("pay"), "{how}");
        assert_eq!(a.cursor, 1, "{how}");
    };
    a.handle_key(key('h'));
    a.handle_key(key('l'));
    kept(&a, "h then l");
    assert_eq!(a.focus, Pane::Tasks);
    a.handle_key(key('h'));
    a.handle_key(code(KeyCode::Enter));
    kept(&a, "h then Enter");
    a.handle_key(key('3'));
    kept(&a, "2 on All");
    a.handle_key(key('4'));
    assert_eq!(
        (a.cursor, a.search.as_deref()),
        (0, None),
        "another view starts afresh"
    );
}

#[test]
fn sidebar_move_that_stays_put_keeps_a_view_missing_from_the_sidebar() {
    let mut s = snapshot_of(report());
    s.config.lists.entry("inbox".into()).or_default().hidden = true;
    let mut a = App::new(s, now());
    a.handle_key(key('0'));
    a.handle_key(key('h'));
    a.handle_key(key('k'));
    assert_eq!(
        a.view,
        View::List("inbox".into()),
        "k at the top opens nothing"
    );
    type_str(&mut a, "gg");
    assert_eq!(
        a.view,
        View::List("inbox".into()),
        "gg at the top opens nothing"
    );
    a.handle_key(key('j'));
    assert_eq!(a.view, a.sidebar_items()[1], "j steps from the drawn entry");
}

#[test]
fn reload_puts_the_sidebar_cursor_on_the_open_view() {
    let mut a = app();
    a.handle_key(key('h'));
    while a.view != View::List("bills".into()) {
        a.handle_key(key('j'));
    }
    let bills = a.sidebar_cursor;
    a.sidebar_cursor = 0;
    a.reload(snapshot_of(report()));
    assert_eq!(a.sidebar_cursor, bills);

    let mut r = report();
    r.collections.retain(|c| c.id != "bills");
    r.tasks.retain(|t| t.collection != "bills");
    a.reload(snapshot_of(r));
    assert_eq!(a.view, View::Today);
    assert_eq!(a.sidebar_items()[a.sidebar_cursor], View::Today);
}

#[test]
fn snapshot_keeps_load_errors_and_errors_command_toggles_overlay() {
    let mut r = report();
    r.errors.push((
        PathBuf::from("bills/broken.ics"),
        "synthetic parse error".into(),
    ));
    let mut a = App::new(snapshot_of(r), now());
    assert_eq!(a.snapshot.errors.len(), 1);
    assert!(!a.show_errors);
    type_str(&mut a, ":errors");
    a.handle_key(code(KeyCode::Enter));
    assert!(a.show_errors);
    type_str(&mut a, ":errors");
    a.handle_key(code(KeyCode::Enter));
    assert!(!a.show_errors);
    type_str(&mut a, ":errors");
    a.handle_key(code(KeyCode::Enter));
    a.handle_key(code(KeyCode::Esc));
    assert!(!a.show_errors, "Esc closes the overlay");
}

#[test]
fn successful_reload_clears_reload_failed_message() {
    let mut a = app();
    a.reload_failed("synthetic io error");
    assert_eq!(
        a.message.as_deref(),
        Some("reload failed: synthetic io error")
    );
    a.reload(snapshot_of(report()));
    assert_eq!(a.message, None);
    // Other messages survive a reload.
    a.handle_key(key('J'));
    a.reload(snapshot_of(report()));
    assert!(a.message.as_deref().unwrap().starts_with("J/K reorder"));
}

#[test]
fn reload_keeps_sidebar_cursor() {
    let mut a = app();
    a.handle_key(key('h'));
    for _ in 0..3 {
        a.handle_key(key('j'));
    }
    let before = a.sidebar_cursor;
    assert_eq!(a.sidebar_items()[before], View::Done);
    a.reload(snapshot_of(report()));
    assert_eq!(a.sidebar_cursor, before);
    assert_eq!(a.focus, tdo::app::Pane::Sidebar);
}

#[test]
fn narrow_navigation_skips_hidden_details_and_resize_restores_visible_focus() {
    let mut a = app();
    a.cursor = 1;
    let selected = a.snapshot.tasks[a.selected().unwrap()].uid.clone();
    a.resize(109, 30);
    a.handle_key(key('l'));
    assert_eq!(a.focus, Pane::Tasks);
    a.handle_key(code(KeyCode::Tab));
    assert_eq!(a.focus, Pane::Sidebar);
    a.handle_key(code(KeyCode::Tab));
    assert_eq!(a.focus, Pane::Tasks);
    a.resize(110, 30);
    a.handle_key(key('l'));
    assert_eq!(a.focus, Pane::Details);
    a.resize(80, 20);
    assert_eq!(a.focus, Pane::Tasks);
    assert_eq!(a.page, 8);
    assert_eq!(a.snapshot.tasks[a.selected().unwrap()].uid, selected);
    a.resize(160, 30);
    a.handle_key(code(KeyCode::Tab));
    assert_eq!(a.focus, Pane::Details);
    a.handle_key(key('h'));
    assert_eq!(a.focus, Pane::Tasks);
    a.handle_key(key('h'));
    assert_eq!(a.focus, Pane::Sidebar);
}

fn list_ids_in_sidebar(a: &App) -> Vec<String> {
    a.sidebar_items()
        .into_iter()
        .filter_map(|v| match v {
            View::List(id) => Some(id),
            _ => None,
        })
        .collect()
}

#[test]
fn m_opens_picker_without_current_list() {
    let mut a = app();
    let task = a.snapshot.tasks[a.selected().unwrap()].clone();
    assert_eq!(a.handle_key(key('m')), Outcome::Continue);
    let p = a.picker.as_ref().expect("picker open");
    assert_eq!(p.action, tdo::app::ListPickerAction::Move(task.uid.clone()));
    let want: Vec<String> = list_ids_in_sidebar(&a)
        .into_iter()
        .filter(|id| *id != task.collection)
        .collect();
    assert_eq!(
        p.targets
            .iter()
            .filter_map(|t| match t {
                tdo::app::PickerTarget::List(id) => Some(id.clone()),
                _ => None,
            })
            .collect::<Vec<_>>(),
        want
    );
    assert_eq!(p.cursor, 0);
}

#[test]
fn picker_enter_requests_move() {
    let mut a = app();
    let uid = selected_uid(&a);
    a.handle_key(key('m'));
    let p = a.picker.as_mut().unwrap();
    p.cursor = p
        .targets
        .iter()
        .rposition(|t| matches!(t, tdo::app::PickerTarget::List(_)))
        .unwrap();
    let to = p.targets[p.cursor].collection().to_owned();
    assert_eq!(
        write_op(a.handle_key(code(KeyCode::Enter))),
        Op::Move { uid, to }
    );
    assert!(a.picker.is_some(), "stays open until the write finishes");
    a.write_finished(Err("blocked".into()));
    assert!(a.picker.is_none());
    assert_eq!(a.message.as_deref(), Some("blocked"));
}

#[test]
fn picker_cursor_clamps() {
    let mut a = app();
    a.handle_key(key('m'));
    let n = a.picker.as_ref().unwrap().targets.len();
    for _ in 0..n + 2 {
        a.handle_key(key('j'));
    }
    assert_eq!(a.picker.as_ref().unwrap().cursor, n - 1);
    for _ in 0..n + 2 {
        a.handle_key(key('k'));
    }
    assert_eq!(a.picker.as_ref().unwrap().cursor, 0);
}

#[test]
fn picker_esc_closes() {
    let mut a = app();
    a.handle_key(key('m'));
    assert_eq!(a.handle_key(code(KeyCode::Esc)), Outcome::Continue);
    assert!(a.picker.is_none());
    a.write_finished(Ok("done".into()));
    assert!(a.picker.is_none());
}

#[test]
fn m_with_single_list_shows_message() {
    let mut r = report();
    let keep = r.tasks[0].collection.clone();
    // A writable task: a read-only one would say why instead.
    r.tasks
        .retain(|t| t.collection == keep && t.parent.is_none() && t.rrule.is_none());
    r.tasks.truncate(1);
    r.collections.retain(|c| c.id == keep);
    let mut a = App::new(snapshot_of(r), now());
    a.handle_key(key('3'));
    a.handle_key(key('m'));
    assert!(a.picker.is_none());
    assert_eq!(a.message.as_deref(), Some("no other list to move to"));
}

fn select(a: &mut App, title: &str) {
    a.cursor = titles(a).iter().position(|t| t == title).unwrap();
}

#[test]
fn i_opens_form_in_insert_mode() {
    let mut a = app();
    let uid = selected_uid(&a);
    assert_eq!(a.handle_key(key('i')), Outcome::Continue);
    let f = a.form.as_ref().expect("form open");
    assert_eq!(f.uid, Some(uid));
    assert_eq!(f.focus(), Some(Field::Title));
    assert_eq!(a.mode, Mode::Insert);
}

#[test]
fn r_opens_repeat_on_a_plain_task() {
    let mut a = app();
    select(&mut a, "Water plants");
    a.handle_key(key('r'));
    let f = a.form.as_ref().unwrap();
    assert_eq!((f.focus(), f.repeat.as_str()), (Some(Field::Repeat), "wed"));
    let mut a = app();
    select(&mut a, "Call the dentist");
    a.handle_key(key('r'));
    let f = a
        .form
        .as_ref()
        .expect("the card opens on a task that does not repeat");
    assert_eq!((f.focus(), f.repeat.as_str()), (Some(Field::Repeat), ""));
    assert_eq!(a.mode, Mode::Insert);

    // A subtask has a repeat field too.
    let mut a = app();
    a.handle_key(key('3'));
    select(&mut a, "Packing list");
    a.handle_key(code(KeyCode::Enter));
    select(&mut a, "Passport");
    a.handle_key(key('r'));
    assert_eq!(a.form.as_ref().unwrap().focus(), Some(Field::Repeat));
}

#[test]
fn capital_a_opens_card_on_alert() {
    let mut a = app();
    select(&mut a, "Call the dentist");
    a.handle_key(key('A'));
    let f = a.form.as_ref().expect("the card opens");
    assert_eq!(f.focus(), Some(Field::Alert));
    assert_eq!(a.mode, Mode::Insert);

    let mut a = app();
    a.handle_key(key('3'));
    select(&mut a, "Packing list");
    a.handle_key(code(KeyCode::Enter));
    select(&mut a, "Passport");
    a.handle_key(key('A'));
    assert_eq!(a.form.as_ref().unwrap().focus(), Some(Field::Alert));
}

/// Open the card on the selected task and type `s` into the Repeat field.
fn card_with_repeat(a: &mut App, s: &str) {
    a.handle_key(key('r'));
    a.handle_key(ctrl('u'));
    type_str(a, s);
}

#[test]
fn esc_in_card_writes_nothing() {
    let mut a = app();
    select(&mut a, "Call the dentist");
    a.handle_key(key('i'));
    type_str(&mut a, " today");
    a.handle_key(code(KeyCode::Tab));
    a.handle_key(code(KeyCode::Enter)); // List: the picker
    assert!(a.picker.is_some());
    a.handle_key(code(KeyCode::Enter)); // choose the first other list
    assert!(a.picker.is_none());
    a.handle_key(code(KeyCode::Tab));
    a.handle_key(key(' ')); // Type: project
    a.handle_key(code(KeyCode::Tab));
    a.handle_key(ctrl('u')); // Due cleared
    assert_eq!(a.handle_key(code(KeyCode::Esc)), Outcome::Continue);
    assert!(
        a.form.as_ref().unwrap().discarding,
        "asks before discarding"
    );
    assert_eq!(a.handle_key(key('y')), Outcome::Continue);
    assert!(a.form.is_none() && a.picker.is_none());
    assert_eq!(a.mode, Mode::Normal);
    assert!(a.message.is_none());
}

#[test]
fn card_list_field_picks_without_writing() {
    let mut a = app();
    let task = a.snapshot.tasks[a.selected().unwrap()].clone();
    a.handle_key(key('i'));
    a.handle_key(code(KeyCode::Tab));
    assert_eq!(a.form.as_ref().unwrap().focus(), Some(Field::List));
    assert_eq!(a.handle_key(code(KeyCode::Enter)), Outcome::Continue);
    let p = a.picker.as_ref().expect("picker open");
    assert_eq!(
        p.action,
        tdo::app::ListPickerAction::SetList,
        "picking for the card"
    );
    assert!(
        !p.targets
            .iter()
            .any(|t| matches!(t,tdo::app::PickerTarget::List(id) if id==&task.collection))
    );
    a.handle_key(key('j'));
    let to = a.picker.as_ref().unwrap().targets[1]
        .collection()
        .to_owned();
    assert_eq!(a.handle_key(code(KeyCode::Enter)), Outcome::Continue);
    assert!(a.picker.is_none());
    assert_eq!(a.form.as_ref().unwrap().list, to);
    // Esc in the picker leaves the card as it was.
    a.handle_key(code(KeyCode::Enter));
    a.handle_key(code(KeyCode::Esc));
    assert!(a.picker.is_none() && a.form.is_some());
    assert_eq!(
        write_op(a.handle_key(ctrl('s'))),
        Op::Save {
            uid: task.uid,
            changes: vec![],
            to: Some(to),
        }
    );
}

/// Review Focus 3 through the card: the gate refuses an unverified repeat; the card stays
/// open with the text and the reason.
#[test]
fn refused_save_keeps_card_and_text() {
    let mut a = app();
    select(&mut a, "Call the dentist");
    card_with_repeat(&mut a, "2nd tue");
    let op = write_op(a.handle_key(code(KeyCode::Enter)));
    assert!(matches!(op, Op::Save { .. }), "{op:?}");
    a.write_refused();
    a.write_finished(Err("months-nth-weekday repeats are not verified yet".into()));
    let f = a.form.as_ref().expect("card stays open");
    assert_eq!(f.repeat, "2nd tue");
    assert_eq!(f.focus(), Some(Field::Repeat));
    assert_eq!(
        f.error.as_deref(),
        Some("months-nth-weekday repeats are not verified yet")
    );
    assert_eq!(a.mode, Mode::Insert);
}

/// Review Focus 2: a sync reload while the card is open keeps the typing, and the save goes
/// against the snapshot the card opened on.
#[test]
fn sync_reload_keeps_card_text() {
    let mut a = app();
    on_rent(&mut a);
    let uid = selected_uid(&a);
    a.handle_key(key('i'));
    type_str(&mut a, " now");
    let base_due = a.snapshot.tasks[a.snapshot.find(&uid).unwrap()].due.clone();
    a.reload(snapshot_of(rent_advanced()));
    let f = a.form.as_ref().expect("card stays open");
    assert_eq!(f.title, "Pay rent now");
    assert_eq!(f.uid.as_deref(), Some(uid.as_str()));
    let ws = a.write_snapshot();
    assert_eq!(ws.tasks[ws.find(&uid).unwrap()].due, base_due, "the base");
    assert_ne!(
        a.snapshot.tasks[a.snapshot.find(&uid).unwrap()].due,
        base_due
    );
    assert_eq!(
        write_op(a.handle_key(code(KeyCode::Enter))),
        Op::Save {
            uid,
            changes: vec![Change::Summary("Pay rent now".into())],
            to: None,
        }
    );
}

#[test]
fn save_requests_edit_with_changes() {
    let mut a = app();
    let task = a.snapshot.tasks[a.selected().unwrap()].clone();
    a.handle_key(key('i'));
    a.handle_key(key('!'));
    assert_eq!(
        write_op(a.handle_key(code(KeyCode::Enter))),
        Op::Save {
            uid: task.uid.clone(),
            changes: vec![Change::Summary(format!("{}!", task.summary))],
            to: None,
        }
    );
    assert!(a.form.is_some(), "open until the write finishes");
    a.write_finished(Ok("saved".into()));
    assert!(a.form.is_none());
    assert_eq!(a.mode, Mode::Normal);
    assert_eq!(a.message.as_deref(), Some("saved"));
}

#[test]
fn save_without_changes_closes_with_message() {
    let mut a = app();
    a.handle_key(key('i'));
    assert_eq!(a.handle_key(code(KeyCode::Enter)), Outcome::Continue);
    assert!(a.form.is_none());
    assert_eq!(a.mode, Mode::Normal);
    assert_eq!(a.message.as_deref(), Some("no changes"));
}

#[test]
fn invalid_form_shows_error_without_write() {
    let mut a = app();
    a.handle_key(key('i'));
    a.handle_key(ctrl('u'));
    assert_eq!(a.handle_key(code(KeyCode::Enter)), Outcome::Continue);
    assert_eq!(
        a.form.as_ref().unwrap().error.as_deref(),
        Some("title must not be empty")
    );
}

#[test]
fn failed_write_keeps_form_open_with_error() {
    let mut a = app();
    a.handle_key(key('i'));
    let f = a.form.as_mut().unwrap();
    f.title = "Kept title".into();
    f.notes = "Kept notes".into();
    f.due = "2026-11-10".into();
    f.start = "2026-11-09".into();
    f.repeat = "every 2 months after done".into();
    f.list = "personal".into();
    assert!(matches!(
        a.handle_key(code(KeyCode::Enter)),
        Outcome::Write(_)
    ));
    a.write_finished(Err("projects and checklists cannot be edited yet".into()));
    let f = a.form.as_ref().expect("still open");
    assert_eq!(
        f.error.as_deref(),
        Some("projects and checklists cannot be edited yet")
    );
    assert_eq!(f.title, "Kept title");
    assert_eq!(f.notes, "Kept notes");
    assert_eq!(f.due, "2026-11-10");
    assert_eq!(f.start, "2026-11-09");
    assert_eq!(f.repeat, "every 2 months after done");
    assert_eq!(f.list, "personal");
    assert_eq!(a.mode, Mode::Insert);
}

#[test]
fn esc_cancels_without_write() {
    let mut a = app();
    a.handle_key(key('i'));
    a.handle_key(key('!'));
    assert_eq!(a.handle_key(code(KeyCode::Esc)), Outcome::Continue);
    assert!(
        a.form.as_ref().unwrap().discarding,
        "asks before discarding"
    );
    assert_eq!(a.handle_key(key('y')), Outcome::Continue);
    assert!(a.form.is_none());
    assert_eq!(a.mode, Mode::Normal);
    assert!(a.message.is_none());
}

#[test]
fn esc_keeps_dirty_card_on_n() {
    let mut a = app();
    a.handle_key(key('i'));
    a.handle_key(key('!'));
    a.handle_key(code(KeyCode::Esc));
    assert_eq!(a.handle_key(key('n')), Outcome::Continue);
    let f = a.form.as_ref().expect("card stays open");
    assert!(!f.discarding && f.title.ends_with('!'));
    assert_eq!(a.mode, Mode::Insert);
}

#[test]
fn enter_on_notes_requests_editor() {
    let mut a = app();
    a.handle_key(key('i'));
    a.handle_key(code(KeyCode::BackTab));
    assert_eq!(a.form.as_ref().unwrap().focus(), Some(Field::Notes));
    a.form.as_mut().unwrap().set_notes("old".into());
    assert_eq!(
        a.handle_key(code(KeyCode::Enter)),
        Outcome::EditNotes("old".into())
    );
    a.notes_edited(Ok("new\nlines".into()));
    assert_eq!(a.form.as_ref().unwrap().notes, "new\nlines");
    assert_eq!(a.mode, Mode::Insert);
}

#[test]
fn failing_editor_keeps_notes() {
    let mut a = app();
    a.handle_key(key('i'));
    a.form.as_mut().unwrap().set_notes("keep".into());
    a.notes_edited(Err("editor exited with status 1".into()));
    let f = a.form.as_ref().unwrap();
    assert_eq!(f.notes, "keep");
    assert_eq!(
        f.error.as_deref(),
        Some("notes: editor exited with status 1")
    );
}

#[test]
fn overlays_swallow_write_keys() {
    for open in ["help", "errors", "conflicts"] {
        let mut a = app();
        match open {
            "help" => a.show_help = true,
            "errors" => a.show_errors = true,
            _ => a.show_conflicts = true,
        }
        for k in ["x", " ", "t", "]", "dd", "u", "i", "m", "r"] {
            let outs = type_keys(&mut a, k);
            assert!(outs.iter().all(|o| *o == Outcome::Continue), "{open}: {k}");
            assert!(a.form.is_none() && a.picker.is_none(), "{open}: {k}");
        }
        assert_eq!(a.handle_key(ctrl('r')), Outcome::Continue, "{open}");
    }
}

#[test]
fn paste_goes_to_form_and_never_runs_keys() {
    let mut a = app();
    let before = a.snapshot.tasks.clone();
    assert_eq!(a.paste("x\ndd"), Outcome::Continue);
    assert!(a.form.is_none() && a.message.is_none());
    a.handle_key(key('i'));
    a.handle_key(ctrl('u'));
    assert_eq!(a.paste("fix door\nand window"), Outcome::Continue);
    let f = a.form.as_ref().expect("form stays open");
    assert_eq!(f.title, "fix door and window");
    assert_eq!(format!("{:?}", a.snapshot.tasks), format!("{before:?}"));
}

#[test]
fn success_messages_clear_after_a_few_seconds() {
    let t0 = now();
    let secs = |n| t0 + chrono::Duration::seconds(n);
    let mut a = app();
    a.sync_finished("sync done".into());
    a.expire_message(t0); // the loop's first look starts the clock
    a.expire_message(secs(4));
    assert_eq!(a.message.as_deref(), Some("sync done"));
    a.expire_message(secs(5));
    assert_eq!(a.message, None);

    a.write_finished(Ok("done".into()));
    a.expire_message(secs(100));
    assert_eq!(
        a.message.as_deref(),
        Some("done"),
        "clock starts when first seen"
    );
    a.expire_message(secs(105));
    assert_eq!(a.message, None);

    // Errors stay until Esc or the next message.
    let mut a = app();
    a.sync_finished("vdirsyncer: connection refused".into());
    a.expire_message(secs(600));
    assert!(a.message.is_some());
    a.write_finished(Err("nothing to undo".into()));
    a.expire_message(secs(600));
    assert_eq!(a.message.as_deref(), Some("nothing to undo"));
}

#[test]
fn newer_message_is_not_cleared_by_old_timer() {
    let t0 = now();
    let mut a = app();
    a.sync_finished("sync done".into());
    a.expire_message(t0);
    a.handle_key(key('J'));
    a.expire_message(t0 + chrono::Duration::seconds(60));
    assert_eq!(
        a.message.as_deref(),
        Some("J/K reorder nested items in the Tasks pane")
    );
}

#[test]
fn reload_drops_a_pending_d() {
    let mut a = app();
    a.handle_key(key('d'));
    a.reload(snapshot_of(report()));
    assert_eq!(
        a.handle_key(key('d')),
        Outcome::Continue,
        "a d before a reload must not pair with one after it"
    );
}

#[test]
fn key_at_uses_the_current_date() {
    // The minute tick is late: the app still thinks it is before midnight.
    let late = NY.with_ymd_and_hms(2026, 11, 4, 23, 59, 50).unwrap();
    let next_day = NY.with_ymd_and_hms(2026, 11, 5, 0, 0, 5).unwrap();
    let mut a = App::new(snapshot_of(report()), late);
    let task = a.snapshot.tasks[a.selected().unwrap()].clone();
    let want = shift_due(
        task.due.as_ref(),
        a.snapshot.tz(),
        next_day.date_naive(),
        DueShift::Today,
    );
    let op = write_op(a.key_at(key('t'), next_day));
    let uid = a.snapshot.tasks[a.selected().unwrap()].uid.clone();
    assert_eq!(
        op,
        Op::Edit {
            uid,
            changes: vec![Change::Due(Some(want))],
        }
    );
}

#[test]
fn failed_reload_after_a_write_stays_visible() {
    let mut a = app();
    a.reload_failed("synthetic io error");
    a.write_finished(Ok("done".into()));
    assert_eq!(
        a.message.as_deref(),
        Some("done · reload failed: synthetic io error")
    );
    // Not a success message: it stays past the timer.
    a.expire_message(now());
    a.expire_message(now() + chrono::Duration::seconds(10));
    assert!(a.message.is_some());
}

/// All just before midnight: "Aged synthetic task", completed 29 local days earlier, is
/// selected and leaves All at midnight, when its completion is 30 days old. No open task leaves
/// a view on time alone, so completed work is the clock-driven case.
fn all_before_completion_ages_out() -> (App, DateTime<Tz>) {
    let before = NY.with_ymd_and_hms(2026, 11, 4, 23, 59, 59).unwrap();
    let after = NY.with_ymd_and_hms(2026, 11, 5, 0, 0, 1).unwrap();
    let mut r = report();
    let mut t = r
        .tasks
        .iter()
        .find(|t| t.summary == "Renew library books")
        .unwrap()
        .clone();
    t.uid = "aged-synthetic".into();
    t.summary = "Aged synthetic task".into();
    t.status = Status::Completed;
    // Noon in New York on Oct 6; midnight UTC would be Oct 5 locally.
    t.completed = Some(IcalDateTime::Utc(
        chrono::Utc.with_ymd_and_hms(2026, 10, 6, 16, 0, 0).unwrap(),
    ));
    t.due = None;
    t.parent = None;
    r.tasks.push(t);
    let mut a = App::new(snapshot_of(r), before);
    a.handle_key(key('3'));
    assert_eq!(a.view, View::All);
    a.cursor = titles(&a)
        .iter()
        .position(|t| t == "Aged synthetic task")
        .expect("in All before midnight");
    assert_eq!(selected_uid(&a), "aged-synthetic");
    (a, after)
}

/// Whether the selection is no longer the aged task.
fn moved_off_aged(a: &App) -> bool {
    a.selected().map(|i| a.snapshot.tasks[i].uid.as_str()) != Some("aged-synthetic")
}

#[test]
fn next_days_keeps_a_task_that_becomes_overdue() {
    let before = NY.with_ymd_and_hms(2026, 11, 4, 23, 59, 59).unwrap();
    let after = NY.with_ymd_and_hms(2026, 11, 5, 0, 0, 1).unwrap();
    let mut a = App::new(snapshot_of(report()), before);
    a.handle_key(key('2'));
    assert_eq!(a.view, NEXT_7_DAYS);
    a.cursor = titles(&a).iter().position(|t| t == "Water plants").unwrap();
    let uid = selected_uid(&a);
    a.tick(after);
    assert_eq!(selected_uid(&a), uid);
}

#[test]
fn key_is_dropped_when_the_clock_moves_the_selection() {
    let (mut a, after) = all_before_completion_ages_out();
    assert_eq!(a.key_at(key('x'), after), Outcome::Continue);
    assert!(a.message.is_some(), "the user is told why nothing happened");
    assert!(moved_off_aged(&a));
}

#[test]
fn pending_d_does_not_carry_over_to_another_task() {
    let (mut a, after) = all_before_completion_ages_out();
    let before = a.now;
    assert_eq!(a.key_at(key('d'), before), Outcome::Continue);
    assert_eq!(a.key_at(key('d'), after), Outcome::Continue);
    assert_eq!(
        a.key_at(key('d'), after),
        Outcome::Continue,
        "the dropped second d does not arm a new pending d"
    );
    assert!(moved_off_aged(&a));
}

#[test]
fn tick_that_moves_the_selection_clears_a_pending_d() {
    let (mut a, after) = all_before_completion_ages_out();
    a.handle_key(key('d'));
    a.tick(after);
    assert!(moved_off_aged(&a));
    assert_eq!(a.handle_key(key('d')), Outcome::Continue);
}

#[test]
fn successful_reload_clears_a_reload_error_shown_after_a_write() {
    let mut a = app();
    a.reload_failed("synthetic io error");
    a.write_finished(Ok("done".into()));
    a.reload(snapshot_of(report()));
    assert_eq!(a.message, None);
}

#[test]
fn form_input_survives_the_clock_moving_the_selection() {
    let (mut a, after) = all_before_completion_ages_out();
    let before = a.now;
    let uid = selected_uid(&a);
    a.key_at(key('i'), before);
    a.key_at(ctrl('u'), before);
    a.key_at(key('1'), before);
    a.key_at(key('0'), after);
    let op = write_op(a.key_at(code(KeyCode::Enter), after));
    assert_eq!(
        op,
        Op::Save {
            uid,
            changes: vec![Change::Summary("10".into())],
            to: None,
        }
    );
    assert!(moved_off_aged(&a));
}

#[test]
fn command_and_search_input_survive_the_clock_moving_the_selection() {
    let (mut a, after) = all_before_completion_ages_out();
    a.key_at(key(':'), a.now);
    a.key_at(key('q'), after);
    assert_eq!(a.key_at(code(KeyCode::Enter), after), Outcome::Quit);
    assert!(moved_off_aged(&a));

    let (mut a, after) = all_before_completion_ages_out();
    a.key_at(key('/'), a.now);
    a.key_at(key('w'), after);
    assert_eq!(a.search.as_deref(), Some("w"));
    assert!(moved_off_aged(&a));
}

#[test]
fn picker_survives_the_clock_moving_the_selection() {
    let (mut a, after) = all_before_completion_ages_out();
    let uid = selected_uid(&a);
    a.key_at(key('m'), a.now);
    // The picker's first choice for an Inbox task is a parent there, so it reparents.
    match write_op(a.key_at(code(KeyCode::Enter), after)) {
        Op::Move { uid: moved, .. } | Op::Reparent { uid: moved, .. } => assert_eq!(moved, uid),
        other => panic!("expected a move or reparent, got {other:?}"),
    }
    assert!(moved_off_aged(&a));
}

fn select_tax_return(a: &mut App) {
    a.handle_key(key('3'));
    a.cursor = titles(a)
        .iter()
        .position(|t| t == "Prepare tax return")
        .unwrap();
}

#[test]
fn x_on_parent_with_open_items_needs_second_x() {
    let mut a = app();
    select_tax_return(&mut a);
    let uid = selected_uid(&a);
    assert!(matches!(a.handle_key(key('x')), Outcome::Continue));
    assert_eq!(
        a.message.as_deref(),
        Some("complete \"Prepare tax return\"? 2 open subtasks: x complete them · X cancel them")
    );
    assert_eq!(
        write_op(a.handle_key(key('x'))),
        Op::Complete { uid: uid.clone() }
    );
    // Space confirms too.
    a.handle_key(key('x'));
    assert_eq!(write_op(a.handle_key(key(' '))), Op::Complete { uid });
}

#[test]
fn n_means_no_to_a_question_and_keeps_the_task_selected() {
    for c in ['n', 'N'] {
        let mut a = app();
        select_tax_return(&mut a);
        let uid = selected_uid(&a);
        a.handle_key(key('x'));
        assert_eq!(a.handle_key(key(c)), Outcome::Continue);
        assert!(a.message.is_none(), "{c}");
        assert_eq!(selected_uid(&a), uid, "{c}");
        assert!(matches!(a.handle_key(key('x')), Outcome::Continue));
        assert!(a.message.is_some(), "{c}: asks again");
    }
}

#[test]
fn other_key_cancels_parent_confirmation() {
    let mut a = app();
    select_tax_return(&mut a);
    a.handle_key(key('x'));
    assert!(a.message.is_some());
    a.handle_key(key('j'));
    assert!(a.message.is_none());
    select_tax_return(&mut a);
    // The next x asks again instead of completing.
    assert!(matches!(a.handle_key(key('x')), Outcome::Continue));
    assert!(a.message.is_some());
}

#[test]
fn reload_drops_parent_confirmation_and_its_message() {
    let mut a = app();
    select_tax_return(&mut a);
    let uid = selected_uid(&a);
    a.handle_key(key('x'));
    assert!(a.message.is_some());
    a.reload(a.snapshot.clone());
    assert!(a.message.is_none(), "the confirmation no longer applies");
    // The next x asks again instead of completing.
    assert_eq!(selected_uid(&a), uid);
    assert!(matches!(a.handle_key(key('x')), Outcome::Continue));
    assert!(a.message.is_some());

    // Another message survives the reload.
    let mut a = app();
    select_tax_return(&mut a);
    a.message = Some("something else".into());
    a.reload(a.snapshot.clone());
    assert_eq!(a.message.as_deref(), Some("something else"));
}

/// Next 7 Days with "Prepare tax return" (a parent with open items) due today, selected, and
/// `x` asking to confirm.
fn tax_return_confirming() -> (App, String) {
    let mut r = report();
    let parent = r
        .tasks
        .iter_mut()
        .find(|t| t.summary == "Prepare tax return")
        .unwrap();
    parent.due = Some(IcalDateTime::Date(now().date_naive()));
    let uid = parent.uid.clone();
    let mut a = App::new(snapshot_of(r), now());
    a.handle_key(key('2'));
    assert_eq!(a.view, NEXT_7_DAYS);
    a.cursor = titles(&a)
        .iter()
        .position(|t| t == "Prepare tax return")
        .unwrap();
    a.handle_key(key('x'));
    assert!(a.message.is_some());
    (a, uid)
}

#[test]
fn tick_moving_the_selection_drops_parent_confirmation_and_its_message() {
    let (mut a, _) = tax_return_confirming();
    // Eight days earlier the parent is due past the window and leaves the view; nothing in
    // the standard fixture is left in it then.
    a.tick(now() - chrono::Duration::days(8));
    assert!(a.selected().is_none());
    assert!(a.message.is_none(), "the confirmation no longer applies");
}

#[test]
fn tick_keeping_the_selection_keeps_parent_confirmation() {
    let (mut a, uid) = tax_return_confirming();
    // Tomorrow the parent is overdue and stays in Next 7 Days.
    a.tick(now() + chrono::Duration::days(1));
    assert_eq!(selected_uid(&a), uid);
    assert!(a.message.is_some());
}

#[test]
fn x_on_parent_with_all_items_done_completes_at_once() {
    let mut a = app();
    select_tax_return(&mut a);
    let uid = selected_uid(&a);
    for t in &mut a.snapshot.tasks {
        if t.parent.as_deref() == Some(uid.as_str()) {
            t.status = twydo_core::model::Status::Completed;
        }
    }
    assert_eq!(write_op(a.handle_key(key('x'))), Op::Complete { uid });
    assert!(a.message.is_none());
}

#[test]
fn x_on_parent_with_one_open_item_uses_the_singular() {
    let mut a = app();
    select_tax_return(&mut a);
    let uid = selected_uid(&a);
    let child = a
        .snapshot
        .tasks
        .iter()
        .position(|t| t.parent.as_deref() == Some(uid.as_str()))
        .unwrap();
    a.snapshot.tasks[child].status = twydo_core::model::Status::Completed;
    a.handle_key(key('x'));
    assert_eq!(
        a.message.as_deref(),
        Some("complete \"Prepare tax return\"? 1 open subtask: x complete it · X cancel it")
    );
}

fn write_req(o: Outcome) -> Request {
    match o {
        Outcome::Write(req) => req,
        other => panic!("expected a write, got {other:?}"),
    }
}

/// The report after "Pay rent" (repeating) was completed: 2Do's live task keeps its UID and
/// moves to its next due date.
fn rent_advanced() -> twydo_core::vdir::LoadReport {
    let mut r = report();
    let rent = r
        .tasks
        .iter_mut()
        .find(|t| t.summary == "Pay rent")
        .unwrap();
    rent.due = Some(twydo_core::ical::value::IcalDateTime::Date(
        chrono::NaiveDate::from_ymd_opt(2026, 12, 7).unwrap(),
    ));
    r
}

/// Open the bills list with the cursor on "Pay rent"; returns its row.
fn on_rent(a: &mut App) -> usize {
    type_str(a, ":list bills");
    a.handle_key(code(KeyCode::Enter));
    let row = titles(a).iter().position(|t| t == "Pay rent").unwrap();
    a.cursor = row;
    row
}

#[test]
fn completing_a_repeat_keeps_the_cursor_on_its_row() {
    let mut a = app();
    let row = on_rent(&mut a);
    let rent = selected_uid(&a);
    assert_eq!(
        write_op(a.handle_key(key('x'))),
        Op::Complete { uid: rent.clone() }
    );
    a.reload(snapshot_of(rent_advanced()));
    assert_ne!(
        titles(&a).iter().position(|t| t == "Pay rent"),
        Some(row),
        "the next occurrence sorts elsewhere"
    );
    assert_eq!(a.cursor, row, "the cursor stays where it was");
    assert_ne!(selected_uid(&a), rent);
}

#[test]
fn reload_after_a_repeat_completion_follows_the_selection_again() {
    let mut a = app();
    on_rent(&mut a);
    a.handle_key(key('x'));
    a.reload(snapshot_of(rent_advanced()));
    let uid = selected_uid(&a);
    // A later reload (the file watcher, a sync) keeps the cursor on the selected task.
    let mut r = rent_advanced();
    r.tasks.retain(|t| t.summary != "Pay water bill");
    a.reload(snapshot_of(r));
    assert_eq!(selected_uid(&a), uid);
}

#[test]
fn a_refused_repeat_completion_keeps_the_selection() {
    let mut a = app();
    on_rent(&mut a);
    let rent = selected_uid(&a);
    write_req(a.handle_key(key('x')));
    // The write waited on a sync that reordered the list, then was refused; the loop
    // reloads after a refusal too.
    a.write_refused();
    let mut r = report();
    r.tasks.retain(|t| t.summary != "Pay water bill");
    a.reload(snapshot_of(r));
    assert_eq!(
        selected_uid(&a),
        rent,
        "rent is still open and still selected"
    );
}

// ---- The new row: `o`, `O`, `a` and the Enter chain ----

fn create_op(o: Outcome) -> NewTask {
    match write_op(o) {
        Op::Create(t) => t,
        other => panic!("expected a create, got {other:?}"),
    }
}

fn target(collection: &str, parent: Option<&str>, due_today: bool) -> NewTarget {
    NewTarget {
        collection: collection.into(),
        parent: parent.map(str::to_string),

        due_today,
    }
}

/// `r` plus an undated task `title` (UID `uid`) in `collection`, an item of `parent`: what the
/// vdir holds after the row's save, as the reload before `write_finished` sees it.
fn with_task(
    mut r: twydo_core::vdir::LoadReport,
    uid: &str,
    title: &str,
    collection: &str,
    parent: Option<&str>,
) -> twydo_core::vdir::LoadReport {
    let mut t = r
        .tasks
        .iter()
        .find(|t| t.summary == "Renew library books")
        .unwrap()
        .clone();
    t.uid = uid.into();
    t.summary = title.into();
    t.collection = collection.into();
    t.path = PathBuf::from(format!("{collection}/{uid}.ics"));
    t.due = None;
    t.parent = parent.map(str::to_string);
    r.tasks.push(t);
    r
}

/// The All view with the cursor on `title`.
fn in_all(a: &mut App, title: &str) {
    a.handle_key(key('3'));
    select(a, title);
}

const PACKING: &str = "sv-personal-2";

#[test]
fn o_in_list_targets_that_list() {
    let mut a = app();
    on_rent(&mut a);
    let rent = selected_uid(&a);
    assert_eq!(a.handle_key(key('o')), Outcome::Continue);
    assert_eq!(a.mode, Mode::Insert);
    let r = a.new_row.as_ref().expect("row open");
    assert_eq!(r.target, target("bills", None, false));
    assert_eq!((r.below, r.anchor.as_deref()), (true, Some(rent.as_str())));
    type_str(&mut a, "Pay gas");
    assert_eq!(a.new_row.as_ref().unwrap().title, "Pay gas");
    assert_eq!(
        create_op(a.handle_key(code(KeyCode::Enter))),
        NewTask::plain("bills", "Pay gas")
    );
    // The row stays until the write reports back; then the cursor follows the new task.
    assert!(a.new_row.is_some());
    a.reload(snapshot_of(with_task(
        report(),
        "new-1",
        "Pay gas",
        "bills",
        None,
    )));
    common::answer_added(&mut a, "added", "new-1");
    assert!(a.new_row.is_none());
    assert_eq!(a.mode, Mode::Normal);
    assert_eq!(selected_uid(&a), "new-1");
    assert_eq!(a.message.as_deref(), Some("added"));
}

#[test]
fn o_in_today_is_due_today_in_default_list() {
    let mut a = app();
    assert_eq!(a.view, View::Today);
    a.handle_key(key('o'));
    assert_eq!(
        a.new_row.as_ref().unwrap().target,
        target("inbox", None, true),
        "no default_list in the config: the list named Inbox"
    );
    type_str(&mut a, "Stretch");
    let today = now().date_naive();
    assert_eq!(
        create_op(a.handle_key(code(KeyCode::Enter))),
        NewTask {
            due: Some(Due::Date(today)),
            ..NewTask::plain("inbox", "Stretch")
        }
    );

    // The config's default_list wins; an unknown one falls back to Inbox, then the first list.
    let mut s = snapshot_of(report());
    s.config.default_list = Some("personal".into());
    assert_eq!(default_list(&s), "personal");
    let mut a = App::new(s.clone(), now());
    a.handle_key(key('o'));
    assert_eq!(
        a.new_row.as_ref().unwrap().target,
        target("personal", None, true)
    );
    s.config.default_list = Some("gone".into());
    assert_eq!(default_list(&s), "inbox");
    let mut r = report();
    r.collections.retain(|c| c.id != "inbox");
    r.tasks.retain(|t| t.collection != "inbox");
    assert_eq!(default_list(&snapshot_of(r)), "bills");
}

#[test]
fn o_on_item_targets_parent() {
    let mut a = app();
    in_all(&mut a, "Packing list");
    a.handle_key(code(KeyCode::Enter));
    select(&mut a, "Charger");
    let charger = selected_uid(&a);
    a.handle_key(key('o'));
    let r = a.new_row.as_ref().unwrap();
    assert_eq!(r.target, target("personal", Some(PACKING), false));
    assert_eq!(r.anchor.as_deref(), Some(charger.as_str()));
    type_str(&mut a, "Socks");
    assert_eq!(
        write_op(a.handle_key(code(KeyCode::Enter))),
        Op::CreateAt {
            task: NewTask {
                parent: Some(PACKING.into()),
                ..NewTask::plain("personal", "Socks")
            },
            anchor: charger,
            placement: twydo_core::edit::Placement::After,
        }
    );
}

#[test]
#[allow(non_snake_case)]
fn O_opens_above() {
    let mut a = app();
    on_rent(&mut a);
    let rent = selected_uid(&a);
    a.handle_key(key('O'));
    let r = a.new_row.as_ref().unwrap();
    assert_eq!((r.below, r.anchor.as_deref()), (false, Some(rent.as_str())));
    assert_eq!(r.target, target("bills", None, false));
}

#[test]
fn enter_in_parent_chains_next_item() {
    let mut a = app();
    in_all(&mut a, "Packing list");
    a.handle_key(key('a'));
    type_str(&mut a, "Socks");
    let item = NewTask {
        parent: Some(PACKING.into()),
        ..NewTask::plain("personal", "Socks")
    };
    assert_eq!(create_op(a.handle_key(code(KeyCode::Enter))), item);
    a.reload(snapshot_of(with_task(
        report(),
        "new-1",
        "Socks",
        "personal",
        Some(PACKING),
    )));
    common::answer_added(&mut a, "added", "new-1");
    let parent = a.snapshot.find(PACKING).unwrap();
    let last = a
        .visible_rows()
        .iter()
        .rfind(|r| a.snapshot.parent(r.task) == Some(parent))
        .map(|r| a.snapshot.tasks[r.task].uid.clone())
        .unwrap();
    assert_ne!(
        last, "new-1",
        "the timestamp-free reload sorts the saved item before existing items"
    );
    let r = a.new_row.as_ref().expect("the next item's row opens");
    assert_eq!(r.title, "");
    assert_eq!((r.below, r.anchor.as_deref()), (true, Some(last.as_str())));
    assert_eq!(r.target, target("personal", Some(PACKING), false));
    assert_eq!(a.mode, Mode::Insert);
    assert_eq!(
        selected_uid(&a),
        "new-1",
        "the cursor follows the saved item"
    );
    type_str(&mut a, "Hat");
    assert_eq!(
        create_op(a.handle_key(code(KeyCode::Enter))),
        NewTask {
            summary: "Hat".into(),
            ..item
        }
    );
}

/// The daemon can answer a save before the snapshot holding the new item arrives. The chain's
/// row must still end up after the parent's last item once that snapshot lands.
#[test]
fn chain_row_follows_items_that_arrive_after_the_answer() {
    let mut a = app();
    in_all(&mut a, "Packing list");
    a.handle_key(key('a'));
    type_str(&mut a, "Socks");
    create_op(a.handle_key(code(KeyCode::Enter)));
    common::answer_added(&mut a, "added", "new-1");
    let mut r = with_task(report(), "new-1", "Socks", "personal", Some(PACKING));
    let socks = r.tasks.iter_mut().find(|t| t.uid == "new-1").unwrap();
    socks.order = Some(99);
    a.reload(snapshot_of(r));
    let parent = a.snapshot.find(PACKING).unwrap();
    let last = a
        .visible_rows()
        .iter()
        .rfind(|r| r.depth > 0 && a.snapshot.parent(r.task) == Some(parent))
        .map(|r| a.snapshot.tasks[r.task].uid.clone())
        .unwrap();
    assert_eq!(last, "new-1", "the saved item sorts last");
    assert!(a.new_row.as_ref().is_some_and(|r| r.below));
    assert_eq!(a.new_row_anchor().as_deref(), Some("new-1"));
}

#[test]
fn enter_on_empty_row_closes() {
    let mut a = app();
    for typed in ["", "   "] {
        a.handle_key(key('o'));
        type_str(&mut a, typed);
        assert_eq!(a.handle_key(code(KeyCode::Enter)), Outcome::Continue);
        assert!(a.new_row.is_none());
        assert_eq!(a.mode, Mode::Normal);
    }
}

#[test]
fn esc_discards_row_keeps_saved_items() {
    let mut a = app();
    in_all(&mut a, "Packing list");
    a.handle_key(key('a'));
    type_str(&mut a, "Socks");
    a.handle_key(code(KeyCode::Enter));
    a.reload(snapshot_of(with_task(
        report(),
        "new-1",
        "Socks",
        "personal",
        Some(PACKING),
    )));
    common::answer_added(&mut a, "added", "new-1");
    type_str(&mut a, "Hat");
    assert_eq!(a.handle_key(code(KeyCode::Esc)), Outcome::Continue);
    assert!(a.new_row.is_none() && a.form.is_none());
    assert_eq!(a.mode, Mode::Normal);
    assert!(a.snapshot.find("new-1").is_some(), "the saved item stays");
    assert_eq!(selected_uid(&a), "new-1");
    // Typed text never counts: Esc writes nothing.
    a.handle_key(key('o'));
    type_str(&mut a, "Something");
    assert_eq!(a.handle_key(code(KeyCode::Esc)), Outcome::Continue);
    assert!(a.new_row.is_none());
}

#[test]
fn a_on_parent_opens_row_at_end_and_expands() {
    let mut a = app();
    in_all(&mut a, "Prepare tax return");
    let project = selected_uid(&a);
    assert!(!a.expansion.expanded.contains(&project));
    a.handle_key(key('a'));
    assert!(
        a.expansion.expanded.contains(&project),
        "the parent expands"
    );
    let last_item = |a: &App| {
        let p = a.snapshot.find(&project).unwrap();
        a.visible_rows()
            .iter()
            .filter(|r| a.snapshot.parent(r.task) == Some(p))
            .last()
            .map(|r| a.snapshot.tasks[r.task].uid.clone())
    };
    let r = a.new_row.as_ref().unwrap();
    assert_eq!(r.target, target("bills", Some("sv-bills-4"), false));
    assert_eq!((r.below, r.anchor.clone()), (true, last_item(&a)));
    a.handle_key(code(KeyCode::Esc));

    // On an item: a sibling at the end of the same parent.
    let first = a
        .visible_rows()
        .iter()
        .position(|r| a.snapshot.parent(r.task).is_some())
        .unwrap();
    a.cursor = first;
    a.handle_key(key('a'));
    let r = a.new_row.as_ref().unwrap();
    assert_eq!(r.target.parent.as_deref(), Some("sv-bills-4"));
    assert_eq!(r.anchor, last_item(&a));

    // A parent without items: the row goes under the parent itself.
    let mut rep = report();
    rep.tasks.retain(|t| t.parent.as_deref() != Some(PACKING));
    let mut a = App::new(snapshot_of(rep), now());
    in_all(&mut a, "Packing list");
    a.handle_key(key('a'));
    let r = a.new_row.as_ref().unwrap();
    assert_eq!((r.below, r.anchor.as_deref()), (true, Some(PACKING)));
}

#[test]
fn tab_moves_row_into_card_with_title() {
    let mut a = app();
    on_rent(&mut a);
    a.handle_key(key('o'));
    type_str(&mut a, "Pay gas");
    assert_eq!(a.handle_key(code(KeyCode::Tab)), Outcome::Continue);
    assert!(a.new_row.is_none());
    assert_eq!(a.mode, Mode::Insert);
    let f = a.form.as_ref().expect("the card opens");
    assert_eq!((f.uid.as_deref(), f.title.as_str()), (None, "Pay gas"));
    assert_eq!(f.list, "bills");
    assert_eq!(
        create_op(a.handle_key(ctrl('s'))),
        NewTask::plain("bills", "Pay gas")
    );
    a.reload(snapshot_of(with_task(
        report(),
        "new-1",
        "Pay gas",
        "bills",
        None,
    )));
    common::answer_added(&mut a, "added", "new-1");
    assert!(a.form.is_none());
    assert_eq!(selected_uid(&a), "new-1", "the cursor follows the new task");

    // A checklist item's card has only Title and Notes, and writes no dates even in Today.
    let mut r = report();
    let packing = r.tasks.iter_mut().find(|t| t.uid == PACKING).unwrap();
    packing.due = Some(twydo_core::ical::value::IcalDateTime::Date(
        now().date_naive(),
    ));
    let mut a = App::new(snapshot_of(r), now());
    select(&mut a, "Packing list");
    a.handle_key(key('a'));
    assert!(a.new_row.as_ref().unwrap().target.due_today);
    type_str(&mut a, "Socks");
    a.handle_key(code(KeyCode::Tab));
    let f = a.form.as_ref().unwrap();
    assert_eq!(
        f.fields(),
        vec![
            Field::Title,
            Field::Due,
            Field::Start,
            Field::Repeat,
            Field::Notes
        ]
    );
    assert_eq!(
        create_op(a.handle_key(ctrl('s'))),
        NewTask {
            parent: Some(PACKING.into()),
            due: Some(Due::Date(now().date_naive())),
            ..NewTask::plain("personal", "Socks")
        }
    );
}

/// Review Focus 5: the parent is deleted (on the phone) mid-chain. The row keeps its text
/// through the reload; the next save is refused and the row closes. Earlier items stay.
#[test]
fn chain_after_parent_deleted_closes_row() {
    let mut a = app();
    in_all(&mut a, "Packing list");
    a.handle_key(key('a'));
    type_str(&mut a, "Socks");
    a.handle_key(code(KeyCode::Enter));
    a.reload(snapshot_of(with_task(
        report(),
        "new-1",
        "Socks",
        "personal",
        Some(PACKING),
    )));
    common::answer_added(&mut a, "added", "new-1");
    type_str(&mut a, "Hat");
    let mut gone = with_task(report(), "new-1", "Socks", "personal", Some(PACKING));
    gone.tasks.retain(|t| t.uid != PACKING);
    a.reload(snapshot_of(gone));
    assert_eq!(
        a.new_row.as_ref().unwrap().title,
        "Hat",
        "the text survives"
    );
    let t = create_op(a.handle_key(code(KeyCode::Enter)));
    assert_eq!(t.parent.as_deref(), Some(PACKING));
    assert!(
        a.write_snapshot().find(PACKING).is_none(),
        "a create is checked against the tasks as they are now"
    );
    a.write_refused();
    a.write_finished(Err(format!("no task with UID {PACKING}")));
    assert!(a.new_row.is_none());
    assert_eq!(a.mode, Mode::Normal);
    assert_eq!(
        a.message.as_deref(),
        Some(format!("no task with UID {PACKING}").as_str())
    );
    assert!(a.snapshot.find("new-1").is_some(), "the earlier item stays");
}

/// A refused row save (an unverified item, a sync that would not stop) keeps the row and its
/// text, with the reason.
#[test]
fn refused_row_save_keeps_text() {
    let mut a = app();
    in_all(&mut a, "Packing list");
    a.handle_key(key('a'));
    type_str(&mut a, "Socks");
    a.handle_key(code(KeyCode::Enter));
    a.write_refused();
    a.reload(snapshot_of(report()));
    a.write_finished(Err("checklist items are not verified yet".into()));
    let r = a.new_row.as_ref().expect("the row stays");
    assert_eq!(r.title, "Socks");
    assert_eq!(
        r.error.as_deref(),
        Some("checklist items are not verified yet")
    );
    assert_eq!(a.mode, Mode::Insert);
    // Typing clears the reason.
    type_str(&mut a, "!");
    assert_eq!(a.new_row.as_ref().unwrap().error, None);
}

#[test]
fn status_line_names_target() {
    use ratatui::{Terminal, backend::TestBackend};
    fn status(a: &mut App) -> String {
        a.resize(120, 30);
        let mut term = Terminal::new(TestBackend::new(120, 30)).unwrap();
        term.draw(|f| tdo::ui::draw(f, a)).unwrap();
        let buf = term.backend().buffer().clone();
        (0..120).map(|x| buf[(x, 29)].symbol()).collect()
    }
    let mut a = app();
    a.handle_key(key('o'));
    let s = status(&mut a);
    assert!(s.contains(" INSERT "), "{s}");
    assert!(
        s.contains("Inbox · Due Today · Enter save  Tab more  Esc cancel"),
        "{s}"
    );
    a.handle_key(code(KeyCode::Esc));
    on_rent(&mut a);
    a.handle_key(key('o'));
    assert!(status(&mut a).contains("Bills · No due date ·"));
}

#[test]
fn row_editing_keys_and_paste() {
    let mut a = app();
    a.handle_key(key('o'));
    type_str(&mut a, "Call the plumber");
    a.handle_key(ctrl('w'));
    assert_eq!(a.new_row.as_ref().unwrap().title, "Call the ");
    a.handle_key(code(KeyCode::Backspace));
    assert_eq!(a.new_row.as_ref().unwrap().title, "Call the");
    a.handle_key(ctrl('u'));
    assert_eq!(a.new_row.as_ref().unwrap().title, "");
    assert_eq!(a.paste("Buy\nmilk\n"), Outcome::Continue);
    assert_eq!(a.new_row.as_ref().unwrap().title, "Buy milk");
    // Normal-mode keys type into the row; they never act on the list.
    type_str(&mut a, " x dd");
    assert_eq!(a.new_row.as_ref().unwrap().title, "Buy milk x dd");
}

#[test]
fn c_clones_at_once_and_leaves_no_prefix_behind() {
    let mut a = app();
    select(&mut a, "Call the dentist");
    let uid = selected_uid(&a);
    for _ in 0..2 {
        let op = write_op(a.handle_key(key('c')));
        assert_eq!(op, Op::Clone { uid: uid.clone() });
    }
    assert_eq!(a.handle_key(key('p')), Outcome::Continue);
}

#[test]
fn c_does_nothing_in_the_sidebar_or_under_an_overlay() {
    let mut a = app();
    select(&mut a, "Call the dentist");
    a.handle_key(key('?'));
    assert_eq!(a.handle_key(key('c')), Outcome::Continue);
    let mut a = app();
    a.focus = Pane::Sidebar;
    assert_eq!(a.handle_key(key('c')), Outcome::Continue);
}

/// `report` with an open clone, "u-clone", of the task called `title`.
fn with_clone_of(title: &str) -> twydo_core::vdir::LoadReport {
    let mut r = report();
    let mut t = r.tasks.iter().find(|t| t.summary == title).unwrap().clone();
    t.uid = "u-clone".into();
    t.path = t.path.with_file_name("u-clone.ics");
    t.status = twydo_core::model::Status::Open;
    (t.completed, t.due, t.start) = (None, None, None);
    r.tasks.push(t);
    r
}

#[test]
fn the_cursor_goes_to_the_clone_in_its_view_or_its_list() {
    let mut a = app();
    type_str(&mut a, ":list inbox");
    a.handle_key(code(KeyCode::Enter));
    let view = a.view.clone();
    select(&mut a, "Call the dentist");
    a.reload(snapshot_of(with_clone_of("Call the dentist")));
    a.follow_clone("u-clone".into());
    assert_eq!(selected_uid(&a), "u-clone");
    assert_eq!(a.view, view, "the list shows it");

    // Done does not show an open task.
    a.handle_key(key('4'));
    assert_eq!(a.view, View::Done);
    a.follow_clone("u-clone".into());
    assert_eq!(a.view, view);
    assert_eq!(selected_uid(&a), "u-clone");
}

#[test]
fn a_clone_that_arrives_late_is_followed_unless_a_key_came_first() {
    for moved_on in [false, true] {
        let mut a = app();
        a.handle_key(key('4'));
        a.follow_clone("u-clone".into());
        assert_eq!(a.view, View::Done, "nothing moves before the row is there");
        if moved_on {
            a.handle_key(key('j'));
        }
        a.reload(snapshot_of(with_clone_of("Call the dentist")));
        assert_eq!(a.view == View::Done, moved_on);
        if !moved_on {
            assert_eq!(selected_uid(&a), "u-clone");
        }
    }
}

#[test]
fn list_completion_keeps_its_row_and_reopen_follows_the_task() {
    let mut a = app();
    type_str(&mut a, ":list inbox");
    a.handle_key(code(KeyCode::Enter));
    a.cursor = titles(&a)
        .iter()
        .position(|t| t == "Call the dentist")
        .unwrap();
    let uid = selected_uid(&a);
    let row = a.cursor;
    assert_eq!(
        write_op(a.handle_key(key('x'))),
        Op::Complete { uid: uid.clone() }
    );
    let mut r = report();
    let t = r.tasks.iter_mut().find(|t| t.uid == uid).unwrap();
    t.status = twydo_core::model::Status::Completed;
    t.completed = Some(twydo_core::ical::value::IcalDateTime::Utc(now().to_utc()));
    a.reload(snapshot_of(r));
    assert_eq!(a.cursor, row);
    assert_ne!(
        selected_uid(&a),
        uid,
        "completion must not follow the task into Done"
    );
    // Select the completed task explicitly before reopening it.
    a.cursor = a
        .visible_rows()
        .iter()
        .position(|r| a.snapshot.tasks[r.task].uid == uid)
        .unwrap();
    assert_eq!(
        write_op(a.handle_key(key('x'))),
        Op::Reopen { uid: uid.clone() }
    );
    a.reload(snapshot_of(report()));
    assert_eq!(selected_uid(&a), uid);
    assert_eq!(a.cursor, 1); // Due today, following the overdue task.
}

#[test]
fn completing_the_last_open_row_selects_previous_open_work() {
    let mut r = report();
    r.tasks
        .retain(|t| matches!(t.summary.as_str(), "Call the dentist" | "Buy stamps"));
    let dentist = r
        .tasks
        .iter()
        .find(|t| t.summary == "Call the dentist")
        .unwrap()
        .clone();
    let mut previous = dentist.clone();
    previous.uid = "previous".into();
    previous.summary = "Previous task".into();
    previous.due = Some(twydo_core::ical::value::IcalDateTime::Date(
        now().date_naive() - chrono::Duration::days(1),
    ));
    r.tasks.push(previous);
    let mut a = App::new(snapshot_of(r.clone()), now());
    a.view = View::List("inbox".into());
    a.cursor = a
        .visible_rows()
        .iter()
        .position(|row| a.snapshot.tasks[row.task].uid == dentist.uid)
        .unwrap();
    write_op(a.handle_key(key('x')));
    let child = r.tasks.iter_mut().find(|t| t.uid == dentist.uid).unwrap();
    child.status = twydo_core::model::Status::Completed;
    child.completed = Some(twydo_core::ical::value::IcalDateTime::Utc(now().to_utc()));
    a.reload(snapshot_of(r));
    assert_eq!(selected_uid(&a), "previous");
}

#[test]
fn completing_an_item_selects_the_next_item_instead_of_done() {
    for view in [View::All, View::List("bills".into())] {
        {
            let kind = "task";
            for c in ['x', ' '] {
                let mut r = report();

                for child in r
                    .tasks
                    .iter_mut()
                    .filter(|t| t.parent.as_deref() == Some("sv-bills-4"))
                {
                    child.due = None;
                    child.rrule = None;
                }
                let mut a = App::new(snapshot_of(r.clone()), now());
                a.view = view.clone();
                a.expansion.expanded.insert("sv-bills-4".into());
                a.cursor = a
                    .visible_rows()
                    .iter()
                    .position(|row| a.snapshot.tasks[row.task].uid == "sv-bills-5")
                    .unwrap();
                let row = a.cursor;
                assert_eq!(
                    a.snapshot.tasks[a.visible_rows()[row + 1].task].uid,
                    "sv-bills-6"
                );
                assert_eq!(
                    write_op(a.handle_key(key(c))),
                    Op::Complete {
                        uid: "sv-bills-5".into()
                    }
                );
                let child = r.tasks.iter_mut().find(|t| t.uid == "sv-bills-5").unwrap();
                child.status = twydo_core::model::Status::Completed;
                child.completed = Some(twydo_core::ical::value::IcalDateTime::Utc(now().to_utc()));
                a.reload(snapshot_of(r.clone()));
                assert_eq!(selected_uid(&a), "sv-bills-6", "{view:?}, {kind:?}, {c}");
                assert_eq!(a.cursor, row);

                // Later watcher/sync reloads follow the newly selected item as usual.
                r.tasks.retain(|t| t.uid != "sv-bills-1");
                a.reload(snapshot_of(r));
                assert_eq!(selected_uid(&a), "sv-bills-6");
            }
        }
    }
}

#[test]
fn refused_item_completion_preserves_selection_after_reordering() {
    let mut a = app();
    a.view = View::List("bills".into());
    a.expansion.expanded.insert("sv-bills-4".into());
    a.cursor = a
        .visible_rows()
        .iter()
        .position(|row| a.snapshot.tasks[row.task].uid == "sv-bills-5")
        .unwrap();
    assert_eq!(
        write_op(a.handle_key(key('x'))),
        Op::Complete {
            uid: "sv-bills-5".into()
        }
    );
    a.write_refused();
    let mut r = report();
    r.tasks.retain(|t| t.uid != "sv-bills-1");
    a.reload(snapshot_of(r));
    assert_eq!(selected_uid(&a), "sv-bills-5");
}

#[test]
fn reopening_detached_child_keeps_selection_under_a_collapsed_parent() {
    for view in [View::All, View::List("bills".into())] {
        {
            let kind = "task";
            let mut r = report();
            let parent = r
                .tasks
                .iter_mut()
                .find(|t| t.summary == "Prepare tax return")
                .unwrap();

            let parent_uid = parent.uid.clone();
            let child = r
                .tasks
                .iter_mut()
                .find(|t| t.parent.as_deref() == Some(&parent_uid))
                .unwrap();
            let uid = child.uid.clone();
            child.status = twydo_core::model::Status::Completed;
            child.completed = Some(twydo_core::ical::value::IcalDateTime::Utc(now().to_utc()));
            let completed = snapshot_of(r);
            let mut a = App::new(completed.clone(), now());
            a.view = view.clone();
            a.cursor = a
                .visible_rows()
                .iter()
                .position(|r| a.snapshot.tasks[r.task].uid == uid)
                .unwrap();

            // An unchanged reload keeps the child detached and its parent collapsed.
            a.reload(completed.clone());
            assert_eq!(selected_uid(&a), uid);
            assert!(!a.expansion.expanded.contains(&parent_uid));
            assert_eq!(
                write_op(a.handle_key(key('x'))),
                Op::Reopen { uid: uid.clone() }
            );
            let mut reopened = completed;
            let child = reopened.find(&uid).unwrap();
            reopened.tasks[child].status = twydo_core::model::Status::Open;
            reopened.tasks[child].completed = None;
            a.reload(reopened);

            assert_eq!(selected_uid(&a), uid, "{view:?}, {kind:?}");
            assert_eq!(a.visible_rows()[a.cursor].depth, 1);
            assert!(a.expansion.expanded.contains(&parent_uid));
        }
    }
}

fn structure_app() -> App {
    let mut report = twydo_core::vdir::LoadReport::default();
    for (uid, title, parent) in [
        ("parent-one", "A parent", None),
        ("parent-two", "B parent", None),
        ("child-one", "C child", Some("parent-one")),
        (
            "synthetic-structure-leaf",
            "zz Synthetic structure leaf",
            None,
        ),
    ] {
        let rel = parent.map_or_else(String::new, |p| format!("RELATED-TO:{p}\r\n"));
        let raw = format!(
            "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VTODO\r\nUID:{uid}\r\nSUMMARY:{title}\r\n{rel}END:VTODO\r\nEND:VCALENDAR\r\n"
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
        display_name: Some("Synthetic list".into()),
        path: PathBuf::from("unused"),
        color: None,
        order: None,
    });
    let mut a = App::new(snapshot_of(report), now());
    a.view = View::List("list1".into());
    a.focus = Pane::Tasks;
    a
}

#[test]
fn structure_keys_indent_to_nearest_parent_in_list() {
    let mut a = structure_app();
    // The nearest eligible displayed parent above a leaf is the actual requested parent.
    a.expansion.expanded.extend(
        a.snapshot
            .tasks
            .iter()
            .filter(|t| t.parent.is_none())
            .map(|t| t.uid.clone()),
    );
    let rows = a.visible_rows();
    let at = rows
        .iter()
        .position(|r| a.snapshot.tasks[r.task].uid == "synthetic-structure-leaf")
        .unwrap();
    a.cursor = at;
    let expected = rows[..at]
        .iter()
        .rev()
        .find(|r| {
            a.snapshot.family(r.task).is_some_and(|f| f.addable)
                && a.snapshot.tasks[r.task].parent.is_none()
                && a.snapshot.tasks[r.task].status == twydo_core::model::Status::Open
        })
        .unwrap();
    let parent = a.snapshot.tasks[expected.task].uid.clone();
    let uid = selected_uid(&a);
    a.handle_key(key('>'));
    let outcome = a.handle_key(key('>'));
    let outcome = if a.confirmation.is_some() {
        a.handle_key(key('y'))
    } else {
        outcome
    };
    assert_eq!(
        write_op(outcome),
        Op::Reparent {
            uid,
            collection: "list1".into(),
            parent: Some(parent)
        }
    );
    a.view = View::All;
    a.handle_key(key('>'));
    assert_eq!(a.handle_key(key('>')), Outcome::Continue);
    assert!(a.message.as_ref().unwrap().contains("list view"));
}

#[test]
fn structure_picker_distinguishes_list_and_parent() {
    let mut a = structure_app();
    a.cursor = a
        .visible_rows()
        .iter()
        .position(|r| a.snapshot.tasks[r.task].uid == "synthetic-structure-leaf")
        .unwrap();
    a.handle_key(key('m'));
    assert!(
        a.picker
            .as_ref()
            .unwrap()
            .targets
            .iter()
            .any(|t| matches!(t, tdo::app::PickerTarget::Parent { .. }))
    );
    type_str(&mut a, "/no-such-parent");
    assert!(
        a.picker
            .as_ref()
            .unwrap()
            .visible_targets(&a.snapshot)
            .is_empty()
    );
    assert_eq!(a.handle_key(code(KeyCode::Enter)), Outcome::Continue);
    a.handle_key(code(KeyCode::Esc));
    assert!(a.picker.is_none());
}

/// Tasks as `(list, uid, title, extra properties)` in two synthetic lists, opened on list1.
fn parent_rules_app(tasks: &[(&str, &str, &str, &str)]) -> App {
    let mut report = twydo_core::vdir::LoadReport::default();
    for (list, uid, title, extra) in tasks {
        let raw = format!(
            "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VTODO\r\nUID:{uid}\r\nSUMMARY:{title}\r\n{extra}END:VTODO\r\nEND:VCALENDAR\r\n"
        );
        let cal = twydo_core::ical::parse(raw.as_bytes()).unwrap();
        let path = PathBuf::from(format!("{list}/{uid}.ics"));
        report
            .tasks
            .extend(twydo_core::model::tasks_from_calendar(&cal, list, &path));
        report.sources.insert(path, raw.into_bytes());
    }
    for id in ["list1", "list2"] {
        report.collections.push(twydo_core::vdir::Collection {
            id: id.into(),
            display_name: Some(format!("Synthetic {id}")),
            path: PathBuf::from("unused"),
            color: None,
            order: None,
        });
    }
    let mut a = App::new(snapshot_of(report), now());
    a.view = View::List("list1".into());
    a.focus = Pane::Tasks;
    a
}

/// A list holding one open parent among tasks that must never be offered as parents.
const PARENT_RULES: &[(&str, &str, &str, &str)] = &[
    ("list1", "open-parent", "Open parent", ""),
    ("list1", "done-one", "Done parent", "STATUS:COMPLETED\r\n"),
    ("list1", "done-two", "Done parent", "STATUS:COMPLETED\r\n"),
    (
        "list1",
        "cancelled",
        "Cancelled parent",
        "STATUS:CANCELLED\r\n",
    ),
    (
        "list1",
        "sub",
        "Existing subtask",
        "RELATED-TO:open-parent\r\n",
    ),
    ("list1", "leaf", "Leaf to move", ""),
    ("list2", "other-list", "Open in another list", ""),
];

/// Selects `uid` (with the open parent expanded) and presses `m`, leaving any picker open.
fn press_m_on(a: &mut App, uid: &str) {
    a.expansion.open("open-parent");
    a.cursor = a
        .visible_rows()
        .iter()
        .position(|r| a.snapshot.tasks[r.task].uid == uid)
        .unwrap_or_else(|| panic!("{uid} is not visible"));
    a.handle_key(key('m'));
}

fn picker_targets_for(a: &mut App, uid: &str) -> Vec<tdo::app::PickerTarget> {
    press_m_on(a, uid);
    a.picker.take().expect("picker opens").targets
}

fn parent(uid: &str) -> tdo::app::PickerTarget {
    tdo::app::PickerTarget::Parent {
        collection: "list1".into(),
        uid: uid.into(),
    }
}

fn list(id: &str) -> tdo::app::PickerTarget {
    tdo::app::PickerTarget::List(id.into())
}

#[test]
fn move_picker_offers_only_open_top_level_parents_in_the_tasks_own_list() {
    let mut a = parent_rules_app(PARENT_RULES);
    assert_eq!(
        picker_targets_for(&mut a, "leaf"),
        vec![parent("open-parent"), list("list2")]
    );
}

#[test]
fn move_picker_offers_lists_only_to_a_task_that_cannot_become_a_subtask() {
    // A task with subtasks would make a third level.
    let mut a = parent_rules_app(PARENT_RULES);
    assert_eq!(
        picker_targets_for(&mut a, "open-parent"),
        vec![list("list2")]
    );
    // A completed task, shown in its list while recently completed, takes no parent.
    let mut tasks = PARENT_RULES.to_vec();
    tasks.push((
        "list1",
        "recent",
        "Recently completed",
        "STATUS:COMPLETED\r\nCOMPLETED:20261103T120000Z\r\n",
    ));
    let mut a = parent_rules_app(&tasks);
    assert_eq!(picker_targets_for(&mut a, "recent"), vec![list("list2")]);
}

#[test]
fn move_picker_offers_a_subtask_its_own_list_but_not_its_parent() {
    let mut tasks = PARENT_RULES.to_vec();
    tasks.push(("list1", "second-parent", "Second parent", ""));
    let mut a = parent_rules_app(&tasks);
    assert_eq!(
        picker_targets_for(&mut a, "sub"),
        vec![
            parent("leaf"),
            parent("second-parent"),
            list("list1"),
            list("list2")
        ]
    );
}

/// Enter on a list row for a subtask: its own list outdents it, another list moves it alone.
#[test]
fn move_picker_routes_a_subtask_by_destination_list() {
    for (to, expected) in [
        (
            "list1",
            Op::Reparent {
                uid: "sub".into(),
                collection: "list1".into(),
                parent: None,
            },
        ),
        (
            "list2",
            Op::Move {
                uid: "sub".into(),
                to: "list2".into(),
            },
        ),
    ] {
        let mut a = parent_rules_app(PARENT_RULES);
        press_m_on(&mut a, "sub");
        type_str(&mut a, &format!("Synthetic {to}"));
        assert_eq!(write_op(a.handle_key(code(KeyCode::Enter))), expected);
    }
}

#[test]
fn move_picker_explains_a_read_only_task_instead_of_opening() {
    let mut a = parent_rules_app(PARENT_RULES);
    let i = a.snapshot.find("leaf").unwrap();
    a.snapshot.tasks[i].blocked = Some("synthetic reason".into());
    press_m_on(&mut a, "leaf");
    assert!(a.picker.is_none());
    assert_eq!(
        a.message.as_deref(),
        Some("\"Leaf to move\" is read-only: synthetic reason")
    );
}

#[test]
fn an_open_copy_marked_task_takes_no_parent() {
    let mut tasks = PARENT_RULES.to_vec();
    tasks.push((
        "list1",
        "open-copy",
        "Open copy",
        "X-TWYDO-COPY-OF:open-parent\r\n",
    ));
    let mut a = parent_rules_app(&tasks);
    assert_eq!(picker_targets_for(&mut a, "open-copy"), vec![list("list2")]);
    a.handle_key(key('>'));
    assert_eq!(a.handle_key(key('>')), Outcome::Continue);
    assert_eq!(
        a.message.as_deref(),
        Some("indent/outdent needs one open plain leaf")
    );
}

/// Opens `m` on `uid`, then delivers a reload of `tasks` at a newer revision, as the loop does.
fn reload_under_picker(uid: &str, tasks: &[(&str, &str, &str, &str)]) -> App {
    let mut a = parent_rules_app(PARENT_RULES);
    a.snapshot_based_on.revision = 7;
    press_m_on(&mut a, uid);
    assert!(a.picker.is_some());
    a.snapshot_based_on.revision = 8;
    a.reload(parent_rules_app(tasks).snapshot);
    assert!(
        a.picker.is_some(),
        "the picker stays until a key acts on it"
    );
    a
}

fn assert_stale_enter(a: &mut App) {
    assert_eq!(a.handle_key(code(KeyCode::Enter)), Outcome::Continue);
    assert!(a.picker.is_none());
    assert_eq!(
        a.message.as_deref(),
        Some("the tasks changed while choosing; press m again")
    );
}

/// A reload while the picker is open can change what a row means; Enter then writes nothing.
#[test]
fn move_picker_refuses_enter_after_a_reload() {
    // An offered parent completed elsewhere: the core would still accept it as a parent.
    let mut tasks = PARENT_RULES.to_vec();
    tasks[0].3 = "STATUS:COMPLETED\r\n";
    let mut a = reload_under_picker("leaf", &tasks);
    assert_stale_enter(&mut a);
    // The task gained a subtask elsewhere: the same list row would now move a family.
    let mut tasks = PARENT_RULES.to_vec();
    tasks.push(("list1", "new-kid", "New kid", "RELATED-TO:leaf\r\n"));
    let mut a = reload_under_picker("leaf", &tasks);
    type_str(&mut a, "Synthetic list2");
    assert_stale_enter(&mut a);
    // A filter that matches nothing any more still closes the stale picker.
    let mut a = reload_under_picker("leaf", PARENT_RULES);
    type_str(&mut a, "no such row");
    assert_stale_enter(&mut a);
}

/// The picker's own write is untouched: Enter before any reload moves as chosen.
#[test]
fn move_picker_moves_when_nothing_changed() {
    let mut a = parent_rules_app(PARENT_RULES);
    a.snapshot_based_on.revision = 7;
    press_m_on(&mut a, "leaf");
    type_str(&mut a, "Synthetic list2");
    assert_eq!(
        write_op(a.handle_key(code(KeyCode::Enter))),
        Op::Move {
            uid: "leaf".into(),
            to: "list2".into(),
        }
    );
}

/// Captures used only to check client selection and emitted requests; the core suites own
/// compatibility, written bytes, history/reset behavior and undo of these same families.
fn captured_report(scenario: &str, step: &str) -> twydo_core::vdir::LoadReport {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures")
        .join(scenario)
        .join(step);
    let mut r = twydo_core::vdir::LoadReport {
        collections: vec![twydo_core::vdir::Collection {
            id: "list1".into(),
            path: dir.clone(),
            display_name: None,
            color: None,
            order: None,
        }],
        ..Default::default()
    };
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_some_and(|ext| ext == "ics") {
            let cal = twydo_core::ical::parse(&std::fs::read(&path).unwrap()).unwrap();
            r.tasks
                .extend(twydo_core::model::tasks_from_calendar(&cal, "list1", &path));
        }
    }
    r
}

#[test]
fn done_history_selection_requests_reopen_of_the_selected_uid() {
    let r = captured_report("complete/family-lifecycle", "complete-parent/list1");
    let uid = "14b5a37a52224e8c959b5002e2275fc9";
    let mut a = App::new(snapshot_of(r), now());
    a.handle_key(key('4'));
    a.cursor = a
        .visible_rows()
        .iter()
        .position(|row| a.snapshot.tasks[row.task].uid == uid)
        .unwrap();
    assert_eq!(
        write_op(a.handle_key(key('x'))),
        Op::Reopen { uid: uid.into() }
    );
}

#[test]
fn delete_targets_the_selected_item_and_reload_keeps_its_empty_parent() {
    for (step, prefix, child, done) in [
        ("seeded/list1", "c", "q", false),
        ("seeded/list1", "p", "q", false),
        ("phone-complete-project/list1", "c", "x", false),
        ("phone-complete-project/list1", "p", "x", true),
        ("phone-complete-project/list1", "m", "q", false),
        ("phone-complete-project/list1", "w", "q", false),
    ] {
        let mut r = captured_report("delete/family-items", step);
        let parent = format!("twydo-i27-{prefix}-a");
        let uid = format!("{parent}-{child}");
        let at = NY.with_ymd_and_hms(2026, 11, 7, 11, 0, 0).unwrap();
        let mut a = App::new(snapshot_of(r.clone()), at);
        a.expansion.expanded.insert(parent.clone());
        a.handle_key(key(if done { '4' } else { '3' }));
        a.cursor = a
            .visible_rows()
            .iter()
            .position(|row| a.snapshot.tasks[row.task].uid == uid)
            .unwrap();
        assert_eq!(a.handle_key(key('d')), Outcome::Continue);
        assert_eq!(
            write_op(a.handle_key(key('d'))),
            Op::Delete { uid: uid.clone() }
        );
        // Deliver the post-delete snapshot. This checks the client's visible empty parent,
        // without reapplying the store's six-case deletion/undo/redo matrix.
        r.tasks.retain(|task| task.uid != uid);
        a.reload(snapshot_of(r));
        a.write_finished(Ok("deleted · u to undo".into()));
        a.handle_key(key('3'));
        assert!(
            a.visible_rows()
                .iter()
                .any(|row| a.snapshot.tasks[row.task].uid == parent),
            "{parent}"
        );
    }
}

// ---- The cursor in the new row (#203) ----

#[test]
fn row_edits_mid_title() {
    let mut a = app();
    a.handle_key(key('o'));
    type_str(&mut a, "ac");
    a.handle_key(code(KeyCode::Left));
    type_str(&mut a, "b");
    assert_eq!(a.new_row.as_ref().unwrap().title, "abc");
}

#[test]
fn row_arrow_keeps_error() {
    let mut a = app();
    a.handle_key(key('o'));
    type_str(&mut a, "ab");
    a.new_row.as_mut().unwrap().error = Some("refused".into());
    a.handle_key(code(KeyCode::Left));
    assert!(a.new_row.as_ref().unwrap().error.is_some());
    type_str(&mut a, "x");
    assert!(a.new_row.as_ref().unwrap().error.is_none());
}

#[test]
fn chain_row_starts_at_end() {
    let mut a = app();
    in_all(&mut a, "Packing list");
    a.handle_key(key('a'));
    type_str(&mut a, "Socks");
    a.handle_key(code(KeyCode::Home));
    a.handle_key(code(KeyCode::Enter));
    a.reload(snapshot_of(with_task(
        report(),
        "new-1",
        "Socks",
        "personal",
        Some(PACKING),
    )));
    common::answer_added(&mut a, "added", "new-1");
    assert_eq!(a.new_row.as_ref().unwrap().caret, tdo::lineedit::Caret::End);
    type_str(&mut a, "xy");
    assert_eq!(a.new_row.as_ref().unwrap().title, "xy");
}

// ---- The cursor in search, command and the picker (#203) ----

fn alt(c: char) -> KeyEvent {
    KeyEvent::new(KeyCode::Char(c), KeyModifiers::ALT)
}

#[test]
fn search_edits_mid_query() {
    let mut a = app();
    a.handle_key(key('/'));
    type_str(&mut a, "gaden");
    for _ in 0..3 {
        a.handle_key(code(KeyCode::Left));
    }
    type_str(&mut a, "r");
    assert_eq!(a.search.as_deref(), Some("garden"));
}

#[test]
fn search_arrow_keeps_selection() {
    let mut a = app();
    a.handle_key(key('3'));
    a.handle_key(key('/'));
    type_str(&mut a, "PAY");
    assert!(a.visible_rows().len() >= 2);
    a.cursor = 1;
    a.handle_key(code(KeyCode::Left));
    a.handle_key(alt('b'));
    a.handle_key(code(KeyCode::Right));
    assert_eq!(a.cursor, 1);
    assert_eq!(a.search.as_deref(), Some("PAY"));
    assert_eq!(a.input_caret, tdo::lineedit::Caret::At(1));
    type_str(&mut a, "x");
    assert_eq!(a.search.as_deref(), Some("PxAY"));
    assert_eq!(a.cursor, 0);
}

#[test]
fn command_edits_mid_line() {
    let mut a = app();
    type_str(&mut a, ":lst bills");
    for _ in 0..8 {
        a.handle_key(code(KeyCode::Left));
    }
    type_str(&mut a, "i");
    a.handle_key(code(KeyCode::Enter));
    assert_eq!(a.view, View::List("bills".into()));
}

#[test]
fn command_backspace_rules() {
    let mut a = app();
    a.handle_key(key(':'));
    a.handle_key(code(KeyCode::Backspace));
    assert_eq!(a.mode, Mode::Normal);
    type_str(&mut a, ":ab");
    a.handle_key(code(KeyCode::Home));
    a.handle_key(code(KeyCode::Backspace));
    assert_eq!(a.mode, Mode::Command);
    assert_eq!(a.input, "ab");
}

#[test]
fn prompt_reopens_at_end() {
    let mut a = app();
    type_str(&mut a, ":ab");
    a.handle_key(code(KeyCode::Home));
    a.handle_key(code(KeyCode::Esc));
    type_str(&mut a, ":c");
    assert_eq!(a.input, "c");
    assert_eq!(a.input_caret, tdo::lineedit::Caret::End);
}

#[test]
fn picker_edits_mid_filter() {
    let mut a = app();
    a.handle_key(key('m'));
    type_str(&mut a, "bls");
    a.handle_key(code(KeyCode::Left));
    type_str(&mut a, "l");
    assert_eq!(a.picker.as_ref().unwrap().query, "blls");
}

/// A letter at least two of the open picker's targets contain.
fn common_letter(a: &App) -> char {
    let p = a.picker.as_ref().unwrap();
    let labels: Vec<String> = p
        .targets
        .iter()
        .map(|t| t.label(&a.snapshot).to_lowercase())
        .collect();
    ('a'..='z')
        .find(|c| labels.iter().filter(|l| l.contains(*c)).count() >= 2)
        .expect("two targets share a letter")
}

#[test]
fn picker_arrow_keeps_selection() {
    let mut a = app();
    a.handle_key(key('m'));
    let c = common_letter(&a);
    type_str(&mut a, &format!("{c}{c}"));
    a.handle_key(code(KeyCode::Backspace));
    let p = a.picker.as_ref().unwrap();
    assert!(p.visible_targets(&a.snapshot).len() >= 2, "{:?}", p.query);
    a.handle_key(code(KeyCode::Down));
    assert_eq!(a.picker.as_ref().unwrap().cursor, 1);
    a.handle_key(code(KeyCode::Left));
    let p = a.picker.as_ref().unwrap();
    assert_eq!(p.cursor, 1);
    assert_eq!(p.query_caret, tdo::lineedit::Caret::At(0));
    assert_eq!(p.query, c.to_string());
}

#[test]
fn picker_bare_keys_only() {
    let mut a = app();
    a.handle_key(key('m'));
    a.handle_key(key('j'));
    assert_eq!(a.picker.as_ref().unwrap().cursor, 1);
    a.handle_key(ctrl('k'));
    assert_eq!(a.picker.as_ref().unwrap().cursor, 1);
    a.handle_key(alt('k'));
    assert_eq!(a.picker.as_ref().unwrap().cursor, 1);
}

#[test]
fn paste_goes_to_picker_over_card() {
    let mut a = app();
    a.handle_key(key('i'));
    let title = a.form.as_ref().unwrap().title.clone();
    a.handle_key(code(KeyCode::Tab));
    a.handle_key(code(KeyCode::Enter));
    assert!(a.picker.is_some(), "the list picker opens from the card");
    a.paste("ab");
    let p = a.picker.as_ref().unwrap();
    assert_eq!(p.query, "ab");
    assert!(p.filtering);
    assert_eq!(a.form.as_ref().unwrap().title, title);
}

#[test]
fn paste_into_search_and_command() {
    let mut a = app();
    a.handle_key(key('/'));
    a.paste("gar");
    assert_eq!(a.search.as_deref(), Some("gar"));
    a.handle_key(code(KeyCode::Esc));
    a.handle_key(key(':'));
    a.paste("li\nst");
    assert_eq!(a.input, "li st");
    assert_eq!(a.mode, Mode::Command);
}

#[test]
fn paste_goes_in_at_the_cursor_everywhere() {
    let mut a = app();
    a.handle_key(key('/'));
    type_str(&mut a, "gr");
    a.handle_key(code(KeyCode::Left));
    a.paste("a");
    assert_eq!(a.search.as_deref(), Some("gar"));
    a.handle_key(code(KeyCode::Esc));

    type_str(&mut a, ":lt");
    a.handle_key(code(KeyCode::Left));
    a.paste("is");
    assert_eq!(a.input, "list");
    a.handle_key(code(KeyCode::Esc));

    a.handle_key(key('m'));
    type_str(&mut a, "ac");
    a.handle_key(code(KeyCode::Left));
    a.paste("b");
    assert_eq!(a.picker.as_ref().unwrap().query, "abc");
    a.handle_key(code(KeyCode::Esc));

    a.handle_key(key('o'));
    type_str(&mut a, "ac");
    a.handle_key(code(KeyCode::Left));
    assert_eq!(a.paste("b\n"), Outcome::Continue);
    assert_eq!(a.new_row.as_ref().unwrap().title, "abc");
}

#[test]
fn closing_a_prompt_resets_its_cursor() {
    let mut a = app();
    type_str(&mut a, ":ab");
    a.handle_key(code(KeyCode::Home));
    a.handle_key(code(KeyCode::Esc));
    assert_eq!(a.input_caret, tdo::lineedit::Caret::End);
    a.handle_key(key('/'));
    type_str(&mut a, "ab");
    a.handle_key(code(KeyCode::Home));
    a.handle_key(code(KeyCode::Enter));
    assert_eq!(a.input_caret, tdo::lineedit::Caret::End);
}

#[test]
fn refused_row_save_keeps_the_cursor() {
    let mut a = app();
    in_all(&mut a, "Packing list");
    a.handle_key(key('a'));
    type_str(&mut a, "Socks");
    a.handle_key(code(KeyCode::Home));
    a.handle_key(code(KeyCode::Enter));
    a.write_refused();
    a.reload(snapshot_of(report()));
    a.write_finished(Err("checklist items are not verified yet".into()));
    assert_eq!(
        a.new_row.as_ref().unwrap().caret,
        tdo::lineedit::Caret::At(0)
    );
    type_str(&mut a, "!");
    assert_eq!(a.new_row.as_ref().unwrap().title, "!Socks");
}

// Moving the due of one occurrence of a repeating task.

const LAST_DAY: &str = "DUE;VALUE=DATE:20261231\r\nRRULE:FREQ=MONTHLY;BYMONTHDAY=-1\r\n";
const HOME: chrono_tz::Tz = chrono_tz::Europe::Warsaw;

fn december() -> DateTime<Tz> {
    HOME.with_ymd_and_hms(2026, 12, 23, 10, 0, 0).unwrap()
}

/// A new-format vdir with one task `t` holding the properties `body`.
fn invoice(body: &str) -> (tempfile::TempDir, Config) {
    let dir = tempfile::tempdir().unwrap();
    let vdir = dir.path().join("vdir");
    std::fs::create_dir_all(vdir.join("work")).unwrap();
    std::fs::write(
        vdir.join("work/t.ics"),
        format!(
            "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//synthetic//EN\r\nBEGIN:VTODO\r\n\
             UID:t\r\nSUMMARY:Invoice\r\n{body}END:VTODO\r\nEND:VCALENDAR\r\n"
        ),
    )
    .unwrap();
    let mut cfg = Config::with_vdir(vdir);
    cfg.timezone = Some("Europe/Warsaw".into());
    cfg.storage.format = StorageFormat::New;
    cfg.state_dir = Some(dir.path().join("state"));
    (dir, cfg)
}

/// The snapshot the running TUI holds: the files read, then sent over the wire, which leaves
/// them without their bytes.
fn client_snapshot(cfg: &Config) -> Snapshot {
    use twydo_daemon::protocol::wire::{from_wire, to_wire};
    let report = twydo_core::vdir::load_as(&cfg.vdir, StorageFormat::New, HOME).unwrap();
    from_wire(to_wire(&Snapshot::new(report, cfg.clone()), 1))
}

/// The app on `snap` with the cursor on the one task, in All.
fn app_on_invoice(snap: Snapshot) -> App {
    let mut a = App::new(snap, december());
    a.handle_key(key('3'));
    assert_eq!(selected_uid(&a), "t");
    a
}

/// The card with `due` typed over the Due field.
fn type_due(a: &mut App, due: &str) {
    a.handle_key(key('i'));
    while a.form.as_ref().unwrap().focus() != Some(Field::Due) {
        a.handle_key(code(KeyCode::Tab));
    }
    a.handle_key(ctrl('u'));
    type_str(a, due);
}

fn due_change(c: Change) -> Op {
    Op::Save {
        uid: "t".into(),
        changes: vec![c],
        to: None,
    }
}

fn the_28th() -> Due {
    Due::Date(chrono::NaiveDate::from_ymd_opt(2026, 12, 28).unwrap())
}

fn asked(a: &App) -> bool {
    a.form.as_ref().is_some_and(|f| f.due_question.is_some())
}

#[test]
fn saving_a_moved_due_asks() {
    let (_dir, cfg) = invoice(LAST_DAY);
    let mut a = app_on_invoice(client_snapshot(&cfg));
    type_due(&mut a, "2026-12-28");
    assert_eq!(a.handle_key(ctrl('s')), Outcome::Continue);
    assert!(asked(&a));
}

#[test]
fn the_question_answers() {
    let (_dir, cfg) = invoice(LAST_DAY);
    for (answer, change) in [
        (code(KeyCode::Enter), Change::DueOnce(the_28th())),
        (key('f'), Change::Due(Some(the_28th()))),
    ] {
        let mut a = app_on_invoice(client_snapshot(&cfg));
        type_due(&mut a, "2026-12-28");
        a.handle_key(code(KeyCode::Enter));
        assert_eq!(a.handle_key(key('x')), Outcome::Continue);
        assert_eq!(write_op(a.handle_key(answer)), due_change(change));
        assert!(!asked(&a), "taken out before the write");
    }
    let mut a = app_on_invoice(client_snapshot(&cfg));
    type_due(&mut a, "2026-12-28");
    a.handle_key(ctrl('s'));
    assert_eq!(a.handle_key(code(KeyCode::Esc)), Outcome::Continue);
    let f = a.form.as_ref().unwrap();
    assert!(f.due_question.is_none());
    assert_eq!(
        (f.due.as_str(), f.focus()),
        ("2026-12-28", Some(Field::Due))
    );
}

#[test]
fn enter_twice_writes_once() {
    let (_dir, cfg) = invoice(LAST_DAY);
    let mut a = app_on_invoice(client_snapshot(&cfg));
    type_due(&mut a, "2026-12-28");
    a.handle_key(code(KeyCode::Enter));
    write_op(a.handle_key(code(KeyCode::Enter)));
    assert_eq!(a.handle_key(code(KeyCode::Enter)), Outcome::Continue);
}

#[test]
fn a_stale_answer_is_refused() {
    let (_dir, cfg) = invoice(LAST_DAY);
    let mut a = app_on_invoice(client_snapshot(&cfg));
    a.snapshot_based_on.revision = 1;
    a.reload(client_snapshot(&cfg));
    type_due(&mut a, "2026-12-28");
    a.handle_key(code(KeyCode::Enter));
    let path = cfg.vdir.join("work/t.ics");
    let renamed = std::fs::read_to_string(&path)
        .unwrap()
        .replace("SUMMARY:Invoice", "SUMMARY:From phone");
    std::fs::write(&path, renamed).unwrap();
    let based_on = a.write_based_on();
    a.snapshot_based_on.revision = based_on.revision + 1;
    a.reload(client_snapshot(&cfg));
    assert!(asked(&a));
    write_op(a.handle_key(code(KeyCode::Enter)));
    assert_eq!(a.write_based_on(), based_on, "the card's own revision");
    a.write_refused();
    a.write_finished(Err("changed on disk".into()));
    let f = a.form.as_ref().expect("card stays open");
    assert!(f.due_question.is_none());
    assert_eq!(
        (f.title.as_str(), f.due.as_str()),
        ("From phone", "2026-12-28")
    );
    assert_eq!(a.handle_key(ctrl('s')), Outcome::Continue);
    assert!(asked(&a), "the next save asks again");
}

#[test]
fn a_refused_answer_keeps_the_card() {
    let (_dir, cfg) = invoice(LAST_DAY);
    for why in ["refused", "daemon did not answer"] {
        let mut a = app_on_invoice(client_snapshot(&cfg));
        type_due(&mut a, "2026-12-28");
        a.handle_key(code(KeyCode::Enter));
        write_op(a.handle_key(code(KeyCode::Enter)));
        a.write_refused();
        a.write_finished(Err(why.into()));
        let f = a.form.as_ref().expect("card stays open");
        assert_eq!(f.error.as_deref(), Some(why));
        assert_eq!(f.due, "2026-12-28");
        assert!(f.due_question.is_none());
    }
}

#[test]
fn once_only_says_so() {
    // The second Tuesday, moved to a Friday.
    let (_dir, cfg) = invoice("DUE;VALUE=DATE:20270112\r\nRRULE:FREQ=MONTHLY;BYDAY=2TU\r\n");
    let mut a = app_on_invoice(client_snapshot(&cfg));
    type_due(&mut a, "2027-01-15");
    let op = write_op(a.handle_key(code(KeyCode::Enter)));
    assert!(
        matches!(&op, Op::Save { changes, .. } if matches!(changes[..], [Change::DueOnce(_)])),
        "{op:?}"
    );
    assert!(!asked(&a));
    assert_eq!(a.message, None, "nothing is said before the write");
    a.write_finished(Ok("saved · start dropped".into()));
    let m = a.message.as_deref().unwrap();
    assert!(
        m.starts_with("only this one; the series can't move: "),
        "{m}"
    );
    assert!(m.ends_with(" · start dropped"), "{m}");
}

#[test]
fn quick_keys_move_one_occurrence() {
    let (_dir, cfg) = invoice(LAST_DAY);
    for k in ['t', 'T', ']', '[', '}', '{'] {
        let mut a = app_on_invoice(client_snapshot(&cfg));
        let op = write_op(a.handle_key(key(k)));
        assert!(
            matches!(&op, Op::Edit { changes, .. } if matches!(changes[..], [Change::DueOnce(_)])),
            "{k}: {op:?}"
        );
    }
    for body in [
        "DUE;VALUE=DATE:20261231\r\n",
        "DUE;VALUE=DATE:20261231\r\nRRULE:FREQ=DAILY\r\nX-TWYDO-REPEAT-FROM:COMPLETION\r\n",
    ] {
        let (_dir, cfg) = invoice(body);
        for k in ['t', 'T', ']', '[', '}', '{'] {
            let mut a = app_on_invoice(client_snapshot(&cfg));
            let op = write_op(a.handle_key(key(k)));
            assert!(
                matches!(&op, Op::Edit { changes, .. } if matches!(changes[..], [Change::Due(_)])),
                "{k}: {op:?}"
            );
        }
    }
}

/// Press `k` and write through the daemon; the status line afterwards.
fn press_and_write(a: &mut App, w: &common::WriteDaemon, k: char) -> String {
    let Outcome::Write(req) = a.handle_key(key(k)) else {
        panic!("{k}: expected a write");
    };
    let result = w.run(&req);
    a.reload(w.fetch());
    a.write_finished(result);
    a.message.clone().unwrap_or_default()
}

#[test]
fn three_presses_keep_the_series() {
    let (_dir, cfg) = invoice(LAST_DAY);
    let w = common::WriteDaemon::start(cfg);
    let mut a = app_on_invoice(w.snapshot());
    for _ in 0..3 {
        assert_eq!(
            press_and_write(&mut a, &w, ']'),
            "only this one; series stays on 31 Dec 2026"
        );
    }
    let t = &a.snapshot.tasks[a.snapshot.find("t").unwrap()];
    let day = |y, m, d| IcalDateTime::Date(chrono::NaiveDate::from_ymd_opt(y, m, d).unwrap());
    assert_eq!(t.due, Some(day(2027, 1, 3)));
    assert_eq!(t.series_due, Some(day(2026, 12, 31)));
}

#[test]
fn a_key_back_to_the_series_date_says_only_that_it_saved() {
    let (_dir, cfg) = invoice(LAST_DAY);
    let w = common::WriteDaemon::start(cfg);
    let mut a = app_on_invoice(w.snapshot());
    press_and_write(&mut a, &w, ']');
    assert_eq!(press_and_write(&mut a, &w, '['), "saved");
}

#[test]
fn a_key_on_a_due_off_the_rule_names_no_series_date() {
    let (_dir, cfg) = invoice("DUE;VALUE=DATE:20261229\r\nRRULE:FREQ=MONTHLY;BYMONTHDAY=-1\r\n");
    let w = common::WriteDaemon::start(cfg);
    let mut a = app_on_invoice(w.snapshot());
    assert_eq!(press_and_write(&mut a, &w, ']'), "saved");
}

#[test]
fn a_refused_key_shows_only_the_refusal() {
    let (_dir, cfg) = invoice(LAST_DAY);
    let mut a = app_on_invoice(client_snapshot(&cfg));
    write_op(a.handle_key(key(']')));
    a.write_refused();
    a.write_finished(Err("refused".into()));
    assert_eq!(a.message.as_deref(), Some("refused"));
}

#[test]
fn a_read_only_repeating_task_is_refused_without_a_question() {
    use twydo_core::own::{DueSave, due_save};
    let (_dir, cfg) = invoice(&format!("{LAST_DAY}RELATED-TO;RELTYPE=PARENT:gone\r\n"));
    let snap = client_snapshot(&cfg);
    assert!(snap.tasks[0].blocked.is_some());
    let op = due_change(Change::Due(Some(the_28th())));
    assert_eq!(due_save(&snap, op.clone()), DueSave::Write(op));
    for k in ['t', 'T', ']', '[', '}', '{'] {
        let mut a = app_on_invoice(snap.clone());
        let op = write_op(a.handle_key(key(k)));
        assert!(
            matches!(&op, Op::Edit { changes, .. } if matches!(changes[..], [Change::Due(_)])),
            "{k}: {op:?}"
        );
    }
}

#[test]
fn a_refusal_over_an_unchanged_task_moves_the_card_to_the_current_revision() {
    let (_dir, cfg) = invoice(LAST_DAY);
    let mut a = app_on_invoice(client_snapshot(&cfg));
    a.snapshot_based_on.revision = 1;
    a.reload(client_snapshot(&cfg));
    type_due(&mut a, "2026-12-28");
    a.handle_key(code(KeyCode::Enter));
    // Only another task changes while the card is open.
    let other = std::fs::read_to_string(cfg.vdir.join("work/t.ics"))
        .unwrap()
        .replace("UID:t", "UID:u")
        .replace("SUMMARY:Invoice", "SUMMARY:Other");
    std::fs::write(cfg.vdir.join("work/u.ics"), other).unwrap();
    a.snapshot_based_on.revision = 40;
    a.reload(client_snapshot(&cfg));
    write_op(a.handle_key(code(KeyCode::Enter)));
    let before = a.form.clone().unwrap();
    a.write_refused();
    a.write_finished(Err("reload and try again".into()));
    let f = a.form.as_ref().expect("card stays open");
    assert_eq!(f.error.as_deref(), Some("reload and try again"));
    assert_eq!(
        (&f.title, &f.due, f.focus(), f.is_dirty()),
        (&before.title, &before.due, before.focus(), true)
    );
    assert_eq!(a.write_based_on().revision, 40);
}

#[test]
fn a_key_moves_one_occurrence_of_a_due_in_another_zone() {
    // Shown in Warsaw as 02:00 on 1 January.
    let (_dir, cfg) = invoice(
        "DUE;TZID=America/New_York:20261231T200000\r\nRRULE:FREQ=MONTHLY;BYMONTHDAY=-1\r\n",
    );
    let w = common::WriteDaemon::start(cfg);
    let mut a = app_on_invoice(w.snapshot());
    let evening = |y, m, d| {
        Some(IcalDateTime::Zoned {
            local: chrono::NaiveDate::from_ymd_opt(y, m, d)
                .unwrap()
                .and_hms_opt(20, 0, 0)
                .unwrap(),
            tzid: "America/New_York".into(),
        })
    };
    for d in [1, 2] {
        press_and_write(&mut a, &w, ']');
        let t = &a.snapshot.tasks[a.snapshot.find("t").unwrap()];
        assert_eq!(t.due, evening(2027, 1, d));
        assert_eq!(t.series_due, evening(2026, 12, 31));
    }
    press_and_write(&mut a, &w, ' ');
    let t = &a.snapshot.tasks[a.snapshot.find("t").unwrap()];
    assert_eq!(t.due, evening(2027, 1, 31));
    assert_eq!(t.series_due, None);
}

const BILL: &str = "DUE;VALUE=DATE:20261228\r\nRRULE:FREQ=MONTHLY;BYMONTHDAY=28\r\n\
    X-TWYDO-FIELD;X-NAME=Supplier;X-PER=SERIES:billing@supplier.example\r\n\
    X-TWYDO-FIELD;X-NAME=Amount;X-PER=OCCURRENCE:198.20 PLN\r\n";

fn spot(a: &App) -> Spot {
    a.form.as_ref().expect("the card is open").spot()
}

fn card_error(a: &App) -> String {
    a.form
        .as_ref()
        .and_then(|f| f.shown_error())
        .unwrap_or_default()
}

/// The app takes the daemon's current snapshot, as its loop does.
fn take(a: &mut App, w: &common::WriteDaemon) {
    let snap = w.fetch();
    a.snapshot_based_on.epoch = w.epoch.clone();
    a.snapshot_based_on.revision = w.revision();
    a.reload(snap);
}

/// The app on the invoice, fed by `w`.
fn app_on(w: &common::WriteDaemon) -> App {
    let mut a = app_on_invoice(w.snapshot());
    take(&mut a, w);
    a
}

/// `Enter` on the card, written as the loop writes it: on what the card was built from.
/// `false` when the card asked for no write.
fn save_card(a: &mut App, w: &common::WriteDaemon) -> bool {
    let Outcome::Write(req) = a.handle_key(code(KeyCode::Enter)) else {
        return false;
    };
    let result = tdo::write::execute(
        &w.client.caller(),
        &w.client.session().unwrap(),
        &a.write_based_on(),
        a.write_snapshot(),
        &req,
        &w.client.next_request_id(),
    );
    if result.is_err() {
        a.write_refused();
    }
    take(a, w);
    a.write_finished(result);
    true
}

/// Every task file of the vdir.
fn all_files(cfg: &Config) -> String {
    let mut out = String::new();
    for list in std::fs::read_dir(&cfg.vdir).unwrap() {
        for f in std::fs::read_dir(list.unwrap().path()).unwrap() {
            out.push_str(&std::fs::read_to_string(f.unwrap().path()).unwrap());
        }
    }
    out
}

fn complete_elsewhere(w: &common::WriteDaemon) {
    w.run_fresh(&Request::Apply(Op::Complete { uid: "t".into() }))
        .unwrap();
}

#[test]
fn f_opens_the_first_this_time_field_also_when_filled() {
    let (_dir, cfg) = invoice(BILL);
    let mut a = app_on_invoice(client_snapshot(&cfg));
    a.handle_key(key('F'));
    assert_eq!(a.mode, Mode::Insert);
    assert_eq!(spot(&a), Spot::Row(1));
    type_str(&mut a, "!");
    let f = a.form.as_ref().unwrap();
    assert_eq!(f.custom.rows[1].value, "198.20 PLN!");
    assert_eq!(f.title, "Invoice");
}

#[test]
fn f_opens_the_add_row_without_one() {
    let mut a = app();
    a.handle_key(key('F'));
    assert_eq!(spot(&a), Spot::Add);
    a.handle_key(code(KeyCode::Esc));
    assert!(a.form.is_none(), "nothing was typed");
}

#[test]
fn f_does_nothing_in_the_sidebar() {
    let mut a = app();
    a.focus = Pane::Sidebar;
    a.handle_key(key('F'));
    assert!(a.form.is_none());
    assert_eq!(a.mode, Mode::Normal);
}

#[test]
fn an_amount_typed_for_a_completed_occurrence_is_named_and_not_saved() {
    for restarted in [false, true] {
        let (_dir, cfg) = invoice(BILL);
        let mut w = common::WriteDaemon::start(cfg.clone());
        let mut a = app_on(&w);
        a.handle_key(key('F'));
        a.handle_key(ctrl('u'));
        type_str(&mut a, "214");
        complete_elsewhere(&w);
        if restarted {
            drop(w);
            w = common::WriteDaemon::start(cfg.clone());
        }
        take(&mut a, &w);
        let named = "Amount 214 was for 28 Dec, now completed";
        assert!(save_card(&mut a, &w), "{restarted}");
        assert!(card_error(&a).contains(named), "{}", card_error(&a));
        assert!(!all_files(&cfg).contains(":214\r\n"), "{restarted}");
        assert!(!save_card(&mut a, &w), "nothing is left to write");
        assert!(a.form.is_none());
        assert_eq!(a.message.as_deref(), Some(named), "{restarted}");
        assert!(!all_files(&cfg).contains(":214\r\n"), "{restarted}");
    }
}

#[test]
fn a_supplier_typed_meanwhile_is_still_saved() {
    let (_dir, cfg) = invoice(BILL);
    let w = common::WriteDaemon::start(cfg.clone());
    let mut a = app_on(&w);
    a.handle_key(key('F'));
    a.handle_key(ctrl('u'));
    type_str(&mut a, "214");
    a.handle_key(code(KeyCode::BackTab));
    a.handle_key(ctrl('u'));
    type_str(&mut a, "new@supplier.example");
    complete_elsewhere(&w);
    take(&mut a, &w);
    assert!(save_card(&mut a, &w));
    assert_eq!(spot(&a), Spot::Row(0), "the focus stays on the field");
    assert!(card_error(&a).contains("Amount 214 was for 28 Dec"));
    assert!(save_card(&mut a, &w));
    assert!(a.form.is_none(), "{:?}", a.message);
    // What expired is said again, first, and does not clear itself.
    let said = "Amount 214 was for 28 Dec, now completed; saved";
    assert_eq!(a.message.as_deref(), Some(said));
    a.expire_message(december());
    a.expire_message(december() + chrono::Duration::seconds(60));
    assert_eq!(a.message.as_deref(), Some(said));
    let files = all_files(&cfg);
    assert!(files.contains("new@supplier.example"), "{files}");
    assert!(!files.contains(":214\r\n"), "{files}");
}

#[test]
fn a_field_changed_on_both_sides_or_no_longer_usable_is_named() {
    let (_dir, cfg) = invoice(BILL);
    let w = common::WriteDaemon::start(cfg.clone());
    let mut a = app_on(&w);
    a.handle_key(key('F'));
    a.handle_key(ctrl('u'));
    type_str(&mut a, "214");
    let edit = |value: &str| {
        Request::Apply(Op::Edit {
            uid: "t".into(),
            changes: vec![Change::SetField {
                name: "Amount".into(),
                value: Some(value.into()),
                per: None,
                occurrence: None,
            }],
        })
    };
    w.run_fresh(&edit("200")).unwrap();
    take(&mut a, &w);
    assert!(save_card(&mut a, &w));
    let e = card_error(&a);
    assert!(e.starts_with("saving replaces its Amount; "), "{e}");

    // Doubled by another program: what was typed cannot be placed.
    let path = cfg.vdir.join("work/t.ics");
    let text = std::fs::read_to_string(&path).unwrap().replace(
        "END:VTODO",
        "X-TWYDO-FIELD;X-NAME=Amount;X-PER=OCCURRENCE:1\r\nEND:VTODO",
    );
    std::fs::write(&path, text).unwrap();
    w.snapshot();
    take(&mut a, &w);
    assert!(save_card(&mut a, &w));
    let e = card_error(&a);
    let dropped = "your Amount 214 could not be kept";
    assert!(e.starts_with(&format!("{dropped}; ")), "{e}");
    // It stays with the card, which now has nothing to write.
    assert!(!save_card(&mut a, &w));
    assert!(a.form.is_none());
    assert_eq!(a.message.as_deref(), Some(dropped));
}

/// The whole screen, `w` by `h` cells.
fn screen_of(a: &mut App, w: u16, h: u16) -> String {
    use ratatui::{Terminal, backend::TestBackend};
    a.resize(w, h);
    let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
    term.draw(|f| tdo::ui::draw(f, a)).unwrap();
    let buf = term.backend().buffer().clone();
    (0..h)
        .map(|y| (0..w).map(|x| buf[(x, y)].symbol()).collect::<String>() + "\n")
        .collect()
}

#[test]
fn the_overwrite_warning_comes_first_and_stays_until_a_save() {
    let (_dir, cfg) = invoice(BILL);
    let w = common::WriteDaemon::start(cfg.clone());
    let mut a = app_on(&w);
    let amount = "9".repeat(500);
    a.handle_key(key('F'));
    a.handle_key(ctrl('u'));
    type_str(&mut a, &amount);
    a.handle_key(code(KeyCode::BackTab));
    a.handle_key(ctrl('u'));
    type_str(&mut a, "mine@supplier.example");
    let edit = |change: Change| {
        w.run_fresh(&Request::Apply(Op::Edit {
            uid: "t".into(),
            changes: vec![change],
        }))
        .unwrap();
    };
    edit(Change::SetField {
        name: "Supplier".into(),
        value: Some("theirs@supplier.example".into()),
        per: None,
        occurrence: None,
    });
    complete_elsewhere(&w);
    let warning = "saving replaces its Supplier";
    let shown = |a: &mut App, when: &str| {
        let screen = screen_of(a, 150, 14);
        assert!(screen.contains(warning), "{when}\n{screen}");
    };

    take(&mut a, &w);
    assert!(save_card(&mut a, &w));
    shown(&mut a, "refused");

    edit(Change::Summary("Invoice from elsewhere".into()));
    take(&mut a, &w);
    assert!(save_card(&mut a, &w));
    shown(&mut a, "refused again");

    while spot(&a) != Spot::Builtin(Field::Title) {
        a.handle_key(code(KeyCode::Tab));
    }
    a.handle_key(ctrl('u'));
    assert!(!save_card(&mut a, &w), "a title is needed");
    shown(&mut a, "invalid");

    type_str(&mut a, "Invoice");
    assert!(save_card(&mut a, &w));
    assert!(a.form.is_none(), "{}", card_error(&a));
    let screen = screen_of(&mut a, 150, 14);
    assert!(!screen.contains(warning), "{screen}");
    assert!(all_files(&cfg).contains("mine@supplier.example"));
}

#[test]
fn several_field_edits_are_one_undo_step() {
    let (_dir, cfg) = invoice(BILL);
    let w = common::WriteDaemon::start(cfg.clone());
    let mut a = app_on(&w);
    let before = all_files(&cfg);
    a.handle_key(key('F'));
    a.handle_key(ctrl('u'));
    type_str(&mut a, "214");
    a.handle_key(code(KeyCode::BackTab));
    type_str(&mut a, ".pl");
    a.handle_key(code(KeyCode::Tab));
    a.handle_key(code(KeyCode::Tab));
    type_str(&mut a, "Invoice:FV/12");
    assert!(save_card(&mut a, &w));
    let after = all_files(&cfg);
    for typed in [":214\r\n", "example.pl", "FV/12"] {
        assert!(after.contains(typed), "{typed}: {after}");
    }
    w.run(&Request::Undo).unwrap();
    assert_eq!(all_files(&cfg), before);
}

#[test]
fn a_doubled_first_field_is_not_skipped() {
    let (_dir, cfg) = invoice(
        "X-TWYDO-FIELD;X-NAME=Amount;X-PER=OCCURRENCE:1\r\n\
         X-TWYDO-FIELD;X-NAME=Amount;X-PER=OCCURRENCE:2\r\n\
         X-TWYDO-FIELD;X-NAME=Ref;X-PER=OCCURRENCE:3\r\n",
    );
    let mut a = app_on_invoice(client_snapshot(&cfg));
    a.handle_key(key('F'));
    assert_eq!(spot(&a), Spot::Row(0));
    type_str(&mut a, "9");
    assert!(card_error(&a).contains("two fields are named"));
}

#[test]
fn an_amount_for_a_moved_task_is_named() {
    let (_dir, cfg) = invoice(BILL);
    std::fs::create_dir_all(cfg.vdir.join("home")).unwrap();
    let w = common::WriteDaemon::start(cfg.clone());
    let mut a = app_on(&w);
    a.handle_key(key('F'));
    a.handle_key(ctrl('u'));
    type_str(&mut a, "214");
    a.handle_key(code(KeyCode::Tab));
    type_str(&mut a, "Ref");
    w.run_fresh(&Request::Apply(Op::Move {
        uid: "t".into(),
        to: "home".into(),
    }))
    .unwrap();
    take(&mut a, &w);
    // The first Enter finishes the new name, the next one saves.
    a.handle_key(code(KeyCode::Enter));
    assert!(save_card(&mut a, &w));
    assert!(a.form.is_none());
    let m = a.message.clone().unwrap();
    assert!(m.starts_with("not saved: Amount 214, Ref —; "), "{m}");
    assert!(!all_files(&cfg).contains(":214\r\n"));
}

#[test]
fn an_unclear_field_is_removed_from_the_card_also_after_a_change_elsewhere() {
    let (_dir, cfg) = invoice("X-TWYDO-FIELD;X-NAME=Odd;X-PER=WEEKLY:1\r\n");
    let w = common::WriteDaemon::start(cfg.clone());
    let mut a = app_on(&w);
    a.handle_key(key('F'));
    assert_eq!(spot(&a), Spot::Add);
    a.handle_key(code(KeyCode::BackTab));
    assert_eq!(spot(&a), Spot::Row(0));
    a.handle_key(code(KeyCode::Tab));
    type_str(&mut a, "Ref:1");
    let path = cfg.vdir.join("work/t.ics");
    let text = std::fs::read_to_string(&path)
        .unwrap()
        .replace("SUMMARY:Invoice", "SUMMARY:Invoice 2");
    std::fs::write(&path, text).unwrap();
    w.snapshot();
    // The refusal rebuilds the card from the newer file.
    take(&mut a, &w);
    assert!(save_card(&mut a, &w));
    a.handle_key(code(KeyCode::BackTab));
    assert_eq!(spot(&a), Spot::Row(0));
    a.handle_key(ctrl('x'));
    assert_eq!(a.form.as_ref().unwrap().custom.rows.len(), 1);
    assert!(save_card(&mut a, &w));
    assert!(a.form.is_none(), "{:?}", a.message);
    assert!(!all_files(&cfg).contains("X-NAME=Odd"));
}

#[test]
fn a_subtask_of_a_repeating_parent_can_switch_the_kind() {
    let (_dir, cfg) = invoice(LAST_DAY);
    std::fs::write(
        cfg.vdir.join("work/s.ics"),
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VTODO\r\nUID:s\r\nSUMMARY:Step\r\n\
         RELATED-TO;RELTYPE=PARENT:t\r\nX-TWYDO-FIELD;X-NAME=Ref;X-PER=OCCURRENCE:1\r\n\
         END:VTODO\r\nEND:VCALENDAR\r\n",
    )
    .unwrap();
    let mut a = App::new(client_snapshot(&cfg), december());
    a.handle_key(key('3'));
    a.handle_key(code(KeyCode::Enter));
    a.handle_key(key('j'));
    assert_eq!(selected_uid(&a), "s");
    a.handle_key(key('F'));
    a.handle_key(ctrl('t'));
    assert_eq!(card_error(&a), "");
    assert!(a.form.as_ref().unwrap().is_dirty());
}

#[test]
fn conflict_choice_needs_the_drawn_conflict() {
    let mut a = app();
    with_conflicts(&mut a, vec![conflict("a", "u1"), conflict("b", "u2")]);
    run_cmd(&mut a, ":conflicts");
    let drawn = a.drawn();
    // "a" was resolved elsewhere: "b" is under the cursor now, not yet drawn.
    with_conflicts(&mut a, vec![conflict("b", "u2")]);
    for c in ['l', 'r', 'c'] {
        a.message = None;
        assert_eq!(a.key_drawn(key(c), a.now, &drawn), Outcome::Continue);
        assert_eq!(
            a.message.as_deref(),
            Some("the view changed; check the selection and try again")
        );
    }
    assert!(matches!(a.key_at(key('l'), a.now), Outcome::Resolve { id, .. } if id == "b"));
}

/// The app's snapshot again with `uid` at `rev`, pending or not.
fn row_as(a: &App, uid: &str, rev: &str, pending: bool) -> Snapshot {
    let pending = pending.then(|| uid.to_string()).into_iter().collect();
    a.snapshot
        .clone()
        .with_revs([(uid.to_string(), rev.to_string())].into())
        .with_pending(pending)
}

#[test]
fn a_refused_queued_write_exempts_no_later_change() {
    let mut a = app();
    let uid = a.snapshot.tasks[a.selected().unwrap()].uid.clone();
    a.reload(row_as(&a, &uid, "r0", false));
    let target = a
        .write_target(&Request::Apply(Op::Complete { uid: uid.clone() }))
        .unwrap();
    a.write_queued(target);
    // Refused: the queue is empty again and the row is as it was.
    a.reload(row_as(&a, &uid, "r0", false));
    let drawn = a.drawn();
    // Someone else's queued edit of the same task.
    a.reload(row_as(&a, &uid, "r1", true));
    assert_eq!(a.key_drawn(key('x'), a.now, &drawn), Outcome::Continue);
    assert_eq!(
        a.message.as_deref(),
        Some("the view changed; check the selection and try again")
    );
}

#[test]
fn a_closed_picker_says_why_the_key_was_dropped() {
    let mut a = app();
    a.handle_key(key('m'));
    assert!(a.picker.is_some());
    a.message = Some("an older message".into());
    let drawn = a.drawn();
    a.picker = None;
    assert_eq!(
        a.key_drawn(code(KeyCode::Enter), a.now, &drawn),
        Outcome::Continue
    );
    assert_eq!(
        a.message.as_deref(),
        Some("the view changed; check the selection and try again")
    );
}

/// The app's snapshot with the task `uid` edited by `edit`, its row pending at `rev`.
fn arrived(a: &App, uid: &str, rev: &str, edit: impl Fn(&mut twydo_core::model::Task)) -> Snapshot {
    let mut s = row_as(a, uid, rev, true);
    let i = s.find(uid).unwrap();
    edit(&mut s.tasks[i]);
    s
}

/// The app on "All", a due change of the selected task queued and not yet shown.
fn queued_due(card: bool) -> (App, String, tdo::app::Drawn) {
    let due = |uid| Op::Edit {
        uid,
        changes: vec![Change::Due(None)],
    };
    queued(due, card)
}

/// [`queued_due`] for any write of the selected task, from the card or from a key.
fn queued(write: impl Fn(String) -> Op, card: bool) -> (App, String, tdo::app::Drawn) {
    let mut a = app();
    a.handle_key(key('3'));
    let uid = a.snapshot.tasks[a.selected().unwrap()].uid.clone();
    a.reload(row_as(&a, &uid, "r0", false));
    let op = write(uid.clone());
    if card {
        a.handle_key(key('i'));
    }
    let target = a.write_target(&Request::Apply(op)).unwrap();
    if card {
        a.handle_key(code(KeyCode::Esc));
    }
    a.write_queued(target);
    let drawn = a.drawn();
    (a, uid, drawn)
}

#[test]
fn a_queued_due_change_does_not_hide_a_rename_that_arrives_with_it() {
    let (mut a, uid, drawn) = queued_due(false);
    a.reload(arrived(&a, &uid, "r1", |t| {
        t.due = None;
        t.summary = "Renamed elsewhere".into();
    }));
    assert_eq!(a.key_drawn(key('x'), a.now, &drawn), Outcome::Continue);
    assert_eq!(
        a.message.as_deref(),
        Some("the view changed; check the selection and try again")
    );

    let (mut a, uid, drawn) = queued_due(false);
    a.reload(arrived(&a, &uid, "r1", |t| t.due = None));
    let out = a.key_drawn(key('x'), a.now, &drawn);
    assert!(matches!(out, Outcome::Write(_)), "{out:?}");
}

#[test]
fn a_queued_due_change_does_not_hide_an_alert_edit_that_arrives_with_it() {
    let (mut a, uid, drawn) = queued_due(false);
    a.reload(arrived(&a, &uid, "r1", |t| {
        t.due = None;
        t.custom_alert = twydo_core::model::CustomAlert::AtDue;
    }));
    assert_eq!(a.key_drawn(key('x'), a.now, &drawn), Outcome::Continue);
}

#[test]
fn a_queued_indent_does_not_hide_a_due_change_that_arrives_with_it() {
    let indent = |uid| Op::Reparent {
        uid,
        collection: "inbox".into(),
        parent: Some("synthetic-parent".into()),
    };
    let linked = |t: &mut twydo_core::model::Task| {
        t.parent = Some("synthetic-parent".into());
        t.order = Some(100);
    };
    let (mut a, uid, drawn) = queued(indent, false);
    a.reload(arrived(&a, &uid, "r1", |t| {
        linked(t);
        t.due = None;
    }));
    assert_eq!(a.key_drawn(key('x'), a.now, &drawn), Outcome::Continue);

    let (mut a, uid, drawn) = queued(indent, false);
    a.reload(arrived(&a, &uid, "r1", linked));
    let out = a.key_drawn(key('x'), a.now, &drawn);
    assert!(matches!(out, Outcome::Write(_)), "{out:?}");
}

#[test]
fn a_queued_card_save_may_change_anything_on_its_row() {
    let (mut a, uid, drawn) = queued_due(true);
    a.reload(arrived(&a, &uid, "r1", |t| {
        t.summary = "From the card".into()
    }));
    let out = a.key_drawn(key('x'), a.now, &drawn);
    assert!(matches!(out, Outcome::Write(_)), "{out:?}");
}

// ---- Tags on the card ----

fn tags_text(a: &App) -> &str {
    &a.form.as_ref().expect("the card is open").tags.text
}

#[test]
fn hash_opens_the_tags_row() {
    for pane in [Pane::Tasks, Pane::Details] {
        let mut a = app();
        a.focus = pane;
        let uid = selected_uid(&a);
        assert_eq!(a.handle_key(key('#')), Outcome::Continue);
        assert_eq!(spot(&a), Spot::Tags);
        assert_eq!(a.form.as_ref().unwrap().uid, Some(uid));
        assert_eq!(a.mode, Mode::Insert);
        type_str(&mut a, "#home");
        assert_eq!(tags_text(&a), "#home");
    }
    let mut a = app();
    a.focus = Pane::Sidebar;
    a.handle_key(key('#'));
    assert!(a.form.is_none() && a.message.is_none());
}

#[test]
fn hash_is_text_in_title_query_and_filter() {
    let mut a = app();
    a.handle_key(key('i'));
    a.handle_key(key('#'));
    let f = a.form.as_ref().unwrap();
    assert!(f.title.ends_with('#'), "{}", f.title);
    assert_eq!(spot(&a), Spot::Builtin(Field::Title));

    let mut a = app();
    type_str(&mut a, "f#");
    assert_eq!(a.query.text, "#");
    assert!(a.form.is_none());

    let mut a = app();
    type_str(&mut a, "/#");
    assert_eq!(a.search.as_deref(), Some("#"));
    assert!(a.form.is_none());

    let mut a = app();
    type_str(&mut a, "o#");
    assert_eq!(a.new_row.as_ref().unwrap().title, "#");
}

#[test]
fn hash_does_nothing_behind_an_overlay() {
    for open in ["help", "errors", "conflicts"] {
        let mut a = app();
        match open {
            "help" => a.show_help = true,
            "errors" => a.show_errors = true,
            _ => a.show_conflicts = true,
        }
        assert_eq!(a.handle_key(key('#')), Outcome::Continue);
        assert!(a.form.is_none(), "{open}");
    }
}

#[test]
fn f_still_opens_the_amount() {
    let (_dir, cfg) = invoice(&format!("{BILL}CATEGORIES:home\r\n"));
    let mut a = app_on_invoice(client_snapshot(&cfg));
    a.handle_key(key('F'));
    assert_eq!(spot(&a), Spot::Row(1));
    a.handle_key(ctrl('u'));
    type_str(&mut a, "214");
    assert_eq!(tags_text(&a), "home");
}

#[test]
fn refused_save_merges_tags() {
    let (_dir, cfg) = invoice("CATEGORIES:home\r\n");
    let w = common::WriteDaemon::start(cfg.clone());
    let mut a = app_on(&w);
    a.handle_key(key('#'));
    type_str(&mut a, ", car");
    let path = cfg.vdir.join("work/t.ics");
    let text = std::fs::read_to_string(&path)
        .unwrap()
        .replace("CATEGORIES:home", "CATEGORIES:home,work");
    std::fs::write(&path, text).unwrap();
    w.snapshot();
    assert!(save_card(&mut a, &w));
    assert_eq!(spot(&a), Spot::Tags);
    assert_eq!(tags_text(&a), "home, work, car");
    assert!(save_card(&mut a, &w));
    assert!(a.form.is_none(), "{:?}", a.message);
    let files = all_files(&cfg);
    assert!(files.contains("CATEGORIES:home,work,car\r\n"), "{files}");
}

#[test]
fn unsaved_tags_of_a_moved_task_are_named() {
    let (_dir, cfg) = invoice("CATEGORIES:home\r\n");
    std::fs::create_dir_all(cfg.vdir.join("home")).unwrap();
    let w = common::WriteDaemon::start(cfg.clone());
    let mut a = app_on(&w);
    a.handle_key(key('#'));
    a.handle_key(ctrl('u'));
    type_str(&mut a, "pay later");
    w.run_fresh(&Request::Apply(Op::Move {
        uid: "t".into(),
        to: "home".into(),
    }))
    .unwrap();
    take(&mut a, &w);
    assert!(save_card(&mut a, &w));
    assert!(a.form.is_none());
    let m = a.message.clone().unwrap();
    let want = "not saved: \u{2212}#home, +#\"pay later\"; ";
    assert!(m.starts_with(want), "{m}");
}
