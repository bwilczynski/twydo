use crate::ical::{
    Component, Property,
    value::{IcalDateTime, format_date_time},
};
use crate::model::own::{CANCELLED, cancelled_at, cancelled_here};
use crate::model::repeat::{End, Freq, RRule};
use chrono::{DateTime, Utc};
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum State {
    Open,
    Completed,
    Cancelled,
}

/// The task's state, read the way the model reads it: an explicit `STATUS` wins, and
/// `COMPLETED` alone means completed only without `STATUS`.
pub(crate) fn state(todo: &Component) -> State {
    let status = todo
        .prop("STATUS")
        .map(|p| p.value.trim().to_ascii_uppercase());
    match status.as_deref() {
        Some("COMPLETED") => State::Completed,
        Some("CANCELLED") => State::Cancelled,
        Some(_) => State::Open,
        None if todo.prop("COMPLETED").is_some() => State::Completed,
        None => State::Open,
    }
}

/// Set a plain-valued property, keeping its bytes when the value is already right. A missing
/// one goes after the first existing property in `after`.
fn set_plain(todo: &mut Component, name: &str, value: &str, after: &[&str]) {
    match todo.prop_mut(name) {
        Some(p) => {
            if p.value != value {
                p.set_value(value);
            }
        }
        None => {
            let after = after.iter().copied().find(|n| todo.prop(n).is_some());
            todo.insert_prop(Property::new(name, Vec::new(), value), after);
        }
    }
}

fn set_status(todo: &mut Component, value: &str) {
    set_plain(todo, "STATUS", value, &["DESCRIPTION", "SUMMARY", "UID"]);
}

/// `STATUS:COMPLETED`, `PERCENT-COMPLETE:100` and `COMPLETED:<now UTC>` after `STATUS`.
fn mark_completed(todo: &mut Component, now: DateTime<Utc>) {
    set_status(todo, "COMPLETED");
    todo.remove_props(CANCELLED);
    set_plain(todo, "PERCENT-COMPLETE", "100", &["STATUS"]);
    let at = IcalDateTime::Utc(now);
    let (_, stamp) = format_date_time(&at);
    if let Some(p) = todo.prop_mut("COMPLETED")
        && !p.params.is_empty()
    {
        p.set_params(Vec::new());
    }
    set_plain(todo, "COMPLETED", &stamp, &["PERCENT-COMPLETE", "STATUS"]);
}

/// How a task is closed: done, or not needed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Closing {
    Done,
    Cancelled,
}

/// Close `todo` at `now`.
pub(super) fn mark_closed(todo: &mut Component, how: Closing, now: DateTime<Utc>) {
    match how {
        Closing::Done => mark_completed(todo, now),
        Closing::Cancelled => {
            set_status(todo, "CANCELLED");
            todo.remove_props("COMPLETED");
            let (_, stamp) = format_date_time(&IcalDateTime::Utc(now));
            todo.remove_props(CANCELLED);
            set_plain(todo, CANCELLED, &stamp, &["STATUS"]);
        }
    }
}

/// Before a cancelled task gets a new change stamp: keep the time it was cancelled, which for
/// one another program cancelled may be known from that stamp only ([`cancelled_at`]). Such a
/// one is no copy, so with the time recorded it must not keep a copy link ([`cancelled_here`]).
pub(super) fn keep_cancelled_at(todo: &mut Component, now: DateTime<Utc>) {
    if state(todo) != State::Cancelled {
        return;
    }
    if !cancelled_here(todo) {
        let known = match cancelled_at(todo) {
            Some((p, _)) => Property::new(CANCELLED, p.params.clone(), &p.value),
            None => {
                let (_, stamp) = format_date_time(&IcalDateTime::Utc(now));
                Property::new(CANCELLED, Vec::new(), &stamp)
            }
        };
        todo.remove_props(CANCELLED);
        todo.insert_prop(known, Some("STATUS"));
        todo.remove_props("X-TWYDO-COPY-OF");
    }
    todo.remove_props("COMPLETED");
}

/// `STATUS:NEEDS-ACTION`, `COMPLETED` and the cancelled time removed, `PERCENT-COMPLETE:0` (after `STATUS` if absent).
pub(super) fn mark_open(todo: &mut Component) {
    set_status(todo, "NEEDS-ACTION");
    todo.remove_props("COMPLETED");
    todo.remove_props(CANCELLED);
    set_plain(todo, "PERCENT-COMPLETE", "0", &["STATUS"]);
}
/// The rule as RRULE text, for messages.
pub fn rule_text(r: &RRule) -> String {
    let join = |v: Vec<String>| v.join(",");
    let mut parts = vec![format!(
        "FREQ={}",
        match r.freq {
            Freq::Daily => "DAILY",
            Freq::Weekly => "WEEKLY",
            Freq::Monthly => "MONTHLY",
            Freq::Yearly => "YEARLY",
        }
    )];
    if r.interval != 1 {
        parts.push(format!("INTERVAL={}", r.interval));
    }
    if !r.by_day.is_empty() {
        let days = r.by_day.iter().map(|(n, w)| {
            let code = w.to_string().to_ascii_uppercase();
            format!(
                "{}{}",
                n.map(|n| n.to_string()).unwrap_or_default(),
                &code[..2]
            )
        });
        parts.push(format!("BYDAY={}", join(days.collect())));
    }
    let nums = |v: &[i8]| join(v.iter().map(|n| n.to_string()).collect());
    if !r.by_month_day.is_empty() {
        parts.push(format!("BYMONTHDAY={}", nums(&r.by_month_day)));
    }
    if !r.by_month.is_empty() {
        let months = r.by_month.iter().map(|n| n.to_string()).collect();
        parts.push(format!("BYMONTH={}", join(months)));
    }
    if !r.by_set_pos.is_empty() {
        parts.push(format!("BYSETPOS={}", nums(&r.by_set_pos)));
    }
    match &r.end {
        End::Never => {}
        End::Count(n) => parts.push(format!("COUNT={n}")),
        End::Until(u) => parts.push(format!("UNTIL={}", format_date_time(u).1)),
    }
    for (k, v) in &r.unknown {
        parts.push(format!("{k}={v}"));
    }
    parts.join(";")
}
