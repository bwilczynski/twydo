//! The line of what can be typed next: under a row of the card and the query line, and behind
//! a command (tag hints and completion designs).

use ratatui::text::{Line, Span};
use unicode_width::UnicodeWidthStr;

use super::{dim, truncate};

const TAB: &str = "Tab";
const MORE: &str = " …";

/// `names` in `width` cells with `gap` between them, whole ones only, with `Tab` at the right edge when the key would
/// complete the first. Whether it would: not when that name has to be cut.
pub(super) fn line(
    names: &[String],
    gap: &str,
    width: usize,
    completes: bool,
) -> (Line<'static>, bool) {
    let Some((first, rest)) = names.split_first() else {
        return (Line::default(), false);
    };
    let beside_tab = width.saturating_sub(TAB.width() + 2);
    let completes = completes && first.width() <= beside_tab;
    let room = if completes { beside_tab } else { width };
    let mut out = truncate(first, room);
    for (i, name) in rest.iter().enumerate() {
        let more = if i + 1 < rest.len() { MORE.width() } else { 0 };
        let next = format!("{out}{gap}{name}");
        if next.width() + more > room {
            if out.width() + MORE.width() <= room {
                out.push_str(MORE);
            }
            break;
        }
        out = next;
    }
    let mut spans = vec![Span::styled(out.clone(), dim())];
    if completes {
        let pad = width.saturating_sub(out.width() + TAB.width());
        spans.push(Span::raw(" ".repeat(pad)));
        spans.push(Span::raw(TAB));
    }
    (Line::from(spans), completes)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shown(names: &[&str], width: usize, completes: bool) -> (String, bool) {
        let names: Vec<String> = names.iter().map(|n| n.to_string()).collect();
        let (l, c) = line(&names, " · ", width, completes);
        let text = l.spans.iter().map(|s| s.content.as_ref()).collect();
        (text, c)
    }

    #[test]
    fn whole_names_only_then_an_ellipsis() {
        let names = ["paid", "parents", "pay later"];
        let all = "paid · parents · pay later";
        assert_eq!(shown(&names, 26, false), (all.into(), false));
        assert_eq!(shown(&names, 25, false), ("paid · parents …".into(), false));
        assert_eq!(shown(&names, 15, false), ("paid …".into(), false));
        assert_eq!(shown(&names, 5, false), ("paid".into(), false));
    }

    #[test]
    fn tab_stands_at_the_right_edge_beside_a_whole_first_name() {
        assert_eq!(shown(&["paid"], 12, true), ("paid     Tab".into(), true));
        assert_eq!(shown(&["paid"], 9, true), ("paid  Tab".into(), true));
        assert_eq!(shown(&["paid"], 8, true), ("paid".into(), false));
        assert_eq!(
            shown(&["payment east"], 9, true),
            ("payment …".into(), false)
        );
        assert_eq!(shown(&[], 9, true), (String::new(), false));
    }
}
