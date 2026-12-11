//! Converting classified resources and the byte check. Synthetic content and fixtures only.

mod common;

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use chrono::{TimeZone, Utc};
use common::import::{fixture, old_config, snapshot_from, synthetic};
use twydo_core::ical;
use twydo_core::import::ResourceKey;
use twydo_core::import::classify::{Class, Classified, classify};
use twydo_core::import::convert::{Change, ConvertedTask, convert};
use twydo_core::import::snapshot::SourceSnapshot;
use twydo_core::import::verify;
use twydo_core::recur;

struct Run {
    c: Classified,
    snap: SourceSnapshot,
    dir: tempfile::TempDir,
    out: Vec<ConvertedTask>,
}

fn run_lists(lists: &[(&str, &Path)]) -> Run {
    let dir = snapshot_from(lists);
    let (snap, _) = SourceSnapshot::load(dir.path()).unwrap();
    let ids: Vec<&str> = lists.iter().map(|(n, _)| *n).collect();
    let c = classify(&snap, dir.path(), &old_config(&ids)).unwrap();
    let tz = old_config(&ids).tz();
    let out = convert(&c, &snap, dir.path(), tz).unwrap();
    Run { c, snap, dir, out }
}

/// Writes each `(list, file, body)` under a folder per list, snapshots, classifies, converts.
fn run(items: &[(&str, &str, Vec<u8>)]) -> Run {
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
    let pairs: Vec<(&str, &Path)> = tmps.iter().map(|(l, t)| (*l, t.path())).collect();
    run_lists(&pairs)
}

fn run_state(state: &Path) -> Run {
    let mut lists: Vec<(String, PathBuf)> = Vec::new();
    for l in fs::read_dir(state).unwrap() {
        let p = l.unwrap().path();
        if p.is_dir() {
            lists.push((p.file_name().unwrap().to_string_lossy().into_owned(), p));
        }
    }
    let pairs: Vec<(&str, &Path)> = lists
        .iter()
        .map(|(n, p)| (n.as_str(), p.as_path()))
        .collect();
    run_lists(&pairs)
}

impl Run {
    fn get(&self, name: &str) -> &ConvertedTask {
        self.out
            .iter()
            .find(|t| common::import::short(&t.key) == name)
            .unwrap_or_else(|| panic!("{name} was not converted"))
    }

    fn text(&self, name: &str) -> String {
        String::from_utf8(self.get(name).bytes.clone()).unwrap()
    }

    fn class(&self, name: &str) -> &Class {
        self.c
            .classes
            .iter()
            .find(|(k, _)| common::import::short(k) == name)
            .unwrap_or_else(|| panic!("no class for {name}"))
            .1
    }

    fn source(&self, key: &ResourceKey) -> Vec<u8> {
        self.snap.body(self.dir.path(), key).unwrap()
    }

    fn check_all(&self) {
        for t in &self.out {
            verify::check(&self.source(&t.key), t).unwrap_or_else(|e| panic!("{}: {e}", t.key));
        }
    }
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

/// A CRLF resource with the property `lines` and one VALARM per entry of `alarms`.
fn with_alarms(uid: &str, lines: &[&str], alarms: &[&[&str]]) -> Vec<u8> {
    let mut s = format!(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//t//t//EN\r\nBEGIN:VTODO\r\nUID:{uid}\r\n\
         SUMMARY:{uid}\r\n"
    );
    for l in lines {
        s.push_str(l);
        s.push_str("\r\n");
    }
    for a in alarms {
        s.push_str("BEGIN:VALARM\r\n");
        for l in *a {
            s.push_str(l);
            s.push_str("\r\n");
        }
        s.push_str("END:VALARM\r\n");
    }
    s.push_str("END:VTODO\r\nEND:VCALENDAR\r\n");
    s.into_bytes()
}

fn auto(trigger: &str) -> Vec<String> {
    vec![
        format!("TRIGGER:{trigger}"),
        "ACTION:AUDIO".to_string(),
        "X-2DOAPP-SOUND:Basso".to_string(),
        "X-2DOAPP-ISAUTO:1".to_string(),
    ]
}

fn alarm_lines(trigger: &str) -> Vec<String> {
    vec![format!("TRIGGER:{trigger}"), "ACTION:AUDIO".to_string()]
}

fn refs(v: &[String]) -> Vec<&str> {
    v.iter().map(String::as_str).collect()
}

fn has_line(text: &str, line: &str) -> bool {
    text.lines().any(|l| l.trim_end_matches('\r') == line)
}

fn no_2do(text: &str) {
    assert!(!text.contains("X-2DOAPP"), "{text}");
}

fn rrule_of(t: &ConvertedTask) -> twydo_core::model::repeat::RRule {
    let cal = ical::parse(&t.bytes).unwrap();
    let todo = cal.root.children_named("VTODO").next().unwrap();
    recur::parse_strict(&todo.prop("RRULE").unwrap().value).unwrap()
}

fn json_start(y: i32, mo: u32, d: u32, h: u32, mi: u32) -> String {
    let at = Utc.with_ymd_and_hms(y, mo, d, h, mi, 0).unwrap();
    format!(r#"{{"StartDate":{}}}"#, at.timestamp())
}

#[test]
fn a1_capture_alert_becomes_related_end_with_the_same_offset() {
    let r = run_state(&fixture("set-alert/phone-encodings/phone-a-batch2"));
    let name = "list1/ae49d9b7655647d5aa1788c1bff3ac8f.ics";
    let text = r.text(name);
    assert!(has_line(&text, "TRIGGER;RELATED=END:-PT30M"), "{text}");
    assert!(has_line(&text, "DUE:20261120T100000"));
    assert!(!text.contains("DTSTART"), "{text}");
    no_2do(&text);
    assert!(text.contains("PRODID:-//Twydo//tdo "));
    let ch = &r.get(name).changes;
    assert!(ch.contains(&Change::AlertRelatedEnd { index: 0 }), "{ch:?}");
    assert!(ch.contains(&Change::StartDropped { was: String::new() }));
    r.check_all();
}

#[test]
fn nominal_day_alert_is_rewritten_as_hours() {
    let r = run_state(&fixture("set-alert/phone-encodings/phone-a-batch2"));
    let name = "list1/b1e7bcf4b25c46f3b91c4aff8e812e63.ics";
    let text = r.text(name);
    assert!(has_line(&text, "TRIGGER;RELATED=END:-PT24H"), "{text}");
    assert!(r.get(name).changes.contains(&Change::AlertElapsed {
        index: 0,
        was: "-P1D".to_string(),
        now: "-PT24H".to_string(),
    }));
    r.check_all();
}

#[test]
fn day_and_week_parts_keep_their_total() {
    let a = alarm_lines("-P1DT2H30M");
    let b = alarm_lines("-P1W");
    let c = alarm_lines("PT15M");
    let r = run(&[(
        "a",
        "1.ics",
        with_alarms(
            "t",
            &["DUE:20270120T170000", &meta(r#"{"DisplayOrder":0}"#)],
            &[&refs(&a), &refs(&b), &refs(&c)],
        ),
    )]);
    let text = r.text("a/1.ics");
    assert!(has_line(&text, "TRIGGER;RELATED=END:-PT26H30M"), "{text}");
    assert!(has_line(&text, "TRIGGER;RELATED=END:-PT168H"), "{text}");
    assert!(has_line(&text, "TRIGGER;RELATED=END:PT15M"), "{text}");
    r.check_all();
}

#[test]
fn zero_offset_auto_alarm_on_a_timed_due_is_removed() {
    let a = auto("PT0S");
    let r = run(&[(
        "a",
        "1.ics",
        with_alarms(
            "t",
            &["DUE:20270120T170000", &meta(r#"{"DisplayOrder":0}"#)],
            &[&refs(&a)],
        ),
    )]);
    let text = r.text("a/1.ics");
    assert!(!text.contains("VALARM"), "{text}");
    assert!(
        r.get("a/1.ics")
            .changes
            .contains(&Change::AutoAlarmRemoved { index: 0 })
    );
    r.check_all();
}

#[test]
fn auto_alarm_with_an_offset_or_on_a_date_due_is_kept() {
    let off = auto("-PT30M");
    let zero = auto("PT0S");
    let r = run(&[
        (
            "a",
            "off.ics",
            with_alarms(
                "off",
                &["DUE:20270120T170000", &meta(r#"{"DisplayOrder":0}"#)],
                &[&refs(&off)],
            ),
        ),
        (
            "a",
            "date.ics",
            with_alarms(
                "date",
                &["DUE;VALUE=DATE:20270120", &meta(r#"{"DisplayOrder":0}"#)],
                &[&refs(&zero)],
            ),
        ),
    ]);
    for n in ["a/off.ics", "a/date.ics"] {
        let text = r.text(n);
        assert!(text.contains("BEGIN:VALARM"), "{n}: {text}");
        assert!(text.contains("ACTION:AUDIO"));
        no_2do(&text);
        assert!(text.contains("TRIGGER;RELATED=END:"), "{text}");
        assert!(
            !r.get(n)
                .changes
                .iter()
                .any(|c| matches!(c, Change::AutoAlarmRemoved { .. }))
        );
    }
    r.check_all();
}

#[test]
fn json_metadata_without_startdate_drops_the_dtstart_copy() {
    let a = alarm_lines("-PT30M");
    let r = run(&[
        (
            "a",
            "1.ics",
            with_alarms(
                "t",
                &[
                    "DTSTART:20270120T080000",
                    "DUE:20270120T170000",
                    &meta(r#"{"DisplayOrder":0}"#),
                ],
                &[&refs(&a)],
            ),
        ),
        (
            "a",
            "copy.ics",
            synthetic(
                "copy",
                &[
                    "DTSTART:20270120T170000",
                    "DUE:20270120T170000",
                    &meta(r#"{"DisplayOrder":0}"#),
                ],
            ),
        ),
    ]);
    let text = r.text("a/1.ics");
    assert!(!text.contains("DTSTART"), "{text}");
    assert!(has_line(&text, "DUE:20270120T170000"));
    // The alert still counts from the due.
    assert!(has_line(&text, "TRIGGER;RELATED=END:-PT30M"), "{text}");
    // A DTSTART that is not 2Do's copy of the due is reported with its value.
    assert!(
        r.get("a/1.ics").changes.contains(&Change::StartDropped {
            was: "2027-01-20 08:00".to_string()
        }),
        "{:?}",
        r.get("a/1.ics").changes
    );
    // An exact copy of the due is reported with no value.
    assert!(
        r.get("a/copy.ics")
            .changes
            .contains(&Change::StartDropped { was: String::new() })
    );
    r.check_all();
}

#[test]
fn start_from_metadata_takes_the_due_form_keeping_the_instant() {
    let r = run(&[(
        "a",
        "1.ics",
        synthetic(
            "t",
            &[
                "DTSTART:20270120T170000Z",
                "DUE:20270120T170000Z",
                &meta(&json_start(2027, 1, 20, 9, 0)),
            ],
        ),
    )]);
    let text = r.text("a/1.ics");
    assert!(has_line(&text, "DTSTART:20270120T080000Z"), "{text}");
    assert!(has_line(&text, "DUE:20270120T170000Z"));
    assert!(
        r.get("a/1.ics")
            .changes
            .iter()
            .any(|c| matches!(c, Change::StartWritten(Some(_))))
    );
    r.check_all();
}

#[test]
fn native_dtstart_that_fits_keeps_its_bytes() {
    let body = synthetic("t", &["DTSTART:20270120T090000", "DUE:20270120T170000"]);
    let r = run(&[("a", "1.ics", body)]);
    let text = r.text("a/1.ics");
    assert!(has_line(&text, "DTSTART:20270120T090000"));
    assert!(
        !r.get("a/1.ics")
            .changes
            .iter()
            .any(|c| matches!(c, Change::StartWritten(_) | Change::StartDropped { .. }))
    );
    r.check_all();
}

#[test]
fn start_at_or_after_due_is_dropped_and_reported() {
    let r = run(&[
        (
            "a",
            "after.ics",
            synthetic("after", &["DTSTART:20270121T090000", "DUE:20270120T170000"]),
        ),
        (
            "a",
            "same.ics",
            synthetic(
                "same",
                &["DTSTART;VALUE=DATE:20270120", "DUE;VALUE=DATE:20270120"],
            ),
        ),
    ]);
    let text = r.text("a/after.ics");
    assert!(!text.contains("DTSTART"), "{text}");
    assert!(
        r.get("a/after.ics")
            .changes
            .iter()
            .any(|c| matches!(c, Change::StartDropped { was } if !was.is_empty()))
    );
    // A non-JSON date start equal to the due date adds nothing: dropped too.
    assert!(!r.text("a/same.ics").contains("DTSTART"));
    r.check_all();
}

#[test]
fn dropping_a_start_with_a_start_relative_alert_keeps_the_task_read_only() {
    let a = alarm_lines("-PT10M");
    let r = run(&[(
        "a",
        "1.ics",
        with_alarms(
            "t",
            &["DTSTART:20270121T090000", "DUE:20270120T170000"],
            &[&refs(&a)],
        ),
    )]);
    assert_eq!(
        r.class("a/1.ics"),
        &Class::ReadOnly(
            "a start at or after the due with an alert counted from the start".to_string()
        )
    );
    assert!(r.out.is_empty());
}

#[test]
fn start_in_a_nonexistent_local_time_is_read_only() {
    let r = run(&[
        (
            "a",
            "gap.ics",
            synthetic(
                "gap",
                &[
                    "DUE;TZID=America/Sao_Paulo:20181104T120000",
                    &meta(&json_start(2018, 11, 4, 0, 0)),
                ],
            ),
        ),
        (
            "a",
            "zone.ics",
            synthetic(
                "zone",
                &[
                    "DUE;TZID=Nowhere/Land:20270120T170000",
                    &meta(&json_start(2027, 1, 20, 9, 0)),
                ],
            ),
        ),
    ]);
    let reason = |n: &str| match r.class(n) {
        Class::ReadOnly(why) => why.clone(),
        other => panic!("{other:?}"),
    };
    assert_eq!(
        reason("a/gap.ics"),
        "2018-11-04 00:00 does not exist in the time zone it is read in"
    );
    assert_eq!(reason("a/zone.ics"), "unknown time zone Nowhere/Land");
    assert!(r.out.is_empty());
}

#[test]
fn checklist_items_lose_dates_and_alerts_with_values_reported() {
    let r = run_state(&fixture("complete/checklist-variants/twydo-seeded"));
    let name = "list1/129a669b6a944fb28f0f643339728907.ics";
    let text = r.text(name);
    assert!(!text.contains("DUE") && !text.contains("DTSTART"), "{text}");
    assert!(
        r.get(name)
            .changes
            .iter()
            .any(|c| matches!(c, Change::ItemDatesRemoved { due: Some(_), .. })),
        "{:?}",
        r.get(name).changes
    );
    r.check_all();

    // A synthetic dated item with an alert, and a grandchild under a checklist middle parent.
    let a = alarm_lines("-PT30M");
    let r = run(&[
        (
            "a",
            "cl.ics",
            synthetic("cl", &[&meta(r#"{"TaskType":1}"#)]),
        ),
        (
            "a",
            "it.ics",
            with_alarms(
                "it",
                &[
                    "RELATED-TO:cl",
                    "DUE:20270120T170000",
                    "DTSTART:20270120T090000",
                ],
                &[&refs(&a)],
            ),
        ),
    ]);
    let text = r.text("a/it.ics");
    assert!(!text.contains("DUE") && !text.contains("DTSTART") && !text.contains("VALARM"));
    let ch = &r.get("a/it.ics").changes;
    assert!(
        ch.contains(&Change::ItemDatesRemoved {
            due: Some("2027-01-20 17:00".to_string()),
            start: Some("2027-01-20 09:00".to_string()),
            alerts: vec!["-PT30M".to_string()],
        }),
        "{ch:?}"
    );
    r.check_all();

    // A grandchild under a checklist middle parent is an item too: flattened, it loses its dates.
    let r = run(&[
        ("a", "top.ics", synthetic("top", &[])),
        (
            "a",
            "cl.ics",
            synthetic("cl", &["RELATED-TO:top", &meta(r#"{"TaskType":1}"#)]),
        ),
        (
            "a",
            "gc.ics",
            with_alarms(
                "gc",
                &["RELATED-TO:cl", "DUE:20270120T170000"],
                &[&refs(&a)],
            ),
        ),
    ]);
    let text = r.text("a/gc.ics");
    assert!(!text.contains("DUE") && !text.contains("VALARM"), "{text}");
    assert!(text.contains("RELATED-TO;RELTYPE=PARENT:top"), "{text}");
    let ch = &r.get("a/gc.ics").changes;
    assert!(
        ch.iter()
            .any(|c| matches!(c, Change::ItemDatesRemoved { .. }))
    );
    assert!(ch.contains(&Change::Flattened {
        was: "cl".to_string()
    }));
    r.check_all();
}

#[test]
fn a_source_that_already_carries_a_twydo_property_is_read_only() {
    let r = run(&[
        ("a", "o.ics", synthetic("o", &["X-TWYDO-ORDER:3"])),
        ("a", "c.ics", synthetic("c", &["X-TWYDO-COPY-OF:x"])),
        (
            "a",
            "r.ics",
            synthetic("r", &["X-TWYDO-REPEAT-FROM:COMPLETION"]),
        ),
    ]);
    for (n, p) in [
        ("o", "X-TWYDO-ORDER"),
        ("c", "X-TWYDO-COPY-OF"),
        ("r", "X-TWYDO-REPEAT-FROM"),
    ] {
        assert_eq!(
            r.class(&format!("a/{n}.ics")),
            &Class::ReadOnly(format!("already carries {p}"))
        );
    }
    assert!(r.out.is_empty());
}

#[test]
fn m31_monthly_on_31_becomes_the_last_day_rule() {
    let r = run(&[(
        "a",
        "1.ics",
        synthetic("t", &["DUE;VALUE=DATE:20270131", "RRULE:FREQ=MONTHLY"]),
    )]);
    let rule = rrule_of(r.get("a/1.ics"));
    assert_eq!((rule.by_month_day, rule.by_set_pos), (vec![-1], vec![]));
    assert!(
        r.get("a/1.ics")
            .changes
            .iter()
            .any(|c| matches!(c, Change::DayWritten { .. }))
    );
    r.check_all();
}

#[test]
fn drifted_monthly_on_28_is_reported_and_keeps_28() {
    let r = run_state(&fixture("complete/recurrence-profiles/phone-m31-again"));
    let name = "list1/7c5d9635a8f2474bb61fc4a8bbebc74c.ics";
    let rule = rrule_of(r.get(name));
    assert_eq!(rule.by_month_day, vec![28]);
    let ch = &r.get(name).changes;
    assert!(ch.contains(&Change::Drifted28), "{ch:?}");
    // Its completed copies name it.
    let copy = r.get("list1/379987b8da2a468587693054f97688d1.ics");
    assert!(
        copy.changes.contains(&Change::CopyOf(
            "7c5d9635a8f2474bb61fc4a8bbebc74c".to_string()
        )),
        "{:?}",
        copy.changes
    );
    r.check_all();
}

#[test]
fn until_is_fitted_to_the_anchor() {
    let r = run(&[(
        "a",
        "1.ics",
        synthetic(
            "t",
            &["DUE:20270120T170000", "RRULE:FREQ=DAILY;UNTIL=20270201"],
        ),
    )]);
    assert!(
        r.get("a/1.ics").changes.contains(&Change::UntilFitted),
        "{:?}",
        r.get("a/1.ics").changes
    );
    r.check_all();
}

#[test]
fn from_completion_is_recorded() {
    let r = run(&[(
        "a",
        "1.ics",
        synthetic(
            "t",
            &[
                "DUE;VALUE=DATE:20270120",
                "RRULE:FREQ=DAILY",
                &meta(r#"{"RecurrenceFrom":2}"#),
            ],
        ),
    )]);
    let text = r.text("a/1.ics");
    assert!(has_line(&text, "X-TWYDO-REPEAT-FROM:COMPLETION"), "{text}");
    assert!(r.get("a/1.ics").changes.contains(&Change::RepeatFrom));
    r.check_all();
}

#[test]
fn ruid_capture_resolves_through_the_live_task() {
    let live = fs::read(
        fixture("set-repeat/phone-encodings/phone-repeat")
            .join("list1/a8d833aa427849239c35cb2d8cfef721.ics"),
    )
    .unwrap();
    let copy = synthetic(
        "copy1",
        &[
            "STATUS:COMPLETED",
            &meta(r#"{"RUID":"50db26560f0e460aaec06913e175829f"}"#),
        ],
    );
    let r = run(&[
        ("list1", "a8d833aa427849239c35cb2d8cfef721.ics", live),
        ("list1", "copy1.ics", copy),
    ]);
    let text = r.text("list1/copy1.ics");
    assert!(
        has_line(&text, "X-TWYDO-COPY-OF:a8d833aa427849239c35cb2d8cfef721"),
        "{text}"
    );
    // The live task keeps its own identity.
    assert!(
        !r.text("list1/a8d833aa427849239c35cb2d8cfef721.ics")
            .contains("COPY-OF")
    );
    r.check_all();
}

#[test]
fn copy_without_a_live_series_becomes_an_ordinary_completed_task() {
    let r = run(&[(
        "a",
        "1.ics",
        synthetic(
            "c",
            &["STATUS:COMPLETED", &meta(r#"{"RUID":"nobody-has-this"}"#)],
        ),
    )]);
    assert!(!r.text("a/1.ics").contains("COPY-OF"));
    assert!(
        r.get("a/1.ics")
            .changes
            .contains(&Change::HistoryWithoutSeries)
    );
    r.check_all();
}

#[test]
fn ended_in_place_series_is_not_a_copy() {
    let r = run(&[(
        "a",
        "1.ics",
        synthetic(
            "e",
            &[
                "STATUS:COMPLETED",
                "DUE;VALUE=DATE:20270101",
                "RRULE:FREQ=DAILY;COUNT=1",
                &meta(r#"{"RUID":"somebody"}"#),
            ],
        ),
    )]);
    assert!(!r.text("a/1.ics").contains("COPY-OF"));
    assert!(
        r.get("a/1.ics")
            .changes
            .iter()
            .all(|c| !matches!(c, Change::CopyOf(_) | Change::HistoryWithoutSeries))
    );
    r.check_all();
}

#[test]
fn ambiguous_series_is_read_only() {
    let live = |uid: &str| {
        synthetic(
            uid,
            &[
                "RRULE:FREQ=DAILY",
                "DUE;VALUE=DATE:20270101",
                &meta(r#"{"RUID":"s"}"#),
            ],
        )
    };
    let r = run(&[
        ("a", "l1.ics", live("l1")),
        ("a", "l2.ics", live("l2")),
        (
            "a",
            "c.ics",
            synthetic("c", &["STATUS:COMPLETED", &meta(r#"{"RUID":"s"}"#)]),
        ),
    ]);
    assert!(matches!(r.class("a/c.ics"), Class::ReadOnly(_)));
    assert!(!r.out.iter().any(|t| t.uid == "c"));
}

fn order_of(r: &Run, name: &str) -> Option<String> {
    r.text(name).lines().find_map(|l| {
        l.trim_end()
            .strip_prefix("X-TWYDO-ORDER:")
            .map(str::to_string)
    })
}

#[test]
fn three_level_family_is_flattened_and_renumbered_in_legacy_order() {
    let created = |n: u32| format!("CREATED:2027010{n}T000000Z");
    let r = run(&[
        ("a", "t.ics", synthetic("t", &[])),
        (
            "a",
            "d1.ics",
            synthetic(
                "d1",
                &["RELATED-TO:t", &created(1), &meta(r#"{"DisplayOrder":0}"#)],
            ),
        ),
        (
            "a",
            "m1.ics",
            synthetic(
                "m1",
                &["RELATED-TO:t", &created(2), &meta(r#"{"DisplayOrder":0}"#)],
            ),
        ),
        (
            "a",
            "m2.ics",
            synthetic(
                "m2",
                &["RELATED-TO:t", &created(3), &meta(r#"{"DisplayOrder":0}"#)],
            ),
        ),
        // Grandchildren, created before their parents' siblings to prove they come last.
        (
            "a",
            "g2.ics",
            synthetic(
                "g2",
                &["RELATED-TO:m2", &created(4), &meta(r#"{"DisplayOrder":0}"#)],
            ),
        ),
        (
            "a",
            "g1.ics",
            synthetic(
                "g1",
                &["RELATED-TO:m1", &created(5), &meta(r#"{"DisplayOrder":0}"#)],
            ),
        ),
    ]);
    assert_eq!(order_of(&r, "a/t.ics"), None);
    let got: Vec<Option<String>> = ["d1", "m1", "m2", "g1", "g2"]
        .iter()
        .map(|n| order_of(&r, &format!("a/{n}.ics")))
        .collect();
    let want: Vec<Option<String>> = (1..=5).map(|n| Some(n.to_string())).collect();
    assert_eq!(got, want);
    for g in ["g1", "g2"] {
        let t = r.get(&format!("a/{g}.ics"));
        assert!(
            r.text(&format!("a/{g}.ics"))
                .contains("RELATED-TO;RELTYPE=PARENT:t"),
            "{g}"
        );
        assert!(
            t.changes
                .iter()
                .any(|c| matches!(c, Change::Flattened { .. }))
        );
    }
    assert!(r.get("a/g1.ics").changes.contains(&Change::Flattened {
        was: "m1".to_string()
    }));
    assert!(r.get("a/d1.ics").changes.contains(&Change::Order(1)));
    r.check_all();
}

#[test]
fn non_parent_related_to_lines_are_kept() {
    let r = run(&[
        ("a", "p.ics", synthetic("p", &[])),
        (
            "a",
            "c.ics",
            synthetic(
                "c",
                &[
                    "RELATED-TO;RELTYPE=SIBLING:other",
                    "RELATED-TO:p",
                    "RELATED-TO;RELTYPE=CHILD:kid",
                ],
            ),
        ),
    ]);
    let text = r.text("a/c.ics");
    assert!(
        has_line(&text, "RELATED-TO;RELTYPE=SIBLING:other"),
        "{text}"
    );
    assert!(has_line(&text, "RELATED-TO;RELTYPE=CHILD:kid"));
    assert!(has_line(&text, "RELATED-TO;RELTYPE=PARENT:p"));
    assert!(!has_line(&text, "RELATED-TO:p"));
    r.check_all();
}

#[test]
fn a_parent_link_that_is_already_right_keeps_its_bytes() {
    let r = run(&[
        ("a", "p.ics", synthetic("p", &[])),
        (
            "a",
            "c.ics",
            synthetic("c", &["RELATED-TO;RELTYPE=PARENT:p"]),
        ),
    ]);
    assert!(
        !r.get("a/c.ics")
            .changes
            .iter()
            .any(|c| matches!(c, Change::Parent(_)))
    );
    r.check_all();
}

#[test]
fn lf_line_endings_are_kept() {
    let a = auto("PT0S");
    let crlf = with_alarms(
        "t",
        &[
            "DTSTART:20270120T080000",
            "DUE:20270120T170000",
            "DESCRIPTION:keep",
            &meta(r#"{"DisplayOrder":0}"#),
        ],
        &[&refs(&a)],
    );
    let lf = String::from_utf8(crlf).unwrap().replace("\r\n", "\n");
    let r = run(&[("a", "1.ics", lf.into_bytes())]);
    let text = r.text("a/1.ics");
    assert!(!text.contains('\r'), "{text:?}");
    assert!(text.contains("DESCRIPTION:keep\n"));
    assert!(text.contains("PRODID:-//Twydo//tdo "));
    r.check_all();
}

#[test]
fn a_vtimezone_beside_the_vtodo_is_kept_and_does_not_block() {
    let body = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//t//t//EN\r\nBEGIN:VTIMEZONE\r\n\
        TZID:Europe/Warsaw\r\nBEGIN:STANDARD\r\nDTSTART:19701025T030000\r\nTZOFFSETFROM:+0200\r\n\
        TZOFFSETTO:+0100\r\nEND:STANDARD\r\nEND:VTIMEZONE\r\nBEGIN:VTODO\r\nUID:z\r\n\
        SUMMARY:z\r\nDUE;TZID=Europe/Warsaw:20270120T170000\r\nEND:VTODO\r\nEND:VCALENDAR\r\n";
    let r = run(&[("a", "1.ics", body.as_bytes().to_vec())]);
    let text = r.text("a/1.ics");
    assert!(text.contains("TZOFFSETTO:+0100\r\n"));
    assert!(text.contains("BEGIN:VTIMEZONE"));
    r.check_all();
}

fn all_states() -> Vec<PathBuf> {
    let mut out = Vec::new();
    for op in fs::read_dir(fixture("")).unwrap() {
        let op = op.unwrap().path();
        if !op.is_dir() {
            continue;
        }
        for case in fs::read_dir(&op).unwrap() {
            let case = case.unwrap().path();
            if !case.is_dir() {
                continue;
            }
            for state in fs::read_dir(&case).unwrap() {
                let state = state.unwrap().path();
                if state.is_dir()
                    && fs::read_dir(&state)
                        .unwrap()
                        .any(|l| l.unwrap().path().is_dir())
                {
                    out.push(state);
                }
            }
        }
    }
    out.sort();
    out
}

#[test]
fn byte_check_passes_for_every_fixture_and_fails_on_an_unrecorded_change() {
    let mut converted = 0;
    let mut sample: Option<(Vec<u8>, ConvertedTask)> = None;
    for state in all_states() {
        let r = run_state(&state);
        for t in &r.out {
            let src = r.source(&t.key);
            verify::check(&src, t).unwrap_or_else(|e| panic!("{} {}: {e}", state.display(), t.key));
            converted += 1;
            if sample.is_none()
                && t.changes
                    .iter()
                    .any(|c| matches!(c, Change::AlertRelatedEnd { .. }))
                && !t
                    .changes
                    .iter()
                    .any(|c| matches!(c, Change::AlertElapsed { .. }))
            {
                sample = Some((src, t.clone()));
            }
        }
    }
    assert!(converted > 100, "{converted}");
    let (src, t) = sample.expect("a fixture with a related-end alert");

    // A changed line nothing records.
    let mut bad = t.clone();
    bad.bytes = String::from_utf8(bad.bytes)
        .unwrap()
        .replacen("SUMMARY:", "SUMMARY:x", 1)
        .into_bytes();
    assert!(verify::check(&src, &bad).is_err());
    // An added line.
    let mut bad = t.clone();
    bad.bytes = String::from_utf8(bad.bytes)
        .unwrap()
        .replacen("END:VTODO", "X-NEW:1\nEND:VTODO", 1)
        .into_bytes();
    assert!(verify::check(&src, &bad).is_err());
    // A lost line.
    let mut bad = t.clone();
    bad.bytes = String::from_utf8(bad.bytes)
        .unwrap()
        .split_inclusive('\n')
        .filter(|l| !l.starts_with("STATUS:"))
        .collect::<String>()
        .into_bytes();
    assert!(verify::check(&src, &bad).is_err());
    // A recorded change dropped: the trigger edit is no longer accounted for.
    let mut bad = t.clone();
    bad.changes
        .retain(|c| !matches!(c, Change::AlertRelatedEnd { .. }));
    assert!(verify::check(&src, &bad).is_err());
    // A kept 2Do property.
    let mut bad = t.clone();
    bad.bytes = String::from_utf8(bad.bytes)
        .unwrap()
        .replacen("END:VTODO", "X-2DOAPP-SYNC-IMAGE:1\nEND:VTODO", 1)
        .into_bytes();
    assert!(verify::check(&src, &bad).is_err());
}

#[test]
fn a_start_conversion_that_moves_a_start_relative_alert_is_read_only() {
    let a = alarm_lines("-PT30M");
    let r = run(&[
        (
            "a",
            "moves.ics",
            with_alarms(
                "moves",
                &["DTSTART:20270119T090000", "DUE;VALUE=DATE:20270120"],
                &[&refs(&a)],
            ),
        ),
        (
            "a",
            "same.ics",
            with_alarms(
                "same",
                &["DTSTART:20270120T090000Z", "DUE:20270120T170000Z"],
                &[&refs(&a)],
            ),
        ),
    ]);
    match r.class("a/moves.ics") {
        Class::ReadOnly(why) => assert!(why.contains("start-relative alert"), "{why}"),
        other => panic!("{other:?}"),
    }
    assert_eq!(r.class("a/same.ics"), &Class::Converted);
}

// ---- Codex review wave A ----

fn tampered(src: &[u8], t: &ConvertedTask, from: &str, to: &str) -> ConvertedTask {
    let text = String::from_utf8(t.bytes.clone()).unwrap();
    assert!(text.contains(from), "{from:?} not in {text}");
    let mut bad = t.clone();
    bad.bytes = text.replacen(from, to, 1).into_bytes();
    assert_ne!(bad.bytes, t.bytes);
    let _ = src;
    bad
}

#[test]
fn a_changed_trigger_offset_fails_the_byte_check_although_its_marker_is_recorded() {
    let r = run(&[(
        "a",
        "1.ics",
        with_alarms(
            "t",
            &["DUE:20300310T090000"],
            &[&refs(&alarm_lines("-PT15M"))],
        ),
    )]);
    let t = r.get("a/1.ics");
    assert!(t.changes.contains(&Change::AlertRelatedEnd { index: 0 }));
    let src = r.source(&t.key);
    verify::check(&src, t).unwrap();
    let bad = tampered(&src, t, "RELATED=END:-PT15M", "RELATED=END:-PT45M");
    assert!(verify::check(&src, &bad).is_err());
    let bad = tampered(&src, t, "TRIGGER;RELATED=END:-PT15M", "TRIGGER:-PT15M");
    assert!(verify::check(&src, &bad).is_err());
    let bad = tampered(
        &src,
        t,
        "TRIGGER;RELATED=END:-PT15M",
        "TRIGGER;RELATED=START:-PT15M",
    );
    assert!(verify::check(&src, &bad).is_err());
}

#[test]
fn a_deleted_or_altered_copy_of_line_fails_the_byte_check() {
    let live = synthetic("live", &["DUE:20270310T090000", "RRULE:FREQ=DAILY"]);
    let copy = synthetic("copy", &["STATUS:COMPLETED", &meta(r#"{"RUID":"live"}"#)]);
    let r = run(&[("a", "l.ics", live), ("a", "c.ics", copy)]);
    let t = r.get("a/c.ics");
    let src = r.source(&t.key);
    verify::check(&src, t).unwrap();
    let bad = tampered(&src, t, "X-TWYDO-COPY-OF:live\r\n", "");
    assert!(verify::check(&src, &bad).is_err());
    let bad = tampered(&src, t, "X-TWYDO-COPY-OF:live", "X-TWYDO-COPY-OF:other");
    assert!(verify::check(&src, &bad).is_err());
}

#[test]
fn a_changed_rrule_fails_the_byte_check_on_a_completed_task_too() {
    let r = run(&[(
        "a",
        "1.ics",
        synthetic(
            "t",
            &[
                "STATUS:COMPLETED",
                "DUE;VALUE=DATE:20270131",
                "RRULE:FREQ=MONTHLY",
            ],
        ),
    )]);
    let t = r.get("a/1.ics");
    let src = r.source(&t.key);
    verify::check(&src, t).unwrap();
    assert!(
        t.changes
            .iter()
            .any(|c| matches!(c, Change::DayWritten { .. }))
    );
    let bad = tampered(&src, t, "BYMONTHDAY=-1", "BYMONTHDAY=5");
    assert!(verify::check(&src, &bad).is_err());
}

#[test]
fn a_changed_start_order_or_parent_value_fails_the_byte_check() {
    let r = run(&[(
        "a",
        "1.ics",
        synthetic(
            "t",
            &[
                "DTSTART:20270120T170000Z",
                "DUE:20270120T170000Z",
                &meta(&json_start(2027, 1, 20, 9, 0)),
            ],
        ),
    )]);
    let t = r.get("a/1.ics");
    let src = r.source(&t.key);
    verify::check(&src, t).unwrap();
    let bad = tampered(
        &src,
        t,
        "DTSTART:20270120T080000Z",
        "DTSTART:20270120T070000Z",
    );
    assert!(verify::check(&src, &bad).is_err());

    let r = run(&[
        ("a", "p.ics", synthetic("p", &[])),
        ("a", "m.ics", synthetic("m", &["RELATED-TO:p"])),
        ("a", "g.ics", synthetic("g", &["RELATED-TO:m"])),
    ]);
    let t = r.get("a/g.ics");
    let src = r.source(&t.key);
    verify::check(&src, t).unwrap();
    let bad = tampered(&src, t, "RELTYPE=PARENT:p", "RELTYPE=PARENT:zzz");
    assert!(verify::check(&src, &bad).is_err());
    let bad = tampered(&src, t, "X-TWYDO-ORDER:", "X-TWYDO-ORDER:9");
    assert!(verify::check(&src, &bad).is_err());
}

#[test]
fn a_parent_link_keeps_its_unrelated_parameters() {
    let r = run(&[
        ("a", "p.ics", synthetic("p", &[])),
        (
            "a",
            "c.ics",
            synthetic("c", &["RELATED-TO;RELTYPE=PARENT;X-KEEP=sentinel:p"]),
        ),
        (
            "a",
            "d.ics",
            synthetic("d", &["RELATED-TO;X-KEEP=sentinel:c"]),
        ),
    ]);
    let text = r.text("a/c.ics");
    assert!(
        has_line(&text, "RELATED-TO;RELTYPE=PARENT;X-KEEP=sentinel:p"),
        "{text}"
    );
    assert!(
        !r.get("a/c.ics")
            .changes
            .iter()
            .any(|c| matches!(c, Change::Parent(_)))
    );
    // A necessary rewrite changes the target and the type only.
    let text = r.text("a/d.ics");
    assert!(
        has_line(&text, "RELATED-TO;X-KEEP=sentinel;RELTYPE=PARENT:p"),
        "{text}"
    );
    r.check_all();
}

#[test]
fn a_copy_of_names_the_uid_text_escaped_so_it_reads_back_as_the_live_uid() {
    for uid in [r"series\,a", r"series\;a", r"a\\b"] {
        let json_uid = uid.replace('\\', r"\\");
        let live = synthetic(uid, &["DUE:20270310T090000", "RRULE:FREQ=DAILY"]);
        let copy = synthetic(
            "copy",
            &[
                "STATUS:COMPLETED",
                &meta(&format!(r#"{{"RUID":"{json_uid}"}}"#)).replace('\\', "%5C"),
            ],
        );
        let r = run(&[("a", "l.ics", live), ("a", "c.ics", copy)]);
        let t = r.get("a/c.ics");
        let cal = ical::parse(&t.bytes).unwrap();
        let todo = cal.root.children_named("VTODO").next().unwrap();
        let p = todo.prop("X-TWYDO-COPY-OF").expect("a copy-of line");
        assert_eq!(
            twydo_core::ical::value::unescape_text(&p.value),
            uid,
            "{}",
            p.value
        );
        r.check_all();
    }
}

#[test]
fn until_on_a_timed_anchor_ends_at_the_end_of_its_named_day() {
    // Legacy compares UNTIL by date only: the Jan 6 17:00 occurrence survives.
    for (due, until, want) in [
        (
            "DUE:20270102T170000",
            "UNTIL=20270106T090000",
            "UNTIL=20270106T235959",
        ),
        (
            "DUE:20270102T170000Z",
            "UNTIL=20270106T090000Z",
            "UNTIL=20270106T235959Z",
        ),
        (
            "DUE;TZID=Europe/Warsaw:20270102T170000",
            "UNTIL=20270106T090000Z",
            "UNTIL=20270106T225959Z",
        ),
        (
            "DUE:20270102T170000",
            "UNTIL=20270106",
            "UNTIL=20270106T235959",
        ),
    ] {
        let r = run(&[(
            "a",
            "1.ics",
            synthetic("t", &[due, &format!("RRULE:FREQ=DAILY;{until}")]),
        )]);
        let t = r.get("a/1.ics");
        let text = r.text("a/1.ics");
        assert!(text.contains(want), "{due} {until}: {text}");
        assert!(t.changes.contains(&Change::UntilFitted), "{:?}", t.changes);
        r.check_all();
        // The last legacy occurrence is still before the end.
        let rule = rrule_of(t);
        let twydo_core::model::repeat::End::Until(u) = &rule.end else {
            panic!("{rule:?}")
        };
        let day = match u {
            twydo_core::ical::value::IcalDateTime::Floating(n) => n.date(),
            twydo_core::ical::value::IcalDateTime::Utc(t) => t.date_naive(),
            other => panic!("{other:?}"),
        };
        assert!(day >= chrono::NaiveDate::from_ymd_opt(2027, 1, 6).unwrap());
    }
}

#[test]
fn a_child_of_a_parent_cycle_keeps_its_parent_link_bytes() {
    let r = run(&[
        ("a", "c1.ics", synthetic("c1", &["RELATED-TO:c2"])),
        ("a", "c2.ics", synthetic("c2", &["RELATED-TO:c1"])),
        ("a", "c3.ics", synthetic("c3", &["RELATED-TO:c1"])),
    ]);
    let t = r.get("a/c3.ics");
    assert!(
        has_line(&r.text("a/c3.ics"), "RELATED-TO:c1"),
        "{}",
        r.text("a/c3.ics")
    );
    assert!(
        !t.changes
            .iter()
            .any(|c| matches!(c, Change::Parent(_) | Change::Flattened { .. }))
    );
    r.check_all();
}

// ---- the byte check proves each change from the source, not from the converter's own record ----

fn rule_text_of(t: &ConvertedTask) -> String {
    let cal = ical::parse(&t.bytes).unwrap();
    cal.root
        .children_named("VTODO")
        .next()
        .unwrap()
        .prop("RRULE")
        .unwrap()
        .value
        .clone()
}

#[test]
fn an_elapsed_trigger_must_keep_the_source_total_even_when_the_record_agrees() {
    let r = run(&[(
        "a",
        "1.ics",
        with_alarms(
            "t",
            &["DUE:20300310T090000"],
            &[&refs(&alarm_lines("-P1D"))],
        ),
    )]);
    let t = r.get("a/1.ics");
    let src = r.source(&t.key);
    verify::check(&src, t).unwrap();
    assert!(String::from_utf8_lossy(&t.bytes).contains("-PT24H"));
    let mut bad = tampered(&src, t, "-PT24H", "-PT48H");
    bad.expect.alerts.get_mut(&0).unwrap().value = Some("-PT48H".to_string());
    for c in &mut bad.changes {
        if let Change::AlertElapsed { now, .. } = c {
            *now = "-PT48H".to_string();
        }
    }
    assert!(verify::check(&src, &bad).is_err());
}

#[test]
fn related_end_needs_the_source_to_count_from_the_due_even_when_the_record_agrees() {
    // A real start earlier than the due: legacy counts the alert from the start.
    let r = run(&[(
        "a",
        "1.ics",
        with_alarms(
            "t",
            &["DTSTART:20300310T080000", "DUE:20300310T090000"],
            &[&refs(&alarm_lines("-PT15M"))],
        ),
    )]);
    let t = r.get("a/1.ics");
    let src = r.source(&t.key);
    verify::check(&src, t).unwrap();
    assert!(!String::from_utf8_lossy(&t.bytes).contains("RELATED=END"));
    let mut bad = tampered(&src, t, "TRIGGER:-PT15M", "TRIGGER;RELATED=END:-PT15M");
    bad.changes.push(Change::AlertRelatedEnd { index: 0 });
    bad.expect.alerts.insert(
        0,
        twydo_core::import::convert::AlertExpect {
            end: true,
            value: None,
        },
    );
    assert!(verify::check(&src, &bad).is_err());
}

#[test]
fn a_rewritten_rrule_may_change_only_what_its_change_names_even_when_the_record_agrees() {
    let r = run(&[(
        "a",
        "1.ics",
        synthetic(
            "t",
            &[
                "STATUS:COMPLETED",
                "DUE;VALUE=DATE:20270131",
                "RRULE:FREQ=MONTHLY",
            ],
        ),
    )]);
    let t = r.get("a/1.ics");
    let src = r.source(&t.key);
    verify::check(&src, t).unwrap();
    let text = rule_text_of(t);
    for (from, to) in [
        ("FREQ=MONTHLY", "FREQ=YEARLY"),
        ("BYMONTHDAY=-1", "BYMONTHDAY=5"),
        ("BYMONTHDAY=-1", "BYMONTHDAY=-1;COUNT=3"),
    ] {
        let new = text.replacen(from, to, 1);
        let mut bad = tampered(&src, t, &text, &new);
        if let Ok(rule) = twydo_core::recur::parse_strict(&new) {
            bad.expect.rule = Some(rule);
        }
        assert!(verify::check(&src, &bad).is_err(), "{new}");
    }

    // UNTIL fitted: the interval and count may not move with it.
    let r = run(&[(
        "a",
        "2.ics",
        synthetic(
            "u",
            &[
                "DUE:20270120T170000",
                "RRULE:FREQ=DAILY;INTERVAL=2;UNTIL=20270201",
            ],
        ),
    )]);
    let t = r.get("a/2.ics");
    let src = r.source(&t.key);
    verify::check(&src, t).unwrap();
    let text = rule_text_of(t);
    let new = text.replacen("INTERVAL=2", "INTERVAL=3", 1);
    let mut bad = tampered(&src, t, &text, &new);
    bad.expect.rule = Some(twydo_core::recur::parse_strict(&new).unwrap());
    assert!(verify::check(&src, &bad).is_err());
}

#[test]
fn a_rewritten_dtstart_keeps_the_sources_other_parameters() {
    let r = run(&[(
        "a",
        "1.ics",
        synthetic(
            "t",
            &[
                "DTSTART;X-KEEP=sentinel:20270120T170000Z",
                "DUE:20270120T170000Z",
                &meta(&json_start(2027, 1, 20, 9, 0)),
            ],
        ),
    )]);
    let t = r.get("a/1.ics");
    let src = r.source(&t.key);
    verify::check(&src, t).unwrap();
    assert!(String::from_utf8_lossy(&t.bytes).contains("X-KEEP=sentinel"));
    let bad = tampered(&src, t, ";X-KEEP=sentinel", "");
    assert!(verify::check(&src, &bad).is_err());
}

#[test]
fn a_grandchild_of_a_cycle_member_is_flattened_to_the_cycle_member() {
    let r = run(&[
        ("a", "c1.ics", synthetic("c1", &["RELATED-TO:c2"])),
        ("a", "c2.ics", synthetic("c2", &["RELATED-TO:c1"])),
        ("a", "c3.ics", synthetic("c3", &["RELATED-TO:c1"])),
        ("a", "c4.ics", synthetic("c4", &["RELATED-TO:c3"])),
    ]);
    let text = r.text("a/c4.ics");
    assert!(has_line(&text, "RELATED-TO;RELTYPE=PARENT:c1"), "{text}");
    assert!(r.get("a/c4.ics").changes.contains(&Change::Flattened {
        was: "c3".to_string()
    }));
    // The cycle member's own child keeps its bytes.
    assert!(has_line(&r.text("a/c3.ics"), "RELATED-TO:c1"));
    r.check_all();
}

#[test]
fn a_wrong_fitted_until_fails_the_byte_check_even_when_the_record_agrees() {
    let r = run(&[(
        "a",
        "1.ics",
        synthetic(
            "t",
            &[
                "DUE:20270102T170000",
                "RRULE:FREQ=DAILY;UNTIL=20270106T090000",
            ],
        ),
    )]);
    let t = r.get("a/1.ics");
    let src = r.source(&t.key);
    verify::check(&src, t).unwrap();
    for to in ["UNTIL=20270107T235959", "UNTIL=20270106T000000"] {
        let mut bad = tampered(&src, t, "UNTIL=20270106T235959", to);
        let text = rule_text_of(t).replace("UNTIL=20270106T235959", to);
        bad.expect.rule = Some(twydo_core::recur::parse_strict(&text).unwrap());
        assert!(verify::check(&src, &bad).is_err(), "{to}");
    }
}

#[test]
fn a_missing_related_end_flip_fails_the_byte_check() {
    let r = run(&[(
        "a",
        "1.ics",
        with_alarms(
            "t",
            &["DUE:20300310T090000"],
            &[&refs(&alarm_lines("-PT15M"))],
        ),
    )]);
    let t = r.get("a/1.ics");
    let src = r.source(&t.key);
    verify::check(&src, t).unwrap();
    // The converter forgot the flip and its record.
    let mut bad = tampered(&src, t, "TRIGGER;RELATED=END:-PT15M", "TRIGGER:-PT15M");
    bad.changes
        .retain(|c| !matches!(c, Change::AlertRelatedEnd { .. }));
    bad.expect.alerts.clear();
    assert!(verify::check(&src, &bad).is_err());
}
