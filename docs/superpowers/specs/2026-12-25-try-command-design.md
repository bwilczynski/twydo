# Trying the current build

Date: 2026-12-25. Status: approved by the user on 2026-12-25. Points marked *(my call)* were added
while writing this down.

## Intent

After each feature the user wants to try the new `tdo` with its matching daemon, away from their own
tasks. Plain `cargo run` reads the user's own configuration. A daemon also outlives the TUI, and
while the version and protocol are unchanged a rebuilt `tdo` connects happily to the old build's
daemon, so the feature under test may not be running at all.

## Goals

- One command opens the current build on made-up tasks, always with a daemon from that build.
- The user's own configuration, tasks, daemon and notifications are never touched.
- An agent can add tasks that show a new feature before the user looks.

**Non-goals:** sync and the phone app. `twydo-testdav`'s `serve` example could add sync later.

**Anti-goals:** development code in the released `tdo`; another crate to maintain.

## Approaches

1. **A script behind a mise task.** Chosen by the user. It matches `mise run demo`.
2. An xtask crate for a real `cargo try`: a crate only to run a script, since cargo aliases can only
   run cargo commands.
3. A `--sandbox` flag in `tdo`: development code in the released app.

## Design

`tools/try.sh`, run as `mise run try`:

| Command | Effect |
|---|---|
| `mise run try` | Build, replace the test daemon, open the TUI |
| `mise run try --reset` | The same, on fresh sample data |
| `mise run try --prepare` | The same as `try`, without opening the TUI; combines with `--reset` *(my call: an agent has no terminal for the TUI, and the commands below do not build)* |
| `mise run try op add …` | Run a local `tdo` command against the test daemon, with no build or restart |

- **Where:** everything is in `target/try/`: `bin/tdo`, `config/`, `state/`, `vdir/` and
  `run/tdo.sock` (its directory has mode 0700, which the daemon requires). `target/` is ignored by git
  and each worktree has its own.
- **Long paths** *(my call)*: a Unix socket path is limited to about 104 bytes on macOS and 108 on
  Linux. If the path is over 100 bytes, the socket goes in `/tmp/twydo-try-<uid>-<hash of the path>/`.
  The script creates that directory with mode 0700 and refuses a symlink or another user's directory.
- **Isolation:** the script sets `HOME` (`target/try/home`), `XDG_CONFIG_HOME`, `XDG_STATE_HOME`,
  `TWYDO_SOCKET` and `TWYDO_NOTIFIER=off` for `tdo` only, not for cargo. `HOME` matters on macOS, where
  `tdo` looks for its login service under it. The configuration has the vdir,
  `[storage] format = "new"` and `[daemon] unit_warning = false`, and no `[sync]`. It is written once,
  because `tdo` keeps list preferences such as archiving in it.
- **Order** *(my call)*: build, replace `bin/tdo`, stop the old daemon and wait until it has released
  its lock, then open. A failed build leaves the running test setup alone. A TUI still open from the
  previous build cannot bring the old daemon back, because its binary is already replaced; quit and
  reopen it to see the new build. The copy in `bin/` means a later `cargo test` cannot put a
  newer client in front of an older daemon.
- **Data:** the first run fills the vdir with `tools/demo_vdir.py`, whose made-up tasks are dated
  around today. It stays between runs until `--reset`, which replaces the vdir, state and configuration
  together, and only once the new sample is complete. `cargo clean` deletes it too, so run
  `mise run try daemon stop` first.
- **Allowed commands** *(my call)*: `op`, `export-json`, `query`, `status`, `tui`, and `daemon` followed
  by exactly `ping`, `status` or `stop`. Everything else is refused, and so are `--vdir`, `--socket` and `--config`: they could
  reach the user's own tasks, login services or phone. Commands before the first build fail and name
  `mise run try`.

An editor or browser opened from this TUI does not see the user's own settings, because `HOME` and
`XDG_CONFIG_HOME` point elsewhere.

## Documentation and agents

- `docs/testing.md` describes the command.
- `AGENTS.md` gets a rule: when a feature is finished, run `mise run try --prepare`, add sample tasks
  that show it, and offer to open it with `mise run try tui`, which does not build again, in a pane
  beside the user.

## Testing

`tools/tests/test_try.py` runs the script in a temporary copy with a stand-in `cargo` and `tdo`. It
checks the environment given to `tdo`, the order of steps, that data is kept and reset, that a failed
build stops nothing, and what is refused. The real build and TUI are checked by hand.
