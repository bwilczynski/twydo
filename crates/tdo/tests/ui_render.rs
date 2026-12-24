//! TUI rendering into a `TestBackend`. All content is synthetic.

mod common;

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
use tdo::form::Field;
use tdo::ui::draw;
use twydo_core::config::{Config, ListPrefs, Sort, SortField};
use twydo_core::views::{NEXT_7_DAYS, Snapshot, View, counts};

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
    assert!(t.contains("reorder nested items"), "{t}");
    assert!(t.contains("toggle done"), "{t}");
}

#[test]
fn help_lists_new_keys() {
    let mut a = app();
    a.show_help = true;
    let t = text(&render(&mut a, 120, 40));
    for key in ["o  O", "a ", "ct  cp  cc", "r "] {
        assert!(t.contains(key), "help lacks {key:?}: {t}");
    }
    assert!(t.contains("new task below / above"), "{t}");
    assert!(t.contains("add items to a project or checklist"), "{t}");
    assert!(t.contains("change type"), "{t}");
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
        };
        let y = lines
            .iter()
            .position(|l| l.trim_start_matches(['▌', '◷', ' ']).starts_with(&name))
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
        let marker = (0..x)
            .find(|&col| buf[(col, y)].symbol() == "›")
            .expect("selected task marker");
        assert_eq!(
            buf[(marker, y)].modifier.contains(Modifier::DIM),
            pane != Pane::Tasks
        );
        let bar = (marker + 1..x)
            .find(|&col| buf[(col, y)].symbol() == "▌")
            .unwrap();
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
            assert!(line(&buf, 29).contains("Tasks · "));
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
    press_key(&mut a, KeyCode::BackTab, none);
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
    for (w, h) in [(44, 24), (59, 24), (120, 16), (44, 14), (30, 12), (120, 9)] {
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
    let t = text(&render(&mut a, 120, 10));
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
    assert!(t.contains("Enter: collapse"), "{t}");
    a.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    let t = details_lines(&render(&mut a, 140, 30)).join("\n");
    assert!(t.contains("Enter: expand"), "{t}");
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
    a.write_finished(Ok("added".into()));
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
fn completed_children_show_parent_context_in_all_and_ordinary_lists() {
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
        let (_, y) = find_in_tasks(&buf, "Done child");
        assert!(line(&buf, y).contains("↳ Parent"), "{}", line(&buf, y));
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
        "│─ Lists ──────────────││                                                        ││ Repeat  Monthly on the 28th        │",
        "│▌ synthetic          1││                                                        ││ Alert   1 d before due             │",
        "│                      ││                                                        ││                                    │",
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
        " NORMAL  Tasks · j/k move  x done  t today  ] +1d  o new  / search  : cmd  ? help                                All·1/1",
    ]
    .join("\n");
    assert_eq!(before, pane, "{before}");
    let edit = [
        "╭ Views ───────────────╮╭ All ───────────────────────────────────────────────────╮╭ Details ───────────────────────────╮",
        "│  Today               ││ NEXT 30 DAYS                                         1 ││ Synthetic bill                     │",
        "│  Next 7 Days         ││ ╭────────────────────────────────────────────────────╮ ││                                    │",
        "│◷ All                1││ │ Synthetic bill                                     │ ││ List    synthetic                  │",
        "│  Done                ││ │ ▌synthetic ▸                                       │ ││ Due     28 Nov                     │",
        "│─ Lists ──────────────││ │ Due     2026-11-28  → Sat 28 Nov                   │ ││ Repeat  Monthly on the 28th        │",
        "│▌ synthetic          1││ │ Start   —                                          │ ││ Alert   1 d before due             │",
        "│                      ││ │ Repeat  —                                          │ ││                                    │",
        "│                      ││ │         → Monthly on the 28th · from due date      │ ││ ── Notes ──                        │",
        "│                      ││ │         (kept)                                     │ ││ Synthetic note                     │",
        "│                      ││ │ Alert   1d  → 1 d before due                       │ ││                                    │",
        "│                      ││ │ Notes   Synthetic note                             │ ││                                    │",
        "│                      ││ ╰ Ctrl-s save · Tab next · Esc cancel ───────────────╯ ││                                    │",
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
        assert!(!panes.contains('['), "{shown}");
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
    // Tab from Alert: onto the first row.
    press(&mut a, KeyCode::BackTab);
    let status = status_of(&mut a, 120);
    assert!(status.contains("? format help"), "on Alert: {status}");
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
