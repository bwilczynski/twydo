//! Rendering: three panes plus a status line, drawn from [`App`] state. Chrome uses only the
//! 16 ANSI colours; true colour appears solely on the `▌` list bars.

pub(crate) mod backups;
mod card;
pub(crate) mod conflicts;
mod details;
mod filtercard;
mod hint;
mod listcard;
mod picker;
mod recovery;
mod sidebar;
mod status;
mod tasks;
mod theme;

use theme::muted as dim;

use ratatui::Frame;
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

pub fn draw(f: &mut Frame, app: &App) {
    let area = f.area();
    if area.width == 0 || area.height == 0 {
        app.sidebar_hidden.set(true);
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
    status::render(f, bottom, app, tasks::rows_inside(mid));
    for overlay in overlays(app) {
        match overlay {
            Overlay::Help => render_help(f, area, &app.snapshot),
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
    DeletedLists(&'a DeletedLists),
    Backups(&'a BackupPanel),
    Recovery,
}

/// The open overlays, in drawing order. [`draw`] draws only these, and any of them holds
/// [`message_visible`] back, so a new one cannot be left out of either.
fn overlays(app: &App) -> Vec<Overlay<'_>> {
    let recovery = app.recovery.is_some() || app.confirmation.is_some();
    [
        app.show_help.then_some(Overlay::Help),
        app.show_errors.then_some(Overlay::Errors),
        app.show_conflicts.then_some(Overlay::Conflicts),
        app.form.is_some().then_some(Overlay::Card),
        app.picker.as_ref().map(Overlay::Picker),
        app.list_form.as_ref().map(Overlay::ListForm),
        app.filter_form.as_ref().map(Overlay::FilterForm),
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

/// Truncate to at most `width` display cells, ending in `…` when cut.
pub(crate) fn truncate(s: &str, width: usize) -> String {
    let s = flatten(s);
    if s.width() <= width {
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
    while out.width() > width && out.chars().count() > 1 {
        let keep = out.chars().count() - 2;
        out = out.chars().take(keep).chain(['…']).collect();
    }
    out
}

/// Pad with spaces to exactly `width` display cells (never shortens).
pub(crate) fn pad(s: &str, width: usize) -> String {
    let w = s.width();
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

const HELP: &[(&str, &str, bool)] = &[
    ("j/k  gg/G  Ctrl-d/u", "move (in Details: scroll)", false),
    ("h/l  Tab", "focus pane", false),
    ("Sidebar o / i / dd", "create / edit / delete list", false),
    (
        ":lists",
        "manage lists, including hidden and archived",
        false,
    ),
    ("Enter", "expand/collapse a parent", false),
    (
        "Enter on a leaf, i",
        "edit task in a card (Tab fields, Enter save, ? formats)",
        false,
    ),
    ("x  Space", "toggle done", false),
    (
        "X",
        "cancel: not needed; a repeating task skips this one",
        false,
    ),
    (
        "o  O",
        "new task below / above (Enter save, Tab card)",
        false,
    ),
    ("J  K", "reorder nested items down/up (Tasks pane)", false),
    ("c", "clone: a new open task with its subtasks", false),
    ("dd", "delete", false),
    ("u  Ctrl-r", "undo / redo", false),
    ("t  T", "due today / tomorrow, this one only", false),
    (
        "]  [  }  {",
        "due +1/-1 day, +1/-1 week, this one only",
        false,
    ),
    ("m", "choose a list or parent (type to filter)", false),
    (
        "m",
        "move the list or filter within its heading (sidebar)",
        false,
    ),
    (
        ">>  <<",
        "indent / outdent in list views (evidence gated)",
        false,
    ),
    ("r", "card on the Repeat field", false),
    ("A", "card on the Alert field", false),
    ("F", "card on the first this-time field", false),
    ("#", "card on the Tags row", false),
    ("a", "add items to a project or checklist", false),
    ("f", "search all tasks (Enter results, Esc back)", false),
    ("Ctrl-s in Search", "save the search as a filter", false),
    (
        "f / i / dd on filter",
        "search with it / edit / delete",
        false,
    ),
    ("/  n  N", "search in view", false),
    (
        "/ in the sidebar",
        "find an entry (Enter opens, Esc back)",
        false,
    ),
    ("0-5", "", false),
    (":list <name>  :q", "open list / quit", false),
    (
        ":errors",
        "unreadable files and sync errors (j/k scroll)",
        false,
    ),
    (
        ":discover",
        "find lists created on another device, then sync",
        false,
    ),
    (
        ":forget-list [list]",
        "confirm remote deletion and preserve local copy",
        false,
    ),
    (
        ":recover [id destination]",
        "browse backups / recover into an existing list",
        false,
    ),
    (
        ":sync  :sync! <list>",
        "sync / apply an emptied list",
        false,
    ),
    (
        ":backups",
        "what changed since a backup, and restore from it",
        false,
    ),
    (
        ":conflicts",
        "resolve sync conflicts (l local, r remote)",
        false,
    ),
    ("?  Esc", "toggle help / clear", false),
];

fn render_help(f: &mut Frame, area: Rect, snap: &twydo_core::views::Snapshot) {
    let rect = overlay_rect(area, 70, HELP.len() as u16 + 2);
    let lines: Vec<Line> = HELP
        .iter()
        .map(|(keys, what, gated)| {
            // The number keys follow the storage format.
            let (keys, what) = match *keys {
                "0-5" => crate::app::numbered_help(snap),
                k => (k.to_string(), (*what).to_string()),
            };
            let mut spans = vec![
                Span::styled(pad(&keys, 21), theme::accent()),
                Span::raw(what),
            ];
            if *gated {
                spans.push(Span::styled(" (after gate)", dim()));
            }
            Line::from(spans)
        })
        .collect();
    f.render_widget(Clear, rect);
    f.render_widget(
        Paragraph::new(lines).block(
            Block::bordered()
                .border_type(BorderType::Rounded)
                .title(" Help "),
        ),
        rect,
    );
}
