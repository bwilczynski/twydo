//! Which task stays selected when the `/` filter is cancelled or cleared.

use std::path::PathBuf;

use chrono::{DateTime, TimeZone};
use chrono_tz::America::New_York as NY;
use chrono_tz::Tz;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use tdo::app::{App, Pane};
use twydo_core::config::Config;
use twydo_core::filters::Filter;
use twydo_core::vdir::LoadReport;
use twydo_core::views::{Snapshot, View};

fn now() -> DateTime<Tz> {
    NY.with_ymd_and_hms(2026, 11, 4, 10, 0, 0).unwrap()
}

fn report() -> LoadReport {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/data/standard-vdir");
    twydo_core::vdir::load(&root).unwrap()
}

fn config() -> Config {
    let mut cfg = Config::with_vdir(PathBuf::from("unused"));
    cfg.timezone = Some("America/New_York".into());
    cfg
}

/// The standard tasks without those named in `gone`.
fn without(gone: &[&str]) -> Snapshot {
    let mut r = report();
    r.tasks.retain(|t| !gone.contains(&t.summary.as_str()));
    Snapshot::new(r, config())
}

fn app() -> App {
    App::new(without(&[]), now())
}

fn press(a: &mut App, c: KeyCode) {
    a.handle_key(KeyEvent::new(c, KeyModifiers::NONE));
}

fn type_str(a: &mut App, s: &str) {
    for c in s.chars() {
        press(a, KeyCode::Char(c));
    }
}

fn titles(a: &App) -> Vec<String> {
    let rows = a.visible_rows();
    rows.iter()
        .map(|r| a.snapshot.tasks[r.task].summary.clone())
        .collect()
}

fn selected(a: &App) -> Option<String> {
    a.selected().map(|i| a.snapshot.tasks[i].summary.clone())
}

/// All, with the filter `bill` applied and the cursor on the second of its matches.
fn on_second_bill() -> (App, String) {
    let mut a = app();
    type_str(&mut a, "3/bill");
    press(&mut a, KeyCode::Enter);
    type_str(&mut a, "j");
    let task = selected(&a).unwrap();
    (a, task)
}

#[test]
fn cancelling_an_empty_prompt_keeps_the_selection() {
    let mut a = app();
    type_str(&mut a, "j");
    let task = selected(&a);
    type_str(&mut a, "/");
    press(&mut a, KeyCode::Esc);
    assert_eq!(selected(&a), task);
}

#[test]
fn cancelling_after_typing_returns_to_the_selection() {
    let mut a = app();
    type_str(&mut a, "jj");
    let task = selected(&a);
    type_str(&mut a, "/pay");
    assert_ne!(selected(&a), task, "the filter moved the selection");
    press(&mut a, KeyCode::Esc);
    assert_eq!(a.search, None);
    assert_eq!(selected(&a), task);
}

#[test]
fn erasing_the_typed_text_returns_to_the_selection() {
    let mut a = app();
    type_str(&mut a, "jj");
    let task = selected(&a);
    type_str(&mut a, "/p");
    press(&mut a, KeyCode::Backspace);
    assert_eq!(selected(&a), task);
    press(&mut a, KeyCode::Enter);
    assert_eq!(selected(&a), task);
}

#[test]
fn clearing_an_applied_filter_keeps_the_selected_match() {
    let (mut a, task) = on_second_bill();
    press(&mut a, KeyCode::Esc);
    assert_eq!(a.search, None);
    assert_eq!(selected(&a), Some(task));
}

#[test]
fn a_new_prompt_over_an_applied_filter_keeps_the_selected_match() {
    let (mut a, task) = on_second_bill();
    type_str(&mut a, "/");
    assert_eq!(selected(&a), Some(task.clone()));
    type_str(&mut a, "zzzz");
    press(&mut a, KeyCode::Esc);
    assert_eq!(selected(&a), Some(task));
}

#[test]
fn keeping_the_filter_keeps_the_selection_moved_by_a_refresh() {
    let mut a = app();
    type_str(&mut a, "3/bill");
    let first = titles(&a)[0].clone();
    let second = titles(&a)[1].clone();
    a.reload(without(&[&first]));
    assert_eq!(selected(&a), Some(second.clone()));
    press(&mut a, KeyCode::Enter);
    assert_eq!(selected(&a), Some(second));
}

#[test]
fn clearing_a_filter_without_matches_returns_to_the_selection() {
    let mut a = app();
    type_str(&mut a, "jj");
    let task = selected(&a);
    type_str(&mut a, "/zzzz");
    press(&mut a, KeyCode::Enter);
    assert_eq!(selected(&a), None);
    press(&mut a, KeyCode::Esc);
    assert_eq!(selected(&a), task);
}

#[test]
fn a_task_gone_during_the_prompt_leaves_the_cursor_on_its_row() {
    let mut a = app();
    let before = titles(&a);
    type_str(&mut a, "j/zzzz");
    a.reload(without(&[&before[1]]));
    press(&mut a, KeyCode::Esc);
    assert_eq!(selected(&a), Some(before[2].clone()));

    let mut a = app();
    type_str(&mut a, "jj/zzzz");
    a.reload(without(&[&before[2]]));
    press(&mut a, KeyCode::Esc);
    assert_eq!(selected(&a), Some(before[1].clone()));
}

#[test]
fn clearing_after_every_match_is_gone_selects_nearby() {
    let mut a = app();
    let before = titles(&a);
    type_str(&mut a, "j/");
    type_str(&mut a, &before[1]);
    press(&mut a, KeyCode::Enter);
    a.reload(without(&[&before[1]]));
    assert_eq!(selected(&a), None);
    press(&mut a, KeyCode::Esc);
    assert_eq!(selected(&a), Some(before[2].clone()));
}

#[test]
fn clearing_from_the_sidebar_keeps_the_selected_match() {
    let (mut a, task) = on_second_bill();
    type_str(&mut a, "h");
    assert_eq!(a.focus, Pane::Sidebar);
    press(&mut a, KeyCode::Esc);
    type_str(&mut a, "l");
    assert_eq!(selected(&a), Some(task));
}

#[test]
fn clearing_over_search_keeps_its_query_and_the_match() {
    let mut a = app();
    type_str(&mut a, "fbill");
    press(&mut a, KeyCode::Enter);
    type_str(&mut a, "/pay");
    press(&mut a, KeyCode::Enter);
    type_str(&mut a, "j");
    let task = selected(&a);
    assert!(task.is_some());
    press(&mut a, KeyCode::Esc);
    assert_eq!(a.view, View::Search);
    assert_eq!(a.query.text, "bill");
    assert_eq!(selected(&a), task);
}

#[test]
fn clearing_over_a_saved_filter_keeps_it_and_the_match() {
    let mut cfg = config();
    cfg.filters.list = vec![Filter {
        name: "Bills".into(),
        query: "bill".into(),
    }];
    let mut a = App::new(Snapshot::new(report(), cfg), now());
    let view = View::Filter("Bills".into());
    a.sidebar_cursor = a.sidebar_items().iter().position(|v| *v == view).unwrap();
    a.focus = Pane::Sidebar;
    press(&mut a, KeyCode::Enter);
    type_str(&mut a, "/pay");
    press(&mut a, KeyCode::Enter);
    type_str(&mut a, "j");
    let task = selected(&a);
    assert!(task.is_some());
    press(&mut a, KeyCode::Esc);
    assert_eq!(a.view, view);
    assert_eq!(selected(&a), task);
}

/// The standard tasks with a second file holding the UID of the first row of All.
fn with_shared_uid() -> Snapshot {
    let first = titles(&{
        let mut a = app();
        type_str(&mut a, "3");
        a
    })[0]
        .clone();
    let mut r = report();
    let at = r.tasks.iter().position(|t| t.summary == first).unwrap();
    let mut twin = r.tasks[at].clone();
    twin.summary = "Zebra crossing".into();
    twin.path.set_file_name("twin.ics");
    r.tasks.push(twin);
    Snapshot::new(r, config())
}

#[test]
fn a_shared_uid_does_not_move_the_selection_to_the_other_file() {
    let mut a = App::new(with_shared_uid(), now());
    type_str(&mut a, "3/zebra");
    press(&mut a, KeyCode::Enter);
    let zebra = Some("Zebra crossing".to_string());
    assert_eq!(selected(&a), zebra);
    press(&mut a, KeyCode::Esc);
    assert_eq!(selected(&a), zebra, "after clearing");
    a.tick(now());
    assert_eq!(selected(&a), zebra, "after a clock tick");
    a.reload(with_shared_uid());
    assert_eq!(selected(&a), zebra, "after a refresh");
    type_str(&mut a, "/pay");
    press(&mut a, KeyCode::Esc);
    assert_eq!(selected(&a), zebra, "after cancelling");
}

/// Three tasks, the first two in different files under one UID.
fn three_with_twins(second: &str) -> Snapshot {
    let mut r = report();
    let one = r
        .tasks
        .iter()
        .find(|t| t.summary == "Water plants")
        .unwrap();
    let one = one.clone();
    r.tasks = [("a", "Pay alpha"), ("a", second), ("c", "Pay gamma")]
        .iter()
        .enumerate()
        .map(|(n, (uid, summary))| {
            let mut t = one.clone();
            t.uid = uid.to_string();
            t.summary = summary.to_string();
            t.path.set_file_name(format!("{n}.ics"));
            t
        })
        .collect();
    Snapshot::new(r, config())
}

#[test]
fn a_match_that_stops_matching_does_not_hand_over_to_its_twin() {
    let mut a = App::new(three_with_twins("Pay beta"), now());
    type_str(&mut a, "3/pay");
    press(&mut a, KeyCode::Enter);
    type_str(&mut a, "j");
    assert_eq!(selected(&a), Some("Pay beta".into()));
    a.reload(three_with_twins("Review beta"));
    assert_eq!(selected(&a), Some("Pay gamma".into()));
}
