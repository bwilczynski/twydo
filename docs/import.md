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
  rollback. Copy each active old config to a private path such as
  `~/twydo-old/config.toml`, outside both vdirs and state directories. Keep that
  copy for the freeze check, import and rollback. For a Stow or other dotfile
  symlink, copy its contents and record how to restore the old link. Leave the
  linked source file intact. Prepare the replacement binary for every device.
- Start the cutover just after the old notifier has delivered its daily digest.
  Use the configured timezone and `morning_time`. Finish import, the first
  destination sync and the new notifier startup **before the next daily digest
  and within `[notifications].catch_up_hours` (24 by default) of stopping the
  first old notifier**.

## Finish syncing every source device

1. Let 2Do finish syncing, then disconnect it from the old account. On the NAS,
   stop a separately managed gateway first. For a combined Docker deployment,
   use the procedure below. Close each TUI.
2. On **every desktop and the NAS**, use the installed **0.7.x** binary to drain
   queued writes, resolve pending operations and conflicts, and finish one clean
   sync with the intended old account. Run `tdo daemon stop` with that binary,
   including under an installed unit. Other normal commands can restart it.
   Keep each old config, vdir, state and generated vdirsyncer pairing together.
   Preserve modification times when copying or restoring the state directory
   (for example, with `cp -a`). If a copy changed the times and the freeze check
   refuses, run another clean 0.7.x sync on the old account and stop again.
3. Upgrade each stopped device, then run this command with its old config.

   ```sh
   tdo status --freeze-check --config "$HOME/twydo-old/config.toml"
   ```

   The offline check compares the generated pairing's calendar-home URL and
   username with the configured account and reads the saved successful sync,
   per-collection status and pending-work evidence. The generated file and saved
   success are the evidence for the last run. A generated pairing newer than the
   saved sync status does not establish a clean sync. Keep both unchanged after syncing.
   The check opens no connection to a daemon or the server. Require exit 0 on every device. Exit 1 means a condition
   blocked the freeze, and exit 2 means the check could not run. If it reports
   missing or mismatched evidence, use 0.7.x to fix the old config or pending work,
   sync the intended account and stop again. The importer repeats the check on
   the import desktop. The operator confirms the other devices.
4. Once all the checks pass, make the old account read-only in Synology. Keep
   old clients disconnected during the import.

### NAS with Docker Compose

The Compose service runs the daemon and gateway in the same container. Close
the phone app and pause access to the gateway at the reverse proxy so it
receives no further edits. Keep the old image running while you drain and sync.
Using the repository's example service and bind mount, copy the old host
configuration to `./data/old/config.toml` with private permissions readable by
the container user. This appears as `/data/old/config.toml` inside the container.

```sh
docker compose exec twydo tdo sync
docker compose exec twydo tdo status
docker compose stop twydo
```

Check for a clean sync and resolve pending work or conflicts before stopping.
Point the Compose service's image at the approved new build, keeping the old
image reference for rollback. With the service stopped and its old volume and
paths available, run the offline check through the one-off container:

```sh
docker compose run --rm --no-deps twydo tdo status --freeze-check --config /data/old/config.toml
```

The image entrypoint executes the supplied command directly. Require exit 0.
If stopping interrupted a periodic sync or the check otherwise exits 1, switch
back to the old image, resolve the reported problem, finish a clean sync and
stop again before retrying the check.

## Review and import

### Install the destination config

On every desktop, move the active old file or symlink aside once its private copy
is in place. Do this on the importing desktop before the dry run and on each
other desktop when switching it after import. Create a separate fresh config at
`$XDG_CONFIG_HOME/twydo/config.toml` (normally `~/.config/twydo/config.toml`) with
its own new vdir and state directory. `tdo config init` refuses while the active
old file is in place. If the old config is managed by Stow or another dotfile
tool, replace the active link or use a separate config root for the cutover.

### Run the import on one desktop

Use the private old config copy for the dry run and write run. With the destination
daemon stopped, use a fresh snapshot path outside both vdirs and state directories.

```sh
tdo import --snapshot /path/to/frozen-snapshot \
  --old-config "$HOME/twydo-old/config.toml" --dry-run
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
| 1 | The import is blocked, for example by an unfrozen source, unaccepted quarantine, conversion difference or server refusal during the run. |
| 2 | Usage, configuration, path or I/O error. Read the diagnostics before retrying. |

## Switch the clients

Finish import, first destination sync and notifier startup within both planned
deadlines. Apply the printed list, group and default-list settings to the
destination config. Start the new daemon on the import desktop and let the first
sync finish and the notifier catch up. On each other desktop, follow the
[config move-aside steps](#install-the-destination-config), point the fresh config
at the new account, and apply the same mapping before starting its daemon. The daemon creates the
new vdir if it [does not exist](config.md#a-missing-vdir).
Complete the switch in one sitting.

For Docker, put the new config at `./data/config/twydo/config.toml` in the
example bind mount. Create a separate password secret file for the new account.
In the example Compose file, point `secrets.caldav_password.file` at that file
so the new config's `password_command` reads it at
`/run/secrets/caldav_password`. Keep the old secret file for rollback.
Set the new config's vdir and state to fresh container paths such as
`/data/new-vdir` and `/data/new-state`. Keep the old paths and the separate
gateway state on the same volume. Apply the printed mapping and run
`docker compose up -d twydo` with the new image. Reopen gateway access after
the service is ready.

Restart a separately managed gateway with its existing origin and gateway state. During the
separately approved production rollout, reload the phone app, verify pairing,
run `tdo notify test` and check one push delivery. Fresh delivery history can
produce duplicate catch-up reminders. See [gateway operation](gateway.md).

## Roll back if the window closes

If either deadline is at risk, roll back while the old notifier still has time
to deliver. Stop the new services, restore the previous binaries and original
configs and state, restore write access to the old account, and restart the
old daemons and gateway. On Docker, restore the old image reference, active
config and Compose password secret source before starting the service again.
Reconnect 2Do to the old account if you intend to resume using it. The restored
notifier may repeat catch-up reminders already delivered by the new notifier.
Changes made to the new account stay there. Keep the old account, snapshot,
quarantine, state and binaries until the user chooses when to retire them.

The [release server check](superpowers/specs/2026-12-09-own-data-model-design.md#13-server-check-needs-the-users-approval)
is a separate approval step. It uses synthetic data and happens before release.
