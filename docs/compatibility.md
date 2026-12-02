# Living alongside 2Do

Twydo is meant to be used together with 2Do on the iPhone: both apps edit the same tasks through
a CalDAV server. This page explains what that needs, how Twydo avoids writing anything the
iPhone could misread, and what has been checked.

## What you need

- **2Do on the iPhone, syncing over CalDAV.** 2Do's Dropbox sync is not supported: Twydo reads and
  writes iCalendar files, and 2Do uses that format only for CalDAV.
- **A CalDAV server that stores tasks (`VTODO`).** Testing used Synology Calendar; any server that
  keeps tasks as 2Do uploads them should work.
- **vdirsyncer**, to mirror the server into a local folder ([sync.md](sync.md)).

2Do for the Mac has not been tested (it needs a subscription that was not available). The iPhone
app is the reference for everything below.

## Moving from Dropbox to CalDAV

Switching 2Do's sync method replaces what the server holds, so do it carefully:

1. **Back up.** In 2Do, make a backup. If you use Dropbox sync, also copy the Dropbox folder
   `Apps/2Do` somewhere safe (copy it, never move it).
2. **Take an inventory** of the Dropbox data, so you can compare after the move:
   `python3 tools/decode_2do_dropbox.py <copy of Apps/2Do> inventory.2do.json`. The output holds
   your task data: keep it out of any repository.
3. **Create an empty task collection** on the CalDAV server.
4. **In 2Do, add the CalDAV account** and upload your data to it. Use *Replace Server Data* only
   when the destination collection is empty.
5. **Set up vdirsyncer and Twydo** ([sync.md](sync.md), [install.md](install.md)) and pull the
   collections.
6. **Compare**: `tdo export-json > export.json`, then
   `python3 tools/reconcile.py inventory.2do.json export.json` reports tasks and lists that do not
   match. Its output contains list names (and titles with `--show-titles`).

Then run `tdo check`: it reports data health, operation-scoped repeat evidence and the actual
permissions for the tasks it can load. A repeat profile is not a promise that every
operation on those tasks is available.

## What Twydo keeps intact

Twydo changes only what an operation is about. A file it does not change is never rewritten; in a
file it changes, every unrelated line keeps its exact bytes, including properties and metadata
Twydo does not understand. Details: [data-model.md](data-model.md#what-twydo-preserves).

Nested checklist/project items use `DisplayOrder`, then creation time, rather than the
containing list's date/title sort; Details uses the same sequence. The
[ordering check](reference/evidence.md) covered undated items under
non-recurring checklist and project parents: phone-created sequences, phone appends,
Twydo appends displayed last on the phone, and subsequent phone renames preserving identity
and position. Existing siblings remained byte-unchanged. The later
[reordering round](reference/evidence.md) verified explicit ranks with
**Manually** selected on the phone, including preservation through phone renames. This
does not add phone-side drag reordering or widen recurrence gates.

## Custom matrices in 0.2.0

This is a breaking change to custom compatibility files: version 1 matrices are
rejected with a migration error. Version 2 uses typed operation contracts instead
of independent operation/rule/edge tables. For example:

```toml
matrix_version = 2

[[contract]]
id = "edit-title.resource"
iphone_baseline = "pass"
twydo_to_iphone = "pass"
iphone_to_twydo = "pass"
evidence = ["complete/standalone-lifecycle"]
```

Use the current [matrix](../compat/matrix.toml) and [contract vocabulary](../crates/twydo-core/src/compat/contracts.rs)
when migrating; do not mechanically mark old rows as passing. Missing contracts
refuse, unknown IDs/fields and duplicate contracts are errors. Structural, identity,
conflict and recovery safeguards still apply even to a passing contract. The binary
embeds its matrix and needs no fixture checkout. A per-report `--matrix` overrides
only that report; a custom write policy is supplied to `tdo daemon --matrix`.

`tdo check` and `tdo op check` use operation IDs such as `edit-title`, `edit-notes`,
`set-due`, `set-start` and `set-repeat`. Recurrence summaries project `complete` and
`set-repeat` evidence from these contracts; they are not another permission table.

## Verified mode

Most writes first require an iPhone-originated capture, so Twydo can use the same
representation (the `iphone_baseline` column). Twydo-originated item reordering/insertion
has the bounded exception described [below](#item-reordering), because the phone does not
offer the reorder operation. A write counts as
verified once Twydo's own result was also checked on the iPhone: read back correctly, and edited
again (the `twydo_to_iphone` and `iphone_to_twydo` columns). The representative results and their preservation scope are recorded as operation contracts in
[`compat/matrix.toml`](../compat/matrix.toml), which is built into `tdo` and owned by the daemon. Many writes have a
baseline but are not verified yet.

By default (`[writes] mode = "verified"`), Twydo runs **only** writes the matrix marks as passing,
for the kind of task at hand. Anything else is refused before a file is touched, with the reason
on the status line (or on stderr from `tdo op`, which exits 1):

```
months-last-day repeats are not verified yet
reopening a monthly or yearly repeating task is not verified yet (reopen.repeating-calendar: twydo_to_iphone)
nested projects and checklists are not verified yet
converting a project with items to a checklist is not supported by 2Do (convert.project-checklist: iphone_baseline)
```

A refusal from a contract ends with the contract's ID and the failing direction, which is the
entry to look at in the matrix; `no matrix entry` means the matrix has no such contract.

"Not verified yet" means Twydo has not checked the write against the iPhone. "Not supported by
2Do" means the iPhone itself cannot do it (it greys out the type selector on a project with
items), so there is nothing to verify and the write stays refused in every mode, including `test`.
"Fails with 2Do" means the write was tried and the other side got it wrong, for example the
iPhone misreading a rule Twydo wrote. The bounded Twydo-originated ordering exception below is checked separately.

The part in parentheses names the direction that is missing: `twydo_to_iphone` (the iPhone has
not been checked reading Twydo's version) or `iphone_to_twydo` (Twydo has not been checked
reading the iPhone's). Reading is never refused: every task is shown.

`tdo check` separates three questions:

- **Data health:** task count, per-file parse errors and model-level read-only resources,
  including completed tasks. These counts alone do not establish write permissions.
- **Recurrence evidence:** completion and repeat-writing profile verdicts for repeat classes
  on open tasks. Shape restrictions and operation-specific evidence still apply.
- **Operation availability:** allowed, refused, inapplicable and needs-input counts for
  concrete actions, using the configured write mode and the writer's gate. Refusals are
  grouped by action and reason. Title and notes edits are separate; complete applies to
  open tasks and reopen to completed tasks. Cancelled tasks have neither lifecycle probe.

Dates, repeats, conversion, creation, moves and sibling placement need proposed values
or a destination/context; the report does not invent successful edits for them. It is a
permission snapshot: later conflicts, changed dependencies and other store preconditions
can still prevent a write. An empty input explicitly reports no tasks to assess. If files
cannot be parsed, permission counts cover only loaded tasks.

Queued refusal notifications can contain task titles, so `tdo op check` leaves them
unshown for the next ordinary operation; use `tdo op journal` to see them.
Task titles and parse-error paths are omitted unless `--verbose` is supplied; task notes
are never printed by this report. Exit 0 means a report was produced, even with refused
actions or individual parse errors. Exit 2 means a configuration, invocation or vdir-read
failure. An explicit `--matrix` that cannot be loaded is an error; without it, the matrix
built into the binary is used. The daemon loads the file for that one report only; the
matrix that governs writes is the one built into the daemon.

For one task, `tdo op check <uid>` uses the same probes and reports `allowed`,
`refused` with a reason, `inapplicable`, or `needs input`. It does not treat a title
edit as permission for arbitrary fields, or a new plain task as proof for creating
a matching family. Both commands include queued edits in their task view and use
`[writes] mode`; neither starts a sync or drains pending writes. Existing startup
journal recovery still applies. This increment improves reporting; it does not
change which writes are admitted.

`[writes] mode = "test"` relaxes the check: it drops the `twydo_to_iphone` and `iphone_to_twydo`
columns of ordinary contracts and the checklist item-date cleanup requirement, but still needs the phone's baseline (`iphone_baseline`, except the bounded
Twydo-originated ordering operations), the operation-scoped scheduling requirements and the safety rules, and still refuses the repeat kinds the iPhone misreads. It exists for testing against a
separate test account, and must never point at your real data: an unverified write can produce
something 2Do on the iPhone reads differently. See [config.md](config.md).

## Collection management capabilities

List creation, name/color editing and whole-list deletion have separate compatibility
rows (`list-create`, `list-metadata`, `list-delete`). Task-operation verdicts do not
authorize them. Helper creation/name/color propagation to the phone passed the approved
lifecycle baseline. Twydo picks up lists created on the phone
([sync.md](sync.md#new-lists-from-other-devices)); the
[discovery round](reference/evidence.md) confirmed a phone-created list's identity, name,
color and tasks in Twydo, so `list-create.collection` passes in all three directions and
verified mode allows list creation. A missing, failed or unsupported row still refuses.
The server offers no protection against concurrent remote edits: it accepted a tokenless
name change while reporting an exclusive lock, and a stale-ETag DELETE even though that ETag
tracked resource changes (see the [lifecycle probes](reference/evidence.md)). The prototype's
preflight read and post-write readback cannot close that gap, so the
`list-metadata.collection` and `list-delete.collection` rows record `atomicity = "fail"`.

Without further action that failure refuses both writes in every write mode. On 2026-11-12
the user knowingly accepted the risk. Those two rows therefore carry
`accepted_risk = "best-effort"`, a matrix field that exists only for the two list contracts
(the parser rejects it anywhere else). It admits the write in both modes even though
`atomicity` fails and the device directions are still unverified. The accepted risk is that
a phone change racing a Twydo write can be overwritten (rename or recolor) or lost
(deletion). A recorded `fail` or `unsupported` verdict in `iphone_baseline` or either
direction, or an `unsupported` atomicity verdict, still refuses. Removing the field restores
the strict rule that atomicity must pass. Refusals name the matrix entry that failed, and
add that the server does not protect against concurrent remote edits only when that entry
is `atomicity`.
Collection deletion is implemented on top of this gate, best-effort: the backup is kept
and exportable, and restoring it is not yet available (#75). These verdicts do not
change task-operation test-mode rules.

The [archive investigation](reference/evidence.md) found no changes
to task bytes, ETags or the 14 returned collection properties after phone archive/unarchive.
Twydo therefore retains local archiving and does not claim to share archive state with
2Do. On the tested phone, restore was under Settings → Privacy → Archived Lists; the
completed sample required Show all to appear in Done. No creation/edit/deletion verdict
is inferred from that archive round.

## What is verified today

The [editing-completeness audit and plan](superpowers/plans/2026-11-04-plan-8-editing-completeness.md)
tracks the remaining operations, imported-shape restrictions and later editing features. The
table below summarizes individual matrix cases, not every combination. Relocation has dedicated
`move.resource` and `move.family` contracts, so unchanged schedules do not
require repeat execution/edit verdicts. Other operations still check their applicable schedule
contracts. `tdo op check <uid>` reports effective permissions; moving requires a proposed destination.

Relocation changes resource UID, self-referential JSON `uid`/top-level `RUID`, child parent links,
and modification stamps. It preserves schedules, alarms, completion, ranks, foreign series RUIDs
and unknown properties. Direct evidence is retained in [family destination captures](../fixtures/move/family-destination/case.toml)
and [Twydo/phone family round trips](../fixtures/move/family-roundtrip/case.toml).
Other schedule combinations and distinct internal JSON parent identities are supported by local
preservation tests, not additional device observations. An internal parent `uid` differing from
the standard UID remains unchanged; children's JSON links keep that internal identity while
standard links follow the new resource UID.

Admission requires unique identities, readable identity metadata when present and recognized flat task/checklist/
project structure. Individual item moves, nesting, broken or disagreeing links, unknown types,
unreadable/ambiguous resources and same/absent destination lists remain refused. Queues and
recovery retain the original identity map; source and destination family membership, bytes and
UID collisions are checked before writing, including undo. A mixed card save also needs every
changed field's contract. Missing contracts refuse; version-1 matrices are rejected. No device round was added.

[Checklist and UNTIL cases](../fixtures/complete/checklist-and-until/case.toml) retain the
completed observations. Remaining project/item, lifecycle and native-date questions are
listed in the [evidence guide](reference/evidence.md). Passing contracts still require
the shape restrictions below.

| Kind of task | Create | Ordinary edit | Complete | Reopen | Move | Delete |
|---|---|---|---|---|---|---|
| One-time task | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ |
| Monthly repeat (any day, Nth weekday) | ✅ | ✅ | ✅ | Count-ended last occurrence⁴ | ✅ | ✅ |
| Yearly repeat (29 February included) | ✅ | ✅ | ✅ | Count-ended last occurrence⁴ | ✅ | ✅ |
| Daily repeat | ✅ | ✅ | ✅ | — | ✅ | ✅ |
| Weekly repeat | ✅ | ✅ | ✅ | `COUNT=1` last occurrence⁴ | ✅ | ✅ |
| Repeat from completion | ✅ | Monthly/weekly²; yearly after done⁵ | ✅ | Monthly after done `COUNT=1`⁴ | ✅ | ✅ |
| Checklist | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ |
| Recurring checklist | Weekly/monthly³; yearly and monthly `COUNT`⁶ | Text; scoped scheduling/conversion below; date-only start⁷ | Weekly/monthly¹; yearly and monthly `COUNT`⁶ | Monthly `COUNT=1`⁴ | ✅ | ✅ |
| Project | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ |
| Recurring project | ✅ | ✅ | ✅; ending monthly project at its last occurrence⁸ | ✅; flat monthly `UNTIL`/`COUNT=1`⁴ | ✅ | ✅ |
| Repeating item of a project | — | ✅ | ✅ | ✅ | — | ✅ |

Title/notes-only edits use the separate `edit-title.resource` / `edit-notes.resource` capability for recognized
standalone resources and flat checklist/project parents/items, including completed
and recurring families. Scheduling restrictions in this table apply to the other
fields. Text edits preserve schedules, lifecycle and metadata bytewise and need no
recurrence execution/edit evidence. Ambiguous identities/fields, unreadable required
metadata, broken links and nesting remain refused. The
[text-edit audit](reference/evidence.md) distinguishes representative
device observations from preservation generalization and describes durable dependencies.

“—” means not verified yet. Repeat changes use separate rows from ordinary edits. The complete
column also needs the rule/modifier's execution verdict and the gate's scheduling/family checks.

Parent Delete columns describe whole-family deletion. Selected-item deletion uses the two
dedicated rows below, independently of the item's ordinary task/repeat operation rows. A
passing Delete row means exact removal of one top-level resource or flat family; it does not
grant recurrence execution or field edits. Empty, completed, cancelled and recurring flat
families are included; nested or ambiguous families remain refused.

The newly enabled operations are:

| Matrix case / operation | Verified scope |
|---|---|
| `set-start.time` | Set, change, drop the time of or remove a start time on a task with no due, a date-only due or a timed due; stored as 2Do does. Not on a task that repeats from completion (not captured) ([evidence](reference/evidence.md)) |
| `complete.start-time` | Complete a repeating task whose start has a time: the start moves by the due's days and keeps its time, as on the phone |
| `set-alert.task` | Set, change or remove one 2Do alert before the due date/time, or remove the automatic one, on an open task, project or project item (not a checklist), timed or date-only, with or without a start date or repeat; the alert replaces the automatic one, as on the phone. From-completion tasks take it only in a save without date changes ([evidence](reference/evidence.md)) |
| `set-repeat.task` | Set, remove or change between plain due-anchored daily/weekly/monthly/yearly rules, without ends or weekday selectors |
| `set-repeat.task` | Same scope; existing interval encodings are preserved |
| `set-repeat.checklist` | Set/remove plain date-only monthly/weekly recurrence on an existing checklist |
| `set-repeat.checklist` | Change/remove those monthly/weekly rules: interval 1, no end, start, alert, delay or completion anchor |
| `create.recurring-checklist` | ³Direct plain monthly checklist creation and adding items under an open monthly checklist: interval 1, date-only day 1–28, due anchored, no end/start/alert/delay |
| `edit-title.resource` / `edit-notes.resource` | Title/notes-only edits on recognized standalone tasks and flat checklist/project parents/items, independently of unchanged schedules or lifecycle; exact metadata/relationship preservation |
| `convert.task-checklist` | ³Convert a top-level open monthly task to a checklist, preserving recurrence. No due/start/time/interval or other type changes |
| `set-due.recurring-checklist` | Preservation generalization: open top-level plain monthly interval-1 JSON checklist, source/result date-only day 1–28, no start/alerts/end/delay; open/completed inherited or undated plain items. May compose with title/notes; cleanup preserves item lifecycle |
| `delete.checklist-item` | Remove only the selected item, including completed/last items and items under completed parents; preserve parent/sibling bytes, type, state and schedules |
| `delete.project-item` | Same operation, including independently recurring children and recurring project parents; no advancement or history mutation |
| `delete.resource` | Remove one recognized top-level task with unique identity and no parent or children; recognized statuses, schedules, alarms and opaque metadata are deleted with it, never executed or rewritten |
| `delete.family` | Remove one recognized top-level checklist/project and its flat plain-task items in the same list, empty or nonempty, including completed/cancelled and recurring families; exact family boundary, no outside-family history changes |
| `complete.recurring-checklist` | ¹Plain monthly day 1–28, interval 1, date-only, due anchored, no end/start/alert/delay; mixed or all-done items, no cancelled items |
| `reopen.ended-daily` | Reopen the final original of a top-level date-only interval-1 daily until series, without children/start/alerts/delay |
| `reopen.ended-monthly` | Same for plain monthly day 1–28 |
| `reopen.history-task` | Completed detached JSON task copies with inactive recurrence metadata; held dates, starts and alarms are preserved |
| `set-due.task` / `set-start.task` / `set-repeat.interval` | ²Standalone open monthly interval-1 field edits, day 1–28 date-only/floating due; no end, zoned dates or custom alarms. Pure date-only monthly/weekly interval changes pass at any interval |
| `set-repeat.task` | Captured transitions, at any interval: plain or monthly due → monthly completion, monthly completion → weekly completion, weekly completion → weekly due, monthly or weekly completion → none, and an interval change of a monthly/weekly completion rule; standalone open JSON tasks, date-only day 1–28, no end/start/alert/delay |

`until` completion now passes for top-level plain daily/monthly day 1–28 tasks with interval 1,
date-only due/end dates, no children/start/alerts/delay and a due-date anchor. Continuation,
inclusive boundary, final in-place completion and completion after reopening were checked both
ways. Other until combinations stay refused even though offset/base-rule evidence passes.
Detached family history uses its separate lifecycle capability below. The unlock round (below) adds the count-ended and project reopen shapes; the rest stay refused.

A recurring checklist's completion copies the family before resetting live items and removing
inherited dates. Item history keeps earlier individual completion times. Independent item starts
or due times, including start-only items without a due date, are refused without partial writes.
The [B-only checklist session](reference/evidence.md) verifies
monthly checklist creation, conversion, title/notes, item addition/ticking and individual item
deletion within scope ³. New items carry inherited parent-date copies; reset removes those
live copies. A phone-converted parent's internal identity is retained live, while its history
parent and copied items receive consistent new identities. Deletion removes exactly one item;
parent/sibling read dependencies protect apply, undo, redo and recovery against remote changes.
The [checklist scheduling audit](reference/evidence.md) enables a
narrow date-only due edit by preservation generalization of Plan 6's direct checklist-date
write and subsequent phone edit. It removes inherited item dates while preserving recurrence,
item lifecycle and unrelated content. The [repeat round](reference/evidence.md) (2026-11-23)
passes `set-repeat.checklist-interval`, `create.recurring-checklist-variant` and
`complete.recurring-checklist-variant`: weekly or monthly checklists at any interval, due-anchored
or from completion, and monthly checklists ending on a date-only until, are created, converted,
re-ruled and completed as the phone does (³/¹ extend to these shapes). Due/time edits on the
variants and completed-parent item creation/reopening remain unverified; yearly and monthly
count-ended checklists and date-only starts passed the unlock round below. A mixed card
save that includes a refused field writes nothing and retains its text. Pure previously captured
monthly/weekly repeat changes remain supported separately.

Existing repeat completion support remains: daily, weekly, weekday sets, monthly including the
29th–31st and Nth/last weekdays, yearly including February 29, from completion and count ends.
The [Plan 7 session](reference/evidence.md) supplies those fixtures. The repeat round passes
`set-repeat.project`, `complete.recurring-project-from-completion` and
`set-repeat.from-completion-start`: project repeat changes (including from completion),
completing a from-completion project without cancelled items, and setting completion recurrence
on a task with a date-only start. Recurring projects that end remain refused. Moving one item,
due/start edits on weekly or interval-2+ from-completion tasks and empty-project-to-checklist
conversion remain unverified. Absolute, multiple and after-due alerts stay read-only. The [audit](superpowers/plans/2026-11-04-plan-8-editing-completeness.md)
tracks the remaining combinations; this batch does not certify the entire TUI surface.

The [issue 27 session](reference/evidence.md) verifies representative
checklist/project item deletions in both directions, including last/completed items, a
completed parent, monthly/weekly parents and an independently recurring project child.
All six phone deletions and six Twydo deletions remove exactly one resource; the phone then
edits all four Twydo-empty parents while preserving type, dates, rules and completion state.
Local exact-preservation tests generalize this invariant across recognized schedules,
statuses, alerts, history and opaque content, with durable family checks through queue,
undo/redo and recovery. This is operation-level generalization, not a device test of every
combination. Nested families, ambiguous identities (including multiple UID properties or
parent links), broken links, unreadable metadata and unrecognized rules stay refused. No recurrence-execution support is inferred from deletion.

Whole-resource deletion is separate from item deletion. Direct captures are Plan 6 H9
(`plan6-list1/08-delete`, `09-delete-rest`, `plan6-list2/08-delete`, `09-delete-rest`) for
nonempty checklist/project families, a live repeating project and retained history copies,
plus the standalone monthly/yearly deletions in the Plan 4 and gap captures. Twydo removes
exactly the selected top-level resource and, for a checklist/project, its flat plain-task
items; it does not execute or rewrite dates, repeats, alarms, status or opaque fields.
Representative local tests and the exact removal contract support recognized weekly, daily
and from-completion resources and empty, completed or cancelled flat families. Outside-family
resources and history stay unchanged; history linked as a child is removed with the family.
Tests cover stale-family refusal, queue, undo/redo and recovery. Missing proof: no direct
device observation for every rule/status combination, empty-family deletion, or a
completed/cancelled family. Plain-task parents, nested families, duplicate or disagreeing
standard/JSON links, cross-list items, unknown types and unrecognized rules stay refused.
JSON-only or disagreeing parent references are refused, including references added after
the snapshot or before undo/recovery. The item-delete rows keep their precedence.

The [RF/RA checklist](reference/evidence.md) records both-direction
phone checks and exact writer comparisons for the two from-completion rows. Retained inactive
repeat codes after removal were accepted and edited by the phone. The interval edit works
through the card and CLI; mixed interval/field saves are refused atomically and keep typed
text. Daily/yearly rules, endings, families, weekly/interval-2 scheduling edits and custom alarms
remain outside this evidence. Setting completion recurrence on a plain task with a
foreign series link is also refused, including reopened history; existing live recurring
phone tasks retain their opaque series ids. The [task guide](tasks.md) gives the supported
edit vocabulary.

During the clean fields return, 2Do displayed the advanced date while the server initially
had only its new completed history copy; the live advance arrived with a subsequent phone
note save under the same UID/RUID. A history upload alone therefore did not prove complete
remote advancement in this session. Preserve both versions and check the live resource;
do not repeat completion to repair an apparently stale date.

### Unlock round (2026-12-02)

The [unlock round](superpowers/specs/2026-12-02-unlock-round-design.md) (issues #181, #188 and
round 1 of #176) ran on the iPhone against the synthetic test list. The phone showed every
Twydo-written twin like its own, and each twin equals the phone's result field by field in the
core tests: links are compared as roles in the family and must stay inside it, and every other
resource keeps its bytes. Left out are identities, stamps and 2Do's attachment-sync markers
(`X-2DOAPP-SYNC-IMAGE`, `X-2DOAPP-SYNC-AUDIO`, `X-2DOAPP-AUDIO-DURATION`), which 2Do adds with
fixed values to every resource it uploads and Twydo neither writes nor removes. These shapes are
now verified and enabled ([evidence](reference/evidence.md)):

- ⁴ **Reopening the last occurrence of an ended series**, lifecycle only (`COUNT` and `UNTIL`
  are kept, no history is created or removed, completed items reopen): flat monthly projects
  (`UNTIL`/`COUNT=1`), monthly `COUNT=1` checklists, and monthly, yearly, weekly and
  monthly-after-done `COUNT=1` tasks. A family's items must be undated and none cancelled, as
  captured. Known limit: an item added in Twydo carries the checklist's due, so a `COUNT=1`
  checklist with such an item completes in place but its reopen is refused (`reopening an ended
  checklist or project is verified only when its items have no dates…`); use undo.
- ⁵ **Yearly after done** on a standalone open date-only task: create, edit from none or plain
  yearly, interval change, removal and completion (`set-repeat.yearly-from-completion`).
- ⁶ **Yearly and monthly `COUNT` checklists**: create, convert from a task and complete; the last
  occurrence completes in place with `COUNT=1` kept. Completion needs items undated or dated
  like the checklist, read from each item's own resource (one readable `DUE`, its `DTSTART`
  mirror only, no alert, no start-day delay), as captured.
- ⁷ **Date-only starts on top-level recurring checklists**, plain monthly and every-N-months
  after done: set, change and remove the start, title/notes edits, item add and completion. The
  start moves with the due (`set-start.recurring-checklist`); a completion that would move it
  to 1970-01-01 or earlier is refused. Items must be undated, or carry only the checklist's due
  (as an item added in Twydo does) for completion, which drops that due, and for changing or
  removing an existing start, which leaves the items alone. Setting the first start needs
  undated items, and no item may be cancelled for a start set, change or removal.
- ⁸ **Completion of ending flat monthly projects** at their last occurrence (`UNTIL` or
  `COUNT=1`): the project completes in place with no history copy and keeps its items, which
  must be undated, as captured.

Behaviour changes you may notice: yearly after-done create/complete outside the observed
standalone shape (with a start, alert, end, timed due, due day over 28, or on a project or
checklist) is now refused, although it was admitted before. Reopening a cancelled repeating task
is refused by its own shape guard in verified mode, and in test mode except for monthly/yearly
(calendar) tasks, regardless of the matrix's verdicts.

Still refused: reopening a single item of an open recurring checklist; weekly `COUNT`
checklists and `COUNT=0`; after-done endings on families; starts on ending, yearly or weekly
checklists, and a checklist start on or before 1970-01-01; timed starts and alerts on checklists;
reopening daily `COUNT` and weekly/yearly `UNTIL` series; completing or reopening these families
with items dated on their own (or cancelled, for a reopen); and the family-structure cases of
#176 round 2.

A pure repeat set/removal/reshape needs the repeat rows of both its source and destination
cases. Interval-only edits still need ordinary edit evidence; mixed saves need both. Newly
verified daily/yearly transitions do not establish changing count/date ends, completion anchors,
weekday sets or Nth rules. Their repeat writer preserves due/start/alerts bytewise, allowing
those already verified field representations to compose with a pure repeat edit; completion
has stricter shape restrictions because it advances dates and creates history.

Task/checklist/project and item creation and the previously verified type conversions remain
as documented in [tasks.md](tasks.md). `tdo op add` takes `--kind`, `--parent` and `--repeat`;
`tdo op edit` takes `--repeat`, `--no-repeat`, `--alert`, `--no-alert` and `--kind`. The TUI card
exposes the same gate.
Known unsafe conversions and the three misread rule classes remain refused.

Three repeat kinds fail on the iPhone and Twydo never sets or executes them in any mode: the last day of
the month, the last weekday and the Nth weekend day. 2Do 3.91 misreads them and its picker cannot
create them. Twydo still reads them, and the refusal says `… repeats are not supported by 2Do on
the iPhone`.

## How far this has been tested

Testing used one iPhone (2Do 3.91 on iOS 27), Synology Calendar and vdirsyncer
0.21.0 on Linux. [Operation cases](reference/evidence.md) retain the useful device
observations and exact resource transformations. Representative observations plus
local preservation tests can support broader shapes; those tests do not claim
additional phone observations. [Fixtures](../fixtures/) contain synthetic content.

Any further device/server verification needs a bounded unresolved question and fresh
approval. The [evidence guide](reference/evidence.md) describes selection, staging,
privacy checks and promotion. `tools/seed_fixture.py` can prepare synthetic test tasks
for a separately approved round.

## Item reordering

`J`/`K` reordering works in recurring and non-recurring checklists/projects, including
dated families, alarms and completed/cancelled siblings. It changes only `DisplayOrder`
and normal modification timestamps. The gate requires a recognized, non-nested family,
editable JSON metadata, valid identities/links and the verified ordering row for the
parent's kind. Dates, recurrence and completion are preserved rather than edited or run,
so their separate operation verdicts do not apply to a pure reorder.

On the phone, select **Manually** to display Twydo's saved sequence. Status sort did not
show the intended manual sequence; changing to Manually made it appear. No shared sort
setting was observed, and Twydo does not change the phone's sort setting or add a picker.

The direct [phone samples](reference/evidence.md) used open, undated,
non-recurring parents and verified display plus preservation through unrelated renames.
Applying the same field operation to other recurrence/date/status contexts is supported
by exact field-preservation tests over the existing recurring checklist/project captures,
including queue/undo and an already-supported recurring completion. This is preservation
reasoning, not a new phone round or a new recurrence execution/edit verification.

Anchored `o`/`O` insertion uses the same verified rank operation, and **also must pass the
existing Create gate** for the new item and its family. Thus it retains all existing
creation, inherited-date and recurrence restrictions; ordering approval cannot authorize
an otherwise unverified create. The phone displayed before/after placement and preserved
ranks/identities/links/creation times through Before/After → BEFORE/AFTER renames. It also
added its documented producer/sync/audio initialization properties to the new tasks.

Phone-side reordering is unavailable. For these two Twydo-originated operations only, an
unsupported phone baseline does not prevent verification: the required evidence is that
the phone displays Twydo's order and preserves it through an unrelated edit and sync.
Other operations keep their existing phone-baseline requirements. Further device/server
rounds require fresh approval. No account or global write-mode change is performed.

### History lifecycle capabilities

`reopen.history-task` admits completed, top-level detached JSON task occurrences
with foreign RUID, no RRULE and the captured inactive recurrence metadata.
`reopen.history-family` admits recognized flat history projects/checklists
with the same encoding. Only lifecycle fields and normal stamps change; dates,
starts, alerts, ranks, links, series identities and unrelated properties are held.
Cancelled/open members stay unchanged. The live original is never written.

Direct evidence is Plan 4/Plan 8 standalone history reopening and Plan 6 H7 parent
reopening (`05-complete-parent` → `06-reopen-parent`). Preservation generalization
covers unchanged timed/start/relative/absolute-alert combinations and flat checklist
history; these are not extra phone observations. Family dependencies persist through
queue, recovery and inverse operations. No broad operation/rule verdict changes.

Individual history children, including under reopened parents, remain refused:
H3 captured live-child reopening, not detached-history-item reopening. No additional
device round is proposed. Missing contracts refuse; there is no legacy matrix fallback.
Malformed/ambiguous identities, unreadable metadata, unknown types, nested,
cross-list or disagreeing links and active/ambiguous recurrence metadata refuse.
This capability neither restores recurrence nor rolls back its advancement.

### Candidate membership capabilities

`reparent.project`, `reparent.checklist` and `reparent.outdent`
are implemented but all shipping verdicts remain unverified. Even test mode needs
the missing iPhone baseline. List-move captures do not prove single-item identity
and parent-link changes. Synthetic tests establish local consistency, preservation
and recovery; they are not device evidence. See the [bounded proposal](reference/evidence.md).

Permission reports label `reparent` as needing destination list and parent/context;
a concrete request always passes the real gate. No broad operation or rule row
was promoted by this candidate. UI keys and the CLI expose its truthful refusal.
