//! Move mode in the sidebar: reorder the lists of one heading and save them in one job.
mod common;

use std::path::PathBuf;

use chrono::{DateTime, TimeZone};
use chrono_tz::Tz;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use tdo::app::{App, ListAction, ListCompletion, Outcome, Pane, SidebarEntry};
use twydo_core::config::Config;
use twydo_core::lists::{ListResult, ListState};
use twydo_core::vdir::Collection;
use twydo_core::views::{Snapshot, View};

const NY: Tz = chrono_tz::America::New_York;

fn now() -> DateTime<Tz> {
    NY.with_ymd_and_hms(2026, 11, 4, 10, 0, 0).unwrap()
}

/// The standard vdir plus three ordered lists: heading "Lists" reads alpha, beta, gamma, then
/// the unordered bills and personal.
fn snapshot(edit: impl FnOnce(&mut Vec<Collection>)) -> Snapshot {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/data/standard-vdir");
    let report = twydo_core::vdir::load(&root).unwrap();
    let mut cfg = Config::with_vdir(PathBuf::from("unused"));
    cfg.timezone = Some("America/New_York".into());
    let mut snap = Snapshot::new(report, cfg);
    for (i, id) in ["alpha", "beta", "gamma"].into_iter().enumerate() {
        snap.collections.push(Collection {
            id: id.into(),
            path: PathBuf::from("unused").join(id),
            display_name: None,
            color: None,
            order: Some(i as i64 + 1),
        });
    }
    edit(&mut snap.collections);
    snap
}

fn app() -> App {
    let mut a = App::new(snapshot(|_| {}), now());
    a.focus = Pane::Sidebar;
    a
}

fn key(c: char) -> KeyEvent {
    KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE)
}

fn code(c: KeyCode) -> KeyEvent {
    KeyEvent::new(c, KeyModifiers::NONE)
}

fn select(a: &mut App, id: &str) {
    a.sidebar_cursor = a
        .sidebar_items()
        .iter()
        .position(|v| *v == View::List(id.into()))
        .unwrap();
}

fn lists(a: &App) -> Vec<String> {
    a.sidebar_entries()
        .into_iter()
        .filter_map(|e| match e {
            SidebarEntry::Item(View::List(id)) if id != "inbox" => Some(id),
            _ => None,
        })
        .collect()
}

fn ids(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

fn moving(id: &str) -> App {
    let mut a = app();
    select(&mut a, id);
    a.handle_key(key('m'));
    assert!(a.list_move.is_some());
    a
}

fn on_cursor(a: &App) -> View {
    a.sidebar_items()[a.sidebar_cursor].clone()
}

const START: [&str; 5] = ["alpha", "beta", "gamma", "bills", "personal"];

#[test]
fn m_starts_moving_the_selected_list() {
    let a = moving("beta");
    let mv = a.list_move.as_ref().unwrap();
    assert_eq!(mv.id, "beta");
    assert_eq!(mv.order, ids(&START));
    assert_eq!(
        mv.expected.iter().map(|s| s.id.clone()).collect::<Vec<_>>(),
        mv.order
    );
    assert!(!mv.busy);
}

#[test]
fn m_on_today_or_the_inbox_says_why() {
    for target in [View::Today, View::List("inbox".into())] {
        let mut a = app();
        a.sidebar_cursor = a.sidebar_items().iter().position(|v| *v == target).unwrap();
        a.handle_key(key('m'));
        assert!(a.list_move.is_none(), "{target:?}");
        assert_eq!(
            a.message.as_deref(),
            Some("only lists under a heading can be moved")
        );
    }
}

#[test]
fn keys_move_within_the_heading_and_stop_at_its_edges() {
    let mut a = moving("beta");
    let open = a.view.clone();
    a.handle_key(key('k'));
    assert_eq!(
        lists(&a),
        ids(&["beta", "alpha", "gamma", "bills", "personal"])
    );
    a.handle_key(key('K'));
    assert_eq!(lists(&a)[0], "beta", "stops at the top");
    a.handle_key(key('j'));
    a.handle_key(key('J'));
    a.handle_key(code(KeyCode::Down));
    assert_eq!(
        lists(&a),
        ids(&["alpha", "gamma", "bills", "beta", "personal"])
    );
    a.handle_key(code(KeyCode::Down));
    a.handle_key(code(KeyCode::Down));
    assert_eq!(lists(&a)[4], "beta", "stops at the bottom");
    a.handle_key(code(KeyCode::Up));
    assert_eq!(lists(&a)[3], "beta");
    a.handle_key(key('g'));
    a.handle_key(key('g'));
    assert_eq!(lists(&a)[0], "beta");
    a.handle_key(key('G'));
    assert_eq!(lists(&a)[4], "beta");
    assert_eq!(on_cursor(&a), View::List("beta".into()));
    assert_eq!(a.view, open);
}

#[test]
fn esc_restores_and_writes_nothing() {
    let mut a = moving("beta");
    a.handle_key(key('G'));
    let out = a.handle_key(code(KeyCode::Esc));
    assert!(matches!(out, Outcome::Continue));
    assert!(a.list_move.is_none());
    assert_eq!(lists(&a), ids(&START));
    assert_eq!(on_cursor(&a), View::List("beta".into()));
}

#[test]
fn enter_unmoved_writes_nothing() {
    let mut a = moving("beta");
    a.handle_key(key('j'));
    a.handle_key(key('k'));
    let out = a.handle_key(code(KeyCode::Enter));
    assert!(matches!(out, Outcome::Continue));
    assert!(a.list_move.is_none());
    assert_eq!(on_cursor(&a), View::List("beta".into()));
}

#[test]
fn enter_sends_one_reorder() {
    let mut a = moving("beta");
    let expected = a.list_move.as_ref().unwrap().expected.clone();
    a.handle_key(key('j'));
    let out = a.handle_key(code(KeyCode::Enter));
    let Outcome::ManageList(ListAction::Reorder {
        ids: sent,
        moved,
        expected: got,
    }) = out
    else {
        panic!("expected a reorder");
    };
    assert_eq!(sent, ids(&["alpha", "gamma", "beta", "bills", "personal"]));
    assert_eq!(moved, "beta");
    assert_eq!(got, expected);
    assert!(a.list_move.as_ref().unwrap().busy);
}

#[test]
fn keys_during_a_save_do_nothing() {
    let mut a = moving("beta");
    a.handle_key(key('j'));
    a.handle_key(code(KeyCode::Enter));
    let before = lists(&a);
    assert!(matches!(
        a.handle_key(code(KeyCode::Enter)),
        Outcome::Continue
    ));
    assert!(matches!(a.handle_key(key('j')), Outcome::Continue));
    assert!(matches!(
        a.handle_key(code(KeyCode::Esc)),
        Outcome::Continue
    ));
    assert_eq!(lists(&a), before);
    assert!(a.list_move.as_ref().unwrap().busy);
}

fn finish(a: &mut App, moved: &str, result: Result<ListResult, String>) {
    let mv = a.list_move.as_ref().unwrap();
    a.list_finished(ListCompletion {
        action: ListAction::Reorder {
            ids: mv.order.clone(),
            moved: moved.into(),
            expected: mv.expected.clone(),
        },
        result,
        pending: None,
        server_values: None,
    });
}

fn state(id: &str, order: i64) -> ListState {
    ListState {
        id: id.into(),
        name: id.into(),
        color: None,
        archived: false,
        order: Some(order),
    }
}

#[test]
fn success_shows_the_fetched_snapshot_not_the_jobs_states() {
    let mut a = moving("beta");
    a.handle_key(key('G'));
    a.handle_key(code(KeyCode::Enter));
    // The link refreshes the snapshot before the completion arrives.
    a.reload(snapshot(|c| {
        for (id, order) in [("alpha", 1), ("gamma", 2), ("beta", 5)] {
            c.iter_mut().find(|c| c.id == id).unwrap().order = Some(order);
        }
    }));
    // The job's states are stale next to the newer snapshot: they must not overwrite it.
    let states = vec![state("alpha", 1024), state("beta", 5120)];
    finish(
        &mut a,
        "beta",
        Ok(ListResult::Reordered { written: 2, states }),
    );
    assert!(a.list_move.is_none());
    assert_eq!(a.message.as_deref(), Some("List order saved"));
    let order = |id: &str| {
        a.snapshot
            .collections
            .iter()
            .find(|c| c.id == id)
            .unwrap()
            .order
    };
    assert_eq!(order("beta"), Some(5));
    assert_eq!(order("alpha"), Some(1));
    assert_eq!(on_cursor(&a), View::List("beta".into()));
}

#[test]
fn a_partial_failure_shows_what_was_committed() {
    let mut a = moving("beta");
    a.handle_key(key('G'));
    a.handle_key(code(KeyCode::Enter));
    // One of the writes landed before the refusal: gamma now precedes beta on the server.
    a.reload(snapshot(|c| {
        c.iter_mut().find(|c| c.id == "gamma").unwrap().order = Some(2);
        c.iter_mut().find(|c| c.id == "beta").unwrap().order = Some(3);
        c.iter_mut().find(|c| c.id == "alpha").unwrap().order = Some(1);
    }));
    let reason = "saved 1 of 3 list positions: the server refused";
    finish(&mut a, "beta", Err(reason.into()));
    assert!(a.list_move.is_none());
    assert_eq!(a.message.as_deref(), Some(reason));
    assert_eq!(on_cursor(&a), View::List("beta".into()));
}

#[test]
fn failure_leaves_move_mode_with_the_reason() {
    let mut a = moving("beta");
    a.handle_key(key('G'));
    a.handle_key(code(KeyCode::Enter));
    let reason = "saved 1 of 3 list positions: the server refused";
    finish(&mut a, "beta", Err(reason.into()));
    assert!(a.list_move.is_none());
    assert_eq!(a.message.as_deref(), Some(reason));
    assert_eq!(lists(&a), ids(&START));
}

#[test]
fn an_idle_move_is_cancelled_when_its_heading_changes() {
    type Change = Box<dyn Fn(&mut Vec<Collection>)>;
    let changes: [Change; 3] = [
        Box::new(|c| {
            c.push(Collection {
                id: "delta".into(),
                path: PathBuf::from("unused/delta"),
                display_name: None,
                color: None,
                order: Some(9),
            })
        }),
        Box::new(|c| {
            c.iter_mut().find(|c| c.id == "gamma").unwrap().display_name = Some("Renamed".into())
        }),
        Box::new(|c| c.iter_mut().find(|c| c.id == "alpha").unwrap().order = Some(7)),
    ];
    for change in changes {
        let mut a = moving("beta");
        a.handle_key(key('j'));
        a.reload(snapshot(&*change));
        assert!(a.list_move.is_none());
        assert_eq!(a.message.as_deref(), Some("lists changed; move cancelled"));
    }
}

#[test]
fn a_reload_keeps_the_cursor_on_the_moved_list() {
    let mut a = moving("beta");
    a.handle_key(key('G'));
    a.reload(snapshot(|_| {}));
    assert!(a.list_move.is_some());
    assert_eq!(lists(&a)[4], "beta");
    assert_eq!(on_cursor(&a), View::List("beta".into()));
    assert_eq!(a.view, View::Today);
}

#[test]
fn a_reload_during_a_save_keeps_waiting() {
    let mut a = moving("beta");
    a.handle_key(key('j'));
    a.handle_key(code(KeyCode::Enter));
    a.reload(snapshot(|c| c.retain(|c| c.id != "gamma")));
    assert!(a.list_move.as_ref().is_some_and(|m| m.busy));
    finish(
        &mut a,
        "beta",
        Err("list changed; reload and try again".into()),
    );
    assert!(a.list_move.is_none());
}

fn busy_move() -> App {
    let mut a = moving("beta");
    a.handle_key(key('G'));
    a.handle_key(code(KeyCode::Enter));
    assert!(a.list_move.as_ref().is_some_and(|m| m.busy));
    a
}

fn assert_sound(a: &App) {
    let items = a.sidebar_items();
    let mut seen = std::collections::HashSet::new();
    assert!(items.iter().all(|v| seen.insert(v.clone())), "{items:?}");
    assert!(a.sidebar_cursor < items.len());
}

#[test]
fn a_busy_move_shows_the_actual_sidebar_when_a_member_disappears() {
    // Removed (deleted), hidden by config, or regrouped by config.
    type Change = Box<dyn Fn(&mut Snapshot)>;
    let changes: [Change; 4] = [
        Box::new(|s| s.collections.retain(|c| c.id != "gamma")),
        Box::new(|s| s.config.lists.entry("gamma".into()).or_default().archived = true),
        Box::new(|s| s.config.lists.entry("gamma".into()).or_default().hidden = true),
        Box::new(|s| {
            s.config.groups.push(twydo_core::config::Group {
                name: "Work".into(),
                lists: vec!["gamma".into()],
            })
        }),
    ];
    for change in changes {
        let mut a = busy_move();
        let mut snap = snapshot(|_| {});
        change(&mut snap);
        a.reload(snap);
        assert!(a.list_move.as_ref().is_some_and(|m| m.busy), "guard stays");
        assert_sound(&a);
        let by_heading = |a: &App| {
            let mut out: Vec<(String, Vec<String>)> = Vec::new();
            for e in a.sidebar_entries() {
                match e {
                    SidebarEntry::Heading(h) => out.push((h, Vec::new())),
                    SidebarEntry::Item(View::List(id)) if id != "inbox" => {
                        out.last_mut().unwrap().1.push(id)
                    }
                    _ => {}
                }
            }
            out
        };
        let lists_heading = by_heading(&a)
            .into_iter()
            .find(|(h, _)| h == "Lists")
            .unwrap()
            .1;
        assert_eq!(lists_heading, ids(&["alpha", "beta", "bills", "personal"]));
        let elsewhere: Vec<_> = by_heading(&a)
            .into_iter()
            .filter(|(h, _)| h != "Lists")
            .flat_map(|(_, l)| l)
            .collect();
        assert!(elsewhere.len() <= 1, "{elsewhere:?}");
        // Keys stay swallowed while the save is out.
        assert!(matches!(a.handle_key(key('j')), Outcome::Continue));
        assert_sound(&a);
        finish(
            &mut a,
            "beta",
            Err("list changed; reload and try again".into()),
        );
        assert_sound(&a);
    }
}

#[test]
fn an_idle_move_cancelled_by_a_reload_keeps_the_moved_list_selected() {
    let mut a = moving("beta");
    // Today stays open; another list changes under the move.
    a.reload(snapshot(|c| {
        c.iter_mut().find(|c| c.id == "gamma").unwrap().display_name = Some("Renamed".into())
    }));
    assert!(a.list_move.is_none());
    assert_eq!(a.view, View::Today);
    assert_eq!(on_cursor(&a), View::List("beta".into()));
}

#[test]
fn a_cancelled_move_clamps_the_cursor_when_the_moved_list_vanished() {
    let mut a = moving("personal");
    a.reload(snapshot(|c| c.retain(|c| c.id != "personal")));
    assert!(a.list_move.is_none());
    assert_sound(&a);
}
