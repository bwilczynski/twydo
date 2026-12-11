//! Classifying snapshot resources as quarantined, read-only or converted. Synthetic content only.

mod common;

use std::collections::BTreeMap;
use std::fs;

use common::import::{fixture, old_config, snapshot_from, synthetic};
use twydo_core::import::ResourceKey;
use twydo_core::import::classify::{Class, Classified, classify, rule_for};
use twydo_core::import::snapshot::SourceSnapshot;
use twydo_core::model::{Task, tasks_from_calendar};

/// Writes each `(list, file, body)` under a temporary folder per list and snapshots them.
fn classify_bodies(items: &[(&str, &str, Vec<u8>)]) -> (Classified, SourceSnapshot) {
    let mut lists: BTreeMap<&str, Vec<(&str, &Vec<u8>)>> = BTreeMap::new();
    for (l, f, b) in items {
        lists.entry(l).or_default().push((f, b));
    }
    let tmps: Vec<(&str, tempfile::TempDir)> = lists
        .iter()
        .map(|(l, files)| {
            let t = tempfile::tempdir().unwrap();
            for (f, b) in files {
                fs::write(t.path().join(f), b).unwrap();
            }
            (*l, t)
        })
        .collect();
    let pairs: Vec<(&str, &std::path::Path)> = tmps.iter().map(|(l, t)| (*l, t.path())).collect();
    let dir = snapshot_from(&pairs);
    let ids: Vec<&str> = lists.keys().copied().collect();
    let (snap, _) = SourceSnapshot::load(dir.path()).unwrap();
    let c = classify(&snap, dir.path(), &old_config(&ids)).unwrap();
    (c, snap)
}

fn class<'a>(c: &'a Classified, name: &str) -> &'a Class {
    c.classes
        .iter()
        .find(|(k, _)| common::import::short(k) == name)
        .unwrap_or_else(|| panic!("no class for {name}"))
        .1
}

fn meta(json: &str) -> String {
    let enc: String = json
        .chars()
        .map(|c| match c {
            '{' => "%7B".to_string(),
            '}' => "%7D".to_string(),
            '"' => "%22".to_string(),
            ':' => "%3A".to_string(),
            ',' => "%2C".to_string(),
            c => c.to_string(),
        })
        .collect();
    format!("X-2DOAPP-METADATA:<2Do Meta>{enc}</2Do Meta>")
}

fn quarantined(c: &Class) -> &str {
    match c {
        Class::Quarantined(r) => r,
        other => panic!("expected quarantined, got {other:?}"),
    }
}

fn read_only(c: &Class) -> &str {
    match c {
        Class::ReadOnly(r) => r,
        other => panic!("expected read-only, got {other:?}"),
    }
}

#[test]
fn duplicate_uid_quarantines_every_copy_across_collections() {
    let (c, _) = classify_bodies(&[
        ("a", "1.ics", synthetic("same", &[])),
        ("b", "2.ics", synthetic("same", &[])),
        ("b", "3.ics", synthetic("other", &[])),
    ]);
    assert_eq!(quarantined(class(&c, "a/1.ics")), "UID used by 2 resources");
    assert_eq!(quarantined(class(&c, "b/2.ics")), "UID used by 2 resources");
    assert_eq!(class(&c, "b/3.ics"), &Class::Converted);
}

#[test]
fn uid_on_a_second_vtodo_counts_for_duplicates() {
    let two = b"BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VTODO\r\nUID:x\r\nSUMMARY:x\r\n\
        END:VTODO\r\nBEGIN:VTODO\r\nUID:x\r\nRECURRENCE-ID:20270101T000000Z\r\nSUMMARY:x\r\n\
        END:VTODO\r\nEND:VCALENDAR\r\n"
        .to_vec();
    let (c, _) = classify_bodies(&[("a", "1.ics", two), ("a", "2.ics", synthetic("x", &[]))]);
    assert_eq!(quarantined(class(&c, "a/1.ics")), "UID used by 2 resources");
    assert_eq!(quarantined(class(&c, "a/2.ics")), "UID used by 2 resources");
}

#[test]
fn unparseable_and_vtodo_less_resources_are_quarantined() {
    let (c, _) = classify_bodies(&[
        ("a", "1.ics", b"not a calendar".to_vec()),
        (
            "a",
            "2.ics",
            b"BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VEVENT\r\nUID:e\r\nEND:VEVENT\r\n\
              END:VCALENDAR\r\n"
                .to_vec(),
        ),
    ]);
    assert!(quarantined(class(&c, "a/1.ics")).contains("parse"));
    assert!(quarantined(class(&c, "a/2.ics")).contains("VTODO"));
}

#[test]
fn mixed_uids_in_one_resource_are_quarantined() {
    let mixed = b"BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VTODO\r\nUID:x\r\nEND:VTODO\r\n\
        BEGIN:VTODO\r\nUID:y\r\nEND:VTODO\r\nEND:VCALENDAR\r\n"
        .to_vec();
    let (c, _) = classify_bodies(&[("a", "1.ics", mixed)]);
    assert!(quarantined(class(&c, "a/1.ics")).contains("more than one UID"));
}

#[test]
fn overrides_rdate_exdate_cancelled_and_in_process_are_read_only() {
    let overrides = b"BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VTODO\r\nUID:o\r\nEND:VTODO\r\n\
        BEGIN:VTODO\r\nUID:o\r\nRECURRENCE-ID:20270101T000000Z\r\nEND:VTODO\r\nEND:VCALENDAR\r\n"
        .to_vec();
    let (c, _) = classify_bodies(&[
        ("a", "ov.ics", overrides),
        ("a", "rd.ics", synthetic("rd", &["RDATE:20270101T000000Z"])),
        ("a", "ex.ics", synthetic("ex", &["EXDATE:20270101T000000Z"])),
        ("a", "ca.ics", synthetic("ca", &["STATUS:CANCELLED"])),
        ("a", "ip.ics", synthetic("ip", &["STATUS:IN-PROCESS"])),
        ("a", "na.ics", synthetic("na", &["STATUS:NEEDS-ACTION"])),
        ("a", "co.ics", synthetic("co", &["STATUS:COMPLETED"])),
        ("a", "no.ics", synthetic("no", &[])),
        (
            "a",
            "ev.ics",
            b"BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VEVENT\r\nUID:ev\r\nEND:VEVENT\r\n\
              BEGIN:VTODO\r\nUID:ev2\r\nEND:VTODO\r\nEND:VCALENDAR\r\n"
                .to_vec(),
        ),
    ]);
    for n in ["ov", "rd", "ex", "ca", "ip", "ev"] {
        read_only(class(&c, &format!("a/{n}.ics")));
    }
    for n in ["na", "co", "no"] {
        assert_eq!(class(&c, &format!("a/{n}.ics")), &Class::Converted, "{n}");
    }
    assert!(read_only(class(&c, "a/ca.ics")).contains("CANCELLED"));
}

#[test]
fn duplicate_singleton_invalid_date_and_unreadable_metadata_are_read_only() {
    let (c, _) = classify_bodies(&[
        (
            "a",
            "ds.ics",
            synthetic("ds", &["DESCRIPTION:a", "DESCRIPTION:b"]),
        ),
        ("a", "id.ics", synthetic("id", &["DUE:20271301"])),
        (
            "a",
            "um.ics",
            synthetic(
                "um",
                &["X-2DOAPP-METADATA:<2Do Meta>%7Bnot json</2Do Meta>"],
            ),
        ),
        (
            "a",
            "ml.ics",
            synthetic("ml", &["RELATED-TO:p1", "RELATED-TO:p2"]),
        ),
    ]);
    assert!(read_only(class(&c, "a/ds.ics")).contains("DESCRIPTION"));
    assert!(read_only(class(&c, "a/id.ics")).contains("DUE"));
    assert!(read_only(class(&c, "a/um.ics")).contains("metadata"));
    assert!(read_only(class(&c, "a/ml.ics")).contains("parent"));
}

#[test]
fn checklist_item_with_its_own_rrule_is_read_only() {
    let (c, _) = classify_bodies(&[
        (
            "a",
            "cl.ics",
            synthetic("cl", &[&meta(r#"{"TaskType":1}"#)]),
        ),
        (
            "a",
            "it.ics",
            synthetic("it", &["RELATED-TO:cl", "RRULE:FREQ=DAILY"]),
        ),
        ("a", "ok.ics", synthetic("ok", &["RELATED-TO:cl"])),
    ]);
    assert_eq!(class(&c, "a/cl.ics"), &Class::Converted);
    assert!(read_only(class(&c, "a/it.ics")).contains("checklist"));
    assert_eq!(class(&c, "a/ok.ics"), &Class::Converted);
}

#[test]
fn unsupported_rule_is_read_only_with_the_part_named() {
    let (c, _) = classify_bodies(&[(
        "a",
        "r.ics",
        synthetic(
            "r",
            &[
                "DUE;VALUE=DATE:20270103",
                "RRULE:FREQ=MONTHLY;BYDAY=MO,TU;BYMONTHDAY=3",
            ],
        ),
    )]);
    assert!(read_only(class(&c, "a/r.ics")).contains("BYMONTHDAY"));
}

#[test]
fn dangling_cyclic_and_unconverted_parents_make_children_read_only() {
    let (c, _) = classify_bodies(&[
        ("a", "dg.ics", synthetic("dg", &["RELATED-TO:nobody"])),
        ("a", "c1.ics", synthetic("c1", &["RELATED-TO:c2"])),
        ("a", "c2.ics", synthetic("c2", &["RELATED-TO:c1"])),
        ("a", "c3.ics", synthetic("c3", &["RELATED-TO:c1"])),
        ("a", "ro.ics", synthetic("ro", &["STATUS:CANCELLED"])),
        ("a", "ch.ics", synthetic("ch", &["RELATED-TO:ro"])),
        ("a", "gc.ics", synthetic("gc", &["RELATED-TO:ch"])),
        ("a", "q1.ics", synthetic("dup", &[])),
        ("b", "q2.ics", synthetic("dup", &[])),
        ("a", "qc.ics", synthetic("qc", &["RELATED-TO:dup"])),
        ("a", "p.ics", synthetic("p", &[])),
        ("a", "k.ics", synthetic("k", &["RELATED-TO:p"])),
    ]);
    assert_eq!(read_only(class(&c, "a/dg.ics")), "parent not found");
    for n in ["c1", "c2"] {
        read_only(class(&c, &format!("a/{n}.ics")));
    }
    // The new reader blocks neither a child of a cancelled task nor one hanging from a cycle,
    // so they convert; a child of a quarantined parent is blocked ("parent not found").
    assert_eq!(class(&c, "a/ch.ics"), &Class::Converted);
    assert_eq!(class(&c, "a/gc.ics"), &Class::Converted);
    assert_eq!(class(&c, "a/c3.ics"), &Class::Converted);
    read_only(class(&c, "a/qc.ics"));
    assert_eq!(class(&c, "a/k.ics"), &Class::Converted);
    assert_eq!(c.task_of.len(), 10);
}

#[test]
fn ambiguous_series_identity_is_read_only() {
    let ruid = |id: &str| meta(&format!(r#"{{"RUID":"{id}"}}"#));
    let copy = |uid: &str, id: &str| synthetic(uid, &["STATUS:COMPLETED", &ruid(id)]);
    let live = |uid: &str, id: &str| {
        synthetic(
            uid,
            &["RRULE:FREQ=DAILY", "DUE;VALUE=DATE:20270101", &ruid(id)],
        )
    };
    let (c, _) = classify_bodies(&[
        // a copy naming a live task by its UID
        ("a", "l1.ics", live("l1", "")),
        ("a", "c1.ics", copy("c1", "l1")),
        // a copy whose series is shared by two live tasks
        ("a", "l2.ics", live("l2", "s")),
        ("a", "l3.ics", live("l3", "s")),
        ("a", "c2.ics", copy("c2", "s")),
        // a copy whose series has one live task
        ("a", "l4.ics", live("l4", "t")),
        ("a", "c3.ics", copy("c3", "t")),
    ]);
    assert_eq!(class(&c, "a/c1.ics"), &Class::Converted);
    assert!(read_only(class(&c, "a/c2.ics")).contains("series"));
    assert_eq!(class(&c, "a/c3.ics"), &Class::Converted);
}

fn task_with(rrule: &str, due: &str) -> Task {
    let body = synthetic(
        "t",
        &[&format!("DUE;VALUE=DATE:{due}"), &format!("RRULE:{rrule}")],
    );
    let cal = twydo_core::ical::parse(&body).unwrap();
    tasks_from_calendar(&cal, "l", std::path::Path::new("l/t.ics"))
        .pop()
        .unwrap()
}

fn rule_text(rrule: &str, due: &str, after_done: bool) -> twydo_core::model::repeat::RRule {
    rule_for(&task_with(rrule, due), after_done)
        .unwrap()
        .unwrap()
}

#[test]
fn rule_for_writes_the_day_from_the_due() {
    let r = rule_text("FREQ=MONTHLY", "20270131", false);
    assert_eq!((r.by_month_day, r.by_set_pos), (vec![-1], vec![]));
    let r = rule_text("FREQ=MONTHLY;INTERVAL=2", "20270630", false);
    assert_eq!(
        (r.by_month_day.clone(), r.by_set_pos.clone()),
        (vec![28, 29, 30], vec![-1])
    );
    assert_eq!(r.interval, 2);
    let r = rule_text("FREQ=YEARLY", "20280229", false);
    assert_eq!((r.by_month, r.by_month_day), (vec![2], vec![-1]));
    let r = rule_text("FREQ=MONTHLY", "20270131", true);
    assert!(r.by_month_day.is_empty() && r.by_set_pos.is_empty());
    let r = rule_text("FREQ=MONTHLY;BYMONTHDAY=15;COUNT=3", "20270131", false);
    assert_eq!(r.by_month_day, vec![15]);
    assert_eq!(r.end, twydo_core::model::repeat::End::Count(3));
    let none = task_with("FREQ=DAILY", "20270131");
    let mut no_rule = none.clone();
    no_rule.rrule = None;
    assert_eq!(rule_for(&no_rule, false), Ok(None));
    let bad = rule_for(
        &task_with("FREQ=MONTHLY;BYDAY=MO,TU;BYMONTHDAY=3", "20270103"),
        false,
    );
    assert!(bad.unwrap_err().contains("BYMONTHDAY"));
}

fn complete_states() -> Vec<std::path::PathBuf> {
    let mut out = Vec::new();
    for case in fs::read_dir(fixture("complete")).unwrap() {
        let case = case.unwrap().path();
        if !case.is_dir() {
            continue;
        }
        for state in fs::read_dir(&case).unwrap() {
            let state = state.unwrap().path();
            if state.is_dir() {
                out.push(state);
            }
        }
    }
    out.sort();
    out
}

fn classify_state(state: &std::path::Path) -> (Classified, SourceSnapshot) {
    let mut lists: Vec<(String, std::path::PathBuf)> = Vec::new();
    for l in fs::read_dir(state).unwrap() {
        let p = l.unwrap().path();
        if p.is_dir() {
            lists.push((p.file_name().unwrap().to_string_lossy().into_owned(), p));
        }
    }
    let pairs: Vec<(&str, &std::path::Path)> = lists
        .iter()
        .map(|(n, p)| (n.as_str(), p.as_path()))
        .collect();
    let dir = snapshot_from(&pairs);
    let ids: Vec<&str> = lists.iter().map(|(n, _)| n.as_str()).collect();
    let (snap, _) = SourceSnapshot::load(dir.path()).unwrap();
    let c = classify(&snap, dir.path(), &old_config(&ids)).unwrap();
    (c, snap)
}

#[test]
fn metadata_alone_does_not_make_a_task_read_only() {
    let (c, snap) = classify_state(&fixture("complete/mixed-families/seed"));
    assert!(!snap.collections[0].resources.is_empty());
    for (k, cl) in &c.classes {
        assert_eq!(cl, &Class::Converted, "{k}");
    }
}

#[test]
fn every_resource_has_exactly_one_class() {
    for state in complete_states() {
        let (c, snap) = classify_state(&state);
        let keys: Vec<ResourceKey> = snap
            .collections
            .iter()
            .flat_map(|col| col.resources.iter().map(move |r| col.key(r)))
            .collect();
        assert_eq!(c.classes.len(), keys.len(), "{}", state.display());
        for k in keys {
            assert!(c.classes.contains_key(&k), "{k}");
        }
    }
}

#[test]
fn rule_for_never_writes_a_day_into_a_yearly_rule_with_a_month_and_no_day() {
    // The rule is not plain, so no day is written; the shape is not one the new format holds,
    // so the task stays read-only with the rule as it is.
    let bad = rule_for(&task_with("FREQ=YEARLY;BYMONTH=3", "20270315"), false);
    assert!(bad.unwrap_err().contains("BYMONTH"));
    let kept = rule_text("FREQ=YEARLY;BYMONTH=3;BYMONTHDAY=15", "20270315", false);
    assert_eq!((kept.by_month, kept.by_month_day), (vec![3], vec![15]));
}

#[test]
fn a_vtodo_without_a_uid_is_quarantined() {
    let none = b"BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VTODO\r\nSUMMARY:x\r\nEND:VTODO\r\n\
        END:VCALENDAR\r\n"
        .to_vec();
    let (c, _) = classify_bodies(&[("a", "1.ics", none)]);
    assert_eq!(quarantined(class(&c, "a/1.ics")), "a VTODO has no UID");
}

#[test]
fn a_vtimezone_beside_the_vtodo_does_not_make_it_read_only() {
    let body = b"BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VTIMEZONE\r\nTZID:Europe/Warsaw\r\n\
        END:VTIMEZONE\r\nBEGIN:VTODO\r\nUID:z\r\nDUE;TZID=Europe/Warsaw:20270120T170000\r\n\
        END:VTODO\r\nEND:VCALENDAR\r\n"
        .to_vec();
    let other = b"BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VJOURNAL\r\nUID:j\r\nEND:VJOURNAL\r\n\
        BEGIN:VTODO\r\nUID:y\r\nEND:VTODO\r\nEND:VCALENDAR\r\n"
        .to_vec();
    let (c, _) = classify_bodies(&[("a", "1.ics", body), ("a", "2.ics", other)]);
    assert_eq!(class(&c, "a/1.ics"), &Class::Converted);
    assert!(read_only(class(&c, "a/2.ics")).contains("VJOURNAL"));
}

#[test]
fn a_json_task_with_the_dtstart_copy_and_a_plain_alert_is_converted() {
    let (c, _) = classify_bodies(&[(
        "a",
        "1.ics",
        b"BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VTODO\r\nUID:t\r\n\
          DTSTART:20270120T170000\r\nDUE:20270120T170000\r\n\
          X-2DOAPP-METADATA:<2Do Meta>%7B%22DisplayOrder%22%3A0%7D</2Do Meta>\r\n\
          BEGIN:VALARM\r\nTRIGGER:-PT10M\r\nEND:VALARM\r\nEND:VTODO\r\nEND:VCALENDAR\r\n"
            .to_vec(),
    )]);
    assert_eq!(class(&c, "a/1.ics"), &Class::Converted);
}

// ---- Codex review wave A ----

#[test]
fn a_task_with_equal_native_start_and_due_counts_a_relative_alert_from_the_start() {
    let alarm = |t: &str| {
        let mut b = String::from_utf8(synthetic(
            "t",
            &["DTSTART:20300310T090000Z", "DUE:20300310T090000Z"],
        ))
        .unwrap();
        b = b.replace(
            "END:VTODO",
            &format!("BEGIN:VALARM\r\nTRIGGER:{t}\r\nACTION:AUDIO\r\nEND:VALARM\r\nEND:VTODO"),
        );
        b.into_bytes()
    };
    let (c, _) = classify_bodies(&[("a", "1.ics", alarm("-PT15M"))]);
    assert!(read_only(class(&c, "a/1.ics")).contains("start"));
}

#[test]
fn a_second_uid_property_is_part_of_the_identity_inventory() {
    let two_uids = b"BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VTODO\r\nUID:a\r\nUID:b\r\n\
        SUMMARY:x\r\nEND:VTODO\r\nEND:VCALENDAR\r\n"
        .to_vec();
    let (c, _) = classify_bodies(&[
        ("a", "1.ics", two_uids),
        ("a", "2.ics", synthetic("a", &[])),
        ("a", "3.ics", synthetic("b", &[])),
    ]);
    for n in ["a/1.ics", "a/2.ics", "a/3.ics"] {
        quarantined(class(&c, n));
    }
}

#[test]
fn a_parent_in_another_list_makes_the_child_read_only_before_conversion() {
    let (c, _) = classify_bodies(&[
        ("a", "p.ics", synthetic("p", &[])),
        ("b", "c.ics", synthetic("c", &["RELATED-TO:p"])),
    ]);
    assert!(read_only(class(&c, "b/c.ics")).contains("another list"));
    assert_eq!(class(&c, "a/p.ics"), &Class::Converted);
}

#[test]
fn a_child_of_a_read_only_parent_is_classified_as_the_new_reader_reads_it() {
    // The new reader blocks only the cancelled task itself, so its plain child converts.
    let (c, _) = classify_bodies(&[
        ("a", "ro.ics", synthetic("ro", &["STATUS:CANCELLED"])),
        ("a", "ch.ics", synthetic("ch", &["RELATED-TO:ro"])),
    ]);
    assert!(read_only(class(&c, "a/ro.ics")).contains("CANCELLED"));
    assert_eq!(class(&c, "a/ch.ics"), &Class::Converted);
}

#[test]
fn malformed_start_metadata_keeps_the_resource_read_only() {
    let (c, _) = classify_bodies(&[
        (
            "a",
            "tk.ics",
            synthetic(
                "tk",
                &[
                    "DUE:20270310T090000",
                    "X-2DOAPP-METADATA:@startdate:nonsense",
                ],
            ),
        ),
        (
            "a",
            "tm.ics",
            synthetic(
                "tm",
                &[
                    "DUE:20270310T090000",
                    "X-2DOAPP-METADATA:@startdate:2027-03-01 @starttime:99:99",
                ],
            ),
        ),
        (
            "a",
            "js.ics",
            synthetic(
                "js",
                &["DUE:20270310T090000", &meta(r#"{"StartDate":"soon"}"#)],
            ),
        ),
        (
            "a",
            "ok.ics",
            synthetic("ok", &["DUE:20270310T090000", &meta(r#"{"StartDate":0}"#)]),
        ),
    ]);
    for n in ["a/tk.ics", "a/tm.ics", "a/js.ics"] {
        assert!(read_only(class(&c, n)).contains("start"), "{n}");
    }
    assert_eq!(class(&c, "a/ok.ics"), &Class::Converted);
}
