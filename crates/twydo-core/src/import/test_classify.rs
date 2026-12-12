//! Legacy recurrence rule conversion.

use super::classify::rule_for;
use super::fixture_support::synthetic;
use super::legacy::{Task, tasks_from_calendar};
use crate as twydo_core;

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

#[test]
fn rule_for_never_writes_a_day_into_a_yearly_rule_with_a_month_and_no_day() {
    // The rule is not plain, so no day is written; the shape is not one the new format holds,
    // so the task stays read-only with the rule as it is.
    let bad = rule_for(&task_with("FREQ=YEARLY;BYMONTH=3", "20270315"), false);
    assert!(bad.unwrap_err().contains("BYMONTH"));
    let kept = rule_text("FREQ=YEARLY;BYMONTH=3;BYMONTHDAY=15", "20270315", false);
    assert_eq!((kept.by_month, kept.by_month_day), (vec![3], vec![15]));
}
