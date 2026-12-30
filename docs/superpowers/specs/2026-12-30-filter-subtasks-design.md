# Finding subtasks under collapsed parents with the `/` filter

Date: 2026-12-30. Status: approved by the user on 2026-12-30.
Issue [#312](https://github.com/bwilczynski/twydo/issues/312).

`/passport` finds nothing while Packing list is collapsed, and once it is expanded, Passport stands there without
its parent's name. This design makes the `/` filter over tasks look inside collapsed parents and name the parent of
a match. It changes only the TUI: no protocol, config, file or phone change. Points marked *(my call)* are
proposals.

## 1. Goals, non-goals, anti-goals

**Goals**

- `/` finds every subtask that expanding a parent in the open view would show, by title or notes.
- A match says which parent it belongs to.
- The filter leaves no trace: without it, the same families are open and closed as before.

**Non-goals**

- Tasks the view leaves out even with every parent expanded, such as a subtask that starts tomorrow and has no due
  date, in Today. `f` searches those.
- Matching the parent's title, tags or custom fields; marking a match that is only in the notes.
- The sidebar's `/`, the phone, and what a view shows without a filter.

**Anti-goal:** a key acting on a task other than the selected one shown.

## 2. Approaches

| | Approach | Trade-off |
|---|---|---|
| A | **Build the filtered rows as if every parent were open** (chosen) | The saved expansion is never written, so there is nothing to restore. The view's own rules decide what can be found |
| B | Expand the parents of matches while the filter is on, and collapse them again after it | Needs a copy of the old state, kept right over reloads, view switches and undo. The expansion is shared by views, so a mistake shows everywhere |
| C | Match over the snapshot and add the rows the view lacks | A second set of placement rules that can disagree with the view |

## 3. What the filter shows

```
 Personal · /passport · Esc clear
 NO DUE DATE                          1
›▌○ Passport  ↳ Packing list
```

- While the filter has text, during typing and after `Enter`, the rows are those of the open view with every parent
  open, kept when the title or the notes contain the text, ignoring case. An empty prompt filters nothing and
  shows the view as it was.
- **Which subtasks.** Exactly those that `Enter` on their parent would show in that view: in a list, All and Next
  7 Days those that belong to the view and stand in the parent's section; in Today the open ones, unless their
  start is still ahead; in Search and saved filters every subtask of a parent among the results, of any status.
- **Rows of their own.** Some subtasks are rows of their own in the view already: a dated one in Today, a result
  of a search, a completed one of an open parent in All. They are found as today, once, never also nested, and keep
  their own date group and their parent's name, also when the parent is shown. The points below are about nested
  matches, those that expanding the parent reveals.
- **Place and order.** A nested match stays in its parent's date group, in the order it has under the parent. The
  group's number counts the rows shown under it.
- **With its parent shown**, because the parent matches too, a match is indented beneath it as usual.
- **With its parent hidden** by the filter, a match stands without indent and names the parent after its title, as
  rows shown away from their parent already do: `Passport  ↳ Packing list`. This holds whether the parent is
  collapsed or expanded. It tells apart two subtasks with one title under different parents. The name takes the room
  and the cut it has today, so two long names that differ only at the end can look the same on a narrow terminal.
- A parent that matches does not bring its other subtasks, and unrelated siblings stay hidden, expanded or not.
- Done lists closed subtasks as rows of their own and names no parents. That stays *(my call)*.
- **Numbers.** The position (`·1/3`) counts the filtered rows. When nothing matches, `5 tasks hidden · Esc show all`
  counts the rows that `Esc` brings back, so without those inside collapsed parents *(my call)*.

## 4. The expansion while a filter is on

The saved expansion, of the shared views, of Search and of saved filters, is not read for the rows and not
changed by the filter or by keys pressed under it:

- **`Enter` on a parent** has nothing to do there: its matching subtasks are shown already. Today it switches the
  saved state without a visible effect. It now changes nothing and says
  `the / filter shows matching subtasks; Esc clears it` *(my call)*. The `Enter expand`/`collapse` hints in the status line and
  Details go away while a filter is on. A parent whose subtasks are all rows of their own keeps today's message about
  that, and `Enter` on a task without subtasks opens the card as before.
- **`a`** opens the new row but does not open the parent for later *(my call)*. The new subtask is shown when the view
  takes it and it matches; otherwise the preview gives the reason, the view's own first and then `does not match /…`,
  as for any new task. After the filter is cleared, a family that was closed is closed, with its count one higher.
- **Reopening a completed subtask** expands its parent today so that the task stays in sight. Under a filter that is not
  needed, so the parent stays as it was. In a search for completed tasks the reopened one leaves
  the results; it stays in sight, nested, only while its parent is still a result, and is gone otherwise.
- **`c`** puts the cursor on the clone, which matches like its original, and leaves the parent as it was. If the
  filtered view does not show the clone, its list opens without a filter and the parent is opened there, as today.
- **A clone refused after a sync** takes the user back to where `c` was pressed, unless a key was pressed meanwhile, as
  today. The return now also brings back which parents were open, with a filter on or not: today the switch to the clone's
  list and back closes the families of a saved filter.

Without a filter, `Enter`, `a`, reopening and a clone that is not refused leave the expansion as before.

## 5. Selection

The rules of [#292](https://github.com/bwilczynski/twydo/issues/292) stay:

- Typing selects the first match. `Esc` while typing, or leaving no text, returns to the task from before.
- Clearing an applied filter keeps the selected match. **New:** when the match is hidden again because its parent
  is collapsed, the parent is selected. The parent is always a row there: a view nests a subtask only beneath one.
- `/` over an applied filter clears it first, so a hidden match hands over to its parent then, and `Esc` returns to
  the parent.
- A reload keeps the cursor on the same match while it still matches. One that stops matching leaves the cursor on
  its row number, and completing or cancelling a match keeps the cursor on its row number instead of following it to
  Done, or moves it to the last open match when that row is now a closed one. Both are as today.

## 6. Actions on a match

Keys act by the task of the selected row, never by its place in the unfiltered view, so `x`, `X`, `dd`, dates, `m`, `c`,
`i` and `Enter` reach the subtask. Three keys look at the rows around it:

- **`J`/`K`** move a nested match past the next or previous *matching* sibling, as they do today under an expanded
  parent. They must also work when the parent is collapsed or hidden. Rows of their own still cannot be moved.
- **`o`/`O`** on a match add a sibling next to it, and `a` adds one after the last nested match. The new row is
  drawn with the indent of the row it stands beside, so the title does not shift on saving when the new subtask is
  nested there too. One that the view makes a row of its own, such as an open sibling of a completed subtask, goes to
  its own place, as today, and the next row of the `Enter` chain follows the parent's last nested subtask.
  When neither the parent nor a nested subtask is shown, `a` puts the new row below the selected one; today it
  jumps to the top of the pane.
- **`>>`** looks for a parent among the rows above, as today; a match that is a subtask is never one.
  **`<<`** takes the match out of its parent. Both still work only in a list.

A key counts only for what was on screen. `J`, `K`, `>>` and `<<` are dropped when a neighbouring row changed since the last
frame, but not when the change is further up. With matching children between a task and the parent above them,
`>>` could then take a parent the user did not see it aim at. The check now also compares the parent `>>` would take
and the siblings `J` and `K` would move past, found by the same rules as the move itself.

## 7. Structure of the change

- `twydo-core`: `Expansion::all(&Snapshot)`, with every parent open and nothing collapsed. The view builders do not change.
- `App::visible_groups` is new: the open view's groups, built with `Expansion::all` when a filter is on and with
  the saved expansion otherwise, cut to the matching rows. `App::visible_rows` flattens it, and the task pane and
  `J`/`K` read it too, so there is one source of rows.
- `Row::depth` keeps saying how the view nests a row. Only the task pane draws a match without its parent at
  depth 0. Code that tells nested rows from detached ones by depth keeps working.
- The frame check (`DrawnRow`) gets the parent that `>>` would take and the sibling `J` and `K` would each move past, if any. A followed clone
  remembers the expansions beside the view and the filter text.
- `App::view_result` keeps the saved expansion and stays the unfiltered view.
- The new-task preview asks with the same expansion as the rows, so it agrees with the reload after the save.

[#313](https://github.com/bwilczynski/twydo/issues/313) (`gf` and `Ctrl-o`, merged first) asks
`App::visible_rows` what is in sight, so a match under a collapsed parent now is, and a write that leaves it there makes no offer.
`gf` on such a match opens its list without the filter and the parent in the saved expansion. `Ctrl-o` closes the parent
and restores the filter. The expansion and the filter text stay independent: neither is derived from the other.

## 8. Tests

Through the key handler and the renderer, with synthetic names, in `filter_subtasks.rs`,
the refused clone in `tui.rs`, and `gf` and `Ctrl-o` from a match in `follow.rs`:

- a match under a collapsed and under an expanded parent: the same rows, while typing and after `Enter`; siblings hidden;
- a match in the notes only; a parent and a subtask that both match, and a parent that matches alone;
- the same title under two parents: two rows, each with its parent; `x` completes the selected one's UID;
- a dated subtask in Today, also one that starts later today: one row; an undated one under a parent collapsed by
  hand: found, and the parent collapsed again afterwards; one that starts tomorrow without a due date: none;
- nested matches and rows of their own in one view: indent, parent's name, `J`/`K`;
- Search and a saved filter: subtasks of a result found, their own expansion unchanged;
- group numbers, position and the hidden count; the cursor's row drawn is the task acted on;
- clearing and cancelling: expanded families open, collapsed ones closed, for a view with both; the parent selected
  after clearing on a hidden match, the match kept under an expanded one; `/` over an applied filter;
- `Enter` on a parent, `a`, `c` and reopening under a filter: expansion unchanged; the hints gone and back;
- `J`/`K` under a collapsed parent; `<<`; `o` and `a` beside a match: where the row is drawn, and the same place and
  indent after the save when the new subtask is nested too; a new subtask that becomes a row of its own;
- the frame before a key, then a reload, then the key: the first `>` when the parent it aims at changed (it must leave no
  waiting `>`), `J` when the row became nested, and `J` when the next row became a sibling. No write in any;
- reopening in a search for completed tasks, with the parent a result and not;
- a refused clone, and one refused after another key, which moves nothing: view, filter text, selection and an unrelated expanded family are back, in a saved filter too;
- a reload while a filter is on; the draft preview against the reload after the save, for a match, a title that does not
  match and a view that does not take the task.

`docs/tui.md` changes with it (the key table, the family section, Search, Adding tasks), and
so do the `/` and `Enter` lines of Help. Afterwards, a try by hand
with `mise run try` on synthetic tasks.
