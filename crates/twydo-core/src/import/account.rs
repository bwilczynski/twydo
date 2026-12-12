//! The identity of a CalDAV account as the import sees it: its URL, user, principal and home.

use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use super::ImportError;
use crate::config::SyncConfig;
use crate::lists::call::{Refused, wording};
use crate::lists::dav::{Dav, connect};

/// How long one import step may talk to a server.
const STEP: Duration = Duration::from_secs(30 * 60);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Binding {
    pub url: String,
    pub username: String,
    /// The principal's absolute URL.
    pub principal: String,
    /// The calendar home's absolute URL, with a trailing slash.
    pub home: String,
}

/// Whether a collection with these supported component names can hold tasks: the server states
/// no restriction, or lists `VTODO` in any letter case.
pub(super) fn holds_tasks(components: &Option<Vec<String>>) -> bool {
    components
        .as_ref()
        .is_none_or(|c| c.iter().any(|name| name.eq_ignore_ascii_case("VTODO")))
}

pub(super) fn refusal(what: &str, error: Refused) -> ImportError {
    ImportError::Refused(format!("{what}: {}", wording(error.code)))
}

pub(super) fn client(sync: &SyncConfig, what: &str) -> Result<Dav, ImportError> {
    connect(sync, Instant::now() + STEP).map_err(|e| refusal(what, e))
}

/// Connects to `sync` and records its principal and calendar home.
pub fn bind(sync: &SyncConfig) -> Result<Binding, ImportError> {
    let dav = client(sync, "cannot connect")?;
    binding_of(&dav, sync, "cannot bind the account")
}

pub(super) fn binding_of(dav: &Dav, sync: &SyncConfig, what: &str) -> Result<Binding, ImportError> {
    let principal = dav.principal().map_err(|e| refusal(what, e))?;
    let (home, _) = dav.list_home_exact().map_err(|e| refusal(what, e))?;
    Ok(Binding {
        url: sync.url.clone(),
        username: sync.username.clone(),
        principal,
        home,
    })
}

fn same(a: &str, b: &str) -> bool {
    a.trim_end_matches('/') == b.trim_end_matches('/')
}

fn nested(a: &str, b: &str) -> bool {
    let (a, b) = (
        format!("{}/", a.trim_end_matches('/')),
        b.trim_end_matches('/'),
    );
    format!("{b}/").starts_with(&a)
}

/// Refuses an old and a new account that are the same: equal principals, or homes that are equal
/// or where one lies below the other.
pub fn different(old: &Binding, new: &Binding) -> Result<(), ImportError> {
    if same(&old.principal, &new.principal) {
        return Err(ImportError::Refused(
            "the old and the new account have the same principal".into(),
        ));
    }
    if same(&old.home, &new.home) || nested(&old.home, &new.home) || nested(&new.home, &old.home) {
        return Err(ImportError::Refused(
            "the old and the new account share a calendar home".into(),
        ));
    }
    Ok(())
}
