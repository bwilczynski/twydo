//! The Tags card of the marked tasks.

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Clear, Paragraph};
use twydo_core::form::NameHint;
use twydo_core::model::tags::shown;

use super::{card, cells, dim, indented, overlay_rect, theme, truncate};
use crate::app::App;
use crate::lineedit;
use crate::tagcard::{TagCard, TagRow};

const WIDTH: u16 = 60;
const INDENT: usize = 2;
const LABEL: usize = 8;

pub(super) const DISCARD: &str = "Discard changes?  y discard  n/Esc keep editing";

/// The card laid out, before the status line says what `Tab` does on it.
pub struct Card {
    rect: Rect,
    lines: Vec<Line<'static>>,
    title: String,
}

impl Card {
    pub fn render(&self, f: &mut Frame) {
        let block = Block::bordered()
            .border_type(BorderType::Rounded)
            .title(self.title.as_str())
            .title_bottom(Line::from(" Enter save · Esc ").right_aligned());
        f.render_widget(Clear, self.rect);
        f.render_widget(Paragraph::new(self.lines.clone()).block(block), self.rect);
    }
}

pub fn overlay(area: Rect, app: &App, tags: &TagCard) -> Card {
    let inner = usize::from(WIDTH.min(area.width.saturating_sub(2))).saturating_sub(2);
    let row = |label: &str, which: TagRow| {
        let focused = tags.focus() == which;
        let (mark, style) = match focused {
            true => ("› ", theme::accent()),
            false => ("  ", Style::new()),
        };
        let text = &tags.row(which).text;
        let room = inner.saturating_sub(INDENT + LABEL);
        let mut line = vec![Span::styled(
            truncate(&format!("{mark}{label:<LABEL$}"), inner),
            style,
        )];
        if focused && !tags.discarding && room > 0 {
            line.extend(lineedit::window(text, tags.caret(), room).spans(Style::new()));
        } else {
            line.push(Span::raw(truncate(text, room)));
        }
        Line::from(line)
    };
    let warn = |text: &str| Line::styled(truncate(&format!("  {text}"), inner), theme::warning());
    // Under the rows: the question, why the save was refused, or what can be typed.
    let (hint, offer) = app.tag_card_hint(tags);
    let urgent = tags.discarding || tags.error.is_some();
    let (said, completes) = if tags.discarding {
        (warn(DISCARD), false)
    } else if let Some(why) = &tags.error {
        (warn(why), false)
    } else if tags.focus() == TagRow::Remove && hint == NameHint::New {
        let none = "  no marked task has it";
        (Line::styled(truncate(none, inner), dim()), false)
    } else {
        let room = inner.saturating_sub(INDENT);
        let (line, completes) = card::name_hint(&hint, "tag", room, offer.is_some());
        (indented(line, INDENT), completes)
    };
    let rows = usize::from(area.height).saturating_sub(2);
    let (add, remove) = (row("Add", TagRow::Add), row("Remove", TagRow::Remove));
    // Without room for everything: first what has to be read, then the row being typed in.
    let mut lines = match rows {
        0 | 1 if urgent => vec![said],
        0..=2 => {
            let focused = match tags.focus() {
                TagRow::Add => add,
                TagRow::Remove => remove,
            };
            vec![focused, said]
        }
        3 => vec![add, remove, said],
        _ => vec![add, remove, said, now(app, inner)],
    };
    lines.truncate(rows);
    app.offer.replace(offer.filter(|_| completes && rows > 1));
    Card {
        rect: overlay_rect(area, WIDTH, lines.len() as u16 + 2),
        lines,
        title: app.marked_title("Tags · ", inner),
    }
}

/// The tags the marked tasks have now, as many as fit.
fn now(app: &App, width: usize) -> Line<'static> {
    let mut out = "  now:".to_string();
    let index = app.marked_tags();
    let entries = index.entries();
    for (i, e) in entries.iter().enumerate() {
        let gap = if i == 0 { " " } else { " · " };
        let next = format!("{out}{gap}{} {}", shown(&e.name), e.tasks);
        let more = if i + 1 < entries.len() { 2 } else { 0 };
        if cells(&next) + more > width {
            out.push_str(" …");
            break;
        }
        out = next;
    }
    if entries.is_empty() {
        out.push_str(" no tags");
    }
    Line::styled(truncate(&out, width), dim())
}
