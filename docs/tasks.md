# How tasks behave

Twydo follows 2Do's task-data rules, because both apps edit the same tasks. Writable behavior
is checked against 2Do on an iPhone; view presentation includes Twydo's own choices described
below. Where Twydo cannot write something yet, it says so (see
[compatibility.md](compatibility.md) for why). For how this is stored in the `.ics` files, see
[data-model.md](data-model.md).

## Archived lists

List archiving is local to this desktop. It hides the list from the sidebar and follows
the existing archived-list filters in Today, All, Scheduled and Next 3 Days. Done keeps
its existing completed-task behavior. Archiving preserves every task byte and does not
change archive state on the phone. Use `:lists` to find and unarchive a list.

## Kinds of task

| Kind | What it is |
|---|---|
| **Task** | A single to-do, with an optional due date (with or without a time), start date, repeat, alerts and notes |
| **Checklist** | A task with items. Items are simple: they have no dates of their own and take the checklist's |
| **Project** | A task with items that are full tasks: each has its own due date, start date and repeat |

In the TUI, a checklist shows `[3]` (its number of items) and the word `checklist`; a project shows
`project`. `Enter` expands or collapses a parent in every view; the Details pane lists its
items. Parents start collapsed, except that Today, Scheduled and Next 3 Days show a checklist's
items under it until you collapse it. Expanding or collapsing a parent in one view does the
same in the others.

In those date views and in Done, an expanded parent shows only the items that are not already
rows of their own: a project task due today stays in its own date group in Today, while its
undated tasks appear under the project. Done shows a parent's completed items; the other date
views show its open ones, leaving out those not yet started except in Scheduled. A nested
parent opens beneath its parent the same way. When every item is a row of its own, `Enter`
says so instead of expanding, and the Details pane offers no `Enter` hint.

Twydo reads nested projects and checklists (a parent inside a parent) but does not write to them.

### Changing a task's type

`ct`, `cp` and `cc` (or the card's Type field) convert the selected task, as the iPhone's type
selector does:

- **Task to checklist or project**: the task keeps its title, dates, repeat and notes, and has no
  items yet. A repeating task can become a checklist only for the verified plain monthly,
  interval-1, date-only day 1–28 due-anchored shape without end/start/alerts/delay.
- **Checklist with items to project**: the items stay, with their dates as they were.
- **Empty project or checklist to task**: allowed.
- **A project with items cannot be converted**, neither to a checklist nor to a task. The iPhone
  greys the selector out for it, so Twydo refuses with `… is not supported by 2Do`. Move or
  finish the items first.
- Converting to the type it already has does nothing.

In verified mode task to checklist, task to project, checklist to project and empty checklist or
project to task are allowed. Empty project to checklist is still refused
(`… is not verified yet (convert.empty-project-checklist: iphone_baseline)`), as is any conversion not listed
([compatibility.md](compatibility.md#verified-mode)).

To fill a parent, `a` adds an item (on a plain task it asks first whether to make it a project
or a checklist). A checklist's items have no dates, repeat or alerts of their own.

## Dates

- **Due date**: date-only (`Fri`) or with a time (`Fri 10:00`). A date-only task becomes overdue
  the day after its due date; a timed one, once its time has passed.
- **Start date**: when you plan to start, date-only (`Wed`) or with a time (`Wed 10:00`). A task
  whose start is still ahead is shown in **Scheduled** and the **Future** section of All and its
  list until that day, or that time, comes. It stays out of Today and Next 3 Days until it
  starts, then shows as In Progress. Typing a bare date on a timed start drops only the time.
- A **checklist item** has no dates of its own; date keys and the form's Due and Start are refused
  on an item. Some items still carry an old copy of the checklist's date (2Do gives items a copy
  when the checklist already had a date when they were added). When the checklist gets a new
  date, Twydo removes those copies in the same write, as 2Do does.

## Editing titles and notes

Title/notes-only edits use their own compatibility capability on recognized tasks
and flat checklist/project parents/items, including completed resources and recurring
families. Dates, recurrence, alarms, lifecycle, identities, links and metadata remain
unchanged. Scheduling restrictions do not prevent a pure text edit. Blank titles,
ambiguous identities, unreadable required metadata, broken links and nesting remain
refused. Mixed saves retain the gates for their other fields. The
[text-edit audit](reference/evidence.md) records representative
phone evidence and the preservation generalization.

## Completing, reopening, moving, deleting

On a **task**: `x` (or `Space`) completes it; on a completed task it reopens it. `m` moves it to
another list, `dd` deletes it, `u` undoes the last write and `Ctrl-r` redoes it. A moved task gets
a new UID in its new list, as in 2Do. Top-level and flat-family moves preserve schedules,
completion, alarms, ranks and foreign series links; they do not need recurrence execution/edit
permission. Parent/child links follow the relocated identities (a distinct internal JSON parent
identity is retained). Queue, recovery and undo guard both lists against changed/new members
and UID collisions. See [compatibility](compatibility.md#what-is-verified-today).

On a **checklist or project**, parent completion, reopening, moving and deletion act on
the family, where those operations are verified:

- **Completing** a parent with open items first asks (`complete "<title>" and its <n> open
  items? x to confirm`; `tdo op complete` needs `--all`). Then every open item is completed with
  the parent's completion time. A repeating project item is completed with its repeat kept, so in
  practice it stops repeating until the project is reopened. A parent whose items are all done
  completes at once.
- **Completing the last item** does not complete the parent.
- **Reopening** a parent reopens every completed item, whatever its state before.
- **Moving** a parent moves every item with it; all get new UIDs and the items' links follow.
- **Deleting** a parent deletes its items, including history linked as its children.
  History outside that family stays. This covers
  a recognized top-level checklist or project with flat items, empty or not, open, completed or
  cancelled, including recurring parents and independently recurring items. Only the selected
  family is removed; unrelated resources and history outside it stay unchanged, and one `u` restores
  it. Broken or ambiguous links, nested families, a plain task with subtasks, unknown types and
  unrecognized rules stay refused.
- Cancelled items (from other apps) are left as they are by complete and reopen, and go with the
  family on move and delete.
- Moving one item and reopening an item of a completed parent remain refused.
- `dd` deletes the **selected item of a checklist or project**, including a completed or
  last/only item and an item under a completed parent. The empty parent keeps its type and
  state. Only the selected resource is removed; parent, siblings, dates, recurrence, alerts
  and history stay unchanged. Recognized recurring families and independently recurring
  project items use the same operation, without requiring recurrence-execution permission.
  Parent/sibling or membership changes make apply, undo, redo and recovery refuse safely.
  Broken links, duplicate identities, unreadable metadata, unrecognized rules and nested
  families remain refused. The [representative phone session](reference/evidence.md)
  and local preservation tests establish this operation invariant.

Creating, editing schedules and completing a **recurring checklist** have narrower verified support: plain monthly day 1–28, interval 1,
date-only, due anchored, no end/start/alerts/delay. Completing it copies the parent/items to
history, preserves prior item completion times, then reopens live items and removes inherited
date copies. It still needs its own final tick. Cancelled items and independent item starts or
times are refused. In this scope you can create the checklist directly, convert an existing
monthly task, add items and tick items. Title/notes edits use the independent contract above.
Individual item deletion follows the general rule above. Date/start/time/interval and other type edits remain refused;
pure monthly/weekly repeat changes are covered separately below.

## Repeats

A repeating task shows ↺ and its rule (`weekly`, `monthly`, …); the Details pane spells it out
(`Every Mon`). 2Do can express many rules and Twydo reads all of them. In the default verified
mode, **creating** a task with any repeat but the three below is allowed (daily, weekly, on set
weekdays, monthly on a day or the Nth weekday, yearly including February 29, repeat from
completion, with an end by count or date), and so is creating a checklist, a project, a
recurring project and their items. **Editing** an
existing repeating task: daily, weekly, monthly and yearly tasks can be edited (the due date,
title, other fields, and the interval: every 2 weeks instead of every week). The same interval
change is accepted for monthly on the 29th to 31st, for February 29 and for repeats with an
end, which share the same interval encoding. The interval of an Nth-weekday repeat (`2nd tue`,
`last fri`) does not change: 2Do has none for it and keeps the ordinal where the interval would
go (`changing the interval of an Nth-weekday repeat is not supported`). A repeat on set
weekdays (`mon thu`, `workdays`) repeats every week only and takes no interval, in any write
mode: Twydo could not complete it (`an interval is not supported on a repeat on set
weekdays`). Existing standalone monthly **from-completion** tasks now support title,
notes, due date/time and start edits at interval 1, without an end. Source and resulting
due dates must be on days 1–28; date-only and floating times with the captured automatic
due alarm are supported, while custom alarms and zoned dates remain refused. A separate
pure, date-only interval change of a monthly or weekly from-completion rule is verified at any
interval through both CLI and card. Due/start edits on weekly or interval-2+ from-completion
tasks remain unverified; title/notes-only edits use the independent text capability.

**Setting or removing a repeat:** plain daily, weekly, monthly and yearly rules can be set,
removed or changed between those classes. Newly verified daily/yearly transitions are due
anchored and have no end or weekday selector; they do not enable end/anchor/Nth-rule changes.
The prior monthly/weekly support, including a monthly count end, remains. Existing checklists
can set, change or remove plain monthly/weekly rules with interval 1, date-only due, no end,
start, alerts or completion anchor; monthly rules require a due day of 28 or less. Monthly
checklist task-to-checklist conversion is covered above; title/notes use the independent
text capability. Open top-level plain monthly interval-1 checklists also accept a new date-only
due on days 1–28, optionally with
title/notes. Both source and resulting dates must be within that range, without starts,
times, alerts, endings or delay. Plain open/completed items must be undated or carry the
parent's inherited date; dated items lose those copies while completion state is preserved.
Cancelled, independently dated or recurring items stay refused. This is a preservation
generalization of the existing checklist-date evidence; see the
[scheduling audit](reference/evidence.md). Interval edits remain
also verified (2026-11-23 repeat round). **Recurring checklist variants**: top-level date-only
checklists due on days 1–28 can be created, converted from a task, given a new rule and
completed with weekly or monthly rules at any interval, due-anchored or from completion, or a
monthly rule ending on a date (`2w`, `3m after done`, `monthly until 2027-03-10`), and yearly
or monthly count-ended ones (a positive count); weekly count-ended and other checklist rules, and
due edits on these variants, remain refused. Completing a yearly or count-ended checklist needs
its items undated or dated like the checklist. A plain monthly or every-N-months-after-done
checklist may carry a date-only start after 1970-01-01, which moves with the due on completion
(a move to 1970-01-01 or earlier is refused). Setting the first start needs undated items.
Changing or removing an existing start, and completing, also accept items that carry only the
checklist's due, as an item added in Twydo does: completion drops that due, and the start change
leaves the items alone. No item may be cancelled for a start set, change or removal. Starts on
ending, yearly or weekly checklists, and timed starts or alerts on checklists, are refused.
**Projects** can set, change and remove their repeat like standalone tasks, including from
completion. Standalone tasks and top-level projects can make the captured completion-anchored
changes, at any interval: plain or monthly due to monthly completion, monthly completion to
weekly completion or no repeat, weekly completion to weekly due or no repeat, and an interval
change of a completion rule. These require a day 1–28 date-only due, no end, alert or delay; a
task (not a project) may keep a date-only start. These are pure repeat changes; mixing ordinary
edits or a due change into the same repeat save stays refused. Yearly after done (`yearly after done`) works on a standalone open date-only task (set from none
or plain yearly, change the interval, remove, complete); with a start, alert, end, timed due, a
due day over 28, or on a project or checklist it is refused. Monthly completion back to
monthly due, daily and weekday-selector from-completion transitions remain unverified. A plain task
still linked to another series (including reopened history) cannot acquire completion
recurrence; its identity transition is unverified.

**Three repeat kinds Twydo never sets or executes:** the last day of the month, the last
weekday and the first (or Nth) weekend day. 2Do 3.91 on the iPhone, the last version available for it, misreads them
(the last day shows as plain monthly, the last weekday as "every workday", the weekend day as
"every weekend day") and its picker cannot create them. Twydo shows them when it finds them,
and can preserve them during a title/notes edit. Setting or executing these rules is refused
in every mode, for example `months-last-day repeats are not supported by 2Do on the iPhone`.

**Completing** supports the previously verified kinds: daily, weekly, set weekdays,
monthly on any day, the Nth or last weekday, yearly including 29 February, from completion, and
with an end by count. Each was checked against the iPhone: the phone completed one copy of a
task, Twydo an identical copy, and the two results were the same, byte for byte. An **end date** (`until`) is supported for top-level plain daily/monthly day 1–28 tasks with
interval 1, date-only due/end, a due-date anchor, and no children/start/alerts/delay. Other until
shapes remain refused. Ending flat monthly projects (`UNTIL` or `COUNT=1`) complete in place at
their last occurrence. The [compatibility page](compatibility.md#what-is-verified-today) lists
the exact newly verified operations and remaining family restrictions.
`tdo check` lists the repeat kinds in your data and whether each is verified.

**Completing a repeating task** does two things, as 2Do does:

1. a **completed copy** of this occurrence is added (it shows in Done);
2. the task itself, with the same identity, **moves to the next occurrence**.

In the TUI the cursor stays on the row where the task was, as after completing any other task;
it does not follow the task to its next date.

How the next occurrence is found:

- **From the current due date alone**, by the rule: every N days or weeks; the next day of a
  set of weekdays (a due date off the set moves to the set's next day: Mon and Thu due on a
  Wednesday moves to Thursday); every N months or years by the calendar, a day the shorter month
  lacks becoming its last day. Twydo, like 2Do, keeps no memory of the original day: a monthly
  task on January 31 moves to February 28, then to March 28, not March 31; a yearly one on
  29 February moves to 28 February the next year, and stays on the 28th. The Nth or last weekday
  moves to the next month that has one (last Friday: December 25 to January 29).
- **A repeat from completion** counts from the day you complete it, whatever its due or start
  date: a monthly task due December 7 completed on November 4 moves to December 4, and a start
  date of December 20 moves by the same 3 days back, to December 17.
- **An end by count** counts down with each completion (`COUNT=3` becomes `COUNT=2`).
  The last count occurrence, or a supported until occurrence whose next date would be after
  the inclusive end, completes in place: no new history copy, and rule/due/end stay in Done.
  Undo restores it. The captured top-level date-only interval-1 daily/plain-monthly until
  originals can also be reopened in place, as can the last occurrence of flat monthly ending
  projects, monthly `COUNT=1` checklists, and monthly, yearly, weekly and monthly-after-done
  `COUNT=1` tasks (the `COUNT` stays), a project's or checklist's items undated and none
  cancelled. A known limit: an item added in Twydo carries the checklist's due, so a `COUNT=1`
  checklist with such an item completes in place but does not reopen (`reopening an ended
  checklist or project is verified only when its items have no dates, alerts or cancellation of
  their own (items with dates were not captured); use undo`). Daily `COUNT`, weekly/yearly
  `UNTIL` and other shapes still say `reopening the last occurrence of an ended repeat is not
  supported; use undo`. Reopening a single item of an open
  recurring checklist is refused by its own row: `reopening a recurring checklist is not verified
  yet`. Reopening a cancelled repeating task says `reopening a repeating task that is not a
  completed, ended last occurrence is not verified yet`.

- **One interval per completion.** Missed occurrences are not skipped: a monthly task due
  August 15 and completed in November moves to September 15, still overdue. Complete it once per
  missed month (each completion adds a copy), or change its date.
- **A start date moves by the same number of days as the due date.** A yearly task due
  2027-03-01 with a start on 2027-02-13 moves to due 2028-03-01 (366 days later, a leap year)
  and start 2028-02-14.
- **A due time is kept**, and a relative alert (such as 2Do's automatic one at the due time)
  moves with the due date. The completed copy keeps its alert.

**Undo** after completing a repeating task removes the completed copy and moves the task back
(or, for the last occurrence completed in place, makes it open again), also after the change has
been synced to the phone.

**Recurring projects** (a repeating project): completing one asks first if items are open, then
moves the project to its next occurrence, adds a completed copy of the project with a completed
copy of every item under it (items that were already done keep their own completion time), and
reopens all the live items. The **items' dates do not move** with the project, as in 2Do.
A recurring project that repeats from completion moves to the completion day plus its interval,
as on the phone; one with a cancelled item is refused. Completing a recurring project whose
repeat has an end (count or date) is refused in every mode (`completing a recurring project that
ends or repeats from completion is not verified yet`): 2Do's behaviour was not captured for it.

The edit card (`r` on any task, or `i` then the Repeat field) sets, changes or removes a repeat:
you type the rule, such as `monthly`, `2nd tue` or `mon thu after done`
([tui.md](tui.md#the-edit-card)). `tdo op add` and `tdo op edit` take the same text with
`--repeat`.

| Typed | Repeats |
|---|---|
| `none` or empty | never (removes a repeat) |
| `daily`, `3d`, `every 3 days` | every N days (2Do's "Every Day" is the same rule) |
| `weekly`, `biweekly`, `2w`, `every 2 weeks` | every N weeks |
| `monthly`, `3m`, `every 3 months` | every N months, on the due date's day |
| `yearly`, `2y`, `every 2 years` | every N years, on the due date |
| `mon thu`, `every mon and thu` | those weekdays |
| `workdays` | the `work_days` of the config, default Monday to Friday ([config.md](config.md)) |
| `last day`, `last day every 2m` | the last day of the month |
| `2nd tue`, `last fri` | that weekday of each month |
| `1st weekday`, `last weekend day` | that workday (Monday to Friday) or weekend day of each month |

Modifiers, after any rule: `after done` (count from the completion date), `until 2027-06-01`
(or any due-style date) and `10 times` (stop after that many).

- A repeat needs a due date. Set one on a task without it and the task becomes due today, as on
  the iPhone.
- The field never names a day of the month: monthly and yearly repeats follow the due date, so
  set the day there.
- `last day`, `last weekday` and `1st weekend day` can be typed, but the iPhone cannot create
  them (it offers "last Monday" and so on instead), and Twydo refuses to write them (see
  [Repeats](#repeats)).

## Views and date groups

| View | Shows |
|---|---|
| **Today** | open tasks that are overdue, due today, or started (start date reached) |
| **All** | open tasks (including future-start tasks) and tasks completed in the last 30 days, from eligible lists not excluded from All |
| **Scheduled** | open tasks whose start date is in the future, sorted by start date under one Scheduled header |
| **Done** | completed tasks, newest first, grouped by completion day |
| **Next 3 Days** | open tasks due today, tomorrow or the day after (not overdue) |
| **a list** | its open tasks (including future-start tasks) and tasks completed in the last 30 days |

All and ordinary lists always show future-start work under **Future** and completed work
under **Done** at the bottom for the last 30 calendar days including today, newest completions
first. Older completions and items without a completion date remain in the dedicated Done
view; nothing is deleted. Empty sections disappear. These
sections also appear with title/creation sorting; there are no visibility toggles or settings.
Completed tasks are excluded from Today, Scheduled and Next 3 Days. A list's `show_in_done`
setting affects only the dedicated Done view, not its completed rows in All or its own list.

The number beside a view is `due│total`: unfinished tasks due today or overdue, then all
eligible unfinished tasks, including future-start work. Completed rows do not inflate these
numbers; checklist items are not counted, project children are, and Done shows its completed
total only.

Tasks are grouped by due date, in this order:

| Group | Contains |
|---|---|
| Overdue | due before today, or a time already past |
| In Progress | Today only: started, not yet due |
| Later Today | Today only: due later today at a time |
| Today, Tomorrow, Day After Tomorrow | due on that day |
| Next 7 Days | due in 3–6 days |
| Next 2 Weeks | due in 7–13 days |
| Next 30 Days | due in 14–29 days |
| Future | due later, or not yet started (All and ordinary lists) |
| No Due Date | no due date |
| Done | completed tasks (All and ordinary lists), regardless of due/start dates |

Within a group, tasks sort by due date (on the same day, timed tasks before date-only ones), then
by title. A list can sort by `due`, `start`, `creation` or `title`, ascending or descending
(`[lists.<id>] sort` in [config.md](config.md)); sorting by title or creation leaves active rows
without date groups, alongside any Future and Done sections.

Items nested under a checklist or project keep their own sequence: `DisplayOrder` ascending,
then creation time for tied positions. Missing or invalid positions count as zero; missing
creation times come last, and remaining ties use UID for a stable order. The list's sort does
not reorder nested items. In All and ordinary lists, children in the same active/future-start/
completed section as their parent appear beneath it when expanded. An open child with no due or
start date belongs to its open parent's section, as a checklist item does, so the undated tasks
of a project that starts later sit under the project instead of under No due date. Other
children in a different section appear separately with parent context, so a collapsed open
parent cannot hide its completed children. Ordinary due-date buckets do not split an active family.
Project items shown independently in Today and other flat date
views still use that view's ordinary date sort.
The Details pane uses the same item sequence. For legacy items tied on both position and
creation time, UID is only a deterministic fallback: a family move/history copy can change
that tie order because it assigns fresh UIDs. Unknown historical insertion order cannot be
recovered from tied fields; Twydo does not renumber existing items to guess it.
An explicit `J`/`K` move or anchored `o`/`O` insertion deliberately gives the resulting
complete sibling sequence zero-based `DisplayOrder` ranks, including completed items.
Only differing ranks are rewritten, with normal modification timestamps; creation times
and unrelated metadata remain intact. `a` and subsequent Enter-chain items append.
Ordering is independent of recurrence, dates, alarms and completion state: those fields
are preserved, so recurring checklists/projects use the same `DisplayOrder` operation.
Phone display requires **Manually** selected in 2Do. Anchored insertion additionally needs
the existing new-item creation checks. Sorting preferences and independently displayed
project-item scheduling are unaffected.

## Alerts

Twydo keeps every alert a task has, shows them in the Details pane (`15 min before due`), and
copies them with a repeating task's completed occurrence. Giving a task without an alert a due
time adds 2Do's automatic at-due-time alert, and removing the time drops it, as 2Do does. Moving
a due time that is already set leaves the alerts as they are, so a removed alert stays removed.

**Editing the alert.** A task has one alert you can set, change or remove: `A` in the TUI opens
the card on its Alert field ([tui.md](tui.md#the-edit-card)), and `tdo op edit <uid> --alert
1h30m` or `--no-alert` does the same from the CLI. The alert counts back from the due date or
time by any whole number of minutes: `15m`, `4h`, `1d`, `2w`, `1h30m` (or `15 min`, `2 hours`);
a date-only task counts from midnight of its due day. Like 2Do, Twydo gives the task a single
alert: a new alert takes the place of the automatic one, changing it rewrites only its offset,
and removing it leaves the task without an alert. The automatic alert shows as `at due` and can
be removed the same way; Twydo does not add it back, and typing `at due` on a task without it
says so. Removing the due date also removes
the alert. The phone shows a Twydo-written alert at its exact time and keeps it when it edits
the task (verified both ways on 2026-11-14).

An alert can't be set without a due date, on a checklist or a checklist item, on a completed
task, or on a task Twydo can't write back (an unrecognized type, unreadable 2Do metadata or a
recurrence override). A task that repeats from completion takes an alert only in a save of its
own, not together with a date or repeat change. A task
that has an alert Twydo can't write back (a fixed date and time, an alert after the due time,
one related to the end, several alerts, or an alert not written by 2Do) keeps it unchanged: the
card shows the field read-only and an edit is refused with `this task has alerts Twydo can't
edit`. Some captured scheduling edits (from-completion due/repeat changes, ended-series
completion, repeating checklists) still need a task with no alert or only the automatic one.

### Desktop reminders

The daemon raises a desktop notification for:

- **Each alert** of an open task, at the alert's time. A relative alert counts from the due
  value, as on the phone: 2Do keeps a task's start date in its own metadata and its `DTSTART`
  mirrors the due date. Only a task without 2Do metadata that has its own `DTSTART` counts an
  alert not marked related to the end from that start, and a task with no due value counts from
  its start. A date-only value counts from local midnight. An alert with no such value has no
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
checklist item (a child of a checklist). A project's children notify on their own. A start date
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

### Detached history reopening

Reopening a completed history task makes that occurrence open without recreating or
advancing its repeat. It keeps its UID and foreign RUID, dates, starts, alarms and
unrelated metadata; the original live series stays byte-identical. Only status,
completion fields and modification stamps change. Readable JSON history with the
captured inactive recurrence fields and no RRULE is required.

Reopening a flat history project or checklist reopens the parent and **every
completed child**, including children completed before the parent. Open and
cancelled children stay unchanged. This is one journal/undo step; queue, undo,
redo and crash recovery retain the family dependencies and refuse stale members.
The project behavior is directly observed in Plan 6 H7; checklist and unchanged
scheduling combinations are supported by exact preservation tests.

An individual detached history item remains refused, including under an open
history parent: the live-child H3 captures do not prove that separate operation.
Reopening history does not undo the original recurrence advancement. Use undo for
that; ended originals retaining RRULE use their separately bounded capability.

## Candidate parent membership

`tdo op reparent <uid> --list <existing-list-id> [--parent <parent-uid>]` explicitly
attaches one open plain leaf to a top-level project/checklist, or detaches it into
the given list when `--parent` is omitted. `--wait` uses the normal write queue.
The operation preserves parents and siblings, appends the new leaf rank, and is
one undo step. It excludes closed leaves/parents, parent-with-children relocation,
nesting and same-parent moves. Existing `move` remains a whole top-level/family
list relocation and does not bypass the single-item gate.

The shipping matrix refuses all three membership cases, including test mode.
Candidate matrices are used only in isolated synthetic tests. Project membership
preserves scheduling; checklist inbound and checklist outdent support only simple
date cleanup. See the [candidate evidence](reference/evidence.md)
for identity policy, exact exclusions and remaining verification.
