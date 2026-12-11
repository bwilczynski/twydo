//! `views.get`: the Inbox and Today views, finished (daemon spec §6, phone companion design
//! §6). The rows come from the same planner the TUI uses, on the published snapshot with the
//! queued edits laid over it, at the daemon's clock in the configured timezone.

use std::sync::Arc;

use chrono::{DateTime, FixedOffset, NaiveDate, Utc};
use chrono_tz::Tz;
use serde_json::Value;
use twydo_core::config::StorageFormat;
use twydo_core::details;
use twydo_core::ical::value::{IcalDateTime, Resolved as IcalResolved};
use twydo_core::model::{Status, Task};
use twydo_core::views::{
    DateGroup, Expansion, Row, SidebarEntry, Snapshot, View, build_view, counts, date_group,
    default_list, group_label, inbox_list, sidebar, view_name,
};

use super::Shared;
use super::admin::unresolved_conflict_uids;
use super::syncsummary::summary;
use crate::protocol::rpc::{ErrorKind, RpcError};
use crate::protocol::views::{
    CaptureTarget, RemindersSummary, RowList, RowParent, SectionKey, SubtaskCount, SyncSummary,
    ViewName, ViewRow, ViewSection, ViewsEntry, ViewsGetParams, ViewsGetResult, ViewsListItem,
    ViewsListResult,
};

/// What a `views.get` asks for: one core view, or the dashboard composed from several.
pub(crate) enum Resolved {
    Core(View),
    Dashboard,
}

/// Check the params and map them to a core view, or the dashboard.
pub(crate) fn resolve(snap: &Snapshot, p: &ViewsGetParams) -> Result<Resolved, RpcError> {
    let invalid = |m: &str| RpcError::refused(ErrorKind::Invalid, m.to_string());
    if p.list.is_some() && p.view != ViewName::List {
        return Err(invalid("list is only for the list view"));
    }
    Ok(Resolved::Core(match p.view {
        ViewName::Inbox => View::List(inbox_list(snap).unwrap_or_else(|| default_list(snap))),
        ViewName::Today => View::Today,
        ViewName::All => View::All,
        ViewName::Scheduled if snap.storage_format() == StorageFormat::New => {
            return Err(invalid("unknown view"));
        }
        ViewName::Scheduled => View::Scheduled,
        ViewName::Done => View::Done,
        ViewName::Next3Days => View::Next3Days,
        ViewName::Dashboard => return Ok(Resolved::Dashboard),
        ViewName::List => {
            let id = p
                .list
                .as_deref()
                .ok_or_else(|| invalid("list needs a list id"))?;
            if !snap.collections.iter().any(|c| c.id == id) {
                return Err(invalid("no such list"));
            }
            View::List(id.to_string())
        }
        ViewName::Unknown => return Err(invalid("unknown view")),
    }))
}

fn internal(e: impl std::fmt::Display) -> RpcError {
    RpcError::refused(ErrorKind::Internal, e.to_string())
}

pub fn get(shared: &Arc<Shared>, p: ViewsGetParams) -> Result<Value, RpcError> {
    let (revision, published) = shared.publisher.current();
    let snap = &published.snap;
    let tz = snap.tz();
    let at = shared.clock.now();
    let now = at.with_timezone(&tz);
    let today = now.date_naive();
    let conflicts = unresolved_conflict_uids(shared).map_err(internal)?;

    let list_name = |id: &str| list_name(snap, id);
    let default_capture = |due| {
        let id = default_list(snap);
        (!id.is_empty()).then(|| CaptureTarget {
            name: list_name(&id),
            collection: id,
            due,
        })
    };
    let view = match resolve(snap, &p)? {
        Resolved::Core(view) => view,
        Resolved::Dashboard => {
            let row = |r: &Row| row(snap, r, at, &conflicts, &list_name);
            let sections = merge_dashboard(dashboard_parts(snap, now, &row), today);
            let (sync, reminders) = status_summaries(shared, snap, now.fixed_offset());
            let result = ViewsGetResult {
                epoch: shared.epoch.clone(),
                revision,
                now: now.fixed_offset(),
                today,
                title: "Dashboard".to_string(),
                open_count: dashboard_open_count(&sections),
                capture: default_capture(None),
                sections,
                sync,
                reminders,
            };
            return serde_json::to_value(result).map_err(internal);
        }
    };
    let (title, capture) = match p.view {
        ViewName::Today => ("Today".to_string(), default_capture(Some(today))),
        ViewName::Inbox => match &view {
            View::List(id) if !id.is_empty() => {
                let name = list_name(id);
                let capture = CaptureTarget {
                    collection: id.clone(),
                    name: name.clone(),
                    due: None,
                };
                (name, Some(capture))
            }
            _ => ("Inbox".to_string(), None),
        },
        ViewName::List => match &view {
            View::List(id) => (
                view_name(snap, &view),
                Some(CaptureTarget {
                    collection: id.clone(),
                    name: list_name(id),
                    due: None,
                }),
            ),
            _ => unreachable!("resolve maps list to View::List"),
        },
        _ => (view_name(snap, &view), default_capture(None)),
    };

    let built = build_view(snap, &view, now, &Expansion::default());
    let sections = built
        .groups
        .iter()
        .map(|(group, rows)| ViewSection {
            group: SectionKey::from(*group),
            date: match group {
                DateGroup::CompletedOn(d) => Some(*d),
                _ => None,
            },
            label: group_label(*group, today),
            rows: rows
                .iter()
                .map(|r| row(snap, r, at, &conflicts, &list_name))
                .collect(),
        })
        .collect();

    let (sync, reminders) = status_summaries(shared, snap, now.fixed_offset());
    let result = ViewsGetResult {
        epoch: shared.epoch.clone(),
        revision,
        now: now.fixed_offset(),
        today,
        title,
        open_count: counts(snap, &view, now).total,
        capture,
        sections,
        sync,
        reminders,
    };
    serde_json::to_value(result).map_err(internal)
}

/// The dashboard's inputs, each from the core view that owns it, top-level rows only.
pub(crate) struct DashboardParts {
    pub overdue: Vec<ViewRow>,
    pub today: Vec<ViewRow>,
    pub completed_today: Vec<ViewRow>,
    pub tomorrow: Vec<ViewRow>,
    pub day_after: Vec<ViewRow>,
    /// All's dated groups after the next three days, in All's order.
    pub upcoming: Vec<(DateGroup, Vec<ViewRow>)>,
}

/// The most upcoming rows a dashboard shows.
const UPCOMING_CAP: usize = 10;

fn dashboard_parts(
    snap: &Snapshot,
    now: DateTime<Tz>,
    row: &dyn Fn(&Row) -> ViewRow,
) -> DashboardParts {
    let today = now.date_naive();
    let groups = |v: &View| build_view(snap, v, now, &Expansion::default()).groups;
    let take = |groups: &[(DateGroup, Vec<Row>)], g: DateGroup| -> Vec<ViewRow> {
        groups
            .iter()
            .filter(|(k, _)| *k == g)
            .flat_map(|(_, rows)| rows.iter().filter(|r| r.depth == 0).map(row))
            .collect()
    };
    let today_view = groups(&View::Today);
    let next = groups(&View::Next3Days);
    let done = groups(&View::Done);
    let all = groups(&View::All);
    // On the new format Today's own groups feed the dashboard, so every Today-eligible root
    // shows once in a Today-related section; the day sections still come from Next 3 Days.
    let new_format = snap.storage_format() == StorageFormat::New;
    DashboardParts {
        overdue: take(&today_view, DateGroup::Overdue),
        today: if new_format {
            [
                DateGroup::InProgress,
                DateGroup::LaterToday,
                DateGroup::Today,
            ]
            .into_iter()
            .flat_map(|g| take(&today_view, g))
            .collect()
        } else {
            take(&next, DateGroup::Today)
        },
        completed_today: take(&done, DateGroup::CompletedOn(today)),
        tomorrow: take(&next, DateGroup::Tomorrow),
        day_after: take(&next, DateGroup::DayAfterTomorrow),
        upcoming: [
            DateGroup::Next7Days,
            DateGroup::Next2Weeks,
            DateGroup::Next30Days,
            DateGroup::Future,
        ]
        .into_iter()
        .map(|g| (g, take(&all, g)))
        .collect(),
    }
}

/// The dashboard's sections. A task shows once: completed today wins over overdue, overdue
/// over a day, a day over upcoming. Upcoming keeps All's order, only open tasks due after the
/// day after tomorrow, at most [`UPCOMING_CAP`]. The three day sections are always present;
/// the others only with rows.
pub(crate) fn merge_dashboard(parts: DashboardParts, today: NaiveDate) -> Vec<ViewSection> {
    let mut seen = std::collections::HashSet::new();
    let mut claim = |rows: Vec<ViewRow>| -> Vec<ViewRow> {
        rows.into_iter()
            .filter(|r| seen.insert(r.uid.clone()))
            .collect()
    };
    let completed = claim(parts.completed_today);
    let overdue = claim(parts.overdue);
    let day = claim(parts.today);
    let tomorrow = claim(parts.tomorrow);
    let day_after = claim(parts.day_after);
    let horizon = today + chrono::Days::new(2);
    let mut left = UPCOMING_CAP;
    let upcoming: Vec<_> = parts
        .upcoming
        .into_iter()
        .map(|(g, rows)| {
            let rows = rows
                .into_iter()
                .filter(|r| !r.completed && r.due_date.is_some_and(|d| d > horizon))
                .collect();
            let mut rows = claim(rows);
            rows.truncate(left);
            left -= rows.len();
            (g, rows)
        })
        .collect();

    let section = |g: DateGroup, rows: Vec<ViewRow>| ViewSection {
        group: SectionKey::from(g),
        date: match g {
            DateGroup::CompletedOn(d) => Some(d),
            _ => None,
        },
        label: group_label(g, today),
        rows,
    };
    let mut out = Vec::new();
    if !overdue.is_empty() {
        out.push(section(DateGroup::Overdue, overdue));
    }
    out.push(section(DateGroup::Today, day));
    if !completed.is_empty() {
        out.push(section(DateGroup::CompletedOn(today), completed));
    }
    out.push(section(DateGroup::Tomorrow, tomorrow));
    out.push(section(DateGroup::DayAfterTomorrow, day_after));
    out.extend(
        upcoming
            .into_iter()
            .filter(|(_, rows)| !rows.is_empty())
            .map(|(g, rows)| section(g, rows)),
    );
    out
}

/// The open tasks in the dashboard's overdue and day sections; upcoming ones are not counted.
fn dashboard_open_count(sections: &[ViewSection]) -> usize {
    sections
        .iter()
        .filter(|s| {
            matches!(
                s.group,
                SectionKey::Overdue
                    | SectionKey::Today
                    | SectionKey::Tomorrow
                    | SectionKey::DayAfterTomorrow
            )
        })
        .flat_map(|s| &s.rows)
        .filter(|r| !r.completed)
        .count()
}

/// The sync and reminders summaries a phone shows, from the published status.
pub(crate) fn status_summaries(
    shared: &Arc<Shared>,
    snap: &Snapshot,
    now: DateTime<FixedOffset>,
) -> (Option<SyncSummary>, Option<RemindersSummary>) {
    let status = shared.publisher.status();
    let reminders = status
        .as_ref()
        .and_then(|s| s.notifier_error.clone())
        .map(|error| RemindersSummary { error });
    let sync = status.and_then(|s| {
        let conflicts = s.conflicts;
        s.sync
            .map(|v| summary(&v, conflicts, now, &|id: &str| list_name(snap, id)))
    });
    (sync, reminders)
}

/// A list's display name, falling back to its id.
pub(crate) fn list_name(snap: &Snapshot, id: &str) -> String {
    snap.collections
        .iter()
        .find(|c| c.id == id)
        .map(|c| c.display_name.clone().unwrap_or_else(|| c.id.clone()))
        .unwrap_or_else(|| id.to_string())
}

/// A list's colour as `#rrggbb`.
pub(crate) fn list_color(snap: &Snapshot, id: &str) -> Option<String> {
    snap.collections
        .iter()
        .find(|c| c.id == id)
        .and_then(|c| c.color)
        .map(|(r, g, b)| format!("#{r:02x}{g:02x}{b:02x}"))
}

/// The sidebar, finished: names and counts at the daemon's clock, each view as the params
/// that open it.
pub fn list(shared: &Arc<Shared>) -> Result<Value, RpcError> {
    let (revision, published) = shared.publisher.current();
    let snap = &published.snap;
    let now = shared.clock.now().with_timezone(&snap.tz());
    let inbox = inbox_list(snap);
    let entries = sidebar(snap)
        .into_iter()
        .map(|e| match e {
            SidebarEntry::Heading(heading) => ViewsEntry::Heading { heading },
            SidebarEntry::Item(v) => {
                let c = counts(snap, &v, now);
                let (params, color) = match &v {
                    View::List(id) if Some(id) == inbox.as_ref() => (
                        ViewsGetParams {
                            view: ViewName::Inbox,
                            list: None,
                        },
                        list_color(snap, id),
                    ),
                    View::List(id) => (
                        ViewsGetParams {
                            view: ViewName::List,
                            list: Some(id.clone()),
                        },
                        list_color(snap, id),
                    ),
                    View::Today => (
                        ViewsGetParams {
                            view: ViewName::Today,
                            list: None,
                        },
                        None,
                    ),
                    View::All => (
                        ViewsGetParams {
                            view: ViewName::All,
                            list: None,
                        },
                        None,
                    ),
                    View::Scheduled => (
                        ViewsGetParams {
                            view: ViewName::Scheduled,
                            list: None,
                        },
                        None,
                    ),
                    View::Done => (
                        ViewsGetParams {
                            view: ViewName::Done,
                            list: None,
                        },
                        None,
                    ),
                    View::Next3Days => (
                        ViewsGetParams {
                            view: ViewName::Next3Days,
                            list: None,
                        },
                        None,
                    ),
                };
                ViewsEntry::View(ViewsListItem {
                    view: params,
                    name: view_name(snap, &v),
                    color,
                    open_count: c.total,
                    due_count: c.due_or_overdue,
                })
            }
        })
        .collect();
    serde_json::to_value(ViewsListResult {
        epoch: shared.epoch.clone(),
        revision,
        now: now.fixed_offset(),
        today: now.date_naive(),
        entries,
    })
    .map_err(internal)
}

/// The calendar day of a date value in the clock's timezone.
fn day_in(d: &IcalDateTime, now: DateTime<Tz>) -> NaiveDate {
    match d.resolve(now.timezone()).0 {
        IcalResolved::Date(day) => day,
        IcalResolved::Instant(i) => i.with_timezone(&now.timezone()).date_naive(),
    }
}

/// Whether a start is still ahead at `now`: a later day for a date, a later moment for a time.
fn start_ahead(d: &IcalDateTime, now: DateTime<Tz>) -> bool {
    match d.resolve(now.timezone()).0 {
        IcalResolved::Date(day) => day > now.date_naive(),
        IcalResolved::Instant(i) => i > now.with_timezone(&Utc),
    }
}

/// `(overdue, due_today)` for task `idx` at `now`.
pub(crate) fn due_flags(snap: &Snapshot, idx: usize, now: DateTime<Tz>) -> (bool, bool) {
    let t = &snap.tasks[idx];
    let today = now.date_naive();
    (
        t.status == Status::Open && date_group(snap, idx, now, false) == DateGroup::Overdue,
        t.due.as_ref().is_some_and(|d| day_in(d, now) == today),
    )
}

fn row(
    snap: &Snapshot,
    r: &Row,
    at: DateTime<Utc>,
    conflicts: &std::collections::HashSet<String>,
    list_name: &dyn Fn(&str) -> String,
) -> ViewRow {
    let t: &Task = &snap.tasks[r.task];
    let now = at.with_timezone(&snap.tz());
    let (overdue, due_today) = due_flags(snap, r.task, now);
    let color = list_color(snap, &t.collection);
    let new_format = snap.storage_format() == StorageFormat::New;
    ViewRow {
        uid: t.uid.clone(),
        title: t.summary.clone(),
        depth: r.depth,
        parent: r.parent_hint.map(|p| RowParent {
            uid: snap.tasks[p].uid.clone(),
            title: snap.tasks[p].summary.clone(),
        }),
        due: t
            .due
            .as_ref()
            .map(|d| twydo_core::format::relative_date(d, now)),
        due_date: t.due.as_ref().map(|d| day_in(d, now)),
        start: t
            .start
            .as_ref()
            .filter(|s| start_ahead(s, now))
            .map(|s| twydo_core::format::relative_date(s, now)),
        overdue,
        due_today,
        completed: t.status != Status::Open,
        note: t.description.clone(),
        kind: t.kind,
        repeats: t.rrule.is_some(),
        list: RowList {
            id: t.collection.clone(),
            name: list_name(&t.collection),
            color,
        },
        pending: snap.is_pending(r.task),
        conflict: conflicts.contains(&t.uid),
        subtasks: new_format
            .then(|| details::subtask_count(snap, r.task))
            .flatten()
            .map(|(done, total)| SubtaskCount {
                done: done as u32,
                total: total as u32,
            }),
        starts: t
            .start
            .as_ref()
            .filter(|s| new_format && t.due.is_some() && start_ahead(s, now))
            .map(|s| twydo_core::format::relative_date(s, now)),
        family: snap.family(r.task),
        blocked: t.blocked.clone().filter(|_| new_format),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use twydo_core::model::TaskKind;

    fn d(day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(2026, 11, day).unwrap()
    }

    fn vr(uid: &str, due: Option<NaiveDate>) -> ViewRow {
        ViewRow {
            uid: uid.into(),
            title: format!("Task {uid}"),
            depth: 0,
            parent: None,
            due: None,
            due_date: due,
            start: None,
            overdue: false,
            due_today: false,
            completed: false,
            note: None,
            kind: TaskKind::Task,
            repeats: false,
            list: RowList {
                id: "inbox".into(),
                name: "Inbox".into(),
                color: None,
            },
            pending: false,
            conflict: false,
            subtasks: None,
            starts: None,
            family: None,
            blocked: None,
        }
    }

    fn done(uid: &str) -> ViewRow {
        ViewRow {
            completed: true,
            ..vr(uid, Some(d(17)))
        }
    }

    fn parts() -> DashboardParts {
        DashboardParts {
            overdue: vec![],
            today: vec![],
            completed_today: vec![],
            tomorrow: vec![],
            day_after: vec![],
            upcoming: vec![],
        }
    }

    fn keys(s: &[ViewSection]) -> Vec<SectionKey> {
        s.iter().map(|s| s.group).collect()
    }

    fn uids_in(s: &[ViewSection], key: SectionKey) -> Vec<String> {
        s.iter()
            .filter(|s| s.group == key)
            .flat_map(|s| s.rows.iter().map(|r| r.uid.clone()))
            .collect()
    }

    #[test]
    fn merge_prefers_completed_then_overdue_then_day() {
        let mut p = parts();
        p.completed_today = vec![done("x")];
        p.overdue = vec![vr("x", Some(d(16))), vr("y", Some(d(15)))];
        p.today = vec![vr("x", Some(d(17)))];
        p.tomorrow = vec![vr("y", Some(d(18)))];
        p.upcoming = vec![(DateGroup::Next7Days, vec![vr("x", Some(d(21)))])];
        let s = merge_dashboard(p, d(17));
        assert_eq!(uids_in(&s, SectionKey::Completed), vec!["x"]);
        assert_eq!(uids_in(&s, SectionKey::Overdue), vec!["y"]);
        assert!(uids_in(&s, SectionKey::Today).is_empty());
        assert!(uids_in(&s, SectionKey::Tomorrow).is_empty());
        assert!(uids_in(&s, SectionKey::Next7Days).is_empty());
        let all: Vec<_> = s.iter().flat_map(|s| &s.rows).collect();
        assert_eq!(all.len(), 2);
        let completed = s.iter().find(|s| s.group == SectionKey::Completed).unwrap();
        assert_eq!(completed.date, Some(d(17)));
        assert!(completed.rows[0].completed);
    }

    #[test]
    fn merge_keeps_empty_day_sections() {
        let s = merge_dashboard(parts(), d(17));
        assert_eq!(
            keys(&s),
            vec![
                SectionKey::Today,
                SectionKey::Tomorrow,
                SectionKey::DayAfterTomorrow
            ]
        );
        assert!(s.iter().all(|s| s.rows.is_empty()));
        assert_eq!(s[0].label, group_label(DateGroup::Today, d(17)));

        let mut p = parts();
        p.overdue = vec![vr("o", Some(d(16)))];
        p.completed_today = vec![done("c")];
        p.upcoming = vec![
            (DateGroup::Next7Days, vec![vr("u", Some(d(21)))]),
            (DateGroup::Next2Weeks, vec![]),
        ];
        let s = merge_dashboard(p, d(17));
        assert_eq!(
            keys(&s),
            vec![
                SectionKey::Overdue,
                SectionKey::Today,
                SectionKey::Completed,
                SectionKey::Tomorrow,
                SectionKey::DayAfterTomorrow,
                SectionKey::Next7Days
            ]
        );
        assert_eq!(s[5].label, group_label(DateGroup::Next7Days, d(17)));
    }

    #[test]
    fn merge_caps_upcoming_at_ten_in_input_order() {
        let mut p = parts();
        // Deliberately not in date order: the input order wins.
        let first: Vec<_> = (0..7)
            .map(|i| vr(&format!("a{i}"), Some(d(29 - i))))
            .collect();
        let second: Vec<_> = (0..6).map(|i| vr(&format!("b{i}"), Some(d(21)))).collect();
        p.upcoming = vec![
            (DateGroup::Next7Days, first),
            (DateGroup::Next2Weeks, second),
            (DateGroup::Future, vec![vr("f", Some(d(30)))]),
        ];
        let s = merge_dashboard(p, d(17));
        let up: Vec<String> = s
            .iter()
            .filter(|s| {
                !matches!(
                    s.group,
                    SectionKey::Today | SectionKey::Tomorrow | SectionKey::DayAfterTomorrow
                )
            })
            .flat_map(|s| s.rows.iter().map(|r| r.uid.clone()))
            .collect();
        let want: Vec<String> = (0..7)
            .map(|i| format!("a{i}"))
            .chain((0..3).map(|i| format!("b{i}")))
            .collect();
        assert_eq!(up, want);
        assert!(!keys(&s).contains(&SectionKey::Future));
    }

    #[test]
    fn merge_drops_upcoming_due_within_two_days_or_undated() {
        let mut p = parts();
        p.upcoming = vec![(
            DateGroup::Future,
            vec![
                vr("undated", None),
                vr("today", Some(d(17))),
                vr("plus2", Some(d(19))),
                vr("plus3", Some(d(20))),
                ViewRow {
                    completed: true,
                    ..vr("closed", Some(d(25)))
                },
            ],
        )];
        let s = merge_dashboard(p, d(17));
        assert_eq!(uids_in(&s, SectionKey::Future), vec!["plus3"]);
    }
}
