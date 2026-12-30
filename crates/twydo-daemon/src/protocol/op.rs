//! The two schemas of [`Op`] in the protocol document. A client sends any operation, but it can
//! read only those it knew when its generation was released, and the answers that carry one
//! (the edit form's) hold no later one. So a new operation is an addition to the generation.

use std::borrow::Cow;

use schemars::{JsonSchema, Schema, SchemaGenerator};
use twydo_core::edit::Op;

/// The operations added since generation 8 was released. Empty it with the next generation.
const LATER: [&str; 4] = ["Clone", "Cancel", "CompleteCancelRest", "Bulk"];

/// An operation in an answer: the published definition `Op`, as it was released.
pub struct ReceivedOp;

/// An operation in a call: every one there is, written out in place.
pub struct SentOp;

impl JsonSchema for ReceivedOp {
    fn schema_name() -> Cow<'static, str> {
        "Op".into()
    }

    fn json_schema(g: &mut SchemaGenerator) -> Schema {
        let mut schema = Op::json_schema(g);
        if let Some(all) = schema.get_mut("oneOf").and_then(|v| v.as_array_mut()) {
            all.retain(|v| LATER.iter().all(|op| v["properties"].get(op).is_none()));
        }
        schema
    }
}

impl JsonSchema for SentOp {
    fn inline_schema() -> bool {
        true
    }

    fn schema_name() -> Cow<'static, str> {
        "SentOp".into()
    }

    fn json_schema(g: &mut SchemaGenerator) -> Schema {
        Op::json_schema(g)
    }
}
