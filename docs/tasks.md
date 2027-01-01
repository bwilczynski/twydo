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

Parents start collapsed in every view, and where a subtask appears depends on
[the kind of view](#subtasks-in-a-view). Completing all subtasks does not complete the parent. Completing
a parent with open subtasks asks what to do with them: complete them too, or [cancel](#cancelling)
them. Reopening a parent reopens the subtasks that were closed the same way: the completed ones of a
completed parent, the cancelled ones of a cancelled parent. Family operations refuse atomically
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

The edit form can change title, notes, list, due, start, repeat, alert, [tags](#tags) and
[custom fields](#custom-fields). Unknown iCalendar
properties and components survive edits byte for byte. Unsupported or malformed structure is
reported and can make a task read-only; unfamiliar properties alone do not.

## Completing, reopening, moving, deleting

Completing a repeating task keeps a completed copy and advances the live task. The copy records
its relationship to the live series. Parent repeats copy the family, each subtask in the state it had,
and in the next live occurrence completed and cancelled subtasks are open again. A subtask with a
repeat of its own that has ended stays closed. Reopening a completed occurrence reopens it without advancing the series.

Moving a task to another list gives it a new UID and updates family links. Moving a parent moves
its subtasks. In the TUI [several tasks](tui.md#marking-several-tasks) can be moved, or put under one parent, in one step.
Deleting a parent deletes its family after confirmation when open subtasks exist.

Undo and recovery preserve exact file bytes for changes outside the operation and guard against
stale family membership.

## Cancelling

Cancel a task that is not needed any more. It is closed like a completed one, but does not count as
done. `X` does it in the [TUI](tui.md#cancelling-a-task), `tdo op cancel <uid>` in a script. The
[phone app](gateway.md) shows cancelled tasks and can reopen them, but not cancel.

- **A task without a repeat** gets the cancelled state and the time. Reopening it takes both away.
- **A repeating task** skips this occurrence: a cancelled copy stays behind and the live task moves
  to the next date, as it does when completed. One of "10 times" is used up. The last occurrence is
  cancelled in place.
- **A parent** takes its open subtasks with it. Subtasks already closed keep their state. A script says
  so with `--all`; without it the command is refused.
- **Complete a parent, cancel the rest:** what you did not need of a checklist this time.
  `tdo op complete <uid> --cancel-rest` in a script.
- **Only an open task** can be cancelled. Reopen a completed one first.

If a sync changes one of the affected subtasks before the write, it is refused and nothing changes.
Tasks cancelled in another program work the same way; without a recorded time, the time of their last
change counts.

## Cloning

Cloning makes a new task from an existing one, open, with all its subtasks open: for a checklist you
use again, such as one for travel. The original stays as it is. `c` does it in the
[TUI](tui.md#cloning-a-task), `tdo op clone <uid>` in a script.

- **Kept:** list, title, notes, tags, subtasks in their order, "every time" custom fields, the names of
  "this time" fields, and properties Twydo does not know.
- **Cleared:** due, start, repeat, alerts and the values of "this time" fields.
- Completed and cancelled subtasks are cloned as open ones. The closed copies that a repeating
  subtask has left are not cloned beside it. If only such copies are left of a subtask, the latest is.
- A finished round of a repeating checklist can be cloned too. The clone does not repeat.
- A subtask is cloned alone, after its open and completed siblings, under the same parent.

A clone is refused, with nothing written, when the task or one of its subtasks is
[read-only](data-model.md#read-only-resources), when its subtasks are unclear (a third level), when a task file in any list cannot be read, or when the original changed
before the clone was written, for example in a sync it waited for. Undo removes the whole clone.

## Repeats

Repeat input accepts daily, weekly, monthly and yearly rules, intervals, weekdays, ordinal
weekdays, last day, last weekday and Nth weekend day forms, with optional inclusive end by date or
count. The due (or start when there is no due) anchors the rule. Completion-anchored repeats
advance from the completion date. Monthly/yearly rules retain their original day, including a
last-day anchor. The repeat editor previews parsed input; invalid or unsupported encodings are
refused without writing.

Completing a repeating task creates a completed copy and advances the live task. Subtasks are
copied with their family. Repeats with an end complete in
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

## Tags

A task may have tags, such as `#invoice`, to find tasks that belong together across lists. They are
edited on the [edit card](tui.md#tags), where `#` goes straight to them, shown in the task list and
Details, and [searched](#search) with `#invoice`. The TUI can also add and remove tags on
[several tasks](tui.md#marking-several-tasks) at once. The phone shows them and cannot change them.

- Case and surrounding space do not make two tags: `Invoice` and `invoice` are one, shown as first
  spelled. Accents count. To respell a tag, remove it and save, then add it.
- A new tag has at most 30 characters, no comma and does not start with `#`; a task gets at most 20.
  Tags written by other programs are shown whatever they look like, and can be removed.
- Completing a repeating task keeps the tags on the copy and on the next occurrence. Changing them
  later changes only that task. Reopening, moving, reparenting and undo keep or restore them.
- A new subtask gets no tags from its parent.

### Tags from a script

```sh
tdo op add --list <list-id> --title "Pay electricity" --tag invoice --tag "pay later"
tdo op edit <uid> --tag paid --remove-tag "pay later"
```

`--tag` and `--remove-tag` (`edit` only) can each be repeated, with one name per option. A `#`
before a name is dropped, and after it a name may be quoted as the list shows it: `'#"pay later"'`
is `pay later`. A name that itself
starts with `#`, from another program, needs a second one: `--remove-tag '##due'`. Naming one
tag in both is refused. One command is one write and removes before it adds. Adding a tag that is
there or removing one that is not does nothing: when nothing else would change, `tdo` prints
`no changes`, writes nothing and exits 0. Tags need no `--occurrence`.

`tdo tags` lists the tags that exist, the most used first, each with the number of tasks that
[`#tag`](#search) finds, completed ones included:

```
$ tdo tags
12  #invoice
 4  #"pay later"
```

`tdo tags --json` is for scripts: `{"schema": 1, "healthy": true, "problems": [], "tags": [{"name":
"invoice", "tasks": 12}]}`. `healthy`, `problems` and the exit codes are those of
[`tdo query`](#tdo-query). Without `--json`, problems go to stderr.

In `tdo export-json` and [`tdo query`](#tdo-query), each task has `tags`, a list of the names as
stored, empty when it has none. They have no `#` of the list's form; a `#` that another program
stored stays. [data-model.md](data-model.md#tags) has the storage.

## Views and date groups

| View | Shows |
|---|---|
| **Today** | Open tasks overdue, due today or started |
| **All** | Open tasks, including future-start tasks, and tasks completed or cancelled recently |
| **Done** | Completed and cancelled tasks, grouped by the day they were closed |
| **Next 7 Days** | What the query `is:open due:<7d` finds in the lists that All shows: overdue tasks and future-start tasks included, undated and completed tasks left out |
| **a list** | That list's open tasks and those completed or cancelled recently |

There is no Scheduled view. All and list views include future-start tasks in their due-date groups; a task without a due date
uses Future. Today puts started tasks in In Progress unless due today or overdue. Date groups run through Later Today,
Today, Tomorrow, Day After Tomorrow, Next 7 Days, Next 2 Weeks, Next 30 Days, Future, No Due Date
and Done. The list sidebar counts open tasks and due-today-or-overdue tasks; completed rows do
not increase those counts.

### Subtasks in a view

Each view decides about every task by itself, subtasks too, and the counts are of the tasks it decides for.

- **Today, Next 7 Days, Done, Search and saved filters** give each of these tasks a row of its own; a
  subtask's row names its parent. Expanding a parent adds its other subtasks beneath it: the open ones,
  whatever their dates, and those completed or cancelled in the last 30 days, today included. In Done it can
  show an open subtask of a closed parent.
- **All and lists** nest subtasks beneath their parent, whatever their due dates, with those completed or
  cancelled in the last 30 days in their place among the open ones. Two kinds have
  a row of their own: an open subtask of a closed parent, so that it is not under Done, and one whose parent was
  closed more than 30 days ago.

So a parent due tomorrow with one subtask due in two days and two undated ones is two rows in Next 7 Days, and
expanding it shows the two undated ones. Expanding never changes a count. An older closed subtask has a row only
where it is found by itself, as in Done. All subtasks are on the parent's task screen on the phone.
`X-TWYDO-ORDER` controls sibling order; list sorting does not change subtask order.


## Search

One query finds tasks across all lists: in the TUI's [Search view](tui.md#search) and in
[`tdo query`](#tdo-query). The same text finds the same tasks in both. The TUI can keep a query as a
[saved filter](tui.md#saved-filters); `tdo query` takes only the text, so changing a filter never changes a script.

A query is terms separated by spaces, and a task must match **all** of them. Invoices that have no
amount yet: `has:"invoices from" not has:amount`.

| Term | Finds tasks |
|---|---|
| `electricity` | with the text in the title, the notes or a field value |
| `"pay rent"` | the same, for text with spaces or text that would otherwise be read as something else |
| `#invoice`, `#"pay later"`, `tag:invoice`, `tag:"pay later"` | with this whole [tag](#tags) |
| `tag:none` | without tags |
| `supplier: Company1` | whose [field](#custom-fields) `Supplier` contains the text |
| `"invoices from": billing@` | the same, for a field name with spaces |
| `has:amount`, `has:"invoices from"` | that have the field, with a value |
| `is:open`, `is:done`, `is:cancelled` | with that status |
| `is:repeating` | with a repeat rule, also one Twydo cannot edit |
| `list:bills`, `list:"Home bills"` | in the list with this whole name or id |
| `due:tomorrow`, `due:<7d`, `due:<=fri`, `due:>today`, `due:>=2026-12-01` | by the due day |
| `due:none` | without a due date |
| `field.due: x`, `field."start date": x` | by a custom field, whatever its name |
| `not` before a term | that do not match that term |

Values may be parts (`supplier: comp` finds `Company1`); tags, field names and list names must be
whole. Plain words do not look at tags. `#none` and `tag:"none"` find the tag called `none`.
Dates are written as in the [date fields](tui.md#the-edit-card) (`today`, `tom`, `fri`, `7d`, `2w`,
`15th`, `2026-12-01`), without times and in the configured time zone. `due:<7d` covers the same days
as Next 7 Days. A task without a due date matches no comparison. A due
[moved for one occurrence](#moving-one-occurrence) counts as moved.

A field of [unknown kind](data-model.md#custom-fields) has no value to search, but `has:` counts it,
so `not has:amount` does not offer a task whose amount cannot be read. With two fields of one name,
either can match. A value of only spaces is no value.

### What may surprise you

- **A capital makes the whole query case-sensitive.** With all words and values in lowercase, case
  does not matter. One capital in any of them and all must match in case: `Company1 pay` does not
  find "Pay". Tags, field names, list names and filter words always ignore case, and a capital in them
  does not count. Accents always count.
- **`not` takes one term.** `not pay rent` means without "pay" and with "rent"; for the phrase,
  write `not "pay rent"`. A task without the field matches `not supplier: x`.
- **A space may follow a field's colon**, and then only the next word or quoted text is the value:
  `supplier: Company 1` looks for `Company` in the field and `1` anywhere. After a space, `not`,
  `or`, `and` and a word with a `:` are not taken as the value. Filters such as `is:` and `due:`
  take no space.
- **Some text needs quotes:** the words `not`, `or` and `and`, text with a `:` such as `"10:30"`,
  and text that starts with `#`, `-` or `(` or ends with `)`. Inside quotes, `\"` is a quote and
  `\\` a backslash.
- **Everything is searched**, also completed and cancelled tasks of any age, and hidden and archived
  lists. Narrow a query with `is:open` or `not list:old`.

A query that cannot be answered gives a message that says what to write instead, such as
`write due:<7d` for `due<7d`. A field name that no task has is not an error: the result comes with a
notice, `no task has a field named "suplier"`. The same goes for a tag:
`no task has a tag named "invioce"`.

`has:tag` asks for a custom field called `tag`, not for tags. When no task has that field, the
notice adds `write not tag:none for tasks with tags`.

**Reserved for later.** These are errors now, so that a query that works today keeps its meaning:

| Unquoted | Kept for |
|---|---|
| `or`, `and` | alternatives |
| a word or value starting with `(` or ending with `)` | grouping |
| a field value starting with `<`, `>` or `=`, as in `amount:>100` | comparing fields; only `due` can be compared now |
| `title:`, `notes:`, `start:`, `completed:`, `created:`, `repeat:`, `parent:` | more filters |

A field's value may hold `#`: `invoice: #12` works. `or` and `and` are a value only right after the
colon, as in `supplier:or`, or in quotes.

**In scripts**, write custom fields as `field.name:` and lists as `list:<id>`. A later filter could
take a bare field name, and an id always means its own list, while names can repeat or change. If the
list with that id is deleted and another list has it as its name, the query means that one.

### `tdo query`

```sh
tdo query 'has:"invoices from" is:open is:repeating'
```

It takes exactly one argument, so quote the whole query for the shell. It prints JSON:

```json
{
  "schema": 1,
  "healthy": true, "problems": [],
  "pending": 0, "conflicts": 0,
  "notices": [],
  "tasks": [
    {"uid": "…", "rev": "…", "title": "Pay electricity",
     "list": "bills", "list_name": "Bills", "status": "open", "completed": null,
     "cancelled": null,
     "due": "2026-12-28", "series_due": null,
     "repeat": "FREQ=MONTHLY;BYMONTHDAY=28", "after_done": false,
     "fields": [{"name": "Amount", "value": "", "per": "occurrence"}],
     "tags": ["invoice"],
     "occurrence": null, "copy_of": null, "parent": null, "subtasks": [],
     "pending": false, "conflict": false, "blocked": null}
  ]
}
```

- `tasks` are in the order of the Search view. Notes are left out.
- `status` is `open`, `completed` or `cancelled`; `completed` and `cancelled` hold the time. `repeat` is the raw rule. `fields`, dates and
  `occurrence` are written as in `tdo export-json`. `parent` is a UID and `subtasks` a list of UIDs.
- `blocked` says why a task is read-only. It and `problems` are text for people: do not match on it.
- `pending` and `conflicts` count the task ids with a queued edit (deletes too) or an unresolved
  conflict, **found by the query or not**. A moved task has two ids. Each task's `pending` and
  `conflict` say whether it is one of them.

**A script must not act on an answer unless `healthy` is `true`.** A healthy answer is complete: it
shows the tasks as every edit confirmed before the query left them. An edit still waiting in the
[write queue](sync.md#the-write-queue) is included and counted in `pending`; one that was refused or
undone is gone. Otherwise `problems` says why, for instance:

- the last sync or list discovery failed, or an emptied list is held back;
- a sync or a list change is running, or the task folder cannot be locked;
- a write or a list change is unfinished;
- a task file or one of Twydo's own records cannot be read, or task ids are missing or repeated;
- a conflict or a queued edit cannot be matched to its task;
- the configuration has an error, is being applied or waits for a restart.

`tdo status` has the detail, though it can look fine when a sync was cut off before it saved its
status; the next successful sync clears the problem. Pending edits, conflicts, automatic sync being off and having no sync set
up do not make an answer unhealthy. After you resolve a conflict, the answer can stay unhealthy until
the next sync.

**Exit codes:** `0` when the query was answered, also with no tasks or with `healthy: false`; `2` for
a wrong or empty query, or when the daemon cannot be reached, with a message on stderr and nothing on
stdout. `tdo query` starts the daemon when none runs.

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
in the future does not suppress an alert. A completion or cancellation that is still queued behind a sync
already stops the task's reminders.

**When an alert fires.** The [edit card](tui.md#the-edit-card) shows it beside Alert, and the
[phone](gateway.md#editing-on-the-phone) under it, as the local day and time: `15m` on a task due
Tue 29 Dec with no time is `Mon 28 Dec 23:45`. A day or week typed in Alert is stored as elapsed
hours (`1d` is 24 hours), so across a daylight-saving change the time of day moves by the change: a
day before Mon 29 Mar with no time, in `Europe/Warsaw`, is Sat 27 Mar 23:00. A trigger another
program stored in days (`-P1D`) keeps the time of day.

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
sync is on and, after a start, the sync is not backing off after a failure (a wake ends the backoff); `tdo notify test` is not held.

**Duplicates.** A reminder is recorded as sent only after its notification command succeeds, in
`notifier.json` in the vdir's state directory, and entries are dropped after twice the catch-up
window (a morning digest's entry is kept until its date is two days past). A failed delivery is retried with a growing delay, and does not hold back the other
reminders. A crash between a delivery and its
record, a lost or unreadable record file, or a second machine running its own daemon can repeat a
reminder; a reminder is not skipped to avoid that. Changing a task's date or advancing a
repeat gives it new times, which notify again.

`tdo notify test` checks that delivery works ([install.md](install.md#reminders)); the settings
are in [config.md](config.md#notifications).
