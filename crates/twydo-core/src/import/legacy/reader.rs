use std::ops::{Deref, DerefMut};
use std::path::Path;

use chrono::{NaiveDate, NaiveTime};

use super::meta::{MetaFormat, Metadata, parse_metadata, wrapped_json_object};
use crate::ical::value::{IcalDateTime, parse_duration, unescape_text};
use crate::ical::{Calendar, Component};
use crate::model::task::{date_field, read_alarms, read_status, text_field};
use crate::model::{CustomAlert, Task as StandardTask};

const METADATA_PROP: &str = "X-2DOAPP-METADATA";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum TaskKind {
    Task,
    Project,
    Checklist,
}

#[derive(Debug, Clone)]
pub(in crate::import) struct Task {
    common: StandardTask,
    pub(super) kind: TaskKind,
    meta: Metadata,
    pub(super) projected_json: Option<serde_json::Map<String, serde_json::Value>>,
}

impl Deref for Task {
    type Target = StandardTask;

    fn deref(&self) -> &StandardTask {
        &self.common
    }
}

impl DerefMut for Task {
    fn deref_mut(&mut self) -> &mut StandardTask {
        &mut self.common
    }
}

impl Task {
    pub(in crate::import) fn is_checklist(&self) -> bool {
        self.kind == TaskKind::Checklist
    }

    pub(in crate::import) fn display_order(&self) -> i64 {
        self.meta.display_order()
    }

    pub(super) fn shift_start(&mut self, by: chrono::Duration, mirrors_due: bool) {
        if self.meta.format == MetaFormat::Json {
            self.start = match self.start {
                Some(IcalDateTime::Date(d)) => d.checked_add_signed(by).map(IcalDateTime::Date),
                Some(IcalDateTime::Floating(t)) => {
                    t.checked_add_signed(by).map(IcalDateTime::Floating)
                }
                _ => self.start.clone(),
            };
        } else if mirrors_due {
            self.start = self.due.clone();
        }
    }

    pub(in crate::import) fn series_id(&self) -> Option<String> {
        if self.meta.format != MetaFormat::Json || self.meta.unreadable {
            return None;
        }
        let json = wrapped_json_object(self.meta.raw.as_deref()?)?;
        json.get("RUID")?
            .as_str()
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    }

    pub(in crate::import) fn alert_counts_from_start(&self, related_end: bool) -> bool {
        let json = self.meta.format == MetaFormat::Json && !self.meta.unreadable;
        !(related_end || self.start.is_none() || (json && self.due.is_some()))
    }

    pub(super) fn alert_anchor(&self, related_end: bool) -> Option<&IcalDateTime> {
        if self.alert_counts_from_start(related_end) {
            self.start.as_ref()
        } else {
            self.due.as_ref()
        }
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
        kind,
        common: StandardTask {
            uid,
            collection: collection.to_string(),
            path: path.to_path_buf(),
            summary,
            description: text_field(c, "DESCRIPTION"),
            due,
            start,
            status,
            completed,
            cancelled: None,
            created,
            last_modified,
            rrule: c.prop("RRULE").map(|p| p.value.trim().to_string()),
            parent,
            alarms,
            custom_alert: CustomAlert::None,
            from_completion: meta.has("repeatfromcompletion"),
            warnings,
            blocked: None,
            copy_of: None,
            order: None,
            start_day: None,
            series_due: None,
            fields: Vec::new(),
            occurrence: None,
            tags: Vec::new(),
        },
        meta,
        projected_json: None,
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

/// 2Do's automatic at-due-time alert: `X-2DOAPP-ISAUTO:1` and a zero offset. An edited
/// default alert keeps `ISAUTO:1` with its new offset and is a custom alert (A1).
pub(in crate::import) fn is_auto_alarm(c: &Component) -> bool {
    c.name == "VALARM"
        && c.prop("X-2DOAPP-ISAUTO")
            .is_some_and(|p| p.value.trim() == "1")
        && c.prop("TRIGGER")
            .and_then(|p| parse_duration(p.value.trim()).ok())
            .is_some_and(|d| d.is_zero())
}
