//! Reminder trigger instants and eligibility. Pure: no clock, file or process access.

use std::collections::{BTreeMap, HashSet};

use chrono::{
    DateTime, Duration, NaiveDate, NaiveDateTime, NaiveTime, SecondsFormat, TimeZone, Utc,
};
use chrono_tz::Tz;

use crate::config::{Config, StorageFormat};
use crate::format::{describe_alarm_in, relative_date};
use crate::ical::value::{IcalDateTime, Resolved};
use crate::model::{Status, Task, Trigger};
use crate::views::Snapshot;

/// What fired at an instant.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Cause {
    Due,
    Alert { index: usize },
}

/// One instant of one task with everything that fires then (never empty), in the order
/// Due first, then alerts by index.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Timed {
    pub at: DateTime<Utc>,
    pub causes: Vec<Cause>,
}

/// Open, list neither hidden nor archived, not a child of a checklist.
pub fn eligible(snap: &Snapshot, idx: usize) -> bool {
    let prefs = snap.prefs(idx);
    snap.tasks[idx].status == Status::Open && !prefs.hidden && !prefs.archived && !snap.is_item(idx)
}

/// The instant of a local wall-clock time in `tz`: the earlier of an ambiguous time, one hour
/// later when the time does not exist (a DST gap).
fn local_instant(local: NaiveDateTime, tz: Tz) -> DateTime<Utc> {
    tz.from_local_datetime(&local)
        .earliest()
        .or_else(|| {
            local
                .checked_add_signed(Duration::hours(1))
                .and_then(|later| tz.from_local_datetime(&later).earliest())
        })
        // Unreachable in practice: no zone's gap exceeds an hour, so one hour later always
        // exists. UTC is only a total fallback to avoid a panic.
        .map_or_else(|| local.and_utc(), |t| t.with_timezone(&Utc))
}

fn local_midnight(date: NaiveDate, tz: Tz) -> DateTime<Utc> {
    local_instant(date.and_hms_opt(0, 0, 0).expect("midnight exists"), tz)
}

pub(crate) fn instant(value: &IcalDateTime, tz: Tz) -> DateTime<Utc> {
    match value.resolve(tz).0 {
        Resolved::Instant(t) => t.with_timezone(&Utc),
        Resolved::Date(d) => local_midnight(d, tz),
    }
}

/// The instant of `anchor` moved by `days` nominal days (RFC 5545 section 3.3.6): calendar days
/// in the anchor's own frame, a `Zoned` value in its `TZID`, a `Floating` or `Date` value in
/// `tz`, a `Utc` value by 24 h per day. Gaps and folds resolve as [`local_instant`] does.
fn shifted_instant(anchor: &IcalDateTime, days: i64, tz: Tz) -> DateTime<Utc> {
    if days == 0 {
        return instant(anchor, tz);
    }
    let shift = |n: NaiveDateTime| Duration::try_days(days).and_then(|d| n.checked_add_signed(d));
    let moved = match anchor {
        IcalDateTime::Utc(t) => Duration::try_days(days)
            .and_then(|d| t.checked_add_signed(d))
            .map(|t| t.with_timezone(&Utc)),
        IcalDateTime::Floating(n) => shift(*n).map(|n| local_instant(n, tz)),
        IcalDateTime::Zoned { local, tzid } => {
            let zone = tzid.parse::<Tz>().unwrap_or(tz);
            shift(*local).map(|n| local_instant(n, zone))
        }
        IcalDateTime::Date(d) => {
            shift(d.and_hms_opt(0, 0, 0).expect("midnight exists")).map(|n| local_instant(n, tz))
        }
    };
    moved.unwrap_or_else(|| instant(anchor, tz))
}

/// The task's timed triggers, coalesced by instant, ascending (legacy rules).
pub fn timed(task: &Task, tz: Tz) -> Vec<Timed> {
    timed_in(task, tz, StorageFormat::Legacy)
}

/// [`timed`] by the rules of `format`. The new format counts a relative alert from the anchor
/// [`Task::alert_anchor_in`] names and moves it by the trigger's nominal days before adding the
/// elapsed remainder.
pub fn timed_in(task: &Task, tz: Tz, format: StorageFormat) -> Vec<Timed> {
    let mut found: Vec<(DateTime<Utc>, Cause)> = Vec::new();
    if let Some(
        due @ (IcalDateTime::Floating(_) | IcalDateTime::Utc(_) | IcalDateTime::Zoned { .. }),
    ) = &task.due
    {
        found.push((instant(due, tz), Cause::Due));
    }
    for alarm in &task.alarms {
        let at = match &alarm.trigger {
            Trigger::Absolute(at) => Some(*at),
            Trigger::Relative {
                offset,
                related_end,
            } => match format {
                StorageFormat::Legacy => task
                    .alert_anchor(*related_end)
                    .and_then(|a| instant(a, tz).checked_add_signed(*offset)),
                StorageFormat::New => {
                    task.alert_anchor_in(*related_end, format)
                        .and_then(|(a, _)| {
                            let elapsed = Duration::try_days(alarm.days)
                                .and_then(|d| offset.checked_sub(&d))
                                .unwrap_or(*offset);
                            shifted_instant(a, alarm.days, tz).checked_add_signed(elapsed)
                        })
                }
            },
        };
        if let Some(at) = at {
            found.push((at, Cause::Alert { index: alarm.index }));
        }
    }
    // Stable sort keeps Due before alerts, and alerts in index order, within an instant.
    found.sort_by_key(|(at, _)| *at);
    let mut out: Vec<Timed> = Vec::new();
    for (at, cause) in found {
        match out.last_mut() {
            Some(last) if last.at == at => last.causes.push(cause),
            _ => out.push(Timed {
                at,
                causes: vec![cause],
            }),
        }
    }
    out
}

/// What the planner needs from the configuration.
#[derive(Debug, Clone)]
pub struct Settings {
    pub tz: Tz,
    pub morning: NaiveTime,
    pub catch_up: Duration,
}

impl Settings {
    pub fn from_config(cfg: &Config) -> Settings {
        Settings {
            tz: cfg.tz(),
            morning: cfg.morning_time,
            catch_up: Duration::hours(i64::from(cfg.notifications.catch_up_hours)),
        }
    }
}

/// Key -> when it was sent.
pub type Sent = BTreeMap<String, DateTime<Utc>>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Delivery {
    pub key: String,
    pub uid: Option<String>,
    pub title: String,
    pub body: String,
    /// Today's open count at delivery; the planner leaves it unset, the daemon fills it.
    pub today_open: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    pub due: Vec<Delivery>,
    /// Keys to record as handled without delivering anything (an empty digest).
    pub skip: Vec<String>,
    pub next_wake: DateTime<Utc>,
}

const DIGEST_LINES: usize = 5;

fn title_of(task: &Task) -> String {
    if task.summary.trim().is_empty() {
        "(untitled)".to_string()
    } else {
        task.summary.clone()
    }
}

fn timed_body(snap: &Snapshot, task: &Task, entry: &Timed, now: DateTime<Utc>, tz: Tz) -> String {
    let mut parts = Vec::new();
    let due_at = task.due.as_ref().map(|d| instant(d, tz));
    if due_at.is_some() && !entry.causes.contains(&Cause::Due) && due_at != Some(entry.at) {
        let first = entry.causes.iter().find_map(|c| match c {
            Cause::Alert { index } => task.alarms.iter().find(|a| a.index == *index),
            Cause::Due => None,
        });
        if let Some(alarm) = first {
            parts.push(describe_alarm_in(alarm, task, tz, snap.storage_format()));
        }
    }
    if let Some(due) = &task.due {
        parts.push(format!(
            "Due {}",
            relative_date(due, now.with_timezone(&tz))
        ));
    }
    let list = snap
        .collections
        .iter()
        .find(|c| c.id == task.collection)
        .and_then(|c| c.display_name.clone())
        .unwrap_or_else(|| task.collection.clone());
    parts.push(list);
    parts.join(" · ")
}

/// A task of another version of a conflict that can fire: open, its list neither hidden nor
/// archived, and not completed by a queued edit of the same UID. The same eligibility as
/// [`eligible`] for a snapshot task.
fn other_eligible(snap: &Snapshot, other: &Task) -> bool {
    let prefs = snap.config.list_prefs(&other.collection);
    if other.status != Status::Open || prefs.hidden || prefs.archived {
        return false;
    }
    if snap.is_completing(&other.uid) {
        return false;
    }
    match snap.find(&other.uid) {
        Some(idx) => !(snap.is_pending(idx) && snap.tasks[idx].status != Status::Open),
        None => true,
    }
}

/// The UIDs the digest for `today` selects, in its order (due today, then overdue, each by due
/// instant and title), without the [`DIGEST_LINES`] cut.
pub fn digest_members(snap: &Snapshot, today: NaiveDate, tz: Tz) -> Vec<String> {
    let morning = local_instant(today.and_time(snap.config.morning_time), tz);
    let (due_today, overdue) = selection(snap, &[], morning, today, tz);
    due_today
        .into_iter()
        .chain(overdue)
        .map(|(_, _, uid)| uid)
        .collect()
}

/// `(due instant, title, uid)` of the digest's due-today and overdue members, each sorted.
type Members = Vec<(DateTime<Utc>, String, String)>;

/// The digest's selection: due today, and overdue (a due date before today, or a due time
/// before `morning`, today's morning instant). A UID of `others` counts once, under its
/// earliest qualifying due, whichever version qualifies.
fn selection(
    snap: &Snapshot,
    others: &[Task],
    morning: DateTime<Utc>,
    today: NaiveDate,
    tz: Tz,
) -> (Members, Members) {
    // (uid, due instant, title, due today)
    let mut found: Vec<(&str, DateTime<Utc>, String, bool)> = Vec::new();
    let classify = |due: &IcalDateTime| -> Option<(DateTime<Utc>, bool)> {
        let at = instant(due, tz);
        match due {
            IcalDateTime::Date(d) if *d == today => Some((at, true)),
            IcalDateTime::Date(d) if *d < today => Some((at, false)),
            IcalDateTime::Date(_) => None,
            _ if at < morning => Some((at, false)),
            _ => None,
        }
    };
    for (idx, task) in snap.tasks.iter().enumerate() {
        let Some(due) = &task.due else { continue };
        if !eligible(snap, idx) {
            continue;
        }
        if let Some((at, today_)) = classify(due) {
            // The new format lists a UID once, whichever file qualifies (duplicate UIDs are
            // read-only, not absent).
            match found.iter_mut().find(|f| f.0 == task.uid) {
                Some(f) if snap.storage_format() == StorageFormat::New => {
                    if at < f.1 {
                        *f = (f.0, at, title_of(task), today_);
                    }
                }
                _ => found.push((task.uid.as_str(), at, title_of(task), today_)),
            }
        }
    }
    if snap.storage_format() == StorageFormat::New {
        for task in others {
            let Some(due) = &task.due else { continue };
            if !other_eligible(snap, task) {
                continue;
            }
            let Some((at, today_)) = classify(due) else {
                continue;
            };
            match found.iter_mut().find(|f| f.0 == task.uid) {
                Some(f) if at < f.1 => *f = (f.0, at, title_of(task), today_),
                Some(_) => {}
                None => found.push((task.uid.as_str(), at, title_of(task), today_)),
            }
        }
    }
    let mut due_today: Members = Vec::new();
    let mut overdue: Members = Vec::new();
    for (uid, at, title, is_today) in found {
        let member = (at, title, uid.to_string());
        if is_today {
            due_today.push(member);
        } else {
            overdue.push(member);
        }
    }
    due_today.sort();
    overdue.sort();
    (due_today, overdue)
}

/// The digest for `today`, from [`selection`].
fn digest(
    snap: &Snapshot,
    others: &[Task],
    morning: DateTime<Utc>,
    today: NaiveDate,
    tz: Tz,
) -> Option<Delivery> {
    let (due_today, overdue) = selection(snap, others, morning, today, tz);
    if due_today.is_empty() && overdue.is_empty() {
        return None;
    }
    let title = match (due_today.len(), overdue.len()) {
        (n, 0) => format!("{n} due today"),
        (0, m) => format!("{m} overdue"),
        (n, m) => format!("{n} due today, {m} overdue"),
    };
    let mut lines: Vec<String> = due_today
        .into_iter()
        .chain(overdue)
        .map(|(_, t, _)| t)
        .collect();
    let more = lines.len().saturating_sub(DIGEST_LINES);
    lines.truncate(DIGEST_LINES);
    if more > 0 {
        lines.push(format!("+{more} more"));
    }
    Some(Delivery {
        key: format!("d:{today}"),
        uid: None,
        title,
        body: lines.join("\n"),
        today_open: None,
    })
}

/// What to deliver now and when to wake next. Pure: `now` and `sent` are inputs.
pub fn plan(snap: &Snapshot, sent: &Sent, now: DateTime<Utc>, s: &Settings) -> Plan {
    plan_with(snap, &[], sent, now, s)
}

/// [`plan`] with the other versions of conflicted tasks, new format only (a legacy snapshot
/// ignores them). Each one that can fire is planned beside the snapshot; an identical timed
/// trigger (same `t:<uid>@<instant>` key) fires once, and the digest lists a UID once.
pub fn plan_with(
    snap: &Snapshot,
    others: &[Task],
    sent: &Sent,
    now: DateTime<Utc>,
    s: &Settings,
) -> Plan {
    let format = snap.storage_format();
    let mut triggers: Vec<(DateTime<Utc>, &str, &Task, Timed)> = Vec::new();
    let mut seen: HashSet<(DateTime<Utc>, &str)> = HashSet::new();
    for (idx, task) in snap.tasks.iter().enumerate() {
        if !eligible(snap, idx) {
            continue;
        }
        for entry in timed_in(task, s.tz, format) {
            // The new format fires one instant of one UID once, whichever file holds it.
            if format == StorageFormat::New && !seen.insert((entry.at, task.uid.as_str())) {
                continue;
            }
            triggers.push((entry.at, task.uid.as_str(), task, entry));
        }
    }
    if format == StorageFormat::New {
        for task in others.iter().filter(|t| other_eligible(snap, t)) {
            for entry in timed_in(task, s.tz, format) {
                if seen.insert((entry.at, task.uid.as_str())) {
                    triggers.push((entry.at, task.uid.as_str(), task, entry));
                }
            }
        }
    }
    triggers.sort_by(|a, b| (a.0, a.1).cmp(&(b.0, b.1)));

    let mut due = Vec::new();
    let mut next_wake: Option<DateTime<Utc>> = None;
    for (at, uid, task, entry) in &triggers {
        if *at > now {
            next_wake = Some(next_wake.map_or(*at, |n| n.min(*at)));
            continue;
        }
        // An overflow (an absurd `catch_up_hours`) means no lower bound.
        if now
            .checked_sub_signed(s.catch_up)
            .is_some_and(|from| *at <= from)
        {
            continue;
        }
        let key = format!("t:{uid}@{}", at.to_rfc3339_opts(SecondsFormat::Secs, true));
        if sent.contains_key(&key) {
            continue;
        }
        due.push(Delivery {
            key,
            uid: Some((*uid).to_string()),
            title: title_of(task),
            body: timed_body(snap, task, entry, now, s.tz),
            today_open: None,
        });
    }

    let local = now.with_timezone(&s.tz);
    let today = local.date_naive();
    let mut morning = local_instant(today.and_time(s.morning), s.tz);
    // The digest is decided once per local date, at the first plan at or past the morning
    // instant: an empty one is skipped (recorded, not delivered), never sent later that day.
    let mut skip = Vec::new();
    let digest_key = format!("d:{today}");
    if now >= morning && !sent.contains_key(&digest_key) {
        match digest(snap, others, morning, today, s.tz) {
            Some(d) => due.push(d),
            None => skip.push(digest_key),
        }
    }
    if morning <= now {
        let tomorrow = today.succ_opt().unwrap_or(today);
        morning = local_instant(tomorrow.and_time(s.morning), s.tz);
    }
    let next_wake = next_wake.map_or(morning, |n| n.min(morning));
    Plan {
        due,
        skip,
        next_wake,
    }
}
