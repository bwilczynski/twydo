//! `tdo import`: copies a frozen 2Do-format account into a fresh account. The steps live in
//! `twydo_core::import::command`; this only loads the configurations and prints.

use std::collections::BTreeSet;
use std::path::PathBuf;

use twydo_core::config::Config;
use twydo_core::import::ImportError;
use twydo_core::import::command::{Finished, Request, execute};

use super::EXIT_ERROR;

/// Exit code when the import is blocked.
const EXIT_BLOCKED: i32 = 1;

fn config_text(config: &str) {
    println!("\nNew configuration");
    println!(
        "  Put default_list at the top level of the new configuration file, before any table,"
    );
    println!("  and the [lists.\"...\"] and [[groups]] tables after the existing content. Then");
    println!("  start the daemon.\n");
    println!("{config}");
}

pub fn run(snapshot: PathBuf, old_config: PathBuf, accept: Vec<String>, dry_run: bool) -> i32 {
    let load = |path: &PathBuf| Config::load(path);
    let old = match Config::load_old(&old_config) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("tdo: {e}");
            return EXIT_ERROR;
        }
    };
    let new_path = Config::path();
    let new = match load(&new_path) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("tdo: {e}");
            return EXIT_ERROR;
        }
    };
    let accept: BTreeSet<String> = accept.into_iter().collect();
    let done = execute(Request {
        old_config,
        old,
        new,
        snapshot,
        accept,
        dry_run,
    });
    match done {
        Ok(Finished::Done { report, config }) => {
            println!("{report}");
            config_text(&config);
            0
        }
        Ok(Finished::DryRun { report, config }) => {
            println!("{report}");
            println!("\nDry run: nothing was written to the new account; no snapshot was kept.");
            config_text(&config);
            0
        }
        Ok(Finished::Blocked { report, reasons }) => {
            if !report.is_empty() {
                println!("{report}");
            }
            eprintln!("The import is blocked:");
            for r in &reasons {
                eprintln!("  {r}");
            }
            if reasons
                .iter()
                .any(|r| r.contains("different --accept-quarantine keys"))
            {
                eprintln!(
                    "Run again with exactly the recorded keys, each as --accept-quarantine <key>."
                );
            }
            if reasons.iter().any(|r| r.contains("quarantined")) {
                eprintln!(
                    "To leave a quarantined resource behind, run the same command again with \
                     --accept-quarantine <key> (the text before \": quarantined\"). The snapshot \
                     was removed; the next run downloads again."
                );
            }
            EXIT_BLOCKED
        }
        Err(ImportError::Refused(m) | ImportError::Changed(m)) => {
            eprintln!("tdo: {m}");
            if m.contains("different --accept-quarantine keys") {
                eprintln!(
                    "tdo: run again with exactly those keys, each as --accept-quarantine <key>"
                );
            }
            EXIT_ERROR
        }
        Err(e) => {
            eprintln!("tdo: {e}");
            EXIT_ERROR
        }
    }
}
