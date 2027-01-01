//! TUI rendering into a `TestBackend`. All content is synthetic.

mod common;

use std::collections::BTreeSet;
use std::fs;
use std::path::PathBuf;

use chrono::{DateTime, TimeZone};
use chrono_tz::Tz;
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::buffer::Buffer;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::style::{Color, Modifier};
use tdo::app::{App, Mode, Pane};
use tdo::form::{Field, Spot};
use tdo::ui::draw;
use twydo_core::config::{Config, ListPrefs, Sort, SortField};
use twydo_core::model::Status;
use twydo_core::views::{NEXT_7_DAYS, Snapshot, View, counts};
use unicode_width::UnicodeWidthStr;

const NY: Tz = chrono_tz::America::New_York;

fn now() -> DateTime<Tz> {
    NY.with_ymd_and_hms(2026, 11, 4, 10, 0, 0).unwrap()
}

fn snapshot_at(root: &std::path::Path) -> Snapshot {
    let report = twydo_core::vdir::load(root).unwrap();
    let mut cfg = Config::with_vdir(PathBuf::from("unused"));
    cfg.timezone = Some("America/New_York".into());
    Snapshot::new(report, cfg)
}

fn app() -> App {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/data/standard-vdir");
    App::new(snapshot_at(&root), now())
}

/// Draw like the event loop does: size the App first, then render.
fn render(app: &mut App, w: u16, h: u16) -> Buffer {
    app.resize(w, h);
    let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
    term.draw(|f| draw(f, app)).unwrap();
    term.backend().buffer().clone()
}

fn line(buf: &Buffer, y: u16) -> String {
    (0..buf.area.width)
        .map(|x| buf[(x, y)].symbol())
        .collect::<String>()
}

fn text(buf: &Buffer) -> String {
    (0..buf.area.height)
        .map(|y| line(buf, y))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Cells `xs` of row `y`, each run of reversed cells (a text field's block cursor) in
/// brackets: `ab[c]d` is the cursor on `c`, `abcd[ ]` the cursor past the end. Beside the
/// string, the byte offset where each cell's part of it starts.
fn marked_cells(buf: &Buffer, xs: std::ops::Range<u16>, y: u16) -> (String, Vec<(usize, u16)>) {
    let mut out = String::new();
    let mut starts = Vec::new();
    let mut inside = false;
    for x in xs {
        starts.push((out.len(), x));
        let reversed = buf[(x, y)].modifier.contains(Modifier::REVERSED);
        if reversed != inside {
            out.push(if reversed { '[' } else { ']' });
            inside = reversed;
        }
        out.push_str(buf[(x, y)].symbol());
    }
    if inside {
        out.push(']');
    }
    (out, starts)
}

/// Row `y` as [`marked_cells`] draws it.
fn marked(buf: &Buffer, xs: std::ops::Range<u16>, y: u16) -> String {
    marked_cells(buf, xs, y).0
}

/// The whole screen as [`text`] gives it, with the cursor marked as [`marked`] does.
fn marked_text(buf: &Buffer) -> String {
    (0..buf.area.height)
        .map(|y| marked(buf, 0..buf.area.width, y))
        .collect::<Vec<_>>()
        .join("\n")
}

/// The status line, with the cursor marked as [`marked`] does.
fn marked_status(buf: &Buffer) -> String {
    marked(buf, 0..buf.area.width, buf.area.height - 1)
}

/// Position of text inside the task pane, discovered from the rendered borders. The needle
/// may mark the cursor as [`marked`] does.
fn find_in_tasks(buf: &Buffer, needle: &str) -> (u16, u16) {
    let start = (1..buf.area.width)
        .find(|&x| buf[(x, 0)].symbol() == "╭")
        .unwrap();
    let end = (start + 1..buf.area.width)
        .find(|&x| buf[(x, 0)].symbol() == "╭")
        .unwrap_or(buf.area.width);
    for y in 0..buf.area.height {
        let (joined, starts) = marked_cells(buf, start..end, y);
        if let Some(b) = joined.find(needle) {
            // The cell whose part holds the match's first byte (its `[`, if it leads).
            let x = starts
                .iter()
                .rev()
                .find(|(at, _)| *at <= b)
                .map_or(start, |s| s.1);
            return (x, y);
        }
    }
    panic!("{needle:?} not in task pane:\n{}", marked_text(buf));
}

#[test]
fn renders_three_panes_wide() {
    let t = text(&render(&mut app(), 120, 30));
    assert!(t.contains("Views"), "{t}");
    assert!(t.contains("Details"), "{t}");
    assert!(t.contains("Today · Wednesday 4 Nov"), "{t}");
    assert!(t.contains("OVERDUE"), "{t}");
    assert!(t.contains("NORMAL"), "{t}");
}

#[test]
fn details_widens_with_the_terminal() {
    // (terminal width, Details width): 2/5 of what the sidebar leaves, 36 to 80 columns.
    for (w, details) in [(110, 36), (150, 48), (200, 64), (300, 80)] {
        let top = line(&render(&mut app(), w, 30), 0);
        // The last pane's top-left corner is where Details starts.
        let start = top.chars().enumerate().filter(|&(_, c)| c == '╭').last();
        assert_eq!(
            start.map(|(i, _)| i),
            Some(usize::from(w - details)),
            "width {w}: {top}"
        );
    }
}

#[test]
fn the_status_hints_follow_the_focused_pane() {
    let mut a = app();
    a.focus = Pane::Sidebar;
    let status = line(&render(&mut a, 140, 30), 29);
    assert!(status.contains("l tasks"), "{status}");
    assert!(status.contains("o new list"), "{status}");
    assert!(!status.contains("x done"), "{status}");
    a.focus = Pane::Tasks;
    let status = line(&render(&mut a, 140, 30), 29);
    assert!(status.contains("x done"), "{status}");
    assert!(!status.contains("l tasks"), "{status}");
}

#[test]
fn a_focused_sidebar_leaves_details_empty_and_hides_the_position() {
    let mut a = app();
    let total = a.visible_rows().len();
    let position = format!("Today·2/{total}");
    // The task cursor is off the first row, and comes back where it was.
    for (key, pane, corner) in [
        ('j', Pane::Tasks, position.as_str()),
        ('h', Pane::Sidebar, "Today"),
        ('l', Pane::Tasks, position.as_str()),
        ('l', Pane::Details, position.as_str()),
    ] {
        a.handle_key(KeyEvent::new(KeyCode::Char(key), KeyModifiers::NONE));
        assert_eq!(a.focus, pane);
        let buf = render(&mut a, 160, 30);
        let top: Vec<char> = line(&buf, 0).chars().collect();
        assert!(line(&buf, 0).contains("Details"), "{pane:?}");
        let left = top.iter().rposition(|&c| c == '╭').unwrap();
        let filled = (1..28).any(|y| {
            line(&buf, y)
                .chars()
                .skip(left + 1)
                .any(|c| c != ' ' && c != '│')
        });
        assert_eq!(filled, pane != Pane::Sidebar, "{pane:?}: {}", text(&buf));
        // Exactly the last word: the view's name alone, or with the position.
        let status = line(&buf, 29);
        assert_eq!(status.split_whitespace().last(), Some(corner), "{status}");
    }
}

#[test]
fn details_hidden_when_narrow() {
    let t = text(&render(&mut app(), 100, 30));
    assert!(!t.contains("Details"), "{t}");
    assert!(t.contains("Views"), "{t}");
}

#[test]
fn details_pane_shows_the_selected_task() {
    let mut a = app();
    a.view = View::All;
    let rows = a.visible_rows();
    a.cursor = rows
        .iter()
        .position(|r| a.snapshot.tasks[r.task].summary == "Pay water bill")
        .unwrap();
    let t = text(&render(&mut a, 120, 30));
    assert!(t.contains("15 min before due"), "{t}");
    assert!(t.contains("List"), "{t}");
    assert!(t.contains("Bills"), "{t}");
    assert!(t.contains("Fri 09:00"), "{t}");
}

#[test]
fn only_ansi_chrome() {
    let mut a = app();
    a.show_help = false;
    for (view, w) in [(View::Today, 120), (View::All, 80), (View::Done, 120)] {
        a.view = view;
        let buf = render(&mut a, w, 30);
        let mut bars = 0;
        for y in 0..buf.area.height {
            for x in 0..buf.area.width {
                let c = &buf[(x, y)];
                if matches!(c.fg, Color::Rgb(..)) || matches!(c.bg, Color::Rgb(..)) {
                    assert_eq!(c.symbol(), "▌", "non-bar cell at {x},{y} is true colour");
                    bars += 1;
                }
            }
        }
        assert!(bars > 0, "expected coloured bars");
    }
    // Also with the help overlay open.
    a.show_help = true;
    let buf = render(&mut a, 120, 30);
    for y in 0..buf.area.height {
        for x in 0..buf.area.width {
            let c = &buf[(x, y)];
            if matches!(c.fg, Color::Rgb(..)) || matches!(c.bg, Color::Rgb(..)) {
                assert_eq!(c.symbol(), "▌");
            }
        }
    }
}

#[test]
fn overdue_row_is_red() {
    let buf = render(&mut app(), 120, 30);
    let (x, y) = find_in_tasks(&buf, "Renew library books");
    assert_eq!(buf[(x, y)].fg, Color::Red);
    let (x, y) = find_in_tasks(&buf, "OVERDUE");
    assert_eq!(buf[(x, y)].fg, Color::Red);
}

#[test]
fn only_overdue_is_red() {
    let mut a = app();
    a.view = View::All;
    let buf = render(&mut a, 130, 30);
    let (x, y) = find_in_tasks(&buf, "Call the dentist");
    assert_ne!(buf[(x, y)].fg, Color::Red);
}

#[test]
fn completed_titles_stay_crossed_out_across_views_and_focus() {
    for view in [View::All, View::List("inbox".into()), View::Done] {
        for focus in [Pane::Tasks, Pane::Sidebar, Pane::Details] {
            for selected in [false, true] {
                let mut a = app();
                a.view = view.clone();
                a.focus = focus;
                let done = a
                    .visible_rows()
                    .iter()
                    .position(|r| a.snapshot.tasks[r.task].summary == "Buy stamps")
                    .unwrap();
                a.cursor = if selected {
                    done
                } else {
                    let Some(other) = (0..a.visible_rows().len()).find(|&i| i != done) else {
                        continue;
                    };
                    other
                };
                let buf = render(&mut a, 130, 60);
                let (x, y) = find_in_tasks(&buf, "Buy stamps");
                for col in x..x + "Buy stamps".len() as u16 {
                    assert!(buf[(col, y)].modifier.contains(Modifier::CROSSED_OUT));
                }
                if selected && focus == Pane::Tasks {
                    assert_eq!(buf[(x, y)].bg, Color::DarkGray);
                    assert!(!buf[(x, y)].modifier.contains(Modifier::DIM));
                }
                if view != View::Done {
                    let (x, y) = find_in_tasks(&buf, "Call the dentist");
                    assert!(!buf[(x, y)].modifier.contains(Modifier::CROSSED_OUT));
                }
            }
        }
    }
}

#[test]
fn completed_parents_and_nested_items_have_crossed_out_titles() {
    let dir = project_vdir();
    let mut snap = snapshot_at(dir.path());
    for task in &mut snap.tasks {
        task.status = twydo_core::model::Status::Completed;
        task.completed = Some(twydo_core::ical::value::IcalDateTime::Utc(now().to_utc()));
    }
    let mut a = App::new(snap, now());
    a.view = View::All;
    a.expansion.expanded.insert("p".into());
    let buf = render(&mut a, 160, 40);
    for title in ["Synthetic project", "Finished child"] {
        let (x, y) = find_in_tasks(&buf, title);
        assert!(buf[(x, y)].modifier.contains(Modifier::CROSSED_OUT));
    }
    assert!(a.visible_rows().iter().any(|r| r.depth == 1));
}

#[test]
fn glyphs_and_counts() {
    let mut a = app();
    a.view = View::All;
    let buf = render(&mut a, 120, 40);
    let t = text(&buf);
    assert!(t.contains('↺'), "{t}");
    assert!(t.contains('○'), "{t}");
    assert!(t.contains("monthly"), "{t}");
    let water = row_text(&buf, "Water plants");
    assert!(water.contains('↺') && water.contains("weekly"), "{water}");
    assert!(!water.contains('▤') && !water.contains('≡'), "{water}");
    for v in [View::Today, NEXT_7_DAYS, View::All] {
        let c = counts(&a.snapshot, &v, now());
        let want = if c.due_or_overdue > 0 {
            format!("{}│{}", c.due_or_overdue, c.total)
        } else {
            c.total.to_string()
        };
        assert!(t.contains(&want), "missing {want} in {t}");
    }
    let today = counts(&a.snapshot, &View::Today, now());
    assert!(today.due_or_overdue > 0);
}

#[test]
fn selected_row_has_palette_background_without_reversing_colors() {
    let mut a = app();
    a.view = View::All;
    a.cursor = 1;
    let buf = render(&mut a, 180, 40);
    let rows = a.visible_rows();
    let sel = &a.snapshot.tasks[rows[1].task].summary;
    let (x, y) = find_in_tasks(&buf, sel);
    assert!(!buf[(x, y)].modifier.contains(Modifier::REVERSED));
    assert_eq!(buf[(x, y)].bg, Color::DarkGray);
    let other = &a.snapshot.tasks[rows[0].task].summary;
    let (x, y) = find_in_tasks(&buf, other);
    assert!(!buf[(x, y)].modifier.contains(Modifier::REVERSED));
}

#[test]
fn modes_help_and_messages_render() {
    let mut a = app();
    a.view = View::All;
    a.mode = Mode::Search;
    a.input = "water".into();
    a.search = Some("water".into());
    let t = text(&render(&mut a, 120, 30));
    assert!(t.contains("SEARCH"), "{t}");
    assert!(t.contains("/water"), "{t}");
    assert!(t.contains("Pay water bill"), "{t}");
    assert!(!t.contains("Renew library books"), "{t}");

    let mut a = app();
    a.message = Some("toggle done: not available yet".into());
    let t = text(&render(&mut a, 120, 30));
    assert!(t.contains("not available yet"), "{t}");

    let mut a = app();
    a.show_help = true;
    let t = text(&render(&mut a, 120, 40));
    assert!(t.contains("Help"), "{t}");
    assert!(t.contains("reorder subtasks"), "{t}");
    assert!(t.contains("toggle done"), "{t}");
}

#[test]
fn help_lists_new_keys() {
    let mut a = app();
    a.show_help = true;
    let t = text(&render(&mut a, 120, 100));
    for key in ["o  O", "a ", "c  ", "r ", "#  "] {
        assert!(t.contains(key), "help lacks {key:?}: {t}");
    }
    assert!(t.contains("new task below / above"), "{t}");
    assert!(t.contains("add a subtask"), "{t}");
    assert!(!t.contains("change type"), "{t}");
}

#[test]
fn tiny_terminal_does_not_panic() {
    let mut a = app();
    for (w, h) in [(20, 5), (1, 1), (10, 3), (0, 0), (3, 40), (200, 2), (60, 8)] {
        for view in [View::Today, View::All, View::Done] {
            a.view = view;
            a.show_help = false;
            render(&mut a, w, h);
            a.show_help = true;
            render(&mut a, w, h);
            a.show_help = false;
            a.show_errors = true;
            render(&mut a, w, h);
            a.show_errors = false;
        }
    }
    a.show_help = false;
    a.mode = Mode::Command;
    a.input = "list x".into();
    render(&mut a, 20, 5);
}

#[test]
fn wide_titles_truncate_by_display_width() {
    let dir = tempfile::tempdir().unwrap();
    let col = dir.path().join("wide");
    fs::create_dir(&col).unwrap();
    fs::write(col.join("color"), "#3B82F6\n").unwrap();
    let titles = [
        "漢字かな交じり文漢字かな交じり文漢字かな交じり文漢字かな交じり文漢字かな交じり文",
        "🎉🎉🎉 party planning 🎉🎉🎉 with a very long title that keeps going and going on",
        "short",
        "混ぜ mixed 絵文字😀 title that is also rather long for an eighty column terminal ok",
    ];
    let dues = ["20261103", "20261104", "20261105", "20261106"];
    for (i, (t, d)) in titles.iter().zip(dues).enumerate() {
        fs::write(
            col.join(format!("t{i}.ics")),
            format!(
                "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//synthetic//EN\r\nBEGIN:VTODO\r\nUID:w-{i}\r\nSUMMARY:{t}\r\nDUE;VALUE=DATE:{d}\r\nSTATUS:NEEDS-ACTION\r\nEND:VTODO\r\nEND:VCALENDAR\r\n"
            ),
        )
        .unwrap();
    }
    let mut a = App::new(snapshot_at(dir.path()), now());
    a.view = View::All;
    let buf = render(&mut a, 80, 20);
    let right = buf.area.width - 1;
    let mut ends = Vec::new();
    for y in 0..buf.area.height {
        let l = line(&buf, y);
        let in_tasks: String = (20..buf.area.width).map(|x| buf[(x, y)].symbol()).collect();
        if !in_tasks.contains('▌') {
            continue;
        }
        assert_eq!(buf[(right, y)].symbol(), "│", "row overflows: {l}");
        let end = (20..right)
            .rev()
            .find(|&x| !buf[(x, y)].symbol().trim().is_empty())
            .unwrap();
        ends.push(end);
    }
    assert_eq!(ends.len(), 4, "{}", text(&buf));
    assert!(ends.windows(2).all(|w| w[0] == w[1]), "{ends:?}");
}

fn sidebar_lines(buf: &Buffer) -> Vec<String> {
    (0..buf.area.height)
        .map(|y| (1..19).map(|x| buf[(x, y)].symbol()).collect::<String>())
        .collect()
}

#[test]
fn sidebar_renders_in_navigation_order() {
    let mut a = app();
    let buf = render(&mut a, 120, 30);
    let lines = sidebar_lines(&buf);
    let mut last = None;
    for v in a.sidebar_items() {
        let name = match &v {
            View::Today => "Today".to_string(),
            View::All => "All".to_string(),

            View::Done => "Done".to_string(),
            View::NextDays(n) => format!("Next {n} Days"),
            View::List(id) => {
                let mut c = id.chars();
                c.next().unwrap().to_uppercase().chain(c).collect()
            }
            View::Search => "Search".to_string(),
            View::Filter(name) => name.clone(),
        };
        let y = lines
            .iter()
            .position(|l| {
                l.trim_start_matches(['▌', '◷', '⌕', ' '])
                    .starts_with(&name)
            })
            .unwrap_or_else(|| panic!("{name} not in sidebar:\n{}", text(&buf)));
        assert!(
            last.is_none_or(|p| y > p),
            "{name} out of order:\n{}",
            text(&buf)
        );
        last = Some(y);
    }
    assert!(
        !lines.iter().any(|l| l.contains("Smart lists")),
        "{}",
        text(&buf)
    );
}

fn vdir_with(files: &[(&str, &str)]) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let col = dir.path().join("synthetic");
    fs::create_dir(&col).unwrap();
    for (name, body) in files {
        fs::write(col.join(name), body).unwrap();
    }
    dir
}

#[test]
fn unreadable_files_indicator_and_errors_overlay() {
    let dir = vdir_with(&[
        (
            "ok.ics",
            "BEGIN:VCALENDAR\r\nBEGIN:VTODO\r\nUID:ok\r\nSUMMARY:Fine task\r\nEND:VTODO\r\nEND:VCALENDAR\r\n",
        ),
        ("broken.ics", "this is not ical"),
    ]);
    let mut a = App::new(snapshot_at(dir.path()), now());
    a.view = View::All;
    let buf = render(&mut a, 120, 30);
    let t = text(&buf);
    assert!(t.contains("! 1 file unreadable"), "{t}");
    let y = buf.area.height - 1;
    let x = (0..buf.area.width)
        .find(|&x| buf[(x, y)].symbol() == "!")
        .unwrap();
    assert_eq!(buf[(x, y)].fg, Color::Yellow);
    assert!(!t.contains("broken.ics"), "{t}");

    a.show_errors = true;
    let t = text(&render(&mut a, 120, 30));
    assert!(t.contains("broken.ics"), "{t}");
    assert!(t.contains("Unreadable files"), "{t}");
}

#[test]
fn failing_backups_show_in_the_errors_and_after_a_day_in_the_status_line() {
    let dir = vdir_with(&[]);
    let mut a = App::new(snapshot_at(dir.path()), now());
    let hours = |h| now().to_utc() - chrono::Duration::hours(h);
    let mut b = twydo_daemon::protocol::backup::BackupBrief {
        enabled: true,
        last: None,
        checked: Some(hours(5)),
        error: Some("disk full".into()),
        error_since: Some(hours(4)),
        warnings: vec![twydo_core::backup::keeper::Warning {
            id: "b2".into(),
            at: hours(5),
            text: "many tasks are suddenly gone: 20 tasks before, 5 now".into(),
            protects: Some("b1".into()),
        }],
        damaged: 0,
    };
    a.backup = Some(b.clone());
    assert!(!status_line(&render(&mut a, 140, 20)).contains("no backup"));
    a.show_errors = true;
    let t = text(&render(&mut a, 140, 30));
    assert!(
        t.contains("disk full") && t.contains("20 tasks before, 5 now"),
        "{t}"
    );
    assert!(t.contains("tdo backup dismiss b2"), "{t}");
    a.show_errors = false;
    b.checked = Some(hours(50));
    a.backup = Some(b);
    assert!(status_line(&render(&mut a, 140, 20)).contains("! no backup for 2 days"));
}

#[test]
fn rows_with_warnings_or_blocks_are_marked() {
    let dir = vdir_with(&[
        (
            "ok.ics",
            "BEGIN:VCALENDAR\r\nBEGIN:VTODO\r\nUID:ok\r\nSUMMARY:Fine task\r\nEND:VTODO\r\nEND:VCALENDAR\r\n",
        ),
        (
            "warn.ics",
            "BEGIN:VCALENDAR\r\nBEGIN:VTODO\r\nUID:warn\r\nSUMMARY:Odd task\r\nX-2DOAPP-METADATA:@tasktype:folder\r\nEND:VTODO\r\nEND:VCALENDAR\r\n",
        ),
        (
            "blocked.ics",
            "BEGIN:VCALENDAR\r\nBEGIN:VTODO\r\nUID:blk\r\nSUMMARY:Stuck task\r\nRRULE:FREQ=HOURLY\r\nEND:VTODO\r\nEND:VCALENDAR\r\n",
        ),
    ]);
    let mut a = App::new(snapshot_at(dir.path()), now());
    a.view = View::All;
    // Below 110 columns there is no details pane, so the marker is the only sign.
    let buf = render(&mut a, 80, 20);
    let row = |title: &str| {
        (0..buf.area.height)
            .map(|y| line(&buf, y))
            .find(|l| l.contains(title))
            .unwrap_or_else(|| panic!("{title} missing:\n{}", text(&buf)))
    };
    assert!(row("Odd task").contains("! Odd task"), "{}", text(&buf));
    assert!(row("Stuck task").contains("! Stuck task"), "{}", text(&buf));
    assert!(!row("Fine task").contains('!'), "{}", text(&buf));
    let (x, y) = (0..buf.area.height)
        .find_map(|y| {
            let l = line(&buf, y);
            l.contains("Odd task").then(|| {
                let b = l.find("! Odd").unwrap();
                (l[..b].chars().count() as u16, y)
            })
        })
        .unwrap();
    assert_eq!(buf[(x, y)].fg, Color::Yellow);
}

#[test]
fn overdue_red_is_decided_per_row() {
    // Nested: at Nov 10 the project child "Collect receipts" (due Nov 8) is overdue while its
    // undated project sits under NO DUE DATE.
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/data/standard-vdir");
    let later = NY.with_ymd_and_hms(2026, 11, 10, 10, 0, 0).unwrap();
    let mut a = App::new(snapshot_at(&root), later);
    a.view = View::All;
    a.expansion.expanded.insert("sv-bills-4".into());
    let buf = render(&mut a, 130, 40);
    let (x, y) = find_in_tasks(&buf, "Collect receipts");
    assert_eq!(buf[(x, y)].fg, Color::Red, "{}", text(&buf));
    let (x, y) = find_in_tasks(&buf, "Prepare tax return");
    assert_ne!(buf[(x, y)].fg, Color::Red);

    // Ungrouped: a title-sorted list has no OVERDUE header, but its overdue row is red.
    let mut snap = snapshot_at(&root);
    snap.config.lists.insert(
        "inbox".into(),
        ListPrefs {
            sort: Sort {
                field: SortField::Title,
                descending: false,
            },
            ..ListPrefs::default()
        },
    );
    let mut a = App::new(snap, now());
    a.view = View::List("inbox".into());
    let buf = render(&mut a, 120, 30);
    assert!(!text(&buf).contains("OVERDUE"), "{}", text(&buf));
    let (x, y) = find_in_tasks(&buf, "Renew library books");
    assert_eq!(buf[(x, y)].fg, Color::Red);
    let (x, y) = find_in_tasks(&buf, "Call the dentist");
    assert_ne!(buf[(x, y)].fg, Color::Red);

    // Completed tasks are not overdue, whatever their due date.
    let mut a = app();
    a.view = View::Done;
    let buf = render(&mut a, 120, 30);
    let (x, y) = find_in_tasks(&buf, "Buy stamps");
    assert_ne!(buf[(x, y)].fg, Color::Red);
}

fn summary(
    status: twydo_core::sync::status::SyncStatus,
    pending: usize,
    conflicts: Vec<twydo_core::conflicts::Conflict>,
) -> tdo::app::ClientSync {
    common::client_sync(&twydo_core::sync::SyncSummary {
        status,
        pending,
        conflicts,
        off: false,
        queued: 0,
    })
}

fn conflict_on(uid: &str) -> twydo_core::conflicts::Conflict {
    use twydo_core::conflicts::*;
    Conflict {
        operation: None,
        id: "c1".into(),
        uid: uid.into(),
        collection: "x".into(),
        path: "x/y.ics".into(),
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

#[test]
fn a_conflict_is_chosen_only_when_its_head_line_was_drawn() {
    let second = |id: &str| {
        let mut c = conflict_on(id);
        c.id = id.into();
        c.path = format!("x/{id}-head.ics");
        c
    };
    for h in 1..=6 {
        let mut a = app();
        a.set_sync(Some(common::client_sync(&twydo_core::sync::SyncSummary {
            status: Default::default(),
            pending: 0,
            conflicts: vec![second("first"), second("second")],
            off: false,
            queued: 0,
        })));
        a.show_conflicts = true;
        render(&mut a, 80, h);
        a.handle_key(KeyEvent::new(KeyCode::Char('j'), KeyModifiers::NONE));
        let shown = text(&render(&mut a, 80, h)).contains("second-head");
        assert_eq!(shown, h >= 3, "height {h}");
        for c in ['l', 'r', 'c'] {
            let out = a.handle_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
            assert_eq!(
                matches!(out, tdo::app::Outcome::Resolve { .. }),
                shown,
                "height {h} key {c}: {out:?}"
            );
        }
    }
}

fn utc(h: u32, m: u32) -> chrono::DateTime<chrono::Utc> {
    chrono::Utc.with_ymd_and_hms(2026, 11, 4, h, m, 0).unwrap()
}

fn status_line(buf: &Buffer) -> String {
    line(buf, buf.area.height - 1)
}

#[test]
fn status_counts_queued_edits_as_pending() {
    let mut a = app();
    let st = twydo_core::sync::status::SyncStatus {
        last_success: Some(utc(14, 57)),
        ..Default::default()
    };
    let mut s = summary(st, 1, vec![]);
    s.queued = 2;
    a.set_sync(Some(s));
    let buf = render(&mut a, 140, 20);
    let l = status_line(&buf);
    assert!(l.contains("synced 3m ago · 3 pending"), "{l}");
}

#[test]
fn a_queued_edit_is_marked_on_its_row() {
    let mut a = app();
    let first = row_title(&a, 0);
    let second = row_title(&a, 1);
    let uid = a.snapshot.tasks[a.visible_rows()[0].task].uid.clone();
    let marked = a.snapshot.clone().with_pending([uid].into());
    a.reload(marked);
    let buf = render(&mut a, 120, 30);
    let (x, y) = find_in_tasks(&buf, &first);
    let row: String = (x..buf.area.width).map(|c| buf[(c, y)].symbol()).collect();
    assert!(row.starts_with(&format!("{first} (queued)")), "{row}");
    let (x, y) = find_in_tasks(&buf, &second);
    let row: String = (x..buf.area.width).map(|c| buf[(c, y)].symbol()).collect();
    assert!(!row.contains("(queued)"), "{row}");
}

#[test]
fn status_shows_sync_off_with_the_pending_count() {
    let mut a = app();
    let st = twydo_core::sync::status::SyncStatus {
        last_success: Some(utc(14, 57)),
        ..Default::default()
    };
    let mut s = summary(st, 3, vec![]);
    s.sync.as_mut().unwrap().auto = false;
    a.set_sync(Some(s.clone()));
    let buf = render(&mut a, 140, 20);
    let l = status_line(&buf);
    assert!(l.contains("sync off · synced 3m ago · 3 pending"), "{l}");
    let x = l.find("sync off").unwrap();
    let x = l[..x].chars().count() as u16;
    assert_eq!(buf[(x, buf.area.height - 1)].fg, Color::Yellow);

    s.unsynced = 0;
    a.set_sync(Some(s));
    assert!(status_line(&render(&mut a, 140, 20)).contains("sync off"));
    a.set_sync(Some(summary(Default::default(), 0, vec![])));
    assert!(!status_line(&render(&mut a, 140, 20)).contains("sync off"));
}

#[test]
fn status_shows_synced_ago_pending_and_conflicts() {
    let mut a = app();
    // now() is 10:00 New York = 15:00 UTC.
    let st = twydo_core::sync::status::SyncStatus {
        last_success: Some(utc(14, 57)),
        ..Default::default()
    };
    a.set_sync(Some(summary(st, 2, vec![conflict_on("nope")])));
    let buf = render(&mut a, 140, 20);
    let l = status_line(&buf);
    assert!(l.contains("synced 3m ago · 2 pending · 1 conflict"), "{l}");
    let x = l.find("1 conflict").unwrap();
    let x = l[..x].chars().count() as u16;
    assert_eq!(buf[(x, buf.area.height - 1)].fg, Color::Yellow);

    a.set_sync(Some(summary(Default::default(), 0, vec![])));
    assert!(status_line(&render(&mut a, 140, 20)).contains("not synced yet"));
    let st = twydo_core::sync::status::SyncStatus {
        last_success: Some(utc(15, 0)),
        ..Default::default()
    };
    a.set_sync(Some(summary(st, 0, vec![])));
    assert!(status_line(&render(&mut a, 140, 20)).contains("just now"));
}

/// "Task 0" under the cursor and others, each with fields of these names.
fn field_app(tasks: &[&[&str]]) -> (tempfile::TempDir, App) {
    let files: Vec<(String, String)> = tasks
        .iter()
        .enumerate()
        .map(|(i, names)| {
            let lines = names.iter().map(|n| field_line(n, "OCCURRENCE", "secret"));
            let extra =
                format!("DUE;VALUE=DATE:202611{:02}\r\n", 10 + i) + &lines.collect::<String>();
            let (uid, title) = (format!("t{i}"), format!("Task {i}"));
            (format!("t{i}.ics"), todo(&uid, &title, &extra))
        })
        .collect();
    let files: Vec<(&str, &str)> = files
        .iter()
        .map(|(n, c)| (n.as_str(), c.as_str()))
        .collect();
    let dir = vdir_with(&files);
    let mut a = App::new(snapshot_at(dir.path()), now());
    a.view = View::All;
    (dir, a)
}

const FIELDS: [&[&str]; 4] = [
    &["Supplier"],
    &["Amount", "Invoice no", "supplier"],
    &["Amount", "Invoice date"],
    &["amount", "Invoice date"],
];

/// The card of "Task 0" with the keys on "+ field".
fn adding(a: &mut App) {
    press(a, 'F');
    a.form.as_mut().unwrap().set_spot(Spot::Add);
}

fn add_hint(a: &mut App) -> String {
    hint_below(&text(&render(a, 120, 30)), "│ │ + field")
}

fn adding_text(a: &App) -> String {
    a.form.as_ref().unwrap().custom.adding.clone()
}

#[test]
fn a_new_field_lists_the_names_other_tasks_use_and_tab_completes_one() {
    let (_dir, mut a) = field_app(&FIELDS);
    adding(&mut a);
    // The most used first; the card has Supplier already.
    assert_eq!(add_hint(&mut a), "Amount, Invoice date, Invoice no");
    type_keys(&mut a, "NO");
    let t = text(&render(&mut a, 120, 30));
    let hint = hint_below(&t, "│ │ + field");
    assert!(
        hint.starts_with("Invoice no ") && hint.ends_with(" Tab"),
        "{t}"
    );
    assert!(t.contains("Enter value · Tab complete"), "{t}");
    let status = t.lines().last().unwrap();
    assert!(
        status.contains("Tab complete  Enter or : to the value"),
        "{t}"
    );
    tab(&mut a);
    assert_eq!(
        (adding_text(&a).as_str(), spot(&a)),
        ("Invoice no", Spot::Add)
    );
    assert_eq!(add_hint(&mut a), "");
    // Enter goes on to the value, which is empty and for this time only.
    hit(&mut a, KeyCode::Enter);
    let form = a.form.as_ref().unwrap();
    assert_eq!(form.spot(), Spot::Row(1));
    let row = &form.custom.rows[1];
    assert_eq!((row.name.as_str(), row.value.as_str()), ("Invoice no", ""));
    assert_eq!(row.per, Some(twydo_core::model::Per::Occurrence));
}

#[test]
fn a_new_field_says_what_its_name_would_be() {
    let (_dir, mut a) = field_app(&FIELDS);
    for (typed, hint) in [
        ("Colour", "new field"),
        ("amount", ""),
        ("supplier", ""),
        ("suppl", "new field"),
        ("a=b", ""),
    ] {
        adding(&mut a);
        type_keys(&mut a, typed);
        assert_eq!(add_hint(&mut a), hint, "{typed}");
        tab(&mut a);
        assert_eq!(adding_text(&a), typed);
        assert_ne!(spot(&a), Spot::Add, "{typed}");
        a.form = None;
        a.mode = Mode::Normal;
    }
    let (_dir, mut a) = field_app(&[&[]]);
    adding(&mut a);
    assert_eq!(add_hint(&mut a), "no fields yet");
    // With nothing typed Tab goes on, as before.
    tab(&mut a);
    assert_ne!(spot(&a), Spot::Add);
}

#[test]
fn a_field_name_that_cannot_be_added_is_not_offered() {
    let long = "n".repeat(31);
    let (_dir, mut a) = field_app(&[&[], &["ok name", &long]]);
    adding(&mut a);
    assert_eq!(add_hint(&mut a), "ok name");
}

#[test]
fn a_new_field_completes_only_a_name_the_last_frame_showed_whole() {
    let name = "Reference of the supplier";
    let (_dir, mut a) = field_app(&[&[], &[name]]);
    let (mut some, mut none) = (false, false);
    for (w, h) in [
        (120, 30),
        (60, 30),
        (44, 30),
        (36, 30),
        (24, 30),
        (120, 9),
        (120, 6),
        (120, 4),
    ] {
        adding(&mut a);
        type_keys(&mut a, "ref");
        let t = text(&render(&mut a, w, h));
        let whole = t.lines().any(|l| l.contains(name) && l.contains(" Tab "));
        tab(&mut a);
        assert_eq!(adding_text(&a) == name, whole, "{w}x{h}:\n{t}");
        some |= whole;
        none |= !whole;
        a.form = None;
        a.mode = Mode::Normal;
    }
    assert!(some && none);
}

#[test]
fn the_card_keeps_its_height_while_a_field_is_named() {
    let (_dir, mut a) = field_app(&FIELDS);
    adding(&mut a);
    let bottom = |a: &mut App| {
        let t = text(&render(a, 120, 30));
        t.lines()
            .position(|l| l.contains("╰ Enter "))
            .unwrap_or_else(|| panic!("{t}"))
    };
    let at = bottom(&mut a);
    for c in "Invoice notes".chars() {
        press(&mut a, c);
        assert_eq!(bottom(&mut a), at, "after {c:?}");
    }
}

#[test]
fn status_shows_emptied_list() {
    use twydo_core::sync::status::CollState;
    let mut a = app();
    let mut st = twydo_core::sync::status::SyncStatus {
        last_success: Some(utc(14, 0)),
        ..Default::default()
    };
    st.collections
        .insert("groceries".into(), CollState::EmptiedRemote);
    a.set_sync(Some(summary(st, 0, vec![])));
    let l = status_line(&render(&mut a, 140, 20));
    assert!(
        l.contains("\"groceries\" emptied on server (:sync! groceries)"),
        "{l}"
    );
}

#[test]
fn status_shows_failure_with_retry_time() {
    let mut a = app();
    let st = twydo_core::sync::status::SyncStatus {
        last_success: Some(utc(14, 0)),
        failures: 1,
        last_error: Some("timed out".into()),
        next_attempt: Some(utc(15, 30)),
        ..Default::default()
    };
    a.set_sync(Some(summary(st, 0, vec![])));
    let buf = render(&mut a, 140, 20);
    let l = status_line(&buf);
    assert!(l.contains("sync failed: timed out; retry 10:30"), "{l}");
    let x = l.find("sync failed").unwrap();
    assert_eq!(
        buf[(l[..x].chars().count() as u16, buf.area.height - 1)].fg,
        Color::Red
    );
}

fn select(a: &mut App, title: &str) -> String {
    a.view = View::All;
    let rows = a.visible_rows();
    a.cursor = rows
        .iter()
        .position(|r| a.snapshot.tasks[r.task].summary == title)
        .unwrap();
    a.snapshot.tasks[a.selected().unwrap()].uid.clone()
}

#[test]
fn conflicted_row_has_marker() {
    let mut a = app();
    a.view = View::All;
    let uid = select(&mut a, "Pay water bill");
    a.set_sync(Some(summary(
        Default::default(),
        0,
        vec![conflict_on(&uid)],
    )));
    let buf = render(&mut a, 140, 40);
    let (_, y) = find_in_tasks(&buf, "Pay water bill");
    let l = line(&buf, y);
    assert!(l.contains("! Pay water bill"), "{l}");
}

#[test]
fn details_show_conflict_line() {
    let mut a = app();
    let uid = select(&mut a, "Pay water bill");
    a.set_sync(Some(summary(
        Default::default(),
        0,
        vec![conflict_on(&uid)],
    )));
    let t = text(&render(&mut a, 120, 30));
    assert!(t.contains("! conflict: changed here"), "{t}");
    assert!(t.contains(":conflicts"), "{t}");
}

#[test]
fn conflicts_overlay_labels_the_new_format() {
    let mut a = app();
    let uid = select(&mut a, "Pay water bill");
    let mut c2 = conflict_on("other");
    c2.id = "c2".into();
    c2.storage = twydo_core::config::StorageFormat::New;
    a.set_sync(Some(summary(
        Default::default(),
        0,
        vec![conflict_on(&uid), c2],
    )));
    a.show_conflicts = true;
    let t = text(&render(&mut a, 120, 30));
    assert!(t.contains("Pay water bill"), "{t}");
    assert!(!t.contains("Pay water bill (new format)"), "{t}");
    assert_eq!(t.matches("(new format)").count(), 1, "{t}");
}

#[test]
fn conflicts_overlay_lists_kind_in_words() {
    let mut a = app();
    let uid = select(&mut a, "Pay water bill");
    let mut c2 = conflict_on("other");
    c2.id = "c2".into();
    c2.state = twydo_core::conflicts::ConflictState::Chosen;
    c2.kind = twydo_core::conflicts::ConflictKind::LocalDeleteRemoteEdit;
    a.set_sync(Some(summary(
        Default::default(),
        0,
        vec![conflict_on(&uid), c2],
    )));
    a.show_conflicts = true;
    let t = text(&render(&mut a, 120, 30));
    assert!(t.contains("Pay water bill"), "{t}");
    assert!(t.contains("changed here and on another device"), "{t}");
    assert!(t.contains("deleted here, edited on another device"), "{t}");
    assert!(t.contains("waiting for sync"), "{t}");
}

#[test]
fn sidebar_uses_wide_terminal_space_for_list_names() {
    let mut a = app();
    a.snapshot.collections[0].display_name = Some("家計と暮らしの計画".into());
    let narrow = render(&mut a, 80, 30);
    let wide = render(&mut a, 200, 30);
    let sidebar_end = |buf: &Buffer| {
        (1..buf.area.width)
            .find(|&x| buf[(x, 0)].symbol() == "╭")
            .unwrap()
    };
    assert!(sidebar_end(&wide) > sidebar_end(&narrow));
    assert!(sidebar_end(&narrow) >= 24);
    assert!(sidebar_end(&wide) <= 40);
    assert!(text(&wide).replace(' ', "").contains("家計と暮らしの計画"));
    // At wide sizes, the count still has room beside the full name.
    let y = (0..wide.area.height)
        .find(|&y| {
            line(&wide, y)
                .replace(' ', "")
                .contains("家計と暮らしの計画")
        })
        .unwrap();
    assert!(
        line(&wide, y)
            .chars()
            .take(sidebar_end(&wide) as usize)
            .any(|c| c.is_ascii_digit())
    );
}

#[test]
fn focus_keys_move_the_active_style_between_panes() {
    let mut a = app();
    // Issue #2: l puts focus in Details; the first h must visibly restore Tasks.
    for (key, pane) in [
        (KeyCode::Char('l'), Pane::Details),
        (KeyCode::Char('h'), Pane::Tasks),
        (KeyCode::Char('h'), Pane::Sidebar),
        (KeyCode::Tab, Pane::Tasks),
        (KeyCode::Tab, Pane::Details),
    ] {
        a.handle_key(KeyEvent::new(key, KeyModifiers::NONE));
        assert_eq!(a.focus, pane);
        let buf = render(&mut a, 160, 30);
        let (x, y) = find_in_tasks(&buf, "Renew library books");
        assert!(!buf[(x, y)].modifier.contains(Modifier::REVERSED));
        assert_eq!(
            buf[(x, y)].bg,
            if pane == Pane::Tasks {
                Color::DarkGray
            } else {
                Color::Reset
            }
        );
        assert_eq!(buf[(x, y)].fg, Color::Red);
        // The marker's cell is just before the list's bar.
        let bar = (0..x).rfind(|&col| buf[(col, y)].symbol() == "▌").unwrap();
        let marker = &buf[(bar - 1, y)];
        if pane == Pane::Sidebar {
            // The sidebar's cursor is the only one; the row keeps its place.
            assert_eq!(marker.symbol(), " ");
        } else {
            assert_eq!(marker.symbol(), "›", "{pane:?}");
            assert_eq!(
                marker.modifier.contains(Modifier::DIM),
                pane == Pane::Details
            );
        }
        assert!(matches!(buf[(bar, y)].fg, Color::Rgb(..)));
        let starts: Vec<_> = (0..buf.area.width)
            .filter(|&col| buf[(col, 0)].symbol() == "╭")
            .collect();
        let focused = match pane {
            Pane::Sidebar => 0,
            Pane::Tasks => 1,
            Pane::Details => 2,
        };
        for (i, &col) in starts.iter().enumerate() {
            assert_eq!(
                buf[(col, 0)].fg,
                if i == focused {
                    Color::Blue
                } else {
                    Color::Reset
                }
            );
        }
        assert!(line(&buf, 29).contains(pane.name()));
    }
}

#[test]
fn sidebar_active_style_matches_tasks_and_disappears_on_leaving() {
    let mut a = app();
    a.handle_key(KeyEvent::new(KeyCode::Char('h'), KeyModifiers::NONE));
    // Find the cursor's row by its text rather than assuming the sidebar layout.
    let name = view_name_at_cursor(&a);
    let buf = render(&mut a, 160, 30);
    let (x, y) = find_in_sidebar(&buf, &name);
    assert_eq!(buf[(x, y)].bg, Color::DarkGray);
    assert!(!buf[(x, y)].modifier.contains(Modifier::REVERSED));
    a.handle_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE));
    let buf = render(&mut a, 160, 30);
    assert_eq!(find_in_sidebar(&buf, &name), (x, y));
    assert_eq!(buf[(x, y)].bg, Color::Reset);
}

fn view_name_at_cursor(a: &App) -> String {
    match &a.sidebar_items()[a.sidebar_cursor] {
        View::Today => "Today".into(),
        View::All => "All".into(),
        View::Done => "Done".into(),
        View::NextDays(n) => format!("Next {n} Days"),
        View::List(id) => panic!("cursor unexpectedly on list {id}"),
        View::Search => "Search".into(),
        View::Filter(name) => name.clone(),
    }
}

/// Position of text inside the sidebar, which ends where the task pane's border starts.
fn find_in_sidebar(buf: &Buffer, needle: &str) -> (u16, u16) {
    let end = (1..buf.area.width)
        .find(|&x| buf[(x, 0)].symbol() == "╭")
        .unwrap();
    for y in 1..buf.area.height {
        let joined: String = (0..end).map(|x| buf[(x, y)].symbol()).collect();
        if let Some(b) = joined.find(needle) {
            return (joined[..b].chars().count() as u16, y);
        }
    }
    panic!("{needle:?} not in sidebar:\n{}", text(buf));
}

#[test]
fn focus_label_does_not_overwrite_search_or_commands() {
    let mut a = app();
    for mode in [Mode::Search, Mode::Command] {
        a.mode = mode;
        a.input = "a long synthetic prompt that must remain readable".into();
        for width in [80, 120, 160] {
            let buf = render(&mut a, width, 30);
            assert!(line(&buf, 29).contains(&a.input));
            // Beside a command its hint has the label's place.
            let labelled = line(&buf, 29).contains("Tasks · ");
            assert_eq!(labelled, mode == Mode::Search);
        }
        // Badge + focus label + prompt exceed 66 columns: the label must go so the
        // prompt stays whole.
        let buf = render(&mut a, 66, 30);
        assert!(line(&buf, 29).contains(&a.input), "{}", line(&buf, 29));
        assert!(!line(&buf, 29).contains("Tasks · "));
    }
}

#[test]
fn picker_overlay_lists_names() {
    let mut a = app();
    a.handle_key(KeyEvent::new(KeyCode::Char('m'), KeyModifiers::NONE));
    let names: Vec<String> = a
        .picker
        .as_ref()
        .unwrap()
        .targets
        .iter()
        .filter_map(|target| match target {
            tdo::app::PickerTarget::List(id) => Some(id),
            _ => None,
        })
        .map(|id| {
            a.snapshot
                .collections
                .iter()
                .find(|c| &c.id == id)
                .and_then(|c| c.display_name.clone())
                .unwrap_or_else(|| id.clone())
        })
        .collect();
    let buf = render(&mut a, 80, 24);
    let t = text(&buf);
    assert!(t.contains(" Move to "), "{t}");
    for n in names {
        assert!(t.contains(&format!("▌ {n}")), "{n} missing:\n{t}");
    }
}

fn row_title(a: &App, row: usize) -> String {
    a.snapshot.tasks[a.visible_rows()[row].task].summary.clone()
}

#[test]
fn card_renders_in_place_below_row() {
    let mut a = app();
    let (first, second) = (row_title(&a, 0), row_title(&a, 1));
    let (_, below_before) = find_in_tasks(&render(&mut a, 120, 30), &second);
    a.handle_key(KeyEvent::new(KeyCode::Char('i'), KeyModifiers::NONE));
    let buf = render(&mut a, 120, 30);
    let t = text(&buf);
    assert!(t.contains("Details"), "Details still drawn:\n{t}");
    assert!(!t.contains(" Edit task "), "no overlay:\n{t}");
    let (_, title) = find_in_tasks(&buf, &format!("{first}[ ]"));
    let mut ys = vec![title];
    for label in ["Due", "Start", "Repeat", "Alert", "Notes", "Ctrl-s save"] {
        ys.push(find_in_tasks(&buf, label).1);
    }
    let (_, below) = find_in_tasks(&buf, &second);
    ys.push(below);
    assert!(ys.windows(2).all(|w| w[0] < w[1]), "{ys:?}\n{t}");
    assert!(below >= below_before + 6, "rows below shift down:\n{t}");
    assert!(find_in_tasks(&buf, "→ ").1 > title, "preview:\n{t}");
}

#[test]
fn card_falls_back_to_overlay_under_60_cols() {
    let mut a = app();
    a.handle_key(KeyEvent::new(KeyCode::Char('i'), KeyModifiers::NONE));
    let t = text(&render(&mut a, 59, 30));
    assert!(t.contains(" Edit task "), "{t}");
    for label in ["Due", "Start", "Repeat", "Notes", "Ctrl-s save"] {
        assert!(t.contains(label), "{label} missing:\n{t}");
    }
    // A pane too short for the card falls back too; tiny terminals never panic.
    let t = text(&render(&mut a, 120, 8));
    assert!(t.contains(" Edit task "), "{t}");
    for (w, h) in [(20, 5), (1, 1), (0, 0), (3, 40), (200, 2), (60, 8)] {
        render(&mut a, w, h);
    }
}

#[test]
fn card_footer_asks_to_discard() {
    let mut a = app();
    a.handle_key(KeyEvent::new(KeyCode::Char('i'), KeyModifiers::NONE));
    a.handle_key(KeyEvent::new(KeyCode::Char('!'), KeyModifiers::NONE));
    a.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
    for w in [120, 59] {
        let t = text(&render(&mut a, w, 30));
        assert!(
            t.contains("Discard changes? y discard · n/Esc keep editing"),
            "{w}:\n{t}"
        );
        assert!(!t.contains("Ctrl-s save"), "{w}:\n{t}");
    }
}

fn press_key(a: &mut App, c: KeyCode, m: KeyModifiers) {
    a.handle_key(KeyEvent::new(c, m));
}

/// Tab (at most once round the card) until `f` is focused.
fn tab_to(a: &mut App, f: Field) {
    for _ in 0..8 {
        if a.form.as_ref().unwrap().focus() == Some(f) {
            return;
        }
        press_key(a, KeyCode::Tab, KeyModifiers::NONE);
    }
    panic!("{f:?} not reached by Tab");
}

/// `?` on a field with a grammar shows its format help in the card; the footer and the
/// status line say so. It follows Tab among those fields, and `?` or `Esc` hide it.
#[test]
fn card_question_mark_shows_field_help() {
    let mut a = app();
    let none = KeyModifiers::NONE;
    press_key(&mut a, KeyCode::Char('i'), none);
    // The title has no grammar: no help is offered and `?` is typed.
    let title = a.form.as_ref().unwrap().title.clone();
    let t = text(&render(&mut a, 120, 40));
    assert!(!t.contains("? help"), "{t}");
    press_key(&mut a, KeyCode::Char('?'), KeyModifiers::SHIFT);
    assert_eq!(a.form.as_ref().unwrap().title, format!("{title}?"));
    assert!(!a.form.as_ref().unwrap().help);
    press_key(&mut a, KeyCode::Backspace, none);

    tab_to(&mut a, Field::Due);
    let buf = render(&mut a, 120, 40);
    let t = text(&buf);
    assert!(t.contains("? help · Ctrl-s save"), "footer:\n{t}");
    assert!(line(&buf, 39).contains("? format help"), "status:\n{t}");
    // A modified `?` other than Shift is not the help key.
    press_key(&mut a, KeyCode::Char('?'), KeyModifiers::ALT);
    assert!(!a.form.as_ref().unwrap().help);
    press_key(&mut a, KeyCode::Char('?'), KeyModifiers::SHIFT);
    let form = a.form.as_ref().unwrap();
    assert!(form.help && form.due.is_empty() == form.initial().due.is_empty());
    assert!(!form.is_dirty(), "? changes nothing");
    let buf = render(&mut a, 120, 40);
    let t = text(&buf);
    assert!(t.contains("fri 5pm, tom 9:30"), "{t}");
    assert!(t.contains("?/Esc hide help"), "footer:\n{t}");
    assert!(line(&buf, 39).contains("?/Esc hide help"), "status:\n{t}");

    tab_to(&mut a, Field::Start);
    assert!(text(&render(&mut a, 120, 40)).contains("fri 5pm, tom 9:30"));
    tab_to(&mut a, Field::Repeat);
    let buf = render(&mut a, 120, 40);
    let t = text(&buf);
    assert!(
        !t.contains("daily · weekly"),
        "the one-line examples give way:\n{t}"
    );
    assert!(!t.contains("fri 5pm"), "{t}");
    for s in ["… 10 times", "… after done", "last day every 2m"] {
        assert!(t.contains(s), "{s} missing:\n{t}");
    }
    let (_, repeat) = find_in_tasks(&buf, "Repeat");
    let (_, times) = find_in_tasks(&buf, "… 10 times");
    let (_, alert) = find_in_tasks(&buf, "Alert");
    assert!(
        repeat < times && times < alert,
        "help sits under Repeat:\n{t}"
    );

    // Off a grammar field the help hides; back on one it shows again.
    tab_to(&mut a, Field::Notes);
    let t = text(&render(&mut a, 120, 40));
    assert!(!t.contains("hide help") && !t.contains("… 10 times"), "{t}");
    tab_to(&mut a, Field::Alert);
    let t = text(&render(&mut a, 120, 40));
    assert!(t.contains("that long before due"), "{t}");

    // `?` again hides it; then `?`, Esc hides it and a second Esc closes a clean card.
    press_key(&mut a, KeyCode::Char('?'), none);
    assert!(!a.form.as_ref().unwrap().help);
    press_key(&mut a, KeyCode::Char('?'), none);
    press_key(&mut a, KeyCode::Esc, none);
    let form = a.form.as_ref().expect("Esc hides the help, not the card");
    assert!(!form.help && !form.discarding);
    press_key(&mut a, KeyCode::Esc, none);
    assert!(a.form.is_none(), "the next Esc cancels");
}

/// With changes, Esc first hides the help, then asks; `?` does not answer the question, and
/// the status line asks the same question as the footer.
#[test]
fn card_help_esc_on_a_changed_card() {
    let mut a = app();
    let none = KeyModifiers::NONE;
    press_key(&mut a, KeyCode::Char('i'), none);
    tab_to(&mut a, Field::Repeat);
    press_key(&mut a, KeyCode::Char('w'), none);
    press_key(&mut a, KeyCode::Char('?'), none);
    press_key(&mut a, KeyCode::Esc, none);
    let form = a.form.as_ref().unwrap();
    assert!(!form.help && !form.discarding);
    press_key(&mut a, KeyCode::Esc, none);
    press_key(&mut a, KeyCode::Char('?'), none);
    let form = a.form.as_ref().unwrap();
    assert!(form.discarding && !form.help, "? is ignored while asking");
    let buf = render(&mut a, 120, 40);
    assert!(
        line(&buf, 39).contains("Discard changes?"),
        "{}",
        text(&buf)
    );
    assert!(!line(&buf, 39).contains("format help"));
}

/// A card too short or narrow for the help table shows the examples compactly, or drops
/// the help, so the focused field and those below it stay in view.
#[test]
fn card_help_fits_short_and_narrow_screens() {
    let mut a = app();
    press_key(&mut a, KeyCode::Char('i'), KeyModifiers::NONE);
    tab_to(&mut a, Field::Repeat);
    press_key(&mut a, KeyCode::Char('?'), KeyModifiers::NONE);
    for (w, h) in [(44, 24), (59, 24), (120, 16), (44, 14), (30, 12), (120, 10)] {
        let t = text(&render(&mut a, w, h));
        for label in ["Repeat", "Alert", "Notes"] {
            assert!(t.contains(label), "{w}x{h}: {label} missing:\n{t}");
        }
    }
    // However narrow, an example shows whole or not at all.
    for (w, h) in [(44, 24), (30, 40), (59, 24)] {
        let t = text(&render(&mut a, w, h));
        for s in ["… until 2027-06-01", "last day every 2m"] {
            assert!(t.contains(s), "{w}x{h}: {s} cut:\n{t}");
        }
    }
    // No room for the examples: the card says so rather than showing nothing.
    let t = text(&render(&mut a, 120, 11));
    assert!(t.contains("no room for help"), "{t}");
    for (w, h) in [(20, 5), (1, 1), (0, 0), (3, 40), (200, 2)] {
        render(&mut a, w, h);
    }
}

#[test]
fn status_shows_insert_mode() {
    let mut a = app();
    a.handle_key(KeyEvent::new(KeyCode::Char('i'), KeyModifiers::NONE));
    let buf = render(&mut a, 120, 30);
    let last = line(&buf, 29);
    assert!(last.contains(" INSERT "), "{last}");
    assert!(last.contains("Esc cancel"), "{last}");
}

/// Parent rows all share the moving task's list, so a list ID would tell same-titled parents
/// apart from nothing: only same-named lists carry their ID.
#[test]
fn picker_suffixes_only_same_named_lists() {
    let dir = tempfile::tempdir().unwrap();
    for (list, name, tasks) in [
        (
            "list1",
            "Home",
            &[
                ("p1", "Same parent"),
                ("p2", "Same parent"),
                ("leaf", "Leaf"),
            ][..],
        ),
        ("list2", "Twin", &[][..]),
        ("list3", "Twin", &[][..]),
    ] {
        let d = dir.path().join(list);
        fs::create_dir_all(&d).unwrap();
        fs::write(d.join("displayname"), name).unwrap();
        for (uid, title) in tasks {
            fs::write(
                d.join(format!("{uid}.ics")),
                format!(
                    "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//twydo test//EN\r\nBEGIN:VTODO\r\nUID:{uid}\r\nSUMMARY:{title}\r\nEND:VTODO\r\nEND:VCALENDAR\r\n"
                ),
            )
            .unwrap();
        }
    }
    let mut a = App::new(snapshot_at(dir.path()), now());
    a.view = View::List("list1".into());
    a.focus = Pane::Tasks;
    a.cursor = a
        .visible_rows()
        .iter()
        .position(|r| a.snapshot.tasks[r.task].uid == "leaf")
        .unwrap();
    a.handle_key(KeyEvent::new(KeyCode::Char('m'), KeyModifiers::NONE));
    let t = text(&render(&mut a, 80, 24));
    assert_eq!(t.matches("↳ Same parent").count(), 2, "{t}");
    assert!(!t.contains("(list1)"), "{t}");
    assert!(t.contains("Twin (list2)"), "{t}");
    assert!(t.contains("Twin (list3)"), "{t}");
}

/// With more lists than fit, the picker scrolls so the selected destination stays visible.
#[test]
fn picker_scrolls_to_keep_selection_visible() {
    let dir = tempfile::tempdir().unwrap();
    for i in 0..30 {
        let list = dir.path().join(format!("list-{i:02}"));
        fs::create_dir_all(&list).unwrap();
        fs::write(list.join("displayname"), format!("list-{i:02}")).unwrap();
    }
    let task = dir.path().join("list-00/t.ics");
    fs::write(
        &task,
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:x\r\nBEGIN:VTODO\r\nUID:t1\r\n\
         SUMMARY:Synthetic\r\nDUE;VALUE=DATE:20261104\r\nEND:VTODO\r\nEND:VCALENDAR\r\n",
    )
    .unwrap();
    let mut a = App::new(snapshot_at(dir.path()), now());
    a.handle_key(KeyEvent::new(KeyCode::Char('m'), KeyModifiers::NONE));
    assert_eq!(a.picker.as_ref().unwrap().targets.len(), 29);
    for _ in 0..40 {
        a.handle_key(KeyEvent::new(KeyCode::Char('j'), KeyModifiers::NONE));
    }
    // The picker's first row is the line under its " Move to " title.
    let first_row = |buf: &Buffer| {
        let y = (0..buf.area.height)
            .find(|y| line(buf, *y).contains(" Move to "))
            .unwrap();
        let l = line(buf, y + 1);
        let x = l.find("│▌").map(|i| i + "│".len()).unwrap_or(0);
        l[x..].split('│').next().unwrap().trim().to_string()
    };
    let buf = render(&mut a, 80, 24);
    assert!(
        text(&buf).contains("▌ list-29"),
        "selected list not visible"
    );
    assert_ne!(
        first_row(&buf),
        "▌ list-01",
        "top should have scrolled away"
    );
    for _ in 0..40 {
        a.handle_key(KeyEvent::new(KeyCode::Char('k'), KeyModifiers::NONE));
    }
    assert_eq!(first_row(&render(&mut a, 80, 24)), "▌ list-01");
}

fn todo(uid: &str, summary: &str, extra: &str) -> String {
    format!(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//synthetic//EN\r\nBEGIN:VTODO\r\n\
         UID:{uid}\r\nSUMMARY:{summary}\r\n{extra}END:VTODO\r\nEND:VCALENDAR\r\n"
    )
}

/// A project with two open children (one repeating) and one completed child.
fn project_vdir() -> tempfile::TempDir {
    let parent = todo("p", "Synthetic project", "STATUS:NEEDS-ACTION\r\n");
    let later = todo(
        "c1",
        "Later child",
        "RELATED-TO:p\r\nDUE;VALUE=DATE:20261120\r\nRRULE:FREQ=MONTHLY;BYMONTHDAY=4\r\nSTATUS:NEEDS-ACTION\r\n",
    );
    let sooner = todo(
        "c2",
        "Sooner child",
        "RELATED-TO:p\r\nDUE;VALUE=DATE:20261105\r\nSTATUS:NEEDS-ACTION\r\n",
    );
    let done = todo(
        "c3",
        "Finished child",
        "RELATED-TO:p\r\nSTATUS:COMPLETED\r\nCOMPLETED:20261101T120000Z\r\n",
    );
    vdir_with(&[
        ("p.ics", &parent),
        ("c1.ics", &later),
        ("c2.ics", &sooner),
        ("c3.ics", &done),
    ])
}

fn details_lines(buf: &Buffer) -> Vec<String> {
    let start = (1..buf.area.width)
        .rev()
        .find(|&x| buf[(x, 0)].symbol() == "╭")
        .unwrap();
    (0..buf.area.height)
        .map(|y| {
            (start..buf.area.width)
                .map(|x| buf[(x, y)].symbol())
                .collect::<String>()
        })
        .collect()
}

#[test]
fn details_list_a_projects_open_tasks_and_completed_count() {
    let dir = project_vdir();
    let mut a = App::new(snapshot_at(dir.path()), now());
    select(&mut a, "Synthetic project");
    let lines = details_lines(&render(&mut a, 140, 30));
    let at = |needle: &str| {
        lines
            .iter()
            .position(|l| l.contains(needle))
            .unwrap_or_else(|| panic!("{needle:?} not in details:\n{}", lines.join("\n")))
    };
    let heading = at("Tasks (2 open)");
    let sooner = at("○ Sooner child");
    let later = at("↺ Later child");
    // These legacy items have no position or creation time, so UID breaks the tie.
    assert!(heading < later && later < sooner, "{}", lines.join("\n"));
    assert!(lines[sooner].contains("Tomorrow"), "{}", lines[sooner]);
    assert!(at("+ 1 completed") > sooner);
    assert!(!lines.iter().any(|l| l.contains("Finished child")));
    at("Enter: expand");
}

#[test]
fn details_of_an_expanded_project_offer_collapse() {
    let dir = project_vdir();
    let mut a = App::new(snapshot_at(dir.path()), now());
    let uid = select(&mut a, "Synthetic project");
    a.expansion.expanded.insert(uid);
    let t = details_lines(&render(&mut a, 140, 30)).join("\n");
    assert!(t.contains("Enter: collapse"), "{t}");
}

#[test]
fn details_of_a_leaf_task_have_no_task_list() {
    let mut a = app();
    select(&mut a, "Pay water bill");
    let t = details_lines(&render(&mut a, 140, 30)).join("\n");
    assert!(!t.contains("Tasks ("), "{t}");
    assert!(!t.contains("Enter:"), "{t}");
}

#[test]
fn details_in_a_flat_view_offer_enter_like_tree_views() {
    let parent = todo(
        "p",
        "Synthetic project",
        "DUE;VALUE=DATE:20261104\r\nSTATUS:NEEDS-ACTION\r\n",
    );
    let child = todo(
        "c",
        "Undated child",
        "RELATED-TO:p\r\nSTATUS:NEEDS-ACTION\r\n",
    );
    let dir = vdir_with(&[("p.ics", &parent), ("c.ics", &child)]);
    let mut a = App::new(snapshot_at(dir.path()), now());
    assert_eq!(a.view, View::Today);
    let t = details_lines(&render(&mut a, 140, 30)).join("\n");
    assert!(t.contains("Synthetic project"), "{t}");
    assert!(t.contains("Undated child"), "{t}");
    assert!(t.contains("Enter: expand"), "{t}");
    a.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    let t = details_lines(&render(&mut a, 140, 30)).join("\n");
    assert!(t.contains("Enter: collapse"), "{t}");
}

/// A project due today with child "c" (`child_extra` adds its fields) and, if `undated`, an
/// undated child "u".
fn family_app(child_extra: &str, undated: bool) -> (tempfile::TempDir, App) {
    let parent = todo(
        "p",
        "Synthetic project",
        "DUE;VALUE=DATE:20261104\r\nSTATUS:NEEDS-ACTION\r\n",
    );
    let child = todo(
        "c",
        "Synthetic child",
        &format!("RELATED-TO:p\r\n{child_extra}STATUS:NEEDS-ACTION\r\n"),
    );
    let u = todo(
        "u",
        "Undated child",
        "RELATED-TO:p\r\nSTATUS:NEEDS-ACTION\r\n",
    );
    let mut files = vec![("p.ics", parent.as_str()), ("c.ics", child.as_str())];
    if undated {
        files.push(("u.ics", u.as_str()));
    }
    let dir = vdir_with(&files);
    let a = App::new(snapshot_at(dir.path()), now());
    (dir, a)
}

fn cursor_on(a: &mut App, title: &str) {
    a.cursor = a
        .visible_rows()
        .iter()
        .position(|r| a.snapshot.tasks[r.task].summary == title)
        .unwrap();
}

#[test]
fn enter_explains_a_parent_with_nothing_to_nest() {
    // The only child is due today, so it is a row of its own in Today.
    let (_dir, mut a) = family_app("DUE;VALUE=DATE:20261104\r\n", false);
    cursor_on(&mut a, "Synthetic project");
    let rows = a.visible_rows().len();
    let t = details_lines(&render(&mut a, 140, 30)).join("\n");
    assert!(t.contains("Synthetic child"), "{t}");
    assert!(!t.contains("Enter:"), "{t}");
    a.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert!(a.message.as_deref().is_some_and(|m| m.contains("own rows")));
    assert!(a.expansion.expanded.is_empty());
    assert_eq!(a.visible_rows().len(), rows);
}

#[test]
fn rows_nested_under_their_parent_have_no_parent_hint() {
    let (_dir, mut a) = family_app("DUE;VALUE=DATE:20261104\r\n", true);
    assert_eq!(a.view, View::Today);
    a.expansion.open("p");
    let t = text(&render(&mut a, 140, 30));
    let mut row = |title: &str| {
        let buf = render(&mut a, 140, 30);
        let (_, y) = find_in_tasks(&buf, title);
        line(&buf, y)
    };
    assert!(!row("Undated child").contains('↳'), "{t}");
    assert!(
        row("Synthetic child").contains("↳ Synthetic project"),
        "{t}"
    );
}

#[test]
fn next_days_shows_the_parent_hint_on_a_detached_child() {
    let parent = todo(
        "far",
        "Far parent",
        "DUE;VALUE=DATE:20261130\r\nSTATUS:NEEDS-ACTION\r\n",
    );
    let child = todo(
        "soon",
        "Soon child",
        "RELATED-TO:far\r\nDUE;VALUE=DATE:20261104\r\nSTATUS:NEEDS-ACTION\r\n",
    );
    let dir = vdir_with(&[("far.ics", parent.as_str()), ("soon.ics", child.as_str())]);
    let mut a = App::new(snapshot_at(dir.path()), now());
    a.handle_key(KeyEvent::new(KeyCode::Char('2'), KeyModifiers::NONE));
    assert_eq!(a.view, NEXT_7_DAYS);
    let buf = render(&mut a, 140, 30);
    let (_, y) = find_in_tasks(&buf, "Soon child");
    assert!(line(&buf, y).contains("↳ Far parent"), "{}", text(&buf));
    let rows: Vec<String> = a
        .visible_rows()
        .iter()
        .map(|r| a.snapshot.tasks[r.task].summary.clone())
        .collect();
    assert_eq!(rows, ["Soon child"]);
}

#[test]
fn new_item_row_follows_nested_items_not_detached_children() {
    // In Today the child due today is a row of its own; the undated child is nested.
    let (_dir, mut a) = family_app("DUE;VALUE=DATE:20261104\r\n", true);
    assert_eq!(a.view, View::Today);
    cursor_on(&mut a, "Synthetic project");
    a.handle_key(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE));
    let row = a.new_row.as_ref().expect("the item row opens");
    assert_eq!(row.anchor.as_deref(), Some("u"));
}

/// The daemon can answer a save before the snapshot with the new item arrives: the chain's
/// empty row is still drawn after the last item once it does.
#[test]
fn chain_row_is_drawn_after_an_item_that_arrives_after_the_answer() {
    let checklist = todo("cl", "Synthetic checklist", "STATUS:NEEDS-ACTION\r\n");
    let item = |uid: &str, title: &str, order: u32| {
        todo(
            uid,
            title,
            &format!(
                "RELATED-TO:cl\r\nX-2DOAPP-METADATA:<2Do Meta>{{\"DisplayOrder\":{order}}}</2Do Meta>\r\nSTATUS:NEEDS-ACTION\r\n"
            ),
        )
    };
    let (one, two) = (item("i1", "Item one", 1), item("i2", "Item two", 2));
    let before = vdir_with(&[("cl.ics", &checklist), ("i1.ics", &one), ("i2.ics", &two)]);
    let mut a = App::new(snapshot_at(before.path()), now());
    select(&mut a, "Synthetic checklist");
    a.handle_key(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE));
    for c in "Item three".chars() {
        a.handle_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
    }
    a.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    common::answer_added(&mut a, "added", "i3");
    let three = item("i3", "Item three", 3);
    let after = vdir_with(&[
        ("cl.ics", &checklist),
        ("i1.ics", &one),
        ("i2.ics", &two),
        ("i3.ics", &three),
    ]);
    a.reload(snapshot_at(after.path()));
    let t = text(&render(&mut a, 140, 30));
    let lines: Vec<&str> = t.lines().collect();
    let three = lines.iter().position(|l| l.contains("Item three")).unwrap();
    assert!(lines[three + 1].contains('›'), "{t}");
}

/// Two tasks due today; the first ("Long notes task") has 40 lines of notes.
fn long_notes_app() -> (tempfile::TempDir, App) {
    let notes = (1..=40)
        .map(|i| format!("Note line {i:02}"))
        .collect::<Vec<_>>()
        .join("\\n");
    let long = todo(
        "n",
        "Long notes task",
        &format!("DUE;VALUE=DATE:20261104\r\nDESCRIPTION:{notes}\r\nSTATUS:NEEDS-ACTION\r\n"),
    );
    let other = todo(
        "s",
        "Second task",
        "DUE;VALUE=DATE:20261104\r\nSTATUS:NEEDS-ACTION\r\n",
    );
    let dir = vdir_with(&[("n.ics", &long), ("s.ics", &other)]);
    let mut a = App::new(snapshot_at(dir.path()), now());
    render(&mut a, 140, 20);
    a.focus = Pane::Details;
    (dir, a)
}

fn press(a: &mut App, c: char) {
    a.handle_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
}

fn details_text(a: &mut App) -> String {
    details_lines(&render(a, 140, 20)).join("\n")
}

#[test]
fn jk_in_details_scroll_the_pane_not_the_task_list() {
    let (_dir, mut a) = long_notes_app();
    assert!(details_text(&mut a).contains("Long notes task"));
    for _ in 0..5 {
        press(&mut a, 'j');
    }
    let t = details_text(&mut a);
    assert!(!t.contains("Long notes task"), "{t}");
    assert!(t.contains("Note line 05"), "{t}");
    assert_eq!(a.cursor, 0, "the selected task stays");
    for _ in 0..5 {
        press(&mut a, 'k');
    }
    assert!(details_text(&mut a).contains("Long notes task"));
}

#[test]
fn details_scroll_stops_at_the_last_line() {
    let (_dir, mut a) = long_notes_app();
    press(&mut a, 'G');
    let t = details_text(&mut a);
    assert!(t.contains("Note line 40"), "{t}");
    press(&mut a, 'k');
    let t = details_text(&mut a);
    assert!(
        !t.contains("Note line 40"),
        "one line up from the bottom:\n{t}"
    );
    press(&mut a, 'g');
    press(&mut a, 'g');
    assert!(details_text(&mut a).contains("Long notes task"));
}

#[test]
fn details_page_keys_scroll_by_half_a_page() {
    let (_dir, mut a) = long_notes_app();
    a.handle_key(KeyEvent::new(KeyCode::Char('d'), KeyModifiers::CONTROL));
    let t = details_text(&mut a);
    assert!(!t.contains("Long notes task"), "{t}");
    assert_eq!(a.cursor, 0);
    a.handle_key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
    assert!(details_text(&mut a).contains("Long notes task"));
}

#[test]
fn another_task_opens_details_at_the_top() {
    let (_dir, mut a) = long_notes_app();
    for _ in 0..5 {
        press(&mut a, 'j');
    }
    press(&mut a, 'h');
    press(&mut a, 'j');
    press(&mut a, 'k');
    assert!(details_text(&mut a).contains("Long notes task"));
}

#[test]
fn new_row_draws_under_cursor() {
    let k = |c| KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE);
    let esc = KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE);
    let mut a = app();
    let (first, second) = (row_title(&a, 0), row_title(&a, 1));
    let buf = render(&mut a, 120, 30);
    let ((title_x, y_first), (_, y_second)) =
        (find_in_tasks(&buf, &first), find_in_tasks(&buf, &second));
    let selected_bg = buf[(title_x, y_first)].style().bg;
    a.handle_key(k('o'));
    for c in "Plan the garden".chars() {
        a.handle_key(k(c));
    }
    let buf = render(&mut a, 120, 30);
    let t = text(&buf);
    let (x, y) = find_in_tasks(&buf, "Plan the garden[ ]");
    assert_eq!(y, y_first + 1, "below the cursor row:\n{t}");
    assert_eq!(find_in_tasks(&buf, &first).1, y_first, "{t}");
    assert_eq!(
        find_in_tasks(&buf, &second).1,
        y_second + 1,
        "rows below shift:\n{t}"
    );
    assert_eq!(x, title_x, "the title lines up with the rows' titles:\n{t}");
    // The row is the selection: highlighted, with the marker; the cursor row is not.
    assert_eq!(buf[(x, y)].style().bg, selected_bg, "{t}");
    assert_ne!(buf[(title_x, y_first)].style().bg, selected_bg, "{t}");
    assert!(line(&buf, y).contains('›'), "{t}");
    assert!(!line(&buf, y_first).contains('›'), "{t}");
    assert!(t.contains("Details"), "{t}");

    // `O`: above the cursor row.
    a.handle_key(esc);
    a.handle_key(KeyEvent::new(KeyCode::Char('O'), KeyModifiers::SHIFT));
    a.handle_key(k('z'));
    let buf = render(&mut a, 120, 30);
    let t = text(&buf);
    assert_eq!(find_in_tasks(&buf, "z[ ]").1, y_first, "{t}");
    assert_eq!(find_in_tasks(&buf, &first).1, y_first + 1, "{t}");

    // An empty view: the row is drawn at the top instead of "No tasks".
    a.handle_key(esc);
    a.view = View::Done;
    a.search = Some("nothing matches this".into());
    a.handle_key(k('o'));
    let buf = render(&mut a, 120, 30);
    find_in_tasks(&buf, "[ ]");
    let t = text(&buf);
    assert!(!t.contains("No tasks"), "{t}");
}

#[test]
fn all_shows_future_and_done_sections_while_today_stays_focused() {
    let mut a = app();
    a.view = View::All;
    let future = a
        .snapshot
        .tasks
        .iter_mut()
        .find(|t| t.summary == "Water plants")
        .unwrap();
    future.start = None;
    future.status = twydo_core::model::Status::Open;
    future.completed = None;
    future.due = Some(twydo_core::ical::value::IcalDateTime::Date(
        chrono::NaiveDate::from_ymd_opt(2027, 6, 1).unwrap(),
    ));
    let buf = render(&mut a, 120, 60);
    let (_, future_y) = find_in_tasks(&buf, "FUTURE");
    let (_, done_y) = find_in_tasks(&buf, "DONE");
    let (_, stamps_y) = find_in_tasks(&buf, "Buy stamps");
    assert!(done_y > future_y && stamps_y > done_y);
    a.view = View::Today;
    let buf = render(&mut a, 120, 60);
    let t = text(&buf);
    assert!(!t.contains("Buy stamps"));
    assert!(!t.contains("FUTURE"));
}

#[test]
fn completed_children_stay_beneath_their_open_parent_in_all_and_lists() {
    let base = app().snapshot;
    let mut tasks = base.tasks.clone();
    let p = tasks
        .iter_mut()
        .find(|t| t.summary == "Prepare tax return")
        .unwrap();
    p.summary = "Parent".into();
    let uid = p.uid.clone();
    let mut children = tasks
        .iter_mut()
        .filter(|t| t.parent.as_deref() == Some(&uid));
    let done = children.next().unwrap();
    done.summary = "Done child".into();
    done.status = twydo_core::model::Status::Completed;
    done.completed = Some(twydo_core::ical::value::IcalDateTime::Utc(now().to_utc()));
    let snapshot = Snapshot::new(
        twydo_core::vdir::LoadReport {
            tasks,
            collections: base.collections.clone(),
            ..Default::default()
        },
        base.config.clone(),
    );
    for view in [View::All, View::List("bills".into())] {
        let mut a = App::new(snapshot.clone(), now());
        a.view = view;
        let buf = render(&mut a, 180, 60);
        assert!(!text(&buf).contains("↳ Parent"));
        let collapsed = find_in_tasks(&buf, "Parent").1;
        a.expansion.open(&uid);
        let buf = render(&mut a, 180, 60);
        let (_, parent) = find_in_tasks(&buf, "Parent");
        let (_, y) = find_in_tasks(&buf, "Done child");
        assert_eq!(parent, collapsed);
        assert!((parent + 1..=parent + 2).contains(&y));
        assert!(line(&buf, y).contains('✓'), "{}", line(&buf, y));
    }
}

#[test]
fn syncing_replaces_last_sync_age_and_preserves_diagnostics() {
    use std::time::{Duration, Instant};
    let mut a = app();
    let mut s = summary(Default::default(), 2, vec![conflict_on("nope")]);
    s.sync.as_mut().unwrap().auto = false;
    s.sync.as_mut().unwrap().last_error = Some("connection refused".into());
    a.set_sync(Some(s));
    let t = Instant::now();
    a.sync_activity.observe(true, t);
    a.message = Some("saved".into());
    let first = status_line(&render(&mut a, 220, 20));
    assert!(first.contains("⠋ Syncing…"), "{first}");
    assert!(first.contains("sync off"));
    assert!(first.contains("connection refused"));
    assert!(first.contains("2 pending · 1 conflict"));
    a.sync_activity
        .observe(true, t + Duration::from_millis(250));
    let second = status_line(&render(&mut a, 220, 20));
    assert!(second.contains("⠙ Syncing…"), "{second}");

    a.sync_activity.observe(false, t + Duration::from_secs(1));
    let failed = status_line(&render(&mut a, 220, 20));
    assert!(!failed.contains("Syncing") && !failed.contains("Sync complete"));
    a.set_sync(Some(summary(
        twydo_core::sync::status::SyncStatus {
            last_success: Some(utc(15, 0)),
            ..Default::default()
        },
        0,
        vec![],
    )));
    a.sync_activity.observe(true, t + Duration::from_secs(2));
    let running = status_line(&render(&mut a, 140, 20));
    assert!(running.contains("Syncing…"), "{running}");
    assert!(!running.contains("synced"), "{running}");
    assert!(!running.contains("Sync complete"), "{running}");
    a.sync_activity.observe(false, t + Duration::from_secs(3));
    let finished = status_line(&render(&mut a, 140, 20));
    assert!(finished.contains("synced just now"), "{finished}");
    assert!(
        !finished.contains("Syncing") && !finished.contains("Sync complete"),
        "{finished}"
    );
    a.tick(now() + chrono::Duration::minutes(1));
    assert!(status_line(&render(&mut a, 140, 20)).contains("synced 1m ago"));
    assert_eq!(a.message.as_deref(), Some("saved"));
}

/// The Tasks-pane part of the line that shows `title`.
fn row_text(buf: &Buffer, title: &str) -> String {
    let (_, y) = find_in_tasks(buf, title);
    let start = (1..buf.area.width)
        .find(|&x| buf[(x, 0)].symbol() == "╭")
        .unwrap();
    let end = (start + 1..buf.area.width)
        .find(|&x| buf[(x, 0)].symbol() == "╭")
        .unwrap_or(buf.area.width);
    (start..end).map(|x| buf[(x, y)].symbol()).collect()
}

/// A monthly checklist due today with one item.
fn repeating_checklist_vdir() -> tempfile::TempDir {
    let parent = todo(
        "rc",
        "Monthly checks",
        "DUE;VALUE=DATE:20261104\r\n\
         RRULE:FREQ=MONTHLY;BYMONTHDAY=4\r\nSTATUS:NEEDS-ACTION\r\n",
    );
    let item = todo(
        "rc1",
        "Check smoke alarm",
        "RELATED-TO:rc\r\nSTATUS:NEEDS-ACTION\r\n",
    );
    vdir_with(&[("rc.ics", &parent), ("rc1.ics", &item)])
}

#[test]
fn repeating_parent_shows_repeat_and_mark() {
    let dir = repeating_checklist_vdir();
    let mut a = App::new(snapshot_at(dir.path()), now());
    a.view = View::All;
    let row = row_text(&render(&mut a, 160, 40), "Monthly checks");
    for want in ["↺", "[0/1]", "monthly"] {
        assert!(row.contains(want), "{want:?} not in {row}");
    }
}

#[test]
fn plain_task_with_items_shows_as_project() {
    let dir = vdir_with(&[
        (
            "t.ics",
            &todo("t", "Plain parent", "STATUS:NEEDS-ACTION\r\n"),
        ),
        (
            "t1.ics",
            &todo("t1", "Its item", "RELATED-TO:t\r\nSTATUS:NEEDS-ACTION\r\n"),
        ),
    ]);
    let mut a = App::new(snapshot_at(dir.path()), now());
    a.view = View::All;
    let row = row_text(&render(&mut a, 160, 40), "Plain parent");
    assert!(row.contains("○"), "{row}");
    assert!(row.contains("[0/1]"), "{row}");
}

#[test]
fn finished_parent_keeps_status_and_mark() {
    let dir = project_vdir();
    let mut snap = snapshot_at(dir.path());
    for task in &mut snap.tasks {
        task.status = twydo_core::model::Status::Completed;
        task.completed = Some(twydo_core::ical::value::IcalDateTime::Utc(now().to_utc()));
    }
    let mut a = App::new(snap, now());
    a.view = View::All;
    a.expansion.expanded.insert("p".into());
    let buf = render(&mut a, 160, 40);
    let parent = row_text(&buf, "Synthetic project");
    assert!(parent.contains("✓"), "{parent}");
    assert!(parent.contains("[3/3]"), "{parent}");
    let child = row_text(&buf, "Finished child");
    assert!(child.contains('✓'), "{child}");
    assert!(!child.contains('▤') && !child.contains('≡'), "{child}");
}

#[test]
fn no_type_column_without_parents() {
    let dir = vdir_with(&[
        ("a.ics", &todo("a", "Plain one", "STATUS:NEEDS-ACTION\r\n")),
        ("b.ics", &todo("b", "Plain two", "STATUS:NEEDS-ACTION\r\n")),
    ]);
    let mut a = App::new(snapshot_at(dir.path()), now());
    a.view = View::All;
    let buf = render(&mut a, 160, 40);
    assert!(row_text(&buf, "Plain one").contains("○ Plain one"));
    assert!(row_text(&buf, "Plain two").contains("○ Plain two"));
}

#[test]
fn titles_line_up_with_and_without_marks() {
    let mut a = app();
    a.view = View::All;
    let buf = render(&mut a, 160, 40);
    let (parent_x, _) = find_in_tasks(&buf, "Prepare tax return");
    let (plain_x, _) = find_in_tasks(&buf, "Renew library books");
    assert_eq!(parent_x, plain_x, "{}", text(&buf));
}

#[test]
fn new_row_title_lines_up_with_type_column() {
    let mut a = app();
    a.view = View::All;
    render(&mut a, 160, 40);
    cursor_on(&mut a, "Renew library books");
    press(&mut a, 'o');
    for c in "New".chars() {
        press(&mut a, c);
    }
    let buf = render(&mut a, 160, 40);
    let (new_x, _) = find_in_tasks(&buf, "New[ ]");
    let (plain_x, _) = find_in_tasks(&buf, "Renew library books");
    assert_eq!(new_x, plain_x, "{}", text(&buf));
}

#[test]
fn narrow_pane_drops_hint_before_count() {
    let dir = repeating_checklist_vdir();
    for w in [120, 80, 60, 40] {
        let mut a = App::new(snapshot_at(dir.path()), now());
        a.view = View::All;
        let buf = render(&mut a, w, 30);
        let t = text(&buf);
        if !t.contains("Monthly") {
            continue;
        }
        let row = row_text(&buf, "Monthly");
        if row.contains("monthly") {
            assert!(row.contains("[0/1]"), "width {w}: {row}");
        }
    }
}

#[test]
fn a_list_being_moved_carries_a_marker_and_the_status_shows_the_keys() {
    let mut a = app();
    a.focus = Pane::Sidebar;
    a.sidebar_cursor = a
        .sidebar_items()
        .iter()
        .position(|v| *v == View::List("personal".into()))
        .unwrap();
    a.handle_key(KeyEvent::new(KeyCode::Char('m'), KeyModifiers::NONE));
    assert!(a.list_move.is_some());
    let buf = render(&mut a, 120, 30);
    let marked: Vec<String> = sidebar_lines(&buf)
        .into_iter()
        .filter(|l| l.contains('↕'))
        .collect();
    assert_eq!(marked.len(), 1, "{}", text(&buf));
    assert!(marked[0].contains("Personal"), "{marked:?}");
    assert!(
        status_line(&buf).contains("move list: j/k move · Enter save · Esc cancel"),
        "{}",
        status_line(&buf)
    );
    a.handle_key(KeyEvent::new(KeyCode::Char('k'), KeyModifiers::NONE));
    a.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    let buf = render(&mut a, 120, 30);
    assert!(
        status_line(&buf).contains("saving list order…"),
        "{}",
        status_line(&buf)
    );
}

// ---- The cursor in text fields (#203) ----

#[test]
fn card_draws_cursor_mid_field() {
    let mut a = app();
    a.handle_key(KeyEvent::new(KeyCode::Char('i'), KeyModifiers::NONE));
    a.handle_key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
    for c in "abcd".chars() {
        a.handle_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
    }
    a.handle_key(KeyEvent::new(KeyCode::Left, KeyModifiers::NONE));
    a.handle_key(KeyEvent::new(KeyCode::Left, KeyModifiers::NONE));
    let t = marked_text(&render(&mut a, 120, 30));
    assert!(t.contains("ab[c]d"), "{t}");
}

#[test]
fn new_row_draws_cursor_mid_title() {
    let mut a = app();
    a.handle_key(KeyEvent::new(KeyCode::Char('o'), KeyModifiers::NONE));
    for c in "abcd".chars() {
        a.handle_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
    }
    a.handle_key(KeyEvent::new(KeyCode::Left, KeyModifiers::NONE));
    a.handle_key(KeyEvent::new(KeyCode::Left, KeyModifiers::NONE));
    let buf = render(&mut a, 120, 30);
    find_in_tasks(&buf, "ab[c]d");
}

#[test]
fn search_prompt_draws_cursor_mid_query() {
    let mut a = app();
    a.handle_key(KeyEvent::new(KeyCode::Char('/'), KeyModifiers::NONE));
    for c in "abcd".chars() {
        a.handle_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
    }
    a.handle_key(KeyEvent::new(KeyCode::Left, KeyModifiers::NONE));
    a.handle_key(KeyEvent::new(KeyCode::Left, KeyModifiers::NONE));
    let s = marked_status(&render(&mut a, 120, 30));
    assert!(s.contains("/ab[c]d"), "{s}");
}

#[test]
fn long_prompt_keeps_cursor_visible() {
    let mut a = app();
    a.handle_key(KeyEvent::new(KeyCode::Char('/'), KeyModifiers::NONE));
    for _ in 0..60 {
        a.handle_key(KeyEvent::new(KeyCode::Char('q'), KeyModifiers::NONE));
    }
    a.handle_key(KeyEvent::new(KeyCode::Home, KeyModifiers::NONE));
    let s = marked_status(&render(&mut a, 40, 20));
    assert!(s.contains("/[q]q"), "{s}");
}

#[test]
fn new_row_cursor_steps_over_a_combining_mark_as_one() {
    let mut a = app();
    a.handle_key(KeyEvent::new(KeyCode::Char('o'), KeyModifiers::NONE));
    a.paste("ae\u{301}x");
    a.handle_key(KeyEvent::new(KeyCode::Home, KeyModifiers::NONE));
    let buf = render(&mut a, 120, 30);
    let (x0, _) = find_in_tasks(&buf, "[a]e\u{301}x");
    // `é` is `e` and a combining mark: the cursor covers it whole, then steps past it.
    for expected in ["a[e\u{301}]x", "ae\u{301}[x]"] {
        a.handle_key(KeyEvent::new(KeyCode::Right, KeyModifiers::NONE));
        let buf = render(&mut a, 120, 30);
        assert_eq!(find_in_tasks(&buf, expected).0, x0);
    }
}

#[test]
fn narrow_list_card_rows_stay_one_line() {
    let mut a = app();
    a.list_form = Some(tdo::listform::ListForm::new(0));
    a.mode = Mode::Insert;
    a.handle_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE));
    a.handle_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE));
    let t = text(&render(&mut a, 10, 4));
    // Save is focused: the card scrolls to it, which needs one row per field.
    assert!(t.contains("› Sa"), "{t}");
}

#[test]
fn picker_and_list_card_draw_cursor() {
    let mut a = app();
    a.handle_key(KeyEvent::new(KeyCode::Char('m'), KeyModifiers::NONE));
    for c in "ab".chars() {
        a.handle_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
    }
    a.handle_key(KeyEvent::new(KeyCode::Left, KeyModifiers::NONE));
    let t = marked_text(&render(&mut a, 120, 30));
    assert!(t.contains("Filter: a[b]"), "{t}");

    let mut a = app();
    a.list_form = Some(tdo::listform::ListForm::new(0));
    a.mode = Mode::Insert;
    for c in "Name".chars() {
        a.handle_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
    }
    a.handle_key(KeyEvent::new(KeyCode::Left, KeyModifiers::NONE));
    a.handle_key(KeyEvent::new(KeyCode::Left, KeyModifiers::NONE));
    let t = marked_text(&render(&mut a, 120, 30));
    assert!(t.contains("Na[m]e"), "{t}");
}

#[test]
fn prompt_stays_visible_beside_long_warnings() {
    let mut a = app();
    for i in 0..3 {
        a.snapshot.errors.push((
            PathBuf::from(format!("bills/broken-{i}.ics")),
            "synthetic parse error".into(),
        ));
    }
    a.handle_key(KeyEvent::new(KeyCode::Char('/'), KeyModifiers::NONE));
    for c in "garden".chars() {
        a.handle_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
    }
    let s = marked_status(&render(&mut a, 30, 20));
    assert!(s.contains("/garden[ ]"), "{s}");
    assert!(s.contains('!'), "the unreadable warning keeps a mark: {s}");
}

#[test]
fn picker_filter_stays_visible_on_a_short_screen() {
    let mut a = app();
    a.handle_key(KeyEvent::new(KeyCode::Char('m'), KeyModifiers::NONE));
    a.handle_key(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE));
    let t = marked_text(&render(&mut a, 120, 4));
    assert!(t.contains("Filter: a[ ]"), "{t}");
}

#[test]
fn picker_filter_uses_the_full_inner_width() {
    let mut a = app();
    a.handle_key(KeyEvent::new(KeyCode::Char('m'), KeyModifiers::NONE));
    for _ in 0..200 {
        a.handle_key(KeyEvent::new(KeyCode::Char('q'), KeyModifiers::NONE));
    }
    let buf = render(&mut a, 120, 30);
    let l = (0..buf.area.height)
        .map(|y| marked(&buf, 0..buf.area.width, y))
        .find(|l| l.contains("Filter: "))
        .expect("filter row");
    // The cursor sits right against the border: no cells are left unused.
    assert!(l.contains("[ ]│"), "{l}");
}

#[test]
fn list_card_keeps_the_focused_color_in_view() {
    let mut a = app();
    let mut form = tdo::listform::ListForm::new(0);
    form.name = "n".repeat(400);
    a.list_form = Some(form);
    a.mode = Mode::Insert;
    a.handle_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE));
    let t = marked_text(&render(&mut a, 40, 20));
    assert!(
        t.lines()
            .any(|l| l.contains("Color: ") && l.contains("[ ]")),
        "{t}"
    );
}

/// An app with `form` open, its Color field focused.
fn color_card(mut form: tdo::listform::ListForm) -> App {
    let mut a = app();
    form.set_focus(tdo::listform::ListField::Color);
    a.list_form = Some(form);
    a.mode = Mode::Insert;
    a
}

/// The row of the card holding `label`, and the first column after it.
fn card_row(buf: &Buffer, label: &str) -> (u16, u16) {
    let cells = label.chars().count() as u16;
    (0..buf.area.height)
        .find_map(|y| {
            (0..buf.area.width.saturating_sub(cells))
                .find(|&x| {
                    label
                        .chars()
                        .enumerate()
                        .all(|(i, c)| buf[(x + i as u16, y)].symbol() == c.to_string())
                })
                .map(|x| (x + cells, y))
        })
        .unwrap_or_else(|| panic!("no {label}: {}", text(buf)))
}

/// The two swatch cells after `label`: their symbols and colour.
fn swatch_at(buf: &Buffer, label: &str) -> (String, Color) {
    let (x, y) = card_row(buf, label);
    assert_eq!(buf[(x, y)].fg, buf[(x + 1, y)].fg);
    let symbols = format!("{}{}", buf[(x, y)].symbol(), buf[(x + 1, y)].symbol());
    (symbols, buf[(x, y)].fg)
}

fn preset_rgb(i: usize) -> Color {
    let (r, g, b) = twydo_core::vdir::parse_color(tdo::listform::PALETTE[i]).unwrap();
    Color::Rgb(r, g, b)
}

#[test]
fn list_card_swatch_follows_the_typed_color() {
    let mut a = color_card(tdo::listform::ListForm::new(0));
    let buf = render(&mut a, 120, 30);
    assert_eq!(swatch_at(&buf, "Color: "), ("██".into(), preset_rgb(0)));
    // An unfinished value shows no colour, so the last one never looks current.
    a.handle_key(KeyEvent::new(KeyCode::Backspace, KeyModifiers::NONE));
    let buf = render(&mut a, 120, 30);
    let (symbols, color) = swatch_at(&buf, "Color: ");
    assert_eq!(symbols, "░░");
    assert!(!matches!(color, Color::Rgb(..)));
    a.handle_key(KeyEvent::new(KeyCode::Char('3'), KeyModifiers::NONE));
    let buf = render(&mut a, 120, 30);
    assert_eq!(
        swatch_at(&buf, "Color: "),
        ("██".into(), Color::Rgb(0x32, 0x89, 0xD3))
    );
    // It stays when the focus moves on.
    a.handle_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE));
    let buf = render(&mut a, 120, 30);
    assert_eq!(
        swatch_at(&buf, "Color: "),
        ("██".into(), Color::Rgb(0x32, 0x89, 0xD3))
    );
}

#[test]
fn list_without_a_color_has_the_grey_of_its_sidebar_bar() {
    let form = tdo::listform::ListForm::edit(twydo_core::lists::ListState {
        id: "synthetic".into(),
        name: "Synthetic".into(),
        color: None,
        archived: false,
        order: None,
    });
    let buf = render(&mut color_card(form), 120, 30);
    assert_eq!(swatch_at(&buf, "Color: "), ("██".into(), Color::DarkGray));
}

#[test]
fn list_card_shows_every_preset_and_marks_the_current_one() {
    let mut a = color_card(tdo::listform::ListForm::new(0));
    for current in [0, 1] {
        let buf = render(&mut a, 120, 30);
        let (x, y) = card_row(&buf, "Color: ");
        for i in 0..tdo::listform::PALETTE.len() {
            // The first preset is right under the swatch, its bracket before it.
            let at = x - 1 + 4 * i as u16;
            let cells: String = (at..at + 4).map(|x| buf[(x, y + 1)].symbol()).collect();
            let expected = if i == current { "[██]" } else { " ██ " };
            assert_eq!(cells, expected, "preset {i}");
            assert_eq!(buf[(at + 1, y + 1)].fg, preset_rgb(i));
        }
        a.handle_key(KeyEvent::new(KeyCode::Right, KeyModifiers::NONE));
    }
    // A colour of one's own is no preset.
    let mut form = tdo::listform::ListForm::new(0);
    form.color = "#123456".into();
    let buf = render(&mut color_card(form), 120, 30);
    let (_, y) = card_row(&buf, "Color: ");
    assert!(!line(&buf, y + 1).contains("[██]"), "{}", text(&buf));
}

#[test]
fn narrow_list_card_drops_the_presets_then_the_swatch() {
    let mut a = color_card(tdo::listform::ListForm::new(0));
    let t = marked_text(&render(&mut a, 40, 20));
    assert!(t.contains("Color: ██ #3289D2[ ]"), "{t}");
    assert_eq!(t.matches("██").count(), 1, "{t}");
    let t = marked_text(&render(&mut a, 22, 20));
    assert!(t.contains("#3289D2[ ]"), "{t}");
    assert!(!t.contains("██"), "{t}");
}

#[test]
fn short_list_card_shows_the_presets_with_the_focused_color() {
    let mut a = color_card(tdo::listform::ListForm::new(0));
    let t = text(&render(&mut a, 80, 4));
    assert!(t.contains("Color: "), "{t}");
    assert!(t.contains("[██]"), "{t}");
    // The preset row counts when the card scrolls to a field below it.
    a.handle_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE));
    let t = text(&render(&mut a, 80, 4));
    assert!(t.contains("› Save"), "{t}");
}

#[test]
fn pending_list_save_shows_the_requested_and_server_colors() {
    let mut form = tdo::listform::ListForm::new(0);
    form.operation = Some("op-1".into());
    form.focus = tdo::listform::ListField::Reconcile;
    form.requested_color = Some("#A32124".into());
    form.server_values = Some((None, Some("#379417FF".into()), None));
    let mut a = app();
    a.list_form = Some(form);
    a.mode = Mode::Insert;
    let buf = render(&mut a, 120, 30);
    assert_eq!(
        swatch_at(&buf, "Requested color: "),
        ("██".into(), Color::Rgb(0xA3, 0x21, 0x24))
    );
    assert_eq!(
        swatch_at(&buf, "Server color: "),
        ("██".into(), Color::Rgb(0x37, 0x94, 0x17))
    );
    a.list_form.as_mut().unwrap().server_values = Some((None, None, None));
    let buf = render(&mut a, 120, 30);
    assert_eq!(
        swatch_at(&buf, "Server color: "),
        ("██".into(), Color::DarkGray)
    );
    assert!(text(&buf).contains("(none)"));
}

#[test]
fn narrow_short_pending_save_keeps_the_server_color_in_view() {
    let mut form = tdo::listform::ListForm::new(0);
    form.operation = Some("op-1".into());
    form.focus = tdo::listform::ListField::Reconcile;
    form.requested_color = Some("#A32124".into());
    form.server_values = Some((Some("Test".into()), Some("#379417FF".into()), None));
    let mut a = app();
    a.list_form = Some(form);
    a.mode = Mode::Insert;
    let t = text(&render(&mut a, 29, 8));
    assert!(t.contains("Requested color: #A32124"), "{t}");
    assert!(t.contains("Server color: #379417FF"), "{t}");
}

#[test]
fn short_list_card_shows_why_a_save_failed() {
    let mut a = app();
    a.list_form = Some(tdo::listform::ListForm::new(0));
    a.mode = Mode::Insert;
    a.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    let t = text(&render(&mut a, 80, 9));
    assert!(t.contains("Name must not be empty"), "{t}");
}

#[test]
fn short_picker_shows_the_selected_list_and_the_filter() {
    let mut a = app();
    a.handle_key(KeyEvent::new(KeyCode::Char('m'), KeyModifiers::NONE));
    let p = a.picker.as_ref().unwrap();
    let first = p.visible_targets(&a.snapshot)[0].label(&a.snapshot);
    let t = text(&render(&mut a, 120, 4));
    assert!(t.contains(&first), "inactive: {t}");
    assert!(t.contains("Filter: "), "inactive: {t}");
    let c = first.chars().next().unwrap().to_ascii_lowercase();
    a.handle_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
    let p = a.picker.as_ref().unwrap();
    let selected = p.visible_targets(&a.snapshot)[0].label(&a.snapshot);
    let t = marked_text(&render(&mut a, 120, 4));
    assert!(t.contains(&selected), "filtering: {t}");
    assert!(t.contains(&format!("Filter: {c}[ ]")), "filtering: {t}");
}

#[test]
fn status_keeps_a_warning_that_fits_beside_a_short_prompt() {
    let mut a = app();
    a.snapshot.errors.push((
        PathBuf::from("bills/broken.ics"),
        "synthetic parse error".into(),
    ));
    a.handle_key(KeyEvent::new(KeyCode::Char(':'), KeyModifiers::NONE));
    a.handle_key(KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE));
    let s = marked_status(&render(&mut a, 40, 20));
    assert!(s.contains("! 1 file unreadable"), "{s}");
    assert!(s.contains(":x[ ]"), "{s}");
}

#[test]
fn short_list_card_keeps_the_focused_row_in_view() {
    let mut a = app();
    let mut form = tdo::listform::ListForm::new(0);
    form.id = "x".repeat(300);
    form.name = "❤\u{fe0f}".repeat(100);
    a.list_form = Some(form);
    a.mode = Mode::Insert;
    a.handle_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE));
    let t = marked_text(&render(&mut a, 60, 4));
    assert!(
        t.lines()
            .any(|l| l.contains("Color: ") && l.contains("[ ]")),
        "{t}"
    );
}

#[test]
fn three_row_picker_shows_the_selected_list_until_filtering() {
    let mut a = app();
    a.handle_key(KeyEvent::new(KeyCode::Char('m'), KeyModifiers::NONE));
    let p = a.picker.as_ref().unwrap();
    let first = p.visible_targets(&a.snapshot)[0].label(&a.snapshot);
    let t = text(&render(&mut a, 120, 3));
    assert!(t.contains(&first), "inactive: {t}");
    a.handle_key(KeyEvent::new(KeyCode::Char('/'), KeyModifiers::NONE));
    a.handle_key(KeyEvent::new(KeyCode::Char('q'), KeyModifiers::NONE));
    let t = marked_text(&render(&mut a, 120, 3));
    assert!(t.contains("Filter: q[ ]"), "filtering: {t}");
}

#[test]
fn narrow_short_list_card_keeps_the_focused_action_in_view() {
    let mut a = app();
    let mut form = tdo::listform::ListForm::edit(twydo_core::lists::ListState {
        id: "synthetic".into(),
        name: "Synthetic".into(),
        color: None,
        archived: false,
        order: None,
    });
    form.set_focus(tdo::listform::ListField::Delete);
    a.list_form = Some(form);
    a.mode = Mode::Insert;
    let t = text(&render(&mut a, 24, 6));
    assert!(t.contains("› Preview"), "{t}");
}

#[test]
fn the_due_question_keeps_its_keys_on_a_narrow_card() {
    let mut a = app();
    a.handle_key(KeyEvent::new(KeyCode::Char('i'), KeyModifiers::NONE));
    let op = twydo_core::edit::Op::Delete { uid: "u".into() };
    a.form.as_mut().unwrap().due_question = Some((op.clone(), op));
    let t = text(&render(&mut a, 120, 30));
    assert!(
        t.contains("Enter only this one · f this and future · Esc back"),
        "{t}"
    );
    assert!(!t.contains("Ctrl-s save"), "{t}");
    // The overlay at a card width of 40, the narrowest the card is drawn in place.
    let t = text(&render(&mut a, 42, 30));
    let footer = t.lines().find(|l| l.contains('╰')).expect(&t);
    for key in ["Enter", " f ", "Esc"] {
        assert!(footer.contains(key), "{key}: {footer}");
    }
    // Narrower still, the keys alone.
    let t = text(&render(&mut a, 30, 30));
    let footer = t.lines().find(|l| l.contains('╰')).expect(&t);
    assert!(footer.contains("Enter · f · Esc"), "{footer}");
}

#[test]
fn details_show_the_series_date_of_a_moved_occurrence() {
    let dir = vdir_with(&[(
        "t.ics",
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VTODO\r\nUID:t\r\nSUMMARY:Invoice\r\n\
         DUE;VALUE=DATE:20261228\r\nRRULE:FREQ=MONTHLY;BYMONTHDAY=-1\r\n\
         X-TWYDO-SERIES-DUE;VALUE=DATE;X-TWYDO-FOR=20261228:20261231\r\n\
         END:VTODO\r\nEND:VCALENDAR\r\n",
    )]);
    let report =
        twydo_core::vdir::load_as(dir.path(), twydo_core::config::StorageFormat::New, NY).unwrap();
    let mut cfg = Config::with_vdir(dir.path().to_path_buf());
    cfg.timezone = Some("America/New_York".into());
    cfg.storage.format = twydo_core::config::StorageFormat::New;
    let mut a = App::new(Snapshot::new(report, cfg), now());
    a.handle_key(KeyEvent::new(KeyCode::Char('3'), KeyModifiers::NONE));
    let t = text(&render(&mut a, 140, 30));
    assert!(t.contains("(series: 31 Dec)"), "{t}");
}

/// A conflict `id` whose two versions hold these fields, as `(name, value)` of kind "this time".
fn conflict_with_fields(
    id: &str,
    local: &[(&str, &str)],
    remote: &[(&str, &str)],
) -> twydo_core::conflicts::Conflict {
    let version = |fields: &[(&str, &str)]| {
        let lines: String = fields
            .iter()
            .map(|(n, v)| format!("X-TWYDO-FIELD;X-NAME={n};X-PER=OCCURRENCE:{v}\r\n"))
            .collect();
        format!(
            "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VTODO\r\nUID:{id}\r\n\
             SUMMARY:Synthetic {id}\r\n{lines}END:VTODO\r\nEND:VCALENDAR\r\n"
        )
    };
    let mut c = conflict_on(id);
    c.id = id.to_string();
    c.local = Some(version(local));
    c.remote = Some(version(remote));
    c
}

fn chooser(conflicts: Vec<twydo_core::conflicts::Conflict>, w: u16, h: u16) -> (App, String) {
    let mut a = app();
    a.set_sync(Some(summary(Default::default(), 0, conflicts)));
    a.show_conflicts = true;
    let t = text(&render(&mut a, w, h));
    (a, t)
}

#[test]
fn versions_that_differ_only_in_an_amount_show_both_amounts() {
    let c = |id| conflict_with_fields(id, &[("Amount", "198.20 PLN")], &[("Amount", "214.50 PLN")]);
    let (_, t) = chooser(vec![c("c1"), c("c2")], 120, 30);
    assert_eq!(
        t.matches("Amount: local 198.20 PLN · remote 214.50 PLN")
            .count(),
        1,
        "{t}"
    );
    assert_eq!(t.matches("1 field differs").count(), 1, "{t}");
}

#[test]
fn a_long_common_start_does_not_hide_the_difference() {
    let start = "Invoice for the synthetic water supply of the whole house, ".repeat(3);
    let local = format!("{start}198.20 PLN");
    let remote = format!("{start}214.50 PLN");
    let (_, t) = chooser(
        vec![conflict_with_fields(
            "c1",
            &[("Amount", &local)],
            &[("Amount", &remote)],
        )],
        80,
        24,
    );
    assert!(t.contains("local …198.20 PLN · remote …214.50 PLN"), "{t}");
}

#[test]
fn wide_characters_and_control_characters_stay_within_their_side() {
    let start = "家計".repeat(40);
    let local = format!("{start}一");
    let remote = format!("{start}二");
    let (_, t) = chooser(
        vec![conflict_with_fields(
            "c1",
            &[("Note", &local), ("Tab", "a\tb")],
            &[("Note", &remote), ("Tab", "c\td")],
        )],
        80,
        24,
    );
    let packed = t.replace(' ', "");
    assert!(packed.contains("一·remote…"), "{t}");
    assert!(packed.contains('二'), "{t}");
    assert!(t.contains("Tab: local a b · remote c d"), "{t}");
}

#[test]
fn the_chooser_keeps_the_selected_conflict_in_sight() {
    let names: Vec<String> = (1..=20).map(|i| format!("Field{i:02}")).collect();
    let side = |v| names.iter().map(|n| (n.as_str(), v)).collect::<Vec<_>>();
    let conflicts: Vec<_> = ["c1", "c2", "c3"]
        .iter()
        .map(|id| conflict_with_fields(id, &side("1"), &side("2")))
        .collect();
    let mut a = app();
    a.set_sync(Some(summary(Default::default(), 0, conflicts)));
    a.show_conflicts = true;
    for (i, id) in ["c1", "c2", "c3"].iter().enumerate() {
        a.conflict_cursor = i;
        let t = text(&render(&mut a, 100, 24));
        assert!(t.contains("Field01: local 1 · remote 2"), "{t}");
        assert!(t.contains("Field17:"), "{t}");
        assert!(!t.contains("Field18:"), "{t}");
        assert!(
            t.contains(&format!("+ 3 more: tdo conflicts show {id}")),
            "{t}"
        );
        assert!(t.contains("Esc close"), "{t}");
    }
}

/// [`conflict_with_fields`] with every remote field of kind "every time".
fn conflict_of_kinds(local: &str, remote: &str) -> twydo_core::conflicts::Conflict {
    let mut c = conflict_with_fields("c1", &[("Amount", local)], &[("Amount", remote)]);
    c.remote = c
        .remote
        .map(|text| text.replace("X-PER=OCCURRENCE", "X-PER=SERIES"));
    c
}

#[test]
fn the_kind_stays_after_a_cut_value() {
    let start = "Invoice for the synthetic water supply of the whole house, ".repeat(3);
    let local = format!("{start}198.20 PLN");
    let remote = format!("{start}214.50 PLN");
    let (_, t) = chooser(vec![conflict_of_kinds(&local, &remote)], 90, 24);
    assert!(
        t.contains("local …198.20 PLN (this time) · remote …214.50 PLN (every time)"),
        "{t}"
    );
    let (_, t) = chooser(vec![conflict_of_kinds(&local, &local)], 80, 24);
    assert!(
        t.contains("local Invoice for… (this time) · remote Invoice f… (every time)"),
        "{t}"
    );
}

/// A name of 30 characters.
const LONG_NAME: &str = "Synthetic reference of a meter";

#[test]
fn a_narrow_chooser_puts_each_side_on_its_own_line() {
    let start = "Invoice for the synthetic water supply, ";
    let local = format!("{start}198.20 PLN");
    let remote = format!("{start}214.50 PLN");
    let (_, t) = chooser(
        vec![conflict_with_fields(
            "c1",
            &[(LONG_NAME, &local)],
            &[(LONG_NAME, &remote)],
        )],
        40,
        24,
    );
    let lines: Vec<&str> = t.lines().collect();
    let name = lines
        .iter()
        .position(|l| l.contains(&format!("    {LONG_NAME}:")))
        .unwrap_or_else(|| panic!("{t}"));
    assert!(lines[name + 1].contains("      local …198.20 PLN"), "{t}");
    assert!(lines[name + 2].contains("      remote …214.50 PLN"), "{t}");
}

#[test]
fn a_long_name_is_shortened_before_the_sides_are_parted() {
    let (_, t) = chooser(
        vec![conflict_with_fields(
            "c1",
            &[(LONG_NAME, "198.20 PLN")],
            &[(LONG_NAME, "214.50 PLN")],
        )],
        55,
        24,
    );
    assert!(t.contains("…: local 198.20 P… · remote 214.50 …"), "{t}");
}

#[test]
fn parted_sides_are_counted_when_scrolling() {
    let names: Vec<String> = (1..=20)
        .map(|i| format!("Synthetic reference number {i:02}"))
        .collect();
    let side = |v| names.iter().map(|n| (n.as_str(), v)).collect::<Vec<_>>();
    let conflicts: Vec<_> = ["c1", "c2", "c3"]
        .iter()
        .map(|id| conflict_with_fields(id, &side("198.20 PLN"), &side("214.50 PLN")))
        .collect();
    let mut a = app();
    a.set_sync(Some(summary(Default::default(), 0, conflicts)));
    a.show_conflicts = true;
    for (i, id) in ["c1", "c2", "c3"].iter().enumerate() {
        a.conflict_cursor = i;
        let t = text(&render(&mut a, 40, 24));
        assert!(t.contains("number 05:"), "{t}");
        assert!(!t.contains("number 06:"), "{t}");
        assert_eq!(t.matches("remote 214.50 PLN").count(), 5, "{t}");
        assert!(
            t.contains(&format!("+ 15 more: tdo conflicts show {id}")),
            "{t}"
        );
        assert!(t.contains("j/k move"), "{t}");
    }
}

#[test]
fn equal_side_texts_are_cut_from_the_end() {
    let mut c = conflict_with_fields("c1", &[("Code", "hidden-one")], &[("Code", "hidden-two")]);
    for side in [&mut c.local, &mut c.remote] {
        *side = side
            .take()
            .map(|text| text.replace("X-PER=OCCURRENCE", "X-PER=MONTH"));
    }
    let (_, t) = chooser(vec![c], 50, 24);
    assert!(t.contains("local kind unkn… · remote kind unk…"), "{t}");
}

/// The whole screen with the card of a task that has no custom fields: the Details pane beside
/// it, and the card itself.
#[test]
fn a_task_without_fields_looks_as_before() {
    let dir = vdir_with(&[(
        "bill.ics",
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VTODO\r\nUID:bill\r\nSUMMARY:Synthetic bill\r\n\
         DUE;VALUE=DATE:20261128\r\nRRULE:FREQ=MONTHLY;BYMONTHDAY=28\r\nDESCRIPTION:Synthetic note\r\n\
         BEGIN:VALARM\r\nACTION:DISPLAY\r\nDESCRIPTION:Synthetic bill\r\n\
         TRIGGER;RELATED=END:-P1D\r\nEND:VALARM\r\nEND:VTODO\r\nEND:VCALENDAR\r\n",
    )]);
    let mut a = App::new(snapshot_at(dir.path()), now());
    a.view = View::All;
    let before = text(&render(&mut a, 120, 24));
    a.handle_key(KeyEvent::new(KeyCode::Char('i'), KeyModifiers::NONE));
    let card = text(&render(&mut a, 120, 24));
    let pane = [
        "╭ Views ───────────────╮╭ All ───────────────────────────────────────────────────╮╭ Details ───────────────────────────╮",
        "│  Today               ││ NEXT 30 DAYS                                         1 ││ Synthetic bill                     │",
        "│  Next 7 Days         ││ ›▌↺ Synthetic bill                      monthly 28 Nov ││                                    │",
        "│◷ All                1││                                                        ││ List    synthetic                  │",
        "│  Done                ││                                                        ││ Due     28 Nov                     │",
        "│⌕ Search              ││                                                        ││ Repeat  Monthly on the 28th        │",
        "│─ Lists ──────────────││                                                        ││ Alert   1 d before due             │",
        "│▌ synthetic          1││                                                        ││                                    │",
        "│                      ││                                                        ││ ── Notes ──                        │",
        "│                      ││                                                        ││ Synthetic note                     │",
        "│                      ││                                                        ││                                    │",
        "│                      ││                                                        ││                                    │",
        "│                      ││                                                        ││                                    │",
        "│                      ││                                                        ││                                    │",
        "│                      ││                                                        ││                                    │",
        "│                      ││                                                        ││                                    │",
        "│                      ││                                                        ││                                    │",
        "│                      ││                                                        ││                                    │",
        "│                      ││                                                        ││                                    │",
        "│                      ││                                                        ││                                    │",
        "│                      ││                                                        ││                                    │",
        "│                      ││                                                        ││                                    │",
        "╰──────────────────────╯╰────────────────────────────────────────────────────────╯╰────────────────────────────────────╯",
        " NORMAL  Tasks · j/k move  X skip  x done  t today  ] +1d  o new  / filter  f search all  : cmd  ? help          All·1/1",
    ]
    .join("\n");
    assert_eq!(before, pane, "{before}");
    let edit = [
        "╭ Views ───────────────╮╭ All ───────────────────────────────────────────────────╮╭ Details ───────────────────────────╮",
        "│  Today               ││ NEXT 30 DAYS                                         1 ││ Synthetic bill                     │",
        "│  Next 7 Days         ││ ╭────────────────────────────────────────────────────╮ ││                                    │",
        "│◷ All                1││ │ Synthetic bill                                     │ ││ List    synthetic                  │",
        "│  Done                ││ │ ▌synthetic ▸                                       │ ││ Due     28 Nov                     │",
        "│⌕ Search              ││ │ Due     2026-11-28  → Sat 28 Nov                   │ ││ Repeat  Monthly on the 28th        │",
        "│─ Lists ──────────────││ │ Start   —                                          │ ││ Alert   1 d before due             │",
        "│▌ synthetic          1││ │ Repeat  —                                          │ ││                                    │",
        "│                      ││ │         → Monthly on the 28th · from due date      │ ││ ── Notes ──                        │",
        "│                      ││ │         (kept)                                     │ ││ Synthetic note                     │",
        "│                      ││ │ Alert   1d                                         │ ││                                    │",
        "│                      ││ │         → Fri 27 Nov 00:00 · no due time: from     │ ││                                    │",
        "│                      ││ │         00:00                                      │ ││                                    │",
        "│                      ││ │ Tags    (none)                                     │ ││                                    │",
        "│                      ││ │ Notes   Synthetic note                             │ ││                                    │",
        "│                      ││ ╰ Ctrl-s save · Tab next · Esc cancel ───────────────╯ ││                                    │",
        "│                      ││                                                        ││                                    │",
        "│                      ││                                                        ││                                    │",
        "│                      ││                                                        ││                                    │",
        "│                      ││                                                        ││                                    │",
        "│                      ││                                                        ││                                    │",
        "│                      ││                                                        ││                                    │",
        "╰──────────────────────╯╰────────────────────────────────────────────────────────╯╰────────────────────────────────────╯",
        " INSERT  Tasks · Tab next field  Enter save  Esc cancel                                                          All·1/1",
    ]
    .join("\n");
    assert_eq!(card, edit, "{card}");
}

#[test]
fn a_focused_custom_field_leaves_no_cursor_on_a_builtin_one() {
    let mut a = app();
    a.handle_key(KeyEvent::new(KeyCode::Char('F'), KeyModifiers::NONE));
    for typed in ["Ref:", "7"] {
        for c in typed.chars() {
            a.handle_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
        }
        for (w, h) in [(120, 30), (59, 30), (120, 8), (20, 5), (1, 1), (0, 0)] {
            render(&mut a, w, h);
        }
        let shown = marked_text(&render(&mut a, 120, 30));
        // The status line's mode chip is reversed too.
        let panes = shown.rsplit_once('\n').unwrap().0;
        assert_eq!(panes.matches('[').count(), 1, "{shown}");
        assert!(row_with(panes, "[").contains("│ Ref "), "{shown}");
    }
}

fn status_of(a: &mut App, w: u16) -> String {
    let buf = render(a, w, 30);
    line(&buf, buf.area.height - 1)
}

#[test]
fn the_status_hints_follow_a_custom_field() {
    let mut a = app();
    let press = |a: &mut App, c: KeyCode| {
        a.handle_key(KeyEvent::new(c, KeyModifiers::NONE));
    };
    press(&mut a, KeyCode::Char('F'));
    // Shift-Tab from Notes: onto "+ field".
    press(&mut a, KeyCode::Tab);
    assert!(status_of(&mut a, 120).contains("Enter edit in $EDITOR"));
    press(&mut a, KeyCode::BackTab);
    let status = status_of(&mut a, 120);
    assert!(status.contains("type a field name"), "{status}");
    assert!(status.contains("Enter save"), "{status}");
    press(&mut a, KeyCode::Char('R'));
    let status = status_of(&mut a, 120);
    assert!(status.contains("Enter or : to the value"), "{status}");
    assert!(!status.contains("Enter save"), "{status}");
    press(&mut a, KeyCode::Enter);
    // Tab from Alert, past Tags: onto the first row.
    press(&mut a, KeyCode::BackTab);
    press(&mut a, KeyCode::BackTab);
    let status = status_of(&mut a, 120);
    assert!(status.contains("? format help"), "on Alert: {status}");
    press(&mut a, KeyCode::Tab);
    press(&mut a, KeyCode::Tab);
    let status = status_of(&mut a, 120);
    assert!(status.contains("Enter save"), "{status}");
    assert!(status.contains("Ctrl-x remove"), "{status}");
    assert!(!status.contains("format help"), "{status}");
    assert!(!status.contains("$EDITOR"), "{status}");
    // The task does not repeat, so there is no kind to switch.
    assert!(!status.contains("Ctrl-t"), "{status}");
}

#[test]
fn a_typed_value_of_a_task_that_is_gone_is_on_the_status_line() {
    let title = "Synthetic electricity invoice of the whole house with a very long title";
    let body = format!(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VTODO\r\nUID:bill\r\nSUMMARY:{title}\r\n\
         END:VTODO\r\nEND:VCALENDAR\r\n"
    );
    let dir = vdir_with(&[("bill.ics", &body)]);
    let mut a = App::new(snapshot_at(dir.path()), now());
    a.view = View::All;
    for c in "FAmount:214".chars() {
        a.handle_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
    }
    fs::remove_file(dir.path().join("synthetic/bill.ics")).unwrap();
    a.reload(snapshot_at(dir.path()));
    a.write_finished(Err(format!("\"{title}\" no longer exists")));
    let status = status_of(&mut a, 80);
    assert!(status.contains("not saved: Amount 214; "), "{status}");
}

/// A `X-TWYDO-FIELD` line; `per` is as written (`SERIES`, `OCCURRENCE`, or anything else).
fn field_line(name: &str, per: &str, value: &str) -> String {
    format!("X-TWYDO-FIELD;X-NAME=\"{name}\";X-PER={per}:{value}\r\n")
}

const MONTHLY: &str = "DUE;VALUE=DATE:20261128\r\nRRULE:FREQ=MONTHLY;BYMONTHDAY=28\r\n";

/// One task, "Pay electricity", with `extra` lines, under the cursor. The directory keeps it.
fn bill_app(extra: &str) -> (tempfile::TempDir, App) {
    let dir = vdir_with(&[("bill.ics", &todo("bill", "Pay electricity", extra))]);
    let mut a = App::new(snapshot_at(dir.path()), now());
    a.view = View::All;
    (dir, a)
}

fn supplier_and_amount() -> String {
    field_line("Supplier", "SERIES", "billing@supplier.example")
        + &field_line("Amount", "OCCURRENCE", "214.50 PLN")
}

/// The Details pane's text lines: without borders, padding and trailing spaces.
fn details_body(a: &mut App, w: u16) -> Vec<String> {
    details_lines(&render(a, w, 30))
        .iter()
        .filter_map(|l| l.strip_prefix("│ "))
        .map(|l| l.trim_end_matches('│').trim_end().to_string())
        .collect()
}

fn type_keys(a: &mut App, keys: &str) {
    for c in keys.chars() {
        press(a, c);
    }
}

#[test]
fn details_list_fields_after_the_dates() {
    let fields = supplier_and_amount()
        + &field_line("Invoice", "OCCURRENCE", "FV/12/2026")
        + &field_line("Empty", "SERIES", "");
    let (_dir, mut a) = bill_app(&format!(
        "{MONTHLY}DTSTART;VALUE=DATE:20261120\r\n{fields}DESCRIPTION:Synthetic note\r\n"
    ));
    let body = details_body(&mut a, 110);
    assert_eq!(
        &body[..12],
        [
            "Pay electricity",
            "",
            "List      synthetic",
            "Due       28 Nov",
            "Repeat    Monthly on the 28th",
            "Start     20 Nov",
            "Supplier  billing@supplier.exam…",
            "Amount    214.50 PLN · this time",
            "Invoice   FV/12/2026 · this time",
            "Empty     —",
            "",
            "── Notes ──",
        ],
        "{body:#?}"
    );
    let wide = details_body(&mut a, 150);
    assert!(
        wide.contains(&"Supplier  billing@supplier.example".to_string()),
        "{wide:#?}"
    );
}

#[test]
fn details_of_a_completed_task_say_when_it_was_done() {
    let at = "COMPLETED:20261102T193200Z\r\n";
    let dates = |view: View, extra: &str| {
        let (_dir, mut a) = bill_app(&format!("DUE;VALUE=DATE:20261103\r\n{extra}"));
        a.view = view;
        let body = details_body(&mut a, 110);
        assert_eq!(body[0], "Pay electricity", "{body:#?}");
        body[3..5].to_vec()
    };
    assert_eq!(
        dates(View::Done, &format!("STATUS:COMPLETED\r\n{at}")),
        ["Done    Mon 2 Nov 14:32", "Due     Yesterday"]
    );
    assert_eq!(
        dates(
            View::Done,
            "STATUS:COMPLETED\r\nCOMPLETED;VALUE=DATE:20261102\r\n"
        )[0],
        "Done    Mon 2 Nov"
    );
    // Without a completion time, or open with one left over, there is no line.
    let untimed = dates(View::Done, "STATUS:COMPLETED\r\n");
    assert_eq!(untimed[0], "Due     Yesterday");
    let open = dates(View::All, &format!("STATUS:NEEDS-ACTION\r\n{at}"));
    assert_eq!(open[0], "Due     Yesterday");
}

#[test]
fn details_of_a_cancelled_task_say_when_it_was_cancelled() {
    let (_dir, mut a) = bill_app("STATUS:CANCELLED\r\nCOMPLETED:20261102T193200Z\r\n");
    a.focus = Pane::Tasks;
    press(&mut a, 'f');
    type_keys(&mut a, "is:cancelled");
    a.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    let body = details_body(&mut a, 110);
    assert_eq!(body[0], "Pay electricity", "{body:#?}");
    assert_eq!(body[3], "Cancelled Mon 2 Nov 14:32");
    assert!(!body.iter().any(|l| l.starts_with("Done")), "{body:#?}");
}

#[test]
fn details_of_a_task_that_does_not_repeat_name_no_kind() {
    let (_dir, mut a) = bill_app(&supplier_and_amount());
    let body = details_body(&mut a, 110);
    assert!(
        body.contains(&"Amount    214.50 PLN".to_string()),
        "{body:#?}"
    );
}

#[test]
fn details_never_wrap_a_field() {
    let long = "9".repeat(500);
    let fields = field_line("Long", "OCCURRENCE", &long)
        + &field_line("Emoji", "OCCURRENCE", &"🧾✔️".repeat(40))
        + &field_line("請求書番号請求書番号", "OCCURRENCE", &"電気料金".repeat(30))
        + &field_line("Twice named one", "OCCURRENCE", &long)
        + &field_line("Twice named one", "OCCURRENCE", "")
        + &field_line("Last", "SERIES", "end");
    let (_dir, mut a) = bill_app(&format!("{MONTHLY}{fields}"));
    let body = details_body(&mut a, 110);
    let at = body.iter().position(|l| l.starts_with("Long")).unwrap();
    let rows = &body[at..];
    assert!(rows.len() >= 6, "{body:#?}");
    assert!(rows[0].ends_with("9… · this time"), "{body:#?}");
    assert!(rows[1].starts_with("Emoji"), "{body:#?}");
    assert!(rows[1].ends_with("… · this time"), "{body:#?}");
    assert!(rows[2].starts_with('請'), "{body:#?}");
    assert!(rows[2].contains('…'), "{body:#?}");
    // Twelve cells of name leave no room for both notes: the flaw stays, whole.
    assert!(rows[3].starts_with("Twice named…"), "{body:#?}");
    assert!(rows[3].ends_with("· name used twice"), "{body:#?}");
    assert!(rows[4].ends_with("· name used twice"), "{body:#?}");
    assert!(rows[5].starts_with("Last "), "{body:#?}");
    // A filled field never looks empty: the label gives up a cell for the value.
    assert_eq!(rows[3], "Twice named… … · name used twice", "{body:#?}");
}

#[test]
fn an_unknown_kind_never_shows_its_value() {
    let (_dir, mut a) = bill_app(&format!(
        "{MONTHLY}{}",
        field_line("Secret", "SOMETIMES", "raw-value-7731")
    ));
    let pane = text(&render(&mut a, 120, 30));
    assert!(
        details_body(&mut a, 120).contains(&"Secret  kind unknown".to_string()),
        "{pane}"
    );
    assert!(!pane.contains("raw-value"), "{pane}");
    a.handle_key(KeyEvent::new(KeyCode::Char('i'), KeyModifiers::NONE));
    for (w, h) in [(120, 30), (44, 30), (26, 30)] {
        let card = text(&render(&mut a, w, h));
        assert!(!card.contains("raw-value"), "{card}");
    }
    let card = text(&render(&mut a, 120, 30));
    assert!(card.contains("kind unknown │"), "{card}");
    // With no room for the mark beside it, the value column says it instead.
    let narrow = text(&render(&mut a, 26, 30));
    assert!(narrow.contains("Secret  kind unk"), "{narrow}");
}

/// The card's row holding `needle`.
fn row_with(screen: &str, needle: &str) -> String {
    screen
        .lines()
        .find(|l| l.contains(needle))
        .unwrap_or_else(|| panic!("{needle:?} not on:\n{screen}"))
        .to_string()
}

#[test]
fn the_card_shows_kinds_only_when_the_task_repeats() {
    let fields = supplier_and_amount();
    let (_dir, mut a) = bill_app(&format!("{MONTHLY}{fields}"));
    a.handle_key(KeyEvent::new(KeyCode::Char('F'), KeyModifiers::NONE));
    let card = marked_text(&render(&mut a, 120, 30));
    // Between Alert and Notes, then "+ field".
    let at = |s: &str| card.find(s).unwrap_or_else(|| panic!("{s}:\n{card}"));
    assert!(at("│ │ Alert ") < at("│ │ Supplier  billing"), "{card}");
    assert!(
        at("│ │ Amount    214.50 PLN[ ]") < at("│ │ + field "),
        "{card}"
    );
    assert!(at("│ │ + field ") < at("│ │ Notes "), "{card}");
    assert!(
        row_with(&card, "│ │ Supplier").contains("every time │"),
        "{card}"
    );
    assert!(
        row_with(&card, "│ │ Amount").contains("this time │"),
        "{card}"
    );
    assert!(
        card.contains(" Ctrl-s save · Ctrl-t every/this · Ctrl-x remove "),
        "{card}"
    );
    press_key(&mut a, KeyCode::Tab, KeyModifiers::NONE);
    let card = text(&render(&mut a, 120, 30));
    assert!(
        card.contains(" Enter save · Ctrl-s save · Esc cancel "),
        "{card}"
    );
    press(&mut a, 'R');
    let card = text(&render(&mut a, 120, 30));
    assert!(
        card.contains(" Enter value · Ctrl-s save · Esc cancel "),
        "{card}"
    );
    press_key(&mut a, KeyCode::Backspace, KeyModifiers::NONE);

    // A subtask of a repeating parent.
    let parent = todo("p", "Synthetic parent", MONTHLY);
    let child = todo("c", "Pay electricity", &format!("RELATED-TO:p\r\n{fields}"));
    let dir = vdir_with(&[("p.ics", &parent), ("c.ics", &child)]);
    let mut a = App::new(snapshot_at(dir.path()), now());
    a.view = View::All;
    press_key(&mut a, KeyCode::Enter, KeyModifiers::NONE);
    press(&mut a, 'j');
    assert_eq!(select(&mut a, "Pay electricity"), "c");
    let pane = details_body(&mut a, 150);
    assert!(
        pane.iter().any(|l| l.ends_with("PLN · this time")),
        "{pane:#?}"
    );
    press(&mut a, 'F');
    let card = text(&render(&mut a, 120, 30));
    assert!(
        row_with(&card, "│ │ Amount").contains("this time │"),
        "{card}"
    );

    // No rule anywhere: no kinds, until Repeat has text.
    let (_dir, mut a) = bill_app(&fields);
    press(&mut a, 'F');
    let card = text(&render(&mut a, 120, 30));
    assert!(!card.contains("this time"), "{card}");
    assert!(!card.contains("every time"), "{card}");
    assert!(card.contains(" Ctrl-s save · Ctrl-x remove "), "{card}");
    assert!(!card.contains("Ctrl-t"), "{card}");
    tab_back_to(&mut a, Field::Repeat);
    type_keys(&mut a, "monthly");
    let card = text(&render(&mut a, 120, 30));
    assert!(
        row_with(&card, "│ │ Amount").contains("this time │"),
        "{card}"
    );
}

fn tab_back_to(a: &mut App, f: Field) {
    for _ in 0..30 {
        if a.form.as_ref().unwrap().focus() == Some(f) {
            return;
        }
        press_key(a, KeyCode::BackTab, KeyModifiers::NONE);
    }
    panic!("{f:?} not reached by Shift-Tab");
}

#[test]
fn a_narrow_card_keeps_the_value() {
    let name = "Abcdefghij Klmnopqrst Uvwxyz12";
    assert_eq!(name.chars().count(), 30);
    let fields = field_line(name, "OCCURRENCE", "214.50")
        + &field_line("Ref", "SERIES", "FV/12/2026")
        + &field_line("Twice", "SERIES", "1234567")
        + &field_line("Twice", "SERIES", "7654321");
    let (_dir, mut a) = bill_app(&format!("{MONTHLY}{fields}"));
    press(&mut a, 'i');
    let card = marked_text(&render(&mut a, 40, 30));
    // Unfocused, the name is cut to the column, 14 cells at most.
    let row = row_with(&card, "Abcdefghij");
    assert!(row.contains("Abcdefghij …  214.50"), "{card}");
    assert!(row.contains("this time │"), "{card}");
    assert!(row_with(&card, "FV/12/2…").contains("every time"), "{card}");
    // The mark of a doubled name is longer: the value has its room first.
    assert!(card.contains("1234567"), "{card}");
    assert!(!card.contains("name used twice"), "{card}");

    while !matches!(a.form.as_ref().unwrap().spot(), Spot::Row(0)) {
        press_key(&mut a, KeyCode::Tab, KeyModifiers::NONE);
    }
    let card = marked_text(&render(&mut a, 40, 30));
    let at = |s: &str| card.find(s).unwrap_or_else(|| panic!("{s}:\n{card}"));
    assert!(at(&format!("│ {name}")) < at("214.50[ ]"), "{card}");
}

#[test]
fn twenty_fields_scroll_with_the_focus_and_the_error_in_sight() {
    let fields: String = (1..=20)
        .map(|i| {
            field_line(
                &format!("Field {i:02}"),
                "OCCURRENCE",
                &format!("value {i:02}"),
            )
        })
        .collect();
    let (_dir, mut a) = bill_app(&format!("{MONTHLY}{fields}DESCRIPTION:Synthetic note\r\n"));
    press(&mut a, 'i');
    let form = a.form.as_mut().unwrap();
    form.error = Some("Synthetic refusal; Field 01 9 was for 28 Nov, now completed".into());
    let spots = form.spots();
    assert_eq!(spots.len(), 29, "{spots:?}");
    // Down through every spot and back up.
    let back = spots.iter().rev().skip(1).map(|s| (KeyCode::BackTab, *s));
    let steps = spots.iter().skip(1).map(|s| (KeyCode::Tab, *s));
    let first = std::iter::once((KeyCode::Null, spots[0]));
    for (key, spot) in first.chain(steps).chain(back) {
        press_key(&mut a, key, KeyModifiers::NONE);
        assert_eq!(a.form.as_ref().unwrap().spot(), spot);
        let screen = marked_text(&render(&mut a, 120, 24));
        let want = match spot {
            Spot::Row(i) => format!("Field {:02}  value {:02}[ ]", i + 1, i + 1),
            Spot::Add => "+ field   [ ]".into(),
            Spot::Tags => "Tags      [ ]".into(),
            Spot::Builtin(Field::Title) => "Pay electricity[ ]".into(),
            Spot::Builtin(Field::List) => "▌synthetic ▸".into(),
            Spot::Builtin(Field::Due) => "Due       2026-11-28[ ]".into(),
            Spot::Builtin(Field::Start) => "Start     [ ]".into(),
            Spot::Builtin(Field::Repeat) => "Repeat    [ ]".into(),
            Spot::Builtin(Field::Alert) => "Alert     [ ]".into(),
            Spot::Builtin(Field::Notes) => "Notes     Synthetic note".into(),
        };
        assert!(screen.contains(&want), "{spot:?}: {want}\n{screen}");
        assert!(screen.contains("now completed"), "{spot:?}\n{screen}");
    }
    // The format help comes with its field on a card that scrolls.
    tab_to_spot(&mut a, Spot::Builtin(Field::Due));
    press(&mut a, '?');
    let screen = marked_text(&render(&mut a, 120, 24));
    assert!(screen.contains("2026-11-28[ ]"), "{screen}");
    assert!(screen.contains(Field::Due.help().unwrap()[0].0), "{screen}");
}

/// What is inside the edit card's overlay, without its borders.
fn card_text(screen: &str) -> String {
    let title = row_with(screen, " Edit task ");
    let chars = |s: &str| s.chars().count();
    let before = title.split(" Edit task ").next().unwrap();
    let left = chars(before) - 1;
    let width = 2 + chars(title[before.len()..].split('╮').next().unwrap());
    screen
        .lines()
        .map(|l| l.chars().skip(left + 2).take(width - 4).collect::<String>())
        .map(|l| l.trim_end().to_string() + " ")
        .collect()
}

fn tab_to_spot(a: &mut App, spot: Spot) {
    for _ in 0..40 {
        if a.form.as_ref().unwrap().spot() == spot {
            return;
        }
        press_key(a, KeyCode::Tab, KeyModifiers::NONE);
    }
    panic!("{spot:?} not reached by Tab");
}

/// A refusal as long as they get in ordinary use: the saved version and two expired edits.
const LONG_REFUSAL: &str = "the task changed meanwhile; the form now shows the saved version \
    with your changes (saving replaces its due); Amount 214.50 PLN was for 28 Nov, now \
    completed; Invoice FV/12/2026 was for 28 Nov, now completed";

#[test]
fn a_long_refusal_on_a_short_card_shows_the_typed_values() {
    let (_dir, mut a) = bill_app(&format!("{MONTHLY}{}", supplier_and_amount()));
    press(&mut a, 'F');
    a.form.as_mut().unwrap().error = Some(LONG_REFUSAL.into());
    for (w, h) in [(120, 12), (59, 16), (44, 20)] {
        let screen = marked_text(&render(&mut a, w, h));
        assert!(screen.contains("214.50 PLN[ ]"), "{w}x{h}\n{screen}");
        let card = card_text(&screen);
        let words = card.split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(
            words.contains("Amount 214.50 PLN was for 28 Nov"),
            "{w}x{h}\n{screen}"
        );
        assert!(
            words.contains("Invoice FV/12/2026 was for 28 Nov, now completed"),
            "{w}x{h}\n{screen}"
        );
    }
}

#[test]
fn names_and_values_with_control_characters_stay_on_one_line() {
    let fields = field_line("Tab\there", "OCCURRENCE", "plain")
        + &field_line("Note", "OCCURRENCE", "one\\ntwo\tthree")
        + &field_line("Next", "OCCURRENCE", "after");
    let (_dir, mut a) = bill_app(&format!("{MONTHLY}{fields}"));
    let body = details_body(&mut a, 200);
    let at = body
        .iter()
        .position(|l| l.starts_with("Tab here  "))
        .unwrap();
    assert!(body[at].ends_with("· name not valid"), "{body:#?}");
    assert!(
        body[at + 1].starts_with("Note      one two three · "),
        "{body:#?}"
    );
    assert!(body[at + 2].starts_with("Next "), "{body:#?}");
    press(&mut a, 'F');
    let card = text(&render(&mut a, 100, 30));
    assert!(row_with(&card, "│ Tab here").contains("plain"), "{card}");
    assert!(
        row_with(&card, "│ Note ").contains("one two three"),
        "{card}"
    );
}

#[test]
fn a_wide_name_and_a_long_unbroken_error_can_be_read() {
    let name = "請".repeat(30);
    let (_dir, mut a) = bill_app(&format!(
        "{MONTHLY}{}",
        field_line(&name, "OCCURRENCE", "7")
    ));
    press(&mut a, 'F');
    // Narrower than the Details pane, so only the card shows the name.
    for w in [44, 100] {
        let screen = marked_text(&render(&mut a, w, 30));
        // A wide character takes two cells; the second reads as a space.
        assert_eq!(screen.matches('請').count(), 30, "{screen}");
        assert!(screen.contains("7[ ]"), "{screen}");
    }
    let typed = "x".repeat(495) + "-tail";
    a.form.as_mut().unwrap().error = Some(format!("Amount {typed} was for 28 Nov"));
    let screen = text(&render(&mut a, 60, 60));
    let card = card_text(&screen);
    let (_, error) = card.split_once("Amount ").unwrap();
    let (value, _) = error.split_once("was for").unwrap();
    assert_eq!(value.matches('x').count(), 495, "{screen}");
    assert!(screen.contains("-tail"), "{screen}");
    // Too long for half the card: it ends in an ellipsis and the field stays in sight.
    let screen = marked_text(&render(&mut a, 60, 12));
    assert!(screen.contains("7[ ]"), "{screen}");
    assert!(row_with(&screen, "xxxx").contains('x'), "{screen}");
    assert!(screen.contains("x… │"), "{screen}");
    for (w, h) in [
        (120, 8),
        (44, 5),
        (20, 5),
        (16, 3),
        (6, 3),
        (3, 2),
        (1, 1),
        (0, 0),
    ] {
        render(&mut a, w, h);
    }
}

#[test]
fn a_narrow_card_keeps_the_remove_key_in_its_footer() {
    for (extra, keys) in [
        (MONTHLY, " Ctrl-s · Ctrl-t · Ctrl-x remove "),
        ("", " Ctrl-s save · Ctrl-x remove "),
    ] {
        let (_dir, mut a) = bill_app(&format!("{extra}{}", supplier_and_amount()));
        press(&mut a, 'F');
        tab_to_spot(&mut a, Spot::Row(0));
        for w in [40, 44] {
            let screen = text(&render(&mut a, w, 30));
            assert!(screen.contains(keys), "{w}\n{screen}");
        }
        let screen = text(&render(&mut a, 26, 30));
        assert!(screen.contains(" Ctrl-x remove "), "{screen}");
    }
}

/// Error lines of one word each, as wide as the card's text on a 59-column screen.
fn error_of(lines: usize) -> String {
    (1..=lines)
        .map(|i| format!("e{i:02}{}", "x".repeat(50)))
        .collect::<Vec<_>>()
        .join(" ")
}

#[test]
fn a_card_error_takes_the_rows_the_fields_leave() {
    // (task lines, screen height, error lines, shown): the card has 8 field lines without
    // custom fields and 11 with two, in a room 2 rows less than the screen.
    for (extra, h, lines, shown) in [
        (String::new(), 22, 15, 12),
        (supplier_and_amount(), 32, 25, 19),
    ] {
        let (_dir, mut a) = bill_app(&extra);
        press(&mut a, 'i');
        a.form.as_mut().unwrap().error = Some(error_of(lines));
        let screen = marked_text(&render(&mut a, 59, h));
        assert!(screen.contains("Pay electricity[ ]"), "{screen}");
        assert!(screen.contains("Notes "), "{screen}");
        assert!(screen.contains(&format!("e{shown:02}x")), "{screen}");
        assert!(!screen.contains(&format!("e{:02}x", shown + 1)), "{screen}");
        assert!(screen.contains("x… │"), "{screen}");
    }
}

#[test]
fn a_cut_card_error_keeps_the_typed_values() {
    let fields = supplier_and_amount();
    let (dir, mut a) = bill_app(&format!("{MONTHLY}{fields}"));
    let path = dir.path().join("synthetic/bill.ics");
    let snapshot = || {
        let rev = twydo_core::views::rev_of(&fs::read(&path).unwrap());
        snapshot_at(dir.path()).with_revs([("bill".to_string(), rev)].into())
    };
    a.reload(snapshot());
    press(&mut a, 'F');
    press_key(&mut a, KeyCode::Char('u'), KeyModifiers::CONTROL);
    type_keys(&mut a, "198.20 PLN");
    // Completed elsewhere meanwhile.
    let next = format!("X-TWYDO-OCCURRENCE:next\r\n{MONTHLY}{fields}");
    fs::write(&path, todo("bill", "Pay electricity", &next)).unwrap();
    a.reload(snapshot());
    a.write_finished(Err("synthetic reason ".repeat(60)));
    let screen = marked_text(&render(&mut a, 59, 14));
    let card = card_text(&screen);
    assert!(
        card.contains("Amount 198.20 PLN was for 28 Nov"),
        "{screen}"
    );
    assert!(screen.contains("… "), "{screen}");
}

/// The rows of the edit card's overlay, borders included.
fn card_rows(screen: &str) -> Vec<String> {
    let title = row_with(screen, " Edit task ");
    let before = title.split(" Edit task ").next().unwrap();
    let left = before.chars().count() - 1;
    let mut out = Vec::new();
    for l in screen.lines().skip_while(|l| !l.contains(" Edit task ")) {
        let row: String = l.chars().skip(left).collect();
        let row = row.split_inclusive(['╮', '╯']).next().unwrap_or(&row);
        let row = match row.strip_prefix('│') {
            Some(inside) => inside.split('│').next().unwrap().to_string(),
            None => row.to_string(),
        };
        let last = row.starts_with('╰');
        out.push(row);
        if last {
            break;
        }
    }
    out
}

#[test]
fn a_card_without_fields_scrolls_only_when_too_tall() {
    let (_dir, mut a) = bill_app(&format!("{MONTHLY}DESCRIPTION:Synthetic note\r\n"));
    press(&mut a, 'i');
    let tall = text(&render(&mut a, 59, 30));
    let rows = card_rows(&tall).len() as u16;
    // It fits: the same card at every height.
    for h in rows..30 {
        let screen = text(&render(&mut a, 59, h));
        assert_eq!(card_rows(&screen), card_rows(&tall), "{h}\n{screen}");
    }
    let screen = marked_text(&render(&mut a, 59, 7));
    assert!(screen.contains("Pay electricity[ ]"), "{screen}");
    assert!(!screen.contains("Synthetic note"), "{screen}");
    tab_to_spot(&mut a, Spot::Builtin(Field::Notes));
    let screen = text(&render(&mut a, 59, 7));
    assert!(screen.contains("Notes   Synthetic note"), "{screen}");
    assert!(!screen.contains("Due "), "{screen}");
}

fn hit(a: &mut App, c: KeyCode) {
    a.handle_key(KeyEvent::new(c, KeyModifiers::NONE));
}

/// `f`, then `query` typed into the line, which keeps the keys.
fn typing(a: &mut App, query: &str) {
    hit(a, KeyCode::Char('f'));
    a.handle_key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
    for c in query.chars() {
        hit(a, KeyCode::Char(c));
    }
}

/// [`typing`], then on to the results.
fn found(a: &mut App, query: &str) {
    typing(a, query);
    hit(a, KeyCode::Enter);
    assert_eq!(a.mode, Mode::Normal, "{query}: {:?}", a.query.error);
}

/// The inside of the Tasks pane, one string per row, without trailing blanks.
fn tasks_rows(buf: &Buffer) -> Vec<String> {
    let corners: Vec<u16> = (0..buf.area.width)
        .filter(|&x| buf[(x, 0)].symbol() == "╭")
        .collect();
    let (start, end) = (corners[1], *corners.get(2).unwrap_or(&buf.area.width));
    (1..buf.area.height.saturating_sub(2))
        .map(|y| {
            let row: String = (start + 2..end - 2).map(|x| buf[(x, y)].symbol()).collect();
            row.trim_end().to_string()
        })
        .collect()
}

fn line_with<'a>(rows: &'a [String], needle: &str) -> &'a str {
    rows.iter()
        .find(|r| r.contains(needle))
        .unwrap_or_else(|| panic!("no {needle:?} in {rows:#?}"))
}

#[test]
fn search_line_error_and_rows() {
    let mut a = app();
    found(&mut a, "pay");
    let buf = render(&mut a, 140, 20);
    let rows = tasks_rows(&buf);
    assert_eq!(rows[0], "› pay");
    assert_eq!(rows[1], "");
    assert!(line(&buf, 0).contains(" Search "), "{}", line(&buf, 0));
    let bill = line_with(&rows, "Pay electricity bill");
    assert!(bill.starts_with('›'), "{bill}");
    assert!(bill.contains("Inbox"), "{bill}");
    assert!(line_with(&rows, "Pay rent").contains("Bills"), "{rows:#?}");
    let status = line(&buf, 19);
    assert!(status.starts_with(" NORMAL "), "{status}");
    assert!(status.contains("f query"), "{status}");
    assert!(status.ends_with("Search·1/3"), "{status}");

    // While the line has the keys, it has the cursor.
    hit(&mut a, KeyCode::Char('f'));
    let buf = render(&mut a, 140, 20);
    find_in_tasks(&buf, "› pay[ ]");
    let status = line(&buf, 19);
    assert!(status.starts_with(" SEARCH "), "{status}");
    assert!(status.contains("Enter results  Esc back"), "{status}");

    // A notice goes under the line, not to the message area.
    found(&mut a, "suplier: x");
    let buf = render(&mut a, 140, 20);
    let notice = a.query.notices[0].clone();
    assert!(tasks_rows(&buf)[1].starts_with(&notice[..10]), "{notice}");
    assert!(!line(&buf, 19).contains(&notice[..10]));
    line_with(&tasks_rows(&buf), "No tasks found");
}

#[test]
fn wrong_query_dims_rows() {
    let mut a = app();
    typing(&mut a, "pay (");
    let error = a.query.error.clone().unwrap();
    let buf = render(&mut a, 140, 20);
    let rows = tasks_rows(&buf);
    assert!(rows[0].starts_with("› pay ("), "{rows:#?}");
    assert!(rows[1].starts_with(&error), "{error}: {rows:#?}");
    let (x, y) = find_in_tasks(&buf, "Pay rent");
    assert!(buf[(x, y)].modifier.contains(Modifier::DIM));
    let (x, y) = find_in_tasks(&buf, "TOMORROW");
    assert!(buf[(x, y)].modifier.contains(Modifier::DIM));
    assert!(!buf[(x, y)].modifier.contains(Modifier::BOLD));
    assert!(
        rows.iter().all(|r| !r.starts_with('›') || r == &rows[0]),
        "{rows:#?}"
    );
    let all = text(&buf);
    assert!(all.contains("No task selected"), "{all}");
    let status = line(&buf, 19);
    assert!(status.ends_with(" Search"), "{status}");

    // The right query is bright again.
    hit(&mut a, KeyCode::Backspace);
    let buf = render(&mut a, 140, 20);
    let (x, y) = find_in_tasks(&buf, "Pay rent");
    assert!(!buf[(x, y)].modifier.contains(Modifier::DIM));
    let (x, y) = find_in_tasks(&buf, "TOMORROW");
    assert!(buf[(x, y)].modifier.contains(Modifier::BOLD));
}

#[test]
fn empty_query_shows_examples() {
    let mut a = app();
    hit(&mut a, KeyCode::Char('f'));
    for mode in [Mode::Query, Mode::Normal] {
        a.mode = mode;
        let buf = render(&mut a, 140, 20);
        let rows = tasks_rows(&buf);
        assert_eq!(
            rows[2..5],
            [
                "supplier: Company1",
                "has:\"invoices from\" not has:amount",
                "is:open due:<7d",
            ],
            "{rows:#?}"
        );
        assert!(!text(&buf).contains("No tasks"), "{}", text(&buf));
    }
}

#[test]
fn a_wrong_query_without_rows_shows_only_its_error() {
    // The last good query is empty, has no hits, or has them all filtered away.
    for (query, filter) in [
        ("(", None),
        ("nothingmatches (", None),
        ("pay (", Some("zzz")),
    ] {
        let mut a = app();
        typing(&mut a, query);
        a.search = filter.map(String::from);
        let error = a.query.error.clone().unwrap();
        let rows = tasks_rows(&render(&mut a, 140, 20));
        assert!(rows[1].starts_with(&error), "{query}: {rows:#?}");
        assert!(rows[2..].iter().all(String::is_empty), "{query}: {rows:#?}");
    }
}

#[test]
fn a_query_without_matches_says_so() {
    let mut a = app();
    found(&mut a, "nothingmatches");
    let rows = tasks_rows(&render(&mut a, 140, 20));
    line_with(&rows, "No tasks found");
    // A `/` filter over no results hides nothing.
    slash(&mut a, "zzz");
    let rows = tasks_rows(&render(&mut a, 140, 20));
    line_with(&rows, "No tasks found");
    assert!(!rows.iter().any(|r| r.contains("hidden")), "{rows:#?}");
    // One that hides every result is a filter, as elsewhere.
    found(&mut a, "pay");
    slash(&mut a, "zzz");
    let rows = tasks_rows(&render(&mut a, 140, 20));
    line_with(&rows, "No matches for \"zzz\"");
    line_with(&rows, "3 tasks hidden · Esc show all");
}

/// `/`, then `text` typed and kept with `Enter`.
fn slash(a: &mut App, text: &str) {
    hit(a, KeyCode::Char('/'));
    for c in text.chars() {
        hit(a, KeyCode::Char(c));
    }
    hit(a, KeyCode::Enter);
}

/// The top border of the Tasks pane, with its title.
fn tasks_title(buf: &Buffer) -> String {
    let top = line(buf, 0);
    top.split('╭').nth(2).unwrap().to_string()
}

#[test]
fn a_kept_filter_stays_in_the_title_until_it_is_cleared() {
    let mut a = app();
    hit(&mut a, KeyCode::Char('l'));
    let before = a.visible_rows().len();
    slash(&mut a, "water");
    let shown = a.visible_rows().len();
    assert!(shown > 0 && shown < before, "{shown} of {before}");
    let buf = render(&mut a, 80, 24);
    assert!(
        tasks_title(&buf).starts_with(" Today · /water · Esc clear "),
        "{}",
        tasks_title(&buf)
    );
    find_in_tasks(&buf, "Water plants");
    assert!(!text(&buf).contains("hidden"), "{}", text(&buf));

    // A message takes the status line, not the title.
    a.message = Some("a long message about something that went wrong just now".into());
    let title = tasks_title(&render(&mut a, 80, 24));
    assert!(title.contains("/water · Esc clear"), "{title}");

    hit(&mut a, KeyCode::Esc);
    let title = tasks_title(&render(&mut a, 80, 24));
    assert!(title.starts_with(" Today · Wednesday 4 Nov "), "{title}");
    assert_eq!(a.visible_rows().len(), before);
}

#[test]
fn completing_the_last_match_says_what_the_filter_hides() {
    let mut a = app();
    hit(&mut a, KeyCode::Char('l'));
    slash(&mut a, "water plants");
    let done = a.selected().unwrap();
    a.snapshot.tasks[done].status = Status::Completed;
    let hidden = a
        .view_result()
        .groups
        .iter()
        .map(|g| g.1.len())
        .sum::<usize>();
    assert!(hidden > 1);
    let rows = tasks_rows(&render(&mut a, 80, 24));
    assert_eq!(rows[0], "No matches for \"water plants\"");
    assert_eq!(rows[1], format!("{hidden} tasks hidden · Esc show all"));

    hit(&mut a, KeyCode::Esc);
    let buf = render(&mut a, 80, 24);
    find_in_tasks(&buf, "OVERDUE");
    assert!(!text(&buf).contains("No matches"), "{}", text(&buf));
}

#[test]
fn a_single_hidden_task_is_counted_as_one() {
    let mut a = app();
    found(&mut a, "rent");
    slash(&mut a, "zzz");
    let rows = tasks_rows(&render(&mut a, 80, 24));
    line_with(&rows, "1 task hidden · Esc show all");
}

#[test]
fn a_filter_over_an_empty_view_hides_nothing() {
    let mut a = app();
    hit(&mut a, KeyCode::Char('l'));
    for t in &mut a.snapshot.tasks {
        t.status = Status::Completed;
    }
    for filter in [None, Some("water")] {
        if let Some(f) = filter {
            slash(&mut a, f);
        }
        let buf = render(&mut a, 80, 24);
        let rows = tasks_rows(&buf);
        assert_eq!(rows[0], "No tasks", "{filter:?}");
        assert!(rows[1..].iter().all(String::is_empty), "{rows:#?}");
        assert_eq!(tasks_title(&buf).contains("/water"), filter.is_some());
    }
}

#[test]
fn an_erased_filter_leaves_the_title_alone() {
    let mut a = app();
    hit(&mut a, KeyCode::Char('l'));
    hit(&mut a, KeyCode::Char('/'));
    hit(&mut a, KeyCode::Char('w'));
    hit(&mut a, KeyCode::Backspace);
    hit(&mut a, KeyCode::Enter);
    let title = tasks_title(&render(&mut a, 80, 24));
    assert!(title.starts_with(" Today · Wednesday 4 Nov "), "{title}");
}

#[test]
fn a_long_filter_or_view_name_leaves_the_clear_key_in_the_title() {
    let long = "a rather long name that no narrow pane has the room to show whole";
    let mut a = app();
    hit(&mut a, KeyCode::Char('l'));
    slash(&mut a, long);
    let title = tasks_title(&render(&mut a, 80, 24));
    assert!(title.contains("Today · /a rather long"), "{title}");
    assert!(title.contains("… · Esc clear "), "{title}");
    let rows = tasks_rows(&render(&mut a, 80, 24));
    assert!(rows[0].ends_with("…\""), "{rows:#?}");

    let mut a = app();
    a.view = View::Filter(long.into());
    a.focus = Pane::Tasks;
    a.search = Some("water".into());
    let title = tasks_title(&render(&mut a, 80, 24));
    assert!(title.contains("… · /water · Esc clear "), "{title}");
}

#[test]
fn the_clear_key_is_named_only_where_esc_clears_the_filter() {
    let mut a = app();
    hit(&mut a, KeyCode::Char('l'));
    slash(&mut a, "water");
    // Esc closes the new row and leaves the filter.
    hit(&mut a, KeyCode::Char('o'));
    assert_eq!(a.mode, Mode::Insert);
    let title = tasks_title(&render(&mut a, 80, 24));
    assert!(title.contains("Today · /water "), "{title}");
    assert!(!title.contains("Esc"), "{title}");
}

#[test]
fn a_panel_that_takes_esc_hides_the_clear_key_until_it_is_closed() {
    for (filter, open) in [
        ("zzz", ":lists"),
        ("zzz", ":conflicts"),
        ("zzz", ":backups"),
        ("water plants", "m"),
    ] {
        let mut a = app();
        hit(&mut a, KeyCode::Char('l'));
        slash(&mut a, filter);
        for c in open.chars() {
            hit(&mut a, KeyCode::Char(c));
        }
        if open.starts_with(':') {
            hit(&mut a, KeyCode::Enter);
        }
        let buf = render(&mut a, 80, 24);
        let title = tasks_title(&buf);
        assert!(title.contains(&format!("/{filter} ")), "{open}: {title}");
        let t = text(&buf);
        for key in ["Esc clear", "Esc show all"] {
            assert!(!t.contains(key), "{open}: {t}");
        }

        hit(&mut a, KeyCode::Esc);
        assert_eq!(a.search.as_deref(), Some(filter), "{open}");
        let title = tasks_title(&render(&mut a, 80, 24));
        assert!(title.contains("Esc clear"), "{open}: {title}");
        hit(&mut a, KeyCode::Esc);
        assert_eq!(a.search, None, "{open}");
    }
}

#[test]
fn clearing_a_filter_in_search_keeps_the_query() {
    let mut a = app();
    found(&mut a, "pay");
    slash(&mut a, "zzz");
    let buf = render(&mut a, 80, 24);
    assert!(
        tasks_title(&buf).starts_with(" Search · /zzz · Esc clear "),
        "{}",
        tasks_title(&buf)
    );
    hit(&mut a, KeyCode::Esc);
    let rows = tasks_rows(&render(&mut a, 80, 24));
    assert_eq!(rows[0], "› pay");
    line_with(&rows, "Pay rent");
}

#[test]
fn narrow_pane_drops_the_list_first() {
    let mut a = app();
    found(&mut a, "pay");
    // Without Details the pane is the terminal less the sidebar. At 82 wide the title column
    // beside the list, the repeat hint and the date has 24 cells.
    let rows = tasks_rows(&render(&mut a, 82, 20));
    assert!(
        line_with(&rows, "Pay rent").contains("Bills monthly"),
        "{rows:#?}"
    );
    let rows = tasks_rows(&render(&mut a, 81, 20));
    let rent = line_with(&rows, "Pay rent");
    assert!(!rent.contains("Bills"), "{rows:#?}");
    assert!(rent.contains("monthly"), "the hint stays: {rows:#?}");

    // A long title is cut beside the column, as in other views.
    let bill = a
        .snapshot
        .tasks
        .iter_mut()
        .find(|t| t.summary == "Pay electricity bill");
    bill.unwrap().summary = format!("Pay {}", "electricity ".repeat(20));
    let rows = tasks_rows(&render(&mut a, 140, 20));
    let bill = line_with(&rows, "Pay electricity");
    assert!(bill.contains('…') && bill.contains("Inbox"), "{bill}");
}

#[test]
fn a_long_list_name_is_cut_in_the_column() {
    let mut a = app();
    let inbox = a.snapshot.collections.iter_mut().find(|c| c.id == "inbox");
    inbox.unwrap().display_name = Some("A very long list name indeed".into());
    found(&mut a, "pay");
    let rows = tasks_rows(&render(&mut a, 160, 20));
    let bill = line_with(&rows, "Pay electricity bill");
    assert!(bill.contains("A very long lis…"), "{bill}");
}

#[test]
fn other_views_have_no_list_column() {
    let mut a = app();
    for view in [View::Today, View::All, View::Done] {
        a.view = view.clone();
        let rows = tasks_rows(&render(&mut a, 160, 30));
        assert!(
            rows.iter()
                .all(|r| !r.contains("Inbox") && !r.contains("Bills")),
            "{view:?}: {rows:#?}"
        );
    }
}

#[test]
fn done_cancelled_and_subtasks_in_results() {
    let mut a = app();
    let rent = a
        .snapshot
        .tasks
        .iter()
        .position(|t| t.summary == "Pay rent");
    a.snapshot.tasks[rent.unwrap()].status = Status::Cancelled;
    found(&mut a, "is:done");
    let rows = tasks_rows(&render(&mut a, 160, 30));
    assert!(rows[2].starts_with("DONE"), "{rows:#?}");
    assert!(rows[3].contains("✓ "), "{rows:#?}");
    // Cancelled tasks follow under the same heading, with their own glyph.
    found(&mut a, "rent");
    let rows = tasks_rows(&render(&mut a, 160, 30));
    assert!(rows[2].starts_with("DONE"), "{rows:#?}");
    assert!(line_with(&rows, "Pay rent").contains('✗'), "{rows:#?}");
    // A subtask on its own row names its parent.
    found(&mut a, "passport");
    let rows = tasks_rows(&render(&mut a, 160, 30));
    assert!(line_with(&rows, "Passport").contains('↳'), "{rows:#?}");
}

#[test]
fn short_pane_keeps_the_selected_row_visible() {
    let mut a = app();
    found(&mut a, "pay");
    hit(&mut a, KeyCode::Char('G'));
    // Four rows inside keep both lines; two or three lose the second.
    let rows = tasks_rows(&render(&mut a, 140, 7));
    assert_eq!((rows[0].as_str(), rows[1].as_str()), ("› pay", ""));
    line_with(&rows, "Pay rent");
    for h in [6, 5] {
        let rows = tasks_rows(&render(&mut a, 140, h));
        assert_eq!(rows[0], "› pay", "height {h}");
        assert_ne!(rows[1], "", "height {h}: {rows:#?}");
        line_with(&rows, "Pay rent");
    }
    // One row, and no line being typed: the selected task.
    let rows = tasks_rows(&render(&mut a, 140, 4));
    assert!(rows[0].contains("Pay rent"), "{rows:#?}");
}

#[test]
fn a_short_pane_puts_the_error_in_the_status_line() {
    let mut a = app();
    typing(&mut a, "pay (");
    let error = a.query.error.clone().unwrap();
    let buf = render(&mut a, 140, 6);
    assert!(!tasks_rows(&buf).iter().any(|r| r.starts_with(&error)));
    let status = line(&buf, 5);
    assert!(status.contains(&error), "{status}");
    // A notice too, until a message has something newer to say.
    found(&mut a, "suplier: x");
    let notice = a.query.notices[0].clone();
    let status = line(&render(&mut a, 140, 6), 5);
    assert!(status.contains(&notice[..10]), "{status}");
    a.message = Some("sync done".into());
    let status = line(&render(&mut a, 140, 6), 5);
    assert!(status.contains("sync done"), "{status}");
}

#[test]
fn a_short_pane_cuts_warnings_before_the_error() {
    let mut a = app();
    a.snapshot
        .errors
        .push((PathBuf::from("broken.ics"), "unreadable".into()));
    typing(&mut a, "pay (");
    for mode in [Mode::Query, Mode::Normal] {
        a.mode = mode;
        let status = line(&render(&mut a, 30, 6), 5);
        assert!(
            status.contains("! 1") && status.contains("bracket"),
            "{status}"
        );
    }
}

#[test]
fn one_row_shows_the_query_while_typing() {
    let mut a = app();
    typing(&mut a, "pay");
    let buf = render(&mut a, 140, 4);
    assert_eq!(tasks_rows(&buf), ["› pay"]);
    find_in_tasks(&buf, "› pay[ ]");
    hit(&mut a, KeyCode::Enter);
    let rows = tasks_rows(&render(&mut a, 140, 4));
    assert!(rows[0].contains("Pay electricity bill"), "{rows:#?}");
}

#[test]
fn no_rows_means_no_task_keys() {
    for search in [true, false] {
        let mut a = app();
        if search {
            found(&mut a, "pay");
        }
        render(&mut a, 140, 3);
        assert_eq!(a.selected(), None, "search {search}");
        for k in [
            KeyCode::Char('x'),
            KeyCode::Char('t'),
            KeyCode::Enter,
            KeyCode::Char('o'),
            KeyCode::Char('O'),
            KeyCode::Char('a'),
        ] {
            let drawn = a.drawn();
            let key = KeyEvent::new(k, KeyModifiers::NONE);
            let out = a.key_drawn(key, a.now, &drawn);
            assert_eq!(out, tdo::app::Outcome::Continue, "{k:?}");
            assert!(a.form.is_none(), "{k:?}");
            assert!(a.new_row.is_none(), "{k:?}");
        }
        render(&mut a, 140, 20);
        assert!(a.selected().is_some(), "rows are back");
    }
}

#[test]
fn card_fits_below_the_query_line() {
    let mut a = app();
    found(&mut a, "pay");
    hit(&mut a, KeyCode::Char('i'));
    assert!(a.form.is_some());
    let buf = render(&mut a, 140, 30);
    let rows = tasks_rows(&buf);
    assert_eq!((rows[0].as_str(), rows[1].as_str()), ("› pay", ""));
    // The card stands in its task's place, under the group's heading.
    assert!(rows[2].starts_with("TOMORROW"), "{rows:#?}");
    assert!(rows[3].contains('╭'), "{rows:#?}");
    // Too short for the card under the two lines: it is drawn over the panes.
    let buf = render(&mut a, 100, 10);
    assert!(!tasks_rows(&buf).iter().any(|r| r.contains('╭')));
    assert!(text(&buf).contains("Edit task"), "{}", text(&buf));
    for h in 1..24 {
        render(&mut a, 140, h);
    }
}

#[test]
fn wide_characters_keep_the_cursor_in_view() {
    let mut a = app();
    let query = format!("{}end", "漢字".repeat(30));
    typing(&mut a, &query);
    for w in [40, 41, 80, 140] {
        let buf = render(&mut a, w, 20);
        find_in_tasks(&buf, "end[ ]");
    }
    hit(&mut a, KeyCode::Home);
    let buf = render(&mut a, 80, 20);
    find_in_tasks(&buf, "› [漢");
}

#[test]
fn search_draws_at_any_size() {
    let mut a = app();
    for query in ["pay", "pay (", "", "suplier: x"] {
        typing(&mut a, query);
        for w in [1, 2, 8, 12, 20, 40, 59, 110] {
            for h in [1, 2, 3, 4, 5, 6, 7, 12] {
                render(&mut a, w, h);
            }
        }
        hit(&mut a, KeyCode::Esc);
    }
}

#[test]
fn sidebar_shows_search_after_done() {
    let mut a = app();
    for searching in [false, true] {
        if searching {
            found(&mut a, "pay");
        }
        let buf = render(&mut a, 140, 30);
        let t = text(&buf);
        let side: Vec<String> = t.lines().map(|l| l.chars().take(28).collect()).collect();
        let done = side.iter().position(|l| l.contains("Done")).unwrap();
        assert_eq!(
            side[done + 1].trim_matches(['│', ' ']),
            "⌕ Search",
            "{side:#?}"
        );
    }
}

#[test]
fn help_names_the_search_key() {
    let mut a = app();
    a.show_help = true;
    let t = text(&render(&mut a, 140, 100));
    assert!(t.contains("search all tasks"), "{t}");
}

/// A conflict `id` whose two versions hold these extra lines.
fn conflict_of_lines(id: &str, local: &[&str], remote: &[&str]) -> twydo_core::conflicts::Conflict {
    let version = |lines: &[&str]| {
        let lines: String = lines.iter().map(|l| format!("{l}\r\n")).collect();
        format!(
            "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VTODO\r\nUID:{id}\r\n\
             SUMMARY:Synthetic {id}\r\n{lines}END:VTODO\r\nEND:VCALENDAR\r\n"
        )
    };
    let mut c = conflict_on(id);
    c.id = id.to_string();
    c.local = Some(version(local));
    c.remote = Some(version(remote));
    c
}

#[test]
fn tag_only_conflict_is_explained() {
    let c = |id| {
        conflict_of_lines(
            id,
            &["CATEGORIES:home,pay later,urgent"],
            &["CATEGORIES:Home,work"],
        )
    };
    let (_, t) = chooser(vec![c("c1"), c("c2")], 120, 30);
    assert_eq!(
        t.matches("    Tags: only local #\"pay later\" #urgent · only remote #work")
            .count(),
        1,
        "{t}"
    );
    assert_eq!(t.matches("tags differ").count(), 1, "{t}");

    // A side with nothing of its own is not named.
    let one = conflict_of_lines("c1", &[], &["CATEGORIES:work"]);
    let (_, t) = chooser(vec![one], 120, 30);
    assert!(t.contains("Tags: only remote #work"), "{t}");
    assert!(!t.contains("only local"), "{t}");
    let one = conflict_of_lines("c1", &["CATEGORIES:work"], &[]);
    let (_, t) = chooser(vec![one], 120, 30);
    assert!(t.contains("Tags: only local #work"), "{t}");
    assert!(!t.contains("only remote"), "{t}");

    // A long line is cut to the width; control characters are spaces.
    let long = format!("CATEGORIES:a\\nb,{}", "x".repeat(80));
    let (_, t) = chooser(vec![conflict_of_lines("c1", &[&long], &[])], 40, 30);
    assert!(t.contains("Tags: only local #\"a b\" #xxx"), "{t}");
    assert!(t.contains("x…│"), "{t}");
}

#[test]
fn tag_sides_take_a_row_each_when_one_line_is_too_narrow() {
    let long = format!("CATEGORIES:{},{}", "a".repeat(20), "b".repeat(20));
    let c = conflict_of_lines("c1", &[&long], &["CATEGORIES:work"]);
    let (_, t) = chooser(vec![c.clone()], 60, 30);
    let lines: Vec<&str> = t.lines().collect();
    let local = lines
        .iter()
        .position(|l| l.contains("    Tags: only local #aaa"))
        .unwrap_or_else(|| panic!("{t}"));
    assert!(lines[local].contains("…│"), "{t}");
    assert!(
        lines[local + 1].contains("          only remote #work "),
        "{t}"
    );
    // Wide enough for both: one line.
    let (_, t) = chooser(vec![c.clone()], 120, 30);
    assert!(t.contains("b · only remote #work"), "{t}");

    // Both rows are counted: with room for one only, neither is drawn and the keys stay.
    let (_, t) = chooser(vec![c.clone()], 60, 7);
    assert!(!t.contains("Tags:"), "{t}");
    assert!(t.contains("+ 1 more: tdo conflicts show c1"), "{t}");
    assert!(t.contains("l keep local"), "{t}");
    let (_, t) = chooser(vec![c], 60, 8);
    assert!(t.contains("only remote #work"), "{t}");
    assert!(t.contains("l keep local"), "{t}");
}

#[test]
fn deleted_side_has_no_tag_line() {
    for drop_local in [true, false] {
        let mut c = conflict_of_lines("c1", &["CATEGORIES:home"], &["CATEGORIES:work"]);
        if drop_local {
            c.local = None;
        } else {
            c.remote = None;
        }
        let mut second = c.clone();
        second.id = "c2".into();
        let (_, t) = chooser(vec![c, second], 120, 30);
        assert!(!t.contains("Tags:"), "{t}");
        assert!(!t.contains("tags"), "{t}");
    }
}

#[test]
fn field_named_tags_is_separate() {
    let c = |id| {
        conflict_of_lines(
            id,
            &[
                "CATEGORIES:home",
                "X-TWYDO-FIELD;X-NAME=Tags;X-PER=SERIES:one",
            ],
            &["X-TWYDO-FIELD;X-NAME=Tags;X-PER=SERIES:two"],
        )
    };
    let (_, t) = chooser(vec![c("c1"), c("c2")], 120, 30);
    let lines: Vec<&str> = t.lines().collect();
    let tags = lines
        .iter()
        .position(|l| l.contains("    Tags: only local #home"))
        .unwrap_or_else(|| panic!("{t}"));
    assert!(
        lines[tags + 1].contains("    Tags: local one · remote two"),
        "{t}"
    );
    assert!(t.contains("tags and 1 field differ"), "{t}");
}

#[test]
fn narrow_panel_counts_the_tag_line() {
    let fields: Vec<String> = (1..=20)
        .map(|i| format!("X-TWYDO-FIELD;X-NAME=Field{i:02};X-PER=SERIES:"))
        .collect();
    let side = |value: &str, tag: &str| {
        let mut lines: Vec<String> = fields.iter().map(|f| format!("{f}{value}")).collect();
        lines.push(format!("CATEGORIES:{tag}"));
        lines
    };
    let (local, remote) = (side("1", "home"), side("2", "work"));
    let c = |id| {
        conflict_of_lines(
            id,
            &local.iter().map(String::as_str).collect::<Vec<_>>(),
            &remote.iter().map(String::as_str).collect::<Vec<_>>(),
        )
    };
    let (_, t) = chooser(vec![c("c1"), c("c2")], 100, 24);
    assert!(
        t.contains("Tags: only local #home · only remote #work"),
        "{t}"
    );
    assert!(t.contains("Field16:"), "{t}");
    assert!(!t.contains("Field17:"), "{t}");
    assert!(t.contains("+ 4 more: tdo conflicts show c1"), "{t}");
    let (mut a, _) = chooser(vec![c("c1"), c("c2")], 100, 24);
    a.conflict_cursor = 1;
    let t = text(&render(&mut a, 100, 24));
    assert!(t.contains("+ 4 more: tdo conflicts show c2"), "{t}");
    let (_, t) = chooser(vec![c("c1"), c("c2")], 100, 60);
    assert!(t.contains("tags and 20 fields differ"), "{t}");

    // No room for any item: the tag line is one of those counted.
    let (_, t) = chooser(vec![c("c1")], 100, 7);
    assert!(!t.contains("Tags:"), "{t}");
    assert!(t.contains("+ 21 more: tdo conflicts show c1"), "{t}");
}

#[test]
fn card_without_tags_has_an_empty_tags_row() {
    let (_dir, mut a) = bill_app(MONTHLY);
    press(&mut a, 'i');
    let card = text(&render(&mut a, 120, 30));
    let row = row_with(&card, "│ │ Tags");
    assert!(row.contains("Tags    (none) "), "{card}");
    assert!(a.form.as_ref().unwrap().spots().contains(&Spot::Tags));
}

#[test]
fn an_empty_tags_row_hints_how_to_separate_names() {
    let (_dir, mut a) = bill_app(MONTHLY);
    press(&mut a, '#');
    let card = marked_text(&render(&mut a, 120, 30));
    let row = row_with(&card, "│ │ Tags");
    assert!(row.contains("Tags    [ ]  separated by commas"), "{card}");
    // Between Alert and Notes.
    let at = |s: &str| card.find(s).unwrap_or_else(|| panic!("{s}:\n{card}"));
    assert!(at("│ │ Alert ") < at("│ │ Tags "), "{card}");
    assert!(at("│ │ Tags ") < at("│ │ Notes "), "{card}");
    // Too narrow for the hint: it is left out, not wrapped.
    let narrow = text(&render(&mut a, 30, 30));
    assert!(narrow.contains("Tags"), "{narrow}");
    assert!(!narrow.contains("separated"), "{narrow}");
    press_key(&mut a, KeyCode::Tab, KeyModifiers::NONE);
    let card = text(&render(&mut a, 120, 30));
    assert!(
        row_with(&card, "│ │ Tags").contains("Tags    (none) "),
        "{card}"
    );
}

#[test]
fn a_very_short_card_keeps_the_focused_tags_row_in_sight() {
    let (_dir, mut a) = bill_app("CATEGORIES:home\r\n");
    press(&mut a, '#');
    for h in 6..=12 {
        let screen = marked_text(&render(&mut a, 120, h));
        assert!(screen.contains("home[ ]"), "height {h}:\n{screen}");
    }
}

#[test]
fn kept_tags_are_shown() {
    let (_dir, mut a) = bill_app("CATEGORIES:home,pay later,a\\,b,c\\,d e\r\n");
    press(&mut a, 'i');
    let card = text(&render(&mut a, 120, 30));
    let row = row_with(&card, "│ │ Tags");
    assert!(
        row.contains("Tags    home, pay later  #a,b #\"c,d e\""),
        "{card}"
    );
    let buf = render(&mut a, 120, 30);
    let y = (0..buf.area.height)
        .find(|&y| line(&buf, y).contains("│ │ Tags"))
        .unwrap();
    let x = (0..buf.area.width)
        .find(|&x| buf[(x, y)].symbol() == "#")
        .unwrap();
    assert!(buf[(x, y)].modifier.contains(Modifier::DIM));

    // With nothing else to show, there is no placeholder beside them.
    let (_dir, mut a) = bill_app("CATEGORIES:a\\,b\r\n");
    press(&mut a, 'i');
    let card = text(&render(&mut a, 120, 30));
    assert!(
        row_with(&card, "│ │ Tags").contains("Tags    #a,b "),
        "{card}"
    );
    press_key(&mut a, KeyCode::Esc, KeyModifiers::NONE);
    press(&mut a, '#');
    let card = marked_text(&render(&mut a, 120, 30));
    assert!(
        row_with(&card, "│ │ Tags").contains("Tags    [ ]  #a,b "),
        "{card}"
    );
}

#[test]
fn wide_tags_keep_the_cursor_in_view() {
    let long = "東京東京東京東京,買い物買い物買い物,garden-and-balcony-plants";
    let (_dir, mut a) = bill_app(&format!("CATEGORIES:{long},kept\\,one\r\n"));
    press(&mut a, '#');
    let card = marked_text(&render(&mut a, 60, 30));
    let row = row_with(&card, "Tags ");
    // A full row still says that there are more.
    assert!(row.contains("plants[ ]") && row.contains('…'), "{card}");
    assert!(!row.contains("#kept"), "{card}");
    // Home: the start is in view, and the kept tag is still the part that is cut.
    press_key(&mut a, KeyCode::Home, KeyModifiers::NONE);
    let card = marked_text(&render(&mut a, 60, 30));
    let row = row_with(&card, "Tags ");
    assert!(row.contains("[東]") && row.contains('…'), "{card}");
    // One cell of room is left beside the text: it takes the mark.
    let (_dir, mut a) = bill_app("CATEGORIES:home,kept\\,one\r\n");
    press(&mut a, '#');
    let width = (12..60).find(|&w| {
        let card = marked_text(&render(&mut a, w, 30));
        row_with(&card, "Tags ").contains("home[ ]  …")
    });
    assert!(width.is_some(), "no width shows the mark alone");
    // Room left after the text: the kept tag is cut to it.
    let (_dir, mut a) =
        bill_app("CATEGORIES:home,a-very-long-kept-tag-that\\,does-not-fit-here\r\n");
    press(&mut a, '#');
    let card = marked_text(&render(&mut a, 50, 30));
    let row = row_with(&card, "Tags ");
    assert!(
        row.contains("home[ ]  #a-very") && row.contains('…'),
        "{card}"
    );
}

/// The cells of the Tasks pane's row that shows `title`, one symbol each.
fn row_cells(a: &mut App, w: u16, title: &str) -> Vec<String> {
    let buf = render(a, w, 20);
    let (_, y) = find_in_tasks(&buf, title);
    let start = (1..w).find(|&x| buf[(x, 0)].symbol() == "╭").unwrap();
    let end = (start + 1..w)
        .find(|&x| buf[(x, 0)].symbol() == "╭")
        .unwrap_or(w);
    (start..end)
        .map(|x| buf[(x, y)].symbol().to_string())
        .collect()
}

/// What the row of `title` shows with its tags that it does not show without them: empty, or
/// whole tags in cells that were blank, two cells after the text before them. Everything else
/// is the same in both.
fn added_tags(a: &mut App, w: u16, title: &str) -> String {
    // The start of the title finds the row even when the title is cut.
    let needle: String = title.chars().take(7).collect();
    let with = row_cells(a, w, &needle);
    let task = a.snapshot.tasks.iter().position(|t| t.summary == title);
    let task = task.unwrap();
    let tags = std::mem::take(&mut a.snapshot.tasks[task].tags);
    let without = row_cells(a, w, &needle);
    a.snapshot.tasks[task].tags = tags;
    assert_eq!(with.len(), without.len());
    let changed: Vec<usize> = (0..with.len()).filter(|&x| with[x] != without[x]).collect();
    let (Some(&first), Some(&last)) = (changed.first(), changed.last()) else {
        return String::new();
    };
    let row = with.concat();
    for &x in &changed {
        assert_eq!(without[x], " ", "width {w}: {row}");
    }
    assert_eq!(with[first - 2..first], [" ", " "], "width {w}: {row}");
    assert_ne!(with[first - 3], " ", "width {w}: {row}");
    let mut out = String::new();
    let mut x = first;
    while x <= last {
        out.push_str(&with[x]);
        // A wide symbol covers the next cell.
        x += with[x].width().max(1);
    }
    // One blank cell stays free before the next column, beside that column's own gap.
    if with[x] != "│" {
        assert_eq!(with[x], " ", "width {w}: {row}");
        assert!(
            [" ", "│"].contains(&with[x + 1].as_str()),
            "width {w}: {row}"
        );
    }
    out
}

/// Every text [`added_tags`] gives over a range of terminal widths.
fn tags_by_width(a: &mut App, title: &str) -> BTreeSet<String> {
    (45..=108).map(|w| added_tags(a, w, title)).collect()
}

fn set(values: &[&str]) -> BTreeSet<String> {
    values.iter().map(|s| s.to_string()).collect()
}

const THREE_TAGS: &str = "CATEGORIES:home,pay later,urgent\r\n";

#[test]
fn row_shows_whole_tags_only() {
    for extra in ["", "DUE;VALUE=DATE:20261128\r\n"] {
        let (_dir, mut a) = bill_app(&format!(
            "CATEGORIES:household-expenses,pay later,urgent\r\n{extra}"
        ));
        assert_eq!(
            tags_by_width(&mut a, "Pay electricity"),
            set(&[
                "",
                "#household-expenses",
                "#household-expenses #\"pay later\"",
                "#household-expenses #\"pay later\" #urgent",
            ]),
            "{extra}"
        );
    }
    // A tag that does not fit hides the shorter ones after it.
    let (_dir, mut a) = bill_app(&format!("CATEGORIES:{},ok\r\n", "x".repeat(200)));
    assert_eq!(tags_by_width(&mut a, "Pay electricity"), set(&[""]));
}

#[test]
fn row_tags_are_dim_and_not_crossed_out() {
    let (_dir, mut a) = bill_app("CATEGORIES:home\r\nSTATUS:COMPLETED\r\n");
    a.view = View::Done;
    for (focus, dimmed) in [(Pane::Tasks, false), (Pane::Sidebar, true)] {
        a.focus = focus;
        let buf = render(&mut a, 100, 20);
        let (x, y) = find_in_tasks(&buf, "#home");
        let cell = &buf[(x, y)];
        assert_eq!(cell.modifier.contains(Modifier::DIM), dimmed, "{focus:?}");
        assert!(!cell.modifier.contains(Modifier::CROSSED_OUT));
    }
}

#[test]
fn tags_never_shorten_a_title() {
    let title = "Pay the electricity bill for the synthetic flat";
    let dir = vdir_with(&[(
        "bill.ics",
        &todo(
            "bill",
            title,
            &format!("{THREE_TAGS}DUE;VALUE=DATE:20261128\r\nRRULE:FREQ=MONTHLY\r\n"),
        ),
    )]);
    let mut a = App::new(snapshot_at(dir.path()), now());
    a.view = View::All;
    let mut shown = false;
    for w in 60..=160 {
        let cells = row_cells(&mut a, w, "Pay the").concat();
        let added = added_tags(&mut a, w, title);
        assert!(!cells.contains('…') || added.is_empty(), "{cells}");
        shown |= !added.is_empty();
    }
    assert!(shown, "no width shows a tag");
}

#[test]
fn queued_mark_and_parent_come_first() {
    let dir = vdir_with(&[
        (
            "p.ics",
            &todo("p", "Synthetic project", "STATUS:NEEDS-ACTION\r\n"),
        ),
        (
            "c.ics",
            &todo(
                "c",
                "Child",
                "RELATED-TO:p\r\nDUE;VALUE=DATE:20261104\r\nCATEGORIES:home\r\n",
            ),
        ),
    ]);
    let mut a = App::new(snapshot_at(dir.path()), now());
    let queued = a.snapshot.clone().with_pending(["c".to_string()].into());
    a.reload(queued);
    let mut shown = BTreeSet::new();
    for w in 60..=108 {
        let added = added_tags(&mut a, w, "Child");
        let row = row_cells(&mut a, w, "Child").concat();
        if !added.is_empty() {
            assert!(
                row.contains("Child (queued)  ↳ Synthetic project  #home"),
                "{row}"
            );
        }
        shown.insert(added);
    }
    assert_eq!(shown, set(&["", "#home"]));
}

#[test]
fn wide_and_emoji_tags_keep_the_date_column() {
    let (_dir, mut a) = bill_app(
        "CATEGORIES:漢字かな,❤\u{fe0f}❤\u{fe0f}❤\u{fe0f},☎\u{fe0f}\r\nDUE;VALUE=DATE:20261128\r\n",
    );
    // `added_tags` checks that no cell of the date moves.
    assert_eq!(
        tags_by_width(&mut a, "Pay electricity"),
        set(&[
            "",
            "#漢字かな",
            "#漢字かな #❤\u{fe0f}❤\u{fe0f}❤\u{fe0f}",
            "#漢字かな #❤\u{fe0f}❤\u{fe0f}❤\u{fe0f} #☎\u{fe0f}",
        ])
    );
}

#[test]
fn search_rows_drop_tags_before_the_list() {
    let mut a = app();
    found(&mut a, "pay");
    let rent = a
        .snapshot
        .tasks
        .iter_mut()
        .find(|t| t.summary == "Pay rent");
    rent.unwrap().tags = vec!["household-expenses-and-bills".into()];
    let mut seen = BTreeSet::new();
    for w in 60..=108 {
        // `added_tags` checks that the list's cells are the same with and without tags.
        let added = added_tags(&mut a, w, "Pay rent");
        let list = row_cells(&mut a, w, "Pay rent").concat().contains("Bills");
        seen.insert((list, added));
    }
    assert!(seen.contains(&(true, String::new())), "{seen:?}");
    assert!(
        seen.contains(&(true, "#household-expenses-and-bills".into())),
        "{seen:?}"
    );
}

#[test]
fn details_shows_all_tags() {
    let field = field_line("Tags", "SERIES", "a custom value");
    let (_dir, mut a) = bill_app(&format!(
        "{MONTHLY}DTSTART;VALUE=DATE:20261120\r\n{THREE_TAGS}{field}"
    ));
    let body = details_body(&mut a, 150);
    assert_eq!(
        &body[5..8],
        [
            "Start   20 Nov",
            "Tags    #home #\"pay later\" #urgent",
            "Tags    a custom value",
        ],
        "{body:#?}"
    );
    // A narrow pane wraps the line: no tag is left out.
    let narrow = details_body(&mut a, 110).join(" ");
    for tag in ["#home", "#\"pay later\"", "#urgent"] {
        assert!(narrow.contains(tag), "{narrow}");
    }
    let many: Vec<String> = (0..12).map(|i| format!("tag{i:02}")).collect();
    let (_dir, mut a) = bill_app(&format!("CATEGORIES:{}\r\n", many.join(",")));
    let body = details_body(&mut a, 110).join(" ");
    assert!(
        many.iter().all(|t| body.contains(&format!("#{t}"))),
        "{body}"
    );

    let (_dir, mut a) = bill_app("");
    let body = details_body(&mut a, 150);
    assert!(!body.iter().any(|l| l.starts_with("Tags")), "{body:#?}");
}

/// Tasks with these tags, "bill" with the first ones under the cursor.
fn tag_app(tasks: &[&str]) -> (tempfile::TempDir, App) {
    let files: Vec<(String, String)> = tasks
        .iter()
        .enumerate()
        .map(|(i, tags)| {
            let line = match *tags {
                "" => String::new(),
                t => format!("CATEGORIES:{t}\r\n"),
            };
            let due = format!("DUE;VALUE=DATE:202611{:02}\r\n", 10 + i);
            (
                format!("t{i}.ics"),
                todo(&format!("t{i}"), &format!("Task {i}"), &(due + &line)),
            )
        })
        .collect();
    let files: Vec<(&str, &str)> = files
        .iter()
        .map(|(n, c)| (n.as_str(), c.as_str()))
        .collect();
    let dir = vdir_with(&files);
    let mut a = App::new(snapshot_at(dir.path()), now());
    a.view = View::All;
    (dir, a)
}

const PAYS: [&str; 4] = ["", "pay later,parents", "pay later,Paid", "home"];

/// The line under the card's Tags row.
fn card_hint(screen: &str) -> String {
    hint_below(screen, "│ │ Tags")
}

/// The line under the card's row that starts with `label`.
fn hint_below(screen: &str, label: &str) -> String {
    let rows: Vec<&str> = screen.lines().collect();
    let at = rows.iter().position(|l| l.contains(label)).unwrap();
    let inside = rows[at + 1].split("│ │").nth(1).unwrap();
    inside
        .split("│ │")
        .next()
        .unwrap()
        .split(" │")
        .next()
        .unwrap()
        .trim()
        .to_string()
}

fn tab(a: &mut App) {
    press_key(a, KeyCode::Tab, KeyModifiers::NONE);
}

fn tags_text(a: &App) -> String {
    a.form.as_ref().unwrap().tags.text.clone()
}

fn spot(a: &App) -> Spot {
    a.form.as_ref().unwrap().spot()
}

#[test]
fn the_tags_row_lists_existing_tags_and_tab_completes_one() {
    let (_dir, mut a) = tag_app(&PAYS);
    press(&mut a, '#');
    let t = text(&render(&mut a, 120, 30));
    assert_eq!(card_hint(&t), "pay later, home, Paid, parents", "{t}");
    assert!(t.contains("Ctrl-s save · Tab next"), "{t}");

    type_keys(&mut a, "home, pa");
    let t = text(&render(&mut a, 120, 30));
    let hint = card_hint(&t);
    assert!(
        hint.starts_with("pay later, Paid, parents ") && hint.ends_with(" Tab"),
        "{t}"
    );
    assert!(t.contains("Ctrl-s save · Tab complete"), "{t}");
    assert!(t.lines().last().unwrap().contains("Tab complete"), "{t}");

    tab(&mut a);
    assert_eq!(tags_text(&a), "home, pay later");
    assert_eq!(spot(&a), Spot::Tags);
    let t = marked_text(&render(&mut a, 120, 30));
    assert!(t.contains("home, pay later[ ]"), "{t}");
    assert_eq!(card_hint(&t), "", "{t}");
    assert!(t.contains("Tab next"), "{t}");
    // The name is whole now, so Tab goes on.
    tab(&mut a);
    assert_ne!(spot(&a), Spot::Tags);
    assert_eq!(tags_text(&a), "home, pay later");
}

#[test]
fn tab_completes_the_name_the_cursor_is_in() {
    let (_dir, mut a) = tag_app(&PAYS);
    press(&mut a, '#');
    type_keys(&mut a, "par, x");
    for _ in 0..4 {
        press_key(&mut a, KeyCode::Left, KeyModifiers::NONE);
    }
    render(&mut a, 120, 30);
    tab(&mut a);
    assert_eq!(tags_text(&a), "parents, x");
    press(&mut a, '!');
    assert_eq!(tags_text(&a), "parents!, x");
}

#[test]
fn the_tags_row_says_when_a_name_is_new() {
    let (_dir, mut a) = tag_app(&PAYS);
    press(&mut a, '#');
    type_keys(&mut a, "pya");
    assert_eq!(card_hint(&text(&render(&mut a, 120, 30))), "new tag");
    tab(&mut a);
    assert_eq!(
        (tags_text(&a).as_str(), spot(&a) == Spot::Tags),
        ("pya", false)
    );

    let (_dir, mut a) = tag_app(&[""]);
    press(&mut a, '#');
    assert_eq!(card_hint(&text(&render(&mut a, 120, 30))), "no tags yet");
}

#[test]
fn enter_saves_a_part_of_a_tag_as_typed() {
    let (_dir, mut a) = tag_app(&PAYS);
    press(&mut a, '#');
    type_keys(&mut a, "pay");
    render(&mut a, 120, 30);
    let o = a.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert!(
        format!("{o:?}").contains("AddTag { name: \"pay\" }"),
        "{o:?}"
    );
}

#[test]
fn the_card_keeps_its_height_while_a_tag_is_typed() {
    let (_dir, mut a) = tag_app(&PAYS);
    press(&mut a, '#');
    let bottom = |a: &mut App| {
        let t = text(&render(a, 120, 30));
        t.lines().position(|l| l.contains("Ctrl-s save")).unwrap()
    };
    let at = bottom(&mut a);
    for c in "pay later, zz".chars() {
        press(&mut a, c);
        assert_eq!(bottom(&mut a), at, "after {c:?}");
    }
}

#[test]
fn tab_completes_only_a_tag_the_last_frame_showed_whole() {
    let (_dir, mut a) = tag_app(&["", "payment for the garden east"]);
    press(&mut a, '#');
    type_keys(&mut a, "pay");
    for (w, h) in [
        (120, 30),
        (60, 30),
        (40, 30),
        (24, 30),
        (120, 12),
        (120, 8),
        (120, 5),
        (120, 4),
    ] {
        let t = text(&render(&mut a, w, h));
        let whole = t.contains("payment for the garden east");
        let marked = t
            .lines()
            .any(|l| l.contains("payment") && l.contains(" Tab "));
        assert_eq!(whole, marked, "{w}x{h}:\n{t}");
        let mut b = a.form.clone().unwrap();
        std::mem::swap(a.form.as_mut().unwrap(), &mut b);
        tab(&mut a);
        let done = tags_text(&a) == "payment for the garden east";
        assert_eq!(done, whole, "{w}x{h}:\n{t}");
        assert_eq!(spot(&a) == Spot::Tags, whole, "{w}x{h}");
        a.form = Some(b);
        a.form.as_mut().unwrap().set_spot(Spot::Tags);
    }
}

#[test]
fn a_text_changed_since_the_last_frame_is_not_completed() {
    let (_dir, mut a) = tag_app(&PAYS);
    press(&mut a, '#');
    type_keys(&mut a, "pa");
    render(&mut a, 120, 30);
    press(&mut a, 'r');
    tab(&mut a);
    assert_eq!(
        (tags_text(&a).as_str(), spot(&a) == Spot::Tags),
        ("par", false)
    );
}

#[test]
fn the_query_line_lists_tags_with_counts_and_tab_completes_one() {
    let (_dir, mut a) = tag_app(&PAYS);
    typing(&mut a, "is:open #");
    let rows = tasks_rows(&render(&mut a, 120, 30));
    assert_eq!(
        rows[1].trim(),
        "#\"pay later\" 2 · #home 1 · #Paid 1 · #parents 1",
        "{rows:#?}"
    );
    tab(&mut a);
    assert_eq!(a.query.text, "is:open #");

    type_keys(&mut a, "pa");
    let rows = tasks_rows(&render(&mut a, 120, 30));
    assert!(
        rows[1].contains("  #\"pay later\" 2 · #Paid 1"),
        "{rows:#?}"
    );
    assert!(rows[1].ends_with(" Tab"), "{rows:#?}");
    tab(&mut a);
    assert_eq!(a.query.text, "is:open #\"pay later\"");
    assert_eq!((a.mode, a.query.error.as_deref()), (Mode::Query, None));
    let t = text(&render(&mut a, 120, 30));
    assert!(
        t.contains("Task 1") && t.contains("Task 2") && !t.contains("Task 3"),
        "{t}"
    );
    // Whole: nothing to list, and Tab does nothing.
    let rows = tasks_rows(&render(&mut a, 120, 30));
    assert_eq!(rows[1], "", "{rows:#?}");
    tab(&mut a);
    assert_eq!(a.query.text, "is:open #\"pay later\"");
}

#[test]
fn a_query_without_a_tag_to_offer_keeps_its_notice_or_error() {
    let (_dir, mut a) = tag_app(&PAYS);
    typing(&mut a, "#pya");
    let rows = tasks_rows(&render(&mut a, 120, 30));
    assert!(
        rows[1].contains("no task has a tag named \"pya\""),
        "{rows:#?}"
    );
    typing(&mut a, "tag:none");
    let rows = tasks_rows(&render(&mut a, 120, 30));
    assert_eq!(rows[1], "", "{rows:#?}");
    // Once the cursor leaves the term, its error is back.
    typing(&mut a, "is:open # ");
    let rows = tasks_rows(&render(&mut a, 120, 30));
    assert!(rows[1].contains("# needs a tag name"), "{rows:#?}");
    // A line that has lost the keys shows no hint.
    typing(&mut a, "#pa");
    hit(&mut a, KeyCode::Enter);
    let rows = tasks_rows(&render(&mut a, 120, 30));
    assert!(
        rows[1].contains("no task has a tag named \"pa\""),
        "{rows:#?}"
    );
}

#[test]
fn a_pane_without_the_line_under_the_query_completes_nothing() {
    let (_dir, mut a) = tag_app(&PAYS);
    typing(&mut a, "#pa");
    let t = text(&render(&mut a, 120, 6));
    assert!(!t.contains("#Paid"), "{t}");
    tab(&mut a);
    assert_eq!(a.query.text, "#pa");
}

#[test]
fn the_footer_says_what_tab_does_at_any_width() {
    let (_dir, mut a) = tag_app(&PAYS);
    press(&mut a, '#');
    type_keys(&mut a, "pai");
    for w in 20..=130 {
        let t = text(&render(&mut a, w, 30));
        let mut b = a.form.clone().unwrap();
        tab(&mut a);
        let done = tags_text(&a) == "Paid";
        std::mem::swap(a.form.as_mut().unwrap(), &mut b);
        let footer = t.lines().find(|l| l.contains("╰ ") && l.contains("Tab "));
        let says = footer.is_some_and(|l| l.contains("Tab complete"));
        assert_eq!(done, says, "{w}:\n{t}");
    }
}

#[test]
fn a_tag_with_a_dot_does_not_look_like_two() {
    let shown = |tags: &[&str]| {
        let (dir, mut a) = tag_app(tags);
        press(&mut a, '#');
        type_keys(&mut a, "pa");
        let hint = card_hint(&text(&render(&mut a, 120, 30)));
        drop(dir);
        hint
    };
    let one = shown(&["", "paid · parents"]);
    let two = shown(&["", "paid,parents"]);
    assert!(one.starts_with("paid · parents "), "{one}");
    assert!(two.starts_with("paid, parents "), "{two}");
}
