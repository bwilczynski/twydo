# Twydo's own data model: Plan 4a (the offline import engine)

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Given a snapshot directory of a frozen 2Do-format account and the old configuration,
compute exactly what the import would write and prove, before anything is written, that no data
is lost and no reminder moves (spec §11 steps 1–4 and 7, offline). This is the engine behind
`tdo import --dry-run`; Plan 4b adds the transport.

**Architecture:** A new module `twydo_core::import` reads a snapshot directory and inspects every
resource body directly, classifies it (quarantined / preserved read-only / converted), converts
it with byte-preserving `ical` edits, verifies the bytes it did not mean to change, then builds
two `Snapshot`s (old: legacy reader and rules; new: the converted account read as the new
format) and compares deliveries, digest, projections, views and families. The result is an
`Outcome`: payloads to write, a report, blocking reasons and the list config to print. 2Do
semantics are reached only through `twydo_core::legacy`.

**Tech Stack:** Rust (`twydo-core`), `sha2`, `serde_json`, `toml`.

**Spec:** `docs/superpowers/specs/2026-12-09-own-data-model-design.md` (§11 steps 1–4 and 7, §4
and §7 for conversion, §6 for views, §10, §12). Earlier plans: [roadmap and Plan 1](2026-12-10-own-data-model.md),
[Plan 2](2026-12-10-own-data-model-plan2.md), [Plan 3a](2026-12-10-own-data-model-plan3a.md),
[Plan 3b](2026-12-10-own-data-model-plan3b.md). A first draft covering all of §11 was reviewed by
Codex; its findings are folded in here (Part A) or carried to Plan 4b (last section).

## Global Constraints

The roadmap's and earlier plans' constraints apply unchanged. In particular:
- No personal data in the repository: synthetic titles and dates only (`AGENTS.md`). Inputs are
  the synthetic fixtures under `fixtures/` and synthetic resources built in tests.
- Commit messages pass commitlint: `type(scope): subject`, lowercase subject, no full stop,
  header ≤ 100 characters, body lines ≤ 100 characters. No agent attribution lines.
- Cargo target directory is never under `/tmp`.
- Legacy behaviour is unchanged: every existing suite passes. Additions to existing modules
  (`remind`, `edit::own` visibility) change no existing output.
- Plan 4a performs no network access and writes only under a caller-given scratch directory.
- The importer reaches 2Do-format semantics only through `twydo_core::legacy` (Task 1); the
  physical move of that code is a Plan 5 deliverable (roadmap amended).
- Known pre-existing failure, out of scope: `tdo --test cli sync::sync_prints_unshown_refusals_once`.

## Calls made in this plan (for the user's review)

1. **Split.** Plan 4 becomes 4a (this, offline) and 4b (download, freeze, import mode, writes,
   manifest, resume, reconcile, `tdo import`), written against the code once 4a is merged. The
   roadmap's Plan 4 row is amended, and the physical move of legacy code goes to Plan 5 with a
   dependency test that 4a starts.
2. **Resources are identified by `(collection id, href)`**, never by UID: inventory, classes,
   quarantine and acceptance all use that key (`ResourceKey`). Acceptance names a resource as
   `<collection id>/<file>` or, when it has exactly one VTODO with a unique UID, by that UID.
3. **Nominal-day alerts become elapsed** (anti-goal "a reminder firing at a different instant").
   The legacy notifier adds a relative trigger as elapsed time; the new format reads `-P1D` as a
   calendar day (Plan 3b call 10). So a converted relative trigger with a day or week part is
   rewritten to the same total as hours (`-P1D` → `-PT24H`, `-P1DT2H` → `-PT26H`, `-P1W` →
   `-PT168H`) and reported. New alerts written after the import keep nominal days.
4. **The calendar-step start move is an allowed projection difference** (user decision §3.7):
   legacy moves a start by the due's elapsed days (the captured yearly 1 March task with a
   13 February start becomes 14 February), the new rule keeps the 13th. Allowed only when the
   new start equals the old start shifted by the calendar step between the old and new due,
   computed independently with `recur::step_between` and `recur::shift`.
5. **Today with a future start** (§6): legacy leaves out every not-yet-started task, the new
   predicate keeps an overdue or due-today task whatever its start. Allowed only when, at the
   sample instant, the task is open, eligible, overdue or due today, and its start is after the
   sample instant. The spec's list names "due today"; overdue follows from the same §6 rule and
   is listed in the report under its own heading.
6. **A read-only resource whose deliveries change blocks the import** (spec §11 step 4); it is
   not quarantined. The remedy is to fix it in the old account and take a new snapshot. (The
   draft's automatic quarantine is withdrawn.)
7. **Unrepresentable data is preserved read-only rather than guessed**: a start that cannot be
   written in the due's form (unknown zone, nonexistent local time), a dangling parent link, a
   task on a cycle, a parent in another list, a parent that is quarantined or missing, ambiguous
   series identity, a resource with
   VTODOs of more than one UID, an invalid date, a duplicate singleton property, unreadable 2Do
   metadata. Each of these stays read-only in the new account (§10 already marks them: they
   carry 2Do metadata or a structural defect); Task 5 proves every preserved resource reads as
   read-only under the new reader. A child of a merely read-only parent, or hanging from a
   cycle, is not preserved: the new reader leaves it writable, so it converts (a child of a
   cycle keeps its link).
8. **A dropped start must not orphan an alert**: a start at or after the due is dropped
   (§11), except when the task has a start-relative alert under legacy rules; then the
   resource is preserved read-only.
9. **Comparison window**: deliveries and digest from `now − catch_up_hours` (what a catch-up
   after the switch could still deliver) to `now + 730 days`; views sampled at local 00:00 and
   12:00 of each of the next 60 days and at each timed start or due in that range and one
   second before it. Each test pins its own `now` so it exercises real events.
10. **The new config must agree with the old on everything reminders depend on**: `timezone`,
    `morning_time`, `work_days`, `week_start` and `[notifications]` (`enabled`,
    `catch_up_hours`). Otherwise the import is refused before classifying, naming the field.
11. **Series identity** (from raw legacy facts, `legacy::series_id`): a *copy* is a completed
    task with no `RRULE` whose `RUID` is non-empty and differs from its UID. Its live task is the
    task whose UID equals the `RUID`, else the unique task with an `RRULE` whose own `RUID`
    equals it. None: the copy becomes an ordinary completed task, reported under "history
    without a live series". More than one: the copy is preserved read-only ("ambiguous
    series"). A completed task that keeps its `RRULE` (ended in place) is never a copy.
12. **Family order**: each converted family is renumbered `X-TWYDO-ORDER` 1..n in the legacy
    display order (`views::compare_items` on the legacy snapshot), flattened grandchildren
    placed after the direct children, middle parents in legacy order and each one's children
    in legacy order. The comparison checks order as a subsequence relation, so renumbering
    alone is never a difference. Top-level tasks get no order.
13. **Stamps are not touched** (format change, not an edit): `LAST-MODIFIED`, `DTSTAMP`,
    `SEQUENCE`, `CREATED`, `COMPLETED` keep their bytes; `PRODID` becomes Twydo's (§4).
14. **Projection oracle**: the old side uses `legacy::complete_recurring`; where it refuses a
    task (zoned, start-only, token metadata), the old due comes from `legacy::next_due` and
    only the due and its reminders are compared, listed under "projections by date only". If
    both refuse, the projection is listed as not run. Ending (`COUNT`/`UNTIL`) must agree.

## Review Focus

1. **A 2Do task whose JSON metadata has no `StartDate` but whose `DTSTART` differs from `DUE`**:
   the 2Do reading says "no start", so the new file has no `DTSTART` and alerts counted from the
   due fire at the same instant. Test in Task 3.
2. **A legacy `RELATED=END` alert on a task with no due** fires nothing under legacy rules but
   would fire from the start under the new fallback: a gained delivery, reported as an
   unexpected difference naming the task. Test in Task 4.
3. **Two snapshot hrefs that decode to the same name, or a resource called `color`**: snapshot
   files are named by index, never by href, so nothing collides. Test in Task 1.
4. **A source resource whose bytes are not valid UTF-8 or use LF line endings**: it is
   classified on its bytes, converted resources keep their line endings, and the byte check
   still passes. Test in Task 3.
5. **An old config entry for a list that no longer exists**: the printed config leaves it out
   and the report names it. Test in Task 5.

---

## File structure

- Create `crates/twydo-core/src/legacy.rs`: re-exports and small raw-fact readers (Task 1).
- Create `crates/twydo-core/src/import/`: `mod.rs` (`ImportError`, `ResourceKey`, `Options`,
  `Outcome`, `plan_import`), `snapshot.rs`, `inspect.rs` (raw body facts), `classify.rs`
  (classes and the rule decision), `convert.rs`, `verify.rs` (byte check), `compare.rs`,
  `report.rs` (report and printed config).
- Modify `crates/twydo-core/src/remind.rs` (`digest_members`), `crates/twydo-core/src/edit/own.rs`
  (`reconcile_start` and `fit_until` become `pub(crate)`), `crates/twydo-core/src/lib.rs`.
- Modify `docs/superpowers/plans/2026-12-10-own-data-model.md` (roadmap row, Task 1).
- Tests: `crates/twydo-core/tests/import_*.rs`; helpers in `crates/twydo-core/tests/common/import.rs`:
  `fixture(rel) -> PathBuf` (a state directory under `fixtures/`), `snapshot_from(lists: &[(&str,
  &Path)]) -> TempDir` (a snapshot directory from fixture list folders, synthetic hrefs and
  etags), `synthetic(uid, lines: &[&str]) -> Vec<u8>` (a CRLF VTODO resource),
  `old_config(lists) -> Config` (legacy, `Europe/Warsaw`), `new_config() -> Config` (same
  settings, `format = "new"`).

Existing public pieces used (verified on `own-model`): `vdir::load_as`, `views::{Snapshot,
build_view, View, Expansion, compare_items}`, `remind::{timed_in, eligible}`,
`edit::own::{complete_repeating, Notice}`, `edit::complete::{next_due, complete_recurring}`,
`recur::{parse_strict, shape, with_day, DayEdit, step_between, shift, occurrence}`,
`model::own::classify`, `model::alert::is_auto_alarm`, `ical::{parse, serialize}`.

---

### Task 1: legacy facade, snapshot directory, digest members

**Files:**
- Create: `crates/twydo-core/src/legacy.rs`, `crates/twydo-core/src/import/mod.rs`,
  `crates/twydo-core/src/import/snapshot.rs`
- Modify: `crates/twydo-core/src/lib.rs`, `crates/twydo-core/src/remind.rs`,
  `docs/superpowers/plans/2026-12-10-own-data-model.md`
- Test: `crates/twydo-core/tests/import_snapshot.rs`, `crates/twydo-core/tests/remind.rs`,
  `crates/twydo-core/tests/import_boundary.rs`

**Interfaces:**
- Produces:
  - `legacy`: `pub use` of `model::task::tasks_from_calendar`, `model::meta::{Metadata,
    MetaFormat, parse_metadata}`, `model::alert::is_auto_alarm`, `edit::complete::{next_due,
    complete_recurring}`, `model::repeat::{parse_rrule, RRule}`; and
    - `pub fn load(dir: &Path, tz: Tz) -> io::Result<LoadReport>` (`vdir::load_as(dir,
      StorageFormat::Legacy, tz)`);
    - `pub fn snapshot(report: LoadReport, cfg: Config) -> Snapshot` (config forced to
      `format = Legacy`);
    - `pub fn series_id(t: &Task) -> Option<String>` (the JSON `RUID`, `None` when absent,
      empty or the metadata is unreadable);
    - `pub fn display_order(t: &Task) -> i64` (`Metadata::display_order`);
    - `pub fn is_checklist(t: &Task) -> bool`.
  - `remind::digest_members(snap: &Snapshot, today: NaiveDate, tz: Tz) -> Vec<String>`: the UIDs
    the digest for `today` selects, in its order, without the `DIGEST_LINES` cut; the private
    `digest` uses it, output unchanged.
  - `import::ResourceKey { pub collection: String, pub href: String }` (`Ord`, `Display` as
    `<collection>/<file name>`).
  - `import::ImportError` (thiserror): `Refused(String)` "{0}", `Changed(String)` "the snapshot
    changed: {0}", `Io(#[from] io::Error)` "{0}".
  - `import::snapshot::SourceSnapshot { format: u32 (=1), source_url: String, username: String,
    downloaded: DateTime<Utc>, collections: Vec<SourceCollection> }`,
    `SourceCollection { id, href, name: Option<String>, color: Option<String>, resources:
    Vec<SourceResource> }`, `SourceResource { href, etag, file, sha256 }` where `file` is
    `r<n>.ics` by position (call 2, Review Focus 3). On disk: `<dir>/snapshot.json`,
    `<dir>/files/<collection id>/r<n>.ics`.
  - `SourceSnapshot::load(dir) -> Result<(SourceSnapshot, String), ImportError>`: validates
    format, unique collection ids that are safe single path components (no `/`, `.`, `..`,
    leading `.`), unique hrefs, every file present (not a symlink) with its `sha256`; returns the
    hash (hex SHA-256 of `snapshot.json`). Extra files are refused.
  - `SourceSnapshot::save(&self, dir, bodies: &BTreeMap<ResourceKey, Vec<u8>>) -> Result<String,
    ImportError>`: bodies first, `snapshot.json` last via write-to-temp, fsync, rename.
  - `SourceSnapshot::body(&self, dir, key) -> Result<Vec<u8>, ImportError>`.
  - `SourceSnapshot::stage(&self, dir, into: &Path, bodies: impl Fn(&ResourceKey) ->
    Option<Vec<u8>>) -> io::Result<()>`: writes a vdir (`<id>/<file>`, plus `displayname` and
    `color` files when known) for `vdir::load_as`; `bodies` returning `None` leaves a resource out.

- [ ] **Step 1: Write the failing tests**

```rust
#[test] fn snapshot_round_trips_and_hash_is_stable() {}
#[test] fn snapshot_load_refuses_a_changed_or_missing_file() {
    // flip one byte: Err(Changed(m)), m names "<id>/r0.ics"; delete one: same
}
#[test] fn snapshot_load_refuses_unsafe_ids_duplicate_hrefs_symlinks_and_extra_files() {}
#[test] fn colliding_hrefs_and_metadata_names_get_distinct_files() {
    // hrefs ".../a%20b.ics" and ".../a b.ics", and ".../color": three files r0..r2, all staged
}
#[test] fn staged_snapshot_loads_with_the_legacy_reader() {
    // fixture complete/recurrence-profiles/seed: same UID set as vdir::load_as(fixture, Legacy)
}
// tests/remind.rs
#[test] fn digest_members_lists_every_overdue_and_due_today_task() {
    // seven tasks due on or before 2027-03-10: all seven, in digest order
}
```

- [ ] **Step 2: Run** `cargo test -p twydo-core --test import_snapshot --test remind` — FAIL.
- [ ] **Step 3: Implement.** `legacy.rs` starts with the doc comment: "Everything the importer
  needs from the 2Do format. Plan 5 moves the code behind these names into this module; only the
  importer may use it."
- [ ] **Step 4: Add `import_boundary.rs`**: `importer_reaches_2do_only_through_legacy` parses
  every `src/import/**/*.rs` and fails on a `use` or path naming `model::meta`, `meta_edit`,
  `edit::complete`, `tasks_from_calendar`, `MetaJson` or `X-2DOAPP` outside a `crate::legacy::`
  path or a string literal in `inspect.rs`/`convert.rs` (the property names conversion
  removes). `legacy_facade_names_are_used_only_by_the_importer` fails when any file outside
  `src/import/` and `src/legacy.rs` uses `crate::legacy`.
- [ ] **Step 5: Amend the roadmap**: in `2026-12-10-own-data-model.md`, the Plan 4 row becomes
  "**4a. Import engine** ([plan](2026-12-11-own-data-model-plan4a.md)) / **4b. Import transport**"
  with the 4a scope (§11 steps 1–4 and 7 offline) and 4b scope (snapshot download, freeze check,
  import mode, writes, manifest, resume, reconcile, `tdo import`); move "legacy semantics moved
  under one importer-owned module" to the Plan 5 row as "the code behind `twydo_core::legacy`
  moved into it; `import_boundary` tests stay green".
- [ ] **Step 6: Run** `cargo test -p twydo-core --test import_snapshot --test remind --test
  import_boundary` — PASS.
- [ ] **Step 7: Commit** `feat(core): add the legacy facade and the import snapshot layout`

### Task 2: inspection and classification

**Files:**
- Create: `crates/twydo-core/src/import/inspect.rs`, `crates/twydo-core/src/import/classify.rs`
- Test: `crates/twydo-core/tests/import_classify.rs`

**Interfaces:**
- Consumes: Task 1.
- Produces:
  - `inspect::Facts { parsed: Option<Calendar>, todos: usize, uids: Vec<String> (one per VTODO,
    in order), other_components: Vec<String>, overrides: bool, rdate_exdate: bool, status:
    Option<String>, parent_links: usize, duplicate_singletons: Vec<String>, invalid_dates:
    Vec<String>, unreadable_meta: bool, valarm_count: usize }` and `pub fn inspect(bytes: &[u8])
    -> Facts`. Singletons checked: `UID`, `SUMMARY`, `DESCRIPTION`, `DUE`, `DTSTART`,
    `STATUS`, `COMPLETED`, `RRULE`, `CREATED`, `LAST-MODIFIED`, `DTSTAMP`, `SEQUENCE`.
  - `classify::Class { Quarantined(String), ReadOnly(String), Converted }`.
  - `classify::rule_for(t: &Task, from_completion: bool) -> Result<Option<RRule>, String>`: the
    rule the new file carries (call: an explicit `BYMONTHDAY`/`BYDAY`/`BYSETPOS` and the end kept;
    plain `FREQ=MONTHLY`/`YEARLY` counted from the due gets `recur::with_day(rule, due date (or
    start date), false, DayEdit::Chosen)`; a plain after-done rule stays plain), checked with
    `recur::parse_strict` and `recur::shape`; `Err(reason)` names the unsupported part.
  - `classify::Classified { pub classes: BTreeMap<ResourceKey, Class>, pub legacy: Snapshot, pub
    task_of: BTreeMap<ResourceKey, usize> (index into legacy.tasks) }`.
  - `classify::classify(snap: &SourceSnapshot, dir: &Path, old: &Config) ->
    Result<Classified, ImportError>`. First match wins (§11 step 2, calls 7 and 11):
    1. **quarantined**: not parseable; no VTODO; VTODOs carrying more than one distinct UID; a
       UID found in more than one resource anywhere in the snapshot (every such resource,
       reason `UID used by N resources`, counted over all VTODOs);
    2. **read-only**: overrides, `RDATE`/`EXDATE`, `STATUS` other than `NEEDS-ACTION`/`COMPLETED`
       or absent, more than one parent link, a duplicate singleton, an invalid date, unreadable
       2Do metadata, other components beside the VTODO, a checklist item with its own `RRULE`,
       `rule_for` refusing, a dangling parent link, a parent on a cycle, a parent in another list, a quarantined or missing parent,
       ambiguous series identity, a start the §4 table cannot write in the due's
       form (Task 3's `start_outcome` returning `Unrepresentable`), a start at or after the due
       with a start-relative alert (call 8);
    3. **converted**: everything else. 2Do metadata alone never decides class 2.
  - A child of a read-only parent converts, as the new reader leaves it writable; only a child
    of a quarantined or missing parent stays read-only ("parent is not converted"), as the
    reader blocks it ("parent not found"). A child hanging from a parent cycle converts and
    keeps its link; a parent in another list makes the child read-only.

- [ ] **Step 1: Write the failing tests**

```rust
#[test] fn duplicate_uid_quarantines_every_copy_across_collections() {}
#[test] fn uid_on_a_second_vtodo_counts_for_duplicates() {}
#[test] fn unparseable_and_vtodo_less_resources_are_quarantined() {}
#[test] fn mixed_uids_in_one_resource_are_quarantined() {}
#[test] fn overrides_rdate_exdate_cancelled_and_in_process_are_read_only() {}
#[test] fn duplicate_singleton_invalid_date_and_unreadable_metadata_are_read_only() {}
#[test] fn checklist_item_with_its_own_rrule_is_read_only() {}
#[test] fn unsupported_rule_is_read_only_with_the_part_named() {
    // FREQ=MONTHLY;BYDAY=MO,TU;BYMONTHDAY=3 -> ReadOnly(reason contains "BYMONTHDAY")
}
#[test] fn dangling_cyclic_and_unconverted_parents_make_children_read_only() {}
#[test] fn rule_for_writes_the_day_from_the_due() {
    // plain monthly due 31 -> BYMONTHDAY=-1; due 30 -> BYMONTHDAY=28,29,30;BYSETPOS=-1;
    // yearly due 29 Feb -> BYMONTH=2;BYMONTHDAY=-1; after-done monthly -> unchanged
}
#[test] fn metadata_alone_does_not_make_a_task_read_only() {
    // every resource of fixture complete/mixed-families/seed classifies Converted
}
#[test] fn every_resource_has_exactly_one_class() {
    // every state under fixtures/complete: classes.len() == resources in the snapshot
}
```

- [ ] **Step 2: Run** `cargo test -p twydo-core --test import_classify` — FAIL.
- [ ] **Step 3: Implement** (`start_outcome` is Task 3's; until then a stub returning `Keep`,
  marked `todo!`-free with a `// Task 3` comment, and its classification test arrives in Task 3).
- [ ] **Step 4: Run** — PASS.
- [ ] **Step 5: Commit** `feat(core): inspect and classify snapshot resources for the import`

### Task 3: conversion and the byte check

**Files:**
- Create: `crates/twydo-core/src/import/convert.rs`, `crates/twydo-core/src/import/verify.rs`
- Modify: `crates/twydo-core/src/edit/own.rs` (`reconcile_start`, `fit_until`: `pub(crate)`),
  `crates/twydo-core/src/import/classify.rs` (real `start_outcome`)
- Test: `crates/twydo-core/tests/import_convert.rs`

**Interfaces:**
- Consumes: Tasks 1–2.
- Produces:
  - `convert::StartOutcome { Keep, Write(IcalDateTime, Option<String>) (the notice text), Drop
    { was: String }, Unrepresentable(String) }` and `pub(crate) fn start_outcome(t: &Task,
    raw_dtstart: Option<&IcalDateTime>, tz: Tz) -> StartOutcome`: the legacy start (the task's
    `start`, i.e. JSON `StartDate` wins over `DTSTART`) against the due: none → `Drop` of any
    raw `DTSTART` (2Do's copy) or `Keep` when there is none; a non-JSON task whose `DTSTART`
    already fits §4 → `Keep` (untouched bytes); start at or after the due → `Drop`;
    `reconcile_start` success → `Write`; its other refusals (unknown zone, gap) →
    `Unrepresentable`.
  - `convert::Change` (what the report lists): `StartWritten(Option<String>)`, `StartDropped {
    was }`, `AlertRelatedEnd { index }`, `AlertElapsed { index, was, now }` (call 3),
    `AutoAlarmRemoved { index }`, `ItemDatesRemoved { due, start, alerts: Vec<String> }`,
    `RepeatFrom`, `DayWritten { from, to }`, `UntilFitted`, `Drifted28`, `Order(i64)`,
    `CopyOf(String)`, `HistoryWithoutSeries`, `Parent(String)`, `Flattened { was: String }`.
  - `convert::ConvertedTask { pub key: ResourceKey, pub uid: String, pub bytes: Vec<u8>, pub
    changes: Vec<Change> }`.
  - `convert::convert(c: &Classified, snap: &SourceSnapshot, dir: &Path, tz: Tz) ->
    Result<Vec<ConvertedTask>, ImportError>`, one per `Converted` resource. Rules in order on
    the parsed `Calendar`, `ical::serialize` at the end:
    1. `PRODID` = the value `edit::own::new_task` writes.
    2. Start per `start_outcome`.
    3. Alerts: a relative trigger without `RELATED=END` whose legacy anchor
       (`alert_anchor(false)`) is the due gets `RELATED=END`; every converted relative trigger
       with a day or week part is rewritten as hours, same total (call 3). A `VALARM` with
       `X-2DOAPP-ISAUTO:1` is removed only when its offset is zero, the due is timed and the new
       task still has a `Due` cause at that instant; otherwise it stays.
    4. Checklist items (legacy parent `is_checklist`, also a flattened grandchild under a
       checklist middle parent): `DUE`, `DTSTART` and every `VALARM` removed.
    5. `RecurrenceFrom` = completion → `X-TWYDO-REPEAT-FROM:COMPLETION`.
    6. `RRULE` = `rule_for`'s rule (`DayWritten` when it changed; `Drifted28` for a monthly rule
       with no day on day 28); `UNTIL` through `fit_until` (`UntilFitted`).
    7. Identity: `X-TWYDO-COPY-OF` per call 11; the one `RELATED-TO` with `RELTYPE=PARENT` (or
       none) is replaced by the resolved parent (the top task for a grandchild); other
       `RELATED-TO` lines are kept.
    8. Order per call 12 on subtasks.
    9. Every `X-2DOAPP-*` property removed, at every level (VTODO, VALARM, VCALENDAR).
  - `verify::check(source: &[u8], converted: &ConvertedTask) -> Result<(), String>`: every
    content line of the source (raw bytes, folds included), grouped by component path and in
    order, appears unchanged and exactly as often in the output unless its property is one the
    recorded `changes` name (`PRODID`, `DTSTART`, `DUE`, `TRIGGER`, `VALARM` removal, `RRULE`,
    `RELATED-TO`, `X-TWYDO-*`, `X-2DOAPP-*`); the output gains no line beyond those. Run for
    every converted resource by `plan_import`; a failure blocks.

- [ ] **Step 1: Write the failing tests**

```rust
#[test] fn a1_capture_alert_becomes_related_end_with_the_same_offset() {
    // fixture set-alert/phone-encodings/phone-a-batch2, resource ae49d9b7655647d5aa1788c1bff3ac8f:
    // its VALARM's TRIGGER line is "TRIGGER;RELATED=END:-PT30M"
}
#[test] fn nominal_day_alert_is_rewritten_as_hours() {
    // A4 (b1e7bcf4b25c46f3b91c4aff8e812e63 in the same state): "-P1D" becomes "-PT24H"
}
#[test] fn zero_offset_auto_alarm_on_a_timed_due_is_removed() {}
#[test] fn auto_alarm_with_an_offset_or_on_a_date_due_is_kept() {}
#[test] fn json_metadata_without_startdate_drops_the_dtstart_copy() {} // Review Focus 1
#[test] fn start_from_metadata_takes_the_due_form_keeping_the_instant() {
    // floating 09:00 start, due 2027-01-20T17:00:00Z: DTSTART:20270120T080000Z (winter)
}
#[test] fn native_dtstart_that_fits_keeps_its_bytes() {}
#[test] fn start_at_or_after_due_is_dropped_and_reported() {}
#[test] fn dropping_a_start_with_a_start_relative_alert_keeps_the_task_read_only() {}
#[test] fn start_in_a_nonexistent_local_time_is_read_only() {}
#[test] fn checklist_items_lose_dates_and_alerts_with_values_reported() {
    // fixture complete/checklist-variants/twydo-seeded plus a synthetic dated item with a VALARM
}
#[test] fn m31_monthly_on_31_becomes_the_last_day_rule() {}
#[test] fn drifted_monthly_on_28_is_reported_and_keeps_28() {
    // fixture complete/recurrence-profiles/phone-m31-again, M31a: BYMONTHDAY=28 and Drifted28
}
#[test] fn ruid_capture_resolves_through_the_live_task() {
    // R01: fixtures/set-repeat/phone-encodings/phone-repeat/list1/a8d833aa427849239c35cb2d8cfef721
    // (RUID differs from UID) plus a synthetic completed copy with that RUID:
    // X-TWYDO-COPY-OF:a8d833aa427849239c35cb2d8cfef721
}
#[test] fn copy_without_a_live_series_becomes_an_ordinary_completed_task() {}
#[test] fn ended_in_place_series_is_not_a_copy() {}
#[test] fn ambiguous_series_is_read_only() {}
#[test] fn three_level_family_is_flattened_and_renumbered_in_legacy_order() {
    // two middle parents with tied DisplayOrder; grandchildren after direct children
}
#[test] fn non_parent_related_to_lines_are_kept() {}
#[test] fn lf_line_endings_are_kept() {} // Review Focus 4
#[test] fn byte_check_passes_for_every_fixture_and_fails_on_an_unrecorded_change() {}
```

- [ ] **Step 2: Run** `cargo test -p twydo-core --test import_convert --test import_classify` — FAIL.
- [ ] **Step 3: Implement** `convert`, `verify`, the real `start_outcome`, and the classify
  cases that depend on it (add their tests to `import_classify.rs`).
- [ ] **Step 4: Run** — PASS.
- [ ] **Step 5: Commit** `feat(core): convert 2Do-format tasks and verify untouched bytes`

### Task 4: comparison against the legacy semantics

**Files:**
- Create: `crates/twydo-core/src/import/compare.rs`
- Test: `crates/twydo-core/tests/import_compare.rs`

**Interfaces:**
- Consumes: Tasks 1–3. `old` = `Classified.legacy`; `new` = a `Snapshot` of a staging vdir
  (`SourceSnapshot::stage` with converted bytes for `Converted`, source bytes for `ReadOnly`,
  nothing for `Quarantined`), read with `vdir::load_as(.., New, tz)` and a config equal to `old`'s
  but `format = New`; both keyed by old collection ids.
- Produces:
  - `pub enum Field { Delivery, Digest, Projection { step: u8, what: &'static str }, Today,
    Next3, Parent, Order }`.
  - `pub enum Allowed { ItemDates, DroppedStart, DayReturns, StartStep, FutureStart, Flattened,
    Drifted28, AutoAlarm }`.
  - `pub struct Difference { pub key: ResourceKey, pub uid: String, pub field: Field, pub old:
    String, pub new: String, pub allowed: Option<Allowed> }`.
  - `pub struct NotRun { pub key: ResourceKey, pub check: String, pub why: String }`.
  - `pub fn compare(old: &Snapshot, new: &Snapshot, converted: &[ConvertedTask], keys:
    &BTreeMap<String, ResourceKey> (uid → key), now: DateTime<Utc>, s: &remind::Settings) ->
    (Vec<Difference>, Vec<NotRun>)`:
    - **deliveries**: per resource, eligible tasks' `timed_in` instants (legacy rules on `old`,
      new rules on `new`) in `[now − catch_up_hours, now + 730 days]`, coalesced; missing and
      gained instants are both differences;
    - **digest**: `(date, uid)` from `digest_members` for each local date in that window;
    - **projections** (call 14): three completions of each converted repeating task, each on
      its due date (after done: completed that day); compare due, start, ending and `timed_in`
      instants of the live task at each step, and the due and start of each dated direct
      subtask;
    - **views**: per task, membership in Today and Next 3 Days rows (every parent expanded) at
      the call 9 sample instants;
    - **families**: parent UID; order as subsequence (call 12);
    - **allowed**, each verified from values, never from a marker alone:
      `ItemDates` (the task has `ItemDatesRemoved` and the old value derives from a removed
      date); `DroppedStart` (`StartDropped`, the difference is Today/Next3 membership or a
      start); `DayReturns` (`DayWritten` to a clamp or `-1`/`FebLast` rule, old value is the
      clamped date and new value is the rule's day in that month); `StartStep` (call 4,
      new start = `recur::shift(old start, recur::step_between(old due, new due, freq), day)`);
      `FutureStart` (call 5 predicate); `Flattened` (`Flattened` and the new parent is the top
      task); `Drifted28` (no change to verify; listed); `AutoAlarm` (`AutoAlarmRemoved` and a
      `Due` cause at the same instant on the new side). Anything else: `allowed: None`.
    - read-only resources: deliveries and digest only; their projections and views are
      `NotRun` ("read-only: not converted").

- [ ] **Step 1: Write the failing tests** (each pins its own `now`)

```rust
#[test] fn identical_semantics_give_no_unexpected_difference() {
    // every state under fixtures/complete and fixtures/set-alert, now = the state's first due
    // minus 1 day: no Difference with allowed == None; and at least one delivery compared
}
#[test] fn a1_alert_instant_is_unchanged() {
    // now = 2026-11-19T00:00:00Z: the A1 alert instant is present on both sides
}
#[test] fn nominal_alert_across_the_spring_change_keeps_its_instant() {
    // synthetic due 2027-03-28T09:00 Europe/Warsaw, TRIGGER:-P1D: old and new both
    // 2027-03-27T07:00:00Z
}
#[test] fn m31_projection_returns_to_the_31st_as_allowed() {}
#[test] fn yearly_feb_29_returns_in_the_next_leap_year_as_allowed() {
    // own anchor: due 2031-02-28 from FebLast rule, projections reach 2032-02-29
}
#[test] fn calendar_step_start_is_allowed_and_checked() {
    // fixture complete/mixed-families/phone-complete, 6f510e7fceb9423585a74beee2d2c108 with a
    // synthetic 13 Feb start: legacy 14 Feb, new 13 Feb -> StartStep; tamper new to 12 Feb ->
    // allowed None
}
#[test] fn overdue_task_with_future_start_in_today_is_allowed() {}
#[test] fn checklist_item_dates_removed_are_allowed() {}
#[test] fn removed_zero_offset_auto_alarm_is_allowed_only_when_the_due_fires_then() {}
#[test] fn related_end_without_a_due_is_an_unexpected_gained_delivery() {} // Review Focus 2
#[test] fn an_unexplained_missing_instant_is_unexpected() {}
#[test] fn hidden_list_tasks_produce_no_deliveries_on_either_side() {}
#[test] fn catch_up_window_alert_before_now_is_compared() {}
#[test] fn legacy_refusal_falls_back_to_dates_only_and_is_reported() {}
```

- [ ] **Step 2: Run** `cargo test -p twydo-core --test import_compare` — FAIL.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** — PASS. A legacy/new difference on a fixture that no `Allowed` reason
  covers is a spec question: stop and report it to the controller with the fixture, field and
  values; do not widen `Allowed`.
- [ ] **Step 5: Commit** `feat(core): compare imported tasks against the legacy semantics`

### Task 5: the outcome, report and printed config

**Files:**
- Modify: `crates/twydo-core/src/import/mod.rs`
- Create: `crates/twydo-core/src/import/report.rs`
- Test: `crates/twydo-core/tests/import_outcome.rs`

**Interfaces:**
- Consumes: Tasks 1–4.
- Produces:
  - `pub struct Options { pub accept: BTreeSet<String>, pub now: DateTime<Utc> }` (`accept`
    holds `<collection>/<file>` keys or UIDs, call 2).
  - `pub struct Quarantine { pub key: ResourceKey, pub uid: Option<String>, pub reason: String,
    pub obligations: Vec<String> }`: what it may carry, from its raw text (every `TRIGGER`,
    `DUE`, `DTSTART`, `RRULE` line, or `unparseable: unknown`).
  - `pub struct Outcome { pub payloads: Vec<(ResourceKey, Vec<u8>)> (converted and read-only, in
    snapshot order), pub converted: Vec<ConvertedTask>, pub read_only: Vec<(ResourceKey,
    String)>, pub quarantined: Vec<Quarantine>, pub differences: Vec<Difference>, pub not_run:
    Vec<NotRun>, pub report: Report, pub config: ListConfig }`.
  - `pub fn plan_import(snap: &SourceSnapshot, dir: &Path, old: &Config, new: &Config, scratch:
    &Path, opts: &Options) -> Result<Outcome, ImportError>`: refuses on a settings mismatch
    (call 10, naming the field); classify, convert, `verify::check` each, stage under
    `scratch`, read the staged account with the new reader and refuse when a `Converted`
    resource is blocked or a `ReadOnly` one is not (call 7), then compare. Removes its staging
    directory before returning.
  - `Outcome::blocking(&self, opts: &Options) -> Vec<String>`: unexpected differences; byte-check
    failures; quarantined resources with any obligation whose key or UID is not in `accept`.
  - `report::Report` with `per_list`, `quarantined`, `read_only`, `flattened`, `items_cleared`,
    `drifted_28`, `history_orphans`, `elapsed_alerts`, `future_start_overdue`, `allowed`,
    `unexpected`, `not_run`, `missing_lists` (old config entries with no collection) and
    `impl Display` (the text `tdo import` will print; titles shown, it runs locally).
  - `report::ListConfig::render(&self, ids: &BTreeMap<String, String>, by_name: bool) ->
    String`: TOML (`toml::to_string` of the real `ListPrefs`/`Group` types, so escaping is
    correct) of `[lists.<id>]`, `[[groups]]` (with `name`) and `default_list` from `old`, old
    ids replaced by `ids`, or by the list's display name when `by_name` (dry run), with a
    `# <name>` comment above each table. Two lists with the same name get `(1)`, `(2)` suffixes
    in the by-name form.

- [ ] **Step 1: Write the failing tests**

```rust
#[test] fn settings_mismatch_is_refused_before_classifying() {
    // timezone, morning_time, catch_up_hours each: Err(Refused(m)), m names the field
}
#[test] fn quarantined_resource_with_obligations_blocks_until_accepted_by_key_or_uid() {}
#[test] fn unparseable_quarantine_is_accepted_by_its_key() {}
#[test] fn quarantined_resource_without_obligations_does_not_block() {}
#[test] fn read_only_resource_whose_deliveries_change_blocks() {} // call 6
#[test] fn every_resource_has_one_outcome() {}
#[test] fn converted_resources_read_writable_and_preserved_ones_read_only() {}
#[test] fn printed_config_maps_ids_with_archived_hidden_groups_and_default() {
    // old [lists.a] archived = true, [lists.b] hidden = true,
    // [[groups]] name = "G" lists = ["a", "b"], default_list = "b";
    // render({a: "X", b: "Y"}) parsed back with toml: lists X archived, Y hidden,
    // group G = ["X", "Y"], default_list = "Y"
}
#[test] fn printed_config_escapes_names_and_drops_missing_lists() {} // Review Focus 5
#[test] fn dry_run_config_names_lists_and_disambiguates_duplicates() {}
#[test] fn plan_import_leaves_nothing_in_scratch() {}
#[test] fn report_lists_every_section() {}
```

- [ ] **Step 2: Run** `cargo test -p twydo-core --test import_outcome` — FAIL.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** `cargo test -p twydo-core` and `cargo clippy -p twydo-core --all-targets --
  -D warnings` — PASS.
- [ ] **Step 5: Commit** `feat(core): plan an import and render its report and list config`

---

## Plan 4b input (from the Codex review of the first draft)

Plan 4b is written after 4a is merged, against the code as it then is, and reviewed by Codex. It
must answer these findings (numbers refer to the review of 2026-12-11):

- **Restart and recovery (B1):** separate admission of a fresh import from recovery of an
  interrupted one. Under the daemon lock, load and validate a bound manifest before ordinary
  startup recovery; fail closed on a corrupt or mismatched manifest; admit a matching one at any
  stage in fenced mode; recover import-owned journal entries and reconcile its list operations.
  Proven by killing and restarting a real daemon process. A normal start with an unfinished
  manifest refuses.
- **Upload receipts (B2):** persist intended local paths, remote hrefs and hashes before side
  effects; classify local and remote state independently on resume (absent / matching /
  conflicting); recover a matching remote body with no vdirsyncer status; scope syncs to the
  intended collections; never overwrite a foreign resource. Test with a status-aware
  conditional fake and a real-vdirsyncer regression (skipped where vdirsyncer is absent, as
  `sync_e2e` does).
- **Immutable plan (B3):** persist a versioned plan before the first mutation (effective
  settings and clock, accepted resources, source/destination maps, quarantine paths and hashes,
  payload hashes) and resume from it; link manifest entries to list-operation ids and journal
  request ids; durable writes (fsync file and parent); reprint report and config after a lost
  `Done` reply; a changed input refuses before replay.
- **Freeze (B4):** one freeze-facts implementation for `tdo status --freeze-check` and the
  offline check, using the daemon lock (not the vdir lock), idle state, applied-but-unconfirmed
  entries, list fences, per-collection and discovery errors, and evidence of a successful final
  pass covering the final writes even with an empty journal; resolve the old state base
  explicitly.
- **Accounts (B5):** bind canonical principals and calendar homes of both endpoints; refuse
  equal or overlapping homes and paths; a read-only DAV interface for the source; strict
  whole-account enumeration with VTODO capability; fail closed when read-only status cannot be
  verified, with an explicit attestation flag only if the user approves it. The departure from
  §11's one-off vdirsyncer pull (DAV capture instead) needs the user's approval first.
- **Notifier and cutover (B7):** persist the freeze clock; check before enabling notifications
  that the applied list config matches the printed one; test a pending alarm on each side of the
  freeze clock and rollback inside the catch-up window.
- **Reconcile (B11):** strict new-to-new comparison against persisted payloads, exact bytes for
  read-only resources, complete inventory and list properties; any server normalization of
  converted data is reported and needs approval.
- **List client (I5):** one-to-one adoption of an empty default collection with local
  provisioning; lossless names and colours (alpha) or an agreed normalization; the create target
  built by the same function as the list client.
- **Snapshot download (I6):** download into a sibling temporary directory and rename; disjoint
  old, new and snapshot paths.
- **Daemon job (I7):** `JobKind::Import` / `JobResult::Import`, request deduplication, one
  serialized job, the sync runner invoked inside the owning lane with vdir locks released,
  cancellation and shutdown defined; no notifier from startup, maintenance or internal syncs.
  `Prepared`/`Write` take `String` bytes: a checked adapter refuses non-UTF-8 payloads or
  defines their handling.
- **Rollout (I8):** a cutover-and-rollback test restoring old config and state; the printed TOML
  applied to a real config and checked for archive/hidden/groups/default/order behaviour;
  `[notifications].command` (not `notifier.command`).
- **Tests (I9):** pass the DAV endpoint to the fake vdirsyncer explicitly; hooks inside the
  pre-receipt windows; no external `curl` (an in-repo helper) or add it to CI prerequisites;
  the two-desktop test proves B's daemon stopped and the snapshot holds B's final upload.
- **Carried from 4a's execution:** a converted repeating task that only the legacy side cannot
  project (a start-only repeat, which 2Do refused) blocks today with nothing to accept; make it a
  listed, non-blocking `NotRun` (there is no legacy behaviour to preserve). The CLI must print
  acceptance keys exactly as `ResourceKey` displays them (`<collection>/<full href>`). The
  download's completeness check must refuse an empty collection list where the server lists
  lists, and must not follow directory symlinks (snapshot `load`/`body` follow them today).
- **Dry run (M2):** which local artifacts a dry run writes, exit codes for expected differences
  and unaccepted quarantine, `--dry-run --resume`, relative paths against a detached daemon.

## Not in this plan

- Everything under "Plan 4b input".
- Moving the code behind `twydo_core::legacy` and every other §12 removal: Plan 5.
- Docs for the import and rollout: Plan 5.
- Plan 3b carry items unrelated to the import (`check_deletable` and remote-only resources,
  legacy help wording, `ParentIndex` re-parse, conflict-version reminder after a drained
  completion, vdir-root load error in `check_deletable`): Plan 5.
