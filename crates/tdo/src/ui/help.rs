//! The Help overlay: the keys by where they work, the focused pane first, then the commands.

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Clear, Paragraph};
use unicode_width::UnicodeWidthStr;

use super::card::wrap;
use super::{dim, overlay_rect, pad, theme};
use crate::app::{App, Pane, command_help, numbered_help};

const WIDTH: u16 = 78;
/// The column of the keys; longer ones take a line of their own.
const KEYS: usize = 21;
/// The least room for a description beside its keys; with less it goes below them.
const LEAST_TEXT: usize = 24;
const INDENT: usize = 2;

/// The bottom border: the first that fits.
const SCROLL_HINTS: [&str; 5] = [
    " ?/Esc close · j/k scroll · Ctrl-d/u half page · gg/G top/bottom ",
    " ?/Esc close · j/k scroll · Ctrl-d/u · gg/G ",
    " ?/Esc close · j/k scroll ",
    " ?/Esc  j/k ",
    "?/Esc j/k",
];
const CLOSE_HINTS: &str = " ?/Esc close ";

type Entry = (&'static str, &'static str);

const SIDEBAR: &[Entry] = &[
    (
        "j/k  gg/G  Ctrl-d/u",
        "move, and open what is under the cursor",
    ),
    ("Enter  l", "go to its tasks"),
    ("/", "find an entry (Enter opens, Esc back)"),
    ("o", "new list"),
    ("i", "edit the list or filter"),
    ("dd", "delete the list or filter; Esc drops one d"),
    ("m", "move the list or filter within its heading"),
];

const TASKS: &[Entry] = &[
    ("j/k  gg/G  Ctrl-d/u", "move"),
    (
        "Enter",
        "expand/collapse a parent (not under /); edit others",
    ),
    (
        "i",
        "edit card (Tab fields, Enter save; ? formats of dates, repeat and alert)",
    ),
    ("r", "card on the Repeat field"),
    ("A", "card on the Alert field"),
    ("D  S", "card on the Due / Start field"),
    ("e", "edit notes in $EDITOR, then save on the card"),
    ("F", "card on the first this-time field"),
    ("#", "card on the Tags row; marked: add and remove tags"),
    ("Space", "mark or unmark for m and #, and move down"),
    (
        "Ctrl-a",
        "mark all open tasks in the view; if all are, the closed ones",
    ),
    ("x", "toggle done"),
    ("X", "cancel: not needed; a repeating task skips this one"),
    ("o  O", "new task below / above (Enter save, Tab card)"),
    ("a", "add a subtask"),
    ("c", "clone: a new open task with its subtasks"),
    ("dd", "delete; Esc drops one d"),
    ("t  T", "due today / tomorrow, this one only"),
    ("]  [  }  {", "due +1/-1 day, +1/-1 week, this one only"),
    (
        "m",
        "move it, or the marked ones, to a list or parent (type to filter, / first for j k)",
    ),
    ("J  K", "reorder subtasks down/up"),
    (">>  <<", "indent / outdent, in a list"),
    (
        "/",
        "filter this view, subtasks too (Enter keep, Esc clear)",
    ),
    (
        "gf",
        "go to the task's list; if the line offers a task, to that",
    ),
];

const DETAILS: &[Entry] = &[
    ("j/k  gg/G  Ctrl-d/u", "scroll"),
    (
        "the keys of Tasks",
        "act on the task shown, but for J K >> <<",
    ),
];

const ANYWHERE: &[Entry] = &[
    ("h/l  Tab  Shift-Tab", "focus pane; Shift-Tab goes back"),
    ("↑ ↓ ← →", "as k j h l in the panes"),
    // Filled in from the table of the number keys.
    (NUMBERS, ""),
    ("f", "search all tasks; on a filter, with its query"),
    ("Ctrl-o", "back to where gf was pressed"),
    ("Ctrl-s in Search", "save the search as a filter"),
    ("u  Ctrl-r", "undo / redo"),
    (":", "type a command"),
    ("?", "this help"),
    (
        "Esc",
        "close a panel, else clear message, marks, then filter",
    ),
    ("q  Ctrl-c", "quit"),
];
const NUMBERS: &str = "0-9";

/// The headings with their keys, in the order shown.
fn sections(app: &App) -> Vec<(&'static str, Vec<(String, String)>)> {
    let mut panes = [
        (Pane::Tasks, "TASKS", TASKS),
        (Pane::Sidebar, "SIDEBAR", SIDEBAR),
        (Pane::Details, "DETAILS", DETAILS),
    ];
    // Stable: the others keep their order.
    panes.sort_by_key(|(pane, ..)| *pane != app.focus);
    let entry = |(keys, what): &Entry| match *keys {
        NUMBERS => numbered_help(&app.snapshot),
        _ => (keys.to_string(), what.to_string()),
    };
    panes
        .iter()
        .map(|(_, heading, entries)| (*heading, *entries))
        .chain([("ANYWHERE", ANYWHERE)])
        .map(|(heading, entries)| (heading, entries.iter().map(entry).collect()))
        .chain([("COMMANDS", command_help())])
        .collect()
}

fn lines(app: &App, width: usize) -> Vec<Line<'static>> {
    let mut out = Vec::new();
    for (heading, entries) in sections(app) {
        if !out.is_empty() {
            out.push(Line::default());
        }
        for l in wrap(heading, width) {
            out.push(Line::styled(l, theme::heading(true)));
        }
        for (keys, what) in entries {
            entry_lines(&mut out, &keys, &what, width);
        }
    }
    out
}

fn entry_lines(out: &mut Vec<Line<'static>>, keys: &str, what: &str, width: usize) {
    let beside = width >= KEYS + LEAST_TEXT;
    let column = if beside { KEYS } else { INDENT };
    let mut text = wrap(what, width.saturating_sub(column)).into_iter();
    if beside && keys.width() < KEYS {
        out.push(Line::from(vec![
            Span::styled(pad(keys, KEYS), theme::accent()),
            Span::raw(text.next().unwrap_or_default()),
        ]));
    } else if keys.width() <= width {
        out.push(Line::styled(keys.to_string(), theme::accent()));
    } else {
        out.extend(
            wrap(keys, width)
                .into_iter()
                .map(|l| Line::styled(l, theme::accent())),
        );
    }
    out.extend(text.map(|l| Line::raw(format!("{}{l}", " ".repeat(column)))));
}

pub(super) fn render(f: &mut Frame, area: Rect, app: &App) {
    let width = WIDTH.min(area.width.saturating_sub(2));
    let lines = lines(app, usize::from(width.saturating_sub(2)));
    let total = lines.len().min(usize::from(u16::MAX) - 2) as u16;
    let rect = overlay_rect(area, WIDTH, total + 2);
    let room = rect.height.saturating_sub(2);
    // Without a row for the text there is nothing to scroll; the place is kept.
    let max = if room == 0 {
        0
    } else {
        total.saturating_sub(room)
    };
    app.help_max.set(max);
    app.help_room.set(room);
    let from = app.help_scroll.get().min(max);
    if room > 0 {
        app.help_scroll.set(from);
    }
    let fits = |h: &&str| h.width() <= usize::from(width.saturating_sub(2));
    let hints = SCROLL_HINTS.into_iter().find(fits).unwrap_or("Esc");
    let mut block = Block::bordered()
        .border_type(BorderType::Rounded)
        .title(" Help ");
    block = if max > 0 {
        let shown = format!(" {}-{} of {total} ", from + 1, from + room);
        block
            .title_top(Line::styled(shown, dim()).right_aligned())
            .title_bottom(hints)
    } else {
        block.title_bottom(CLOSE_HINTS)
    };
    f.render_widget(Clear, rect);
    f.render_widget(Paragraph::new(lines).scroll((from, 0)).block(block), rect);
}
