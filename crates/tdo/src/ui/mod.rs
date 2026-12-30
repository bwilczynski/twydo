//! Rendering: three panes plus a status line, drawn from [`App`] state. Chrome uses only the
//! 16 ANSI colours; true colour appears solely on the `▌` list bars.

pub(crate) mod backups;
mod card;
pub(crate) mod conflicts;
mod details;
mod filtercard;
mod help;
mod hint;
mod keys;
mod listcard;
mod picker;
mod recovery;
mod sidebar;
mod status;
mod tagcard;
mod tasks;
mod theme;

use theme::muted as dim;

use ratatui::Frame;
use ratatui::buffer::CellWidth;
use ratatui::layout::{Constraint, Flex, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Clear, Paragraph};
use twydo_core::views::Snapshot;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use crate::app::{App, BackupPanel, DeletedLists, ListPicker, Pane};
use crate::filterform::FilterForm;
use crate::listform::ListForm;

/// The narrowest and widest the Details pane gets.
const DETAILS_MIN: u16 = 36;
const DETAILS_MAX: u16 = 80;

/// Said of a task not saved yet, in Details and the status line.
const NO_DUE: &str = "No due date";

pub fn draw(f: &mut Frame, app: &App) {
    let area = f.area();
    if area.width == 0 || area.height == 0 {
        app.sidebar_hidden.set(true);
        app.rows_hidden.set(true);
        return;
    }
    let [main, bottom] = Layout::vertical([Constraint::Min(0), Constraint::Length(1)]).areas(area);
    let sidebar_w = if area.width >= 60 {
        (area.width / 5).clamp(24, 40)
    } else {
        area.width / 3
    };
    // The App decides visibility (in `resize`) so focus never lands on a hidden pane.
    // Details takes 2/5 of what the sidebar leaves, so wide terminals show more of the notes.
    let details_w = if app.details_visible() {
        (u32::from(area.width - sidebar_w) * 2 / 5)
            .clamp(u32::from(DETAILS_MIN), u32::from(DETAILS_MAX)) as u16
    } else {
        0
    };
    let [side, mid, right] = Layout::horizontal([
        Constraint::Length(sidebar_w),
        Constraint::Min(0),
        Constraint::Length(details_w),
    ])
    .areas(main);

    // What is drawn now says what `Tab` completes.
    app.offer.replace(None);
    sidebar::render(f, side, app);
    let card_in_place = tasks::render(f, mid, app);
    if details_w > 0 {
        details::render(f, right, app);
    }
    // Before the status line, which says what `Tab` does on it.
    let card = app.form.as_ref().filter(|_| !card_in_place);
    let card = card.map(|e| card::overlay(area, app, e));
    let tag_card = app
        .tag_card
        .as_ref()
        .map(|c| tagcard::overlay(area, app, c));
    status::render(f, bottom, app, tasks::rows_inside(mid));
    for overlay in overlays(app) {
        match overlay {
            Overlay::Help => help::render(f, area, app),
            Overlay::Errors => render_errors(f, area, app),
            Overlay::Conflicts => conflicts::render(f, area, app),
            Overlay::Card => {
                if let Some(card) = &card {
                    card.render(f);
                }
            }
            Overlay::Picker(p) => picker::render(f, area, app, p),
            Overlay::ListForm(form) => listcard::render(f, area, form),
            Overlay::FilterForm(form) => filtercard::render(f, area, app, form),
            Overlay::TagCard => {
                if let Some(card) = &tag_card {
                    card.render(f);
                }
            }
            Overlay::DeletedLists(panel) => listcard::deleted_lists(f, area, panel),
            Overlay::Backups(panel) => backups::render(f, area, app, panel),
            Overlay::Recovery => recovery::render(f, area, app),
        }
    }
}

/// What can be drawn over the panes and the status line.
enum Overlay<'a> {
    Help,
    Errors,
    Conflicts,
    Card,
    Picker(&'a ListPicker),
    ListForm(&'a ListForm),
    FilterForm(&'a FilterForm),
    TagCard,
    DeletedLists(&'a DeletedLists),
    Backups(&'a BackupPanel),
    Recovery,
}

/// The open overlays, in drawing order. [`draw`] draws only these, and any of them holds
/// [`message_visible`] back, so a new one cannot be left out of either.
fn overlays(app: &App) -> Vec<Overlay<'_>> {
    let recovery = app.recovery.is_some() || app.confirmation.is_some();
    [
        app.show_errors.then_some(Overlay::Errors),
        app.show_conflicts.then_some(Overlay::Conflicts),
        // Over the two panels it can be opened on.
        app.show_help.then_some(Overlay::Help),
        app.form.is_some().then_some(Overlay::Card),
        app.picker.as_ref().map(Overlay::Picker),
        app.list_form.as_ref().map(Overlay::ListForm),
        app.filter_form.as_ref().map(Overlay::FilterForm),
        app.tag_card.is_some().then_some(Overlay::TagCard),
        app.deleted_lists.as_ref().map(Overlay::DeletedLists),
        app.backups.as_ref().map(Overlay::Backups),
        (recovery && app.picker.is_none()).then_some(Overlay::Recovery),
    ]
    .into_iter()
    .flatten()
    .collect()
}

/// Whether the user can read `app.message` on the screen as it would be drawn now: nothing
/// covers the status line, and the line has a place for the message. The backups panel leaves
/// the line free.
pub(crate) fn message_visible(app: &App) -> bool {
    let free = |o: &Overlay| matches!(o, Overlay::Backups(_)) && backups::leaves_status(app.size.1);
    overlays(app).iter().all(free) && status::shows_message(app)
}

/// Whether the status line shows `follow` with the key that follows it.
pub(crate) fn offer_visible(app: &App, follow: &crate::app::Follow) -> bool {
    let free = |o: &Overlay| matches!(o, Overlay::Backups(_)) && backups::leaves_status(app.size.1);
    overlays(app).iter().all(free) && status::shows_offer(app, follow)
}

/// Whether the line has room for what a question says to press: the warnings give way to it.
pub(crate) fn question_visible(app: &App) -> bool {
    status::shows_question(app)
}

/// Whether all of `text` fits in the place the status line has for a message.
pub(crate) fn message_fits(app: &App, text: &str) -> bool {
    status::cells(text) <= status::message_room(app)
}

/// A centred, cleared rectangle of at most `width` x `height` cells.
fn overlay_rect(area: Rect, width: u16, height: u16) -> Rect {
    let width = width.min(area.width.saturating_sub(2)).max(1);
    let height = height.min(area.height);
    let [row] = Layout::vertical([Constraint::Length(height)])
        .flex(Flex::Center)
        .areas(area);
    let [rect] = Layout::horizontal([Constraint::Length(width)])
        .flex(Flex::Center)
        .areas(row);
    rect
}

/// The `:errors` overlay: each unreadable file with the reason it failed to load.
fn render_errors(f: &mut Frame, area: Rect, app: &App) {
    use twydo_daemon::protocol::methods::WireCollState;
    let mut lines: Vec<Line> = app
        .snapshot
        .errors
        .iter()
        .map(|(path, msg)| Line::raw(format!("{}: {msg}", path.display())))
        .collect();
    let mut sync_errors = false;
    if let Some(sync) = app.sync.as_ref().and_then(|cs| cs.sync.as_ref()) {
        for (id, state) in &sync.collections {
            if let WireCollState::Error { message } = state {
                sync_errors = true;
                lines.push(Line::raw(format!(
                    "List {:?} ({id}): {message}",
                    list_name(&app.snapshot, id)
                )));
                if message.trim_end_matches(';').ends_with("Not Found") {
                    lines.push(Line::raw("If you deleted this list on another device:"));
                    lines.push(Line::raw(format!(
                        ":forget-list to choose a list (or :forget-list {id})"
                    )));
                }
            }
        }
        if let Some(error) = &sync.last_error
            && (!sync_errors || error.starts_with("list discovery failed;"))
        {
            sync_errors = true;
            lines.push(Line::raw(format!("Sync: {error}")));
            if error.starts_with("list discovery failed;") && !error.contains(":forget-list") {
                lines.push(Line::raw("If you deleted other lists on another device, use :forget-list to choose them."));
            }
        }
    }
    if let Some(error) = app
        .sync
        .as_ref()
        .and_then(|cs| cs.sync.as_ref())
        .and_then(|s| s.discovery_error.as_ref())
    {
        sync_errors = true;
        lines.push(Line::raw(error.clone()));
    }
    if let Some(b) = &app.backup {
        for p in crate::backups::problems(b, app.now.to_utc(), app.snapshot.tz()) {
            sync_errors = true;
            lines.push(Line::raw(flatten(&p).to_string()));
        }
    }
    if lines.is_empty() {
        lines.push(Line::styled("No unreadable files", dim()));
    }
    let rect = overlay_rect(
        area,
        110,
        (lines.len().saturating_mul(2) + 2).min(u16::MAX as usize) as u16,
    );
    f.render_widget(Clear, rect);
    f.render_widget(
        Paragraph::new(lines)
            .wrap(ratatui::widgets::Wrap { trim: false })
            .scroll((app.errors_scroll, 0))
            .block(
                Block::bordered()
                    .border_type(BorderType::Rounded)
                    .title(if sync_errors {
                        " Errors · j/k scroll · Esc close "
                    } else {
                        " Unreadable files "
                    }),
            ),
        rect,
    );
}

/// A rounded, titled pane border; the focused pane uses the terminal accent.
pub(crate) fn pane_block(title: String, app: &App, pane: Pane) -> Block<'static> {
    let border = if app.focus == pane {
        theme::accent()
    } else {
        Style::new()
    };
    Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(border)
        .title(Span::styled(
            format!(" {title} "),
            border.add_modifier(Modifier::BOLD),
        ))
}

pub(crate) use status::cut_text;
pub(crate) use twydo_core::views::{list_name, view_name};

/// The list colour for a `▌` bar, or dark grey when the list has none.
pub(crate) fn bar_color(snapshot: &Snapshot, id: &str) -> Color {
    list_color(
        snapshot
            .collections
            .iter()
            .find(|c| c.id == id)
            .and_then(|c| c.color),
    )
}

/// A list's own colour, or dark grey when it has none.
pub(crate) fn list_color(color: Option<(u8, u8, u8)>) -> Color {
    color.map_or(Color::DarkGray, |(r, g, b)| Color::Rgb(r, g, b))
}

/// Replace control characters (tabs, newlines) so a title occupies one cell per char.
pub(crate) fn flatten(s: &str) -> String {
    s.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

/// The cells `s` takes as drawn. The string's own width can be less: a lam and an alef are two
/// graphemes, and a halfwidth voicing mark is drawn in a cell of its own.
pub(crate) fn cells(s: &str) -> usize {
    Span::raw(s)
        .styled_graphemes(Style::new())
        .map(|g| usize::from(g.symbol.cell_width()))
        .sum()
}

/// `line` behind `by` blank cells.
fn indented(mut line: Line<'static>, by: usize) -> Line<'static> {
    line.spans.insert(0, Span::raw(" ".repeat(by)));
    line
}

/// Truncate to at most `width` display cells, ending in `…` when cut.
pub(crate) fn truncate(s: &str, width: usize) -> String {
    let s = flatten(s);
    if cells(&s) <= width {
        return s;
    }
    if width == 0 {
        return String::new();
    }
    let mut out = String::new();
    let mut used = 0;
    for c in s.chars() {
        let w = c.width().unwrap_or(0);
        if used + w > width - 1 {
            break;
        }
        out.push(c);
        used += w;
    }
    out.push('…');
    // A sequence such as an emoji with a variation selector draws wider than its chars add up
    // to: cut further until the result fits as drawn.
    while cells(&out) > width && out.chars().count() > 1 {
        let keep = out.chars().count() - 2;
        out = out.chars().take(keep).chain(['…']).collect();
    }
    out
}

/// Pad with spaces to exactly `width` display cells (never shortens).
pub(crate) fn pad(s: &str, width: usize) -> String {
    let w = cells(s);
    format!("{s}{}", " ".repeat(width.saturating_sub(w)))
}

/// The label column of a card or pane that lists custom fields: the longest name and two
/// spaces, between 8 and 14 cells. 8 without any.
fn label_column<'a>(names: impl Iterator<Item = &'a str>) -> usize {
    let widest = names
        .map(|n| flatten(conflicts::shown_name(n)).width())
        .max();
    widest.map_or(8, |w| (w + 2).clamp(8, 14))
}
