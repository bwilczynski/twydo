//! Changing `[[filters]]` in the text of a configuration: exactly what was meant, no other byte.

use twydo_core::config::Config;
use twydo_core::filters::{CHANGED, Change, Filter, apply, changed};

fn f(name: &str, query: &str) -> Filter {
    Filter {
        name: name.into(),
        query: query.into(),
    }
}

fn entry(name: &str, query: &str) -> String {
    format!("[[filters]]\nname = \"{name}\"\nquery = \"{query}\"\n")
}

fn reorder(expected: &[Filter], names: &[&str]) -> Change {
    Change::Reorder {
        expected: expected.to_vec(),
        names: names.iter().map(|n| n.to_string()).collect(),
    }
}

fn update(expected: Filter, new: Filter) -> Change {
    Change::Update { expected, new }
}

#[test]
fn the_first_filter_goes_to_the_end_and_the_next_behind_the_last() {
    let head = "vdir = \"/x\"\n";
    let one = changed(head, &Change::Create(f("A", "is:open"))).unwrap();
    assert_eq!(one, format!("{head}\n{}", entry("A", "is:open")));
    let more = format!("{one}\n[lists.x]\nhidden = true\n");
    let two = changed(&more, &Change::Create(f(" B ", "#b"))).unwrap();
    assert_eq!(
        two,
        format!("{one}\n{}\n[lists.x]\nhidden = true\n", entry("B", "#b"))
    );
}

#[test]
fn a_file_without_a_last_newline_and_a_table_right_behind_stay_apart() {
    let got = changed("vdir = \"/x\"", &Change::Create(f("A", "a"))).unwrap();
    assert_eq!(got, format!("vdir = \"/x\"\n\n{}", entry("A", "a")));
    let tight = format!("{}[lists.x]\n", entry("A", "a"));
    let got = changed(&tight, &Change::Create(f("B", "b"))).unwrap();
    assert_eq!(
        got,
        format!("{}\n{}\n[lists.x]\n", entry("A", "a"), entry("B", "b"))
    );
}

#[test]
fn quotes_and_backslashes_come_back_as_typed() {
    for query in [
        r#"has:"invoices from" not has:amount"#,
        r#"'it''s' "a\"b" \ "#,
        "żółć #x",
    ] {
        let new = changed("vdir = \"/x\"\n", &Change::Create(f("Q", query))).unwrap();
        let back: Config = toml::from_str(&new).unwrap();
        assert_eq!(back.filters.list, [f("Q", query)]);
    }
}

#[test]
fn an_update_changes_only_the_value_and_keeps_inline_comments() {
    let text = "# top\n[[filters]]\nquery = 'a'   # why\nname  = \"A\" # who\n\n# loose\n";
    let new = changed(text, &update(f("A", "a"), f("A", "b"))).unwrap();
    assert_eq!(new, text.replace("'a'", "\"b\""));
    let new = changed(text, &update(f("A", "a"), f("Long name", "b"))).unwrap();
    assert_eq!(
        new,
        text.replace("'a'", "\"b\"")
            .replace("\"A\"", "\"Long name\"")
    );
    // Only the case of its own name.
    assert!(changed(text, &update(f("A", "a"), f("a", "a"))).is_ok());
}

#[test]
fn a_delete_takes_its_comment_and_one_blank_line() {
    let (a, b) = (entry("A", "a"), entry("B", "b"));
    let text = format!("vdir = \"/x\"\n\n# loose\n\n# about a\n{a}\n{b}");
    let new = changed(&text, &Change::Delete(f("A", "a"))).unwrap();
    assert_eq!(new, format!("vdir = \"/x\"\n\n# loose\n\n{b}"));
    let new = changed(&new, &Change::Delete(f("B", "b"))).unwrap();
    assert_eq!(new, "vdir = \"/x\"\n\n# loose\n");
}

#[test]
fn moved_filters_take_their_comments_past_other_tables() {
    let text = format!(
        "vdir = \"/x\"\n\n# loose\n\n# a1\n# a2\n{}\n[lists.x]\nhidden = true # x\n\n# b\n{}\n# c\n{}\n# end\n",
        entry("A", "a"),
        entry("B", "b"),
        entry("C", "c"),
    );
    let all = [f("A", "a"), f("B", "b"), f("C", "c")];
    let new = changed(&text, &reorder(&all, &["C", "A", "B"])).unwrap();
    assert_eq!(
        new,
        format!(
            "vdir = \"/x\"\n\n# loose\n\n# c\n{}\n[lists.x]\nhidden = true # x\n\n# a1\n# a2\n{}\n# b\n{}\n# end\n",
            entry("C", "c"),
            entry("A", "a"),
            entry("B", "b"),
        )
    );
}

#[test]
fn a_move_from_the_unfinished_last_line_and_windows_line_ends() {
    let all = [f("A", "a"), f("B", "b")];
    let text = format!("{}\n{}", entry("A", "a"), entry("B", "b").trim_end());
    let new = changed(&text, &reorder(&all, &["B", "A"])).unwrap();
    assert_eq!(new, format!("{}\n{}", entry("B", "b"), entry("A", "a")));

    let text = format!("vdir = \"/x\"\n\n{}\n{}", entry("A", "a"), entry("B", "b"));
    let dos = |s: &str| s.replace('\n', "\r\n");
    for change in [
        reorder(&all, &["B", "A"]),
        Change::Create(f("C", "c")),
        Change::Delete(f("B", "b")),
        update(f("A", "a"), f("A", "z")),
    ] {
        let unix = changed(&text, &change).unwrap();
        assert_eq!(changed(&dos(&text), &change).unwrap(), dos(&unix));
    }
}

#[test]
fn a_left_out_entry_keeps_its_place_and_never_comes_up() {
    let twin = entry("a", "two");
    let (a, b) = (entry("A", "one"), entry("B", "three"));
    let text = format!("{a}\n{twin}\n{b}");
    let shown = [f("A", "one"), f("B", "three")];
    for change in [
        reorder(&shown, &["B", "A"]),
        Change::Delete(f("A", "one")),
        update(f("A", "one"), f("Other", "one")),
    ] {
        let why = changed(&text, &change).unwrap_err();
        assert!(why.contains("one name"), "{why}");
    }
    let new = changed(&text, &update(f("A", "one"), f("A", "1"))).unwrap();
    assert_eq!(new, text.replace("\"one\"", "\"1\""));
    // One without a query is in nobody's way.
    let broken = "[[filters]]\nname = \"X\"\n";
    let text = format!("{a}\n{broken}\n{b}");
    let new = changed(&text, &reorder(&shown, &["B", "A"])).unwrap();
    assert_eq!(new, format!("{b}\n{broken}\n{a}"));
}

#[test]
fn a_stale_filter_order_or_query_is_refused() {
    let text = format!("{}\n{}", entry("A", "a"), entry("B", "b"));
    for change in [
        update(f("A", "old"), f("A", "new")),
        Change::Delete(f("A", "old")),
        Change::Delete(f("gone", "a")),
    ] {
        assert_eq!(changed(&text, &change).unwrap_err(), CHANGED);
    }
    let refused = |expected: &[Filter], names: &[&str]| {
        assert!(
            changed(&text, &reorder(expected, names)).is_err(),
            "{names:?}"
        );
    };
    let now = [f("A", "a"), f("B", "b")];
    refused(&[f("A", "old"), f("B", "b")], &["B", "A"]);
    refused(&[f("B", "b"), f("A", "a")], &["B", "A"]);
    refused(&now, &["B"]);
    refused(&now, &["B", "B"]);
    refused(&now, &["B", "A", "C"]);
}

#[test]
fn taken_and_impossible_names_are_refused() {
    let text = format!("{}\n{}", entry("A", "a"), entry("B", "b"));
    for change in [
        Change::Create(f("a", "x")),
        Change::Create(f("  ", "x")),
        Change::Create(f("x\ny", "x")),
        update(f("A", "a"), f("b", "a")),
    ] {
        assert!(changed(&text, &change).is_err(), "{change:?}");
    }
    let inline = "filters = [{ name = \"A\", query = \"a\" }]\n";
    let why = changed(inline, &Change::Create(f("B", "b"))).unwrap_err();
    assert!(why.contains("[[filters]]"), "{why}");
}

#[test]
fn a_change_is_written_and_a_refusal_writes_nothing() {
    let d = tempfile::tempdir().unwrap();
    let path = d.path().join("config.toml");
    let text = format!("vdir = {:?}\n", d.path().to_str().unwrap());
    std::fs::write(&path, &text).unwrap();
    let text = apply(&path, d.path(), &Change::Create(f("A", "a"))).unwrap();
    assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
    assert_eq!(Config::load(&path).unwrap().filters.list, [f("A", "a")]);
    let before = std::fs::read(&path).unwrap();
    assert!(apply(&path, d.path(), &Change::Delete(f("B", "b"))).is_err());
    assert_eq!(std::fs::read(&path).unwrap(), before);
}

#[test]
fn a_new_name_leaves_a_query_of_several_lines_as_it_is() {
    let text = "[[filters]]\nname = \"A\"\nquery = \"\"\"\nis:open\n  due:<7d \"\"\"\n";
    let old = toml::from_str::<Config>(&format!("vdir = \"/x\"\n{text}"))
        .unwrap()
        .filters
        .list
        .remove(0);
    let new = changed(text, &update(old.clone(), f("B", &old.query))).unwrap();
    assert_eq!(new, text.replace("\"A\"", "\"B\""));
    // Another query of several lines reads back as given.
    let new = changed(text, &update(old, f("A", "a\n\t\"b\""))).unwrap();
    let back: Config = toml::from_str(&format!("vdir = \"/x\"\n{new}")).unwrap();
    assert_eq!(back.filters.list, [f("A", "a\n\t\"b\"")]);
}
