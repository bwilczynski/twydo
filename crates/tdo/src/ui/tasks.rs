//! Middle pane: the current view's tasks under date-group headers.

use std::collections::HashSet;

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Padding, Paragraph};
use twydo_core::format::{relative_date, start_ahead};
use twydo_core::model::repeat::short_hint;
use twydo_core::model::tags::shown;
use twydo_core::model::{Status, Task};
use twydo_core::recur::parse_strict;
use twydo_core::views::{DateGroup, Row, View, date_group, group_label};
use unicode_width::UnicodeWidthStr;

use super::{
    bar_color, card, cells, dim, hint, indented, list_name, pad, pane_block, theme, truncate,
    view_name,
};
use crate::app::{App, Mode, NewRow, Pane};
use crate::backups::count as count_of;
use crate::lineedit;

const MAX_HINT: usize = 12;
const MAX_DATE: usize = 16;
/// The date column with a start hint after the date.
const MAX_DATE_STARTS: usize = 40;
/// Narrowest title column worth keeping the hint column beside.
const MIN_TITLE: usize = 12;
/// The list column of the Search view.
const MAX_LIST: usize = 16;
/// Narrowest title column worth keeping the list column beside.
const MIN_TITLE_BESIDE_LIST: usize = 24;
/// Rows inside the pane below which the line under the query goes.
const QUERY_FULL: u16 = 4;
const EXAMPLES: [&str; 3] = [
    "supplier: Company1",
    "has:\"invoices from\" not has:amount",
    "is:open due:<7d",
];

/// The view's title in `room` cells, and behind it how many tasks are marked: that stays whole.
fn pane_title(app: &App, room: usize) -> String {
    let Some(marked) = app.marked_text(room) else {
        return view_title(app, room);
    };
    let left = room.saturating_sub(marked.width() + " · ".width());
    match truncate(&view_title(app, left), left) {
        title if title.is_empty() => marked,
        title => format!("{title} · {marked}"),
    }
}

/// The view's name, and the `/` filter over it with the key that clears it, in `room` cells.
fn view_title(app: &App, room: usize) -> String {
    if let Some(filter) = app.active_filter() {
        let name = match &app.view {
            View::Today => "Today".to_string(),
            v => view_name(&app.snapshot, v),
        };
        let clear = if app.esc_clears_filter() {
            " · Esc clear"
        } else {
            ""
        };
        // The key stays whole; a long name and a long filter share what it leaves.
        let room = room.saturating_sub(" · /".width() + clear.width());
        let filter = truncate(filter, room.saturating_sub(name.width()).max(room / 2));
        let name = truncate(&name, room.saturating_sub(filter.width()));
        return format!("{name} · /{filter}{clear}");
    }
    match &app.view {
        View::Today => format!("Today · {}", app.now.format("%A %-d %b")),
        v => view_name(&app.snapshot, v),
    }
}

/// The status glyph: completed, cancelled, repeating or open.
pub(super) fn glyph(app: &App, idx: usize) -> &'static str {
    let t = &app.snapshot.tasks[idx];
    if t.status == Status::Completed {
        "✓"
    } else if t.status == Status::Cancelled {
        "✗"
    } else if t.rrule.is_some() {
        "↺"
    } else {
        "○"
    }
}

pub(super) fn type_mark(_app: &App, _idx: usize) -> &'static str {
    ""
}

/// `[done/n]` for a parent with subtasks on the new format, `[n]` for a parent with n items
/// on the legacy one, else nothing.
fn count(app: &App, idx: usize) -> String {
    twydo_core::details::subtask_count(&app.snapshot, idx)
        .map_or_else(String::new, |(d, n)| format!("[{d}/{n}]"))
}

/// The repeat hint, or nothing.
fn hint(t: &Task) -> String {
    t.rrule
        .as_deref()
        .and_then(|r| parse_strict(r).ok())
        .map(|r| short_hint(&r))
        .unwrap_or_default()
}

fn date_text(app: &App, t: &Task) -> String {
    t.due
        .as_ref()
        .or(t.start.as_ref())
        .map(|d| relative_date(d, app.now))
        .unwrap_or_default()
}

/// New format only: a start still ahead of a task that has a due, as `starts <date>`. A task
/// with a start only already shows it as its date.
fn start_hint(app: &App, t: &Task) -> Option<String> {
    let start = t.start.as_ref()?;
    (t.due.is_some() && start_ahead(start, app.now))
        .then(|| format!("starts {}", relative_date(start, app.now)))
}

/// The date column's text: the date, then the start hint when `starts`.
fn date_column(app: &App, t: &Task, starts: bool) -> (String, String) {
    let hint = start_hint(app, t)
        .filter(|_| starts)
        .map_or_else(String::new, |h| format!("  {h}"));
    (date_text(app, t), hint)
}

/// Overdue by the task's own dates, wherever its row sits (nested, ungrouped).
fn is_overdue(app: &App, idx: usize) -> bool {
    app.snapshot.tasks[idx].status == Status::Open
        && date_group(&app.snapshot, idx, app.now, false) == DateGroup::Overdue
}

/// A task carrying load warnings, a reason edits stay off, or an unresolved conflict: marked `!` before the title.
fn flagged(app: &App, t: &Task) -> bool {
    !t.warnings.is_empty() || t.blocked.is_some() || app.conflict_for(&t.uid).is_some()
}

enum Item {
    Header(String, bool, usize),
    Blank,
    Row(Row),
}

/// Whether a pane with `rows` inside has the line under the query.
pub(super) fn under_query_fits(rows: u16) -> bool {
    rows >= QUERY_FULL
}

/// Whether the open view stands under its query.
pub(super) fn has_query(app: &App) -> bool {
    matches!(app.view, View::Search | View::Filter(_))
}

/// The error of the query, else the notices of the results, with the style they take.
pub(super) fn under_query(app: &App) -> Option<(String, Style)> {
    if let Some(found) = app.open_found() {
        return match &found.error {
            Some(e) => Some((format!("{e} · i in the sidebar to edit"), theme::warning())),
            None => (!found.notices.is_empty()).then(|| (found.notices.join("; "), dim())),
        };
    }
    match &app.query.error {
        Some(e) => Some((e.clone(), theme::warning())),
        None => (!app.query.notices.is_empty()).then(|| (app.query.notices.join("; "), dim())),
    }
}

/// Draw the query line, and what goes under it, on top of `area`; return the rows left.
fn query_head(f: &mut Frame, area: Rect, app: &App) -> Rect {
    let typing = app.mode == Mode::Query;
    let taken = match area.height {
        0 => 0,
        // The only row is the line while it has the keys, else the selected task's.
        1 => u16::from(typing),
        h if under_query_fits(h) => 2,
        _ => 1,
    };
    if taken == 0 {
        return area;
    }
    let width = (area.width as usize).saturating_sub(2);
    let mut line = vec![Span::styled("› ", theme::accent())];
    if typing {
        line.extend(lineedit::window(&app.query.text, app.query.caret, width).spans(Style::new()));
    } else if let Some(filter) = app.open_filter() {
        line = vec![
            Span::raw("  "),
            Span::styled(truncate(&filter.query, width), dim()),
        ];
    } else {
        line.push(Span::raw(truncate(&app.query.text, width)));
    }
    let mut lines = vec![Line::from(line)];
    if taken == 2
        && let Some(hint) = app.query_hint()
    {
        let (line, completes) = hint::line(&hint.names, " · ", width, hint.offer.is_some());
        app.offer.replace(hint.offer.filter(|_| completes));
        lines.push(indented(line, 2));
    } else if let Some((text, style)) = under_query(app).filter(|_| taken == 2) {
        lines.push(Line::styled(truncate(&text, area.width as usize), style));
    }
    let head = Rect {
        height: taken,
        ..area
    };
    f.render_widget(Paragraph::new(lines), head);
    Rect {
        y: area.y + taken,
        height: area.height - taken,
        ..area
    }
}

/// The rows of a wrong query are not to be acted on: every cell is dimmed.
fn dimmed(mut line: Line<'static>) -> Line<'static> {
    for s in &mut line.spans {
        // Bold and dim share one reset code, so bold goes.
        s.style = s
            .style
            .remove_modifier(Modifier::BOLD)
            .add_modifier(Modifier::DIM);
    }
    line
}

/// What stands in a view without rows.
fn empty_lines(app: &App, width: usize) -> Vec<Line<'static>> {
    let line = |text: &str| Line::styled(truncate(text, width), dim());
    let total: usize = app.view_result().groups.iter().map(|(_, r)| r.len()).sum();
    if !has_query(app) && total == 0 {
        vec![line("No tasks")]
    } else if app.query_wrong() || app.open_found().is_some_and(|f| f.error.is_some()) {
        // The error above says it all.
        Vec::new()
    } else if app.view == View::Search && app.query.text.trim().is_empty() {
        EXAMPLES.iter().map(|e| line(e)).collect()
    } else if total == 0 {
        vec![line("No tasks found")]
    } else {
        // The view has rows, so the `/` filter hid them all.
        let filter = app.active_filter().unwrap_or_default();
        let around = "No matches for \"\"".width();
        let filter = truncate(filter, width.saturating_sub(around));
        let mut hidden = format!("{} hidden", count_of(total, "task"));
        if app.esc_clears_filter() {
            hidden.push_str(" · Esc show all");
        }
        vec![line(&format!("No matches for \"{filter}\"")), line(&hidden)]
    }
}

/// The parent a row shown away from it names, to follow its title.
fn parent_hint(app: &App, r: &Row) -> Option<String> {
    // Keep parent context for independently displayed Today rows and detached tree roots;
    // rows nested beneath their parent need none.
    match (&app.view, r.parent_hint) {
        (
            View::Today
            | View::All
            | View::NextDays(_)
            | View::List(_)
            | View::Search
            | View::Filter(_),
            Some(p),
        ) if r.depth == 0 => Some(format!("  ↳ {}", app.snapshot.tasks[p].summary)),
        _ => None,
    }
}

/// The cells the parent hint takes from a title column of `title_w` cells.
fn hint_budget(hint: Option<&str>, title_w: usize) -> usize {
    hint.map_or(0, |s| cells(&truncate(s, title_w / 3)))
}

fn marker(app: &App, idx: usize) -> &'static str {
    // A queued edit shows as saved, with a muted marker until a sync lets it be written.
    if app.snapshot.is_pending(idx) {
        QUEUED_MARKER
    } else {
        ""
    }
}

/// Two spaces and the leading tags that fit whole in `room` cells, or nothing.
fn tag_text(tags: &[String], room: usize) -> String {
    let mut out = String::new();
    for tag in tags {
        let gap = if out.is_empty() { "  " } else { " " };
        let next = format!("{out}{gap}{}", shown(tag));
        if cells(&next) > room {
            break;
        }
        out = next;
    }
    out
}

/// Group headers and rows in display order: those of `App::visible_groups`.
fn items(app: &App) -> Vec<Item> {
    let today = app.now.date_naive();
    let mut out = Vec::new();
    for (g, rows) in app.visible_groups() {
        if let Some(title) = group_label(g, today) {
            if !out.is_empty() {
                out.push(Item::Blank);
            }
            out.push(Item::Header(title, g == DateGroup::Overdue, rows.len()));
        }
        // A match whose parent the `/` filter hides stands alone, and so names its parent.
        let alone = |r: &Row| match app.snapshot.parent(r.task) {
            Some(p) => !rows.iter().any(|above| above.task == p),
            None => false,
        };
        out.extend(rows.iter().map(|r| {
            let depth = if alone(r) { 0 } else { r.depth };
            Item::Row(Row { depth, ..*r })
        }));
    }
    out
}

/// The rows inside the pane drawn in `area`: its borders take two.
pub(super) fn rows_inside(area: Rect) -> u16 {
    area.height.saturating_sub(2)
}

/// Draw the pane; with the edit card open, in place of its task's row when it fits, and with
/// a new row open, that row next to its anchor (at the top when the anchor is not shown).
/// Returns whether the card was drawn here (else the caller draws it as an overlay).
pub fn render(f: &mut Frame, area: Rect, app: &App) -> bool {
    // The title stands between the corners, with a space on each side.
    let room = usize::from(area.width).saturating_sub(4);
    let block = pane_block(pane_title(app, room), app, Pane::Tasks).padding(Padding::horizontal(1));
    let inner = block.inner(area);
    f.render_widget(block, area);
    app.rows_hidden.set(inner.width == 0 || inner.height == 0);
    if inner.width == 0 || inner.height == 0 {
        return false;
    }
    let inner = if has_query(app) {
        query_head(f, inner, app)
    } else {
        inner
    };
    if inner.height == 0 {
        app.rows_hidden.set(true);
        return false;
    }
    let card = app.form.as_ref().and_then(|e| {
        let h = card::height(app, e, inner.width);
        (inner.width >= card::MIN_WIDTH && h <= inner.height).then_some((e, h as usize))
    });
    let width = inner.width as usize;
    let items = items(app);
    let new_row = app.new_row.as_ref();
    let new_anchor = app.new_row_anchor();
    if items.is_empty() && new_row.is_none() {
        // A new task's card in an empty view sits at the top.
        if let Some((e, h)) = card.filter(|(e, _)| e.uid.is_none()) {
            card::render(
                f,
                Rect {
                    height: h as u16,
                    ..inner
                },
                app,
                e,
            );
            return true;
        }
        f.render_widget(Paragraph::new(empty_lines(app, width)), inner);
        return false;
    }

    // Which columns the pane has room for, and how wide each may be, is decided over every
    // row; a row then takes only the cells of its own.
    let task_rows: Vec<&Row> = items
        .iter()
        .filter_map(|i| if let Item::Row(r) = i { Some(r) } else { None })
        .collect();
    let col = |f: &dyn Fn(&Row) -> String, cap: usize| {
        task_rows
            .iter()
            .map(|r| cells(&f(r)))
            .max()
            .unwrap_or(0)
            .min(cap)
    };
    let glyph_w = 1;
    let type_w = if task_rows.iter().any(|r| !type_mark(app, r.task).is_empty()) {
        2
    } else {
        0
    };
    // The new format's `[d/n]` markers get the width they show; a narrow pane drops the
    // column below instead of cutting the numbers.
    let mut count_w = col(&|r| count(app, r.task), usize::MAX);
    let mut hint_w = col(&|r| hint(&app.snapshot.tasks[r.task]), MAX_HINT);
    // A new row counts as the row it will be saved as.
    let new_due = new_row
        .filter(|n| n.target.due_today)
        .map_or(0, |_| "Today".len());
    let new_list = new_row.map_or(0, |n| {
        cells(&list_name(&app.snapshot, &n.target.collection))
    });
    let date_cap = |starts: bool| {
        let width = |r: &Row| {
            let (d, h) = date_column(app, &app.snapshot.tasks[r.task], starts);
            format!("{d}{h}").width()
        };
        task_rows
            .iter()
            .map(|r| width(r))
            .max()
            .unwrap_or(0)
            .max(new_due)
            .min(if starts { MAX_DATE_STARTS } else { MAX_DATE })
    };
    let mut starts = true;
    let mut date_w = date_cap(true);
    let max_depth = task_rows
        .iter()
        .map(|r| r.depth as usize * 2)
        .max()
        .unwrap_or(0);
    let mark_w = if task_rows
        .iter()
        .any(|r| flagged(app, &app.snapshot.tasks[r.task]))
    {
        2
    } else {
        0
    };
    let marked: HashSet<usize> = app.marked().into_iter().collect();
    let dot_w = if marked.is_empty() { 0 } else { 2 };
    let left_fixed = 2 + dot_w + max_depth + glyph_w + 1 + type_w + mark_w;
    let gap = |w: usize| if w > 0 { w + 1 } else { 0 };
    // Only Search and filters name each row's list; the column is the first to go.
    let mut list_w = if has_query(app) {
        col(
            &|r| list_name(&app.snapshot, &app.snapshot.tasks[r.task].collection),
            MAX_LIST,
        )
        .max(new_list.min(MAX_LIST))
    } else {
        0
    };
    let beside_list = gap(list_w) + gap(count_w) + gap(hint_w) + gap(date_w);
    if width < left_fixed + beside_list + MIN_TITLE_BESIDE_LIST {
        list_w = 0;
    }
    let right = |c: usize, h: usize| gap(list_w) + gap(c) + gap(h) + gap(date_w);
    // Narrow panes lose the repeat hint first, then the item count.
    if width < left_fixed + right(count_w, hint_w) + MIN_TITLE {
        hint_w = 0;
    }
    if width < left_fixed + right(count_w, hint_w) + MIN_TITLE {
        count_w = 0;
    }
    // The start hint goes after the item count.
    if width < left_fixed + right(count_w, hint_w) + MIN_TITLE {
        starts = false;
        date_w = date_cap(false);
    }
    let cols = Cols {
        dot: dot_w,
        glyph: glyph_w,
        kind: type_w,
        mark: mark_w,
        list: list_w,
        count: count_w,
        hint: hint_w,
        date: date_w,
        starts,
    };
    if items.is_empty()
        && let Some(row) = new_row
    {
        let line = new_row_line(app, row, 0, width, &cols);
        f.render_widget(Paragraph::new(line), inner);
        return false;
    }

    let mut lines: Vec<Line> = Vec::new();
    let mut card_at: Option<usize> = None;
    let mut row_at: Option<usize> = None;
    let mut selected_line = 0;
    let mut row_no = 0;
    for item in &items {
        match item {
            Item::Blank => lines.push(Line::raw("")),
            Item::Header(title, overdue, n) => {
                let count = n.to_string();
                let style = if *overdue {
                    theme::overdue().add_modifier(Modifier::BOLD)
                } else {
                    Style::new().add_modifier(Modifier::BOLD)
                };
                let title = truncate(title, width.saturating_sub(count.width() + 1));
                let gap = width.saturating_sub(title.width() + count.width());
                lines.push(Line::from(vec![
                    Span::styled(title, style),
                    Span::raw(" ".repeat(gap)),
                    Span::styled(count, dim()),
                ]));
            }
            Item::Row(r) => {
                // While a new row is open it is the selection, not the cursor's row.
                let at_cursor = row_no == app.cursor && new_row.is_none();
                if at_cursor {
                    selected_line = lines.len();
                }
                // A wrong query keeps the scroll but selects nothing.
                let selected = at_cursor && !app.query_wrong();
                row_no += 1;
                let uid = &app.snapshot.tasks[r.task].uid;
                let anchored = new_row.filter(|_| new_anchor.as_ref() == Some(uid));
                let new_line = |below: bool| {
                    anchored.filter(|n| n.below == below).map(|n| {
                        let into = n.target.parent.as_ref() == Some(uid);
                        let depth = r.depth as usize + usize::from(into);
                        new_row_line(app, n, depth, width, &cols)
                    })
                };
                if let Some(l) = new_line(false) {
                    row_at = Some(lines.len());
                    lines.push(l);
                }
                // The card takes its task's row; a new task's card opens below the cursor.
                let card_here = card.filter(|(e, _)| e.uid.as_ref() == Some(uid));
                if card_here.is_none() {
                    lines.push(row_line(
                        app,
                        r,
                        selected,
                        marked.contains(&r.task),
                        width,
                        &cols,
                    ));
                }
                let new_here = card.filter(|(e, _)| e.uid.is_none() && at_cursor);
                if let Some((_, h)) = card_here.or(new_here) {
                    card_at = Some(lines.len());
                    lines.extend(std::iter::repeat_n(Line::raw(""), h));
                }
                if let Some(l) = new_line(true) {
                    row_at = Some(lines.len());
                    lines.push(l);
                }
            }
        }
    }
    // A row whose anchor the view does not show goes on top.
    if let Some(n) = new_row {
        selected_line = row_at.unwrap_or_else(|| {
            lines.insert(0, new_row_line(app, n, 0, width, &cols));
            0
        });
    }

    let h = inner.height as usize;
    // Scroll so the card is whole (it fits: `card` checked its height), else the cursor row.
    let (last, first) = match (card, card_at) {
        (Some((_, ch)), Some(at)) => (at + ch, at),
        _ => (selected_line + 1, selected_line),
    };
    let mut offset = last.saturating_sub(h);
    // Keep the group header above the first row visible when it fits.
    if offset > 0 && offset == first && first >= 1 && last - first < h {
        offset -= 1;
    }
    let mut visible: Vec<Line> = lines.into_iter().skip(offset).take(h).collect();
    if app.query_wrong() {
        visible = visible.into_iter().map(dimmed).collect();
    }
    f.render_widget(Paragraph::new(visible), inner);
    let (Some((e, ch)), Some(at)) = (card, card_at) else {
        return false;
    };
    let y = inner.y + (at - offset) as u16;
    card::render(
        f,
        Rect {
            y,
            height: ch as u16,
            ..inner
        },
        app,
        e,
    );
    true
}

/// The new row: the target list's bar, an open glyph, and the typed title with the cursor,
/// lined up with the rows' titles. The cells its saved row will need stay blank, so the title
/// does not move on save. Highlighted as the selection.
fn new_row_line(app: &App, row: &NewRow, depth: usize, width: usize, cols: &Cols) -> Line<'static> {
    let indent = depth * 2;
    let glyph_w = cols.glyph.max(1);
    let list = if cols.list > 0 {
        let name = list_name(&app.snapshot, &row.target.collection);
        cells(&truncate(&name, cols.list)) + 1
    } else {
        0
    };
    let due = if row.target.due_today {
        " Today".len()
    } else {
        0
    };
    let room = width.saturating_sub(2 + cols.dot + indent + glyph_w + 1 + cols.kind + cols.mark);
    let title_w = room.saturating_sub(list + due);
    let title = crate::lineedit::window(&row.title, row.caret, title_w);
    let filler = room.saturating_sub(title.width());
    let mut spans = vec![
        Span::styled("›", theme::accent()),
        Span::styled(
            "▌",
            Style::new().fg(bar_color(&app.snapshot, &row.target.collection)),
        ),
        Span::raw(" ".repeat(cols.dot + indent)),
        Span::raw(pad("○", glyph_w)),
        Span::raw(" ".repeat(1 + cols.kind + cols.mark)),
    ];
    spans.extend(title.spans(Style::new()));
    spans.push(Span::raw(" ".repeat(filler)));
    Line::from(spans).style(theme::selection())
}

/// The columns every row may have, and the widest each may be. 0 leaves one out of every row.
#[derive(Clone, Copy, Default)]
struct Cols {
    /// The dot of the marked tasks and its space; 0 while none is marked.
    dot: usize,
    glyph: usize,
    /// The type mark and its space; 0 when no row is a project or checklist.
    kind: usize,
    /// The `!` flag column.
    mark: usize,
    /// The list's name, in Search only.
    list: usize,
    count: usize,
    hint: usize,
    date: usize,
    /// Whether the date column carries the start hint.
    starts: bool,
}

/// Follows the title of a task whose edit waits in the write queue.
const QUEUED_MARKER: &str = " (queued)";

fn row_line(
    app: &App,
    r: &Row,
    selected: bool,
    marked: bool,
    width: usize,
    cols: &Cols,
) -> Line<'static> {
    let Cols {
        dot: dot_w,
        glyph: glyph_w,
        kind: type_w,
        mark: mark_w,
        list: list_w,
        count: count_w,
        hint: hint_w,
        date: date_w,
        starts,
    } = *cols;
    let t = &app.snapshot.tasks[r.task];
    let overdue = is_overdue(app, r.task);
    let indent = r.depth as usize * 2;
    let left = 2 + dot_w + indent + glyph_w + 1 + type_w + mark_w;
    // A column left out costs nothing: its text is not even looked up.
    let cell = |w: usize, text: &dyn Fn() -> String| {
        (w > 0)
            .then(text)
            .filter(|s| !s.is_empty())
            .map(|s| truncate(&s, w))
    };
    let list = cell(list_w, &|| list_name(&app.snapshot, &t.collection));
    let count = cell(count_w, &|| count(app, r.task));
    let repeat = cell(hint_w, &|| hint(t));
    let (date, starts) = date_column(app, t, starts);
    let due = cell(date_w, &|| format!("{date}{starts}"));
    // The row's own cells, packed against the right edge: what it lacks, its title can use.
    let right: usize = [&list, &count, &repeat, &due]
        .into_iter()
        .flatten()
        .map(|s| cells(s) + 1)
        .sum();
    let title_w = width.saturating_sub(left + right);

    let parent_hint = parent_hint(app, r);
    let budget = hint_budget(parent_hint.as_deref(), title_w);
    let marker = marker(app, r.task);
    let marker_w = cells(marker);
    let title = truncate(&t.summary, title_w.saturating_sub(budget + marker_w));
    let remaining = title_w.saturating_sub(cells(&title) + marker_w);
    let suffix = parent_hint
        .map(|s| truncate(&s, remaining))
        .unwrap_or_default();
    let mut filler = remaining.saturating_sub(cells(&suffix));
    // Tags get only cells that are otherwise blank; one stays free before the columns.
    let tags = tag_text(&t.tags, filler.saturating_sub(usize::from(right > 0)));
    filler -= cells(&tags);

    let text = if overdue {
        theme::overdue()
    } else {
        Style::new()
    };
    // With the sidebar focused the cursor is on a view or list, not on a task.
    let pointed = selected && app.focus != Pane::Sidebar;
    let mut spans = vec![
        Span::styled(
            if pointed { "›" } else { " " },
            if app.focus == Pane::Tasks {
                theme::accent()
            } else {
                dim()
            },
        ),
        Span::styled(
            "▌",
            Style::new().fg(bar_color(&app.snapshot, &t.collection)),
        ),
        Span::styled(pad(if marked { "●" } else { "" }, dot_w), theme::accent()),
        Span::raw(" ".repeat(indent)),
        Span::styled(pad(glyph(app, r.task), glyph_w), text),
        Span::raw(" "),
    ];
    if type_w > 0 {
        spans.push(Span::styled(pad(type_mark(app, r.task), type_w), text));
    }
    if mark_w > 0 {
        let mark = if flagged(app, t) { "!" } else { " " };
        spans.push(Span::styled(
            pad(mark, mark_w),
            theme::warning().add_modifier(Modifier::DIM),
        ));
    }
    spans.extend([
        Span::styled(
            title,
            if t.status != Status::Open {
                text.add_modifier(Modifier::CROSSED_OUT)
            } else {
                text
            },
        ),
        Span::styled(marker, theme::muted()),
        Span::styled(suffix, dim()),
        Span::styled(tags, dim()),
        Span::raw(" ".repeat(filler)),
    ]);
    for text in [list, count, repeat].into_iter().flatten() {
        spans.push(Span::raw(" "));
        spans.push(Span::styled(text, dim()));
    }
    if let Some(full) = due {
        spans.push(Span::raw(" "));
        // The hint is dim; a truncated column keeps the date's style.
        match full.strip_prefix(date.as_str()) {
            Some(rest) if !starts.is_empty() && rest == starts => {
                spans.push(Span::styled(date, text));
                spans.push(Span::styled(rest.to_string(), dim()));
            }
            _ => spans.push(Span::styled(full, text)),
        }
    }
    if selected && app.focus == Pane::Tasks {
        for s in &mut spans {
            s.style = s.style.remove_modifier(Modifier::DIM);
        }
        Line::from(spans).style(theme::selection())
    } else {
        Line::from(spans)
    }
}
