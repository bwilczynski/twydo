//! The `filters.*` methods: changing `[[filters]]` in `config.toml` (saved filters design §7).
//! What each was planned on goes with it, so a filter changed meanwhile is never overwritten.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use twydo_core::filters::Filter;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct FilterCreateParams {
    pub filter: Filter,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct FilterUpdateParams {
    /// The filter as the client saw it.
    pub expected: Filter,
    pub filter: Filter,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct FilterDeleteParams {
    /// The filter as the client saw it.
    pub expected: Filter,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct FilterReorderParams {
    /// Every filter as the client saw them, in their old order.
    pub expected: Vec<Filter>,
    /// Their names in the new order.
    pub names: Vec<String>,
}

/// The change is in the file, and in every snapshot from `revision` on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct FiltersResult {
    pub revision: u64,
}
