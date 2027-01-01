# Backups

Twydo makes backups of your tasks by itself. Sync already keeps copies on the server and on your
other devices, but it also carries a mistake to all of them within minutes. A backup is a copy that
sync does not touch.

`tdo backup restore` [puts missing tasks back](#restoring-missing-tasks), and on request
[old versions](#putting-old-versions-back) of tasks that changed or were damaged. It can also
[rebuild your lists on an empty account](#starting-again-with-an-empty-account). The reasons behind
all this are in the [design](superpowers/specs/2026-12-27-task-backups-design.md).

## When backups are made

| Reason | When |
|---|---|
| `auto` | Checked every hour while the daemon runs, and before the first sync after a start or a wake from sleep when the last check is over an hour old. Written only when something changed |
| `upgrade` | When a version of Twydo starts for the first time, before it changes any task file. If that fails, a warning says that this version started without one |
| `manual` | `tdo backup now` |
| `before-restore` | Before a restore writes anything |

This needs no setup and also works without `[sync]`. Each device backs up its own copy, the
[gateway's container](gateway.md) included.

A sync waits at most 30 seconds for a backup that is due, then goes on without it. A backup that
fails is tried again after 5 minutes, then ever later, up to an hour. Saving a task never waits for
the backup folder.

## What is kept

A backup is removed only when none of these keeps it:

- every `auto` backup of the last 48 hours;
- one `auto` backup for each of the last 30 days, and of the last 12 months, that have one;
- the newest 3 `upgrade` backups, and all of them for 30 days;
- every `before-restore` backup for 30 days;
- every `manual` backup, until you delete its folder;
- the newest backup, and the newest one with tasks in it and nothing in doubt;
- a backup from before a [sudden loss](#when-many-tasks-are-suddenly-gone).

So a deleted task stays in backups for up to about a year. Backups are **not encrypted**; the folder
is readable only by your user.

## Finding a lost task

```sh
tdo backup find "water filter"      # which backup has it last
tdo backup list                     # all backups, newest first
tdo backup diff <id>                # what changed since that backup
tdo backup diff <id> --against latest --list Home
```

- `find` searches titles and notes, ignoring case. `--versions` lists every version of each task it
  found, newest first, with the first and last backup that has it.
- `diff` names tasks that are `missing`, `added`, `changed`, `maybe moved` (gone, while a new task has the
  same title and creation time) or `unreadable`. `--list` and `--task <uid>` narrow it.
- `latest` stands for the newest backup. `now`, `list`, `find`, `diff`, `status` and
  `verify` take `--json`.

In the TUI, [`:backups`](tui.md#backups) shows the backups and what changed since each, and restores from them.

## Restoring missing tasks

```sh
tdo backup restore <id> --task <uid>     # one task and what is missing of its family; can be repeated
tdo backup restore <id> --list Home      # the missing tasks of one list
tdo backup restore <id> --all
```

`find` prints the UID. The command first shows what it would do and then asks. `--dry-run` stops after
showing, `--yes` does not ask and is needed where there is no terminal, `--verbose` names every task, and
`--json` prints the preview and the result. The exit code is 1 when a chosen task is blocked.

- Without an option only tasks that are **missing** come back, with the same id, in their old list, exactly
  as they were. Twydo cannot tell why a task is missing, so one you deleted on purpose comes back too.
- **Families** stay together: a missing subtask brings its missing parent, and the reverse.
- A task that was **maybe moved** to another list is left out, because it would then exist twice.
  `--task` restores it anyway.
- **Blocked** tasks are named with the reason: another task has the place, a conflict is open, or the backup
  was in doubt about them. The others are still restored.
- Restored tasks **sync to all your devices**. A reminder of the last 24 hours can notify again.

The daemon makes a `before-restore` backup, then writes all tasks as one operation. If anything it relied on
changed since you saw the preview, or that backup cannot be made, it writes nothing. The command ends
with `tdo op undo <operation>`, which takes the whole restore back; in the TUI, `u` does. After a restore, `latest` is the
`before-restore` backup; use the id of the one you restored from.

A list whose files **vanished here** (`emptied here` in `tdo status`) can only be restored whole: after a part
of it, the next sync would take the rest for deleted. A list that was **emptied on the server** while the
files are still here is not written to; see [emptied lists](sync.md#emptied-lists). A list whose folder
is gone needs [another list](#into-another-list) to go to.

## Into another list

```sh
tdo backup list <id>                               # the lists in a backup: id, number of tasks, name
tdo backup restore <id> --list Home --to Recovered
```

`--to` copies the tasks into a list that exists, given by id or name. Use it when the old list is gone or
held as emptied on the server. It goes with `--list` or `--task`, not with `--all`.

- The copies get **new ids**, because the old list may still exist on the server and come back. All
  else stays as it was, and subtasks stay with their parents. The same task always gets the same new id in
  a list, so doing it twice, or on two devices, makes no second copy.
- A task that **still exists** in any list is left alone. `--task` copies it anyway, and so does `--list` when
  the list is held as emptied on the server, where the files here may be the last ones. You then have it twice.
  The preview counts those that changed since the backup apart: the copy is the old version, and the newer one
  stays where it is.
- A subtask whose parent still exists in another list is blocked, because a family cannot be in two lists,
  unless a copy of the parent is already in the new list. Name both with `--task`, or restore without `--to`.
- `--changed` and the other options below are about copies that are already in the list.
- For a repeating task with copies completed or skipped since the backup, the preview warns that the same one may now
  be there twice.

`tdo op undo` removes the copies again. If they were the only tasks of the list and had already synced, the
list then counts as `emptied here`, and only `tdo sync --force-delete <list>` empties it on the server too.

## Putting old versions back

These options go with `--task`, `--list` or `--all`, also together. The preview counts each kind apart
and names the option for what it leaves alone.

| Option | Also puts back |
|---|---|
| `--changed` | the old version of tasks that changed since the backup. One that was completed, cancelled, reopened or repeated since only when you name it with `--task` |
| `--changed --rewind` | those too, without naming them: finished tasks open again and repeating ones go back |
| `--replace-damaged` | tasks whose file cannot be read now, and tasks that Twydo can no longer edit but could in the backup |

- With `--task`, only the tasks you name get their old version back. Name the subtasks too if they should.
  A missing subtask of a damaged parent comes back only when you name the parent as well.
- What is replaced is in the `before-restore` backup, and `tdo op undo` brings it back. The undo is refused
  when a subtask added since would lose its parent, or when a parent it needs has changed.
- A task that was read-only in the backup too is never replaced, nor is a file that now belongs to
  another task or is not text.
- Twydo cannot tell damage from something another app added on purpose. Read the reasons in the preview
  before you use `--replace-damaged`.
- An old version of a repeating task rewinds it, but the closed copies made since stay. The preview names
  such tasks.

## After a faulty release

If a new version of Twydo damaged your tasks, and sync carried that to the server:

1. Stop the damage: `tdo sync off` on the machine that does it, or stop its container.
2. Go back to the last good version there, and on every other machine that runs the faulty one. In the
   container, name a version in the compose file instead of `latest`.
3. See what happened: `tdo backup diff <id>`, with the `upgrade` backup of the faulty version, or the last
   `auto` one before it.
4. Repair, on **one** machine: `tdo backup restore <id> --all --changed --replace-damaged`. Add `--rewind` if
   the fault completed or advanced tasks.
5. `tdo sync on`. The repaired tasks go to the server and from there to your other devices.

## Starting again with an empty account

`--from <folder>` reads another folder of backups: one from another machine, or a copy you kept elsewhere.
`tdo backup status` on the old machine prints which folder that is. Twydo writes nothing to it. The daemon reads
it, so its machine or container must see the folder.

1. Set up Twydo with the new account and a new, empty vdir.
2. Look at what there is, and choose one backup for everything:

   ```sh
   tdo backup list --from /mnt/copy            # the backups
   tdo backup list <id> --from /mnt/copy       # the lists of one
   ```

3. Create the lists in the TUI. Their names, colors and order do not come back by themselves.
4. Restore list by list, by name. Where two lists have the same name, use the ids: those of the backup are
   in step 2, and those of the new lists are the names of the folders in your vdir, each with the list's name in
   its file `displayname`. The command also prints the ids to choose from when a name fits several lists. It
   helps to note which became which:

   | In the backup | Name | New list |
   |---|---|---|
   | `inbox` | Home | `new-id-1` |
   | `old-id-2` | Home | `new-id-2` |

   ```sh
   tdo backup restore <id> --from /mnt/copy --list inbox --to new-id-1
   ```

   Every blocked task is named with its file and the reason. If one of the runs is cut off, run it again: what is
   already there is left alone.
5. Run `tdo sync`, then compare the lists with step 2. What was blocked can be
   [taken out](#taking-tasks-out-of-a-backup) of the backup as files.

`--from` also works without `--to`, for a machine that has the same lists. `latest` then means the newest
backup in that folder, and the `before-restore` backup goes to this machine's own.

If the command says that the daemon is older than itself, nothing was restored: stop it with
`tdo daemon stop`, so that the next command starts the new one.

## Taking tasks out of a backup

```sh
tdo backup extract --from <backup folder> --out <new folder>
```

`tdo backup status` prints the folder that holds the backups; each is a folder in it, named by its id. `--list`
or `--task <uid>` takes only those. The files are copied exactly as they were. The new folder appears
only when everything is there and checked. Twydo refuses a place inside your tasks, its state or
the backups.

This needs no daemon, no configuration and no network, so it also works when Twydo itself is broken. With
`--from`, so do `list`, `find`, `verify` and `diff --against`.

- A damaged file stops the extraction. `--skip-damaged` takes the rest, names what it left out, also in
  a file `SKIPPED`, and exits with 1.
- Without any `tdo`: run `sha256sum -c SHA256SUMS` in the backup's folder. The `.ics` files under `data/`
  are ordinary iCalendar, one task each, for any program that reads that.

To put a task back without `tdo backup restore`, copy its `.ics` file into its list's folder in the vdir while
no file has that name. The daemon sees it and the next sync uploads it. Some servers may refuse a task whose
id they have seen deleted; this has not been tested with any real server.

## When many tasks are suddenly gone

Each new backup is compared with the one before. Twydo warns when a list is missing or a list of 5 or
more tasks became empty, when at least 5 tasks and 20% of all are gone, or 50 tasks, and when 5
or more tasks can no longer be read or edited. `tdo status` and `:errors` show the warning, and the last
good backup from before is kept. If the loss is right, for example after a clean-up, run
`tdo backup dismiss <id>` with the id in the warning.

If a new version of Twydo did it, see [After a faulty release](#after-a-faulty-release). Slow losses do not
warn.

## Checking that backups work

`tdo status` shows the last backup, and why there is none when they fail. The TUI shows it in `:errors`, and
in the status line once no check has gone well for a day. `tdo backup status` shows more:

- where the backups are, how many and how large they are, and when the next check is;
- what is **in doubt**. When a crash or a conflict leaves an operation half done, backups are still made, but
  marked incomplete, with the task files concerned. They stop being marked once its conflicts are resolved. For
  an operation dropped with `tdo op abandon`, look at the tasks and then run
  `tdo backup settle <operation>`. Deleting a list puts none of its finished changes in doubt, synced or not;
  one that was still half done stays in doubt;
- which backups are **damaged**. `tdo backup verify` reads them all again and exits with 1 if one is.
  Delete a damaged backup's folder by hand. One that only *cannot be read now* may be fine: look at its disk
  first.

## Another folder

By default backups are in `<state_dir>/backups/<vdir id>/`, on the same disk as your tasks. To use another
disk, set [`[backup] dir`](config.md#backup) and run `tdo backup init` once. Twydo never creates that folder
by itself, so a disk that is not mounted gives an error instead of backups in the wrong place. After
a backup folder was lost, `tdo backup init` starts a new one.

For copies in another place, point your usual backup program at the folder. If a vdir's state was removed,
Twydo does not know its old backup folder any more: it starts a new one beside it and leaves the old one
alone.
