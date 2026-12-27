# Twydo

A keyboard-driven terminal task manager for Linux and macOS. Tasks stay in standard iCalendar
on your CalDAV server; the command is `tdo`. Free and open source (MIT).

![Twydo in a terminal: completing a task, adding one, adding subtasks, editing a task's due date, and the help](docs/demo/tui.gif)

## Status

Twydo's own data model uses one task type with at most one level of subtasks. Due dates drive
date grouping and reminders; start dates bring tasks into Today. Repeats use RFC 5545 rules,
including last-day-of-month patterns. Twydo preserves unknown properties and components when it
edits a task; data structures it does not support are shown read-only with a reason.

**Works today**

- Views: Today, Next 7 Days, All, Done, and your lists, grouped by date
- Search across all lists by text, field, status, list or due date (`f`)
- Complete, reopen, delete, move to another list, undo and redo
- Edit titles, notes, due and start dates, repeats and alerts
- Tasks with subtasks, including recurring tasks and their completed history
- Sync through vdirsyncer with conflict handling
- Desktop reminders for alerts and due times, and a morning digest, from the daemon
  ([details](docs/tasks.md#desktop-reminders))
- Crash-safe writes: every change is journaled and recovered after an interruption
- `tdo op` to script changes, `tdo query` and `tdo export-json` to read tasks
- Phone web app through the gateway

**Current migration**

Twydo no longer shares data with 2Do. The one-time import copies a frozen old account into a
fresh account in Twydo's format and leaves the old account untouched. Follow the
[import guide](docs/import.md) before switching devices.

## How it works

```
 tdo ──local iCalendar vdir── vdirsyncer ──CalDAV──▶ your server
```

Each task is stored as one `.ics` file containing a `VTODO`. See the
[data model](docs/data-model.md), [sync guide](docs/sync.md), and
[compatibility history](docs/compatibility.md).

## Install and quick start

```sh
mise use -g github:bwilczynski/twydo   # prebuilt tdo for macOS and Linux

# try it on made-up tasks (from a clone)
python3 tools/demo_vdir.py /tmp/twydo-demo
XDG_CONFIG_HOME=/tmp/twydo-demo/config XDG_STATE_HOME=/tmp/twydo-demo/state \
  TWYDO_SOCKET=/tmp/twydo-demo.sock tdo --vdir /tmp/twydo-demo
```

Then configure your account: [install.md](docs/install.md), [sync.md](docs/sync.md). Press `?`
in the TUI for every key.

## Documentation

| Page | |
|---|---|
| [Install](docs/install.md) | install, first run, and the one-time import |
| [The TUI](docs/tui.md) | the screen and every key |
| [How tasks behave](docs/tasks.md) | subtasks, repeats, views, dates, search and alerts |
| [Sync](docs/sync.md) | vdirsyncer setup, `tdo sync`, conflicts and recovery |
| [Backups](docs/backup.md) | automatic backups, and getting a lost task back |
| [Import](docs/import.md) | prepare, run, resume, and roll back the account migration |
| [Compatibility history](docs/compatibility.md) | retired 2Do compatibility and historical evidence |
| [Configuration](docs/config.md) | every key |
| [Architecture](docs/architecture.md) | the write path, journal and recovery, locking |
| [Data model](docs/data-model.md) | iCalendar fields and preservation |
| [Reference](docs/reference/README.md) | historical formats and design decisions |

## Contributing

```sh
mise run lint    # clippy and rustfmt
mise run test    # Rust tests, tool tests, documentation links
mise run demo    # re-record the README demo (needs vhs, ttyd, ffmpeg)
```

Commits and pull request titles follow [Conventional Commits](https://www.conventionalcommits.org/).
`feat`, `fix` and `perf` changes open a release PR; merging it tags the version and publishes binaries.

Test data is synthetic. Never commit real tasks, list names or account details; fixtures come
from an isolated test account ([AGENTS.md](AGENTS.md) has the full rules).

## License

[MIT](LICENSE). Twydo is an independent project, not affiliated with 2Do or Beehive Innovations.
