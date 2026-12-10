use std::fs;
use std::path::Path;

use twydo_core::config::StorageFormat;
use twydo_core::model::Task;
use twydo_core::store::journal::Write;
use twydo_core::vdir::{LoadReport, load, load_as};

fn dir(case: &str) -> String {
    format!(
        "{}/tests/data/own/classify/{case}",
        env!("CARGO_MANIFEST_DIR")
    )
}

fn load_case(case: &str) -> LoadReport {
    let r = load_as(Path::new(&dir(case)), StorageFormat::New).unwrap();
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
fn legacy_loading_never_classifies() {
    let r = load(Path::new(&dir("duplicate-uid"))).unwrap();
    assert!(r.tasks.iter().all(|t| t.blocked.is_none()));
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
    assert_eq!(blocked(&load_case("cancelled"), "t"), Some("cancelled"));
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
    // A cancelled task under a missing parent: blocked as cancelled, shown top-level.
    let tmp = std::env::temp_dir().join(format!("twydo-own-classify-{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(tmp.join("work")).unwrap();
    fs::write(
        tmp.join("work/c.ics"),
        "BEGIN:VCALENDAR\r\nBEGIN:VTODO\r\nUID:c\r\nSUMMARY:C\r\nSTATUS:CANCELLED\r\nRELATED-TO:nobody\r\nEND:VTODO\r\nEND:VCALENDAR\r\n",
    )
    .unwrap();
    let r = load_as(&tmp, StorageFormat::New).unwrap();
    let _ = fs::remove_dir_all(&tmp);
    assert_eq!(blocked(&r, "c"), Some("cancelled"));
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
    assert_eq!(blocked(&r, "float-mix"), msg);
    assert_eq!(blocked(&r, "two-zones"), None);
    assert_eq!(blocked(&r, "unknown-zone"), msg);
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
