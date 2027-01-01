//! Bottom line: mode, the unreadable-files indicator, key hints (or the message), and the
//! open view, with the task cursor's position in it unless the sidebar has focus.

use ratatui::Frame;
use ratatui::layout::{Alignment, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

use twydo_core::format::relative_date;
use twydo_core::sync::report::force_name;
use twydo_daemon::protocol::methods::WireCollState;
use twydo_daemon::server::sessions::QUEUED;

use super::{NO_DUE, dim, flatten, hint, keys, list_name, tasks, theme, truncate, view_name};
use crate::app::{App, Draft, FOLLOW, Follow, Mode, Pane, missing_lists};
use crate::form::{EditForm, Field, Spot};
use crate::lineedit;

/// The sidebar's keys: task keys do nothing there, and `o` makes a list.
const SIDEBAR_HINTS: &str = "j/k move  l tasks  / find  o new list  i edit  m move  : cmd  ? help";

const PLAIN_HINTS: &str = "Tab next field  Enter save  Esc cancel";
const COMPLETE_HINTS: &str = "Tab complete  Enter save  Esc cancel";

const COMPLETE_ADD_HINTS: &str = "Tab complete  Enter or : to the value  Esc cancel";

/// The keys of the card's focused spot.
fn card_hints(form: &EditForm) -> &'static str {
    match form.spot() {
        Spot::Builtin(Field::Notes) => {
            "Enter edit in $EDITOR  Tab next field  Ctrl-s save  Esc cancel"
        }
        Spot::Builtin(Field::List) => "Enter pick a list  Tab next field  Ctrl-s save  Esc cancel",
        Spot::Builtin(f) if f.help().is_some() => {
            "? format help  Tab next field  Enter save  Esc cancel"
        }
        Spot::Builtin(_) | Spot::Tags => PLAIN_HINTS,
        // A field of unknown kind is given one with Ctrl-t on any task.
        Spot::Row(i)
            if form.shows_kind() || form.custom.rows.get(i).is_some_and(|r| r.per.is_none()) =>
        {
            "Enter save  Ctrl-t every/this  Ctrl-x remove  Tab next field  Esc cancel"
        }
        Spot::Row(_) => "Enter save  Ctrl-x remove  Tab next field  Esc cancel",
        Spot::Add if form.custom.adding.trim().is_empty() => {
            "type a field name  Tab next field  Enter save  Esc cancel"
        }
        Spot::Add => "Enter or : to the value  Tab next field  Esc cancel",
    }
}

/// The cells a message needs to be worth showing.
const LEAST_MESSAGE: usize = 12;

/// What is being moved in the sidebar, and whether its order is being saved.
fn moving(app: &App) -> Option<(&'static str, bool)> {
    let list = app.list_move.as_ref().map(|m| ("list", m.busy));
    list.or_else(|| app.filter_move.as_ref().map(|m| ("filter", m.busy)))
}

/// Whether the line, on the terminal as last sized, shows `app.message` rather than a prompt
/// and has room for it beside the warnings.
pub(super) fn shows_message(app: &App) -> bool {
    has_line(app) && message_room(app) >= LEAST_MESSAGE
}

/// Whether the line is there and `app.message` has it.
fn has_line(app: &App) -> bool {
    // The pane is as tall as the screen but for this line and its two borders.
    !error_first(app, app.size.1.saturating_sub(3))
        && app.mode == Mode::Normal
        && moving(app).is_none()
        && app.delete_waiting().is_none()
        && app.size.1 > 0
}

/// Whether the line, on the terminal as last sized, shows which task `gf` follows. The warnings
/// give way to that.
pub(super) fn shows_offer(app: &App, follow: &Follow) -> bool {
    let room = usize::from(app.size.0).saturating_sub(" NORMAL  ".len());
    has_line(app) && room >= least_offer(follow)
}

/// Whether the line, on the terminal as last sized, has room for all that a question says to
/// press.
pub(super) fn shows_question(app: &App) -> bool {
    let room = usize::from(app.size.0).saturating_sub(" NORMAL  ".len());
    let needs = app.message.as_deref().map_or(0, |m| cells(answers(m)));
    app.size.1 > 0 && room >= needs
}

/// The cells left for a message beside the warnings, on the terminal as last sized.
pub(super) fn message_room(app: &App) -> usize {
    let before: usize = warnings(app).iter().map(|s| cells(&s.content)).sum();
    usize::from(app.size.0).saturating_sub(" NORMAL  ".len() + before)
}

/// What stands between the mode badge and the message: unreadable files and the sync state.
fn warnings(app: &App) -> Vec<Span<'static>> {
    let mut out = Vec::new();
    // Persistent while any file fails to load; `:errors` lists them.
    if let Some(u) = unreadable(app) {
        out.push(Span::styled(
            u,
            theme::warning().add_modifier(Modifier::BOLD),
        ));
        out.push(Span::raw("  "));
    }
    if let Some(days) = app
        .backup
        .as_ref()
        .and_then(|b| crate::backups::days_without(b, app.now.to_utc()))
    {
        let text = format!(
            "! no backup for {}",
            crate::backups::count(days as usize, "day")
        );
        out.push(Span::styled(text, theme::warning()));
        out.push(Span::raw("  "));
    }
    let sync = sync_segment(app);
    if !sync.is_empty() {
        out.extend(sync.into_iter().map(|(t, s)| Span::styled(t, s)));
        out.push(Span::raw("  "));
    }
    out
}

/// Whether a wrong query's error takes the message's place: the pane has no room for it, and
/// it says why the keys on the rows do nothing.
fn error_first(app: &App, task_rows: u16) -> bool {
    app.mode == Mode::Normal
        && moving(app).is_none()
        && (app.query_wrong() || app.open_found().is_some_and(|f| f.error.is_some()))
        && !tasks::under_query_fits(task_rows)
}

pub fn render(f: &mut Frame, area: Rect, app: &App, task_rows: u16) {
    // A short pane has no line under the query: what it would say is said here.
    let under = (tasks::has_query(app) && !tasks::under_query_fits(task_rows))
        .then(|| tasks::under_query(app))
        .flatten();
    let (label, prompt) = match app.mode {
        Mode::Normal if let Some((what, busy)) = moving(app) => (
            "NORMAL",
            Some(if busy {
                format!("saving {what} order…")
            } else {
                format!("move {what}: j/k move · Enter save · Esc cancel")
            }),
        ),
        Mode::Normal => ("NORMAL", None),
        // Drawn below, once the width left for them is known.
        Mode::Search | Mode::Find => ("SEARCH", None),
        Mode::Command => ("COMMAND", None),
        Mode::Query => {
            // Enter does nothing on a wrong query.
            let hint = match app.query.error {
                Some(_) => "Esc last good query",
                None => "Enter results  Esc back",
            };
            ("SEARCH", Some(hint.to_string()))
        }
        // Fitted below, once the width left for it is known.
        Mode::Insert if app.new_row.is_some() => ("INSERT", Some(String::new())),
        Mode::Insert if app.list_form.is_some() => (
            "INSERT",
            Some("Tab next action  Ctrl-s save to CalDAV  Esc close".into()),
        ),
        Mode::Insert if let Some(form) = &app.filter_form => (
            "INSERT",
            Some(super::filtercard::question(form).unwrap_or_else(|| PLAIN_HINTS.into())),
        ),
        Mode::Insert if let Some(card) = &app.tag_card => {
            let hint = match app.offer.borrow().is_some() {
                _ if card.discarding => super::tagcard::DISCARD,
                true => COMPLETE_HINTS,
                false => "Tab other row  Enter save  Esc cancel",
            };
            ("INSERT", Some(hint.to_string()))
        }
        // The same precedence as the card's footer: the questions, then the help.
        Mode::Insert if app.form.as_ref().is_some_and(|f| f.due_question.is_some()) => (
            "INSERT",
            Some("Enter only this one  f this and future  Esc back".into()),
        ),
        Mode::Insert if app.form.as_ref().is_some_and(|f| f.discarding) => (
            "INSERT",
            Some("Discard changes?  y discard  n/Esc keep editing".into()),
        ),
        Mode::Insert if app.form.as_ref().is_some_and(|f| f.shown_help().is_some()) => (
            "INSERT",
            Some("?/Esc hide help  Tab next field  Enter save".into()),
        ),
        Mode::Insert => {
            let hint = match &app.form {
                Some(form) if app.offer.borrow().is_some() => match form.spot() {
                    Spot::Add => COMPLETE_ADD_HINTS,
                    _ => COMPLETE_HINTS,
                },
                Some(form) => card_hints(form),
                None => PLAIN_HINTS,
            };
            ("INSERT", Some(hint.to_string()))
        }
    };
    let mut badge = vec![
        Span::styled(format!(" {label} "), theme::badge()),
        Span::raw(" "),
    ];
    // That the next `d` deletes matters more than the mode, where only one of them fits.
    let beside = usize::from(area.width).saturating_sub(" NORMAL  ".len());
    if app.delete_waiting().is_some() && beside < cells("d … delete") {
        badge.clear();
    }
    let badge_w: usize = badge.iter().map(|s| s.content.width()).sum();
    let avail = usize::from(area.width).saturating_sub(badge_w);
    // Where a new task goes, or why the view will not show it: kept whole before the warnings.
    let (prompt, draft_kept) = match draft_prompt(app, prompt.as_deref(), avail) {
        Some((text, keep)) => (Some(text), Some(keep)),
        None => (prompt, None),
    };
    let mut pos = view_name(&app.snapshot, &app.view);
    // The task cursor is not the active one while the sidebar has focus, and a wrong query
    // has none.
    if app.focus != Pane::Sidebar && !app.query_wrong() {
        let rows = app.visible_rows().len();
        let at = if rows == 0 { 0 } else { app.cursor + 1 };
        pos.push_str(&format!("·{at}/{rows}"));
    }

    let mut rest = warnings(app);
    // The `/` or `:` prompt gets the width the badge and warnings leave, with its cursor in
    // view; it goes before the focus label and the position.
    let width = |spans: &[Span]| spans.iter().map(|s| cells(&s.content)).sum::<usize>();
    let prefix = match app.mode {
        Mode::Search | Mode::Find => Some('/'),
        Mode::Command => Some(':'),
        _ => None,
    };
    let mut input: Option<Vec<Span<'static>>> = None;
    // A first `d` comes before any message: the next one deletes.
    let waiting = app.delete_waiting();
    // Warnings give way to the prompt, or to a short pane's query error, when both do not fit:
    // that keeps what it needs, up to half the line after the badge (at least 12 cells on a
    // narrow one), and the warnings are cut to what remains.
    let error_first = app.mode == Mode::Query || error_first(app, task_rows);
    let under_shown = waiting.is_none()
        && (error_first
            || (app.mode == Mode::Normal && moving(app).is_none() && app.message.is_none()));
    // Why the sidebar's prompt opened nothing: behind the text, or it would go unseen.
    let changed = app
        .find_warning()
        .map_or_else(String::new, |w| format!("  {w}"));
    let needs = match prefix {
        Some(_) => Some(2 + app.input.width() + changed.width()),
        None => under
            .as_ref()
            .filter(|_| under_shown)
            .map(|(text, _)| text.width()),
    };
    // A question keeps its answers, a closed repeating task its next date and a task that left the
    // view what `gf` follows, whatever that leaves of the warnings.
    let kept = app
        .message
        .as_deref()
        .filter(|_| app.mode == Mode::Normal && moving(app).is_none() && !error_first)
        .and_then(|m| match app.asking() {
            true => Some(answers(m).width()),
            false => app
                .follow_line()
                .map(kept_follow)
                .or_else(|| Outcome::of(m).map(|o| o.kept(avail))),
        })
        .or(draft_kept);
    // The hint is kept whole in the message's place.
    let kept = waiting.map_or(kept, |what| Some(cells(&delete_hint(what, avail))));
    if let Some(needs) = needs.or(kept) {
        let least = kept.unwrap_or(0).max(avail / 2).max(avail.min(12));
        let reserve = needs.min(least).min(avail);
        if width(&rest) + reserve > avail {
            rest = cut(rest, avail - reserve);
        }
    }
    let prompt = match prefix {
        Some(c) => {
            let left = avail.saturating_sub(width(&rest));
            let mut spans = vec![Span::raw(c.to_string())];
            spans.extend(
                lineedit::window(&app.input, app.input_caret, left.saturating_sub(1))
                    .spans(Style::new()),
            );
            input = Some(spans);
            None
        }
        None => prompt,
    };
    let commanding = app.mode == Mode::Command;
    if let Some(spans) = input {
        rest.extend(spans);
        if commanding {
            rest.extend(command_hint(app, avail.saturating_sub(width(&rest))));
        }
        if !changed.is_empty() {
            let room = avail.saturating_sub(width(&rest));
            rest.push(Span::styled(truncate(&changed, room), theme::warning()));
        }
    } else {
        // Without room for a row `Ctrl-a` does nothing.
        let void = |m: &&String| app.rows_hidden.get() && app.is_closed_offer(m);
        rest.push(match (prompt, app.message.as_ref().filter(|m| !void(m))) {
            _ if let Some(what) = waiting => {
                let room = avail.saturating_sub(width(&rest));
                Span::styled(delete_hint(what, room), theme::warning())
            }
            _ if error_first && let Some((text, style)) = under.clone() => {
                Span::styled(text, style)
            }
            // A refused new row's reason.
            (Some(p), _) if app.new_row.as_ref().is_some_and(|r| r.error.is_some()) => {
                Span::styled(p, theme::warning())
            }
            (Some(p), _) => Span::raw(p),
            (None, Some(m)) => {
                let room = avail.saturating_sub(width(&rest));
                let text = if app.asking() {
                    fit_question(m, room)
                } else if let Some(follow) = app.follow_line() {
                    fit_follow(follow, room)
                } else if let Some(o) = Outcome::of(m) {
                    o.fit(room)
                } else {
                    m.clone()
                };
                Span::styled(text, theme::warning())
            }
            (None, None) if let Some((text, style)) = under => Span::styled(text, style),
            (None, None) if app.focus == Pane::Sidebar => Span::styled(SIDEBAR_HINTS, dim()),
            (None, None) => {
                let room = avail.saturating_sub(width(&rest));
                Span::styled(keys::task_hints(app, room), dim())
            }
        });
    }
    // The focus label is optional: it only goes in when everything else still fits. Beside a
    // command there is none, and no position: the hint has their place, and as it comes and
    // goes the typed text stays where it is.
    let focus = Span::styled(format!("{} · ", app.focus.name()), theme::accent());
    let mut spans = badge;
    if !commanding && width(&spans) + focus.content.width() + width(&rest) <= area.width as usize {
        spans.push(focus);
    }
    spans.extend(rest);
    let left_used = width(&spans);
    f.render_widget(Paragraph::new(Line::from(spans)), area);

    // The position goes on top at the right edge when there is room for it.
    let w = pos.width() as u16;
    if !commanding && area.width > w && left_used + (w as usize) < area.width as usize {
        let r = Rect::new(area.x + area.width - w, area.y, w, area.height.min(1));
        f.render_widget(Paragraph::new(pos).alignment(Alignment::Right), r);
    }
}

/// What a first `d` says in at most `room` cells: that it deletes goes last.
fn delete_hint(what: &str, room: usize) -> String {
    let whole = format!("d … delete {what}");
    let line = [
        format!("{whole} · Esc cancel"),
        format!("{whole} · Esc"),
        whole,
        "d … delete".to_string(),
    ];
    let fits = line.into_iter().find(|l| cells(l) <= room);
    fits.unwrap_or_else(|| cut_text("d … delete", room))
}

/// What the line says of a task not saved yet, in at most `room` cells, and how many of them the
/// warnings must leave. `None` when `prompt` stays as it is: a question, or a card whose task the
/// view will show.
fn draft_prompt(app: &App, prompt: Option<&str>, room: usize) -> Option<(String, usize)> {
    if app.mode != Mode::Insert {
        return None;
    }
    if let Some(row) = &app.new_row {
        let text = match &row.error {
            Some(why) => refused_prompt(&flatten(why), room),
            None => row_prompt(app, &app.draft()?, room),
        };
        let width = cells(&text);
        return Some((text, width));
    }
    let form = app.form.as_ref()?;
    if form.discarding || form.due_question.is_some() || form.shown_help().is_some() {
        return None;
    }
    let why = app.draft()?.hidden?;
    let keep = cells(&why).min(room);
    let text = format!("{why} · {}", prompt.unwrap_or_default());
    Some((cut_text(&text, room), keep))
}

/// Why the new row's save was refused, and the keys when they fit after it.
fn refused_prompt(why: &str, room: usize) -> String {
    let whole = format!("{why} · Enter save  Esc cancel");
    if cells(&whole) <= room {
        whole
    } else {
        cut_text(why, room)
    }
}

/// The new row's line: where the task goes and its due date, then the keys; or, when the view
/// will not show it, the reason and the key to the card. The keys at the end go first, then the
/// name is cut.
fn row_prompt(app: &App, draft: &Draft, room: usize) -> String {
    let t = &draft.task;
    let snap = &app.snapshot;
    let (under, name) = match t.parent.as_deref().and_then(|p| snap.find(p)) {
        Some(p) => ("Under ", flatten(&snap.tasks[p].summary)),
        None => ("", flatten(&list_name(snap, &t.collection))),
    };
    let due = t.due.as_ref().map_or_else(
        || NO_DUE.to_string(),
        |d| format!("Due {}", relative_date(d, app.now)),
    );
    let (facts, keys): (_, &[&str]) = match &draft.hidden {
        Some(why) => (
            format!(" · {due} · {why} · Tab card"),
            &["  Enter save  Esc cancel", "  Enter save", ""],
        ),
        None => (
            format!(" · {due}"),
            &[
                " · Enter save  Tab more  Esc cancel",
                " · Enter save  Tab more",
                " · Enter save",
                "",
            ],
        ),
    };
    let left = room.saturating_sub(cells(under) + cells(&facts));
    let keys = keys.iter().find(|k| cells(&name) + cells(k) <= left);
    // The name keeps a cell, and what does not fit after it is cut at the end.
    let name = cut_text(&name, left.max(1));
    let line = format!("{under}{name}{facts}{}", keys.unwrap_or(&""));
    cut_text(&line, room)
}

/// A question about a task in at most `room` cells, if it can be: the quoted title gives way
/// first, then all but the answers.
fn fit_question(m: &str, room: usize) -> String {
    let m = flatten(m);
    let over = cells(&m).saturating_sub(room);
    if over == 0 {
        return m;
    }
    if let (Some(from), Some(to)) = (m.find('"'), m.rfind('"')) {
        let title = &m[from + 1..to.max(from + 1)];
        if cells(title) > over {
            let short = cut_text(title, cells(title) - over);
            return format!("{}{short}{}", &m[..=from], &m[to..]);
        }
    }
    answers(&m).to_string()
}

/// The cells `s` takes on the line, which is drawn grapheme by grapheme: some of them join into
/// one when `s` is measured whole.
pub(super) fn cells(s: &str) -> usize {
    s.graphemes(true).map(UnicodeWidthStr::width).sum()
}

/// What closing a repeating task says (see `edit::describe`), in parts.
struct Outcome<'a> {
    /// Up to the title, its quote included.
    how: &'a str,
    title: String,
    /// From the closing quote to the end of the next occurrence.
    next: &'a str,
    /// The undo hint and what follows it.
    rest: &'a str,
}

impl<'a> Outcome<'a> {
    /// `None` for any other message.
    fn of(m: &'a str) -> Option<Self> {
        let from = ["Done · \"", "Skipped · \"", "Cancelled · \""]
            .iter()
            .find(|how| m.starts_with(**how))?
            .len();
        // The title may hold anything, so what follows it is looked for from the end.
        let then = m.rfind(" · Next ").max(m.rfind(" · Series ended"))?;
        let to = m[..then].rfind('"').filter(|to| *to >= from)?;
        let undo = then + m[then..].find(UNDO)?;
        Some(Outcome {
            how: &m[..from],
            title: flatten(&m[from..to]),
            next: &m[to..undo],
            rest: &m[undo..],
        })
    }

    /// What can follow the next occurrence, the fullest first: why a queued write waits goes
    /// before the undo hint, and that it waits stays.
    fn rests(&self) -> [String; 3] {
        let short = self.rest.replacen(QUEUED, WAITS, 1);
        let bare = short.replacen(UNDO, "", 1);
        [self.rest.to_string(), short, bare]
    }

    /// The cells it takes with its title cut to `…` and `rest` at the end.
    fn least(&self, rest: &str) -> usize {
        cells(self.how) + cells(&self.title).min(1) + cells(self.next) + cells(rest)
    }

    /// The cells to keep for it on a line of `avail`: without why a write waits, and without
    /// the undo hint when that does not fit either.
    fn kept(&self, avail: usize) -> usize {
        let [_, short, bare] = self.rests();
        let least = self.least(&short);
        if least <= avail {
            least
        } else {
            self.least(&bare)
        }
    }

    /// In `room` cells: the title gives way first, then what follows the next occurrence.
    fn fit(&self, room: usize) -> String {
        let rests = self.rests();
        let fits = rests.iter().find(|r| self.least(r) <= room);
        let rest = fits.unwrap_or(&rests[2]);
        let others = cells(self.how) + cells(self.next) + cells(rest);
        let title = cut_text(&self.title, room.saturating_sub(others).max(1));
        format!("{}{title}{}{rest}", self.how, self.next)
    }
}

/// The cells of a title that stay when a line about following it is cut.
const LEAST_TITLE: usize = 12;

/// The cells that say which task `gf` follows.
fn least_offer(f: &Follow) -> usize {
    if f.is_lost() {
        return cells(&flatten(&f.text())).min(LEAST_TITLE);
    }
    cells(&flatten(&f.title)).min(LEAST_TITLE) + if f.follows { cells(FOLLOW) } else { 0 }
}

/// The cells to keep for `f` beside the warnings: without why its write waits and what moved with
/// it, and with a short title.
fn kept_follow(f: &Follow) -> usize {
    if f.is_lost() {
        return cells(&flatten(&f.text()));
    }
    let notes = if f.notes.is_empty() {
        0
    } else {
        cells(&f.notes) + 3
    };
    let end = if f.waits { WAITS } else { f.undo() };
    least_offer(f) + cells(" · ") + cells(&flatten(&f.what)) + notes + cells(end)
}

/// `f` in at most `room` cells. First why its write waits goes, then what moved with it, the title
/// down to its start, the undo hint, the notes and the end of a name. `gf follow` stays.
fn fit_follow(f: &Follow, room: usize) -> String {
    let text = flatten(&f.text());
    if f.is_lost() || cells(&text) <= room {
        return cut_text(&text, room);
    }
    let title = flatten(&f.title);
    let what = format!(" · {}", flatten(&f.what));
    let notes = match f.notes.as_str() {
        "" => String::new(),
        notes => format!(" · {}", flatten(notes)),
    };
    let follow = if f.follows { FOLLOW } else { "" };
    let whole = |family: &str, end: &str| format!("{title}{what}{family}{notes}{follow}{end}");
    let end = if f.waits { WAITS } else { f.undo() };
    if f.waits && cells(&whole(&f.family, end)) <= room {
        return whole(&f.family, end);
    }
    let least = cells(&title).min(LEAST_TITLE);
    let ends = if f.waits { [end, end] } else { [end, ""] };
    for end in ends {
        let others = cells(&what) + cells(&notes) + cells(follow) + cells(end);
        if least + others <= room {
            return format!(
                "{}{what}{notes}{follow}{end}",
                cut_text(&title, room - others)
            );
        }
    }
    // That it waits goes only where nothing else is left to cut.
    let short = cut_text(&title, least.min(room));
    let mut left = room.saturating_sub(cells(&short) + cells(follow));
    let end = if f.waits && left >= cells(WAITS) {
        WAITS
    } else {
        ""
    };
    left -= cells(end);
    // Without a cell for it there is no `…` either.
    let middle = match left {
        0 => String::new(),
        _ => cut_text(&format!("{what}{notes}"), left),
    };
    let line = format!("{short}{middle}{follow}{end}");
    cut_text(&line, room)
}

/// How the line says that a write waits when there is no room for why.
const WAITS: &str = " · queued";
const UNDO: &str = " · u undo";

/// `text` in at most `room` cells as drawn, ending in `…` when cut.
pub(crate) fn cut_text(text: &str, room: usize) -> String {
    if cells(text) <= room {
        return text.to_string();
    }
    let mut left = room.saturating_sub(1);
    let kept = text.graphemes(true).take_while(|g| {
        let fits = g.width() <= left;
        left = left.saturating_sub(g.width());
        fits
    });
    kept.chain(["…"]).collect()
}

/// What a question about a task says to press.
fn answers(m: &str) -> &str {
    // The title is in quotes and may hold anything.
    let rest = m.rfind('"').map_or(m, |i| &m[i + 1..]);
    let at = rest.rfind(": ").or_else(|| rest.rfind("? "));
    at.map_or(m, |i| &rest[i + 2..])
}

/// What can be typed next on the `:` line, in the `room` behind it. Nothing when the first name
/// has to be cut. What `Tab` would complete goes to the app, for the next key.
fn command_hint(app: &App, room: usize) -> Vec<Span<'static>> {
    const GAP: usize = 2;
    let room = room.saturating_sub(GAP);
    let Some(found) = app.command_hint() else {
        return Vec::new();
    };
    if found.names.first().is_none_or(|n| n.width() > room) {
        return Vec::new();
    }
    let (line, completes) = hint::line(&found.names, " · ", room, found.offer.is_some());
    app.offer.replace(found.offer.filter(|_| completes));
    let mut spans = vec![Span::raw(" ".repeat(GAP))];
    spans.extend(line.spans);
    spans
}

/// `spans` cut to at most `w` cells, the last one that fits partly ending in `…`.
fn cut(spans: Vec<Span<'static>>, w: usize) -> Vec<Span<'static>> {
    let mut out = Vec::new();
    let mut used = 0;
    for s in spans {
        let sw = cells(&s.content);
        if used + sw <= w {
            used += sw;
            out.push(s);
        } else {
            let left = w - used;
            if left > 0 {
                out.push(Span::styled(cut_text(&flatten(&s.content), left), s.style));
            }
            break;
        }
    }
    out
}

/// `! N file(s) unreadable`, or nothing when every file loaded.
fn unreadable(app: &App) -> Option<String> {
    match app.snapshot.errors.len() {
        0 => None,
        1 => Some("! 1 file unreadable".into()),
        n => Some(format!("! {n} files unreadable")),
    }
}

/// How long ago, coarsely: `just now`, `3m ago`, `2h ago`, `4d ago`.
fn ago(secs: i64) -> String {
    match secs {
        ..60 => "just now".into(),
        60..3600 => format!("{}m ago", secs / 60),
        3600..86400 => format!("{}h ago", secs / 3600),
        _ => format!("{}d ago", secs / 86400),
    }
}

/// The sync part of the line, styled; empty without `[sync]`.
fn sync_segment(app: &App) -> Vec<(String, Style)> {
    let Some(cs) = &app.sync else {
        return Vec::new();
    };
    let Some(s) = &cs.sync else {
        return Vec::new();
    };
    let yellow = theme::warning();
    let mut out = Vec::new();
    // While switched off, always first, so local-only edits are not forgotten.
    if !s.auto {
        out.push(("sync off".into(), yellow));
        out.push((" · ".into(), Style::new()));
    }
    let activity = app.sync_activity.label();
    if let Some(label) = &activity {
        out.push((label.clone(), theme::accent()));
    }
    let missing = missing_lists(s).next();
    if activity.is_some() && (missing.is_some() || s.last_error.is_some()) {
        out.push((" · ".into(), Style::new()));
    }
    if let Some((id, _)) = missing {
        out.push((
            format!(
                "list {:?}: Not Found (:forget-list to choose; :errors)",
                list_name(&app.snapshot, id)
            ),
            theme::overdue(),
        ));
    } else if let Some(err) = &s.last_error {
        let retry = s.next_attempt.map(|t| {
            format!(
                "; retry {}",
                t.with_timezone(&app.snapshot.tz()).format("%H:%M")
            )
        });
        let error = if err.starts_with("list discovery failed;") {
            "list discovery failed (:forget-list for other deleted lists; :errors)"
        } else {
            err.as_str()
        };
        out.push((
            format!("sync failed: {error}{}", retry.unwrap_or_default()),
            theme::overdue(),
        ));
    } else if activity.is_none() {
        out.push((
            match s.last_success {
                Some(t) => format!(
                    "synced {}",
                    ago((app.now.with_timezone(&chrono::Utc) - t).num_seconds())
                ),
                None => "not synced yet".into(),
            },
            Style::new(),
        ));
    }
    if cs.unsynced + cs.queued > 0 {
        out.push((
            format!(" · {} pending", cs.unsynced + cs.queued),
            Style::new(),
        ));
    }
    match cs.conflicts.len() {
        0 => {}
        1 => out.push((" · 1 conflict".into(), yellow)),
        n => out.push((format!(" · {n} conflicts"), yellow)),
    }
    for (coll, state) in &s.collections {
        let where_ = match state {
            WireCollState::EmptiedRemote => "on server",
            WireCollState::EmptiedLocal => "here",
            _ => continue,
        };
        let name = list_name(&app.snapshot, coll);
        let lists = app.snapshot.collections.iter();
        let lists = lists.map(|c| (c.id.as_str(), list_name(&app.snapshot, &c.id)));
        let arg = force_name(lists, coll, &name);
        out.push((
            format!(" · \"{name}\" emptied {where_} (:sync! {arg})"),
            yellow,
        ));
    }
    out
}
