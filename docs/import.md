# Import a frozen 2Do account

Twydo 0.8 uses its own [task format](data-model.md). Use `tdo import` once to copy
an existing 2Do-format CalDAV account into a separate account. The import desktop
takes its snapshot from CalDAV, so it includes uploads from other desktops even
when they have yet to reach its local vdir.

## Prepare the destination and choose the window

- Prepare a separate account with no tasks and its exact calendar-home URL. Prepare a
  fresh destination config with `[storage]` and `format = "new"`, plus a new vdir
  and state directory. See [configuration](config.md) for credentials and paths.
- Keep the installed 0.7.x binaries and the original configs, vdirs and state for
  rollback. Prepare the replacement binary on every desktop and the NAS.
- Start the cutover just after the old notifier has delivered its daily digest.
  Use the configured timezone and digest time. Leave enough time for import,
  the first destination sync and the new notifier startup **before the next daily
  digest and within `[notifications].catch_up_hours` of shutting down the old
  notifier**.

## Finish syncing every source device

1. Let 2Do finish syncing, then disconnect it from the old account. On the NAS,
   stop the gateway first. Close each TUI.
2. On **every desktop and the NAS**, use the installed **0.7.x** binary to drain
   queued writes, resolve pending operations and conflicts, and finish one clean
   sync with the intended old account. Stop that daemon. Keep each old config,
   vdir, state and generated vdirsyncer pairing together.
3. Upgrade each stopped device, then run this command with its old config.

   ```sh
   tdo status --freeze-check --config /path/to/old/config.toml
   ```

   The offline check compares the generated pairing's calendar-home URL and
   username with the configured account and reads the saved successful sync,
   per-collection status and pending-work evidence. The generated file and saved
   success are the evidence for the last run. Keep both unchanged after syncing.
   The check opens no connection to a daemon or the server. Require exit 0 on every device. Exit 1 means a condition
   blocked the freeze, and exit 2 means the check could not run. If it reports
   missing or mismatched evidence, use 0.7.x to fix the old config or pending work,
   sync the intended account and stop again. The importer repeats the check on
   the import desktop. The operator confirms the other devices.
4. Once all the checks pass, make the old account read-only in Synology. Keep
   old clients disconnected during the import.

## Review and import

Select the fresh destination configuration as the import desktop's active
Twydo config (`$XDG_CONFIG_HOME/twydo/config.toml`, normally
`~/.config/twydo/config.toml`). With the destination daemon stopped, run a dry run using a fresh
snapshot path outside both vdirs and state directories.

```sh
tdo import --snapshot /path/to/frozen-snapshot \
  --old-config /path/to/old/config.toml --dry-run
```

The dry run downloads the frozen account, checks the destination, prints the
list mapping and conversion report, and discards its temporary snapshot.
Review preserved read-only resources, expected differences in dates, ordering
or recurrence, and any resource listed for quarantine. Decide how to preserve
each quarantined obligation before proceeding. Add one
`--accept-quarantine <key>` for each exact key printed in the report.

Run the same command without `--dry-run` and with those acceptance flags. The
import creates lists and resource names on the destination. It leaves the old
account and local source state intact. The saved snapshot and quarantine retain
source bytes for review or recovery. Keep them private.

If the write is interrupted, rerun the exact write command with the same
snapshot path, settings and acceptance keys. The saved record identifies the
planned files and their bytes. The importer can recognize a completed upload
after a lost reply when the bytes match exactly. It refuses to overwrite a name
holding different bytes. Daemon startup is blocked while an import record is
unfinished.

| Exit | Meaning |
| --- | --- |
| 0 | Dry run or import completed successfully. |
| 1 | The report found an unaccepted quarantine or another blocking conversion condition. |
| 2 | The command was refused or failed. Read its diagnostics before retrying. |

## Switch the clients

Finish import, first destination sync and notifier startup within both planned
deadlines. Apply the printed list, group and default-list settings to the
destination config. Start the new daemon on the import desktop and let the first
sync finish and the notifier catch up. Point each other updated device at the
new account, with a fresh vdir and state, and apply the same mapping before
starting its daemon. Complete the switch in one sitting.

Restart the gateway with its existing origin and gateway state. During the
separately approved production rollout, reload the phone app, verify pairing,
run `tdo notify test` and check one push delivery. Fresh delivery history can
produce duplicate catch-up reminders. See [gateway operation](gateway.md).

## Roll back if the window closes

If either deadline is at risk, roll back while the old notifier still has time
to deliver. Stop the new services, restore the previous binaries and original
configs and state, restore write access to the old account, and restart the
old daemons and gateway. Changes made to the new account stay there. Keep the
old account, snapshot, quarantine, state and binaries until the user chooses
when to retire them.

The [release server check](superpowers/specs/2026-12-09-own-data-model-design.md#13-server-check-needs-the-users-approval)
is a separate approval step. It uses synthetic data and happens before release.
