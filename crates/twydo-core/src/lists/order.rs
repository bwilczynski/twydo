//! Plans the fewest order writes for a single list move within one heading.

use std::collections::{HashMap, HashSet};

/// Spacing between neighbouring orders when a heading is renumbered.
pub const STEP: i64 = 1024;
/// Largest order value ever written.
pub const MAX: i64 = i32::MAX as i64;

/// An order value as a number; text that is not an integer is no order. The one parser the
/// local files, the server properties and their comparisons share.
pub fn parse(value: &str) -> Option<i64> {
    value.trim().parse().ok()
}

/// True when `new` is `current` with only `moved` relocated: the same ids, no duplicates.
pub fn is_single_move(current: &[String], new: &[String], moved: &str) -> bool {
    // A heading too large to number inside the integer range is refused here, so the
    // renumbering never divides it into a zero step.
    if current.len() != new.len() || current.len() as i64 >= MAX {
        return false;
    }
    let unique = |v: &[String]| v.iter().collect::<HashSet<_>>().len() == v.len();
    if !unique(current) || !unique(new) {
        return false;
    }
    if !current.iter().any(|id| id == moved) || !new.iter().any(|id| id == moved) {
        return false;
    }
    let rest = |v: &[String]| {
        v.iter()
            .filter(|id| *id != moved)
            .cloned()
            .collect::<Vec<_>>()
    };
    rest(current) == rest(new)
}

/// The writes that put `new` on screen, in `new` order. `current` is the heading in display
/// order with each list's order; the caller guarantees `is_single_move(current, new, moved)`.
pub fn plan(current: &[(String, Option<i64>)], new: &[String], moved: &str) -> Vec<(String, i64)> {
    if current.iter().map(|(id, _)| id).eq(new.iter()) {
        return Vec::new();
    }
    if let Some(value) = single_write(current, new, moved) {
        return vec![(moved.to_string(), value)];
    }
    renumber(current, new)
}

fn in_range(v: i64) -> bool {
    (0..=MAX).contains(&v)
}

/// Rule 1: one write for the moved list, when everything else already orders correctly.
fn single_write(current: &[(String, Option<i64>)], new: &[String], moved: &str) -> Option<i64> {
    let mut all = Vec::with_capacity(current.len());
    for (_, order) in current {
        all.push((*order).filter(|v| in_range(*v))?);
    }
    let stationary: Vec<i64> = current
        .iter()
        .zip(&all)
        .filter(|((id, _), _)| id != moved)
        .map(|(_, v)| *v)
        .collect();
    if !stationary.windows(2).all(|w| w[0] < w[1]) {
        return None;
    }
    let order_of = |id: &String| current.iter().position(|(c, _)| c == id).map(|i| all[i]);
    let at = new.iter().position(|id| id == moved)?;
    let lo = at.checked_sub(1).and_then(|i| order_of(&new[i]));
    let hi = new.get(at + 1).and_then(order_of);
    match (lo, hi) {
        (Some(lo), Some(hi)) => {
            let mid = lo + (hi - lo) / 2;
            (mid > lo && mid < hi).then_some(mid)
        }
        (None, Some(hi)) => (hi >= 1).then_some(hi / 2),
        (Some(lo), None) => {
            let v = (lo + STEP).min(MAX);
            (v > lo).then_some(v)
        }
        (None, None) => None,
    }
}

/// Rule 2: evenly spaced values for the whole heading, keeping only those that change.
fn renumber(current: &[(String, Option<i64>)], new: &[String]) -> Vec<(String, i64)> {
    let step = STEP.min(MAX / (new.len() as i64 + 1));
    if step == 0 {
        // A heading too large for the integer range to number: write nothing.
        return Vec::new();
    }
    let old: HashMap<&str, i64> = current
        .iter()
        .filter_map(|(id, o)| o.map(|o| (id.as_str(), o)))
        .collect();
    new.iter()
        .enumerate()
        .filter_map(|(i, id)| {
            let value = step * (i as i64 + 1);
            (old.get(id.as_str()) != Some(&value)).then(|| (id.clone(), value))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(s: &[&str]) -> Vec<String> {
        s.iter().map(|s| s.to_string()).collect()
    }
    fn cur(o: [Option<i64>; 3]) -> Vec<(String, Option<i64>)> {
        ["a", "b", "c"]
            .iter()
            .map(|s| s.to_string())
            .zip(o)
            .collect()
    }
    fn run(o: [i64; 3], new: &[&str], moved: &str) -> Vec<(String, i64)> {
        plan(&cur(o.map(Some)), &ids(new), moved)
    }
    fn w(v: &[(&str, i64)]) -> Vec<(String, i64)> {
        v.iter().map(|(s, n)| (s.to_string(), *n)).collect()
    }

    #[test]
    fn unchanged_order_writes_nothing() {
        assert!(run([1024, 2048, 3072], &["a", "b", "c"], "c").is_empty());
    }

    #[test]
    fn unordered_heading_is_numbered() {
        let p = plan(&cur([None; 3]), &ids(&["c", "a", "b"]), "c");
        assert_eq!(p, w(&[("c", 1024), ("a", 2048), ("b", 3072)]));
    }

    #[test]
    fn moves_write_one_value() {
        let o = [1024, 2048, 3072];
        assert_eq!(run(o, &["a", "c", "b"], "c"), w(&[("c", 1536)]));
        assert_eq!(run(o, &["c", "a", "b"], "c"), w(&[("c", 512)]));
        assert_eq!(run(o, &["b", "c", "a"], "a"), w(&[("a", 4096)]));
    }

    #[test]
    fn no_gap_renumbers() {
        let all = w(&[("a", 1024), ("c", 2048), ("b", 3072)]);
        assert_eq!(run([1, 2, 3], &["a", "c", "b"], "c"), all);
        assert_eq!(run([-1, 2048, 3072], &["a", "c", "b"], "c"), all);
    }

    #[test]
    fn tied_stationary_lists_renumber() {
        assert_eq!(
            run([5, 5, 7], &["c", "a", "b"], "c"),
            w(&[("c", 1024), ("a", 2048), ("b", 3072)])
        );
    }

    #[test]
    fn increasing_stationary_lists_still_get_one_write() {
        assert_eq!(run([5, 5, 7], &["b", "a", "c"], "b"), w(&[("b", 2)]));
    }

    #[test]
    fn top_of_range_renumbers() {
        assert_eq!(
            run([1024, 2048, MAX], &["b", "c", "a"], "a"),
            w(&[("b", 1024), ("c", 2048), ("a", 3072)])
        );
    }

    #[test]
    fn out_of_range_orders_renumber() {
        let changed = w(&[("c", 2048), ("b", 3072)]);
        assert_eq!(run([1024, 2048, MAX + 1], &["a", "c", "b"], "c"), changed);
        let p = run([1024, 2048, i64::MAX], &["c", "a", "b"], "c");
        assert_eq!(p, w(&[("c", 1024), ("a", 2048), ("b", 3072)]));
    }

    #[test]
    fn zero_at_the_top_has_no_room_above() {
        assert_eq!(
            run([0, 2048, 3072], &["b", "a", "c"], "b"),
            w(&[("b", 1024), ("a", 2048)])
        );
    }

    #[test]
    fn writes_only_what_changes() {
        assert_eq!(
            run([1024, 1025, 3072], &["a", "c", "b"], "c"),
            w(&[("c", 2048), ("b", 3072)])
        );
        assert_eq!(
            run([1024, 1026, 3072], &["a", "c", "b"], "c"),
            w(&[("c", 1025)])
        );
    }

    #[test]
    fn huge_heading_stays_in_range() {
        let n = 3_000_000;
        let current: Vec<(String, Option<i64>)> = (0..n).map(|i| (format!("l{i}"), None)).collect();
        let mut new: Vec<String> = current.iter().map(|(id, _)| id.clone()).collect();
        let last = new.pop().unwrap();
        new.insert(0, last.clone());
        let p = plan(&current, &new, &last);
        assert_eq!(p.len(), n);
        assert!(p.iter().all(|(_, v)| (1..=MAX).contains(v)));
        assert!(p.windows(2).all(|w| w[0].1 < w[1].1));
    }

    #[test]
    fn single_move_detection() {
        let c = ids(&["a", "b", "c"]);
        assert!(is_single_move(&c, &ids(&["b", "a", "c"]), "a"));
        assert!(is_single_move(&c, &ids(&["b", "a", "c"]), "b"));
        assert!(!is_single_move(&c, &ids(&["c", "b", "a"]), "a"));
        assert!(!is_single_move(&c, &ids(&["a", "a", "c"]), "a"));
        assert!(!is_single_move(&c, &ids(&["a", "b", "x"]), "a"));
        assert!(!is_single_move(&c, &ids(&["a", "b"]), "a"));
        // The moved list must be in both orders.
        assert!(!is_single_move(&c, &ids(&["a", "b", "c"]), "x"));
        assert!(!is_single_move(&c, &ids(&["a", "b", "x"]), "x"));
    }

    #[test]
    fn parse_reads_integers_only() {
        assert_eq!(parse(" 0042 "), Some(42));
        assert_eq!(parse("invalid"), None);
        assert_eq!(parse(""), None);
    }
}
