//! Differential check of the hand-rolled repeat engine against the `rrule` crate. Everything is
//! compared as UTC civil dates; nothing uses the machine's local zone. Twydo's DST policy and its
//! off-rule policy are deliberate deviations covered by `tests/recur.rs`, not by this file.
use twydo_core::recur::parse_strict as parse_rrule;

use chrono::{Datelike, NaiveDate};
use rrule::RRuleSet;
use twydo_core::ical::value::IcalDateTime;
use twydo_core::model::repeat::RRule;
use twydo_core::recur::{count_exhausted, next_after, until_passed};

fn d(y: i32, m: u32, day: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(y, m, day).unwrap()
}

/// The crate's first `limit` occurrences of `rule` from `start`, as civil dates.
fn crate_dates(rule: &str, start: NaiveDate, limit: u16) -> Vec<NaiveDate> {
    let text = format!(
        "DTSTART:{:04}{:02}{:02}T000000Z\nRRULE:{rule}",
        start.year(),
        start.month(),
        start.day()
    );
    let set: RRuleSet = text.parse().expect("the crate parses the rule");
    set.all(limit)
        .dates
        .iter()
        .map(|t| t.date_naive())
        .collect()
}

#[test]
fn consecutive_occurrences_agree() {
    let cases: &[(&str, NaiveDate)] = &[
        ("FREQ=DAILY;INTERVAL=3", d(2027, 1, 1)),
        ("FREQ=WEEKLY;BYDAY=MO,TH", d(2027, 1, 4)),
        ("FREQ=WEEKLY;INTERVAL=2;BYDAY=MO,TH", d(2027, 1, 4)),
        ("FREQ=MONTHLY;BYMONTHDAY=15", d(2027, 1, 15)),
        ("FREQ=MONTHLY;BYMONTHDAY=30", d(2027, 1, 30)),
        ("FREQ=MONTHLY;BYMONTHDAY=-1", d(2027, 1, 31)),
        (
            "FREQ=MONTHLY;BYMONTHDAY=28,29,30;BYSETPOS=-1",
            d(2027, 1, 30),
        ),
        ("FREQ=MONTHLY;BYMONTHDAY=28,29;BYSETPOS=-1", d(2027, 1, 29)),
        ("FREQ=MONTHLY;INTERVAL=2;BYMONTHDAY=-1", d(2027, 1, 31)),
        ("FREQ=MONTHLY;BYDAY=5TU", d(2027, 3, 30)),
        ("FREQ=MONTHLY;INTERVAL=2;BYDAY=2TU", d(2027, 1, 12)),
        ("FREQ=MONTHLY;BYDAY=-1FR", d(2027, 1, 29)),
        (
            "FREQ=MONTHLY;BYDAY=MO,TU,WE,TH,FR;BYSETPOS=-1",
            d(2027, 1, 29),
        ),
        ("FREQ=MONTHLY;BYDAY=SA,SU;BYSETPOS=2", d(2027, 1, 3)),
        ("FREQ=YEARLY;BYMONTH=2;BYMONTHDAY=-1", d(2028, 2, 29)),
        ("FREQ=YEARLY;BYMONTH=8;BYMONTHDAY=30", d(2027, 8, 30)),
        ("FREQ=YEARLY;INTERVAL=51", d(2027, 1, 1)),
    ];
    for (text, start) in cases {
        let rule = parse_rrule(text).unwrap();
        let limit = if text.contains("INTERVAL=51") { 2 } else { 40 };
        let dates = crate_dates(text, *start, limit);
        assert!(dates.len() >= 2, "{text}: the crate gave {dates:?}");
        for pair in dates.windows(2) {
            assert_eq!(
                next_after(&rule, *start, pair[0]).unwrap(),
                pair[1],
                "{text} from {start}, after {}",
                pair[0]
            );
        }
    }
}

#[test]
fn count_and_until_agree() {
    // COUNT: repeated next_after on a rule whose COUNT is decremented after each step.
    let text = "FREQ=MONTHLY;BYMONTHDAY=-1;COUNT=4";
    let start = d(2027, 1, 31);
    let mut rule = parse_rrule(text).unwrap();
    let mut ours = vec![start];
    let mut at = start;
    while !count_exhausted(&rule) {
        at = next_after(&rule, start, at).unwrap();
        ours.push(at);
        rule = twydo_core::recur::decrement_count(&rule);
    }
    let expected = vec![
        d(2027, 1, 31),
        d(2027, 2, 28),
        d(2027, 3, 31),
        d(2027, 4, 30),
    ];
    assert_eq!(ours, expected);
    assert_eq!(crate_dates(text, start, 40), expected);

    // UNTIL: ours stops when until_passed; the crate gets a UTC UNTIL.
    let rule: RRule = parse_rrule("FREQ=WEEKLY;BYDAY=FR;UNTIL=20270226").unwrap();
    let start = d(2027, 1, 1);
    let mut ours = vec![start];
    let mut at = start;
    loop {
        let next = next_after(&rule, start, at).unwrap();
        if until_passed(&rule, &IcalDateTime::Date(next)).unwrap() {
            break;
        }
        ours.push(next);
        at = next;
    }
    let theirs = crate_dates("FREQ=WEEKLY;BYDAY=FR;UNTIL=20270226T000000Z", start, 40);
    assert_eq!(ours.len(), 9);
    assert_eq!(ours.last(), Some(&d(2027, 2, 26)));
    assert_eq!(ours, theirs);
}
