//! Twydo core library: data model, storage and views.

#[cfg(test)]
extern crate self as twydo_core;

pub mod alertinput;

pub mod admission;
pub mod backup;
pub mod config;
pub mod configfile;
pub mod conflicts;
pub mod dateinput;
pub mod details;
pub mod edit;
pub mod filters;
pub mod form;
pub mod format;
pub mod ical;
pub mod import;

pub mod lists;
pub mod model;
pub mod own;
pub mod recur;
pub mod remind;
pub mod repeatinput;
pub mod retired;
pub mod schema;
pub mod search;
pub mod store;
pub mod sync;
pub mod vdir;
pub mod views;
pub mod which;
