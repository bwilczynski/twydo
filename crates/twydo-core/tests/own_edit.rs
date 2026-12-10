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
