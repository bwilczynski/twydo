//! Custom fields and the occurrence stamp (custom fields design, section 4). The model and the reader;
//! `edit/own/fields.rs` writes them.

use std::collections::HashMap;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::ical::value::unescape_text;
use crate::ical::{Component, Property};

pub const MAX_FIELDS: usize = 20;
/// In characters, after trimming.
pub const MAX_NAME: usize = 30;
/// In characters, decoded.
pub const MAX_VALUE: usize = 500;

/// One property per field, so this one repeats by design.
pub(crate) const FIELD: &str = "X-TWYDO-FIELD";
/// Tells one occurrence of a task from the next.
pub(crate) const OCCURRENCE: &str = "X-TWYDO-OCCURRENCE";

/// What a value belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Per {
    Series,
    Occurrence,
}

impl Per {
    pub fn words(self) -> &'static str {
        match self {
            Per::Series => "every time",
            Per::Occurrence => "this time",
        }
    }
}

/// Why a field from another program is not taken at its word, in the order they apply.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Unclear {
    Kind,
    Name,
    Duplicate,
    Value,
}

impl Unclear {
    pub fn words(self) -> &'static str {
        match self {
            Unclear::Kind => "kind unknown",
            Unclear::Name => "name not valid",
            Unclear::Duplicate => "name used twice",
            Unclear::Value => "value not valid",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct CustomField {
    /// As written; empty when `X-NAME` is missing, repeated or a list.
    pub name: String,
    /// Decoded; `None` exactly when the kind is unclear.
    pub value: Option<String>,
    pub per: Option<Per>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unclear: Option<Unclear>,
}

/// Whether two names are one: case and surrounding space do not count.
pub fn same_name(a: &str, b: &str) -> bool {
    name_key(a) == name_key(b)
}

/// What [`same_name`] compares.
pub(crate) fn name_key(name: &str) -> String {
    name.trim().to_lowercase()
}

/// The trimmed name, or why it cannot be one.
pub fn check_name(name: &str) -> Result<String, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("a field needs a name".to_string());
    }
    if name.chars().count() > MAX_NAME {
        return Err(format!("a field name has at most {MAX_NAME} characters"));
    }
    if name
        .chars()
        .any(|c| c.is_control() || matches!(c, '"' | ':' | ';' | ',' | '='))
    {
        return Err("a field name cannot hold control characters or \" : ; , =".to_string());
    }
    Ok(name.to_string())
}

/// Why `value` cannot be a field's value.
pub fn check_value(value: &str) -> Result<(), String> {
    if value.chars().count() > MAX_VALUE {
        return Err(format!("a field value has at most {MAX_VALUE} characters"));
    }
    if value.chars().any(char::is_control) {
        return Err("a field value is one line without control characters".to_string());
    }
    Ok(())
}

/// Whether a change of a field belongs to one occurrence, and so must name it. `stored` is the
/// field's [`CustomField::per`], or `None` when there is no such field; `result` is the kind it
/// gets, or `None` when it is removed.
pub fn tied_to_occurrence(stored: Option<Option<Per>>, result: Option<Per>) -> bool {
    match result {
        Some(kind) => kind == Per::Occurrence || stored.is_some_and(|stored| stored != Some(kind)),
        None => stored.is_some_and(|stored| stored != Some(Per::Series)),
    }
}

/// The only value of the only parameter of that name.
fn single<'a>(p: &'a Property, name: &str) -> Option<&'a str> {
    let mut params = p
        .params
        .iter()
        .filter(|a| a.name.eq_ignore_ascii_case(name));
    match (params.next(), params.next()) {
        (Some(a), None) => match a.values.as_slice() {
            [v] => Some(v),
            _ => None,
        },
        _ => None,
    }
}

/// The kind of one field property, when it is clear.
pub(crate) fn kind_of(p: &Property) -> Option<Per> {
    let v = single(p, "X-PER")?;
    if v.eq_ignore_ascii_case("SERIES") {
        Some(Per::Series)
    } else if v.eq_ignore_ascii_case("OCCURRENCE") {
        Some(Per::Occurrence)
    } else {
        None
    }
}

/// Every field of the component in file order, so a position is an index into the result.
pub(crate) fn read_fields(todo: &Component) -> Vec<CustomField> {
    let found: Vec<(&Property, &str)> = todo
        .props_named(FIELD)
        .map(|p| (p, single(p, "X-NAME").unwrap_or_default()))
        .collect();
    let mut uses: HashMap<String, usize> = HashMap::new();
    for (_, name) in &found {
        *uses.entry(name_key(name)).or_default() += 1;
    }
    found
        .into_iter()
        .map(|(p, name)| {
            let per = kind_of(p);
            let value = unescape_text(&p.value);
            let unclear = if per.is_none() {
                Some(Unclear::Kind)
            } else if check_name(name).is_err() {
                Some(Unclear::Name)
            } else if uses[&name_key(name)] > 1 {
                Some(Unclear::Duplicate)
            } else if check_value(&value).is_err() {
                Some(Unclear::Value)
            } else {
                None
            };
            CustomField {
                name: name.to_string(),
                value: per.map(|_| value),
                per,
                unclear,
            }
        })
        .collect()
}

/// The stamp of the component's occurrence; none before it first advanced.
pub(crate) fn stamp_of(todo: &Component) -> Option<String> {
    let stamp = todo.prop(OCCURRENCE)?.value.trim();
    (!stamp.is_empty()).then(|| stamp.to_string())
}
