# Showing where a new task goes before it is saved

Date: 2026-12-29. Status: approved by the user on 2026-12-29. Issue #276.

A task added with `o` under Overdue in Next 7 Days gets no due date and is gone from the view once saved,
while Details still shows the task the cursor was on. Points marked *(my call)* are proposals.

## 1. Goals, non-goals, anti-goals

**Goals:** see the list or parent and the due date of a new task before saving it; learn before saving
that the open view will not show it, why, and that `Tab` opens the card; see the draft in Details.

**Non-goals:** other defaults (a task added under Overdue stays undated), dates typed with the title, the
phone, the card of an existing task.

**Anti-goals:** a preview that differs from what is saved; an extra key or question for someone who ignores
it; rows that jump while typing.

## 2. Approaches

| | Approach | Trade-off |
|---|---|---|
| A | **The status line says it** (chosen) | It already says `New task in Inbox`, no row moves, and it serves the card too. It is short at 80 columns, so the key hints and sync state give way |
| B | A second line under the new row | Next to the text being typed. The rows below jump by one more, a short pane loses a row, and the card needs its own place for it |
| C | The date column of the new row | Smallest. No room for the reason, and the parent or list is missing |

## 3. The status line

On the new row, at 80 columns (after the ` INSERT ` badge):

```
Inbox · No due date · Next 7 Days needs a due date · Tab card
Inbox · Due Today · Enter save  Tab more  Esc cancel
Under Plan trip · No due date · Next 7 Days needs a due date · Tab card
```

- First where it goes: the list, or `Under …` with the parent's title. Then `Due` and the date in the
  words the list uses, or `No due date`. This replaces `New task in Inbox`.
- When the open view would not show the task, the reason follows, then `Tab card`. With room left,
  `Enter save  Esc cancel` come after it.
- On a narrow line, `Enter` and `Esc` go first, then the parent's or list's name is cut with `…`. The due, the
  reason and `Tab card` stay whole at 80 columns. Sync state and warnings are cut to the room left while the row
  is open *(my call)*; they are back when it closes.
- A refused save still shows its error there, now also before the sync state and before the keys.

On the **new task's card** the list and dates are on the card itself, so only the reason is added, in front of the
key hints, and it goes away once the draft fits the view. The card's questions and format help keep the line.

## 4. When the view will not show it, and why

The draft is put through the rules that build the open view, with its family, the expanded parents and the
`/` filter, so the answer is the one the reload after saving gives. The reason is the first that holds:

| Open view | Reason |
|---|---|
| Today, All, Next N Days; the list is archived, hidden or left out of the view | `Today leaves out Inbox` |
| Today, the date was changed on the card | `Today needs a due or start date by today` |
| Next N Days, no due date | `Next 7 Days needs a due date` |
| Next N Days, a later due date | `due after Next 7 Days` |
| Done | `Done shows only closed tasks` |
| a list, another one chosen on the card | `not in the open list` |
| Search | `does not match the search`, or `the search is empty` |
| a saved filter | `does not match this filter`, or `this filter has an error` |
| any, with a `/` filter on | `does not match /water` |
| the parent is collapsed | `its parent is collapsed` |
| anything else | `not shown in this view` |

A search or filter on words sees the title typed so far: the reason can go away while typing.

## 5. Details

While a new row or a new task's card is open, Details shows the draft instead of the selected task:

```
Check filter

List    Inbox
Due     No due date
! Next 7 Days needs a due date
```

- The title as typed, or a dim `New task` while empty. Then List, `Parent` for a subtask, Due (always), Repeat,
  Start, Tags and Notes, in the order and words of a saved task, and the reason from section 4.
- A change on the card shows at once. A field that cannot be read yet, such as `tomor`, shows
  `can't be read yet` *(my call)*, and a repeat without a date says that it needs one, or stays as typed beside an unreadable date; no reason is given while one is unreadable.
- `Esc` brings the selected task back, with nothing written. Editing an existing task leaves Details as it is.

## 6. Left to the implementation

- The draft is made by the same code that writes a new task (form, then the new iCalendar resource, then the
  reader), not by a second set of rules. It exists only in memory.
- The view's rules stay in `twydo-core`. No protocol, config or file format change.

## 7. Tests

Through the key handler and the renderer, with synthetic names:

- Today, Next 7 Days and a sibling subtask, at 80 and 120 columns: the line, and Details at 120;
- the preview against the task a real save writes, and against whether the reloaded view shows it, for each of those and
  for a card with a due, start, repeat, tags and another list;
- every reason in section 4; the reason going away after a date is set on the card;
- unreadable dates; long list and parent names; a sync error and a row open at 80 columns;
- `Esc` from the row and from the card: nothing written, the selected task back in Details;
- editing an existing task: Details and status line unchanged.

`docs/tui.md` (Adding tasks, the edit card, the Details pane) changes with it. Afterwards, a try by hand with
`mise run try`.
