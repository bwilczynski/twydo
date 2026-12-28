//! The query method (search design §6).

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use twydo_core::model::fields::CustomField;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct TasksQueryParams {
    /// The search query, as typed.
    pub query: String,
}

/// The tasks a query found, in the order of the Search view. It is complete only when
/// `healthy`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct TasksQueryResult {
    pub healthy: bool,
    /// Why not, in fixed sentences.
    pub problems: Vec<String>,
    /// How many task ids have a queued edit, found or not; a moved task has two.
    pub pending: usize,
    /// How many tasks have an unresolved conflict, found or not.
    pub conflicts: usize,
    pub notices: Vec<String>,
    pub tasks: Vec<QueryTask>,
}

/// One task found. A script reads these names, so an empty value is `null`, never left out.
/// Dates, fields and the occurrence are written as in `export`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct QueryTask {
    pub uid: String,
    pub rev: String,
    pub title: String,
    pub list: String,
    pub list_name: String,
    /// `open`, `completed` or `cancelled`.
    pub status: String,
    pub completed: Option<String>,
    /// When a cancelled task was cancelled, as far as its file tells. A daemon from before
    /// cancelling leaves it out.
    #[serde(default)]
    pub cancelled: Option<String>,
    pub due: Option<String>,
    pub series_due: Option<String>,
    /// The raw repeat rule.
    pub repeat: Option<String>,
    pub after_done: bool,
    pub fields: Vec<CustomField>,
    pub tags: Vec<String>,
    pub occurrence: Option<String>,
    pub copy_of: Option<String>,
    pub parent: Option<String>,
    pub subtasks: Vec<String>,
    pub pending: bool,
    pub conflict: bool,
    /// Why the task is read-only.
    pub blocked: Option<String>,
}
