//! `~`-relative paths for the config file.

use std::path::Path;

/// `~/rest` when `path` is under `home`, else the path as given.
pub fn home_relative(path: &Path, home: &Path) -> String {
    if !home.as_os_str().is_empty()
        && let Ok(rest) = path.strip_prefix(home)
    {
        return if rest.as_os_str().is_empty() {
            "~".to_string()
        } else {
            format!("~/{}", rest.display())
        };
    }
    path.display().to_string()
}
