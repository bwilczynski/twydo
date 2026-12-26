//! What the card says about a tag or field name while it is typed (tag hints design, section 4,
//! and completion design, section 5).

use std::ops::Range;

/// What to say about the name at the cursor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NameHint {
    /// Nothing is typed here: the names there are to choose from.
    Existing(Vec<String>),
    /// Nothing is typed and no task has one.
    NoneYet,
    /// The names the typed one is a part of, at least one, and the bytes of the text one
    /// replaces.
    Matches {
        names: Vec<String>,
        at: Range<usize>,
    },
    /// No task has this name yet.
    New,
    /// The name is whole, or cannot be one.
    Nothing,
}
