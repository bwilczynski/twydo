//! Explicit collection requests and reconciliation; never an automatic write queue.
use std::collections::HashMap;
use std::fs;

use chrono::Utc;
use serde_json::{Value, json};

use crate::store::bind_vdir_state;

use super::operation::{self, ListOperation, Phase};
use super::order;
use super::{ListError, ListService, ListState, plain_id};
use super::{
    call::{RemoteRequest, wording},
    engine,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ListRequest {
    Create {
        id: String,
        name: String,
        color: (u8, u8, u8),
    },
    Edit {
        id: String,
        name: String,
        color: Option<(u8, u8, u8)>,
        expected: ListState,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ListResult {
    Saved {
        operation: String,
        state: ListState,
    },
    DeletePreview(super::backup::DeletePreview),
    /// The collection was deleted on the server and retired locally; `retired` is the id of
    /// the preserved local copy (see [`crate::retired`]).
    Deleted {
        operation: String,
        collection: String,
        name: String,
        backup: String,
        retired: String,
    },
    Exported {
        backup: String,
        destination: std::path::PathBuf,
    },
    /// A heading's lists were reordered: `written` positions were saved, and `states` is every
    /// reordered list as it now stands, in the new order.
    Reordered {
        written: usize,
        states: Vec<ListState>,
    },
}

fn progress(done: usize, total: usize, error: ListError) -> ListError {
    ListError::Refused(format!("saved {done} of {total} list positions: {error}"))
}

fn color_hex(color: (u8, u8, u8)) -> String {
    format!("#{:02X}{:02X}{:02X}", color.0, color.1, color.2)
}

fn validate(id: &str, name: &str) -> Result<(), ListError> {
    if !plain_id(id) || id.contains(['%', '?', '#', ':', '\\']) || id.chars().any(char::is_control)
    {
        return Err(ListError::Refused("invalid list identity".into()));
    }
    if name.trim().is_empty() || name.len() > 1024 || name.chars().any(char::is_control) {
        return Err(ListError::Refused(
            "list name must be nonempty, at most 1024 bytes, without control characters".into(),
        ));
    }
    Ok(())
}

impl ListService {
    pub(super) fn validate_binding(&self) -> Result<(), ListError> {
        if let Some(path) = &self.config_path {
            let saved =
                crate::config::Config::load(path).map_err(|e| ListError::Refused(e.to_string()))?;
            if saved.storage != self.config.storage
                || saved.sync != self.config.sync
                || std::path::absolute(saved.state_dir())?
                    != std::path::absolute(self.config.state_dir())?
                || fs::canonicalize(&saved.vdir)? != fs::canonicalize(&self.config.vdir)?
            {
                return Err(ListError::Refused(
                    "list configuration changed; reopen Twydo before saving".into(),
                ));
            }
        }
        Ok(())
    }

    /// The collections and configuration as they are on disk now: metadata files only, no
    /// task parsed, and the configuration file read afresh (not the copy held at open).
    fn fresh(&self) -> Result<(Vec<crate::vdir::Collection>, crate::config::Config), ListError> {
        let config = match &self.config_path {
            Some(path) => {
                crate::config::Config::load(path).map_err(|e| ListError::Refused(e.to_string()))?
            }
            None => self.config.clone(),
        };
        Ok((crate::vdir::collections(&self.config.vdir)?, config))
    }

    /// The visible lists of the heading `id` is shown under, in display order, from a fresh
    /// read of the vdir and the configuration. `None` when `id` sits under no heading: it is
    /// the Inbox, hidden, archived or unknown.
    pub fn current_heading(&self, id: &str) -> Result<Option<Vec<String>>, ListError> {
        let (collections, config) = self.fresh()?;
        Ok(crate::views::heading_lists_in(&collections, &config, id))
    }

    pub fn execute(&mut self, request: ListRequest) -> Result<ListResult, ListError> {
        self.validate_binding()?;
        // Probing writes the generated vdirsyncer config and binds the state directory, so it
        // follows the checks that refuse an operation before it starts.
        let action: String;
        let collection: Option<String>;
        let mut new_name = None;
        let mut new_color = None;
        let mut expected_json = None;
        match request {
            ListRequest::Create { id, name, color } => {
                validate(&id, &name)?;
                if fs::symlink_metadata(self.config.vdir.join(&id)).is_ok() {
                    return Err(ListError::Refused("list identity already exists".into()));
                }
                action = "create".into();
                collection = Some(id);
                new_name = Some(name.trim().to_string());
                new_color = Some(color_hex(color));
            }
            ListRequest::Edit {
                id,
                name,
                color,
                expected,
            } => {
                validate(&id, &name)?;
                if !self.state(&id)?.same_except_order(&expected) {
                    return Err(ListError::Refused(
                        "list changed; reload and try again".into(),
                    ));
                }
                if color.is_none() && expected.color.is_some() {
                    return Err(ListError::Refused(
                        "choose a color to replace the existing list color".into(),
                    ));
                }
                action = "edit".into();
                collection = Some(id.clone());
                if name.trim() != expected.name {
                    new_name = Some(name.trim().to_string());
                }
                if color != expected.color {
                    new_color = color.map(color_hex);
                }
                if new_name.is_none() && new_color.is_none() {
                    return Err(ListError::Refused("no list changes".into()));
                }
                let raw_name = fs::read_to_string(self.config.vdir.join(&id).join("displayname"))
                    .ok()
                    .map(|s| s.trim().to_string());
                expected_json =
                    Some(json!({"name":raw_name, "color":expected.color.map(color_hex)}));
            }
        }
        let mut remote = RemoteRequest::new(&self.config, &action)?;
        remote.collection = collection;
        remote.name = new_name;
        remote.color = new_color;
        remote.expected = expected_json;
        self.run_remote(remote)
    }

    /// Prepares, sends and finalizes one list operation.
    fn run_remote(&mut self, remote: RemoteRequest) -> Result<ListResult, ListError> {
        let record = operation::prepare(&self.config, remote, Utc::now())?;
        let id = record.id.clone();
        if let Err(error) = engine::invoke(&self.config, &record.request) {
            if operation::cancel_unstarted(&self.config, &id).is_ok() {
                return Err(error);
            }
            return Err(ListError::Refused(format!(
                "list operation {id} needs reconciliation: {error}"
            )));
        }
        self.finalize_remote(&id).map_err(|e| {
            ListError::Refused(format!("list operation {id} needs reconciliation: {e}"))
        })
    }

    /// Writes one list's `order` as an order-only edit, checked against what the client saw.
    fn execute_order(
        &mut self,
        id: &str,
        order: i64,
        expected: &ListState,
    ) -> Result<(), ListError> {
        let raw_name = fs::read_to_string(self.config.vdir.join(id).join("displayname"))
            .ok()
            .map(|s| s.trim().to_string());
        let mut remote = RemoteRequest::new(&self.config, "edit")?;
        remote.collection = Some(id.to_string());
        remote.order = Some(order);
        // The engine compares these as text, so the order is decimal text, not a number.
        remote.expected = Some(json!({
            "name": raw_name,
            "color": expected.color.map(color_hex),
            "order": expected.order.map(|n| n.to_string()),
        }));
        self.run_remote(remote).map(|_| ())
    }

    /// Moves `moved` within one heading: `current` and `new` are the heading's list ids in
    /// display order before and after, `expected` the states the client saw. Only the lists
    /// the plan names are written, one order-only edit each, in `new` order.
    pub fn reorder(
        &mut self,
        current: Vec<String>,
        new: Vec<String>,
        moved: String,
        expected: Vec<ListState>,
    ) -> Result<ListResult, ListError> {
        self.validate_binding()?;
        let changed = || ListError::Refused("list changed; reload and try again".into());
        if !order::is_single_move(&current, &new, &moved) {
            return Err(ListError::Refused("invalid list order".into()));
        }
        let mut by_id = HashMap::new();
        for state in &expected {
            if by_id.insert(state.id.as_str(), state).is_some() {
                return Err(ListError::Refused("invalid list order".into()));
            }
        }
        if by_id.len() != current.len() || current.iter().any(|id| !by_id.contains_key(id.as_str()))
        {
            return Err(ListError::Refused("invalid list order".into()));
        }
        for state in &expected {
            // A list deleted since the client looked is a stale view, not an internal error.
            match self.state(&state.id) {
                Ok(now) if now == *state => {}
                Ok(_) => return Err(changed()),
                Err(ListError::Io(e)) if e.kind() == std::io::ErrorKind::NotFound => {
                    return Err(changed());
                }
                Err(e) => return Err(e),
            }
        }
        let heading: Vec<(String, Option<i64>)> = current
            .iter()
            .map(|id| (id.clone(), by_id[id.as_str()].order))
            .collect();
        let writes = order::plan(&heading, &new, &moved);
        let total = writes.len();
        for (done, (id, value)) in writes.iter().enumerate() {
            // The configuration may change between two writes of a long save.
            self.validate_binding()
                .map_err(|e| progress(done, total, e))?;
            // So may the heading's membership (a list hidden, regrouped, added or removed):
            // the same ids, in whatever order the writes so far have made.
            let members = self
                .current_heading(&current[0])
                .map_err(|e| progress(done, total, e))?;
            if members.is_none_or(|m| {
                m.len() != current.len() || m.iter().any(|id| !current.contains(id))
            }) {
                return Err(progress(done, total, changed()));
            }
            self.execute_order(id, *value, by_id[id.as_str()])
                .map_err(|e| progress(done, total, e))?;
        }
        let states = new
            .iter()
            .map(|id| self.state(id))
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| {
                ListError::Refused(format!(
                    "saved all {total} list positions, but reading them back failed: {e}"
                ))
            })?;
        Ok(ListResult::Reordered {
            written: total,
            states,
        })
    }

    fn finalize_remote(&mut self, id: &str) -> Result<ListResult, ListError> {
        self.validate_binding()?;
        let state = bind_vdir_state(&self.config.state_dir(), &self.config.vdir)?;
        let mut record = operation::read(&state, id)?;
        operation::check_format(&record, self.config.storage.format)?;
        if record.vdir != fs::canonicalize(&self.config.vdir)? {
            return Err(ListError::Refused(
                "collection operation belongs to another vdir".into(),
            ));
        }
        if record.phase == Phase::RemoteConfirmed {
            operation::finalize_metadata(&self.config, &mut record)?;
            let mut request = operation::recovery_request(&self.config, &record.request)?;
            request.mode = "refresh".into();
            engine::invoke(&self.config, &request).map_err(|e| {
                ListError::Refused(format!("list operation {id} needs reconciliation: {e}"))
            })?;
            record = operation::read(&state, id)?;
        }
        if record.phase != Phase::LocalConfirmed {
            return Err(ListError::Refused(format!(
                "list operation {id} has no confirmed local discovery result"
            )));
        }
        operation::finish(&self.config, &mut record)?;
        self.result(&record)
    }

    fn result(&self, record: &ListOperation) -> Result<ListResult, ListError> {
        if record.request.action == "delete" {
            if let Some(receipt) = &record.receipt
                && receipt.get("present").and_then(Value::as_bool) == Some(true)
                && let Some(reason) = receipt.get("reason").and_then(Value::as_str)
            {
                return Err(ListError::Refused(wording(reason).into()));
            }
            return self.deleted(record);
        }
        let collection = record
            .request
            .collection
            .as_deref()
            .ok_or_else(|| ListError::Refused("missing list identity".into()))?;
        Ok(ListResult::Saved {
            operation: record.id.clone(),
            state: self.state(collection)?,
        })
    }

    pub fn reconcile(&mut self, id: &str) -> Result<ListResult, ListError> {
        self.reconcile_with_server(id, false)
    }

    /// Explicitly accept current server metadata after a partial/conflicting save.
    pub fn keep_server(&mut self, id: &str) -> Result<ListResult, ListError> {
        self.reconcile_with_server(id, true)
    }

    fn reconcile_with_server(
        &mut self,
        id: &str,
        keep_server: bool,
    ) -> Result<ListResult, ListError> {
        self.validate_binding()?;
        let state = bind_vdir_state(&self.config.state_dir(), &self.config.vdir)?;
        let mut record = operation::read(&state, id)?;
        operation::check_format(&record, self.config.storage.format)?;
        if record.vdir != fs::canonicalize(&self.config.vdir)? {
            return Err(ListError::Refused(
                "collection operation belongs to another vdir".into(),
            ));
        }
        if record.phase == Phase::Complete {
            return self.result(&record);
        }
        if record.request.action == "preview-delete" {
            operation::cancel_unstarted(&self.config, id)?;
            return Err(ListError::Refused(
                "Interrupted read-only deletion preview cleared; request a fresh preview".into(),
            ));
        }
        if record.request.action == "delete" {
            return self.reconcile_delete(&record);
        }
        if record.phase == Phase::LocalConfirmed {
            operation::finish(&self.config, &mut record)?;
            return self.result(&record);
        }
        if operation::cancel_unstarted(&self.config, id).is_ok() {
            return Err(ListError::Refused(
                "the list operation was not sent; retry your changes".into(),
            ));
        }
        let mut request = operation::recovery_request(&self.config, &record.request)?;
        request.mode = "reconcile".into();
        request.keep_server = keep_server;
        engine::run(&self.config, &request).map_err(|refused| {
            if refused.code == "upgrade" {
                // Said as it is: no command resumes or abandons such an operation.
                ListError::Refused(wording(refused.code).into())
            } else {
                ListError::Refused(format!(
                    "list operation {id} remains unresolved: {}",
                    wording(refused.code)
                ))
            }
        })?;
        self.finalize_remote(id)
    }
}
