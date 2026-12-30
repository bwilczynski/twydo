//! A task row gives its title the cells its own list, count, repeat hint and date leave free.
//! All content is synthetic.

use std::fs;

use chrono::{DateTime, TimeZone};
use chrono_tz::Tz;
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use tdo::app::App;
use tdo::ui::draw;
use twydo_core::config::Config;
use twydo_core::views::Snapshot;
use unicode_width::UnicodeWidthStr;

fn now() -> DateTime<Tz> {
    chrono_tz::America::New_York
        .with_ymd_and_hms(2026, 11, 4, 10, 0, 0)
        .unwrap()
}

/// One task per `(title, extra properties)` in the list `synthetic`.
fn app(tasks: &[(&str, &str)]) -> (tempfile::TempDir, App) {
    let tasks: Vec<_> = tasks.iter().map(|(t, e)| ("synthetic", *t, *e)).collect();
    app_of(&tasks)
}

/// One task per `(list, title, extra properties)`; the uid is its place in the slice. New
/// tasks go to the list `synthetic`.
fn app_of(tasks: &[(&str, &str, &str)]) -> (tempfile::TempDir, App) {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir(dir.path().join("synthetic")).unwrap();
    for (i, (list, title, extra)) in tasks.iter().enumerate() {
        let col = dir.path().join(list);
        fs::create_dir_all(&col).unwrap();
        let body = format!(
            "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//synthetic//EN\r\nBEGIN:VTODO\r\n\
             UID:t{i}\r\nSUMMARY:{title}\r\n{extra}END:VTODO\r\nEND:VCALENDAR\r\n"
        );
        fs::write(col.join(format!("t{i}.ics")), body).unwrap();
    }
    let report = twydo_core::vdir::load(dir.path()).unwrap();
    let mut cfg = Config::with_vdir("unused".into());
    cfg.timezone = Some("America/New_York".into());
    cfg.default_list = Some("synthetic".into());
    let app = App::new(Snapshot::new(report, cfg), now());
    (dir, app)
}

fn key(app: &mut App, c: char) {
    app.handle_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
}

/// The screen's lines as drawn: the cell a wide character covers is left out.
fn screen(app: &mut App, w: u16) -> Vec<String> {
    app.resize(w, 24);
    let mut term = Terminal::new(TestBackend::new(w, 24)).unwrap();
    term.draw(|f| draw(f, app)).unwrap();
    let buf = term.backend().buffer().clone();
    (0..24)
        .map(|y| {
            let mut line = String::new();
            let mut x = 0;
            while x < w {
                let s = buf[(x, y)].symbol();
                line.push_str(s);
                x += (s.width() as u16).max(1);
            }
            line
        })
        .collect()
}

/// The inside of the Tasks pane on the row that shows `needle`.
fn row(lines: &[String], needle: &str) -> String {
    lines
        .iter()
        .flat_map(|l| l.split('│'))
        .find(|part| part.contains(needle))
        .unwrap_or_else(|| panic!("no {needle:?} in\n{}", lines.join("\n")))
        .to_string()
}

/// Every row ends in its date, against the pane's padding.
#[track_caller]
fn ends_with_date(row: &str, date: &str) {
    assert!(row.ends_with(&format!(" {date} ")), "{row:?}");
}

const YESTERDAY: &str = "DUE;VALUE=DATE:20261103\r\n";
const TODAY: &str = "DUE;VALUE=DATE:20261104\r\n";
const TOMORROW: &str = "DUE;VALUE=DATE:20261105\r\n";
/// A date with a start hint after it: the widest date cell.
const LATER: &str = "DUE;VALUE=DATE:20270110\r\nDTSTART;VALUE=DATE:20261110\r\n";

#[test]
fn a_short_date_leaves_its_room_to_the_title() {
    let title = "Return the synthetic library books";
    let (_dir, mut a) = app(&[(title, YESTERDAY), ("Read the article", LATER)]);
    key(&mut a, '3');
    let lines = screen(&mut a, 80);
    ends_with_date(&row(&lines, title), "Yesterday");
    let later = row(&lines, "Read the article");
    ends_with_date(&later, "10 Jan 2027  starts Tue");
    assert_eq!(later.width(), row(&lines, title).width());
}

#[test]
fn a_title_too_long_for_its_row_ends_in_an_ellipsis_one_space_before_the_date() {
    let title = "Synthetic ".repeat(8);
    let (_dir, mut a) = app(&[(&title, YESTERDAY), ("Read the article", LATER)]);
    key(&mut a, '3');
    for w in [80, 109, 110, 120] {
        let line = row(&screen(&mut a, w), "Yesterday");
        assert!(line.contains("… Yesterday "), "{w}: {line:?}");
    }
}

#[test]
fn a_wide_title_is_cut_by_display_width() {
    let title = "合成タスク".repeat(10);
    let emoji = "Buy ⚠️ ".repeat(10);
    let (_dir, mut a) = app(&[(&title, YESTERDAY), (&emoji, TOMORROW), ("Short", LATER)]);
    key(&mut a, '3');
    for w in [80, 81, 110, 120] {
        let lines = screen(&mut a, w);
        let pane = row(&lines, "Short").width();
        for date in ["Yesterday", "Tomorrow"] {
            let line = row(&lines, &format!(" {date} "));
            ends_with_date(&line, date);
            assert!(line.contains('…'), "{line:?}");
            assert_eq!(line.width(), pane, "{w}: {line:?}");
        }
    }
}

#[test]
fn a_row_without_a_count_or_repeat_hint_uses_their_room() {
    let title = "Water every synthetic plant on the balcony";
    let (_dir, mut a) = app(&[
        ("Parent", TODAY),
        ("Child", "RELATED-TO:t0\r\n"),
        (
            "Pay rent",
            "DUE;VALUE=DATE:20261104\r\nRRULE:FREQ=MONTHLY;BYMONTHDAY=4\r\n",
        ),
        (title, TODAY),
    ]);
    key(&mut a, '3');
    let lines = screen(&mut a, 80);
    ends_with_date(&row(&lines, title), "Today");
    // What a row does have stands next to its date.
    let parent = row(&lines, "Parent");
    assert!(parent.ends_with(" [0/1] Today "), "{parent:?}");
    let rent = row(&lines, "Pay rent");
    assert!(rent.ends_with(" monthly Today "), "{rent:?}");
}

#[test]
fn a_tag_takes_only_free_cells_of_its_own_row() {
    let title = "Return the library books";
    let tagged = "DUE;VALUE=DATE:20261103\r\nCATEGORIES:errand\r\n";
    let long = "Synthetic ".repeat(8);
    let (_dir, mut a) = app(&[(title, tagged), (&long, tagged), ("Read", LATER)]);
    key(&mut a, '3');
    let lines = screen(&mut a, 80);
    let short = row(&lines, title);
    assert!(short.contains(&format!("{title}  #errand ")), "{short:?}");
    let long = row(&lines, "Synthetic Synthetic");
    assert!(long.contains("… Yesterday "), "{long:?}");
}

#[test]
fn search_rows_name_their_list_next_to_their_own_date() {
    let title = "Return the synthetic library books";
    let (_dir, mut a) = app(&[(title, YESTERDAY), ("Read the article", LATER)]);
    key(&mut a, 'f');
    for c in "is:open".chars() {
        key(&mut a, c);
    }
    let lines = screen(&mut a, 100);
    let books = row(&lines, "library books");
    assert!(books.ends_with(" synthetic Yesterday "), "{books:?}");
    assert!(books.contains(title), "{books:?}");
}

#[test]
fn a_new_row_keeps_its_title_where_the_saved_row_has_it() {
    let (_dir, mut a) = app(&[("Existing", LATER)]);
    key(&mut a, '3');
    let existing = row(&screen(&mut a, 80), "Existing");
    key(&mut a, 'o');
    let title = "Return the synthetic library books";
    for c in title.chars() {
        key(&mut a, c);
    }
    let new = row(&screen(&mut a, 80), title);
    assert_eq!(new.find("Return"), existing.find("Existing"), "{new:?}");
}

#[test]
fn a_title_is_measured_as_its_cells_are_drawn() {
    // A lam and an alef measure one cell together but are drawn in two.
    let short = "Synthetic لالالا";
    // A halfwidth voicing mark takes a cell of its own.
    let kana = "Halfwidth ｶﾞｷﾞ";
    let long = "لا".repeat(40);
    let (_dir, mut a) = app(&[
        (short, TODAY),
        (&long, YESTERDAY),
        ("Read", LATER),
        (kana, TODAY),
    ]);
    key(&mut a, '3');
    for w in [80, 110] {
        let lines = screen(&mut a, w);
        ends_with_date(&row(&lines, "Halfwidth"), "Today");
        let pane = row(&lines, "Read").width();
        for (needle, date) in [("Synthetic", "Today"), ("…", "Yesterday")] {
            let line = row(&lines, needle);
            ends_with_date(&line, date);
            // Cell by cell: each lam and alef takes one.
            let cells: usize = line.chars().count();
            assert_eq!(cells, pane, "{w}: {line:?}");
        }
    }
}

#[test]
fn a_new_row_in_today_leaves_the_room_of_the_date_it_will_get() {
    let (_dir, mut a) = app(&[("Existing", TODAY)]);
    key(&mut a, '1');
    let pane = row(&screen(&mut a, 80), "Existing").width();
    key(&mut a, 'o');
    for c in "Synthetic ".repeat(8).chars() {
        key(&mut a, c);
    }
    let new = row(&screen(&mut a, 80), "Synthetic");
    // The cursor's cell, then " Today" and the pane's padding.
    assert!(
        new.ends_with(&format!("Synthetic {}", " ".repeat(8))),
        "{new:?}"
    );
    assert_eq!(new.width(), pane, "{new:?}");
}

#[test]
fn a_new_row_in_search_leaves_the_room_of_its_list_name() {
    let (_dir, mut a) = app(&[("Existing", "")]);
    key(&mut a, 'f');
    for c in "is:open".chars() {
        key(&mut a, c);
    }
    a.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    key(&mut a, 'o');
    for c in "Synthetic ".repeat(12).chars() {
        key(&mut a, c);
    }
    let new = row(&screen(&mut a, 100), "Synthetic Synthetic");
    // The cursor's cell, then " synthetic" and the pane's padding.
    assert!(
        new.ends_with(&format!("Synthetic {}", " ".repeat(12))),
        "{new:?}"
    );
}

#[test]
fn a_new_row_in_a_search_without_results_leaves_the_room_of_its_list_name() {
    let (_dir, mut a) = app(&[("Existing", "")]);
    key(&mut a, 'f');
    for c in "is:open Synthetic".chars() {
        key(&mut a, c);
    }
    a.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    key(&mut a, 'o');
    for c in "Synthetic ".repeat(12).chars() {
        key(&mut a, c);
    }
    let new = row(&screen(&mut a, 100), "Synthetic Synthetic");
    assert!(
        new.ends_with(&format!("Synthetic {}", " ".repeat(12))),
        "{new:?}"
    );
}

#[test]
fn a_new_row_leaves_no_room_for_a_list_column_the_saved_row_will_not_have() {
    // The other list's name is too long for the column to stay beside the titles.
    let (_dir, mut a) = app_of(&[("abcdefghijklmnop", "Existing", YESTERDAY)]);
    key(&mut a, 'f');
    for c in "is:open".chars() {
        key(&mut a, c);
    }
    a.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    let existing = row(&screen(&mut a, 80), "Existing");
    assert!(!existing.contains("abcdef"), "{existing:?}");
    key(&mut a, 'o');
    for c in "Synthetic ".repeat(8).chars() {
        key(&mut a, c);
    }
    let new = row(&screen(&mut a, 80), "Synthetic Synthetic");
    // Only the cursor's cell and the pane's padding follow the title.
    assert!(new.ends_with("Synthetic   "), "{new:?}");
    assert!(!new.ends_with("Synthetic    "), "{new:?}");
}
