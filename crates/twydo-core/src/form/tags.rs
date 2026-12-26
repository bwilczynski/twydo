//! The card's Tags row (tags design, sections 3 to 6): the tags as one text, and the changes a
//! save and a rebase take from it.

use std::borrow::Cow;
use std::ops::Range;

use crate::edit::Change;
use crate::model::Task;
use crate::model::nameindex::{NameIndex, key};
use crate::model::tags::{check_tag, same_tag, shown, typed_name};

/// The card's tags, beside its other fields.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TagDraft {
    /// The names, separated by commas, as typed.
    pub text: String,
    /// Stored tags the text cannot give back: shown, never written.
    kept: Vec<String>,
    /// The text of the saved version.
    opened: String,
}

/// What to say about the name at the cursor (tag hints design, section 4).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TagHint {
    /// Nothing is typed here: the tags there are to choose from.
    Existing(Vec<String>),
    /// Nothing is typed and no task has a tag.
    NoTags,
    /// The tags the name is a part of, at least one, and the bytes of the text one replaces.
    Matches {
        names: Vec<String>,
        at: Range<usize>,
    },
    /// A save would make this tag.
    New,
    /// The name is a whole tag, or cannot be one.
    Nothing,
}

/// One name in the row's text.
#[derive(Clone)]
struct Name<'a> {
    /// As typed, trimmed.
    typed: &'a str,
    /// See [`typed_name`].
    name: Cow<'a, str>,
}

/// The names in `text`, blanks skipped, each tag once.
fn names(text: &str) -> Vec<Name<'_>> {
    let mut out: Vec<Name> = Vec::new();
    for typed in text.split(',').map(str::trim) {
        let name = typed_name(typed);
        if !name.is_empty() && !has(&out, &name) {
            out.push(Name { typed, name });
        }
    }
    out
}

fn has(names: &[Name], tag: &str) -> bool {
    names.iter().any(|n| same_tag(&n.name, tag))
}

/// Whether the row can hold the stored tag and give it back unchanged.
fn reads_back(tag: &str) -> bool {
    !tag.chars().any(char::is_control)
        && matches!(&names(tag)[..], [Name { name, .. }] if name == tag)
}

fn join<'a>(tags: impl IntoIterator<Item = &'a str>) -> String {
    tags.into_iter().collect::<Vec<_>>().join(", ")
}

impl TagDraft {
    pub(super) fn open(task: &Task) -> TagDraft {
        let (plain, kept): (Vec<&String>, Vec<&String>) =
            task.tags.iter().partition(|t| reads_back(t));
        let text = join(plain.iter().map(|t| t.as_str()));
        TagDraft {
            opened: text.clone(),
            text,
            kept: kept.into_iter().cloned().collect(),
        }
    }

    /// Stored tags the text does not hold; only the CLI can remove them.
    pub fn kept(&self) -> &[String] {
        &self.kept
    }

    /// The hint for the name the cursor is in, at byte `caret` of the text: the one before a
    /// comma it stands on. Names in the row already are not offered again.
    pub fn hint(&self, caret: usize, index: &NameIndex) -> TagHint {
        if !self.text.is_char_boundary(caret) {
            return TagHint::Nothing;
        }
        let start = self.text[..caret].rfind(',').map_or(0, |i| i + 1);
        let end = self.text[caret..]
            .find(',')
            .map_or(self.text.len(), |i| caret + i);
        let part = &self.text[start..end];
        let typed = part.trim();
        let name = typed_name(typed);
        if name.is_empty() && index.is_empty() {
            return TagHint::NoTags;
        }
        if !name.is_empty() && index.has(&name) {
            return TagHint::Nothing;
        }
        let others = [&self.text[..start], &self.text[end..]];
        let taken: Vec<String> = others
            .iter()
            .flat_map(|text| names(text))
            .map(|n| key(&n.name))
            .chain(self.kept.iter().map(|k| key(k)))
            .collect();
        let found: Vec<String> = index
            .matching(&name)
            .into_iter()
            .filter_map(|e| e.writable.clone())
            .filter(|n| !taken.contains(&key(n)))
            .collect();
        if name.is_empty() {
            return TagHint::Existing(found);
        }
        if !found.is_empty() {
            let from = start + (part.len() - part.trim_start().len());
            return TagHint::Matches {
                names: found,
                at: from..from + typed.len(),
            };
        }
        match check_tag(&name) {
            Ok(_) => TagHint::New,
            Err(_) => TagHint::Nothing,
        }
    }

    /// The names removed here and those added here.
    fn diff(&self) -> (Vec<Name<'_>>, Vec<Name<'_>>) {
        let (was, now) = (names(&self.opened), names(&self.text));
        let kept = |n: &Name| self.kept.iter().any(|k| same_tag(k, &n.name));
        let added = now
            .iter()
            .filter(|n| !has(&was, &n.name) && !kept(n))
            .cloned()
            .collect();
        let removed = was.into_iter().filter(|n| !has(&now, &n.name)).collect();
        (removed, added)
    }

    /// Whether a save would write tags, or refuse what was typed.
    pub fn is_dirty(&self) -> bool {
        let (removed, added) = self.diff();
        !removed.is_empty() || !added.is_empty()
    }

    /// What was typed and is not saved yet, each as a message names it.
    pub fn typed(&self) -> Vec<String> {
        let (removed, added) = self.diff();
        let removed = removed
            .iter()
            .map(|n| format!("\u{2212}{}", shown(&n.name)));
        let added = added.iter().map(|n| format!("+{}", shown(&n.name)));
        removed.chain(added).collect()
    }

    /// Removals, then additions. Only the added names are checked.
    pub fn changes(&self) -> Result<Vec<Change>, String> {
        let (removed, added) = self.diff();
        let mut out: Vec<Change> = removed
            .iter()
            .map(|n| Change::RemoveTag {
                name: n.name.to_string(),
            })
            .collect();
        for n in added {
            let name = check_tag(&n.name).map_err(|e| format!("tags: {e}"))?;
            out.push(Change::AddTag { name });
        }
        Ok(out)
    }

    /// Carry what was changed here onto `onto`, the tags of the saved version. A name that
    /// cannot be added stays as typed, and the whole text when the saved tags did not change.
    pub fn rebase(&self, onto: &mut TagDraft) {
        if self.text == self.opened {
            return;
        }
        let (was, saved) = (names(&self.opened), names(&onto.opened));
        if was.len() == saved.len() && was.iter().all(|n| has(&saved, &n.name)) {
            onto.text = self.text.clone();
            return;
        }
        let (removed, added) = self.diff();
        let mut out = names(&onto.text);
        out.retain(|n| !has(&removed, &n.name));
        for n in added {
            let there = has(&out, &n.name) || onto.kept.iter().any(|k| same_tag(k, &n.name));
            if !there {
                out.push(n);
            }
        }
        let text = join(out.iter().map(|n| match check_tag(&n.name) {
            Ok(_) => &n.name,
            Err(_) => n.typed,
        }));
        onto.text = text;
    }
}
