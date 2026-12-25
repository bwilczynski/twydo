# Custom fields on tasks

Date: 2026-12-24. Status: approved by the user on 2026-12-24; phase 1 is built.

The user chose own fields over built-in invoice fields and over templates. The first use is
bills from email (`2026-12-24-bills-from-email-design.md`, proposed separately), which needs an amount per occurrence.
It was worked out in two rounds with Codex; [§11](#11-how-the-design-was-reached) says who proposed what
and why. Points marked *(my call)* are proposals.

## 1. What the user gets

Any task can have fields with a name and a value, such as `Amount: 214.50 PLN`. On a repeating task
each field is one of two kinds:

- **every time**: the same for the whole series, such as a supplier's address;
- **this time**: belongs to one occurrence, such as an amount.

Completing a repeating task keeps all fields on the completed copy. The next occurrence keeps the
"every time" values, and has the "this time" fields with no value, shown as `—`.

| Occurrence | Supplier (every time) | Amount (this time) |
|---|---|---|
| 28 Nov, completed | billing@supplier.example | 198.20 PLN |
| 28 Dec, completed | billing@supplier.example | 214.50 PLN |
| 28 Jan, open | billing@supplier.example | — |

## 2. Goals, non-goals, anti-goals

**Goals:** see and edit fields in the TUI; an amount never on the wrong occurrence; read and write
fields from a script; notes stay the user's own text.

**Non-goals for the first version:** types and validation, totals, sorting and filtering by a field,
templates, fields on lists, editing on the phone.

**Anti-goals:** a card that is slower to use for a task without fields; data lost in silence.

## 3. Approaches

| | Approach | Trade-off | Outcome |
|---|---|---|---|
| A | Built-in `Amount`, `Invoice`, `Pay by` | Easiest to edit and add up; each new kind of chore needs a release | Not chosen |
| B | **Own fields**, name and value | Fits any chore; plain text at first | **Chosen by the user** |
| C | Templates ("Bill") that define fields | Tidy with many bills; the most to build | Possible later, on top of B |
| D | `Name: value` lines in the notes | Nothing to store; breaks when the note is edited, and cannot be cleared safely | Rejected |

## 4. Storage

One property per field, in the order shown, and one stamp per repeating task:

```
X-TWYDO-FIELD;X-NAME=Supplier;X-PER=SERIES:billing@supplier.example
X-TWYDO-FIELD;X-NAME=Amount;X-PER=OCCURRENCE:214.50 PLN
X-TWYDO-OCCURRENCE:5aae6b3e8744417c8bbe0488fb83dce5
```

- The value is escaped iCalendar TEXT on one line, at most 500 characters. It may be empty.
- A name has 1 to 30 characters after trimming, without control characters or `"`, `:`, `;`, `,` and
  `=`. Names are unique in a task, ignoring case. At most 20 fields per task *(my calls)*.
- Limits are checked on the decoded text. An edit changes only the property it names. Untouched
  properties keep their bytes; on a rewritten line, unknown parameters keep their names and values but
  may be quoted differently.
- `X-TWYDO-OCCURRENCE` tells one occurrence from the next. When a task advances, the live task gets a
  new stamp: the first 32 lowercase hex digits of SHA-256 over these lines, joined with newlines:
  its UID; its previous stamp, or empty; the raw date the series gives the occurrence it leaves (a
  counting `X-TWYDO-SERIES-DUE`, else `DUE`, else `DTSTART`, else empty); the raw `DUE`, else
  `DTSTART`, else empty, after the advance; and for a family member that advances with its parent,
  the parent's new stamp, else empty. So each occurrence has its own, also when the due stays the
  same. Two devices that reach the same next occurrence write the same stamp and need no conflict;
  completions on different days that give different next occurrences give different stamps, also for
  undated members. The copy keeps the stamp it had. A task that has never advanced has no stamp. It
  is written also when the task has no fields, so that a first field is protected too.

**Unclear fields** come from other programs: a missing or unknown `X-PER`, a parameter given twice, a
name used twice, or a value outside the limits. Twydo keeps them byte for byte and never guesses:

- a field with an unclear kind shows `kind unknown` instead of its value, everywhere, also in script
  output; completing the task leaves it as it is, and never fails because of it;
- of two fields with one name, each is treated by its own kind, both are marked, and neither can be
  addressed by name;
- `Ctrl-x` on the card removes one, addressed by its position in the exact file version that was
  opened. If the file changed since, it is refused and never carried over. Giving it a kind in the card starts with an empty value, so an old
  value cannot come back as a current one.

## 5. Rules

| Action | Fields |
|---|---|
| Complete a repeating task | The copy keeps all. The live task keeps names and "every time" values; "this time" values are emptied, and it gets a new stamp |
| Complete a repeating parent | The same for each family member that advances, also one without its own repeat |
| Complete a task without a repeat, or the last of a series | Unchanged |
| Reopen a completed copy | Unchanged |
| Undo | Restored with the rest of the file, stamp included |
| Move only this occurrence | Unchanged: it is still the same occurrence |
| Add or remove the repeat | Unchanged; the kind is kept |
| Move to another list, reparent | Unchanged |

The kind is shown and can be changed on repeating tasks and on subtasks of a repeating parent.

**An edit stays with its occurrence.** Every write that touches a "this time" field, or changes a
field's kind, carries the stamp it was based on. If the task has advanced since, the write is
refused. The check is made when the edit card is carried over to a newer version, when the write is
submitted, and through the write queue, which already refuses a write if the file changed.

**All writers must be updated first**, before any field is added, and with their queued changes
finished. An older `tdo` treats a task with two or more fields as read-only, so it cannot edit or
complete it. A task with one field it completes, leaving the old amount on the live task and the
stamp unchanged. A protocol number cannot prevent that, since devices share only the files. The
phone page comes from the daemon's machine. The release notes must say so.

## 6. TUI

### 6.1 Details pane

Fields follow the dates, above subtasks and notes. Each takes one line; a longer value ends in `…`,
with the full text on the card. An unclear field shows `kind unknown`, and the task list shows no
fields. A task without fields looks as it does today. The pane needs a terminal at least 110 columns
wide, as today; on a narrower one, the fields are on the edit card.

```
Pay electricity
List      Bills
Due       in 4 days (28 Dec)
Repeat    monthly
Supplier  billing@supplier.example
Amount    214.50 PLN  · this time
Invoice   FV/12/2026  · this time
```

### 6.2 Edit card

Fields are rows between Alert and Notes:

```
│ │ Alert     none                                │ │
│ │ Supplier  billing@supplier.example  every time│ │
│ │ Amount    214.50 PLN█                this time│ │
│ │ + field                                       │ │
│ │ Notes     —                                   │ │
│ ╰ Ctrl-s save · Ctrl-t every/this · Ctrl-x remove ╯ │
```

- **Fill in:** `F` in the task list opens the card on the first "this time" field, or on `+ field` when
  there is none. A bill takes `F`, the amount, `Enter`. It is always the same field, also when it has a
  value, so a correction never lands in another one. `Tab` goes on to the next.
- **Add:** on `+ field` type the name, then `Enter` or `:`, then the value. `Enter` saves the card, as
  on other fields. Pasting `Amount: 214.50 PLN` fills in both, split at the first colon, and never
  saves by itself. A name without a finished field is refused on save, not dropped.
- `+ field` is there when the task has fields, or after `F`. Other cards do not get longer.
- **Kind:** `Ctrl-t` switches between "this time" and "every time". A new field on a repeating task is
  "this time": a missing supplier is easy to notice, while an old amount looks right.
- **Remove:** `Ctrl-x` removes the row with the next save. Emptying a value keeps the field.
- **Rename:** remove and add, for now.
- A save stays one write and one undo step.
- The card scrolls to keep the focused row and an error in sight. The focused row shows its full name.

**If the task changed meanwhile,** fields are carried over by name, comparing presence, kind and value.
A field changed on both sides, or removed on one, asks as the other fields do today. If the
occurrence was completed, "this time" edits are not carried over: the card names them with what was
typed (`Amount 214 was for 28 Dec, now completed`), and a second save does not write them either.

### 6.3 Conflicts

The conflict chooser and `tdo conflicts show` list the fields that differ, with both values. Without
that, two versions that differ only in the amount look the same.

## 7. Protocol, CLI, phone

- `Change` gains `SetField {name, value?, per?, occurrence?}` and `RemoveField {name, occurrence?}`.
  `RemoveFieldAt {index, rev}` removes an unclear or doubled one.
  What is not given stays as it is; an empty value empties the field. `NewTask` gains `fields`, empty
  when missing. `tasks.form` takes no field input yet, so the operation it returns leaves fields as
  they are; the operation's change types are new, so this is **protocol generation 8**, with the web
  app's number raised at the same time.
- Snapshot, `tasks.get` and `export-json` gain `fields: [{name, value, per, unclear?}]` and the stamp.
- `tdo op edit <UID> --this-time "Amount=214.50 PLN" --every-time "Supplier=…" --remove-field "Old"`,
  each repeatable and written as one edit. `tdo op add` takes the first two. Once a task has
  repeated, a change to a "this time" field or of a kind also needs `--occurrence <stamp>`, from
  `tdo export-json`: the CLI cannot know which occurrence a script looked at, so it never fills the
  stamp in.
- The phone's edit form leaves fields alone: what it does not send stays as it is. It shows them in
  phase 2.

In the code, the form's `Field` enum stays as it is for the built-in fields. The custom ones are a
separate ordered list beside it, with their own starting values and focus.

## 8. Bills from email with fields

| Field | Kind | Written by |
|---|---|---|
| `Invoices from`, `Customer no` | every time | the user, once |
| `Amount`, `Pay by`, `Invoice`, `Account`, `Email` | this time | the script, as one edit |

Twydo gives none of these names a meaning. The script creates `Amount` before the other invoice
fields, so `F` opens it unless the user added a "this time" field earlier.

## 9. Phases

1. Storage, the stamp and the rules; generation 8; the CLI; Details, card and conflicts.
2. Showing fields on the phone.
3. Later, on need: a field shown in the task list, moving fields up and down, renaming,
   editing on the phone, search in fields, amounts with totals, templates.

## 10. Tests

- **Rules:** each row of §5; a subtask without its own repeat, and one that has ended; undated tasks;
  completing early so that the due stays the same.
- **Occurrence:** a card with an empty amount is filled in, and the task is completed elsewhere before
  the save: save twice, restart the daemon, and reopen the copy in between. The same with the edit
  queued behind a sync, with a removal, with a change of kind, and with a first field.
- **Storage:** every unclear case; names that differ in case; folded and non-Latin text; bytes of other
  properties; a property changed by another program.
- **TUI:** narrow card, 20 fields, wide characters, paste with several colons, an unfinished
  name; a task without fields looks as before.
- **Protocol:** the released schema as a baseline; an older `NewTask`; the phone changes a title on a
  task with fields.
- **Conflicts:** two versions that differ in one amount.

## 11. How the design was reached

| Question | Draft | Codex | Final |
|---|---|---|---|
| Keep a late edit off the next occurrence | Drop it when the card is carried over | Showed from the code how carrying a typed amount over two equal empty values could put it on January at the second save; wanted a stored ID | **Codex's stamp.** A version without storage, from the list of completed copies, failed: reopening the copy makes January look like December |
| Kind that is not clear | Warn, and refuse field edits | First refuse to complete; then keep the line, hide the value and allow completing | **Codex's second version** |
| Default kind | Every time | This time | **This time** |
| Seeing amounts across bills | Not covered | A column with a field pinned per view | **Details only.** The user decided this; a preview in the task list was considered |
| What `F` opens | First field | First empty field, then one fixed field: with an amount present, the first empty one could be `Email` | **The first "this time" field** |
| Adding a field | `Name: value` on one line, also on leaving the row | Two steps, nothing created by leaving | **Two steps, where `:` also moves on**, so both ways of typing work |
| One JSON value instead of properties | Rejected | Possible, but each edit rewrites all | **One property per field** |
| Conflict chooser | Not covered | Two amounts look identical | **Added** |

## 12. Decided by the user

Own fields, not built-in ones or templates. Values per occurrence. Fields only in Details and on the
card, not in the task list. "This time" is the default kind on a repeating task.
