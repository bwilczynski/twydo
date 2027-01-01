//! The `:` line: its commands, what each takes, and the hint that completes them (completion
//! design, section 4). One table feeds all three and Help, so they cannot drift apart.

use std::ops::Range;

use twydo_core::views::{View, list_name, lists_in_order};
use twydo_daemon::protocol::methods::WireCollState;

use super::hint::{LineHint, Offer};
use super::{App, ListAction, Mode, Outcome, layout};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Cmd {
    List,
    Lists,
    View,
    Sync,
    ForceSync,
    Discover,
    Conflicts,
    Errors,
    Recover,
    ForgetList,
    Backups,
    DeletedLists,
    ExportDeletedList,
    Quit,
}

/// Every command with what it takes and what Help says of it, in the order both list them.
const COMMANDS: [(Cmd, &str, &str, &str); 14] = [
    (
        Cmd::List,
        "list",
        "<name>",
        "open a list, also a hidden one",
    ),
    (
        Cmd::Lists,
        "lists",
        "",
        "manage lists, including hidden and archived",
    ),
    (
        Cmd::View,
        "view",
        "<tree|flat|toggle|reset>",
        "subtasks beneath parents or on rows of their own, until you quit",
    ),
    (
        Cmd::Sync,
        "sync",
        "[on|off]",
        "sync now; on or off switches automatic sync",
    ),
    (
        Cmd::ForceSync,
        "sync!",
        "<list>",
        "sync and apply an emptied list",
    ),
    (
        Cmd::Discover,
        "discover",
        "",
        "find lists created on another device, then sync",
    ),
    (
        Cmd::Conflicts,
        "conflicts",
        "",
        "resolve sync conflicts (l local, r remote)",
    ),
    (
        Cmd::Errors,
        "errors",
        "",
        "unreadable files and sync errors (j/k scroll)",
    ),
    (
        Cmd::Recover,
        "recover",
        "[<backup-id> <list>]",
        "browse preserved lists / recover one into an existing list",
    ),
    (
        Cmd::ForgetList,
        "forget-list",
        "[list]",
        "confirm remote deletion and preserve local copy",
    ),
    (
        Cmd::Backups,
        "backups",
        "",
        "what changed since a backup, and restore from it",
    ),
    (
        Cmd::DeletedLists,
        "deleted-lists",
        "",
        "copies made before a list was deleted from the server",
    ),
    (
        Cmd::ExportDeletedList,
        "export-deleted-list",
        "<backup-id> <directory>",
        "copy a deleted list's files into a new directory",
    ),
    (Cmd::Quit, "quit", "", "quit (also :q)"),
];

/// Each command as typed, and what it does, for Help.
pub(crate) fn command_help() -> Vec<(String, String)> {
    let said =
        |(cmd, .., what): &(Cmd, &str, &str, &str)| (format!(":{}", cmd.form()), what.to_string());
    COMMANDS.iter().map(said).collect()
}

impl Cmd {
    /// The command typed as `word`.
    fn of(word: &str) -> Option<Cmd> {
        if word == "q" {
            return Some(Cmd::Quit);
        }
        let found = COMMANDS.iter().find(|(_, name, ..)| *name == word);
        found.map(|(cmd, ..)| *cmd)
    }

    /// The command and what it takes, as in `sync! <list>`.
    fn form(self) -> String {
        let found = COMMANDS.iter().find(|(cmd, ..)| *cmd == self);
        found.map_or_else(String::new, |(_, name, takes, _)| {
            format!("{name} {takes}").trim_end().to_string()
        })
    }

    pub(super) fn usage(self) -> String {
        format!("usage: :{}", self.form())
    }
}

/// One thing to choose from: how it is listed and what is written for it.
struct Choice {
    shown: String,
    written: String,
}

fn words(words: &[&str]) -> Vec<Choice> {
    let choice = |word: &&str| Choice {
        shown: word.to_string(),
        written: word.to_string(),
    };
    words.iter().map(choice).collect()
}

/// The bytes of `text[from..]` without the spaces around it; empty at `from` when blank.
fn trimmed(text: &str, from: usize) -> Range<usize> {
    let part = &text[from..];
    let start = from + (part.len() - part.trim_start().len());
    let end = from + part.trim_end().len();
    if start < end { start..end } else { from..from }
}

/// The choices `typed` is a part of: those it starts, then those that hold it elsewhere.
fn matching(choices: Vec<Choice>, typed: &str) -> Vec<Choice> {
    let typed = typed.to_lowercase();
    let (mut out, rest): (Vec<_>, Vec<_>) = choices
        .into_iter()
        .map(|c| (c.shown.to_lowercase(), c.written.to_lowercase(), c))
        .filter(|(shown, written, _)| shown.contains(&typed) || written.contains(&typed))
        .partition(|(shown, written, _)| shown.starts_with(&typed) || written.starts_with(&typed));
    out.extend(rest);
    out.into_iter().map(|(.., c)| c).collect()
}

impl App {
    /// The hint of the `:` line, for the part of it the cursor is in.
    pub(crate) fn command_hint(&self) -> Option<LineHint> {
        if self.mode != Mode::Command {
            return None;
        }
        let text = &self.input;
        let caret = self.input_caret.byte(text);
        let start = text.len() - text.trim_start().len();
        let word = text[start..]
            .find(char::is_whitespace)
            .map_or(text.len(), |i| start + i);
        if start == text.len() {
            let names = COMMANDS.iter().map(|(cmd, ..)| cmd.form()).collect();
            return Some(LineHint { names, offer: None });
        }
        if caret < start {
            return None;
        }
        if caret <= word {
            return self.name_hint(start..word, caret);
        }
        let cmd = Cmd::of(&text[start..word])?;
        self.argument_hint(cmd, trimmed(text, word), caret)
    }

    /// Commands for the name at `at`.
    fn name_hint(&self, at: Range<usize>, caret: usize) -> Option<LineHint> {
        let typed = &self.input[at.clone()];
        let lower = typed.to_lowercase();
        // Something behind the name separates it already.
        let last = at.end == self.input.len();
        let mut whole = false;
        let mut found = Vec::new();
        for (cmd, name, takes, _) in COMMANDS {
            let space = last && !takes.is_empty();
            if name == typed && !space {
                whole = true;
            } else if name.contains(&lower) {
                let rank = if name == typed {
                    0
                } else if name.starts_with(&lower) {
                    1
                } else {
                    2
                };
                let choice = Choice {
                    shown: cmd.form(),
                    written: format!("{name}{}", if space { " " } else { "" }),
                };
                found.push((rank, choice));
            }
        }
        found.sort_by_key(|(rank, _)| *rank);
        let choices = found.into_iter().map(|(_, c)| c).collect();
        self.listed(choices, at, caret, !whole)
    }

    /// What `cmd` takes, for the argument at `at`.
    fn argument_hint(&self, cmd: Cmd, at: Range<usize>, caret: usize) -> Option<LineHint> {
        let typed = &self.input[at.clone()];
        let choices = match cmd {
            Cmd::List => self.list_choices(|name| self.opened_by(name)),
            Cmd::ForgetList => self.list_choices(|name| self.collection_id(name).ok()),
            Cmd::Sync => words(&["on", "off"]),
            Cmd::View => words(&layout::WORDS),
            Cmd::ForceSync => self.emptied_choices(),
            Cmd::Recover | Cmd::ExportDeletedList => Vec::new(),
            _ => return None,
        };
        if choices.is_empty() && !matches!(cmd, Cmd::List | Cmd::ForgetList) {
            return Some(LineHint {
                names: vec![cmd.form()],
                offer: None,
            });
        }
        let whole = match cmd {
            Cmd::List => self.opened_by(typed).is_some(),
            Cmd::ForgetList => self.collection_id(typed).is_ok(),
            _ => choices.iter().any(|c| c.written == typed),
        };
        if whole {
            return None;
        }
        let completes = !typed.is_empty();
        self.listed(matching(choices, typed), at, caret, completes)
    }

    fn listed(
        &self,
        choices: Vec<Choice>,
        at: Range<usize>,
        caret: usize,
        completes: bool,
    ) -> Option<LineHint> {
        let first = choices.first()?;
        let offer = completes.then(|| Offer {
            text: self.input.clone(),
            caret,
            at,
            with: first.written.clone(),
        });
        let names = choices.into_iter().map(|c| c.shown).collect();
        Some(LineHint { names, offer })
    }

    /// The lists, each by the name with which `read` finds it, else by its id. One that neither
    /// finds is left out.
    fn list_choices(&self, read: impl Fn(&str) -> Option<String>) -> Vec<Choice> {
        let finds =
            |written: &str, id: &str| arrives(written) && read(written).as_deref() == Some(id);
        lists_in_order(&self.snapshot)
            .into_iter()
            .filter_map(|id| {
                let name = list_name(&self.snapshot, &id);
                if finds(&name, &id) {
                    Some(Choice {
                        shown: name.clone(),
                        written: name,
                    })
                } else {
                    finds(&id, &id).then(|| by_id(&name, id))
                }
            })
            .collect()
    }

    /// The lists the last sync found emptied, which wait for `:sync!`. By id: a name is looked
    /// up again when the command runs, and may then be another list's directory.
    fn emptied_choices(&self) -> Vec<Choice> {
        let sync = self.sync.as_ref().and_then(|s| s.sync.as_ref());
        let Some(sync) = sync else {
            return Vec::new();
        };
        let emptied = |id: &String| {
            matches!(
                sync.collections.get(id),
                Some(WireCollState::EmptiedLocal | WireCollState::EmptiedRemote)
            )
        };
        lists_in_order(&self.snapshot)
            .into_iter()
            .filter(emptied)
            .filter(|id| arrives(id))
            .map(|id| by_id(&list_name(&self.snapshot, &id), id))
            .collect()
    }

    /// The list `:list` opens for `arg`.
    fn opened_by(&self, arg: &str) -> Option<String> {
        let want = arg.to_lowercase();
        let found = self.snapshot.collections.iter().find(|c| {
            c.display_name
                .as_deref()
                .is_some_and(|n| n.to_lowercase() == want)
                || c.id.to_lowercase() == want
        });
        found.map(|c| c.id.clone())
    }

    /// `Tab` on the `:` line: what the last frame offered, or nothing.
    pub(super) fn complete_command(&mut self) {
        if let Some(offer) = self.offer.take() {
            offer.take(&mut self.input, &mut self.input_caret);
        }
    }

    pub(super) fn run_command(&mut self, line: &str) -> Outcome {
        let (word, arg) = match line.split_once(char::is_whitespace) {
            Some((c, a)) => (c, a.trim()),
            None => (line, ""),
        };
        let cmd = Cmd::of(word);
        if !matches!(cmd, Some(Cmd::DeletedLists | Cmd::ExportDeletedList)) {
            self.deleted_lists = None;
        }
        self.close_backups();
        let Some(cmd) = cmd else {
            if !word.is_empty() {
                self.message = Some(format!("unknown command: {word}"));
            }
            return Outcome::Continue;
        };
        match cmd {
            Cmd::Quit => return Outcome::Quit,
            Cmd::Sync => match arg {
                "" => {
                    return Outcome::Sync {
                        force_delete: None,
                        discover: false,
                    };
                }
                "on" => return Outcome::SyncSwitch(true),
                "off" => return Outcome::SyncSwitch(false),
                _ => self.message = Some(cmd.usage()),
            },
            Cmd::ForceSync if !arg.is_empty() => {
                return Outcome::Sync {
                    force_delete: Some(arg.to_string()),
                    discover: false,
                };
            }
            Cmd::Discover if arg.is_empty() => {
                return Outcome::Sync {
                    force_delete: None,
                    discover: true,
                };
            }
            Cmd::Conflicts => {
                self.show_conflicts = !self.show_conflicts;
                self.show_errors = false;
            }
            Cmd::ForgetList => self.forget_command(arg),
            Cmd::Lists if arg.is_empty() => self.manage_lists(),
            Cmd::Backups if arg.is_empty() => self.open_backups(),
            Cmd::DeletedLists if arg.is_empty() => self.open_deleted_lists(),
            Cmd::ExportDeletedList => {
                let parts = arg.split_once(char::is_whitespace);
                if let Some((backup, destination)) = parts.filter(|(_, p)| !p.trim().is_empty()) {
                    return Outcome::ManageList(ListAction::ExportBackup {
                        backup: backup.into(),
                        destination: destination.trim().into(),
                    });
                }
                self.message = Some(cmd.usage());
            }
            Cmd::Recover => self.recover_command(arg),
            Cmd::Errors => {
                self.show_errors = !self.show_errors;
                self.show_conflicts = false;
                self.errors_scroll = 0;
            }
            Cmd::List => match self.opened_by(arg) {
                Some(id) => self.open(View::List(id)),
                None => self.message = Some(format!("unknown list: {arg}")),
            },
            Cmd::View => {
                if !self.view_command(arg) {
                    self.message = Some(cmd.usage());
                }
            }
            Cmd::ForceSync | Cmd::Discover | Cmd::Lists | Cmd::Backups | Cmd::DeletedLists => {
                self.message = Some(cmd.usage());
            }
        }
        Outcome::Continue
    }
}

/// Whether a command gets `arg` as it is written: the line is trimmed before it is read, and
/// control characters are not typed.
fn arrives(arg: &str) -> bool {
    arg.trim() == arg && !arg.contains(char::is_control)
}

/// A list written by its id, with the name it goes by.
fn by_id(name: &str, id: String) -> Choice {
    let shown = if name == id {
        id.clone()
    } else {
        format!("{name} ({id})")
    };
    Choice { shown, written: id }
}
