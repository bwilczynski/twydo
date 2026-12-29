//! The Help overlay: its own scrolling, and the view behind it. All content is synthetic.

use std::path::PathBuf;

use chrono::{DateTime, TimeZone};
use chrono_tz::Tz;
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use tdo::app::{App, Mode, Outcome, Pane};
use twydo_core::config::Config;
use twydo_core::views::{Snapshot, View};

const NY: Tz = chrono_tz::America::New_York;

fn now() -> DateTime<Tz> {
    NY.with_ymd_and_hms(2026, 11, 4, 10, 0, 0).unwrap()
}

fn snapshot() -> Snapshot {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/data/standard-vdir");
    let mut cfg = Config::with_vdir(PathBuf::from("unused"));
    cfg.timezone = Some("America/New_York".into());
    Snapshot::new(twydo_core::vdir::load(&root).unwrap(), cfg)
}

/// The All view with its first task selected.
fn app() -> App {
    let mut a = App::new(snapshot(), now());
    a.view = View::All;
    a.focus = Pane::Tasks;
    a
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

fn press(a: &mut App, s: &str) {
    for c in s.chars() {
        a.handle_key(key(c));
    }
}

/// The screen's rows, drawn as the event loop does.
fn screen(a: &mut App, w: u16, h: u16) -> Vec<String> {
    a.resize(w, h);
    let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
    term.draw(|f| tdo::ui::draw(f, a)).unwrap();
    let buf = term.backend().buffer();
    let row = |y| (0..w).map(|x| buf[(x, y)].symbol()).collect();
    (0..h).map(row).collect()
}

/// Help's rows on a screen `w` wide, its top and bottom borders included, without the panes
/// around it.
fn inside(a: &mut App, w: u16, h: u16) -> Vec<String> {
    let rows = screen(a, w, h);
    let (top, from) = rows
        .iter()
        .enumerate()
        .find_map(|(y, r)| r.find(" Help ").map(|i| (y, r[..i].chars().count())))
        .unwrap_or_else(|| panic!("no Help: {rows:#?}"));
    let end = rows.iter().rposition(|r| r.contains(" ?/Esc close "));
    let width = usize::from(w - 2).min(78) - 2;
    rows[top..=end.expect("the keys")]
        .iter()
        .map(|r| r.chars().skip(from).take(width).collect::<String>())
        .map(|r| r.trim_end().to_string())
        .collect()
}

/// Its text at 80×24, where it takes the whole height.
fn body(a: &mut App) -> Vec<String> {
    inside(a, 80, 24)[1..23].to_vec()
}

/// Everything Help says, read by scrolling down a line at a time.
fn all_lines(a: &mut App) -> Vec<String> {
    a.handle_key(key('g'));
    a.handle_key(key('g'));
    let mut all = body(a);
    loop {
        let before = body(a);
        a.handle_key(key('j'));
        let after = body(a);
        if after == before {
            return all;
        }
        all.push(after.last().unwrap().clone());
    }
}

fn state(a: &App) -> (View, Pane, usize, usize, Option<String>, Mode) {
    (
        a.view.clone(),
        a.focus,
        a.cursor,
        a.sidebar_cursor,
        a.search.clone(),
        a.mode,
    )
}

#[test]
fn every_line_is_reached_at_80x24_and_the_way_back() {
    let mut a = app();
    press(&mut a, "?");
    let top = body(&mut a);
    let all = all_lines(&mut a);
    assert!(all.len() > 24, "{all:#?}");
    let joined = all.join("\n");
    for text in [
        "Ctrl-r",
        ">>",
        "Ctrl-s",
        ":list <name>",
        ":errors",
        ":recover",
        ":backups",
        ":conflicts",
        ":deleted-lists",
        ":export-deleted-list",
        ":quit",
    ] {
        assert!(joined.contains(text), "help lacks {text:?}:\n{joined}");
    }
    assert_eq!(all.last(), body(&mut a).last());
    for _ in 0..all.len() {
        a.handle_key(key('k'));
    }
    assert_eq!(body(&mut a), top);
}

#[test]
fn arrows_half_pages_and_ends_scroll() {
    let mut a = app();
    press(&mut a, "?");
    let top = body(&mut a);
    a.handle_key(code(KeyCode::Down));
    assert_eq!(body(&mut a)[0], top[1]);
    a.handle_key(code(KeyCode::Up));
    assert_eq!(body(&mut a), top);
    a.handle_key(ctrl('d'));
    assert_eq!(body(&mut a)[0], top[11]);
    a.handle_key(ctrl('u'));
    assert_eq!(body(&mut a), top);

    a.handle_key(key('G'));
    let end = body(&mut a);
    assert_ne!(end, top);
    // Keys past the end are not owed on the way back.
    press(&mut a, "jjjk");
    assert_eq!(body(&mut a)[1], end[0]);
    press(&mut a, "gg");
    assert_eq!(body(&mut a), top);
}

#[test]
fn the_keys_stay_in_sight_while_scrolling() {
    let mut a = app();
    press(&mut a, "?");
    for keys in ["", "j", "G"] {
        press(&mut a, keys);
        let bottom = screen(&mut a, 80, 24).pop().unwrap();
        assert!(bottom.contains("?/Esc close"), "{bottom}");
        assert!(bottom.contains("j/k scroll"), "{bottom}");
    }
    // A narrow screen keeps both, in fewer words.
    for w in [60, 40, 24, 20, 18, 16, 15, 13] {
        let bottom = screen(&mut a, w, 10).pop().unwrap();
        assert!(bottom.contains("?/Esc"), "{w}: {bottom}");
        assert!(bottom.contains("j/k"), "{w}: {bottom}");
    }
}

#[test]
fn no_key_reaches_the_view_behind() {
    for focus in [Pane::Sidebar, Pane::Tasks] {
        let mut a = app();
        a.focus = focus;
        press(&mut a, "?");
        screen(&mut a, 80, 24);
        let before = state(&a);
        for c in ' '..='~' {
            if c == '?' {
                continue;
            }
            // Twice, for `dd` and the like.
            for _ in 0..2 {
                assert_eq!(a.handle_key(key(c)), Outcome::Continue, "{c:?}");
            }
            assert_eq!(state(&a), before, "{c:?}");
            assert!(a.show_help && a.message.is_none(), "{c:?}");
        }
        for k in [
            code(KeyCode::Tab),
            code(KeyCode::Enter),
            code(KeyCode::Down),
            ctrl('d'),
            ctrl('u'),
            ctrl('r'),
            ctrl('s'),
        ] {
            assert_eq!(a.handle_key(k), Outcome::Continue, "{k:?}");
            assert_eq!(state(&a), before, "{k:?}");
            assert!(a.show_help, "{k:?}");
        }
        assert_eq!(a.handle_key(ctrl('c')), Outcome::Quit);
    }
}

#[test]
fn closing_keeps_the_filter_and_the_message() {
    for close in [code(KeyCode::Esc), key('?')] {
        let mut a = app();
        press(&mut a, "/water");
        a.handle_key(code(KeyCode::Enter));
        a.message = Some("synthetic".into());
        let before = state(&a);
        press(&mut a, "?j");
        a.handle_key(close);
        assert!(!a.show_help);
        assert_eq!(state(&a), before);
        assert_eq!(a.search.as_deref(), Some("water"));
        assert_eq!(a.message.as_deref(), Some("synthetic"));
        // Without Help, Esc clears the filter as before.
        a.handle_key(code(KeyCode::Esc));
        assert_eq!(a.search, None);
    }
}

#[test]
fn help_opens_at_the_top_each_time() {
    let mut a = app();
    press(&mut a, "?");
    let top = body(&mut a);
    press(&mut a, "G");
    assert_ne!(body(&mut a), top);
    press(&mut a, "??");
    assert_eq!(body(&mut a), top);
}

#[test]
fn help_over_a_panel_closes_first() {
    for panel in [":errors", ":conflicts"] {
        let mut a = app();
        press(&mut a, panel);
        a.handle_key(code(KeyCode::Enter));
        press(&mut a, "?");
        body(&mut a);
        a.handle_key(code(KeyCode::Esc));
        assert!(!a.show_help, "{panel}");
        assert!(a.show_errors || a.show_conflicts, "{panel}");
    }
}

#[test]
fn resizing_keeps_help_in_range() {
    let mut a = app();
    press(&mut a, "?");
    body(&mut a);
    press(&mut a, "G");
    let end = body(&mut a);
    // Everything fits: nothing to scroll, from the first line to the last.
    let tall = inside(&mut a, 80, 200).join("\n");
    assert!(tall.contains("TASKS") && tall.contains(":quit"), "{tall}");
    assert!(!tall.contains("j/k scroll ·"), "{tall}");
    // Smaller again, and narrower, the last line can still be reached.
    body(&mut a);
    press(&mut a, "G");
    assert_eq!(body(&mut a), end);
    screen(&mut a, 40, 12);
    press(&mut a, "G");
    let narrow = inside(&mut a, 40, 12);
    assert!(narrow[10].contains("quit"), "{narrow:#?}");
    for (w, h) in [(0, 0), (1, 1), (3, 40), (4, 4), (10, 3), (20, 5), (200, 2)] {
        screen(&mut a, w, h);
        press(&mut a, "jG");
    }
}

#[test]
fn long_descriptions_wrap() {
    let mut a = app();
    press(&mut a, "?");
    for w in [80, 50, 30] {
        let rows = inside(&mut a, w, 200);
        let words: Vec<&str> = rows.iter().flat_map(|r| r.split_whitespace()).collect();
        let said = words.join(" ");
        assert!(
            said.contains("cancel: not needed; a repeating task skips this one"),
            "{w}: {said}"
        );
        assert!(!said.contains('…'), "{w}: {said}");
    }
}

#[test]
fn the_focused_pane_comes_first() {
    for (focus, heading) in [
        (Pane::Sidebar, "SIDEBAR"),
        (Pane::Tasks, "TASKS"),
        (Pane::Details, "DETAILS"),
    ] {
        let mut a = app();
        a.focus = focus;
        press(&mut a, "?");
        let rows = inside(&mut a, 140, 200);
        let at = |h: &str| rows.iter().position(|r| r == h);
        let first = at(heading).unwrap();
        for other in ["SIDEBAR", "TASKS", "DETAILS", "ANYWHERE", "COMMANDS"] {
            let other_at = at(other).unwrap_or_else(|| panic!("no {other}: {rows:#?}"));
            assert!(first <= other_at, "{focus:?}: {other}");
        }
    }
}

#[test]
fn obsolete_wording_is_gone() {
    let mut a = app();
    press(&mut a, "?");
    let t = inside(&mut a, 140, 200).join("\n");
    for old in ["checklist", "project", "gated", "after gate"] {
        assert!(!t.contains(old), "{old}");
    }
}

#[test]
fn growing_until_all_fits_starts_at_the_top_again() {
    let mut a = app();
    press(&mut a, "?");
    let top = body(&mut a);
    press(&mut a, "G");
    assert_ne!(body(&mut a), top);
    screen(&mut a, 80, 100);
    assert_eq!(body(&mut a), top);
}

#[test]
fn a_reload_between_the_two_g_does_not_break_them() {
    let mut a = app();
    press(&mut a, "?");
    let top = body(&mut a);
    press(&mut a, "G");
    assert_ne!(body(&mut a), top);
    press(&mut a, "g");
    a.reload(snapshot());
    press(&mut a, "g");
    assert_eq!(body(&mut a), top);
}

#[test]
fn without_a_row_for_text_help_shows_no_range_and_keeps_its_place() {
    let mut a = app();
    press(&mut a, "?");
    body(&mut a);
    press(&mut a, "jj");
    let before = body(&mut a);
    let rows = screen(&mut a, 80, 2).join("\n");
    assert!(!rows.contains(" of "), "{rows}");
    press(&mut a, "f");
    assert_eq!(body(&mut a), before);
}
