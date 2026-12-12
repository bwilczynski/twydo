//! The identity of a CalDAV account as the import sees it: its URL, user, principal and home.

use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use super::ImportError;
use crate::config::SyncConfig;
use crate::lists::call::{Refused, wording};
use crate::lists::dav::{Collection, Dav, Listed, connect, normalized};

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

/// Whether an existing calendar of the new account blocks the import: a calendar that can hold
/// tasks must be empty; one advertised as holding none is checked by its actual bodies, which
/// must be recognisable events, journals or free-busy data without any task.
pub(super) fn blocks_import(list: &Collection<'_>, what: &str) -> Result<bool, ImportError> {
    let components = list.components().map_err(|e| refusal(what, e))?;
    if holds_tasks(&components) {
        return Ok(!list.entries().map_err(|e| refusal(what, e))?.is_empty());
    }
    let captured = list.capture().map_err(|e| refusal(what, e))?;
    for r in &captured.resources {
        let bytes = base64::Engine::decode(&base64::engine::general_purpose::STANDARD, &r.bytes)
            .map_err(|_| ImportError::Refused("a resource body is not valid".into()))?;
        let text = String::from_utf8_lossy(&bytes).to_ascii_uppercase();
        let known = ["BEGIN:VEVENT", "BEGIN:VJOURNAL", "BEGIN:VFREEBUSY"]
            .iter()
            .any(|k| text.contains(k));
        if text.contains("BEGIN:VTODO") || !known {
            return Ok(true);
        }
    }
    Ok(false)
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
    Ok(binding_of(&dav, sync, "cannot bind the account")?.0)
}

/// The binding and the calendars of its home, both from one principal lookup.
pub(super) fn binding_of(
    dav: &Dav,
    sync: &SyncConfig,
    what: &str,
) -> Result<(Binding, Vec<Listed>), ImportError> {
    let principal = dav.principal().map_err(|e| refusal(what, e))?;
    let (home, listed) = dav.list_home_of(&principal).map_err(|e| refusal(what, e))?;
    Ok((
        Binding {
            url: sync.url.clone(),
            username: sync.username.clone(),
            principal,
            home,
        },
        listed,
    ))
}

/// A URL as origin and decoded path; one that cannot be compared safely is refused.
fn parts(url: &str) -> Result<(String, String), ImportError> {
    normalized(url).ok_or_else(|| {
        ImportError::Refused(format!(
            "cannot compare the account URL {url} with the other"
        ))
    })
}

fn same(a: &(String, String), b: &(String, String)) -> bool {
    a == b
}

fn nested(a: &(String, String), b: &(String, String)) -> bool {
    a.0 == b.0 && format!("{}/", b.1).starts_with(&format!("{}/", a.1))
}

/// Refuses an old and a new account that are the same: equal principals, or homes that are equal
/// or where one lies below the other, comparing the normalized origin and decoded path.
pub fn different(old: &Binding, new: &Binding) -> Result<(), ImportError> {
    let (op, np) = (parts(&old.principal)?, parts(&new.principal)?);
    let (oh, nh) = (parts(&old.home)?, parts(&new.home)?);
    if same(&op, &np) {
        return Err(ImportError::Refused(
            "the old and the new account have the same principal".into(),
        ));
    }
    if same(&oh, &nh) || nested(&oh, &nh) || nested(&nh, &oh) {
        return Err(ImportError::Refused(
            "the old and the new account share a calendar home".into(),
        ));
    }
    Ok(())
}
