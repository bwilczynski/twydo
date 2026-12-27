//! Left pane: views with `due│total` counts, list groups and lists, Search and saved filters.

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use twydo_core::views::{View, counts};
use unicode_width::UnicodeWidthStr;

use super::{bar_color, dim, pad, pane_block, theme, truncate, view_name};
use crate::app::{App, Pane, SidebarEntry};

fn divider(label: &str, width: usize, focused: bool) -> Line<'static> {
    let head = format!("─ {label} ");
    let fill = "─".repeat(width.saturating_sub(head.width()));
    Line::styled(format!("{head}{fill}"), theme::heading(focused))
}

fn item_line(app: &App, view: &View, selected: bool, width: usize) -> Line<'static> {
    let snap = &app.snapshot;
    let filter = match view {
        View::Filter(name) => Some(app.filter_counts(name)),
        _ => None,
    };
    let broken = filter == Some(None);
    let c = filter
        .flatten()
        .unwrap_or_else(|| counts(snap, view, app.now));
    // Search is a place to ask, not a set of tasks: it has no count.
    let count = if broken {
        "!".to_string()
    } else if c.total == 0 || *view == View::Search {
        String::new()
    } else if c.due_or_overdue > 0 {
        format!("{}│{}", c.due_or_overdue, c.total)
    } else {
        c.total.to_string()
    };
    let current = *view == app.view;
    let prefix = match view {
        View::List(id) => vec![
            Span::styled("▌", Style::new().fg(bar_color(snap, id))),
            Span::raw(if app.list_move.as_ref().is_some_and(|m| m.id == *id) {
                "↕"
            } else {
                " "
            }),
        ],
        View::Filter(name) if app.filter_move.as_ref().is_some_and(|m| m.name == *name) => {
            vec![Span::raw("⌕↕")]
        }
        View::Search | View::Filter(_) => vec![Span::raw("⌕ ")],
        _ if current => vec![Span::raw("◷ ")],
        _ => vec![Span::raw("  ")],
    };
    let name_w = width.saturating_sub(2 + count.width() + 1);
    let name = pad(&truncate(&view_name(snap, view), name_w), name_w);
    let mut spans = prefix;
    spans.push(Span::raw(name));
    spans.push(Span::raw(" "));
    spans.push(if broken {
        Span::styled(count, theme::warning())
    } else {
        Span::raw(count)
    });
    let mut style = Style::new();
    if current {
        style = style.add_modifier(Modifier::BOLD);
    }
    if app.focus == Pane::Sidebar && selected {
        style = style.patch(theme::selection());
    }
    Line::from(spans).style(style)
}

pub fn render(f: &mut Frame, area: Rect, app: &App) {
    let block = pane_block("Views".into(), app, Pane::Sidebar);
    let inner = block.inner(area);
    f.render_widget(block, area);
    app.sidebar_hidden
        .set(inner.width == 0 || inner.height == 0);
    if app.sidebar_hidden.get() {
        return;
    }
    let width = inner.width as usize;
    let (entries, selected) = app.shown_sidebar();
    if entries.is_empty() {
        f.render_widget(Paragraph::new(Line::styled("No matches", dim())), inner);
        return;
    }
    let is_selected =
        |e: &SidebarEntry| matches!(e, SidebarEntry::Item(v) if Some(v) == selected.as_ref());
    let h = inner.height as usize;
    let sel = entries.iter().position(is_selected).unwrap_or(0);
    let lines: Vec<Line> = entries
        .iter()
        .skip((sel + 1).saturating_sub(h))
        .take(h)
        .map(|e| match e {
            SidebarEntry::Heading(label) => divider(label, width, app.focus == Pane::Sidebar),
            SidebarEntry::Item(view) => item_line(app, view, is_selected(e), width),
        })
        .collect();
    f.render_widget(Paragraph::new(lines), inner);
}
