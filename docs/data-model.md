# Data model

Twydo stores active task data as standard iCalendar in a vdir; it has no separate task database.
The CalDAV server is authoritative after sync. See [tasks.md](tasks.md) for behavior and
[import.md](import.md) for the one-time move from a legacy account.

## The vdir

A vdir is kept in step with CalDAV by [vdirsyncer](https://vdirsyncer.pimutils.org/en/stable/vdir.html):

```text
<vdir>/
  <collection-id>/
    displayname
    color
    <uid>.ics          one VCALENDAR containing one VTODO
```

Collection ids are not list names. `displayname` and `color` are collection properties. New files
are named from their UID; existing filenames are preserved.

## Task properties

| Property | Meaning |
|---|---|
| `UID` | Task identity; newly created values are 32 lowercase hexadecimal digits and unique in the account |
| `SUMMARY`, `DESCRIPTION` | Title and notes; empty descriptions are omitted |
| `DUE` | Optional date or date-time due value |
| `DTSTART` | Optional start value; it shares the due's value type when both exist |
| `STATUS`, `COMPLETED`, `PERCENT-COMPLETE` | Open or completed state and completion time |
| `RELATED-TO;RELTYPE=PARENT` | Parent UID for a subtask |
| `RRULE` | Repeat rule |
| `X-TWYDO-REPEAT-FROM` | `COMPLETION` for completion-anchored repeats; absent means due/start anchored |
| `X-TWYDO-START-DAY` | Original day anchor needed to preserve monthly/yearly repeat semantics |
| `X-TWYDO-SERIES-DUE` | The due the series gives an occurrence whose due was moved on its own |
| `X-TWYDO-COPY-OF` | UID of the live repeating task represented by a completed copy |
| `X-TWYDO-ORDER` | Subtask order key |
| `VALARM` | Reminder; relative triggers written by Twydo are anchored to the end (due) |
| `CREATED`, `DTSTAMP`, `LAST-MODIFIED`, `SEQUENCE` | Creation and change stamps |

Twydo writes a Twydo `PRODID` and does not write 2Do properties. Unknown properties and
components are preserved byte for byte when a resource is edited. Unchanged files are not rewritten.
Only structural conditions that prevent safe interpretation or family operations make a task
read-only; unfamiliar properties alone do not.

## Dates and repeats

Date-only and date-time values remain typed. When due and start are both present, they have the
same value type and start must be strictly earlier than due. A start without a due is permitted.

A typed time is read in the configured `timezone`. A due that already has a time keeps its form
(floating, UTC or `TZID`), and the typed time is converted to it; so does a start without a due.
A start with a due takes the due's form. Clients of the daemon send times the same way.

- Typing the time that is shown keeps the stored value as it is, also inside a clock change.
  Moving a single occurrence back to the time its series date is shown as restores that date too.
- Any other typed time that a clock change skips in the configured zone is refused. One that comes
  twice means the first.
- A time in the second pass of a repeated hour in the stored `TZID` is refused: that form cannot
  express it.
- A due whose `TZID` names no known zone is read and written as local time. A start with a time in
  another form is refused next to such a due.
- A start typed without a time next to a timed due is midnight in the due's form, not in the
  configured zone.

The day a repeat counts from is the day in the stored form of the due (or of the start without a
due; of the series date when only this occurrence was moved). It can differ from the day shown;
the edit form's repeat preview then names it with its zone.

New relative alerts are due-relative. An existing relative alarm uses its named anchor
(`RELATED=END` for due, start otherwise). If that date is absent, Twydo uses the other date
and shows a warning. Without either date the relative alarm has no delivery time. An edit
that would leave a repeat or an alarm without its required date is refused.

Repeat rules use `RRULE`. A task advances on completion, using its due date as the anchor
when available and its start date otherwise. `X-TWYDO-REPEAT-FROM:COMPLETION` marks a
schedule based on when the task was completed. Monthly and yearly rules use
`X-TWYDO-START-DAY` when needed to remember a start day across shorter months.

| Example | `RRULE` |
| --- | --- |
| Monthly on the 15th | `FREQ=MONTHLY;BYMONTHDAY=15` |
| Monthly on the 29th or the last day of a shorter month | `FREQ=MONTHLY;BYMONTHDAY=28,29;BYSETPOS=-1` |
| Monthly on the 30th or the last day of a shorter month | `FREQ=MONTHLY;BYMONTHDAY=28,29,30;BYSETPOS=-1` |
| Last day of the month | `FREQ=MONTHLY;BYMONTHDAY=-1` |
| Last workday with the default work week | `FREQ=MONTHLY;BYDAY=MO,TU,WE,TH,FR;BYSETPOS=-1` |
| Second weekend day | `FREQ=MONTHLY;BYDAY=SA,SU;BYSETPOS=2` |
| Yearly on 29 February or 28 February in other years | `FREQ=YEARLY;BYMONTH=2;BYMONTHDAY=-1` |

A plain `BYMONTHDAY=29`, `30` or `31` found in an existing rule skips months without
that day. A plain monthly or yearly `after done` rule carries no fixed day.
`COUNT` and inclusive `UNTIL` end a series. `UNTIL` must match the anchor's date
type and use UTC for zoned date-times. See the [repeat design](superpowers/specs/2026-12-09-own-data-model-design.md#7-repeats)
for the supported rule shapes, start movement and DST behavior.

## A moved occurrence

When the due of one occurrence moves on its own ([tasks.md](tasks.md#moving-one-occurrence)), the
live task keeps the series date in one property, and the rule stays:

```
DUE;VALUE=DATE:20261228
RRULE:FREQ=MONTHLY;BYMONTHDAY=-1
X-TWYDO-SERIES-DUE;VALUE=DATE;X-TWYDO-FOR=20261228:20261231
```

The value is the due the series gives this occurrence, in the form (`VALUE`, `TZID`) that due had:
a date has `VALUE=DATE`, a time has no `VALUE`, and a time in a zone carries `TZID`.
`X-TWYDO-FOR` is the value of `DUE` it was written for. While the property counts, its value takes
the due's place as the rule's anchor, also for the form of `UNTIL`.

It counts only when there is exactly one, it parses, `X-TWYDO-FOR` equals the current `DUE` value,
the task has a supported rule, and a rule with a day selects the series date. It does not count
either with more than one `TZID` or `VALUE`, with a `TZID` on a UTC value, or with a `TZID` that
names no known time zone, unless `DUE` carries the same one or is a date without a time. Otherwise
it is ignored and never makes the task read-only, so a due moved by another app does not leave a wrong
series date in force. Twydo removes an ignored one when it next writes the due or the repeat, or
completes the task. A completed copy does not have it.

Two limits:

- Another app that changes only the time zone of `DUE`, or moves the due away and back, is not
  noticed.
- On a repeat with an end date, another app that changes the due from a date to a time, or back,
  can make the task read-only, because `UNTIL` no longer matches the due. This is so for any
  repeat, moved or not.

An older Twydo ignores the property, so upgrade every device before moving a single occurrence.

## Read-only resources

`tdo op check <uid>` reports the structural reason for a task marked read-only.
Reasons include 2Do metadata, recurrence overrides or extra recurrence dates, a missing
or duplicate UID, repeated singleton or Twydo properties, invalid dates or incompatible
start and due, unsupported status or repeat rules, and ambiguous or broken parent links.
Tasks with these properties can still appear in views and deliver reminders based on
the standard fields Twydo can read. A family write that needs an unwritable member is
refused. The details panel may show an unsupported repeat rule for a preserved 2Do task.
An unparseable file stays on disk and appears in the TUI's `:errors` panel.

## Families

A task may have one level of subtasks. A subtask is a full VTODO with its own optional due, start,
repeat, alerts, notes and status. `RELATED-TO;RELTYPE=PARENT` links it to its parent, and
`X-TWYDO-ORDER` sorts siblings. Nested subtasks are not supported. Completing all subtasks does
not complete their parent. A repeating completion creates a completed copy linked by
`X-TWYDO-COPY-OF`, then advances the live task and its family according to the repeat rule.

Lists, groups, default-list selection and local view settings live in config. Journal, undo, sync,
and conflict state live in the daemon state directory. Gateway pairing and push subscriptions
use the gateway state directory and are independent of task files.
