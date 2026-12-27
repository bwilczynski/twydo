//! Live `config.toml`: the daemon rereads the file when it changes and applies what may change
//! at run time. The binding fields (`vdir`, `state_dir`, `writes`, `sync`, `timezone`,
//! `work_days`, `storage`) never change in a running daemon; a file that names them differently is
//! reported in `status.config.restart_needed` and not applied. An unreadable or invalid file
//! keeps the last good configuration and sets `status.config.error`. The comparisons mirror
//! the TUI's (`tdo/src/term/preferences.rs`): canonical vdir, absolute state directory.

use std::fs;
use std::io;
use std::path::Path;

use twydo_core::config::Config;

use super::Shared;
use crate::protocol::methods::ConfigStatus;

/// The binding settings of `new` that differ from `bound`, in a fixed order.
fn restart_needed(bound: &Config, new: &Config) -> Vec<String> {
    let canon = |p: &Path| fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    let abs = |p: std::path::PathBuf| std::path::absolute(&p).unwrap_or(p);
    let mut out = Vec::new();
    if canon(&bound.vdir) != canon(&new.vdir) {
        out.push("vdir");
    }
    if abs(bound.state_dir()) != abs(new.state_dir()) {
        out.push("state_dir");
    }
    if bound.sync != new.sync {
        out.push("sync");
    }
    // The queue's drain gate reads "today" and the work days when the daemon starts; a live
    // change would be half applied.
    if bound.timezone != new.timezone {
        out.push("timezone");
    }
    if bound.work_days != new.work_days {
        out.push("work_days");
    }
    // One format per daemon: the publisher, the writer, the queue and every check read the
    // format of the start, so a live change would leave them disagreeing.
    if bound.storage != new.storage {
        out.push("storage");
    }
    out.into_iter().map(String::from).collect()
}

/// Reads the file; `None` when it is absent and nothing was read before.
fn read(shared: &Shared, seen: &Option<Vec<u8>>) -> Option<Result<Vec<u8>, String>> {
    match fs::read(&shared.instance.config) {
        Ok(b) => Some(Ok(b)),
        Err(e) if e.kind() == io::ErrorKind::NotFound && seen.is_none() => None,
        Err(e) => Some(Err(format!("cannot read the configuration: {e}"))),
    }
}

/// The watcher's debounced callback (and the startup look): applies the file if it changed
/// since the last read.
pub fn changed(shared: &Shared) {
    // Held throughout, so two calls never apply out of order.
    let mut seen = shared.config_seen.lock().unwrap();
    match read(shared, &seen) {
        None => {}
        Some(Ok(bytes)) => take(shared, &mut seen, bytes),
        Some(Err(message)) => {
            // Forget the bytes: the same good bytes coming back must be evaluated again to
            // clear the error.
            *seen = None;
            let status = ConfigStatus {
                error: Some(message),
                restart_needed: Vec::new(),
            };
            shared.publisher.set_config_status(status);
            shared.publisher.refresh_status();
        }
    }
}

/// Changes the file with `write`, which returns its new text, and applies that text: no other
/// change of this daemon comes between the two, and one made by hand since then follows when the
/// watcher sees it. Returns the status and a revision with the change.
pub fn change<E>(
    shared: &Shared,
    write: impl FnOnce() -> Result<String, E>,
) -> Result<(ConfigStatus, u64), E> {
    let mut seen = shared.config_seen.lock().unwrap();
    let bytes = write()?.into_bytes();
    shared.test_point("config:written");
    take(shared, &mut seen, bytes);
    let publisher = &shared.publisher;
    Ok((publisher.config_status(), publisher.current().0))
}

/// Applies the file's `bytes` unless they are the ones applied last.
fn take(shared: &Shared, seen: &mut Option<Vec<u8>>, bytes: Vec<u8>) {
    if seen.as_ref() == Some(&bytes) {
        return;
    }
    let status = apply(shared, &bytes);
    *seen = Some(bytes);
    shared.publisher.set_config_status(status);
    shared.publisher.refresh_status();
}

/// Applies the file's `bytes`; returns the status to report.
fn apply(shared: &Shared, bytes: &[u8]) -> ConfigStatus {
    let path = &shared.instance.config;
    let loaded = std::str::from_utf8(bytes)
        .map_err(|e| format!("cannot read config {}: {e}", path.display()))
        .and_then(|text| Config::from_text(path, text).map_err(|e| e.to_string()));
    let mut loaded = match loaded {
        Ok(c) => c,
        Err(e) => {
            return ConfigStatus {
                error: Some(e),
                restart_needed: Vec::new(),
            };
        }
    };
    // A `--vdir` given at start wins over the file, as in `resolve_config`.
    if let Some(v) = &shared.instance.vdir {
        loaded.vdir = v.clone();
    }
    let needed = restart_needed(&shared.cfg, &loaded);
    // The live configuration: everything from the file except the binding fields.
    let mut live = loaded;
    live.vdir = shared.cfg.vdir.clone();
    live.state_dir = shared.cfg.state_dir.clone();
    live.sync = shared.cfg.sync.clone();
    live.timezone = shared.cfg.timezone.clone();
    live.work_days = shared.cfg.work_days.clone();
    live.storage = shared.cfg.storage;
    if live != shared.publisher.config() {
        shared.test_point("config");
        if let Err(e) = shared.publisher.reconfigure(live) {
            eprintln!("tdo daemon: reload after a configuration change failed: {e}");
        }
        // After the reload: the notifier plans on the snapshot it published.
        shared.poke_notifier();
    }
    ConfigStatus {
        error: None,
        restart_needed: needed,
    }
}
