//! The one-line editor shared by every TUI text field: the edit card, the new row, the list
//! form, `/` search, `:` command and the picker's filter. Each owner keeps its own `String`
//! and a [`Caret`] beside it; [`edit`] applies a key with the readline keys a shell prompt uses,
//! [`insert`] puts a paste in at the cursor and [`window`] draws the field with a block
//! cursor.

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::style::{Modifier, Style};
use ratatui::text::Span;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

/// Where the cursor stands: a char index, or the end of the text (which follows the text as it
/// grows, so typing at the end needs no bookkeeping).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Caret {
    #[default]
    End,
    At(usize),
}

impl Caret {
    /// The char index in `text`, clamped to its length; `End` is the length.
    pub fn index(self, text: &str) -> usize {
        let len = text.chars().count();
        match self {
            Caret::End => len,
            Caret::At(i) => i.min(len),
        }
    }

    /// The byte offset of the cursor in `text`.
    pub fn byte(self, text: &str) -> usize {
        byte(text, self.index(text))
    }

    /// `At(i)`, or `End` when `i` is the end of `text`.
    fn at(i: usize, text: &str) -> Caret {
        if i >= text.chars().count() {
            Caret::End
        } else {
            Caret::At(i)
        }
    }
}

/// What a key did to the field.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Edit {
    /// Not an editing key: the caller handles it (or drops it).
    Ignored,
    /// The cursor moved, or a deletion found nothing to delete: the text is unchanged.
    Moved,
    /// The text changed.
    Changed,
}

/// The byte offset of char index `i` in `text`.
fn byte(text: &str, i: usize) -> usize {
    text.char_indices().nth(i).map_or(text.len(), |(b, _)| b)
}

/// `text` as drawn: control chars as spaces, char for char.
fn flatten(text: &str) -> String {
    text.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

/// The char indices where graphemes start in `text` as drawn, then its length: every place
/// the cursor can stand, in order.
fn bounds(text: &str) -> Vec<usize> {
    let mut out = Vec::new();
    let mut i = 0;
    for g in flatten(text).graphemes(true) {
        out.push(i);
        i += g.chars().count();
    }
    out.push(i);
    out
}

/// The start of the grapheme char `i` is in: where the cursor is drawn.
fn snap(bounds: &[usize], i: usize) -> usize {
    bounds.iter().rev().find(|b| **b <= i).copied().unwrap_or(0)
}

/// The boundary before `i` (or 0), and the one after it (or the end).
fn prev(bounds: &[usize], i: usize) -> usize {
    bounds.iter().rev().find(|b| **b < i).copied().unwrap_or(0)
}

fn next(bounds: &[usize], i: usize) -> usize {
    let end = bounds.last().copied().unwrap_or(0);
    bounds.iter().find(|b| **b > i).copied().unwrap_or(end)
}

/// Whether the grapheme starting at char `i` is whitespace (by its first char).
fn blank(chars: &[char], i: usize) -> bool {
    chars[i].is_whitespace()
}

/// The boundary a word to the left of `i` starts at: whitespace, then non-whitespace.
fn word_left(chars: &[char], bounds: &[usize], mut i: usize) -> usize {
    while i > 0 && blank(chars, prev(bounds, i)) {
        i = prev(bounds, i);
    }
    while i > 0 && !blank(chars, prev(bounds, i)) {
        i = prev(bounds, i);
    }
    i
}

/// The boundary just after the next word right of `i`: whitespace, then non-whitespace.
fn word_right(chars: &[char], bounds: &[usize], mut i: usize) -> usize {
    while i < chars.len() && blank(chars, i) {
        i = next(bounds, i);
    }
    while i < chars.len() && !blank(chars, i) {
        i = next(bounds, i);
    }
    i
}

/// The caret at the first boundary at or after char `i` of `text`: an edit can join the
/// graphemes on either side of it, and the caret then goes after the joined one.
fn settle(text: &str, i: usize) -> Caret {
    let end = bounds(text).into_iter().find(|b| *b >= i);
    Caret::at(end.unwrap_or(usize::MAX), text)
}

/// Remove chars `from..to` and leave the cursor at `from`. With nothing to remove, the caret
/// goes to `from` too: where the cursor is drawn.
fn delete(text: &mut String, caret: &mut Caret, from: usize, to: usize) -> Edit {
    if from >= to {
        *caret = Caret::at(from, text);
        return Edit::Moved;
    }
    let (a, b) = (byte(text, from), byte(text, to));
    text.replace_range(a..b, "");
    *caret = settle(text, from);
    Edit::Changed
}

/// Apply one key: motion, deletion or typing (see `docs/tui.md`, "Editing text"). `Esc`,
/// `Enter`, `Tab`, `Up`, `Down` and unbound modified keys are [`Edit::Ignored`].
pub fn edit(text: &mut String, caret: &mut Caret, k: KeyEvent) -> Edit {
    let chars: Vec<char> = text.chars().collect();
    let len = chars.len();
    let bounds = bounds(text);
    // A caret inside a grapheme acts from its start, where the cursor is drawn.
    let i = snap(&bounds, caret.index(text));
    // Shift only matters for the letter it types; any other combination than plain, Ctrl
    // alone or Alt alone is not a binding.
    let mods = k.modifiers - KeyModifiers::SHIFT;
    let (ctrl, alt) = match mods {
        m if m.is_empty() => (false, false),
        KeyModifiers::CONTROL => (true, false),
        KeyModifiers::ALT => (false, true),
        _ => return Edit::Ignored,
    };
    let to = match (k.code, ctrl, alt) {
        (KeyCode::Left, false, false) | (KeyCode::Char('b'), true, false) => prev(&bounds, i),
        (KeyCode::Right, false, false) | (KeyCode::Char('f'), true, false) => next(&bounds, i),
        (KeyCode::Left, _, _) | (KeyCode::Char('b'), false, true) => word_left(&chars, &bounds, i),
        (KeyCode::Right, _, _) | (KeyCode::Char('f'), false, true) => {
            word_right(&chars, &bounds, i)
        }
        (KeyCode::Home, _, _) | (KeyCode::Char('a'), true, false) => 0,
        (KeyCode::End, _, _) | (KeyCode::Char('e'), true, false) => len,
        (KeyCode::Backspace, _, _) => return delete(text, caret, prev(&bounds, i), i),
        (KeyCode::Delete, _, _) | (KeyCode::Char('d'), true, false) => {
            return delete(text, caret, i, next(&bounds, i));
        }
        (KeyCode::Char('w'), true, false) => {
            return delete(text, caret, word_left(&chars, &bounds, i), i);
        }
        (KeyCode::Char('u'), true, false) => return delete(text, caret, 0, i),
        (KeyCode::Char('k'), true, false) => return delete(text, caret, i, len),
        (KeyCode::Char(c), false, false) => {
            insert(text, caret, c.encode_utf8(&mut [0; 4]));
            return Edit::Changed;
        }
        _ => return Edit::Ignored,
    };
    *caret = Caret::at(to, text);
    Edit::Moved
}

/// Insert `s` at the cursor (inside a grapheme, at its start) and leave the cursor after it.
pub fn insert(text: &mut String, caret: &mut Caret, s: &str) {
    let i = snap(&bounds(text), caret.index(text));
    text.insert_str(byte(text, i), s);
    *caret = settle(text, i + s.chars().count());
}

/// Put `with` in place of the bytes `at` and leave the cursor after it.
pub fn replace(text: &mut String, caret: &mut Caret, at: std::ops::Range<usize>, with: &str) {
    let end = text[..at.start].chars().count() + with.chars().count();
    text.replace_range(at, with);
    *caret = settle(text, end);
}

/// The cells a grapheme takes as the terminal draws it.
fn cells(g: &str) -> usize {
    g.width()
}

/// A field drawn in its width: the text before the cursor, the cell the cursor stands on (the
/// grapheme it is in, or a blank cell past the end) and the text after it. The parts split at
/// grapheme boundaries, so each draws as it would in one piece.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Window {
    pub before: String,
    pub cursor: String,
    pub after: String,
}

impl Window {
    /// The cells it takes as drawn.
    pub fn width(&self) -> usize {
        [&self.before, &self.cursor, &self.after]
            .iter()
            .flat_map(|s| s.graphemes(true))
            .map(cells)
            .sum()
    }

    /// Spans in `style`, the cursor's cell reversed on top of it: a block cursor that covers a
    /// grapheme instead of pushing the text aside.
    pub fn spans(self, style: Style) -> Vec<Span<'static>> {
        let mut out = Vec::with_capacity(3);
        if !self.before.is_empty() {
            out.push(Span::styled(self.before, style));
        }
        if !self.cursor.is_empty() {
            out.push(Span::styled(
                self.cursor,
                style.add_modifier(Modifier::REVERSED),
            ));
        }
        if !self.after.is_empty() {
            out.push(Span::styled(self.after, style));
        }
        out
    }
}

/// The part of `text` to draw in `width` cells, with the cursor on the grapheme holding the
/// char it stands before (on a blank cell at the end, or when that grapheme draws no cell) and
/// control chars as spaces. The end stays in view while the cursor is near it; otherwise the
/// window starts at most a third of its width before the cursor. Empty at width 0.
pub fn window(text: &str, caret: Caret, width: usize) -> Window {
    if width == 0 {
        return Window::default();
    }
    let i = caret.index(text);
    let flat = flatten(text);
    let mut shown: Vec<&str> = flat.graphemes(true).collect();
    // The grapheme the cursor is in: the one holding char `i`, or a blank one past the end.
    let mut chars = 0;
    let at = shown
        .iter()
        .position(|g| {
            chars += g.chars().count();
            chars > i
        })
        .unwrap_or(shown.len());
    if at == shown.len() {
        shown.push(" ");
    }
    // A grapheme that draws nothing (a lone mark) would hide the cursor: show a blank.
    if cells(shown[at]) == 0 {
        shown[at] = " ";
    }
    // Too wide a grapheme under a narrow field: the cursor alone, as a blank.
    if cells(shown[at]) > width {
        return Window {
            cursor: " ".into(),
            ..Window::default()
        };
    }
    let total: usize = shown.iter().map(|g| cells(g)).sum();
    let mut start = 0;
    if total > width {
        // The longest suffix that fits.
        start = shown.len();
        let mut used = 0;
        while start > 0 && used + cells(shown[start - 1]) <= width {
            start -= 1;
            used += cells(shown[start]);
        }
        if start > at {
            // The cursor is off the left of that suffix: lead with at most a third before it.
            start = at;
            let mut lead = 0;
            while start > 0 && lead + cells(shown[start - 1]) <= width / 3 {
                start -= 1;
                lead += cells(shown[start]);
            }
        }
    }
    let mut end = start;
    let mut used = 0;
    while end < shown.len() && used + cells(shown[end]) <= width {
        used += cells(shown[end]);
        end += 1;
    }
    Window {
        before: shown[start..at].concat(),
        cursor: shown[at].to_string(),
        after: shown[at + 1..end].concat(),
    }
}
