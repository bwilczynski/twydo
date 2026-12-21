//! A backend wrapper that keeps the cells after a wide emoji where ratatui put them.
//!
//! Ratatui's buffer diff emits the trailing (covered) cells of a VS16 emoji such as `⛷️` when
//! their content changed, right after the emoji itself, to clear what an earlier frame left in
//! those columns. The crossterm backend moves the cursor only when a cell does not directly follow
//! the previous one, assuming every printed cell advances the cursor by one column. After a
//! two-column emoji the cursor has already advanced by two, so the trailing cell, and every cell
//! after it in that run, lands one column to the right of where ratatui believes it is. Later
//! frames diff against ratatui's model, so the shifted characters are never cleared and stay on
//! screen. Positioning the trailing cell explicitly after the emoji does not help: printing into
//! the right half of a wide character makes the terminal erase the character.
//!
//! [`WideSafe`] reorders instead. A covered cell that is a blank placeholder is drawn
//! *before* the wide cell that covers it: a terminal that draws the emoji two columns wide paints
//! over it, and one that draws the emoji one column wide keeps the column cleared. Every cell is
//! then out of sequence with its neighbour, so the inner backend positions each one. A covered
//! cell with other content, or a space whose style shows (a later widget drawn over half of the
//! emoji), is drawn after the wide cell, in a draw of its own so that the inner backend positions
//! it.

use std::io;

use ratatui::backend::{Backend, ClearType, WindowSize};
use ratatui::buffer::{Cell, CellWidth};
use ratatui::layout::{Position, Size};
use ratatui::style::{Color, Modifier};

/// Modifiers that show on a blank cell (the set ratatui's own diff uses).
const VISIBLE_ON_BLANK: Modifier = Modifier::REVERSED
    .union(Modifier::UNDERLINED)
    .union(Modifier::SLOW_BLINK)
    .union(Modifier::RAPID_BLINK)
    .union(Modifier::CROSSED_OUT);

/// Wraps a backend so that no cell is shifted by, or printed into, a wide cell drawn before it.
#[derive(Debug)]
pub struct WideSafe<B>(pub B);

/// Where the last wide cell was queued, and the columns it covers.
struct Covering<'a> {
    wide: &'a Cell,
    y: u16,
    end: u16,
    batch: usize,
    index: usize,
}

impl<B: Backend<Error = io::Error>> Backend for WideSafe<B> {
    type Error = io::Error;

    fn draw<'a, I>(&mut self, content: I) -> io::Result<()>
    where
        I: Iterator<Item = (u16, u16, &'a Cell)>,
    {
        // Each batch is one draw of the inner backend, which positions the first cell of a batch
        // and any cell that does not directly follow the one before it.
        let mut batches: Vec<Vec<(u16, u16, &Cell)>> = vec![Vec::new()];
        let mut covering: Option<Covering> = None;
        for (x, y, cell) in content {
            if let Some(c) = covering.as_mut().filter(|c| y == c.y && x < c.end) {
                if is_placeholder(cell, c.wide) {
                    batches[c.batch].insert(c.index, (x, y, cell));
                    c.index += 1;
                    continue;
                }
                batches.push(Vec::new());
            }
            let batch = batches.len() - 1;
            let width = cell.cell_width();
            if width > 1 {
                covering = Some(Covering {
                    wide: cell,
                    y,
                    end: x.saturating_add(width),
                    batch,
                    index: batches[batch].len(),
                });
            } else if covering.as_ref().is_some_and(|c| y != c.y || x >= c.end) {
                covering = None;
            }
            batches[batch].push((x, y, cell));
        }
        for batch in batches {
            if !batch.is_empty() {
                self.0.draw(batch.into_iter())?;
            }
        }
        Ok(())
    }

    fn append_lines(&mut self, n: u16) -> io::Result<()> {
        self.0.append_lines(n)
    }

    fn hide_cursor(&mut self) -> io::Result<()> {
        self.0.hide_cursor()
    }

    fn show_cursor(&mut self) -> io::Result<()> {
        self.0.show_cursor()
    }

    fn get_cursor_position(&mut self) -> io::Result<Position> {
        self.0.get_cursor_position()
    }

    fn set_cursor_position<P: Into<Position>>(&mut self, position: P) -> io::Result<()> {
        self.0.set_cursor_position(position)
    }

    fn clear(&mut self) -> io::Result<()> {
        self.0.clear()
    }

    fn clear_region(&mut self, clear_type: ClearType) -> io::Result<()> {
        self.0.clear_region(clear_type)
    }

    fn size(&self) -> io::Result<Size> {
        self.0.size()
    }

    fn window_size(&mut self) -> io::Result<WindowSize> {
        self.0.window_size()
    }

    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}

/// Whether `cell`, covered by `wide`, is only the blank left behind a wide character: a space
/// whose background and blank-visible modifiers add nothing to a reset cell or to `wide` itself.
/// The wide character covers it on screen, so it can be drawn before it. Its foreground does not
/// show, and the wide cell's own style often differs from it (a styled title span), so neither
/// counts.
fn is_placeholder(cell: &Cell, wide: &Cell) -> bool {
    cell.symbol() == " "
        && (cell.bg == Color::Reset || cell.bg == wide.bg)
        && wide
            .modifier
            .contains(cell.modifier.intersection(VISIBLE_ON_BLANK))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::backend::CrosstermBackend;
    use ratatui::buffer::{Buffer, CellDiffOption};
    use ratatui::layout::Rect;
    use ratatui::style::{Color, Style};
    use std::cell::RefCell;
    use std::rc::Rc;
    use unicode_segmentation::UnicodeSegmentation;
    use unicode_width::UnicodeWidthStr;

    const SKIER: &str = "\u{26f7}\u{fe0f}";
    const WIDTH: u16 = 8;
    /// The column a wide character covers on the model screen.
    const COVERED: &str = "\0";

    /// A writer whose bytes the test can still read after the backend owns it.
    #[derive(Clone, Default)]
    struct Shared(Rc<RefCell<Vec<u8>>>);

    impl io::Write for Shared {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.0.borrow_mut().extend_from_slice(buf);
            Ok(buf.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    /// A terminal screen: follows cursor moves, the background colour and printed graphemes,
    /// erases a whole wide character when any of its columns is written, and wraps a print past
    /// the right edge to the next row. `vs16` is how many columns it gives an emoji
    /// presentation sequence.
    struct Screen {
        rows: Vec<Vec<(String, String)>>,
        x: usize,
        y: usize,
        bg: String,
        vs16: usize,
    }

    impl Screen {
        fn new(height: usize, vs16: usize) -> Self {
            let blank = (" ".to_string(), String::new());
            Screen {
                rows: vec![vec![blank; WIDTH as usize]; height],
                x: 0,
                y: 0,
                bg: String::new(),
                vs16,
            }
        }

        fn feed(&mut self, bytes: &str) {
            let mut rest = bytes;
            while !rest.is_empty() {
                if let Some(csi) = rest.strip_prefix("\x1b[") {
                    let end = csi.find(|c: char| c.is_ascii_alphabetic()).unwrap();
                    match &csi[end..=end] {
                        "H" => {
                            let (row, col) = csi[..end].split_once(';').unwrap();
                            self.y = row.parse::<usize>().unwrap() - 1;
                            self.x = col.parse::<usize>().unwrap() - 1;
                        }
                        "m" => self.sgr(&csi[..end]),
                        _ => {}
                    }
                    rest = &csi[end + 1..];
                } else {
                    let end = rest.find('\x1b').unwrap_or(rest.len());
                    for g in rest[..end].graphemes(true) {
                        self.print(g);
                    }
                    rest = &rest[end..];
                }
            }
        }

        /// Follows the background colour; other attributes are not modelled.
        fn sgr(&mut self, params: &str) {
            let params: Vec<&str> = params.split(';').collect();
            let mut i = 0;
            while i < params.len() {
                match params[i] {
                    "" | "0" | "49" => self.bg.clear(),
                    "38" | "48" | "58" => {
                        let n = if params.get(i + 1) == Some(&"5") {
                            2
                        } else {
                            4
                        };
                        if params[i] == "48" {
                            self.bg = params[i..=i + n].join(";");
                        }
                        i += n;
                    }
                    p => {
                        if matches!(p.parse::<u16>(), Ok(40..=47 | 100..=107)) {
                            self.bg = p.to_string();
                        }
                    }
                }
                i += 1;
            }
        }

        /// Blank column `x` of the current row, and the whole wide character it is part of.
        fn erase(&mut self, x: usize) {
            let row = &mut self.rows[self.y];
            let mut lead = x;
            while lead > 0 && row[lead].0 == COVERED {
                lead -= 1;
            }
            row[lead].0 = " ".into();
            let mut i = lead + 1;
            while i < row.len() && row[i].0 == COVERED {
                row[i].0 = " ".into();
                i += 1;
            }
            row[x].0 = " ".into();
        }

        fn print(&mut self, g: &str) {
            let w = if g.contains('\u{fe0f}') {
                self.vs16
            } else {
                g.width()
            };
            if self.x + w > WIDTH as usize {
                if self.y + 1 == self.rows.len() {
                    // A real terminal would scroll; dropping the print is as wrong for a test.
                    return;
                }
                self.x = 0;
                self.y += 1;
            }
            for i in 0..w {
                self.erase(self.x + i);
            }
            let bg = self.bg.clone();
            let row = &mut self.rows[self.y];
            row[self.x] = (g.into(), bg.clone());
            for i in 1..w {
                row[self.x + i] = (COVERED.into(), bg.clone());
            }
            self.x += w;
        }

        fn text(&self) -> Vec<String> {
            self.rows
                .iter()
                .map(|r| r.iter().map(|(s, _)| s.as_str()).collect::<String>())
                .map(|r| r.replace(COVERED, ""))
                .collect()
        }

        fn bg(&self, x: usize, y: usize) -> &str {
            &self.rows[y][x].1
        }
    }

    fn rows(lines: &[&str]) -> Buffer {
        let mut buf = Buffer::empty(Rect::new(0, 0, WIDTH, lines.len() as u16));
        for (y, line) in lines.iter().enumerate() {
            buf.set_string(0, y as u16, line, Style::new());
        }
        buf
    }

    /// The screen after each frame, drawn as ratatui draws it, through `WideSafe` or not.
    fn show(frames: &[Buffer], vs16: usize, wide_safe: bool) -> Vec<Vec<String>> {
        let mut shown = Vec::new();
        draw_frames(frames, vs16, wide_safe, |screen| shown.push(screen.text()));
        shown
    }

    /// Draws each frame onto a model screen and hands the screen to `each` after it.
    fn draw_frames(frames: &[Buffer], vs16: usize, wide_safe: bool, mut each: impl FnMut(&Screen)) {
        let height = frames[0].area.height;
        let mut prev = Buffer::empty(Rect::new(0, 0, WIDTH, height));
        let mut screen = Screen::new(height as usize, vs16);
        for next in frames {
            let out = Shared::default();
            let diff = prev.diff(next).into_iter();
            if wide_safe {
                WideSafe(CrosstermBackend::new(out.clone()))
                    .draw(diff)
                    .unwrap();
            } else {
                CrosstermBackend::new(out.clone()).draw(diff).unwrap();
            }
            screen.feed(&String::from_utf8(out.0.borrow().clone()).unwrap());
            each(&screen);
            prev = next.clone();
        }
    }

    #[test]
    fn a_vs16_emoji_over_text_leaves_nothing_behind() {
        let frames = [
            rows(&["abcdefgh"]),
            rows(&[&format!("{SKIER} xyz")]),
            rows(&[""]),
        ];
        let shown = show(&frames, 2, true);
        assert_eq!(shown[1], [format!("{SKIER} xyz  ")]);
        assert_eq!(shown[2], ["        "]);
    }

    #[test]
    fn a_terminal_that_draws_vs16_one_column_wide_still_clears_the_covered_column() {
        let frames = [
            rows(&["abcdefgh"]),
            rows(&[&format!("{SKIER} xyz")]),
            rows(&[""]),
        ];
        let shown = show(&frames, 1, true);
        // The emoji takes one column; the one ratatui reserves for it is blank, not a stale `b`.
        assert_eq!(shown[1], [format!("{SKIER}  xyz  ")]);
        assert_eq!(shown[2], ["        "]);
    }

    /// Documents the bug the wrapper exists for: if this starts failing, ratatui's own backend
    /// draws VS16 rows in place and the wrapper can go.
    #[test]
    fn the_plain_crossterm_backend_shifts_the_row_after_a_vs16_emoji() {
        let frames = [
            rows(&["abcdefgh"]),
            rows(&[&format!("{SKIER} xyz")]),
            rows(&[""]),
        ];
        let shown = show(&frames, 2, false);
        assert_ne!(shown[2], ["        "]);
    }

    #[test]
    fn adjacent_emoji_and_an_emoji_in_the_last_column_stay_in_place() {
        let frames = [
            rows(&["abcdefgh", "abcdefgh"]),
            rows(&[&format!("{SKIER}{SKIER}ab"), &format!("xyza{SKIER}{SKIER}")]),
            rows(&["", ""]),
        ];
        let shown = show(&frames, 2, true);
        assert_eq!(
            shown[1],
            [format!("{SKIER}{SKIER}ab  "), format!("xyza{SKIER}{SKIER}")]
        );
        assert_eq!(shown[2], ["        ", "        "]);
    }

    #[test]
    fn a_cell_drawn_over_half_an_emoji_is_drawn_where_ratatui_put_it() {
        let mut next = rows(&[&format!("{SKIER}abcde")]);
        next.set_string(1, 0, "X", Style::new().fg(Color::Green));
        let shown = show(&[rows(&["abcdefgh"]), next], 2, true);
        // Printing into the emoji's right half erases it; nothing after it moves.
        assert_eq!(shown[1], [" Xabcde "]);
    }

    #[test]
    fn wide_whitespace_over_half_an_emoji_is_drawn_not_dropped() {
        let mut next = rows(&[""]);
        next.set_string(0, 0, SKIER, Style::new());
        next.set_string(1, 0, "\u{3000}", Style::new().bg(Color::Blue));
        next.set_string(3, 0, "def", Style::new());
        let shown = show(&[rows(&["abcdefgh"]), next], 2, true);
        assert_eq!(shown[1], [" \u{3000}def  "]);
    }

    #[test]
    fn a_styled_space_over_half_an_emoji_is_drawn_with_its_background() {
        let mut next = rows(&[""]);
        next.set_string(0, 0, SKIER, Style::new());
        next.set_string(1, 0, " ", Style::new().bg(Color::Blue));
        next.set_string(2, 0, "cdef", Style::new());
        let mut last = None;
        draw_frames(&[rows(&["abcdefgh"]), next], 2, true, |s| {
            last = Some((s.text(), s.bg(1, 0).to_string()));
        });
        let (text, bg) = last.unwrap();
        assert_eq!(text, ["  cdef  "]);
        assert_ne!(bg, "", "the space lost its background");
    }

    #[test]
    fn an_emoji_in_a_styled_row_or_span_is_not_erased() {
        let mut row = rows(&[&format!("{SKIER} xyz")]);
        row.set_style(row.area, Style::new().bg(Color::Blue));
        let mut span = rows(&[""]);
        span.set_string(0, 0, format!("{SKIER} xyz"), Style::new().fg(Color::Red));
        for next in [row, span] {
            let shown = show(&[rows(&["abcdefgh"]), next], 2, true);
            assert_eq!(shown[1], [format!("{SKIER} xyz  ")]);
        }
    }

    #[test]
    fn an_emoji_in_the_last_columns_does_not_push_the_next_row() {
        let frames = [
            rows(&["abcdefgh", "abcdefgh"]),
            rows(&[&format!("abcdef{SKIER}"), "xbcdefgh"]),
        ];
        for vs16 in [1, 2] {
            let shown = show(&frames, vs16, true);
            let first = if vs16 == 2 {
                format!("abcdef{SKIER}")
            } else {
                format!("abcdef{SKIER} ")
            };
            assert_eq!(shown[1], [first, "xbcdefgh".to_string()]);
        }
    }

    #[test]
    fn every_blank_a_forced_width_cell_covers_is_drawn_before_it() {
        let mut wide = Cell::new(SKIER);
        wide.diff_option = CellDiffOption::ForcedWidth(std::num::NonZeroU16::new(3).unwrap());
        let (blank, x) = (Cell::new(" "), Cell::new("x"));
        let out = Shared::default();
        let cells = [(0, 0, &wide), (1, 0, &blank), (2, 0, &blank), (3, 0, &x)];
        WideSafe(CrosstermBackend::new(out.clone()))
            .draw(cells.into_iter())
            .unwrap();
        let out = String::from_utf8(out.0.borrow().clone()).unwrap();
        let mut moves = Vec::new();
        let mut rest = out.as_str();
        while let Some(i) = rest.find("\x1b[") {
            rest = &rest[i + 2..];
            let end = rest.find(|c: char| c.is_ascii_alphabetic()).unwrap();
            let text: String = rest[end + 1..]
                .chars()
                .take_while(|c| *c != '\x1b')
                .collect();
            if &rest[end..=end] == "H" {
                moves.push((rest[..end].to_string(), text));
            } else if let Some(last) = moves.last_mut() {
                last.1.push_str(&text);
            }
        }
        let expected = [("1;2", "  "), ("1;1", SKIER), ("1;4", "x")];
        let expected: Vec<(String, String)> = expected
            .iter()
            .map(|(m, t)| (m.to_string(), t.to_string()))
            .collect();
        assert_eq!(moves, expected);
    }

    #[test]
    fn narrow_cells_still_draw_in_one_run() {
        let out = Shared::default();
        let (prev, next) = (rows(&["abcdef"]), rows(&["xyzdef"]));
        WideSafe(CrosstermBackend::new(out.clone()))
            .draw(prev.diff(&next).into_iter())
            .unwrap();
        let out = String::from_utf8(out.0.borrow().clone()).unwrap();
        assert_eq!(out.matches('H').count(), 1, "one cursor move: {out:?}");
    }
}
