//! The export method.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// What `export` answers: the schema v2 document `tdo export-json` prints, and how many
/// resources the read could not parse.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ExportResult {
    /// Resources that failed to parse and are missing from `document`.
    pub skipped: usize,
    /// Schema v2.
    pub document: serde_json::Value,
}
