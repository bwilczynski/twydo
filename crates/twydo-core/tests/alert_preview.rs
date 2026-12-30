//! The card's Alert line: the local day and time the scheduler will use. The clock and the zone
//! are fixed; synthetic data.

use std::path::Path;

use chrono::{DateTime, TimeZone, Utc};
use chrono_tz::Tz;
use twydo_core::edit::Op;
use twydo_core::edit::own::apply_changes;
use twydo_core::form::{Field, Form};
use twydo_core::ical::{self, Calendar};
use twydo_core::model::Task;
use twydo_core::model::own::tasks_from_calendar;
use twydo_core::remind::{self, Cause};

const WARSAW: Tz = Tz::Europe__Warsaw;
const NO_DUE_TIME: &str = "no due time: from 00:00";

fn at(y: i32, mo: u32, d: u32, h: u32, mi: u32) -> DateTime<Utc> {
    WARSAW
        .with_ymd_and_hms(y, mo, d, h, mi, 0)
        .unwrap()
        .with_timezone(&Utc)
}

fn now() -> DateTime<Utc> {
    at(2026, 12, 20, 12, 0)
}

fn calendar(body: &str) -> Calendar {
    let text = format!(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VTODO\r\nUID:t\r\nSUMMARY:Synthetic\r\n{}END:VTODO\r\nEND:VCALENDAR\r\n",
        body.replace('\n', "\r\n")
    );
    ical::parse(text.as_bytes()).unwrap()
}

fn task_of(cal: &Calendar) -> Task {
    tasks_from_calendar(cal, "work", Path::new("")).remove(0)
}

fn form(body: &str) -> Form {
    Form::open(&task_of(&calendar(body)), false, WARSAW)
}

fn alarm(trigger: &str) -> String {
    format!("BEGIN:VALARM\nACTION:DISPLAY\nTRIGGER;RELATED=END:{trigger}\nEND:VALARM\n")
}

fn line_at(f: &Form, now: DateTime<Utc>) -> String {
    f.preview(Field::Alert, now, &[], false).unwrap()
}

fn line(f: &Form) -> String {
    line_at(f, now())
}

/// The card's time is the time the scheduler fires at once the card is saved.
fn saved_alert_instant(body: &str, f: &Form) -> DateTime<Utc> {
    let mut cal = calendar(body);
    let Op::Save { changes, .. } = f.save(now().date_naive(), &[]).unwrap() else {
        panic!("not a save");
    };
    apply_changes(&mut cal, &changes, now(), WARSAW).unwrap();
    let timed = remind::timed(&task_of(&cal), WARSAW);
    timed
        .into_iter()
        .find(|t| t.causes.iter().any(|c| matches!(c, Cause::Alert { .. })))
        .unwrap()
        .at
}

#[test]
fn a_date_only_due_counts_from_midnight() {
    let body = "DUE;VALUE=DATE:20261229\n";
    let mut f = form(body);
    f.alert = "15m".into();
    assert_eq!(line(&f), format!("→ Mon 28 Dec 23:45 · {NO_DUE_TIME}"));
    assert_eq!(saved_alert_instant(body, &f), at(2026, 12, 28, 23, 45));
}

#[test]
fn a_timed_due_counts_from_its_time() {
    let mut f = form("DUE:20261229T090000\n");
    f.alert = "15m".into();
    assert_eq!(line(&f), "→ Tue 29 Dec 08:45");
}

#[test]
fn a_time_in_the_past_is_flagged() {
    let mut f = form("DUE:20261229T090000\n");
    f.alert = "15m".into();
    assert_eq!(
        line_at(&f, at(2026, 12, 29, 8, 45)),
        "→ Tue 29 Dec 08:45 · past"
    );
    assert_eq!(line_at(&f, at(2026, 12, 29, 8, 44)), "→ Tue 29 Dec 08:45");
    f.due = "2026-12-29".into();
    assert_eq!(
        line_at(&f, at(2026, 12, 29, 7, 0)),
        format!("→ Mon 28 Dec 23:45 · past · {NO_DUE_TIME}")
    );
}

#[test]
fn another_year_is_named() {
    let mut f = form("DUE;VALUE=DATE:20270101\n");
    f.alert = "1d".into();
    assert_eq!(line(&f), format!("→ Thu 31 Dec 00:00 · {NO_DUE_TIME}"));
    f.due = "2027-01-02".into();
    assert_eq!(line(&f), format!("→ Fri 1 Jan 2027 00:00 · {NO_DUE_TIME}"));
}

/// A typed day is written as 24 elapsed hours, so it moves an hour across the clock change.
#[test]
fn a_typed_day_across_a_clock_change_is_24_hours() {
    let body = "DUE;VALUE=DATE:20270329\n";
    for typed in ["1d", "24h"] {
        let mut f = form(body);
        f.alert = typed.into();
        assert_eq!(line(&f), format!("→ Sat 27 Mar 2027 23:00 · {NO_DUE_TIME}"));
        assert_eq!(saved_alert_instant(body, &f), at(2027, 3, 27, 23, 0));
    }
}

/// A stored `-P1D` is a calendar day for the scheduler, `-PT24H` is not.
#[test]
fn a_stored_day_offset_keeps_its_wall_time() {
    let due = "DUE:20270328T090000\n";
    let day = form(&format!("{due}{}", alarm("-P1D")));
    assert_eq!(line(&day), "→ Sat 27 Mar 2027 09:00");
    let hours = form(&format!("{due}{}", alarm("-PT24H")));
    assert_eq!(line(&hours), "→ Sat 27 Mar 2027 08:00");
}

/// Typed the same as stored: nothing is written, so the stored trigger still counts.
#[test]
fn the_same_offset_typed_again_keeps_the_stored_trigger() {
    let body = format!("DUE:20270328T090000\n{}", alarm("-P1D"));
    let mut f = form(&body);
    f.alert = "24h".into();
    assert_eq!(line(&f), "→ Sat 27 Mar 2027 09:00");
}

#[test]
fn the_line_follows_due() {
    let body = format!("DUE;VALUE=DATE:20261229\n{}", alarm("-PT15M"));
    let mut f = form(&body);
    f.due = "2026-12-30 9:00".into();
    assert_eq!(line(&f), "→ Wed 30 Dec 08:45");
    assert_eq!(saved_alert_instant(&body, &f), at(2026, 12, 30, 8, 45));
    f.due = "no such day".into();
    assert_eq!(line(&f), "→ fix Due to see the time");
    f.due = "2027-03-28 02:30".into();
    assert!(line(&f).contains("does not exist"), "{}", line(&f));
    f.due = String::new();
    assert_eq!(
        line(&f),
        "→ this task has an alert before the due date: remove the alert first"
    );
}

#[test]
fn a_new_alert_without_a_due_says_what_save_would() {
    for body in ["", "DTSTART;VALUE=DATE:20261229\n"] {
        let mut f = form(body);
        f.alert = "15m".into();
        assert_eq!(line(&f), "→ an alert needs a due date");
    }
    let mut f = form("DUE;VALUE=DATE:20261229\n");
    f.alert = "15m".into();
    f.due = String::new();
    assert_eq!(line(&f), "→ an alert needs a due date");
}

/// Another program may store an alert before the due on a task with only a start: the
/// scheduler counts it from the start.
#[test]
fn a_stored_alert_without_a_due_counts_from_the_start() {
    let body = format!("DTSTART:20261229T090000\n{}", alarm("-PT15M"));
    let mut f = form(&body);
    assert_eq!(line(&f), "→ Tue 29 Dec 08:45 · from the start");
    f.start = "2026-12-30".into();
    assert_eq!(
        line(&f),
        "→ Tue 29 Dec 23:45 · start has no time: from 00:00"
    );
    f.start = String::new();
    assert_eq!(line(&f), "→ needs a due or start date");
}

#[test]
fn an_alert_at_the_due_time_shows_that_time() {
    let f = form(&format!("DUE:20261229T090000\n{}", alarm("PT0S")));
    assert_eq!(line(&f), "→ Tue 29 Dec 09:00");
}

/// A due stored in another zone is shown, like its alert, in the configured one.
#[test]
fn a_due_in_another_zone_shows_in_the_configured_one() {
    let body = "DUE;TZID=America/New_York:20261229T090000\n";
    let mut f = form(body);
    f.alert = "15m".into();
    assert_eq!(line(&f), "→ Tue 29 Dec 14:45");
}

/// What the editor refuses when the card is saved.
fn save_refusal(body: &str, f: &Form) -> String {
    let mut cal = calendar(body);
    let Op::Save { changes, .. } = f.save(now().date_naive(), &[]).unwrap() else {
        panic!("not a save");
    };
    let refused = apply_changes(&mut cal, &changes, now(), WARSAW).unwrap_err();
    refused.to_string()
}

/// No time beside dates the save would refuse.
#[test]
fn a_due_and_start_that_cannot_be_saved_together_say_why() {
    let body = format!(
        "DTSTART:20261229T080000\nDUE:20261229T090000\n{}",
        alarm("-PT15M")
    );
    for (due, start) in [
        ("2026-12-29 07:00", "2026-12-29 08:00"),
        ("2026-12-29 09:00", "2026-12-29 10:00"),
        // The editor moves the due first, so the stored start is checked against it.
        ("2026-12-29 07:00", "2026-12-29 06:00"),
    ] {
        let mut f = form(&body);
        (f.due, f.start) = (due.into(), start.into());
        assert_eq!(line(&f), format!("→ {}", save_refusal(&body, &f)), "{due}");
    }
    // Clearing the start in the same save does not help: the due is still checked against it.
    let mut f = form(&body);
    (f.due, f.start) = ("2026-12-29 07:00".into(), String::new());
    assert_eq!(line(&f), format!("→ {}", save_refusal(&body, &f)));
}

#[test]
fn a_repeating_task_without_its_last_date_says_what_save_would() {
    let rule = "RRULE:FREQ=DAILY\n";
    for date in ["DUE:20261229T090000\n", "DTSTART:20261229T090000\n"] {
        let body = format!("{date}{rule}{}", alarm("-PT15M"));
        for alert in ["15m", ""] {
            let mut f = form(&body);
            (f.due, f.start, f.alert) = (String::new(), String::new(), alert.into());
            // An alert being removed has no time to explain.
            let want = match alert {
                "" => "none (removes the alert)".into(),
                _ => save_refusal(&body, &f),
            };
            assert_eq!(line(&f), format!("→ {want}"), "{date}{alert}");
        }
    }
    // With the repeat removed in the same save, the alert is what stands in the way.
    let body = format!("DUE:20261229T090000\n{rule}{}", alarm("-PT15M"));
    let mut f = form(&body);
    (f.due, f.repeat) = (String::new(), String::new());
    assert_eq!(line(&f), format!("→ {}", save_refusal(&body, &f)));
}

/// "Only this one" on a repeating task clears the start before it moves the due.
#[test]
fn a_one_off_due_before_a_cleared_start_has_a_time() {
    let body = format!(
        "DTSTART:20261229T080000\nDUE:20261229T090000\nRRULE:FREQ=DAILY\n{}",
        alarm("-PT15M")
    );
    let mut f = form(&body);
    (f.due, f.start) = ("2026-12-29 07:00".into(), String::new());
    assert_eq!(line(&f), "→ Tue 29 Dec 06:45");
}

/// Adding a first due, or moving one of a plain "after done" repeat, has no one-off save: the
/// due is checked against the stored start even when that is being cleared.
#[test]
fn a_cleared_start_still_counts_without_a_one_off_save() {
    for dates in [
        "DTSTART:20261229T080000\nRRULE:FREQ=DAILY\n",
        "DTSTART:20261229T080000\nDUE:20261229T090000\nRRULE:FREQ=DAILY\nX-TWYDO-REPEAT-FROM:COMPLETION\n",
    ] {
        let body = format!("{dates}{}", alarm("-PT15M"));
        let mut f = form(&body);
        (f.due, f.start) = ("2026-12-29 07:00".into(), String::new());
        assert_eq!(
            line(&f),
            format!("→ {}", save_refusal(&body, &f)),
            "{dates}"
        );
    }
}

/// `1d` is the stored `daily` in other words: the save writes no repeat change.
#[test]
fn a_rule_typed_in_other_words_is_no_change() {
    let body = format!(
        "DTSTART:20261229T080000\nDUE:20261229T090000\nRRULE:FREQ=DAILY\n{}",
        alarm("-PT15M")
    );
    let mut f = form(&body);
    f.repeat = "1d".into();
    (f.due, f.start) = ("2026-12-29 07:00".into(), String::new());
    assert_eq!(line(&f), "→ Tue 29 Dec 06:45");
    let body = format!("DUE:20261229T090000\nRRULE:FREQ=DAILY\n{}", alarm("-PT15M"));
    let mut f = form(&body);
    (f.due, f.repeat) = (String::new(), "1d".into());
    assert_eq!(line(&f), format!("→ {}", save_refusal(&body, &f)));
}

/// The due's refusal comes before anything about the start.
#[test]
fn removing_the_due_is_refused_before_the_start_is_read() {
    let body = format!("DUE:20261229T090000\n{}", alarm("-PT15M"));
    let mut f = form(&body);
    (f.due, f.start) = (String::new(), "2027-03-28 02:30".into());
    assert_eq!(line(&f), format!("→ {}", save_refusal(&body, &f)));
}

/// Off the rule's days only the one-off save is offered, and it keeps the start's time.
#[test]
fn a_date_only_due_that_only_a_one_off_save_could_take_says_why() {
    let body = format!(
        "DTSTART:20261208T080000\nDUE:20261208T090000\nRRULE:FREQ=MONTHLY;BYDAY=2TU\n{}",
        alarm("-PT15M")
    );
    let mut f = form(&body);
    f.due = "2026-12-11".into();
    // The one-off change as `due_save` writes it.
    let due = twydo_core::edit::Due::Date(chrono::NaiveDate::from_ymd_opt(2026, 12, 11).unwrap());
    let change = [twydo_core::edit::Change::DueOnce(due)];
    let refused = apply_changes(&mut calendar(&body), &change, now(), WARSAW).unwrap_err();
    assert_eq!(line(&f), format!("→ {refused}"));
    // Before the start the series save is offered, and refused for the order of the dates.
    f.due = "2026-12-07".into();
    assert_eq!(line(&f), "→ the start must be before the due date");
    // On the rule's day the series save takes it, start and all.
    f.due = "2027-01-12".into();
    assert!(
        line(&f).starts_with("→ Mon 11 Jan 2027 23:45"),
        "{}",
        line(&f)
    );
    // Without the start there is no time to lose.
    (f.due, f.start) = ("2026-12-11".into(), String::new());
    assert!(line(&f).starts_with("→ Thu 10 Dec 23:45"), "{}", line(&f));
}
