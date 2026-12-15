//! Explicit collection requests and reconciliation; never an automatic write queue.
use std::fs;

use chrono::Utc;
use serde_json::json;

use crate::compat::{ContractId, Matrix};
use crate::config::WriteMode;
use crate::store::bind_vdir_state;

use super::operation::{self, ListOperation, Phase};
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
}

pub(super) fn capability(
    matrix: &Matrix,
    mode: WriteMode,
    case: &str,
    action: &str,
) -> Result<(), ListError> {
    let id = match case {
        "list-create" => ContractId::ListCreate,
        "list-metadata" => ContractId::ListMetadata,
        "list-delete" => ContractId::ListDelete,
        _ => {
            return Err(ListError::Refused(format!(
                "unknown list capability {case}: {action}"
            )));
        }
    };
    matrix.require(id, mode).map_err(|failure| {
        let mut message = failure.to_string();
        if failure.direction == Some("atomicity") {
            message.push_str(" The server does not protect against concurrent remote edits.");
        }
        ListError::Refused(message)
    })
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
            if saved.writes != self.config.writes
                || saved.sync != self.config.sync
                || std::path::absolute(saved.state_dir())?
                    != std::path::absolute(self.config.state_dir())?
                || fs::canonicalize(&saved.vdir)? != fs::canonicalize(&self.config.vdir)?
            {
                return Err(ListError::Refused(
                    "list configuration or write policy changed; reopen Twydo before saving".into(),
                ));
            }
        }
        Ok(())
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
                capability(
                    &self.matrix,
                    self.config.writes.mode,
                    "list-create",
                    "create",
                )?;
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
                capability(
                    &self.matrix,
                    self.config.writes.mode,
                    "list-metadata",
                    "edit",
                )?;
                if self.state(&id)? != expected {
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
