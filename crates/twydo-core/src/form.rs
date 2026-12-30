//! The edit form's model: one field per editable task property, the card's previews and the
//! one [`Op`] a save writes (see [`Form::save`]). Pure state, shared by the TUI card
//! (`tdo::form::EditForm` adds focus, keys and the discard question) and the daemon's
//! `tasks.form`.

mod fields;
mod names;
mod tags;

pub use fields::{CustomFields, FieldRow};
pub use names::NameHint;
pub use tags::TagDraft;

use crate::alertinput;
use crate::dateinput::{self, input_text, local_parts};
use crate::edit::alert::{ALERT_NEEDS_THE_DUE, NEEDS_DUE};
use crate::edit::own::{
    DROPS_THE_START_TIME, REMOVE_THE_REPEAT, frame_date, reconcile_start, start_beside, to_ical_due,
};
use crate::edit::{Change, Due, NewTask, Op, Placement};
use crate::ical::value::{IcalDateTime, format_date_time};
use crate::model::repeat::End;
use crate::model::{Alarm, AlertOffset, CustomAlert, Task, Trigger, repeat};
use crate::own::movable_rule;
use crate::recur::{self, DayEdit, parse_strict};
use crate::remind::{self, Cause};
use crate::repeatinput::{self, EXAMPLES, RepeatSpec};
use chrono::{DateTime, Duration, NaiveDate, Utc, Weekday};
use chrono_tz::Tz;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// The card's fields, in Tab order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Field {
    Title,
    List,
    Due,
    Start,
    Repeat,
    Alert,
    Notes,
}

impl Field {
    /// The field's format help (an example, then what it means), for fields typed in a
    /// grammar of their own.
    pub fn help(self) -> Option<&'static [(&'static str, &'static str)]> {
        match self {
            Field::Due | Field::Start => Some(dateinput::HELP),
            Field::Repeat => Some(repeatinput::HELP),
            Field::Alert => Some(alertinput::HELP),
            _ => None,
        }
    }

    /// The field's name in messages, lower case.
    pub fn name(self) -> &'static str {
        match self {
            Field::Title => "title",
            Field::List => "list",
            Field::Due => "due",
            Field::Start => "start",
            Field::Repeat => "repeat",
            Field::Alert => "alert",
            Field::Notes => "notes",
        }
    }
}

/// What [`Form::rebase`] reports besides the card. The built-in fields are listed in Tab order,
/// custom ones with removals first, then rows.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Rebased {
    /// Typed fields the saved version changed as well: saving replaces its value.
    pub overlap: Vec<Field>,
    /// Typed fields the saved version's card cannot take: their typing is lost.
    pub dropped: Vec<Field>,
    /// Custom fields changed here that the saved version changed or removed: saving replaces
    /// that.
    pub field_overlap: Vec<String>,
    /// Changes to custom fields the saved version cannot take, each as a sentence with what
    /// was typed: none of it is written.
    pub field_dropped: Vec<String>,
    /// What was typed for an occurrence that is completed by now: not carried.
    pub expired: Vec<String>,
}

/// What a form's text cannot show about where it started: the stored rule and alert exactly,
/// and whether the task has a parent. Two forms with equal starting
/// text can differ here (a rule with a timed end shows as an empty field). Opaque to clients:
/// they send it back unchanged.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct FormBasis {
    /// The stored `RRULE` value, with `;FROM-COMPLETION` appended when it repeats from the
    /// completion date; none without a rule.
    pub repeat: Option<String>,
    /// The stored alert: `none`, `at-due`, `<minutes>m` or `unsupported`.
    pub alert: String,
    /// Whether this task has a parent.
    pub is_subtask: bool,
    /// The stored series due of a moved occurrence, as `X-TWYDO-SERIES-DUE` carries it
    /// (`20261231`, `TZID=Europe/Warsaw:20261231T090000`); none unless the due was moved.
    pub series_due: Option<String>,
}

/// Why typing into Alert does nothing on a task whose alerts Twydo can't write back.
pub const ALERT_READ_ONLY: &str = "this task has alerts Twydo can't edit";

/// What [`Form::save`] returns when nothing would be written.
pub const NO_CHANGES: &str = "no changes";

/// Where a new task goes: built by the new row, which knows the view it was opened in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewTarget {
    pub collection: String,
    /// UID of the checklist or project the task becomes an item of.
    pub parent: Option<String>,
    /// Start with Due = today (a new task in Today).
    pub due_today: bool,
}

/// The text of every field, as typed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct FormValues {
    pub title: String,
    /// Collection id.
    pub list: String,
    pub due: String,
    pub start: String,
    /// Typed repeat rule (`repeatinput` syntax); empty for none.
    pub repeat: String,
    /// Typed alert offset (`alertinput` syntax); empty for none.
    pub alert: String,
    pub notes: String,
}

/// The card's state without the UI's: values, what they started as and what the task stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Form {
    /// Anchored sibling placement, retained when the input row becomes a card.
    pub insertion: Option<(String, Placement)>,
    /// The task being edited; `None` for a new task.
    pub uid: Option<String>,
    pub title: String,
    /// Collection id.
    pub list: String,
    pub due: String,
    pub start: String,
    /// Typed repeat rule (`repeatinput` syntax); empty for none.
    pub repeat: String,
    /// Typed alert offset (`alertinput` syntax); empty for none.
    pub alert: String,
    pub notes: String,
    pub custom: CustomFields,
    pub tags: TagDraft,
    /// Whether this task stays in its parent's list.
    pub is_subtask: bool,
    /// A new task's parent UID.
    parent: Option<String>,
    /// The task's repeat as stored, to tell an unchanged rule typed differently from a change.
    stored_repeat: Option<RepeatSpec>,
    /// The stored rule's text, exactly (see [`FormBasis::repeat`]).
    stored_rrule: Option<String>,
    /// The dates as stored; with a series due, that is what the rule is read with while Due
    /// keeps its text.
    stored_due: Option<IcalDateTime>,
    stored_series_due: Option<IcalDateTime>,
    stored_start: Option<IcalDateTime>,
    /// The configured time zone, which dates are shown and typed in.
    tz: Tz,
    /// The stored rule cannot be written in the field's syntax: the field starts empty and
    /// the rule stays as it is unless something is typed.
    kept_rule: bool,
    /// The type the task's file declares (an untyped parent shows as a project but is a
    /// task): choosing it writes nothing.
    /// The task's alert as stored; `Unsupported` makes the Alert field read-only.
    stored_alert: CustomAlert,
    /// The task as opened, for the alert's time; none for a new task.
    stored_task: Option<Box<Task>>,
    initial: FormValues,
}

impl Form {
    /// The card for an existing task. A subtask stays in its parent's list.
    pub fn open(task: &Task, is_subtask: bool, tz: Tz) -> Form {
        let stored_repeat = task
            .rrule
            .as_deref()
            .and_then(|r| parse_strict(r).ok())
            .map(|rule| RepeatSpec {
                rule,
                from_completion: task.from_completion,
            });
        let text = task
            .rrule
            .as_deref()
            .and_then(|r| repeatinput::to_text(r, task.from_completion));
        let kept_rule = stored_repeat.is_some() && text.is_none();
        let date = |v: &Option<_>| v.as_ref().map_or_else(String::new, |v| input_text(v, tz));
        let values = FormValues {
            title: task.summary.clone(),
            list: task.collection.clone(),
            due: date(&task.due),
            start: date(&task.start),
            repeat: text.unwrap_or_default(),
            alert: match task.custom_alert {
                CustomAlert::One(o) => alertinput::format(o),
                CustomAlert::AtDue => alertinput::AT_DUE.to_string(),
                CustomAlert::None | CustomAlert::Unsupported => String::new(),
            },
            notes: task.description.clone().unwrap_or_default(),
        };
        let mut f = Form::with(Some(task.uid.clone()), None, values, stored_repeat, tz);
        f.is_subtask = is_subtask;
        f.kept_rule = kept_rule;
        f.stored_rrule = task.rrule.as_ref().map(|r| match task.from_completion {
            true => format!("{r};FROM-COMPLETION"),
            false => r.clone(),
        });
        f.stored_alert = task.custom_alert;
        f.stored_task = Some(Box::new(task.clone()));
        f.stored_due = task.due.clone();
        f.stored_series_due = task.series_due.clone();
        f.stored_start = task.start.clone();
        f.custom = CustomFields::open(task);
        f.tags = TagDraft::open(task);
        f
    }

    /// The card for a task not written yet, starting with `title`. Due starts as `today` when
    /// the target asks for it; a checklist item has no Due, so it is never written.
    pub fn new_task(target: NewTarget, title: String, tz: Tz) -> Form {
        let values = FormValues {
            title,
            list: target.collection,
            due: if target.due_today {
                "today".into()
            } else {
                String::new()
            },
            start: String::new(),
            repeat: String::new(),
            alert: String::new(),
            notes: String::new(),
        };
        let mut f = Form::with(None, target.parent, values, None, tz);
        f.is_subtask = f.parent.is_some();
        f
    }

    fn with(
        uid: Option<String>,
        parent: Option<String>,
        v: FormValues,
        stored_repeat: Option<RepeatSpec>,
        tz: Tz,
    ) -> Form {
        Form {
            uid,
            title: v.title.clone(),
            list: v.list.clone(),
            due: v.due.clone(),
            start: v.start.clone(),
            repeat: v.repeat.clone(),
            alert: v.alert.clone(),
            notes: v.notes.clone(),
            custom: CustomFields::default(),
            tags: TagDraft::default(),
            insertion: None,
            is_subtask: false,
            parent,
            stored_repeat,
            stored_rrule: None,
            stored_due: None,
            stored_series_due: None,
            stored_start: None,
            tz,
            kept_rule: false,
            stored_alert: CustomAlert::None,
            stored_task: None,
            initial: v,
        }
    }

    /// own (2Do 01 §1); an item lives in its parent's list, so it has no List. A new task
    /// has no Alert: alerts are set on an existing task.
    pub fn fields(&self) -> Vec<Field> {
        let mut fields = vec![
            Field::Title,
            Field::List,
            Field::Due,
            Field::Start,
            Field::Repeat,
            Field::Alert,
            Field::Notes,
        ];
        if self.is_subtask {
            fields.retain(|f| *f != Field::List);
        }
        if self.uid.is_none() {
            fields.retain(|f| *f != Field::Alert);
        }
        fields
    }

    /// The stored rule stays because the field cannot show it (see [`Form::open`]).
    pub fn keeps_rule(&self) -> bool {
        self.kept_rule && self.repeat == self.initial.repeat
    }

    /// Whether `Esc` would lose anything: any field differs from when the card opened, or, on a
    /// new task's card, the title (typed in the new row) is non-empty.
    pub fn is_dirty(&self) -> bool {
        if self.uid.is_none() && !self.title.trim().is_empty() {
            return true;
        }
        self.values() != self.initial || self.custom.is_dirty() || self.tags.is_dirty()
    }

    /// The field values as they stand now.
    pub fn values(&self) -> FormValues {
        FormValues {
            title: self.title.clone(),
            list: self.list.clone(),
            due: self.due.clone(),
            start: self.start.clone(),
            repeat: self.repeat.clone(),
            alert: self.alert.clone(),
            notes: self.notes.clone(),
        }
    }

    /// This card's typing carried onto `onto`, the card for the task's saved version (after a
    /// save refused because the task changed meanwhile). Each field typed here (one that
    /// differs from when this card opened) keeps its typed value; the others show the saved
    /// one. `onto` keeps the saved version as its starting values, so a save writes only the
    /// typed fields and `Esc` still asks before discarding them. What could not be carried, and
    /// what the saved version changed too, is reported in [`Rebased`].
    pub fn rebase(&self, onto: Form) -> (Form, Rebased) {
        self.rebase_from(&self.basis(), onto)
    }

    /// [`Form::rebase`] for a card rebuilt from its starting text, whose own basis is not the
    /// one it opened on: `opened` is. A typed Repeat or Alert counts as replacing a change made
    /// elsewhere when the stored rule or alert changed since `opened`, even if the field's text
    /// did not (a rule with a timed end shows as an empty field).
    pub fn rebase_from(&self, opened: &FormBasis, mut onto: Form) -> (Form, Rebased) {
        let (now, mine) = (self.values(), &self.initial);
        let theirs = onto.initial.clone();
        let fields = onto.fields();
        let current = onto.basis();
        let hidden = |f: Field| match f {
            Field::Repeat => opened.repeat != current.repeat,
            Field::Alert => opened.alert != current.alert,
            _ => false,
        };
        let mut out = Rebased::default();
        macro_rules! carry {
            ($field:expr, $m:ident) => {
                if now.$m != mine.$m {
                    // The saved version has no such field (the task became an item, say), or
                    // an Alert Twydo can't edit, or a repeat rule the field cannot show, which
                    // an empty field keeps rather than clears.
                    let lost = !fields.contains(&$field)
                        || ($field == Field::Alert
                            && onto.stored_alert == CustomAlert::Unsupported)
                        || ($field == Field::Repeat && onto.kept_rule && now.repeat.is_empty());
                    if lost {
                        out.dropped.push($field);
                    } else {
                        if theirs.$m != now.$m && (theirs.$m != mine.$m || hidden($field)) {
                            out.overlap.push($field);
                        }
                        onto.$m = now.$m.clone();
                    }
                }
            };
        }
        carry!(Field::Title, title);
        carry!(Field::List, list);
        carry!(Field::Due, due);
        carry!(Field::Start, start);
        carry!(Field::Repeat, repeat);
        carry!(Field::Alert, alert);
        carry!(Field::Notes, notes);
        // Tags belong to no occurrence, so a completion does not expire them.
        self.tags.rebase(&mut onto.tags);
        let due = self.stored_due.as_ref();
        let day = due.map(|d| local_parts(d, self.tz).0.format("%-d %b").to_string());
        self.custom
            .rebase(&mut onto.custom, day.as_deref(), &mut out);
        (onto, out)
    }

    /// Whether a save would still write the built-in field `f`.
    pub fn still_changes(&self, f: Field) -> bool {
        let (now, was) = (self.values(), &self.initial);
        match f {
            Field::Title => now.title != was.title,
            Field::List => now.list != was.list,
            Field::Due => now.due != was.due,
            Field::Start => now.start != was.start,
            Field::Repeat => now.repeat != was.repeat,
            Field::Alert => now.alert != was.alert,
            Field::Notes => now.notes != was.notes,
        }
    }

    /// The date a rule counts from as a save writes it: the due, or the start without one. An
    /// unreadable field counts as empty (its preview says why).
    fn anchor(&self, today: NaiveDate) -> Option<Anchor> {
        let typed = |text: &str| dateinput::parse(text, today).ok().flatten();
        let series = self.stored_series_due.as_ref();
        let of_series = |s| Some(Anchor::of(s, local_parts(s, self.tz).0, false));
        if let Some(s) = series
            && self.due == self.initial.due
        {
            return of_series(s);
        }
        let (input, shown, form, from_start) = match typed(&self.due) {
            Some(d) => {
                let due = self.stored_due.as_ref();
                (d, due, series.or(due), false)
            }
            None => {
                let start = self.stored_start.as_ref();
                (typed(&self.start)?, start, start, true)
            }
        };
        let written = to_ical_due(input.due(), shown, form, self.tz);
        // The shown due typed again leaves the series where it is.
        if let (Some(s), Ok(v), false) = (series, &written, from_start)
            && shown == Some(v)
        {
            return of_series(s);
        }
        // A time that cannot be written is refused by the save; the typed one stands for it.
        let v = written.unwrap_or(match input.due() {
            Due::Date(d) => IcalDateTime::Date(d),
            Due::Time(t) => IcalDateTime::Floating(t),
        });
        Some(Anchor::of(&v, input.date, from_start))
    }

    /// The line beside a field: `→ Fri 6 Nov 09:00` for Due and Start; for Repeat the rule in
    /// 2Do's words, the examples while the field is empty and `focused`, or the parse error;
    /// for Alert the local day and time it fires, flagged when `now` is past it.
    pub fn preview(
        &self,
        f: Field,
        now: DateTime<Utc>,
        work_days: &[Weekday],
        focused: bool,
    ) -> Option<String> {
        let today = now.with_timezone(&self.tz).date_naive();
        let text = match f {
            Field::Due => &self.due,
            Field::Start => &self.start,
            Field::Repeat => return self.repeat_preview(today, work_days, focused),
            Field::Alert => return self.alert_preview(now, work_days, focused),
            _ => return None,
        };
        Some(match dateinput::parse(text, today) {
            Ok(None) => "→ none".into(),
            Ok(Some(d)) => format!("→ {}", dateinput::describe(&d, today)),
            Err(e) => e,
        })
    }

    fn repeat_preview(
        &self,
        today: NaiveDate,
        work_days: &[Weekday],
        focused: bool,
    ) -> Option<String> {
        if self.keeps_rule() {
            return Some(self.old_rule_preview(self.stored_repeat.as_ref()?, today));
        }
        // Saving an emptied field on a repeating task removes the rule: say so.
        let removes = self.stored_repeat.is_some();
        if self.repeat.trim().is_empty() && !removes {
            return focused.then(|| EXAMPLES.to_string());
        }
        Some(match repeatinput::parse(&self.repeat, today, work_days) {
            Ok(None) if removes => "→ none (removes the repeat)".into(),
            Ok(None) => "→ none".into(),
            Ok(Some(spec)) => match self.anchor(today) {
                None => "→ needs a due or start date".into(),
                // The save leaves the rule out when the text means the one stored.
                Some(_) if self.stored_repeat.as_ref() == Some(&spec) => {
                    self.old_rule_preview(&spec, today)
                }
                // A new rule must fall on the date it counts from.
                Some(a) => {
                    match recur::with_day(&spec.rule, a.day, spec.from_completion, DayEdit::Chosen)
                    {
                        Err(e) => e.to_string(),
                        Ok(_) => format!("→ {}", a.describe(&spec)),
                    }
                }
            },
            Err(e) => e,
        })
    }

    /// The date the stored rule counts from.
    fn stored_anchor(&self) -> Option<Anchor> {
        let due = self.stored_series_due.as_ref().or(self.stored_due.as_ref());
        let v = due.or(self.stored_start.as_ref())?;
        Some(Anchor::of(v, local_parts(v, self.tz).0, due.is_none()))
    }

    /// The Repeat line while the rule itself is not edited. A date edit can still write its day
    /// into the rule; where the save asks which occurrences a due is for, both rules are named.
    fn old_rule_preview(&self, spec: &RepeatSpec, today: NaiveDate) -> String {
        let kept = if self.keeps_rule() { " (kept)" } else { "" };
        let Some(new) = self.anchor(today) else {
            return format!("→ {}{kept}", repeatinput::describe(spec, None));
        };
        let Some(old) = self.stored_anchor() else {
            return format!("→ {}{kept}", new.describe(spec));
        };
        let spec = &old.with_last_day(spec);
        // The save compares whole values: a new time on the same day writes the day too.
        if (&old.value, old.from_start) == (&new.value, new.from_start) {
            return format!("→ {}{kept}", new.describe(spec));
        }
        let asks = self.stored_due.is_some()
            && !new.from_start
            && !recur::plain_after_done(&spec.rule, spec.from_completion);
        let refit = recur::with_day(
            &spec.rule,
            new.day,
            spec.from_completion,
            DayEdit::DueEdited,
        );
        let written = match refit {
            Ok(rule) => RepeatSpec {
                rule,
                from_completion: spec.from_completion,
            },
            // Only this occurrence can move.
            Err(_) if asks => return format!("→ {}{kept}", old.describe(spec)),
            Err(e) => return e.to_string(),
        };
        let (before, after) = (old.rule_text(spec), new.rule_text(&written));
        if before == after {
            // Which day it counts from depends on the answer.
            let text = match asks && old.day != new.day {
                true => new.words(&written),
                false => new.describe(&written),
            };
            format!("→ {text}{kept}")
        } else if asks {
            format!(
                "→ {}{kept}; this and future: {after}{}",
                old.describe(spec),
                new.zone_note(&written)
            )
        } else {
            format!("→ {}", new.describe(&written))
        }
    }

    fn alert_preview(
        &self,
        now: DateTime<Utc>,
        work_days: &[Weekday],
        focused: bool,
    ) -> Option<String> {
        if self.stored_alert == CustomAlert::Unsupported {
            return Some(format!("→ {ALERT_READ_ONLY}"));
        }
        let removes = matches!(self.stored_alert, CustomAlert::One(_) | CustomAlert::AtDue);
        if self.alert.trim().is_empty() && !removes {
            return focused.then(|| alertinput::EXAMPLES.to_string());
        }
        let changed = match self.alert_change() {
            Ok(changed) => changed,
            Err(_) => return alertinput::parse(&self.alert).err(),
        };
        let alarm = match changed {
            Some(None) => return Some("→ none (removes the alert)".into()),
            Some(Some(o)) => Some(Alarm {
                trigger: Trigger::Relative {
                    offset: -Duration::minutes(o.minutes().into()),
                    related_end: true,
                },
                index: 0,
                days: 0,
            }),
            None => self
                .stored_task
                .as_ref()
                .and_then(|t| t.alarms.first().cloned()),
        };
        Some(match alarm {
            None => "→ none".into(),
            Some(a) => self
                .alert_time(a, changed.is_some(), now, work_days)
                .unwrap_or_else(|why| format!("→ {why}")),
        })
    }

    /// When the scheduler fires `alarm` once the card is saved: the dates as the save writes
    /// them, resolved by [`remind::timed`]. `Err` says why there is no such time.
    fn alert_time(
        &self,
        alarm: Alarm,
        changed: bool,
        now: DateTime<Utc>,
        work_days: &[Weekday],
    ) -> Result<String, String> {
        let task = self.stored_task.as_deref().ok_or(NEEDS_DUE)?;
        let today = now.with_timezone(&self.tz).date_naive();
        // A date as the save writes it over `shown`; `form` is the due the rule was written for.
        let written = |name: &str,
                       text: &str,
                       initial: &str,
                       shown: &Option<IcalDateTime>,
                       form: Option<&IcalDateTime>| {
            if text == initial {
                return Ok(shown.clone());
            }
            let typed =
                dateinput::parse(text, today).map_err(|_| format!("fix {name} to see the time"))?;
            typed
                .map(|d| to_ical_due(d.due(), shown.as_ref(), form, self.tz))
                .transpose()
                .map_err(|e| e.to_string())
        };
        let due = written(
            "Due",
            &self.due,
            &self.initial.due,
            &self.stored_due,
            self.stored_series_due.as_ref().or(self.stored_due.as_ref()),
        )?;
        // As the save sees it: a rule typed in other words is the one stored.
        let same_rule = !matches!(self.repeat_change(today, work_days), Ok(Some(_)));
        let start = match &due {
            Some(due) => {
                self.check_start(due, today, same_rule)?;
                None
            }
            None => {
                // What the save refuses, in the order it applies the changes.
                let removes_due = self.stored_due.is_some();
                let repeats = self.stored_rrule.is_some();
                if removes_due && repeats && same_rule && self.stored_start.is_none() {
                    return Err(REMOVE_THE_REPEAT.into());
                }
                if removes_due && !task.alarms.is_empty() {
                    return Err(ALERT_NEEDS_THE_DUE.into());
                }
                let start = written(
                    "Start",
                    &self.start,
                    &self.initial.start,
                    &self.stored_start,
                    self.stored_start.as_ref(),
                )?;
                if repeats && self.stored_start.is_some() && start.is_none() {
                    return Err(REMOVE_THE_REPEAT.into());
                }
                if changed {
                    return Err(NEEDS_DUE.into());
                }
                start
            }
        };
        let from_start = due.is_none();
        let date_only = due
            .as_ref()
            .or(start.as_ref())
            .is_some_and(IcalDateTime::is_date_only);
        let mut draft = task.clone();
        (draft.due, draft.start, draft.alarms) = (due, start, vec![alarm]);
        let at = remind::timed(&draft, self.tz)
            .into_iter()
            .find(|t| t.causes.iter().any(|c| matches!(c, Cause::Alert { .. })))
            .ok_or("needs a due or start date")?
            .at;
        let local = at.with_timezone(&self.tz).naive_local();
        let when = dateinput::DateInput {
            date: local.date(),
            time: Some(local.time()),
        };
        let mut line = format!("→ {}", dateinput::describe(&when, today));
        if at <= now {
            line.push_str(" · past");
        }
        line.push_str(match (from_start, date_only) {
            (false, false) => "",
            (false, true) => " · no due time: from 00:00",
            (true, false) => " · from the start",
            (true, true) => " · start has no time: from 00:00",
        });
        Ok(line)
    }

    /// Why the save would refuse `due` beside the start; an unreadable Start says so itself.
    fn check_start(
        &self,
        due: &IcalDateTime,
        today: NaiveDate,
        same_rule: bool,
    ) -> Result<(), String> {
        let typed = dateinput::parse(&self.start, today);
        let mut notes = Vec::new();
        let rule = same_rule
            .then_some(self.stored_task.as_deref())
            .flatten()
            .and_then(|t| Some((movable_rule(t)?, t.from_completion)));
        // Off the rule's days only the one-off save is offered, which will not drop the time
        // of a start on a timed series.
        let series = self.stored_series_due.as_ref().or(self.stored_due.as_ref());
        if self.due != self.initial.due
            && due.is_date_only()
            && series.is_some_and(|s| !s.is_date_only())
            && !matches!(typed, Ok(None))
            && self.stored_start.as_ref().is_some_and(|s| {
                // An unchanged start the due cannot follow is refused as such first.
                !s.is_date_only()
                    && (self.start != self.initial.start
                        || reconcile_start(s, due, self.tz, &mut Vec::new()).is_ok())
            })
            && let Some((rule, after_done)) = &rule
            && recur::with_day(rule, frame_date(due), *after_done, DayEdit::DueEdited).is_err()
        {
            return Err(DROPS_THE_START_TIME.into());
        }
        // A due edit is checked against the stored start first. Only the save of a one-off
        // due lets a cleared start go before it.
        let cleared = matches!(typed, Ok(None)) && rule.is_some();
        if self.due != self.initial.due
            && !cleared
            && let Some(start) = &self.stored_start
        {
            reconcile_start(start, due, self.tz, &mut notes).map_err(|e| e.to_string())?;
        }
        if self.start != self.initial.start
            && let Ok(Some(d)) = typed
        {
            start_beside(
                d.due(),
                self.stored_start.as_ref(),
                due,
                self.tz,
                &mut notes,
            )
            .map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    /// The alert to write, if the field changed it: `Some(None)` removes it.
    fn alert_change(&self) -> Result<Option<Option<AlertOffset>>, String> {
        if self.alert == self.initial.alert || self.stored_alert == CustomAlert::Unsupported {
            return Ok(None);
        }
        if alertinput::is_at_due(&self.alert) && self.stored_alert == CustomAlert::AtDue {
            return Ok(None);
        }
        let parsed = alertinput::parse(&self.alert).map_err(|e| format!("alert: {e}"))?;
        if parsed.is_none() && self.stored_alert == CustomAlert::AtDue {
            return Ok(Some(None));
        }
        let stored = match self.stored_alert {
            CustomAlert::One(o) => Some(o),
            _ => None,
        };
        Ok((parsed != stored).then_some(parsed))
    }

    /// The repeat to write, if the field changed it: `Some(None)` removes the rule.
    fn repeat_change(
        &self,
        today: NaiveDate,
        work_days: &[Weekday],
    ) -> Result<Option<Option<RepeatSpec>>, String> {
        if self.repeat == self.initial.repeat {
            return Ok(None);
        }
        let spec = repeatinput::parse(&self.repeat, today, work_days)
            .map_err(|e| format!("repeat: {e}"))?;
        Ok((spec != self.stored_repeat).then_some(spec))
    }

    fn checked_title(&self) -> Result<&str, String> {
        let t = self.title.trim();
        if t.is_empty() {
            return Err("title must not be empty".into());
        }
        Ok(t)
    }

    fn parsed_due(&self, today: NaiveDate) -> Result<Option<Due>, String> {
        let d = dateinput::parse(&self.due, today).map_err(|e| format!("due: {e}"))?;
        Ok(d.map(|d| d.due()))
    }

    fn parsed_start(&self, today: NaiveDate) -> Result<Option<Due>, String> {
        let d = dateinput::parse(&self.start, today).map_err(|e| format!("start: {e}"))?;
        Ok(d.map(|d| d.due()))
    }

    /// The changes for the fields whose text differs from when the card opened, in field
    /// order, then those for the tags and the custom fields. A changed due date comes before
    /// the repeat.
    pub fn changes(&self, today: NaiveDate, work_days: &[Weekday]) -> Result<Vec<Change>, String> {
        let i = &self.initial;
        let mut out = Vec::new();
        let title = self.checked_title()?;
        if title != i.title.trim() {
            out.push(Change::Summary(title.to_string()));
        }
        let due_edited = self.due != i.due;
        let due = self.parsed_due(today)?;
        let repeat = self.repeat_change(today, work_days)?;
        if due_edited {
            out.push(Change::Due(due));
        }
        if self.start != i.start {
            out.push(Change::Start(self.parsed_start(today)?));
        }
        if let Some(r) = repeat {
            out.push(Change::Repeat(r));
        }
        if let Some(a) = self.alert_change()? {
            out.push(Change::Alert(a));
        }
        if self.notes != i.notes {
            out.push(Change::Description(
                (!self.notes.is_empty()).then(|| self.notes.clone()),
            ));
        }
        out.extend(self.tags.changes()?);
        out.extend(self.custom.changes()?);
        Ok(out)
    }

    /// The one operation this card writes: [`Op::Create`] for a new task, else [`Op::Save`]
    /// with the changed fields and, when List changed, the move. `Err(`[`NO_CHANGES`]`)` when
    /// nothing would be written.
    pub fn save(&self, today: NaiveDate, work_days: &[Weekday]) -> Result<Op, String> {
        let Some(uid) = &self.uid else {
            return self
                .create(today, work_days)
                .map(|task| match &self.insertion {
                    Some((anchor, placement)) => Op::CreateAt {
                        task,
                        anchor: anchor.clone(),
                        placement: *placement,
                    },
                    None => Op::Create(task),
                });
        };
        let changes = self.changes(today, work_days)?;
        let to = (self.list != self.initial.list).then(|| self.list.clone());
        if changes.is_empty() && to.is_none() {
            return Err(NO_CHANGES.into());
        }
        Ok(Op::Save {
            uid: uid.clone(),
            changes,
            to,
        })
    }

    /// The new task from the fields the card shows; a hidden field is never written (a
    /// checklist item gets no dates or repeat, whatever its Due started as).
    fn create(&self, today: NaiveDate, work_days: &[Weekday]) -> Result<NewTask, String> {
        let summary = self.checked_title()?.to_string();
        let shown = self.fields();
        let due = match shown.contains(&Field::Due) {
            true => self.parsed_due(today)?,
            false => None,
        };
        let start = match shown.contains(&Field::Start) {
            true => self.parsed_start(today)?,
            false => None,
        };
        let repeat = match shown.contains(&Field::Repeat) {
            true => repeatinput::parse(&self.repeat, today, work_days)
                .map_err(|e| format!("repeat: {e}"))?,
            false => None,
        };
        // Nothing to remove from: a new card's changes are all additions.
        let tags = self.tags.changes()?.into_iter().filter_map(|c| match c {
            Change::AddTag { name } => Some(name),
            _ => None,
        });
        Ok(NewTask {
            collection: self.list.clone(),
            summary,
            description: (!self.notes.is_empty()).then(|| self.notes.clone()),
            due,
            start,
            parent: self.parent.clone(),
            repeat,
            fields: Vec::new(),
            tags: tags.collect(),
        })
    }

    /// Replace the typed text of every field; what the card opened with stays.
    pub fn set_values(&mut self, v: FormValues) {
        self.title = v.title;
        self.list = v.list;
        self.due = v.due;
        self.start = v.start;
        self.repeat = v.repeat;
        self.alert = v.alert;
        self.notes = v.notes;
    }

    /// What the card's text cannot show about where it started (see [`FormBasis`]).
    pub fn basis(&self) -> FormBasis {
        FormBasis {
            repeat: self.stored_rrule.clone(),
            alert: match self.stored_alert {
                CustomAlert::None => "none".into(),
                CustomAlert::AtDue => "at-due".into(),
                CustomAlert::One(o) => format!("{}m", o.minutes()),
                CustomAlert::Unsupported => "unsupported".into(),
            },
            is_subtask: self.is_subtask,
            series_due: self.stored_series_due.as_ref().map(raw_date),
        }
    }

    /// What the card opened with.
    pub fn initial(&self) -> &FormValues {
        &self.initial
    }

    /// This form with `initial` as its starting values: what "the form was opened with" means
    /// when the daemon rebuilds an older form for [`Form::rebase`].
    pub fn with_initial(mut self, initial: FormValues) -> Form {
        self.initial = initial;
        self
    }

    /// Whether Alert can be typed into: not when the task has alerts Twydo can't write back.
    pub fn alert_editable(&self) -> bool {
        self.stored_alert != CustomAlert::Unsupported
    }

    /// The text that typing into field `f` changes, if any.
    pub fn text_mut(&mut self, f: Field) -> Option<&mut String> {
        match f {
            Field::Title => Some(&mut self.title),
            Field::Due => Some(&mut self.due),
            Field::Start => Some(&mut self.start),
            Field::Repeat => Some(&mut self.repeat),
            Field::Alert if !self.alert_editable() => None,
            Field::Alert => Some(&mut self.alert),
            Field::List | Field::Notes => None,
        }
    }

    /// The lines beside the shown fields among Due, Start, Repeat and Alert, as the card draws
    /// them: dates only when their text is non-empty, Repeat and Alert always (their previews
    /// hint), all as if focused.
    pub fn previews(&self, now: DateTime<Utc>, work_days: &[Weekday]) -> Vec<(Field, String)> {
        let shown = self.fields();
        [Field::Due, Field::Start, Field::Repeat, Field::Alert]
            .into_iter()
            .filter(|f| shown.contains(f))
            .filter(|f| match f {
                Field::Due => !self.due.is_empty(),
                Field::Start => !self.start.is_empty(),
                _ => true,
            })
            .filter_map(|f| Some((f, self.preview(f, now, work_days, true)?)))
            .collect()
    }

    /// The notes as edited in `$EDITOR`.
    pub fn set_notes(&mut self, notes: String) {
        self.notes = notes;
    }

    /// The list picker's choice (a collection id).
    pub fn set_list(&mut self, list: String) {
        self.list = list;
    }
}

/// The date a rule counts from (see [`Form::anchor`]).
struct Anchor {
    value: IcalDateTime,
    /// Its day in the form it is stored in: the day written into the rule.
    day: NaiveDate,
    /// The zone of that form, when the day shown on the card is another one.
    zone: Option<String>,
    /// It is the start, not the due.
    from_start: bool,
}

impl Anchor {
    fn of(v: &IcalDateTime, shown: NaiveDate, from_start: bool) -> Anchor {
        let day = frame_date(v);
        let zone = match v {
            IcalDateTime::Zoned { tzid, .. } => tzid.as_str(),
            _ => "UTC",
        };
        Anchor {
            value: v.clone(),
            day,
            zone: (day != shown).then(|| zone.to_string()),
            from_start,
        }
    }

    /// `spec` with a UTC end given as the last day in this date's own zone. The save keeps that
    /// day when the end changes form.
    fn with_last_day(&self, spec: &RepeatSpec) -> RepeatSpec {
        let mut spec = spec.clone();
        if let (End::Until(IcalDateTime::Utc(t)), IcalDateTime::Zoned { tzid, .. }) =
            (&spec.rule.end, &self.value)
            && let Ok(zone) = tzid.parse::<Tz>()
        {
            spec.rule.end = End::Until(IcalDateTime::Date(t.with_timezone(&zone).date_naive()));
        }
        spec
    }

    /// The rule in words: `Monthly on the 15th · from due date (15 Jan in America/New_York)`.
    fn describe(&self, spec: &RepeatSpec) -> String {
        self.words(spec) + &self.zone_note(spec)
    }

    /// [`Anchor::describe`] without the zone.
    fn words(&self, spec: &RepeatSpec) -> String {
        let text = repeatinput::describe(spec, Some(self.day));
        match self.from_start {
            true => text.replace("from due date", "from start date"),
            false => text,
        }
    }

    /// The rule alone: `Monthly on the 15th`.
    fn rule_text(&self, spec: &RepeatSpec) -> String {
        repeat::describe(&spec.rule, Some(self.day), false)
    }

    /// ` (15 Jan in America/New_York)` when the card shows another day; nothing for a rule the
    /// date is not on, which it does not explain.
    fn zone_note(&self, spec: &RepeatSpec) -> String {
        match &self.zone {
            Some(zone) if recur::selects(&spec.rule, self.day).unwrap_or(false) => {
                format!(" ({} in {zone})", self.day.format("%-d %b"))
            }
            _ => String::new(),
        }
    }
}

/// A date value as its property carries it, with its zone.
fn raw_date(v: &IcalDateTime) -> String {
    let (params, value) = format_date_time(v);
    match params.iter().find(|p| p.name == "TZID") {
        Some(p) => format!("TZID={}:{value}", p.values.join(",")),
        None => value,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::NaiveDate;
    use std::path::PathBuf;

    const NY: Tz = chrono_tz::America::New_York;

    fn noon() -> DateTime<Utc> {
        let noon = today().and_hms_opt(12, 0, 0).unwrap();
        noon.and_local_timezone(NY).unwrap().to_utc()
    }

    fn today() -> NaiveDate {
        NaiveDate::from_ymd_opt(2026, 11, 4).unwrap()
    }

    fn task(summary: &str) -> Task {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/data/sample-vdir");
        crate::vdir::load(&root)
            .unwrap()
            .tasks
            .into_iter()
            .find(|t| t.summary == summary)
            .unwrap()
    }

    /// Every example in a field's help is accepted by that field; `…` stands for a rule.
    #[test]
    fn help_examples_parse() {
        let work = [Weekday::Mon, Weekday::Fri];
        for f in [Field::Due, Field::Start, Field::Repeat, Field::Alert] {
            for (example, _) in f.help().unwrap() {
                let example = example.replace("(empty)", "").replace('…', "weekly");
                for piece in example.split(", ") {
                    let ok = match f {
                        Field::Repeat => repeatinput::parse(piece, today(), &work).is_ok(),
                        Field::Alert => alertinput::parse(piece).is_ok(),
                        _ => dateinput::parse(piece, today()).is_ok(),
                    };
                    assert!(ok, "{f:?} help example {piece:?} is refused");
                }
            }
        }
        for f in [Field::Title, Field::List, Field::Notes] {
            assert!(f.help().is_none(), "{f:?}");
        }
    }

    /// The help rows mean what they say, for the rows whose meaning is not just the example.
    #[test]
    fn help_rows_mean_what_they_say() {
        use crate::model::repeat::End;
        let work = [Weekday::Mon, Weekday::Fri];
        let rep = |s: &str| repeatinput::parse(s, today(), &work).unwrap().unwrap();
        assert_eq!(rep("weekly 10 times").rule.end, End::Count(10));
        let until = NaiveDate::from_ymd_opt(2027, 6, 1).unwrap();
        assert_eq!(
            rep("weekly until 2027-06-01").rule.end,
            End::Until(crate::ical::value::IcalDateTime::Date(until))
        );
        assert!(rep("weekly after done").from_completion);
        let r = rep("last day every 2m").rule;
        assert_eq!((r.interval, r.by_month_day), (2, vec![-1]));
        let days: Vec<_> = rep("workdays")
            .rule
            .by_day
            .iter()
            .map(|(_, w)| *w)
            .collect();
        assert_eq!(days, work);
        let r = rep("1st weekday").rule;
        let days: Vec<_> = r.by_day.iter().map(|(_, w)| *w).collect();
        let mon_fri = [
            Weekday::Mon,
            Weekday::Tue,
            Weekday::Wed,
            Weekday::Thu,
            Weekday::Fri,
        ];
        assert_eq!((days, r.by_set_pos), (mon_fri.to_vec(), vec![1]));
        let r = rep("2w 10 times").rule;
        assert_eq!((r.interval, r.end), (2, End::Count(10)));
        for s in ["weekly", "yearly", "biweekly", "last weekend day"] {
            rep(s);
        }

        let alert = |s: &str| alertinput::parse(s).unwrap().unwrap().minutes();
        assert_eq!(alert("1h30m"), 90);
        assert_eq!(alert("15 min"), 15);
        assert_eq!(alert("2 hours"), 120);
        assert!(alertinput::parse("30m1h").is_err() && alertinput::parse("15m15m").is_err());

        let date = |s: &str| dateinput::parse(s, today()).unwrap().unwrap();
        assert_eq!(
            date("15th").date,
            NaiveDate::from_ymd_opt(2026, 11, 15).unwrap()
        );
        assert_eq!(date("tom").date, today().succ_opt().unwrap());
        let d = date("5pm");
        assert_eq!(
            (d.date, d.time.unwrap().to_string()),
            (today(), "17:00:00".into())
        );
        assert_eq!(
            chrono::Datelike::weekday(&date("fri 5pm").date),
            Weekday::Fri
        );
    }

    #[test]
    fn values_round_trip() {
        let mut f = Form::open(&task("Buy stamps"), false, NY);
        let before = f.initial().clone();
        let mut v = f.values();
        v.title = "Buy more stamps".into();
        f.set_values(v.clone());
        assert_eq!(f.values(), v);
        assert_eq!(f.initial(), &before);
        assert!(f.is_dirty());
        match f.save(today(), &[]).unwrap() {
            Op::Save { changes, to, .. } => {
                assert_eq!(changes, vec![Change::Summary("Buy more stamps".into())]);
                assert_eq!(to, None);
            }
            other => panic!("expected a save, got {other:?}"),
        }
    }

    #[test]
    fn with_initial_then_rebase_reports_overlap() {
        let cur = Form::open(&task("Buy stamps"), false, NY);
        let mut old = cur.initial().clone();
        old.title = "Buy stamp".into();
        let mut mine = cur.clone().with_initial(old);
        let mut v = mine.values();
        v.title = "Buy postage".into();
        mine.set_values(v);
        let (onto, rebased) = mine.rebase(cur);
        assert_eq!(rebased.overlap, vec![Field::Title]);
        assert!(rebased.dropped.is_empty());
        assert_eq!(onto.title, "Buy postage");
    }

    #[test]
    fn basis_shows_what_the_text_cannot() {
        let mut t = task("Buy stamps");
        t.rrule = Some("FREQ=WEEKLY;UNTIL=20261231T170000Z".into());
        t.from_completion = true;
        t.custom_alert = CustomAlert::One(AlertOffset::new(90).unwrap());
        let f = Form::open(&t, true, NY);
        assert_eq!(f.values().repeat, "");
        assert_eq!(
            f.basis(),
            FormBasis {
                repeat: Some("FREQ=WEEKLY;UNTIL=20261231T170000Z;FROM-COMPLETION".into()),
                alert: "90m".into(),
                is_subtask: true,
                series_due: None,
            }
        );
        t.custom_alert = CustomAlert::Unsupported;
        assert_eq!(Form::open(&t, false, NY).basis().alert, "unsupported");
        let new = Form::new_task(
            NewTarget {
                collection: "inbox".into(),
                parent: None,
                due_today: false,
            },
            String::new(),
            NY,
        );
        assert_eq!(new.basis().repeat, None);
        assert_eq!(new.basis().alert, "none");
    }

    #[test]
    fn rebase_from_reports_a_rule_changed_behind_equal_text() {
        let mut t = task("Buy stamps");
        let old = Form::open(&t, false, NY);
        t.rrule = Some("FREQ=WEEKLY;UNTIL=20261231T170000Z".into());
        let cur = Form::open(&t, false, NY);
        assert_eq!(cur.initial(), old.initial());
        let mut mine = cur.clone().with_initial(old.initial().clone());
        let mut v = mine.values();
        v.repeat = "weekly".into();
        mine.set_values(v);
        let (_, plain) = mine.rebase(cur.clone());
        assert!(plain.overlap.is_empty());
        let (onto, r) = mine.rebase_from(&old.basis(), cur);
        assert_eq!(r.overlap, vec![Field::Repeat]);
        assert!(r.dropped.is_empty());
        assert_eq!(onto.repeat, "weekly");
    }

    #[test]
    fn rebase_from_reports_an_alert_changed_behind_equal_text() {
        let t = task("Buy stamps");
        let cur = Form::open(&t, false, NY);
        let mut opened = cur.basis();
        opened.alert = "unsupported".into();
        let mut mine = cur.clone();
        let mut v = mine.values();
        v.alert = "1h".into();
        mine.set_values(v);
        let (_, r) = mine.rebase_from(&opened, cur.clone());
        assert_eq!(r.overlap, vec![Field::Alert]);
        let (_, r) = mine.rebase_from(&cur.basis(), cur);
        assert!(r.overlap.is_empty());
    }

    #[test]
    fn previews_follow_the_card_rule() {
        let mut t = task("Buy stamps");
        t.due = None;
        let mut f = Form::open(&t, false, NY);
        let p = f.previews(noon(), &[]);
        assert!(p.iter().all(|(field, _)| *field != Field::Due));
        let repeat = p.iter().find(|(field, _)| *field == Field::Repeat);
        assert_eq!(repeat.map(|(_, s)| s.as_str()), Some(repeatinput::EXAMPLES));
        let mut v = f.values();
        v.due = "tomorrow".into();
        f.set_values(v);
        let p = f.previews(noon(), &[]);
        let due = p.iter().find(|(field, _)| *field == Field::Due).unwrap();
        assert!(due.1.starts_with("→ "), "{}", due.1);
    }

    #[test]
    fn field_serializes_snake_case() {
        assert_eq!(
            serde_json::to_value(Field::Due).unwrap(),
            serde_json::json!("due")
        );
    }

    #[test]
    fn examples_show_only_when_focused() {
        let mut t = task("Buy stamps");
        t.due = None;
        let f = Form::open(&t, false, NY);
        assert_eq!(f.preview(Field::Repeat, noon(), &[], false), None);
        assert_eq!(
            f.preview(Field::Repeat, noon(), &[], true).as_deref(),
            Some(repeatinput::EXAMPLES)
        );
    }

    #[test]
    fn unsupported_alert_is_not_editable() {
        let mut t = task("Buy stamps");
        assert!(Form::open(&t, false, NY).alert_editable());
        t.custom_alert = CustomAlert::Unsupported;
        let f = Form::open(&t, false, NY);
        assert!(!f.alert_editable());
    }
}
