//! List selection for movement, editing, recovery and retirement.

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Clear, Paragraph};
use twydo_daemon::protocol::methods::WireCollState;

use super::status::cells;
use super::{bar_color, dim, overlay_rect, theme, truncate};
use crate::app::{App, ListPicker, ListPickerAction, PickerTarget};
use crate::lineedit;

pub fn render(f: &mut Frame, area: Rect, app: &App, p: &ListPicker) {
    let marked = matches!(p.action, ListPickerAction::MoveMarked(_));
    let title_of_marked = app.marked_title("Move ", usize::from(area.width).saturating_sub(4));
    let (title, enter) = match p.action {
        ListPickerAction::MoveMarked(_) => (title_of_marked.as_str(), "Enter move here"),
        ListPickerAction::Move(_) => (" Move to ", "Enter move here"),
        ListPickerAction::SetList => (" Choose list ", "Enter select"),
        ListPickerAction::Recover(_) => (" Recover into ", "Enter select"),
        ListPickerAction::Forget => (" Forget list ", "Enter select"),
        ListPickerAction::Manage => (" Manage lists ", "Enter edit"),
    };
    let targets = p.visible_targets(&app.snapshot);
    let names: Vec<_> = targets
        .iter()
        .map(|target| target.label(&app.snapshot))
        .collect();
    let suffixes: Vec<_> =
        targets
            .iter()
            .zip(&names)
            .map(|(target, name)| {
                let id = target.collection();
                // Only lists need their ID to tell same-named rows apart: every parent row
                // shares the moving task's list, so the ID would distinguish nothing.
                let is_list = matches!(target, PickerTarget::List(_));
                let mut suffix =
                    if is_list && names.iter().filter(|other| *other == name).count() > 1 {
                        format!(" ({id})")
                    } else {
                        String::new()
                    };
                if p.action == ListPickerAction::Forget
                && app.sync.as_ref().and_then(|cs| cs.sync.as_ref()).is_some_and(|sync| {
                    matches!(sync.collections.get(id), Some(WireCollState::Error { message })
                        if message.trim_end_matches(';').ends_with("Not Found"))
                })
            {
                suffix.push_str(" · Not Found");
            }
                if p.action == ListPickerAction::Manage {
                    let prefs = app.snapshot.config.list_prefs(id);
                    if prefs.archived {
                        suffix.push_str(" · archived");
                    }
                    if prefs.hidden {
                        suffix.push_str(" · hidden");
                    }
                }
                suffix
            })
            .collect();
    let width = names
        .iter()
        .zip(&suffixes)
        .map(|(name, suffix)| {
            name.chars()
                .count()
                .saturating_add(suffix.chars().count())
                .saturating_add(6)
        })
        .max()
        .unwrap_or(40)
        // Room for the longest hint, so that typing a filter does not narrow the picker.
        .max(cells(&hints(enter, false, false, "")[0]) + 2)
        .max(p.note.as_deref().map_or(0, |n| cells(n) + 2))
        .max(if marked { cells(title) + 2 } else { 0 })
        .clamp(40, 110) as u16;
    let rect = overlay_rect(
        area,
        width,
        (targets.len() + usize::from(p.note.is_some()))
            .saturating_add(4)
            .min(u16::MAX as usize) as u16,
    );
    let w = rect.width.saturating_sub(4) as usize;
    // Rows left for lists after the borders, the filter and the hint; scroll so the cursor is
    // always among them. On a short screen the hint goes first, then the lists: the filter row
    // always stays.
    // With nothing listed the hint fits a row sooner, and it is what says so.
    let show_hint = rect.height >= 5 || (targets.is_empty() && rect.height == 4);
    let mut rows = (rect.height as usize).saturating_sub(3 + usize::from(show_hint));
    // With room for one row only: the selected list until a filter is being typed.
    let show_filter = rows > 0 || p.filtering;
    if !show_filter {
        rows = 1;
    }
    // Why there are no parents, while a list still has a row.
    let note = p.note.as_deref().filter(|_| rows > 1);
    rows -= usize::from(note.is_some());
    let skip = (p.cursor + 1).saturating_sub(rows);
    let mut lines: Vec<Line> = targets
        .iter()
        .enumerate()
        .skip(skip)
        .take(rows)
        .map(|(i, target)| {
            let id = target.collection();
            let suffix = &suffixes[i];
            let label = format!(
                "{}{}",
                truncate(&names[i], w.saturating_sub(suffix.chars().count())),
                suffix
            );
            let name = Span::raw(label);
            let bar = Span::styled("▌ ", Style::new().fg(bar_color(&app.snapshot, id)));
            let line = Line::from(vec![bar, name]);
            if i == p.cursor {
                line.style(theme::selection())
            } else {
                line
            }
        })
        .collect();
    if let Some(note) = note {
        let room = usize::from(rect.width.saturating_sub(2));
        lines.insert(0, Line::styled(truncate(note, room), dim()));
    }
    // While typing a filter it shows its cursor, in the width left after the label.
    if show_filter {
        let mut filter = vec![Span::raw("Filter: ")];
        if p.filtering {
            let inner = rect.width.saturating_sub(2) as usize;
            filter.extend(
                lineedit::window(
                    &p.query,
                    p.query_caret,
                    inner.saturating_sub("Filter: ".len()),
                )
                .spans(Style::new()),
            );
        } else {
            filter.push(Span::raw(p.query.clone()));
        }
        lines.push(Line::from(filter));
    }
    if show_hint {
        let room = usize::from(rect.width.saturating_sub(2));
        let mut hints = hints(enter, p.filtering, targets.is_empty(), &p.query);
        let fits = hints.iter().position(|h| cells(h) <= room);
        let hint = hints.swap_remove(fits.unwrap_or(hints.len() - 1));
        lines.push(Line::styled(hint, dim()));
    }
    f.render_widget(Clear, rect);
    f.render_widget(
        Paragraph::new(lines).block(
            Block::bordered()
                .border_type(BorderType::Rounded)
                .title(title),
        ),
        rect,
    );
}

/// The picker's keys, the fullest first. `j` and `k` move only until a filter is being typed.
fn hints(enter: &str, filtering: bool, empty: bool, query: &str) -> Vec<String> {
    const ESC: &str = "Esc cancel";
    if empty {
        let edit = (!query.is_empty()).then(|| format!("no match  Backspace edit  {ESC}"));
        let rest = [
            format!("no match  {ESC}"),
            "no match  Esc".into(),
            "no match Esc".into(),
            "Esc".into(),
        ];
        return edit.into_iter().chain(rest).collect();
    }
    let keys = format!("{enter}  {ESC}");
    let before: &[&str] = if filtering {
        &["↑/↓ move  "]
    } else {
        &[
            "j/k move  / filter (j/k too)  ",
            "j/k move  / filter  ",
            "j/k move  ",
        ]
    };
    let full = before.iter().map(|b| format!("{b}{keys}"));
    // On a narrow screen the verb gives way to the movement keys, then they go too.
    let moving = before.last().map(|m| format!("{m}Enter select  {ESC}"));
    let short = moving.into_iter().chain([keys.clone(), ESC.to_string()]);
    full.chain(short).collect()
}
