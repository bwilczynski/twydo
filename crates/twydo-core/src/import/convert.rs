//! Conversion of one classified resource to the new format (design section 11, step 3). Every
//! edit goes through the lossless iCalendar layer, so a line conversion does not touch keeps
//! its bytes; [`super::verify`] proves it.

use std::cell::Cell;
use std::collections::{BTreeMap, HashMap};
use std::path::Path;

use chrono::{Datelike, NaiveDate};
use chrono_tz::Tz;

use super::classify::{Class, Classified, on_cycle, rule_for};
use super::snapshot::SourceSnapshot;
use super::{ImportError, ResourceKey};
use crate::config::StorageFormat;
use crate::edit::own::{PRODID, fit_until, is_before, reconcile_form, rule_text};
use crate::edit::set_date_prop;
use crate::ical::value::{IcalDateTime, escape_text, parse_date_time};
use crate::ical::{self, Component, Param, Property};
use crate::legacy;
use crate::legacy::{End, Freq, RRule};
use crate::model::{Task, Trigger};
use crate::recur;
use crate::remind::{Cause, timed_in};

/// What conversion does with a task's start (the design's section 4 table).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StartOutcome {
    /// The start is written as it is.
    Keep,
    /// The start is rewritten to this value, with the note to record (if any).
    Write(IcalDateTime, Option<String>),
    /// The start is dropped; `was` describes what it was.
    Drop { was: String },
    /// The start cannot be written in the due's form: the resource stays read-only.
    Unrepresentable(String),
}

/// A date value as the report shows it.
/// A property as it was written: its name, parameters and value.
fn written_line(p: &Property) -> String {
    let mut line = p.name.clone();
    for param in &p.params {
        line.push(';');
        line.push_str(&param.name);
        line.push('=');
        line.push_str(&param.values.join(","));
    }
    line.push(':');
    line.push_str(p.value.trim());
    line
}

pub(crate) fn describe(v: &IcalDateTime) -> String {
    match v {
        IcalDateTime::Date(d) => d.format("%Y-%m-%d").to_string(),
        IcalDateTime::Floating(n) => n.format("%Y-%m-%d %H:%M").to_string(),
        IcalDateTime::Utc(t) => format!("{} UTC", t.format("%Y-%m-%d %H:%M")),
        IcalDateTime::Zoned { local, tzid } => {
            format!("{} {tzid}", local.format("%Y-%m-%d %H:%M"))
        }
    }
}

/// The VTODO's `DTSTART` as written.
pub(crate) fn raw_dtstart(todo: &Component) -> Option<IcalDateTime> {
    parse_date_time(todo.prop("DTSTART")?).ok()
}

/// The fate of `t`'s start; `raw_dtstart` is the `DTSTART` as written in the file. The task's
/// start is the legacy reading (JSON `StartDate` wins over `DTSTART`).
pub(crate) fn start_outcome(t: &Task, raw_dtstart: Option<&IcalDateTime>, tz: Tz) -> StartOutcome {
    let Some(start) = t.start.as_ref() else {
        // No start in the 2Do reading: a `DTSTART` is 2Do's copy of the due.
        // Empty `was`: exactly 2Do's copy of the due. Any other value is reported.
        return match raw_dtstart {
            Some(r) if t.due.as_ref() == Some(r) => StartOutcome::Drop { was: String::new() },
            Some(r) => StartOutcome::Drop { was: describe(r) },
            None => StartOutcome::Keep,
        };
    };
    let Some(due) = t.due.as_ref() else {
        return if raw_dtstart == Some(start) {
            StartOutcome::Keep
        } else {
            StartOutcome::Write(start.clone(), None)
        };
    };
    let mut notes = Vec::new();
    let out = match reconcile_form(start, due, tz, &mut notes) {
        Ok(out) => out,
        // A native start the due's form cannot express (an ambiguous local time) that is
        // already before the due as it stands: the new reader accepts the file unchanged.
        Err(_) if raw_dtstart == Some(start) && is_before(start, due, tz).is_ok_and(|b| b) => {
            return StartOutcome::Keep;
        }
        Err(e) => return StartOutcome::Unrepresentable(e.to_string()),
    };
    match is_before(&out, due, tz) {
        Ok(true) => {}
        Ok(false) => {
            return StartOutcome::Drop {
                was: describe(start),
            };
        }
        Err(e) => return StartOutcome::Unrepresentable(e.to_string()),
    }
    if notes.is_empty() && raw_dtstart == Some(&out) {
        StartOutcome::Keep
    } else {
        let note = (!notes.is_empty()).then(|| {
            notes
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join(" ")
        });
        StartOutcome::Write(out, note)
    }
}

/// The repeat rule a converted task carries and what was done to it.
#[derive(Debug, Clone)]
pub(crate) struct RepeatPlan {
    pub rule: RRule,
    pub original: RRule,
    pub until_fitted: bool,
    pub drifted28: bool,
}

/// The rule to write for `t` (see [`rule_for`]) with its `UNTIL` fitted to the anchor the
/// converted task has, or why that cannot be done.
pub(crate) fn repeat_plan(t: &Task, outcome: &StartOutcome) -> Result<Option<RepeatPlan>, String> {
    let Some(rule) = rule_for(t, t.from_completion)? else {
        return Ok(None);
    };
    let raw = t.rrule.as_deref().unwrap_or_default();
    let original = recur::parse_strict(raw).map_err(|e| e.to_string())?;
    let new_start = match outcome {
        StartOutcome::Write(v, _) => Some(v.clone()),
        StartOutcome::Drop { .. } => None,
        _ => t.start.clone(),
    };
    let anchor = t.due.clone().or(new_start);
    let old_anchor = t.due.clone().or_else(|| t.start.clone());
    let mut notes = Vec::new();
    let mut fitted = match &anchor {
        Some(a) => {
            fit_until(rule, a, old_anchor.as_ref(), &mut notes).map_err(|e| e.to_string())?
        }
        None => rule,
    };
    // Legacy compares an `UNTIL` by its date only, so the last occurrence on the named day
    // survives whatever time of day the end carried. On a timed anchor the end becomes the end
    // of that day, in the anchor's form.
    if let (Some(a), End::Until(u)) = (&anchor, &original.end)
        && notes.is_empty()
        && !matches!(a, IcalDateTime::Date(_))
    {
        let day = match u {
            IcalDateTime::Date(d) => *d,
            IcalDateTime::Floating(n) => n.date(),
            IcalDateTime::Utc(t) => t.date_naive(),
            IcalDateTime::Zoned { local, .. } => local.date(),
        };
        let end = end_of_day_in(a, day).map_err(|e| e.to_string())?;
        if fitted.end != End::Until(end.clone()) {
            fitted.end = End::Until(end);
            notes.push(crate::edit::own::Notice::UntilConverted);
        }
    }
    let plain = original.by_day.is_empty()
        && original.by_month_day.is_empty()
        && original.by_month.is_empty()
        && original.by_set_pos.is_empty();
    let on_28 = old_anchor.as_ref().is_some_and(|a| day_of(a) == 28);
    Ok(Some(RepeatPlan {
        rule: fitted,
        original: original.clone(),
        until_fitted: !notes.is_empty(),
        drifted28: plain && original.freq == Freq::Monthly && !t.from_completion && on_28,
    }))
}

/// The end of `day` (23:59:59) in the form of `anchor`.
fn end_of_day_in(anchor: &IcalDateTime, day: NaiveDate) -> Result<IcalDateTime, recur::RecurError> {
    let end = day.and_hms_opt(23, 59, 59).unwrap_or_default();
    Ok(match anchor {
        IcalDateTime::Date(_) => IcalDateTime::Date(day),
        IcalDateTime::Floating(_) => IcalDateTime::Floating(end),
        IcalDateTime::Utc(_) => IcalDateTime::Utc(end.and_utc()),
        IcalDateTime::Zoned { tzid, .. } => {
            IcalDateTime::Utc(recur::instant(&IcalDateTime::Zoned {
                local: end,
                tzid: tzid.clone(),
            })?)
        }
    })
}

fn day_of(v: &IcalDateTime) -> u32 {
    let d: NaiveDate = match v {
        IcalDateTime::Date(d) => *d,
        IcalDateTime::Floating(n) => n.date(),
        IcalDateTime::Utc(t) => t.date_naive(),
        IcalDateTime::Zoned { local, .. } => local.date(),
    };
    d.day()
}

/// One thing conversion changed in a task, for the report and for the byte check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Change {
    /// `DTSTART` written in the due's form (the notice to show, if any).
    StartWritten(Option<String>),
    /// `DTSTART` removed; `was` is the start that went (empty: 2Do's copy of the due).
    StartDropped {
        was: String,
    },
    /// A relative trigger now counts from the due (`RELATED=END`).
    AlertRelatedEnd {
        index: usize,
    },
    /// A nominal-day trigger rewritten with the same total as hours.
    AlertElapsed {
        index: usize,
        was: String,
        now: String,
    },
    /// A zero-offset automatic alarm the due-time notification replaces.
    AutoAlarmRemoved {
        index: usize,
    },
    /// A checklist item lost its dates and alerts (the values removed).
    ItemDatesRemoved {
        due: Option<String>,
        start: Option<String>,
        alerts: Vec<String>,
    },
    /// The lines a checklist item lost, as they were written (`DUE`, `DTSTART`, each alarm's
    /// `TRIGGER`), including values the 2Do reading does not interpret.
    ItemLinesRemoved(Vec<String>),
    RepeatFrom,
    /// A monthly or yearly rule got the day written into it.
    DayWritten {
        from: String,
        to: String,
    },
    UntilFitted,
    /// A monthly rule on the 28th: the original day cannot be told.
    Drifted28,
    Order(i64),
    CopyOf(String),
    HistoryWithoutSeries,
    Parent(String),
    /// A grandchild became a child of the top task; `was` is its previous parent.
    Flattened {
        was: String,
    },
}

/// What conversion decided for a task's `DTSTART`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum StartExpect {
    /// Not touched.
    #[default]
    Unchanged,
    /// The line is gone.
    Gone,
    /// The line holds this value.
    Is(IcalDateTime),
}

/// What one converted trigger must read as.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AlertExpect {
    /// `RELATED=END` is added (replacing any `RELATED`).
    pub end: bool,
    /// The trigger's value text, when it was rewritten.
    pub value: Option<String>,
}

/// The values conversion decided on, recorded independently of the bytes so the byte check can
/// compare each rewritten line with exactly what it was meant to become.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Expect {
    pub start: StartExpect,
    /// The repeat rule the file must carry (`None`: the task does not repeat).
    pub rule: Option<RRule>,
    pub repeat_from: bool,
    /// The exact value text of `X-TWYDO-COPY-OF`.
    pub copy_of: Option<String>,
    /// The parent link's target and whether `RELTYPE=PARENT` is added.
    pub parent: Option<String>,
    pub order: Option<i64>,
    /// The edited triggers, by alarm index.
    pub alerts: BTreeMap<usize, AlertExpect>,
}

/// A converted resource: its new bytes and what changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConvertedTask {
    pub key: ResourceKey,
    pub uid: String,
    pub bytes: Vec<u8>,
    pub changes: Vec<Change>,
    pub expect: Expect,
}

fn refused(key: &ResourceKey, why: impl std::fmt::Display) -> ImportError {
    ImportError::Refused(format!("{key}: {why}"))
}

/// A trigger's total as a duration in hours, minutes and seconds only.
fn hours_text(secs: i64) -> String {
    let (h, m, s) = (secs.abs() / 3600, secs.abs() % 3600 / 60, secs.abs() % 60);
    let mut out = String::from(if secs < 0 { "-PT" } else { "PT" });
    if h > 0 {
        out.push_str(&format!("{h}H"));
    }
    if m > 0 {
        out.push_str(&format!("{m}M"));
    }
    if s > 0 || (h == 0 && m == 0) {
        out.push_str(&format!("{s}S"));
    }
    out
}

fn is_parent_link(p: &Property) -> bool {
    p.name == "RELATED-TO"
        && p.param("RELTYPE")
            .is_none_or(|r| r.eq_ignore_ascii_case("PARENT"))
}

/// What a completed task's series identity says.
enum Series {
    NotACopy,
    Live(String),
    None,
}

fn series_of(t: &Task, tasks: &[Task]) -> Series {
    use crate::model::Status;
    if t.status != Status::Completed || t.rrule.is_some() {
        return Series::NotACopy;
    }
    let Some(id) = legacy::series_id(t).filter(|id| *id != t.uid) else {
        return Series::NotACopy;
    };
    if let Some(o) = tasks.iter().find(|o| o.uid == id) {
        return Series::Live(o.uid.clone());
    }
    let mut live = tasks
        .iter()
        .filter(|o| o.rrule.is_some() && legacy::series_id(o).as_deref() == Some(id.as_str()));
    match (live.next(), live.next()) {
        (Some(o), None) => Series::Live(o.uid.clone()),
        _ => Series::None,
    }
}

fn strip_2do(c: &mut Component) {
    c.remove_props_where(|p| p.name.starts_with("X-2DOAPP-"));
    for child in &mut c.children {
        strip_2do(child);
    }
}

/// The renumbering of each converted subtask (design call 12), by task index.
fn family_orders(c: &Classified, tz: Tz, by_uid: &HashMap<&str, usize>) -> BTreeMap<usize, i64> {
    let tasks = &c.legacy.tasks;
    let converted: std::collections::BTreeSet<usize> = c
        .task_of
        .iter()
        .filter(|(k, _)| c.classes.get(*k) == Some(&Class::Converted))
        .map(|(_, &i)| i)
        .collect();
    let mut kids: HashMap<usize, Vec<usize>> = HashMap::new();
    let mut roots = Vec::new();
    for (i, t) in tasks.iter().enumerate() {
        match t.parent.as_deref().and_then(|p| by_uid.get(p)) {
            Some(&p) => kids.entry(p).or_default().push(i),
            None => roots.push(i),
        }
    }
    for v in kids.values_mut() {
        v.sort_by(|&a, &b| crate::views::compare_items(&c.legacy, tz, a, b));
    }
    let mut orders = BTreeMap::new();
    for root in roots {
        let mut level = kids.get(&root).cloned().unwrap_or_default();
        let mut seen = std::collections::BTreeSet::new();
        let mut n = 0;
        while !level.is_empty() {
            let mut next = Vec::new();
            for &i in &level {
                if converted.contains(&i) {
                    n += 1;
                    orders.insert(i, n);
                }
                if seen.insert(i) {
                    next.extend(kids.get(&i).cloned().unwrap_or_default());
                }
            }
            level = next;
        }
    }
    orders
}

/// Converts every `Converted` resource of `c`.
pub fn convert(
    c: &Classified,
    snap: &SourceSnapshot,
    dir: &Path,
    tz: Tz,
) -> Result<Vec<ConvertedTask>, ImportError> {
    let tasks = &c.legacy.tasks;
    let mut by_uid: HashMap<&str, usize> = HashMap::new();
    for (i, t) in tasks.iter().enumerate() {
        by_uid.entry(t.uid.as_str()).or_insert(i);
    }
    let orders = family_orders(c, tz, &by_uid);
    let mut out = Vec::new();
    for (key, class) in &c.classes {
        if *class != Class::Converted {
            continue;
        }
        let idx = *c
            .task_of
            .get(key)
            .ok_or_else(|| refused(key, "no task was read from this resource"))?;
        let body = snap.body(dir, key)?;
        out.push(convert_one(key, &body, idx, c, &by_uid, &orders, tz)?);
    }
    Ok(out)
}

fn convert_one(
    key: &ResourceKey,
    body: &[u8],
    idx: usize,
    c: &Classified,
    by_uid: &HashMap<&str, usize>,
    orders: &BTreeMap<usize, i64>,
    tz: Tz,
) -> Result<ConvertedTask, ImportError> {
    let tasks = &c.legacy.tasks;
    let task = &tasks[idx];
    let mut cal = ical::parse(body).map_err(|e| refused(key, e))?;
    let mut changes: Vec<Change> = Vec::new();
    let mut expect = Expect::default();

    // 1. PRODID
    match cal.root.prop_mut("PRODID") {
        Some(p) => {
            if p.value != PRODID {
                p.set_value(PRODID);
            }
        }
        None => cal
            .root
            .insert_prop(Property::new("PRODID", Vec::new(), PRODID), Some("VERSION")),
    }
    let todo = cal
        .root
        .children
        .iter_mut()
        .find(|c| c.name == "VTODO")
        .ok_or_else(|| refused(key, "no VTODO"))?;

    let parent_idx = |i: usize| {
        tasks[i]
            .parent
            .as_deref()
            .and_then(|p| by_uid.get(p).copied())
    };
    let parent_of: HashMap<&str, &str> = tasks
        .iter()
        .filter_map(|t| Some((t.uid.as_str(), t.parent.as_deref()?)))
        .collect();
    let direct_parent = parent_idx(idx);
    let is_item = direct_parent.is_some_and(|p| legacy::is_checklist(&tasks[p]));
    let outcome = if is_item {
        StartOutcome::Keep
    } else {
        start_outcome(task, raw_dtstart(todo).as_ref(), tz)
    };

    if is_item {
        // 4. A checklist item has no dates and no alerts.
        let alerts: Vec<String> = todo
            .children_named("VALARM")
            .map(|a| {
                a.prop("TRIGGER")
                    .map_or_else(String::new, |p| p.value.trim().to_string())
            })
            .collect();
        let mut lines: Vec<String> = ["DUE", "DTSTART"]
            .into_iter()
            .flat_map(|n| todo.props_named(n).map(written_line).collect::<Vec<_>>())
            .collect();
        lines.extend(
            todo.children_named("VALARM")
                .filter_map(|a| a.prop("TRIGGER").map(written_line)),
        );
        let removed = todo.remove_props("DUE")
            + todo.remove_props("DTSTART")
            + todo.remove_children(|ch| ch.name == "VALARM");
        if removed > 0 {
            expect.start = StartExpect::Gone;
            changes.push(Change::ItemLinesRemoved(lines));
            changes.push(Change::ItemDatesRemoved {
                due: task.due.as_ref().map(describe),
                start: task.start.as_ref().map(describe),
                alerts,
            });
        }
    } else {
        // 2. Start
        match &outcome {
            StartOutcome::Keep => {}
            StartOutcome::Write(v, note) => {
                set_date_prop(todo, "DTSTART", v, &["DUE"]);
                expect.start = StartExpect::Is(v.clone());
                changes.push(Change::StartWritten(note.clone()));
            }
            StartOutcome::Drop { was } => {
                todo.remove_props("DTSTART");
                expect.start = StartExpect::Gone;
                changes.push(Change::StartDropped { was: was.clone() });
            }
            StartOutcome::Unrepresentable(why) => return Err(refused(key, why)),
        }

        // 3. Alerts, read as the converted task will be.
        let mut now_task = task.clone();
        match &outcome {
            StartOutcome::Write(v, _) => now_task.start = Some(v.clone()),
            StartOutcome::Drop { .. } => now_task.start = None,
            _ => {}
        }
        let mut to_end: Vec<usize> = Vec::new();
        let mut to_hours: Vec<(usize, i64)> = Vec::new();
        for (alarm, now) in task.alarms.iter().zip(now_task.alarms.iter_mut()) {
            let Trigger::Relative {
                offset,
                related_end,
            } = &alarm.trigger
            else {
                continue;
            };
            if !related_end && task.due.is_some() && !legacy::alert_counts_from_start(task, false) {
                to_end.push(alarm.index);
                now.trigger = Trigger::Relative {
                    offset: *offset,
                    related_end: true,
                };
            }
            if alarm.days != 0 {
                to_hours.push((alarm.index, offset.num_seconds()));
                now.days = 0;
            }
        }
        let timed = timed_in(&now_task, tz, StorageFormat::New);
        let mut remove: Vec<usize> = Vec::new();
        for (i, valarm) in todo.children_named("VALARM").enumerate() {
            if legacy::is_auto_alarm(valarm)
                && timed.iter().any(|t| {
                    t.causes.contains(&Cause::Due) && t.causes.contains(&Cause::Alert { index: i })
                })
            {
                remove.push(i);
            }
        }
        for (i, valarm) in todo.children_named_mut("VALARM").enumerate() {
            if remove.contains(&i) {
                continue;
            }
            let end = to_end.contains(&i);
            let hours = to_hours.iter().find(|(j, _)| *j == i).map(|(_, s)| *s);
            let Some(p) = valarm.prop_mut("TRIGGER") else {
                continue;
            };
            if end {
                let mut params: Vec<Param> = p
                    .params
                    .iter()
                    .filter(|q| q.name != "RELATED")
                    .cloned()
                    .collect();
                params.push(Param {
                    name: "RELATED".to_string(),
                    values: vec!["END".to_string()],
                });
                p.set_params(params);
                expect
                    .alerts
                    .entry(i)
                    .or_insert(AlertExpect {
                        end: false,
                        value: None,
                    })
                    .end = true;
                changes.push(Change::AlertRelatedEnd { index: i });
            }
            if let Some(secs) = hours {
                let was = p.value.trim().to_string();
                let now = hours_text(secs);
                p.set_value(&now);
                expect
                    .alerts
                    .entry(i)
                    .or_insert(AlertExpect {
                        end: false,
                        value: None,
                    })
                    .value = Some(now.clone());
                changes.push(Change::AlertElapsed { index: i, was, now });
            }
        }
        if !remove.is_empty() {
            let n = Cell::new(0usize);
            todo.remove_children(|ch| {
                if ch.name != "VALARM" {
                    return false;
                }
                let i = n.get();
                n.set(i + 1);
                remove.contains(&i)
            });
            changes.extend(
                remove
                    .iter()
                    .map(|&index| Change::AutoAlarmRemoved { index }),
            );
        }
    }

    // 5. Repeat from completion
    if task.from_completion && task.rrule.is_some() {
        todo.insert_prop(
            Property::new("X-TWYDO-REPEAT-FROM", Vec::new(), "COMPLETION"),
            Some("RRULE"),
        );
        changes.push(Change::RepeatFrom);
        expect.repeat_from = true;
    }

    // 6. Repeat rule
    match repeat_plan(task, &outcome) {
        Err(why) => return Err(refused(key, why)),
        Ok(None) => {}
        Ok(Some(plan)) => {
            expect.rule = Some(plan.rule.clone());
            let day_written = rule_for(task, task.from_completion)
                .ok()
                .flatten()
                .is_some_and(|r| r != plan.original);
            if plan.rule != plan.original
                && let Some(p) = todo.prop_mut("RRULE")
            {
                let from = p.value.trim().to_string();
                let to = rule_text(&plan.rule);
                p.set_value(&to);
                if day_written {
                    changes.push(Change::DayWritten { from, to });
                }
            }
            if plan.until_fitted {
                changes.push(Change::UntilFitted);
            }
            if plan.drifted28 {
                changes.push(Change::Drifted28);
            }
        }
    }

    // 7. Identity
    match series_of(task, tasks) {
        Series::NotACopy => {}
        Series::None => changes.push(Change::HistoryWithoutSeries),
        Series::Live(uid) => {
            // The reader takes a UID as written but reads this link as TEXT, so the UID text
            // goes in escaped and reads back as itself.
            let value = escape_text(&uid);
            todo.insert_prop(
                Property::new("X-TWYDO-COPY-OF", Vec::new(), &value),
                Some("STATUS"),
            );
            expect.copy_of = Some(value);
            changes.push(Change::CopyOf(uid));
        }
    }
    if let Some(p) = direct_parent {
        // The top of the family: up through parents in this list, stopping at a parent on a
        // cycle (the new reader clears a cycle member's parent, so a child of one stays put).
        let on_cycle_uid = |i: usize| on_cycle(tasks[i].uid.as_str(), &parent_of);
        let mut top = p;
        let mut seen = std::collections::BTreeSet::from([idx, p]);
        while !on_cycle_uid(top)
            && let Some(pp) = parent_idx(top)
            && tasks[pp].collection == task.collection
            && !on_cycle_uid(pp)
            && seen.insert(pp)
        {
            top = pp;
        }
        let want = tasks[top].uid.clone();
        if let Some(link) = todo.props.iter_mut().find(|q| is_parent_link(q))
            && !on_cycle_uid(p)
        {
            let typed = link
                .param("RELTYPE")
                .is_some_and(|r| r.eq_ignore_ascii_case("PARENT"));
            if link.value.trim() != want || !typed {
                if !typed {
                    let mut params = link.params.clone();
                    params.push(Param {
                        name: "RELTYPE".to_string(),
                        values: vec!["PARENT".to_string()],
                    });
                    link.set_params(params);
                }
                link.set_value(&want);
                expect.parent = Some(want.clone());
                changes.push(Change::Parent(want.clone()));
            }
        }
        if top != p {
            changes.push(Change::Flattened {
                was: tasks[p].uid.clone(),
            });
        }
    }

    // 8. Order
    if let Some(&n) = orders.get(&idx) {
        todo.insert_prop(
            Property::new("X-TWYDO-ORDER", Vec::new(), &n.to_string()),
            Some("RELATED-TO"),
        );
        expect.order = Some(n);
        changes.push(Change::Order(n));
    }

    // 9. No 2Do property survives
    strip_2do(&mut cal.root);

    Ok(ConvertedTask {
        key: key.clone(),
        uid: task.uid.clone(),
        bytes: ical::serialize(&cal),
        changes,
        expect,
    })
}
