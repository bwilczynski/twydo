//! Right pane: the selected task's list, dates, repeat, alerts, warnings, its tasks (on a
//! parent) and notes.

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Padding, Paragraph, Wrap};
use twydo_core::config::StorageFormat;
use twydo_core::details::{alert_lines, repeat_text_in, subtask_count};
use twydo_core::format::relative_date;
use twydo_core::model::Status;
use twydo_core::views::{compare_items, nested_count};

use twydo_core::model::TaskKind;

use super::tasks::{glyph, shown_kind, type_mark};
use super::{dim, list_name, pane_block, theme};
use crate::app::{App, Pane};

fn field(label: &str, value: String) -> Line<'static> {
    Line::from(vec![
        Span::styled(format!("{label:<8}"), dim()),
        Span::raw(value),
    ])
}

pub fn render(f: &mut Frame, area: Rect, app: &App) {
    let block = pane_block("Details".into(), app, Pane::Details).padding(Padding::horizontal(1));
    let inner = block.inner(area);
    f.render_widget(block, area);
    let Some(idx) = app.selected() else {
        f.render_widget(
            Paragraph::new(Line::styled("No task selected", dim())),
            inner,
        );
        return;
    };
    let t = &app.snapshot.tasks[idx];
    let tz = app.snapshot.tz();
    let yellow = theme::warning();

    let new = app.snapshot.storage_format() == StorageFormat::New;
    let mut lines = vec![
        Line::styled(t.summary.clone(), Style::new().add_modifier(Modifier::BOLD)),
        Line::raw(""),
        field("List", list_name(&app.snapshot, &t.collection)),
    ];
    // The new format has no task types.
    if !new {
        lines.push(field(
            "Type",
            match shown_kind(app, idx) {
                TaskKind::Task => "Task",
                TaskKind::Project => "Project",
                TaskKind::Checklist => "Checklist",
            }
            .into(),
        ));
    }
    if let Some((done, total)) = subtask_count(&app.snapshot, idx) {
        lines.push(Line::from(vec![
            Span::styled("Subtasks ", dim()),
            Span::raw(format!("{done}/{total}")),
        ]));
    }
    if let Some(d) = &t.due {
        lines.push(field("Due", relative_date(d, app.now)));
    }
    if let Some(text) = repeat_text_in(t, tz, app.snapshot.storage_format()) {
        lines.push(field("Repeat", text));
    }
    for (i, a) in alert_lines(t, tz, app.snapshot.storage_format())
        .into_iter()
        .enumerate()
    {
        lines.push(field(if i == 0 { "Alert" } else { "" }, a));
    }
    if let Some(s) = &t.start {
        lines.push(field("Start", relative_date(s, app.now)));
    }
    for w in &t.warnings {
        lines.push(Line::styled(format!("! {w}"), yellow));
    }
    if let Some(b) = &t.blocked {
        lines.push(Line::styled(
            if new {
                crate::app::read_only(b)
            } else {
                format!("! {b}")
            },
            yellow,
        ));
    }
    if let Some(c) = app.conflict_for(&t.uid) {
        lines.push(Line::styled(
            format!(
                "! conflict: {} — :conflicts",
                super::conflicts::kind_words(c.kind)
            ),
            yellow,
        ));
    }
    lines.extend(children(app, idx));
    if let Some(notes) = t.description.as_deref().filter(|n| !n.trim().is_empty()) {
        lines.push(Line::raw(""));
        lines.push(Line::styled("── Notes ──", dim()));
        lines.extend(notes.lines().map(|l| Line::raw(l.to_string())));
    }
    let page = Paragraph::new(lines).wrap(Wrap { trim: false });
    let rows = page.line_count(inner.width);
    app.details_max.set(
        rows.saturating_sub(inner.height as usize)
            .min(u16::MAX as usize) as u16,
    );
    f.render_widget(page.scroll((app.details_offset(), 0)), inner);
}

/// A parent's tasks: the open ones in sibling order, then how many are done, then how to
/// show or hide them in the view when Enter would change it. Nothing for a task without children.
fn children(app: &App, idx: usize) -> Vec<Line<'static>> {
    let snap = &app.snapshot;
    let kids = snap.children(idx);
    if kids.is_empty() {
        return Vec::new();
    }
    let (mut open, done): (Vec<usize>, Vec<usize>) = kids
        .iter()
        .partition(|&&c| !matches!(snap.tasks[c].status, Status::Completed | Status::Cancelled));
    open.sort_by(|&a, &b| compare_items(snap, app.now.timezone(), a, b));
    let mut lines = vec![
        Line::raw(""),
        Line::styled(format!("── Tasks ({} open) ──", open.len()), dim()),
    ];
    for c in open {
        let t = &snap.tasks[c];
        let mark = match type_mark(app, c) {
            "" => String::new(),
            m => format!("{m} "),
        };
        let mut spans = vec![Span::raw(format!("{} {mark}{}", glyph(app, c), t.summary))];
        if let Some(d) = &t.due {
            spans.push(Span::styled(
                format!("  {}", relative_date(d, app.now)),
                dim(),
            ));
        }
        lines.push(Line::from(spans));
    }
    // On the new format the count matches `Subtasks d/n`: no completed copies, no cancelled.
    let done = if snap.storage_format() == StorageFormat::New {
        done.iter()
            .filter(|&&c| {
                snap.tasks[c].copy_of.is_none() && snap.tasks[c].status == Status::Completed
            })
            .count()
    } else {
        done.len()
    };
    if done > 0 {
        lines.push(Line::styled(format!("+ {done} completed"), dim()));
    }
    // Nothing to expand when every task is a row of its own here (or none belongs here).
    if nested_count(snap, &app.view, app.now, idx) > 0 {
        let verb = if app.expansion.is_open(snap, &app.view, idx) {
            "collapse"
        } else {
            "expand"
        };
        lines.push(Line::styled(format!("Enter: {verb}"), dim()));
    }
    lines
}
