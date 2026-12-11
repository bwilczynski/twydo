//! The new account as the import finds it before writing anything.

use super::ImportError;
use super::account::{Binding, binding_of, client, refusal};
use crate::config::SyncConfig;

/// The new account's binding and every calendar already in its home, as `(id, absolute href)`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Destination {
    pub binding: Binding,
    pub existing: Vec<(String, String)>,
}

/// Lists the new account at its home. Refuses unless `[sync].url` is that home, or when a
/// task calendar already holds a resource.
pub fn inspect(sync: &SyncConfig) -> Result<Destination, ImportError> {
    let what = "cannot inspect the new account";
    let dav = client(sync, what)?;
    let binding = binding_of(&dav, sync, what)?;
    if binding.url.trim_end_matches('/') != binding.home.trim_end_matches('/') {
        return Err(ImportError::Refused(format!(
            "[sync].url of the new account must be its calendar home {}",
            binding.home
        )));
    }
    let (_, listed) = dav.list_home_exact().map_err(|e| refusal(what, e))?;
    let mut existing = Vec::new();
    for item in listed {
        let collection = dav
            .collection(&item.url, &item.id)
            .map_err(|e| refusal(what, e))?;
        let components = collection.components().map_err(|e| refusal(what, e))?;
        let tasks = components
            .as_ref()
            .is_none_or(|c| c.iter().any(|name| name == "VTODO"));
        if tasks
            && !collection
                .entries()
                .map_err(|e| refusal(what, e))?
                .is_empty()
        {
            return Err(ImportError::Refused(format!(
                "the new account's calendar {} already holds resources",
                item.id
            )));
        }
        existing.push((item.id, item.url));
    }
    Ok(Destination { binding, existing })
}
