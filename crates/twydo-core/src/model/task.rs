//! Reading VTODO components into [`Task`]s. Read side only: nothing here writes.

use std::path::{Path, PathBuf};

use chrono::{DateTime, Duration, NaiveDate, NaiveTime, Utc};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::meta::{MetaFormat, Metadata, parse_metadata};
use crate::ical::value::{IcalDateTime, parse_date_time, parse_duration, unescape_text};
use crate::ical::{Calendar, Component};

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, JsonSchema)]
pub enum TaskKind {
    Task,
    Project,
    Checklist,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Open,
    Completed,
    Cancelled,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Trigger {
    Relative {
        /// Whole seconds on the wire.
        #[serde(with = "duration_secs")]
        #[schemars(with = "i64")]
        offset: Duration,
        related_end: bool,
    },
    Absolute(DateTime<Utc>),
}

/// `chrono::Duration` as whole seconds.
mod duration_secs {
    use chrono::Duration;
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(d: &Duration, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_i64(d.num_seconds())
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Duration, D::Error> {
        Ok(Duration::seconds(i64::deserialize(d)?))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Alarm {
    pub trigger: Trigger,
    /// Position among the VTODO's VALARMs.
    pub index: usize,
    /// The signed nominal day part of a relative trigger (weeks x 7 + days, RFC 5545 section
    /// 3.3.6); `offset` keeps the total, so the elapsed part is `offset - days x 24 h`.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub days: i64,
}

fn is_zero(n: &i64) -> bool {
    *n == 0
}

/// The signed `W`/`D` part of a duration text already accepted by `parse_duration`.
fn nominal_days(text: &str) -> i64 {
    let (neg, rest) = match text.as_bytes().first() {
        Some(b'-') => (true, &text[1..]),
        Some(b'+') => (false, &text[1..]),
        _ => (false, text),
    };
    let date_part = rest.trim_start_matches(['P', 'p']);
    let date_part = date_part.split(['T', 't']).next().unwrap_or("");
    let (mut days, mut num) = (0i64, 0i64);
    for c in date_part.chars() {
        match c.to_digit(10) {
            Some(d) => num = num.saturating_mul(10).saturating_add(i64::from(d)),
            None => {
                let unit = if c.eq_ignore_ascii_case(&'W') { 7 } else { 1 };
                days = days.saturating_add(num.saturating_mul(unit));
                num = 0;
            }
        }
    }
    if neg { -days } else { days }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Task {
    pub uid: String,
    pub collection: String,
    pub path: PathBuf,
    pub summary: String,
    pub description: Option<String>,
    pub due: Option<IcalDateTime>,
    pub start: Option<IcalDateTime>,
    pub status: Status,
    pub completed: Option<IcalDateTime>,
    pub created: Option<IcalDateTime>,
    pub last_modified: Option<IcalDateTime>,
    /// Raw RRULE value; parsed elsewhere.
    pub rrule: Option<String>,
    pub parent: Option<String>,
    pub kind: TaskKind,
    pub alarms: Vec<Alarm>,
    /// The single alert Twydo can edit ([`super::alert`]).
    #[serde(default)]
    pub custom_alert: super::alert::CustomAlert,
    pub meta: Metadata,
    pub from_completion: bool,
    pub warnings: Vec<String>,
    /// Reason edits must stay off for this task.
    pub blocked: Option<String>,
    /// UID of the task this one was copied from (`X-TWYDO-COPY-OF`, new format only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub copy_of: Option<String>,
    /// Manual order key (`X-TWYDO-ORDER`, new format only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub order: Option<i64>,
    /// Day of month a monthly repeat started on (`X-TWYDO-START-DAY`, new format only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_day: Option<u32>,
}

const METADATA_PROP: &str = "X-2DOAPP-METADATA";

/// Whether a relative alert was counted from the date it names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fallback {
    /// The named date, or the legacy rule.
    Named,
    /// The task has no start: counted from the due.
    ToDue,
    /// The task has no due: counted from the start.
    ToStart,
}

impl Fallback {
    /// The warning a task carries for this fallback (new format).
    pub fn warning(self) -> Option<&'static str> {
        match self {
            Fallback::Named => None,
            Fallback::ToDue => Some("alert counted from the due: no start"),
            Fallback::ToStart => Some("alert counted from the start: no due"),
        }
    }
}

impl Task {
    /// The value a relative alert counts from, by the rules of `format`. The new format counts
    /// `RELATED=END` from the due and any other trigger from the start (RFC 5545 section
    /// 3.8.6.3); when the named date is absent the other one is used and the fallback says so,
    /// so data from elsewhere never loses a reminder. Legacy is [`Task::alert_anchor`].
    pub fn alert_anchor_in(
        &self,
        related_end: bool,
        format: crate::config::StorageFormat,
    ) -> Option<(&IcalDateTime, Fallback)> {
        if format == crate::config::StorageFormat::Legacy {
            return self.alert_anchor(related_end).map(|a| (a, Fallback::Named));
        }
        let (named, other, fallback) = if related_end {
            (self.due.as_ref(), self.start.as_ref(), Fallback::ToStart)
        } else {
            (self.start.as_ref(), self.due.as_ref(), Fallback::ToDue)
        };
        match named {
            Some(a) => Some((a, Fallback::Named)),
            None => other.map(|a| (a, fallback)),
        }
    }

    /// The value a relative alert counts from. `RELATED=END` means the due value. Otherwise
    /// RFC 5545 counts from `DTSTART`: a task's own start, except for a task with 2Do JSON
    /// metadata, whose `DTSTART` mirrors `DUE` while the real start lives only in the JSON
    /// (alerts round A8: 2Do counts from the due time). Without a due value it falls back to
    /// the start, as 2Do does.
    pub fn alert_anchor(&self, related_end: bool) -> Option<&IcalDateTime> {
        if self.alert_counts_from_start(related_end) {
            self.start.as_ref()
        } else {
            self.due.as_ref()
        }
    }

    /// Whether [`Task::alert_anchor`] is the start (rather than the due), decided by the rule
    /// alone, never by comparing the two values.
    pub fn alert_counts_from_start(&self, related_end: bool) -> bool {
        let json = self.meta.format == MetaFormat::Json && !self.meta.unreadable;
        !(related_end || self.start.is_none() || (json && self.due.is_some()))
    }
}

/// Read the task a calendar resource describes. Returns no task when it holds no VTODO.
/// VEVENT/VJOURNAL components are ignored.
pub fn tasks_from_calendar(cal: &Calendar, collection: &str, path: &Path) -> Vec<Task> {
    let todos: Vec<&Component> = cal.root.children_named("VTODO").collect();
    let master = todos
        .iter()
        .find(|t| t.prop("RECURRENCE-ID").is_none())
        .or(todos.first());
    let Some(master) = master else {
        return Vec::new();
    };
    let mut task = read_todo(master, collection, path);
    if todos.len() > 1 || master.prop("RECURRENCE-ID").is_some() {
        task.blocked = Some("recurrence overrides are not supported".to_string());
    } else if master.props_named("UID").nth(1).is_some() {
        task.blocked = Some("multiple UID properties are not supported".to_string());
    } else if master
        .props_named("RELATED-TO")
        .filter(|p| {
            p.param("RELTYPE")
                .is_none_or(|r| r.eq_ignore_ascii_case("PARENT"))
        })
        .nth(1)
        .is_some()
    {
        task.blocked = Some("multiple parent links are not supported".to_string());
    }
    vec![task]
}

pub(crate) fn date_field(
    c: &Component,
    name: &str,
    warnings: &mut Vec<String>,
) -> Option<IcalDateTime> {
    let p = c.prop(name)?;
    match parse_date_time(p) {
        Ok(v) => Some(v),
        Err(e) => {
            warnings.push(format!("invalid {name}: {e}"));
            None
        }
    }
}

pub(crate) fn text_field(c: &Component, name: &str) -> Option<String> {
    c.prop(name).map(|p| unescape_text(&p.value))
}

fn read_todo(c: &Component, collection: &str, path: &Path) -> Task {
    let mut warnings = Vec::new();

    let uid = match c.prop("UID") {
        Some(p) => p.value.trim().to_string(),
        None => {
            warnings.push("missing UID".to_string());
            String::new()
        }
    };
    let summary = text_field(c, "SUMMARY").unwrap_or_else(|| {
        warnings.push("missing SUMMARY".to_string());
        String::new()
    });

    let due = date_field(c, "DUE", &mut warnings);
    let dtstart = date_field(c, "DTSTART", &mut warnings);
    let completed = date_field(c, "COMPLETED", &mut warnings);
    let created = date_field(c, "CREATED", &mut warnings);
    let last_modified = date_field(c, "LAST-MODIFIED", &mut warnings);

    let status = read_status(c, &mut warnings);

    let parent = c
        .props_named("RELATED-TO")
        .find(|p| {
            p.param("RELTYPE")
                .is_none_or(|r| r.eq_ignore_ascii_case("PARENT"))
        })
        .map(|p| p.value.trim().to_string());

    let meta = c
        .prop(METADATA_PROP)
        .map(|p| parse_metadata(&unescape_text(&p.value)))
        .unwrap_or_default();
    if meta.unreadable {
        warnings.push("unreadable 2Do metadata".to_string());
    }

    // An unrecognised `@tasktype` reads as a plain task, as if the token were missing.
    let kind = match meta
        .value("tasktype")
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("project") => TaskKind::Project,
        Some("checklist") => TaskKind::Checklist,
        _ => {
            if meta.has("tasktype") {
                let raw = meta.value("tasktype").unwrap_or("");
                warnings.push(format!("unrecognised @tasktype value: {raw}"));
            }
            TaskKind::Task
        }
    };

    let meta_start = meta_start(&meta, &mut warnings);
    // 2Do's CalDAV upload fills DTSTART with a copy of the due date (or drops it), and keeps
    // the real start only in its JSON metadata. When that JSON is present it decides alone.
    let json_meta = meta.format == MetaFormat::Json && !meta.unreadable;
    let start = if json_meta {
        meta_start
    } else {
        match (dtstart, meta_start) {
            (Some(d), Some(m)) => {
                if !start_agrees(&d, &m) {
                    warnings.push("start date: DTSTART and 2Do metadata disagree".to_string());
                }
                Some(d)
            }
            (Some(d), None) => Some(d),
            (None, m) => m,
        }
    };

    let alarms = read_alarms(c, &mut warnings);

    Task {
        uid,
        collection: collection.to_string(),
        path: path.to_path_buf(),
        summary,
        description: text_field(c, "DESCRIPTION"),
        due,
        start,
        status,
        completed,
        created,
        last_modified,
        rrule: c.prop("RRULE").map(|p| p.value.trim().to_string()),
        parent,
        kind,
        alarms,
        custom_alert: super::alert::custom_alert(c),
        from_completion: meta.has("repeatfromcompletion"),
        meta,
        warnings,
        blocked: None,
        copy_of: None,
        order: None,
        start_day: None,
    }
}

/// STATUS and COMPLETED as a [`Status`]; a disagreement warns.
pub(crate) fn read_status(c: &Component, warnings: &mut Vec<String>) -> Status {
    let status_prop = c
        .prop("STATUS")
        .map(|p| p.value.trim().to_ascii_uppercase());
    // An explicit STATUS wins; COMPLETED alone implies completion only when STATUS is absent.
    let has_completed = c.prop("COMPLETED").is_some();
    match status_prop.as_deref() {
        Some("CANCELLED") => Status::Cancelled,
        Some("COMPLETED") => Status::Completed,
        Some(_) => {
            if has_completed {
                warnings.push("STATUS and COMPLETED disagree".to_string());
            }
            Status::Open
        }
        None if has_completed => Status::Completed,
        None => Status::Open,
    }
}

/// `@startdate:YYYY-MM-DD` plus optional `@starttime:HH:MM`, as a Date or Floating value.
/// A value that does not parse is dropped with a warning (an invalid time keeps the date).
fn meta_start(meta: &Metadata, warnings: &mut Vec<String>) -> Option<IcalDateTime> {
    let raw = meta.value("startdate")?;
    let Ok(date) = NaiveDate::parse_from_str(raw, "%Y-%m-%d") else {
        warnings.push(format!("invalid @startdate: {raw}"));
        return None;
    };
    let time = meta.value("starttime").and_then(|t| {
        let parsed = NaiveTime::parse_from_str(t, "%H:%M").ok();
        if parsed.is_none() {
            warnings.push(format!("invalid @starttime: {t}"));
        }
        parsed
    });
    match time {
        Some(t) => Some(IcalDateTime::Floating(date.and_time(t))),
        None => Some(IcalDateTime::Date(date)),
    }
}

/// Whether DTSTART and the metadata start name the same day (and time, when both have one).
/// UTC DTSTART values are compared by date only: the metadata carries no zone.
fn start_agrees(dtstart: &IcalDateTime, meta: &IcalDateTime) -> bool {
    let parts = |v: &IcalDateTime| match v {
        IcalDateTime::Date(d) => (*d, None),
        IcalDateTime::Floating(l) | IcalDateTime::Zoned { local: l, .. } => {
            (l.date(), Some(l.time()))
        }
        IcalDateTime::Utc(u) => (u.date_naive(), None),
    };
    let (dd, dt) = parts(dtstart);
    let (md, mt) = parts(meta);
    dd == md && (dt.is_none() || mt.is_none() || dt == mt)
}

pub(crate) fn read_alarms(c: &Component, warnings: &mut Vec<String>) -> Vec<Alarm> {
    let mut out = Vec::new();
    for (index, a) in c.children_named("VALARM").enumerate() {
        let Some(p) = a.prop("TRIGGER") else {
            warnings.push("invalid TRIGGER: missing".to_string());
            continue;
        };
        let is_dt = p
            .param("VALUE")
            .is_some_and(|v| v.eq_ignore_ascii_case("DATE-TIME"));
        let mut days = 0;
        let trigger = if is_dt {
            match parse_date_time(p) {
                Ok(IcalDateTime::Utc(u)) => Ok(Trigger::Absolute(u)),
                Ok(_) => Err(format!("absolute trigger {:?} is not UTC", p.value)),
                Err(e) => Err(e.to_string()),
            }
        } else {
            days = nominal_days(p.value.trim());
            parse_duration(p.value.trim())
                .map(|offset| Trigger::Relative {
                    offset,
                    related_end: p
                        .param("RELATED")
                        .is_some_and(|r| r.eq_ignore_ascii_case("END")),
                })
                .map_err(|e| e.to_string())
        };
        match trigger {
            Ok(trigger) => {
                let days = if matches!(trigger, Trigger::Relative { .. }) {
                    days
                } else {
                    0
                };
                out.push(Alarm {
                    trigger,
                    index,
                    days,
                });
            }
            Err(e) => warnings.push(format!("invalid TRIGGER: {e}")),
        }
    }
    out
}
