//! Custom fields and the occurrence stamp (design sections 4, 5 and 7).

mod common;

use std::fs;

use chrono::{DateTime, NaiveDate, TimeZone, Utc};
use chrono_tz::Tz;
use common::own::OwnEnv;
use common::store::Store;
use sha2::{Digest, Sha256};
use twydo_core::config::StorageFormat;
use twydo_core::conflicts::{FieldDiff, field_differences};
use twydo_core::edit::own::{apply_changes, new_task};
use twydo_core::edit::{Change, Due, NewField, NewTask, Op};
use twydo_core::form::Form;
use twydo_core::ical::{self, Calendar};
use twydo_core::model::Task;
use twydo_core::model::fields::{
    CustomField, Per, Unclear, check_name, check_value, tied_to_occurrence,
};
use twydo_core::model::repeat::{End, Freq, RRule};
use twydo_core::repeatinput::RepeatSpec;
use twydo_core::store::DrainOutcome;
use twydo_core::store::fsio::VdirLock;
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

// Completion (design section 5).

const MONTHLY: &str = "DUE;VALUE=DATE:20270105\nRRULE:FREQ=MONTHLY;BYMONTHDAY=5";
const DONE: &str = "STATUS:COMPLETED\nCOMPLETED:20270102T090000Z\nPERCENT-COMPLETE:100";
const EVERY_TIME: &str = "X-TWYDO-FIELD;X-NAME=Supplier;X-PER=SERIES:billing@supplier.example";
const EMPTIED: &str = "X-TWYDO-FIELD;X-NAME=Amount;X-PER=OCCURRENCE:";

fn this_time(value: &str) -> String {
    format!("{EMPTIED}{value}")
}

/// A resource `uid` with the lines of `body`.
fn resource(uid: &str, body: &str) -> String {
    format!(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VTODO\r\nUID:{uid}\r\nSUMMARY:{uid}\r\n{}\r\n\
         END:VTODO\r\nEND:VCALENDAR\r\n",
        body.replace('\n', "\r\n")
    )
}

fn env(tasks: &[(&str, &str)]) -> OwnEnv {
    let files: Vec<(&str, String)> = tasks
        .iter()
        .map(|(uid, body)| (*uid, resource(uid, body)))
        .collect();
    let mut files: Vec<(&str, &str, &str)> = files
        .iter()
        .map(|(uid, text)| ("work", *uid, text.as_str()))
        .collect();
    let other = resource("elsewhere", "");
    files.push(("home", "elsewhere", &other));
    OwnEnv::from_files(&files)
}

fn at(minutes: i64) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2027, 1, 12, 8, 0, 0).unwrap() + chrono::Duration::minutes(minutes)
}

fn complete(uid: &str) -> Op {
    Op::Complete { uid: uid.into() }
}

fn run(env: &OwnEnv, store: &mut Store, op: &Op, minutes: i64) -> String {
    store
        .apply(&env.snap(), op, at(minutes))
        .unwrap_or_else(|e| panic!("{op:?}: {e:?}"))
}

fn all(env: &OwnEnv) -> Vec<(String, String)> {
    env.files()
        .into_iter()
        .map(|f| (f.clone(), env.file(&f)))
        .collect()
}

/// The values of every line named `name`.
fn values(text: &str, name: &str) -> Vec<String> {
    let unfolded = text.replace("\r\n ", "");
    unfolded
        .lines()
        .filter(|l| l.starts_with(&format!("{name}:")) || l.starts_with(&format!("{name};")))
        .map(|l| l.rsplit_once(':').unwrap().1.to_string())
        .collect()
}

fn value(text: &str, name: &str) -> Option<String> {
    values(text, name).pop()
}

fn has_line(text: &str, line: &str) -> bool {
    text.lines().any(|l| l == line)
}

/// The text of every completed copy of `of`, oldest due first.
fn copies(env: &OwnEnv, of: &str) -> Vec<String> {
    let mut found: Vec<String> = all(env)
        .into_iter()
        .map(|(_, t)| t)
        .filter(|t| value(t, "X-TWYDO-COPY-OF").as_deref() == Some(of))
        .collect();
    found.sort_by_key(|t| (value(t, "DUE"), value(t, "UID")));
    found
}

fn stamp(env: &OwnEnv, uid: &str) -> Option<String> {
    value(&env.file(&format!("work/{uid}.ics")), "X-TWYDO-OCCURRENCE")
}

#[test]
fn completing_keeps_the_copy_and_empties_the_next() {
    let body = format!("{MONTHLY}\n{EVERY_TIME}\n{}", this_time("198.20"));
    let env = env(&[("p", &body)]);
    let mut store = env.store();
    let mut seen: Vec<String> = Vec::new();
    for (n, amount) in [Some("214.50"), Some("230.00"), None]
        .into_iter()
        .enumerate()
    {
        let n = n as i64;
        run(&env, &mut store, &complete("p"), 2 * n + 1);
        let live = env.file("work/p.ics");
        assert!(has_line(&live, EVERY_TIME), "{live}");
        assert!(has_line(&live, EMPTIED), "{live}");
        let new = stamp(&env, "p").unwrap();
        assert!(!seen.contains(&new), "{seen:?} {new}");
        let copy = copies(&env, "p").pop().unwrap();
        // The copy keeps the stamp its occurrence had.
        assert_eq!(value(&copy, "X-TWYDO-OCCURRENCE"), seen.last().cloned());
        seen.push(new.clone());
        if let Some(amount) = amount {
            let op = Op::Edit {
                uid: "p".into(),
                changes: vec![set("Amount", Some(amount), None, Some(&new))],
            };
            run(&env, &mut store, &op, 2 * n + 2);
        }
    }
    let amounts: Vec<Option<String>> = copies(&env, "p").iter().map(|c| env_amount(c)).collect();
    assert_eq!(
        amounts,
        ["198.20", "214.50", "230.00"].map(|a| Some(a.to_string()))
    );
    assert!(copies(&env, "p").iter().all(|c| has_line(c, EVERY_TIME)));
}

/// The value of the first `this time` field.
fn env_amount(text: &str) -> Option<String> {
    text.lines()
        .find_map(|l| l.strip_prefix(EMPTIED))
        .map(str::to_string)
}

/// A subtask of `p` with its own amount and stamp.
fn member(order: u32, extra: &str) -> String {
    format!(
        "RELATED-TO;RELTYPE=PARENT:p\nX-TWYDO-ORDER:{order}\n{extra}\n{}\nX-TWYDO-OCCURRENCE:old-{order}",
        this_time(&order.to_string())
    )
}

fn family() -> OwnEnv {
    let weekly = "RRULE:FREQ=WEEKLY;BYDAY=TU";
    let p = format!("{MONTHLY}\n{}", this_time("0"));
    let dated = member(1, "DUE;VALUE=DATE:20270120");
    let undated = member(2, "X-KEEP:1");
    let done = member(3, &format!("{DONE}\nDUE;VALUE=DATE:20270110"));
    let own = member(4, &format!("DUE;VALUE=DATE:20270119\n{weekly}"));
    let ended = member(
        5,
        &format!("{DONE}\nDUE;VALUE=DATE:20270105\n{weekly};COUNT=1"),
    );
    let cancelled = member(6, "STATUS:CANCELLED");
    let old = member(7, &format!("{DONE}\nX-TWYDO-COPY-OF:dated"));
    env(&[
        ("p", &p),
        ("dated", &dated),
        ("undated", &undated),
        ("done", &done),
        ("own", &own),
        ("ended", &ended),
        ("cancelled", &cancelled),
        ("old", &old),
    ])
}

const ADVANCING: [(&str, u32); 5] = [
    ("dated", 1),
    ("undated", 2),
    ("done", 3),
    ("own", 4),
    ("cancelled", 6),
];

#[test]
fn a_family_advances_its_fields_together() {
    let env = family();
    let before = all(&env);
    let mut store = env.store();
    run(&env, &mut store, &complete("p"), 1);

    let mut stamps = vec![stamp(&env, "p").unwrap()];
    for (uid, n) in ADVANCING {
        let live = env.file(&format!("work/{uid}.ics"));
        assert!(has_line(&live, EMPTIED), "{uid}: {live}");
        let copy = copies(&env, uid)
            .into_iter()
            .find(|c| value(c, "UID") != Some("old".into()))
            .unwrap();
        let new = stamp(&env, uid).unwrap();
        assert_ne!(new, format!("old-{n}"), "{uid}");
        assert!(!stamps.contains(&new), "{uid}: {stamps:?}");
        stamps.push(new);
        assert_eq!(env_amount(&copy), Some(n.to_string()), "{uid}");
        assert_eq!(
            value(&copy, "X-TWYDO-OCCURRENCE"),
            Some(format!("old-{n}")),
            "{uid}"
        );
    }
    // The ended series is copied and kept; the others are left alone.
    for uid in ["ended", "old"] {
        let file = format!("work/{uid}.ics");
        let was = &before.iter().find(|(f, _)| *f == file).unwrap().1;
        assert_eq!(&env.file(&file), was, "{uid}");
    }
    let ended = copies(&env, "ended").pop().unwrap();
    assert_eq!(env_amount(&ended), Some("5".into()));
    assert_eq!(value(&ended, "X-TWYDO-OCCURRENCE"), Some("old-5".into()));
}

#[test]
fn a_changed_member_or_a_new_sibling_blocks_the_family() {
    for (path, text) in [
        (
            "work/ended.ics",
            resource("ended", &member(5, "DUE;VALUE=DATE:20270106")),
        ),
        ("work/late.ics", resource("late", &member(9, "X-KEEP:2"))),
    ] {
        let env = family();
        let mut store = env.store();
        let held = VdirLock::exclusive(&env.state).unwrap();
        store
            .submit(&env.snap(), &complete("p"), "complete", "test", at(1))
            .unwrap();
        drop(held);
        fs::write(env.vdir.join(path), text).unwrap();
        let before = all(&env);
        let drained = store.drain(at(2)).unwrap();
        assert!(
            matches!(drained[0].outcome, DrainOutcome::Refused(_)),
            "{path}: {drained:?}"
        );
        assert_eq!(all(&env), before, "{path}");
    }
}

#[test]
fn a_repeating_subtask_completed_alone_and_a_parent_that_ends() {
    let env = family();
    let mut store = env.store();
    let parent = env.file("work/p.ics");
    run(&env, &mut store, &complete("own"), 1);
    let own = env.file("work/own.ics");
    assert!(has_line(&own, EMPTIED), "{own}");
    assert_ne!(stamp(&env, "own").as_deref(), Some("old-4"));
    assert_eq!(env.file("work/p.ics"), parent);

    let p = format!("{MONTHLY};COUNT=1\n{}", this_time("0"));
    let dated = member(1, "DUE;VALUE=DATE:20270120");
    let env = self::env(&[("p", &p), ("dated", &dated)]);
    let mut store = env.store();
    run(&env, &mut store, &complete("p"), 1);
    for (uid, amount, old) in [("p", "0", None), ("dated", "1", Some("old-1"))] {
        let text = env.file(&format!("work/{uid}.ics"));
        assert_eq!(env_amount(&text), Some(amount.into()), "{uid}");
        assert_eq!(stamp(&env, uid).as_deref(), old, "{uid}");
    }
}

#[test]
fn a_task_without_fields_is_stamped_too() {
    let env = env(&[("p", MONTHLY)]);
    let mut store = env.store();
    run(&env, &mut store, &complete("p"), 1);
    // UID, no previous stamp, the date left, the date entered, no parent: every device must
    // make the same.
    assert_eq!(stamp(&env, "p"), Some(digest("p\n\n20270105\n20270205\n")));
    let copy = copies(&env, "p").pop().unwrap();
    assert_eq!(value(&copy, "X-TWYDO-OCCURRENCE"), None);
    assert!(env.task("p").fields.is_empty());
}

/// The stamp made of these lines.
fn digest(of: &str) -> String {
    Sha256::digest(of.as_bytes())[..16]
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

#[test]
fn the_stamp_is_made_from_the_dates_left_and_entered() {
    let start = "DTSTART;VALUE=DATE:20270107\nRRULE:FREQ=MONTHLY;BYMONTHDAY=7";
    // Written for another due, so it does not count.
    let ignored = format!("{MONTHLY}\nX-TWYDO-SERIES-DUE;VALUE=DATE;X-TWYDO-FOR=20261231:20270103");
    let counted = "DUE;VALUE=DATE:20270109\nRRULE:FREQ=MONTHLY;BYMONTHDAY=5\n\
                   X-TWYDO-SERIES-DUE;VALUE=DATE;X-TWYDO-FOR=20270109:20270105";
    let again = format!("{MONTHLY}\nX-TWYDO-OCCURRENCE:old");
    for (body, of) in [
        (start, "p\n\n20270107\n20270207\n"),
        (ignored.as_str(), "p\n\n20270105\n20270205\n"),
        (counted, "p\n\n20270105\n20270205\n"),
        (again.as_str(), "p\nold\n20270105\n20270205\n"),
    ] {
        let env = env(&[("p", body)]);
        let mut store = env.store();
        run(&env, &mut store, &complete("p"), 1);
        assert_eq!(stamp(&env, "p"), Some(digest(of)), "{of:?}");
    }

    // A member that advances with its parent also takes the parent's new stamp.
    let sub = "RELATED-TO;RELTYPE=PARENT:p\nX-TWYDO-ORDER:1\nX-TWYDO-OCCURRENCE:old";
    let dated = format!("{sub}\nDUE;VALUE=DATE:20270120");
    let parent = digest("p\n\n20270105\n20270205\n");
    let env = env(&[("p", MONTHLY), ("undated", sub), ("dated", &dated)]);
    let mut store = env.store();
    run(&env, &mut store, &complete("p"), 1);
    for (uid, dates) in [("undated", "\n"), ("dated", "20270120\n20270220")] {
        let of = format!("{uid}\nold\n{dates}\n{parent}");
        assert_eq!(stamp(&env, uid), Some(digest(&of)), "{of:?}");
    }
}

const DAILY_AFTER: &str =
    "DUE;VALUE=DATE:20261228\nRRULE:FREQ=DAILY\nX-TWYDO-REPEAT-FROM:COMPLETION";

fn december(day: u32, hour: u32) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 12, day, hour, 0, 0).unwrap()
}

fn complete_on(env: &OwnEnv, at: DateTime<Utc>) {
    env.store().apply(&env.snap(), &complete("p"), at).unwrap();
}

fn daily_env() -> OwnEnv {
    let body = format!("{DAILY_AFTER}\n{}", this_time("214"));
    env(&[("p", &body)])
}

fn open_card(env: &OwnEnv) -> Form {
    let task = env.task("p");
    Form::open(&task, false, chrono_tz::UTC).with_file(Some("rev"), false)
}

#[test]
fn next_occurrences_of_different_days_have_different_stamps() {
    let (first, second, same) = (daily_env(), daily_env(), daily_env());
    complete_on(&first, december(28, 9));
    complete_on(&second, december(29, 9));
    complete_on(&same, december(28, 17));
    assert_ne!(stamp(&first, "p"), stamp(&second, "p"));
    assert_eq!(stamp(&first, "p"), stamp(&same, "p"), "the same day");

    // Typed for the one, carried onto the other: it expires.
    let mut typed = open_card(&first);
    typed.row_text_mut(0).unwrap().push_str("215");
    let (card, rebased) = typed.rebase(open_card(&second));
    assert_eq!(
        rebased.expired,
        ["Amount 215 was for 29 Dec, now completed"]
    );
    assert_eq!(card.custom.rows[0].value, "");
}

#[test]
fn a_completion_undone_and_done_on_another_day_is_another_occurrence() {
    let env = daily_env();
    let mut store = env.store();
    let complete_at = |store: &mut Store, day| {
        store
            .apply(&env.snap(), &complete("p"), december(day, 9))
            .unwrap();
        stamp(&env, "p").unwrap()
    };
    let first = complete_at(&mut store, 28);
    store.undo_last(december(28, 10)).unwrap();
    assert_eq!(complete_at(&mut store, 28), first, "the same day");
    store.undo_last(december(28, 11)).unwrap();
    assert_ne!(complete_at(&mut store, 29), first);
}

#[test]
fn members_of_a_parent_completed_on_different_days_have_different_stamps() {
    let sub = "RELATED-TO;RELTYPE=PARENT:p\nX-TWYDO-ORDER:1\nX-TWYDO-OCCURRENCE:old";
    let dated = format!("{sub}\nDUE;VALUE=DATE:20261228");
    let family = || env(&[("p", DAILY_AFTER), ("undated", sub), ("dated", &dated)]);
    let (first, second) = (family(), family());
    complete_on(&first, december(28, 9));
    complete_on(&second, december(29, 9));
    for uid in ["undated", "dated"] {
        assert_ne!(stamp(&first, uid), stamp(&second, uid), "{uid}");
    }
}

#[test]
fn what_a_change_is_tied_to() {
    let (series, this) = (Some(Some(Per::Series)), Some(Some(Per::Occurrence)));
    let (absent, unclear) = (None, Some(None));
    // Stored, then the kind asked for; none asked for is a removal.
    for (stored, result, tied) in [
        (absent, Some(Per::Occurrence), true),
        (absent, Some(Per::Series), false),
        (absent, None, false),
        (unclear, Some(Per::Occurrence), true),
        (unclear, Some(Per::Series), true),
        (unclear, None, true),
        (series, Some(Per::Occurrence), true),
        (series, Some(Per::Series), false),
        (series, None, false),
        (this, Some(Per::Occurrence), true),
        (this, Some(Per::Series), true),
        (this, None, true),
    ] {
        assert_eq!(
            tied_to_occurrence(stored, result),
            tied,
            "{stored:?} {result:?}"
        );
    }
}

#[test]
fn completing_early_with_the_same_due_changes_the_stamp() {
    // Seven days from today (the 12th) is the due the task already has.
    let body = format!(
        "DUE;VALUE=DATE:20270119\nRRULE:FREQ=WEEKLY\nX-TWYDO-REPEAT-FROM:COMPLETION\n{}\n\
         X-TWYDO-OCCURRENCE:first",
        this_time("198.20")
    );
    let env = env(&[("p", &body)]);
    let mut store = env.store();
    run(&env, &mut store, &complete("p"), 1);
    let live = env.file("work/p.ics");
    assert_eq!(value(&live, "DUE").as_deref(), Some("20270119"));
    assert!(has_line(&live, EMPTIED), "{live}");
    let second = stamp(&env, "p").unwrap();
    assert_ne!(second, "first");
    run(&env, &mut store, &complete("p"), 2);
    let live = env.file("work/p.ics");
    assert_eq!(value(&live, "DUE").as_deref(), Some("20270119"));
    assert_ne!(stamp(&env, "p"), Some(second));
}

#[test]
fn one_time_and_last_completions_keep_fields() {
    let amount = this_time("198.20");
    let once = format!("{amount}\nX-TWYDO-OCCURRENCE:first");
    let last = format!("{MONTHLY};COUNT=1\n{amount}\nX-TWYDO-OCCURRENCE:first");
    let env = env(&[("once", &once), ("last", &last)]);
    let mut store = env.store();
    for (n, uid) in ["once", "last"].into_iter().enumerate() {
        run(&env, &mut store, &complete(uid), n as i64 + 1);
        let text = env.file(&format!("work/{uid}.ics"));
        assert!(has_line(&text, &amount), "{uid}: {text}");
        assert_eq!(stamp(&env, uid).as_deref(), Some("first"), "{uid}");
    }
}

#[test]
fn reopen_undo_and_redo_keep_or_restore_fields() {
    let body = format!(
        "{MONTHLY}\n{EVERY_TIME}\n{}\nX-TWYDO-OCCURRENCE:first",
        this_time("198.20")
    );
    let env = env(&[("p", &body)]);
    let mut store = env.store();
    let before = all(&env);
    run(&env, &mut store, &complete("p"), 1);
    let after = all(&env);
    store.undo_last(at(2)).unwrap();
    assert_eq!(all(&env), before);
    store.redo_last(at(3)).unwrap();
    assert_eq!(all(&env), after);
    // Completed anew after an undo, it is the same occurrence and gets the same stamp.
    let first_time = stamp(&env, "p");
    store.undo_last(at(3)).unwrap();
    run(&env, &mut store, &complete("p"), 3);
    assert_eq!(stamp(&env, "p"), first_time);
    let copy = value(&copies(&env, "p")[0], "UID").unwrap();
    run(&env, &mut store, &Op::Reopen { uid: copy }, 4);
    let reopened = all(&env)
        .into_iter()
        .map(|(_, t)| t)
        .find(|t| value(t, "UID") != Some("p".into()) && env_amount(t).is_some())
        .unwrap();
    assert_eq!(env_amount(&reopened).as_deref(), Some("198.20"));
    assert_eq!(
        value(&reopened, "X-TWYDO-OCCURRENCE").as_deref(),
        Some("first")
    );
    assert!(has_line(&env.file("work/p.ics"), EMPTIED));
}

#[test]
fn moving_reparenting_and_repeat_changes_keep_fields() {
    // Every task has values of its own, so one that lands on another task is seen.
    let fields = |uid: &str| {
        format!(
            "X-TWYDO-FIELD;X-NAME=Supplier;X-PER=SERIES:{uid}@supplier.example\n{}\n\
             X-TWYDO-OCCURRENCE:first-{uid}",
            this_time(&format!("amount of {uid}"))
        )
    };
    let plain = fields("p");
    let dated = format!("DUE;VALUE=DATE:20270105\n{plain}");
    let repeating = format!("{MONTHLY}\n{plain}");
    let top = fields("s");
    let sub = format!("RELATED-TO;RELTYPE=PARENT:p\nX-TWYDO-ORDER:1\n{top}");
    let edit = |uid: &str, change: Change| Op::Edit {
        uid: uid.into(),
        changes: vec![change],
    };
    let reparent = |uid: &str, parent: Option<&str>| Op::Reparent {
        uid: uid.into(),
        collection: "work".into(),
        parent: parent.map(str::to_string),
    };
    let day = |d| Due::Date(NaiveDate::from_ymd_opt(2027, 2, d).unwrap());
    let move_home = |uid: &str| Op::Move {
        uid: uid.into(),
        to: "home".into(),
    };
    let monthly = RepeatSpec {
        rule: RRule {
            freq: Freq::Monthly,
            interval: 1,
            by_day: vec![],
            by_month_day: vec![],
            by_month: vec![],
            by_set_pos: vec![],
            end: End::Never,
            unknown: vec![],
        },
        from_completion: false,
    };
    // The tasks before, the operation, and where each is after it: its list and its parent.
    type Place<'a> = (&'a str, &'a str, Option<&'a str>);
    type Case<'a> = (Vec<(&'a str, &'a str)>, Op, Vec<Place<'a>>);
    let family = || vec![("p", repeating.as_str()), ("s", sub.as_str())];
    let alone = || vec![("p", repeating.as_str())];
    let cases: Vec<Case> = vec![
        (
            family(),
            move_home("p"),
            vec![("p", "home", None), ("s", "home", Some("p"))],
        ),
        (
            family(),
            move_home("s"),
            vec![("p", "work", None), ("s", "home", None)],
        ),
        (
            vec![("p", &plain), ("s", &top)],
            reparent("s", Some("p")),
            vec![("p", "work", None), ("s", "work", Some("p"))],
        ),
        (
            vec![("p", &plain), ("s", &sub)],
            reparent("s", None),
            vec![("p", "work", None), ("s", "work", None)],
        ),
        (
            alone(),
            edit("p", Change::DueOnce(day(9))),
            vec![("p", "work", None)],
        ),
        (
            alone(),
            edit("p", Change::Repeat(None)),
            vec![("p", "work", None)],
        ),
        (
            vec![("p", &dated), ("s", &sub)],
            edit("p", Change::Repeat(Some(monthly))),
            vec![("p", "work", None), ("s", "work", Some("p"))],
        ),
    ];
    for (tasks, op, places) in cases {
        let env = env(&tasks);
        let mut store = env.store();
        run(&env, &mut store, &op, 1);
        let files = all(&env);
        // The title never changes, so it finds a task under its new UID.
        let titled = |uid: &str| {
            let title = format!("SUMMARY:{uid}");
            let found: Vec<_> = files.iter().filter(|(_, t)| has_line(t, &title)).collect();
            assert_eq!(found.len(), 1, "{op:?}: {uid}");
            found[0].clone()
        };
        for (uid, list, parent) in places {
            let (path, text) = titled(uid);
            let what = format!("{op:?}: {uid}\n{text}");
            assert!(path.starts_with(&format!("{list}/")), "{what}");
            let linked = parent.map(|p| value(&titled(p).1, "UID").unwrap());
            assert_eq!(value(&text, "RELATED-TO"), linked, "{what}");
            for line in fields(uid).replace("\n", "\r\n").lines() {
                assert!(has_line(&text, line), "{what}");
            }
        }
    }
}

#[test]
fn unclear_kinds_survive_completion_byte_for_byte() {
    let lines = [
        "X-TWYDO-FIELD;X-NAME=Amount;X-FOO=bar:198.20 PLN",
        "X-TWYDO-FIELD;X-NAME=Other;X-PER=SOMETIMES:a\\Nb,c",
        "X-TWYDO-FIELD;X-NAME=Twice;X-PER=OCCURRENCE;X-PER=OCCURRENCE:x",
    ];
    let body = format!("{MONTHLY}\n{}", lines.join("\n"));
    let env = env(&[("p", &body)]);
    let mut store = env.store();
    run(&env, &mut store, &complete("p"), 1);
    let live = env.file("work/p.ics");
    let copy = copies(&env, "p").pop().unwrap();
    for line in lines {
        assert!(has_line(&live, line), "{live}");
        assert!(has_line(&copy, line), "{copy}");
    }
}

#[test]
fn an_over_long_this_time_value_is_emptied() {
    let long = "x".repeat(501);
    let line = folded(&format!(
        "X-TWYDO-FIELD;X-NAME=Amount;X-PER=OCCURRENCE;X-FOO=bar:{long}"
    ));
    // `resource` writes the line breaks.
    let body = format!("{MONTHLY}\n{}", line.replace("\r\n", "\n"));
    let env = env(&[("p", &body)]);
    let mut store = env.store();
    run(&env, &mut store, &complete("p"), 1);
    let live = env.file("work/p.ics");
    assert!(
        has_line(
            &live,
            "X-TWYDO-FIELD;X-NAME=Amount;X-PER=OCCURRENCE;X-FOO=bar:"
        ),
        "{live}"
    );
    assert!(copies(&env, "p")[0].replace("\r\n ", "").contains(&long));
}

#[test]
fn redo_after_another_completion_is_refused() {
    let body = format!("{MONTHLY}\n{}", this_time("198.20"));
    let env = env(&[("p", &body)]);
    let mut store = env.store();
    run(&env, &mut store, &complete("p"), 1);
    store.undo_last(at(2)).unwrap();
    // Another device completes the occurrence meanwhile.
    let mut other = env.store();
    run(&env, &mut other, &complete("p"), 3);
    let before = all(&env);
    assert!(store.redo_last(at(4)).is_err());
    assert_eq!(all(&env), before);
}

/// One version of a task with these extra lines in its VTODO.
fn version(lines: &[&str]) -> String {
    ["BEGIN:VCALENDAR", "VERSION:2.0", "BEGIN:VTODO", "UID:t"]
        .iter()
        .chain(lines)
        .chain(&["END:VTODO", "END:VCALENDAR", ""])
        .copied()
        .collect::<Vec<_>>()
        .join("\r\n")
}

fn differences(local: &[&str], remote: &[&str]) -> Vec<FieldDiff> {
    field_differences(&version(local), &version(remote))
}

fn diff(name: &str, local: Option<&str>, remote: Option<&str>) -> FieldDiff {
    FieldDiff {
        name: name.to_string(),
        local: local.map(str::to_string),
        remote: remote.map(str::to_string),
        local_per: None,
        remote_per: None,
    }
}

#[test]
fn versions_that_differ_only_in_an_amount_show_both_amounts() {
    let local = [
        "X-TWYDO-FIELD;X-NAME=Supplier;X-PER=SERIES:Water",
        "X-TWYDO-FIELD;X-NAME=Amount;X-PER=OCCURRENCE:198.20 PLN",
    ];
    let remote = [
        "X-TWYDO-FIELD;X-NAME=Supplier;X-PER=SERIES:Water",
        "X-TWYDO-FIELD;X-NAME=amount;X-PER=OCCURRENCE:214.50 PLN",
    ];
    assert_eq!(
        differences(&local, &remote),
        [diff("Amount", Some("198.20 PLN"), Some("214.50 PLN"))]
    );
}

#[test]
fn fields_on_one_side_and_empty_values_are_differences() {
    let local = [
        "X-TWYDO-FIELD;X-NAME=Here;X-PER=SERIES:a",
        "X-TWYDO-FIELD;X-NAME=Amount;X-PER=SERIES:",
        "X-TWYDO-FIELD;X-NAME=Twice;X-PER=SERIES:one",
        "X-TWYDO-FIELD;X-NAME=Twice;X-PER=SERIES:two",
    ];
    let remote = [
        "X-TWYDO-FIELD;X-NAME=There;X-PER=SERIES:b",
        "X-TWYDO-FIELD;X-NAME=Twice;X-PER=SERIES:one",
        "X-TWYDO-FIELD;X-NAME=Twice;X-PER=SERIES:three",
        "X-TWYDO-FIELD;X-NAME=Amount;X-PER=SERIES:3",
    ];
    assert_eq!(
        differences(&local, &remote),
        [
            diff("Here", Some("a"), None),
            diff("Amount", Some("—"), Some("3")),
            diff("Twice", Some("two"), Some("three")),
            diff("There", None, Some("b")),
        ]
    );
}

#[test]
fn a_kind_change_is_a_difference() {
    let local = ["X-TWYDO-FIELD;X-NAME=Amount;X-PER=OCCURRENCE:3"];
    let remote = ["X-TWYDO-FIELD;X-NAME=Amount;X-PER=SERIES:3"];
    assert_eq!(
        differences(&local, &remote),
        [FieldDiff {
            local_per: Some(Per::Occurrence),
            remote_per: Some(Per::Series),
            ..diff("Amount", Some("3"), Some("3"))
        }]
    );
    let unknown = ["X-TWYDO-FIELD;X-NAME=Amount;X-PER=MONTH:3"];
    assert_eq!(
        differences(&unknown, &remote),
        [FieldDiff {
            remote_per: Some(Per::Series),
            ..diff("Amount", Some("kind unknown"), Some("3"))
        }]
    );
}

#[test]
fn the_same_text_escaped_differently_is_no_difference() {
    let local = [r"X-TWYDO-FIELD;X-NAME=Note;X-PER=SERIES:a\, b\; c"];
    let remote = ["X-TWYDO-FIELD;X-PER=series;X-NAME=Note:a, b; c"];
    assert_eq!(differences(&local, &remote), []);
}

#[test]
fn unknown_kinds_that_differ_are_listed_without_their_values() {
    let local = ["X-TWYDO-FIELD;X-NAME=Code;X-PER=MONTH:hidden-one"];
    let remote = ["X-TWYDO-FIELD;X-NAME=Code:hidden-two"];
    assert_eq!(
        differences(&local, &remote),
        [diff("Code", Some("kind unknown"), Some("kind unknown"))]
    );
    assert_eq!(differences(&local, &local), []);
}

#[test]
fn an_unreadable_version_lists_no_differences() {
    let readable = version(&["X-TWYDO-FIELD;X-NAME=Amount;X-PER=SERIES:3"]);
    for unreadable in [
        "not a calendar",
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nEND:VCALENDAR\r\n",
    ] {
        assert_eq!(field_differences(unreadable, &readable), [], "{unreadable}");
        assert_eq!(field_differences(&readable, unreadable), [], "{unreadable}");
    }
}
