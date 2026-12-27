//! Normal clients leave file reads to the daemon. The upgrade preflight checks the
//! replacement configuration before stopping the daemon it would replace.

use std::path::{Path, PathBuf};

const FORBIDDEN: &[&str] = &[
    "vdir::load",
    "existing_vdir_state",
    "ConflictStore",
    "Config::load",
    "resolve_config",
    "store::journal",
    "fs::read",
];

fn sources(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        if p.is_dir() {
            sources(&p, out);
        } else if p.extension().is_some_and(|x| x == "rs") {
            out.push(p);
        }
    }
}

/// Whether `pattern` may appear in `rel` (a path under `src/`).
fn allowed(rel: &str, pattern: &str) -> bool {
    match rel {
        "cli/daemon.rs" | "cli/mod.rs" | "editor.rs" => true,
        // `tdo config check` inspects this machine's setup; it never talks to the daemon.
        "cli/config/check.rs" => matches!(pattern, "Config::load" | "existing_vdir_state"),
        // `tdo config init` edits the config file itself (and follows its symlink).
        "cli/config/init.rs" | "cli/config/write.rs" => pattern == "fs::read",
        // `tdo import` reads the two configurations; the state work is in twydo-core.
        "cli/import.rs" | "cli/sync.rs" => pattern == "Config::load",
        // `tdo backup extract` works without a daemon and must keep out of live data.
        "cli/backup.rs" => pattern == "Config::load",
        "cli/conflicts.rs" => pattern == "resolve_config",
        "client/mod.rs" | "cli/service.rs" => pattern == "resolve_config",
        _ => false,
    }
}

#[test]
fn clients_do_not_read_the_vdir_or_config() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    sources(&src, &mut files);
    assert!(!files.is_empty());
    let mut hits = Vec::new();
    for f in files {
        let rel = f.strip_prefix(&src).unwrap().to_string_lossy().into_owned();
        for (n, line) in std::fs::read_to_string(&f).unwrap().lines().enumerate() {
            // Test blocks sit at the end of a file: stop scanning there.
            if line.trim() == "#[cfg(test)]" {
                break;
            }
            for p in FORBIDDEN {
                if line.contains(p) && !allowed(&rel, p) {
                    hits.push(format!("src/{rel}:{}: {p}", n + 1));
                }
            }
        }
    }
    assert!(
        hits.is_empty(),
        "clients read files directly:\n{}",
        hits.join("\n")
    );
}
