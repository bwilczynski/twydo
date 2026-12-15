//! What a raw resource body contains, read without interpreting it.

use crate::ical::value::{parse_date_time, unescape_text};
use crate::ical::{Calendar, Component, parse};

/// Properties that may appear once on a VTODO.
const SINGLETONS: &[&str] = &[
    "UID",
    "SUMMARY",
    "DESCRIPTION",
    "DUE",
    "DTSTART",
    "STATUS",
    "COMPLETED",
    "RRULE",
    "CREATED",
    "LAST-MODIFIED",
    "DTSTAMP",
    "SEQUENCE",
];

/// Date properties that must hold a valid date or date-time.
const DATES: &[&str] = &[
    "DUE",
    "DTSTART",
    "COMPLETED",
    "CREATED",
    "LAST-MODIFIED",
    "DTSTAMP",
];

#[derive(Debug, Clone, Default)]
pub struct Facts {
    /// The parsed calendar; `None` when the body does not parse.
    pub parsed: Option<Calendar>,
    /// Number of VTODOs.
    pub todos: usize,
    /// Every nonempty `UID` property of every VTODO, trimmed, in order.
    pub uids: Vec<String>,
    /// Some VTODO has no nonempty `UID`.
    pub missing_uid: bool,
    /// Names of components other than VTODO and VTIMEZONE (and a VTODO's alarms).
    pub other_components: Vec<String>,
    /// More than one VTODO, or a `RECURRENCE-ID`.
    pub overrides: bool,
    pub rdate_exdate: bool,
    /// The first VTODO's `STATUS` as written.
    pub status: Option<String>,
    /// `RELATED-TO` links that name a parent (no `RELTYPE`, or `PARENT`).
    pub parent_links: usize,
    /// Singleton properties that occur more than once.
    pub duplicate_singletons: Vec<String>,
    /// Date properties that do not hold a valid date.
    pub invalid_dates: Vec<String>,
    pub unreadable_meta: bool,
    /// The 2Do metadata carries a start the legacy reader drops with a warning.
    pub malformed_start: bool,
    pub valarm_count: usize,
}

fn push_once(v: &mut Vec<String>, s: &str) {
    if !v.iter().any(|x| x == s) {
        v.push(s.to_string());
    }
}

/// Reads the facts of a resource body.
pub fn inspect(bytes: &[u8]) -> Facts {
    let mut f = Facts::default();
    let Ok(cal) = parse(bytes) else {
        return f;
    };
    for c in &cal.root.children {
        if c.name.eq_ignore_ascii_case("VTODO") {
            todo_facts(c, &mut f);
        } else if !c.name.eq_ignore_ascii_case("VTIMEZONE") {
            // A VTIMEZONE defines the zone of a TZID value (RFC 5545 section 3.6.5).
            push_once(&mut f.other_components, &c.name);
        }
    }
    f.overrides = f.overrides || f.todos > 1;
    f.parsed = Some(cal);
    f
}

fn todo_facts(c: &Component, f: &mut Facts) {
    f.todos += 1;
    let before = f.uids.len();
    f.uids.extend(
        c.props_named("UID")
            .map(|p| p.value.trim().to_string())
            .filter(|u| !u.is_empty()),
    );
    if f.uids.len() == before {
        f.missing_uid = true;
    }
    if f.todos == 1 {
        f.status = c.prop("STATUS").map(|p| p.value.trim().to_string());
    }
    if c.prop("RECURRENCE-ID").is_some() {
        f.overrides = true;
    }
    if c.prop("RDATE").is_some() || c.prop("EXDATE").is_some() {
        f.rdate_exdate = true;
    }
    f.parent_links += c
        .props_named("RELATED-TO")
        .filter(|p| {
            p.param("RELTYPE")
                .is_none_or(|r| r.eq_ignore_ascii_case("PARENT"))
        })
        .count();
    for name in SINGLETONS {
        if c.props_named(name).nth(1).is_some() {
            push_once(&mut f.duplicate_singletons, name);
        }
    }
    for name in DATES {
        if c.props_named(name).any(|p| parse_date_time(p).is_err()) {
            push_once(&mut f.invalid_dates, name);
        }
    }
    if let Some(p) = c.prop("X-2DOAPP-METADATA") {
        let raw = unescape_text(&p.value);
        if crate::legacy::parse_metadata(&raw).unreadable {
            f.unreadable_meta = true;
        } else if crate::legacy::start_is_malformed(&raw) {
            f.malformed_start = true;
        }
    }
    for child in &c.children {
        if child.name.eq_ignore_ascii_case("VALARM") {
            f.valarm_count += 1;
        } else {
            push_once(&mut f.other_components, &child.name);
        }
    }
}
