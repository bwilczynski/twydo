//! Params and results of the conflict methods (`conflicts.list`, `conflicts.resolve`) and the
//! journal methods (`journal.list`, `journal.recover`, `journal.revert`, `journal.abandon`).

use chrono::{DateTime, Utc};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use twydo_core::config::StorageFormat;
use twydo_core::conflicts::{
    Conflict, ConflictKind, ConflictState, FieldDiff, Side, TagDiff, field_differences,
    tag_differences, tags_of,
};
use twydo_core::store::journal::{Entry, RecoveryReport, Stage};
use twydo_core::sync::resolve::Resolution;

/// What kind of disagreement a conflict is (mirrors the core's `ConflictKind`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[schemars(transform = super::open_enum)]
pub enum WireConflictKind {
    BothChanged,
    LocalDeleteRemoteEdit,
    RemoteDeleteLocalEdit,
    Journal,
    /// A value this client does not know: a newer daemon sent it. Never sent by the daemon
    /// this client was built with; see "Unknown values" in the daemon spec §6.2.
    #[serde(other)]
    #[schemars(skip)]
    Unknown,
}

/// Where a conflict is in its life (mirrors the core's `ConflictState`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[schemars(transform = super::open_enum)]
pub enum WireConflictState {
    Open,
    Chosen,
    Resolved,
    Superseded,
    /// A value this client does not know: a newer daemon sent it. Never sent by the daemon
    /// this client was built with; see "Unknown values" in the daemon spec §6.2.
    #[serde(other)]
    #[schemars(skip)]
    Unknown,
}

/// Which copy of a task (mirrors the core's `Side`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[schemars(transform = super::open_enum)]
pub enum WireSide {
    Local,
    Remote,
    /// A value this client does not know: a newer daemon sent it. Never sent by the daemon
    /// this client was built with; see "Unknown values" in the daemon spec §6.2.
    #[serde(other)]
    #[schemars(skip)]
    Unknown,
}

impl From<ConflictKind> for WireConflictKind {
    fn from(k: ConflictKind) -> Self {
        match k {
            ConflictKind::BothChanged => WireConflictKind::BothChanged,
            ConflictKind::LocalDeleteRemoteEdit => WireConflictKind::LocalDeleteRemoteEdit,
            ConflictKind::RemoteDeleteLocalEdit => WireConflictKind::RemoteDeleteLocalEdit,
            ConflictKind::Journal => WireConflictKind::Journal,
        }
    }
}

impl From<ConflictState> for WireConflictState {
    fn from(s: ConflictState) -> Self {
        match s {
            ConflictState::Open => WireConflictState::Open,
            ConflictState::Chosen => WireConflictState::Chosen,
            ConflictState::Resolved => WireConflictState::Resolved,
            ConflictState::Superseded => WireConflictState::Superseded,
        }
    }
}

impl From<Side> for WireSide {
    fn from(s: Side) -> Self {
        match s {
            Side::Local => WireSide::Local,
            Side::Remote => WireSide::Remote,
        }
    }
}

/// One unresolved conflict.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ConflictView {
    pub id: String,
    pub uid: String,
    pub collection: String,
    /// Vdir-relative path of the task's file.
    pub path: String,
    /// The task's `SUMMARY` from either version (local first); absent when neither has one.
    pub title: Option<String>,
    pub kind: WireConflictKind,
    /// True while vdirsyncer still keeps the two sides apart: only local or remote can be kept.
    pub held: bool,
    pub state: WireConflictState,
    /// The side chosen, once a held conflict has one (applied on the next sync).
    pub choice: Option<WireSide>,
    pub detected: DateTime<Utc>,
    /// The storage format the conflict was detected under; omitted for the legacy format.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub storage: Option<StorageFormat>,
    /// The custom fields the two versions differ in; empty when either version was deleted.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fields: Vec<FieldDiff>,
    /// The tags only one of the two versions has; absent when they have the same ones or
    /// either version was deleted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tags: Option<TagDiff>,
}

/// Result of `conflicts.list`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ConflictList {
    pub conflicts: Vec<ConflictView>,
}

/// Params of `conflicts.show`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ConflictsShowParams {
    pub id: String,
}

/// The fields `tdo conflicts show` prints of one version of a task.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct VersionView {
    pub summary: Option<String>,
    pub due: Option<String>,
    pub status: Option<String>,
    pub last_modified: Option<String>,
    /// All tags of this version; empty when it has none or cannot be read.
    #[serde(default)]
    pub tags: Vec<String>,
    /// Absolute path of the kept copy; absent for the current version, whose path is `vdir_file`.
    pub file: Option<PathBuf>,
}

/// Result of `conflicts.show`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ConflictDetail {
    pub conflict: ConflictView,
    /// `None` means the version was deleted.
    pub local: Option<VersionView>,
    /// `None` means the version was deleted.
    pub remote: Option<VersionView>,
    /// The task as the vdir holds it now; `None` when its file is absent.
    pub current: Option<VersionView>,
    /// Absolute path of the task's file in the vdir.
    pub vdir_file: PathBuf,
}

impl VersionView {
    pub fn of(text: &str, file: Option<PathBuf>) -> VersionView {
        VersionView {
            summary: Conflict::field(text, "SUMMARY"),
            due: Conflict::field(text, "DUE"),
            status: Conflict::field(text, "STATUS"),
            last_modified: Conflict::field(text, "LAST-MODIFIED"),
            tags: tags_of(text).unwrap_or_default(),
            file,
        }
    }
}

impl ConflictView {
    /// The label after the title: `" (new format)"` for a conflict of the new storage format,
    /// empty for a legacy one.
    pub fn format_label(&self) -> &'static str {
        match self.storage {
            Some(StorageFormat::New) => " (new format)",
            _ => "",
        }
    }

    pub fn of(c: &Conflict) -> ConflictView {
        ConflictView {
            id: c.id.clone(),
            uid: c.uid.clone(),
            collection: c.collection.clone(),
            path: c.path.clone(),
            title: c.title_opt(),
            kind: c.kind.into(),
            held: c.held,
            state: c.state.into(),
            choice: c.choice.map(Into::into),
            detected: c.detected,
            storage: (!c.storage.is_legacy()).then_some(c.storage),
            fields: match (&c.local, &c.remote) {
                (Some(local), Some(remote)) => field_differences(local, remote),
                _ => Vec::new(),
            },
            tags: match (&c.local, &c.remote) {
                (Some(local), Some(remote)) => tag_differences(local, remote),
                _ => None,
            },
        }
    }
}

/// Which version to keep.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum WireKeep {
    Local,
    Remote,
    /// The task as the vdir holds it now (not for a held conflict).
    Current,
}

/// Params of `conflicts.resolve`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ConflictsResolveParams {
    pub request_id: String,
    pub id: String,
    pub keep: WireKeep,
}

/// What a resolution did (mirrors the core's `Resolution`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[schemars(transform = super::open_enum)]
pub enum WireResolution {
    /// A held conflict: the choice is recorded and the next sync applies it.
    Recorded,
    /// The vdir already held the kept version.
    AlreadyInPlace,
    /// The kept version was written to the vdir (`op_id` names the journal entry).
    Written,
    /// The conflict is closed and the vdir file left as it is.
    KeptCurrent,
    /// A value this client does not know: a newer daemon sent it. Never sent by the daemon
    /// this client was built with; see "Unknown values" in the daemon spec §6.2.
    #[serde(other)]
    #[schemars(skip)]
    Unknown,
}

/// Result of `conflicts.resolve`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ResolveResult {
    pub resolution: WireResolution,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub op_id: Option<String>,
    /// The confirmation, in the words `tdo conflicts resolve` uses.
    pub message: String,
}

impl ResolveResult {
    pub fn of(r: &Resolution) -> ResolveResult {
        let (resolution, op_id) = match r {
            Resolution::Recorded => (WireResolution::Recorded, None),
            Resolution::AlreadyInPlace => (WireResolution::AlreadyInPlace, None),
            Resolution::Written(op) => (WireResolution::Written, Some(op.clone())),
            Resolution::KeptCurrent => (WireResolution::KeptCurrent, None),
        };
        ResolveResult {
            resolution,
            op_id,
            message: r.message().to_string(),
        }
    }
}

/// Where a journal entry is in its life (mirrors the core's `Stage`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[schemars(transform = super::open_enum)]
pub enum WireStage {
    Prepared,
    Applied,
    Abandoned,
    /// A value this client does not know: a newer daemon sent it. Never sent by the daemon
    /// this client was built with; see "Unknown values" in the daemon spec §6.2.
    #[serde(other)]
    #[schemars(skip)]
    Unknown,
}

impl From<Stage> for WireStage {
    fn from(s: Stage) -> Self {
        match s {
            Stage::Prepared => WireStage::Prepared,
            Stage::Applied => WireStage::Applied,
            Stage::Abandoned => WireStage::Abandoned,
        }
    }
}

/// One journal entry, as `tdo op journal` lists it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct JournalEntryView {
    pub id: String,
    pub created: DateTime<Utc>,
    pub kind: String,
    pub stage: WireStage,
    pub uids: Vec<String>,
    /// When a sync confirmed the server holds the entry's result.
    pub synced: Option<DateTime<Utc>>,
    /// The client request behind the entry, if one made it.
    pub request_id: Option<String>,
}

impl JournalEntryView {
    pub fn of(e: &Entry) -> JournalEntryView {
        JournalEntryView {
            id: e.id.clone(),
            created: e.created,
            kind: e.kind.clone(),
            stage: e.stage.into(),
            uids: e.uids.clone(),
            synced: e.synced,
            request_id: e.request.as_ref().map(|r| r.request_id.clone()),
        }
    }
}

/// An entry recovery could not finish.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct StuckView {
    pub id: String,
    pub reason: String,
}

/// Result of `journal.recover`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct RecoverResult {
    /// Ids of the entries rolled forward to applied.
    pub resumed: Vec<String>,
    pub stuck: Vec<StuckView>,
}

impl RecoverResult {
    pub fn of(r: &RecoveryReport) -> RecoverResult {
        RecoverResult {
            resumed: r.resumed.clone(),
            stuck: r
                .stuck
                .iter()
                .map(|(id, reason)| StuckView {
                    id: id.clone(),
                    reason: reason.clone(),
                })
                .collect(),
        }
    }
}

/// Params of `journal.revert`: undoes the applied entry `op_id`, whoever wrote it. The revert
/// is not on any session's undo stack.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct JournalRevertParams {
    pub session: String,
    pub request_id: String,
    pub op_id: String,
}

/// Params of `journal.abandon`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct JournalAbandonParams {
    pub request_id: String,
    pub op_id: String,
}

/// Result of `journal.abandon`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct AbandonResult {
    /// False when the entry was already abandoned.
    pub abandoned: bool,
}

/// Which field `input.parse` reads text for.
///
/// Clients send this value and the daemon reads it, so it is a closed enum: a daemon that
/// does not know a field answers `invalid` through the ordinary params check.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum InputField {
    Due,
    Start,
    Repeat,
}

/// Params of `input.parse`: typed text of a date or repeat field, read with the grammar the
/// TUI uses.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct InputParseParams {
    pub field: InputField,
    pub text: String,
    /// The day "today" means; defaults to today in the configured time zone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub today: Option<chrono::NaiveDate>,
    /// The date a repeat description follows (the task's due date, else today); defaults to
    /// none. Only the repeat field reads it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anchor: Option<chrono::NaiveDate>,
}

/// A parsed repeat rule.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ParsedRepeat {
    /// The rule as RRULE text.
    pub rrule: String,
    pub from_completion: bool,
    /// The rule in the form `Op` takes (`repeat` of a `set` or a `create`).
    pub spec: twydo_core::repeatinput::RepeatSpec,
}

/// Result of `input.parse`. Empty text clears the field: `cleared` is true and the rest is
/// empty. A date field fills `due` (for `start` too: it is the date the field takes).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct InputParsed {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub due: Option<twydo_core::edit::Due>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repeat: Option<ParsedRepeat>,
    pub cleared: bool,
    /// The preview line the TUI shows under the field.
    pub description: String,
}
