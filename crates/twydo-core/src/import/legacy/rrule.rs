use crate::model::repeat::{RRule, RepeatError, parse_parts};

/// Legacy files tolerate empty and repeated parts, and retain unknown fields.
pub(in crate::import) fn parse_rrule(raw: &str) -> Result<RRule, RepeatError> {
    let text = raw.trim();
    let text = text.strip_prefix("RRULE:").unwrap_or(text);
    parse_parts(text.split(';').filter(|part| !part.trim().is_empty()))
}
