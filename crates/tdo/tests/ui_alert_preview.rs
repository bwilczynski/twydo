//! The edit card's Alert line at the widths it must survive: the date and the past flag are
//! never cut. Synthetic content, fixed clock and zone.

use std::fs;
use std::path::PathBuf;

use chrono::{DateTime, TimeZone};
use chrono_tz::Tz;
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use tdo::app::App;
use tdo::ui::draw;
use twydo_core::config::Config;
use twydo_core::views::{Snapshot, View};

const WARSAW: Tz = Tz::Europe__Warsaw;

fn now() -> DateTime<Tz> {
    WARSAW.with_ymd_and_hms(2026, 12, 29, 10, 0, 0).unwrap()
}

/// The card on the Alert field of a task due on 29 Dec with no time.
fn card() -> App {
    let dir = tempfile::tempdir().unwrap();
    let list = dir.path().join("synthetic");
    fs::create_dir(&list).unwrap();
    fs::write(
        list.join("plants.ics"),
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VTODO\r\nUID:plants\r\nSUMMARY:Water plants\r\n\
         DUE;VALUE=DATE:20261229\r\nEND:VTODO\r\nEND:VCALENDAR\r\n",
    )
    .unwrap();
    let report = twydo_core::vdir::load(dir.path()).unwrap();
    let mut cfg = Config::with_vdir(PathBuf::from("unused"));
    cfg.timezone = Some("Europe/Warsaw".into());
    let mut app = App::new(Snapshot::new(report, cfg), now());
    app.view = View::All;
    app
}

fn screen(app: &mut App, w: u16, h: u16) -> String {
    app.resize(w, h);
    let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
    term.draw(|f| draw(f, app)).unwrap();
    let buf = term.backend().buffer();
    (0..h)
        .map(|y| (0..w).map(|x| buf[(x, y)].symbol()).collect::<String>())
        .collect::<Vec<_>>()
        .join("\n")
}

fn press(app: &mut App, text: &str) {
    for c in text.chars() {
        app.handle_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
    }
}

#[test]
fn the_date_and_the_past_flag_are_shown_whole() {
    for (w, h) in [(80, 24), (60, 24), (44, 16), (36, 16)] {
        let mut app = card();
        screen(&mut app, w, h);
        press(&mut app, "A15m");
        let t = screen(&mut app, w, h);
        assert!(t.contains("Mon 28 Dec 23:45"), "{w}x{h}\n{t}");
        assert!(t.contains(" past "), "{w}x{h}\n{t}");
    }
}
