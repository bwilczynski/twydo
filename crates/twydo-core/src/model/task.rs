//! Reading VTODO components into [`Task`]s. Read side only: nothing here writes.

use std::path::PathBuf;

use chrono::{DateTime, Duration, Utc};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::ical::Component;
use crate::ical::value::{IcalDateTime, parse_date_time, parse_duration, unescape_text};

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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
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
    /// When a cancelled task was cancelled, as far as its file tells; none for any other.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cancelled: Option<IcalDateTime>,
    pub created: Option<IcalDateTime>,
    pub last_modified: Option<IcalDateTime>,
    /// Raw RRULE value; parsed elsewhere.
    pub rrule: Option<String>,
    pub parent: Option<String>,
    pub alarms: Vec<Alarm>,
    /// The single alert Twydo can edit ([`super::alert`]).
    #[serde(default)]
    pub custom_alert: super::alert::CustomAlert,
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
    /// The due the series gives this occurrence, when its due was moved on its own
    /// (`X-TWYDO-SERIES-DUE`, new format only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub series_due: Option<IcalDateTime>,
    /// Custom fields in file order (`X-TWYDO-FIELD`, new format only).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fields: Vec<super::fields::CustomField>,
    /// The stamp of this occurrence; none before the task first advanced
    /// (`X-TWYDO-OCCURRENCE`, new format only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub occurrence: Option<String>,
    /// The `CATEGORIES` of the task, each once ([`super::tags`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
}

impl Task {
    /// When the task was completed or cancelled; none while it is open.
    pub fn closed_at(&self) -> Option<&IcalDateTime> {
        match self.status {
            Status::Open => None,
            Status::Completed => self.completed.as_ref(),
            Status::Cancelled => self.cancelled.as_ref(),
        }
    }
}

/// Whether a relative alert was counted from the date it names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fallback {
    /// The named date.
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
    /// The date the repeat rule is anchored on: the series due, else the due, else the start.
    pub fn series_anchor(&self) -> Option<&IcalDateTime> {
        self.series_due
            .as_ref()
            .or(self.due.as_ref())
            .or(self.start.as_ref())
    }

    /// RFC 5545 counts from the named date. If absent, use the other date and report the fallback.
    pub fn alert_anchor(&self, related_end: bool) -> Option<(&IcalDateTime, Fallback)> {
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
