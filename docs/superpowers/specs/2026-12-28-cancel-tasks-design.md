# Cancelling tasks

Date: 2026-12-28. Status: approved by the user on 2026-12-28. Issue #266.

Why, in the user's words: "I want to cancel a task: close it as 'not needed', which is different from done.
On a checklist it means 'not this time'." Points marked *(my call)* are proposals that the user has not
discussed. Unmarked rules were shown to the user before this spec.

This replaces what the [own data model design](2026-12-09-own-data-model-design.md) says about
`STATUS:CANCELLED` in sections 5, 7 and 10: such a task is no longer read-only.

## 1. Goals, non-goals, anti-goals

**Goals:** close a task as not needed with one key; keep a record that differs from done; skip one
occurrence of a repeating task; finish a checklist whose remaining steps were not needed; undo any of
these with one `u`.

**Non-goals:** cancelling on the phone, a reason for cancelling, ending a series with one key, cancelling
several selected tasks at once.

**Anti-goals:** a cancelled task that vanishes from the views; one that reads as done; a skipped step that is
still skipped in the next round; a family that a write leaves half cancelled on this computer, also after a
crash.

## 2. Approaches

| | Approach | Trade-off | Outcome |
|---|---|---|---|
| A | **New operations in the daemon**; cancelled is a normal state that Twydo writes | One write and one undo step for a family; the most rules to extend | **Chosen by the user** |
| B | The TUI sends one cancel per subtask, then completes the parent | Less to build, but several undo steps, and a sync can land halfway | Not chosen |
| C | A completed task with an extra Twydo mark | Views work as they are, but other programs show it as done | Not chosen |

OmniFocus, Things and Org mode were compared. OmniFocus asks whether to skip or drop a repeating task; here
`X` always skips. Things asks what to do with the open to-dos of a project; `x` on a parent does the same here.

## 3. Keys

| Key | On | Result |
|---|---|---|
| `X` | an open task without open subtasks | cancelled at once |
| `X` | a parent with open subtasks | asks; `X` again cancels the parent and its open subtasks |
| `X` | an open repeating task | this occurrence is skipped (section 5); with open subtasks it asks first, as above |
| `X`, `x`, `Space` | a cancelled task | reopened |
| `X` | a done task | nothing is written; a message says to reopen it first |
| `x`, `Space` | a parent with open subtasks | asks, with two answers (below) |

```
complete "Trip to Oslo"? 3 open subtasks: x complete them · X cancel them
cancel "Trip to Oslo" and its 3 open subtasks? press X again
```

- With the first question, `x` or `Space` completes the open subtasks and `X` cancels them. The parent is done
  either way. Any other key answers no, as today.
- When the line is too narrow, the title is shortened, never the two answers *(my call)*.
- `X` works where `x` does: with the Tasks or Details pane focused, in every view, on a task that was seen
  selected. The cursor behaves as after `x`.
- On a subtask `X` cancels only that subtask. Cancelling every subtask does not close the parent.
- Messages *(my call)*: `cancelled`, `cancelled: "Trip to Oslo" and 3 items`, and `skipped` for a repeating
  task that moved on.

## 4. Families

"Open", "completed" and "cancelled" are the subtasks as they were before the operation. Completed or cancelled
copies left by a repeating subtask are never changed, except that they are deleted and moved with their parent.

| Operation on the parent | Open | Completed | Cancelled |
|---|---|---|---|
| Complete, subtasks completed | completed | unchanged | unchanged |
| Complete, subtasks cancelled | cancelled | unchanged | unchanged |
| Cancel | cancelled | unchanged | unchanged |
| Reopen a done parent | — | reopened | unchanged |
| Reopen a cancelled parent | — | unchanged | reopened |
| Delete, move, clone | as today | as today | as today |

- Reopening a cancelled parent also reopens a subtask that was cancelled on its own earlier: the files do not
  tell the two apart. `u` restores exactly what was there.
- Reopening a done parent whose rest was cancelled leaves that rest cancelled. `u` right after the completion
  opens it again.
- As today, the whole operation is refused before writing when a member it would change is read-only.
- **The affected subtasks are worked out again at the write**, also when a waiting operation is applied after a
  sync. If they are not the same tasks in the same states as planned, nothing is written and the message is
  `changed on another device`. Without this a completed subtask that the sync reopened would stay open under a
  closed parent. Completing and reopening have this fault today and get the same check. It also refuses a
  completion that an older version left waiting, when that version would have passed over a cancelled subtask.
- An open repeating subtask is closed with its parent when the parent does not move on, as completing does today.
- Cancelled subtasks keep their place among their siblings: new subtasks go after them and reordering numbers
  them too. Today they are left out of the numbering.
- **Sync works per file.** When two computers change one family and a conflict is resolved differently for one
  subtask, the family can end up mixed, as with every family operation today.
- The subtask count, such as `[2/3]`, still leaves cancelled subtasks out: five steps with two cancelled
  count as three.

## 5. Repeating tasks

Cancelling follows completing; only the state of what stays behind differs.

- `X` leaves a **cancelled copy** and moves the live task to its next date, with its alerts. The copy has the
  same links and keeps the same values as a completed copy.
- A skipped occurrence uses up one of a limited `COUNT`. An `after done` repeat counts from the day of the skip
  *(my call)*.
- On the last occurrence, the task is cancelled in place and keeps its rule, as completion does.
- To end a series, remove the repeat on the edit card, then press `X`.
- Reopening a cancelled copy makes it an ordinary open task and does not move the series back.

**A repeating checklist.** When the parent is completed or cancelled and moves on, its copy gets a copy of every
live subtask, and every live subtask is open in the next round:

| Live subtask | Copy, parent done, rest completed | Copy, parent done, rest cancelled | Copy, parent cancelled | Next round |
|---|---|---|---|---|
| open | completed | cancelled | cancelled | open, moved |
| completed | completed | completed | completed | open, moved |
| cancelled | cancelled | cancelled | cancelled | **open, moved** |

- The cancelled row is new: today a cancelled subtask is neither copied nor reopened. Subtasks cancelled by
  another program follow it too.
- A copy keeps the subtask's own completion or cancellation time if it had one.
- A closed subtask that still has a rule, completed or cancelled, is a series that ended. This goes before the
  table: it is copied in its own state and stays closed, as completed ones do today.

## 6. Where cancelled tasks show

- **Done** lists them with the completed ones, under the day they were cancelled, and its count includes them.
- **All and each list** show those cancelled in the last 30 days in their Done group.
- **Search** sorts its Done group by the day a task was completed or cancelled, newest first, those without a
  time last *(my call)*. Today all cancelled ones come after the completed ones, by title. `is:done` still
  matches only completed tasks and `is:cancelled` only cancelled ones; an expanded parent shows its other
  subtasks whatever their state, as today.
- **Looks:** `✗` instead of `✓`, with the title struck through as for a done task *(my call)*.
- **Details** has a `Cancelled` line in place of `Done`, and counts both kinds:
  `+ 2 completed, 1 cancelled`.
- **Today and Next 7 Days** never show them, and they send no reminders. While a cancel waits for a sync,
  the reminders of the tasks it closes are held, as for a waiting completion: also those of another version in
  an open conflict, while the next occurrence of a skipped task still sends its own.
- **Dashboard** (`views.get`, used by displays): cancelled tasks are left out of its `completed` group, because
  a display that does not know the new mark would show them as done *(my call)*.

```
DONE
  ✓ Book the hotel        #travel
  ✗ Rent a car            #travel
```

## 7. What works on a cancelled task

Everything that works on a done task: editing, due keys, moving, deleting, cloning, and adding a subtask. A task
that has another defect stays read-only for that reason. A list with a cancelled task can be deleted.

Cloning needs two changes. A clone does not get `X-TWYDO-CANCELLED`. And today every cancelled subtask counts as
a step, but a skipped occurrence is history: a cancelled subtask with both `X-TWYDO-COPY-OF` and
`X-TWYDO-CANCELLED` is treated like a completed copy, so it is left out when the subtask it came from is cloned
itself, and otherwise the latest copy of either kind is used. One with the link alone was cancelled by another
program and stays a step, as today, also when its parent repeats or is reopened. The first write to it records
the time (section 8) and removes the link, so that it does not become history.

## 8. In the file

- Cancelling writes `STATUS:CANCELLED` and `X-TWYDO-CANCELLED:<UTC time>`, and removes `COMPLETED`.
  `PERCENT-COMPLETE` stays as it is *(my call)*. RFC 5545 defines `COMPLETED` as the time a task was
  actually completed, so it is not used for this.
- Completing or reopening removes `X-TWYDO-CANCELLED`. Without `STATUS:CANCELLED` the property means nothing.
- For a task cancelled by another program, the cancelled time is `COMPLETED` if present, else `LAST-MODIFIED`.
  With neither, it shows only in Done, without a day, and in Search. An `X-TWYDO-CANCELLED` that cannot be read
  counts as missing.
- The first time Twydo writes to such a task and leaves it cancelled, it stores that time in
  `X-TWYDO-CANCELLED`, before the new change stamp. Otherwise each edit or move would make it look cancelled
  today. With no known time, it gets the time of that write. `COMPLETED` is removed then too.
- Two `X-TWYDO-CANCELLED` lines make a task read-only, as for other single Twydo properties.

**Other devices.** An older Twydo keeps the new property and shows a cancelled task as read-only. If a
repeating checklist is completed there, its cancelled steps are not copied and stay cancelled in the next
round. Upgrade every computer before relying on skipped steps; nothing is lost otherwise.

**A phone page left open through the upgrade** shows a cancelled task as done, and tapping it reopens it. Reloading
the page fixes that. A waiting cancel is not applied by an older daemon started afterwards.

**After the upgrade,** tasks that another program cancelled earlier can be edited and appear in Done.

## 9. Commands

| Command | Result |
|---|---|
| `tdo op cancel <uid> [--all] [--wait]` | cancels; on a parent with open subtasks it needs `--all`, as `complete` does |
| `tdo op complete <uid> --cancel-rest [--wait]` | completes the task and cancels its open subtasks; not together with `--all` |
| `tdo op reopen <uid>` | also reopens a cancelled task |

Output and exit codes are those of the other `op` commands. `tdo query` adds `cancelled`, the time, beside
`completed`. `tdo op check` no longer reports a task as read-only for being cancelled.

## 10. How it is built

- **Two new operations:** cancel a task, and complete a task while cancelling its open subtasks. Reopening uses
  the existing one. Each is one journal entry, so one undo step, recovered whole after a crash. The guards
  on files and family membership are those of completing and reopening.
- **Protocol:** both are additions to generation 8, listed with `Clone` as later operations, so answers to
  released clients never contain them. New answer fields are optional. An older daemon refuses the operations
  with its plain error.
- **Phone:** the gateway keeps refusing both new operations. Rows, subtasks and the task screen get an optional
  `cancelled` mark beside `completed`, which stays true for both, and show `✗`. On the
  task screen, tapping the circle of the task or a subtask reopens it, through the operation the phone already
  has; in a view the circle of a finished row stays inactive, as today. Completing a parent on the phone does not change.
- **Backups:** the comparison shows the cancelled time by name. A change between completed and cancelled counts
  as a task that moved on since the backup, besides what counts today. Restore treats a cancelled
  task like a done one, also from backups made before this change: what may be replaced is judged by the version
  that restores.
- **Import** from the old format does not change.

## 11. Tests

- Contents: cancel, complete and reopen from each state; `COMPLETED` and `X-TWYDO-CANCELLED` never both kept;
  unknown lines untouched; a task cancelled elsewhere, with each fallback time and with none.
- Every cell of the tables in sections 4 and 5, with a repeating subtask, its copies, and an ended one.
- Repeats: a limited count, the last occurrence, `after done`, a moved single occurrence, custom fields.
- Refusals with nothing written: a read-only member, `X` on a done task, a subtask that joined before the write.
- A sync that changes the state of an existing subtask while a cancel, a completion or a reopening waits: refused,
  nothing written. The same for a completion queued by the old rules.
- Undo and redo of each operation; recovery with some and with all files written; both queued during a sync, with
  reminders held.
- Views: Done, a list, All, Search, Today, the dashboard; the 30-day limit; counts.
- Order: append and reorder beside a cancelled subtask, then the next round. A foreign cancelled time after an edit
  and a move.
- Cloning a round with cancelled copies, and a repeating subtask with both kinds of copies beside it.
- TUI: both questions and each answer, another key in between, a changed selection, a narrow line, the
  sidebar and `:conflicts` ignoring `X`.
- CLI: `--all`, `--cancel-rest`, both together, `--wait`. Gateway: both operations refused, reopen allowed.
- The released protocol check, and backup comparison and restore.
- By hand with `mise run try`, on a made-up repeating checklist. A real server or phone check needs the user's
  approval and is not planned.

Docs to update: [tasks.md](../../tasks.md), [tui.md](../../tui.md), [data-model.md](../../data-model.md),
[protocol.md](../../protocol.md), [gateway.md](../../gateway.md), [backup.md](../../backup.md),
[architecture.md](../../architecture.md), and a note in the own data model design that points here.

## 12. Left to the builder

Names of the operations and functions, where the code is split, the exact wording of messages, and the colour of
`✗`.
