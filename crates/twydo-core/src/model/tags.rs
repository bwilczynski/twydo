//! Tags from `CATEGORIES` (tags design, section 3). Reading, and the rules a new tag follows.

use std::borrow::Cow;

use crate::ical::Component;
use crate::ical::value::unescape_text;

pub const MAX_TAGS: usize = 20;
/// In characters, after trimming.
pub const MAX_TAG: usize = 30;

/// The standard property; a task may have several, each a list.
pub(crate) const CATEGORIES: &str = "CATEGORIES";

/// The values of one raw list as written, split at its commas. A backslash is read together
/// with the next character, so an escaped comma stays and an escaped backslash does not hide
/// the comma after it. Decode each piece afterwards, not before.
pub fn segments(raw: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut start = 0;
    let mut chars = raw.char_indices();
    while let Some((i, c)) = chars.next() {
        match c {
            '\\' => {
                chars.next();
            }
            ',' => {
                out.push(&raw[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    out.push(&raw[start..]);
    out
}

/// Every tag of the component's own lines in file order, each once, as first spelled. Those of
/// other programs are taken whatever they look like: [`check_tag`] is for new ones.
pub fn read_tags(todo: &Component) -> Vec<String> {
    let mut tags: Vec<String> = Vec::new();
    for p in todo.props_named(CATEGORIES) {
        for segment in segments(&p.value) {
            let value = unescape_text(segment);
            let tag = value.trim();
            if !tag.is_empty() && !tags.iter().any(|t| same_tag(t, tag)) {
                tags.push(tag.to_string());
            }
        }
    }
    tags
}

/// Whether two names are one tag: case and surrounding space do not count, accents do.
pub fn same_tag(a: &str, b: &str) -> bool {
    a.trim().to_lowercase() == b.trim().to_lowercase()
}

/// The trimmed name of a new tag, or why it cannot be one.
pub fn check_tag(name: &str) -> Result<String, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("a tag needs a name".to_string());
    }
    if name.chars().count() > MAX_TAG {
        return Err(format!("a tag has at most {MAX_TAG} characters"));
    }
    if name.contains(',') {
        return Err("a tag cannot hold a comma".to_string());
    }
    if name.chars().any(char::is_control) {
        return Err("a tag cannot hold control characters".to_string());
    }
    if name.starts_with('#') {
        return Err("a tag cannot start with #".to_string());
    }
    Ok(name.to_string())
}

/// The name in what was typed for a tag: without one leading `#`, and after a `#` also without
/// the quotes and escapes that [`shown`] writes.
pub fn typed_name(typed: &str) -> Cow<'_, str> {
    let typed = typed.trim();
    let Some(name) = typed.strip_prefix('#') else {
        return Cow::Borrowed(typed);
    };
    let name = name.trim();
    let Some(inside) = name.strip_prefix('"').and_then(|n| n.strip_suffix('"')) else {
        return Cow::Borrowed(name);
    };
    // Any other backslash is an ordinary character, as in the search.
    let mut out = String::new();
    let mut chars = inside.chars().peekable();
    while let Some(c) = chars.next() {
        let escaped = (c == '\\').then(|| chars.next_if(|&n| n == '"' || n == '\\'));
        out.push(escaped.flatten().unwrap_or(c));
    }
    Cow::Owned(out.trim().to_string())
}

/// The tag as the search reads it: `#invoice`, or `#"pay later"` when the bare form would be
/// read as something else. Control characters show as spaces.
pub fn shown(tag: &str) -> String {
    let tag: String = tag
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let quote = tag.contains(char::is_whitespace)
        || tag.starts_with(['"', '(', ')'])
        || tag.ends_with(['(', ')']);
    if quote {
        let inside = tag.replace('\\', r"\\").replace('"', r#"\""#);
        format!("#\"{inside}\"")
    } else {
        format!("#{tag}")
    }
}
