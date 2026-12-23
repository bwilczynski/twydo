use std::path::Path;

use chrono::{Duration, NaiveDate};
use twydo_core::ical::parse;
use twydo_core::ical::value::IcalDateTime;
use twydo_core::model::own::tasks_from_calendar;
use twydo_core::model::{AlertOffset, CustomAlert, Task, Trigger};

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
    assert!(t.warnings.is_empty(), "{:?}", t.warnings);
}

#[test]
fn a_start_is_dtstart_even_with_2do_metadata() {
    let t = load(include_bytes!("data/own/read/with-2do-metadata.ics"));
    assert_eq!(t.start, Some(day(2027, 3, 1)));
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

#[test]
fn series_due_is_read_when_it_matches_the_due() {
    let t = load(
        b"BEGIN:VCALENDAR\r\nBEGIN:VTODO\r\nUID:t\r\nSUMMARY:T\r\n\
DUE;VALUE=DATE:20261228\r\n\
RRULE:FREQ=MONTHLY;BYMONTHDAY=-1\r\n\
X-TWYDO-SERIES-DUE;VALUE=DATE;X-TWYDO-FOR=20261228:20261231\r\n\
END:VTODO\r\nEND:VCALENDAR\r\n",
    );
    assert_eq!(t.series_due, Some(day(2026, 12, 31)));
    assert_eq!(t.series_anchor(), Some(&day(2026, 12, 31)));
    assert_eq!(t.due, Some(day(2026, 12, 28)));
    assert!(t.warnings.is_empty(), "{:?}", t.warnings);
}

/// A daily task with this `DUE` and series property (both as `;params:value`).
fn with_series(due: &str, series: &str) -> Task {
    load(
        format!(
            "BEGIN:VCALENDAR\r\nBEGIN:VTODO\r\nUID:t\r\nSUMMARY:T\r\nDUE{due}\r\n\
             RRULE:FREQ=DAILY\r\nX-TWYDO-SERIES-DUE{series}\r\nEND:VTODO\r\nEND:VCALENDAR\r\n"
        )
        .as_bytes(),
    )
}

fn assert_ignored(due: &str, series: &str) {
    let t = with_series(due, series);
    assert_eq!(t.series_due, None, "{due} {series}");
    assert_eq!(t.blocked, None, "{due} {series}");
}

#[test]
fn a_series_date_in_an_unknown_zone_is_ignored() {
    assert_ignored(
        ":20261228T100000",
        ";TZID=Nowhere/Town;X-TWYDO-FOR=20261228T100000:20261231T100000",
    );
    assert_ignored(
        ";TZID=Europe/Warsaw:20261228T100000",
        ";TZID=Nowhere/Town;X-TWYDO-FOR=20261228T100000:20261231T100000",
    );
    assert_ignored(
        ":20261228T100000Z",
        ";TZID=Nowhere/Town;X-TWYDO-FOR=20261228T100000Z:20261231T100000",
    );
}

#[test]
fn a_series_date_in_an_unknown_zone_counts_beside_a_date() {
    let t = with_series(
        ";VALUE=DATE:20261228",
        ";TZID=Nowhere/Town;X-TWYDO-FOR=20261228:20261231T100000",
    );
    assert!(t.series_due.is_some());
}

#[test]
fn a_series_date_in_the_dues_own_zone_counts() {
    for zone in ["Europe/Warsaw", "Nowhere/Town"] {
        let t = with_series(
            &format!(";TZID={zone}:20261228T100000"),
            &format!(";TZID={zone};X-TWYDO-FOR=20261228T100000:20261231T100000"),
        );
        assert!(t.series_due.is_some(), "{zone}");
    }
}

#[test]
fn a_series_date_with_repeated_or_conflicting_parameters_is_ignored() {
    let date = ";VALUE=DATE:20261228";
    assert_ignored(date, ";VALUE=DATE;VALUE=DATE;X-TWYDO-FOR=20261228:20261231");
    assert_ignored(date, ";VALUE=DATE,DATE-TIME;X-TWYDO-FOR=20261228:20261231");
    let timed = ":20261228T100000";
    for zones in [
        "TZID=Europe/Warsaw;TZID=Europe/Paris",
        "TZID=Europe/Warsaw,Europe/Paris",
    ] {
        assert_ignored(
            timed,
            &format!(";{zones};X-TWYDO-FOR=20261228T100000:20261231T100000"),
        );
    }
    assert_ignored(
        timed,
        ";TZID=Europe/Warsaw;X-TWYDO-FOR=20261228T100000:20261231T100000Z",
    );
}
