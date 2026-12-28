//! The existing tags and what is offered while one is typed (tag hints design). All content is
//! synthetic.

use std::path::PathBuf;

use chrono::NaiveDate;

use twydo_core::config::Config;
use twydo_core::edit::Change;
use twydo_core::form::{NameHint, TagDraft};
use twydo_core::model::nameindex::NameIndex;
use twydo_core::model::{Status, Task};
use twydo_core::search::{self, TagTerm, tag_term_at};
use twydo_core::vdir::{Collection, LoadReport};
use twydo_core::views::Snapshot;

fn index(tasks: &[&[&str]]) -> NameIndex {
    let tasks: Vec<Vec<String>> = tasks
        .iter()
        .map(|tags| tags.iter().map(|t| t.to_string()).collect())
        .collect();
    NameIndex::tags(tasks.iter().map(Vec::as_slice))
}

fn listed(index: &NameIndex) -> Vec<(&str, usize)> {
    let entries = index.entries().iter();
    entries.map(|e| (e.name.as_str(), e.tasks)).collect()
}

fn matching(index: &NameIndex, typed: &str) -> Vec<String> {
    let found = index.matching(typed);
    found.into_iter().map(|e| e.name.clone()).collect()
}

fn today() -> NaiveDate {
    NaiveDate::from_ymd_opt(2026, 11, 4).unwrap()
}

fn task(uid: &str, status: Status, tags: &[&str]) -> Task {
    Task {
        uid: uid.to_string(),
        collection: "home".to_string(),
        path: PathBuf::from(format!("home/{uid}.ics")),
        summary: uid.to_string(),
        description: None,
        due: None,
        start: None,
        status,
        completed: None,
        cancelled: None,
        created: None,
        last_modified: None,
        rrule: None,
        parent: None,
        alarms: vec![],
        custom_alert: Default::default(),
        from_completion: false,
        warnings: vec![],
        blocked: None,
        copy_of: None,
        order: None,
        start_day: None,
        series_due: None,
        fields: Vec::new(),
        occurrence: None,
        tags: tags.iter().map(|t| t.to_string()).collect(),
    }
}

fn snap(tasks: Vec<Task>) -> Snapshot {
    let report = LoadReport {
        tasks,
        collections: vec![Collection {
            id: "home".to_string(),
            path: PathBuf::from("home"),
            display_name: Some("Home".to_string()),
            color: None,
            order: None,
        }],
        errors: vec![],
        ..Default::default()
    };
    Snapshot::new(report, Config::with_vdir(PathBuf::from("unused")))
}

fn uids(snap: &Snapshot, query: &str) -> Vec<String> {
    let query = search::parse(query, snap, today())
        .unwrap_or_else(|e| panic!("{query}: {e}"))
        .unwrap();
    let hits = query.hits(snap);
    (0..snap.tasks.len())
        .filter(|&i| hits.contains(i))
        .map(|i| snap.tasks[i].uid.clone())
        .collect()
}

#[test]
fn the_most_used_tag_comes_first_then_by_name() {
    let i = index(&[&["work", "pay later"], &["home", "pay later"], &[]]);
    assert_eq!(listed(&i), [("pay later", 2), ("home", 1), ("work", 1)]);
    assert!(index(&[&[], &["  "]]).is_empty());
}

#[test]
fn spellings_are_one_tag_shown_as_most_often_written() {
    let i = index(&[
        &["invoice"],
        &["Invoice"],
        &["invoice"],
        &["INVOICE", "Żółć"],
    ]);
    assert_eq!(listed(&i), [("invoice", 4), ("Żółć", 1)]);
    // A tie goes to the first in code point order.
    assert_eq!(listed(&index(&[&["paid"], &["Paid"]])), [("Paid", 2)]);
    assert!(i.has(" INVOICE ") && i.has("żółć") && !i.has("zolc") && !i.has("inv"));
}

#[test]
fn counts_are_the_tasks_the_search_finds() {
    let snap = snap(vec![
        task("a", Status::Open, &["pay\nlater"]),
        task("b", Status::Completed, &["Pay later", "x"]),
        task("c", Status::Cancelled, &["pay later", "pay\nlater"]),
        task("d", Status::Open, &[]),
    ]);
    let i = NameIndex::tags(snap.tasks.iter().map(|t| t.tags.as_slice()));
    assert_eq!(i.entries().len(), 2);
    for e in i.entries() {
        let query = twydo_core::model::tags::shown(&e.name);
        assert_eq!(uids(&snap, &query).len(), e.tasks, "{query}");
    }
    assert_eq!(i.entries()[0].tasks, 3);
}

#[test]
fn names_that_start_with_the_text_come_before_those_that_hold_it() {
    let i = index(&[&["unpaid", "Paid"], &["unpaid", "parents"], &["home"]]);
    assert_eq!(matching(&i, "PA"), ["Paid", "parents", "unpaid"]);
    assert_eq!(matching(&i, ""), ["unpaid", "home", "Paid", "parents"]);
    assert!(matching(&i, "x").is_empty());
}

fn draft(text: &str) -> TagDraft {
    let mut draft = TagDraft::default();
    draft.text = text.to_string();
    draft
}

/// The hint with the cursor at the `|` in `marked`.
fn hint(marked: &str, index: &NameIndex) -> NameHint {
    let caret = marked.find('|').unwrap();
    draft(&marked.replacen('|', "", 1)).hint(caret, index)
}

fn matches(names: &[&str], at: std::ops::Range<usize>) -> NameHint {
    NameHint::Matches {
        names: names.iter().map(|n| n.to_string()).collect(),
        at,
    }
}

fn existing(names: &[&str]) -> NameHint {
    NameHint::Existing(names.iter().map(|n| n.to_string()).collect())
}

#[test]
fn the_card_hints_about_the_name_at_the_cursor() {
    let i = index(&[&["paid", "parents"], &["parents", "pay later"], &["home"]]);
    assert_eq!(
        hint("|", &i),
        existing(&["parents", "home", "paid", "pay later"])
    );
    // Those in the row are not offered again.
    assert_eq!(
        hint("home, |", &i),
        existing(&["parents", "paid", "pay later"])
    );
    assert_eq!(
        hint("pa|", &i),
        matches(&["parents", "paid", "pay later"], 0..2)
    );
    assert_eq!(
        hint("paid, pa|", &i),
        matches(&["parents", "pay later"], 6..8)
    );
    // A comma ends the name before it.
    assert_eq!(hint("par|,home", &i), matches(&["parents"], 0..3));
    assert_eq!(hint("par,|home", &i), NameHint::Nothing);
    // The whole name counts, not only what is before the cursor.
    assert_eq!(hint("pa|id", &i), NameHint::Nothing);
    assert_eq!(hint(" p|ar ", &i), matches(&["parents"], 1..4));
    // A whole name says nothing, also when the row has it twice.
    assert_eq!(hint("paid, PAID|", &i), NameHint::Nothing);
    assert_eq!(hint("xyz|", &i), NameHint::New);
    assert_eq!(hint("##xyz|", &i), NameHint::Nothing);
    assert_eq!(hint("|", &index(&[])), NameHint::NoneYet);
    assert_eq!(hint("x|", &index(&[])), NameHint::New);
}

#[test]
fn a_cursor_inside_or_behind_the_text_is_no_name() {
    let i = index(&[&["é"]]);
    assert_eq!(draft("é").hint(1, &i), NameHint::Nothing);
    assert_eq!(draft("é").hint(9, &i), NameHint::Nothing);
}

#[test]
fn the_card_reads_quotes_as_a_save_does() {
    let i = index(&[&["paid"], &["\"paid\""]]);
    // Without a # the quotes belong to the name.
    assert_eq!(hint("\"pa|", &i), matches(&["\"paid\""], 0..3));
    assert_eq!(hint("#\"pa\"|", &i), matches(&["paid", "\"paid\""], 0..5));
    assert_eq!(hint("#\"pa|", &i), matches(&["\"paid\""], 0..4));
}

#[test]
fn the_card_offers_only_names_it_can_write() {
    let long = "p".repeat(31);
    let i = index(&[
        &["pay\nlater", "p,q", "#p", &long],
        &["pay\nlater", "p,q", "#p", &long],
        &["pay later"],
    ]);
    assert_eq!(
        i.entries().iter().find(|e| e.tasks == 3).unwrap().name,
        "pay\nlater"
    );
    assert_eq!(hint("p|", &i), matches(&["pay later"], 0..1));
    assert_eq!(hint("|", &i), existing(&["pay later"]));
}

#[test]
fn a_name_put_in_the_row_is_the_tag_that_is_saved() {
    let i = index(&[&["paid", "\"paid\"", "Pay later", "a#b"]]);
    for marked in [
        "home, pa|",
        "home,#pa|",
        "home, \"pa|",
        "home,  #\"pay\"| , x",
        "home,a|",
    ] {
        let NameHint::Matches { names, at } = hint(marked, &i) else {
            panic!("{marked}");
        };
        let mut text = marked.replacen('|', "", 1);
        text.replace_range(at, &names[0]);
        let changes = draft(&text).changes().unwrap();
        let name = names[0].clone();
        assert!(
            changes.contains(&Change::AddTag { name }),
            "{marked} → {text}"
        );
    }
}

/// The tag term at the `|` in `marked`.
fn term(marked: &str, snap: &Snapshot) -> Option<TagTerm> {
    let caret = marked.find('|').unwrap();
    tag_term_at(&marked.replacen('|', "", 1), caret, snap, today())
}

#[test]
fn a_tag_term_is_found_at_the_cursor() {
    let s = snap(vec![]);
    for (marked, name) in [
        ("#|", ""),
        ("#pa|", "pa"),
        ("#p|a", "pa"),
        ("is:open not #pa| x", "pa"),
        ("tag:|", ""),
        ("TAG:pa|", "pa"),
        ("#\"pay l|", "pay l"),
        ("tag:\"pay l|", "pay l"),
        ("#\"pa|\"is:open", "pa"),
        ("#\"pa\"|is:open", "pa"),
        ("#\"|\"", ""),
        ("#a:b|", "a:b"),
        // What is wrong elsewhere does not matter.
        ("is:maybe #pa|", "pa"),
        ("due<7d list:gone (x) #pa|", "pa"),
        ("supplier: x #pa| not", "pa"),
        ("#(pa|", "(pa"),
        ("invoice:#x) #pa|", "pa"),
        ("list:\"gone\"#pa|", "pa"),
        ("invoice: tag:pa|", "pa"),
        ("invoice: not #pa|", "pa"),
        ("invoice: or #pa|", "pa"),
        ("invoice: list:\"west office\" #pa|", "pa"),
    ] {
        let found = term(marked, &s).unwrap_or_else(|| panic!("{marked}"));
        assert_eq!(found.name, name, "{marked}");
    }
    for marked in [
        "|#pa",
        "#pa |",
        "|tag:pa",
        "ta|g:pa",
        "pa|",
        "\"#pa|",
        "\"x #pa|\"",
        "invoice: #12|",
        "invoice:#12|",
        "invoice:#pa)|",
        "invoice: #pa)|",
        "is:(#pa|",
        "invoice: #a:b|",
        "invoice: list:\"west #pa| office\"",
        "has:#pa|",
        "field.tag:pa|",
        "\"open #pa|",
        "-#pa|",
    ] {
        assert_eq!(term(marked, &s), None, "{marked}");
    }
}

#[test]
fn tag_none_is_a_filter_and_not_a_name() {
    let s = snap(vec![]);
    for (marked, untagged) in [
        ("tag:none|", true),
        ("not TAG:NONE|", true),
        ("#none|", false),
        ("tag:\"none\"|", false),
        ("tag:non|", false),
    ] {
        assert_eq!(
            term(marked, &s).unwrap().is_untagged(),
            untagged,
            "{marked}"
        );
    }
}

#[test]
fn a_completed_query_finds_the_tag_and_keeps_the_other_terms() {
    let tags = [
        "paid",
        "pay later",
        "none",
        "(a",
        "a)",
        "#due",
        "say \"hi\"",
        "a\\b",
        "x\ny",
        "a:b",
        "\"q",
    ];
    let mut tasks: Vec<Task> = Vec::new();
    for (i, tag) in tags.iter().enumerate() {
        tasks.push(task(&format!("{i}"), Status::Open, &[tag]));
        tasks.push(task(&format!("{i}-done"), Status::Completed, &[tag]));
    }
    let s = snap(tasks);
    for (i, tag) in tags.iter().enumerate() {
        for marked in [
            "is:open #|",
            "is:open #p| ",
            "#p| is:open",
            "#\"p|\"is:open",
            "tag:\"p|\"is:open",
            "tag:p| is:open",
            "is:open tag:\"p|",
            "is:open #\"p q|",
        ] {
            let mut query = marked.replacen('|', "", 1);
            let t = term(marked, &s).unwrap();
            query.replace_range(t.at.clone(), &t.completed(tag));
            assert_eq!(uids(&s, &query), [format!("{i}")], "{marked} → {query}");
        }
    }
}

/// Every text of up to four of these pieces, with the cursor at every place.
#[test]
fn any_text_is_read_to_its_end() {
    let s = snap(vec![task("a", Status::Open, &["paid"])]);
    let pieces = [
        "#", "\"", "tag:", "pa", " ", "not ", "x: ", "-", "(", ")", "\\", "é", "list:", "due<",
        "field.",
    ];
    let mut texts = vec![String::new()];
    let mut last = texts.clone();
    for _ in 0..4 {
        last = last
            .iter()
            .flat_map(|t| pieces.iter().map(move |p| format!("{t}{p}")))
            .collect();
        texts.extend(last.iter().cloned());
    }
    for text in &texts {
        for caret in (0..=text.len()).filter(|&i| text.is_char_boundary(i)) {
            let Some(term) = tag_term_at(text, caret, &s, today()) else {
                continue;
            };
            let mut done = text.clone();
            done.replace_range(term.at.clone(), &term.completed("paid"));
            let end = term.at.start + term.completed("paid").len();
            let again = tag_term_at(&done, end, &s, today());
            assert_eq!(
                again.map(|t| t.name).as_deref(),
                Some("paid"),
                "{text:?} → {done:?}"
            );
        }
    }
}
