//! Right pane: the selected task's list, completion time, dates, repeat, alerts, tags, custom
//! fields, warnings, its tasks (on a parent) and notes.

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Padding, Paragraph, Wrap};
use twydo_core::details::{alert_lines, repeat_text, repeats, series_text, subtask_count};
use twydo_core::format::{past_date, relative_date};
use twydo_core::ical::value::IcalDateTime;
use twydo_core::model::fields::{CustomField, Per, Unclear};
use twydo_core::model::tags::shown;
use twydo_core::model::{Status, Task};
use twydo_core::views::compare_items;
use unicode_width::UnicodeWidthStr;

use super::conflicts::shown_name;
use super::tasks::{glyph, type_mark};
use super::{NO_DUE, dim, flatten, label_column, list_name, pad, pane_block, theme, truncate};
use crate::app::{App, Draft, Pane, Unread};
use crate::form::Field;

fn field(label: &str, value: String, column: usize) -> Line<'static> {
    Line::from(vec![
        Span::styled(pad(label, column), dim()),
        Span::raw(value),
    ])
}

/// A custom field in one line of `width` cells: only the value is cut.
fn custom_field(f: &CustomField, repeats: bool, column: usize, width: usize) -> Line<'static> {
    let value = match &f.value {
        None => Unclear::Kind.words(),
        Some(v) if v.is_empty() => "—",
        Some(v) => v,
    };
    let once = (repeats && f.per == Some(Per::Occurrence)).then(|| Per::Occurrence.words());
    // An unknown kind is already the value.
    let mark = f
        .unclear
        .filter(|u| *u != Unclear::Kind)
        .map(Unclear::words);
    let room = width.saturating_sub(column);
    let mut notes: Vec<String> = [once, mark]
        .into_iter()
        .flatten()
        .map(|n| format!(" · {n}"))
        .collect();
    // A narrow pane has no room for both: the flaw is the one to see.
    if notes.len() > 1 && notes.iter().map(|n| n.width()).sum::<usize>() > room {
        notes.remove(0);
    }
    let notes = notes.concat();
    // The value keeps a cell, or a filled field would look empty: the label gives way.
    let label = column.min(width.saturating_sub(notes.width() + 1));
    let longest = column.saturating_sub(2).min(label.saturating_sub(1));
    let name = truncate(shown_name(&f.name), longest);
    let room = width.saturating_sub(label + notes.width());
    let mut line = field(&name, truncate(value, room), label);
    line.spans.push(Span::styled(notes, dim()));
    line
}

pub fn render(f: &mut Frame, area: Rect, app: &App) {
    let block = pane_block("Details".into(), app, Pane::Details).padding(Padding::horizontal(1));
    let inner = block.inner(area);
    f.render_widget(block, area);
    // The sidebar's cursor is on a view or list, not on a task.
    if app.focus == Pane::Sidebar {
        return;
    }
    if let Some(draft) = app.draft() {
        let page = Paragraph::new(draft_lines(app, &draft)).wrap(Wrap { trim: false });
        f.render_widget(page, inner);
        return;
    }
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
    let column = label_column(t.fields.iter().map(|f| f.name.as_str()));
    let field = |label: &str, value: String| field(label, value, column);

    let mut lines = vec![
        Line::styled(t.summary.clone(), Style::new().add_modifier(Modifier::BOLD)),
        Line::raw(""),
        field("List", list_name(&app.snapshot, &t.collection)),
    ];
    if let Some((done, total)) = subtask_count(&app.snapshot, idx) {
        lines.push(Line::from(vec![
            // Wider than the column without custom fields.
            Span::styled(pad("Subtasks", column.max(9)), dim()),
            Span::raw(format!("{done}/{total}")),
        ]));
    }
    if let Some(d) = t.closed_at() {
        let at = past_date(d, app.now);
        lines.push(match t.status {
            // Wider than the column without custom fields.
            Status::Cancelled => Line::from(vec![
                Span::styled(pad("Cancelled", column.max(10)), dim()),
                Span::raw(at),
            ]),
            _ => field("Done", at),
        });
    }
    if let Some(d) = &t.due {
        let mut due = relative_date(d, app.now);
        if let Some(series) = series_text(t, tz) {
            due.push_str(&format!(" (series: {series})"));
        }
        lines.push(field("Due", due));
    }
    if let Some(text) = repeat_text(t, tz) {
        lines.push(field("Repeat", text));
    }
    for (i, a) in alert_lines(t, tz).into_iter().enumerate() {
        lines.push(field(if i == 0 { "Alert" } else { "" }, a));
    }
    if let Some(s) = &t.start {
        lines.push(field("Start", relative_date(s, app.now)));
    }
    if !t.tags.is_empty() {
        let tags: Vec<String> = t.tags.iter().map(|t| shown(t)).collect();
        lines.push(field("Tags", tags.join(" ")));
    }
    let repeats = repeats(&app.snapshot, idx);
    let width = inner.width as usize;
    let custom = t.fields.iter();
    lines.extend(custom.map(|f| custom_field(f, repeats, column, width)));
    for w in &t.warnings {
        lines.push(Line::styled(format!("! {w}"), yellow));
    }
    if let Some(b) = &t.blocked {
        lines.push(Line::styled(crate::app::read_only(b), yellow));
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
    lines.extend(notes(t));
    let page = Paragraph::new(lines).wrap(Wrap { trim: false });
    let rows = page.line_count(inner.width);
    app.details_max.set(
        rows.saturating_sub(inner.height as usize)
            .min(u16::MAX as usize) as u16,
    );
    f.render_widget(page.scroll((app.details_offset(), 0)), inner);
}

/// A task not saved yet, in the words of a saved one, and why the view would not show it.
fn draft_lines(app: &App, draft: &Draft) -> Vec<Line<'static>> {
    let t = &draft.task;
    let tz = app.snapshot.tz();
    let column = label_column(std::iter::empty());
    let field = |label: &str, value: String| field(label, value, column);
    let unread = |what: Unread| {
        let (_, text) = draft.unread.iter().find(|(u, _)| *u == what)?;
        Some(text.clone())
    };
    let date = |d: &IcalDateTime| relative_date(d, app.now);

    let title = if t.summary.is_empty() {
        Line::styled("New task", dim())
    } else {
        Line::styled(
            flatten(&t.summary),
            Style::new().add_modifier(Modifier::BOLD),
        )
    };
    let mut lines = vec![
        title,
        Line::raw(""),
        field("List", list_name(&app.snapshot, &t.collection)),
    ];
    if let Some(p) = t.parent.as_deref().and_then(|p| app.snapshot.find(p)) {
        lines.push(field("Parent", flatten(&app.snapshot.tasks[p].summary)));
    }
    let due = t.due.as_ref().map(date);
    let due = unread(Unread::Builtin(Field::Due)).or(due);
    lines.push(field("Due", due.unwrap_or_else(|| NO_DUE.into())));
    let repeat = unread(Unread::Builtin(Field::Repeat)).or_else(|| repeat_text(t, tz));
    lines.extend(repeat.map(|text| field("Repeat", text)));
    let start = unread(Unread::Builtin(Field::Start)).or_else(|| t.start.as_ref().map(date));
    lines.extend(start.map(|text| field("Start", text)));
    let tags: Vec<String> = t.tags.iter().map(|t| shown(t)).collect();
    let tags = unread(Unread::Tags).or((!tags.is_empty()).then(|| tags.join(" ")));
    lines.extend(tags.map(|text| field("Tags", text)));
    if let Some(why) = &draft.hidden {
        lines.push(Line::styled(format!("! {why}"), theme::warning()));
    }
    lines.extend(notes(t));
    lines
}

fn notes(t: &Task) -> Vec<Line<'static>> {
    let Some(notes) = t.description.as_deref().filter(|n| !n.trim().is_empty()) else {
        return Vec::new();
    };
    let mut lines = vec![Line::raw(""), Line::styled("── Notes ──", dim())];
    lines.extend(notes.lines().map(|l| Line::raw(l.to_string())));
    lines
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
        .partition(|&&c| snap.tasks[c].status == Status::Open);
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
    // No copies of either kind; the completed ones match `Subtasks d/n`.
    let closed = |status: Status, word: &str| {
        let n = done
            .iter()
            .filter(|&&c| snap.tasks[c].copy_of.is_none() && snap.tasks[c].status == status)
            .count();
        (n > 0).then(|| format!("{n} {word}"))
    };
    let closed: Vec<String> = [
        closed(Status::Completed, "completed"),
        closed(Status::Cancelled, "cancelled"),
    ]
    .into_iter()
    .flatten()
    .collect();
    if !closed.is_empty() {
        lines.push(Line::styled(format!("+ {}", closed.join(", ")), dim()));
    }
    // Nothing to expand when every task is a row of its own here (or none belongs here).
    if app.nested_count(idx) > 0 {
        let verb = if app.expansion().is_open(snap, &app.view, idx) {
            "collapse"
        } else {
            "expand"
        };
        lines.push(Line::styled(format!("Enter: {verb}"), dim()));
    }
    lines
}
