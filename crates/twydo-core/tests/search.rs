//! The search query: how it is read and what it finds. All content is synthetic.

use std::path::PathBuf;

use chrono::{DateTime, NaiveDate, NaiveDateTime, TimeZone, Utc};
use chrono_tz::America::New_York;
use chrono_tz::Tz;

use twydo_core::config::{Config, ListPrefs};
use twydo_core::ical::value::IcalDateTime;
use twydo_core::model::tags::shown as shown_tag;
use twydo_core::model::{CustomField, Per, Status, Task, Unclear};
use twydo_core::search::{self, Query};
use twydo_core::vdir::{Collection, LoadReport};
use twydo_core::views::{
    Counts, DateGroup, Expansion, NEXT_7_DAYS, SidebarEntry, Snapshot, View, build_search,
    build_view, counts, search_child_places, sidebar, view_name,
};

fn date(s: &str) -> NaiveDate {
    NaiveDate::parse_from_str(s, "%Y-%m-%d").unwrap()
}

/// Wed 2026-11-04.
fn today() -> NaiveDate {
    date("2026-11-04")
}

fn now() -> DateTime<Tz> {
    New_York
        .from_local_datetime(&today().and_hms_opt(10, 0, 0).unwrap())
        .unwrap()
}

fn task(uid: &str) -> Task {
    Task {
        uid: uid.to_string(),
        collection: "home".to_string(),
        path: PathBuf::from(format!("home/{uid}.ics")),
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
        fields: Vec::new(),
        occurrence: None,
        tags: Vec::new(),
    }
}

fn titled(uid: &str, title: &str) -> Task {
    Task {
        summary: title.to_string(),
        ..task(uid)
    }
}

fn field(name: &str, value: &str) -> CustomField {
    CustomField {
        name: name.to_string(),
        value: Some(value.to_string()),
        per: Some(Per::Series),
        unclear: None,
    }
}

fn unreadable(name: &str) -> CustomField {
    CustomField {
        name: name.to_string(),
        value: None,
        per: None,
        unclear: Some(Unclear::Kind),
    }
}

fn with_fields(uid: &str, fields: Vec<CustomField>) -> Task {
    Task {
        fields,
        ..task(uid)
    }
}

fn due(uid: &str, day: &str) -> Task {
    Task {
        due: Some(IcalDateTime::Date(date(day))),
        ..task(uid)
    }
}

fn list(id: &str, name: Option<&str>) -> Collection {
    Collection {
        id: id.to_string(),
        path: PathBuf::from(id),
        display_name: name.map(str::to_string),
        color: None,
        order: None,
    }
}

fn snap_of(tasks: Vec<Task>, lists: Vec<Collection>) -> Snapshot {
    let mut config = Config::with_vdir(PathBuf::from("/nonexistent"));
    config.timezone = Some("America/New_York".to_string());
    for (id, archived, hidden) in [("old", true, false), ("secret", false, true)] {
        let prefs = ListPrefs {
            archived,
            hidden,
            ..ListPrefs::default()
        };
        config.lists.insert(id.to_string(), prefs);
    }
    let report = LoadReport {
        tasks,
        collections: lists,
        ..LoadReport::default()
    };
    Snapshot::new(report, config)
}

fn snap(tasks: Vec<Task>) -> Snapshot {
    snap_of(
        tasks,
        vec![
            list("home", Some("Home")),
            list("bills", Some("Home bills")),
            list("old", None),
            list("secret", None),
        ],
    )
}

fn parsed(s: &Snapshot, text: &str) -> Query {
    search::parse(text, s, today())
        .unwrap_or_else(|e| panic!("{text}: {e}"))
        .unwrap_or_else(|| panic!("{text}: empty"))
}

fn found(s: &Snapshot, text: &str) -> Vec<String> {
    let hits = parsed(s, text).hits(s);
    let uids: Vec<String> = (0..s.tasks.len())
        .filter(|&i| hits.contains(i))
        .map(|i| s.tasks[i].uid.clone())
        .collect();
    assert_eq!(hits.len(), uids.len());
    assert_eq!(hits.is_empty(), uids.is_empty());
    uids
}

fn error(s: &Snapshot, text: &str) -> String {
    match search::parse(text, s, today()) {
        Err(e) => e,
        Ok(q) => panic!("{text}: read as {q:?}"),
    }
}

#[test]
fn an_empty_query_is_no_query() {
    let s = snap(vec![]);
    for text in ["", "   ", "\t \n"] {
        assert!(search::parse(text, &s, today()).unwrap().is_none());
    }
}

#[test]
fn terms_all_must_match() {
    let s = snap(vec![
        titled("title", "pay rent"),
        Task {
            description: Some("pay the rent".to_string()),
            ..task("notes")
        },
        with_fields("fields", vec![field("Payee", "payee rent")]),
        titled("half", "pay water"),
    ]);
    assert_eq!(found(&s, "pay rent"), ["title", "notes", "fields"]);
    assert_eq!(found(&s, "\"pay rent\""), ["title"]);
    assert_eq!(found(&s, "payee: rent  pay"), ["fields"]);
    assert_eq!(found(&s, "payee"), ["fields"], "values, not names");
}

#[test]
fn capital_in_text_makes_the_whole_query_sensitive() {
    let s = snap(vec![
        with_fields("upper", vec![field("supplier", "Company1")]),
        titled("lower", "pay company1"),
        with_fields("both", vec![field("supplier", "Company1 Pay")]),
    ]);
    assert_eq!(found(&s, "company1"), ["upper", "lower", "both"]);
    assert_eq!(found(&s, "Company1"), ["upper", "both"]);
    assert_eq!(found(&s, "Company1 pay"), Vec::<String>::new());
    assert_eq!(found(&s, "supplier: Company1 pay"), Vec::<String>::new());
    assert_eq!(found(&s, "supplier: company1 Pay"), Vec::<String>::new());
    assert_eq!(found(&s, "supplier: company1 pay"), ["both"]);
    assert_eq!(found(&s, "not Pay company1"), ["lower"]);
}

#[test]
fn capitals_in_names_do_not_count() {
    let mut t = titled("a", "Gas");
    t.fields = vec![field("supplier", "Company1")];
    let s = snap(vec![t]);
    for text in [
        "SUPPLIER: company1 gas",
        "has:Supplier gas",
        "list:HOME gas",
        "IS:OPEN gas",
        "due:NONE gas",
        "Field.Supplier: company1 gas",
        "NOT is:done gas",
    ] {
        assert_eq!(found(&s, text), ["a"], "{text}");
    }
}

#[test]
fn accents_count() {
    let s = snap(vec![titled("a", "Łódź żółć"), titled("b", "lodz zolc")]);
    assert_eq!(found(&s, "łódź"), ["a"]);
    assert_eq!(found(&s, "lodz"), ["b"]);
    assert_eq!(found(&s, "Łódź"), ["a"]);
    assert_eq!(found(&s, "ŁÓDŹ"), Vec::<String>::new());
}

#[test]
fn not_applies_to_the_next_term() {
    let s = snap(vec![
        titled("a", "pay rent"),
        titled("b", "collect rent"),
        titled("c", "pay water"),
        titled("d", "not now"),
    ]);
    assert_eq!(found(&s, "not pay rent"), ["b"]);
    assert_eq!(found(&s, "rent NoT pay"), ["b"]);
    assert_eq!(found(&s, "\"not\""), ["d"]);
    assert_eq!(found(&s, "not \"not\" water"), ["c"]);
}

#[test]
fn not_works_before_every_kind_of_term() {
    let mut a = due("a", "2026-11-05");
    a.fields = vec![field("amount", "5")];
    a.status = Status::Completed;
    a.rrule = Some("FREQ=MONTHLY".to_string());
    let mut b = task("b");
    b.collection = "bills".to_string();
    let s = snap(vec![a, b]);
    for text in [
        "not a",
        "not \"a\"",
        "not amount: 5",
        "not field.amount:5",
        "not \"amount\": 5",
        "not has:amount",
        "not is:done",
        "not is:repeating",
        "not list:home",
        "not due:tomorrow",
        "not due:<7d",
    ] {
        assert_eq!(found(&s, text), ["b"], "{text}");
    }
    assert_eq!(found(&s, "not due:none"), ["a"]);
}

#[test]
fn not_has_finds_missing_and_empty_values() {
    let s = snap(vec![
        task("missing"),
        with_fields("empty", vec![field("Amount", "")]),
        with_fields("spaces", vec![field("Amount", "  ")]),
        with_fields("set", vec![field("Amount", "5")]),
    ]);
    assert_eq!(found(&s, "has:amount"), ["set"]);
    assert_eq!(found(&s, "not has:amount"), ["missing", "empty", "spaces"]);
    assert_eq!(found(&s, "not amount: 5"), ["missing", "empty", "spaces"]);
    // A value of only spaces is no value, for text too.
    assert_eq!(found(&s, "amount: \" \""), Vec::<String>::new());
}

#[test]
fn unknown_kind_counts_as_a_value() {
    let s = snap(vec![
        with_fields("unreadable", vec![unreadable("Amount")]),
        task("none"),
    ]);
    assert_eq!(found(&s, "has:amount"), ["unreadable"]);
    assert_eq!(found(&s, "not has:amount"), ["none"]);
    assert_eq!(found(&s, "amount: 5"), Vec::<String>::new());
}

#[test]
fn duplicate_names_match_either() {
    let s = snap(vec![with_fields(
        "a",
        vec![field("Amount", "5"), field("amount ", "7")],
    )]);
    assert_eq!(found(&s, "amount: 5"), ["a"]);
    assert_eq!(found(&s, "amount: 7"), ["a"]);
}

#[test]
fn one_empty_duplicate_does_not_hide_a_value() {
    let s = snap(vec![with_fields(
        "a",
        vec![field("Amount", ""), field("amount", "7")],
    )]);
    assert_eq!(found(&s, "has:amount"), ["a"]);
    assert_eq!(found(&s, "amount: 7"), ["a"]);
}

#[test]
fn field_values_are_parts_and_names_are_whole() {
    let s = snap(vec![with_fields(
        "a",
        vec![field("supplier", "Company1"), field("invoices from", "x@")],
    )]);
    assert_eq!(found(&s, "supplier: comp"), ["a"]);
    assert_eq!(found(&s, "supp: comp"), Vec::<String>::new());
    assert_eq!(found(&s, "\"invoices from\": x@"), ["a"]);
    assert_eq!(found(&s, "field.\"Invoices From\":x@"), ["a"]);
    assert_eq!(found(&s, "has:\"invoices from\""), ["a"]);
}

#[test]
fn a_blank_field_name_matches_nothing() {
    let s = snap(vec![with_fields("a", vec![field("", "x")])]);
    assert_eq!(found(&s, "\" \": x"), Vec::<String>::new());
    assert_eq!(found(&s, "x"), ["a"]);
    assert_eq!(error(&s, "has:\" \""), "has: needs a field name");
}

#[test]
fn field_prefix_reaches_a_field_named_due() {
    let s = snap(vec![
        with_fields("a", vec![field("due", "soon"), field("is", "open")]),
        task("b"),
    ]);
    assert_eq!(found(&s, "field.due: soon"), ["a"]);
    assert_eq!(found(&s, "\"due\": soon"), ["a"]);
    assert_eq!(found(&s, "FIELD.IS:open"), ["a"]);
    assert_eq!(found(&s, "has:due"), ["a"]);
}

#[test]
fn escaped_quote_and_backslash() {
    let s = snap(vec![
        titled("quote", "a \"b\" c"),
        titled("slash", r"a\b"),
        titled("two", r"a\\b"),
        titled("pipe", "5\"pipe"),
    ]);
    assert_eq!(found(&s, r#""a \"b\"""#), ["quote"]);
    assert_eq!(found(&s, r#""a\\b""#), ["slash"]);
    assert_eq!(found(&s, r#""a\b""#), ["slash"]);
    assert_eq!(found(&s, r"a\b"), ["slash"]);
    assert_eq!(found(&s, r"a\\b"), ["two"]);
    assert_eq!(found(&s, "5\"pipe"), ["pipe"]);
}

#[test]
fn status_and_repeating() {
    let mut done = task("done");
    done.status = Status::Completed;
    let mut cancelled = task("cancelled");
    cancelled.status = Status::Cancelled;
    let mut repeating = task("repeating");
    repeating.rrule = Some("FREQ=SECONDLY".to_string());
    let s = snap(vec![done, cancelled, repeating]);
    assert_eq!(found(&s, "is:done"), ["done"]);
    assert_eq!(found(&s, "is:cancelled"), ["cancelled"]);
    assert_eq!(found(&s, "is:open"), ["repeating"]);
    assert_eq!(found(&s, "is:\"Repeating\""), ["repeating"]);
}

#[test]
fn due_compares_days() {
    let s = snap(vec![
        due("past", "2026-10-01"),
        due("today", "2026-11-04"),
        due("fri", "2026-11-06"),
        due("later", "2026-12-01"),
        task("none"),
    ]);
    assert_eq!(found(&s, "due:today"), ["today"]);
    assert_eq!(found(&s, "due:TODAY"), ["today"]);
    assert_eq!(found(&s, "due:fri"), ["fri"]);
    assert_eq!(found(&s, "due:\"<fri\""), ["past", "today"]);
    assert_eq!(found(&s, "due:<=fri"), ["past", "today", "fri"]);
    assert_eq!(found(&s, "due:>today"), ["fri", "later"]);
    assert_eq!(found(&s, "due:>=2026-12-01"), ["later"]);
    assert_eq!(found(&s, "due:none"), ["none"]);
    // `due:` takes one day word; what follows is another term.
    assert_eq!(found(&s, "due:today today"), ["today"]);
    assert_eq!(found(&s, "due:today 5pm"), Vec::<String>::new());
}

#[test]
fn due_window_equals_next_seven_days() {
    let mut tasks = vec![
        due("overdue", "2026-10-01"),
        due("today", "2026-11-04"),
        due("six", "2026-11-10"),
        due("seven", "2026-11-11"),
        task("undated"),
    ];
    let mut late = task("late");
    // 22:00 on the sixth day in New York.
    late.due = Some(IcalDateTime::Utc(
        Utc.with_ymd_and_hms(2026, 11, 11, 3, 0, 0).unwrap(),
    ));
    tasks.push(late);
    let s = snap(tasks);
    let view = build_view(&s, &NEXT_7_DAYS, now(), &Expansion::default());
    let mut listed: Vec<String> = view
        .groups
        .iter()
        .flat_map(|(_, rows)| rows.iter().map(|r| s.tasks[r.task].uid.clone()))
        .collect();
    listed.sort();
    let mut searched = found(&s, "due:<7d");
    searched.sort();
    assert_eq!(searched, listed);
    assert_eq!(searched, ["late", "overdue", "six", "today"]);
}

#[test]
fn due_uses_the_moved_occurrence_and_the_configured_zone() {
    let mut moved = due("moved", "2026-11-20");
    moved.series_due = Some(IcalDateTime::Date(date("2026-11-05")));
    let mut zoned = task("zoned");
    // 00:30 on the 6th in Warsaw is still the 5th in New York.
    zoned.due = Some(IcalDateTime::Zoned {
        local: NaiveDateTime::parse_from_str("2026-11-06 00:30", "%Y-%m-%d %H:%M").unwrap(),
        tzid: "Europe/Warsaw".to_string(),
    });
    let s = snap(vec![moved, zoned]);
    assert_eq!(found(&s, "due:2026-11-20"), ["moved"]);
    assert_eq!(found(&s, "due:2026-11-05"), ["zoned"]);
}

#[test]
fn list_is_the_whole_id_or_name() {
    let mut a = task("a");
    a.collection = "bills".to_string();
    let mut b = task("b");
    b.collection = "old".to_string();
    let s = snap(vec![a, b, task("c")]);
    assert_eq!(found(&s, "list:\"home BILLS\""), ["a"]);
    assert_eq!(found(&s, "list:Bills"), ["a"]);
    // A list without a name is called by its id.
    assert_eq!(found(&s, "list:old"), ["b"]);
    assert_eq!(found(&s, "list:home"), ["c"]);
    assert_eq!(error(&s, "list:hom"), "unknown list: hom");
}

#[test]
fn list_id_wins_over_a_name() {
    let mut a = task("a");
    a.collection = "x".to_string();
    let mut b = task("b");
    b.collection = "y".to_string();
    let s = snap_of(vec![a, b], vec![list("x", Some("y")), list("y", None)]);
    assert_eq!(found(&s, "list:y"), ["b"]);
}

#[test]
fn equal_list_names_are_an_error() {
    let s = snap_of(
        vec![],
        vec![
            list("a1", Some("Bills")),
            list("a2", Some("bills")),
            list("Dup", None),
            list("dup", None),
        ],
    );
    assert_eq!(
        error(&s, "list:bills"),
        "several lists are named bills; use the id"
    );
    assert_eq!(error(&s, "list:dup"), "several lists have the id dup");
}

#[test]
fn hidden_archived_old_and_cancelled_are_found() {
    let mut old = due("archived", "2026-11-05");
    old.fields = vec![field("amount", "5")];
    old.collection = "old".to_string();
    let mut secret = due("hidden", "2026-11-05");
    secret.fields = vec![field("amount", "5")];
    secret.collection = "secret".to_string();
    let mut done = task("done");
    done.status = Status::Completed;
    done.completed = Some(IcalDateTime::Date(date("2001-01-01")));
    let mut cancelled = task("cancelled");
    cancelled.status = Status::Cancelled;
    let mut child = task("child");
    child.parent = Some("done".to_string());
    let tasks = vec![old, secret, done, cancelled, child];
    let all: Vec<String> = tasks.iter().map(|t| t.uid.clone()).collect();
    let s = snap(tasks);
    assert_eq!(found(&s, "not nothing"), all);
    for text in ["due:tomorrow", "due:<7d", "amount: 5", "has:amount"] {
        assert_eq!(found(&s, text), ["archived", "hidden"], "{text}");
    }
}

#[test]
fn notice_names_each_unknown_field() {
    let s = snap(vec![with_fields("a", vec![field("Amount", "")])]);
    let notices = |text: &str| parsed(&s, text).notices().to_vec();
    assert!(notices("amount: 5 has:AMOUNT gas").is_empty());
    assert_eq!(
        notices("suplier: x not has:vat suplier: y has:Suplier"),
        [
            "no task has a field named \"suplier\"",
            "no task has a field named \"vat\"",
        ]
    );
    assert_eq!(
        notices("10:30"),
        ["no task has a field named \"10\"; write \"10:30\" to search for the text"]
    );
    assert_eq!(
        notices("field.x:y"),
        ["no task has a field named \"x\""],
        "the prefix already says it is a field"
    );
}

#[test]
fn mistakes_say_what_to_write() {
    let s = snap_of(
        vec![],
        vec![list("a", Some("bills")), list("b", Some("bills"))],
    );
    let brackets = "brackets are not supported yet; quote the text";
    let compare = "only due can be compared; quote the value to search for the text";
    let quote = "; quote the value if you mean it";
    let needs = "supplier: needs a value; use has:supplier for any value";
    let cases: Vec<(&str, String)> = vec![
        // §4.3
        ("due:<banana", "can't read date \"banana\"".into()),
        ("due<7d", "write due:<7d".into()),
        ("-is:done", "write not is:done, or quote the text".into()),
        ("-paid", "write not paid, or quote the text".into()),
        ("no:amount", "write not has:amount".into()),
        (
            "-\"pay rent\"",
            "write not \"pay rent\", or quote the text".into(),
        ),
        (
            "-#\"pay later\"",
            "write not #\"pay later\", or quote the text".into(),
        ),
        (
            "-tag:\"a b\"",
            "write not tag:\"a b\", or quote the text".into(),
        ),
        (
            "-field:\"a b\"",
            "write not field:\"a b\", or quote the text".into(),
        ),
        (
            "-field.due:\"a b\"",
            "write not field.due:\"a b\", or quote the text".into(),
        ),
        (
            "is:late",
            "unknown is:late; use open, done, cancelled or repeating".into(),
        ),
        ("list:nope", "unknown list: nope".into()),
        (
            "list:bills",
            "several lists are named bills; use the id".into(),
        ),
        ("\"\"", "nothing between the quotes".into()),
        ("has:\"\"", "nothing between the quotes".into()),
        ("not not x", "write a single not".into()),
        ("supplier:", needs.into()),
        ("supplier:   ", needs.into()),
        ("supplier: is:open", format!("{needs}{quote}")),
        ("supplier: not x", format!("{needs}{quote}")),
        ("supplier: 10:30", format!("{needs}{quote}")),
        ("x not", "not needs something after it".into()),
        ("\"open", "missing closing \"".into()),
        ("supplier: \"open", "missing closing \"".into()),
        ("field.\"open: x", "missing closing \"".into()),
        // §4.4
        (
            "or",
            "\"or\" is not supported yet; quote it to search for the word".into(),
        ),
        (
            "a AND b",
            "\"AND\" is not supported yet; quote it to search for the word".into(),
        ),
        ("(", brackets.into()),
        ("(a", brackets.into()),
        ("b)", brackets.into()),
        ("supplier:(a", brackets.into()),
        ("supplier: a)", brackets.into()),
        ("amount:>100", compare.into()),
        ("amount: <100", compare.into()),
        ("amount:=1", compare.into()),
        (
            "title:x",
            "title: is reserved; use field.title: for a custom field".into(),
        ),
        (
            "notes:x",
            "notes: is reserved; use field.notes: for a custom field".into(),
        ),
        (
            "start:",
            "start: is reserved; use field.start: for a custom field".into(),
        ),
        (
            "completed:x",
            "completed: is reserved; use field.completed: for a custom field".into(),
        ),
        (
            "created:x",
            "created: is reserved; use field.created: for a custom field".into(),
        ),
        (
            "repeat:x",
            "repeat: is reserved; use field.repeat: for a custom field".into(),
        ),
        (
            "parent:x",
            "parent: is reserved; use field.parent: for a custom field".into(),
        ),
        // The same patterns for the other words.
        ("due>=fri", "write due:>=fri".into()),
        ("DUE=fri", "write due:fri".into()),
        ("due<", "write due:<7d".into()),
        ("due>", "write due:>today".into()),
        ("due>=", "write due:>today".into()),
        ("due<7d)", "write due:<7d".into()),
        // A built-in filter's value is kept for grouping too.
        ("has:x)", brackets.into()),
        ("has:(a", brackets.into()),
        ("list:a)", brackets.into()),
        ("list:(a", brackets.into()),
        ("is:open)", brackets.into()),
        ("is:(open", brackets.into()),
        ("due:<7d)", brackets.into()),
        ("due:(today", brackets.into()),
        // What is suggested can be typed as it stands.
        (
            "supplier):",
            "supplier): needs a value; use has:\"supplier)\" for any value".into(),
        ),
        ("no:x)", "write not has:\"x)\"".into()),
        ("no:(x", "write not has:\"(x\"".into()),
        ("-paid)", "write not \"paid)\", or quote the text".into()),
        (
            "no: \"invoices from\"",
            "write not has:\"invoices from\"".into(),
        ),
        ("no:", "write not has:amount".into()),
        ("field.:", "field. needs a name".into()),
        ("field.: x", "field. needs a name".into()),
        (
            "\"invoices from\":",
            "\"invoices from\": needs a value; use has:\"invoices from\" for any value".into(),
        ),
        (
            "field.due: or",
            format!("field.due: needs a value; use has:due for any value{quote}"),
        ),
        (
            "is:",
            "is: needs a value right after the colon; use open, done, cancelled or repeating"
                .into(),
        ),
        (
            "has: amount",
            "has: needs a field name right after the colon".into(),
        ),
        (
            "list:",
            "list: needs a list name or id right after the colon".into(),
        ),
        (
            "due: today",
            "due: needs a date or none right after the colon".into(),
        ),
        (
            "due:<",
            "due: needs a date or none right after the colon".into(),
        ),
        ("due:<none", "can't read date \"none\"".into()),
        ("due:=fri", "can't read date \"=fri\"".into()),
        ("due:\"today 5pm\"", "can't read date \"today 5pm\"".into()),
    ];
    for (text, message) in cases {
        assert_eq!(error(&s, text), message, "{text}");
    }
}

#[test]
fn a_long_word_is_cut_short_in_a_message() {
    let s = snap(vec![]);
    let long = "é".repeat(500);
    let cut = format!("{}…", "é".repeat(39));
    assert_eq!(
        error(&s, &format!("list:{long}")),
        format!("unknown list: {cut}")
    );
    assert_eq!(error(&s, "list:\"a\nb\""), "unknown list: a b");
}

#[test]
fn quoted_reserved_words_are_text() {
    let words = [
        "#invoice",
        "or",
        "and",
        "not",
        "(",
        "(a",
        "b)",
        "amount:>100",
        "start:",
        "title:x",
        "notes:x",
        "completed:x",
        "created:x",
        "repeat:x",
        "parent:x",
        "tag:x",
        "due<7d",
        "-paid",
        "no:amount",
        "is:late",
    ];
    let s = snap(words.iter().map(|w| titled(w, w)).collect());
    for w in words {
        let hits = found(&s, &format!("\"{w}\""));
        assert!(hits.contains(&w.to_string()), "{w}: {hits:?}");
    }
}

#[test]
fn a_quoted_filter_value_may_hold_brackets() {
    let mut a = with_fields("a", vec![field("x)", "1"), field("(a", "2")]);
    a.collection = "p".to_string();
    let s = snap_of(vec![a], vec![list("p", Some("a)"))]);
    for text in [
        "has:\"x)\"",
        "has:\"(a\"",
        "list:\"a)\"",
        "not has:\"y)\"",
        "not \"paid)\"",
    ] {
        assert_eq!(found(&s, text), ["a"], "{text}");
    }
    assert_eq!(error(&s, "list:\"(a\""), "unknown list: (a");
    assert_eq!(
        error(&s, "is:\"open)\""),
        "unknown is:open); use open, done, cancelled or repeating"
    );
    assert_eq!(error(&s, "due:\"<7d)\""), "can't read date \"7d)\"");
}

#[test]
fn terms_are_read_as_documented() {
    let s = snap(vec![
        with_fields("dotted", vec![field("field.x", "y")]),
        with_fields("a:b", vec![field("a:b", "x")]),
        with_fields("tag", vec![field("#tag", "x")]),
        with_fields("or", vec![field("supplier", "or")]),
        with_fields("is", vec![field("supplier", "is:open")]),
        with_fields("hash", vec![field("supplier", "#12")]),
        with_fields("quoted", vec![field("amount", ">100")]),
        with_fields("due", vec![field("due", "x")]),
        titled("pipe", "5\"pipe a(b pay#rent a)or(b field.x"),
    ]);
    for (text, want) in [
        ("field.field.x: y", "dotted"),
        ("\"field.x\": y", "dotted"),
        ("field.\"a:b\": x", "a:b"),
        ("field.#tag:x", "tag"),
        ("supplier:or", "or"),
        ("supplier: \"or\"", "or"),
        ("supplier:is:open", "is"),
        ("supplier:#12", "hash"),
        ("amount:\">100\"", "quoted"),
        ("\"due\": x", "due"),
        ("5\"pipe", "pipe"),
        ("a(b", "pipe"),
        ("pay#rent", "pipe"),
        ("a)or(b", "pipe"),
        ("field.x", "pipe"),
    ] {
        assert_eq!(found(&s, text), [want], "{text}");
    }
    let needs = "supplier: needs a value; use has:supplier for any value; \
                 quote the value if you mean it";
    let brackets = "brackets are not supported yet; quote the text";
    let compare = "only due can be compared; quote the value to search for the text";
    let or = "\"or\" is not supported yet; quote it to search for the word";
    for (text, message) in [
        ("supplier: or", needs),
        ("supplier: AND", needs),
        ("supplier: not", needs),
        ("supplier: is:open", needs),
        ("supplier: foo:bar", needs),
        ("amount:>100", compare),
        ("amount: >100", compare),
        ("supplier:(a", brackets),
        ("supplier:a)", brackets),
        // Whatever follows a closing quote is a new term.
        ("supplier:\"a\"or", or),
        ("\"a\"or", or),
    ] {
        assert_eq!(error(&s, text), message, "{text}");
    }
    // A word that only starts with a colon is text.
    assert_eq!(found(&s, ":open"), ["is"]);
    assert_eq!(found(&s, "due:today 5pm"), Vec::<String>::new());
}

#[test]
fn odd_input_never_panics() {
    let s = snap(vec![with_fields("a", vec![field("supplier", "x")])]);
    let mut texts: Vec<String> = [
        "has:\"invoices from\" not has:amount is:open",
        "supplier: Company1 due:<=fri list:\"Home bills\"",
        "field.\"a:b\": \"c \\\" d\\\\\" NOT due:>=2026-12-01",
        "due<7d -is:done no:amount #tag (a or b)",
        "#\"a b\" not tag:none tag:\"c\" #İ #a,b",
        "łódź 💸: 💸 é\u{301}: e\u{301} \u{0}: \u{7}\u{1b}[31m",
        "due:99999999999999999999d due:4294967295m due:4294967295y due:4294967295w",
        "due:4294967295d due:+262143-12-31 due:0th due:<é due:5é",
        "fielé.x: due€ fiel💸: ab€<",
    ]
    .iter()
    .map(|t| t.to_string())
    .collect();
    for one in [
        "\"", "\"\"", ":", "::", ":\"", "\"\":", "\\", "\"\\", "\"\\\"", "-", "--", "(", ")", "#",
        "#\"", "#\"\"", "tag:", "tag:\"", "<", "=", "not", "field.", "field.\"", "field.:", "due:",
        "due<", "is:\"", "💸", "\u{301}", "\u{a0}", "\u{2028}", "İ:İ",
    ] {
        for prefix in [
            "",
            "a ",
            "not ",
            "supplier:",
            "supplier: ",
            "field.",
            "due:",
            "has:",
        ] {
            texts.push(format!("{prefix}{one}"));
            texts.push(format!("{one}{prefix}"));
        }
    }
    for text in &texts {
        let ends = text.char_indices().map(|(i, _)| i).chain([text.len()]);
        for end in ends {
            if let Ok(Some(q)) = search::parse(&text[..end], &s, today()) {
                q.hits(&s);
            }
        }
    }
}

#[test]
fn thousands_of_tasks_and_a_long_query() {
    let s = snap((0..3000).map(|i| task(&format!("t{i}"))).collect());
    let text = "t1 ".repeat(20);
    assert_eq!(found(&s, &text).len(), 1111);
}

// ---------- tags ----------

fn tagged(uid: &str, tags: &[&str]) -> Task {
    Task {
        tags: tags.iter().map(|t| t.to_string()).collect(),
        ..task(uid)
    }
}

#[test]
fn tag_terms_match_whole_names() {
    let s = snap(vec![
        tagged("one", &["invoice"]),
        tagged("two", &["Pay later", "invoice"]),
        tagged("longer", &["invoices"]),
        tagged("odd", &["a:b", "tag:x", "a,b", "#x", "none"]),
        titled("text", "invoice"),
    ]);
    for (text, want) in [
        ("#invoice", &["one", "two"][..]),
        ("tag:invoice", &["one", "two"]),
        ("TAG:INVOICE", &["one", "two"]),
        ("#\"pay later\"", &["two"]),
        ("tag:\"pay later\"", &["two"]),
        ("#invoice #\"pay later\"", &["two"]),
        // Whatever follows a closing quote is a new term.
        ("#\"pay later\"#invoice", &["two"]),
        ("tag:\"pay later\"#invoice", &["two"]),
        ("#invoic", &[]),
        ("#a:b", &["odd"]),
        ("#tag:x", &["odd"]),
        ("#a,b", &["odd"]),
        ("##x", &["odd"]),
        ("tag:#x", &["odd"]),
        ("#x", &[]),
        // Plain words do not look at tags.
        ("later", &[]),
        ("invoice", &["text"]),
    ] {
        assert_eq!(found(&s, text), want, "{text}");
    }
}

#[test]
fn quoted_none_is_a_name() {
    let s = snap(vec![
        tagged("none", &["None"]),
        tagged("other", &["x"]),
        task("bare"),
    ]);
    assert_eq!(found(&s, "tag:none"), ["bare"]);
    assert_eq!(found(&s, "Tag:NONE"), ["bare"]);
    assert_eq!(found(&s, "#none"), ["none"]);
    assert_eq!(found(&s, "tag:\"none\""), ["none"]);
    assert_eq!(found(&s, "not tag:none"), ["none", "other"]);
    assert!(parsed(&s, "tag:none").notices().is_empty());
    assert!(parsed(&snap(vec![]), "tag:none").notices().is_empty());
}

#[test]
fn capital_in_a_tag_does_not_count() {
    let mut a = titled("a", "pay Rent");
    a.tags = vec!["pay".to_string(), "Łódź".to_string()];
    let s = snap(vec![a]);
    for text in [
        "#PAY rent",
        "tag:Pay rent",
        "#\"PAY\" rent",
        "#łódź",
        "#ŁÓDŹ rent",
    ] {
        assert_eq!(found(&s, text), ["a"], "{text}");
    }
    assert_eq!(found(&s, "#pay RENT"), Vec::<String>::new());
    // Accents count.
    assert_eq!(found(&s, "#lodz"), Vec::<String>::new());
}

#[test]
fn not_before_tag_terms() {
    let s = snap(vec![tagged("a", &["x y"]), tagged("b", &["z"]), task("c")]);
    assert_eq!(found(&s, "not #z"), ["a", "c"]);
    assert_eq!(found(&s, "not tag:z"), ["a", "c"]);
    assert_eq!(found(&s, "not #\"x y\""), ["b", "c"]);
    assert_eq!(found(&s, "not #z not tag:none"), ["a"]);
}

#[test]
fn unknown_tag_is_a_notice() {
    let s = snap(vec![tagged("a", &["Home"])]);
    let notices = |text: &str| parsed(&s, text).notices().to_vec();
    assert!(notices("#HOME tag:home").is_empty());
    assert_eq!(
        notices("#Vat suplier: x not tag:vat #\"a \\\"b\" has:vat"),
        [
            "no task has a tag named \"Vat\"",
            "no task has a field named \"suplier\"",
            "no task has a tag named \"a \\\"b\"",
            "no task has a field named \"vat\"",
        ]
    );
    let long = format!("#{}", "é".repeat(500));
    assert_eq!(
        notices(&long),
        [format!("no task has a tag named \"{}…\"", "é".repeat(39))]
    );
    assert_eq!(
        notices("not has:Tag"),
        ["no task has a field named \"Tag\"; write not tag:none for tasks with tags"]
    );
    assert_eq!(
        notices("field.tag:x has:tag"),
        ["no task has a field named \"tag\"; write not tag:none for tasks with tags"]
    );
    assert_eq!(
        notices("field.tag:x"),
        ["no task has a field named \"tag\""]
    );
    let with_field = snap(vec![with_fields("f", vec![field("tag", "x")])]);
    assert!(parsed(&with_field, "has:tag").notices().is_empty());
}

#[test]
fn tag_mistakes_say_what_to_write() {
    let s = snap(vec![]);
    let brackets = "brackets are not supported yet; quote the text";
    let needs = "tag: needs a tag name or none right after the colon";
    let empty = "nothing between the quotes";
    for (text, message) in [
        ("#", "# needs a tag name"),
        ("# invoice", "# needs a tag name"),
        ("not #", "# needs a tag name"),
        ("tag:", needs),
        ("tag: x", needs),
        (
            "Tag: x",
            "Tag: needs a tag name or none right after the colon",
        ),
        ("#\"\"", empty),
        ("#\"  \"", empty),
        ("tag:\"\"", empty),
        ("tag:\"  \"", empty),
        ("#\"open", "missing closing \""),
        ("#(a", brackets),
        ("#a)", brackets),
        ("tag:(a", brackets),
        ("tag:a)", brackets),
    ] {
        assert_eq!(error(&s, text), message, "{text}");
    }
}

#[test]
fn shown_tag_finds_its_task() {
    let tags = [
        "invoice",
        "pay later",
        "a\"b",
        "\"quoted\"",
        r"back\slash",
        "a \\ \"b",
        "(a",
        "a)",
        ")",
        "a(",
        "a(b",
        "#lead",
        "a:b",
        "a,b",
        "none",
        "Łódź",
        "tab\there",
        "bell\u{7}",
        "\u{1}start",
        "line\nbreak",
        "no\u{a0}break",
    ];
    let s = snap(tags.iter().map(|t| tagged(t, &[t])).collect());
    for tag in tags {
        let text = shown_tag(tag);
        assert_eq!(found(&s, &text), [tag], "{text:?}");
        assert!(parsed(&s, &text).notices().is_empty(), "{text:?}");
    }
    // The name as the JSON gives it finds the task too.
    for tag in ["tab\there", "line\nbreak"] {
        assert_eq!(found(&s, &format!("tag:\"{tag}\"")), [tag], "{tag:?}");
    }
}

#[test]
fn queries_without_tags_are_unchanged() {
    let mut home = titled("text", "pay#rent #invoice");
    home.tags = vec!["12".to_string()];
    let mut listed = tagged("listed", &["work"]);
    listed.collection = "w".to_string();
    let s = snap_of(
        vec![
            with_fields("hash", vec![field("supplier", "#12")]),
            with_fields("hashname", vec![field("#tag", "x")]),
            with_fields("tagname", vec![field("tag", "x")]),
            home,
            listed,
        ],
        vec![list("home", None), list("w", Some("#work"))],
    );
    for (text, want) in [
        ("supplier:#12", "hash"),
        ("supplier: #12", "hash"),
        ("field.#tag:x", "hashname"),
        ("field.tag:x", "tagname"),
        ("\"tag\":x", "tagname"),
        ("pay#rent", "text"),
        ("\"#invoice\"", "text"),
        ("has:tag", "tagname"),
        ("list:#work", "listed"),
    ] {
        assert_eq!(found(&s, text), [want], "{text}");
    }
}

// ---------- order and groups ----------

/// A task the query `pick` finds.
fn picked(t: Task) -> Task {
    Task {
        description: Some("pick".to_string()),
        ..t
    }
}

fn completed(uid: &str, day: Option<&str>) -> Task {
    Task {
        status: Status::Completed,
        completed: day.map(|d| IcalDateTime::Date(date(d))),
        ..task(uid)
    }
}

fn cancelled(uid: &str) -> Task {
    Task {
        status: Status::Cancelled,
        ..task(uid)
    }
}

fn child(parent: &str, t: Task) -> Task {
    Task {
        parent: Some(parent.to_string()),
        ..t
    }
}

type Shown<'a> = Vec<(DateGroup, Vec<(&'a str, u8)>)>;

/// The result of `pick` as groups of (uid, depth).
fn shown<'a>(s: &'a Snapshot, expansion: &Expansion) -> Shown<'a> {
    let hits = parsed(s, "pick").hits(s);
    build_search(s, &hits, now(), expansion)
        .groups
        .into_iter()
        .map(|(group, rows)| {
            let rows = rows
                .iter()
                .map(|r| (s.tasks[r.task].uid.as_str(), r.depth))
                .collect();
            (group, rows)
        })
        .collect()
}

fn ordered(s: &Snapshot) -> Vec<&str> {
    parsed(s, "pick")
        .hits(s)
        .ordered(s, now())
        .into_iter()
        .map(|i| s.tasks[i].uid.as_str())
        .collect()
}

#[test]
fn open_by_due_then_done_and_cancelled_newest_first() {
    let s = snap(vec![
        picked(cancelled("cancel-b")),
        picked(completed("done-unknown", None)),
        picked(task("undated")),
        picked(Task {
            collection: "old".to_string(),
            ..due("far", "2027-03-01")
        }),
        picked(completed("done-older", Some("2026-01-01"))),
        picked(Task {
            cancelled: Some(IcalDateTime::Date(date("2026-11-02"))),
            ..cancelled("cancel-a")
        }),
        picked(Task {
            collection: "secret".to_string(),
            start: Some(IcalDateTime::Date(date("2026-12-01"))),
            ..due("today", "2026-11-04")
        }),
        picked(completed("done-newer", Some("2026-11-03"))),
        picked(due("late", "2026-11-01")),
        due("not-found", "2026-11-04"),
    ]);
    assert_eq!(
        shown(&s, &Expansion::default()),
        vec![
            (DateGroup::Overdue, vec![("late", 0)]),
            (DateGroup::Today, vec![("today", 0)]),
            (DateGroup::Future, vec![("far", 0)]),
            (DateGroup::NoDueDate, vec![("undated", 0)]),
            (
                DateGroup::Done,
                vec![
                    ("done-newer", 0),
                    ("cancel-a", 0),
                    ("done-older", 0),
                    ("cancel-b", 0),
                    ("done-unknown", 0),
                ]
            ),
        ]
    );
    let hits = parsed(&s, "pick").hits(&s);
    assert_eq!(
        build_search(&s, &hits, now(), &Expansion::default()).counts,
        Counts {
            due_or_overdue: 2,
            total: 4
        }
    );
}

#[test]
fn matching_subtasks_are_their_own_rows() {
    let s = snap(vec![
        task("plain"),
        child("plain", picked(due("orphan-hit", "2026-11-05"))),
        picked(due("parent", "2026-11-04")),
        child("parent", picked(task("open-child"))),
        child("parent", picked(completed("done-child", None))),
        picked(completed("done-parent", None)),
        child("done-parent", picked(due("live-child", "2026-11-04"))),
    ]);
    assert_eq!(
        shown(&s, &Expansion::default()),
        vec![
            (DateGroup::Today, vec![("live-child", 0), ("parent", 0)]),
            (DateGroup::Tomorrow, vec![("orphan-hit", 0)]),
            (DateGroup::NoDueDate, vec![("open-child", 0)]),
            (DateGroup::Done, vec![("done-child", 0), ("done-parent", 0)]),
        ]
    );
    let hits = parsed(&s, "pick").hits(&s);
    let rows = build_search(&s, &hits, now(), &Expansion::default()).groups;
    let orphan = rows[1].1[0];
    assert_eq!(orphan.parent_hint, s.find("plain"));
}

#[test]
fn expanding_a_match_shows_its_other_open_and_recently_closed_subtasks() {
    let step = |uid: &str, order: i64, t: Task| {
        child(
            "parent",
            Task {
                uid: uid.to_string(),
                order: Some(order),
                ..t
            },
        )
    };
    let s = snap(vec![
        picked(task("parent")),
        step(
            "cancelled",
            4,
            Task {
                cancelled: Some(IcalDateTime::Date(date("2026-11-03"))),
                ..cancelled("x")
            },
        ),
        step("undated", 1, task("x")),
        step(
            "later",
            2,
            Task {
                start: Some(IcalDateTime::Date(date("2027-01-01"))),
                ..task("x")
            },
        ),
        step("done", 3, completed("x", Some("2026-10-20"))),
        step("old", 5, completed("x", Some("2025-01-01"))),
        step("unknown", 6, completed("x", None)),
    ]);
    let parent = s.find("parent").unwrap();
    let hits = parsed(&s, "pick").hits(&s);
    assert_eq!(
        search_child_places(&s, &hits, View::Search.built_in_layout(), now(), parent).nested,
        4
    );
    assert_eq!(
        shown(&s, &Expansion::default()),
        vec![(DateGroup::NoDueDate, vec![("parent", 0)])]
    );
    let open: Expansion = ["parent".to_string()].into_iter().collect();
    assert_eq!(
        shown(&s, &open),
        vec![(
            DateGroup::NoDueDate,
            vec![
                ("parent", 0),
                ("undated", 1),
                ("later", 1),
                ("done", 1),
                ("cancelled", 1),
            ]
        )]
    );
    assert_eq!(ordered(&s), ["parent"]);
}

#[test]
fn a_matching_child_is_shown_once() {
    let s = snap(vec![
        picked(task("parent")),
        child("parent", picked(due("found", "2026-11-04"))),
        child("parent", task("other")),
    ]);
    let hits = parsed(&s, "pick").hits(&s);
    let parent = s.find("parent").unwrap();
    assert_eq!(
        search_child_places(&s, &hits, View::Search.built_in_layout(), now(), parent).nested,
        1
    );
    let open: Expansion = ["parent".to_string()].into_iter().collect();
    assert_eq!(
        shown(&s, &open),
        vec![
            (DateGroup::Today, vec![("found", 0)]),
            (DateGroup::NoDueDate, vec![("parent", 0), ("other", 1)]),
        ]
    );
}

#[test]
fn ordered_hits_equal_the_collapsed_view() {
    let timed = |uid: &str, at: &str| Task {
        due: Some(IcalDateTime::Floating(
            NaiveDateTime::parse_from_str(at, "%Y-%m-%d %H:%M").unwrap(),
        )),
        ..task(uid)
    };
    let s = snap(vec![
        picked(cancelled("c")),
        picked(timed("this-evening", "2026-11-04 20:00")),
        picked(completed("d", Some("2026-11-02"))),
        picked(due("all-day", "2026-11-04")),
        picked(timed("this-morning", "2026-11-04 08:00")),
        picked(due("yesterday", "2026-11-03")),
        picked(task("undated")),
        child("undated", picked(due("next-week", "2026-11-12"))),
        child("undated", task("context")),
    ]);
    let rows: Vec<&str> = shown(&s, &Expansion::default())
        .into_iter()
        .flat_map(|(_, rows)| rows)
        .map(|(uid, _)| uid)
        .collect();
    assert_eq!(ordered(&s), rows);
    assert_eq!(
        rows,
        [
            "yesterday",
            "this-morning",
            "this-evening",
            "all-day",
            "next-week",
            "undated",
            "d",
            "c"
        ]
    );
}

#[test]
fn missing_dates_and_ties_have_a_fixed_order() {
    let named = |uid: &str, title: &str, t: Task| Task {
        uid: uid.to_string(),
        summary: title.to_string(),
        ..t
    };
    let tasks = vec![
        picked(named("u2", "same", task("x"))),
        picked(named("u1", "same", task("x"))),
        picked(named("u3", "Same", task("x"))),
        picked(named("u4", "after", task("x"))),
        picked(named("d2", "same", completed("x", Some("2026-11-01")))),
        picked(named("d1", "same", completed("x", Some("2026-11-01")))),
        picked(named("n2", "b", completed("x", None))),
        picked(named("n1", "a", completed("x", None))),
        picked(named("c2", "same", cancelled("x"))),
        picked(named("c1", "same", cancelled("x"))),
    ];
    let want = ["u4", "u3", "u1", "u2", "d1", "d2", "n1", "n2", "c1", "c2"];
    let reversed: Vec<Task> = tasks.iter().rev().cloned().collect();
    assert_eq!(ordered(&snap(tasks)), want);
    assert_eq!(ordered(&snap(reversed)), want);
}

#[test]
fn sidebar_has_no_search_entry() {
    let s = snap(vec![due("any", "2026-11-04")]);
    assert!(!sidebar(&s).contains(&SidebarEntry::Item(View::Search)));
    assert!(
        build_view(&s, &View::Search, now(), &Expansion::default())
            .groups
            .is_empty()
    );
    assert_eq!(counts(&s, &View::Search, now()), Counts::default());
    assert_eq!(view_name(&s, &View::Search), "Search");
}
