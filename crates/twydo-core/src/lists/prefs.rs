//! Small, stale-checked config edits that retain comments and unrelated preferences.

use std::fs;
use std::io;
use std::path::Path;

use crate::config::Config;
use crate::configfile;
use crate::store::bind_vdir_state;
use crate::store::fsio::VdirLock;

use super::{invalid, plain_id};

/// Writes `lists.<id>.archived`, if the file at `path` still holds `expected_bytes`.
pub fn set_archived(
    path: &Path,
    vdir: &Path,
    id: &str,
    archived: bool,
    expected_bytes: &[u8],
) -> io::Result<Config> {
    if !plain_id(id) {
        return Err(invalid("invalid list identity"));
    }
    let config = Config::load(path).map_err(|e| invalid(e.to_string()))?;
    if fs::canonicalize(&config.vdir)? != fs::canonicalize(vdir)? {
        return Err(invalid("configuration belongs to a different vdir"));
    }
    let state = bind_vdir_state(&config.state_dir(), vdir)?;
    let _vdir_lock = VdirLock::exclusive(&state)?;
    configfile::edit(path, vdir, |text| {
        let list_meta = fs::symlink_metadata(vdir.join(id))?;
        if list_meta.is_symlink() || !list_meta.is_dir() {
            return Err(invalid("list must be a plain directory"));
        }
        if text.as_bytes() != expected_bytes {
            return Err(invalid(configfile::CHANGED));
        }
        let mut doc = text
            .parse::<toml_edit::DocumentMut>()
            .map_err(|e| invalid(e.to_string()))?;
        let item = &mut doc["lists"][id]["archived"];
        let decor = item.as_value().map(|v| v.decor().clone());
        *item = toml_edit::value(archived);
        if let Some(decor) = decor {
            *item.as_value_mut().expect("boolean value").decor_mut() = decor;
        }
        let output = doc.to_string();
        // `toml_edit` writes no carriage returns.
        Ok(if text.contains("\r\n") {
            output.replace('\n', "\r\n")
        } else {
            output
        })
    })
}
