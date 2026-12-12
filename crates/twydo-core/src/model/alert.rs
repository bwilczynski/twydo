//! The editable alert field of a standard task.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Whole minutes before the due value, at least one.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(try_from = "u32", into = "u32")]
pub struct AlertOffset(u32);

impl AlertOffset {
    pub fn new(minutes: u32) -> Option<Self> {
        (minutes > 0).then_some(Self(minutes))
    }

    pub fn minutes(self) -> u32 {
        self.0
    }
}

impl TryFrom<u32> for AlertOffset {
    type Error = &'static str;
    fn try_from(minutes: u32) -> Result<Self, Self::Error> {
        Self::new(minutes).ok_or("an alert offset must be at least one minute")
    }
}

impl From<AlertOffset> for u32 {
    fn from(o: AlertOffset) -> u32 {
        o.0
    }
}

/// What Twydo can edit of a task's alerts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum CustomAlert {
    /// No alert.
    #[default]
    None,
    /// A single editable alert at the due time.
    AtDue,
    /// One alert before the due value.
    One(AlertOffset),
    /// Alerts outside the supported editable shape.
    Unsupported,
}
