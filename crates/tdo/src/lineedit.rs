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

/// The index a word to the left of `i` starts at: whitespace, then non-whitespace.
fn word_left(chars: &[char], mut i: usize) -> usize {
    while i > 0 && chars[i - 1].is_whitespace() {
        i -= 1;
    }
    while i > 0 && !chars[i - 1].is_whitespace() {
        i -= 1;
    }
    i
}

/// The index just after the next word right of `i`: whitespace, then non-whitespace.
fn word_right(chars: &[char], mut i: usize) -> usize {
    while i < chars.len() && chars[i].is_whitespace() {
        i += 1;
    }
    while i < chars.len() && !chars[i].is_whitespace() {
        i += 1;
    }
    i
}

/// Remove chars `from..to` and leave the cursor at `from`.
fn delete(text: &mut String, caret: &mut Caret, from: usize, to: usize) -> Edit {
    if from >= to {
        *caret = Caret::at(caret.index(text), text);
        return Edit::Moved;
    }
    let (a, b) = (byte(text, from), byte(text, to));
    text.replace_range(a..b, "");
    *caret = Caret::at(from, text);
    Edit::Changed
}

/// Apply one key: motion, deletion or typing (see `docs/tui.md`, "Editing text"). `Esc`,
/// `Enter`, `Tab`, `Up`, `Down` and unbound modified keys are [`Edit::Ignored`].
pub fn edit(text: &mut String, caret: &mut Caret, k: KeyEvent) -> Edit {
    let chars: Vec<char> = text.chars().collect();
    let len = chars.len();
    let i = caret.index(text);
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
        (KeyCode::Left, false, false) | (KeyCode::Char('b'), true, false) => i.saturating_sub(1),
        (KeyCode::Right, false, false) | (KeyCode::Char('f'), true, false) => (i + 1).min(len),
        (KeyCode::Left, _, _) | (KeyCode::Char('b'), false, true) => word_left(&chars, i),
        (KeyCode::Right, _, _) | (KeyCode::Char('f'), false, true) => word_right(&chars, i),
        (KeyCode::Home, _, _) | (KeyCode::Char('a'), true, false) => 0,
        (KeyCode::End, _, _) | (KeyCode::Char('e'), true, false) => len,
        (KeyCode::Backspace, _, _) => return delete(text, caret, i.saturating_sub(1), i),
        (KeyCode::Delete, _, _) | (KeyCode::Char('d'), true, false) => {
            return delete(text, caret, i, (i + 1).min(len));
        }
        (KeyCode::Char('w'), true, false) => return delete(text, caret, word_left(&chars, i), i),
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

/// Insert `s` at the cursor and leave the cursor after it.
pub fn insert(text: &mut String, caret: &mut Caret, s: &str) {
    let i = caret.index(text);
    text.insert_str(byte(text, i), s);
    *caret = Caret::at(i + s.chars().count(), text);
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
    let flat: String = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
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
