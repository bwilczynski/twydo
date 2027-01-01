# Bulk edit: moving and tagging several tasks at once

Date: 2026-12-30. Status: approved; the user asked on 2026-12-30 to implement it after a review.
Issue [#316](https://github.com/bwilczynski/twydo/issues/316), whose baseline this replaces.

Reorganizing lists and tags means changing many tasks the same way, but every action works on one task at a time.
This design adds marking tasks in the TUI, then moving or tagging the marked ones in one step.

How settled each point is:

- *(agreed)*: the user's decision in the issue.
- *(from the issue)*: proposed there, not confirmed one by one; taken over here unchanged.
- *(my call)*: new in this document, or changed from the issue.

Section 11 lists the new calls that change what the user sees.

## 1. Goals, non-goals, anti-goals

**Goals**

- Mark several tasks, then `m` moves them to a list or under one parent, and `#` adds and removes tags. *(agreed)*
- One action is one write: complete or not at all, and one step for `u` and `Ctrl-r`. *(agreed)*
- The user always sees how many tasks an action will reach, those out of sight included.

**Non-goals** *(agreed)*: due keys, completing, cancelling, deleting, range selection, replacing all tags, a separate
batch mode, the phone. `tdo op` for several tasks stays out of this version too *(my call)*.

**Anti-goals**

- A key that acts only on the task under the cursor while others are marked.
- An action that leaves tasks out without saying so.

## 2. Approaches

| | Approach | Trade-off |
|---|---|---|
| A | **One operation, one journal entry** (the issue's baseline) | Recovery, the queue, undo and redo work on whole entries already. One task changed by a sync refuses the whole edit |
| B | One operation per task, grouped for undo | A conflict stops only one task, but undo must handle half-applied groups, and a crash can leave the edit partly done |
| C | A background job, like a restore | Too heavy for tagging five tasks |

## 3. Marking

```
 Personal · 3 marked
 ● ○ Renew passport
   ○ Call the plumber
 ● ○ Watch a film
 ● ○ Read a book
 3 marked   m move  # tags  ^a all open  Esc clear
```

| Key | In the Tasks pane *(agreed)* |
|---|---|
| `Space` | mark or unmark the task, then move down |
| `Ctrl-a` | mark all open tasks in the view; with none left to mark, the closed ones |
| `Esc` | clear the marks |
| `v` | nothing; kept free for a range |

- **`Space` never writes.** It no longer completes, reopens or answers the question about open subtasks; `x` does all
  three. While that question is open, `Space` drops it, like any other key, and marks. This changes an existing key, so
  the commit and the release notes say so. *(agreed)*
- **What can be marked.** Any row, also a closed or read-only one; an action reports what it had to skip. A task whose
  UID is empty or shared by another file cannot be told apart: `Space` refuses it with the reason, and `Ctrl-a` leaves
  it out and says how many. *(my call)*
- **`Ctrl-a`** takes the open tasks that have a row now: without a filter not the subtasks of a collapsed parent, and
  under a `/` filter exactly the matches, those of collapsed parents included, as they have rows then. It adds to the
  marks and never removes any. *(my call)*
- **`Ctrl-a` again** adds the completed and cancelled tasks that have a row. What counts is that no open task is left to
  mark, not how soon the key comes, so one press is enough where all open ones are marked or none is there. After a press
  that leaves closed ones, the line says `12 open marked · ^a again adds 48 closed`.
  *(added 2027-01-01, [#326](https://github.com/bwilczynski/twydo/issues/326))*
- **The mark column** is there only while something is marked, left of the status glyph at every depth. *(my call)*
- With Details focused, `Space` and `Ctrl-a` do nothing. *(my call)*

**How long marks last** *(from the issue)*: until `Esc`, opening another view, or the task is gone. They survive an
action, a reload and a changed `/` filter. In Search and saved filters they survive a changed query too *(my call)*. After
tagging the results of `tag:none list:personal`, the same tasks can still be moved, though none of them shows.
Moving the cursor in the sidebar opens views, so it clears the marks; only focusing the sidebar does not.

**Hidden marks** count and are acted on. The title shows both numbers, `Personal · 5 marked · 2 hidden`, and so does the
title of the picker or card. *(from the issue)* With a filter on: `Personal · /film · 5 marked · 2 hidden`. The numbers
stay whole, and the name and the filter are cut first. *(my call)*

**Other keys** *(from the issue)*

- While anything is marked, every key that writes or opens a card or a new row is refused with
  `not for marked tasks · Esc clear`. In both task panes these are `x X c dd t T ] [ } { J K >> << i r A D S e F o O a`,
  and `Enter` where it would open the card. `Enter` still expands and collapses a parent.
- Moving around, `/`, `f`, `gf`, `:`, `u` and `Ctrl-r` keep working. The sidebar's keys act on lists and filters as before.
- `m` and `#` act on the marks from Tasks and Details, also when no row is left to select. Without marks they work on the selected task exactly as today.
- **`Esc`** first takes an offer off the line, drops a waiting key or closes what is open, as today. Then it clears the
  marks, and only the next one clears the filter. ` · Esc clear` stands behind the filter only when `Esc` would clear that.

**Following a task whose UID changes** *(my call)*. A move gives a task a new UID. The app keeps a table of the old and new
UIDs of the bulk moves of this session, filled from the answers, also from one that arrives after the app stopped waiting
for it. A mark whose UID has no task stands for the task that the table links to it, forwards or backwards. So it follows
a move, its undo and redo, and a queued move that is refused later, in whichever order answers and reloads arrive.

- If the table links it to more than one existing task, or its UID is shared by now, the mark stands for none.
- A mark that stands for no task is neither counted nor acted on, but is kept, because the answer may still come. Those
  marks are dropped when the user clears the marks or opens another view, and when they start again with none in sight.
- The cursor uses the same table: when the task under it moved with its parent and is still in the view under its new UID,
  the cursor goes there, unless the user has moved it meanwhile.
- When a late answer changes which tasks are marked, an open move picker closes and asks for `m` again.

## 4. Moving: `m`

The picker of today, titled `Move 3 tasks`, with parents (`↳`) above the lists. *(agreed)*

### To a list *(from the issue)*

| A marked task that is | does this |
|---|---|
| top-level, in another list | moves with all its subtasks |
| a subtask of a marked parent | goes, or stays, with its parent; never separately |
| a subtask whose parent is not marked | moves alone and becomes top-level, also when its own list is chosen |
| top-level in the chosen list | stays as it is |

A subtask taken out within its list keeps its UID, as today; every task that changes lists gets a new one. References
between the moved tasks follow with **one mapping over the whole set**, for tasks that move alone too. Otherwise a completed
copy moved together with its repeating task would point at the old UID. *(my call)*

The picker offers every list in the sidebar, except the one where all marked tasks would stay as they are.

### Under a parent

- **Offered only when every marked task qualifies** *(agreed)*: each passes today's `can_take_parent` (open, writable, not
  a completed copy, without subtasks) and all are in one list. *(from the issue)*
- The parents offered are the eligible ones of that list, without the marked tasks, and without a parent that all of them
  already have.
- The daemon makes the same checks, over all tasks sent, before it leaves out those already there. Ordinary
  reparenting is less strict: it accepts a completed task or parent.
- Otherwise the picker says why above the lists: `no parents: "Trip to Oslo" has subtasks`,
  `no parents: tasks are in 2 lists`.
- The tasks go after the existing subtasks, numbered consecutively in the order the view shows them; hidden ones follow
  in the order they were marked *(my call)*. Tasks already under that parent keep their place. All keep their UIDs.

A new snapshot between opening the picker and `Enter` closes it with today's `the tasks changed while choosing; press m
again`. The marks stay.

## 5. Tags: `#`

```
╭ Tags · 5 tasks ───────────────────╮
│ Add      movie                    │
│ Remove   film                     │
│                                   │
│ now: #film 5 · #weekend 2         │
╰───────────── Enter save · Esc ────╯
```

- **Add** puts the tags on every marked task that lacks them, **Remove** takes them off those that have them. All other
  tags stay. Both rows are one write and one undo step, so filling in both renames a tag on the marked tasks. *(agreed)*
- Tags go only on the marked tasks, not on their subtasks. *(agreed)*
- `Tab` completes a name, or else goes to the other row; Remove offers only tags the marked tasks have. *(agreed)*
- The rows take comma-separated names under the rules of the edit card. One tag in both rows is refused. *(from the issue)*
- **A name in Remove that no marked task has** keeps the card open with `no marked task has #flim`, and one that only
  read-only tasks have with `only read-only tasks have #film`. Otherwise the new tag would be added and the old one silently
  left. The daemon refuses such an operation too. *(my call)*
- `now:` counts the tags over the marked tasks, most used first, as many as fit. It follows a reload; the typed text stays.
- `Esc` closes the card, and asks first when something was typed, as the edit card does. A refused save keeps the
  card and its text.

## 6. What counts as changed, unchanged and skipped

Every task in an action ends as one of three:

- **Changed.** It is written, or goes along with its marked parent.
- **Unchanged.** It already is where, or as, it should be. Nothing is written for it. *(from the issue)*
- **Skipped.** It cannot be changed. *(from the issue)* This happens in two actions only:
  - *to a list*: the task or one of its subtasks is read-only, or the subtasks shown are not those the files
    name (a third level). The whole family is skipped, marked subtasks included.
  - *tags*: the task is read-only, or an added tag would take it over 20. Taking tags off a task with
    more than 20 works, as today.

A move under a parent skips nothing: one task that does not qualify refuses it.

| Result | Message |
|---|---|
| moved to a list | `moved 5 to Someday · u undo` |
| moved under a parent | `moved 3 under "Trip to Oslo" · u undo` |
| tagged | `changed tags on 5 tasks · u undo` |
| with the others | `skipped 1 (read-only), moved 11 to Someday, 2 already there · u undo` |
| nothing to do | `nothing to change: 3 are so already`; with some skipped `nothing to change: skipped 1 (read-only), 2 are so already` |

- The numbers count **marked** tasks, so they add up to the number in the title. Unmarked subtasks that go along are not
  counted. *(my call)*
- What was skipped comes first, because a long list name can push the end off the line. *(my call)*
- Different reasons are counted apart: `skipped 3 (2 read-only, 1 with too many tags)`.
- When nothing is left to change, the operation is refused and nothing is written, queued or added to undo.
- No `gf` offer follows, also not for one marked task. The cursor stays on its task, by its new UID if it moved, or on its
  row number when the task has left the view. *(my call)*

## 7. The operation

`Op` gets one variant *(shape: my call)*:

```json
{"Bulk": {"uids": ["a", "b"], "change": {"MoveTo": "someday"}}}
{"Bulk": {"uids": ["a", "b"], "change": {"Under": "trip"}}}
{"Bulk": {"uids": ["a", "b"], "change": {"Tags": {"add": ["movie"], "remove": ["film"]}}}}
```

`uids` is in the order the tasks are to take under a parent. A UID given twice counts once. These refuse the
whole operation: an empty `uids`, an unknown UID, an unknown list or parent, an invalid tag name, one tag in both lists,
and no tags at all.

**Decided once.** At `op.submit` the daemon sorts the tasks into the three groups of section 6, against the snapshot the
client named. It then plans, queues and stores the operation **reduced to the changed tasks**. The drain checks that
stored operation strictly: a task that has become read-only since refuses it all, and nothing is decided again. An edit
that is written at once gets the same check of the files, under the lock.

**The answer** gets an optional `bulk`:

- `moved`: `from` and `uid` of every task that got a new UID, subtasks that went along included;
- `changed` and `unchanged`: counts of marked tasks;
- `skipped`: for each task `uid` and `reason`.

`task` is absent. The entry stores the same facts, so a resent request gets the same answer, applied or queued, also after
a daemon restart, for as long as the entry is kept. Answers to undo and redo carry no `bulk`, nor, after a restart, does that
to a request whose queued edit has been withdrawn: the table of section 3 works in both directions. `op.check` allows a bulk operation when at least one task would change.

**Protocol.** Both are additions to generation 8: `Bulk` joins `LATER` in `protocol/op.rs`, and the schema is regenerated.
Paired devices may not send it: `phone_may_submit` stays a list of what is allowed.

## 8. One journal entry

All file changes go into one entry, so recovery, undo and redo need nothing new. What does need care:

- **Entry kind.** The entry keeps the kinds `edit`, `move` and `reparent`, plus an optional `bulk` field, instead of new
  kinds *(my call)*. `changes_membership` in `writer.rs` knows a pure relink only by the kind `reparent`, so an older
  `tdo` would not check the family before undoing one of another kind. A move to a list that only takes subtasks out within it is a `reparent`; one
  that also creates files is a `move`. `task_after` returns nothing for an entry with `bulk`.
- **`uids`** stay old/new pairs in a `move`. When it also takes subtasks out within the list, those are pairs of the same
  UID twice, so that reading in twos stays right.
- **No path is written twice**, and a file that one task's plan holds unchanged is not held when another task's plan writes it.
- **Family guards.** Each moved head has its own guard with its own members. Guards are joined only when they are for the same parent. Guards of different parents stay apart: merging them
  would let a task that another device just put under a marked parent pass as already known.
- **Order under the parent.** Ranks count up from the highest one among the subtasks already there, and refuse the whole
  move when they would overflow. The parent and all its subtasks are held, completed copies included, so a
  sync that reorders them or reopens a copy cannot leave two with one number.
- **Write order.** All creations go before all removals, over the whole set, so a crash never leaves a task without a file.
- **A deleted list.** Deleting a list cuts its writes out of journal entries (`retire_collection`). Undoing what is left of
  a move would remove the moved tasks without bringing them back. Single moves have this fault today, so it gets a
  fix of its own: such an entry is marked as cut, and it and its inverse can no longer be undone or redone. A version
  before the fix does not know the mark, for bulk moves as for single ones.

**All or nothing** is an accepted cost *(agreed)*. If a sync changes one of the tasks while the edit is queued, or before
`u`, the whole step is refused and says so:

- `Not saved: 5 tasks, nothing was changed: one changed on another device; +#movie, −#film`. The typed tags come last,
  unlike for a single task: the marks are still there, so the card can be filled in again.
- `"Read a book" changed on disk; nothing was undone`.

Undo and redo name the step by its number of tasks: `undone: 5 tasks`.

**An older `tdo` after a downgrade.** It cannot read a queue file with `Bulk`: it leaves the file alone, reports it in
`queue_unreadable` and refuses to manage lists until it is gone. A newer version applies it
later, unless one of its tasks was edited meanwhile; then it is refused as a whole. That is how `Clone` and `Cancel`
behave, so nothing is added. An entry already in the journal is readable, because its kind
is known and the extra field is ignored.

**No limit on the number of tasks** *(my call)*, short of the 16 MiB a request may have. An entry holds each file before and after, as a large restore already
does. Every write reads the journal, so the implementation measures a move of 1,000 synthetic tasks and the next single
edit after it, and reports both times before the merge.

## 9. A key acts only on what was seen

`Drawn` also records the marked tasks as the last frame showed them: UID, status, list, parent and
subtasks.

- `m` and `#` are dropped with `the view changed; check the selection and try again` when any of these differs by the time
  the key arrives. Other changes, such as a new due date or the next occurrence of a repeating task, do not matter: neither key writes, and the picker or card is
  built from the current tasks.
- `Enter` on the Tags card makes the same check. The card stays open with the new number in its title.
- `Space` is dropped only when another task has come under the cursor. `Ctrl-a` is not checked: it writes nothing, and
  its result is shown before `m` or `#` can be pressed.
- A queued bulk edit changes the rows of all its tasks. The exemption for the session's own queued writes
  (`write_target`, `own_queued`) covers each of them, so the next `m` or `#` is not dropped because of it. It covers only the list or parent that edit
  asked for, with the same subtasks.

## 10. Structure and tests

**Structure**

- `twydo-core`, `own/bulk.rs` (new): sorts the tasks into the three groups and gives the effects of each changed one. The
  gate, `covers` in `writer.rs` and the planner all read it, so they cannot disagree. `Effects` keeps its single target.
- `twydo-core`, `store/bulk_plan.rs` (new): joins the plans into one entry by the rules of section 8. The per-task steps of
  `own_plan.rs` are reused, with the UID mapping and the ranks passed in.
- `twydo-daemon`: the reduction in `run_submit`, `bulk` in the answer and in replays, the words in `describe.rs` and
  `refusal_message`.
- `tdo`: `app/marks.rs` (new) owns the marks and the refused keys; the picker takes one task or many; the Tags card is a
  small form of its own that shares the names and the completion of `form/tags.rs`.
- **Docs:** `tui.md` (key table, marking, `m`, Tags), `tasks.md`, `protocol.md`, `architecture.md` (`bulk` in an entry), and
  Help.

**Tests**, with synthetic names, first in the core and the daemon:

- move to a list, move under a parent and tag several tasks; one `u` restores every file byte for byte, `Ctrl-r` repeats it;
- a crash between prepared and applied ends in the complete result;
- queued during a sync: applied afterwards; refused as a whole when one file changed, when a task became read-only,
  and when the parent changed or was deleted;
- skipped tasks reported, a family skipped for one read-only subtask, a task with 20 tags; nothing written, queued or
  added to undo when nothing changes;
- a parent marked with its subtask; two subtasks of one parent; a subtask taken out within its list together with a
  task from another list; a repeating task keeps its rule; a copy and its repeating task moved together stay linked;
- several tasks under one parent: consecutive ranks after the existing ones, also with one already there;
- another device adds a subtask to a marked parent, or to the old or new parent: refused;
- undo and redo refused after a list of the entry was deleted, for a single move too;
- a sibling reordered on another device refuses a queued move under its parent; ranks at the top of their range;
- tags: a tag to remove that only a read-only task has; a task with 22 tags losing one;
- a resent request gets the same `bulk`, applied and queued, also after a restart; the phone's request is refused.

Then in the TUI, through the key handler and the renderer:

- marks across an action, a move, its undo and redo, a refused queued move, a `/` filter, a changed query, a view change
  and a sync that removes a marked task; a reload that arrives before the answer to a move;
- `Space` never writes, also while the question about open subtasks is open;
- every refused key, from both task panes; the order of `Esc`; `m` and `#` without marks as before;
- the numbers in the title, picker and card, on a narrow pane too;
- why no parents are offered: two lists, a task with subtasks, a completed one, a read-only one;
- the Tags card: completion per row, a tag in both rows, an unknown name in Remove, text kept after a refusal;
- the frame before a key, then a reload, then the key, with the marks, mode and message after it; an answer that comes after
  the app stopped waiting, also when the marks were cleared by then;
- the cursor on an unmarked subtask that moves with its marked parent, then undo and redo.

Existing tests that complete with `Space` (`app_keys.rs`, `modifier_keys.rs`, `own_tui.rs`) move to `x`. Afterwards, a
try by hand with `mise run try` on synthetic tasks. Nothing here needs a real server or phone.

## 11. New calls to check

Not in the issue, and visible to the user:

1. `o`, `O` and `a` are refused while tasks are marked, although they only add a task (section 3).
2. Moving the cursor in the sidebar clears the marks, as it opens other views (section 3).
3. Marks survive a changed query in Search, not only a changed `/` filter (section 3).
4. A name in Remove that no marked task has keeps the card open (section 5).
5. The numbers in messages count marked tasks, not the subtasks that go along (section 6).
6. No `gf` offer after a bulk move (section 6).
7. Undo of a move, bulk or single, is refused once one of its lists was deleted (section 8).
8. No limit on the number of tasks, with a measurement before the merge (section 8).
