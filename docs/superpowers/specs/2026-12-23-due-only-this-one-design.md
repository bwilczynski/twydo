# Changing the due of one occurrence

Status: approved by the user, 2026-12-23.

## Intent

A monthly task due on the last day (invoicing, say) sometimes has to be done earlier or later in
one particular month. Today, editing its due also rewrites the repeat: moving 31 December to the
28th makes it repeat on every 28th. The only way round it is to complete the task, reopen the
completed copy and edit that.

- **Goal:** move this occurrence's due and leave the series alone, in the TUI, the phone app and
  the CLI.
- **Goal:** keep "move the whole series" as easy as it is now.
- **Non-goals:** editing any future occurrence but the current one; skipping an occurrence;
  one-off changes to the title, start, alert or notes; one-off dates on a repeating task that has
  a start and no due.
- **Anti-goals:** an occurrence that comes back twice or is silently lost; a series that drifts;
  a question on edits where the answer makes no difference.

This extends [§7 of the own data model](2026-12-09-own-data-model-design.md#7-repeats). Its
"Writing the day" table still applies to "This and future".

## Approaches

- **A. Ask, and remember the series date on the task (chosen).** The live task stays one file with
  one UID. It needs one new property and a small change to how the next occurrence is found.
- **B. Split this month off** as a separate ordinary task and advance the series. No new storage,
  but it automates today's workaround: the task loses its link to the series, one-off tasks pile
  up, and a repeat with `10 times` loses a count early.
- **C. A standard `RECURRENCE-ID` override.** This is how calendars store it, but Twydo keeps one
  live `VTODO` per file and moves it forward. Files with overrides are read-only in Twydo, and
  supporting them would replace the repeat model for this one feature.

Keeping the rule without remembering the series date is not enough: a last-day task moved from
31 to 28 December would next be due on 31 December.

## Behaviour

**The question.** Saving a changed due on a repeating task offers:

| Choice | Result |
|---|---|
| **Only this one** (default) | the due changes; the rule and the series date stay |
| **This and future** | as today: the due changes and the rule takes its day |

It is not asked when:

- the due did not change, or was cleared (clearing works as today);
- the Repeat field changed in the same save: the new rule is set for the new due, as today;
- the repeat is plain "after done" (no weekday or month day in the rule): the next due comes from
  the completion date either way, so the edit is written as today;
- "This and future" is impossible because the rule cannot take that day (`2nd tue` moved to a
  Friday; refused today). The save is written as "Only this one" and the status line says so.

**Completing.** The completed copy keeps the due the occurrence really had. The live task moves
to the first date in the series after **both** the series date and the changed due. Weekly and
longer intervals keep counting from the series date, so "every 2 weeks" stays in phase.

| Rule | Series date | Changed to | Next due |
|---|---|---|---|
| last day | 31 Dec | 28 Dec | 31 Jan |
| last day | 31 Dec | 2 Jan | 31 Jan |
| last day | 31 Dec | 5 Feb | 28 Feb (January is passed over) |
| every Friday | Fri 1 Jan | Thu 31 Dec | Fri 8 Jan |
| every 2 weeks | Fri 1 Jan | Mon 4 Jan | Fri 15 Jan |
| daily | 23 Dec | 24 Dec | 25 Dec |

- The next due has the series' time of day and form, not the changed one.
- The start and the subtasks move by the calendar step from the **series date** to the next due.
  Otherwise 2 January to 31 January would count as zero months and they would stay behind.
- "After done" rules with a weekday or month day still count from the completion date.
- Completing uses up one of `10 times`, even when dates are passed over. `until` is compared with
  the next series date, never with the changed due.
- A series that ends with this occurrence completes in place, as today. Reopening it brings back
  the changed due and the series date. Reopening a completed copy gives an ordinary task.

**Editing again.**

- Another "Only this one" replaces the due and keeps the original series date. Moving the due back
  to the series value ends the change.
- "This and future" writes the new day into the rule and forgets the series date.
- Changing only the Repeat checks and sets the new rule against the series date; the changed due
  stays. Removing the repeat or the due forgets the series date.
- A repeating subtask can have its own changed due. When its parent repeats, the subtask first
  returns to its series date and then moves with the parent.

**Start and alerts.** Alerts before the due follow the changed due. The start does not move. A
due at or before the start is refused, as today. "Only this one" is also refused when a date-only
due would drop the time from the start, because the time could not be restored.

## Storage

One new property on the live task:

```
DUE;VALUE=DATE:20261228
RRULE:FREQ=MONTHLY;BYMONTHDAY=-1
X-TWYDO-SERIES-DUE;VALUE=DATE;X-TWYDO-FOR=20261228:20261231
```

Its value is the due the series gives this occurrence, in the form (`VALUE`, `TZID`) that due had.
`X-TWYDO-FOR` is the value of `DUE` it was written for.

The property counts only when there is exactly one, it parses, `X-TWYDO-FOR` equals the current
`DUE` value, the task has a supported rule, and a rule with a day selects the series date.
Otherwise it is ignored and the task reads as it does today; it never makes a task read-only.
Twydo removes an ignored one when it next writes the due or repeat, or completes the task. So a
due moved by another app, or by an older Twydo, cannot leave a wrong series date in force.

While it counts, the series value takes the due's place as the rule's anchor, including the check
that `UNTIL` has the matching form. A `VTIMEZONE` that it refers to is kept.

Existing files need no conversion. An older Twydo ignores the property: editing the due there
changes the rule, and completing there may give the second occurrence described above. All
devices should be upgraded before the feature is used.

## Interfaces

**Operation.** A new change, `DueOnce(Due)`, next to `Due`, which keeps its meaning ("This and
future"). On a task with no repeat, or in one operation with `Due` or `Repeat`, it is refused.
On a plain "after done" repeat it acts as `Due`. One save stays one write and one undo step.
Protocol generation goes from 6 to 7. The phone role already may `save`; it gets no new operation.

The daemon reports the series due and whether the question applies, so the TUI and phone do not
each work out the rules. The daemon makes the final check on every write.

**TUI card.** `Ctrl-s` shows the question on the card's bottom border:

```
│ │ Due     2026-12-28        → Mon 28 Dec        │ │
│ │ Repeat  last day                              │ │
│ ╰ Enter only this one · f this and future · Esc back ╯ │
```

`Esc` returns to the card with the text intact. On a narrow terminal the labels shorten; the keys
stay visible.

**TUI quick keys.** `t` `T` `]` `[` `}` `{` always mean "Only this one" on a repeating task and
never ask, so `]]]` still works. The status line says `only this one; series stays on 31 Dec`.
This changes what they do today: to move a series, use the card.

**Phone.** Save opens a sheet with **Only this one**, **This and future** and **Cancel**.

**CLI.** `--only-this` goes with `--due` on the edit command. Without it `--due` moves the series,
as now, so scripts keep working.

**Showing it.** Lists, date groups, counts, reminders and the dashboard use the changed due.
Details and the phone's task screen add the series date: `Due Mon 28 Dec (series: 31 Dec)`.

## Clarifications

Added after the plan's review and approved with it. They take precedence over the text above.

1. "After done" repeats count from the completion date only, even when that gives a date before the changed due.
2. "After both dates" compares calendar days. A changed due with a time is read in the series date's time zone; a date-only one is taken as written.
3. If the current due is already off the rule's days (a subtask moved by its parent, or another app's edit), "Only this one" keeps the rule and stores no series date. The next due is the first rule date after the changed due.
4. Moving the due back to the series date keeps the rule and asks nothing.
5. On completion the start returns to the series' form, so a time typed during a one-off timed due is dropped when the series is date-only.
6. Known limit: another app that changes only the time zone of `DUE`, or moves it away and back, is not detected.

## Calls made and approved

1. The quick keys always mean "Only this one".
2. "Only this one" is the default answer.
3. A due moved past the next series date passes that date over, rather than leaving an overdue
   occurrence.
4. The start has no one-off version. A start edited in the same save changes for later months too.
5. The CLI keeps its current default.

## Testing

- **Engine:** every row of the table above; 29–31 and February; yearly; intervals; timed, UTC and
  `TZID` dues; `COUNT` and `UNTIL`; "after done" with and without a day; the start's calendar step.
- **Property:** each reason to ignore it, its removal, and byte-for-byte round trips.
- **Writes:** completing, reopening, undo and redo; moving to another list; parents, plain subtasks
  and repeating subtasks with a changed due; every refusal.
- **Clients:** the card's question and each case where it is not asked; quick keys; the phone sheet;
  `--only-this`; the protocol schema.
- **Sync:** the property and its parameter survive the local test server. No production server or
  phone round is part of this work without separate approval.

`docs/tasks.md`, `data-model.md`, `tui.md`, `protocol.md` and `gateway.md` change with the code, and
§7 of the own data model gets a pointer to this document.
