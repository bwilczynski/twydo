use std::fs;
use std::path::Path;

use chrono_tz::Tz;
use twydo_core::config::StorageFormat;
use twydo_core::model::Task;
use twydo_core::store::journal::Write;
use twydo_core::vdir::{LoadReport, load, load_as};

const WARSAW: Tz = Tz::Europe__Warsaw;

fn dir(case: &str) -> String {
    format!(
        "{}/tests/data/own/classify/{case}",
        env!("CARGO_MANIFEST_DIR")
    )
}

fn load_case(case: &str) -> LoadReport {
    let r = load_as(Path::new(&dir(case)), StorageFormat::New, WARSAW).unwrap();
    assert!(r.errors.is_empty(), "{:?}", r.errors);
    r
}

fn task<'a>(r: &'a LoadReport, uid: &str) -> &'a Task {
    r.tasks.iter().find(|t| t.uid == uid).unwrap()
}

fn blocked<'a>(r: &'a LoadReport, uid: &str) -> Option<&'a str> {
    task(r, uid).blocked.as_deref()
}

#[test]
fn a_clean_family_is_writable() {
    let r = load_case("clean-family");
    assert_eq!(r.tasks.len(), 3);
    for t in &r.tasks {
        assert_eq!(t.blocked, None, "{}", t.uid);
    }
    assert_eq!(task(&r, "a").parent.as_deref(), Some("top"));
}

#[test]
fn default_loading_classifies_duplicate_uids() {
    let r = load(Path::new(&dir("duplicate-uid"))).unwrap();
    assert!(
        r.tasks
            .iter()
            .any(|t| t.blocked.as_deref() == Some("duplicate UID"))
    );
}

#[test]
fn reason_1_2do_metadata() {
    let r = load_case("2do-format");
    assert_eq!(blocked(&r, "t"), Some("2Do format"));
}

#[test]
fn reason_2_overrides_and_extra_dates() {
    let msg = Some("recurrence overrides or extra dates are not supported");
    assert_eq!(blocked(&load_case("overrides"), "t"), msg);
    assert_eq!(blocked(&load_case("rdate"), "t"), msg);
    assert_eq!(blocked(&load_case("exdate"), "t"), msg);
}

#[test]
fn reason_3_status() {
    assert_eq!(
        blocked(&load_case("in-process"), "t"),
        Some("status in progress is not supported")
    );
    assert_eq!(blocked(&load_case("cancelled"), "t"), None);
}

#[test]
fn reason_4_two_parents() {
    let r = load_case("two-parents");
    assert_eq!(blocked(&r, "t"), Some("more than one parent"));
    assert_eq!(blocked(&r, "p1"), None);
}

#[test]
fn reason_5_duplicate_uid() {
    let r = load_case("duplicate-uid");
    let dups: Vec<_> = r.tasks.iter().filter(|t| t.uid == "dup").collect();
    assert_eq!(dups.len(), 2);
    for t in dups {
        assert_eq!(t.blocked.as_deref(), Some("duplicate UID"));
    }
    // Neither copy is a parent.
    assert_eq!(task(&r, "child").parent, None);
    assert_eq!(blocked(&r, "child"), Some("parent not found"));
}

#[test]
fn reason_6_repeat_rule() {
    let r = load_case("repeat-rule");
    let reason = |u| blocked(&r, u).unwrap_or("").to_string();
    assert!(
        reason("bad").starts_with("repeat rule not supported: "),
        "{}",
        reason("bad")
    );
    assert!(reason("u").starts_with("repeat rule not supported: "));
    assert!(reason("zb").starts_with("repeat rule not supported: "));
    assert_eq!(reason("nd"), "repeat rule not supported: no date");
    for ok in ["d", "f", "z"] {
        assert_eq!(blocked(&r, ok), None, "{ok}");
    }
}

#[test]
fn reason_7_parent_not_found() {
    let r = load_case("parent-missing");
    assert_eq!(blocked(&r, "t"), Some("parent not found"));
    assert_eq!(task(&r, "t").parent, None);
}

#[test]
fn reason_8_parent_cycle() {
    let r = load_case("parent-cycle");
    for u in ["a", "b"] {
        assert_eq!(blocked(&r, u), Some("parent cycle"));
        assert_eq!(task(&r, u).parent, None);
    }
}

#[test]
fn reason_9_third_level() {
    let r = load_case("third-level");
    assert_eq!(blocked(&r, "leaf"), Some("third level"));
    assert_eq!(task(&r, "leaf").parent.as_deref(), Some("top"));
    assert_eq!(blocked(&r, "mid"), None);
    assert_eq!(task(&r, "mid").parent.as_deref(), Some("top"));
    assert_eq!(blocked(&r, "top"), None);
}

#[test]
fn reason_10_start_and_due() {
    let r = load_case("start-due");
    let msg = Some("start and due do not fit together");
    assert_eq!(blocked(&r, "mixed"), msg);
    assert_eq!(blocked(&r, "equal"), msg);
    assert_eq!(blocked(&r, "ok"), None);
}

#[test]
fn an_earlier_reason_wins_but_the_tree_is_still_fixed() {
    // A task in progress under a missing parent: blocked for its status, shown top-level.
    let tmp = std::env::temp_dir().join(format!("twydo-own-classify-{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(tmp.join("work")).unwrap();
    fs::write(
        tmp.join("work/c.ics"),
        "BEGIN:VCALENDAR\r\nBEGIN:VTODO\r\nUID:c\r\nSUMMARY:C\r\nSTATUS:IN-PROCESS\r\nRELATED-TO:nobody\r\nEND:VTODO\r\nEND:VCALENDAR\r\n",
    )
    .unwrap();
    let r = load_as(&tmp, StorageFormat::New, WARSAW).unwrap();
    let _ = fs::remove_dir_all(&tmp);
    assert_eq!(
        blocked(&r, "c"),
        Some("status in progress is not supported")
    );
    assert_eq!(task(&r, "c").parent, None);
}

#[test]
fn classification_is_redone_after_overlay() {
    let root = dir("duplicate-uid");
    let mut r = load_case("duplicate-uid");
    assert_eq!(blocked(&r, "child"), Some("parent not found"));
    let two = Path::new(&root).join("work/two.ics");
    let before = fs::read_to_string(&two).unwrap();
    r.overlay_writes(
        Path::new(&root),
        &[Write {
            path: "work/two.ics".to_string(),
            before: Some(before),
            after: None,
        }],
    );
    assert_eq!(blocked(&r, "dup"), None);
    assert_eq!(task(&r, "child").parent.as_deref(), Some("dup"));
    assert_eq!(blocked(&r, "child"), None);
}

#[test]
fn more_than_one_uid_is_read_only() {
    assert_eq!(
        blocked(&load_case("two-uids"), "t"),
        Some("more than one UID")
    );
}

#[test]
fn a_three_member_cycle_is_blocked_throughout() {
    let r = load_case("cycle3");
    for u in ["a", "b", "c"] {
        assert_eq!(blocked(&r, u), Some("parent cycle"), "{u}");
        assert_eq!(task(&r, u).parent, None);
    }
}

#[test]
fn a_fourth_level_hangs_under_the_top() {
    let r = load_case("chain4");
    assert_eq!(blocked(&r, "a"), None);
    assert_eq!(blocked(&r, "b"), None);
    for u in ["c", "d"] {
        assert_eq!(blocked(&r, u), Some("third level"), "{u}");
        assert_eq!(task(&r, u).parent.as_deref(), Some("a"));
    }
}

#[test]
fn start_and_due_compare_as_instants() {
    let r = load_case("zones");
    let msg = Some("start and due do not fit together");
    assert_eq!(blocked(&r, "utc-after"), msg);
    assert_eq!(blocked(&r, "zoned-before"), None);
    // 09:00 floating (Warsaw) before 10:00 Warsaw; the unknown zone reads as Warsaw time.
    assert_eq!(blocked(&r, "float-mix"), None);
    assert_eq!(blocked(&r, "two-zones"), None);
    assert_eq!(blocked(&r, "unknown-zone"), None);
    assert!(
        task(&r, "unknown-zone")
            .warnings
            .iter()
            .any(|w| w.contains("Nowhere/Land")),
        "{:?}",
        task(&r, "unknown-zone").warnings
    );
}

#[test]
fn a_task_without_readable_source_is_blocked() {
    let root = dir("clean-family");
    let mut r = load_case("clean-family");
    r.sources.remove(&Path::new(&root).join("work/a.ics"));
    r.overlay_writes(Path::new(&root), &[]);
    assert_eq!(blocked(&r, "a"), Some("unreadable"));
    assert_eq!(task(&r, "a").parent, None);
}

/// Loads `files` (name, text) of one collection as the new format under `tz`.
fn load_files(tag: &str, files: &[(&str, &str)], tz: Tz) -> LoadReport {
    let tmp = std::env::temp_dir().join(format!("twydo-own-r3-{}-{tag}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(tmp.join("work")).unwrap();
    for (name, text) in files {
        let text = text.replace('\n', "\r\n");
        fs::write(tmp.join("work").join(name), text).unwrap();
    }
    let r = load_as(&tmp, StorageFormat::New, tz).unwrap();
    let _ = fs::remove_dir_all(&tmp);
    r
}

fn todo(body: &str) -> String {
    format!("BEGIN:VCALENDAR\nBEGIN:VTODO\n{body}\nEND:VTODO\nEND:VCALENDAR\n")
}

#[test]
fn repeated_singleton_properties_are_blocked() {
    let cases = [
        ("RRULE", "RRULE:FREQ=DAILY\nRRULE:FREQ=WEEKLY"),
        ("DUE", "DUE:20270310T090000Z\nDUE:20270311T090000Z"),
        (
            "DTSTART",
            "DTSTART:20270310T090000Z\nDTSTART:20270309T090000Z",
        ),
        ("STATUS", "STATUS:NEEDS-ACTION\nSTATUS:COMPLETED"),
        ("X-TWYDO-ORDER", "X-TWYDO-ORDER:1\nX-TWYDO-ORDER:2"),
    ];
    for (name, props) in cases {
        let text = todo(&format!("UID:t\nSUMMARY:T\n{props}"));
        let r = load_files(&format!("rep-{name}"), &[("t.ics", &text)], WARSAW);
        assert_eq!(blocked(&r, "t"), Some(format!("repeated {name}").as_str()));
    }
}

#[test]
fn a_missing_or_blank_uid_is_blocked() {
    let none = todo("SUMMARY:T");
    let blank = todo("UID:  \nSUMMARY:T");
    let r = load_files("nouid", &[("a.ics", &none), ("b.ics", &blank)], WARSAW);
    assert_eq!(r.tasks.len(), 2);
    for t in &r.tasks {
        assert_eq!(
            t.blocked.as_deref(),
            Some("missing UID"),
            "{}",
            t.path.display()
        );
    }
}

#[test]
fn a_date_that_does_not_parse_is_blocked() {
    for name in ["DUE", "DTSTART"] {
        let text = todo(&format!("UID:t\nSUMMARY:T\n{name}:garbage"));
        let r = load_files(&format!("bad-{name}"), &[("t.ics", &text)], WARSAW);
        assert_eq!(blocked(&r, "t"), Some(format!("invalid {name}").as_str()));
    }
}

#[test]
fn an_unsupported_status_is_blocked() {
    let ok = todo("UID:a\nSUMMARY:A\nSTATUS:NEEDS-ACTION");
    let done = todo("UID:b\nSUMMARY:B\nSTATUS:COMPLETED");
    let odd = todo("UID:c\nSUMMARY:C\nSTATUS:DRAFT");
    let r = load_files(
        "status",
        &[("a.ics", &ok), ("b.ics", &done), ("c.ics", &odd)],
        WARSAW,
    );
    assert_eq!(blocked(&r, "a"), None);
    assert_eq!(blocked(&r, "b"), None);
    assert_eq!(blocked(&r, "c"), Some("status DRAFT is not supported"));
}

#[test]
fn a_uid_in_another_resources_extra_uid_is_a_duplicate() {
    let ab = todo("UID:a\nUID:b\nSUMMARY:AB");
    let b = todo("UID:b\nSUMMARY:B");
    let child = todo("UID:c\nSUMMARY:C\nRELATED-TO:b");
    let r = load_files(
        "multiuid",
        &[("ab.ics", &ab), ("b.ics", &b), ("c.ics", &child)],
        WARSAW,
    );
    assert_eq!(blocked(&r, "a"), Some("more than one UID"));
    assert_eq!(blocked(&r, "b"), Some("duplicate UID"));
    assert_eq!(blocked(&r, "c"), Some("parent not found"));
    assert_eq!(task(&r, "c").parent, None);
}

#[test]
fn a_parent_in_another_list_is_shown_top_level() {
    let tmp = std::env::temp_dir().join(format!("twydo-own-r3-{}-lists", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(tmp.join("one")).unwrap();
    fs::create_dir_all(tmp.join("two")).unwrap();
    fs::write(
        tmp.join("one/p.ics"),
        todo("UID:p\nSUMMARY:P").replace('\n', "\r\n"),
    )
    .unwrap();
    fs::write(
        tmp.join("two/c.ics"),
        todo("UID:c\nSUMMARY:C\nRELATED-TO:p").replace('\n', "\r\n"),
    )
    .unwrap();
    let r = load_as(&tmp, StorageFormat::New, WARSAW).unwrap();
    let _ = fs::remove_dir_all(&tmp);
    assert_eq!(blocked(&r, "c"), Some("parent in another list"));
    assert_eq!(task(&r, "c").parent, None);
    assert_eq!(blocked(&r, "p"), None);
}

#[test]
fn plain_monthly_and_yearly_repeat_only_after_done() {
    let due = "DUE;VALUE=DATE:20270310";
    let monthly = todo(&format!("UID:m\nSUMMARY:M\n{due}\nRRULE:FREQ=MONTHLY"));
    let after = todo(&format!(
        "UID:am\nSUMMARY:AM\n{due}\nRRULE:FREQ=MONTHLY\nX-TWYDO-REPEAT-FROM:COMPLETION"
    ));
    let yearly = todo(&format!("UID:y\nSUMMARY:Y\n{due}\nRRULE:FREQ=YEARLY"));
    let dated = todo(&format!(
        "UID:d\nSUMMARY:D\n{due}\nRRULE:FREQ=MONTHLY;BYMONTHDAY=10"
    ));
    let r = load_files(
        "plain",
        &[
            ("m.ics", &monthly),
            ("am.ics", &after),
            ("y.ics", &yearly),
            ("d.ics", &dated),
        ],
        WARSAW,
    );
    assert!(
        blocked(&r, "m")
            .unwrap()
            .starts_with("repeat rule not supported: ")
    );
    assert!(
        blocked(&r, "y")
            .unwrap()
            .starts_with("repeat rule not supported: ")
    );
    assert_eq!(blocked(&r, "am"), None);
    assert_eq!(blocked(&r, "d"), None);
}

#[test]
fn floating_values_are_read_in_the_configured_zone() {
    let text =
        todo("UID:t\nSUMMARY:T\nDTSTART:20270310T090000\nDUE;TZID=Europe/Warsaw:20270310T100000");
    let w = load_files("float-w", &[("t.ics", &text)], WARSAW);
    assert_eq!(blocked(&w, "t"), None);
    // In UTC the floating 09:00 is 09:00Z, the same instant as 10:00 Warsaw.
    let u = load_files("float-u", &[("t.ics", &text)], Tz::UTC);
    assert_eq!(blocked(&u, "t"), Some("start and due do not fit together"));
}

#[test]
fn a_date_and_a_date_time_stay_blocked() {
    let text = todo("UID:t\nSUMMARY:T\nDTSTART;VALUE=DATE:20270310\nDUE:20270311T090000Z");
    let r = load_files("datemix", &[("t.ics", &text)], WARSAW);
    assert_eq!(blocked(&r, "t"), Some("start and due do not fit together"));
}

#[test]
fn a_multi_fault_file_shows_its_first_reason_and_is_not_a_parent() {
    let bad = todo(
        "UID:p\nSUMMARY:P\nX-2DOAPP-METADATA:x\nDUE:20270310T090000Z\nDUE:20270311T090000Z\nSTATUS:DRAFT",
    );
    let dup = todo("UID:p\nSUMMARY:P2");
    let child = todo("UID:c\nSUMMARY:C\nRELATED-TO:p");
    let r = load_files(
        "multi",
        &[("p1.ics", &bad), ("p2.ics", &dup), ("c.ics", &child)],
        WARSAW,
    );
    assert!(
        r.tasks
            .iter()
            .filter(|t| t.uid == "p")
            .all(|t| t.blocked.as_deref() == Some("2Do format")
                || t.blocked.as_deref().is_some_and(|why| why.contains("UID")))
    );
    let p1 = r.tasks.iter().find(|t| t.path.ends_with("p1.ics")).unwrap();
    assert_eq!(p1.blocked.as_deref(), Some("2Do format"));
    assert_eq!(blocked(&r, "c"), Some("parent not found"));
}

#[test]
fn an_unknown_zone_warns_once_in_a_new_format_snapshot() {
    let r = load_case("zones");
    let snap = twydo_core::views::Snapshot::new(
        r,
        twydo_core::config::Config::with_vdir(dir("zones").into()),
    );
    let t = snap.tasks.iter().find(|t| t.uid == "unknown-zone").unwrap();
    let n = t
        .warnings
        .iter()
        .filter(|w| w.contains("Nowhere/Land"))
        .count();
    assert_eq!(n, 1, "{:?}", t.warnings);
}

fn moved(tag: &str, props: &str) -> LoadReport {
    let text = todo(&format!("UID:t\nSUMMARY:T\n{props}"));
    load_files(&format!("series-{tag}"), &[("t.ics", &text)], WARSAW)
}

#[test]
fn series_due_is_ignored_when() {
    const DUE: &str = "DUE;VALUE=DATE:20261228";
    const RULE: &str = "RRULE:FREQ=MONTHLY;BYMONTHDAY=-1";
    const SERIES: &str = "X-TWYDO-SERIES-DUE;VALUE=DATE;X-TWYDO-FOR=20261228:20261231";
    let prop = |params: &str, value: &str| format!("X-TWYDO-SERIES-DUE;VALUE=DATE{params}:{value}");
    let ok = |series: &str| format!("{DUE}\n{RULE}\n{series}");
    let cases: Vec<(&str, String)> = vec![
        ("two-properties", ok(&format!("{SERIES}\n{SERIES}"))),
        ("unparsable", ok(&prop(";X-TWYDO-FOR=20261228", "garbage"))),
        ("no-for", ok(&prop("", "20261231"))),
        (
            "repeated-for",
            ok(&prop(
                ";X-TWYDO-FOR=20261228;X-TWYDO-FOR=20261228",
                "20261231",
            )),
        ),
        (
            "two-for-values",
            ok(&prop(";X-TWYDO-FOR=20261228,20261228", "20261231")),
        ),
        ("stale", ok(&prop(";X-TWYDO-FOR=20261229", "20261231"))),
        (
            "no-due",
            format!("DTSTART;VALUE=DATE:20261201\n{RULE}\n{SERIES}"),
        ),
        (
            "until-form",
            format!(
                "{DUE}\n{RULE};UNTIL=20271231\n\
                 X-TWYDO-SERIES-DUE;X-TWYDO-FOR=20261228:20261231T090000"
            ),
        ),
        ("no-rule", format!("{DUE}\n{SERIES}")),
        (
            "unsupported-rule",
            format!("{DUE}\nRRULE:FREQ=HOURLY\n{SERIES}"),
        ),
        (
            "off-the-rule",
            ok(&prop(";X-TWYDO-FOR=20261228", "20261230")),
        ),
    ];
    for (tag, props) in cases {
        let r = moved(tag, &props);
        assert_eq!(task(&r, "t").series_due, None, "{tag}");
        let why = blocked(&r, "t");
        if tag == "unsupported-rule" {
            assert!(
                why.is_some_and(|w| w.starts_with("repeat rule not supported")),
                "{why:?}"
            );
        } else {
            assert_eq!(why, None, "{tag}");
        }
    }
}

#[test]
fn until_is_checked_against_the_series_due() {
    let r = moved(
        "until",
        "DUE:20261228T090000\n\
         RRULE:FREQ=MONTHLY;BYMONTHDAY=-1;UNTIL=20271231\n\
         X-TWYDO-SERIES-DUE;VALUE=DATE;X-TWYDO-FOR=20261228T090000:20261231",
    );
    assert!(task(&r, "t").series_due.is_some());
    assert_eq!(blocked(&r, "t"), None);
}
