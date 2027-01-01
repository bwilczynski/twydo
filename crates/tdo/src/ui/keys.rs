//! The status line's key hints in the task panes: the keys that work on the selected task,
//! as many as fit.

use twydo_core::model::Status;
use twydo_core::own::skips;
use twydo_core::views::View;

use super::status::cells;
use crate::app::{App, Pane};

const GAP: &str = "  ";

/// A key and what it does. When the line is short, the lowest `rank` goes first.
struct Hint {
    text: &'static str,
    rank: u8,
}

/// The hints in `room` cells, in the order they read.
pub(super) fn task_hints(app: &App, room: usize) -> String {
    let marked = app.marked().len();
    if marked > 0 {
        return marked_hints(app, marked, room);
    }
    let mut hints = Vec::new();
    let mut add = |text, rank| hints.push(Hint { text, rank });
    add("j/k move", 1);
    let selected = app.selected();
    if let Some(i) = selected.filter(|&i| !app.snapshot.children(i).is_empty()) {
        // A parent whose subtasks are rows of their own does not open.
        if let Some(open) = app.family_open(i) {
            add(
                if open {
                    "Enter collapse"
                } else {
                    "Enter expand"
                },
                9,
            );
        }
        if app.snapshot.family(i).is_some_and(|f| f.addable) {
            add("a subtask", 8);
        }
    }
    let skippable = selected.is_some_and(|i| {
        let t = &app.snapshot.tasks[i];
        t.status == Status::Open
            && t.blocked.is_none()
            && skips(&app.snapshot, &t.uid, app.now.to_utc())
    });
    if skippable {
        add("X skip", 10);
    }
    // The keys that write the selected task: none without one, or on a read-only one.
    let task = selected
        .map(|i| &app.snapshot.tasks[i])
        .filter(|t| t.blocked.is_none());
    if let Some(t) = task {
        let closed = t.status != Status::Open;
        add(if closed { "x reopen" } else { "x done" }, 7);
    }
    if app.view == View::Search {
        add("o new", 4);
        add("f query", 5);
        if !app.query.text.trim().is_empty() && app.query.error.is_none() {
            add("^s save", 2);
        }
    } else {
        if task.is_some() {
            add("t today", 2);
            add("] +1d", 0);
        }
        add("o new", 4);
    }
    add("/ filter", 6);
    // On a saved filter `f` opens its query.
    match app.view {
        View::Search => {}
        View::Filter(_) => add("f query", 5),
        _ => add("f search all", 5),
    }
    if app.can_go_back() {
        add("^o back", 8);
    }
    add(": cmd", 3);
    add("? help", 11);
    fit(hints, room)
}

/// The keys that work on the `marked` tasks.
fn marked_hints(app: &App, marked: usize, room: usize) -> String {
    let start = format!("{marked} marked   ");
    let mut hints = vec![
        Hint {
            text: "m move",
            rank: 2,
        },
        Hint {
            text: "# tags",
            rank: 1,
        },
    ];
    if app.focus == Pane::Tasks && !app.rows_hidden.get() {
        let left = app.to_mark();
        let text = match (left.open.new.is_empty(), left.closed.new.is_empty()) {
            (false, _) => Some("^a all open"),
            (true, false) => Some("^a add closed"),
            (true, true) => None,
        };
        hints.extend(text.map(|text| Hint { text, rank: 0 }));
    }
    hints.push(Hint {
        text: "Esc clear",
        rank: 3,
    });
    let keys = fit(hints, room.saturating_sub(cells(&start)));
    format!("{start}{keys}")
}

fn fit(mut hints: Vec<Hint>, room: usize) -> String {
    loop {
        let line = hints.iter().map(|h| h.text).collect::<Vec<_>>().join(GAP);
        let lowest = hints.iter().enumerate().min_by_key(|(_, h)| h.rank);
        match lowest {
            Some((i, _)) if cells(&line) > room => {
                hints.remove(i);
            }
            _ => return line,
        }
    }
}
