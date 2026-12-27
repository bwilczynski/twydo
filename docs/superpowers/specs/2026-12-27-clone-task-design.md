# Cloning a task

Date: 2026-12-27. Status: approved by the user on 2026-12-27. Issue #265.

Why, in the user's words: "I will just find my previous checklist (completed) using tags and then want
to copy it, then update to match new conditions", "it's more like reopen as new", "I want to have all
children reopened in this copy". The example is a travel checklist. Points marked *(my call)* are
proposals that the user has not decided on.

## 1. Goals, non-goals, anti-goals

**Goals:** make a new, open task from an existing one, with all its subtasks open; leave the original as
it was; land on the clone, ready to edit; take it back with one `u`.

**Non-goals:** clone on the phone, templates, choosing the list or title before the clone is made,
cloning several tasks at once, cancelling tasks in Twydo, moving the old dates to the new trip.

**Anti-goals:** a clone that is overdue or sends a reminder the moment it is made; any change to the
original's file; a clone that lacks a subtask without saying so.

Reopening (`x` on the completed parent) stays as it is. It uses the same tasks again, so the record of the
last trip is lost.

## 2. Approaches

| | Approach | Trade-off | Outcome |
|---|---|---|---|
| A | **`c` clones at once** | One key, then the usual editing keys; a slip needs `u` | **Chosen by the user** |
| B | `c` opens a filled-in edit card, saving clones | The title can change first, but the card shows no subtasks; more to build | Not chosen |
| C | `y`, then `p` elsewhere | Good for another list; more steps for this use | Not chosen |

The user chose the name "clone" and the lowercase key. "Copy" keeps its present meaning in Twydo: the
completed copy that a repeating task leaves behind.

## 3. What a clone holds

This applies to the task and to each cloned subtask. The keep and clear lists were shown to the user
before this spec.

| Kept | Cleared |
|---|---|
| list, title, notes, tags | completion: the clone is open |
| subtasks and their order | due and start |
| "every time" custom fields, with values | repeat, with everything kept for it (series due, start day, repeat from) |
| "this time" custom fields, name only | alerts, all of them: a relative one needs a date, an absolute one is for the old date |
| properties Twydo does not know | the link to a repeating task (`X-TWYDO-COPY-OF`) and the occurrence stamp |

- The clone gets a new UID, new creation and change stamps, and `SEQUENCE:0`.
- A custom field whose kind is unclear is kept as it is, as when a repeating task is completed.
- `RELATED-TO` links between the cloned tasks point to the clones. Other links that are not parent links
  are kept.
- Subtasks are numbered 1, 2, 3… in sibling order: the order number, then creation time, then UID, over all
  cloned subtasks whatever their state. This is the order of the checklist while it was open; Details shows
  finished subtasks by completion time instead. Without new numbers the order would fall back to the
  creation time, which is the same for all clones, and then to the random UID.

## 4. Which subtasks

- **All subtasks, open, completed and cancelled**, become open subtasks of the clone. The user decided this
  for cancelled ones: on a checklist, cancelled means "not this time". Twydo cannot cancel a task yet, so
  today they come from another program.
- **Completed copies.** A subtask that is a completed copy (`X-TWYDO-COPY-OF`) is either the history of a
  repeating subtask, or a step of a finished round of a repeating checklist. One rule covers both:
  - when the task it is a copy of is a subtask of the same parent, it is history and is left out: that
    task is cloned itself;
  - otherwise it is cloned. When several are copies of one task, only the latest completed is, on a tie the
    one with the lower UID.
- So these work: a finished round, whose subtasks are all copies; a finished round that was reopened, where
  the parent is an ordinary task again but its subtasks still are copies; and a repeating subtask with many
  completed copies beside it.
- When a repeating subtask was deleted or moved away and its completed copies stayed, the clone has one
  subtask for it *(my call)*. The files do not tell this from a reopened round, and an extra
  step is easier to notice than a missing one.
- A clone does not repeat and has no link to a series.

## 5. A single subtask

`c` on a subtask clones only it, under the same parent, after its open and completed subtasks *(my call)*. The other
subtasks are not renumbered. It is refused where `a` cannot add a subtask, so under a completed copy.

A completed parent that is not a copy accepts new subtasks today. The clone is then an open subtask of a
completed parent, as with `a`. To use a finished checklist again, press `c` on the parent.

## 6. When it is refused

Nothing is written, and the reason is shown, when:

- the task is read-only. Being cancelled is no reason here, although Twydo treats a cancelled task as
  read-only otherwise: the clone only reads it. Any other reason still counts, also on a cancelled task;
- a subtask that would be cloned is read-only in that sense: a partial clone would look complete;
- the subtasks shown under the task are not exactly those whose files name it as their parent, for example
  with a third level, which is shown under the top task;
- any task file of the account, in any list, cannot be read, since it might belong to the family. Adding a
  task is refused then too. Such a file that appears later also refuses the undo;
- the original, or the set of its subtasks, changed between the key press and the write, for example in the
  sync the clone waited for. The message is the one other writes give, `changed on another device`. The
  clone is never made from an old version without a word.

## 7. In the TUI

- `c` works with the Tasks or Details pane focused, on open, completed and cancelled tasks, in every view.
  It never asks. In the sidebar it does nothing. In `:conflicts` it keeps its present meaning, keep the
  current version, and never clones. As with other keys, it acts only on a task that was seen selected.
- The message is `cloned · u to undo`, or `cloned: "Trip to Oslo" and 12 items · u to undo`.
- **The cursor goes to the clone.** If the view does not show it (Done, Today, or a search for completed
  tasks), the clone's list opens with the cursor on it, also when that list is hidden or archived. For a
  cloned subtask its parent is expanded. The search keeps its query, so `f` goes back to it.
- The clone starts collapsed or expanded by the usual rules.
- `u` removes the clone and all its subtasks, `Ctrl-r` brings them back. The view does not switch back
  *(my call)*.
- During a sync the clone is queued like any other write and shown as pending. The cursor goes to it, or its
  list opens, when its row arrives, unless the user pressed any key meanwhile. When the clone is refused, nothing moves.
- `?` and the key table list `c`.

```
Search: #travel                    after c
DONE                               NO DATE
  ✓ Trip to Oslo  #travel            ▸ ○ Trip to Oslo  #travel     ← cursor
                                   DONE
                                     ✓ Trip to Oslo  #travel
```

## 8. The command

`tdo op clone <uid> [--wait]`, with the output and exit codes of the other `op` commands: it prints the id
of the operation, as `tdo op add` does, not the UID of the clone.
`tdo op check` does not change.

## 9. How it is built

- **One new operation**, `Clone { uid }`, in the core. The daemon reads the files and makes the whole family
  in one journal entry: one write, one undo step, recovered whole after a crash. A client that sent a
  `create` per task would need many undo steps and could stop halfway.
- The clone is made from the source file's bytes with the cleared properties removed, not built from
  the fields Twydo knows. That is what keeps unknown properties.
- **The original is checked at the write, and not after it.** Its bytes and its exact set of subtasks must be as
  planned when the clone is written, drained from the queue or shown as pending. These checks are not kept
  in the journal entry, because undo and redo check what is kept there, and `u` would be refused after another
  device touched the original.
- **What undo keeps checking:** the clone's own files, and that no other subtask joined it. The family guard
  lists all files of the clone, as the one for a completed copy does; listing only the parent would refuse
  every undo. A single cloned subtask also keeps what adding a subtask keeps, the parent and its live
  subtasks, except the subtask it was cloned from.
- **The reply names the UID of the clone**, the new parent or the new single subtask, as `created`, whether the clone was written or queued, and also
  when a lost reply is asked for again. The TUI follows this UID; finding it by title and list, as for a
  new row, could pick another clone of the same checklist.
- **Protocol:** an addition to generation 8. The phone's edit form is answered with an operation to send;
  the schema of that answer does not gain `Clone`, so released clients can read all they receive. A newer released `tdo` restarts an older daemon by itself. Two
  development builds with the same version do not, and the older one then refuses the operation with its
  plain error. Task files hold nothing new, so other devices need no upgrade.
- **Phone:** the gateway's list of allowed operations does not change, so `clone` is refused there.

## 10. Tests

- Core, contents: each row of section 3, for the parent and for a subtask; an unknown property; the original's
  bytes unchanged; the order with mixed states, reversed completion times, equal and missing numbers.
- Core, family: complete a repeating checklist and clone the finished round; the same after reopening it; a
  repeating subtask with several completed copies; the same after that subtask was deleted; cancelled
  subtasks; a single subtask.
- Core, refusals, each with nothing written: a read-only subtask; a third level, also when cancelled; a
  cancelled task with a second defect; an unreadable file in the same list and in another one.
- A subtask added to, or changed in, the original before the write or the drain refuses the clone. The same
  after the write leaves undo and redo working for a family. For a single subtask only a change of the subtask
  itself does; a changed or new sibling refuses the undo, as after adding a subtask.
- Undo right after cloning a family; undo refused, with no file removed, after a subtask joined the clone;
  recovery with some and with all files written.
- Daemon: the UID in the reply when applied, queued and asked for again; two clones of one checklist from two
  clients; the gateway refuses it; the released protocol check.
- TUI: `c` from a tag search, from a search for completed tasks, from Done and in a hidden list; a row that
  arrives late, with and without another key in between; a selection that changed since it was drawn;
  `:conflicts` keeps its `c`; the sidebar and other overlays ignore it; the messages.
- CLI: the output and `--wait`.
- By hand with `mise run try`, on a made-up travel checklist. No real server or phone check is planned:
  the files are ordinary new tasks.

Docs to update: [tasks.md](../../tasks.md), [tui.md](../../tui.md), [data-model.md](../../data-model.md),
[protocol.md](../../protocol.md), [gateway.md](../../gateway.md) and the operation kinds in
[architecture.md](../../architecture.md).
