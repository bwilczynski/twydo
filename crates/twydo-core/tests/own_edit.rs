use chrono::{NaiveDate, NaiveDateTime, TimeZone, Utc};
use chrono_tz::Tz;
use twydo_core::edit::own::{Notice, apply_changes};
use twydo_core::edit::{Change, Due};
use twydo_core::ical::{Calendar, parse, serialize};
use twydo_core::model::repeat::{End, Freq, RRule};
use twydo_core::model::{AlertOffset, TaskKind};
use twydo_core::repeatinput::RepeatSpec;

const TZ: Tz = chrono_tz::Europe::Warsaw;

fn task(lines: &[&str]) -> Calendar {
    let mut s = String::from(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Synthetic//EN\r\nBEGIN:VTODO\r\nUID:own-e1\r\nSUMMARY:Synthetic\r\n",
    );
    for l in lines {
        s.push_str(l);
        s.push_str("\r\n");
    }
    s.push_str("END:VTODO\r\nEND:VCALENDAR\r\n");
    parse(s.as_bytes()).unwrap()
}

fn text(cal: &Calendar) -> String {
    String::from_utf8(serialize(cal)).unwrap()
}

fn has(cal: &Calendar, line: &str) -> bool {
    text(cal).lines().any(|l| l == line)
}

fn day(y: i32, m: u32, d: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(y, m, d).unwrap()
}

fn time(y: i32, m: u32, d: u32, h: u32, mi: u32) -> NaiveDateTime {
    day(y, m, d).and_hms_opt(h, mi, 0).unwrap()
}

fn now() -> chrono::DateTime<Utc> {
    Utc.with_ymd_and_hms(2027, 1, 1, 12, 0, 0).unwrap()
}

fn edit(cal: &mut Calendar, c: Change) -> Result<Vec<Notice>, twydo_core::edit::EditError> {
    apply_changes(cal, &[c], now(), TZ)
}

fn monthly() -> RRule {
    RRule {
        freq: Freq::Monthly,
        interval: 1,
        by_day: vec![],
        by_month_day: vec![],
        by_month: vec![],
        by_set_pos: vec![],
        end: End::Never,
        unknown: vec![],
    }
}

fn spec(rule: RRule, from_completion: bool) -> Change {
    Change::Repeat(Some(RepeatSpec {
        rule,
        from_completion,
    }))
}

#[test]
fn start_due_table() {
    let mut c = task(&["DUE;VALUE=DATE:20270310"]);
    assert!(
        edit(&mut c, Change::Start(Some(Due::Date(day(2027, 3, 1)))))
            .unwrap()
            .is_empty()
    );
    assert!(has(&c, "DTSTART;VALUE=DATE:20270301"));

    let mut c = task(&["DUE;VALUE=DATE:20270310"]);
    let n = edit(
        &mut c,
        Change::Start(Some(Due::Time(time(2027, 3, 1, 9, 0)))),
    )
    .unwrap();
    assert!(has(&c, "DTSTART;VALUE=DATE:20270301"));
    assert_eq!(n, vec![Notice::StartTimeDropped]);

    let mut c = task(&["DUE;TZID=Europe/Warsaw:20270310T170000"]);
    let n = edit(&mut c, Change::Start(Some(Due::Date(day(2027, 3, 1))))).unwrap();
    assert!(has(&c, "DTSTART;TZID=Europe/Warsaw:20270301T000000"));
    assert_eq!(n, vec![Notice::StartAtMidnight]);

    let mut c = task(&["DUE:20270310T160000Z"]);
    let n = edit(
        &mut c,
        Change::Start(Some(Due::Time(time(2027, 3, 1, 9, 0)))),
    )
    .unwrap();
    assert!(has(&c, "DTSTART:20270301T080000Z"));
    assert!(matches!(n.as_slice(), [Notice::StartConverted { .. }]));

    // start on the due's day, date-only
    let mut c = task(&["DUE;VALUE=DATE:20270310"]);
    let before = text(&c);
    assert!(edit(&mut c, Change::Start(Some(Due::Date(day(2027, 3, 10))))).is_err());
    assert_eq!(text(&c), before);

    // floating due
    let mut c = task(&["DUE:20270310T170000"]);
    assert!(
        edit(
            &mut c,
            Change::Start(Some(Due::Time(time(2027, 3, 10, 17, 0))))
        )
        .is_err()
    );
    assert!(
        edit(
            &mut c,
            Change::Start(Some(Due::Time(time(2027, 3, 10, 16, 59))))
        )
        .is_ok()
    );
    assert!(has(&c, "DTSTART:20270310T165900"));

    // a due before the start
    let mut c = task(&["DTSTART;VALUE=DATE:20270305"]);
    assert!(edit(&mut c, Change::Due(Some(Due::Date(day(2027, 3, 1))))).is_err());
    assert!(!text(&c).contains("DUE"));

    // clearing keeps or removes only the one date
    let mut c = task(&["DTSTART;VALUE=DATE:20270301", "DUE;VALUE=DATE:20270310"]);
    edit(&mut c, Change::Due(None)).unwrap();
    assert!(has(&c, "DTSTART;VALUE=DATE:20270301"));
    assert!(!text(&c).contains("DUE"));
    let mut c = task(&["DTSTART;VALUE=DATE:20270301", "DUE;VALUE=DATE:20270310"]);
    edit(&mut c, Change::Start(None)).unwrap();
    assert!(!text(&c).contains("DTSTART"));
    assert!(has(&c, "DUE;VALUE=DATE:20270310"));
}

#[test]
fn orphan_edits_are_refused() {
    let cases: Vec<(Vec<&str>, Change, &str)> = vec![
        (
            vec!["DUE;VALUE=DATE:20270310", "RRULE:FREQ=WEEKLY"],
            Change::Due(None),
            "repeat",
        ),
        (
            vec![
                "DUE:20270310T090000Z",
                "BEGIN:VALARM",
                "ACTION:DISPLAY",
                "TRIGGER;RELATED=END:-PT30M",
                "END:VALARM",
            ],
            Change::Due(None),
            "alert",
        ),
        (
            vec![
                "DTSTART:20270310T090000Z",
                "BEGIN:VALARM",
                "ACTION:DISPLAY",
                "TRIGGER:-PT30M",
                "END:VALARM",
            ],
            Change::Start(None),
            "alert",
        ),
    ];
    for (lines, change, word) in cases {
        let mut c = task(&lines);
        let before = text(&c);
        let e = edit(&mut c, change).unwrap_err().to_string();
        assert!(e.contains(word) && e.contains("first"), "{e}");
        assert_eq!(text(&c), before);
    }
}

#[test]
fn repeats_are_written_with_their_day() {
    let mut c = task(&["DUE;VALUE=DATE:20270131"]);
    edit(&mut c, spec(monthly(), false)).unwrap();
    assert!(has(&c, "RRULE:FREQ=MONTHLY;BYMONTHDAY=-1"));
    assert!(!text(&c).contains("X-TWYDO-REPEAT-FROM"));

    let mut c = task(&["DUE;VALUE=DATE:20270131"]);
    edit(&mut c, spec(monthly(), true)).unwrap();
    assert!(has(&c, "RRULE:FREQ=MONTHLY"));
    assert!(has(&c, "X-TWYDO-REPEAT-FROM:COMPLETION"));
    edit(&mut c, spec(monthly(), false)).unwrap();
    assert!(!text(&c).contains("X-TWYDO-REPEAT-FROM"));

    let mut c = task(&["DUE:20270115T090000"]);
    let mut r = monthly();
    r.end = End::Until(twydo_core::ical::value::IcalDateTime::Date(day(
        2027, 6, 30,
    )));
    let n = edit(&mut c, spec(r, false)).unwrap();
    assert!(has(
        &c,
        "RRULE:FREQ=MONTHLY;BYMONTHDAY=15;UNTIL=20270630T235959"
    ));
    assert_eq!(n, vec![Notice::UntilConverted]);

    let mut c = task(&["DUE;TZID=Europe/Warsaw:20270115T090000"]);
    let mut r = monthly();
    r.end = End::Until(twydo_core::ical::value::IcalDateTime::Date(day(
        2027, 6, 30,
    )));
    edit(&mut c, spec(r, false)).unwrap();
    assert!(has(
        &c,
        "RRULE:FREQ=MONTHLY;BYMONTHDAY=15;UNTIL=20270630T215959Z"
    ));

    let mut c = task(&[]);
    assert!(edit(&mut c, spec(monthly(), false)).is_err());

    let mut c = task(&[
        "DUE;VALUE=DATE:20270131",
        "RRULE:FREQ=MONTHLY;BYMONTHDAY=-1",
    ]);
    edit(&mut c, Change::Due(Some(Due::Date(day(2027, 2, 15))))).unwrap();
    assert!(has(&c, "RRULE:FREQ=MONTHLY;BYMONTHDAY=15"));

    let mut c = task(&[
        "DUE;VALUE=DATE:20270131",
        "RRULE:FREQ=MONTHLY;BYMONTHDAY=-1",
        "X-TWYDO-REPEAT-FROM:COMPLETION",
    ]);
    edit(&mut c, Change::Repeat(None)).unwrap();
    assert!(!text(&c).contains("RRULE") && !text(&c).contains("X-TWYDO-REPEAT-FROM"));

    let mut c = task(&["DUE;VALUE=DATE:20270131", "RRULE:FREQ=WEEKLY"]);
    edit(&mut c, Change::RepeatInterval(2)).unwrap();
    assert!(has(&c, "RRULE:FREQ=WEEKLY;INTERVAL=2"));
    edit(&mut c, Change::RepeatInterval(1)).unwrap();
    assert!(has(&c, "RRULE:FREQ=WEEKLY"));
}

#[test]
fn alerts_count_from_the_due() {
    let mut c = task(&["DUE:20270310T090000Z"]);
    edit(&mut c, Change::Alert(AlertOffset::new(30))).unwrap();
    let t = text(&c);
    assert!(t.contains(
        "BEGIN:VALARM\r\nACTION:DISPLAY\r\nDESCRIPTION:Synthetic\r\nTRIGGER;RELATED=END:-PT30M\r\nEND:VALARM\r\n"
    ));
    assert!(!t.contains("X-2DOAPP"));
    edit(&mut c, Change::Alert(AlertOffset::new(45))).unwrap();
    assert!(has(&c, "TRIGGER;RELATED=END:-PT45M"));
    edit(&mut c, Change::Alert(None)).unwrap();
    assert!(!text(&c).contains("VALARM"));

    let mut c = task(&[]);
    assert!(edit(&mut c, Change::Alert(AlertOffset::new(30))).is_err());
}

#[test]
fn a_same_alert_keeps_its_bytes() {
    let mut c = task(&[
        "DUE:20270310T090000Z",
        "BEGIN:VALARM",
        "ACTION:DISPLAY",
        "TRIGGER;RELATED=END:-P1D",
        "END:VALARM",
    ]);
    edit(&mut c, Change::Alert(AlertOffset::new(1440))).unwrap();
    assert!(has(&c, "TRIGGER;RELATED=END:-P1D"));
    edit(&mut c, Change::Alert(AlertOffset::new(60))).unwrap();
    assert!(has(&c, "TRIGGER;RELATED=END:-PT60M"));
}

#[test]
fn no_task_types() {
    let mut c = task(&[]);
    assert!(edit(&mut c, Change::Kind(TaskKind::Checklist)).is_err());
}

#[test]
fn untouched_lines_keep_their_bytes() {
    let src = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Synthetic//EN\r\nBEGIN:VTODO\r\nUID:own-e2\r\n\
SUMMARY:Old\r\nDESCRIPTION:A long note that is folded\r\n  across two lines\r\nX-OTHER-APP;FOO=bar:keep\r\n\x20me\r\nDTSTAMP:20260101T000000Z\r\nLAST-MODIFIED:20260101T000000Z\r\nEND:VTODO\r\nEND:VCALENDAR\r\n";
    let mut c = parse(src.as_bytes()).unwrap();
    edit(&mut c, Change::Summary("New".into())).unwrap();
    let out = text(&c);
    let expect = src
        .replace("SUMMARY:Old", "SUMMARY:New")
        .replace("20260101T000000Z", "20270101T120000Z");
    assert_eq!(out, expect);
}

#[test]
fn the_remembered_start_day_is_reset_with_the_start() {
    let base = [
        "DTSTART;VALUE=DATE:20270228",
        "DUE;VALUE=DATE:20270301",
        "RRULE:FREQ=MONTHLY;BYMONTHDAY=1",
        "X-TWYDO-START-DAY:31",
    ];
    let mut c = task(&base);
    edit(&mut c, Change::Start(Some(Due::Date(day(2027, 2, 10))))).unwrap();
    assert!(!text(&c).contains("X-TWYDO-START-DAY"));
    let mut c = task(&base);
    edit(&mut c, Change::Start(None)).unwrap();
    assert!(!text(&c).contains("X-TWYDO-START-DAY"));
    let mut c = task(&base);
    edit(&mut c, spec(monthly(), false)).unwrap();
    assert!(!text(&c).contains("X-TWYDO-START-DAY"));
    // a due edit that leaves the start alone keeps it
    let mut c = task(&base);
    edit(&mut c, Change::Due(Some(Due::Date(day(2027, 3, 2))))).unwrap();
    assert!(has(&c, "X-TWYDO-START-DAY:31"));
}

#[test]
fn a_date_due_reads_a_timed_start_in_its_own_frame() {
    let mut c = task(&["DUE;VALUE=DATE:20270310"]);
    let n = edit(
        &mut c,
        Change::Start(Some(Due::Time(time(2027, 3, 1, 9, 0)))),
    )
    .unwrap();
    assert_eq!(n, vec![Notice::StartTimeDropped]);
    let mut c = task(&["DTSTART:20270301T233000Z"]);
    let n = edit(&mut c, Change::Due(Some(Due::Date(day(2027, 3, 10))))).unwrap();
    assert!(has(&c, "DTSTART;VALUE=DATE:20270301"));
    assert_eq!(n, vec![Notice::StartTimeDropped]);
}

#[test]
fn a_utc_until_becomes_a_day_of_the_old_zone() {
    let mut c = task(&[
        "DUE;TZID=America/New_York:20270115T090000",
        "RRULE:FREQ=MONTHLY;BYMONTHDAY=15;UNTIL=20270701T035959Z",
    ]);
    let n = edit(&mut c, Change::Due(Some(Due::Date(day(2027, 1, 15))))).unwrap();
    assert!(has(&c, "RRULE:FREQ=MONTHLY;BYMONTHDAY=15;UNTIL=20270630"));
    assert_eq!(n, vec![Notice::UntilConverted]);
}

#[test]
fn conversions_on_existing_dates() {
    // a due edit converts the start and says so
    let mut c = task(&[
        "DTSTART;TZID=Europe/Warsaw:20270301T090000",
        "DUE:20270310T160000Z",
    ]);
    let n = edit(
        &mut c,
        Change::Due(Some(Due::Time(time(2027, 3, 10, 17, 0)))),
    )
    .unwrap();
    assert!(has(&c, "DUE:20270310T160000Z"));
    assert!(has(&c, "DTSTART:20270301T080000Z"));
    assert!(matches!(n.as_slice(), [Notice::StartConverted { .. }]));
    // UTC due + date start: local midnight
    let mut c = task(&["DUE:20270310T160000Z"]);
    let n = edit(&mut c, Change::Start(Some(Due::Date(day(2027, 3, 1))))).unwrap();
    assert!(has(&c, "DTSTART:20270301T000000Z"));
    assert_eq!(n, vec![Notice::StartAtMidnight]);
    // zoned due + floating start keeps the due's TZID
    let mut c = task(&["DUE;TZID=Europe/Warsaw:20270310T170000"]);
    let n = edit(
        &mut c,
        Change::Start(Some(Due::Time(time(2027, 3, 1, 9, 0)))),
    )
    .unwrap();
    assert!(has(&c, "DTSTART;TZID=Europe/Warsaw:20270301T090000"));
    assert!(matches!(n.as_slice(), [Notice::StartConverted { .. }]));
    // UTC anchor UNTIL
    let mut c = task(&["DUE:20270115T090000Z"]);
    let mut r = monthly();
    r.end = End::Until(twydo_core::ical::value::IcalDateTime::Date(day(
        2027, 6, 30,
    )));
    edit(&mut c, spec(r, false)).unwrap();
    assert!(has(
        &c,
        "RRULE:FREQ=MONTHLY;BYMONTHDAY=15;UNTIL=20270630T235959Z"
    ));
    // empty description removes it
    let mut c = task(&["DESCRIPTION:note"]);
    edit(&mut c, Change::Description(Some(String::new()))).unwrap();
    assert!(!text(&c).contains("DESCRIPTION"));
    // alarm description is escaped
    let mut c = task(&["DUE:20270310T090000Z"]);
    edit(&mut c, Change::Summary("a, b; c".into())).unwrap();
    edit(&mut c, Change::Alert(AlertOffset::new(5))).unwrap();
    assert!(text(&c).contains("DESCRIPTION:a\\, b\\; c\r\nTRIGGER"));
}

#[test]
fn creates_plain_and_subtask_files() {
    use std::path::Path;
    use twydo_core::edit::NewTask;
    use twydo_core::edit::own::new_task;
    use twydo_core::model::own::tasks_from_calendar;

    let (plain, notes) = new_task(&NewTask::plain("l", "Plain"), "u1", None, now(), TZ).unwrap();
    assert!(notes.is_empty());
    let t = text(&plain);
    assert!(!t.contains("DESCRIPTION") && !t.contains("X-2DOAPP-") && !t.contains("RELATED-TO"));
    assert!(has(&plain, "SEQUENCE:0") && has(&plain, "STATUS:NEEDS-ACTION"));
    assert!(has(&plain, "CREATED:20270101T120000Z") && has(&plain, "CALSCALE:GREGORIAN"));
    let r = &tasks_from_calendar(&plain, "l", Path::new("u1.ics"))[0];
    assert_eq!((r.uid.as_str(), r.summary.as_str()), ("u1", "Plain"));
    assert!(r.parent.is_none() && r.order.is_none());

    let mut sub = NewTask::plain("l", "Sub");
    sub.parent = Some("p".into());
    sub.description = Some("Notes".into());
    let (sub, _) = new_task(&sub, "u2", Some(2), now(), TZ).unwrap();
    assert!(has(&sub, "RELATED-TO;RELTYPE=PARENT:p") && has(&sub, "X-TWYDO-ORDER:2"));
    assert!(has(&sub, "DESCRIPTION:Notes"));
    let r = &tasks_from_calendar(&sub, "l", Path::new("u2.ics"))[0];
    assert_eq!(r.parent.as_deref(), Some("p"));
    assert_eq!(r.order, Some(2));
    assert_eq!(r.description.as_deref(), Some("Notes"));

    let mut rep = NewTask::plain("l", "Rep");
    rep.due = Some(Due::Date(day(2027, 1, 31)));
    rep.repeat = Some(RepeatSpec {
        rule: monthly(),
        from_completion: false,
    });
    let (rep, _) = new_task(&rep, "u3", None, now(), TZ).unwrap();
    assert!(has(&rep, "RRULE:FREQ=MONTHLY;BYMONTHDAY=-1"));
    let r = &tasks_from_calendar(&rep, "l", Path::new("u3.ics"))[0];
    assert!(r.due.is_some() && r.rrule.is_some());

    let mut proj = NewTask::plain("l", "P");
    proj.kind = TaskKind::Project;
    assert!(new_task(&proj, "u4", None, now(), TZ).is_err());
}

fn read_back(c: &Calendar) -> twydo_core::model::Task {
    let mut v =
        twydo_core::model::own::tasks_from_calendar(c, "work", std::path::Path::new("w/t.ics"));
    assert_eq!(v.len(), 1);
    v.remove(0)
}

#[test]
fn a_date_start_is_midnight_of_the_dues_own_form() {
    let mut c = task(&["DUE:20270310T160000Z"]);
    let n = edit(&mut c, Change::Start(Some(Due::Date(day(2027, 3, 1))))).unwrap();
    assert!(has(&c, "DTSTART:20270301T000000Z"));
    assert_eq!(n, vec![Notice::StartAtMidnight]);
    let t = read_back(&c);
    assert!(t.blocked.is_none(), "{:?}", t.blocked);
    let mut c = task(&["DUE:20270310T160000"]);
    edit(&mut c, Change::Start(Some(Due::Date(day(2027, 3, 1))))).unwrap();
    assert!(has(&c, "DTSTART:20270301T000000"));
}

#[test]
fn a_conversion_that_cannot_round_trip_is_refused() {
    // 01:30Z on 2027-10-31 is the second 02:30 in Warsaw; the first-occurrence rule reads it
    // back as 00:30Z, so the floating form cannot hold it.
    let mut c = task(&["DTSTART:20271031T013000Z", "DUE:20271101T080000"]);
    let before = text(&c);
    assert!(
        edit(
            &mut c,
            Change::Due(Some(Due::Time(time(2027, 11, 1, 9, 0))))
        )
        .is_err()
    );
    assert_eq!(text(&c), before);
    // an ordinary one round-trips
    let mut c = task(&["DTSTART:20271030T013000Z", "DUE:20271101T080000"]);
    edit(
        &mut c,
        Change::Due(Some(Due::Time(time(2027, 11, 1, 9, 0)))),
    )
    .unwrap();
    assert!(has(&c, "DTSTART:20271030T033000"));
}

#[test]
fn clearing_a_due_rewrites_the_day_from_the_start() {
    let mut c = task(&[
        "DTSTART;VALUE=DATE:20270101",
        "DUE;VALUE=DATE:20270131",
        "RRULE:FREQ=MONTHLY;BYMONTHDAY=-1",
    ]);
    edit(&mut c, Change::Due(None)).unwrap();
    assert!(has(&c, "RRULE:FREQ=MONTHLY;BYMONTHDAY=1"));
    let t = read_back(&c);
    assert!(t.blocked.is_none(), "{:?}", t.blocked);
}

#[test]
fn a_written_rule_must_pass_the_reader() {
    let mut c = task(&["DUE;VALUE=DATE:20270115"]);
    let mut r = monthly();
    r.end = End::Count(0);
    let before = text(&c);
    assert!(edit(&mut c, spec(r, false)).is_err());
    assert_eq!(text(&c), before);
}

#[test]
fn a_form_change_keeps_the_remembered_start_day() {
    let mut c = task(&[
        "DTSTART;VALUE=DATE:20270228",
        "DUE;VALUE=DATE:20270301",
        "X-TWYDO-START-DAY:31",
    ]);
    edit(&mut c, Change::Due(Some(Due::Time(time(2027, 3, 1, 9, 0))))).unwrap();
    assert!(has(&c, "X-TWYDO-START-DAY:31"));
    assert_eq!(read_back(&c).start_day, Some(31));
    // a change of the start's calendar date drops it
    let mut c = task(&[
        "DTSTART:20270227T233000Z",
        "DUE:20270310T080000",
        "X-TWYDO-START-DAY:31",
    ]);
    edit(
        &mut c,
        Change::Due(Some(Due::Time(time(2027, 3, 10, 9, 0)))),
    )
    .unwrap();
    assert!(has(&c, "DTSTART:20270228T003000"));
    assert!(!text(&c).contains("X-TWYDO-START-DAY"));
}

#[test]
fn a_zero_end_alarm_is_at_due() {
    let zero = [
        "DUE:20270310T090000Z",
        "BEGIN:VALARM",
        "ACTION:DISPLAY",
        "DESCRIPTION:x",
        "TRIGGER;RELATED=END:PT0M",
        "END:VALARM",
    ];
    let mut c = task(&zero);
    assert_eq!(
        read_back(&c).custom_alert,
        twydo_core::model::CustomAlert::AtDue
    );
    edit(&mut c, Change::Alert(None)).unwrap();
    assert!(!text(&c).contains("VALARM"));
    let mut c = task(&zero);
    edit(&mut c, Change::Alert(AlertOffset::new(30))).unwrap();
    assert_eq!(text(&c).matches("BEGIN:VALARM").count(), 1);
    assert!(has(&c, "TRIGGER;RELATED=END:-PT30M"));
}

fn refused_unchanged(lines: &[&str], change: Change) {
    let mut c = task(lines);
    let before = serialize(&c);
    assert!(edit(&mut c, change).is_err(), "{lines:?}");
    assert_eq!(serialize(&c), before, "{lines:?}");
}

#[test]
fn a_typed_time_in_a_clock_change_gap_is_refused_for_every_form() {
    // 2027-03-28 02:30 does not exist in Warsaw. A floating due is read in that zone.
    let gap = Due::Time(time(2027, 3, 28, 2, 30));
    refused_unchanged(&["DUE:20270301T100000"], Change::Due(Some(gap)));
    refused_unchanged(&["DUE;VALUE=DATE:20270301"], Change::Due(Some(gap)));
    refused_unchanged(&[], Change::Due(Some(gap)));
    // ... and a typed start, whatever the due is.
    refused_unchanged(&[], Change::Start(Some(gap)));
    refused_unchanged(&["DUE:20270401T100000"], Change::Start(Some(gap)));
    refused_unchanged(
        &["DUE;TZID=America/New_York:20270401T100000"],
        Change::Start(Some(gap)),
    );
    // A time just outside the gap is written.
    let mut c = task(&[]);
    edit(
        &mut c,
        Change::Due(Some(Due::Time(time(2027, 3, 28, 3, 0)))),
    )
    .unwrap();
    assert!(has(&c, "DUE:20270328T030000"));
}

#[test]
fn a_date_start_that_would_become_a_midnight_in_a_gap_is_refused() {
    // Havana springs forward at midnight on 2027-03-14: 00:00 does not exist there.
    refused_unchanged(
        &["DUE;TZID=America/Havana:20270320T120000"],
        Change::Start(Some(Due::Date(day(2027, 3, 14)))),
    );
    // A UTC due has no such midnight problem.
    let mut c = task(&["DUE:20270320T120000Z"]);
    edit(&mut c, Change::Start(Some(Due::Date(day(2027, 3, 14))))).unwrap();
    assert!(has(&c, "DTSTART:20270314T000000Z"));
}

#[test]
fn a_whitespace_only_description_is_not_written() {
    let mut c = task(&["DESCRIPTION:Old"]);
    edit(&mut c, Change::Description(Some("  \n ".into()))).unwrap();
    assert!(!text(&c).contains("DESCRIPTION"));
    let mut c = task(&[]);
    edit(&mut c, Change::Description(Some("  ".into()))).unwrap();
    assert!(!text(&c).contains("DESCRIPTION"));
    let t = twydo_core::edit::own::new_task(
        &twydo_core::edit::NewTask {
            description: Some(" \t".into()),
            ..twydo_core::edit::NewTask::plain("l", "Synthetic")
        },
        "own-n1",
        None,
        now(),
        TZ,
    )
    .unwrap()
    .0;
    assert!(!text(&t).contains("DESCRIPTION"));
}
