//! The card of a saved filter.

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Clear, Paragraph};
use unicode_width::UnicodeWidthStr;

use super::{overlay_rect, theme, truncate};
use crate::app::App;
use crate::filterform::{Ask, FilterField, FilterForm};
use crate::lineedit;

const WIDTH: u16 = 76;

/// The question the card waits on, with its keys.
pub(super) fn question(form: &FilterForm) -> Option<String> {
    form.ask.as_ref().map(|ask| match ask {
        Ask::Discard => "Discard changes? y discard · n/Esc keep editing".into(),
        Ask::Replace(f) => format!("Replace {:?}? y replace · n/Esc back", f.name),
    })
}

pub fn render(f: &mut Frame, area: Rect, app: &App, form: &FilterForm) {
    let width = (WIDTH.min(area.width.saturating_sub(2)) as usize).saturating_sub(2);
    let field = |label: &str, text: &str, which: FilterField| {
        let focused = form.focus == which;
        let style = if focused {
            theme::accent()
        } else {
            Style::new()
        };
        let label = format!("{} {label:<7}", if focused { "›" } else { " " });
        let room = width.saturating_sub(label.width());
        let mut line = vec![Span::styled(truncate(&label, width), style)];
        match form.caret_in(which) {
            Some(caret) if room > 0 => {
                line.extend(lineedit::window(text, caret, room).spans(Style::new()));
            }
            _ => line.push(Span::raw(truncate(text, room))),
        }
        Line::from(line)
    };
    let warn = |text: &str| Line::styled(truncate(&format!("  {text}"), width), theme::warning());
    let said = if let Some(q) = question(form) {
        Some(warn(&q))
    } else if form.busy {
        Some(Line::styled("  Saving…", theme::accent()))
    } else {
        let error = form.said().map(str::to_string);
        let error = error.or_else(|| app.query_error(&form.query));
        error.map(|e| warn(&e))
    };
    let mut lines = vec![
        field("Name", &form.name, FilterField::Name),
        field("Query", &form.query, FilterField::Query),
    ];
    // Without room for everything: the field being typed in first, then what is said. A question
    // takes the keys, so it goes before both.
    let rows = usize::from(area.height).saturating_sub(2);
    if rows < lines.len() + usize::from(said.is_some()) && form.focus == FilterField::Query {
        lines.swap(0, 1);
    }
    if let Some(said) = said {
        let at = match form.ask {
            Some(_) if rows < 3 => 0,
            _ => rows.saturating_sub(1).clamp(1, 2),
        };
        lines.insert(at, said);
    }
    let rect = overlay_rect(area, WIDTH, lines.len() as u16 + 2);
    let title = match form.original {
        Some(_) => " Edit filter ",
        None => " Save filter ",
    };
    f.render_widget(Clear, rect);
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .title(title);
    f.render_widget(Paragraph::new(lines).block(block), rect);
}
