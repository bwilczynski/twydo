# Task backups and restore

Date: 2026-12-27. Issue: [#23](https://github.com/bwilczynski/twydo/issues/23). Status:
approved on 2026-12-27; stages 1 to 3 are built, see [backup.md](../../backup.md). The details of stage 4
([#259](https://github.com/bwilczynski/twydo/issues/259), section 8.5) were added and approved later that day.

The user asked for automatic backups, so that tasks can be restored if something bad happens to them.

**Decided by the user on 2026-12-27:**

- "Something bad" is mostly: a fault in a new Twydo version that damages the local files on the always-on
  server and uploads the damage to CalDAV; a mass removal of local files; important tasks deleted by accident.
- Twydo may overwrite a file it cannot read when the user confirms that with a flag.
- The same flag may replace a task that can be read but not edited, when the backup's version is editable.
  This is an exception to the read-only rule of the [data model design](2026-12-09-own-data-model-design.md),
  for a restore only.
- A restore into another list leaves tasks that still exist alone (8.5).
- It also copies tasks that Twydo cannot edit, changing only their ids and links, as a move of a family
  already does with its cancelled subtasks. They stay read-only.

The points that most need a look are in [section 14](#14-main-choices).

## 1. What is missing today

Tasks exist on the server and in the vdir of every device, so losing one disk loses nothing. A bad
*change* is different: sync carries it to every copy within minutes.

| Existing protection | What it does not cover |
|---|---|
| Undo | One session only |
| Operation journal | Only edits made through this machine's daemon, kept for `retention_days` (30) after they synced |
| Conflict store | Only tasks changed in two places |
| `:recover`, `:export-list-backup` (now `:export-deleted-list`) | Only lists that were forgotten or deleted; the second has no restore |

Not covered at all are the user's main cases: a Twydo release that damages many files and uploads them, a
mass removal, and a deletion noticed later. Nor is a server that loses or empties lists.

## 2. Goals, non-goals, anti-goals

**Goals**

- Regular copies of all task files, made without the user doing or remembering anything.
- Get back one task, one list or everything, without knowing which day to look in.
- See exactly what a restore will do before it does it, and be able to undo it.
- Copies that can be checked and read when Twydo's daemon, config or state is gone.

**Non-goals for this version**

- Uploading backups anywhere. The folder is made to be copied by a tool the user already has.
- Backing up the config, passwords, paired phones or push subscriptions.
- Turning the account back to exactly how it was on a day, which would delete newer tasks.
- Refilling a server list that was emptied while the local files still exist (section 9).
- A backup screen in the TUI (added [later](2026-12-27-tui-backups-design.md)) or on the phone.
- Restoring single fields, taking over another machine's store, and settings for what is kept.

**Anti-goals**

- A restore that deletes a task, or silently replaces a newer version.
- A backup that fails for weeks without anyone noticing.
- Old good copies pushed out by new damaged ones.
- A backup presented as complete when it is not.
- Waiting for the backup disk when saving a task.

## 3. Approaches

| | Approach | Trade-off | Outcome |
|---|---|---|---|
| 1 | **Dated folders of plain files, made by the daemon** | Full copies use more disk than needed, but a vdir of a few hundred tasks is only a few MB. Readable without Twydo; no new dependency | **Proposed** |
| 2 | A git repository of the vdir | Compact, with history and diffs. Needs git on every machine and in the container, and expiring old copies means rewriting history | Not proposed |
| 3 | An external tool (restic, borg, file system snapshots) | Least code and good off-site. Files copied back by hand skip the journal, the preview and undo | Not proposed as the feature; works well *on top of* the backup folder |

Unchanged files are not hard-linked between backups: one damaged file would then damage every copy.

## 4. What a backup holds

```
<store>/
  store.json                         format and a random store id
  20261227T060012Z-3fa9c2d1/
    manifest.json
    SHA256SUMS                       covers manifest.json and every file below
    data/<collection>/displayname, color, order, *.ics
    evidence/                        only when needed, see 4.1
```

- Task files and list metadata are copied byte for byte, including files Twydo cannot parse. Local
  edits that have not synced are included.
- `manifest.json` holds the format, id, time, reason (`auto`, `upgrade`, `before-restore`, `manual`),
  Twydo version, storage format, counts per list, the size and SHA-256 of every file, the marks
  `incomplete` (4.1) and `drop` (6.2), and a sequence number, one higher than any in the store. "Newest"
  always means the highest number, so a clock set back confuses nothing.
- Directories have mode 0700 and files 0600: backups contain task titles and notes, unencrypted.

### 4.1 Consistency

A backup must never be taken halfway through an operation without saying so. The daemon therefore
does what every write does first:

1. Take the vdir lane as a write, then the exclusive vdir lock. No sync and no other write runs.
2. Run journal recovery, so a write interrupted by a crash is finished.
3. Apply edits still waiting in the write queue, oldest first, with the ordinary drain.
4. Read everything into memory and let the lock and lane go. Only then write to the backup disk, so
   a save may wait for a read of a few MB but never for the backup disk. More than 256 MB of files
   fails the backup with a clear message instead of filling the memory.

Three situations can still leave files that do not belong together:

- **A stuck entry.** Recovery could not finish it because a file changed meanwhile. Some of
  its writes may already be in the vdir. It also stops the drain, so earlier edits stay queued.
- **An abandoned entry.** The next sync abandons a stuck entry. Its applied writes *stay* and every
  other write becomes a `journal` conflict ([sync.md, Known limits](../../sync.md#known-limits)).
  `tdo op abandon` leaves the same mixture without conflicts. This can last for weeks.
- **An unfinished list operation.** It blocks both recovery and the drain.

Refusing to back up then would mean no backups for weeks, so the backup is made and marked
`incomplete`. The manifest names the affected paths:

- `<collection>/*` for the list of an unfinished list operation, and `*` when a record cannot be read;
- every path in a stuck entry;
- every path with an unresolved `journal` conflict;
- every path in an abandoned entry that is not settled (below);
- the paths of edits still queued.

`evidence/` holds copies of those entries, conflicts with both versions, and queued edits, for
inspection by hand. Families that touch an affected path cannot be restored from this backup; the preview
names the newest backup where they are clean. All other tasks in it are as good as in any backup.

**Settled entries.** Abandoned entries are never pruned, so an unclear one must not mark every later
backup for ever. An abandoned entry is unclear unless all its files hold its `before` bytes (nothing was
applied) or all hold its `after` bytes (it was finished). A file that holds neither also makes it unclear:
it may be a later edit on top of half an operation. It becomes settled, and stays so, when its files reach
one of those two states, when every `journal` conflict recorded for it is resolved, or when the user has
looked and runs `tdo backup settle <operation id>`. `tdo backup status` lists the unclear ones.

Deleting a list abandons the entries whose files went with it, so their files can no longer tell. Such an
entry is settled when it had been applied: it has `synced`, or the copy of the list under `retired/` holds it
as `applied`. Otherwise it was unfinished, and stays unclear until its conflicts are resolved or the user
settles it.

An unreadable vdir, list folder or task file fails the backup instead of leaving a hole. So does a vdir
without any list folder when the previous backup had some: that looks like an unmounted disk.

### 4.2 Writing it safely

1. Take the store's lock exclusively. Create a new hidden `.partial-<id>` folder. Every file is created
   new, never overwritten, so names that differ only in case on a case-insensitive disk are an error.
2. Write and fsync every file, `SHA256SUMS` last, then fsync the directories.
3. Read everything back and compare it with the hashes taken in memory.
4. Check the store id again (4.3), rename to the final name without replacing anything, and fsync the store.

Where the file system has no rename that refuses to replace, as on some network disks, Twydo checks under
the lock that the name is free and renames normally. That cannot destroy a backup: the system refuses to
rename a folder over one that is not empty.

**Removing** a backup takes the same lock and first renames it to `.deleting-<id>`. Hidden folders are never
listed or used. The next backup cleans up those a crash left behind.

**Reading** takes the lock shared, so nothing is removed meanwhile. A read-only copy without a usable lock is
read without one. That is safe because the bytes used are themselves hashed (4.4): a file that
changes or disappears is an error, never a wrong result.

### 4.3 The store, and disks that are not mounted

- The default store is `<state_dir>/backups/<vdir id>/`, beside `vdirs/`, so moving a vdir's state away
  to start again does not take the backups along. In the container it is on the `/data` volume. The
  daemon creates it, once.
- The state directory remembers the store id. If the store is gone or has another id, the daemon
  writes nothing and reports `backup folder is not the expected one; is its disk mounted?`.
- A configured `dir` is **never** created by the daemon. `tdo backup init` creates the store there.
  Without this, an unmounted external disk would silently put backups on the system disk. `init` accepts
  only a new or empty folder, and is also how to start again after a store was deleted.
- **An unknown store is never taken over.** After a vdir's state was moved away, the default folder
  holds a store the new state does not know. The daemon then starts a new one beside it, named
  `<vdir id>-<random id>`. The old one is left alone, never pruned, named in `tdo backup status`, and
  readable with `--from`. The same goes for another machine's store: read it, do not write to it.
- After resolving symlinks, the store must not be inside the vdir, `<state_dir>/vdirs/` or another store,
  nor contain the vdir. Being elsewhere in `state_dir` is fine: the default is.
- A disk that hangs must not hang Twydo: all store access runs on the backup thread. Nothing else
  waits for it, except a restore and, for at most 30 seconds, the first sync (section 5).

### 4.4 Trusting a backup

`SHA256SUMS` can be checked with `sha256sum -c`, without Twydo. Twydo reads a file once, hashes those
bytes and uses *the same bytes*, so a file changed after a check cannot slip through. It rejects

- files that are missing or not in the list, and hashes that do not match;
- symlinks, files with several hard links, and anything that is not a plain file or folder;
- names that are not a plain `<collection>/<file>`, such as absolute ones or `..`;
- names listed twice, or that would become one file where the bytes are going, for example by case.

The hashes find damage, not tampering by someone who can write to the store.
`tdo backup verify [<id> | --all]` checks on demand.

## 5. When a backup is made

| Reason | When |
|---|---|
| `auto` | A check every hour while the daemon runs, and **before the first sync** after daemon start or wake from sleep when the last successful check is over an hour old. Written only when something changed. Also without `[sync]` |
| `upgrade` | At daemon start, before the first sync, under a Twydo version that has not made one yet |
| `before-restore` | In every restore, before it writes. If it fails, the restore does not run |
| `manual` | `tdo backup now` |

- **Before the first sync,** because that sync may bring a week of changes, among them a deletion or damage
  made elsewhere. This is the last moment the old copy surely exists.
- **At most 30 seconds.** If the backup is not finished by then, the sync goes on and the problem is reported:
  a full or hanging disk must not stop Twydo. The files were already read, so the backup is still
  published if the disk answers later. It is lost if the daemon stops first, so this protection is
  strong but not absolute.
- **Skipping.** Only `auto` is ever skipped: when all paths and hashes equal the newest backup *and* that
  backup has just been read and verified. If it does not verify, a new one is written and the damage
  reported. A verified skip counts as success. The other reasons always write their own copy.
- **`upgrade`** is the direct answer to a faulty release, so it runs before the new version writes any task
  file: before journal recovery, the drain and the sync. Unfinished and queued operations go to `evidence/`,
  and only the tasks they touch count as affected. Usually there are none. It replaces an `auto`
  check due at the same start. The old version's last hourly backup is a second copy, made by code that
  was not yet faulty.
- **At startup** the daemon waits at most 5 seconds for the `upgrade` backup to be written. It is in memory by
  then, and the first sync waits for it as for any other.
- A failed automatic backup is retried after 5 minutes, doubling up to an hour.
- Every daemon backs up its own vdir, also the one in the gateway container, so there are independent
  copies on several machines.

## 6. What is kept

### 6.1 Rules

Each rule protects backups on its own. A backup is removed only when **no** rule keeps it.

| Rule | Keeps |
|---|---|
| Recent | Every `auto` backup of the last 48 hours |
| History | One `auto` backup for each of the last 30 days and 12 months *that have one* |
| Upgrade | The newest 3 `upgrade` backups, and all of them for 30 days |
| Before a restore | 30 days |
| Manual | Until the user removes it |
| Before a drop | Until the user dismisses the warning (6.2) |
| Always | The newest backup, and the newest one that is complete, verified and has any task |

- Upgrade backups do not compete with the day's `auto` ones. Otherwise a healthy copy made at start
  could be replaced minutes later by a copy of the damage the new version did.
- History takes the newest backup of a period that verifies and is neither `incomplete` nor `drop`; only
  if there is none does it take a marked one. Months of incomplete backups therefore never remove the
  last complete one.
- Counting periods that have a backup, not calendar time, means a laptop that was off for half a year
  keeps its old copies. A backup dated in the future counts as new.
- Removal runs only after a new backup was published. Before a day or month loses a backup, the one kept
  for it is verified. If none of that period verifies, that period is left alone and reported; all others
  are pruned as usual, so one damaged copy cannot stop pruning.
- With 4 MB per copy and a change in every hour, the store stays around 400 MB; usually far less.

### 6.2 Sudden drops

A new backup is compared with the newest verified one. It gets the mark `drop` when

- a list is missing; or a list that had 5 or more tasks is now empty;
- at least 5 tasks and at least 20% of all tasks are gone; or 50 tasks are gone, whatever the share;
- 5 or more tasks that Twydo could read and edit no longer are.

A small list that becomes empty does not warn, because clearing the last tasks of the Inbox is normal use.
Moves between lists do not change the total.

The backup is still made: it may be a deliberate clean-up. The newest complete, verified backup with tasks
from before it is protected, and `tdo status` and `:errors` show
`214 tasks an hour ago, 90 now; the earlier backup is kept` until `tdo backup dismiss <id>`. Ordinary
rotation goes on meanwhile. The next comparison uses the new state, so one drop warns once. Slow loss
below these limits is not noticed; history covers it. The numbers are proposals.

## 7. Finding and comparing

```
$ tdo backup list
ID                         MADE              REASON   LISTS  TASKS
20261227T060012Z-3fa9c2d1  today 07:00       auto         6    214
20261226T061544Z-91be07aa  yesterday 07:15   auto         6    231

$ tdo backup find "water filter"
Replace water filter   Home   last in 20261226T061544Z-91be07aa   not in your tasks now

$ tdo backup diff 20261226T061544Z-91be07aa --list Home
Home: 17 missing, 1 added, 3 changed, 2 maybe moved, 0 unreadable
  missing   Replace water filter
  changed   Book chimney sweep
              due    2026-12-28 -> 2027-01-04
              notes  changed (+2 -1 lines)
```

- **`find`** searches titles and notes in all backups, groups by task UID, and names the newest backup that
  has the task. It answers "when did I last have this?" without comparing days by hand. `--versions` lists
  every different version of each task, with the first and last backup that has it.
- **`diff <id>`** compares a backup with the current tasks, or with another backup (`--against <id>`).
  `--list` and `--task <uid>` narrow it. Changed tasks show each field that differs: title, notes,
  dates, repeat, alerts, tags, custom fields, status and parent. Other differences appear as
  `other properties`. A custom field whose kind is unknown never shows its value, as everywhere else.
- `latest` works in place of an id. There is no `yesterday`: with hourly backups it could mean several.
- Marks are shown. Read commands accept `--json`.

## 8. Restoring

### 8.1 What each task is

`tdo backup restore <id>` needs exactly one of `--task <uid>` (repeatable), `--list <list>` or `--all`.
Tasks are matched by UID **and** path (list and file name). The first row that fits counts:

| State | Meaning | Restored |
|---|---|---|
| blocked | See 8.3 | Never; the reason is shown |
| same | Identical bytes | Nothing to do |
| unidentified | Same path; the file there now cannot be parsed or has no UID, and the backup's UID is nowhere else | With `--replace-damaged` |
| read-only now | Same UID and path; readable now, but Twydo cannot edit it, and could in the backup | With `--replace-damaged` |
| moved on | Same UID and path; since the backup it was completed, reopened, or its repeat advanced | With `--changed`, when named with `--task`, or with `--rewind` |
| changed | Same UID and path; other differences | With `--changed` |
| elsewhere | The UID exists under another path | No |
| maybe moved | The UID is gone, but a task with the same `CREATED` and title has another UID | Only when named with `--task` |
| missing | The UID is nowhere, and its path is free | Yes |

- **Maybe moved** is needed because moving a task to another list gives it a new UID and leaves no link
  to the old one. Without it, restoring a list would duplicate every task moved out since. It is a
  guess: a task moved *and* renamed looks missing. The preview is where the user catches that.
- **Deleted on purpose** looks missing too. Twydo cannot tell why a task is gone, so there is no default
  selection.
- **Moved on** is kept out of `--list` and `--all`, so repairing a damaged list does not reopen
  finished tasks or rewind repeating ones. If the fault itself completed or advanced many tasks, `--rewind`
  includes them, and the preview counts them separately.
- **Read-only now** can be damage (a doubled `DUE`) or data another app added on purpose. Twydo cannot
  tell, so `--changed` alone leaves these. `--replace-damaged` includes them, and the preview gives the reason
  for each. A task that was read-only in the backup too is never replaced (8.3).
- **Unidentified** files are never replaced by `--changed` alone: the same path is strong evidence, since
  Twydo names files after the UID, but not proof. `--replace-damaged` adds those in the selection, without
  naming each, because a faulty release can damage hundreds. The preview lists them apart, and the replaced
  version is kept in the `before-restore` backup.

### 8.2 Families and repeats

- The unit is the family: a parent and its subtasks, as in the backup *and* as now. A family is written
  whole or left alone. A missing subtask brings its missing parent, and a missing parent its missing
  subtasks. The preview counts what was added to the selection. This is about tasks that are gone: an old
  version replaces only a task that is in the selection, so no newer edit is lost unasked.
- Subtasks added since the backup stay as they are. The journal entry guards the current members, so a
  subtask that joins after the preview stops the restore.
- A member that was "maybe moved" is left out and named; the rest of the family can still be restored.
- Putting back an old version of a repeating task rewinds it, while completed copies made since
  stay: completing it again gives a second copy. The preview says so, and also when a *missing*
  repeating task has completed copies newer than the backup.

### 8.3 What is blocked

- **Collision:** the path now belongs to another task.
- **Ambiguous:** the UID is in more than one file, or beside another UID, now or in the backup.
- **Read-only in the backup:** it may come back when missing, byte for byte, with the same
  reason. It never replaces an existing file.
- **Bad result:** the planned files are laid over the current ones in memory and checked with the ordinary
  structural rules. If a task would become unreadable, duplicated or read-only that is not so now (other
  than the case above), its family is blocked. Example: the old parent is now a subtask itself.
- **Open questions:** an unresolved conflict on a member, or a path named in the backup's `incomplete` mark.
- **Not text:** the backup or the current file is not UTF-8. Journal entries store text, so the current
  bytes could not be kept for undo. A file cut in the middle of a character is such a case; use
  `extract` (section 10). Raw bytes in the journal are left for later.
- **Failed hash:** the file is left out and named. Which task and family it held cannot be known, so the
  others are restored; only a subtask whose parent is lost this way is blocked. A bad manifest blocks the
  whole backup.

A blocked family does not stop others, and is listed in the preview.

### 8.4 Preview, then write

```
$ tdo backup restore 20261226T061544Z-91be07aa --list Home
From yesterday 07:15, list Home:
  restore      17 missing tasks
                 Replace water filter
                 Book chimney sweep
                 … 15 more (--verbose lists all)
  leave alone   3 changed since (add --changed to put the old versions back)
  leave alone   2 maybe moved to another list
These will sync to all your devices. 1 has a reminder that can notify again.
Restore 17 tasks? [y/N]
```

The preview always warns about sync, and when it applies about reminders and repeats (8.2). `--dry-run`
stops here. Without a terminal, `--yes` is required. After a yes, one job holds the lane, so edits
made meanwhile are queued:

1. Recover and drain (4.1). A stuck journal or an unfinished list operation refuses the restore.
2. Plan again and compare with the preview's digest. It covers the backup id and manifest hash, the options,
   the path, current hash and new hash of every file written or relied on, paths that must be free, family
   members, and unresolved conflicts. Any difference refuses with
   `your tasks changed since the preview; look again`, and nothing is written.
3. Make and verify the `before-restore` backup.
4. Take the vdir lock, check the whole plan of step 2 once more, and commit through the journal without
   letting the lock go. Outside step 3's read, the lock is not held while the backup disk is in use.

**One operation.** All writes form one journal entry of kind `restore`. Nothing is written if any check
fails. After a crash, recovery finishes it. If another program also changed a remaining file in
between, the journal rule applies: files already written stay, and each other one becomes a `journal`
conflict where *keep local* finishes it. So "all or nothing" holds, except in that case, which is reported.

**Undo.** The command prints the operation id; `tdo op undo <id>` takes it all back. It is refused if any
restored file has changed since, and after the entry is pruned. The `before-restore` backup remains.

**Retry.** The request id is stored with the job and in the journal entry, as for other writes. If the
connection or the daemon dies, the client asks again with the same id and gets the first result. A new
request after success finds the tasks "same" and writes nothing. No separate receipts are kept; tests
decide whether they are needed.

**Sync.** Files keep their bytes, name and list, and upload as ordinary local edits. If another device
changed the same task meanwhile, that is an ordinary conflict. Restored tasks follow the normal reminder
rules, so a time in the last 24 hours can notify again. List names, colours and order are not restored.

### 8.5 A list that no longer exists, or a new account

If the list folder is gone, the restore refuses and asks for `--to <existing list>`, which works with
`--list` or `--task`, not with `--all`. The tasks get new UIDs, because the old list may still exist on the
server and come back.

```
$ tdo backup restore 20261226T061544Z-91be07aa --list Home --to Recovered
From yesterday 07:15, list Home, into Recovered:
  restore      17 missing tasks
  leave alone   3 still in your tasks (--task copies one anyway)
```

**The copy.** Its UID depends only on the old UID and the destination, and names the file:

- SHA-256 of `twydo-restore-1`, a NUL byte, the old UID (trimmed), a NUL byte and the destination's list id, all
  UTF-8. The first 16 bytes, with the version set to 8 and the variant bits set, are written as a UUID in
  lower case. A test vector fixes this for good.
- Every `UID` of a task in the file, and every reference to another task (`RELATED-TO` of any type,
  `X-TWYDO-COPY-OF`), is replaced by that rule. `X-TWYDO-COPY-OF` is unescaped first and escaped again. All
  other lines, the time stamps included, keep their bytes.

The result depends on nothing but the old file and the destination. Repeating the restore, also from another
backup, therefore finds the first copy instead of making a second, and a parent and a subtask restored in
two steps still belong together. A history link (`X-TWYDO-COPY-OF`) may name a series that was not copied,
or the other way round. Moves leave such links too, and nothing shown depends on them.

**What each task is.** The first row that fits counts. The *copy* is looked for under its new UID and path;
`--task` always takes the old UID.

| Now | With `--to` |
|---|---|
| Blocked, see below | Never; the reason is shown |
| The copy's path is taken by a file that cannot be read | *Unidentified*, as in 8.1: replaced with `--replace-damaged` |
| The copy is in the destination | *Same*, *read-only now*, *moved on* or *changed*, as in 8.1 against the file that would be written, each with exactly the option it needs there. A task that was read-only in the backup replaces nothing, whatever the option |
| The copy's UID is under another path | *Elsewhere*: left alone |
| The task still exists under its old UID, in any list | Left alone. Copied when named with `--task`, or with `--list` when its list is held as emptied on the server (section 9), where the local files may be the last ones |
| Maybe moved | Only when named with `--task` |
| Missing | Restored |

- A deleted copy brings no row of its own: the task is then what the rows below say, usually missing, so
  restoring again brings it back.
- *Maybe moved* stays the guess it is in 8.1: a copy that was moved on and renamed, or that has no creation
  time, looks missing. Copies of other tasks in the backup do not count as moved ones, because a repeating
  task and its completed copies can share title and creation time.
- When surviving tasks are copied, the preview counts them apart, and names those that changed since the
  backup: the copy is the old version, and the newer one stays where it is.
- The warning about completed copies made since the backup (8.2) looks for them under both UIDs, does not count
  those the backup has itself, and is also given when only completed copies are restored to a task that is
  already there.
- A task selection may cover several old lists. The preview names the list of each task.

**Families** follow 8.2, in the destination. A subtask's parent is looked for there first: a copy that is there
or is part of this restore is enough, also when the original still exists. Otherwise, if the original parent
still exists, the subtask is blocked, because a family cannot span two lists. The reason names the two ways
out: name both with `--task`, or restore without `--to` if the old list is still here. Surviving subtasks do
not follow a parent unasked. Every relative that keeps a family out is in the preview with its reason, also
when it was not selected. The guards of the journal entry use the new UIDs. A parent link between two lists of
the backup makes no family here: such a subtask is blocked by its own fault and does not hold up the parent.

**Blocked.** The rules of 8.3 are divided between the two places:

| Place | What blocks |
|---|---|
| Backup | Marked incomplete, ambiguous UID, several tasks in one file, not text, lost parent |
| Old UID and path | An unresolved conflict, or the UID in more than one file now, also with `--task`. A missing list, a reused file name and a held list do not: nothing is written there |
| Destination | Another task at the copy's path, an ambiguous UID, not text, an unresolved conflict on the copy or its family, a bad result, a list held as emptied here or on the server |

A task that was in the destination list in the backup is blocked too; it needs no `--to`. A task that was
read-only in the backup is copied when missing, must be read-only for the same reason afterwards, and never
replaces an existing file. The reason shown can hide a second fault, so its parent link is checked by itself: a
subtask is blocked when its parent in the destination is a subtask now.

**Undo** removes the copies and brings back what they replaced. The digest also covers the destination. If the
copies were the only tasks of the destination and had synced, the list then counts as *emptied here*: it is
emptied on the server only with `--force-delete`, as after any undone restore. `docs/backup.md` says so.

**Another store.** `--from <store>` reads another machine's store, or a copy of one, with and without `--to`.

- The daemon reads it, so the folder must be visible to the daemon's machine or container. The command sends
  an absolute path; a folder the daemon cannot open is a clear error. Nothing is written to it, no lock
  file either. Finding, opening and reading it all happen within the time limit of a restore.
- `latest` means the newest backup in that store. The preview shows the folder and the exact backup id. The
  digest covers the backup's manifest with the hash of every file, the resolved folder, and whether it is the
  own store, so a change of any of them after the preview is refused.
- The digest also covers the damaged and unreadable files the preview named, with and without `--from`. A read
  error that is not a wrong hash or a missing file stops the restore: the disk may be going away.
- The `before-restore` backup goes to this machine's own store. If `--from` leads to that one, also through a
  link, the restore runs as it does without the option.
- Paired phones cannot use it, like every backup method.

**Names from a damaged backup.** When the `displayname` of any list in the backup is damaged, `--list` takes only
ids, with and without `--to`: a name could otherwise stand for the wrong list. The error lists the ids.

**To rebuild on an empty account:**

1. Set up the account with a new, empty vdir.
2. `tdo backup list --from <store>` shows the backups, and `tdo backup list <id> --from <store>` the lists of one:
   id, name and number of tasks, empty lists included.
3. Create the lists in the TUI. Names, colours and order are not restored.
4. For each list: `tdo backup restore <id> --from <store> --list <old id> --to <new>`. Use the same backup for all.
   Blocked tasks are always all named, with file and reason, also without `--verbose`.
5. `tdo sync`, then compare the lists with step 2. `extract` gets out what was blocked.

**Older daemons.** The new request fields are optional, and an older daemon would ignore them and preview
something else. The preview therefore repeats the `--to` and `--from` it was asked for, and the command stops,
also with `--yes` and `--dry-run`, when they are not the same. Without either option an older daemon is fine.

### 8.6 After a faulty release

Repairing while the faulty version still runs would only damage the tasks again.
[backup.md](../../backup.md#after-a-faulty-release) gives this order:

1. `tdo sync off` on the machine that damages files, or stop its container.
2. Go back to the last good version there, and on every machine that runs the faulty one. In the container
   that means naming a version in the compose file instead of `latest`.
3. `tdo backup diff <id>` with the `upgrade` backup, or the last hourly one before it.
4. `tdo backup restore <id> --all --changed --replace-damaged`, on **one** machine. Use the store of a
   machine that has a good copy.
5. `tdo sync on`. The repaired tasks go to CalDAV and from there to the other devices.

Two rules make this work. An older version must be able to read a newer store: unknown manifest fields are
ignored, and the format number rises only when old readers would be wrong. And no backup is ever changed
or converted after it was published, whatever the version.

## 9. Lists emptied on the server

vdirsyncer stops when one side of a list became empty; [sync.md](../../sync.md#emptied-lists) says when
Twydo goes on by itself. For backups the result matters:

- **Applied.** Twydo accepted the emptying and removed the local files. The tasks are "missing" and a
  restore uploads them again. **An account with only one list belongs here too:** the guard against a
  server fault needs at least two emptied lists, so a single list can be emptied everywhere without a
  question. The newest backup is normally at most an hour old, but older if backups were
  failing, and confirmed changes made since are then in no backup.
- **Held.** Sync reports the list as emptied on the server, and the local files still exist. This happens when
  all of two or more lists are emptied at once, and in the other cases sync.md names. **The local files may
  be the only live copy.** Nothing is missing, so a restore is the wrong tool: it refuses to write to this
  list and says that the tasks are still here. It does not suggest `--force-delete`, which would delete
  them. Whether the emptying was meant is the user's decision, described in sync.md. `--to` another
  list stays possible.

**The hold must last.** Up to 0.11.0 the hold on lists that were all emptied at once is judged anew by every
sync. One list that syncs well, such as a new one made to recover into, ends it, and the next sync deletes the
local files of the others. Twydo therefore remembers which lists were held for this reason, in
`sync/manifest.json`. Each stays held, also across restarts, failed syncs and new lists, until it syncs normally
again or the user forces it with `--force-delete`. Only a list that still has a task from an earlier sync
proves that the server is well, and a sync that was cut short or had errors of its own applies no emptied list. Where an
earlier version held two or more lists without saying why, all of them count as held for this reason. This was
a fault of its own, fixed before stage 4 (#269, #270).

A list held as emptied *here* is the mass removal of local files the user named first, so it can be
restored, but only whole: every file the last sync knew in it must come back. With only some of them there,
the list no longer counts as emptied, and the next sync would delete the others on the server. What the
last sync knew is kept through failed syncs for this purpose only; if it is lost, nothing is restored to the
list. Undoing such a restore puts the list back to *emptied here*, never to emptied on purpose. If the server empties a list after a restore wrote
to it, the unsynced restore keeps the list held, so the restored tasks are not deleted.

Sending the surviving local files of a held list back to the server is worth having. It changes sync's own
evidence, so it needs its own design.

## 10. When Twydo itself is broken

```
tdo backup verify  --from <store or backup folder>
tdo backup extract --from <backup folder> [--list <name> | --task <uid>] --out <new folder>
```

With `--from`, `verify`, `list`, `find`, `diff --against` and `extract` run in the command itself: no daemon,
state directory or network, and no config needed. They never write to the backup.

- `extract` copies the original bytes, hashing what it copies (4.4), into a hidden folder beside `--out`, mode
  0700. When everything is there and verified, it renames that folder to `--out`, without replacing
  anything. An error removes the hidden folder, and a killed command leaves only that one. `--out`
  therefore exists complete or not at all.
- If a file fails, nothing is extracted. `--skip-damaged` extracts the rest, names what it left out in the
  output and in a `SKIPPED` file, and exits 1.
- **Not into live data.** If a config can be read, `extract` refuses a destination inside its vdir,
  `state_dir` or store. It always refuses a parent that looks like a list (it holds `.ics` or
  `displayname` files), a vdir (its folders hold `displayname`), a state directory or a backup store.
  Without a config, a vdir that has no list metadata cannot be recognised.
- Without any `tdo`: `sha256sum -c SHA256SUMS`, then open or import the `.ics` files with another program.

## 11. Configuration and visibility

```toml
[backup]                    # the whole table is optional
enabled = true              # false stops auto and upgrade backups; commands still work
dir = "/mnt/disk/twydo"     # default: under state_dir; needs `tdo backup init`
```

- An older `tdo` rejects a config with a `[backup]` table. Upgrade every machine before adding it to a
  shared config. The defaults need no config change.
- The numbers in sections 5 and 6 are fixed until someone needs keys for them.
- By default backups are on the same disk as the tasks. The server and the other machines cover a lost
  disk; for off-site copies, point an existing backup tool at the store.
- `tdo backup status` shows whether backups work, the last successful check, the last backup written, the last
  complete and verified one, the next check, the number and total size of backups, the store's path, why
  backups are incomplete, unclear operations (4.1), and warnings about drops.
- `tdo status` has one line of it: `last backup: today 07:00 (214 tasks)`, or the error and since when.
  `:errors` shows problems and warnings, and the TUI status line once nothing succeeded for a day.
- The daemon logs each backup, removal and change of failure with counts only, never a title.

## 12. How it fits the code, and in which order

| Part | Work |
|---|---|
| `twydo-core::backup` (new) | Capture, store, verification, retention, drop check and comparison. The last three are pure functions. Reading a store needs no config |
| `twydo-core::store` | A restore planner that gives one `Prepared` entry for `Locked::commit`, with byte and family guards. The UID mapping of `recover_list` becomes a shared function that is given the new UIDs |
| `twydo-daemon` | The backup thread, methods (`backup.create` answers when done; it is no job, because a job holds the lane while it runs), a job for restore, status fields, and the backup before the first sync after start and wake |
| `tdo` | `tdo backup`, shell completion, and the offline commands |
| Docs | A new `docs/backup.md`; changes to `config.md`, `architecture.md`, `sync.md`, `protocol.md`, `gateway.md` and the index |

The protocol only gains methods, job kinds and optional fields, so it should need no new generation; the
schema test decides. The forgotten-list and deleted-list backups stay as they are.

| Stage | Contents | Useful alone because |
|---|---|---|
| 1 | Capture, store, retention, drops, status; `now`, `list`, `find`, `diff`, `verify`, `extract` | Copies exist, and any task can be got out by hand |
| 2 | Restore of missing tasks to their own list, with preview, undo and retry | The most common accident |
| 3 | `--changed`, `--replace-damaged`, `--rewind` | Repair after a faulty release; the most delicate part |
| 4 | `--to`, restore with `--from`, rebuilding on an empty account | Lost lists and servers. Commands only: the TUI panel does not offer it |

Each stage can be released by itself. Stage 1 should come first and soon: backups only help with damage
that happens after they exist. The user's main cases need stages 1 to 3; stage 4 can wait.

**Measured in stage 2:** the journal is read in full on every write, and an entry with several hundred tasks
stays there for 30 days after its sync. After a restore of 500 tasks a save takes about as long as before
(145 ms against 132 ms in a debug build), so a restore stays one operation.

## 13. Tests

All use synthetic tasks, isolated directories and a fixed clock.

**Capture and store**
- A crash after the first of two journal writes, then a backup: both writes are in it, with no mark.
- The same crash, and another file of the entry changed: marked `incomplete`, with paths and evidence.
  Again after the next sync abandoned the entry, and after `tdo op abandon`; also when a later edit left a
  file that holds neither version. Each way of settling it ends the mark.
- An edit queued during a sync is in the next backup. Queued behind a stuck entry, it is in `evidence/`.
- A backup asked for during a sync waits. A save during a slow backup-disk write does not.
- A stop at each step of publishing and of removing leaves no broken backup listed; the next run cleans up.
- A full disk at each step: the error is shown, older backups are untouched, and the next try works.
- A changed byte, a missing or extra file, a bad manifest, a symlink, a hard link, a `..` name, a name
  listed twice and two names that differ in case are each rejected.
- A configured `dir` that is empty, has another store id, or disappears before the rename gets no files. One
  that hangs delays the first sync by 30 seconds and nothing else.
- State moved away: a new store beside the old one, which is unchanged.
- An empty vdir after a full one fails the backup.

**Timing, retention and drops**
- Start after a week off, with a server that deletes most tasks: a backup from before the sync has them all.
  The same after wake.
- A new version starts with an unfinished journal entry: the `upgrade` backup holds the files as the old
  version left them, and the entry as evidence.
- A healthy `upgrade` backup, then a sync that damages many files at once: the healthy one survives the day,
  and is protected by the drop rule.
- An unchanged vdir with a damaged newest backup writes a new one instead of skipping.
- A year of simulated hours with gaps, clock changes and a clock set back. Months of incomplete backups
  keep the last complete one. An emptied vdir never removes the last backup with tasks. A damaged monthly
  copy does not stop pruning elsewhere.
- Each drop limit just below and at its value. Clearing a small list does not warn.

**Restore**
- Every row of 8.1 and every reason in 8.3, each alone and beside a family that can be restored.
- Moved tasks are not duplicated. `--all --changed` does not reopen or rewind anything, and touches no
  read-only or unidentified file; `--rewind` and `--replace-damaged` each add exactly their own.
- Each kind of change between preview and yes, and between the `before-restore` backup and the commit: an
  edit, a sync, a new subtask, a new conflict, a file on a path that was free. Nothing is written.
- The connection lost after the commit, and the daemon killed before the commit, during it and before the
  answer: the retry with the same request id gives one restore.
- A crash halfway plus an outside change gives the `journal` conflicts 8.4 describes.
- Undo gives the exact bytes. `--to` twice, and from two backups, gives one copy.
- `--to`: every row of both tables in 8.5, and each option alone, with the original gone and still there. An
  edited, completed, unreadable or foreign file at the copy's place. The UID test vector, and UIDs with commas,
  folded lines and other alphabets.
- `--to` with families: restored in two steps; a parent copied before while its original survives; a surviving
  parent; a cancelled subtask, and a parent Twydo cannot edit; a repeating task with its completed copies.
- `--to` from a list held as emptied on the server, with a task edited since: the preview names it.
- `--to`, undo and redo, before and after the first sync, with and without other tasks in the list.
- A backup's cancelled task against an edited and against a cut-off copy: neither is replaced. The old UID in two
  files now, one of them in a held list. A cancelled subtask whose parent became a subtask. A task with the
  title and creation time of a deleted copy.
- A file of an unrelated list that becomes unreadable after the preview, and a `--from` link that then leads to
  the own store: nothing is written.
- Two lists with one name, a damaged `displayname`, an empty list and more than ten blocked tasks.
- `--from`: a store of another machine is byte for byte the same afterwards, and the safety backup is
  in the own store. A missing folder, one that hangs and one that is no store are clear errors. A link to
  the own store is an ordinary restore. A daemon
  that ignores the new fields gets no restore.

**End to end, with `twydo-testdav`, vdirsyncer and two vdirs**
- Delete, sync, restore, sync: the task is back on the second device. Also when the deletion had not synced.
- One list of several emptied on the server and applied, then restored; the same for the only list of an
  account. All of several lists emptied: held, the restore refuses, and local files are untouched. The
  server empties a list between a restore and its sync.
- A restore racing an edit on the other device gives a conflict with both versions.
- Several hundred tasks restored, with a sync timeout in the middle.
- All lists emptied at once, then a new list created and one of the old ones copied into it: through several
  syncs and a restart the others stay held with every byte, also of an edit newer than the backup.
- **Faulty release drill:** a start under a new version number, then a stand-in for the fault that cuts,
  rewrites, completes and removes many tasks, some repeating or in families, and a sync that uploads it all
  to the second vdir. Follow 8.6 and compare both vdirs with the expected files, blocked ones included.
- A store written with a newer manifest that has unknown fields can be read and restored from.

**Offline and recovery proof**
- `verify` and `extract` with no config, state or daemon, and with a broken config. A source file changed or
  removed during `extract`, a destination that appears before the rename, and a full disk: `--out` is not
  created or changed. Destinations inside a list, a vdir root, a state directory and a store are refused.
- Stage 1: keep only a read-only copy of a backup; delete the synthetic config, state and vdir; `extract`
  gives back every file, byte for byte.
- Stage 4: from the same starting point, rebuild the tasks on an empty account.

Not covered: whether the user's real server accepts a task again under a UID it has seen deleted.
That needs one task in a test list and, under the repository's rules, the user's fresh approval.

## 14. Main choices

1. **Restore never deletes**, so there is no exact "back to Tuesday". Extra copies made by a fault stay.
2. **Commands only.** The TUI got its panel later, see the [design](2026-12-27-tui-backups-design.md).
3. **On by default on every machine**, checked hourly and before the first sync, unencrypted, readable
   only by the user's account.
4. **48 hours, 30 days, 12 months.** A deleted task stays in backups for up to about a year,
   and longer in a protected or manual one.
5. **Four stages**, with stage 4 last.
6. **`--to` leaves surviving tasks alone** and copies read-only tasks with new ids (both decided by the
   user).
7. **Lists are created by hand** before a rebuild, and each is restored by its own command.
