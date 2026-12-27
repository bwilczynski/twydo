# Twydo documentation

## Using Twydo

| Page | What it covers |
|---|---|
| [install.md](install.md) | Installing or building `tdo`, trying it on made-up data, pointing it at your tasks |
| [tui.md](tui.md) | The screen, every key, the edit card, and what a refused write means |
| [tasks.md](tasks.md) | How tasks behave: tasks and subtasks, repeats, views and date groups, search and `tdo query`, alerts |
| [sync.md](sync.md) | Setting up vdirsyncer and `tdo sync`, conflicts, recovery and known limits |
| [backup.md](backup.md) | Automatic backups: when they are made, finding a lost task and putting it back |
| [import.md](import.md) | One-time migration from a frozen old account into a fresh Twydo account |
| [compatibility.md](compatibility.md) | History of the retired 2Do compatibility implementation |
| [config.md](config.md) | Every configuration key |
| [gateway.md](gateway.md) | The phone web app: running the gateway, Docker, pairing devices, security |

## How it works

| Page | What it covers |
|---|---|
| [architecture.md](architecture.md) | The daemon, the crates, the write path, the operation journal and recovery, locking |
| [data-model.md](data-model.md) | iCalendar fields, task families, repeats and preservation |
| [protocol.md](protocol.md) | The daemon's socket protocol, for people writing their own client |
| [testing.md](testing.md) | Running the tests, coverage ownership and the daemon migration cleanup |

## Background

| Folder | What it holds |
|---|---|
| [reference/](reference/README.md) | Historical 2Do format observations and implementation evidence |
| [superpowers/](superpowers/) | The design specs Twydo was built from |
| [demo/](demo/) | The VHS tape and script that record the README demo (`mise run demo`) |
