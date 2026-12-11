//! The offline import engine: converts a frozen 2Do-format account snapshot to Twydo's format.

use std::fmt;
use std::io;

use thiserror::Error;

pub mod classify;
pub mod compare;
pub mod convert;
pub mod inspect;
pub mod snapshot;
pub mod verify;

/// A downloaded resource, named by its collection id and its href on the server.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct ResourceKey {
    pub collection: String,
    pub href: String,
}

impl fmt::Display for ResourceKey {
    /// `<collection>/<file name>`, the file name being the last segment of the href.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let name = self.href.rsplit('/').next().unwrap_or(&self.href);
        write!(f, "{}/{name}", self.collection)
    }
}

#[derive(Debug, Error)]
pub enum ImportError {
    #[error("{0}")]
    Refused(String),
    #[error("the snapshot changed: {0}")]
    Changed(String),
    #[error("{0}")]
    Io(#[from] io::Error),
}
