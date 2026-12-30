//! Edit operations and the field edits they make.
use chrono::{DateTime, NaiveDate, NaiveDateTime, Utc};
use thiserror::Error;

use crate::ical::value::{IcalDateTime, escape_text, format_date_time};
use crate::ical::{Calendar, Component, Param, Property};
use crate::model::Per;
use crate::repeatinput::RepeatSpec;

pub(crate) mod alert;
pub mod complete;
mod create;
pub mod describe;
pub mod own;
pub use create::{file_name, new_uid};
pub use own::has_effect;
/// A date, or a wall time in the configured time zone, supplied by an editor. The write keeps
/// the form of the stored date (UTC or its own `TZID`), converting the time to it.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, schemars::JsonSchema,
)]
pub enum Due {
    Date(NaiveDate),
    Time(NaiveDateTime),
}

/// One field change of an existing task.
#[derive(
    Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, schemars::JsonSchema,
)]
pub enum Change {
    Summary(String),
    /// `None` clears the notes.
    Description(Option<String>),
    /// `None` removes the due date.
    Due(Option<Due>),
    /// Move the due of this occurrence of a repeating task only; the series stays.
    DueOnce(Due),
    /// `None` removes the start. A `Due::Time` start is a floating local time, as for due.
    Start(Option<Due>),
    RepeatInterval(u32),
    Repeat(Option<RepeatSpec>),
    /// Set, change or (`None`) remove the task's custom alert, in minutes before the due
    /// value. Needs a due date; tasks with alerts Twydo can't edit are refused.
    Alert(Option<crate::model::AlertOffset>),
    /// Set or add the custom field of that name; what is not given stays. A new field is for
    /// this time, with an empty value. `occurrence` is the stamp of the task the change was
    /// made on, `None` if it had none.
    SetField {
        name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        value: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        per: Option<Per>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        occurrence: Option<String>,
    },
    RemoveField {
        name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        occurrence: Option<String>,
    },
    /// Remove an unclear field by its position in the file of revision `rev`.
    RemoveFieldAt {
        index: u32,
        rev: String,
    },
    /// Put a tag on the task; one that is there stays as it is spelled.
    AddTag {
        name: String,
    },
    /// Take every spelling of the tag off the task.
    RemoveTag {
        name: String,
    },
}

/// A custom field of a new task.
#[derive(
    Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, schemars::JsonSchema,
)]
pub struct NewField {
    pub name: String,
    pub value: String,
    /// Absent means this time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub per: Option<Per>,
}

/// A task to create in `collection`.
#[derive(
    Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, schemars::JsonSchema,
)]
pub struct NewTask {
    pub collection: String,
    pub summary: String,
    pub description: Option<String>,
    pub due: Option<Due>,
    pub start: Option<Due>,
    pub parent: Option<String>,
    /// Recurrence anchored on the due date or start date.
    pub repeat: Option<RepeatSpec>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fields: Vec<NewField>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
}

impl NewTask {
    /// A plain task without dates, notes, parent or repeat.
    pub fn plain(collection: &str, summary: &str) -> NewTask {
        NewTask {
            collection: collection.to_string(),
            summary: summary.to_string(),
            description: None,
            due: None,
            start: None,
            parent: None,
            repeat: None,
            fields: Vec::new(),
            tags: Vec::new(),
        }
    }
}

/// A write operation on the task store.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, schemars::JsonSchema,
)]
pub enum Placement {
    Before,
    After,
}

/// A write operation on the task store.
// `Create` carries a whole `RepeatSpec`; ops are built one at a time, never in bulk.
#[allow(clippy::large_enum_variant)]
#[derive(
    Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, schemars::JsonSchema,
)]
pub enum Op {
    Create(NewTask),
    CreateAt {
        task: NewTask,
        anchor: String,
        placement: Placement,
    },
    Reorder {
        uid: String,
        anchor: String,
        placement: Placement,
    },
    Edit {
        uid: String,
        changes: Vec<Change>,
    },
    Complete {
        uid: String,
    },
    Reopen {
        uid: String,
    },
    Move {
        uid: String,
        to: String,
    },
    Delete {
        uid: String,
    },
    /// Close a task as not needed, with its open subtasks. A repeating one skips this occurrence.
    Cancel {
        uid: String,
    },
    /// Complete a task and cancel its open subtasks.
    CompleteCancelRest {
        uid: String,
    },
    /// A new open task made from an existing one, with all its subtasks open and without dates.
    Clone {
        uid: String,
    },
    /// Explicit membership change; collection is always a list id.
    Reparent {
        uid: String,
        collection: String,
        parent: Option<String>,
    },
    /// The edit form's save: `changes` to the task, then a move to list `to`, as one journal
    /// entry and one undo step. Either part may be empty (no changes, `to` = `None`).
    Save {
        uid: String,
        changes: Vec<Change>,
        to: Option<String>,
    },
    /// The same change to several tasks, as one journal entry and one undo step. The order of
    /// `uids` is the one the tasks take under a parent.
    Bulk {
        uids: Vec<String>,
        change: BulkChange,
    },
}

/// What [`Op::Bulk`] does to each of its tasks.
#[derive(
    Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, schemars::JsonSchema,
)]
pub enum BulkChange {
    /// Move to this list, to the top level there.
    MoveTo(String),
    /// Put under this parent, which is in the list of all the tasks.
    Under(String),
    /// Take the tags `remove` off, then put `add` on.
    Tags {
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        add: Vec<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        remove: Vec<String>,
    },
}

#[derive(Error, Debug)]
pub enum EditError {
    #[error("title must not be empty")]
    EmptyTitle,
    #[error("no VTODO in resource")]
    NoTodo,
    #[error("{0}")]
    Unsupported(String),
}

fn unsupported(msg: impl Into<String>) -> EditError {
    EditError::Unsupported(msg.into())
}

/// Set `DTSTAMP` and `LAST-MODIFIED` to `now` (UTC). A missing one is inserted: `DTSTAMP`
/// after `CREATED` (or at the default position), `LAST-MODIFIED` after `DTSTAMP`. A cancelled
/// task keeps the time it was cancelled.
pub fn touch(todo: &mut Component, now: DateTime<Utc>) {
    complete::keep_cancelled_at(todo, now);
    let stamp = now.format("%Y%m%dT%H%M%SZ").to_string();
    for (name, after) in [("DTSTAMP", "CREATED"), ("LAST-MODIFIED", "DTSTAMP")] {
        match todo.prop_mut(name) {
            Some(p) => {
                if !p.params.is_empty() {
                    p.set_params(Vec::new());
                }
                if p.value != stamp {
                    p.set_value(&stamp);
                }
            }
            None => {
                let after = todo.prop(after).is_some().then_some(after);
                todo.insert_prop(Property::new(name, Vec::new(), &stamp), after);
            }
        }
    }
}

fn the_todo(cal: &mut Calendar) -> Result<&mut Component, EditError> {
    let overrides = || unsupported("recurrence overrides are not supported");
    match cal.root.children_named("VTODO").count() {
        0 => return Err(EditError::NoTodo),
        1 => {}
        _ => return Err(overrides()),
    }
    let todo = cal
        .root
        .children_named_mut("VTODO")
        .next()
        .ok_or(EditError::NoTodo)?;
    if todo.prop("RECURRENCE-ID").is_some() {
        return Err(overrides());
    }
    Ok(todo)
}

/// Set a text property's raw value, keeping its bytes when the value does not change.
fn set_text(todo: &mut Component, name: &str, escaped: &str, after: &str) {
    match todo.prop_mut(name) {
        Some(p) if p.value == escaped => {}
        Some(p) => p.set_value(escaped),
        None => todo.insert_prop(Property::new(name, Vec::new(), escaped), Some(after)),
    }
}

fn set_summary(todo: &mut Component, s: &str) -> Result<(), EditError> {
    let s = s.trim();
    if s.is_empty() {
        return Err(EditError::EmptyTitle);
    }
    set_text(todo, "SUMMARY", &escape_text(s), "UID");
    Ok(())
}

pub(crate) fn set_date_prop(todo: &mut Component, name: &str, v: &IcalDateTime, after: &[&str]) {
    let (fresh, value) = format_date_time(v);
    let typed = |p: &Param| p.name == "VALUE" || p.name == "TZID";
    match todo.prop_mut(name) {
        Some(p) => {
            let mut params: Vec<Param> = Vec::new();
            for q in &p.params {
                if !typed(q) {
                    params.push(q.clone());
                } else if let Some(f) = fresh.iter().find(|f| f.name == q.name) {
                    params.push(f.clone());
                } else if !matches!(v, IcalDateTime::Date(_))
                    && matches!(q.values.as_slice(), [t] if t.eq_ignore_ascii_case("DATE-TIME"))
                {
                    // Redundant, but it is how the file says it.
                    params.push(q.clone());
                }
            }
            for f in &fresh {
                if !params.iter().any(|q| q.name == f.name) {
                    params.push(f.clone());
                }
            }
            if params != p.params {
                p.set_params(params);
            }
            if p.value != value {
                p.set_value(&value);
            }
        }
        None => {
            let after = after.iter().copied().find(|n| todo.prop(n).is_some());
            todo.insert_prop(Property::new(name, fresh, &value), after);
        }
    }
}
