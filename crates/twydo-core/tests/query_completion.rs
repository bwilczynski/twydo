//! What can be typed next in a query (completion design, section 5). All content is synthetic.

use std::path::PathBuf;

use chrono::NaiveDate;

use twydo_core::config::Config;
use twydo_core::model::fields::{CustomField, Per};
use twydo_core::model::{Status, Task};
use twydo_core::search::{self, Completion, completion_at};
use twydo_core::vdir::{Collection, LoadReport};
use twydo_core::views::Snapshot;

fn today() -> NaiveDate {
    NaiveDate::from_ymd_opt(2026, 11, 4).unwrap()
}

fn field(name: &str, value: &str) -> CustomField {
    CustomField {
        name: name.to_string(),
        value: Some(value.to_string()),
        per: Some(Per::Series),
        unclear: None,
    }
}

fn task(uid: &str, list: &str, fields: &[(&str, &str)]) -> Task {
    Task {
        uid: uid.to_string(),
        collection: list.to_string(),
        path: PathBuf::from(format!("{list}/{uid}.ics")),
        summary: uid.to_string(),
        description: None,
        due: None,
        start: None,
        status: Status::Open,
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
        fields: fields.iter().map(|(n, v)| field(n, v)).collect(),
        occurrence: None,
        tags: Vec::new(),
    }
}

fn snap(lists: &[(&str, &str)], tasks: Vec<Task>) -> Snapshot {
    let collections = lists.iter().map(|(id, name)| Collection {
        id: id.to_string(),
        path: PathBuf::from(id),
        display_name: Some(name.to_string()),
        color: None,
        order: None,
    });
    let report = LoadReport {
        tasks,
        collections: collections.collect(),
        errors: vec![],
        ..Default::default()
    };
    Snapshot::new(report, Config::with_vdir(PathBuf::from("unused")))
}

fn sample() -> Snapshot {
    snap(
        &[("p1", "Personal"), ("b1", "Pay bills"), ("x1", "Other")],
        vec![
            task("a", "p1", &[("Amount", "12"), ("invoices from", "x@")]),
            task("b", "p1", &[("Amount", ""), ("Address", "here")]),
            task("c", "b1", &[("Amount", "7"), ("due", "soon")]),
        ],
    )
}

/// What is offered at the `|` in `marked`.
fn offered(marked: &str, snap: &Snapshot) -> Option<Completion> {
    let caret = marked.find('|').unwrap();
    completion_at(&marked.replacen('|', "", 1), caret, snap, today())
}

fn shown(marked: &str, snap: &Snapshot) -> Vec<String> {
    offered(marked, snap).map_or_else(Vec::new, |c| {
        c.choices.into_iter().map(|c| c.shown).collect()
    })
}

/// `marked` with the first choice put in.
fn completed(marked: &str, snap: &Snapshot) -> String {
    let c = offered(marked, snap).unwrap_or_else(|| panic!("nothing at {marked}"));
    assert!(c.typed, "{marked}");
    let mut text = marked.replacen('|', "", 1);
    text.replace_range(c.at, &c.choices[0].written);
    text
}

fn uids(snap: &Snapshot, query: &str) -> Vec<String> {
    let query = search::parse(query, snap, today())
        .unwrap_or_else(|e| panic!("{query}: {e}"))
        .unwrap();
    let hits = query.hits(snap);
    let found = (0..snap.tasks.len()).filter(|&i| hits.contains(i));
    found.map(|i| snap.tasks[i].uid.clone()).collect()
}

#[test]
fn a_bare_word_offers_the_filters_and_fields_that_start_with_it() {
    let s = sample();
    assert_eq!(shown("li|", &s), ["list:"]);
    assert_eq!(shown("is:open not H|", &s), ["has:"]);
    assert_eq!(shown("i|", &s), ["is:", "\"invoices from\":"]);
    // The most used field first; a field called like a filter needs its prefix.
    assert_eq!(shown("a|", &s), ["Amount:", "Address:"]);
    assert_eq!(shown("d|", &s), ["due:", "field.due:"]);
    assert_eq!(shown("tag|", &s), ["tag:"]);
    // Only what starts with it, and only a word that is text.
    for marked in [
        "|",
        "mount|",
        "\"li|",
        "-li|",
        "(li|",
        "li |",
        "Amount: li|",
        "Amount:li|",
        "12|",
        "or|",
        "|li",
    ] {
        assert!(shown(marked, &s).is_empty(), "{marked}");
    }
    assert_eq!(completed("not l|i x", &s), "not list: x");
}

#[test]
fn a_field_name_is_offered_only_where_it_takes_no_other_term() {
    let s = sample();
    assert_eq!(completed("am|", &s), "Amount:");
    assert_eq!(completed("am|  ", &s), "Amount:  ");
    assert!(shown("am| invoice", &s).is_empty());
    assert!(shown("field.am| invoice", &s).is_empty());
    assert_eq!(shown("i| invoice", &s), ["is:"]);
}

#[test]
fn the_values_of_is_and_due() {
    let s = sample();
    assert_eq!(
        shown("is:|", &s),
        ["open", "done", "cancelled", "repeating"]
    );
    assert!(!offered("is:|", &s).unwrap().typed);
    assert_eq!(
        shown("is:N|", &s),
        ["open", "done", "cancelled", "repeating"]
    );
    assert_eq!(completed("IS:rep|", &s), "IS:repeating");
    assert_eq!(completed("is:\"o|", &s), "is:\"open\"");
    assert_eq!(
        shown("due:|", &s),
        [
            "today",
            "tomorrow",
            "monday",
            "tuesday",
            "wednesday",
            "thursday",
            "friday",
            "saturday",
            "sunday",
            "none"
        ]
    );
    assert_eq!(completed("due:no|", &s), "due:none");
    assert!(shown("due:<no|", &s).is_empty());
    assert_eq!(shown("due:<=|", &s).last().unwrap(), "sunday");
    assert!(!offered("due:<=|", &s).unwrap().typed);
    assert_eq!(completed("due:<=f|", &s), "due:<=friday");
    for whole in [
        "is:OPEN|",
        "due:tod|",
        "due:mon|",
        "due:3d|",
        "due:NONE|",
        "due:>2026-11-05|",
    ] {
        assert!(offered(whole, &s).is_none(), "{whole}");
    }
}

#[test]
fn a_date_with_a_wrong_sign_is_not_completed() {
    let s = sample();
    for marked in [
        "due:==fr|",
        "due:<>fr|",
        "due:=fr|",
        "due:<<|",
        "due:><=to|",
    ] {
        assert!(offered(marked, &s).is_none(), "{marked}");
    }
    for sign in ["", "<", "<=", ">", ">="] {
        let query = completed(&format!("due:{sign}fr|"), &s);
        assert_eq!(query, format!("due:{sign}friday"));
        assert!(search::parse(&query, &s, today()).is_ok(), "{query}");
    }
}

#[test]
fn counts_are_those_of_the_finished_term() {
    let mut odd = task("d", "x1", &[("Amount", "  "), ("due", "x"), ("DUE", "y")]);
    odd.fields.push(CustomField {
        name: "Unread".into(),
        value: None,
        per: None,
        unclear: Some(twydo_core::model::fields::Unclear::Kind),
    });
    let mut s = sample();
    s.tasks.push(odd);
    for (marked, prefix) in [("has:|", "has:"), ("list:|", "list:")] {
        let choices = offered(marked, &s).unwrap().choices;
        assert!(choices.len() >= 3);
        for c in choices {
            let found = uids(&s, &format!("{prefix}{}", c.written)).len();
            assert_eq!(c.shown, format!("{} {found}", c.written));
        }
    }
    assert!(shown("has:|", &s).contains(&"Unread 1".to_string()));
}

#[test]
fn counting_many_fields_and_lists_takes_one_pass() {
    let lists: Vec<String> = (0..100).map(|i| format!("list{i:03}")).collect();
    let lists: Vec<(&str, &str)> = lists.iter().map(|l| (l.as_str(), l.as_str())).collect();
    let mut s = snap(&lists, Vec::new());
    s.tasks = (0..10_000)
        .map(|i| {
            let names: Vec<String> = (0..5)
                .map(|n| format!("Field {}", (i + n) % 1000))
                .collect();
            let fields: Vec<(&str, &str)> = names.iter().map(|n| (n.as_str(), "1")).collect();
            task(&format!("u{i}"), &format!("list{:03}", i % 100), &fields)
        })
        .collect();
    let start = std::time::Instant::now();
    let choices = offered("has:|", &s).unwrap().choices;
    let found = shown("list:|", &s);
    let took = start.elapsed();
    assert_eq!(found.len(), 100);
    assert!(found.iter().all(|l| l.ends_with(" 100")), "{found:?}");
    assert_eq!(choices.len(), 1000);
    assert!(choices.iter().all(|c| c.shown.ends_with(" 50")));
    // A pass for each name takes tens of times as long, also without optimisation.
    assert!(took < std::time::Duration::from_secs(3), "{took:?}");
}

#[test]
fn lists_come_with_the_tasks_the_term_finds() {
    let s = sample();
    // In the sidebar's order, by name here.
    assert_eq!(
        shown("list:|", &s),
        ["Other 0", "\"Pay bills\" 1", "Personal 2"]
    );
    assert_eq!(completed("list:pay|", &s), "list:\"Pay bills\"");
    assert_eq!(
        completed("list:\"per|\"is:open", &s),
        "list:\"Personal\"is:open"
    );
    assert!(offered("list:personal|", &s).is_none());
    assert!(offered("list:p1|", &s).is_none());
}

#[test]
fn a_list_its_name_does_not_find_is_offered_by_id() {
    let lists = [
        ("a", "Same"),
        ("b", "same"),
        ("c", "d"),
        ("d", "Say \"hi\""),
        ("e", "(old)"),
        ("f", "tab\there"),
    ];
    let tasks = lists.iter().map(|(id, _)| task(id, id, &[])).collect();
    let s = snap(&lists, tasks);
    let c = offered("list:|", &s).unwrap();
    assert_eq!(c.choices.len(), lists.len());
    let mut found = Vec::new();
    for choice in &c.choices {
        let id = uids(&s, &format!("list:{}", choice.written));
        assert_eq!(id.len(), 1, "{}", choice.shown);
        let name = lists.iter().find(|l| l.0 == id[0]).unwrap().1;
        let by_name = choice.shown == format!("{} 1", choice.written);
        assert_eq!(
            by_name,
            ["Say \"hi\"", "(old)"].contains(&name),
            "{}",
            choice.shown
        );
        assert!(!choice.shown.contains('\t'));
        found.extend(id);
    }
    found.sort();
    assert_eq!(found, ["a", "b", "c", "d", "e", "f"]);
    assert!(shown("list:sam|", &s).contains(&"Same (a) 1".to_string()));
}

#[test]
fn field_names_for_has_and_behind_the_prefix() {
    let s = sample();
    // Three tasks have Amount, two of them with a value.
    assert_eq!(
        shown("has:|", &s),
        ["Amount 2", "Address 1", "due 1", "\"invoices from\" 1"]
    );
    assert_eq!(completed("not has:voi|", &s), "not has:\"invoices from\"");
    assert!(offered("has:amount|", &s).is_none());
    assert_eq!(completed("field.d|", &s), "field.due:");
    assert_eq!(completed("field.inv|", &s), "field.\"invoices from\":");
    assert_eq!(completed("field.\"inv|", &s), "field.\"invoices from\":");
    assert_eq!(completed("FIELD.amount|", &s), "FIELD.Amount:");
    assert!(!offered("field.|", &s).unwrap().typed);
    assert!(shown("field.Am|ount:12", &s).is_empty());
}

#[test]
fn a_completed_field_name_searches_that_field_and_keeps_the_other_terms() {
    let names = [
        "Amount",
        "invoices from",
        "due",
        "list",
        "title",
        "a.b",
        "(x",
        "x)",
        "-y",
        "#z",
        "<q",
        "not",
        "or",
        "10",
        "é ü",
    ];
    let mut tasks: Vec<Task> = Vec::new();
    for (i, name) in names.iter().enumerate() {
        tasks.push(task(&format!("{i}"), "p1", &[(name, "value")]));
        tasks.push(task(&format!("{i}-other"), "b1", &[(name, "value")]));
    }
    let s = snap(&[("p1", "Personal"), ("b1", "Bills")], tasks);
    for (i, name) in names.iter().enumerate() {
        for marked in ["list:p1 field.|", "list:p1 not is:done has:|"] {
            let c = offered(marked, &s).unwrap();
            let is_name = |shown: &str| {
                let shown = shown.trim_end_matches(" 2").trim_end_matches(':');
                shown.trim_matches('"') == *name
            };
            let choice = c.choices.iter().find(|c| is_name(&c.shown));
            let choice = choice.unwrap_or_else(|| panic!("{marked} {name}: {:?}", c.choices));
            let mut query = marked.replacen('|', "", 1);
            query.replace_range(c.at.clone(), &choice.written);
            if query.ends_with(':') {
                query.push_str("value");
            }
            assert_eq!(uids(&s, &query), [format!("{i}")], "{query}");
        }
    }
    // The same from a bare word.
    for (i, name) in names
        .iter()
        .enumerate()
        .filter(|(_, n)| n.starts_with(char::is_alphabetic))
    {
        let start: String = name.chars().take(1).collect();
        let marked = format!("list:p1 {start}|");
        let c = offered(&marked, &s).unwrap();
        let hit = c.choices.iter().any(|choice| {
            let mut query = marked.replacen('|', "", 1);
            query.replace_range(c.at.clone(), &format!("{}value", choice.written));
            search::parse(&query, &s, today()).is_ok() && uids(&s, &query) == [format!("{i}")]
        });
        assert!(hit, "{name}: {:?}", c.choices);
    }
}

#[test]
fn names_that_cannot_be_typed_are_left_out() {
    let s = snap(
        &[("p1", "Personal")],
        vec![task(
            "a",
            "p1",
            &[("a\tb", "x"), ("  ", "x"), ("", "x"), ("ab\"c", "x")],
        )],
    );
    for name in shown("has:|", &s) {
        assert!(!name.contains('\t') && name.trim() != "0", "{name:?}");
    }
}

#[test]
fn tags_are_offered_as_before() {
    let mut t = task("a", "p1", &[]);
    t.tags = vec!["pay later".into(), "paid".into(), "none".into()];
    let s = snap(&[("p1", "Personal")], vec![t]);
    assert_eq!(shown("#pa|", &s), ["#paid 1", "#\"pay later\" 1"]);
    assert!(!offered("#|", &s).unwrap().typed);
    assert_eq!(completed("#pay|", &s), "#\"pay later\"");
    assert!(offered("#paid|", &s).is_none());
    assert!(offered("tag:none|", &s).is_none());
    assert_eq!(completed("tag:non|", &s), "tag:\"none\"");
}

/// Every text of up to four of these pieces, with the cursor at every place: reading ends, and
/// what is written is not offered again as a part of itself.
#[test]
fn a_completion_is_whole_in_any_text() {
    let s = sample();
    let pieces = [
        "\"", "li", " ", "not ", "x: ", "-", "(", ")", "\\", "é", "list:", "is:", "due:", "<",
        "has:", "field.", "am",
    ];
    let mut texts = vec![String::new()];
    let mut last = texts.clone();
    for _ in 0..3 {
        last = last
            .iter()
            .flat_map(|t| pieces.iter().map(move |p| format!("{t}{p}")))
            .collect();
        texts.extend(last.iter().cloned());
    }
    for text in &texts {
        for caret in (0..=text.len()).filter(|&i| text.is_char_boundary(i)) {
            let Some(c) = completion_at(text, caret, &s, today()) else {
                continue;
            };
            assert!(!c.choices.is_empty(), "{text:?}");
            let written = &c.choices[0].written;
            let mut done = text.clone();
            done.replace_range(c.at.clone(), written);
            let end = c.at.start + written.len();
            let again = completion_at(&done, end, &s, today());
            assert!(
                again.is_none_or(|a| !a.typed),
                "{text:?} at {caret} → {done:?}"
            );
        }
    }
}
