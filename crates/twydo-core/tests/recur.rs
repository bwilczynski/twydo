#![allow(unused_imports)]
use twydo_core::recur::parse_strict as parse_rrule;

use chrono::{NaiveDate, NaiveDateTime};
use twydo_core::ical::value::IcalDateTime;
use twydo_core::ical::value::IcalDateTime::Date as D;
use twydo_core::model::repeat::{Freq, RRule};
use twydo_core::recur::{
    Basis, Dates, DayEdit, RecurError, Step, advance, correct_start, count_exhausted, instant,
    next_after, occurrence, parse_strict, selects, shape, shift, shift_member, step_between,
    until_passed, with_day,
};

fn d(y: i32, m: u32, day: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(y, m, day).unwrap()
}

fn r(text: &str) -> RRule {
    parse_rrule(text).unwrap()
}

#[allow(dead_code)]
fn local(y: i32, m: u32, day: u32, h: u32, min: u32, s: u32) -> NaiveDateTime {
    d(y, m, day).and_hms_opt(h, min, s).unwrap()
}

fn fl(y: i32, m: u32, day: u32, h: u32, min: u32) -> IcalDateTime {
    IcalDateTime::Floating(local(y, m, day, h, min, 0))
}

fn warsaw(y: i32, m: u32, day: u32, h: u32, min: u32, s: u32) -> IcalDateTime {
    IcalDateTime::Zoned {
        local: local(y, m, day, h, min, s),
        tzid: "Europe/Warsaw".into(),
    }
}

#[allow(dead_code)]
fn utc(y: i32, m: u32, day: u32, h: u32, min: u32) -> IcalDateTime {
    IcalDateTime::Utc(local(y, m, day, h, min, 0).and_utc())
}

#[allow(dead_code)]
fn tz() -> chrono_tz::Tz {
    chrono_tz::Europe::Warsaw
}

#[test]
fn clamped_month_days_return_to_their_day() {
    let day31 = r("FREQ=MONTHLY;BYMONTHDAY=-1");
    assert_eq!(
        next_after(&day31, d(2027, 1, 31), d(2027, 1, 31)).unwrap(),
        d(2027, 2, 28)
    );
    assert_eq!(
        next_after(&day31, d(2027, 2, 28), d(2027, 2, 28)).unwrap(),
        d(2027, 3, 31)
    );
    let day30 = r("FREQ=MONTHLY;BYMONTHDAY=28,29,30;BYSETPOS=-1");
    assert_eq!(
        next_after(&day30, d(2027, 1, 30), d(2027, 1, 30)).unwrap(),
        d(2027, 2, 28)
    );
    assert_eq!(
        next_after(&day30, d(2028, 1, 30), d(2028, 1, 30)).unwrap(),
        d(2028, 2, 29)
    );
    assert_eq!(
        next_after(&day30, d(2028, 2, 29), d(2028, 2, 29)).unwrap(),
        d(2028, 3, 30)
    );
    let day29 = r("FREQ=MONTHLY;BYMONTHDAY=28,29;BYSETPOS=-1");
    assert_eq!(
        next_after(&day29, d(2027, 1, 29), d(2027, 1, 29)).unwrap(),
        d(2027, 2, 28)
    );
    let leap = r("FREQ=YEARLY;BYMONTH=2;BYMONTHDAY=-1");
    assert_eq!(
        next_after(&leap, d(2028, 2, 29), d(2028, 2, 29)).unwrap(),
        d(2029, 2, 28)
    );
    assert_eq!(
        next_after(&leap, d(2031, 2, 28), d(2031, 2, 28)).unwrap(),
        d(2032, 2, 29)
    );
}

#[test]
fn plain_day_30_skips_february() {
    let plain = r("FREQ=MONTHLY;BYMONTHDAY=30");
    assert_eq!(
        next_after(&plain, d(2027, 1, 30), d(2027, 1, 30)).unwrap(),
        d(2027, 3, 30)
    );
}

#[test]
fn weekday_selectors() {
    let last_workday = r("FREQ=MONTHLY;BYDAY=MO,TU,WE,TH,FR;BYSETPOS=-1");
    assert_eq!(
        next_after(&last_workday, d(2027, 1, 29), d(2027, 1, 29)).unwrap(),
        d(2027, 2, 26)
    );
    let second_weekend_day = r("FREQ=MONTHLY;BYDAY=SA,SU;BYSETPOS=2");
    assert_eq!(
        next_after(&second_weekend_day, d(2027, 1, 3), d(2027, 1, 3)).unwrap(),
        d(2027, 2, 7)
    );
    let fifth_tue = r("FREQ=MONTHLY;BYDAY=5TU");
    assert_eq!(
        next_after(&fifth_tue, d(2027, 3, 30), d(2027, 3, 30)).unwrap(),
        d(2027, 6, 29)
    );
    let mon_thu = r("FREQ=WEEKLY;BYDAY=MO,TH;WKST=MO");
    assert_eq!(
        next_after(&mon_thu, d(2027, 1, 6), d(2027, 1, 6)).unwrap(),
        d(2027, 1, 7)
    );
}

#[test]
fn intervals_step_from_the_anchor_period() {
    let every3 = r("FREQ=DAILY;INTERVAL=3");
    assert_eq!(
        next_after(&every3, d(2027, 2, 27), d(2027, 2, 27)).unwrap(),
        d(2027, 3, 2)
    );
    assert_eq!(
        next_after(&every3, d(2027, 1, 1), d(2100, 1, 1)).unwrap(),
        d(2100, 1, 2)
    );
    let two_months_last = r("FREQ=MONTHLY;INTERVAL=2;BYMONTHDAY=-1");
    assert_eq!(
        next_after(&two_months_last, d(2026, 11, 30), d(2026, 11, 30)).unwrap(),
        d(2027, 1, 31)
    );
    assert_eq!(
        next_after(&two_months_last, d(2027, 1, 31), d(2027, 1, 31)).unwrap(),
        d(2027, 3, 31)
    );
    assert_eq!(
        next_after(&r("FREQ=YEARLY;INTERVAL=51"), d(2027, 1, 1), d(2027, 1, 1)).unwrap(),
        d(2078, 1, 1)
    );
}

#[test]
fn a_due_off_the_rule_moves_to_the_next_selected_date() {
    let tenth = r("FREQ=MONTHLY;BYMONTHDAY=10");
    assert_eq!(
        next_after(&tenth, d(2027, 1, 4), d(2027, 1, 4)).unwrap(),
        d(2027, 1, 10)
    );
    assert!(!selects(&tenth, d(2027, 1, 4)).unwrap());
    assert!(selects(&tenth, d(2027, 1, 10)).unwrap());
}

#[test]
fn a_fifth_weekday_only_in_non_leap_februaries_never_happens() {
    // Every 4 years from February 2027: always a 28-day February, never a fifth Tuesday.
    let rule = r("FREQ=MONTHLY;INTERVAL=48;BYDAY=5TU");
    assert_eq!(
        next_after(&rule, d(2027, 2, 1), d(2027, 2, 1)),
        Err(RecurError::NeverHappens)
    );
}

#[test]
fn shapes_outside_the_supported_list_are_unsupported() {
    for bad in [
        "FREQ=MONTHLY;BYHOUR=9",
        "FREQ=WEEKLY;WKST=SU",
        "FREQ=MONTHLY;BYSETPOS=1",
        "FREQ=WEEKLY;BYDAY=2TU",
        "FREQ=DAILY;INTERVAL=1001",
        "FREQ=YEARLY;BYMONTHDAY=1",
        "FREQ=YEARLY;BYMONTH=2",
        "FREQ=MONTHLY;BYMONTHDAY=-1;BYDAY=4MO",
        "FREQ=YEARLY;BYMONTH=2;BYMONTHDAY=29",
        "FREQ=YEARLY;BYMONTH=4;BYMONTHDAY=31",
        "FREQ=MONTHLY;BYDAY=MO;BYSETPOS=6",
    ] {
        // A rule rejected by the parser is not executed either.
        if let Ok(rule) = parse_rrule(bad) {
            assert!(
                matches!(shape(&rule), Err(RecurError::Unsupported(_))),
                "{bad}"
            );
        }
    }
    assert!(shape(&r("FREQ=WEEKLY;BYDAY=MO;WKST=MO")).is_ok());
    assert!(shape(&r("FREQ=YEARLY;BYMONTH=8;BYMONTHDAY=30")).is_ok());
}

#[test]
fn until_matches_its_anchor_form_and_is_inclusive() {
    let utc_end = r("FREQ=WEEKLY;UNTIL=20270115T120000Z");
    assert!(!until_passed(&utc_end, &warsaw(2027, 1, 15, 13, 0, 0)).unwrap()); // = 12:00:00Z
    assert!(until_passed(&utc_end, &warsaw(2027, 1, 15, 13, 0, 1)).unwrap()); // one second later
    let date_end = r("FREQ=MONTHLY;BYMONTHDAY=-1;UNTIL=20270331");
    assert!(!until_passed(&date_end, &D(d(2027, 3, 31))).unwrap());
    assert!(until_passed(&date_end, &D(d(2027, 4, 30))).unwrap());
    let floating_end = r("FREQ=DAILY;UNTIL=20270110T090000");
    assert!(!until_passed(&floating_end, &fl(2027, 1, 10, 9, 0)).unwrap());
    assert!(until_passed(&floating_end, &fl(2027, 1, 11, 9, 0)).unwrap());
    assert!(until_passed(&date_end, &fl(2027, 3, 31, 9, 0)).is_err());
    assert!(until_passed(&utc_end, &D(d(2027, 1, 15))).is_err());
    assert!(!until_passed(&r("FREQ=DAILY"), &D(d(2027, 1, 15))).unwrap());
}

#[test]
fn count_is_checked_before_the_next_date() {
    assert!(count_exhausted(&r(
        "FREQ=MONTHLY;INTERVAL=48;BYDAY=5TU;COUNT=1"
    )));
    assert!(!count_exhausted(&r("FREQ=DAILY;COUNT=2")));
    assert!(!count_exhausted(&r("FREQ=DAILY")));
}

#[test]
fn dst_gap_and_fold_follow_the_policy() {
    // 2027-03-28 (Sunday): 02:00 -> 03:00 in Warsaw. 02:30 uses the offset before the gap.
    assert_eq!(
        instant(&warsaw(2027, 3, 28, 2, 30, 0)).unwrap(),
        "2027-03-28T01:30:00Z"
            .parse::<chrono::DateTime<chrono::Utc>>()
            .unwrap()
    );
    // 2027-10-31 (Sunday): 03:00 -> 02:00. 02:30 is the first of the two.
    assert_eq!(
        instant(&warsaw(2027, 10, 31, 2, 30, 0)).unwrap(),
        "2027-10-31T00:30:00Z"
            .parse::<chrono::DateTime<chrono::Utc>>()
            .unwrap()
    );
    let spring_end = r("FREQ=WEEKLY;UNTIL=20270328T013000Z");
    assert!(!until_passed(&spring_end, &warsaw(2027, 3, 28, 2, 30, 0)).unwrap());
    assert!(
        until_passed(
            &r("FREQ=WEEKLY;UNTIL=20270328T012959Z"),
            &warsaw(2027, 3, 28, 2, 30, 0)
        )
        .unwrap()
    );
    let fall_end = r("FREQ=WEEKLY;UNTIL=20271031T003000Z");
    assert!(!until_passed(&fall_end, &warsaw(2027, 10, 31, 2, 30, 0)).unwrap());
    assert!(
        until_passed(
            &r("FREQ=WEEKLY;UNTIL=20271031T002959Z"),
            &warsaw(2027, 10, 31, 2, 30, 0)
        )
        .unwrap()
    );
}

#[test]
fn unknown_timezone_is_unsupported() {
    let bad = IcalDateTime::Zoned {
        local: local(2027, 1, 1, 9, 0, 0),
        tzid: "Nowhere/Land".into(),
    };
    assert!(matches!(instant(&bad), Err(RecurError::Unsupported(_))));
    assert!(matches!(
        instant(&fl(2027, 1, 1, 9, 0)),
        Err(RecurError::Unsupported(_))
    ));
}

#[test]
fn daily_step_past_the_date_range_is_out_of_range() {
    assert_eq!(
        next_after(
            &r("FREQ=DAILY;INTERVAL=1000"),
            NaiveDate::MAX,
            NaiveDate::MAX
        ),
        Err(RecurError::OutOfRange)
    );
}

fn dd(due: NaiveDate, start: NaiveDate) -> Dates {
    Dates {
        due: Some(D(due)),
        start: Some(D(start)),
        start_day: None,
        after: None,
    }
}

fn due_only(due: IcalDateTime) -> Dates {
    Dates {
        due: Some(due),
        start: None,
        start_day: None,
        after: None,
    }
}

fn pair(x: &Dates) -> (IcalDateTime, IcalDateTime) {
    (x.start.clone().unwrap(), x.due.clone().unwrap())
}

#[test]
fn start_follows_the_calendar_step() {
    let last_day = r("FREQ=MONTHLY;BYMONTHDAY=-1");
    let mut x = dd(d(2027, 1, 31), d(2027, 1, 1));
    let mut seen = vec![];
    for _ in 0..3 {
        x = advance(&x, &last_day, Basis::Due).unwrap();
        seen.push(pair(&x));
    }
    assert_eq!(
        seen,
        vec![
            (D(d(2027, 2, 1)), D(d(2027, 2, 28))),
            (D(d(2027, 3, 1)), D(d(2027, 3, 31))),
            (D(d(2027, 4, 1)), D(d(2027, 4, 30)))
        ]
    );
}

#[test]
fn a_late_start_clamps_before_the_due_and_comes_back() {
    let last_day = r("FREQ=MONTHLY;BYMONTHDAY=-1");
    let feb = advance(&dd(d(2027, 1, 31), d(2027, 1, 30)), &last_day, Basis::Due).unwrap();
    assert_eq!(
        (pair(&feb), feb.start_day),
        ((D(d(2027, 2, 27)), D(d(2027, 2, 28))), Some(30))
    );
    let mar = advance(&feb, &last_day, Basis::Due).unwrap();
    assert_eq!(
        (pair(&mar), mar.start_day),
        ((D(d(2027, 3, 30)), D(d(2027, 3, 31))), None)
    );
}

#[test]
fn start_and_due_are_compared_with_their_times() {
    let fri = r("FREQ=WEEKLY;BYDAY=FR");
    let same_day = Dates {
        due: Some(fl(2027, 1, 8, 17, 0)),
        start: Some(fl(2027, 1, 8, 9, 0)),
        start_day: None,
        after: None,
    };
    assert_eq!(
        pair(&advance(&same_day, &fri, Basis::Due).unwrap()),
        (fl(2027, 1, 15, 9, 0), fl(2027, 1, 15, 17, 0))
    );
    let last_day = r("FREQ=MONTHLY;BYMONTHDAY=-1");
    let early = Dates {
        due: Some(fl(2027, 1, 31, 9, 0)),
        start: Some(fl(2027, 1, 30, 8, 0)),
        start_day: None,
        after: None,
    };
    let feb = advance(&early, &last_day, Basis::Due).unwrap();
    assert_eq!(
        (pair(&feb), feb.start_day),
        ((fl(2027, 2, 28, 8, 0), fl(2027, 2, 28, 9, 0)), Some(30))
    );
    let late = Dates {
        due: Some(fl(2027, 1, 31, 9, 0)),
        start: Some(fl(2027, 1, 30, 17, 0)),
        start_day: None,
        after: None,
    };
    assert_eq!(
        pair(&advance(&late, &last_day, Basis::Due).unwrap()),
        (fl(2027, 2, 27, 17, 0), fl(2027, 2, 28, 9, 0))
    );
}

#[test]
fn weekly_start_keeps_its_day_gap_and_no_start_day() {
    let fri = r("FREQ=WEEKLY;BYDAY=FR");
    let x = advance(&dd(d(2027, 1, 8), d(2027, 1, 6)), &fri, Basis::Due).unwrap();
    assert_eq!(
        (pair(&x), x.start_day),
        ((D(d(2027, 1, 13)), D(d(2027, 1, 15))), None)
    );
}

#[test]
fn days_are_read_in_the_values_own_frame() {
    // Sunday 31 Jan 23:30Z is already Monday in Warsaw; the UTC date decides.
    let mon = r("FREQ=WEEKLY;BYDAY=MO");
    assert_eq!(
        advance(&due_only(utc(2027, 1, 31, 23, 30)), &mon, Basis::Due)
            .unwrap()
            .due,
        Some(utc(2027, 2, 1, 23, 30))
    );
    // A generated time inside the spring gap keeps its wall time (resolved by `instant`).
    let sun = r("FREQ=WEEKLY;BYDAY=SU");
    assert_eq!(
        advance(&due_only(warsaw(2027, 3, 21, 2, 30, 0)), &sun, Basis::Due)
            .unwrap()
            .due,
        Some(warsaw(2027, 3, 28, 2, 30, 0))
    );
}

#[test]
fn after_done_counts_periods_from_completion() {
    let monthly = r("FREQ=MONTHLY");
    let x = advance(
        &dd(d(2027, 1, 31), d(2027, 1, 1)),
        &monthly,
        Basis::Completion(d(2027, 1, 31)),
    )
    .unwrap();
    assert_eq!(pair(&x), (D(d(2027, 2, 1)), D(d(2027, 2, 28))));
    assert_eq!(
        advance(
            &due_only(D(d(2027, 2, 20))),
            &monthly,
            Basis::Completion(d(2027, 1, 5))
        )
        .unwrap()
        .due,
        Some(D(d(2027, 2, 5)))
    );
    let yearly = r("FREQ=YEARLY");
    let y = advance(
        &dd(d(2027, 3, 10), d(2027, 3, 1)),
        &yearly,
        Basis::Completion(d(2027, 5, 10)),
    )
    .unwrap();
    assert_eq!(pair(&y), (D(d(2028, 3, 1)), D(d(2028, 5, 10))));
    let two_months_2nd_tue = r("FREQ=MONTHLY;INTERVAL=2;BYDAY=2TU");
    assert_eq!(
        advance(
            &due_only(D(d(2027, 1, 12))),
            &two_months_2nd_tue,
            Basis::Completion(d(2027, 1, 20))
        )
        .unwrap()
        .due,
        Some(D(d(2027, 3, 9)))
    );
    let fortnight_mon_thu = r("FREQ=WEEKLY;INTERVAL=2;BYDAY=MO,TH");
    assert_eq!(
        advance(
            &due_only(D(d(2027, 1, 7))),
            &fortnight_mon_thu,
            Basis::Completion(d(2027, 1, 6))
        )
        .unwrap()
        .due,
        Some(D(d(2027, 1, 18)))
    );
    let fifth_tue = r("FREQ=MONTHLY;BYDAY=5TU");
    assert_eq!(
        advance(
            &due_only(D(d(2027, 3, 30))),
            &fifth_tue,
            Basis::Completion(d(2027, 3, 30))
        )
        .unwrap()
        .due,
        Some(D(d(2027, 6, 29)))
    );
    let last_day = r("FREQ=MONTHLY;BYMONTHDAY=-1");
    assert_eq!(
        advance(
            &due_only(D(d(2027, 1, 31))),
            &last_day,
            Basis::Completion(d(2027, 1, 20))
        )
        .unwrap()
        .due,
        Some(D(d(2027, 2, 28)))
    );
}

#[test]
fn start_only_tasks_repeat_their_start() {
    let tenth = r("FREQ=MONTHLY;BYMONTHDAY=10");
    let x = advance(
        &Dates {
            due: None,
            start: Some(D(d(2027, 1, 10))),
            start_day: None,
            after: None,
        },
        &tenth,
        Basis::Due,
    )
    .unwrap();
    assert_eq!((x.start, x.due), (Some(D(d(2027, 2, 10))), None));
}

fn text(rule: &RRule) -> String {
    twydo_core::edit::complete::rule_text(rule)
}
use DayEdit::{Chosen, DueEdited};

#[test]
fn days_are_written_with_their_encodings() {
    let monthly = r("FREQ=MONTHLY;INTERVAL=2;COUNT=5");
    assert_eq!(
        text(&with_day(&monthly, d(2027, 1, 15), false, Chosen).unwrap()),
        "FREQ=MONTHLY;INTERVAL=2;BYMONTHDAY=15;COUNT=5"
    );
    assert_eq!(
        text(&with_day(&monthly, d(2027, 1, 30), false, Chosen).unwrap()),
        "FREQ=MONTHLY;INTERVAL=2;BYMONTHDAY=28,29,30;BYSETPOS=-1;COUNT=5"
    );
    assert_eq!(
        text(&with_day(&monthly, d(2027, 1, 31), false, Chosen).unwrap()),
        "FREQ=MONTHLY;INTERVAL=2;BYMONTHDAY=-1;COUNT=5"
    );
    assert_eq!(
        text(&with_day(&r("FREQ=YEARLY"), d(2028, 2, 29), false, Chosen).unwrap()),
        "FREQ=YEARLY;BYMONTHDAY=-1;BYMONTH=2"
    );
    assert_eq!(
        text(&with_day(&r("FREQ=YEARLY"), d(2027, 8, 30), false, Chosen).unwrap()),
        "FREQ=YEARLY;BYMONTHDAY=30;BYMONTH=8"
    );
}

#[test]
fn editing_the_due_rewrites_twydo_encodings() {
    let clamp30 = r("FREQ=MONTHLY;INTERVAL=2;BYMONTHDAY=28,29,30;BYSETPOS=-1;COUNT=5");
    assert_eq!(
        text(&with_day(&clamp30, d(2027, 1, 15), false, DueEdited).unwrap()),
        "FREQ=MONTHLY;INTERVAL=2;BYMONTHDAY=15;COUNT=5"
    );
    let last_day = r("FREQ=MONTHLY;BYMONTHDAY=-1");
    assert_eq!(
        text(&with_day(&last_day, d(2027, 1, 15), false, DueEdited).unwrap()),
        "FREQ=MONTHLY;BYMONTHDAY=15"
    );
    let yearly = r("FREQ=YEARLY;BYMONTH=3;BYMONTHDAY=1");
    assert_eq!(
        text(&with_day(&yearly, d(2027, 6, 15), false, DueEdited).unwrap()),
        "FREQ=YEARLY;BYMONTHDAY=15;BYMONTH=6"
    );
    assert_eq!(
        text(&with_day(&r("FREQ=MONTHLY"), d(2027, 1, 22), true, DueEdited).unwrap()),
        "FREQ=MONTHLY"
    );
}

#[test]
fn chosen_selectors_and_after_done_days_are_kept_or_refused() {
    let last_day = r("FREQ=MONTHLY;BYMONTHDAY=-1");
    assert_eq!(
        with_day(&last_day, d(2027, 1, 31), true, Chosen).unwrap(),
        last_day
    );
    assert!(with_day(&last_day, d(2027, 1, 15), true, Chosen).is_err());
    assert!(with_day(&last_day, d(2027, 1, 15), true, DueEdited).is_err());
    assert!(with_day(&last_day, d(2027, 1, 15), false, Chosen).is_err());
    let second_tue = r("FREQ=MONTHLY;BYDAY=2TU");
    assert_eq!(
        with_day(&second_tue, d(2027, 1, 12), false, DueEdited).unwrap(),
        second_tue
    );
    assert!(with_day(&second_tue, d(2027, 1, 13), false, DueEdited).is_err());
    assert!(with_day(&r("FREQ=WEEKLY;BYDAY=MO,TH"), d(2027, 1, 12), true, Chosen).is_err()); // a Tuesday
    let skip30 = r("FREQ=MONTHLY;BYMONTHDAY=30");
    assert_eq!(
        with_day(&skip30, d(2027, 3, 30), false, DueEdited).unwrap(),
        skip30
    );
    assert!(with_day(&skip30, d(2027, 3, 15), false, DueEdited).is_err());
}

#[test]
fn a_written_rule_survives_serialize_parse_advance() {
    let written = with_day(&r("FREQ=YEARLY"), d(2027, 8, 30), false, Chosen).unwrap();
    let reparsed = parse_rrule(&text(&written)).unwrap();
    assert_eq!(
        advance(&due_only(D(d(2027, 8, 30))), &reparsed, Basis::Due)
            .unwrap()
            .due,
        Some(D(d(2028, 8, 30)))
    );
    let after_done = with_day(&r("FREQ=MONTHLY"), d(2027, 1, 15), true, Chosen).unwrap();
    let reparsed = parse_rrule(&text(&after_done)).unwrap();
    assert_eq!(
        advance(
            &due_only(D(d(2027, 1, 15))),
            &reparsed,
            Basis::Completion(d(2027, 1, 22))
        )
        .unwrap()
        .due,
        Some(D(d(2027, 2, 22)))
    );
}

#[test]
fn completion_before_the_due_month_moves_the_start_back() {
    let x = advance(
        &dd(d(2027, 3, 15), d(2027, 3, 1)),
        &r("FREQ=MONTHLY"),
        Basis::Completion(d(2027, 1, 10)),
    )
    .unwrap();
    assert_eq!(pair(&x), (D(d(2027, 2, 1)), D(d(2027, 2, 10))));
}

#[test]
fn a_29_february_start_day_returns_in_leap_years() {
    let rule = r("FREQ=YEARLY;BYMONTH=3;BYMONTHDAY=10");
    let mut x = dd(d(2028, 3, 10), d(2028, 2, 29));
    for (year, start, day) in [
        (2029, d(2029, 2, 28), Some(29)),
        (2030, d(2030, 2, 28), Some(29)),
        (2031, d(2031, 2, 28), Some(29)),
        (2032, d(2032, 2, 29), None),
    ] {
        x = advance(&x, &rule, Basis::Due).unwrap();
        assert_eq!(pair(&x), (D(start), D(d(year, 3, 10))), "{year}");
        assert_eq!(x.start_day, day, "{year}");
    }
}

#[test]
fn after_done_fortnightly_crosses_the_year() {
    let x = advance(
        &due_only(D(d(2027, 12, 27))),
        &r("FREQ=WEEKLY;INTERVAL=2;BYDAY=MO,TH"),
        Basis::Completion(d(2027, 12, 29)),
    )
    .unwrap();
    assert_eq!(x.due, Some(D(d(2028, 1, 10))));
}

fn new_york(y: i32, m: u32, day: u32, h: u32, min: u32) -> IcalDateTime {
    IcalDateTime::Zoned {
        local: local(y, m, day, h, min, 0),
        tzid: "America/New_York".into(),
    }
}

#[test]
fn mixed_frame_start_stays_before_the_due() {
    // Due Jan 31 00:30 Warsaw, start Jan 29 23:45Z. Next due Feb 28 00:30 Warsaw = Feb 27 23:30Z.
    // The step puts the start on Feb 28 23:45Z; the day-before fallback gives Feb 27 23:45Z, still
    // after the due, so one more day back: Feb 26 23:45Z. The start day (29) is remembered
    // because the start's day (26) differs from it.
    let x = Dates {
        due: Some(warsaw(2027, 1, 31, 0, 30, 0)),
        start: Some(utc(2027, 1, 29, 23, 45)),
        start_day: None,
        after: None,
    };
    let y = advance(&x, &r("FREQ=MONTHLY;BYMONTHDAY=-1"), Basis::Due).unwrap();
    assert_eq!(
        (y.start.clone(), y.due.clone(), y.start_day),
        (
            Some(utc(2027, 2, 26, 23, 45)),
            Some(warsaw(2027, 2, 28, 0, 30, 0)),
            Some(29)
        )
    );
}

#[test]
fn two_zones_start_stays_before_the_due() {
    // Start Jan 29 23:00 New York (Jan 30 04:00Z), due Jan 31 00:30 Warsaw (Jan 30 23:30Z).
    // Next due Feb 28 00:30 Warsaw = Feb 27 23:30Z. Stepped start Feb 28 23:00 NY = Mar 1 04:00Z;
    // day-before fallback Feb 27 23:00 NY = Feb 28 04:00Z, still after the due; one more day back:
    // Feb 26 23:00 NY = Feb 27 04:00Z, before 23:30Z.
    let x = Dates {
        due: Some(warsaw(2027, 1, 31, 0, 30, 0)),
        start: Some(new_york(2027, 1, 29, 23, 0)),
        start_day: None,
        after: None,
    };
    let y = advance(&x, &r("FREQ=MONTHLY;BYMONTHDAY=-1"), Basis::Due).unwrap();
    let (start, due) = pair(&y);
    assert!(instant(&start).unwrap() < instant(&due).unwrap());
    assert_eq!(
        (start, due, y.start_day),
        (
            new_york(2027, 2, 26, 23, 0),
            warsaw(2027, 2, 28, 0, 30, 0),
            Some(29)
        )
    );
}

#[test]
fn decrement_count_steps_and_saturates() {
    use twydo_core::recur::decrement_count;
    assert_eq!(
        text(&decrement_count(&r("FREQ=DAILY;COUNT=3"))),
        "FREQ=DAILY;COUNT=2"
    );
    assert_eq!(
        text(&decrement_count(&r("FREQ=DAILY;COUNT=1"))),
        "FREQ=DAILY;COUNT=0"
    );
    assert_eq!(
        text(&decrement_count(&decrement_count(&r("FREQ=DAILY;COUNT=1")))),
        "FREQ=DAILY;COUNT=0"
    );
    assert_eq!(text(&decrement_count(&r("FREQ=DAILY"))), "FREQ=DAILY");
}

#[test]
fn due_edited_keeps_or_refuses_a_weekly_day_and_rewrites_a_yearly_one() {
    let weekly = r("FREQ=WEEKLY;BYDAY=MO,TH");
    let kept = with_day(&weekly, d(2027, 1, 11), false, DueEdited).unwrap();
    assert_eq!(text(&kept), text(&weekly));
    assert!(with_day(&weekly, d(2027, 1, 12), false, DueEdited).is_err());
    let yearly = r("FREQ=YEARLY;BYMONTH=3;BYMONTHDAY=1");
    assert_eq!(
        text(&with_day(&yearly, d(2028, 2, 29), false, DueEdited).unwrap()),
        "FREQ=YEARLY;BYMONTHDAY=-1;BYMONTH=2"
    );
}

#[test]
fn strict_parsing_refuses_what_the_lenient_parser_accepts() {
    assert!(parse_strict("FREQ=MONTHLY;BYMONTHDAY=-1").is_ok());
    let lenient = [
        "FREQ=MONTHLY;FREQ=WEEKLY",
        "FREQ=MONTHLY;BYMONTHDAY=1;bymonthday=2",
        "FREQ=DAILY;COUNT=0",
        "FREQ=DAILY;COUNT=2;UNTIL=20270101",
        "FREQ=WEEKLY;WKST=SU",
    ];
    for text in lenient {
        assert!(
            matches!(parse_strict(text), Err(RecurError::Unsupported(_))),
            "{text}"
        );
    }
    for text in ["FREQ=DAILY;INTERVAL=", "INTERVAL=2"] {
        assert!(
            matches!(parse_strict(text), Err(RecurError::Unsupported(_))),
            "{text}"
        );
    }
}

#[test]
fn strict_parsing_refuses_empty_parts() {
    for text in ["FREQ=DAILY;;COUNT=2", "FREQ=DAILY;", ";FREQ=DAILY"] {
        assert!(
            matches!(parse_strict(text), Err(RecurError::Unsupported(_))),
            "{text}"
        );
    }
}

fn date(y: i32, m: u32, day: u32) -> IcalDateTime {
    D(d(y, m, day))
}

#[test]
fn shift_lands_on_the_day_clamped_to_the_month_end() {
    assert_eq!(
        shift(&date(2027, 1, 30), Step::Months(1), None).unwrap(),
        date(2027, 2, 28)
    );
    assert_eq!(
        shift(&date(2027, 2, 28), Step::Months(1), Some(30)).unwrap(),
        date(2027, 3, 30)
    );
    assert_eq!(
        shift(&date(2027, 2, 28), Step::Years(1), Some(29)).unwrap(),
        date(2028, 2, 29)
    );
    assert_eq!(
        shift(&fl(2027, 1, 9, 9, 30), Step::Days(-3), None).unwrap(),
        fl(2027, 1, 6, 9, 30)
    );
}

#[test]
fn step_between_counts_in_the_frame_of_each_value() {
    let (a, b) = (date(2027, 1, 31), date(2028, 3, 1));
    assert_eq!(step_between(&a, &b, Freq::Monthly), Step::Months(14));
    assert_eq!(step_between(&a, &b, Freq::Yearly), Step::Years(1));
    assert_eq!(step_between(&a, &b, Freq::Weekly), Step::Days(395));
    assert_eq!(step_between(&b, &a, Freq::Monthly), Step::Months(-14));
}

#[test]
fn member_shifts_its_start_on_its_remembered_day_and_corrects_against_its_own_due() {
    let moved = shift_member(
        &Dates {
            due: Some(date(2027, 2, 28)),
            start: Some(date(2027, 2, 27)),
            start_day: Some(30),
            after: None,
        },
        Step::Months(1),
    )
    .unwrap();
    assert_eq!(moved.due, Some(date(2027, 3, 28)));
    assert_eq!(moved.start, Some(date(2027, 3, 27)));
    assert_eq!(moved.start_day, Some(30));
    let plain = shift_member(
        &Dates {
            due: Some(date(2027, 1, 12)),
            start: Some(date(2027, 1, 9)),
            start_day: None,
            after: None,
        },
        Step::Months(1),
    )
    .unwrap();
    assert_eq!(plain.due, Some(date(2027, 2, 12)));
    assert_eq!(plain.start, Some(date(2027, 2, 9)));
    assert_eq!(plain.start_day, None);
}

#[test]
fn correct_start_moves_a_start_at_or_after_the_due_to_the_day_before() {
    let (start, day) = correct_start(&date(2027, 3, 30), &date(2027, 3, 28), Some(30)).unwrap();
    assert_eq!((start, day), (date(2027, 3, 27), Some(30)));
    // A 09:00 start before a 17:00 due on the same day is fine.
    let (start, day) = correct_start(&fl(2027, 3, 1, 9, 0), &fl(2027, 3, 1, 17, 0), None).unwrap();
    assert_eq!((start, day), (fl(2027, 3, 1, 9, 0), None));
    let (start, _) = correct_start(&fl(2027, 3, 1, 17, 0), &fl(2027, 3, 1, 9, 0), None).unwrap();
    assert_eq!(start, fl(2027, 2, 28, 17, 0));
}

/// A repeating date whose due was changed for this occurrence only: `due` holds the series
/// value and `after` the civil date of the changed due.
fn moved(series: IcalDateTime, changed: NaiveDate) -> Dates {
    Dates {
        after: Some(changed),
        ..due_only(series)
    }
}

const LAST_DAY: &str = "FREQ=MONTHLY;BYMONTHDAY=-1";

fn next_due(dates: &Dates, rule: &str, basis: Basis) -> Option<IcalDateTime> {
    occurrence(dates, &r(rule), basis)
        .unwrap()
        .map(|next| next.due.unwrap())
}

#[test]
fn moved_due_advances_from_the_series() {
    let cases = [
        (LAST_DAY, d(2026, 12, 31), d(2026, 12, 28), d(2027, 1, 31)),
        (LAST_DAY, d(2026, 12, 31), d(2027, 1, 2), d(2027, 1, 31)),
        (LAST_DAY, d(2026, 12, 31), d(2027, 2, 5), d(2027, 2, 28)),
        (
            "FREQ=WEEKLY;BYDAY=FR",
            d(2027, 1, 1),
            d(2026, 12, 31),
            d(2027, 1, 8),
        ),
        (
            "FREQ=WEEKLY;INTERVAL=2",
            d(2027, 1, 1),
            d(2027, 1, 4),
            d(2027, 1, 15),
        ),
        (
            "FREQ=DAILY",
            d(2026, 12, 23),
            d(2026, 12, 24),
            d(2026, 12, 25),
        ),
        (
            "FREQ=YEARLY;BYMONTH=12;BYMONTHDAY=31",
            d(2026, 12, 31),
            d(2027, 1, 2),
            d(2027, 12, 31),
        ),
    ];
    for (rule, series, changed, next) in cases {
        let x = advance(&moved(D(series), changed), &r(rule), Basis::Due).unwrap();
        assert_eq!(
            (x.due, x.after),
            (Some(D(next)), None),
            "{rule} {series} moved to {changed}"
        );
    }
}

#[test]
fn start_steps_from_the_series_due() {
    let x = Dates {
        after: Some(d(2027, 1, 2)),
        ..dd(d(2026, 12, 31), d(2026, 12, 1))
    };
    let y = advance(&x, &r(LAST_DAY), Basis::Due).unwrap();
    assert_eq!(pair(&y), (date(2027, 1, 1), date(2027, 1, 31)));
}

#[test]
fn next_due_has_the_series_time_and_form() {
    // The changed due is at 15:00; only its civil date reaches the engine.
    let cases = [
        (fl(2026, 12, 31, 9, 0), fl(2027, 1, 31, 9, 0)),
        (utc(2026, 12, 31, 9, 0), utc(2027, 1, 31, 9, 0)),
        (warsaw(2026, 12, 31, 9, 0, 0), warsaw(2027, 1, 31, 9, 0, 0)),
        (date(2026, 12, 31), date(2027, 1, 31)),
    ];
    for (series, next) in cases {
        let x = moved(series, d(2027, 1, 2));
        assert_eq!(next_due(&x, LAST_DAY, Basis::Due), Some(next));
    }
}

#[test]
fn after_done_ignores_the_moved_due() {
    let x = moved(date(2026, 12, 31), d(2027, 3, 15));
    assert_eq!(
        next_due(&x, LAST_DAY, Basis::Completion(d(2027, 1, 5))),
        Some(date(2027, 2, 28))
    );
}

#[test]
fn until_and_count_use_the_series() {
    let cases = [
        ("20270131", date(2026, 12, 31), date(2027, 1, 31)),
        (
            "20270131T090000",
            fl(2026, 12, 31, 9, 0),
            fl(2027, 1, 31, 9, 0),
        ),
        (
            "20270131T090000Z",
            utc(2026, 12, 31, 9, 0),
            utc(2027, 1, 31, 9, 0),
        ),
        (
            "20270131T080000Z",
            warsaw(2026, 12, 31, 9, 0, 0),
            warsaw(2027, 1, 31, 9, 0, 0),
        ),
    ];
    for (until, series, next) in cases {
        let rule = format!("{LAST_DAY};UNTIL={until}");
        let early = moved(series.clone(), d(2027, 1, 2));
        assert_eq!(next_due(&early, &rule, Basis::Due), Some(next), "{until}");
        let late = moved(series, d(2027, 2, 5));
        assert_eq!(next_due(&late, &rule, Basis::Due), None, "{until}");
    }
    let x = moved(date(2026, 12, 31), d(2027, 1, 2));
    assert_eq!(
        next_due(&x, "FREQ=MONTHLY;BYMONTHDAY=-1;COUNT=1", Basis::Due),
        None
    );
}

#[test]
fn clamped_days_come_back() {
    let cases = [
        ("FREQ=MONTHLY;BYMONTHDAY=28,29;BYSETPOS=-1", d(2027, 3, 29)),
        (
            "FREQ=MONTHLY;BYMONTHDAY=28,29,30;BYSETPOS=-1",
            d(2027, 3, 30),
        ),
        (LAST_DAY, d(2027, 3, 31)),
        ("FREQ=YEARLY;BYMONTH=2;BYMONTHDAY=-1", d(2028, 2, 29)),
    ];
    for (rule, next) in cases {
        let x = moved(date(2027, 2, 28), d(2027, 2, 25));
        assert_eq!(next_due(&x, rule, Basis::Due), Some(D(next)), "{rule}");
    }
}

#[test]
fn a_passed_over_month_moves_the_start_two() {
    let x = Dates {
        after: Some(d(2027, 2, 5)),
        ..dd(d(2026, 12, 31), d(2026, 12, 1))
    };
    let y = advance(&x, &r(LAST_DAY), Basis::Due).unwrap();
    assert_eq!(pair(&y), (date(2027, 2, 1), date(2027, 2, 28)));
}
