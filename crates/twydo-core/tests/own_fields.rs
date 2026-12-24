//! Reading custom fields and the occurrence stamp (design section 4).

use std::fs;

use chrono_tz::Tz;
use twydo_core::config::StorageFormat;
use twydo_core::model::Task;
use twydo_core::model::fields::{CustomField, Per, Unclear, check_name, check_value};
use twydo_core::vdir::load_as;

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
