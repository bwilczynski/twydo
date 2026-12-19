//! The one-line editor shared by every TUI text field.

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use tdo::lineedit::{Caret, Edit, edit, insert, window};

fn key(c: char) -> KeyEvent {
    KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE)
}

fn ctrl(c: char) -> KeyEvent {
    KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL)
}

fn alt(c: char) -> KeyEvent {
    KeyEvent::new(KeyCode::Char(c), KeyModifiers::ALT)
}

fn code(c: KeyCode) -> KeyEvent {
    KeyEvent::new(c, KeyModifiers::NONE)
}

fn with(c: KeyCode, m: KeyModifiers) -> KeyEvent {
    KeyEvent::new(c, m)
}

/// `keys` applied to `text` with the cursor at `caret`.
fn run(text: &str, caret: Caret, keys: &[KeyEvent]) -> (String, Caret) {
    let mut t = text.to_string();
    let mut c = caret;
    for k in keys {
        edit(&mut t, &mut c, *k);
    }
    (t, c)
}

#[test]
fn typing_inserts_at_caret() {
    assert_eq!(
        run("helo", Caret::At(3), &[key('l')]),
        ("hello".into(), Caret::At(4))
    );
}

#[test]
fn typing_at_end_stays_end() {
    assert_eq!(
        run("ab", Caret::End, &[key('c')]),
        ("abc".into(), Caret::End)
    );
}

#[test]
fn left_right_and_ctrl_b_f() {
    let left = code(KeyCode::Left);
    let right = code(KeyCode::Right);
    assert_eq!(run("abc", Caret::End, &[left]).1, Caret::At(2));
    assert_eq!(run("abc", Caret::End, &[left, ctrl('b')]).1, Caret::At(1));
    assert_eq!(
        run("abc", Caret::End, &[left, ctrl('b'), right]).1,
        Caret::At(2)
    );
    assert_eq!(
        run("abc", Caret::End, &[left, ctrl('b'), right, ctrl('f')]).1,
        Caret::End
    );
    let mut t = "abc".to_string();
    let mut c = Caret::End;
    assert_eq!(edit(&mut t, &mut c, right), Edit::Moved);
    assert_eq!((t.as_str(), c), ("abc", Caret::End));
}

#[test]
fn home_end_ctrl_a_e() {
    assert_eq!(
        run("abc", Caret::End, &[code(KeyCode::Home)]).1,
        Caret::At(0)
    );
    assert_eq!(
        run("abc", Caret::At(1), &[code(KeyCode::End)]).1,
        Caret::End
    );
    assert_eq!(run("abc", Caret::End, &[ctrl('a')]).1, Caret::At(0));
    assert_eq!(run("abc", Caret::At(0), &[ctrl('e')]).1, Caret::End);
}

#[test]
fn word_motions() {
    let s = "fix the  typo";
    let cl = with(KeyCode::Left, KeyModifiers::CONTROL);
    let al = with(KeyCode::Left, KeyModifiers::ALT);
    let cr = with(KeyCode::Right, KeyModifiers::CONTROL);
    let ar = with(KeyCode::Right, KeyModifiers::ALT);
    assert_eq!(run(s, Caret::End, &[alt('b')]).1, Caret::At(9));
    assert_eq!(run(s, Caret::End, &[alt('b'), cl]).1, Caret::At(4));
    assert_eq!(run(s, Caret::End, &[alt('b'), cl, al]).1, Caret::At(0));
    assert_eq!(run(s, Caret::At(0), &[alt('f')]).1, Caret::At(3));
    assert_eq!(run(s, Caret::At(0), &[alt('f'), cr]).1, Caret::At(7));
    assert_eq!(run(s, Caret::At(0), &[alt('f'), cr, ar]).1, Caret::End);
}

#[test]
fn backspace_and_delete() {
    assert_eq!(
        run("abc", Caret::At(1), &[code(KeyCode::Backspace)]),
        ("bc".into(), Caret::At(0))
    );
    assert_eq!(
        run("abc", Caret::At(1), &[code(KeyCode::Delete)]),
        ("ac".into(), Caret::At(1))
    );
    let mut t = "abc".to_string();
    let mut c = Caret::End;
    assert_eq!(edit(&mut t, &mut c, ctrl('d')), Edit::Moved);
    assert_eq!(t, "abc");
}

#[test]
fn ctrl_w_works_like_a_shell() {
    let w = ctrl('w');
    assert_eq!(
        run("Call the plumber", Caret::End, &[w]),
        ("Call the ".into(), Caret::End)
    );
    assert_eq!(
        run("Zażółć gęśl", Caret::End, &[w]),
        ("Zażółć ".into(), Caret::End)
    );
    assert_eq!(
        run("Zażółć gęśl", Caret::End, &[w, w]),
        ("".into(), Caret::End)
    );
    assert_eq!(run("abc  ", Caret::End, &[w]), ("".into(), Caret::End));
    assert_eq!(
        run("fix teh typo", Caret::At(7), &[w]),
        ("fix  typo".into(), Caret::At(4))
    );
    assert_eq!(run("   ", Caret::End, &[w]), ("".into(), Caret::End));
}

#[test]
fn ctrl_u_and_ctrl_k() {
    assert_eq!(
        run("fix teh typo", Caret::At(4), &[ctrl('u')]),
        ("teh typo".into(), Caret::At(0))
    );
    assert_eq!(
        run("fix teh typo", Caret::At(4), &[ctrl('k')]),
        ("fix ".into(), Caret::End)
    );
    assert_eq!(
        run("fix teh typo", Caret::End, &[ctrl('u')]),
        ("".into(), Caret::End)
    );
}

#[test]
fn alt_letter_is_not_typed() {
    let mut t = "ab".to_string();
    let mut c = Caret::End;
    assert_eq!(edit(&mut t, &mut c, alt('x')), Edit::Ignored);
    assert_eq!(t, "ab");
    let shifted = with(KeyCode::Char('X'), KeyModifiers::SHIFT);
    assert_eq!(edit(&mut t, &mut c, shifted), Edit::Changed);
    assert_eq!(t, "abX");
}

#[test]
fn form_keys_are_ignored() {
    for k in [
        KeyCode::Esc,
        KeyCode::Enter,
        KeyCode::Tab,
        KeyCode::BackTab,
        KeyCode::Up,
        KeyCode::Down,
    ] {
        let mut t = "abc".to_string();
        let mut c = Caret::At(1);
        assert_eq!(edit(&mut t, &mut c, code(k)), Edit::Ignored, "{k:?}");
        assert_eq!((t.as_str(), c), ("abc", Caret::At(1)), "{k:?}");
    }
}

#[test]
fn edits_multibyte_text() {
    assert_eq!(
        run("zażółć", Caret::At(3), &[code(KeyCode::Backspace)]),
        ("zaółć".into(), Caret::At(2))
    );
    assert_eq!(
        run(
            "zażółć",
            Caret::At(3),
            &[
                code(KeyCode::Backspace),
                code(KeyCode::Right),
                code(KeyCode::Delete)
            ]
        ),
        ("zaóć".into(), Caret::At(3))
    );
}

#[test]
fn stale_caret_clamps_to_end() {
    assert_eq!(Caret::At(5).index(""), 0);
    assert_eq!(run("", Caret::At(5), &[key('a')]), ("a".into(), Caret::End));
}

#[test]
fn insert_pastes_at_caret() {
    let mut t = "ab".to_string();
    let mut c = Caret::At(1);
    insert(&mut t, &mut c, "XY");
    assert_eq!((t.as_str(), c), ("aXYb", Caret::At(3)));
}

/// The window as text, the cursor's cell in brackets.
fn shown(text: &str, caret: Caret, width: usize) -> String {
    let w = window(text, caret, width);
    format!("{}[{}]{}", w.before, w.cursor, w.after)
}

#[test]
fn window_puts_the_cursor_on_a_char_without_adding_a_cell() {
    assert_eq!(shown("abcdef", Caret::At(2), 20), "ab[c]def");
    assert_eq!(window("abcdef", Caret::At(2), 20).width(), 6);
}

#[test]
fn window_cursor_at_the_end_is_a_blank_cell() {
    assert_eq!(shown("abc", Caret::End, 20), "abc[ ]");
    assert_eq!(shown("", Caret::End, 20), "[ ]");
}

#[test]
fn window_keeps_tail_near_end() {
    assert_eq!(shown("abcdefghij", Caret::End, 5), "ghij[ ]");
    assert_eq!(shown("abcdefghij", Caret::At(9), 5), "fghi[j]");
}

#[test]
fn window_follows_cursor_far_from_end() {
    assert_eq!(shown("abcdefghij", Caret::At(1), 6), "a[b]cdef");
    assert_eq!(shown("abcdefghij", Caret::At(3), 6), "bc[d]efg");
}

#[test]
fn window_tiny_widths() {
    assert_eq!(window("abc", Caret::At(1), 0), Default::default());
    assert_eq!(shown("abc", Caret::At(1), 1), "[b]");
    assert_eq!(shown("abc", Caret::End, 1), "[ ]");
}

#[test]
fn window_counts_wide_chars() {
    assert_eq!(shown("日本語テキスト", Caret::End, 6), "スト[ ]");
    assert_eq!(shown("日本語テキスト", Caret::At(0), 6), "[日]本語");
    assert!(window("日本語テキスト", Caret::At(3), 6).width() <= 6);
}

#[test]
fn window_flattens_control_chars() {
    assert_eq!(shown("a\tb", Caret::End, 10), "a b[ ]");
    assert_eq!(shown("a\tb", Caret::At(1), 10), "a[ ]b");
}

#[test]
fn window_fits_emoji_sequences() {
    // Each draws as one symbol wider than the sum of its chars' widths.
    for s in ["❤\u{fe0f}", "1\u{fe0f}\u{20e3}", "👩\u{200d}💻"] {
        let w = window(s, Caret::End, 3);
        assert_eq!(shown(s, Caret::End, 3), format!("{s}[ ]"));
        assert_eq!(w.width(), 3, "{s:?} -> {w:?}");
        let w = window(&format!("ab{s}cd"), Caret::At(1), 4);
        assert!(w.width() <= 4, "{s:?} -> {w:?}");
        assert_eq!(w.cursor, "b", "{s:?} -> {w:?}");
    }
}

#[test]
fn window_cursor_covers_the_whole_grapheme() {
    // On the base char, on its mark, and on any char inside an emoji sequence alike.
    assert_eq!(shown("e\u{301}x", Caret::At(0), 5), "[e\u{301}]x");
    assert_eq!(shown("e\u{301}x", Caret::At(1), 5), "[e\u{301}]x");
    let dev = "👩\u{200d}💻";
    for i in 0..3 {
        assert_eq!(
            shown(&format!("{dev}❤\u{fe0f}"), Caret::At(i), 5),
            format!("[{dev}]❤\u{fe0f}")
        );
    }
    // A split never leaves the parts wider than the field.
    assert!(window(&format!("{dev}❤\u{fe0f}"), Caret::At(0), 5).width() <= 5);
}

#[test]
fn window_cursor_on_a_mark_alone_is_a_blank_cell() {
    assert_eq!(shown("\u{301}x", Caret::At(0), 5), "[ ]x");
}

#[test]
fn window_width_one_is_only_the_cursor() {
    assert_eq!(shown("e\u{301}x", Caret::At(2), 1), "[x]");
    assert_eq!(shown("e\u{301}x", Caret::At(0), 1), "[e\u{301}]");
    assert_eq!(shown("e\u{301}", Caret::End, 1), "[ ]");
    assert_eq!(shown("日本", Caret::At(0), 1), "[ ]");
}

#[test]
fn no_op_delete_normalises_a_stale_caret() {
    let mut t = "a".to_string();
    let mut c = Caret::At(5);
    assert_eq!(edit(&mut t, &mut c, code(KeyCode::Delete)), Edit::Moved);
    assert_eq!(c, Caret::End);
}

#[test]
fn unbound_modifier_combinations_are_ignored() {
    for k in [
        with(KeyCode::Char('x'), KeyModifiers::SUPER),
        with(
            KeyCode::Char('x'),
            KeyModifiers::CONTROL | KeyModifiers::ALT,
        ),
        with(KeyCode::Left, KeyModifiers::CONTROL | KeyModifiers::ALT),
        with(
            KeyCode::Char('w'),
            KeyModifiers::CONTROL | KeyModifiers::SUPER,
        ),
    ] {
        let mut t = "ab".to_string();
        let mut c = Caret::End;
        assert_eq!(edit(&mut t, &mut c, k), Edit::Ignored, "{k:?}");
        assert_eq!((t.as_str(), c), ("ab", Caret::End), "{k:?}");
    }
}

// A grapheme is what the terminal draws as one symbol: `e` + a combining acute, a ZWJ emoji.
const E_ACUTE: &str = "e\u{301}";
const DEV: &str = "👩\u{200d}💻";

#[test]
fn left_and_right_move_over_a_whole_grapheme() {
    let text = format!("a{E_ACUTE}{DEV}b");
    // a | é (2 chars) | 👩‍💻 (3 chars) | b
    let right = |c| run(&text, c, &[code(KeyCode::Right)]).1;
    assert_eq!(right(Caret::At(0)), Caret::At(1));
    assert_eq!(right(Caret::At(1)), Caret::At(3));
    assert_eq!(right(Caret::At(3)), Caret::At(6));
    assert_eq!(right(Caret::At(6)), Caret::End);
    let left = |c| run(&text, c, &[code(KeyCode::Left)]).1;
    assert_eq!(left(Caret::End), Caret::At(6));
    assert_eq!(left(Caret::At(6)), Caret::At(3));
    assert_eq!(left(Caret::At(3)), Caret::At(1));
    assert_eq!(run(&text, Caret::At(3), &[ctrl('b')]).1, Caret::At(1));
    assert_eq!(run(&text, Caret::At(3), &[ctrl('f')]).1, Caret::At(6));
}

#[test]
fn a_caret_inside_a_grapheme_acts_from_its_start() {
    // The cursor is drawn on the grapheme's start, so keys act from there.
    let text = format!("a{DEV}b");
    assert_eq!(
        run(&text, Caret::At(2), &[code(KeyCode::Left)]).1,
        Caret::At(0)
    );
    assert_eq!(
        run(&text, Caret::At(2), &[code(KeyCode::Right)]).1,
        Caret::At(4)
    );
    assert_eq!(
        run(&text, Caret::At(2), &[ctrl('u')]),
        (format!("{DEV}b"), Caret::At(0))
    );
    assert_eq!(
        run(&text, Caret::At(2), &[ctrl('k')]),
        ("a".into(), Caret::End)
    );
}

#[test]
fn typing_or_pasting_into_a_grapheme_leaves_the_caret_after_it() {
    // A base char before a lone mark joins it: the caret goes after the joined `é`.
    let (t, c) = run("\u{301}x", Caret::At(0), &[key('e')]);
    assert_eq!((t.as_str(), c), ("e\u{301}x", Caret::At(2)));
    let (t, c) = run("\u{301}x", Caret::At(0), &[key('e'), key('z')]);
    assert_eq!((t.as_str(), c), ("e\u{301}zx", Caret::At(3)));
    // A pasted ZWJ joins the emoji around it into one: the caret goes after it, and
    // Backspace then deletes it whole.
    let mut t = "👩💻".to_string();
    let mut c = Caret::At(1);
    insert(&mut t, &mut c, "\u{200d}");
    assert_eq!((t.as_str(), c), (DEV, Caret::End));
    edit(&mut t, &mut c, code(KeyCode::Backspace));
    assert_eq!((t.as_str(), c), ("", Caret::End));
}

#[test]
fn deleting_between_graphemes_that_join_leaves_the_caret_after_them() {
    // Two regional indicators with a char between them become one flag once it goes.
    let text = "🇦x🇧";
    assert_eq!(
        run(text, Caret::At(1), &[code(KeyCode::Delete)]),
        ("🇦🇧".into(), Caret::End)
    );
    assert_eq!(
        run(text, Caret::At(2), &[code(KeyCode::Backspace)]),
        ("🇦🇧".into(), Caret::End)
    );
}

#[test]
fn a_no_op_delete_moves_an_inner_caret_to_its_grapheme_start() {
    for k in [code(KeyCode::Backspace), ctrl('u')] {
        let mut t = format!("{E_ACUTE}x");
        let mut c = Caret::At(1);
        assert_eq!(edit(&mut t, &mut c, k), Edit::Moved, "{k:?}");
        assert_eq!(c, Caret::At(0), "{k:?}");
    }
}

#[test]
fn control_chars_segment_as_the_spaces_they_are_drawn_as() {
    // Drawn as `a`, a space with an acute, `b`: one step and one Delete cover the middle.
    let text = "a\n\u{301}b";
    assert_eq!(
        run(text, Caret::At(1), &[code(KeyCode::Right)]).1,
        Caret::At(3)
    );
    assert_eq!(
        run(text, Caret::At(1), &[code(KeyCode::Delete)]),
        ("ab".into(), Caret::At(1))
    );
    // A CRLF pair is two cells, so two steps.
    assert_eq!(
        run("\r\nx", Caret::At(0), &[code(KeyCode::Right)]).1,
        Caret::At(1)
    );
}

#[test]
fn backspace_and_delete_remove_a_whole_grapheme() {
    let text = format!("a{E_ACUTE}{DEV}b");
    assert_eq!(
        run(&text, Caret::At(6), &[code(KeyCode::Backspace)]),
        (format!("a{E_ACUTE}b"), Caret::At(3))
    );
    assert_eq!(
        run(&text, Caret::At(3), &[code(KeyCode::Backspace)]),
        (format!("a{DEV}b"), Caret::At(1))
    );
    assert_eq!(
        run(&text, Caret::At(1), &[code(KeyCode::Delete)]),
        (format!("a{DEV}b"), Caret::At(1))
    );
    assert_eq!(
        run(&text, Caret::At(3), &[ctrl('d')]),
        (format!("a{E_ACUTE}b"), Caret::At(3))
    );
}

#[test]
fn word_keys_count_whole_graphemes() {
    // A combining mark on the space before a word belongs to the space's grapheme.
    let text = "ab \u{301}cd";
    assert_eq!(run(text, Caret::End, &[alt('b')]).1, Caret::At(4));
    assert_eq!(run(text, Caret::At(2), &[alt('f')]).1, Caret::End);
    assert_eq!(
        run(text, Caret::End, &[ctrl('w')]),
        ("ab \u{301}".into(), Caret::End)
    );
}
