# Backups in the TUI

Date: 2026-12-27. Status: approved by the user on 2026-12-27. Issue [#260](https://github.com/bwilczynski/twydo/issues/260).

Twydo makes automatic backups since 0.10.2, but only the command line can show them. `:list-backups` sounds
as if it did, and shows something else: the raw copies made before a list is deleted from the server. This
design renames that command and adds a `:backups` panel to see what changed since a backup and put
tasks back. It builds on the [task backups design](2026-12-27-task-backups-design.md), whose restore rules
stay as they are.

## 1. Goals, non-goals, anti-goals

**Goals**

- Command names that say what they show.
- From the TUI: see the backups, see what changed since one, restore from it, and take that back.
- The same preview and safety as `tdo backup restore`: nothing is written before the user has seen what will be.

**Non-goals**

- Putting back old versions of a whole list or of everything; see section 4.
- Restoring to another list or from another folder (#259), or restoring deleted lists (#75).
- Searching all backups, `now`, `verify`, `dismiss`, `settle` and `extract`; comparing two backups; the phone.
- Marking several tasks for one restore. A heading or repeated single restores cover it.

**Anti-goals**

- A TUI that freezes while a backup disk is slow or a sync runs.
- An undo key that takes back something other than what the screen says.
- A single key that replaces many newer versions.

## 2. Approaches

| | Approach | Trade-off | Outcome |
|---|---|---|---|
| A | **One panel with three steps: backups, changes, preview** | A new panel, but each step maps to one daemon method and to what the command line shows | **Chosen** |
| B | Show the text of `tdo backup list` and `diff`, and restore on the command line | Little code. The user still copies ids and UIDs by hand, so the issue is not solved | Not chosen |
| C | Open a backup as if it were the task list, read-only | Best for looking around. Hides what differs, which is the question after an accident | Not chosen |

## 3. Rename

| Old | New |
|---|---|
| `:list-backups` | `:deleted-lists` |
| `:export-list-backup <id> <directory>` | `:export-deleted-list <id> <directory>` |

- The old names are removed, by the user's decision: they answer `unknown command`, like any other word.
- The panel's title becomes `Deleted lists`. Its first line says that these are copies made before a list was
  deleted from the server, and that `:backups` has the automatic backups of tasks. The other texts that
  mention "collection backups" follow, among them the question before a list is deleted.
- `:recover` and `:forget-list` stay: they are about lists kept on this machine.
- Protocol names (`lists.backups`, `lists.export`) do not change.

## 4. Which old versions the TUI restores

*(approved by the user)* **One task the user points at comes back as it was in the backup. A list
or everything brings back only what is missing.**

| Cursor on | Key | Selection sent to the daemon |
|---|---|---|
| a `missing` or `maybe moved` task | `r` | `tasks: [uid]` |
| a `changed` task | `r` | `tasks: [uid]`, `changed` |
| an `unreadable` task, or a `changed` one that became read-only | `r` | `tasks: [uid]`, `replace_damaged` |
| a list's heading | `r` | `list: <collection id>` |
| anywhere, also on a backup in the first step | `R` | `all` |

- **The selection allows no more than the row says.** If a missing task came back meanwhile, a restore that was asked
  for as "missing" does not replace it: the preview says that it changed since.
- **What is replaced is shown by the preview itself.** The task may have changed again since the changes were read.
  So each replaced task in the answer of `backup.preview` gets a new optional field with its differences, made from
  the same files that the digest covers. The panel shows them in full, notes as removed and added lines.
  What `y` replaces is therefore what stands there, or the restore is refused.
- This covers a note overwritten by accident, a task that was completed or repeated, and a file that became
  unreadable or read-only.
- `--changed`, `--rewind` and `--replace-damaged` for many tasks stay on the command line. They are meant for
  repair after a faulty release, which has steps the TUI cannot do
  ([backup.md](../../backup.md#after-a-faulty-release)) and may be run with an older version. The preview
  names the command when it leaves changed or damaged tasks alone.
- The daemon's rules hold: a missing subtask brings its missing parent, only the task pointed at gets an old
  version, and blocked tasks stay blocked, with the reason.

## 5. The panel

`:backups` takes no argument and opens at the newest backup. `Esc` goes back one step, `j`/`k` move or scroll,
`:` opens the command line; `:backups` is offered by completion before the renamed commands.

**Backups**, from `backup.list`, newest first:

```
╭ Backups ───────────────────────────────────────────────────────────────────╮
│ today 07:00       auto             6 lists  90 tasks  sudden loss           │
│ today 06:00       auto             6 lists 214 tasks                        │
│ yesterday 18:20   before-restore   6 lists 213 tasks  incomplete            │
│ 20261224T081500Z-91be07aa                             damaged               │
│                                                                             │
│ sudden loss: 214 tasks an hour ago, 90 now                                  │
│ j/k move · Enter what changed since · Esc close                             │
╰─────────────────────────────────────────────────────────────────────────────╯
```

- The marks are `sudden loss` (made after one), `incomplete` and `damaged`. The line above the keys gives the
  selected backup's full mark, as `tdo backup list` words it.
- What `:errors` says about backups (none can be made, a loss not dismissed) stands above the rows.
- With no backup yet the panel says so. `Enter` on a damaged one shows the daemon's error. When only some task
  files are damaged, the changes cannot be read either, but `R` still works: the preview names the damaged files
  and restores the others. The error says so.

**Changes**, from `backup.diff` against the current tasks:

```
╭ Changes since today 06:00 ─────────────────────────────────────────────────╮
│ Home: 17 missing, 1 changed                                                 │
│   missing      Replace water filter                                         │
│   changed      Book chimney sweep                                           │
│                  due    2026-12-28 -> 2027-01-04                            │
│                  notes  changed (+2 -1 lines)                               │
│                                                                             │
│ j/k move · r restore this · R restore all missing · Esc back                │
╰─────────────────────────────────────────────────────────────────────────────╯
```

- Words and field lines are those of `tdo backup diff`, from the same code. Counts of zero are left out. Rows are
  grouped by collection id, not by name as on the command line; lists with the same name show their id. `r` on
  the heading of a list that is not in the backup says so.
  What the backup does not vouch for is listed first.
- The changes are read again when the tasks change; the cursor stays on its task. Until the answer comes the old
  rows stay, with `reading…`.
- The cursor stops at headings and tasks. `r` on an `added` task says that it is not in the backup.
- No differences: `nothing changed since`.

**Preview**, from `backup.preview`: first a summary, such as `Restore 17 tasks: 15 in Home, 2 in Bills` or `Replace 1
task in Home with its version of today 06:00`, and the warnings about sync, reminders, repeats and second
copies. Then what `tdo backup restore --verbose` shows: every task with its list, every reason, and hints that name
keys or the full command where the command line names options. The question has its own place below:

```
│ Restore 17 tasks? y restore · n/Esc back · j/k scroll                       │
```

- Only `y` restores; `Enter` does nothing. When there is nothing to restore there is no question.
- **The question appears once the end of the preview was on the screen.** A short preview shows it at once; a long
  one says `G to the end` first. On a terminal too small for the question and a line of the preview it never
  appears, and `y` does nothing.
- `y` belongs to the preview it was drawn for. A held key does not count: many terminals send it as presses, so no `y`
  may have come in the second before. Nor does a `y` within half a second after the
  question appeared: it was typed before the user could read it.

**After `y`** the panel returns to the changes and shows `restoring…`. When the job ends it shows
`restored 17 tasks · u takes it back`, or the reason nothing was restored, such as
`your tasks changed since the preview; look again`. When only reading the changes again fails, the result stays.
The panel can be closed meanwhile. The result then goes to the status line, with `tdo op undo <operation>`
instead of `u`, because the user may have edited something since. A panel opened again shows the restore that is
still running; a second one cannot start before it ended.

## 6. Undo

**Today `u` would undo the wrong thing.** The daemon does not put a restore on the undo list of the session
that asked for it, so `u` would take back the user's last edit before it.

- `backup.restore` records its operation in the calling session's history at the commit, as `lists.recover` does. It
  does not hold the session during the job, because edits made meanwhile need it. `u` in the task list then undoes
  the restore and `Ctrl-r` repeats it, under the existing rules: undo is refused when a restored task has
  changed since.
- **`u` in the panel names the operation** (`journal.revert`), so it can never take back another edit, whatever
  happened to the session, the connection or the daemon. It works only while `u takes it back` is shown. There
  is no `Ctrl-r` for it; restoring again does the same.
- `journal.revert` removes the operation from the calling session's history, so a later `u` does not meet it.
- During a sync the undo is queued. The panel then says `the undo waits for the sync`, and the line changes only
  when it was applied or refused. Refusals of queued edits show on the status line, which the panel
  leaves free.

## 7. Waiting for the daemon

The other panels ask the daemon on the drawing thread and give up after 5 seconds. That does not fit here: a diff
waits for a running sync, and a backup folder may be on a slow disk.

- Each `backup.list`, `diff` and `preview` runs on a thread of its own, with the command line's 10-minute limit.
  The panel shows `reading…` and stays usable. The daemon already answers requests of one connection in
  parallel, so a new question does not wait for an old one. The same question is not asked twice at once, and at
  most 4 are open; a fifth is refused with a message.
- Each request has a number. An answer that is no longer wanted, because the user went back, closed the panel or
  asked for something else, is dropped.
- A lost connection ends the wait with a message; `Enter` or `r` asks again.
- The restore and the panel's undo do not block the keys and have no 8-second limit, unlike other writes. The link keeps
  the one restore with its parameters and request id, apart from the write in flight, until the job is known,
  and sends it again after a reconnect. The daemon then answers with the same job, so nothing is restored twice.
- If it is never known how the restore ended, the message says that. A restore that is in the journal but not
  finished keeps the daemon's message, which names the operation: it is not a refusal.

## 8. How it fits the code

| Part | Work |
|---|---|
| `twydo-core` | The differences of replaced tasks in the restore preview |
| `twydo-daemon` | History for `backup.restore` and `journal.revert`; schema |
| `tdo::backups` | The wording of marks, changes and previews moves here from `cli/backup.rs` and `cli/restore.rs`; the command line's output does not change |
| `tdo::app`, `tdo::ui` | A new module each for the panel; the renamed commands |
| `tdo::term` | The reading thread, the restore job, their updates |
| Docs | `tui.md`, `backup.md`, `sync.md` where it names the old commands, `protocol.md`; the task backups design points here for its "commands only" choice |

Commits: the rename; undo for a restore; the differences in the preview; the panel.
No protocol generation change is expected; the schema test decides.

## 9. Tests

- The new names work and are completed; the old ones are unknown. `:back` completes to `backups`.
- Rows, marks, an empty store and a damaged backup; long lists on a short and a narrow terminal keep the
  cursor in sight. Titles with control characters are shown harmlessly.
- `r` on a missing, changed, completed, read-only, unreadable, maybe moved and added task, on a heading, and `R`: the
  selection that is sent. `r` on a heading and `R` never replace an existing task.
- Lists with the same name, one named like another's id, and one with only added tasks.
- A missing task that returns, and a changed one that changes again or becomes unreadable, before the preview: no
  replacement that the preview does not show.
- A backup with one damaged task file: `R` restores the rest. A damaged manifest: only the error.
- `y` before the end of a long preview, on a clipped one, held down, or typed right after `r`; also `Enter`, `n`
  and `Esc`: nothing is restored.
- An answer that arrives after `Esc`, or for another backup, changes nothing. While a read hangs, keys work and
  another read is answered.
- An edit between preview and `y`: refused, with the reason in the panel.
- An edit, a restore, then `u`: the restore is undone and the edit stays; `u` again undoes the edit. Redo.
- An edit in the same session while the restore makes its backup, then `u` in the panel: only the restore is undone.
  The same after the daemon restarted. A panel undo that is queued and applied, and one that is refused.
- The connection lost before and after the job is known, and a restore longer than 8 seconds, with an ordinary edit
  meanwhile: one restore, one message.
- The command line's text for `list`, `diff` and `restore` is unchanged.
- By hand: `mise run try` with synthetic tasks. Not covered: a real server, as for the restore itself.

## 10. Main choices

All approved by the user on 2026-12-27.

1. The names `:deleted-lists` and `:export-deleted-list`, without keeping the old ones.
2. One task pointed at comes back as it was; lists and everything only get what is missing (section 4).
3. The panel stays open after a restore, and `u` works in it.
