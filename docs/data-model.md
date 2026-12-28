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
| `STATUS`, `COMPLETED`, `PERCENT-COMPLETE` | Open, completed or cancelled state and completion time |
| `X-TWYDO-CANCELLED` | When the task was [cancelled](#cancelled-tasks), in UTC |
| `RELATED-TO;RELTYPE=PARENT` | Parent UID for a subtask |
| `RRULE` | Repeat rule |
| `CATEGORIES` | [Tags](#tags), on one or several lines |
| `X-TWYDO-REPEAT-FROM` | `COMPLETION` for completion-anchored repeats; absent means due/start anchored |
| `X-TWYDO-START-DAY` | Original day anchor needed to preserve monthly/yearly repeat semantics |
| `X-TWYDO-SERIES-DUE` | The due the series gives an occurrence whose due was moved on its own |
| `X-TWYDO-COPY-OF` | UID of the live repeating task represented by a completed or cancelled copy |
| `X-TWYDO-ORDER` | Subtask order key |
| `X-TWYDO-FIELD` | A [custom field](#custom-fields), one property per field |
| `X-TWYDO-OCCURRENCE` | Tells one [occurrence](#custom-fields) of a repeating task from the next |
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

## Custom fields

A task may carry fields with a name and a value ([tasks.md](tasks.md#custom-fields)). Each is one
property, in the order shown, and a task that has repeated also has a stamp:

```
X-TWYDO-FIELD;X-NAME=Supplier;X-PER=SERIES:billing@supplier.example
X-TWYDO-FIELD;X-NAME=Amount;X-PER=OCCURRENCE:214.50 PLN
X-TWYDO-OCCURRENCE:5aae6b3e8744417c8bbe0488fb83dce5
```

`X-PER` is the kind: `SERIES` ("every time") or `OCCURRENCE` ("this time"). The value is escaped
iCalendar TEXT of one line, without control characters and at most 500 characters; it may be empty.
A name has 1 to 30 characters after trimming, without control characters or `"` `:` `;` `,` `=`.
Names are unique in a task, ignoring case. A task has at most 20 fields; more, written by another
program, are all read and shown, and none can be added. Limits count characters of the decoded text.
An edit changes only the field it names. Other fields keep their bytes, and a rewritten line keeps
its unknown parameters, which may be quoted differently.

**The stamp.** When a repeating task advances, or a subtask moves on with its repeating parent, the
live task gets a new `X-TWYDO-OCCURRENCE`, also when it has no fields. It is the first 32 lowercase
hex digits of SHA-256 over these lines, joined with newlines:

1. the UID;
2. the previous stamp, or empty;
3. the raw date the series gives the occurrence being left (`X-TWYDO-SERIES-DUE` when it counts,
   else `DUE`, else `DTSTART`, else empty);
4. the raw date of the occurrence being entered (the live task's `DUE` after the advance, else
   `DTSTART`, else empty);
5. for a subtask that advances with its parent, the parent's new stamp, else empty.

So every occurrence has its own stamp, also when the due stays the same. Two devices that reach the
same next occurrence write the same one; completions on different days that give different next
occurrences give different stamps, also for undated subtasks. The completed copy keeps the stamp it
had. A task that has never advanced has none.

**Unclear fields** come from other programs. They never make a task read-only or stop a completion:

| Reason | When |
|---|---|
| kind unknown | `X-PER` is missing, unknown or given twice |
| name not valid | `X-NAME` is missing, given twice or outside the limits |
| name used twice | two fields have one name, ignoring case |
| value not valid | the value is too long or has control characters |

The value of a field whose kind is unknown is never shown, on screen, over the socket or in an
export, and completing leaves the field as it is. A field with a clear kind follows its kind on
completion, whatever else is wrong with it. An unclear field is removed on the
[edit card](tui.md#custom-fields), not by name.

**Update every machine first.** Run this version of `tdo` on every machine that shares the tasks
before you add any field, and let queued changes finish before you update a machine. An older `tdo`
treats a task with two or more fields as read-only: it cannot be edited or completed there. A task
with one field it does complete, but it does not know the kinds: the old value stays on the next
occurrence and the stamp does not change, so an old amount looks current and a late edit is not
refused. Devices share only the files, so nothing can prevent this. The phone page comes from the
daemon's machine, so updating that machine updates it.

## Tags

A task's [tags](tasks.md#tags) are the values of its `CATEGORIES` lines. A task may have several
lines, each a list of escaped TEXT values separated by commas, with parameters such as `LANGUAGE`.
All lines of the task count, in file order; those of a `VALARM` do not.

- Names are compared trimmed and in lowercase; accents count. A tag is shown once, as first spelled.
- Blank values are not tags, but stay in the file.
- A tag that is added has 1 to 30 characters after trimming, no comma or control character, and does
  not start with `#`. A task gets at most 20. The limits apply only to added tags: others are read,
  shown and searched whatever they look like.
- A new tag goes on the first line without parameters, else on a new line after the last one, so it
  takes no language that is not its own.
- Removing a tag takes out every value that is the same tag, on every line. A line left without tags
  goes.
- Lines an edit does not change keep their bytes. A changed line keeps its other values as written
  and its parameters, but may be folded or quoted differently.

Completing a repeating task keeps the tags on the completed copy and on the live task. A new subtask
gets none from its parent.

Tags alone need no upgrade of every device: an older Twydo keeps these lines when it writes. The
upgrades that [custom fields](#custom-fields) and [moved occurrences](#a-moved-occurrence) need
still apply. How other CalDAV programs show or rewrite these lines has not been tested.

## Cancelled tasks

A [cancelled](tasks.md#cancelling) task has `STATUS:CANCELLED` and `X-TWYDO-CANCELLED` with the time in
UTC. It has no `COMPLETED`: other programs would show the task as done. Reopening or completing removes
`X-TWYDO-CANCELLED`.

A task cancelled by another program has no such line, or one that is not a time. Its time is then
`COMPLETED`, else `LAST-MODIFIED`. The first write Twydo makes to the file records that time in
`X-TWYDO-CANCELLED`, or an edit would change it. If there is neither, the time of that write is recorded.
That write also removes `COMPLETED`.
Two `X-TWYDO-CANCELLED` lines make the task read-only.

A cancelled task with `X-TWYDO-COPY-OF` is a skipped occurrence only if it has a readable
`X-TWYDO-CANCELLED` too. Without one, another program cancelled an ordinary task that has the link: Twydo
treats it as such, and its first write removes the link.

Versions before cancelling was added treat a cancelled task as read-only.

## Clones

A [clone](tasks.md#cloning) is an ordinary new task: nothing in its file names the original. It is made from
the original's file:

- These lines go: `DUE`, `DTSTART`, `DURATION`, `RRULE`, `COMPLETED`, `X-TWYDO-CANCELLED`, every `VALARM`, and
  `X-TWYDO-REPEAT-FROM`, `-START-DAY`, `-SERIES-DUE`, `-COPY-OF` and `-OCCURRENCE`.
- These are written anew: `UID`, `CREATED`, `DTSTAMP`, `LAST-MODIFIED`, `SEQUENCE:0`,
  `STATUS:NEEDS-ACTION` and `PERCENT-COMPLETE:0`.
- `RELATED-TO` links between the cloned tasks name the clones. Cloned subtasks get `X-TWYDO-ORDER` 1, 2,
  3…, and a subtask cloned alone the number after its siblings.
- "This time" fields are emptied.
- Other lines keep their bytes.

## Read-only resources

`tdo op check <uid>` reports the structural reason for a task marked read-only.
Reasons include 2Do metadata, recurrence overrides or extra recurrence dates, a missing
or duplicate UID, repeated singleton properties or Twydo properties other than `X-TWYDO-FIELD`,
invalid dates or incompatible
start and due, unsupported status or repeat rules, and ambiguous or broken parent links.
Tasks with these properties can still appear in views and deliver reminders based on
the standard fields Twydo can read. A family write that needs an unwritable member is
refused. The details panel may show an unsupported repeat rule for a preserved 2Do task.
An unparseable file stays on disk and appears in the TUI's `:errors` panel.

## Families

A task may have one level of subtasks. A subtask is a full VTODO with its own optional due, start,
repeat, alerts, notes and status. `RELATED-TO;RELTYPE=PARENT` links it to its parent, and
`X-TWYDO-ORDER` sorts siblings. Nested subtasks are not supported. Completing all subtasks does
not complete their parent. A repeating completion or cancellation creates a closed copy linked by
`X-TWYDO-COPY-OF`, then advances the live task and its family according to the repeat rule.

Lists, groups, default-list selection and local view settings live in config. Journal, undo, sync,
and conflict state live in the daemon state directory. Gateway pairing and push subscriptions
use the gateway state directory and are independent of task files.
