# Twydo's own data model (leaving 2Do compatibility): design

Date: 2026-12-09 · Status: approved 2026-12-24; shipped in 0.8.0; the expansion rules of
Today are replaced by the [predefined views design](2027-01-01-predefined-views-design.md)

This design ends Twydo's compatibility with 2Do. It describes the data model and behaviour
Twydo will have once it is no longer bound by 2Do's format, and how the user's data moves into
it. How the work is split into plans is decided after this design is approved.

Where this design and the [main design](2026-10-31-terminal-tasks-design.md) disagree, this one
wins. For cancelled tasks (§5, §7, §10) the
[cancel design](2026-12-28-cancel-tasks-design.md) takes precedence over this one. This design supersedes in particular: the anti-goal about damaging 2Do's data and the constraint that
the 2Do iPhone app keeps working (§2, §3), "Repeat rules vs the iPhone" and "Parent tasks" (§5),
the data model as 2Do writes it (§6), and the
[operation-contract design](2026-11-11-operation-evidence-design.md) as a whole. The main
design's notification delivery contract (§7) is unchanged and still binding.

## 1. Intent and why

The user now uses only Twydo: the TUI on several desktops and the phone web app through the
gateway on their NAS. 2Do is still connected to the CalDAV account but will be disconnected when
this is implemented.

Compatibility costs a lot and now returns nothing: every action without 2Do evidence needs a
phone round before Twydo may perform it, and some things the user needs are refused outright
because the 2Do iPhone app misreads them, most importantly **tasks repeating on the last day of
the month** (frequent for the user's sole-proprietorship (JDG) work such as invoicing).

The user is mostly happy with 2Do's ideas. The goal is not a different app but the same app
with fewer concepts and no borrowed limits:

- one kind of task, with subtasks, instead of choosing between a checklist and a project;
- due and start dates that are easy to reason about;
- every repeat pattern Twydo can express, usable.

Success: the user's data lives in a new account in the new format; every device and the phone
work against it; nothing was lost and every reminder fires when it did before; the last day of
the month repeats; and the compatibility machinery is gone from the code.

## 2. Goals, non-goals, anti-goals

**Goals**
- Standard iCalendar (`VTODO`) on the user's Synology NAS through CalDAV, with a few Twydo
  properties where the standard has nothing (§4).
- One task concept, with one level of subtasks (§5).
- Simple date rules: due drives reminders and grouping; start only brings a task into Today (§6).
- Every repeat pattern settable and completable, including last day of month, last weekday and
  Nth weekend day; monthly and yearly repeats remember their day (§7).
- A one-time import into a fresh account, leaving the old data untouched (§11).
- Removal of the 2Do compatibility machinery (§12).

**Non-goals**
- Any compatibility with 2Do, in either direction, after the import.
- Interoperability promises with other CalDAV apps (Apple Reminders, tasks.org). Standard
  properties make the data readable by them; nothing is tested against them.
- Subtasks of subtasks.
- Closing a parent automatically when its last subtask is done.
- A Scheduled view.
- Keeping a task's UID when it moves to another list.
- Tags, priorities, stars and the other non-goals of the main design (unchanged). The non-goal on
  tags was later replaced by the [tags design](2026-12-25-tags-design.md).

**Anti-goals**
- Losing data during the import, including completed history, notes, alerts and repeat rules.
- A reminder firing at a different instant after the import than before it.
- A missed reminder: unchanged from the main design and its notification contract.
- An app-private storage format.
- An older Twydo or 2Do writing into the new data.

## 3. Decisions made by the user

1. Break compatibility with 2Do. 2Do is disconnected once this is implemented.
2. Keep CalDAV on the Synology NAS as the store, in standard iCalendar.
3. Tasks with subtasks replace checklists and projects. Nesting is limited to two levels: a
   task and its subtasks.
4. A parent keeps its own final tick: completing every subtask does not close it.
5. Completing a parent with open subtasks asks first, then completes the parent **and every
   open subtask** (current behaviour).
6. Start date means "becomes relevant": from its start until done the task shows in Today, in
   the **In Progress** group unless it is due today or overdue (then in its due group, §6). It
   does not hide the task from lists or All.
7. When a monthly or yearly task repeats, its start moves by the **same calendar step** as its
   due (months or years), keeping its own day: start 1st, due last day stays 1st–last day every
   month (§7). This applies to repeats after done too.
8. Completing a repeating task keeps a completed copy of the task **and all its subtasks**
   (as now).
9. Lists stay as they are (colours, groups, order, visibility settings).
10. Moving a task to another list gives it a new UID, as today.
11. Migration approach **C**: a fresh account, an import into it, the old account kept untouched
    as an archive and rollback.

## 4. Storage format

One `.ics` file per task in a vdir, one folder per list, synced by vdirsyncer as now
([sync.md](../../sync.md)). Each file holds one `VCALENDAR` with one `VTODO`.

| Information | Representation |
|---|---|
| Identity | `UID` (32 lowercase hex digits for new tasks, as now), unique across the account |
| Title, notes | `SUMMARY`, `DESCRIPTION` (no empty `DESCRIPTION` is written) |
| Due | `DUE`, `VALUE=DATE` or a date-time |
| Start | `DTSTART`, with its standard meaning |
| Status | `STATUS` (`NEEDS-ACTION`, `COMPLETED`), `COMPLETED`, `PERCENT-COMPLETE` |
| Parent | `RELATED-TO;RELTYPE=PARENT:<parent UID>` on a subtask |
| Repeat | `RRULE` (§7) |
| Repeat from completion | `X-TWYDO-REPEAT-FROM:COMPLETION` (absent: from due date) |
| Completed copy of a repeat | `X-TWYDO-COPY-OF:<UID of the live task>` (§7) |
| Subtask order | `X-TWYDO-ORDER:<integer>` on subtasks, ascending |
| Alerts | `VALARM`; relative triggers Twydo writes are `RELATED=END` (relative to `DUE`) |
| Stamps | `CREATED`, `DTSTAMP`, `LAST-MODIFIED`, `SEQUENCE` |
| List name, colour | collection `displayname` and `calendar-color`, as now |

`PRODID` is Twydo's. No `X-2DOAPP-*` property is written. Unknown properties and components on
a task are preserved byte for byte on edits and do **not** make a task read-only; only the
structural cases of §10 do. Files Twydo does not change are not rewritten (the existing
preservation rule, minus everything 2Do-specific).

**Start and due rules.** RFC 5545 §3.8.2.3 requires `DUE` and `DTSTART` to share a value type and
`DUE` to be strictly later than `DTSTART`, for date values too. Twydo enforces:

| Situation | Result |
|---|---|
| due date-only, start date-only | stored as typed; start must be before due |
| due timed, start timed | stored as typed; start must be before due |
| due date-only, start given with a time | the time is dropped (start date-only); the UI says so |
| due timed, start given date-only | the start is stored as 00:00 in the due's zone and **shown as 00:00**; no hidden normalization |
| start on the same day as a date-only due, or at or after a timed due | refused on edit (the start would add nothing) |
| start, no due | `DTSTART` alone |
| due, no start | `DUE` alone |
| adding a due to a task with a start | the start is converted by the rows above; refused if it would end at or after the due |
| clearing the due | the start keeps its value and type |
| clearing the start | `DTSTART` removed; nothing else changes |

**Edits that would orphan a dependent are refused** as a whole, with a message naming what to
remove first: clearing the last date (due or start) of a repeating task, clearing the due of a
task with due-relative (`RELATED=END`) alerts, or clearing the start of a task with
start-relative alerts.

Time forms: a start always uses the due's form (floating, UTC or the same `TZID`); a start alone
keeps the form it was given. Converting a start to the due's form keeps the **same instant** (a
09:00 Europe/Warsaw start with a UTC due becomes 08:00Z in winter), never the same wall time; a
floating start with a zoned due is read in the configured `timezone`. Every conversion that
changes a written value (form change, time dropped) is reported to the user. A `VTIMEZONE`
supplied in the data is preserved; Twydo writes one for a `TZID` it introduces (new writer
work); an unknown `TZID` keeps today's behaviour (local time and a warning).

`UNTIL` follows RFC 5545 §3.3.10, with the task's anchor (its due, or its start when it has no
due) in the role of `DTSTART`: a date anchor takes a date `UNTIL`, compared as dates; a floating
anchor takes a floating `UNTIL`, compared as wall times; a UTC or `TZID` anchor takes a UTC
`UNTIL`, compared as instants. The end is inclusive. A pair that does not follow this (for
example a date `UNTIL` on a timed task, which the repeat input writes today) is converted when
Twydo writes the rule, keeping the end of the named day in the anchor's form, and refused when
read in data Twydo did not write (§10).

**Things outside task files** stay in Twydo's config (`[lists.<id>]`, `[[groups]]`,
`default_list`) and daemon state, as now. Both the TUI and the phone see them through the
daemon. Gateway pairing and push subscriptions live in the gateway's own state directory and
do not depend on the vdir.

## 5. Tasks and subtasks

- There is one kind of task. Any top-level task can have subtasks. A subtask is a full task: due,
  start, repeat, alerts and notes, all optional.
- A subtask cannot have subtasks. Operations that would create a third level (indenting a task
  that has subtasks, adding under a subtask, reparenting a parent) are refused with a reason.
- Any top-level task becomes a parent by adding its first subtask: `a` on a top-level task adds a
  subtask at the end of it, without today's "make it a checklist or project?" question; `o`/`O`
  keep inserting siblings of the selected row (on a subtask, a sibling subtask); indenting a
  task under another also works. The phone and `tdo op add --parent` do the same. There is no
  type control. A parent whose last subtask is deleted or moved out is an ordinary task again.
- Subtasks live in their parent's list. Their order is `X-TWYDO-ORDER`, then creation time, then
  UID. New subtasks append; `J`/`K` and `o`/`O` renumber siblings as the current ordering does.
  Completed copies (`X-TWYDO-COPY-OF`) are not siblings for ordering.
- **An undated subtask** is a step: it appears under its parent wherever the parent appears, and
  has no reminders (relative alerts need a due; an absolute alert on an undated subtask is
  allowed and fires).
- **A dated subtask** behaves as any task: its own row in date views when due or started, its
  own reminders. Under its expanded parent it also appears, as project items do today, and
  views deduplicate it as they do today.
- Completing every subtask does not complete the parent.
- Family operations act per member state, and refuse the whole operation before writing if a
  member they would change is read-only (§10):

  | Operation | Open subtask | Completed subtask | Exhausted repeating subtask (ended in place) | Cancelled subtask | Completed copy (`X-TWYDO-COPY-OF`) |
  |---|---|---|---|---|---|
  | Complete parent (after confirmation; `tdo op complete --all`) | completed | unchanged | unchanged | untouched | untouched |
  | Reopen parent | — | reopened | reopened (with its rule) | untouched | untouched |
  | Parent repeats (§7) | copied, stays open and shifts | copied, reopened and shifts | copied, stays completed | untouched | untouched |
  | Delete parent (asks if any open) | deleted | deleted | deleted | deleted | deleted |
  | Move parent | moves | moves | moves | moves | moves |

  Reopening a parent reopens every completed subtask, as today, including a repeating subtask
  whose series had ended (user decision, 2026-12-10): nothing records whether a subtask ended
  its own series or was closed by its parent, and both can be byte-identical. Undo restores
  exactly, so this applies only to a later reopen. "Exhausted repeating subtask" in the table
  means a completed subtask with an `RRULE`.
- Expansion: parents start collapsed; in Today and Next 3 Days a parent with undated subtasks
  starts expanded (the current checklist behaviour). Expanding in one view expands in all.
  (My call, carried over.)
- The TUI and app no longer show a type (`checklist`, `project`). A parent shows its subtask
  count, e.g. `[2/5]`, counting live subtasks only. (My call; exact display left to the builder.)

## 6. Dates and views

- **Due date**: when it must be done. Drives reminders, overdue state and date grouping.
- **Start date** (optional): when it becomes relevant. Its only effect on views is Today
  membership and the In Progress group.

| View | Shows |
|---|---|
| Today | open tasks that are overdue, due today, or started (one predicate, below). A task due today or overdue is in its due group whatever its start, including one starting later today; **In Progress** holds started tasks due later or undated |
| Next 3 Days | open, started-or-no-start tasks due today, tomorrow or the day after (unchanged: a task not yet started is left out, as the current code does) |
| All, a list | open tasks in the existing date groups, plus completed in the last 30 days under Done. **Future** keeps tasks due beyond the date groups but no longer holds not-yet-started tasks: those sit in their due group with a dim `starts <date>` hint; undated not-yet-started tasks sit under No due date with the hint |
| Done | completed tasks, newest first (unchanged) |

- The **Scheduled** view is removed from the TUI, CLI, protocol (`views.get`, `views.list`) and
  phone app. A phone with Scheduled saved as its last view lands on Today.
- The protocol's dashboard sections (`future` and the rest, [protocol.md](../../protocol.md))
  follow the same rule: `future` holds tasks due beyond the other sections only.
- **One Today predicate**, at instant *now*: open, in an eligible list, and (due date before
  today, or due today, or start ≤ *now*). The Today rows, the sidebar count, the dashboard, the
  app badge and the notifier's `TWYDO_TODAY_OPEN` all use it. Each eligible task counts once,
  whether it shows as its own row or under an expanded parent; expanding never changes a count.
- Sorting, list sort by `start`, Inbox capture and list visibility (`hidden`, `archived`,
  `show_in_*`) are unchanged.

## 7. Repeats

The due of a single occurrence can also move without changing the rule: see
[Changing the due of one occurrence](2026-12-23-due-only-this-one-design.md).

**Patterns.** Everything the repeat field accepts today becomes settable and completable: every
N days, weeks (with weekdays), months, years; Nth or last weekday; **last day of month**;
**last workday**; **Nth/last weekend day**; with `after done`, `until <date>` and `N times`.
The compatibility refusals disappear.

**Encodings** are plain RFC 5545; no `RSCALE`:

| Pattern | `RRULE` |
|---|---|
| monthly on day 1–28 | `FREQ=MONTHLY;BYMONTHDAY=<d>` |
| monthly on day 29 or 30, last day when shorter | `FREQ=MONTHLY;BYMONTHDAY=28,29;BYSETPOS=-1` / `BYMONTHDAY=28,29,30;BYSETPOS=-1` |
| monthly on day 31 = last day of month | `FREQ=MONTHLY;BYMONTHDAY=-1` |
| last workday | `FREQ=MONTHLY;BYDAY=MO,TU,WE,TH,FR;BYSETPOS=-1` (`work_days` from config) |
| Nth weekend day | `FREQ=MONTHLY;BYDAY=SA,SU;BYSETPOS=<n>` |
| yearly on a day | `FREQ=YEARLY;BYMONTH=<m>;BYMONTHDAY=<d>` |
| yearly on 29 February, 28th otherwise | `FREQ=YEARLY;BYMONTH=2;BYMONTHDAY=-1` |

A plain `BYMONTHDAY=30` or `31` found in data keeps its standard meaning (months without that day
are skipped); Twydo never reinterprets it.

**Remembering the day.** A monthly task on the 31st goes 31 Jan → 28 Feb → 31 Mar; on the 30th,
30 Jan → 28 Feb (29 in leap years) → 30 Mar; a yearly task on 29 February goes to 28 February and
back to the 29th in leap years. The day lives in the rule, so it survives the live task moving.

**Anchor** (approved by the user). RFC 5545 anchors a rule on `DTSTART`: the rule generates start
dates, `DTSTART` should be one of them (otherwise the result is undefined, errata 5920), and
`DUE` keeps its distance from the start. A rule part the rule leaves out (the day of a monthly
repeat, the weekday of a weekly one, the phase of an interval) comes from the anchor. A `VTODO`
with `RRULE` and no `DTSTART` is not clearly defined; common practice (Mozilla, tasks.org with
Nextcloud/Radicale) anchors on `DUE`.

Twydo, like 2Do and Apple, moves the live task forward on each completion, so the anchor moves
too. That is Twydo's completion policy, not RFC expansion: Twydo never expands a series from the
original `DTSTART`. To keep the day, Twydo writes it into every rule counted from the due date
(table above); the anchor then supplies only what the rule cannot say (the weekday of a plain
weekly repeat, the phase of every N days). A plain repeat **after done** keeps no day in its rule
(below), so the two intents stay distinct on disk.

**Supported shapes.** The new model executes exactly these rule shapes (each with optional
`INTERVAL` 1–1000, `COUNT` or `UNTIL`, and `WKST=MO`); every other `RRULE` is read-only (§10):

| Shape | `RRULE` |
|---|---|
| every N days | `FREQ=DAILY` |
| every N weeks | `FREQ=WEEKLY` |
| weekday set | `FREQ=WEEKLY;BYDAY=<days without ordinals>` |
| every N months, no day (after done only) | `FREQ=MONTHLY` |
| month day | `FREQ=MONTHLY;BYMONTHDAY=<1–28>`, the clamp sets `28,29;BYSETPOS=-1` and `28,29,30;BYSETPOS=-1`, `BYMONTHDAY=-1`, or a plain `BYMONTHDAY=29/30/31` from other data (skips short months) |
| Nth or last weekday | `FREQ=MONTHLY;BYDAY=<n><day>`, n 1–5 or -1 |
| Nth or last day of a weekday set | `FREQ=MONTHLY;BYDAY=<days without ordinals>;BYSETPOS=<n>`, n 1–5 or -1 (last workday, Nth weekend day) |
| every N years, no day (after done only) | `FREQ=YEARLY` |
| yearly date | `FREQ=YEARLY;BYMONTH=<m>;BYMONTHDAY=<d>`, d a day month m always has, or `BYMONTH=2;BYMONTHDAY=-1` |

Every shape selects a fixed, known set of dates in each period, so no general RFC expand/limit
engine is needed, and `BYSETPOS` stays within the existing `i8`.

**Next occurrence.** The anchor's period (day, ISO week from Monday, month or year) is period 0;
the candidate periods are 0, *interval*, 2×*interval*, …; the search starts at the first
candidate period that contains or follows the current date (found by arithmetic, not by
stepping). The next occurrence is the first selected date strictly after the current date. A
period with no selected date (no fifth Tuesday) is skipped by another interval. The month and
weekday pattern of the Gregorian calendar repeats every 400 years, so a shape that selects
nothing in 400 years of candidate periods never happens; that is an error, never mistaken for an
ended series. Only a 5th-weekday or `BYSETPOS=5` shape can skip periods at all.

All dates are civil dates **in the stored value's own frame**: a UTC value's UTC date, a `TZID`
value's wall date in that zone, a floating or date value as written. The configured `timezone`
is never used to pick the day.

**Times and DST.** An occurrence keeps its time of day. RFC 5545 §3.3.10 says a generated
instance whose local time does not exist is ignored and not counted; Twydo deliberately keeps it,
read with the offset before the gap (§3.3.5: 02:30 on Warsaw's spring-forward day is 01:30Z),
because skipping an obligation is the anti-goal. An ambiguous autumn time is the first of the two
(02:30 on Warsaw's fall-back day is 00:30Z). It counts towards `COUNT` like any occurrence.

| Case | RFC 5545 | Twydo |
|---|---|---|
| Due only | undefined; common practice anchors on `DUE` | the next due is the first date matching the rule after the current due |
| Start and due, start matches the rule | the rule generates starts; the due keeps its distance | the next due comes from the rule; the start moves by the start rule below (this can differ from RFC: Mon/Thu rule, start Monday, due Wednesday gives due Thursday, where RFC's next start is Thursday) |
| Start only | anchors on `DTSTART` | the next start is the first date matching the rule after the current start |
| Start and due, start does not match the rule (e.g. last-day rule, start on the 1st) | undefined | the rule applies to the due; the start moves by the start rule below |

**How the start moves** (user decision). With a due, the start moves by the same **calendar step**
as the due: for monthly rules the signed number of months between the old and new due's
year-month, for yearly rules the signed number of years, applied to the start's own day, which
is clamped to the last day of a shorter month and restored afterwards (the start's day is the day
of its value when the rule was set or the start was last edited; Twydo keeps it in
`X-TWYDO-START-DAY:<d>` only for monthly and yearly rules and only when it differs from the
current start day). For daily and weekly rules, the start moves by the same number of days as
the due. Times of day are kept. The start is compared with the new due **with their times** (a
09:00 start and a 17:00 due on the same day are fine); only a start that would be at or after
the new due moves to the day before the due, keeping its time.

| Rule | Start → Due, then repeats |
|---|---|
| last day of month, start 1st | Jan 1 → Jan 31; Feb 1 → Feb 28; Mar 1 → Mar 31; Apr 1 → Apr 30 |
| monthly on 10th, start 1st | Jan 1 → Jan 10; Feb 1 → Feb 10; Mar 1 → Mar 10 |
| monthly on 31st clamped, start 30th | Jan 30 → Jan 31; Feb 27 (moved before due) → Feb 28; Mar 30 → Mar 31 |
| weekly on Friday, start Wednesday | Wed → Fri, next Wed → next Fri |
| yearly after done, start 1 Mar, due 10 Mar 2027, completed 10 May | due 10 May 2028 (one year from completion), start 1 Mar 2028 (one year) |

**After done.** The completion date's period is period 0 and the target is period *interval*.
A plain rule (`FREQ=DAILY`/`WEEKLY`/`MONTHLY`/`YEARLY` with no `BY` part) gives the completion
date moved by the interval, a month end clamping (completed Jan 31, monthly → Feb 28). Any other
supported shape gives the first selected date in the target period, skipping by another interval
if it has none: every 2 months on the 2nd Tuesday, completed Wednesday 20 Jan, gives 9 Mar. The
completion date is the local calendar day of the completion in the configured `timezone`. The
start moves by the **same calendar step** as the due (user decision), as above.

**Writing the day.** Applied when a rule is set (the repeat field never names a day; the day
comes from the due) and when the due of a repeating task is edited. First matching row wins:

| # | Rule | Counted from | Result |
|---|---|---|---|
| 1 | a selector the user chose in the repeat field (`last day`, `2nd tue`, last workday, Nth weekend day, a weekday set) while setting the rule | either | kept; refused if it does not select the due |
| 2 | `FREQ=MONTHLY` with no `BY` part, or a Twydo month-day encoding (`BYMONTHDAY=1–28`, the clamp sets, `BYMONTHDAY=-1`) | due | the due's day as a month-day encoding: 1–28 → `BYMONTHDAY=<d>`, 29 → `28,29;BYSETPOS=-1`, 30 → `28,29,30;BYSETPOS=-1`, 31 → `-1`. "Last day" and "31st" are the same stored rule, so editing the due of either to the 15th gives the 15th |
| 3 | `FREQ=YEARLY` with no `BY` part, or a yearly date | due | the due's month and day: `BYMONTH=<m>;BYMONTHDAY=<d>` exactly (30 August stays 30), except 29 February → `BYMONTH=2;BYMONTHDAY=-1` |
| 4 | `FREQ=MONTHLY`/`YEARLY` with no `BY` part | completion | unchanged (no day written) |
| 5 | any other supported shape (weekday selectors, a month-day encoding or yearly date after done, a plain `BYMONTHDAY=29/30/31`) | either | kept; refused if it does not select the due |
| 6 | `FREQ=DAILY`, `FREQ=WEEKLY` without `BYDAY` | either | unchanged |

For a start-only task the start plays the due's role.

**Engine.** The new-model engine is a new module (`recur`), beside the 2Do-shaped `next_due` that
production keeps using until the switch; it is not built into `model/repeat.rs`, so the legacy
path cannot change by accident. It implements the supported shapes only; anything else is
unsupported, never guessed. Before keeping it hand-rolled, the plan compares it with an
established implementation (the `rrule` crate) on leap years, missing fifth weekdays, intervals,
`COUNT`/`UNTIL`, and with explicit expectations for the DST policy above; if the crate is the
safer choice, it becomes a runtime dependency. Either way those cases become tests.

**Completing a repeating task** (copy and advance, as now):
- a completed copy of the task: new UID, no `RRULE`, no `X-TWYDO-REPEAT-FROM`,
  `X-TWYDO-COPY-OF:<live UID>`;
- a completed copy of **every live subtask** (not of existing copies, not of cancelled
  subtasks), parented to the task's copy, each with `X-TWYDO-COPY-OF:<live subtask UID>`, keeping
  its completion time if it was done, otherwise completed at the parent's completion time;
- the live task moves to its next occurrence (due by the rule, start by the start rule); its
  relative alerts move with it; `COUNT` goes down by one;
- live subtasks follow the §5 table: open and completed ones are open afterwards, and dated ones
  move by the same calendar step as the parent; an exhausted repeating subtask stays completed;
- when the series ends (`COUNT=1`, or the next due is after `UNTIL`), there is no copy: the
  task and its open subtasks are completed in place.

**A repeating subtask** advances on its own completion. Its completed copy has
`X-TWYDO-COPY-OF:<live subtask UID>`, is parented to the live parent, and **stays there for
good**: a later completion of the parent neither copies it again nor moves it. Copies are never
reopened, renumbered or shifted by a family operation. (My call: moving these copies under the
parent's copy would split history across lists on a move and race between two desktops.)

Worked example: monthly parent P with a weekly subtask S.
1. S completed twice: copies S′1, S′2 (`COPY-OF:S`) under P; S live, advanced twice.
2. P completed: copy P′1 (`COPY-OF:P`) with S″ (`COPY-OF:S`) under P′1; P advances; S reopens
   and shifts by P's calendar step; S′1 and S′2 stay under P.
3. P completed again: P′2 with S‴; nothing else changes.
4. Undo of step 3 removes P′2 and S‴ and restores P and S exactly; undo of step 2 likewise.
5. Deleting P (after confirmation) deletes S, S′1 and S′2; P′1, P′2 and their children stay,
   since they are P's history, not its members.

**Reopening.** Reopening a completed copy removes its `X-TWYDO-COPY-OF`, so it becomes an
ordinary task (no repeat) where it is: a top-level task, or a live subtask of the parent it sits
under. Reopening a series completed in place reopens it with its rule. Undo/redo restore
exactly, as now. Retired-list restore keeps copies with their series, using `X-TWYDO-COPY-OF`
where it uses `RUID` today.

**Cancelled** (`STATUS:CANCELLED`) tasks are read, shown as today, and read-only (§10).

## 8. Reminders

Unchanged from the [notifier design](2026-11-14-notifier-design.md) and the main design's
delivery contract: each alert at its time, each timed due at its time, the morning digest,
catch-up after downtime (`catch_up_hours`), retry, coalescing of same-instant triggers,
suppression while a completion is pending, and no reminders from hidden or archived lists.

Changes:
- 2Do's automatic at-due-time alert (`X-2DOAPP-ISAUTO`) is no longer created: the due time
  already notifies. The import removes those automatic alerts (§11).
- Relative alerts Twydo writes use `RELATED=END` (relative to the due), so a real start date never
  moves an alert. A relative alert without `RELATED=END` counts from `DTSTART` as RFC 5545 says;
  Twydo only writes those if a future feature asks for start-relative alerts.

## 9. Lists, moving and deleting

- Lists keep names, colours, groups, order and settings, as now.
- **Moving a top-level task** to another list works as today: it gets a new UID in the
  destination, all its members (live subtasks, their copies, cancelled subtasks) move with it and
  are relinked to the new UID (`RELATED-TO`), and the source files are removed, in one journal
  entry. Every member gets a new UID too; within the moved set, every `RELATED-TO` and
  `X-TWYDO-COPY-OF` that names a moved UID is rewritten to its new UID (a subtask copy S′ follows
  its subtask S). Its own earlier copies (top-level `X-TWYDO-COPY-OF` history) stay where they are;
  links from outside the moved set to a moved UID are left as they are, as today ("foreign series
  links").
- **Moving a subtask alone** makes it a top-level task in the destination with a new UID. Its
  completed copies stay under the old parent as history. (My call.)
- **Deleting** follows the §5 table, asking first when any member is open. Undo as now.

## 10. What happens to unexpected data

One rule: anything the model does not describe is **shown, marked, and read-only** with a reason,
and never rewritten. This covers:
- a task carrying `X-2DOAPP-METADATA` (for example from 2Do connected to the wrong account),
  marked `2Do format`;
- `STATUS:IN-PROCESS` or `CANCELLED`, `RECURRENCE-ID` overrides (RFC 4791 §4.1 allows a master and
  overrides in one resource; they stay together), `RDATE`, `EXDATE`;
- more than one parent link, a parent cycle, a missing parent (shown top-level), a third level
  (shown as a child of the top task);
- a UID that appears in more than one resource of the account (CalDAV allows it across
  collections; Twydo requires it unique): every copy is read-only and none is used as a parent;
- an `RRULE` outside the §7 subset, or an `UNTIL` whose form does not match its anchor;
- unparseable files, listed under `:errors` as now.

Unknown properties alone (an `X-` property from another app) do not make a task read-only (§4).

Read-only means: no edit, complete, move, reparent or delete from the UI or `tdo op`; the reason is
shown on the card and returned by `tdo op check`. A family operation that would change a
read-only member is refused as a whole before writing (§5), with one exception the §5 table
states: a **cancelled** subtask moves and is deleted with its parent, and that relink or delete
is the only write Twydo makes to it. Deleting the file by hand or fixing
it in another tool is the way out. Forms validate the §4 date rules before saving; stale saves
behave as now (`… changed on disk; reload and try again`). The phone's `display` role stays
read-only.

One more exception, decided by the user on 2026-12-27: `tdo backup restore --replace-damaged` may replace
a read-only task, or a file that cannot be read, with the version from a backup, when that version is
editable ([task backups design](2026-12-27-task-backups-design.md), section 8). No other write may.

Read-only tasks still drive reminders from their standard properties (`DUE`, `DTSTART`,
`VALARM`), read by the new reader; this does not need the 2Do reader, so it survives §12.

There is no format marker (my call). Old versions are kept out of the new data by the separate
account (§11): an old Twydo or 2Do only reaches it if configured for it by hand, and an already
released binary could not honour a marker anyway.

## 11. Migration: import into a fresh account

**Preparation** (by the user, documented in the rollout):
- a new Synology user (or account) with an empty calendar space, and its CalDAV URL, username
  and password command;
- a version of Twydo that includes `tdo import`, installed on one desktop.

**Freezing the source** is required, and its order matters:
1. Disconnect 2Do on the phone after it has synced.
2. Stop the gateway on the NAS first, so no phone edit can arrive after the final sync; close
   every TUI.
3. On every device, including the NAS: let queued writes drain and a final sync finish, checked
   with `tdo status --freeze-check` (new, in the release that ships `tdo import`; it reports the
   daemon's queue depth from `status.get`, unfinished journal entries and unresolved conflicts,
   and exits non-zero unless all are zero and a sync has finished after the last write), then
   stop its daemon. The import's dry run runs the same check for the desktop it runs on; the
   user confirms the other devices.
4. Make the old account read-only in Synology.
5. **Snapshot from the server**: `tdo import` downloads the frozen old account into a fresh
   snapshot directory itself (Twydo's own CalDAV client, listing and GET only), after step 4. The
   import reads only this snapshot, never a device's vdir, so every upload made before the freeze
   is in it. The user also copies each device's old config and state directory beside it, for
   rollback.

**`tdo import --snapshot <dir> --old-config <path> [--dry-run] [--accept-quarantine <key>…]`** runs
in its own process for the new account and a new, empty vdir, holding the new vdir's daemon lock
for the whole run: no daemon (so no client, sync or notifier) can run for the new account
meanwhile, and a daemon started normally while an import is unfinished refuses to start. It is a
single-use tool: rerunning the same command resumes an interrupted import. The import writes only
to the server; the local vdir stays empty and is filled by the first normal sync after the user has
applied the printed list config and started the daemon. Reminders due while every daemon was stopped are delivered by
the normal catch-up (`catch_up_hours`) after that restart; the rollout keeps the whole switch
well inside that window, and a migration that fails and would outlast it is rolled back (below)
so the old notifier resumes. The switch must also finish before the next daily digest is due
(the digest is considered only for the current local day).

1. **Check** (new import): this desktop's old daemon is stopped and frozen; the snapshot is
   complete (every collection and resource the server lists is present, and the listing did not
   change while downloading); the new account is a different account and has no VTODO resources;
   collections that already exist there are recorded by href and left alone. (Resume): the
   manifest's snapshot hash and account binding match. Otherwise refuse.
2. **Classify** every source resource before converting, into exactly one class, first match
   wins:
   1. **quarantined**: unparseable; a UID used by more than one resource anywhere in the
      snapshot (all of them: same collection would fail `no-uid-conflict`, and Twydo requires
      account-wide uniqueness); or anything else the server would reject that the conversion
      rules cannot fix. Quarantined files keep their original bytes in a quarantine directory
      next to the manifest and are not uploaded, so they cannot stall sync;
   2. **preserved read-only**: a master with `RECURRENCE-ID` overrides, `RDATE`/`EXDATE`,
      `STATUS:IN-PROCESS`/`CANCELLED`, a checklist item carrying its own `RRULE`, or a task the
      conversion cannot map exactly (below). Its bytes are uploaded unchanged, 2Do metadata
      included, and it is read-only in the new account (§10);
   3. **converted**: everything else.

   The 2Do metadata that §10 calls read-only **in the new account** is the input format here:
   it does not by itself put a source task in class 2. Before the old notifier is retired, the
   user must accept every quarantined resource that carried a reminder (`--accept-quarantine
   <uid>…`, after recreating the obligation by hand if wanted); the import does not finish
   otherwise.
3. **Convert** each representable task:
   - `StartDate` metadata → `DTSTART`; 2Do's `DTSTART` copy of `DUE` is dropped;
   - **alerts**: each trigger is classified by the effective anchor the current reader uses
     (`model/task.rs::alert_anchor`). A trigger anchored on 2Do's mirrored `DTSTART` is rewritten
     with `RELATED=END` and the same offset (the A1 capture's `-PT30M` becomes
     `TRIGGER;RELATED=END:-PT30M`); triggers already relative to the due, absolute triggers and
     genuinely start-relative ones (a task without 2Do metadata and with its own `DTSTART`) are
     kept. A 2Do automatic alarm (`X-2DOAPP-ISAUTO:1`) is removed **only** when its offset is
     zero, the due is timed, and the due-time notification fires at the same instant; any other
     automatic alarm is kept as an ordinary alert;
   - **checklist items**: every item loses its dates and alerts, whether or not they match the
     checklist's: 2Do neither showed nor fired them, and the current notifier does not deliver
     them (`remind.rs::eligible`), so this keeps reminders as they were. The removed values are
     listed per item in the report and remain in the snapshot;
   - `RecurrenceFrom` = completion → `X-TWYDO-REPEAT-FROM:COMPLETION`;
   - **repeats**: the legacy rule's actual shape is detected. An explicit selector (`BYMONTHDAY`,
     `BYDAY`, `BYSETPOS`) and its ending are kept as they are. A 2Do monthly or yearly rule with
     no explicit day (the day came from the due, and 2Do clamps) and counted **from the due**
     gets its day written in from the **current** due (a plain after-done rule stays without a
     day, §7): day 29–31 and 29 February become the §7 clamped encodings, other days
     plain `BYMONTHDAY`. A series that already drifted to the 28th stays on the 28th: the
     original day cannot be recovered without evidence, and the report lists monthly tasks on
     the 28th so the user can correct any by hand;
   - `DisplayOrder` → `X-TWYDO-ORDER`;
   - **series identity**: `RUID` is resolved to the live task's CalDAV UID with the current
     reader's rules (a live task's `RUID` can differ from its UID after a phone conversion); a
     completed copy gets `X-TWYDO-COPY-OF` with that UID; a copy that was reopened before the
     import becomes an ordinary task;
   - `TaskType`, `parentuid`, `uid` and every other `X-2DOAPP-*` property dropped; family links
     rebuilt from the resolved parent identity as `RELATED-TO;RELTYPE=PARENT`;
   - three-level families flattened: a grandchild becomes a child of the top task, after the
     other children, in its previous relative order; it follows the checklist-item rule if its
     middle parent was a checklist;
   - start/due combinations brought within §4, keeping instants; a start at or after the due is
     dropped;
   - `UID`, `SUMMARY`, `DESCRIPTION`, `STATUS`, `CREATED`, `COMPLETED` and every other standard or
     unknown property kept byte for byte.
4. **Verify before writing.** Every source resource has exactly one recorded outcome
   (converted, preserved read-only, or quarantined). For each converted task, every field no
   conversion rule names is compared byte for byte (title, notes, status, timestamps, unknown
   properties). Computed values are compared old against new, with the old side computed by the
   **legacy code** (today's reader, `next_due`, views and notifier planner, kept for the importer,
   §12) and the list eligibility (`hidden`, `archived`, `show_in_*`) taken from `--old-config`:
   - **scheduled deliveries**: the reminder instants of the data as it stands (alerts, timed
     dues, digest membership) over the next two years, after coalescing, including DST
     transitions and nominal (`-P1D`) versus elapsed (`-PT24H`) durations. These must be equal,
     except a removed zero-offset automatic alarm whose instant the due still delivers, and the
     checklist-item alerts removed by rule. A scheduled instant that goes missing for any other
     reason stops the import;
   - **projections**: the next three occurrences of each repeat, as if completed on each due
     date (from completion rules: completed on the due date), with their reminder instants;
   - Today and Next 3 Days membership for the next 60 days; family membership and order.

   Differences in projections, views and families are allowed only per task and per field, each
   with its old and new value and the fields that follow from it, and only from this closed list:
   - checklist-item dates removed (and their view memberships);
   - a dropped invalid start (and its effect on Today);
   - a task on day 29–31 or 29 February whose projected occurrences now return to that day (and
     their projected reminders);
   - a task with a future start now shown in its list's due group, and a task starting later
     today now in Today because it is due today (§6);
   - a flattened grandchild's new parent;
   - a 2Do monthly task already drifted to the 28th, listed for the user (no change made).

   Any other difference stops the import. For a read-only task the original bytes are compared
   and the semantic checks that could not run are listed. The dry run prints every difference.
5. **Write**, after recording the plan in the **manifest** under the new state directory: the
   snapshot hash, both accounts, per list the new collection id (Twydo chooses it) and href, per
   task the destination href and its bytes. Every server write is create-only: `MKCALENDAR` on an
   href that does not exist, and `PUT` with `If-None-Match: *`. On a rerun each step is checked
   against the server first: absent is created, identical is done, anything else stops the
   import. Unrelated resources and collections are never touched; an empty default calendar in
   the new account is left as it is and named in the report.
6. **Reconcile** against a fresh download from the server: every task present once, and every
   value compared in step 4 equal to the converted one. Differences are reported and the import
   stays unfinished (and a normal daemon start keeps refusing).
7. **Report**: counts per list; quarantined and read-only resources with their reminders;
   flattened families; checklist-item values removed; monthly tasks on the 28th; every expected
   difference.
8. **Print** the config changes for the user to apply by hand: the `[lists.<id>]` tables,
   `[[groups]]` and `default_list` with old collection ids replaced by new ones. Twydo does not
   edit the config (the user's production config is managed in dotfiles).

`--dry-run` runs the snapshot download and steps 1–4 and 7 without writing anything else, and
prints the config changes with lists named instead of ids; it keeps no snapshot.

**Rollout**
1. Freeze the source (above).
2. `tdo import --dry-run`; read the report; `tdo import`.
3. Apply the printed list config; start the daemon normally (its first sync downloads the
   imported tasks; the notifier waits for that sync as it does after any start).
4. On each other device: install the new version, switch `[sync]` and `vdir` to the new account,
   apply the list config, start the daemon. Do all devices in one sitting.
5. Start the gateway on the NAS and check the phone app. Pairing and push subscriptions survive
   (gateway state is separate and the origin is unchanged); check with `tdo notify test` and one
   push.
6. Keep the old account, the snapshot, the quarantine, the previous `tdo` binary and the old
   configs and state as the archive; delete them when the user chooses.

**Rollback**: install the previous `tdo` binary, restore the old configs and state, make the old
account writable again, start the daemons. Changes made in the new account are not carried back.

**Daemon state.** A new vdir has a new state directory: fresh journal, sync status and conflict
store. Reminder delivery state starts empty, so reminders within `catch_up_hours` before the
switch may fire again; this is acceptable (the contract prefers a duplicate to a loss).

## 12. Removed

- The compatibility matrix (`compat/`, `compat.rs`), the gates (`gate/`), `[writes] mode`,
  `tdo check` permission reports, `tdo op check`'s compatibility verdicts and the hidden
  `--matrix` hooks; refusals that exist only because of 2Do. `tdo op check` stays for the §10
  read-only reasons.
- 2Do metadata writing and byte-preserving metadata editing (`model/meta_edit.rs`), and the 2Do
  start, order, type and `RUID` handling (replaced by §4).
- The Scheduled view.
- Docs: [compatibility.md](../../compatibility.md) and the evidence guide are retired;
  [data-model.md](../../data-model.md), [tasks.md](../../tasks.md), [tui.md](../../tui.md),
  [config.md](../../config.md), [protocol.md](../../protocol.md),
  [gateway.md](../../gateway.md) and `AGENTS.md` are rewritten for the new model.
  `docs/reference/2do/` stays as history.
- What the importer needs stays as long as `tdo import` exists, moved under one legacy module the
  importer owns: the 2Do reader (`model/meta.rs` and the legacy `@key:value` form), the legacy
  semantics the §11 comparison computes the old side with (`next_due`, the legacy view
  eligibility, the legacy notifier planning), and the synthetic legacy fixtures (`fixtures/`) as
  the import's test inputs. All of it is removed in a later release, together with `tdo import`.
  Read-only tasks imported with 2Do properties keep working without it (§10).

**Tests kept or added**: importer tests over the synthetic legacy fixtures, including the A1
alert capture (an edited automatic alarm), the M31 capture (the 31st drifting to the 28th), the
RUID capture (a live `RUID` differing from its UID), checklist items with copied and differing
dates, families, history copies and rules; a two-desktop freeze sequence where the second
desktop uploads last; an interrupted import resumed after each step; the write queue, conflicts,
undo/redo, interrupted family operations, retired-list restore and reminders, all on the new
format; the §7 P/S worked example; and simultaneous completion of one repeating task on two
desktops. Where both advance it identically, today's known limit ([sync.md](../../sync.md))
holds: one advance, two copies, nothing lost. Where they differ (an after-done task completed on
different days), vdirsyncer reports a conflict, both versions are kept in the conflict store,
the task shows its warning, and reminders from both versions keep firing, as the main design's
conflict contract requires.

This is a breaking release (minor version bump before 1.0) and a new protocol generation. The
phone app is embedded in the `tdo` binary that runs the gateway, so it updates with the NAS; the
existing generation-mismatch error covers a phone page left open across the upgrade. No
compatibility window.

## 13. Server check (needs the user's approval)

One bounded round against the real Synology server, on test lists in the new account, with a
release candidate build, **before the breaking release is published** (as `AGENTS.md` requires
for the list client) and before the import:
- a task with `DTSTART` and `DUE`, `X-TWYDO-*` properties, `RELATED=END` alerts and each §7
  `RRULE` encoding round-trips unchanged;
- the existing list-client server check from the main design (create, rename, recolour,
  preview deletion, delete, discover).

## 14. Left to the builder

- Splitting the work into plans and their order (to be agreed with the user).
- Exact TUI/app wording and the parent's subtask-count display.
- Internal restructuring of `twydo-core` once the gates go.
- How the import's report and manifest are laid out.
- Whether the repeat engine stays hand-rolled or moves to the `rrule` crate, after the §7
  comparison. Decided: it stays hand-rolled (`recur.rs`). It agreed with the crate on every compared
  occurrence (`tests/recur_differential.rs`), and Twydo's DST and off-rule policies deliberately
  differ from the crate's, so `rrule` is only a dev-dependency.
- Alarm durations: the alarm model keeps nominal days (`-P1D`) apart from elapsed hours
  (`-PT24H`) so DST behaves as RFC 5545 §3.3.6 says; the 2Do-era parser collapsed both.
