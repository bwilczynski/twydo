use std::path::PathBuf;

use clap::{CommandFactory, Parser, Subcommand};
use tdo::{cli, term};

/// How long the TUI waits for the daemon's first snapshot before it opens empty.
const FIRST_SNAPSHOT: std::time::Duration = std::time::Duration::from_secs(2);

#[derive(Parser)]
#[command(name = "tdo", version, about = "Twydo: a terminal task app")]
struct Cli {
    /// Path to the vdir (collection directory root)
    #[arg(long, global = true, value_name = "PATH")]
    vdir: Option<PathBuf>,

    /// The daemon's socket (default: TWYDO_SOCKET, else the per-user path)
    #[arg(long, global = true, value_name = "PATH", hide = true)]
    socket: Option<PathBuf>,

    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum NotifyCommand {
    /// Send a test notification through the daemon, even when reminders are off
    Test,
}

#[derive(Subcommand)]
enum Command {
    /// Open the terminal UI (default)
    Tui,
    /// Export all tasks as JSON (schema v2)
    ExportJson,
    /// Search all tasks and print them as JSON
    // A query may start with `-`, also `-has:`: no `-h`, so that the parser can answer.
    #[command(disable_help_flag = true)]
    Query {
        /// The search query, quoted as one argument
        #[arg(allow_hyphen_values = true)]
        query: String,
        /// Print help
        #[arg(long, action = clap::ArgAction::Help)]
        help: Option<bool>,
    },
    /// List the tags that exist, with the number of tasks that have each
    Tags {
        /// Print JSON for scripts
        #[arg(long)]
        json: bool,
    },
    /// Print the completion script of a shell, e.g. eval "$(tdo completions zsh)"
    Completions { shell: cli::completions::Shell },
    /// Write operations on tasks (scriptable)
    Op {
        #[command(subcommand)]
        command: Box<cli::op::OpCommand>,
    },
    /// Sync conflicts
    Conflicts {
        #[command(subcommand)]
        command: Option<cli::conflicts::ConflictsCommand>,
    },
    /// Sync the vdir with vdirsyncer (`[sync]` in the config); `on`/`off` switch automatic sync
    Sync {
        /// Switch automatic sync (timer, startup, after edits) on or off instead of syncing
        #[arg(value_enum, conflicts_with_all = ["background", "force_delete"])]
        switch: Option<Switch>,
        // Only keeps the daemon alive, silently (what the installed timer runs).
        #[arg(long, hide = true)]
        background: bool,
        // With --background: the same (kept for the installed timer).
        #[arg(long, hide = true, requires = "background")]
        when_due: bool,
        /// Apply an emptied list to both sides (collection id or display name)
        #[arg(long, value_name = "LIST")]
        force_delete: Vec<String>,
        /// Find lists created on another device (local folders only), then sync
        #[arg(long, conflicts_with_all = ["switch", "background"])]
        discover: bool,
    },
    /// Make, search and check backups of your tasks
    Backup {
        #[command(subcommand)]
        command: cli::backup::BackupCommand,
    },
    /// Check desktop reminders
    Notify {
        #[command(subcommand)]
        command: NotifyCommand,
    },
    /// Show sync status: last success, pending changes, conflicts, failures
    Status {
        /// Check a stopped source offline. Exit 0 when frozen, 1 when blocked, 2 on error.
        #[arg(long, requires = "config", conflicts_with = "vdir")]
        freeze_check: bool,
        /// Old configuration to check before importing.
        #[arg(long, requires = "freeze_check", value_name = "PATH")]
        config: Option<PathBuf>,
    },
    /// Set up and check the configuration (never contacts the daemon)
    Config {
        #[command(subcommand)]
        command: cli::config::ConfigCommand,
    },
    /// Run the daemon (it owns the data; clients talk to it over a socket), or manage it
    Daemon {
        /// Abort after committing a write, before replying (crash tests)
        #[arg(long, hide = true)]
        test_crash_after_commit: bool,
        /// Run in a session of its own, logging to a file, and return at once
        #[arg(long)]
        detach: bool,
        #[command(subcommand)]
        command: Option<cli::daemon::DaemonCommand>,
    },
    /// Serve the phone app and manage paired devices
    Gateway {
        /// Where the gateway keeps paired devices
        #[arg(long, value_name = "PATH")]
        state_dir: Option<PathBuf>,
        #[command(subcommand)]
        command: cli::gateway::GatewayCommand,
    },
    /// Copy a frozen 2Do-format account into a fresh account (single use)
    Import {
        /// Directory the old account is downloaded into (must not exist)
        #[arg(long, value_name = "DIR")]
        snapshot: PathBuf,
        /// The old (legacy-format) configuration file
        #[arg(long, value_name = "PATH")]
        old_config: PathBuf,
        /// Leave a quarantined resource behind (its key, or its UID)
        #[arg(long, value_name = "KEY")]
        accept_quarantine: Vec<String>,
        /// Download and plan only; write nothing to the new account
        #[arg(long)]
        dry_run: bool,
    },
}

#[derive(Clone, Copy, clap::ValueEnum)]
enum Switch {
    On,
    Off,
}

fn main() {
    cli::completions::answer(Cli::command);
    let cli = Cli::parse_from(cli::gateway::separate_push_text(
        std::env::args_os().collect(),
    ));
    let result = match cli.command.unwrap_or(Command::Tui) {
        Command::Tui => {
            let config = twydo_core::config::Config::path();
            if !config.exists() && cli.vdir.is_none() {
                cli::fail(&cli::CliError::NoConfig(config));
            }
            let target =
                tdo::client::Target::from_flags(cli.vdir.as_deref(), cli.socket.as_deref());
            let unit_installed = tdo::service::unit_for_current(&target.socket).file.exists();
            let link = term::link::Link::start(target);
            let mut app = term::first_app(&link, cli.vdir.as_deref(), FIRST_SNAPSHOT);
            term::unit_notice(&mut app, unit_installed);
            app.lookup = Box::new(tdo::app::DaemonLookup(link.caller_source()));
            let tz = app.snapshot.tz();
            if let Err(e) = term::run(app, link, tz) {
                eprintln!("tdo: {e}");
                std::process::exit(cli::EXIT_ERROR);
            }
            Ok(())
        }
        Command::Op { command } => {
            let target =
                tdo::client::Target::from_flags(cli.vdir.as_deref(), cli.socket.as_deref());
            std::process::exit(cli::op::run(&target, *command))
        }
        Command::Daemon {
            test_crash_after_commit,
            detach,
            command,
        } => std::process::exit(match command {
            Some(c) => cli::daemon::client_command(cli.vdir.as_deref(), cli.socket.as_deref(), c),
            None => cli::daemon::run(
                cli.vdir.as_deref(),
                cli.socket.as_deref(),
                test_crash_after_commit,
                detach,
            ),
        }),
        Command::Gateway { state_dir, command } => {
            let target =
                tdo::client::Target::from_flags(cli.vdir.as_deref(), cli.socket.as_deref());
            std::process::exit(cli::gateway::run(state_dir.as_deref(), &target, command))
        }
        Command::Config { command } => std::process::exit(cli::config::run(
            command,
            cli.vdir.as_deref(),
            cli.socket.as_deref(),
        )),
        Command::Conflicts { command } => {
            let target =
                tdo::client::Target::from_flags(cli.vdir.as_deref(), cli.socket.as_deref());
            std::process::exit(cli::conflicts::run(&target, command))
        }
        Command::Sync {
            switch: Some(switch),
            ..
        } => {
            let target =
                tdo::client::Target::from_flags(cli.vdir.as_deref(), cli.socket.as_deref());
            std::process::exit(cli::sync::switch_command(
                &target,
                matches!(switch, Switch::On),
            ))
        }
        Command::Sync {
            switch: None,
            background,
            when_due,
            force_delete,
            discover,
        } => {
            let target =
                tdo::client::Target::from_flags(cli.vdir.as_deref(), cli.socket.as_deref());
            std::process::exit(cli::sync::sync(
                &target,
                background,
                when_due,
                &force_delete,
                discover,
            ))
        }
        Command::Backup { command } => {
            let target =
                tdo::client::Target::from_flags(cli.vdir.as_deref(), cli.socket.as_deref());
            std::process::exit(cli::backup::run(&target, command))
        }
        Command::Notify {
            command: NotifyCommand::Test,
        } => {
            let target =
                tdo::client::Target::from_flags(cli.vdir.as_deref(), cli.socket.as_deref());
            std::process::exit(cli::notify::test(&target))
        }
        Command::Status { config, .. } => {
            if let Some(path) = config {
                std::process::exit(cli::sync::freeze_check(&path));
            }
            let target =
                tdo::client::Target::from_flags(cli.vdir.as_deref(), cli.socket.as_deref());
            std::process::exit(cli::sync::status(&target))
        }
        Command::Import {
            snapshot,
            old_config,
            accept_quarantine,
            dry_run,
        } => std::process::exit(cli::import::run(
            snapshot,
            old_config,
            accept_quarantine,
            dry_run,
        )),
        Command::Query { query, .. } => {
            let target =
                tdo::client::Target::from_flags(cli.vdir.as_deref(), cli.socket.as_deref());
            std::process::exit(cli::query::run(&target, query))
        }
        Command::Tags { json } => {
            let target =
                tdo::client::Target::from_flags(cli.vdir.as_deref(), cli.socket.as_deref());
            std::process::exit(cli::tags::run(&target, json))
        }
        Command::Completions { shell } => std::process::exit(cli::completions::print(shell)),
        Command::ExportJson => {
            let target =
                tdo::client::Target::from_flags(cli.vdir.as_deref(), cli.socket.as_deref());
            std::process::exit(cli::export::run(&target))
        }
    };
    if let Err(e) = result {
        cli::fail(&e);
    }
}
