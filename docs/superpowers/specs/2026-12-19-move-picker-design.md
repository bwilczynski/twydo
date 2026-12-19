# Move picker (`m`): targets (issue #204)

## Problem

`m` on a task offers every sidebar list, and for a leaf task also a `↳ <title>` row for every
"addable" task in every list. Two faults follow:

- Completed and cancelled tasks are offered as parents. Old tasks with the same title then repeat,
  each with the same list-id suffix.
- Parents in other lists are offered, but the core refuses them: "a subtask must be in its
  parent's list". Every such row fails on `Enter`.

## Rules

Let T be the selected task and L its list.

**List rows.** Every sidebar list except L. L is also listed when T is a subtask: choosing it
moves T out to the top level of L. Hidden and archived lists are left out, as today.

**Parent rows** are offered only when T can become a subtask. T must be:

- open (`Status::Open`), and
- writable (not blocked or read-only), not a completed copy, and
- without subtasks of its own, since a parent cannot become a subtask.

The same holds for `>>`.

When T qualifies, a task P is offered as a parent only when P:

- is in L. Parents are never offered across lists. To put T under a task in another list,
  move T to that list first, then `m` again.
- is open. Completed, cancelled and exhausted-repeat tasks are never offered.
- is top-level, meaning not a subtask itself. P may already be a parent or may be a plain task
  that would become one.
- is writable and is not a completed copy, which is the existing `family.addable` check.
- is neither T nor T's current parent.

In short: the picker offers only tasks that are parents, or could be, in T's own list.

**One parent rule for `m` and `>>`.** The rule above, apart from the "in L" and "not T or its
parent" conditions, is a single TUI predicate, the eligible parent: open, top-level, writable and
not a completed copy. `>>` uses it too, so the two cannot drift apart. In practice this changes
nothing visible for `>>`. A list view puts its recently completed tasks in a Done group after
every open row, and shows an open subtask of a completed parent before that parent. So `>>`, which
looks only upward from an open task, never meets a completed one.

**Order.** Parent rows first, sorted by title (case-insensitive) then UID, each shown as
`↳ <title>`. List rows follow in sidebar order. Parent rows take no list-id suffix: they all
share L, so the suffix tells them apart from nothing.

**A read-only task** opens no picker: `m` says why it is read-only, as `x` does, instead of
offering destinations the core would refuse.

**Enter.** Filtering, `j`/`k`, `Enter` and `Esc` behave as now. A parent row sends `Op::Reparent`
under that parent. A list row sends `Op::Move`, except for a subtask's own list, which sends
`Op::Reparent` with no parent (outdent). Choosing another list for a subtask therefore moves it
alone to that list as a top-level task. Before this change, every list row for a subtask sent
`Op::Reparent` with no parent. The core ignores the list on an outdent, so the subtask was
silently outdented in its own list. The core now refuses an outdent that names another list.
With no rows at all, the message is "no other list to move to".

**A reload while the picker is open** can change what a row means. A parent may be completed
elsewhere, and the core would still accept it. The task may gain a subtask, so a list row would
move a whole family. The move picker keeps the daemon revision it opened at. `Enter` after a newer
snapshot has arrived closes the picker with "the tasks changed while choosing; press m again" and
writes nothing. This is checked before the selected row is looked up, so it holds even when the
filter now matches nothing. A daemon restart starts revisions again, so a restart closes an open
move picker too, with "daemon restarted; press m again".

**The core stays the authority.** The open-only rule is TUI policy: the core still accepts a
completed parent (`own_effects` tests it), and creating a subtask uses the same check, so the core
is not tightened. The TUI predicate reads the snapshot and can still offer a target the core
refuses in rare cases, for example a read-only member linked from another list. The write then
fails with the core's reason, as every write does.

## Tests

- In a list holding one open parent, two completed tasks with the same title, a cancelled task,
  a subtask and the leaf T, plus a second list holding an open task: `m` on T offers exactly the
  open parent in L, then the second list.
- A completed T, and a T that has subtasks, are offered list rows only.
- A subtask T is offered L (move to top level) and the other lists, but not its current parent.
  `Enter` on L sends an outdent; `Enter` on another list sends a move.
- A read-only T opens no picker and gets its reason.
- An open task marked as a completed copy takes no parent, from `m` or `>>`.
- Rendered: same-titled parent rows carry no list ID; same-named lists keep theirs.
- Core: an outdent naming another list is refused.
- After a reload (an offered parent completed, the task given a subtask, or a filter now
  matching nothing), `Enter` closes the picker without writing. Without a reload, it moves.
- A daemon restart closes an open move picker.

## Docs

`docs/tui.md`, `m` row: say that `m` also offers the open top-level tasks in the task's own list
as parents.
