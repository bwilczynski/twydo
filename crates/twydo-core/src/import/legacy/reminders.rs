//! Legacy delivery and morning digest selection for the import comparison.

use chrono::{DateTime, NaiveDate, Utc};
use chrono_tz::Tz;

use super::{Snapshot, Task, Trigger};
use crate::ical::value::IcalDateTime;
use crate::model::Status;
use crate::remind::{Cause, Timed, instant, local_instant, title_of};

pub(in crate::import) fn eligible(snap: &Snapshot, idx: usize) -> bool {
    let prefs = snap.prefs(idx);
    snap.tasks[idx].status == Status::Open && !prefs.hidden && !prefs.archived && !snap.is_item(idx)
}

pub(in crate::import) fn timed(task: &Task, tz: Tz) -> Vec<Timed> {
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
            } => task
                .alert_anchor(*related_end)
                .and_then(|a| instant(a, tz).checked_add_signed(*offset)),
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

pub(in crate::import) fn digest_members(snap: &Snapshot, today: NaiveDate, tz: Tz) -> Vec<String> {
    let morning = local_instant(today.and_time(snap.config.morning_time), tz);
    let mut members: Vec<_> = snap
        .tasks
        .iter()
        .enumerate()
        .filter_map(|(i, task)| {
            let due = task.due.as_ref()?;
            if !eligible(snap, i) {
                return None;
            }
            let at = instant(due, tz);
            let overdue = match due {
                IcalDateTime::Date(d) if *d == today => false,
                IcalDateTime::Date(d) if *d < today => true,
                IcalDateTime::Date(_) => return None,
                _ if at < morning => true,
                _ => return None,
            };
            Some((overdue, at, title_of(task), task.uid.clone()))
        })
        .collect();
    members.sort();
    members.into_iter().map(|(_, _, _, uid)| uid).collect()
}
