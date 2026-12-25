//! The `:conflicts` overlay: each unresolved conflict with its kind in words.

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Clear, Paragraph};
use twydo_core::conflicts::{FieldDiff, TagDiff};
use twydo_core::model::Per;
use twydo_core::model::tags::shown;
use twydo_daemon::protocol::admin::{ConflictView, WireConflictKind, WireConflictState};
use unicode_width::UnicodeWidthStr;

use super::{dim, flatten, list_name, overlay_rect, truncate};
use crate::app::App;

/// The task's title, or its file name when the task is gone from the vdir (deleted here).
fn title(app: &App, c: &ConflictView) -> String {
    app.snapshot
        .tasks
        .iter()
        .find(|t| t.uid == c.uid)
        .map(|t| t.summary.clone())
        .or_else(|| c.title.clone())
        .unwrap_or_else(|| c.path.rsplit('/').next().unwrap_or(&c.path).to_string())
}

/// The kind in words, for people.
pub fn kind_words(kind: WireConflictKind) -> &'static str {
    match kind {
        WireConflictKind::BothChanged => "changed here and on another device",
        WireConflictKind::LocalDeleteRemoteEdit => "deleted here, edited on another device",
        WireConflictKind::RemoteDeleteLocalEdit => "edited here, deleted on another device",
        WireConflictKind::Journal => "an interrupted change here meets another device's version",
        WireConflictKind::Unknown => "in conflict with another device",
    }
}

/// How a side without the field reads.
pub(crate) const NOT_THERE: &str = "not there";

/// A field without a usable `X-NAME` still needs something to be called by.
pub(crate) fn field_name(f: &FieldDiff) -> &str {
    shown_name(&f.name)
}

/// [`field_name`] of a name alone.
pub(crate) fn shown_name(name: &str) -> &str {
    if name.is_empty() { "(no name)" } else { name }
}

/// What follows a value when the two sides differ in kind.
pub(crate) fn kind_suffix(per: Option<Per>) -> String {
    per.map_or_else(String::new, |per| format!(" ({})", per.words()))
}

/// `only local #a` and `only remote #b`, without the side that has none of its own.
fn tag_sides(diff: &TagDiff) -> Vec<String> {
    [("local", &diff.local), ("remote", &diff.remote)]
        .into_iter()
        .filter(|(_, tags)| !tags.is_empty())
        .map(|(side, tags)| {
            let tags: Vec<String> = tags.iter().map(|t| shown(t)).collect();
            format!("only {side} {}", tags.join(" "))
        })
        .collect()
}

/// `Tags: only local #a · only remote #b`.
pub(crate) fn tag_line(diff: &TagDiff) -> String {
    format!("Tags: {}", tag_sides(diff).join(" · "))
}

/// The tag line, or each side on a row of its own when one line has no room for both.
fn tag_rows(diff: &TagDiff, width: usize) -> Vec<String> {
    let line = format!("    {}", tag_line(diff));
    let sides = tag_sides(diff);
    if line.width() <= width || sides.len() < 2 {
        return vec![truncate(&line, width)];
    }
    let rows = ["    Tags: ", "          "].into_iter().zip(sides);
    rows.map(|(start, side)| truncate(&format!("{start}{side}"), width))
        .collect()
}

/// `s` in `width` cells, cut so that where it differs from `other` stays in sight.
fn cut(s: &str, other: &str, width: usize) -> String {
    let (s, other) = (flatten(s), flatten(other));
    if s.width() <= width {
        return s;
    }
    if s == other {
        return truncate(&s, width);
    }
    let same = s
        .chars()
        .zip(other.chars())
        .take_while(|(a, b)| a == b)
        .count();
    let at = s.char_indices().nth(same).map_or(s.len(), |(i, _)| i);
    let end = at + s[at..].chars().next().map_or(0, char::len_utf8);
    if s[..end].width() < width {
        return truncate(&s, width);
    }
    // From the start of the differing word, or with a little before the difference when
    // that word is too long.
    let word = s[..at].rfind(' ').map_or(0, |i| i + 1);
    let start = if s[word..end].width() + 2 <= width {
        word
    } else {
        s[..end]
            .char_indices()
            .map(|(i, _)| i)
            .find(|&i| s[i..end].width() <= width / 2)
            .unwrap_or(at)
    };
    format!("…{}", truncate(&s[start..], width.saturating_sub(1)))
}

/// The cells a cut value needs to still show where it differs, and a shortened name to
/// still be told from others.
const LEAST: usize = 8;

/// `    Name: local … · remote …`, or the name and then each side on a line of its own when
/// one line has no room for both values.
fn field_rows(f: &FieldDiff, width: usize) -> Vec<String> {
    let sides = [
        ("local ", &f.local, &f.remote, kind_suffix(f.local_per)),
        ("remote ", &f.remote, &f.local, kind_suffix(f.remote_per)),
    ];
    // A side in `room` cells: the label and the kind stay whole, only the value is cut.
    let side = |i: usize, room: usize| {
        let (label, this, other, suffix) = &sides[i];
        let room = room.saturating_sub(label.width() + suffix.width());
        let value = match (this, other) {
            (Some(this), Some(other)) => cut(this, other, room),
            _ => truncate(this.as_deref().unwrap_or(NOT_THERE), room),
        };
        format!("{label}{value}{suffix}")
    };
    let least = sides.iter().map(|(label, this, _, suffix)| {
        let value = flatten(this.as_deref().unwrap_or(NOT_THERE));
        label.width() + value.width().min(LEAST) + suffix.width()
    });
    let least = least.max().unwrap_or_default();
    let name = field_name(f);
    // What two such sides leave of the line for the name.
    let name_room = width.saturating_sub("    : ".width() + " · ".width() + 2 * least);
    if name.width().min(LEAST) <= name_room {
        let prefix = format!("    {}: ", truncate(name, name_room.min(width / 3)));
        let half = width.saturating_sub(prefix.width() + " · ".width()) / 2;
        let line = format!("{prefix}{} · {}", side(0, half), side(1, half));
        return vec![truncate(&line, width)];
    }
    let own = |i| {
        truncate(
            &format!("      {}", side(i, width.saturating_sub(6))),
            width,
        )
    };
    let name = truncate(name, width.saturating_sub("    :".width()));
    vec![format!("    {name}:"), own(0), own(1)]
}

/// The differing tags and fields of the selected conflict, in at most `room` lines.
fn difference_lines(c: &ConflictView, width: usize, room: usize) -> Vec<Line<'static>> {
    let tags = c.tags.iter().map(|t| tag_rows(t, width));
    let items: Vec<Vec<String>> = tags
        .chain(c.fields.iter().map(|f| field_rows(f, width)))
        .collect();
    let count = items.len();
    // A line is kept for the count of those left out, when any are.
    let room = if items.iter().map(Vec::len).sum::<usize>() > room {
        room.saturating_sub(1)
    } else {
        room
    };
    let mut lines: Vec<Line> = Vec::new();
    let mut listed = 0;
    for rows in items {
        if lines.len() + rows.len() > room {
            break;
        }
        lines.extend(rows.into_iter().map(Line::raw));
        listed += 1;
    }
    if listed < count {
        let more = format!("    + {} more: tdo conflicts show {}", count - listed, c.id);
        lines.push(Line::styled(truncate(&more, width), dim()));
    }
    lines
}

/// What differs in a conflict that is not selected, if tags or fields do.
fn difference_summary(c: &ConflictView) -> Option<String> {
    let tags = c.tags.is_some();
    Some(match (tags, c.fields.len()) {
        (false, 0) => return None,
        (false, 1) => "1 field differs".to_string(),
        (false, n) => format!("{n} fields differ"),
        (true, 0) => "tags differ".to_string(),
        (true, 1) => "tags and 1 field differ".to_string(),
        (true, n) => format!("tags and {n} fields differ"),
    })
}

pub fn render(f: &mut Frame, area: Rect, app: &App) {
    let conflicts = app.conflicts();
    let w = overlay_rect(area, 100, 0).width.saturating_sub(2) as usize;
    // Borders, the blank line and the key hints.
    let room = area.height.saturating_sub(4) as usize;
    // The lines of the selected conflict.
    let mut selected = 0..0;
    let mut lines: Vec<Line> = Vec::new();
    if conflicts.is_empty() {
        lines.push(Line::styled("No unresolved conflicts", dim()));
    }
    for (i, c) in conflicts.iter().enumerate() {
        let sel = if i == app.conflict_cursor {
            Style::new().add_modifier(Modifier::REVERSED)
        } else {
            Style::new()
        };
        let head = format!(
            "{} · {}{}",
            list_name(&app.snapshot, &c.collection),
            title(app, c),
            c.format_label()
        );
        let start = lines.len();
        lines.push(Line::from(Span::styled(truncate(&head, w), sel)));
        let mut spans = vec![Span::styled(
            format!("  {}", truncate(kind_words(c.kind), w.saturating_sub(2))),
            Style::new().fg(Color::Yellow),
        )];
        if c.state == WireConflictState::Chosen {
            spans.push(Span::styled("  waiting for sync", dim()));
        }
        lines.push(Line::from(spans));
        if i == app.conflict_cursor {
            // The head and the kind take two of the lines.
            lines.extend(difference_lines(c, w, room.saturating_sub(2)));
            selected = start..lines.len();
        } else if let Some(summary) = difference_summary(c) {
            lines.push(Line::styled(format!("  {summary}"), dim()));
        }
    }
    let height = u16::try_from(lines.len() + 4).unwrap_or(u16::MAX);
    let rect = overlay_rect(area, 100, height);
    // Scroll so that the selected conflict is in sight; the key hints stay put. On a short
    // pane its head line comes before the blank line and the hints.
    let inner = rect.height.saturating_sub(2) as usize;
    let visible = inner.saturating_sub(2).max(inner.min(1));
    let skip = selected.end.saturating_sub(visible).min(selected.start);
    let drawn = rect.width > 2 && selected.start < skip + visible;
    app.conflict_hidden.set(!selected.is_empty() && !drawn);
    let mut lines: Vec<Line> = lines.into_iter().skip(skip).take(visible).collect();
    if lines.len() + 2 <= inner {
        lines.push(Line::raw(""));
    }
    lines.push(Line::styled(
        "j/k move  l keep local  r keep remote  c keep current  Esc close",
        dim(),
    ));
    f.render_widget(Clear, rect);
    f.render_widget(
        Paragraph::new(lines).block(
            Block::bordered()
                .border_type(BorderType::Rounded)
                .title(" Conflicts "),
        ),
        rect,
    );
}
