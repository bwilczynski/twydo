use chrono::{NaiveDate, NaiveDateTime, TimeZone, Utc};
use chrono_tz::Tz;
use twydo_core::config::StorageFormat;
use twydo_core::dateinput::{DueShift, input_text, shift_due};
use twydo_core::edit::own::{Closing, Notice, Repeated, apply_changes, close_repeating};
use twydo_core::edit::{Change, Due};
use twydo_core::ical::value::IcalDateTime;
use twydo_core::ical::{Calendar, parse, serialize};
use twydo_core::model::AlertOffset;
use twydo_core::model::repeat::{End, Freq, RRule};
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
    // Long lines are folded on the wire.
    text(cal).replace("\r\n ", "").lines().any(|l| l == line)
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

const LAST_DAY: &str = "RRULE:FREQ=MONTHLY;BYMONTHDAY=-1";
const SERIES: &str = "X-TWYDO-SERIES-DUE";

fn last_day_task() -> Calendar {
    task(&["DUE;VALUE=DATE:20261231", LAST_DAY])
}

fn once(d: Due) -> Change {
    Change::DueOnce(d)
}

fn date(m: u32, d: u32) -> Due {
    Due::Date(day(2026, m, d))
}

fn refused(cal: &mut Calendar, changes: &[Change], why: &str) {
    let before = text(cal);
    let e = apply_changes(cal, changes, now(), TZ)
        .unwrap_err()
        .to_string();
    assert_eq!(e, why, "{changes:?}");
    assert_eq!(text(cal), before);
}

#[test]
fn due_once_keeps_the_rule() {
    let mut c = task(&[
        "DUE;VALUE=DATE:20261231",
        LAST_DAY,
        "DTSTAMP:20260101T000000Z",
        "LAST-MODIFIED:20260101T000000Z",
    ]);
    let before = text(&c);
    assert!(edit(&mut c, once(date(12, 28))).unwrap().is_empty());
    let expect = before
        .replace("DUE;VALUE=DATE:20261231", "DUE;VALUE=DATE:20261228")
        .replace(
            "BYMONTHDAY=-1\r\n",
            "BYMONTHDAY=-1\r\nX-TWYDO-SERIES-DUE;VALUE=DATE;X-TWYDO-FOR=20261228:20261231\r\n",
        )
        .replace("20260101T000000Z", "20270101T120000Z");
    assert_eq!(text(&c), expect);
}

#[test]
fn due_once_twice_keeps_the_first_series_date() {
    let mut c = last_day_task();
    edit(&mut c, once(date(12, 28))).unwrap();
    edit(&mut c, once(date(12, 29))).unwrap();
    assert!(has(&c, "DUE;VALUE=DATE:20261229"));
    assert!(has(
        &c,
        "X-TWYDO-SERIES-DUE;VALUE=DATE;X-TWYDO-FOR=20261229:20261231"
    ));
    assert_eq!(text(&c).matches(SERIES).count(), 1);
}

#[test]
fn due_once_back_to_the_series_removes_the_property() {
    let mut c = last_day_task();
    edit(&mut c, once(date(12, 28))).unwrap();
    edit(&mut c, once(date(12, 31))).unwrap();
    assert!(has(&c, "DUE;VALUE=DATE:20261231"));
    assert!(!text(&c).contains(SERIES));

    let mut c = task(&["DUE:20261231T100000", LAST_DAY]);
    edit(&mut c, once(Due::Time(time(2026, 12, 31, 11, 0)))).unwrap();
    assert!(has(
        &c,
        "X-TWYDO-SERIES-DUE;X-TWYDO-FOR=20261231T110000:20261231T100000"
    ));
}

#[test]
fn due_once_allows_a_day_off_the_pattern() {
    let mut c = task(&["DUE;VALUE=DATE:20270112", "RRULE:FREQ=MONTHLY;BYDAY=2TU"]);
    edit(&mut c, once(Due::Date(day(2027, 1, 15)))).unwrap();
    assert!(has(&c, "DUE;VALUE=DATE:20270115"));
    assert!(has(&c, "RRULE:FREQ=MONTHLY;BYDAY=2TU"));
    assert!(has(
        &c,
        "X-TWYDO-SERIES-DUE;VALUE=DATE;X-TWYDO-FOR=20270115:20270112"
    ));
}

#[test]
fn due_once_is_refused() {
    let new = once(date(12, 28));
    let mut c = task(&["DUE;VALUE=DATE:20261231"]);
    refused(
        &mut c,
        std::slice::from_ref(&new),
        "this task does not repeat",
    );

    let mut c = task(&["DTSTART;VALUE=DATE:20261201", LAST_DAY]);
    refused(&mut c, std::slice::from_ref(&new), "set a due date first");

    let mut c = last_day_task();
    for other in [
        Change::Due(Some(date(12, 29))),
        Change::Due(None),
        spec(monthly(), false),
        Change::Repeat(None),
        once(date(12, 29)),
    ] {
        let why = "one due change at a time";
        refused(&mut c, &[new.clone(), other.clone()], why);
        refused(&mut c, &[other, new.clone()], why);
    }

    let mut c = task(&["DTSTART:20261201T090000", "DUE:20261231T170000", LAST_DAY]);
    refused(
        &mut c,
        std::slice::from_ref(&new),
        "this would drop the start's time: change the start first",
    );

    let mut c = task(&[
        "DTSTART;VALUE=DATE:20261228",
        "DUE;VALUE=DATE:20261231",
        LAST_DAY,
    ]);
    refused(&mut c, &[new], "the start must be before the due date");
}

#[test]
fn due_once_on_plain_after_done_acts_as_due() {
    let lines = [
        "DUE;VALUE=DATE:20261231",
        "RRULE:FREQ=MONTHLY",
        "X-TWYDO-REPEAT-FROM:COMPLETION",
    ];
    let (mut a, mut b) = (task(&lines), task(&lines));
    edit(&mut a, Change::Due(Some(date(12, 28)))).unwrap();
    edit(&mut b, once(date(12, 28))).unwrap();
    assert_eq!(text(&a), text(&b));
    assert!(!text(&b).contains(SERIES));
}

#[test]
fn due_moves_the_series_and_forgets() {
    let mut c = last_day_task();
    edit(&mut c, once(date(12, 28))).unwrap();
    edit(&mut c, Change::Due(Some(date(12, 29)))).unwrap();
    assert!(has(&c, "DUE;VALUE=DATE:20261229"));
    assert!(has(&c, "RRULE:FREQ=MONTHLY;BYMONTHDAY=28,29;BYSETPOS=-1"));
    assert!(!text(&c).contains(SERIES));
}

#[test]
fn repeat_change_uses_the_series_date() {
    let kept = "X-TWYDO-SERIES-DUE;VALUE=DATE;X-TWYDO-FOR=20261228:20261231";
    let mut c = last_day_task();
    edit(&mut c, once(date(12, 28))).unwrap();
    let mut every_two = monthly();
    every_two.interval = 2;
    every_two.by_month_day = vec![-1];
    edit(&mut c, spec(every_two, false)).unwrap();
    assert!(has(&c, "RRULE:FREQ=MONTHLY;INTERVAL=2;BYMONTHDAY=-1"));
    assert!(has(&c, kept));

    edit(&mut c, spec(monthly(), false)).unwrap();
    assert!(has(&c, LAST_DAY));
    assert!(has(&c, "DUE;VALUE=DATE:20261228"));
    assert!(has(&c, kept));
}

#[test]
fn clearing_forgets() {
    let mut c = last_day_task();
    edit(&mut c, once(date(12, 28))).unwrap();
    edit(&mut c, Change::Repeat(None)).unwrap();
    assert!(!text(&c).contains(SERIES));

    let mut c = task(&[
        "DTSTART;VALUE=DATE:20261201",
        "DUE;VALUE=DATE:20261231",
        LAST_DAY,
    ]);
    edit(&mut c, once(date(12, 28))).unwrap();
    edit(&mut c, Change::Due(None)).unwrap();
    assert!(!text(&c).contains("DUE"));
}

const NEW_YORK: &str = "DUE;TZID=America/New_York:20261231T100000";

#[test]
fn due_once_keeps_a_zone() {
    let mut c = task(&[NEW_YORK, LAST_DAY]);
    edit(&mut c, once(date(12, 28))).unwrap();
    assert!(has(&c, "DUE;VALUE=DATE:20261228"));
    assert!(has(
        &c,
        "X-TWYDO-SERIES-DUE;TZID=America/New_York;X-TWYDO-FOR=20261228:20261231T100000"
    ));
    edit(&mut c, once(Due::Time(time(2026, 12, 29, 15, 0)))).unwrap();
    assert!(has(&c, "DUE;TZID=America/New_York:20261229T090000"));
    assert!(has(
        &c,
        "X-TWYDO-SERIES-DUE;TZID=America/New_York;X-TWYDO-FOR=20261229T090000:20261231T100000"
    ));
}

#[test]
fn due_keeps_a_zone_after_a_date() {
    let mut c = task(&[NEW_YORK, LAST_DAY]);
    edit(&mut c, once(date(12, 28))).unwrap();
    edit(
        &mut c,
        Change::Due(Some(Due::Time(time(2026, 12, 29, 15, 0)))),
    )
    .unwrap();
    assert!(has(&c, "DUE;TZID=America/New_York:20261229T090000"));
    assert!(!text(&c).contains(SERIES));
}

#[test]
fn due_once_off_the_pattern_stores_nothing() {
    let rule = "RRULE:FREQ=WEEKLY;BYDAY=FR";
    let mut c = task(&["DUE;VALUE=DATE:20270104", rule]);
    edit(&mut c, once(Due::Date(day(2027, 1, 5)))).unwrap();
    assert!(has(&c, "DUE;VALUE=DATE:20270105"));
    assert!(has(&c, rule));
    assert!(!text(&c).contains(SERIES));

    // With nothing stored the new due is the anchor, so `UNTIL` takes its form.
    let mut c = task(&[
        "DUE;VALUE=DATE:20270104",
        "RRULE:FREQ=WEEKLY;BYDAY=FR;UNTIL=20270630",
    ]);
    let n = edit(&mut c, once(Due::Time(time(2027, 1, 5, 9, 0)))).unwrap();
    assert!(has(&c, "RRULE:FREQ=WEEKLY;BYDAY=FR;UNTIL=20270630T235959"));
    assert_eq!(n, vec![Notice::UntilConverted]);
}

#[test]
fn interval_change_keeps_a_valid_series_date() {
    let mut c = last_day_task();
    edit(&mut c, once(date(12, 28))).unwrap();
    edit(&mut c, Change::RepeatInterval(2)).unwrap();
    assert!(has(
        &c,
        "X-TWYDO-SERIES-DUE;VALUE=DATE;X-TWYDO-FOR=20261228:20261231"
    ));
}

#[test]
fn stale_property_is_removed() {
    let stale = "X-TWYDO-SERIES-DUE;VALUE=DATE;X-TWYDO-FOR=20261201:20261130";
    let fresh = || task(&["DUE;VALUE=DATE:20261231", LAST_DAY, stale, stale]);
    for change in [
        Change::Due(Some(date(12, 29))),
        spec(monthly(), false),
        Change::RepeatInterval(1),
        Change::RepeatInterval(2),
    ] {
        let mut c = fresh();
        edit(&mut c, change.clone()).unwrap();
        assert!(!text(&c).contains(SERIES), "{change:?}");
    }
    let mut c = fresh();
    edit(&mut c, once(date(12, 28))).unwrap();
    assert_eq!(text(&c).matches(SERIES).count(), 1);
    assert!(has(
        &c,
        "X-TWYDO-SERIES-DUE;VALUE=DATE;X-TWYDO-FOR=20261228:20261231"
    ));

    let mut c = fresh();
    edit(&mut c, Change::Summary("New".into())).unwrap();
    assert_eq!(text(&c).lines().filter(|l| *l == stale).count(), 2);
}

/// The task as the store reads it back from `cal`.
fn loaded(cal: &Calendar) -> twydo_core::model::Task {
    let tmp = tempfile::tempdir().unwrap();
    std::fs::create_dir(tmp.path().join("work")).unwrap();
    std::fs::write(tmp.path().join("work/t.ics"), serialize(cal)).unwrap();
    let mut r = twydo_core::vdir::load_as(tmp.path(), StorageFormat::New, TZ).unwrap();
    assert!(r.errors.is_empty(), "{:?}", r.errors);
    r.tasks.remove(0)
}

#[test]
fn a_one_off_time_can_be_taken_back() {
    let start = "DTSTART;VALUE=DATE:20261201";
    let timed = || {
        let mut c = task(&[start, "DUE;VALUE=DATE:20261231", LAST_DAY]);
        let n = edit(&mut c, once(Due::Time(time(2026, 12, 28, 10, 0)))).unwrap();
        assert_eq!(n, vec![Notice::StartAtMidnight]);
        assert!(has(&c, "DTSTART:20261201T000000"));
        c
    };
    let mut c = timed();
    let n = edit(&mut c, once(date(12, 31))).unwrap();
    assert_eq!(n, vec![Notice::StartTimeDropped]);
    assert!(has(&c, start));
    assert!(has(&c, "DUE;VALUE=DATE:20261231"));
    assert!(has(&c, LAST_DAY));
    assert!(!text(&c).contains(SERIES));

    let mut c = timed();
    edit(&mut c, once(date(12, 29))).unwrap();
    assert!(has(&c, start));
    assert!(has(&c, "DUE;VALUE=DATE:20261229"));
    assert!(has(
        &c,
        "X-TWYDO-SERIES-DUE;VALUE=DATE;X-TWYDO-FOR=20261229:20261231"
    ));
}

#[test]
fn a_one_off_time_keeps_the_remembered_start_day() {
    let remembered = "X-TWYDO-START-DAY:31";
    let mut c = task(&[
        "DTSTART;VALUE=DATE:20261130",
        "DUE;VALUE=DATE:20261231",
        LAST_DAY,
        remembered,
    ]);
    edit(&mut c, once(Due::Time(time(2026, 12, 28, 10, 0)))).unwrap();
    assert!(has(&c, remembered));
    edit(&mut c, once(date(12, 31))).unwrap();
    assert!(has(&c, remembered));
}

#[test]
fn due_once_with_a_time_keeps_an_until_date() {
    let rule = "RRULE:FREQ=MONTHLY;BYMONTHDAY=-1;UNTIL=20270131";
    let mut c = task(&["DUE;VALUE=DATE:20261231", rule]);
    let n = edit(&mut c, once(Due::Time(time(2026, 12, 28, 10, 0)))).unwrap();
    assert!(n.is_empty());
    assert!(has(&c, rule));
    let t = loaded(&c);
    assert_eq!(t.blocked, None);
    assert_eq!(t.series_due, Some(IcalDateTime::Date(day(2026, 12, 31))));
}

#[test]
fn due_once_on_a_utc_series() {
    let series = IcalDateTime::Utc(time(2026, 12, 31, 10, 0).and_utc());
    let base = || task(&["DUE:20261231T100000Z", LAST_DAY]);
    for (due, written, line) in [
        (
            Due::Time(time(2026, 12, 28, 9, 0)),
            "DUE:20261228T080000Z",
            "X-TWYDO-SERIES-DUE;X-TWYDO-FOR=20261228T080000Z:20261231T100000Z",
        ),
        (
            date(12, 28),
            "DUE;VALUE=DATE:20261228",
            "X-TWYDO-SERIES-DUE;X-TWYDO-FOR=20261228:20261231T100000Z",
        ),
    ] {
        let mut c = base();
        edit(&mut c, once(due)).unwrap();
        assert!(has(&c, written), "{}", text(&c));
        assert!(has(&c, line), "{}", text(&c));
        let t = loaded(&c);
        assert_eq!(t.blocked, None);
        assert_eq!(t.series_due, Some(series.clone()));
    }
}

#[test]
fn due_once_keeps_a_zoned_start() {
    let start = "DTSTART;TZID=Europe/Warsaw:20261201T090000";
    let mut c = task(&[start, "DUE;TZID=Europe/Warsaw:20261231T170000", LAST_DAY]);
    let n = edit(&mut c, once(Due::Time(time(2026, 12, 28, 17, 0)))).unwrap();
    assert!(n.is_empty());
    assert!(has(&c, start));
    assert!(has(&c, "DUE;TZID=Europe/Warsaw:20261228T170000"));
}

#[test]
fn due_once_with_an_interval_change() {
    let interval = Change::RepeatInterval(2);
    let new = once(date(12, 28));
    for changes in [[new.clone(), interval.clone()], [interval, new]] {
        let mut c = last_day_task();
        apply_changes(&mut c, &changes, now(), TZ).unwrap();
        assert!(has(&c, "RRULE:FREQ=MONTHLY;INTERVAL=2;BYMONTHDAY=-1"));
        let t = loaded(&c);
        assert_eq!(t.blocked, None);
        assert_eq!(t.series_due, Some(IcalDateTime::Date(day(2026, 12, 31))));
    }
}

/// A task due on the second Tuesday, moved once to the Friday after it.
fn moved_second_tuesday() -> Calendar {
    let mut c = task(&["DUE;VALUE=DATE:20270112", "RRULE:FREQ=MONTHLY;BYDAY=2TU"]);
    edit(&mut c, once(Due::Date(day(2027, 1, 15)))).unwrap();
    assert!(text(&c).contains(SERIES));
    c
}

fn daily() -> RRule {
    RRule {
        freq: Freq::Daily,
        ..monthly()
    }
}

/// Both orders of one operation's changes.
fn either_order(a: &Change, b: &Change) -> [[Change; 2]; 2] {
    [[a.clone(), b.clone()], [b.clone(), a.clone()]]
}

#[test]
fn a_due_saved_with_a_new_repeat_is_not_checked_against_the_old_rule() {
    // A Wednesday: the old rule cannot take it.
    let due = Change::Due(Some(Due::Date(day(2027, 1, 20))));
    for changes in either_order(&due, &spec(daily(), false)) {
        let mut c = moved_second_tuesday();
        apply_changes(&mut c, &changes, now(), TZ).unwrap();
        assert!(has(&c, "DUE;VALUE=DATE:20270120"), "{}", text(&c));
        assert!(has(&c, "RRULE:FREQ=DAILY"), "{}", text(&c));
        assert!(!text(&c).contains(SERIES));
    }
}

#[test]
fn a_due_saved_with_the_repeat_removed_is_not_checked_against_it() {
    let due = Change::Due(Some(Due::Date(day(2027, 1, 20))));
    for changes in either_order(&due, &Change::Repeat(None)) {
        let mut c = moved_second_tuesday();
        apply_changes(&mut c, &changes, now(), TZ).unwrap();
        assert!(has(&c, "DUE;VALUE=DATE:20270120"), "{}", text(&c));
        assert!(!text(&c).contains("RRULE") && !text(&c).contains(SERIES));
    }
    for changes in either_order(&Change::Due(None), &Change::Repeat(None)) {
        let mut c = moved_second_tuesday();
        apply_changes(&mut c, &changes, now(), TZ).unwrap();
        assert!(!text(&c).contains("DUE") && !text(&c).contains("RRULE"));
        assert!(!text(&c).contains(SERIES));
    }
}

#[test]
fn a_new_rule_saved_with_a_due_it_does_not_fit_is_judged_as_on_a_task_without_one() {
    let due = Change::Due(Some(Due::Date(day(2027, 1, 20))));
    let fridays = RRule {
        freq: Freq::Weekly,
        by_day: vec![(None, chrono::Weekday::Fri)],
        ..monthly()
    };
    let mut plain = task(&["DUE;VALUE=DATE:20270112"]);
    let want = apply_changes(
        &mut plain,
        &[due.clone(), spec(fridays.clone(), false)],
        now(),
        TZ,
    );
    for changes in either_order(&due, &spec(fridays.clone(), false)) {
        let mut c = moved_second_tuesday();
        let before = text(&c);
        let got = apply_changes(&mut c, &changes, now(), TZ);
        match (&want, got) {
            (Ok(_), Ok(_)) => {
                let rule = |c: &Calendar| {
                    text(c)
                        .lines()
                        .find(|l| l.starts_with("RRULE"))
                        .unwrap()
                        .to_string()
                };
                assert_eq!(rule(&c), rule(&plain));
                assert!(!text(&c).contains(SERIES));
            }
            (Err(want), Err(got)) => {
                assert_eq!(got.to_string(), want.to_string());
                assert_eq!(text(&c), before);
            }
            (want, got) => panic!("{want:?} {got:?}"),
        }
    }
}

#[test]
fn a_new_repeat_with_no_date_left_is_refused() {
    let mut c = moved_second_tuesday();
    refused(
        &mut c,
        &[Change::Due(None), spec(daily(), false)],
        "set a due or start date first",
    );
}

#[test]
fn a_date_without_a_time_keeps_a_series_in_an_unknown_zone() {
    let kept = "X-TWYDO-SERIES-DUE;TZID=Custom/Zone;X-TWYDO-FOR=20261228:20261231T090000";
    let mut c = task(&[
        "DUE;TZID=Custom/Zone:20261231T090000",
        "RRULE:FREQ=WEEKLY;INTERVAL=2",
    ]);
    edit(&mut c, once(date(12, 28))).unwrap();
    assert!(has(&c, "DUE;VALUE=DATE:20261228"), "{}", text(&c));
    assert!(has(&c, kept), "{}", text(&c));
    assert!(loaded(&c).series_due.is_some());

    let Repeated::Advanced { live, .. } =
        close_repeating(&c, Closing::Done, now(), TZ, "copy-1").unwrap()
    else {
        panic!("the series ended");
    };
    assert!(
        has(&live, "DUE;TZID=Custom/Zone:20270114T090000"),
        "{}",
        text(&live)
    );

    edit(&mut c, once(date(12, 29))).unwrap();
    assert!(
        has(
            &c,
            "X-TWYDO-SERIES-DUE;TZID=Custom/Zone;X-TWYDO-FOR=20261229:20261231T090000"
        ),
        "{}",
        text(&c)
    );
}

fn due_at(y: i32, m: u32, d: u32, h: u32, mi: u32) -> Change {
    Change::Due(Some(Due::Time(time(y, m, d, h, mi))))
}

#[test]
fn a_typed_time_is_converted_to_the_zone_of_the_due() {
    let mut c = task(&[NEW_YORK]);
    edit(&mut c, due_at(2027, 1, 1, 16, 0)).unwrap();
    assert!(has(&c, "DUE;TZID=America/New_York:20270101T100000"));
    // The day differs between the zones.
    edit(&mut c, due_at(2027, 1, 1, 2, 0)).unwrap();
    assert!(has(&c, "DUE;TZID=America/New_York:20261231T200000"));
    // New York changes its clocks on 14 March 2027, Warsaw on 28 March.
    edit(&mut c, due_at(2027, 3, 13, 16, 0)).unwrap();
    assert!(has(&c, "DUE;TZID=America/New_York:20270313T100000"));
    edit(&mut c, due_at(2027, 3, 14, 16, 0)).unwrap();
    assert!(has(&c, "DUE;TZID=America/New_York:20270314T110000"));
    edit(&mut c, due_at(2027, 3, 28, 16, 0)).unwrap();
    assert!(has(&c, "DUE;TZID=America/New_York:20270328T100000"));
    // An unknown zone is read, and so written, as local time.
    let mut c = task(&["DUE;TZID=Nowhere/Land:20261231T100000"]);
    edit(&mut c, due_at(2027, 1, 1, 16, 0)).unwrap();
    assert!(has(&c, "DUE;TZID=Nowhere/Land:20270101T160000"));
}

#[test]
fn due_shortcuts_keep_the_shown_time_of_a_due_in_another_zone() {
    // Across both clock changes, one press at a time.
    let mut c = task(&["DUE;TZID=America/New_York:20270310T100000"]);
    for n in 1..=25 {
        let shown = loaded(&c).due;
        let due = shift_due(shown.as_ref(), TZ, day(2027, 3, 1), DueShift::Days(1));
        edit(&mut c, Change::Due(Some(due))).unwrap();
        let want = day(2027, 3, 10) + chrono::Duration::days(n);
        assert_eq!(
            input_text(&loaded(&c).due.unwrap(), TZ),
            format!("{want} 16:00")
        );
    }
    assert!(has(&c, "DUE;TZID=America/New_York:20270404T100000"));
}

#[test]
fn a_typed_time_between_zones_that_change_clocks_is_never_shifted() {
    // 02:30 on 28 March does not exist in Warsaw, where it is typed.
    refused_unchanged(&[NEW_YORK], due_at(2027, 3, 28, 2, 30));
    // 02:30 on 14 March does not exist in New York, but was not typed there.
    let mut c = task(&[NEW_YORK]);
    edit(&mut c, due_at(2027, 3, 14, 2, 30)).unwrap();
    assert!(has(&c, "DUE;TZID=America/New_York:20270313T203000"));
    // 01:30 comes twice in New York on 7 November; without an offset it means the first one.
    edit(&mut c, due_at(2027, 11, 7, 6, 30)).unwrap();
    assert!(has(&c, "DUE;TZID=America/New_York:20271107T013000"));
    refused_unchanged(&[NEW_YORK], due_at(2027, 11, 7, 7, 30));
}

#[test]
fn retyping_the_shown_due_keeps_the_stored_one() {
    // The last two are shown as 02:30 in Warsaw, which comes twice that night; they are the
    // second one.
    for (stored, typed) in [
        (NEW_YORK, due_at(2026, 12, 31, 16, 0)),
        ("DUE:20271031T013000Z", due_at(2027, 10, 31, 2, 30)),
        (
            "DUE;TZID=America/New_York:20271030T213000",
            due_at(2027, 10, 31, 2, 30),
        ),
    ] {
        let mut c = task(&[stored]);
        edit(&mut c, typed).unwrap();
        assert!(has(&c, stored), "{stored}");
    }
}

#[test]
fn a_repeat_counts_from_the_day_in_the_zone_of_the_due() {
    let mut c = task(&[
        "DUE;TZID=America/New_York:20270110T100000",
        "RRULE:FREQ=MONTHLY;BYMONTHDAY=10",
    ]);
    // 02:00 on the 16th in Warsaw is 20:00 on the 15th in New York.
    edit(&mut c, due_at(2027, 1, 16, 2, 0)).unwrap();
    assert!(has(&c, "DUE;TZID=America/New_York:20270115T200000"));
    assert!(has(&c, "RRULE:FREQ=MONTHLY;BYMONTHDAY=15"));
}

#[test]
fn a_typed_start_is_converted_to_the_zone_of_the_due() {
    let mut c = task(&[NEW_YORK]);
    edit(
        &mut c,
        Change::Start(Some(Due::Time(time(2026, 12, 30, 9, 0)))),
    )
    .unwrap();
    assert!(has(&c, "DTSTART;TZID=America/New_York:20261230T030000"));
}

#[test]
fn retyping_a_moved_due_keeps_it_and_its_series() {
    // Both are shown as 02:30 in Warsaw, the due as the second one that night.
    for series in ["20271030T013000Z", "20271031T003000Z"] {
        let property = format!("X-TWYDO-SERIES-DUE;X-TWYDO-FOR=20271031T013000Z:{series}");
        let lines = ["DUE:20271031T013000Z", "RRULE:FREQ=DAILY", &property];
        let shown = Due::Time(time(2027, 10, 31, 2, 30));
        let mut c = task(&lines);
        edit(&mut c, once(shown)).unwrap();
        for l in lines {
            assert!(has(&c, l), "{l}");
        }
        // Moving the series there keeps the instant too.
        edit(&mut c, Change::Due(Some(shown))).unwrap();
        assert!(has(&c, "DUE:20271031T013000Z"));
        assert!(!text(&c).contains(SERIES));
    }
}

#[test]
fn a_due_shown_without_its_seconds_keeps_them() {
    let stored = "DUE;TZID=America/New_York:20261231T100045";
    let mut c = task(&[stored]);
    edit(&mut c, due_at(2026, 12, 31, 16, 0)).unwrap();
    assert!(has(&c, stored));
}

#[test]
fn the_same_due_again_leaves_the_rule_alone() {
    for due in [
        "DUE;TZID=America/New_York:20270228T100000",
        "DUE:20270228T160000",
    ] {
        let mut c = task(&[due, LAST_DAY]);
        edit(&mut c, due_at(2027, 2, 28, 16, 0)).unwrap();
        assert!(has(&c, due));
        assert!(has(&c, LAST_DAY));
    }
}

#[test]
fn retyping_a_generated_time_in_a_gap_keeps_it() {
    let mut c = task(&["DUE:20270328T023000", "RRULE:FREQ=DAILY"]);
    edit(&mut c, due_at(2027, 3, 28, 2, 30)).unwrap();
    assert!(has(&c, "DUE:20270328T023000"));
}

fn start_at(y: i32, m: u32, d: u32, h: u32, mi: u32) -> Change {
    Change::Start(Some(Due::Time(time(y, m, d, h, mi))))
}

#[test]
fn retyping_the_shown_start_keeps_the_stored_one() {
    for (start, due) in [
        ("DTSTART:20271031T003000Z", "DUE:20271101T120000Z"),
        ("DTSTART:20271031T013000Z", "DUE:20271101T120000Z"),
        (
            "DTSTART;TZID=America/New_York:20271030T213000",
            "DUE;TZID=America/New_York:20271101T100000",
        ),
    ] {
        let mut c = task(&[start, due, "X-TWYDO-START-DAY:31"]);
        let shown = input_text(&loaded(&c).start.unwrap(), TZ);
        assert_eq!(shown, "2027-10-31 02:30");
        let n = edit(&mut c, start_at(2027, 10, 31, 2, 30)).unwrap();
        assert!(has(&c, start), "{start}");
        assert!(has(&c, "X-TWYDO-START-DAY:31"));
        assert_eq!(n, vec![]);
    }
}

#[test]
fn a_start_alone_keeps_its_form() {
    let mut c = task(&["DTSTART:20270110T090000Z", "RRULE:FREQ=DAILY"]);
    edit(&mut c, start_at(2027, 1, 11, 12, 0)).unwrap();
    assert!(has(&c, "DTSTART:20270111T110000Z"));
    let mut c = task(&[
        "DTSTART;TZID=America/New_York:20270110T100000",
        "RRULE:FREQ=MONTHLY;BYMONTHDAY=10",
    ]);
    edit(&mut c, start_at(2027, 1, 16, 2, 0)).unwrap();
    assert!(has(&c, "DTSTART;TZID=America/New_York:20270115T200000"));
    assert!(has(&c, "RRULE:FREQ=MONTHLY;BYMONTHDAY=15"));
}

#[test]
fn a_shortcut_onto_the_series_day_keeps_its_own_seconds() {
    let mut c = task(&[
        "DUE;TZID=America/New_York:20261230T100000",
        LAST_DAY,
        "X-TWYDO-SERIES-DUE;TZID=America/New_York;X-TWYDO-FOR=20261230T100000:20261231T100045",
    ]);
    let shown = loaded(&c).due;
    let due = shift_due(shown.as_ref(), TZ, day(2026, 12, 30), DueShift::Days(1));
    edit(&mut c, once(due)).unwrap();
    assert!(has(&c, "DUE;TZID=America/New_York:20261231T100000"));
    assert!(loaded(&c).series_due.is_some());
}

#[test]
fn moving_back_to_the_shown_series_time_restores_the_series() {
    // The series is the second 02:30 of that night in Warsaw.
    let mut c = task(&[
        "DUE:20271030T003000Z",
        "RRULE:FREQ=DAILY",
        "X-TWYDO-SERIES-DUE;X-TWYDO-FOR=20271030T003000Z:20271031T013000Z",
    ]);
    let shown = loaded(&c).due;
    let due = shift_due(shown.as_ref(), TZ, day(2027, 10, 30), DueShift::Days(1));
    edit(&mut c, once(due)).unwrap();
    assert!(has(&c, "DUE:20271031T013000Z"));
    assert!(!text(&c).contains(SERIES));
}
