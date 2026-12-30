# Following a task to its list with `gf`, and back with `Ctrl-o`

Date: 2026-12-30. Status: approved by the user on 2026-12-30.
Issue [#313](https://github.com/bwilczynski/twydo/issues/313).

`T` in Today sends the task away and leaves the cursor on another one, so the next `A` edits the wrong task. This
design lets `gf` go to the task that just left the view, or to the selected one, in its own list, and `Ctrl-o` come
back. It is a TUI change with one new field in the daemon's answer to a write. Points marked *(my call)* are proposals.

## 1. Goals, non-goals, anti-goals

**Goals**

- Go on with a task that a write moved out of sight, without searching for it.
- Come back to the same view, query, `/` filter and place.

**Non-goals**

- Following without being asked; a forward key (`Ctrl-i` is `Tab` in a terminal); the phone and the command line.
- Following a task that was completed, cancelled or deleted. `c` keeps going to the clone by itself.

**Anti-goals**

- `gf` acting on another task than the one the line names, or the one seen selected.
- A guess by title. Without an identity there is no offer.

## 2. Approaches

Which task did the write leave?

| | Approach | Trade-off |
|---|---|---|
| A | **The daemon's answer names it** (chosen) | Right for duplicate titles, moves and queued writes. One optional field, an addition to generation 8 |
| B | Compare the snapshots before and after, by title and list, as adding does today | No protocol change. Wrong when two titles are equal or a sync lands at the same time |

What does the message offer?

| | Approach | Trade-off |
|---|---|---|
| A | **The offer lasts until the next key** (chosen) | One rule to remember. The line stays longer than other messages |
| B | It goes after 5 seconds like other messages | A `gf` pressed a moment too late follows the selected task instead |

## 3. `gf`

`g` then `f`, with Tasks or Details focused, in every view, All and Done included:

1. While the status line offers a task, `gf` goes to that task, also when the view is empty.
2. Otherwise it goes to the selected task. Without one it says `no task to follow`.

Going there opens the task's own list without a `/` filter, opens the task's parent if it is collapsed, selects
exactly that task and focuses Tasks. Hidden and archived lists open too, as with `:list`. The line then says
`Ctrl-o back to Today`. Nothing is written, so `u` still undoes the last write.

- **Files that share a UID** are told apart by their file, as the cursor does.
- **In its own list already.** When the target is the selected row there and no `/` filter is on, it says `already in Inbox`. Otherwise
  `gf` is a jump like any other: it drops the filter, or opens the collapsed parent that `>>` just put the task under, and
  `Ctrl-o` comes back *(my call)*.
- **The target is gone** (deleted, or moved elsewhere), or several files have its UID by now and none can be told to be it: the line says
  `"Renew library books" is no longer there`, or `cannot tell which "Renew library books" to follow`. Nothing else changes.
- **Its list does not show it**, as for an old closed task selected in Done or Search: `Inbox does not show "Renew library books": lists
  show tasks closed in the last 30 days`. The view stays.
- **In the sidebar** `gf` does nothing but say `gf works in Tasks and Details` *(my call)*. Today the `f` would open Search.
- `gg`, and `f` without a `g` before it, work as before. In text fields, prompts, cards, pickers and panels `gf` is not a command.

**Between the two keys.** The `g` is bound to what the frame before it showed: the offered task, or the selected one (UID and file), or
none. The `f` goes there only if that is still what `gf` would follow. If a sync, a message, a resize or the clock changed it
meanwhile, whether or not a new frame was drawn, nothing happens and the line says `the view changed; check the selection and try
again`. Today a reload or the clock can drop the `g`, and the `f` would then open Search and could replace its query. A waiting `g` is now
dropped only by a key, so the `f` of a `gf` never opens Search.

## 4. The offer

After a successful write whose task the open view does not show, as the rows stand after the reload, the line says:

```
Renew library books · Due tomorrow · gf follow · u undo
Rake leaves · Added to Inbox · gf follow · u undo
Trip to Oslo · Moved to Travel with 3 subtasks · gf follow · u undo
```

| Write | Middle part |
|---|---|
| new task (`o`, `O`, `a`, the card) | `Added to Inbox` |
| list changed (`m`, or on the card) | `Moved to Travel`, with the number of subtasks |
| put under a parent, or taken out | `Under Plan trip`, `Now a top-level task` |
| due changed | `Due tomorrow`, `Due 3 Jan 09:00`, `No due date` |
| `x` on a closed task | `Reopened` *(my call: it leaves Done)* |
| any other edit | `Saved` |

- With several changes in one save, the first line of the table that fits is used.
- The date is in the words the list uses, with today, tomorrow and yesterday in lower case as in the issue.
- What the daemon adds stays: `only this one; series stays on 31 Dec`, and its notices about what it changed
  from the request. They follow the middle part.
- `Added "…" to Inbox` becomes the form above. After a subtask whose save opens the next row, the line has no
  `gf follow`, as `g` is text there.
- A write that waits for a sync says `queued` in place of `u undo`: if it is refused, `u` would undo the write before it.
- When the card names something it could not save, or the reload failed, that message stays as it is today, without an offer.
- A task that stays in sight gets no offer and the message of today. If the write gave it a new UID (moved to another list, still
  due today), the cursor goes to it, where today it stays on the row number *(my call)*.
- Completing, cancelling and deleting, `J`/`K`, undo and redo make no offer.
- The view does not change unless `gf` is pressed.

**How long.** The next key ends the offer and its message, whatever it is, except the `g` of `gf`. The key still does what it
always does: `u` undoes, `j` moves, `T` acts on the selected task and may bring its own offer. `Esc` only
dismisses it, and leaves a `/` filter for the next `Esc`. So `gf` acts on the selected task exactly when the line no longer says
`gf follow`. Time alone does not end it.

**Other messages.** Whatever replaces the line ends the offer, and never repeats its text. A refusal of a queued write
waits until the offer has been on the screen for 5 seconds, then takes the line. The refusal of the offered write itself, notes and
a lost connection take it at once.

**At 80 columns** the parts give way in this order: why a write waits (`queued` stays), the subtask count, the
title down to 12 cells, `u undo`, the daemon's additions (cut with `…`), a list's or parent's name. `gf follow` and the
start of the title are never cut.

The warnings before it (unreadable files, backups, sync) keep the room that is left and are cut from their end, as beside a question
today. They are whole again after the next key, and a change in them never hides an offer. The renderer and the key ask one function whether the
offer is on the screen. It is not when the terminal is too narrow or has no row for the line, or when something else has the line, such as
the error of a wrong query on a short pane. `gf` then acts on the selected task.

## 5. Which task: the identity

The answer to `op.submit` gets an optional `task` with the `uid` and the `rev` that the task's file has after the write, like `created` has
for some writes. `created` stays as it is. It is read from the planned journal entry, for applied and queued writes and for
a repeated request:

| Entry | The task |
|---|---|
| create, insert, clone | the first UID |
| move, and a save that changed the list (its first write makes a file) | the second UID: the new one of the pair |
| edit, other saves, reparent, reorder, complete, cancel, reopen | the first UID |
| delete, a queued write withdrawn since | none |

`op.undo` and `op.redo` never send `task`, also when repeated: the redo of a withdrawn create has the entry of an ordinary one, so the
method decides, not the entry.

**The row shows the write** when exactly one task has that UID and its `rev` is the one in the answer. Only then is it decided
whether the view shows the task, so an unrelated reload never makes an offer. The order in which the answer, the pending row and
the written file arrive does not matter: a queued entry is committed as it was planned, with the same UID and `rev`.

- Until the row shows the write, the message is that of today. The offer comes with the row, unless a key was pressed meanwhile. If it never
  comes (another change replaced it, or the reload failed) there is no offer.
- The waiting for a row ends when another message takes the line, so a late row never covers a warning, and when the write is
  known to be refused, also if the refusal came before the answer.
- A new task that the view shows gets the cursor at that moment, as a clone does.
- Once made, the offer holds for that UID in that file; later changes of the task do not end it. When the file is gone, also if another
  file has the same UID, the line changes to `"Renew library books" is no longer there`.
- When the row of a queued write is no longer pending and its `rev` is not the one written, the line changes to
  `"Renew library books" changed meanwhile` without waiting for the refusal. A sync that wrote it and changed it again in one go does this too *(my call)*.
- In both cases `gf` keeps saying the same and goes nowhere until another key is pressed: the user meant the task that was named, not the selected one.
- If a queued write is refused after `gf`, the cursor stays on the task when it still exists, else at the nearest row. `Ctrl-o` still works.
- `App::follow_created` finds a new task this way in place of its title.
- **An older daemon** sends no `task`. For an applied create its `created` does the same. Otherwise nothing is guessed: the cursor stays and the
  message is that of today, ending in `cannot tell which task to follow` for a new or moved task.

## 6. `Ctrl-o`

Each jump remembers where `gf` was pressed. `Ctrl-o` goes back to the latest such place and forgets it, so two jumps
take two. It works in all three panes, also after edits, other views and the sidebar. Without a place it says `nothing to go back to`.

What comes back:

- the view, and Tasks or Details focused as it was; Tasks when the terminal has become too narrow for Details;
- in Search, the query as it was, also when it was changed meanwhile *(my call)*, with its last good text and the saved filter it came
  from, so that `Ctrl-s` offers the right name. It is run again on the current tasks. In Search and saved filters, which parents were open;
- the `/` filter with the task that clearing it returns to;
- the cursor on the same task (UID and file; by UID alone only if one file has it), else on its row number, or the last row if there are fewer. After
  `T` that is the task that took the place of the one that left.

A parent that the jump opened in the shared expansion goes back to its state from before, unless it was toggled since. So Today looks as before.

- A list or filter that is gone meanwhile says `the list is no longer there` (or `filter`). The place is forgotten and
  the view stays.
- A query that has become wrong opens Search on its line with the error, as today.
- The last 20 places are kept, only while the TUI runs *(my call)*.
- While the list a jump opened is still open, the key hints show `^o back`, because an edit replaces the first message *(my call)*.

## 7. The `/` filter and collapsed parents

- "In sight" is asked of `App::visible_rows`: the rows the open view has with its open parents, cut to those that match the `/` filter.
  A subtask that would be nested under a collapsed parent is out of sight, filter or not, so a write that puts a task there makes an offer. One
  that stands as a row of its own, such as a subtask due today in Today, is in sight.
- `gf` opens that parent in the shared expansion, which lists, Today, All, Done and Next 7 Days use. `Ctrl-o` puts back what was remembered for it, also
  that nothing was: a parent that Today opens by itself must not come back collapsed.
- The filter text and the expansion are remembered separately; neither is derived from the other.
- Whether a list would show the task is asked without a filter and with the parent open, before anything changes.

[#312](https://github.com/bwilczynski/twydo/issues/312), if it comes later, lets the filter show matches under collapsed parents
without writing the expansion. It would then change what `visible_rows` counts as in sight, and nothing else here.

## 8. Structure of the change

- `twydo-core`: a function that names the task of a journal entry. The view rules do not change.
- `twydo-daemon`: `WriteResult.task`, for applied, queued and repeated requests; the schema and `docs/protocol.md`.
- `tdo`: a new `app/follow.rs` with the offer, the jump and the places. `c` and `follow_clone` stay as they are, with their own
  way back from a refused clone. The status line fits the offer in place of `Added`.

## 9. Tests

Through the key handler, the renderer and the link to a real daemon, with synthetic names:

- the example of the issue from `T` to `Ctrl-o`; the same with an empty Today, and from Details;
- a new task due outside the view; a move with subtasks; a save that changes list and due; a subtask under a collapsed parent; a repeating task;
- `gf` on the selected task from Today, Next 7 Days, All, Done, Search and a saved filter;
- two tasks with one title, and two files with one UID; a move's new UID, applied, queued and repeated;
- a moved task still in sight keeps the cursor; a queued write whose row comes later, with and without a key between;
- the target deleted before `gf`; an old closed task; a refused queued write; an answer without `task`;
- every key ends the offer; `gg`, `f`, `gf` in text fields and in the sidebar; `u` before and after the jump;
- between `g` and `f`, in one turn and with a frame between: a reload, a note, a resize, the clock, another selection; `f` never opens Search;
- a queued edit refused: before `gf`, after it, and `u` in between; the row before, after and without the answer; an unrelated reload first;
- `>>` under a collapsed parent, then `gf` and `Ctrl-o` in the same list; the card's `not saved` text kept;
- the offered file gone before the `g`; a parent that is open by default in Today and closed in its list;
- a refused edit whose row has a third version; a refusal before the answer; a warning before the row; a file replaced by another with its UID;
- the answer for each kind of entry in section 5, repeated after a restart, and for an undo, a withdrawn write and its redo;
- `Ctrl-o`: query, filter, cursor, focus and expansion back; the row gone; two jumps; a list and a filter gone; nothing to go back to;
  the query of one saved filter after `f` on another, then `Ctrl-s`; Details on a terminal made narrow;
- the line at 80 and 40 columns with a long title, wide characters, a long list name, notices and a sync error, and a sync state that changes under an offer; a wrong query on a short pane;
- Help and the key hints; the schema against the released one.

`docs/tui.md` (keys, Adding tasks) and Help change with it. Afterwards, a try by hand with `mise run try`.
