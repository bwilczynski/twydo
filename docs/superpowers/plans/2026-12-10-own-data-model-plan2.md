# Twydo's own data model: Plan 2 (new-format model)

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Read, classify, edit and create tasks in the new storage format (design §4, §5 limit,
§10) behind a per-vdir `[storage] format` switch, without changing anything for 2Do-format data.

**Architecture:** New-format code lives in its own modules beside the 2Do ones:
`model::own` (reader and §10 classification), `edit::own` (field edits and creation), and
`recur::parse_strict` (strict `RRULE` parsing over Plan 1's engine). `vdir` dispatches on the
configured format. The daemon's planner refuses every write on a new-format vdir until Plan 3
wires the new edits into the gate, the planner and the UIs; Plan 2's edits are reached only from
tests.

**Tech Stack:** Rust (`twydo-core`), `chrono`, `chrono-tz`, `toml`/`serde`.

**Spec:** `docs/superpowers/specs/2026-12-09-own-data-model-design.md` (§4, §5 two-level limit,
§7 `UNTIL` and day writing, §8 `RELATED=END`, §10). Roadmap and Plan 1:
[2026-12-10-own-data-model.md](2026-12-10-own-data-model.md).

## Global Constraints

The roadmap's global constraints apply unchanged. In particular:
- No personal data in the repository: synthetic titles and dates only (`AGENTS.md`).
- Commit messages pass commitlint: `type(scope): subject`, lowercase subject, no full stop,
  header ≤ 100 characters, body lines ≤ 100 characters. No agent attribution lines.
- Cargo target directory is never under `/tmp`.
- Tests that start a daemon isolate `XDG_CONFIG_HOME` and `TWYDO_SOCKET`.
- With `format = "legacy"` (the default) every existing suite (core, daemon, `tdo`, web) passes
  unchanged; the protocol, the OpenRPC schema's meaning and the bytes Twydo writes for 2Do data
  do not change. `schema/tdo.openrpc.json` may gain optional fields only, re-blessed with
  `TWYDO_BLESS=1 cargo test -p twydo-daemon --test schema`; the "no breaking change" test stays
  green.
- No `X-2DOAPP-*` property is written by any new-format code path (§4).
- Known pre-existing failure, out of scope: `tdo --test cli sync::sync_prints_unshown_refusals_once`
  (environment: `password_command`).

## Review Focus

1. **A 2Do task in a new-format vdir** (2Do connected to the wrong account): read with its
   standard properties, marked `2Do format`, read-only, never rewritten. Test in Task 4.
2. **A floating start typed against a zoned due** keeps the instant in the configured zone and
   says so, never the wall time silently. Test in Task 5.
3. **Unknown `X-` properties and components survive edits byte for byte** and do not make the
   task read-only. Test in Tasks 3 and 7.
4. **A subtask's parent is missing or in a cycle**: shown top-level, read-only with a reason, no
   crash and no write. Test in Task 4.
5. **Switching a vdir to `new` while 2Do-format data is in it** never writes: the planner refuses
   writes on a new-format vdir in Plan 2. Test in Task 1.

## File structure

- Modify `crates/twydo-core/src/config.rs`: `[storage]` table, `StorageFormat`.
- Modify `crates/twydo-core/src/vdir.rs`: `load_as`, `LoadReport.format`, dispatch.
- Modify production call sites of `vdir::load` that hold a `Config` (listed in Task 1).
- Modify `crates/twydo-core/src/store/plan.rs`: refuse writes on a new-format vdir.
- Modify `crates/twydo-core/src/recur.rs`: `parse_strict`.
- Modify `crates/twydo-core/src/model/task.rs`: new optional `Task` and `Alarm` fields.
- Create `crates/twydo-core/src/model/own.rs`: the new-format reader and `classify`.
- Create `crates/twydo-core/src/edit/own.rs`: `apply_changes`, `new_task`, `Notice`.
- Create tests `crates/twydo-core/tests/own_read.rs`, `own_classify.rs`, `own_edit.rs`,
  `own_roundtrip.rs`, and synthetic fixtures under `crates/twydo-core/tests/data/own/`.

### Task 1: the storage format switch

**Files:** `config.rs`, `vdir.rs`, the call sites below, `store/plan.rs`; tests in
`crates/twydo-core/tests/config.rs`, `vdir.rs`, `plan.rs`.

**Interfaces:**
- Produces:
  - `#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
    #[serde(rename_all = "lowercase")] pub enum StorageFormat { #[default] Legacy, New }`.
  - `#[serde(deny_unknown_fields, default)] pub struct Storage { pub format: StorageFormat }` and
    `Config.storage: Storage` with `#[serde(default, skip_serializing)]` (clients do not see it
    until Plan 3).
  - `LoadReport.format: StorageFormat`; `pub fn load_as(root: &Path, format: StorageFormat) ->
    io::Result<LoadReport>`; `load(root)` = `load_as(root, StorageFormat::Legacy)`.
    `overlay_writes` reads with `self.format`.
  - `pub fn read_tasks(cal: &Calendar, collection: &str, path: &Path, format: StorageFormat) ->
    Vec<Task>` in `model` (dispatch: legacy → `tasks_from_calendar`, new → `own::tasks_from_calendar`).
    Until Task 3, `own::tasks_from_calendar` is `todo!()`-free: it returns the legacy reading
    with `blocked = Some("new format not implemented")` so the switch can be tested alone.
  - After loading all files, `load_as` runs `flag_duplicate_uids` (legacy) or
    `own::classify` (new; a no-op until Task 4).
- Call sites switched to `load_as(&cfg.vdir, cfg.storage.format)`: `retired.rs` (both uses
  with `cfg`), `sync/report.rs`, `sync/run.rs` (both), `daemon/src/server/publish.rs`, and the
  writer (`store/writer.rs`: the writer gets the format from its config at construction).
  `sync/hook.rs`, `form.rs`, `gate/relocate.rs` and test helpers keep the legacy default; the
  implementer lists any other call site found and its choice in the report.
- `store::plan::plan_in` returns `WriteError` blocked with "writes on the new storage format
  arrive in a later version" when `snap.config.storage.format == New`, before gating.

- [ ] **Step 1: Write the failing tests**
  - `config.rs`: no `[storage]` → `Legacy`; `[storage]\nformat = "new"` → `New`;
    `format = "2do"` → parse error naming the field; an unknown key in `[storage]` → error.
  - `vdir.rs`: `load_as(sample, New).format == New`; `load(sample).format == Legacy`.
  - `plan.rs`: any `Op::Edit` on a snapshot whose config has `format = New` → the refusal text.
- [ ] **Step 2: Run** `cargo test -p twydo-core --test config --test vdir --test plan`; expect
  compile errors.
- [ ] **Step 3: Implement** the interfaces above.
- [ ] **Step 4: Run** the same tests (pass), then `cargo test --workspace` (only the known
  failure).
- [ ] **Step 5: Commit** — `feat(core): add a per-vdir storage format switch`

### Task 2: strict RRULE parsing

**Files:** `recur.rs`; test `tests/recur.rs`.

**Interfaces:**
- Produces `pub fn parse_strict(raw: &str) -> Result<RRule, RecurError>`: reads the raw value
  (optional `RRULE:` prefix), and returns `Unsupported(<reason naming the part>)` for a missing
  or repeated `FREQ`, any repeated part name (case-insensitive), an empty value, a value
  `parse_rrule` rejects, `COUNT=0`, `COUNT` together with `UNTIL`, an `INTERVAL` outside
  1–1000, or anything `shape` rejects; otherwise the parsed rule. `parse_rrule` (legacy) is not
  changed.

- [ ] **Step 1: Failing tests** `strict_parsing_refuses_what_the_lenient_parser_accepts`:
  `FREQ=MONTHLY;BYMONTHDAY=-1` → Ok; `FREQ=MONTHLY;FREQ=WEEKLY`, `FREQ=MONTHLY;BYMONTHDAY=1;bymonthday=2`,
  `FREQ=DAILY;COUNT=0`, `FREQ=DAILY;COUNT=2;UNTIL=20270101`, `FREQ=WEEKLY;WKST=SU`,
  `FREQ=DAILY;INTERVAL=`, `INTERVAL=2` → `Err(Unsupported(_))`; each of those strings except
  the last two parses with `parse_rrule` (documenting the difference).
- [ ] **Step 2–4:** run `cargo test -p twydo-core --test recur` (fail, then pass).
- [ ] **Step 5: Commit** — `feat(core): parse repeat rules strictly for the new format`

### Task 3: the new-format reader

**Files:** `model/task.rs`, create `model/own.rs` (+ `pub mod own;` in `model/mod.rs`);
test `tests/own_read.rs`, fixtures `tests/data/own/read/*.ics`.

**Interfaces:**
- Consumes: `recur::parse_strict` (Task 2), `model::task` helpers (`date_field`,
  `read_alarms`, made `pub(crate)` as needed).
- Produces:
  - New `Task` fields, all `#[serde(default, skip_serializing_if = "Option::is_none")]`:
    `copy_of: Option<String>` (`X-TWYDO-COPY-OF`), `order: Option<i64>` (`X-TWYDO-ORDER`),
    `start_day: Option<u32>` (`X-TWYDO-START-DAY`, 1–31). The legacy reader sets them `None`.
  - New `Alarm` field `#[serde(default, skip_serializing_if = "std::ops::Not::not")]
    nominal: bool`: true when a relative `TRIGGER` duration uses only `W`/`D` units (RFC 5545
    §3.3.6 nominal days, e.g. `-P1D`), false for any `T` part (`-PT24H` is elapsed). Set by both
    readers (the legacy behaviour of `offset` is unchanged).
  - `pub fn tasks_from_calendar(cal: &Calendar, collection: &str, path: &Path) -> Vec<Task>` in
    `model::own`: one task per resource (master `VTODO`, as the legacy reader picks it).
    `start` = `DTSTART`; `due` = `DUE`; `kind` = `TaskKind::Task` always; `meta` default;
    `from_completion` = `X-TWYDO-REPEAT-FROM` equals `COMPLETION` (case-insensitive; any other
    value → warning, false); `parent` = the `RELATED-TO` with `RELTYPE=PARENT` or no `RELTYPE`;
    `rrule` raw as now; `custom_alert` = the single Twydo-editable alert: exactly one `VALARM`
    whose `TRIGGER` is relative with `RELATED=END` and a whole-minute non-positive offset →
    `Minutes`, none → `None`, otherwise `Unsupported`. Invalid `X-TWYDO-ORDER`/`START-DAY`
    values → warning, `None`. `blocked` is left to `classify` (Task 4).

- [ ] **Step 1: Failing tests** over fixtures (synthetic titles):
  - `reads_dates_parent_and_twydo_properties`: `DTSTART;VALUE=DATE:20270301`,
    `DUE;VALUE=DATE:20270310`, `RELATED-TO;RELTYPE=PARENT:<p>`, `X-TWYDO-ORDER:3`,
    `X-TWYDO-COPY-OF:<u>`, `X-TWYDO-START-DAY:30`, `X-TWYDO-REPEAT-FROM:COMPLETION` → the fields
    above, `kind == Task`.
  - `a_start_is_dtstart_even_with_2do_metadata`: a file with `X-2DOAPP-METADATA` JSON
    `StartDate` differing from `DTSTART` → `start` is `DTSTART` (no metadata reading).
  - `alarm_durations_keep_nominal_days_apart`: `TRIGGER;RELATED=END:-P1D` → `nominal == true`,
    `TRIGGER;RELATED=END:-PT24H` → `false`, both `offset == -24h`; `custom_alert` of a single
    `RELATED=END:-PT30M` alarm is `Minutes(30)`.
  - `unknown_properties_do_not_block`: an `X-OTHER-APP:1` property and an `X-FOO` component →
    `blocked == None`, no warning.
- [ ] **Step 2–4:** `cargo test -p twydo-core --test own_read`; then `cargo test --workspace`
  and, if the schema test reports it stale, re-bless it and check the diff only adds optional
  fields.
- [ ] **Step 5: Commit** — `feat(core): read tasks in the new storage format`

### Task 4: read-only classification and the two-level limit

**Files:** `model/own.rs`; test `tests/own_classify.rs`, fixture vdirs under
`tests/data/own/classify/`.

**Interfaces:**
- Produces `pub fn classify(tasks: &mut [Task], cals: &HashMap<PathBuf, Calendar>)` (or an
  equivalent that has each task's parsed component; the implementer picks the carrier and
  names it in the report), run by `vdir::load_as(.., New)` and `overlay_writes` after all files
  are read. It sets `blocked` (first matching reason wins, in this order) and, for display only,
  `parent`:
  1. `X-2DOAPP-METADATA` present → `"2Do format"`;
  2. more than one `VTODO`, `RECURRENCE-ID`, `RDATE` or `EXDATE` → `"recurrence overrides or
     extra dates are not supported"`;
  3. `STATUS:IN-PROCESS` → `"status in progress is not supported"`; `STATUS:CANCELLED` →
     `"cancelled"`;
  4. more than one parent link → `"more than one parent"`;
  5. the UID appears in more than one resource → `"duplicate UID"` on every copy, and none is
     used as a parent: children naming it get `parent = None` and reason 7;
  6. `RRULE` present and `parse_strict` fails, or its `UNTIL` form does not match the anchor
     (design §4: date anchor ↔ date `UNTIL`, floating ↔ floating, UTC/zoned ↔ UTC) →
     `"repeat rule not supported: <reason>"`;
  7. parent link names no loaded task → `"parent not found"`, `parent = None` (shown
     top-level);
  8. parent chain returns to the task → `"parent cycle"`, `parent = None` for every member;
  9. the parent itself has a parent → `"third level"`, `parent` = the top task's UID (shown as
     a child of the top task);
  10. `DTSTART` and `DUE` of different value types (date vs date-time), or `DUE` not strictly
      after `DTSTART` → `"start and due do not fit together"`.
  Tasks without a reason keep `blocked = None`. A legacy `vdir::load` never runs `classify`.

- [ ] **Step 1: Failing tests**, one per reason (10 tests) plus
  `a_clean_family_is_writable` (parent + two subtasks, nothing blocked) and
  `classification_is_redone_after_overlay` (an `overlay_writes` that removes a duplicate clears
  `"duplicate UID"` on the survivor).
- [ ] **Step 2–4:** `cargo test -p twydo-core --test own_classify` (fail, then pass).
- [ ] **Step 5: Commit** — `feat(core): mark unsupported new-format data read-only`

### Task 5: field edits in the new format

**Files:** create `edit/own.rs` (+ `pub mod own;` in `edit/mod.rs`); test `tests/own_edit.rs`.

**Interfaces:**
- Consumes: `edit::Change`, `edit::Due`, `RepeatSpec`, `recur::{shape, with_day, DayEdit}`,
  `edit::touch`, `edit::complete::rule_text`, `model::AlertOffset`.
- Produces:
  - `#[derive(Debug, Clone, PartialEq, Eq)] pub enum Notice { StartTimeDropped,
    StartAtMidnight, StartConverted { from: String, to: String }, UntilConverted }` with a
    `Display` giving one user-facing sentence each.
  - `pub fn apply_changes(cal: &mut Calendar, changes: &[Change], now: DateTime<Utc>, tz: Tz)
    -> Result<Vec<Notice>, EditError>`: all or nothing, `touch` once, changes in order, every
    untouched line keeps its bytes. Rules:
    - `Summary`: non-empty. `Description(None | Some(""))` removes `DESCRIPTION`.
    - `Due`/`Start` follow the design §4 start/due table and time-form rules exactly. A due
      edit on a repeating task runs `with_day(.., DayEdit::DueEdited)` and writes the result;
      its refusal refuses the edit.
    - Orphan refusals (design §4): clearing the last date of a repeating task ("remove the
      repeat first"), clearing the due with a `RELATED=END` alert ("remove the alert first"),
      clearing the start with a start-relative alert ("remove the alert first").
    - `Repeat(Some(spec))`: needs a due or a start (else `"set a due or start date first"`);
      rule = `with_day(spec.rule, anchor date, spec.from_completion, DayEdit::Chosen)`; a date
      `UNTIL` on a timed anchor is converted to the end of that day in the anchor's form
      (floating `…T235959`; zoned: 23:59:59 in the anchor's zone as UTC; UTC: `…T235959Z`) with
      `Notice::UntilConverted`; `X-TWYDO-REPEAT-FROM:COMPLETION` set or removed.
      `Repeat(None)` removes `RRULE`, `X-TWYDO-REPEAT-FROM` and `X-TWYDO-START-DAY`.
    - `RepeatInterval(n)`: sets `INTERVAL` (omitted when 1); the result must pass `shape`.
    - `Alert(Some(m))`: needs a due; replaces the Twydo-editable alert (or adds one) as
      `BEGIN:VALARM`, `ACTION:DISPLAY`, `DESCRIPTION:<summary>`, `TRIGGER;RELATED=END:-PT<m>M`;
      `Alert(None)` removes it; a task whose `custom_alert` is `Unsupported` → refused.
    - `Kind(_)` → `Unsupported("the new format has no task types")`.
    - A `TZID` is only ever written when the file's `DUE` already uses it (start conversion),
      so no `VTIMEZONE` is introduced; the writer asserts this (refusal, never a bare `TZID`).

- [ ] **Step 1: Failing tests** (fixture: synthetic task, `tz` = Europe/Warsaw):
  - `start_due_table`: due `DUE;VALUE=DATE:20270310` + `Start(Date 2027-03-01)` → stored;
    + `Start(Time 2027-03-01T09:00)` → `DTSTART;VALUE=DATE:20270301`, `[StartTimeDropped]`;
    due `DUE;TZID=Europe/Warsaw:20270310T170000` + `Start(Date 2027-03-01)` →
    `DTSTART;TZID=Europe/Warsaw:20270301T000000`, `[StartAtMidnight]`; due `DUE:20270310T160000Z`
    + `Start(Time 2027-03-01T09:00)` → `DTSTART:20270301T080000Z`, `[StartConverted{..}]`;
    date due + start on the due's day → `Err`; floating due `20270310T170000` + start
    `…T170000` → `Err`, `…T165900` → Ok; start 2027-03-05 then `Due(Date 2027-03-01)` → `Err`;
    clearing the due keeps `DTSTART`'s bytes; clearing the start removes only `DTSTART`.
  - `orphan_edits_are_refused`: the three refusals above, each leaving `cal` unchanged.
  - `repeats_are_written_with_their_day`: due 2027-01-31 + `Repeat(monthly)` →
    `RRULE:FREQ=MONTHLY;BYMONTHDAY=-1`, no `X-TWYDO-REPEAT-FROM`; with `from_completion` →
    `RRULE:FREQ=MONTHLY` and `X-TWYDO-REPEAT-FROM:COMPLETION`; floating due 2027-01-15T09:00 +
    `Repeat(monthly until 2027-06-30)` → `RRULE:FREQ=MONTHLY;BYMONTHDAY=15;UNTIL=20270630T235959`,
    `[UntilConverted]`; no dates + `Repeat` → `Err`; editing the due of
    `FREQ=MONTHLY;BYMONTHDAY=-1` to 2027-02-15 → `BYMONTHDAY=15`.
  - `alerts_count_from_the_due`: `Alert(Some(30))` writes the four `VALARM` lines above and no
    `X-2DOAPP-*`; without a due → `Err`.
  - `no_task_types`: `Kind(Checklist)` → `Err`.
  - `untouched_lines_keep_their_bytes`: a file with folded lines, an `X-OTHER-APP` property and
    CRLF endings; a `Summary` edit changes only `SUMMARY`, `DTSTAMP`, `LAST-MODIFIED`.
- [ ] **Step 2–4:** `cargo test -p twydo-core --test own_edit` (fail, then pass).
- [ ] **Step 5: Commit** — `feat(core): edit tasks in the new storage format`

### Task 6: creating tasks in the new format

**Files:** `edit/own.rs`; test `tests/own_edit.rs`.

**Interfaces:**
- Produces `pub fn new_task(t: &NewTask, uid: &str, order: Option<i64>, now: DateTime<Utc>,
  tz: Tz) -> Result<(Calendar, Vec<Notice>), EditError>`: `VERSION`, Twydo's `PRODID` (as the
  legacy creator), `CALSCALE`; a `VTODO` with `UID`, `DTSTAMP`, `CREATED`, `LAST-MODIFIED`,
  `SEQUENCE:0`, `SUMMARY`, `STATUS:NEEDS-ACTION`, `DESCRIPTION` only when non-empty,
  `RELATED-TO;RELTYPE=PARENT` when `t.parent` is set, `X-TWYDO-ORDER` when `order` is given,
  then dates and repeat through the Task 5 rules (same notices and refusals).
  `t.kind` other than `Task` → `Unsupported("the new format has no task types")`.

- [ ] **Step 1: Failing tests** `creates_plain_and_subtask_files`: a plain task has no
  `DESCRIPTION`, no `X-2DOAPP-`, no `RELATED-TO`; a subtask with `order = Some(2)` has
  `RELATED-TO;RELTYPE=PARENT:<p>` and `X-TWYDO-ORDER:2`; a task with due 2027-01-31 and
  `Repeat(monthly)` has `RRULE:FREQ=MONTHLY;BYMONTHDAY=-1`; reading each back with
  `own::tasks_from_calendar` gives the same fields.
- [ ] **Step 2–4:** `cargo test -p twydo-core --test own_edit`.
- [ ] **Step 5: Commit** — `feat(core): create tasks in the new storage format`

## Review fixes (Codex plan review, 2026-12-10)

Codex reviewed Plan 2 while Tasks 1–5 were already committed. Tasks R1–R4 fix its blocking
items in the committed code and run before Task 7; Task 7 below is amended. Rulings that
replace earlier ones: a date-only start with a UTC due is **00:00Z** (midnight in the due's
zone, §4), not configured-zone midnight; journal recovery and held conflict choices are **not**
run on a new-format vdir (unfinished legacy work must be finished under `legacy`); a zero
`RELATED=END` alert reads as `CustomAlert::AtDue` (editable and removable, never created).

### Task R1: one storage format per daemon, and no write path around the refusal

**Files:** `crates/twydo-daemon/src/server/config.rs`, `server/mod.rs`, `server/writes.rs`,
`server/permissions.rs`; `crates/twydo-core/src/store/{writer.rs,journal.rs}`,
`sync/{resolve.rs,hook.rs}`; tests beside them.

- The storage format is bound to the daemon instance like `vdir` and the write mode: a config
  reload that changes `[storage] format` is reported as needing a restart and the running
  daemon keeps its startup format everywhere (publisher, writer, queue, checks).
- On a new-format vdir: journal recovery (`recover`/`recover_locked`, including resuming a
  pending retirement), sync conflict resolution that applies a held choice, and any other
  path that applies stored bytes are refused before they touch a file, with
  `NEW_FORMAT_REFUSAL` plus "finish pending work with format = \"legacy\" first" when the
  journal or retirement state is not empty. Daemon start with pending work under `new`
  reports that and serves read-only.
- Write admission is shared: `tdo op check`, the daemon's permission/probe paths, queue entry
  and undo/redo entry refuse on the new format before any gate, speculative 2Do parsing
  (`gate/relocate.rs`) or enqueue; a refused op leaves no queued or inverse entry.
- Tests: a prepared journal entry, a pending retirement and a held conflict choice, each left
  untouched by daemon start/sync under `new`; a live config flip legacy→new and new→legacy is
  restart-needed and changes nothing; check/apply agree; a refused undo enqueues nothing.
- Commit — `fix: bind the storage format to the daemon and fence recovery`

### Task R2: the snapshot keeps the new-format model

**Files:** `crates/twydo-core/src/views.rs`, `crates/twydo-daemon/src/protocol/wire.rs`;
tests in `tests/views.rs` and the daemon's wire tests.

- `Snapshot::new` applies legacy kind inference (plain task with children → project, the
  untyped-parent warning) only for a legacy `LoadReport`; a new-format report keeps `kind`,
  `blocked`, `parent` and warnings exactly as `classify` left them. `LoadReport.format` decides.
- The client-side rebuild in `wire.rs` reconstructs indexes from the received tasks without
  re-running inference (the published tasks are already normalized), whatever the format.
- Tests: a clean family and a blocked family loaded with `New` keep their fields through
  `Snapshot::new`, JSON serialization, deserialization and the client rebuild; the legacy
  inference tests stay unchanged.
- Commit — `fix(core): keep the new-format model in snapshots`

### Task R3: classification from the raw components, with the configured zone

**Files:** `crates/twydo-core/src/model/own.rs`, `vdir.rs`, `recur.rs`; test
`tests/own_classify.rs`, `tests/recur.rs`.

- `load_as(root, format, tz: Tz)` (all call sites pass `cfg.tz()`; legacy ignores it) and
  `LoadReport.tz` so `overlay_writes` classifies with it; `classify(tasks, sources, tz)`.
- Facts come from the original components before field extraction; new reasons, after
  reason 2 and before status unless noted: more than one `RRULE`, `DUE`, `DTSTART`,
  `STATUS` or `X-TWYDO-*` singleton property ("repeated <NAME>"); a missing or blank `UID`
  ("missing UID"); a date property that does not parse ("invalid <NAME>"); a `STATUS` other
  than `NEEDS-ACTION`/`COMPLETED` (reason 3 extended: `IN-PROCESS` and `CANCELLED` keep their
  texts, others "status <value> is not supported").
- Duplicate UIDs count distinct resource paths per UID over every `UID` property of every
  resource (a resource with UIDs A and B makes another resource with B a duplicate).
- Reason 6 checks the rule **with its repeat mode**: plain `FREQ=MONTHLY`/`FREQ=YEARLY`
  without `X-TWYDO-REPEAT-FROM:COMPLETION` is unsupported (§7: plain monthly/yearly are after
  done only). `parse_strict` refuses empty parts (`FREQ=DAILY;;COUNT=2`).
- A parent in another collection is treated as missing ("parent in another list", shown
  top-level, §5).
- Reason 10 uses `tz`: floating values are read in `tz`; an unknown `TZID` resolves as local
  time in `tz` with a warning (§4), not a block; values in two different zones compare by
  instant (allowed on read; Twydo's writer converts on the next start edit); date vs
  date-time stays blocked. Identity exclusion and tree repair run regardless of the reason
  shown.
- Tests: each new reason; the A/B multi-UID case; `09:00` floating start with a Warsaw
  `10:00` due under Warsaw → writable; unknown zone → warning, writable when ordered; plain
  due-based monthly → blocked, plain after-done monthly → writable; a multi-fault file shows
  its first reason and is still excluded from parents.
- Commit — `fix(core): classify new-format data from its raw components`

### Task R4: edits keep instants, rules and alarm durations exact

**Files:** `crates/twydo-core/src/edit/own.rs`, `model/task.rs`, `model/own.rs`; tests
`tests/own_edit.rs`, `tests/own_read.rs`; schema re-bless.

- A date-only start with a UTC due is `00:00Z` on that date (`Notice::StartAtMidnight`); with
  a zoned due, 00:00 in that zone; with a floating due, floating 00:00.
- Every conversion that changes a value's form must round-trip to the same instant; a
  conversion that cannot (a fold or gap under the §7 DST policy, e.g. `20271031T013000Z` into
  Warsaw wall time) refuses the edit atomically.
- Clearing the due of a repeating task with a start re-applies the "writing the day" table
  with the start as the anchor (Jan 1 start, Jan 31 due, `BYMONTHDAY=-1`, clear due →
  `BYMONTHDAY=1`); the final written rule must pass `parse_strict` and the reason-6 checks
  (e.g. a `RepeatSpec` with `End::Count(0)` is refused).
- `X-TWYDO-START-DAY` is kept when a conversion changes only the start's form and not its
  calendar date (Feb 28 start remembering 31 survives the due gaining a time).
- Alarm durations become lossless: replace `Alarm.nominal: bool` with
  `#[serde(default, skip_serializing_if = "is_zero")] days: i64`, the signed nominal day
  part (weeks × 7 + days); `offset` keeps the total as now for legacy use; the elapsed part is
  `offset − days × 24 h`. `-P1DT2H` → days −1, offset −26 h; `-PT26H` → days 0, offset −26 h.
- A single `RELATED=END` zero-offset alarm reads as `CustomAlert::AtDue`: `Alert(None)`
  removes it, `Alert(Some(30))` replaces it with the 30-minute alarm (one `VALARM`, never two).
- Tests for each, read back through `own::tasks_from_calendar`; re-bless the schema (optional
  field change only; `nominal` was never released).
- Commit — `fix(core): keep instants, repeat days and alarm durations exact`

### Task 7: round trip over a new-format vdir

**Files:** test `tests/own_roundtrip.rs`, fixture vdir `tests/data/own/vdir/` (two lists, a
parent with three subtasks — dated, undated, completed copy — a repeating last-day task with a
start and `RELATED=END` alert, a timed zoned task with its `VTIMEZONE`, an unknown `X-`
property, and one read-only 2Do-format task).

- [ ] **Step 1: Tests**
  - `loads_the_vdir`: `load_as(.., New)` gives the expected parents, orders, copies, start
    days, alerts, and exactly one blocked task (`"2Do format"`).
  - `every_field_edit_round_trips`: for each writable task and each `Change` that applies,
    assert the **exact output bytes**: the input bytes with named replacements only (the
    changed properties at their component paths, including coupled `DTSTART`/`RRULE`
    changes and an inserted `VALARM`, plus `DTSTAMP`, `LAST-MODIFIED`), order, folding,
    repeated identical lines and line endings preserved; read back through
    `own::tasks_from_calendar` and through `load_as` + `Snapshot::new` (the published shape).
    The fixtures add an unknown nested component, repeated identical lines, folded content and
    a supplied `VTIMEZONE`.
  - `refused_edits_preserve_the_input`: each refusal returns the input bytes unchanged.
  - `serialize_of_an_unedited_file_is_identical`: parse → serialize gives the same bytes for
    every fixture file.
- [ ] **Step 2: Run** `cargo test -p twydo-core --test own_roundtrip`, then
  `cargo test --workspace` (only the known failure) and
  `cargo clippy --workspace --all-targets`.
- [ ] **Step 3: Commit** — `test(core): round-trip a new-format vdir`
