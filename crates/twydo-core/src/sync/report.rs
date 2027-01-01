//! What a sync run tells the user: the lines `tdo sync` prints and the daemon's
//! `sync.finished` carries, so both say the same thing.

use std::collections::BTreeMap;
use std::io;
use std::path::{Component, Path};

use super::run::RunReport;
use super::status::CollState;
use crate::config::Config;
use crate::store::existing_vdir_state;
use crate::store::fsio::VdirLock;
use crate::vdir::{self, LoadReport};

/// The confirmation for `tdo sync on|off` and `:sync on|off`.
pub fn switch_message(on: bool) -> &'static str {
    if on {
        "automatic sync on"
    } else {
        "automatic sync off"
    }
}

/// Why a sync cannot run: no `[sync]` table.
pub const NOT_CONFIGURED: &str = "sync is not configured: add a [sync] table (docs/sync.md)";

/// The lines about one run, without any prefix (`tdo sync` adds `tdo: ` and
/// `tdo: warning: `).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Messages {
    /// Things the user should act on; any makes the run a failure.
    pub problems: Vec<String>,
    /// Things that did not fail the run.
    pub warnings: Vec<String>,
    /// What the runner did on its own (an emptied list applied on the server).
    pub notes: Vec<String>,
}

/// The messages for `r`, naming lists by their display names where they can be read.
pub fn messages(cfg: &Config, r: &RunReport) -> Messages {
    let names = list_names(cfg, r);
    let mut warnings = r.warnings.clone();
    let mut problems = problems(r, &names);
    if let Some(error) = &r.discovery_error {
        if r.discovery_is_warning {
            warnings.push(error.clone());
        } else {
            problems.push(error.clone());
        }
    }
    for path in &r.unexpected {
        warnings.push(format!(
            "{path} changed before its edit synced; the edit stays pending"
        ));
    }
    for path in &r.superseded {
        warnings.push(format!(
            "{path} was changed on the server after its edit synced; keeping the server's version"
        ));
    }
    Messages {
        problems,
        warnings,
        notes: r
            .adopted
            .iter()
            .map(|c| format!("found new list \"{}\"", name_of(&names, c)))
            .chain(r.auto_forced.iter().map(|c| {
                if r.auto_forced_remote.contains(c) {
                    format!(
                        "applied the list \"{}\" emptied on the server",
                        name_of(&names, c)
                    )
                } else {
                    format!(
                        "applied the emptied list \"{}\" on the server",
                        name_of(&names, c)
                    )
                }
            }))
            .collect(),
    }
}

/// Reads the vdir under the shared vdir lock (taken only when the vdir's state dir exists);
/// errors are worded as `tdo` words them.
fn load_locked(cfg: &Config) -> Result<LoadReport, String> {
    let lock_err =
        |path: &Path, e: io::Error| format!("cannot lock state dir {}: {e}", path.display());
    let state = existing_vdir_state(&cfg.state_dir(), &cfg.vdir)
        .map_err(|e| lock_err(&cfg.state_dir(), e))?;
    let _lock = match state {
        Some(state) => VdirLock::reader(&state).map_err(|e| lock_err(&state, e))?,
        None => None,
    };
    vdir::load_as(&cfg.vdir, cfg.storage.format, cfg.tz())
        .map_err(|e| format!("cannot read vdir {}: {e}", cfg.vdir.display()))
}

/// Display names of the lists a run reported on (best effort; empty when unreadable).
fn list_names(cfg: &Config, r: &RunReport) -> BTreeMap<String, String> {
    if r.collections.is_empty() && r.auto_forced.is_empty() && r.adopted.is_empty() {
        return BTreeMap::new();
    }
    load_locked(cfg)
        .map(|v| {
            v.collections
                .into_iter()
                .map(|c| (c.id.clone(), c.display_name.unwrap_or(c.id)))
                .collect()
        })
        .unwrap_or_default()
}

/// The list's display name when known, else its collection id.
fn name_of<'a>(names: &'a BTreeMap<String, String>, coll: &'a str) -> &'a str {
    names.get(coll).map_or(coll, String::as_str)
}

/// What to give `--force-delete` or `:sync!` for the list `coll`, whose name is `name`: the
/// name, unless [`collection_id`] would take it for another of `lists` (id and name) too.
pub fn force_name<'a>(
    lists: impl IntoIterator<Item = (&'a str, String)>,
    coll: &str,
    name: &str,
) -> String {
    let other = |(id, n): (&str, String)| id != coll && (id == name || n == name);
    match lists.into_iter().any(other) {
        true => coll.to_string(),
        false => name.to_string(),
    }
}

/// The line on a list the server did not find, after the list's name.
fn missing(coll: &str) -> String {
    format!(
        "({coll}): server returned Not Found; if you deleted this list on another device, run :forget-list to choose a list (or :forget-list {coll})"
    )
}

/// Whether `problem` is the line of [`Messages::problems`] on the missing list `coll`.
pub fn is_missing(problem: &str, coll: &str) -> bool {
    problem.starts_with("list \"") && problem.ends_with(&format!("\" {}", missing(coll)))
}

/// One line per thing the user should know about after a run.
fn problems(r: &RunReport, names: &BTreeMap<String, String>) -> Vec<String> {
    let mut out = Vec::new();
    for (coll, state) in &r.collections {
        match state {
            CollState::Ok => {}
            CollState::Error { message }
                if message.trim_end_matches(';').ends_with("Not Found") =>
            {
                out.push(format!("list {:?} {}", name_of(names, coll), missing(coll)));
            }
            CollState::Error { .. } if r.transient.is_some() => {}
            CollState::EmptiedLocal | CollState::EmptiedRemote => {
                let n = name_of(names, coll);
                let (where_, to) = if *state == CollState::EmptiedLocal {
                    ("here", "on the server")
                } else {
                    ("on the server", "here")
                };
                let lists = names.iter().map(|(id, n)| (id.as_str(), n.clone()));
                let arg = force_name(lists, coll, n);
                out.push(format!(
                    "list \"{n}\" was emptied {where_}; to apply that {to} run: tdo sync --force-delete \"{arg}\""
                ));
            }
            other => out.push(format!("list \"{coll}\": {}", describe(other))),
        }
    }
    if let Some(t) = &r.transient {
        out.push(format!("sync failed: {t}"));
    }
    if !r.new_conflicts.is_empty() {
        out.push(format!(
            "{} new conflict(s); see tdo status",
            r.new_conflicts.len()
        ));
    }
    if let Some(m) = &r.metasync_error {
        out.push(format!("metasync failed: {m}"));
    }
    out
}

/// A list's sync state in words (`tdo status`).
pub fn describe(s: &CollState) -> String {
    match s {
        CollState::Ok => "ok".into(),
        CollState::Conflict => "conflict".into(),
        CollState::EmptiedLocal => "emptied here".into(),
        CollState::EmptiedRemote => "emptied on the server".into(),
        CollState::Error { message } => format!("error: {message}"),
    }
}

/// A `--force-delete` argument as a collection id: a collection directory name, else a
/// unique display name.
pub fn collection_id(cfg: &Config, name: &str) -> Result<String, String> {
    let plain = Path::new(name)
        .components()
        .all(|c| matches!(c, Component::Normal(_)))
        && !name.contains('/');
    if plain && !name.is_empty() && cfg.vdir.join(name).is_dir() {
        return Ok(name.to_string());
    }
    let report = load_locked(cfg)?;
    let mut ids = report
        .collections
        .iter()
        .filter(|c| c.display_name.as_deref() == Some(name))
        .map(|c| c.id.clone());
    match (ids.next(), ids.next()) {
        (Some(id), None) => Ok(id),
        (Some(_), Some(_)) => Err(format!(
            "list name {name:?} is ambiguous; pass its directory name"
        )),
        (None, _) => Err(format!("no list {name:?} in {}", cfg.vdir.display())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_command_to_apply_an_emptying_names_no_other_list() {
        let r = RunReport {
            collections: ["a", "b", "c", "d"]
                .map(|c| (c.to_string(), CollState::EmptiedRemote))
                .into(),
            ..RunReport::default()
        };
        let names = [("a", "b"), ("b", "Work"), ("c", "Same"), ("d", "Same")];
        let names = names.map(|(id, n)| (id.to_string(), n.to_string())).into();
        let text = problems(&r, &names).join("\n");
        let commands: Vec<&str> = text
            .lines()
            .map(|l| l.rsplit("--force-delete ").next().unwrap())
            .collect();
        assert_eq!(commands, ["\"a\"", "\"Work\"", "\"c\"", "\"d\""]);
        assert!(text.contains("list \"b\" was emptied"), "{text}");
    }

    #[test]
    fn missing_lists_identify_every_target_and_the_confirmation_command() {
        let r = RunReport {
            transient: Some("c1: Unknown error occurred: Not Found".into()),
            collections: BTreeMap::from([
                (
                    "c1".into(),
                    CollState::Error {
                        message: "Unknown error occurred: Not Found".into(),
                    },
                ),
                (
                    "c2".into(),
                    CollState::Error {
                        message: "Unknown error occurred: Not Found".into(),
                    },
                ),
            ]),
            ..RunReport::default()
        };
        let names = BTreeMap::from([("c1".into(), "Old Projects".into())]);
        let text = problems(&r, &names).join("\n");
        assert!(text.contains("Old Projects"), "{text}");
        let lines = problems(&r, &names);
        assert!(is_missing(&lines[0], "c1") && is_missing(&lines[1], "c2"));
        assert!(!is_missing(&lines[0], "c2"));
        assert!(text.contains(":forget-list c1"), "{text}");
        assert!(text.contains(":forget-list c2"), "{text}");
        assert!(text.contains(":forget-list to choose a list"), "{text}");
        assert!(
            !text.contains("was deleted"),
            "404 is not proof of deletion"
        );
    }
}
