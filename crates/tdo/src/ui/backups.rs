//! The `:backups` panel: the backups, the changes since one, and the preview of a restore.
use std::collections::BTreeMap;
use std::time::Instant;

use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::Line;
use ratatui::widgets::{Block, BorderType, Clear, Paragraph, Wrap};
use twydo_core::backup::compare::FieldChange;
use twydo_core::backup::overview::Entry;
use twydo_core::backup::restore::{Item, Preview, Selection, State};
use twydo_core::views::list_name;

use super::{dim, flatten, overlay_rect, pad, theme, truncate};
use crate::app::{App, BackupPanel, ChangeRow, Changes, RestoreCall, RestorePreview, replaces};
use crate::backups::{
    Hints, cautions, count, doubt, groups, kind_word, mark_words, problems, reason, unusable, when,
};

const WIDTH: u16 = 110;
/// How many doubts about a backup the changes list; `tdo backup diff` has all.
const DOUBTS: usize = 3;
const READING: &str = "reading…";

fn height(screen: u16) -> u16 {
    screen.saturating_sub(4).min(40)
}

/// Whether the panel leaves the last line of a screen that high free.
pub(super) fn leaves_status(screen: u16) -> bool {
    height(screen) > 0
}

pub fn render(f: &mut Frame, area: Rect, app: &App, panel: &BackupPanel) {
    let rect = overlay_rect(area, WIDTH, height(area.height));
    f.render_widget(Clear, rect);
    let now = app.now.to_utc();
    let at = |e: &Entry| match e.created {
        Some(t) => when(t, now, app.snapshot.tz()),
        None => e.id.clone(),
    };
    let title = match (&panel.preview, &panel.opened) {
        (Some(_), _) => " Restore ".to_string(),
        (_, Some((e, _))) => format!(" Changes since {} ", at(e)),
        _ => " Backups ".to_string(),
    };
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .title(title);
    let inner = block.inner(rect);
    f.render_widget(block, rect);
    if let Some(step) = &panel.preview {
        return preview(f, inner, app, step);
    }

    let keys = match &panel.opened {
        Some(_) => "j/k move · r restore this · R restore all missing · Esc back",
        None => "j/k move · Enter what changed since · R restore all missing · Esc close",
    };
    let mut marks: Vec<Line> = Vec::new();
    if panel.opened.is_none()
        && let Some(e) = panel.selected()
    {
        marks.extend(mark_words(e).into_iter().map(Line::raw));
    }
    let (_, marks_rows) = wrapped(marks.clone(), inner.width);
    let mut foot = marks;
    let told = status(app, panel).map(|text| Line::styled(text, theme::accent()));
    let telling = told.is_some();
    foot.extend(told);
    // Where both have no room, what happened matters more than the keys.
    let keys = Line::styled(keys, dim());
    let (_, with_keys) = wrapped([foot.clone(), vec![keys.clone()]].concat(), inner.width);
    if !telling || with_keys < inner.height {
        foot.push(keys);
    }
    let mut head: Vec<Line> = Vec::new();
    if panel.opened.is_none()
        && let Some(b) = &app.backup
    {
        let lines = problems(b, now, app.snapshot.tz());
        head.extend(
            lines
                .iter()
                .map(|l| Line::styled(flatten(l), theme::warning())),
        );
    }
    let (head, head_rows) = wrapped(head, inner.width);
    let (foot, foot_rows) = wrapped(foot, inner.width);
    // The rows come first; of the rest, the end of the foot does.
    let foot_h = foot_rows.min(inner.height.saturating_sub(1));
    let head_h = head_rows.min((inner.height - foot_h) / 3);
    let [top, body, bottom] = Layout::vertical([
        Constraint::Length(head_h),
        Constraint::Min(0),
        Constraint::Length(foot_h),
    ])
    .areas(inner);
    let clipped = foot_rows - foot_h;
    let whole = inner.width > 0 && inner.height > 1 && clipped <= marks_rows;
    panel.told.set(telling && whole);
    f.render_widget(head, top);
    f.render_widget(foot.scroll((clipped, 0)), bottom);

    let width = usize::from(body.width);
    let room = usize::from(body.height);
    panel.hidden.set(width == 0 || room == 0);
    let reading = || vec![Line::styled(READING, dim())];
    let lines = match &panel.opened {
        Some((_, Some(c))) => changes(c, width, room),
        Some((_, None)) => reading(),
        None => match &panel.backups {
            None if panel.reading.is_some() => reading(),
            None => Vec::new(),
            Some(l) if l.is_empty() => vec![Line::raw("No backups yet")],
            Some(l) => {
                let rows = l.iter().enumerate();
                let rows = rows
                    .skip((panel.cursor + 1).saturating_sub(room))
                    .take(room);
                rows.map(|(i, e)| backup_row(e, &at(e), i == panel.cursor, width))
                    .collect()
            }
        },
    };
    f.render_widget(Paragraph::new(lines), body);
}

/// `lines` as wrapped at `width`, and how many rows that takes.
fn wrapped(lines: Vec<Line<'_>>, width: u16) -> (Paragraph<'_>, u16) {
    let empty = lines.is_empty();
    let p = Paragraph::new(lines).wrap(Wrap { trim: false });
    let rows = if empty { 0 } else { p.line_count(width) };
    (p, rows.min(usize::from(u16::MAX)) as u16)
}

/// The restore in hand, else what came of the last one or of a key.
fn status(app: &App, panel: &BackupPanel) -> Option<String> {
    let notice = panel.notice.as_deref().map(flatten);
    let running = app.restoring().map(|c| match c {
        RestoreCall::Restore { .. } => "restoring…".to_string(),
        RestoreCall::Undo { .. } => notice.clone().unwrap_or_else(|| "undoing…".into()),
    });
    let mut text = running.or_else(|| {
        let offer = if panel.undo.is_some() {
            " · u takes it back"
        } else {
            ""
        };
        Some(format!("{}{offer}", notice?))
    });
    // Old rows stay while newer ones are read.
    if panel.reading.is_some() && matches!(&panel.opened, Some((_, Some(_)))) {
        text = Some(text.map_or(READING.into(), |t| format!("{t} · {READING}")));
    }
    text
}

fn row_style(selected: bool) -> Style {
    if selected {
        theme::selection()
    } else {
        Style::new()
    }
}

fn backup_row(e: &Entry, at: &str, selected: bool, width: usize) -> Line<'static> {
    let mut marks = Vec::new();
    if e.drop.is_some() {
        marks.push("sudden loss");
    }
    if !e.incomplete.is_empty() {
        marks.push("incomplete");
    }
    if e.error.is_some() {
        marks.push("damaged");
    }
    let marks = marks.join(", ");
    let text = match e.error {
        Some(_) => format!("{at}  {marks}"),
        None => format!(
            "{}  {}  {:>9}  {:>11}  {marks}",
            pad(at, 16),
            pad(reason(e.reason), 14),
            count(e.lists, "list"),
            count(e.tasks as usize, "task")
        ),
    };
    let line = Line::styled(
        pad(&truncate(text.trim_end(), width), width),
        row_style(selected),
    );
    match marks.is_empty() || selected {
        true => line,
        false => line.style(theme::warning()),
    }
}

/// The `room` lines of the changes around the cursor.
fn changes(c: &Changes, width: usize, room: usize) -> Vec<Line<'static>> {
    let mut top: Vec<Line> = Vec::new();
    let doubts = &c.diff.incomplete;
    for d in doubts.iter().take(DOUBTS) {
        top.push(Line::styled(truncate(&doubt(d), width), theme::warning()));
    }
    if doubts.len() > DOUBTS {
        let more = format!(
            "… {} more in doubt; see tdo backup diff",
            doubts.len() - DOUBTS
        );
        top.push(Line::styled(truncate(&more, width), theme::warning()));
    }
    if c.rows.is_empty() {
        top.push(Line::raw("nothing changed since"));
        return top;
    }
    let height = |r: &ChangeRow| match r {
        ChangeRow::List(_) => 1,
        ChangeRow::Task(t) => 1 + c.details[*t].len(),
    };
    // The whole of the selected row when it fits, else its beginning. The first row brings
    // what stands above it into sight.
    let start = top.len() + c.rows[..c.cursor].iter().map(height).sum::<usize>();
    let end = start + height(&c.rows[c.cursor]);
    let start = if c.cursor == 0 && end <= room {
        0
    } else {
        start
    };
    let first = end.saturating_sub(room).min(start);
    let mut at = top.len();
    let mut lines: Vec<Line> = top.into_iter().skip(first).collect();
    for (i, row) in c.rows.iter().enumerate() {
        let from = at;
        at += height(row);
        if at <= first {
            continue;
        }
        if from >= first + room {
            break;
        }
        let style = row_style(i == c.cursor);
        let own = match row {
            ChangeRow::List(l) => {
                let text = pad(&truncate(&l.text, width), width);
                vec![Line::styled(text, style.add_modifier(Modifier::BOLD))]
            }
            ChangeRow::Task(t) => {
                let task = &c.diff.tasks[*t];
                let title = flatten(&task.title);
                let text = format!("  {}  {title}", pad(kind_word(task.kind), 11));
                let mut own = vec![Line::styled(pad(&truncate(&text, width), width), style)];
                own.extend(c.details[*t].iter().map(|d| {
                    let text = format!("                 {d}");
                    Line::styled(truncate(&text, width), dim())
                }));
                own
            }
        };
        lines.extend(own.into_iter().skip(first.saturating_sub(from)));
    }
    lines.truncate(room);
    lines
}

/// The lines of a preview wrapped at a width. It can have more rows than a paragraph can
/// scroll, and laying them out takes too long to do it for every frame.
pub(crate) struct Laid {
    width: u16,
    lines: Vec<Line<'static>>,
    /// The row after each line.
    ends: Vec<usize>,
}

impl Laid {
    fn new(lines: Vec<Line<'static>>, width: u16) -> Laid {
        let lines: Vec<Line> = lines.into_iter().flat_map(chopped).collect();
        let mut end = 0;
        let ends = lines
            .iter()
            .map(|l| {
                end += match l.width() <= usize::from(width) {
                    true => 1,
                    false => usize::from(wrapped(vec![l.clone()], width).1),
                };
                end
            })
            .collect();
        Laid { width, lines, ends }
    }

    fn rows(&self) -> usize {
        self.ends.last().copied().unwrap_or(0)
    }

    fn render(&self, f: &mut Frame, area: Rect, scroll: usize) {
        let first = self.ends.partition_point(|end| *end <= scroll);
        let above = first.checked_sub(1).map_or(0, |i| self.ends[i]);
        let lines = self.lines.iter().skip(first).take(area.height.into());
        let (p, _) = wrapped(lines.cloned().collect(), area.width);
        f.render_widget(p.scroll(((scroll - above) as u16, 0)), area);
    }
}

/// `line` in parts whose rows can be counted at any width.
fn chopped(line: Line<'static>) -> Vec<Line<'static>> {
    const MOST: usize = 10_000;
    if line.width() <= MOST {
        return vec![line];
    }
    let text: Vec<char> = line.spans.iter().flat_map(|s| s.content.chars()).collect();
    let part = |c: &[char]| Line::styled(c.iter().collect::<String>(), line.style);
    text.chunks(MOST).map(part).collect()
}

fn preview(f: &mut Frame, area: Rect, app: &App, step: &RestorePreview) {
    let not_asked = || step.asked.set(None);
    let Some(p) = &step.preview else {
        not_asked();
        let lines = vec![
            Line::styled(READING, dim()),
            Line::styled("Esc back", dim()),
        ];
        f.render_widget(Paragraph::new(lines), area);
        return;
    };
    let at = when(p.created, app.now.to_utc(), app.snapshot.tz());
    let mut laid = step.laid.borrow_mut();
    if laid.as_ref().is_none_or(|l| l.width != area.width) {
        *laid = Some(Laid::new(preview_lines(app, p, step, &at), area.width));
    }
    let Some(body) = laid.as_ref() else { return };
    let n = step.writes();
    // Room for the longest foot, so that it does not move the text when it changes.
    let question = format!("{}? y restore · n/Esc back · j/k scroll", verb(step));
    let (foot, foot_rows) = wrapped(vec![Line::raw(question)], area.width);
    let room = area.height.saturating_sub(foot_rows);
    let max = body.rows().saturating_sub(usize::from(room));
    step.max.set(max);
    let scroll = step.scroll.min(max);
    // Nothing is asked about what cannot be read.
    let readable = room > 0 && area.width > 0;
    if readable && scroll == max {
        step.end_seen.set(true);
    }
    let asks = n > 0 && readable && step.end_seen.get();
    if !asks {
        not_asked();
    } else if step.asked.get().is_none() {
        step.asked.set(Some(Instant::now()));
    }
    let [top, bottom] =
        Layout::vertical([Constraint::Length(room), Constraint::Min(0)]).areas(area);
    body.render(f, top, scroll);
    if asks {
        f.render_widget(foot.style(theme::accent()), bottom);
        return;
    }
    let keys = match n {
        0 => "nothing to restore · Esc back · j/k scroll",
        _ => "j/k scroll · G to the end, then y restores · Esc back",
    };
    let (keys, _) = wrapped(vec![Line::styled(keys, dim())], area.width);
    f.render_widget(keys, bottom);
}

/// `Restore 17 tasks`, `Replace 1 task`, or both.
fn verb(step: &RestorePreview) -> String {
    let new = step.items(|i| !replaces(i)).count();
    let old = step.items(replaces).count();
    match (new, old) {
        (_, 0) => format!("Restore {}", count(new, "task")),
        (0, _) => format!("Replace {}", count(old, "task")),
        _ => format!("Restore {} and replace {old}", count(new, "task")),
    }
}

/// What the lists of a preview are called, by collection id.
struct Lists(BTreeMap<String, String>);

impl Lists {
    /// The names as in the backup, with the id where another list has that name, and with the
    /// name of today where that is another.
    fn new(app: &App, p: &Preview) -> Lists {
        let snap = &app.snapshot;
        let old: BTreeMap<&str, &str> = p.items.iter().map(|i| (id_of(i), &*i.list)).collect();
        let today: BTreeMap<&str, String> = snap
            .collections
            .iter()
            .map(|c| (&*c.id, list_name(snap, &c.id)))
            .collect();
        let label = |(id, name): (&&str, &&str)| {
            let other = |i: &&str, n: &str| i != id && n == *name;
            let shared =
                old.iter().any(|(i, n)| other(i, n)) || today.iter().any(|(i, n)| other(i, n));
            let mut text = flatten(name).to_string();
            if shared {
                text.push_str(&format!(" ({id})"));
            }
            if let Some(now) = today.get(id).filter(|now| now != name) {
                text.push_str(&format!(", now {}", flatten(now)));
            }
            (id.to_string(), text)
        };
        Lists(old.iter().map(label).collect())
    }

    fn of(&self, i: &Item) -> &str {
        self.0.get(id_of(i)).map_or("", String::as_str)
    }
}

fn id_of(i: &Item) -> &str {
    i.path.split_once('/').map_or("", |(c, _)| c)
}

/// The summary: what is written, into which lists, and from when.
fn summary(step: &RestorePreview, lists: &Lists, at: &str) -> String {
    let mut counts: BTreeMap<(&str, &str), usize> = BTreeMap::new();
    for i in step.items(|_| true) {
        *counts.entry((lists.of(i), id_of(i))).or_default() += 1;
    }
    let into = counts.iter().map(|((name, _), n)| format!("{n} in {name}"));
    let into: Vec<String> = into.collect();
    let with = match step.items(replaces).count() {
        0 => "from",
        _ => "with the version of",
    };
    format!("{} {with} {at}: {}", verb(step), into.join(", "))
}

fn hints(p: &Preview, sel: &Selection) -> Hints {
    if !sel.tasks.is_empty() {
        let again = "changed after you chose it; go back and choose it again";
        return Hints {
            changed: again.into(),
            moved_on: again.into(),
            damaged: again.into(),
            maybe_moved: String::new(),
            still_here: String::new(),
        };
    }
    let what = match &sel.list {
        Some(l) => format!("--list {l}"),
        None => "--all".into(),
    };
    let all = |option: &str| {
        format!(
            "go back and use r on a task for its old version; for all: tdo backup restore {} {what} {option}",
            p.backup
        )
    };
    Hints {
        changed: all("--changed"),
        moved_on: all("--changed --rewind"),
        damaged: all("--replace-damaged"),
        maybe_moved: "go back and use r on one to restore it anyway".into(),
        still_here: String::new(),
    }
}

fn preview_lines(app: &App, p: &Preview, step: &RestorePreview, at: &str) -> Vec<Line<'static>> {
    let lists = Lists::new(app, p);
    let mut alike: BTreeMap<(&str, &str), usize> = BTreeMap::new();
    for i in &p.items {
        *alike.entry((id_of(i), &i.title)).or_default() += 1;
    }
    let mut out: Vec<Line> = Vec::new();
    if step.writes() > 0 {
        let bold = Style::new().add_modifier(Modifier::BOLD);
        out.push(Line::styled(summary(step, &lists, at), bold));
        out.extend(cautions(p).into_iter().map(Line::raw));
    } else {
        out.push(Line::raw(format!("Nothing to restore from {at}")));
    }
    out.push(Line::raw(""));
    for (what, words, items) in groups(&p.items, &step.selection, &hints(p, &step.selection)) {
        out.push(Line::raw(format!("{what}: {words}")));
        // What is as it was needs no names.
        for i in items.iter().filter(|i| i.state != State::Same) {
            let alike = step.namesake || alike[&(id_of(i), &*i.title)] > 1;
            out.extend(item(i, lists.of(i), alike));
        }
    }
    let left_out = unusable(p).into_iter();
    out.extend(left_out.map(|l| Line::styled(l, theme::warning())));
    out
}

/// A task; one of several alike in its list also by its file.
fn item(i: &Item, list: &str, alike: bool) -> Vec<Line<'static>> {
    let file = match alike {
        true => format!(" ({})", flatten(&i.path)),
        false => String::new(),
    };
    let why = i.why.as_deref().map(|w| format!(": {}", flatten(w)));
    let mut out = vec![Line::raw(format!(
        "  {} · {list}{file}{}",
        flatten(&i.title),
        why.unwrap_or_default()
    ))];
    for f in &i.fields {
        out.extend(replaced(f));
    }
    if replaces(i) && i.restore && i.fields.is_empty() {
        let text = format!("      the file {} is replaced", flatten(&i.path));
        out.push(Line::styled(text, theme::warning()));
    }
    out
}

/// A difference in full: what goes, then what comes back.
fn replaced(f: &FieldChange) -> Vec<Line<'static>> {
    let name = flatten(&f.name);
    if f.before.is_none() && f.after.is_none() {
        return vec![Line::raw(format!("      {name}: not the same in the file"))];
    }
    let (b, a) = (
        f.before.as_deref().unwrap_or(""),
        f.after.as_deref().unwrap_or(""),
    );
    if !b.contains('\n') && !a.contains('\n') {
        let shown = |s: &Option<String>| s.as_deref().map_or("none".into(), flatten);
        return vec![Line::raw(format!(
            "      {name}: {} -> {}",
            shown(&f.before),
            shown(&f.after)
        ))];
    }
    let (old, new): (Vec<&str>, Vec<&str>) = (b.lines().collect(), a.lines().collect());
    let same = |(x, y): &(&&str, &&str)| x == y;
    let head = old.iter().zip(&new).take_while(same).count();
    let tail = old[head..].iter().rev().zip(new[head..].iter().rev());
    let tail = tail.take_while(same).count();
    let mut out = vec![Line::raw(format!("      {name}:"))];
    let part = |lines: &[&str], sign: &str, style: Style| -> Vec<Line<'static>> {
        let lines = lines[head..lines.len() - tail].iter();
        lines
            .map(|l| Line::styled(format!("        {sign} {}", flatten(l)), style))
            .collect()
    };
    out.extend(part(&old, "-", theme::warning()));
    out.extend(part(&new, "+", Style::new()));
    if out.len() == 1 {
        out.push(Line::raw("        only the line breaks differ"));
    }
    out
}
