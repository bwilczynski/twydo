//! The one-line editor shared by every TUI text field: the edit card, the new row, the list
//! form, `/` search, `:` command and the picker's filter. Each owner keeps its own `String`
//! and a [`Caret`] beside it; [`edit`] applies a key with the readline keys a shell prompt uses,
//! [`insert`] puts a paste in at the cursor and [`window`] draws the field with its `▏`.

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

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

fn cells(c: char) -> usize {
    c.width().unwrap_or(0)
}

/// The part of `text` to draw in `width` cells, with `▏` at the cursor and control chars as
/// spaces. The end stays in view while the cursor is near it; otherwise the window starts at
/// most a third of its width before the cursor. Empty at width 0.
pub fn window(text: &str, caret: Caret, width: usize) -> String {
    match width {
        0 => return String::new(),
        1 => return "▏".into(),
        _ => {}
    }
    let i = caret.index(text);
    let mut shown: Vec<char> = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    shown.insert(i, '▏');
    let total: usize = shown.iter().map(|c| cells(*c)).sum();
    if total <= width {
        return fit(shown, i, width);
    }
    // The longest suffix that fits.
    let mut start = shown.len();
    let mut used = 0;
    while start > 0 && used + cells(shown[start - 1]) <= width {
        start -= 1;
        used += cells(shown[start]);
    }
    if start > i {
        // The cursor is off the left of that suffix: lead with at most a third before it.
        start = i;
        let mut lead = 0;
        while start > 0 && lead + cells(shown[start - 1]) <= width / 3 {
            start -= 1;
            lead += cells(shown[start]);
        }
    }
    let mut out: Vec<char> = Vec::new();
    let mut used = 0;
    for &c in &shown[start..] {
        if used + cells(c) > width {
            break;
        }
        used += cells(c);
        out.push(c);
    }
    fit(out, i - start, width)
}

/// `shown`, whose cursor glyph is at index `at` (the text may hold the same glyph too), cut
/// until it fits `width` cells as the terminal draws it: a sequence such as an emoji with a
/// variation selector is wider than the sum of its chars. Chars go from the end farther from
/// the cursor, and a mark left without its base char goes with them; the cursor stays.
fn fit(mut shown: Vec<char>, mut at: usize, width: usize) -> String {
    let text = |s: &[char]| s.iter().collect::<String>();
    while shown.len() > 1 && text(&shown).width() > width {
        if shown.len() - 1 - at >= at {
            shown.pop();
        } else {
            shown.remove(0);
            at -= 1;
            while at > 0 && cells(shown[0]) == 0 {
                shown.remove(0);
                at -= 1;
            }
        }
    }
    text(&shown)
}
