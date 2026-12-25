# How tasks behave

Twydo stores active tasks in its own iCalendar format. Legacy data is read only by the one-time
importer; see [import.md](import.md). For task files and preservation, see
[data-model.md](data-model.md).

## Archived lists

List visibility is configured locally. Hidden lists are omitted from view pickers; archived-list
settings and sorting remain local configuration. Task files are not changed when visibility changes.

## Tasks and subtasks

A task may have subtasks, with one level of nesting. A subtask is a full task and may have its own
due, start, repeat, alerts and notes. `a` adds a subtask without a type choice. A parent whose
last subtask is removed becomes an ordinary task. Subtask ordering uses `X-TWYDO-ORDER`, then
creation time and UID.

Undated subtasks appear beneath their parent, in views that include them: Next 7 Days leaves
undated and completed subtasks out, so an expanded parent there shows only its subtasks due in
the window. Dated subtasks also appear in their own date views; views deduplicate them. Parents start collapsed, except that parents with undated subtasks start
expanded in Today. Completing all subtasks does not complete the parent. Completing
a parent with open subtasks asks for confirmation, then completes the parent and every open
subtask. Reopening a parent reopens its completed subtasks. Family operations refuse atomically
when a member cannot safely be changed.

## Dates

A due date says when a task must be done and drives overdue state, date grouping and reminders. A
start date says when a task becomes relevant; it affects Today membership and the In Progress
group. Started tasks remain visible in lists and All. A task due today or overdue remains in its
due group even if its start is later that day.

When both dates exist, they must have matching date/date-time types and the start must be strictly
earlier than due. With a date-only due, a typed start time is dropped with a notice. With a timed
due, a date-only start becomes midnight in the due's zone. A start without
a due and a due without a start are both valid. Twydo refuses edits that would orphan a repeat or
relative alert.


## Editing titles and notes

The edit form can change title, notes, list, due, start, repeat and alert. Unknown iCalendar
properties and components survive edits byte for byte. Unsupported or malformed structure is
reported and can make a task read-only; unfamiliar properties alone do not.

## Completing, reopening, moving, deleting

Completing a repeating task keeps a completed copy and advances the live task. The copy records
its relationship to the live series. Parent repeats copy the family; the parent's own completion
tick is retained, and completed subtasks are reopened in the next live occurrence according to
the repeat semantics. Reopening a completed occurrence reopens it without advancing the series.

Moving a task to another list gives it a new UID and updates family links. Moving a parent moves
its subtasks. Deleting a parent deletes its family after confirmation when open subtasks exist.
Undo and recovery preserve exact file bytes for changes outside the operation and guard against
stale family membership.

## Repeats

Repeat input accepts daily, weekly, monthly and yearly rules, intervals, weekdays, ordinal
weekdays, last day, last weekday and Nth weekend day forms, with optional inclusive end by date or
count. The due (or start when there is no due) anchors the rule. Completion-anchored repeats
advance from the completion date. Monthly/yearly rules retain their original day, including a
last-day anchor. The repeat editor previews parsed input; invalid or unsupported encodings are
refused without writing.

Completing a repeating task creates a completed copy and advances the live task. Subtasks are
copied with their family; cancelled subtasks are left untouched. Repeats with an end complete in
place at their final occurrence. See [data-model.md](data-model.md) for the iCalendar properties.

### Moving one occurrence

A repeating task's due can move for one occurrence and leave the series alone: a monthly task due
on the last day can be due on 28 December this time and still on 31 January next. The **series
date** is the due the series gives this occurrence. Lists, date groups, counts, reminders and the
dashboard use the changed due; the Details pane and the phone's task screen add the series date,
as in `Mon 28 Dec (series: 31 Dec)`.

Saving a changed due on a repeating task, on the TUI's [edit card](tui.md#the-edit-card) or on
the [phone](gateway.md#editing-on-the-phone), asks which you mean:

| Choice | Result |
|---|---|
| **Only this one** (the default) | the due changes; the repeat rule and the series date stay |
| **This and future** | the due changes and the rule takes its day |

Nothing is asked, and the save does what it says here, when:

- the due did not change, or was cleared;
- Repeat changed in the same save: the new rule is set for the new due;
- the repeating task had only a start and now gets a due: the due changes the series;
- the repeat is `after done` with no weekday or day of the month: the next due counts from the
  completion date either way;
- the due moved back to the series date: the one-off change ends;
- the rule cannot take the new day (a `2nd tue` task moved to a Friday): only this occurrence
  moves, and Twydo says so.

The TUI's [due keys](tui.md#keys) always move only this occurrence. On the command line
`tdo op edit <uid> --due <date> --only-this` does the same; `--due` without it moves the series.
`--only-this` goes with `--due`, and not with `--clear-due`, `--repeat` or `--no-repeat`.

**Completing** keeps the due the occurrence really had on the completed copy. The live task moves
to the first date of the series after both the series date and the changed due, at the series'
time of day. Weekly and longer intervals keep counting from the series date:

| Rule | Series date | Changed to | Next due |
|---|---|---|---|
| last day | 31 Dec | 28 Dec | 31 Jan |
| last day | 31 Dec | 2 Jan | 31 Jan |
| last day | 31 Dec | 5 Feb | 28 Feb (January is passed over) |
| every Friday | Fri 1 Jan | Thu 31 Dec | Fri 8 Jan |
| every 2 weeks | Fri 1 Jan | Mon 4 Jan | Fri 15 Jan |
| daily | 23 Dec | 24 Dec | 25 Dec |

The start and the subtasks move by the step from the series date to the next due, not from the
changed one. An `after done` repeat with a weekday or day of the month still counts from the
completion date, even when that gives a date before the changed due. Completing uses up one of
`10 times`, however many dates are passed over, and `until` is compared with the next series date.
A series that ends with this occurrence completes in place; reopening it brings back the changed
due and the series date. Reopening a completed copy gives an ordinary task.

**Editing again.** Another **Only this one** replaces the due and keeps the series date. **This
and future** writes the new day into the rule and forgets the series date. A new Repeat is checked
against the series date and the changed due stays. Removing the repeat or the due forgets the
series date. If the due was already off the rule's days before the change (another app moved it,
or a parent's repeat moved a subtask), **Only this one** keeps no series date, and the next due is
the first date of the rule after the new one.

**Start and alerts.** Alerts before the due follow the changed due. The start does not move; a start
edited in the same save changes for later occurrences too. A due at or before the start is refused.
**Only this one** checks a start replaced in the same save against the old one, so it can be
refused: save the start first.
**Only this one** is also refused for a date without a time, but only when the series itself has a
time and the task has a start with a time: it would drop the start's time. A time typed for one
occurrence of a series that has only dates is gone from the start too after completing.

**Subtasks.** A repeating subtask can have its own changed due. When its parent repeats, the
subtask first returns to its series date and then moves with the parent.

Upgrade Twydo on every device before moving a single occurrence. An older Twydo does not read the
series date: changing the due there changes the rule, and completing there can give a second
occurrence in the same period.

## Custom fields

A task may have fields with a name and a value, such as `Amount: 214.50 PLN`, apart from its notes.
On a repeating task, or a subtask of a repeating parent, a field is one of two kinds:

- **every time**: the same for the whole series, such as a supplier's address;
- **this time**: belongs to one occurrence, such as an amount. New fields are of this kind.

Completing keeps all fields on the completed copy. The next occurrence keeps the "every time" values
and has the "this time" fields with no value, shown as `—`.

| Action | Fields |
|---|---|
| Complete a repeating task | The copy keeps all. The live task keeps the names and the "every time" values; "this time" values are emptied |
| Complete a repeating parent | The same for each subtask that moves on, also one without its own repeat or date |
| Complete a task without a repeat, or the last of a series | Unchanged |
| Reopen a completed copy | Unchanged |
| Undo | Restored with the rest of the file |
| Move only this occurrence | Unchanged: it is still the same occurrence |
| Add or remove the repeat | Unchanged; the kind is kept |
| Move to another list, reparent | Unchanged |

Because of this, completing a repeating parent writes every subtask that moves on, undated ones too.

**An edit stays with its occurrence.** A change to a "this time" field, or of a field's kind, says
which occurrence it was made on. If the task has advanced since, it is refused, also when it waited
in the [queue](sync.md#the-write-queue), and it is not carried onto the next occurrence. A one-time
task, or the last of a series, does not advance when completed. The stamp does not hold back changes
to "every time" values, but the queue still refuses any queued edit whose file changed.

Fields are edited on the [edit card](tui.md#custom-fields), where `F` goes straight to the first
"this time" field. The phone leaves them as they are and does not show them.
[data-model.md](data-model.md#custom-fields) has the limits, the storage, and why every machine must
be updated before any field is added.

### From a script

```sh
tdo op add --list <list-id> --due 2026-12-28 --repeat monthly \
  --every-time "Supplier=billing@supplier.example" --this-time "Amount=" --title "Pay electricity"
tdo op edit <uid> --this-time "Amount=214.50 PLN" --remove-field Old
```

`--this-time`, `--every-time` and `--remove-field` (`edit` only) can each be repeated, and one
command is one write. `NAME=VALUE` is split at the first `=`, a name is used once per command, and an
empty value empties the field. Setting an existing field with the other option changes its kind.

Once a task has repeated, a change to a "this time" field or of a kind also needs
`--occurrence <stamp>`: the `occurrence` of the task in `tdo export-json`, read when the script
looked at the task. `tdo` never fills it in by itself, so a value meant for one month cannot land on
the next. Without it, or with an old one, the command writes nothing and exits 1. A task that has
never repeated has no stamp; leave the option out or pass `""`:

```sh
stamp=$(tdo export-json | jq -r '.tasks[] | select(.uid == "<uid>") | .occurrence // ""')
tdo op edit <uid> --this-time "Amount=214.50 PLN" --occurrence "$stamp"
```

A plain `.occurrence` prints `null` for such a task, which is refused. In the export, each of a
task's `fields` has `name`, `value`, `per` (`series` or `occurrence`) and, for an
[unclear](data-model.md#custom-fields) one, `unclear`; `value` and `per` are `null` when the kind is
unknown.

## Views and date groups

| View | Shows |
|---|---|
| **Today** | Open tasks overdue, due today or started |
| **All** | Open tasks, including future-start tasks, and recent completed tasks |
| **Done** | Completed tasks grouped by completion date |
| **Next 7 Days** | All, trimmed to open tasks due within the next seven days: overdue tasks and future-start tasks included, undated and completed tasks left out |
| **a list** | That list's open and recent completed tasks |

There is no Scheduled view. All and list views include future-start tasks in their due-date groups; a task without a due date
uses Future. Today puts started tasks in In Progress unless due today or overdue. Date groups run through Later Today,
Today, Tomorrow, Day After Tomorrow, Next 7 Days, Next 2 Weeks, Next 30 Days, Future, No Due Date
and Done. The list sidebar counts open tasks and due-today-or-overdue tasks; completed rows do
not increase those counts.

Subtasks follow their parent in the same section when they have no independent view row. Dated
subtasks can appear separately in date views. Completed subtasks remain reachable under Done,
within their expanded parent in All and list views, and on the parent's task screen on the phone.
`X-TWYDO-ORDER` controls sibling order; list sorting does not change subtask order.


## Alerts

Alerts may be absolute or relative. Newly edited relative alerts count back from the due date
or time and are stored with `RELATED=END`. On read, a relative alarm with no due-relative marker
uses its `DTSTART` anchor; when the designated anchor is missing, Twydo falls back to the other
available date. Unknown alarms are preserved on unrelated edits. Twydo refuses clearing an anchor
while a dependent alert remains.

### Desktop reminders

The daemon raises a desktop notification for:

- **Each alert** of an open task, at the alert's time. A relative alert counts from its specified due or start anchor. A date-only value counts from local midnight. An alert with no such value has no
  time.
- **Each due time.** An open task whose due value has a time notifies at that time, with or
  without an alert. Triggers of one task at the same instant make one notification, so the
  automatic at-due-time alert and the due time give one popup.
- **The morning digest.** Once a day, at `morning_time`, one notification lists the tasks due
  today without a time and the tasks that are overdue (a due date before today, or a due time
  before that morning's `morning_time`): the title reads like `3 due today, 2 overdue`, and the
  body lists up to five titles and `+N more`. The digest is decided once per day, at the first
  moment at or past `morning_time`; when both groups are empty nothing is sent, and none is sent
  later that day. A task that falls due later in the day has only its own reminder. A task
  stays in each morning's digest until it is done.

Nothing notifies for a completed or cancelled task, a task in a hidden or archived list, or a
undated subtask. Dated subtasks notify on their own. A start date
in the future does not suppress an alert. A completion that is still queued behind a sync
already stops the task's reminders.

**Catch-up.** A reminder that fell due while the daemon was not running or the machine slept is
sent when the daemon next plans, up to `catch_up_hours` (24) after its time. An older one is not
sent by itself; the task shows as overdue in the next digest. A digest missed in the morning is
decided at the first plan that day, by the same rule (an empty one is skipped, not sent later).
The same rule covers a task that arrives by sync with a time in the recent past.

**Waiting for the sync.** After the daemon starts, and after the machine wakes from sleep, nothing
is sent until the first sync has finished (whatever its result), or two minutes have passed: the
tasks on disk are from before, and the sync brings what changed meanwhile, so a task added on the
phone overnight is in the digest and one finished there sends nothing. Then everything that fell
due meanwhile is sent by the catch-up rule. This applies only when syncing is set up, automatic
sync is on and the sync is not backing off after a failure; `tdo notify test` is not held.

**Duplicates.** A reminder is recorded as sent only after its notification command succeeds, in
`notifier.json` in the vdir's state directory, and entries are dropped after twice the catch-up
window (a morning digest's entry is kept until its date is two days past). A failed delivery is retried with a growing delay, and does not hold back the other
reminders. A crash between a delivery and its
record, a lost or unreadable record file, or a second machine running its own daemon can repeat a
reminder; a reminder is not skipped to avoid that. Changing a task's date or advancing a
repeat gives it new times, which notify again.

`tdo notify test` checks that delivery works ([install.md](install.md#reminders)); the settings
are in [config.md](config.md#notifications).
