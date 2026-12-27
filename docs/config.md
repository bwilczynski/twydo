# Twydo configuration

File: `$XDG_CONFIG_HOME/twydo/config.toml`, else `~/.config/twydo/config.toml` (Linux and macOS
alike). An empty `XDG_CONFIG_HOME` counts as unset. Unknown keys are an error and the message
names the key. The daemon reads the runtime configuration and reloads most changes while running.
Changes to `vdir`, `state_dir`, `[storage]`, `[sync]`, `timezone` and `work_days`
require a restart. Run `tdo daemon stop` and let the next normal command start it.
During a cutover, `tdo import` and `tdo status --freeze-check` read their configuration
directly. See the [import guide](import.md).

## Top-level keys

| Key | Type | Default | Meaning |
|---|---|---|---|
| `vdir` | path | required | Root of the vdir: one subdirectory per list, one `.ics` per task. A leading `~` or `~/` expands to `$HOME`. The daemon [creates it](#a-missing-vdir) when it is missing. |
| `timezone` | IANA name | system zone, else UTC | Zone used for "today", floating times and the times you type. |
| `week_start` | `"mon"`..`"sun"` (or full names, any case) | `"mon"` | First day of the week. Reserved: accepted, not used yet. |
| `work_days` | list of `"mon"`..`"sun"` | `["mon", "tue", "wed", "thu", "fri"]` | The configured work-week days used by last-workday repeat rules. Must not be empty. |
| `morning_time` | `"HH:MM"` | `"09:00"` | Time of the morning digest of reminders. |
| `default_list` | list id | none | The Inbox: the list shown first in the TUI sidebar (key `0`), and where new tasks go when added in the TUI outside a list (Today, All, …). Unset or unknown: the list named Inbox; without one, new tasks go to the first list and the sidebar shows no Inbox. `tdo op add` takes `--list` instead. |
| `state_dir` | path | `$XDG_STATE_HOME/twydo`, else `~/.local/state/twydo` | Where Twydo keeps its write journal and other state, per vdir under `vdirs/<id>/` (see [architecture.md](architecture.md#the-operation-journal)). A leading `~` expands to `$HOME`. |

With no config file, `tdo --vdir <path>` opens a local-only Twydo vdir.
Use it for fresh or known Twydo-format data. Plain standard tasks in an
archived 2Do vdir can be writable in this mode. Keep archived vdirs out of
normal runtime and use the [import procedure](import.md) for old accounts.

## `[storage]`

| Key | Type | Default | Meaning |
|---|---|---|---|
| `format` | `"new"` | explicit in normal config files | Required for normal daemon startup. The legacy value or an omitted storage setting is accepted for the source checks in the [import guide](import.md). |

Use `[storage]` with `format = "new"` for every Twydo device on the new account.
`tdo config init` writes it for a fresh setup. For an existing 2Do configuration,
prepare a separate new file through the [import procedure](import.md).

`tdo op` is the scriptable task interface. A successful write prints the operation id
and exits 0. Exit 1 means the operation was blocked, stale or stuck. Exit 2 is a usage,
configuration or I/O error. `tdo op check <uid>` prints `writable` or the task's
structural read-only reason, using the current snapshot including queued edits.
A missing UID exits 1.

While a sync holds the vdir the write is queued instead: it prints
`queued (a sync is running): <queue id>` and exits 0 at once. `--wait` (on every write
subcommand, `undo` included) waits for the outcome: the journal entry id and exit 0 once it is
applied, or the refusal on stderr and exit 1 if it was not saved. Refusals of queued writes that
nobody has been told about yet are printed on stderr by the next `tdo op` other than
`op check` ([sync.md](sync.md#stopping-a-sync)). The structural check leaves these notifications pending; use `tdo op journal` to display their details.
The daemon rolls forward unfinished journal entries of its vdir, kept under `state_dir`, at
startup and before each write. `tdo export-json` and `tdo status` print
`tdo: journal has unfinished operations; run 'tdo op journal'` when the daemon reports entries
that are stuck.

`TWYDO_NOTIFIER=off` in the environment of `tdo daemon` is a hidden test-only hook too: it
switches the desktop sink off, so a test run raises no real notification. A `[notifications]
command` still works. The tests set it for every `tdo` they start.

## `[daemon]`

| Key | Type | Default | Meaning |
|---|---|---|---|
| `unit_warning` | bool | `true` | Show `daemon won't start at login; run tdo daemon install` in the TUI, once per run, while no service unit is installed. Set `false` if you deliberately run without one ([install.md](install.md#start-it-at-login)). |

The periodic sync interval (60 seconds) is fixed; there is no key for it.

## `[sync]`

Optional. A missing `[sync]` table turns sync off. A `[sync]` table must set `url`, `username`
and `password_command`: an empty table is an error naming the missing key. Twydo writes the
vdirsyncer config from these keys and runs the configured vdirsyncer command for syncing. The
daemon itself sends the CalDAV requests of list operations (create, rename, recolour, delete,
discovery) with the same `url`, `username`, `password_command` and `ca_file`. Setup, behaviour and conflict handling are in [sync.md](sync.md).

| Key | Type | Default | Meaning |
|---|---|---|---|
| `url` | string | required | CalDAV server URL (the collection home your server gives the account). |
| `username` | string | required | CalDAV username. |
| `password_command` | array of strings | required | Command whose output (trailing newlines removed) is the password, so it must print only the password, for example `["pass", "show", "twydo/caldav"]`. There is no key for a literal password. An empty array counts as missing. |
| `ca_file` | path | none | PEM file with the CA that signed the server's certificate, for a server whose certificate is not otherwise trusted. A leading `~` expands to `$HOME`. List operations trust only the certificates in this file. A self-signed server certificate works when it is an ordinary (end-entity) certificate whose subjectAltName names the server; one flagged as a CA, which `openssl req -x509` makes by default, is refused for list operations, so use the CA certificate that signed the server's certificate instead. |
| `command` | string | `"vdirsyncer"` | vdirsyncer executable. |
| `metasync` | bool | `true` | Run `vdirsyncer metasync` after each sync. |
| `batch_size` | integer | `5` | A sync is due once this many local edits are unsynced and edits have paused for 3 seconds. Must be at least 1. |
| `max_wait_secs` | integer | `60` | A sync is due this many seconds after the oldest unsynced edit. Must be at least 1. |
| `timeout_secs` | integer | `300` | vdirsyncer is killed after this many seconds. The same limit bounds each list operation and Twydo's own server listing during discovery, so a discovery can take up to about twice this (the listing, then `vdirsyncer discover`). |
| `max_backoff_secs` | integer | `1800` | Upper bound for the wait between retries after failures. |
| `retention_days` | integer | `30` | How long resolved (or superseded) conflicts and synced journal entries are kept; each sync prunes older ones. Undo of a synced entry works until it is pruned. |

`pair`, `local_storage`, `vdirsyncer_config`, `after_edit` and `list_python` are removed: Twydo
generates the vdirsyncer config itself and has no Python helper, so a config that still sets one
fails to load with an error naming the key (for `list_python`: the list helper is gone and nothing
replaces it). `tdo config init` rewrites the file without them. Edits sync in batches (`batch_size`,
`max_wait_secs`); `tdo sync off` keeps syncs manual.

The generated vdirsyncer config is a filesystem/CalDAV pair whose local storage is the bound
vdir and whose `status_path` is outside it. Its `url` is always literal. The password is passed
on to vdirsyncer unchanged, and Twydo's own list requests use the same output. `ca_file` is the
only TLS setting (without it the system trust store applies): other settings of an old
hand-written vdirsyncer config (such as `verify_fingerprint`, `auth` or extra timeouts) are not
carried over. Redirects are not followed.

Upgrade `tdo` on every machine before you stow or share the new `config.toml`: an older `tdo` or
daemon rejects `url` and `username` the moment the file is linked.

## A missing vdir

When the `vdir` of the config file does not exist, for example because the config came from
dotfiles, the daemon creates it at startup, with any missing parent directories, and logs
`vdir <path> did not exist; created it empty`. The first sync then fills it. Check that log line
if your lists are unexpectedly downloaded again: the path may be mistyped.

The daemon refuses to start, and creates nothing, when:

- the state directory already holds state for that vdir, or for a missing parent of it. A vdir that was in use has gone: it was
  deleted, or its disk is not mounted. Restore or mount it. To start again from the server
  instead, move the state directory named in the message away; edits that were not synced are
  not recovered.
- the path is not a directory, goes through a symlink to a missing path, or cannot be created with
  your permissions.
- `state_dir` is written as a path through the missing vdir, such as `<vdir>/../state`.
- the path was given with `--vdir`.

`tdo config init` makes the same checks before it writes anything, except that it does create a vdir
given with `--vdir`, because it writes that path to the config.

## Guided setup: `tdo config init`

`tdo config init [--no-sync | --url URL --username USER --password-command CMD] [--ca-file PATH]`
(and the global `--vdir PATH`) writes `config.toml`: the file `tdo` loads, so `$XDG_CONFIG_HOME`
applies. It never needs or starts the daemon. It asks for the vdir (default
`~/.local/share/twydo/vdir`), whether to sync with a CalDAV server, and then the server URL, the
username and the password command (typed as one line, split like a shell line). Every question
shows its default in brackets and Enter takes it; on a re-run the defaults are the values already
in the file. A flag answers its question without asking.

- It edits the file in place: comments, key order and other tables stay. It removes `pair`,
  `local_storage`, `vdirsyncer_config`, `after_edit` and `list_python`, and, when you decline
  sync, the `[sync]` table. Paths under your home directory are written as `~/...`, so the file works on every
  machine you share it with.
- A `config.toml` that is a symlink (stow) stays one: the file it points to is replaced
  atomically. The TUI writes it the same way when you archive a list. If the file changes while the
  questions are open, nothing is written. Two writers wait for each other only when both use the same
  path, not two different links to one file. When a link leads through another link, `tdo` notices an
  edit of the file and a change of the first link at once, but not a change of a link in between.
- Without a terminal on stdin nothing is asked: each value is its flag, else the existing value,
  else the default. A missing URL, username or password command is an error naming the flag, and
  nothing is written. End of input (Ctrl-D, Ctrl-C) while asking also writes nothing.
- It refuses a vdir that [cannot be created or was in use before](#a-missing-vdir), right after
  the vdir question, and writes nothing.
- After the questions it creates the vdir if it is missing and writes the file. Then it prints
  `wrote <path>` and the `tdo config check` report, and exits with the check's code. If a daemon is running it says to run `tdo daemon stop` to apply the change.

## Checking the setup

`tdo config check` reports, step by step, whether this machine is ready to sync. It checks only
this machine: it never contacts the server, never starts the daemon and writes nothing (it does
not bind state either). Each step shows `✓`, `✗` or `–` (skipped) with a one-line detail, and a
failing step adds a `hint:` line. A failure skips only the steps that depend on it: a bad `config` skips everything after it, a
bad `vdir` skips `generated config`, and the other steps run independently. The exit code is 1 when
any step fails, else 0.

| Step | Passes when |
|---|---|
| `config` | the config file loads (a removed key or a missing `[sync]` key fails here; the hint is `run tdo config init`) |
| `vdir` | the vdir is a directory, or is missing and the daemon [will create it](#a-missing-vdir) |
| `sync` | `[sync]` is present; without it this is `sync off` and the steps below are skipped |
| `vdirsyncer` | `[sync].command --version` reports 0.21.x |
| `tdo on PATH` | an executable named `tdo` is on the PATH (the conflict hook runs `tdo` by name, so the daemon and vdirsyncer need it on their PATH); skipped when sync is off |
| `password` | `password_command` exits 0 and prints a single non-empty line (vdirsyncer uses the whole output, trailing newlines removed). The output is never shown; on failure the exit status and the last line of its stderr are. It runs with your environment and terminal input (so `pass`/`gpg` can ask for a passphrase) and is killed after 60 seconds |
| `generated config` | shows where the vdirsyncer config is (or `written on first sync` before the vdir is bound); fails when the state directory is not writable |
| `ca file` | `ca_file`, when set, is a readable file |

The version probe is killed after 10 seconds.

## `[lists.<id>]`

`<id>` is the collection directory name. A list without an entry gets the defaults below.

| Key | Type | Default | Meaning |
|---|---|---|---|
| `archived` | bool | `false` | Treat the list as archived: like `hidden`, except its completed tasks stay in Done (subject to `show_in_done`). |
| `hidden` | bool | `false` | Hide the list from the list pane, and its tasks from Today, Next 7 Days, All and Done. `:list <name>` still opens it. |
| `show_in_all` | bool | `true` | Include its tasks in the All and Next 7 Days views. |
| `show_in_today` | bool | `true` | Include its tasks in the Today view. |
| `show_in_done` | bool | `true` | Include its tasks in the Done view. |
| `sort` | `{ field, descending }` | `{ field = "due", descending = false }` | `field` is one of `due`, `start`, `creation`, `title`. |

Hidden and archived lists do not notify.

These preferences are a local fallback. They are not stored in CalDAV and do not sync between
devices.

## `[notifications]`

| Key | Type | Default | Meaning |
|---|---|---|---|
| `enabled` | bool | `true` | Raise desktop reminders. |
| `catch_up_hours` | integer | `24` | How far back a missed reminder (daemon down, machine asleep) still fires. Must be at least 1. |
| `command` | list of strings | none | Command to run instead of the desktop notification. Must not be empty when set. Twydo starts it without a shell and appends the title and the body as the last two arguments, exactly as they are; a title can start with `-`, so a wrapper script treats them as text. It also sets `TWYDO_REMINDER_KEY` (`t:<uid>@<instant>`, `d:<date>` for the digest, `test` for `tdo notify test`) and, for a task's reminder, `TWYDO_REMINDER_UID`. `TWYDO_TODAY_OPEN` is Today's open count at delivery, as the Today view counts it (also for `tdo notify test`). |

Changes to this table apply to the running daemon at once; no restart is needed.

`tdo notify test` sends a test notification through the running daemon (even when `enabled` is
false) and prints `notification sent`, or the reason it failed with exit code 1. When reminders
cannot be delivered or recorded, `tdo status` and the TUI status line show the daemon's reason
as it is (for example `cannot deliver reminders: <why>` or `cannot save reminder state: <why>`),
until a later attempt succeeds. The text never names a task. When reminders are sent and when
they are not is described in [tasks.md](tasks.md#desktop-reminders).

## `[backup]`

| Key | Type | Default | Meaning |
|---|---|---|---|
| `enabled` | bool | `true` | Make [backups](backup.md) automatically. When `false`, `tdo backup now` and the other commands still work. |
| `dir` | absolute path | `<state_dir>/backups/<vdir id>` | The backup folder. A leading `~` expands to `$HOME`. Twydo never creates it by itself: run `tdo backup init` once. |

Changes to this table apply to the running daemon at once. A `tdo` older than this table rejects a
configuration that has it, so upgrade every machine before adding it to a shared one.

## `[[groups]]`

| Key | Type | Default | Meaning |
|---|---|---|---|
| `name` | string | required | Group heading. |
| `lists` | list of ids | `[]` | Lists shown under the group. Sets membership, not order: lists under a heading follow their synced order. |

## `[[filters]]`

Saved [searches](tasks.md#search), shown in the TUI sidebar in the order of the file.

| Key | Type | Default | Meaning |
|---|---|---|---|
| `name` | string | required | What the sidebar shows. Not empty, on one line, and unique: `Bills` and `bills` are the same name. |
| `query` | string | required | A search query. Whether it can be answered is checked when the filter is opened, not here. |

An entry that breaks a rule of this table, or has another key, is left out, and `tdo status`, `tdo config check`
and the TUI say why. The other filters still work. Of two equal names the first counts. Edits apply to the
running daemon at once.

**Upgrade `tdo` on every machine that shares this file before you add the first filter.** Versions up to 0.10.1
refuse the whole file because of the unknown key: a running daemon keeps its old settings and reports an
error, and it does not start again until it is upgraded.

## Example

```toml
vdir = "~/.local/share/vdirsyncer/tasks"
timezone = "America/New_York"

[storage]
format = "new"

[lists.bills]
show_in_today = false
sort = { field = "title", descending = false }

[[groups]]
name = "Home"
lists = ["inbox", "personal"]

[[filters]]
name = "Missing amount"
query = 'has:"invoices from" not has:amount is:open'
```
