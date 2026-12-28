//! The backup methods (task backups design, sections 7 and 11).

use std::path::PathBuf;

use chrono::{DateTime, Utc};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use twydo_core::backup::keeper::{Brief, Warning};
use twydo_core::backup::overview::Entry;
use twydo_core::backup::restore::Selection;
use twydo_core::backup::store::Affected;

/// The backups in short, part of `status.get`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct BackupBrief {
    /// Whether automatic backups are on.
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last: Option<Brief>,
    /// The last check that went well, whether it wrote a backup or found nothing new.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checked: Option<DateTime<Utc>>,
    /// Why no backup can be made, and since when.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_since: Option<DateTime<Utc>>,
    /// Sudden losses the user has not dismissed.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<Warning>,
    /// How many backups were found damaged.
    #[serde(default)]
    pub damaged: usize,
}

/// `backup.status`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct BackupStatus {
    pub brief: BackupBrief,
    /// The backup folder; absent before the first backup.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub store: Option<PathBuf>,
    /// Stores for the same tasks that Twydo does not write to.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub other_stores: Vec<PathBuf>,
    pub count: usize,
    pub bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_check: Option<DateTime<Utc>>,
    /// The newest one with tasks and nothing in doubt.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub complete: Option<Brief>,
    /// What was in doubt at the last check.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub incomplete: Vec<Affected>,
    /// Abandoned operations that keep marking backups (`tdo backup settle`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unclear: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub damaged: Vec<String>,
}

/// `backup.create`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct BackupMade {
    pub entry: Entry,
}

/// `backup.init`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct BackupInitResult {
    pub store: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct BackupFindParams {
    /// Searched in titles and notes, ignoring case.
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct BackupDiffParams {
    /// A backup id, or `latest`.
    pub id: String,
    /// Another backup to compare with instead of the current tasks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub against: Option<String>,
    /// A list's id or unique name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub list: Option<String>,
    /// A task's UID.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct BackupVerifyParams {
    /// A backup id, or `latest`; absent for all.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct BackupDismissParams {
    /// The backup with the warning.
    pub id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct BackupSettleParams {
    /// An operation from `backup.status` `unclear`.
    pub operation: String,
}

/// `backup.lists`: the lists of one backup.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct BackupListsParams {
    /// A backup id, or `latest`.
    pub id: String,
}

/// `backup.preview`: what a restore would do, without doing it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct RestorePreviewParams {
    /// A backup id, or `latest`.
    pub id: String,
    pub selection: Selection,
    /// Another backup folder to read, as the daemon sees it: a whole path. Nothing is written
    /// to it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<PathBuf>,
}

/// `backup.restore`: starts the job that carries out a preview.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct RestoreParams {
    pub request_id: String,
    /// The previewed backup's id.
    pub id: String,
    pub selection: Selection,
    /// The preview's: if a restore would now do something else, it is refused.
    pub digest: String,
    /// The preview's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<PathBuf>,
}
