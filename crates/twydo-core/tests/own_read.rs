use std::path::Path;

use chrono::{Duration, NaiveDate};
use twydo_core::ical::parse;
use twydo_core::ical::value::IcalDateTime;
use twydo_core::model::own::tasks_from_calendar;
use twydo_core::model::{AlertOffset, CustomAlert, Task, TaskKind, Trigger};

fn load(src: &[u8]) -> Task {
    let cal = parse(src).unwrap();
    let mut v = tasks_from_calendar(&cal, "work", Path::new("work/t.ics"));
    assert_eq!(v.len(), 1);
    v.remove(0)
}

fn day(y: i32, m: u32, d: u32) -> IcalDateTime {
    IcalDateTime::Date(NaiveDate::from_ymd_opt(y, m, d).unwrap())
}

#[test]
fn reads_dates_parent_and_twydo_properties() {
    let t = load(include_bytes!("data/own/read/full.ics"));
    assert_eq!(t.uid, "own-1");
    assert_eq!(t.start, Some(day(2027, 3, 1)));
    assert_eq!(t.due, Some(day(2027, 3, 10)));
    assert_eq!(t.parent.as_deref(), Some("parent-1"));
    assert_eq!(t.order, Some(3));
    assert_eq!(t.copy_of.as_deref(), Some("orig-1"));
    assert_eq!(t.start_day, Some(30));
    assert!(t.from_completion);
    assert_eq!(t.rrule.as_deref(), Some("FREQ=MONTHLY"));
    assert_eq!(t.kind, TaskKind::Task);
    assert!(t.warnings.is_empty(), "{:?}", t.warnings);
}

#[test]
fn a_start_is_dtstart_even_with_2do_metadata() {
    let t = load(include_bytes!("data/own/read/with-2do-metadata.ics"));
    assert_eq!(t.start, Some(day(2027, 3, 1)));
    assert_eq!(t.kind, TaskKind::Task);
    assert!(t.warnings.is_empty(), "{:?}", t.warnings);
}

#[test]
fn alarm_durations_keep_nominal_days_apart() {
    let t = load(include_bytes!("data/own/read/alarms.ics"));
    assert_eq!(t.alarms.len(), 2);
    for (a, days) in t.alarms.iter().zip([-1, 0]) {
        assert_eq!(a.days, days);
        assert_eq!(
            a.trigger,
            Trigger::Relative {
                offset: Duration::hours(-24),
                related_end: true
            }
        );
    }
    assert_eq!(t.custom_alert, CustomAlert::Unsupported);

    let t = load(include_bytes!("data/own/read/one-alert.ics"));
    assert_eq!(
        t.custom_alert,
        CustomAlert::One(AlertOffset::new(30).unwrap())
    );
    assert_eq!(t.alarms[0].days, 0);
}

#[test]
fn unknown_properties_do_not_block() {
    let t = load(include_bytes!("data/own/read/unknown.ics"));
    assert_eq!(t.blocked, None);
    assert!(t.warnings.is_empty(), "{:?}", t.warnings);
    assert_eq!(t.custom_alert, CustomAlert::None);
}

#[test]
fn invalid_twydo_properties_warn_and_read_as_none() {
    let t = load(include_bytes!("data/own/read/invalid.ics"));
    assert_eq!(
        (t.order, t.start_day, t.from_completion),
        (None, None, false)
    );
    assert_eq!(t.warnings.len(), 3, "{:?}", t.warnings);
}

#[test]
fn alarm_durations_are_lossless() {
    let mk = |trig: &str| {
        let s = format!(
            "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//S//EN\r\nBEGIN:VTODO\r\nUID:a\r\nSUMMARY:s\r\nDUE:20270310T090000Z\r\nBEGIN:VALARM\r\nACTION:DISPLAY\r\nTRIGGER;RELATED=END:{trig}\r\nEND:VALARM\r\nEND:VTODO\r\nEND:VCALENDAR\r\n"
        );
        load(s.as_bytes())
    };
    for (trig, days) in [("-P1DT2H", -1), ("-PT26H", 0), ("-P1W2D", -9), ("P1D", 1)] {
        let a = &mk(trig).alarms[0];
        assert_eq!(a.days, days, "{trig}");
    }
    let Trigger::Relative { offset, .. } = mk("-P1DT2H").alarms[0].trigger else {
        panic!()
    };
    assert_eq!(offset, Duration::hours(-26));
}
