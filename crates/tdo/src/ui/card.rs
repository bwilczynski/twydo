//! The edit card: drawn in place of its row in the Tasks pane (`tasks.rs` reserves the rows
//! and scrolls so it fits), or as a centred overlay with the same lines when the pane is too
//! narrow or too short for it.

use std::ops::Range;

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Clear, Padding, Paragraph};
use twydo_core::form::{FieldRow, NameHint};
use twydo_core::model::fields::{Per, Unclear};
use twydo_core::model::tags::shown;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

use super::conflicts::shown_name;
use super::{
    bar_color, dim, flatten, hint, label_column, list_name, overlay_rect, pad, theme, truncate,
};
use crate::app::{App, Offer};
use crate::form::{EditForm, Field, Spot};
use crate::lineedit::{self, Caret};

/// The narrowest Tasks pane (inside its border) that holds the card in place.
pub(super) const MIN_WIDTH: u16 = 40;
/// The overlay's width when the card falls back to it.
const OVERLAY_WIDTH: u16 = 72;
/// The most cells of a focused field's name shown above its value.
const FULL_NAME: usize = 60;
/// The fewest cells a value keeps beside its kind.
const LEAST_VALUE: usize = 8;
const ADD: &str = "+ field";
const TAGS_HINT: &str = "separated by commas";
const HINTS: &str = " Ctrl-s save · Tab next · Esc cancel ";
const COMPLETE_HINTS: [&str; 3] = [
    " Ctrl-s save · Tab complete · Esc cancel ",
    " Tab complete · Esc cancel ",
    " Tab complete ",
];
/// The footer on a field with format help; `?` comes first so a narrow card keeps it.
const HELP_HINTS: &str = " ? help · Ctrl-s save · Tab next · Esc cancel ";
/// The footer on a field row, longest first as [`DUE_QUESTION`]; `Ctrl-x remove` stays.
const ROW_HINTS: [&str; 4] = [
    " Ctrl-s save · Ctrl-t every/this · Ctrl-x remove ",
    " Ctrl-s save · Ctrl-t kind · Ctrl-x remove ",
    " Ctrl-s · Ctrl-t · Ctrl-x remove ",
    " Ctrl-x remove ",
];
/// A row whose kind means nothing on this task.
const PLAIN_ROW_HINTS: [&str; 2] = [" Ctrl-s save · Ctrl-x remove ", " Ctrl-x remove "];
/// The same while `Tab` puts in the field name shown first under "+ field".
const COMPLETE_ADD_HINTS: [&str; 3] = [
    " Enter value · Tab complete · Esc cancel ",
    " Tab complete · Esc cancel ",
    " Tab complete ",
];
const ADD_HINTS: &str = " Enter value · Ctrl-s save · Esc cancel ";
/// `Enter` on an empty "+ field" saves.
const EMPTY_ADD_HINTS: &str = " Enter save · Ctrl-s save · Esc cancel ";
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

fn label(name: &str, column: usize, focused: bool) -> Span<'static> {
    Span::styled(
        pad(name, column),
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
    column: usize,
    w: usize,
) {
    let used = column + v.iter().map(|s| s.content.width()).sum::<usize>();
    let mut line = vec![label(name, column, focused)];
    line.extend(v);
    match preview {
        Some(p) if used + 2 + p.width() <= w => {
            line.push(Span::styled(format!("  {p}"), dim()));
            out.push(Line::from(line));
        }
        Some(p) => {
            out.push(Line::from(line));
            out.extend(
                wrap(&p, w.saturating_sub(column)).into_iter().map(|l| {
                    Line::from(vec![Span::raw(" ".repeat(column)), Span::styled(l, dim())])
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
    column: usize,
    w: usize,
    room: HelpRoom,
) -> bool {
    let indent = |n: usize| Span::raw(" ".repeat(n));
    let vw = w.saturating_sub(column);
    let col = help.iter().map(|(e, _)| e.width()).max().unwrap_or(0) + 2;
    match room {
        HelpRoom::Table => {
            if !help.iter().all(|(_, m)| col + m.width() <= vw) {
                return false;
            }
            for (example, meaning) in help {
                out.push(Line::from(vec![
                    indent(column),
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

/// Greedy word wrap to `w` cells; a word longer than a line is broken.
pub(super) fn wrap(text: &str, w: usize) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    if w == 0 {
        return out;
    }
    let mut cur = String::new();
    for word in flatten(text).split_whitespace() {
        if !cur.is_empty() && cur.width() + 1 + word.width() > w {
            out.push(std::mem::take(&mut cur));
        }
        if !cur.is_empty() {
            cur.push(' ');
        }
        for g in word.graphemes(true) {
            if !cur.is_empty() && cur.width() + g.width() > w {
                out.push(std::mem::take(&mut cur));
            }
            cur.push_str(g);
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    // Only a grapheme wider than the whole line is still too long.
    out.into_iter().map(|l| truncate(&l, w)).collect()
}

/// The Tags row: the names as typed, then, dim and in the room the text leaves, the stored
/// tags it cannot hold. A `…` says when not all of those fit.
fn tags_row(e: &EditForm, focused: bool, column: usize, w: usize) -> Line<'static> {
    let vw = w.saturating_sub(column);
    let text = &e.tags.text;
    let kept: Vec<String> = e.tags.kept().iter().map(|t| shown(t)).collect();
    // The kept tags say there is something, so no placeholder beside them. A tag may be called
    // none.
    let placeholder = if kept.is_empty() { "(none)" } else { "" };
    let kept = kept.join(" ");
    // The text in `w` cells, the gap after it and the cells left beyond that.
    let fitted = |w: usize| {
        let v = value(text, focused.then(|| e.caret()), placeholder, w);
        let used: usize = v.iter().map(|s| s.content.width()).sum();
        let gap = if used == 0 { 0 } else { 2 };
        (v, gap, vw.saturating_sub(used + gap))
    };
    let (mut v, mut gap, mut room) = fitted(vw);
    if kept.width() > room {
        // The text leaves cells for the gap and the `…`.
        (v, gap, room) = fitted(vw.saturating_sub(3).max(1));
    }
    if !kept.is_empty() {
        if room > 0 {
            v.push(Span::raw(" ".repeat(gap)));
            v.push(Span::styled(truncate(&kept, room), dim()));
        }
    } else if focused && text.is_empty() && TAGS_HINT.width() <= room {
        v.push(Span::styled(format!("  {TAGS_HINT}"), dim()));
    }
    let mut line = vec![label("Tags", column, focused)];
    line.extend(v);
    Line::from(line)
}

/// The line under the focused Tags row or "+ field", where a name is a `what`, and whether
/// `Tab` completes the first name on it.
/// The names are separated as in the row: a name here may hold any other mark.
pub(super) fn name_hint(
    hint: &NameHint,
    what: &str,
    w: usize,
    completes: bool,
) -> (Line<'static>, bool) {
    let say = |text: &str| (Line::styled(truncate(text, w), dim()), false);
    match hint {
        NameHint::Existing(names) => hint::line(names, ", ", w, false),
        NameHint::Matches { names, .. } => hint::line(names, ", ", w, completes),
        NameHint::NoneYet => say(&format!("no {what}s yet")),
        NameHint::New => say(&format!("new {what}")),
        NameHint::Nothing => say(""),
    }
}

/// One custom field: its value, and its kind or flaw at the right edge. A focused name that
/// its column cuts is given in full above the value.
fn custom_row(
    out: &mut Vec<Line<'static>>,
    e: &EditForm,
    row: &FieldRow,
    focused: bool,
    column: usize,
    w: usize,
) {
    let vw = w.saturating_sub(column);
    let kind = row.per.filter(|_| e.shows_kind()).map(Per::words);
    let mark = row
        .unclear
        .map(Unclear::words)
        .or(kind)
        .filter(|m| m.width() + 2 + LEAST_VALUE <= vw);
    let room = mark.map_or(vw, |m| vw - m.width() - 2);
    let v = if focused {
        value(&row.value, Some(e.caret()), "", room)
    } else if row.per.is_none() {
        // The stored value is never shown; without the mark, this says why.
        match mark {
            Some(_) => Vec::new(),
            None => vec![Span::styled(truncate(Unclear::Kind.words(), room), dim())],
        }
    } else {
        value(&row.value, None, "—", room)
    };
    let name = flatten(shown_name(&row.name));
    let short = column.saturating_sub(2);
    let head = if focused && name.width() > short {
        let full = wrap(&truncate(&name, FULL_NAME), w);
        out.extend(full.into_iter().map(|l| Line::styled(l, theme::accent())));
        Span::raw(" ".repeat(column))
    } else {
        label(&truncate(&name, short), column, focused)
    };
    let mut line = vec![head];
    let used = column + v.iter().map(|s| s.content.width()).sum::<usize>();
    line.extend(v);
    if let Some(m) = mark {
        line.push(Span::raw(" ".repeat(w.saturating_sub(used + m.width()))));
        line.push(Span::styled(m, dim()));
    }
    out.push(Line::from(line));
}

/// The card's content, the error apart so that it can stay at the bottom of a short card.
struct Body {
    lines: Vec<Line<'static>>,
    /// The focused spot's lines in `lines`.
    focus: Range<usize>,
    /// The one of them holding the value and the cursor.
    value: usize,
    error: Vec<Line<'static>>,
    /// The line of `lines` that shows a tag to complete, and that tag.
    offer: Option<(usize, Offer)>,
}

impl Body {
    fn len(&self) -> usize {
        self.lines.len() + self.error.len()
    }

    /// The rows left for `lines` in `room`: the error gets half of it, or all that `lines`
    /// leave when that is more.
    fn above_error(&self, room: usize) -> usize {
        let cap = (room / 2).max(room.saturating_sub(self.lines.len()));
        room - self.error.len().min(cap)
    }

    /// The lines to draw in `room` rows: all of them, or the fields scrolled by the least
    /// that shows the focused one, above the error. With them the tag to complete, when its
    /// line is among them.
    fn fit(mut self, room: usize, w: usize) -> (Vec<Line<'static>>, Option<Offer>) {
        if self.len() <= room {
            self.lines.append(&mut self.error);
            return (self.lines, self.offer.map(|(_, offer)| offer));
        }
        let above = self.above_error(room);
        let below = room - above;
        if below < self.error.len() {
            self.error.truncate(below);
            if let Some(last) = self.error.last_mut() {
                let text: String = last.spans.iter().map(|s| s.content.as_ref()).collect();
                *last = Line::styled(truncate(&format!("{text}…"), w), theme::overdue());
            }
        }
        // A block taller than the room keeps its value in sight.
        let skip = self.focus.end.saturating_sub(above).min(self.value);
        let mut out: Vec<Line> = self.lines.into_iter().skip(skip).take(above).collect();
        out.append(&mut self.error);
        let seen = skip..skip + above;
        let offer = self.offer.filter(|(at, _)| seen.contains(at));
        (out, offer.map(|(_, offer)| offer))
    }
}

/// The card's content for text width `w` in at most `rows` rows (borders included): the
/// format help gets the room that is left: as a table, compactly, as a note that it does
/// not fit, or not at all. A card with custom fields that scrolls anyway has the help that
/// fits with its field.
fn body(app: &App, e: &EditForm, w: usize, rows: usize) -> Body {
    let room = rows.saturating_sub(2);
    let scrolls = e.custom.show_add || !e.custom.rows.is_empty();
    let helps = [HelpRoom::Table, HelpRoom::Compact, HelpRoom::Note];
    let hint = app.card_hint(e);
    let with = |help| body_with(app, e, w, help, hint.as_ref());
    helps
        .into_iter()
        .filter_map(with)
        .find(|b| b.len() <= room)
        .or_else(|| {
            helps
                .into_iter()
                .filter(|_| scrolls)
                .filter_map(with)
                .find(|b| b.focus.len() <= b.above_error(room))
        })
        .unwrap_or_else(|| with(HelpRoom::None).expect("no help to fit"))
}

/// The card's content for text width `w`, one line per shown field (plus previews, the
/// format help, wrapped names and the error); `None` when `room` cannot hold the help
/// without cutting it.
fn body_with(
    app: &App,
    e: &EditForm,
    w: usize,
    room: HelpRoom,
    hint: Option<&(NameHint, Option<Offer>)>,
) -> Option<Body> {
    let now = app.now.to_utc();
    let work_days = &app.snapshot.config.work_days;
    let fields = e.fields();
    let on = |f: Field| e.spot() == Spot::Builtin(f);
    let caret = |f: Field| on(f).then(|| e.caret());
    let column = label_column(e.custom.rows.iter().map(|r| r.name.as_str()));
    let mut out = vec![Line::from(value(&e.title, caret(Field::Title), "", w))];
    // The title's line, unless another spot takes it below.
    let mut focus = 0..1;
    let mut value_at = 0;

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
        if on(Field::List) {
            (focus, value_at) = (out.len()..out.len() + 1, out.len());
        }
        out.push(Line::from(chips));
    }

    let vw = w.saturating_sub(column);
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
            e.preview(f, now, work_days)
        } else {
            None
        };
        let start = out.len();
        field_row(
            &mut out,
            name,
            value(text, caret(f), placeholder, vw),
            on(f),
            preview,
            column,
            w,
        );
        if on(f)
            && let Some(help) = e.shown_help()
            && !help_rows(&mut out, help, column, w, room)
        {
            return None;
        }
        if on(f) {
            (focus, value_at) = (start..out.len(), start);
        }
    }

    let on_tags = e.spot() == Spot::Tags;
    let row = out.len();
    out.push(tags_row(e, on_tags, column, w));
    let mut offer = None;
    // The hint, under the row at `row` that has just been drawn.
    let mut hint_under = |out: &mut Vec<Line<'static>>, row: usize, what: &str| {
        let Some((hint, offered)) = hint else {
            return;
        };
        let (line, completes) = name_hint(hint, what, vw, offered.is_some());
        let mut spans = vec![Span::raw(" ".repeat(column))];
        spans.extend(line.spans);
        offer = offered.clone().filter(|_| completes).map(|o| (row + 1, o));
        out.push(Line::from(spans));
    };
    if on_tags {
        hint_under(&mut out, row, "tag");
        (focus, value_at) = (row..out.len(), row);
    }
    for (i, row) in e.custom.rows.iter().enumerate() {
        let focused = e.spot() == Spot::Row(i);
        let start = out.len();
        custom_row(&mut out, e, row, focused, column, w);
        if focused {
            (focus, value_at) = (start..out.len(), out.len() - 1);
        }
    }
    if e.custom.show_add {
        let focused = e.spot() == Spot::Add;
        let mut l = vec![label(ADD, column, focused)];
        let adding = &e.custom.adding;
        l.extend(value(adding, focused.then(|| e.caret()), "", vw));
        let row = out.len();
        out.push(Line::from(l));
        if focused {
            hint_under(&mut out, row, "field");
            (focus, value_at) = (row..out.len(), row);
        }
    }

    let mut notes = e.notes.lines();
    let first = notes.next().unwrap_or("");
    let more = notes.count();
    let mut l = vec![label("Notes", column, on(Field::Notes))];
    l.extend(value(first, None, "—", vw));
    if more > 0 {
        l.push(Span::styled(format!(" (+{more} lines)"), dim()));
    }
    if on(Field::Notes) {
        l.push(Span::styled("  (Enter opens $EDITOR)", dim()));
        (focus, value_at) = (out.len()..out.len() + 1, out.len());
    }
    out.push(Line::from(l));

    let shown = e.shown_error();
    let error = shown.iter().flat_map(|err| wrap(err, w));
    Some(Body {
        lines: out,
        focus,
        value: value_at,
        error: error.map(|l| Line::styled(l, theme::overdue())).collect(),
        offer,
    })
}

/// Rows the card takes when drawn `width` cells wide, borders included.
pub(super) fn height(app: &App, e: &EditForm, width: u16) -> u16 {
    body(app, e, text_width(width), usize::MAX).len() as u16 + 2
}

/// The first of `texts` that fits a card `width` cells wide, else the last.
fn fitting(texts: &[&'static str], width: u16) -> &'static str {
    let room = width.saturating_sub(2) as usize;
    let text = texts.iter().find(|t| t.width() <= room);
    text.or(texts.last()).copied().unwrap_or_default()
}

/// The card's frame, `width` cells wide.
fn block(e: &EditForm, width: u16, completes: bool) -> Block<'static> {
    let footer = if e.due_question.is_some() {
        Span::styled(fitting(&DUE_QUESTION, width), theme::accent())
    } else if e.discarding {
        Span::styled(DISCARD, theme::accent())
    } else if e.shown_help().is_some() {
        Span::styled(HIDE_HINTS, dim())
    } else if e.spot_help().is_some() {
        Span::styled(HELP_HINTS, dim())
    } else {
        let hints = match e.spot() {
            // A field of unknown kind is given one with Ctrl-t on any task.
            Spot::Row(i)
                if e.shows_kind() || e.custom.rows.get(i).is_some_and(|r| r.per.is_none()) =>
            {
                fitting(&ROW_HINTS, width)
            }
            Spot::Row(_) => fitting(&PLAIN_ROW_HINTS, width),
            Spot::Add if e.custom.adding.trim().is_empty() => EMPTY_ADD_HINTS,
            Spot::Add if completes => fitting(&COMPLETE_ADD_HINTS, width),
            Spot::Add => ADD_HINTS,
            Spot::Tags if completes => fitting(&COMPLETE_HINTS, width),
            Spot::Builtin(_) | Spot::Tags => HINTS,
        };
        Span::styled(hints, dim())
    };
    Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(theme::accent())
        .padding(Padding::horizontal(1))
        .title_bottom(footer)
}

/// The card's lines for text width `w` in at most `rows` rows, borders included.
/// The tag they offer to complete goes to the app, for the next key.
fn lines(app: &App, e: &EditForm, w: usize, rows: usize) -> Vec<Line<'static>> {
    let (lines, offer) = body(app, e, w, rows).fit(rows.saturating_sub(2), w);
    app.offer.replace(offer);
    lines
}

/// The card in place, at `rect` (from [`height`]).
pub(super) fn render(f: &mut Frame, rect: Rect, app: &App, e: &EditForm) {
    let lines = lines(app, e, text_width(rect.width), rect.height as usize);
    let completes = app.offer.borrow().is_some();
    f.render_widget(Clear, rect);
    f.render_widget(
        Paragraph::new(lines).block(block(e, rect.width, completes)),
        rect,
    );
}

/// The fallback, laid out: the same card centred over the screen, titled.
pub(super) struct Centred {
    rect: Rect,
    content: Paragraph<'static>,
}

/// Lay the card out over `area`.
pub(super) fn overlay(area: Rect, app: &App, e: &EditForm) -> Centred {
    let width = OVERLAY_WIDTH.min(area.width.saturating_sub(2)).max(1);
    let lines = lines(app, e, text_width(width), area.height as usize);
    let completes = app.offer.borrow().is_some();
    let rect = overlay_rect(area, width, lines.len() as u16 + 2);
    let title = if e.uid.is_some() {
        " Edit task "
    } else {
        " New task "
    };
    Centred {
        rect,
        content: Paragraph::new(lines).block(block(e, rect.width, completes).title(title)),
    }
}

impl Centred {
    pub(super) fn render(&self, f: &mut Frame) {
        f.render_widget(Clear, self.rect);
        f.render_widget(&self.content, self.rect);
    }
}
