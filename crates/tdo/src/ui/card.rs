//! The edit card: drawn in place of its row in the Tasks pane (`tasks.rs` reserves the rows
//! and scrolls so it fits), or as a centred overlay with the same lines when the pane is too
//! narrow or too short for it.

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Clear, Padding, Paragraph};
use unicode_width::UnicodeWidthStr;

use super::{bar_color, dim, list_name, overlay_rect, pad, theme, truncate};
use crate::app::App;
use crate::form::{EditForm, Field, Spot};
use crate::lineedit::{self, Caret};

/// The narrowest Tasks pane (inside its border) that holds the card in place.
pub(super) const MIN_WIDTH: u16 = 40;
/// The overlay's width when the card falls back to it.
const OVERLAY_WIDTH: u16 = 72;
const LABEL: usize = 8;
const HINTS: &str = " Ctrl-s save · Tab next · Esc cancel ";
/// The footer on a field with format help; `?` comes first so a narrow card keeps it.
const HELP_HINTS: &str = " ? help · Ctrl-s save · Tab next · Esc cancel ";
/// The footer while the help is shown: `Esc` hides it rather than cancelling.
const HIDE_HINTS: &str = " ?/Esc hide help · Ctrl-s save · Tab next ";
/// The footer while `Esc` asks whether to discard the card's changes.
const DISCARD: &str = " Discard changes? y discard · n/Esc keep editing ";

/// The footer while a save asks which occurrences the new due is for, longest first: the
/// labels shorten on a narrow card, the keys stay.
const DUE_QUESTION: [&str; 3] = [
    " Enter only this one · f this and future · Esc back ",
    " Enter this one · f future · Esc back ",
    " Enter · f · Esc ",
];

/// Text width inside a card `width` cells wide: borders and one cell of padding each side.
fn text_width(width: u16) -> usize {
    width.saturating_sub(4) as usize
}

/// A field's value in at most `w` cells: focused, the part around its cursor; empty and
/// unfocused, the dimmed `placeholder`.
fn value(text: &str, caret: Option<Caret>, placeholder: &str, w: usize) -> Vec<Span<'static>> {
    if let Some(caret) = caret {
        lineedit::window(text, caret, w).spans(theme::accent())
    } else if text.is_empty() {
        vec![Span::styled(truncate(placeholder, w), dim())]
    } else {
        vec![Span::raw(truncate(text, w))]
    }
}

fn label(name: &str, focused: bool) -> Span<'static> {
    Span::styled(
        pad(name, LABEL),
        if focused { theme::accent() } else { dim() },
    )
}

/// A labelled field, with its preview beside it when it fits, else wrapped below it.
fn field_row(
    out: &mut Vec<Line<'static>>,
    name: &str,
    v: Vec<Span<'static>>,
    focused: bool,
    preview: Option<String>,
    w: usize,
) {
    let used = LABEL + v.iter().map(|s| s.content.width()).sum::<usize>();
    let mut line = vec![label(name, focused)];
    line.extend(v);
    match preview {
        Some(p) if used + 2 + p.width() <= w => {
            line.push(Span::styled(format!("  {p}"), dim()));
            out.push(Line::from(line));
        }
        Some(p) => {
            out.push(Line::from(line));
            out.extend(
                wrap(&p, w.saturating_sub(LABEL)).into_iter().map(|l| {
                    Line::from(vec![Span::raw(" ".repeat(LABEL)), Span::styled(l, dim())])
                }),
            );
        }
        None => out.push(Line::from(line)),
    }
}

/// How much of the focused field's format help the card has room for.
#[derive(Clone, Copy, PartialEq, Eq)]
enum HelpRoom {
    /// One row per example, its meaning beside it.
    Table,
    /// The examples alone, wrapped: for a card too narrow or too short for the table.
    Compact,
    /// One line saying there is no room, so `?` does not look dead.
    Note,
    None,
}

/// Why the help is missing when even its compact form does not fit.
const NO_ROOM: &str = "no room for help · ?/Esc hide";
/// The compact help's indent: less than the label's, to leave the examples more room.
const COMPACT_INDENT: usize = 2;

/// The focused field's format help below it: as a table of each example (accent) and its
/// meaning (dimmed) when every row fits on one line, else as the examples alone, wrapped
/// between examples. `false` when `room` cannot hold it without cutting an example.
fn help_rows(
    out: &mut Vec<Line<'static>>,
    help: &[(&str, &str)],
    w: usize,
    room: HelpRoom,
) -> bool {
    let indent = |n: usize| Span::raw(" ".repeat(n));
    let vw = w.saturating_sub(LABEL);
    let col = help.iter().map(|(e, _)| e.width()).max().unwrap_or(0) + 2;
    match room {
        HelpRoom::Table => {
            if !help.iter().all(|(_, m)| col + m.width() <= vw) {
                return false;
            }
            for (example, meaning) in help {
                out.push(Line::from(vec![
                    indent(LABEL),
                    Span::styled(pad(example, col), theme::accent()),
                    Span::styled(meaning.to_string(), dim()),
                ]));
            }
        }
        HelpRoom::Compact => {
            let cw = w.saturating_sub(COMPACT_INDENT);
            if help.iter().any(|(e, _)| e.width() > cw) {
                return false;
            }
            let mut cur = String::new();
            let mut rows: Vec<String> = Vec::new();
            for (example, _) in help {
                if !cur.is_empty() && cur.width() + 3 + example.width() > cw {
                    rows.push(std::mem::take(&mut cur));
                }
                if !cur.is_empty() {
                    cur.push_str(" · ");
                }
                cur.push_str(example);
            }
            rows.push(cur);
            for l in rows {
                out.push(Line::from(vec![
                    indent(COMPACT_INDENT),
                    Span::styled(l, theme::accent()),
                ]));
            }
        }
        HelpRoom::Note => out.push(Line::from(vec![
            indent(COMPACT_INDENT),
            Span::styled(truncate(NO_ROOM, w.saturating_sub(COMPACT_INDENT)), dim()),
        ])),
        HelpRoom::None => {}
    }
    true
}

/// Greedy word wrap to `w` cells (a word longer than a line is cut).
fn wrap(text: &str, w: usize) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut cur = String::new();
    for word in text.split_whitespace() {
        if !cur.is_empty() && cur.width() + 1 + word.width() > w {
            out.push(std::mem::take(&mut cur));
        }
        if !cur.is_empty() {
            cur.push(' ');
        }
        cur.push_str(word);
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out.into_iter().map(|l| truncate(&l, w)).collect()
}

/// The card's lines for text width `w` in at most `rows` rows (borders included): the
/// format help gets the room that is left: as a table, compactly, as a note that it does
/// not fit, or not at all.
fn lines(app: &App, e: &EditForm, w: usize, rows: usize) -> Vec<Line<'static>> {
    let rooms = [HelpRoom::Table, HelpRoom::Compact, HelpRoom::Note];
    rooms
        .into_iter()
        .filter_map(|room| lines_with(app, e, w, room))
        .find(|l| l.len() + 2 <= rows)
        .unwrap_or_else(|| lines_with(app, e, w, HelpRoom::None).unwrap_or_default())
}

/// The card's lines for text width `w`, one per shown field (plus previews, the format help
/// and the error); `None` when `room` cannot hold the help without cutting it.
fn lines_with(app: &App, e: &EditForm, w: usize, room: HelpRoom) -> Option<Vec<Line<'static>>> {
    let today = app.now.date_naive();
    let work_days = &app.snapshot.config.work_days;
    let fields = e.fields();
    let on = |f: Field| e.spot() == Spot::Builtin(f);
    let caret = |f: Field| on(f).then(|| e.caret());
    let mut out = vec![Line::from(value(&e.title, caret(Field::Title), "", w))];

    let mut chips: Vec<Span> = Vec::new();
    if fields.contains(&Field::List) {
        let name = truncate(&list_name(&app.snapshot, &e.list), w / 2);
        let style = if on(Field::List) {
            theme::accent()
        } else {
            Style::new()
        };
        chips.push(Span::styled(
            "▌",
            Style::new().fg(bar_color(&app.snapshot, &e.list)),
        ));
        chips.push(Span::styled(format!("{name} ▸"), style));
        chips.push(Span::raw("   "));
    }
    if !chips.is_empty() {
        out.push(Line::from(chips));
    }

    let vw = w.saturating_sub(LABEL);
    for (f, name, text) in [
        (Field::Due, "Due", &e.due),
        (Field::Start, "Start", &e.start),
        (Field::Repeat, "Repeat", &e.repeat),
        (Field::Alert, "Alert", &e.alert),
    ] {
        if !fields.contains(&f) {
            continue;
        }
        let placeholder = if (f == Field::Repeat && !e.keeps_rule()) || f == Field::Alert {
            "none"
        } else {
            "—"
        };
        // An empty date says nothing beside it; Repeat's and Alert's previews also hint.
        let preview = if matches!(f, Field::Repeat | Field::Alert) || !text.is_empty() {
            e.preview(f, today, work_days)
        } else {
            None
        };
        field_row(
            &mut out,
            name,
            value(text, caret(f), placeholder, vw),
            on(f),
            preview,
            w,
        );
        if on(f)
            && let Some(help) = e.shown_help()
            && !help_rows(&mut out, help, w, room)
        {
            return None;
        }
    }

    let mut notes = e.notes.lines();
    let first = notes.next().unwrap_or("");
    let more = notes.count();
    let mut l = vec![label("Notes", on(Field::Notes))];
    l.extend(value(first, None, "—", vw));
    if more > 0 {
        l.push(Span::styled(format!(" (+{more} lines)"), dim()));
    }
    if on(Field::Notes) {
        l.push(Span::styled("  (Enter opens $EDITOR)", dim()));
    }
    out.push(Line::from(l));

    if let Some(err) = e.shown_error() {
        out.extend(
            wrap(&err, w)
                .into_iter()
                .map(|l| Line::styled(l, theme::overdue())),
        );
    }
    Some(out)
}

/// Rows the card takes when drawn `width` cells wide, borders included.
pub(super) fn height(app: &App, e: &EditForm, width: u16) -> u16 {
    lines(app, e, text_width(width), usize::MAX).len() as u16 + 2
}

/// The card's frame, `width` cells wide.
fn block(e: &EditForm, width: u16) -> Block<'static> {
    let footer = if e.due_question.is_some() {
        let room = width.saturating_sub(2) as usize;
        let [.., keys] = DUE_QUESTION;
        let text = DUE_QUESTION.into_iter().find(|t| t.width() <= room);
        Span::styled(text.unwrap_or(keys), theme::accent())
    } else if e.discarding {
        Span::styled(DISCARD, theme::accent())
    } else if e.shown_help().is_some() {
        Span::styled(HIDE_HINTS, dim())
    } else if e.spot_help().is_some() {
        Span::styled(HELP_HINTS, dim())
    } else {
        Span::styled(HINTS, dim())
    };
    Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(theme::accent())
        .padding(Padding::horizontal(1))
        .title_bottom(footer)
}

/// The card in place, at `rect` (from [`height`]).
pub(super) fn render(f: &mut Frame, rect: Rect, app: &App, e: &EditForm) {
    f.render_widget(Clear, rect);
    f.render_widget(
        Paragraph::new(lines(app, e, text_width(rect.width), rect.height as usize))
            .block(block(e, rect.width)),
        rect,
    );
}

/// The fallback: the same card centred over the screen, titled.
pub(super) fn render_overlay(f: &mut Frame, area: Rect, app: &App, e: &EditForm) {
    let width = OVERLAY_WIDTH.min(area.width.saturating_sub(2)).max(1);
    let lines = lines(app, e, text_width(width), area.height as usize);
    let rect = overlay_rect(area, width, lines.len() as u16 + 2);
    let title = if e.uid.is_some() {
        " Edit task "
    } else {
        " New task "
    };
    f.render_widget(Clear, rect);
    f.render_widget(
        Paragraph::new(lines).block(block(e, rect.width).title(title)),
        rect,
    );
}
