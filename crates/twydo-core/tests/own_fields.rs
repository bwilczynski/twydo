//! Custom fields and the occurrence stamp (design sections 4, 5 and 7).

use std::fs;

use chrono::{TimeZone, Utc};
use chrono_tz::Tz;
use twydo_core::config::StorageFormat;
use twydo_core::edit::own::{apply_changes, new_task};
use twydo_core::edit::{Change, NewField, NewTask};
use twydo_core::ical::{self, Calendar};
use twydo_core::model::Task;
use twydo_core::model::fields::{CustomField, Per, Unclear, check_name, check_value};
use twydo_core::vdir::load_as;
use twydo_core::views::rev_of;

/// Loads one task with these extra lines in its VTODO.
fn load(lines: &[&str]) -> Task {
    let dir = tempfile::tempdir().unwrap();
    let list = dir.path().join("work");
    fs::create_dir(&list).unwrap();
    let ics = [
        "BEGIN:VCALENDAR",
        "VERSION:2.0",
        "BEGIN:VTODO",
        "UID:t",
        "SUMMARY:Synthetic task",
    ]
    .iter()
    .chain(lines)
    .chain(&["END:VTODO", "END:VCALENDAR", ""])
    .copied()
    .collect::<Vec<_>>()
    .join("\r\n");
    fs::write(list.join("t.ics"), ics).unwrap();
    let mut report = load_as(dir.path(), StorageFormat::New, Tz::Europe__Warsaw).unwrap();
    assert!(report.errors.is_empty(), "{:?}", report.errors);
    assert_eq!(report.tasks.len(), 1);
    report.tasks.remove(0)
}

fn field(name: &str, value: &str, per: Per) -> CustomField {
    CustomField {
        name: name.to_string(),
        value: Some(value.to_string()),
        per: Some(per),
        unclear: None,
    }
}

/// A content line folded every 30 characters.
fn folded(line: &str) -> String {
    let chars: Vec<char> = line.chars().collect();
    chars
        .chunks(30)
        .map(|c| c.iter().collect::<String>())
        .collect::<Vec<_>>()
        .join("\r\n ")
}

fn flaws(t: &Task) -> Vec<Option<Unclear>> {
    t.fields.iter().map(|f| f.unclear).collect()
}

#[test]
fn fields_are_read_in_file_order() {
    let t = load(&[
        "X-TWYDO-FIELD;X-NAME=Supplier;X-PER=SERIES:billing@supplier.example",
        "X-TWYDO-FIELD;X-NAME=Amount;X-PER=occurrence:214.50 PLN",
        "X-TWYDO-OCCURRENCE: 5aae6b3e8744417c8bbe0488fb83dce5 ",
    ]);
    assert_eq!(
        t.fields,
        [
            field("Supplier", "billing@supplier.example", Per::Series),
            field("Amount", "214.50 PLN", Per::Occurrence),
        ]
    );
    assert_eq!(
        t.occurrence.as_deref(),
        Some("5aae6b3e8744417c8bbe0488fb83dce5")
    );
}

#[test]
fn a_task_without_fields_says_nothing_of_them() {
    let t = load(&["X-TWYDO-OCCURRENCE:  "]);
    assert!(t.fields.is_empty());
    assert_eq!(t.occurrence, None);
    let json = serde_json::to_value(&t).unwrap();
    assert!(json.get("fields").is_none());
    assert!(json.get("occurrence").is_none());
    assert_eq!(serde_json::from_value::<Task>(json).unwrap(), t);
}

#[test]
fn a_task_with_two_fields_stays_writable() {
    let t = load(&[
        "X-TWYDO-FIELD;X-NAME=Supplier;X-PER=SERIES:a",
        "X-TWYDO-FIELD;X-NAME=Amount;X-PER=OCCURRENCE:b",
        "X-TWYDO-OCCURRENCE:one",
    ]);
    assert_eq!(t.blocked, None);
}

#[test]
fn two_stamps_make_the_task_read_only() {
    let t = load(&["X-TWYDO-OCCURRENCE:one", "X-TWYDO-OCCURRENCE:two"]);
    assert_eq!(t.blocked.as_deref(), Some("repeated X-TWYDO-OCCURRENCE"));
}

#[test]
fn an_unclear_kind_hides_its_value() {
    for params in [
        "",
        ";X-PER=MONTH",
        ";X-PER=SERIES;X-PER=SERIES",
        ";X-PER=SERIES,OCCURRENCE",
    ] {
        let t = load(&[&format!("X-TWYDO-FIELD;X-NAME=Amount{params}:secret-value")]);
        assert_eq!(
            t.fields,
            [CustomField {
                name: "Amount".to_string(),
                value: None,
                per: None,
                unclear: Some(Unclear::Kind),
            }],
            "{params}"
        );
        assert_eq!(t.blocked, None, "{params}");
        let json = serde_json::to_string(&t).unwrap();
        assert!(!json.contains("secret-value"), "{params}: {json}");
    }
}

#[test]
fn names_that_differ_in_case_are_both_marked() {
    let t = load(&[
        "X-TWYDO-FIELD;X-NAME=Amount;X-PER=SERIES:1",
        "X-TWYDO-FIELD;X-NAME=amount;X-PER=OCCURRENCE:2",
        "X-TWYDO-FIELD;X-NAME=Other;X-PER=SERIES:3",
    ]);
    assert_eq!(
        flaws(&t),
        [Some(Unclear::Duplicate), Some(Unclear::Duplicate), None]
    );
    assert_eq!(t.fields[1].name, "amount");
    assert_eq!(t.fields[1].value.as_deref(), Some("2"));
    assert_eq!(t.fields[1].per, Some(Per::Occurrence));
}

#[test]
fn a_padded_name_is_the_same_name() {
    let t = load(&[
        "X-TWYDO-FIELD;X-NAME= Amount ;X-PER=SERIES:1",
        "X-TWYDO-FIELD;X-NAME=Amount;X-PER=SERIES:2",
    ]);
    assert_eq!(t.fields[0].name, " Amount ");
    assert_eq!(
        flaws(&t),
        [Some(Unclear::Duplicate), Some(Unclear::Duplicate)]
    );
}

#[test]
fn limits_count_decoded_characters() {
    let line = |name: &str, value: &str| {
        folded(&format!("X-TWYDO-FIELD;X-NAME={name};X-PER=SERIES:{value}"))
    };
    let t = load(&[
        &line("a", &"ż".repeat(500)),
        &line("b", &"ż".repeat(501)),
        // 500 characters once decoded, 1000 as written.
        &line("c", &"\\,".repeat(500)),
        &line("d", "one\\ntwo"),
        &line(&"ż".repeat(30), "x"),
        &line(&"ż".repeat(31), "x"),
    ]);
    assert_eq!(
        flaws(&t),
        [
            None,
            Some(Unclear::Value),
            None,
            Some(Unclear::Value),
            None,
            Some(Unclear::Name),
        ]
    );
    assert_eq!(t.fields[0].value, Some("ż".repeat(500)));
    assert_eq!(t.fields[3].value.as_deref(), Some("one\ntwo"));
    assert_eq!(t.fields[5].name, "ż".repeat(31));
    assert_eq!(t.blocked, None);
}

#[test]
fn escaped_text_is_decoded() {
    let t = load(&[
        r"X-TWYDO-FIELD;X-NAME=Note;X-PER=SERIES:a\, b\; c\\d",
        "X-TWYDO-FIELD;X-NAME=Empty;X-PER=SERIES:",
    ]);
    assert_eq!(
        t.fields,
        [
            field("Note", r"a, b; c\d", Per::Series),
            field("Empty", "", Per::Series),
        ]
    );
}

#[test]
fn defects_combine() {
    // A missing kind wins over a doubled name, and a repeated kind over a bad name.
    let t = load(&[
        "X-TWYDO-FIELD;X-NAME=Amount:1",
        "X-TWYDO-FIELD;X-NAME=AMOUNT;X-PER=SERIES:2",
        "X-TWYDO-FIELD;X-NAME=\"a:b\";X-PER=SERIES;X-PER=SERIES:3",
    ]);
    assert_eq!(
        flaws(&t),
        [
            Some(Unclear::Kind),
            Some(Unclear::Duplicate),
            Some(Unclear::Kind),
        ]
    );
    assert_eq!(t.fields[2].name, "a:b");

    // A name that is missing, given twice or a list is no identity: nothing doubles it.
    let t = load(&[
        "X-TWYDO-FIELD;X-PER=SERIES:1",
        "X-TWYDO-FIELD;X-NAME=A;X-NAME=A;X-PER=SERIES:2",
        "X-TWYDO-FIELD;X-NAME=A,B;X-PER=SERIES:3",
        "X-TWYDO-FIELD;X-NAME=A;X-PER=SERIES;X-FOO=1;X-FOO=2:4",
    ]);
    assert_eq!(
        flaws(&t),
        [
            Some(Unclear::Name),
            Some(Unclear::Name),
            Some(Unclear::Name),
            None,
        ]
    );
    assert!(t.fields[..3].iter().all(|f| f.name.is_empty()));
    assert_eq!(t.blocked, None);

    let many: Vec<String> = (0..21)
        .map(|i| format!("X-TWYDO-FIELD;X-NAME=f{i};X-PER=SERIES:{i}"))
        .collect();
    let t = load(&many.iter().map(String::as_str).collect::<Vec<_>>());
    assert_eq!(t.fields.len(), 21);
    assert_eq!(t.fields[20].name, "f20");
    assert_eq!(t.blocked, None);
}

#[test]
fn entered_names_and_values_are_checked() {
    assert_eq!(check_name("  Account no  "), Ok("Account no".to_string()));
    assert!(check_name("   ").is_err());
    assert!(check_name(&"a".repeat(31)).is_err());
    for bad in ["a\tb", "a\"b", "a:b", "a;b", "a,b", "a=b"] {
        assert!(check_name(bad).is_err(), "{bad:?}");
    }
    assert_eq!(check_value(""), Ok(()));
    assert!(check_value(&"a".repeat(501)).is_err());
    assert!(check_value("a\nb").is_err());
}

// Writing.

const AMOUNT: &str = "X-TWYDO-FIELD;X-NAME=Amount;X-PER=OCCURRENCE;X-FOO=bar:214.50 PLN";
const SUPPLIER: &str = "X-TWYDO-FIELD;X-NAME=Supplier;X-PER=SERIES:billing@supplier.example";
const NO_KIND: &str = "X-TWYDO-FIELD;X-NAME=Amount;X-FOO=bar:198.20 PLN";
const STAMP: &str = "X-TWYDO-OCCURRENCE:second";

/// A calendar whose VTODO holds these extra lines.
fn calendar(lines: &[&str]) -> Calendar {
    let ics = [
        "BEGIN:VCALENDAR",
        "VERSION:2.0",
        "BEGIN:VTODO",
        "UID:t",
        "SUMMARY:Synthetic task",
    ]
    .iter()
    .chain(lines)
    .chain(&["END:VTODO", "END:VCALENDAR", ""])
    .copied()
    .collect::<Vec<_>>()
    .join("\r\n");
    ical::parse(ics.as_bytes()).unwrap()
}

fn text(cal: &Calendar) -> String {
    String::from_utf8(ical::serialize(cal)).unwrap()
}

fn apply(cal: &mut Calendar, changes: &[Change]) -> Result<(), String> {
    let now = Utc.with_ymd_and_hms(2026, 11, 17, 9, 0, 0).unwrap();
    apply_changes(cal, changes, now, Tz::Europe__Warsaw)
        .map(drop)
        .map_err(|e| e.to_string())
}

/// The refusal, after checking that not a byte changed.
fn refused(lines: &[&str], changes: &[Change]) -> String {
    let mut cal = calendar(lines);
    let was = text(&cal);
    let why = apply(&mut cal, changes).expect_err("refused");
    assert_eq!(text(&cal), was);
    why
}

/// The lines after `changes`, without the two that every edit stamps.
fn edited(lines: &[&str], changes: &[Change]) -> Vec<String> {
    let mut cal = calendar(lines);
    apply(&mut cal, changes).unwrap();
    text(&cal)
        .lines()
        .filter(|l| !l.starts_with("DTSTAMP") && !l.starts_with("LAST-MODIFIED"))
        .map(str::to_string)
        .collect()
}

/// The VTODO lines after `UID` and `SUMMARY`.
fn body(lines: &[String]) -> Vec<&str> {
    lines[5..lines.len() - 2]
        .iter()
        .map(String::as_str)
        .collect()
}

fn set(name: &str, value: Option<&str>, per: Option<Per>, stamp: Option<&str>) -> Change {
    Change::SetField {
        name: name.to_string(),
        value: value.map(str::to_string),
        per,
        occurrence: stamp.map(str::to_string),
    }
}

fn remove(name: &str, stamp: Option<&str>) -> Change {
    Change::RemoveField {
        name: name.to_string(),
        occurrence: stamp.map(str::to_string),
    }
}

fn rev(lines: &[&str]) -> String {
    rev_of(&ical::serialize(&calendar(lines)))
}

fn remove_at(index: u32, rev: &str) -> Change {
    Change::RemoveFieldAt {
        index,
        rev: rev.to_string(),
    }
}

#[test]
fn an_edit_changes_only_the_field_it_names() {
    let other = "X-OTHER;A=\"b\":untouched";
    let out = edited(
        &[SUPPLIER, AMOUNT, other],
        &[set(" amount ", Some("1,5; net"), None, None)],
    );
    assert_eq!(
        body(&out),
        [
            SUPPLIER,
            "X-TWYDO-FIELD;X-NAME=Amount;X-PER=OCCURRENCE;X-FOO=bar:1\\,5\\; net",
            other
        ]
    );
}

#[test]
fn an_empty_value_empties_and_a_missing_one_stays() {
    let out = edited(&[AMOUNT], &[set("Amount", Some(""), None, None)]);
    assert_eq!(
        body(&out),
        ["X-TWYDO-FIELD;X-NAME=Amount;X-PER=OCCURRENCE;X-FOO=bar:"]
    );
    let out = edited(&[AMOUNT], &[set("Amount", None, Some(Per::Series), None)]);
    assert_eq!(
        body(&out),
        ["X-TWYDO-FIELD;X-NAME=Amount;X-PER=SERIES;X-FOO=bar:214.50 PLN"]
    );
}

#[test]
fn setting_what_is_already_there_keeps_the_bytes() {
    // Lower case, quoting, an escape Twydo would not write and a fold.
    let line = "X-TWYDO-FIELD;X-NAME=\"Amount\";X-PER=occurre\r\n nce:a\\Nb,c";
    let supplier = "X-TWYDO-FIELD;X-NAME=Supplier;X-PER=series:a,b";
    let mut cal = calendar(&[line, supplier]);
    apply(
        &mut cal,
        &[set("Supplier", Some("a,b"), Some(Per::Series), None)],
    )
    .unwrap();
    apply(
        &mut cal,
        &[set("Amount", None, Some(Per::Occurrence), None)],
    )
    .unwrap();
    assert!(text(&cal).contains(line), "{}", text(&cal));
    assert!(text(&cal).contains(supplier));
}

#[test]
fn a_new_field_goes_last_and_is_for_this_time() {
    let out = edited(
        &[SUPPLIER, "X-BETWEEN:1", AMOUNT, "X-AFTER:2"],
        &[
            set(" Pay by ", None, None, None),
            set("Account", Some("12"), Some(Per::Series), None),
        ],
    );
    assert_eq!(
        body(&out),
        [
            SUPPLIER,
            "X-BETWEEN:1",
            AMOUNT,
            "X-TWYDO-FIELD;X-NAME=Pay by;X-PER=OCCURRENCE:",
            "X-TWYDO-FIELD;X-NAME=Account;X-PER=SERIES:12",
            "X-AFTER:2"
        ]
    );
    let out = edited(&["X-AFTER:2"], &[set("Account", Some("12"), None, None)]);
    assert_eq!(
        body(&out),
        [
            "X-AFTER:2",
            "X-TWYDO-FIELD;X-NAME=Account;X-PER=OCCURRENCE:12"
        ]
    );
}

#[test]
fn the_limits_hold_for_names_values_and_the_count() {
    let why = refused(&[], &[set("a:b", None, None, None)]);
    assert!(why.contains("field name"), "{why}");
    let why = refused(&[], &[set("A", Some("one\ntwo"), None, None)]);
    assert!(why.contains("one line"), "{why}");
    let long = "x".repeat(501);
    refused(&[AMOUNT], &[set("Amount", Some(&long), None, None)]);

    let lines: Vec<String> = (0..20)
        .map(|n| format!("X-TWYDO-FIELD;X-NAME=F{n};X-PER=SERIES:"))
        .collect();
    let lines: Vec<&str> = lines.iter().map(String::as_str).collect();
    let why = refused(&lines, &[set("More", None, None, None)]);
    assert_eq!(why, "a task has at most 20 fields");
    // Another program's excess is no reason to refuse an edit of what is there.
    let mut over = lines.clone();
    over.push(AMOUNT);
    edited(&over, &[set("Amount", Some("1"), None, None)]);
}

#[test]
fn a_doubled_name_is_not_set() {
    let why = refused(
        &[AMOUNT, AMOUNT],
        &[set("Amount", Some("1"), Some(Per::Series), None)],
    );
    assert_eq!(
        why,
        "two fields are named \"Amount\"; remove one on the edit card"
    );
}

#[test]
fn a_kind_given_to_an_unclear_field_starts_empty() {
    let why = refused(&[NO_KIND], &[set("Amount", Some("1"), None, None)]);
    assert_eq!(why, "\"Amount\": choose this time or every time first");
    let out = edited(&[NO_KIND], &[set("Amount", None, Some(Per::Series), None)]);
    assert_eq!(
        body(&out),
        ["X-TWYDO-FIELD;X-NAME=Amount;X-FOO=bar;X-PER=SERIES:"]
    );
    let twice = "X-TWYDO-FIELD;X-PER=SERIES;X-NAME=Amount;X-PER=SERIES;X-FOO=bar:198.20 PLN";
    let out = edited(
        &[twice],
        &[set("Amount", Some("2"), Some(Per::Series), None)],
    );
    assert_eq!(
        body(&out),
        ["X-TWYDO-FIELD;X-PER=SERIES;X-NAME=Amount;X-FOO=bar:2"]
    );
}

#[test]
fn a_stamp_guards_this_time_edits() {
    type Guarded = fn(Option<&str>) -> Change;
    let cases: [(&str, Vec<&str>, Guarded); 6] = [
        ("value", vec![AMOUNT], |s| set("Amount", Some("1"), None, s)),
        ("removal", vec![AMOUNT], |s| remove("Amount", s)),
        ("to every time", vec![AMOUNT], |s| {
            set("Amount", None, Some(Per::Series), s)
        }),
        ("to this time", vec![SUPPLIER], |s| {
            set("Supplier", None, Some(Per::Occurrence), s)
        }),
        ("a first field", vec![], |s| {
            set("Amount", Some("1"), None, s)
        }),
        ("a kind for an unclear one", vec![NO_KIND], |s| {
            set("Amount", None, Some(Per::Series), s)
        }),
    ];
    for (what, fields, change) in cases {
        let mut lines = fields.clone();
        lines.push(STAMP);
        edited(&lines, &[change(Some("second"))]);
        for stale in [Some("first"), Some(""), None] {
            let why = refused(&lines, &[change(stale)]);
            assert!(
                why.ends_with("was for an occurrence that is now completed"),
                "{what} {stale:?}: {why}"
            );
        }
        // A task that never advanced takes the change without a stamp, and no other.
        edited(&fields, &[change(None)]);
        refused(&fields, &[change(Some("second"))]);
    }
}

#[test]
fn an_every_time_value_is_saved_after_the_task_advanced() {
    for stale in [None, Some("first")] {
        let out = edited(
            &[SUPPLIER, STAMP],
            &[set("Supplier", Some("new@supplier.example"), None, stale)],
        );
        assert_eq!(
            body(&out)[0],
            "X-TWYDO-FIELD;X-NAME=Supplier;X-PER=SERIES:new@supplier.example"
        );
        edited(&[SUPPLIER, STAMP], &[remove("Supplier", stale)]);
        edited(&[STAMP], &[set("Supplier", None, Some(Per::Series), stale)]);
    }
}

#[test]
fn one_bad_field_writes_nothing() {
    refused(
        &[AMOUNT],
        &[
            Change::Summary("Typed".into()),
            set("Amount", Some("1"), None, None),
            set("a=b", Some("2"), None, None),
        ],
    );
}

#[test]
fn an_unclear_field_is_not_removed_by_name() {
    let unclear = "\"Amount\" is unclear; remove it on the edit card";
    // Replaced by one without a kind, with the stamp unchanged.
    assert_eq!(
        refused(&[NO_KIND, STAMP], &[remove("Amount", Some("second"))]),
        unclear
    );
    let two = [AMOUNT, AMOUNT];
    assert_eq!(refused(&two, &[remove("Amount", None)]), unclear);
    assert_eq!(
        refused(&two, &[remove_at(0, &rev(&two)), remove("Amount", None)]),
        unclear
    );
    let why = refused(&[AMOUNT], &[remove("Invoice", None)]);
    assert_eq!(why, "there is no field named \"Invoice\"");
    // A field without a name is never found by one.
    refused(&["X-TWYDO-FIELD;X-PER=SERIES:lost"], &[remove("", None)]);
}

#[test]
fn a_removed_and_set_name_is_a_new_field() {
    let out = edited(
        &[AMOUNT, SUPPLIER],
        &[remove("amount", None), set("AMOUNT", Some("1"), None, None)],
    );
    assert_eq!(
        body(&out),
        [SUPPLIER, "X-TWYDO-FIELD;X-NAME=AMOUNT;X-PER=OCCURRENCE:1"]
    );
}

#[test]
fn removal_by_position_needs_the_exact_file() {
    let other = "X-TWYDO-FIELD;X-NAME=Other;X-PER=SOMETIMES:x";
    let lines = [SUPPLIER, NO_KIND, "X-BETWEEN:1", other, AMOUNT];
    let now = rev(&lines);
    let changed = "the task changed; open it again";
    assert_eq!(
        refused(&lines, &[remove_at(1, "0000000000000000")]),
        changed
    );
    assert_eq!(refused(&lines, &[remove_at(4, &now)]), changed);
    assert_eq!(
        refused(&lines, &[remove_at(1, &now), remove_at(1, &now)]),
        changed
    );
    assert_eq!(
        refused(&lines, &[remove_at(0, &now)]),
        "remove \"Supplier\" by its name"
    );
    // Positions count in the unedited file, and these go before the other changes.
    let out = edited(
        &lines,
        &[
            set("Supplier", Some("s"), None, None),
            remove_at(1, &now),
            remove_at(2, &now),
        ],
    );
    assert_eq!(
        body(&out),
        [
            "X-TWYDO-FIELD;X-NAME=Supplier;X-PER=SERIES:s",
            "X-BETWEEN:1",
            AMOUNT
        ]
    );
}

fn new_field(name: &str, value: &str, per: Option<Per>) -> NewField {
    NewField {
        name: name.to_string(),
        value: value.to_string(),
        per,
    }
}

fn create(fields: Vec<NewField>) -> Result<String, String> {
    let task = NewTask {
        fields,
        ..NewTask::plain("work", "Synthetic task")
    };
    let now = Utc.with_ymd_and_hms(2026, 11, 17, 9, 0, 0).unwrap();
    new_task(&task, "t", None, now, Tz::Europe__Warsaw)
        .map(|(cal, _)| text(&cal))
        .map_err(|e| e.to_string())
}

#[test]
fn a_new_task_takes_fields() {
    let out = create(vec![
        new_field(" Supplier ", "a;b", Some(Per::Series)),
        new_field("Amount", "", None),
    ])
    .unwrap();
    assert!(
        out.contains(
            "X-TWYDO-FIELD;X-NAME=Supplier;X-PER=SERIES:a\\;b\r\n\
             X-TWYDO-FIELD;X-NAME=Amount;X-PER=OCCURRENCE:\r\n"
        ),
        "{out}"
    );
    assert!(!out.contains("X-TWYDO-OCCURRENCE"));
    let why = create(vec![
        new_field("Amount", "1", None),
        new_field("amount", "2", None),
    ])
    .unwrap_err();
    assert_eq!(why, "two fields are named \"amount\"");
    assert!(create(vec![new_field("", "1", None)]).is_err());
    assert!(create(vec![new_field("A", "1\n2", None)]).is_err());
    let many = (0..21).map(|n| new_field(&format!("F{n}"), "", None));
    assert_eq!(
        create(many.collect()).unwrap_err(),
        "a task has at most 20 fields"
    );
}

#[test]
fn a_new_task_without_fields_still_reads() {
    let task = NewTask::plain("work", "Synthetic task");
    let json = serde_json::to_value(&task).unwrap();
    assert!(json.get("fields").is_none());
    assert_eq!(serde_json::from_value::<NewTask>(json).unwrap(), task);
}
