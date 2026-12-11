//! Reminders on the new format: nominal alarm days, the alert anchor, eligibility and the
//! other versions of a conflicted task. All content is synthetic.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Duration, NaiveDateTime, NaiveTime, Utc};
use chrono_tz::Tz;
use twydo_core::config::{Config, ListPrefs, StorageFormat};
use twydo_core::format::{describe_alarm, describe_alarm_in};
use twydo_core::ical::parse;
use twydo_core::model::own::{classify, tasks_from_calendar};
use twydo_core::model::{Task, tasks_from_calendar as legacy_tasks};
use twydo_core::remind::{Cause, Plan, Sent, Settings, plan, plan_with, timed, timed_in};
use twydo_core::vdir::{Collection, LoadReport, load_as};
use twydo_core::views::{Snapshot, View, counts};

const WARSAW: Tz = chrono_tz::Europe::Warsaw;

fn ics(uid: &str, body: &str) -> String {
    format!(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//t//t//EN\r\nBEGIN:VTODO\r\nUID:{uid}\r\n\
         SUMMARY:{uid}\r\n{body}END:VTODO\r\nEND:VCALENDAR\r\n"
    )
}

fn alarm(trigger: &str) -> String {
    format!("BEGIN:VALARM\r\nACTION:DISPLAY\r\nDESCRIPTION:x\r\n{trigger}\r\nEND:VALARM\r\n")
}

fn new_task_in(list: &str, uid: &str, body: &str) -> Task {
    let cal = parse(ics(uid, body).as_bytes()).unwrap();
    tasks_from_calendar(&cal, list, Path::new(&format!("{list}/{uid}.ics")))
        .pop()
        .unwrap()
}

fn new_task(body: &str) -> Task {
    new_task_in("l", "t", body)
}

fn utc(s: &str) -> DateTime<Utc> {
    NaiveDateTime::parse_from_str(s, "%Y%m%dT%H%M%SZ")
        .unwrap()
        .and_utc()
}

fn at(task: &Task) -> Vec<DateTime<Utc>> {
    timed_in(task, WARSAW, StorageFormat::New)
        .iter()
        .filter(|t| t.causes.iter().any(|c| matches!(c, Cause::Alert { .. })))
        .map(|t| t.at)
        .collect()
}

/// A due value in Warsaw and one end-relative alarm.
fn end_alarm(due: &str, trigger: &str) -> Task {
    new_task(&format!(
        "DUE;TZID=Europe/Warsaw:{due}\r\n{}",
        alarm(&format!("TRIGGER;RELATED=END:{trigger}"))
    ))
}

#[test]
fn nominal_day_keeps_wall_time_across_dst() {
    // Autumn: the day before the change is 25 hours long.
    assert_eq!(
        at(&end_alarm("20271031T090000", "-P1D")),
        [utc("20271030T070000Z")]
    );
    assert_eq!(
        at(&end_alarm("20271031T090000", "-PT24H")),
        [utc("20271030T080000Z")]
    );
    // Spring: 23 hours.
    assert_eq!(
        at(&end_alarm("20270328T090000", "-P1D")),
        [utc("20270327T080000Z")]
    );
    assert_eq!(
        at(&end_alarm("20270328T090000", "-PT24H")),
        [utc("20270327T070000Z")]
    );
    // The words keep the two apart: a nominal day and 24 elapsed hours differ here.
    let said = |due: &str, trigger: &str| {
        let t = end_alarm(due, trigger);
        describe_alarm_in(&t.alarms[0], &t, WARSAW, StorageFormat::New)
    };
    assert_eq!(said("20271031T090000", "-P1D"), "1 d before due");
    assert_eq!(said("20271031T090000", "-PT24H"), "24 h before due");
    assert_eq!(said("20271031T090000", "-P1DT2H"), "1 d 2 h before due");
    assert_eq!(said("20271031T090000", "-P2D"), "2 d before due");
    assert_eq!(said("20271031T090000", "-PT90M"), "90 min before due");
    // A date-only due counts from local midnight.
    let t = new_task(&format!(
        "DUE;VALUE=DATE:20270115\r\n{}",
        alarm("TRIGGER;RELATED=END:-P1DT2H")
    ));
    assert_eq!(at(&t), [utc("20270113T210000Z")]);
}

#[test]
fn nominal_day_into_a_gap_and_a_fold() {
    // 02:30 on 2027-03-28 does not exist: one hour later.
    assert_eq!(
        at(&end_alarm("20270329T023000", "-P1D")),
        [utc("20270328T013000Z")]
    );
    // 02:30 on 2027-10-31 is ambiguous: the earlier.
    assert_eq!(
        at(&end_alarm("20271101T023000", "-P1D")),
        [utc("20271031T003000Z")]
    );
}

#[test]
fn nominal_day_in_the_anchors_zone() {
    // 09:00 in New York on 2027-11-08 (EST, UTC-5); two days before, across the US change on
    // 2027-11-07, is 09:00 EDT (UTC-4), not 48 hours earlier.
    let t = new_task(&format!(
        "DUE;TZID=America/New_York:20271108T090000\r\n{}",
        alarm("TRIGGER;RELATED=END:-P2D")
    ));
    assert_eq!(at(&t), [utc("20271106T130000Z")]);
    // A floating value counts in the configured zone, a UTC one by 24 h.
    let t = new_task(&format!(
        "DUE:20271031T090000\r\n{}",
        alarm("TRIGGER;RELATED=END:-P1D")
    ));
    assert_eq!(at(&t), [utc("20271030T070000Z")]);
    let t = new_task(&format!(
        "DUE:20271031T080000Z\r\n{}",
        alarm("TRIGGER;RELATED=END:-P1D")
    ));
    assert_eq!(at(&t), [utc("20271030T080000Z")]);
}

#[test]
fn legacy_alarm_arithmetic_unchanged() {
    let body = format!(
        "DUE;TZID=Europe/Warsaw:20271031T090000\r\n{}",
        alarm("TRIGGER;RELATED=END:-P1D")
    );
    let cal = parse(ics("t", &body).as_bytes()).unwrap();
    let t = legacy_tasks(&cal, "l", Path::new("l/t.ics")).pop().unwrap();
    // Twenty-four hours, whatever the zone does.
    let alerts = |v: Vec<twydo_core::remind::Timed>| -> Vec<DateTime<Utc>> {
        v.iter()
            .filter(|e| e.causes.iter().any(|c| matches!(c, Cause::Alert { .. })))
            .map(|e| e.at)
            .collect()
    };
    let at = alerts(timed(&t, WARSAW));
    assert_eq!(at, [utc("20271030T080000Z")]);
    let at = alerts(timed_in(&t, WARSAW, StorageFormat::Legacy));
    assert_eq!(at, [utc("20271030T080000Z")]);
}

fn classified(body: &str) -> Task {
    let mut tasks = vec![new_task(body)];
    let mut sources = HashMap::new();
    sources.insert(PathBuf::from("l/t.ics"), ics("t", body).into_bytes());
    classify(&mut tasks, &sources, WARSAW);
    tasks.pop().unwrap()
}

#[test]
fn alert_anchor_rules() {
    let both = |trigger: &str| {
        new_task(&format!(
            "DTSTART;TZID=Europe/Warsaw:20270115T080000\r\n\
             DUE;TZID=Europe/Warsaw:20270115T100000\r\n{}",
            alarm(trigger)
        ))
    };
    // An unqualified trigger counts from the start, RELATED=END from the due.
    assert_eq!(at(&both("TRIGGER:-PT30M")), [utc("20270115T063000Z")]);
    assert_eq!(
        at(&both("TRIGGER;RELATED=END:-PT30M")),
        [utc("20270115T083000Z")]
    );
    // The named date is absent: the other one, with a warning.
    let no_start = classified(&format!(
        "DUE;TZID=Europe/Warsaw:20270115T100000\r\n{}",
        alarm("TRIGGER:-PT30M")
    ));
    assert_eq!(at(&no_start), [utc("20270115T083000Z")]);
    assert!(
        no_start
            .warnings
            .contains(&"alert counted from the due: no start".to_string()),
        "{:?}",
        no_start.warnings
    );
    let no_due = classified(&format!(
        "DTSTART;TZID=Europe/Warsaw:20270115T080000\r\n{}",
        alarm("TRIGGER;RELATED=END:-PT30M")
    ));
    assert_eq!(at(&no_due), [utc("20270115T063000Z")]);
    assert!(
        no_due
            .warnings
            .contains(&"alert counted from the start: no due".to_string()),
        "{:?}",
        no_due.warnings
    );
    // Both present: no warning.
    assert!(
        classified(&format!(
            "DTSTART;TZID=Europe/Warsaw:20270115T080000\r\n\
         DUE;TZID=Europe/Warsaw:20270115T100000\r\n{}",
            alarm("TRIGGER:-PT30M")
        ))
        .warnings
        .is_empty()
    );
    // The description names the anchor used.
    let a = &no_start.alarms[0];
    assert_eq!(
        describe_alarm_in(a, &no_start, WARSAW, StorageFormat::New),
        "30 min before due"
    );
    let a = &no_due.alarms[0];
    assert_eq!(
        describe_alarm_in(a, &no_due, WARSAW, StorageFormat::New),
        "30 min before start"
    );
    let b = both("TRIGGER:-PT30M");
    assert_eq!(
        describe_alarm_in(&b.alarms[0], &b, WARSAW, StorageFormat::New),
        "30 min before start"
    );
    // Legacy: unqualified counts from the due only without a start, unchanged.
    let cal = parse(
        ics(
            "t",
            &format!(
                "DUE;TZID=Europe/Warsaw:20270115T100000\r\n{}",
                alarm("TRIGGER:-PT30M")
            ),
        )
        .as_bytes(),
    )
    .unwrap();
    let l = legacy_tasks(&cal, "l", Path::new("l/t.ics")).pop().unwrap();
    assert_eq!(
        describe_alarm(&l.alarms[0], &l, WARSAW),
        "30 min before due"
    );
    assert_eq!(
        l.alert_anchor_in(false, StorageFormat::Legacy)
            .map(|(a, _)| a),
        l.alert_anchor(false)
    );
}

fn config(lists: &[(&str, ListPrefs)], morning: u32) -> Config {
    let mut c = Config::with_vdir(PathBuf::from("/nonexistent"));
    c.timezone = Some("Europe/Warsaw".to_string());
    c.storage.format = StorageFormat::New;
    c.morning_time = NaiveTime::from_hms_opt(morning, 0, 0).unwrap();
    for (k, v) in lists {
        c.lists.insert(k.to_string(), v.clone());
    }
    c
}

fn settings(morning: u32) -> Settings {
    Settings {
        tz: WARSAW,
        morning: NaiveTime::from_hms_opt(morning, 0, 0).unwrap(),
        catch_up: Duration::hours(24),
    }
}

/// `(list, uid, body)` files as a classified new-format snapshot.
fn snap_of(files: &[(&str, &str, &str)], lists: &[(&str, ListPrefs)]) -> Snapshot {
    let mut tasks = Vec::new();
    let mut sources = HashMap::new();
    for (list, uid, body) in files {
        tasks.push(new_task_in(list, uid, body));
        sources.insert(
            PathBuf::from(format!("{list}/{uid}.ics")),
            ics(uid, body).into_bytes(),
        );
    }
    classify(&mut tasks, &sources, WARSAW);
    let mut ids: Vec<String> = tasks.iter().map(|t| t.collection.clone()).collect();
    ids.push("work".to_string());
    ids.sort();
    ids.dedup();
    let collections = ids
        .into_iter()
        .map(|id| Collection {
            path: PathBuf::from(&id),
            display_name: None,
            id,
            color: None,
        })
        .collect();
    Snapshot::new(
        LoadReport {
            collections,
            tasks,
            sources,
            format: StorageFormat::New,
            tz: WARSAW,
            ..Default::default()
        },
        config(lists, 23),
    )
}

fn keys(p: &Plan) -> Vec<String> {
    p.due.iter().map(|d| d.key.clone()).collect()
}

#[test]
fn subtasks_and_read_only_tasks_fire() {
    let timed_due = "DUE;TZID=Europe/Warsaw:20270115T100000\r\n";
    let rel = alarm("TRIGGER;RELATED=END:-PT30M");
    let abs = alarm("TRIGGER;VALUE=DATE-TIME:20270115T071500Z");
    let files = [
        ("work", "parent", "".to_string()),
        ("work", "dated", format!("RELATED-TO:parent\r\n{timed_due}")),
        ("work", "undated-rel", format!("RELATED-TO:parent\r\n{rel}")),
        ("work", "undated-abs", format!("RELATED-TO:parent\r\n{abs}")),
        (
            "work",
            "rdate",
            format!("{timed_due}RDATE:20270120T100000Z\r\n"),
        ),
        (
            "work",
            "cancelled",
            format!("STATUS:CANCELLED\r\n{timed_due}"),
        ),
        (
            "work",
            "completed",
            format!("STATUS:COMPLETED\r\nCOMPLETED:20270114T090000Z\r\n{timed_due}"),
        ),
    ];
    let refs: Vec<(&str, &str, &str)> =
        files.iter().map(|(a, b, c)| (*a, *b, c.as_str())).collect();
    let s = snap_of(&refs, &[]);
    assert!(s.tasks[s.find("rdate").unwrap()].blocked.is_some());
    let now = utc("20270115T120000Z");
    let p = plan(&s, &Sent::new(), now, &settings(23));
    let mut got = keys(&p);
    got.sort();
    assert_eq!(
        got,
        [
            "t:dated@2027-01-15T09:00:00Z",
            "t:rdate@2027-01-15T09:00:00Z",
            "t:undated-abs@2027-01-15T07:15:00Z",
        ]
    );
}

#[test]
fn the_orphan_fires_at_its_alert() {
    let root = format!("{}/tests/data/own/orphan", env!("CARGO_MANIFEST_DIR"));
    let report = load_as(Path::new(&root), StorageFormat::New, WARSAW).unwrap();
    let mut cfg = Config::with_vdir(root.into());
    cfg.storage.format = StorageFormat::New;
    cfg.timezone = Some("Europe/Warsaw".to_string());
    let s = Snapshot::new(report, cfg);
    let p = plan(&s, &Sent::new(), utc("20270115T081000Z"), &settings(23));
    assert_eq!(
        keys(&p),
        [
            "t:orphan@2027-01-15T07:30:00Z",
            "t:orphan@2027-01-15T08:00:00Z"
        ]
    );
}

#[test]
fn today_total_over_the_views_fixture() {
    let root = format!("{}/tests/data/own/views", env!("CARGO_MANIFEST_DIR"));
    let report = load_as(Path::new(&root), StorageFormat::New, WARSAW).unwrap();
    let mut cfg = Config::with_vdir(root.into());
    cfg.storage.format = StorageFormat::New;
    cfg.timezone = Some("Europe/Warsaw".to_string());
    let s = Snapshot::new(report, cfg);
    let now = utc("20270115T090000Z").with_timezone(&WARSAW);
    assert_eq!(counts(&s, &View::Today, now).total, 7);
}

fn other(list: &str, uid: &str, body: &str) -> Task {
    new_task_in(list, uid, body)
}

fn due_alarm(h: u32) -> String {
    format!(
        "DUE;TZID=Europe/Warsaw:20270115T{h:02}0000\r\n{}",
        alarm("TRIGGER;RELATED=END:PT0S")
    )
}

#[test]
fn other_versions() {
    let s = snap_of(&[("work", "u", &due_alarm(9))], &[]);
    let now = utc("20270115T120000Z");
    let run =
        |others: &[Task], s: &Snapshot| plan_with(s, others, &Sent::new(), now, &settings(23));

    // A different due: two keys.
    let p = run(&[other("work", "u", &due_alarm(10))], &s);
    assert_eq!(
        keys(&p),
        ["t:u@2027-01-15T08:00:00Z", "t:u@2027-01-15T09:00:00Z"]
    );
    // An identical trigger fires once.
    let p = run(&[other("work", "u", &due_alarm(9))], &s);
    assert_eq!(keys(&p), ["t:u@2027-01-15T08:00:00Z"]);
    // Completed, cancelled: none.
    for status in [
        "STATUS:COMPLETED\r\nCOMPLETED:20270114T090000Z\r\n",
        "STATUS:CANCELLED\r\n",
    ] {
        let o = other("work", "u", &format!("{status}{}", due_alarm(10)));
        assert_eq!(keys(&run(&[o], &s)), ["t:u@2027-01-15T08:00:00Z"]);
    }
    // A hidden list: none.
    let hidden = ListPrefs {
        hidden: true,
        ..Default::default()
    };
    let s2 = snap_of(&[("work", "u", &due_alarm(9))], &[("gone", hidden)]);
    let o = other("gone", "u", &due_alarm(10));
    assert_eq!(keys(&run(&[o], &s2)), ["t:u@2027-01-15T08:00:00Z"]);
    // Legacy snapshots ignore them.
    let mut legacy = snap_of(&[("work", "u", &due_alarm(9))], &[]);
    legacy.config.storage.format = StorageFormat::Legacy;
    let p = run(&[other("work", "u", &due_alarm(10))], &legacy);
    assert_eq!(keys(&p), ["t:u@2027-01-15T08:00:00Z"]);
}

#[test]
fn other_versions_share_the_digest() {
    // The snapshot's copy has no due today; another version is date-only due today.
    let s = snap_of(&[("work", "u", "DUE;VALUE=DATE:20270201\r\n")], &[]);
    let now = utc("20270115T080500Z");
    let o = other("work", "u", "DUE;VALUE=DATE:20270115\r\n");
    let o2 = other("work", "u", "DUE;VALUE=DATE:20270115\r\n");
    let p = plan_with(&s, &[o, o2], &Sent::new(), now, &settings(8));
    let digest: Vec<_> = p.due.iter().filter(|d| d.key.starts_with("d:")).collect();
    assert_eq!(digest.len(), 1);
    assert_eq!(digest[0].title, "1 due today");
    assert_eq!(digest[0].body, "u");
    // The same UID due today in the snapshot too: still once, under the earliest due.
    let s = snap_of(&[("work", "u", "DUE;VALUE=DATE:20270115\r\n")], &[]);
    let o = other("work", "u", "DUE;VALUE=DATE:20270110\r\n");
    let p = plan_with(&s, &[o], &Sent::new(), now, &settings(8));
    let d = p.due.iter().find(|d| d.key.starts_with("d:")).unwrap();
    assert_eq!(d.title, "1 overdue");
}

#[test]
fn alert_lines_name_the_anchor_used() {
    use twydo_core::details::alert_lines;
    // RELATED=END with no due counts from the start, and the detail says so.
    let t = new_task(&format!(
        "DTSTART;TZID=Europe/Warsaw:20270115T080000\r\n{}",
        alarm("TRIGGER;RELATED=END:-PT30M")
    ));
    assert_eq!(
        alert_lines(&t, WARSAW, StorageFormat::New),
        ["30 min before start"]
    );
    // An unqualified trigger with no start counts from the due.
    let t = new_task(&format!(
        "DUE;TZID=Europe/Warsaw:20270115T100000\r\n{}",
        alarm("TRIGGER:-PT30M")
    ));
    assert_eq!(
        alert_lines(&t, WARSAW, StorageFormat::New),
        ["30 min before due"]
    );
    // Legacy wording is unchanged: RELATED=END reads as due.
    let cal = parse(
        ics(
            "t",
            &format!(
                "DTSTART;TZID=Europe/Warsaw:20270115T080000\r\n{}",
                alarm("TRIGGER;RELATED=END:-PT30M")
            ),
        )
        .as_bytes(),
    )
    .unwrap();
    let l = legacy_tasks(&cal, "l", Path::new("l/t.ics")).pop().unwrap();
    assert_eq!(
        alert_lines(&l, WARSAW, StorageFormat::Legacy),
        [describe_alarm(&l.alarms[0], &l, WARSAW)]
    );
}

#[test]
fn a_queued_recurring_completion_silences_the_stored_versions_but_not_the_next_occurrence() {
    use std::collections::HashSet;
    // The overlay advanced the series: the live task is open again with tomorrow's due.
    let live = format!(
        "DUE;TZID=Europe/Warsaw:20270116T090000\r\n{}",
        alarm("TRIGGER;RELATED=END:PT0S")
    );
    let uids: HashSet<String> = ["u".to_string()].into();
    let s = snap_of(&[("work", "u", &live)], &[])
        .with_pending(uids.clone())
        .with_completing(uids);
    let now = utc("20270115T120000Z");
    // A stored version still holds today's occurrence that was just completed.
    let p = plan_with(
        &s,
        &[other("work", "u", &due_alarm(10))],
        &Sent::new(),
        now,
        &settings(23),
    );
    assert!(p.due.is_empty(), "{:?}", keys(&p));
    // The advanced live occurrence still fires at its own time.
    let later = plan_with(
        &s,
        &[other("work", "u", &due_alarm(10))],
        &Sent::new(),
        utc("20270116T081000Z"),
        &settings(23),
    );
    assert_eq!(keys(&later), ["t:u@2027-01-16T08:00:00Z"]);
    // The digest does not count the completed occurrence either.
    let now = utc("20270115T080500Z");
    let o = other("work", "u", "DUE;VALUE=DATE:20270115\r\n");
    let p = plan_with(&s, &[o], &Sent::new(), now, &settings(8));
    assert!(
        p.due.iter().all(|d| !d.key.starts_with("d:")),
        "{:?}",
        keys(&p)
    );
    assert_eq!(p.skip, ["d:2027-01-15"]);
}

#[test]
fn same_uid_files_notify_once_per_instant_and_once_in_the_digest() {
    let now = utc("20270115T120000Z");
    // Two files of one UID with the same timed due: one delivery.
    let s = snap_of(
        &[("work", "u", &due_alarm(9)), ("home", "u", &due_alarm(9))],
        &[],
    );
    let p = plan_with(&s, &[], &Sent::new(), now, &settings(23));
    assert_eq!(keys(&p), ["t:u@2027-01-15T08:00:00Z"]);
    // Different dues: each instant once.
    let s = snap_of(
        &[("work", "u", &due_alarm(9)), ("home", "u", &due_alarm(10))],
        &[],
    );
    let p = plan_with(&s, &[], &Sent::new(), now, &settings(23));
    assert_eq!(
        keys(&p),
        ["t:u@2027-01-15T08:00:00Z", "t:u@2027-01-15T09:00:00Z"]
    );
    // The digest lists the UID once, under its earliest qualifying due.
    let s = snap_of(
        &[
            ("work", "u", "DUE;VALUE=DATE:20270115\r\n"),
            ("home", "u", "DUE;VALUE=DATE:20270110\r\n"),
        ],
        &[],
    );
    let p = plan_with(&s, &[], &Sent::new(), utc("20270115T080500Z"), &settings(8));
    let d = p.due.iter().find(|d| d.key.starts_with("d:")).unwrap();
    assert_eq!(d.title, "1 overdue");
    assert_eq!(d.body, "u");
}
