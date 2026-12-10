# Twydo's own data model: Plan 3a (writes on the new format)

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Every task write Twydo offers works on a new-format vdir: create, edit, complete
(copies and series end), reopen, delete, move, reorder, indent/outdent, list retirement and
restore, with §10 admission, undo/redo and the write queue. 2Do-format data behaves as today.

**Architecture:** The roadmap's Plan 3 is split. **3a** (this plan) is the core write path;
**3b** (written after 3a merges) is views (§6 Today predicate, Future, counts, badge, Scheduled
hidden, protocol generation), the notifier (§8), the TUI and the phone, plus the reminder side of
the two-desktop regression. On the new format one function, `own::effects`, computes what an op
would change; the gate (`gate::own`) admits from it and the planner (`store::own_plan`) writes
from it, through `edit::own` editors, into the same `Plan`/`Entry` of whole-file writes. Every
durable record (journal entry, queue item, retired archive, held conflict choice) carries the
storage format it was made under, and nothing made under one format is applied, overlaid,
inverted or recovered under the other.

**Tech Stack:** Rust (`twydo-core`, `twydo-daemon`, `tdo` CLI).

**Spec:** `docs/superpowers/specs/2026-12-09-own-data-model-design.md` (§5, §7 completion,
copies and reopening, §9, §10 read-only and family refusals, §12 regressions). Earlier plans:
[roadmap and Plan 1](2026-12-10-own-data-model.md), [Plan 2](2026-12-10-own-data-model-plan2.md).
Reviewed by Codex before work started; this version folds in that review.

## Global Constraints

The roadmap's and Plan 2's global constraints apply unchanged. In particular:
- No personal data in the repository: synthetic titles and dates only (`AGENTS.md`).
- Commit messages pass commitlint: `type(scope): subject`, lowercase subject, no full stop,
  header ≤ 100 characters, body lines ≤ 100 characters. No agent attribution lines.
- Cargo target directory is never under `/tmp`. Tests that start a daemon isolate
  `XDG_CONFIG_HOME` and `TWYDO_SOCKET`.
- With `format = "legacy"` (the default) every existing suite (core, daemon, `tdo`, web) passes
  unchanged and Twydo writes the same bytes for 2Do data; legacy journal, queue, archive and
  conflict files are byte-identical (new tags are omitted when `legacy`).
  `schema/tdo.openrpc.json` gains optional fields only (re-bless with
  `TWYDO_BLESS=1 cargo test -p twydo-daemon --test schema`).
- New-format paths never call a legacy editor (`edit::{apply_changes, new_task, complete_*,
  reopen_*, moved_copy, reparented_copy}`, `edit::family`), never introduce or modify an
  `X-2DOAPP-*` property, and preserve unknown properties byte for byte (§4).
- Format decisions use `Snapshot::storage_format()` (Task 1), never `LoadReport.format`.
- Known pre-existing failure, out of scope: `tdo --test cli sync::sync_prints_unshown_refusals_once`.

## Calls made in this plan (for the user's review)

1. Plan 3 is split into 3a (writes) and 3b (views, notifier, TUI, phone).
2. Indent/outdent on the new format rewrites the parent link in place and **keeps the UID**;
   dates are kept; other `RELATED-TO` properties (not `RELTYPE=PARENT`) are preserved.
3. Subtask order: new subtasks get `X-TWYDO-ORDER` = highest live sibling order + 1 (copies and
   unranked siblings ignored; first subtask = 1; overflow past `i64::MAX` refused); top-level
   tasks carry no order. `CreateAt`/`Reorder` renumber live siblings 1..n in display order.
4. Notices (`edit::own::Notice`) reach the user through optional `notices` on `Prepared`, on the
   daemon's `WriteResult` and on the durable request record, so a retried request still gets
   them. 3b shows them in the TUI and phone.
5. Completion writes `STATUS:COMPLETED`, `COMPLETED:<now UTC>`, `PERCENT-COMPLETE:100`; reopen
   writes `STATUS:NEEDS-ACTION`, `PERCENT-COMPLETE:0` and removes `COMPLETED` (the legacy
   `mark_open` bytes). Links, order and alarms are kept; `touch` stamps as in Plan 2.
6. The completion day for after-done rules is `now` in the configured `timezone` (§7).
7. A copy keeps the live task's alarms and drops `RRULE`, `X-TWYDO-REPEAT-FROM` and
   `X-TWYDO-START-DAY`.
8. **User decision (2026-12-10, design §5 updated): reopening a parent reopens every completed
   subtask**, a repeating one with its rule, whether its series had ended or its parent closed
   it. "Exhausted repeating subtask" means a completed subtask with an `RRULE`; it matters only
   for the "parent repeats" row (copied, stays completed). No property records why a subtask was
   completed.
9. Records made under the other format are held, never selectively replayed: if any pending
   record's format differs from the daemon's, all pending work stays durable and untouched.
   Pending work is: prepared entries, applied-but-unsynced entries (`Journal::pending`), queue
   items, unfinished retirements and list operations, conflicts (open or chosen) and the sync
   manifest's deletion evidence. The fence is checked **before admitting** any new write, queue
   item or list operation as well as at replay, so a daemon never adds native work beside
   foreign work: Twydo itself cannot produce a mixed state. The status lists each held record's
   kind, ID or path, and its remedy, all of which run under the record's own format: start the
   daemon with `[storage] format = "<origin>"` and let recovery, drain and list reconciliation
   finish; for an applied-but-unsynced edit, also sync; for an open conflict, also choose a
   version (`tdo conflicts`) and sync; then switch back. `tdo op abandon` stays limited to
   prepared journal entries, as today. A record whose format cannot be read, or a mixed state
   found on disk anyway, is reported with the existing stuck/corruption diagnostics and
   procedure, unchanged, under both formats; nothing is discarded automatically.

## Review Focus

1. **A family operation meeting a read-only member** (a subtask with `RDATE`, a `duplicate UID`
   child, a cancelled child that also has another §10 defect): refused before writing, naming
   the member; only a member whose sole defect is `CANCELLED` may be moved or deleted with its
   parent (§10). Test in Task 3.
2. **Undo after a repeating family completion** (P with S, S′1, S′2): undo removes P′ and S″ and
   restores P and S byte for byte; redo re-applies. Test in Task 6.
3. **Completing the last occurrence** (`COUNT=1`, or next due after `UNTIL`): no copy; the task
   and its open subtasks are completed in place; reopening restores the rule. Test in Task 5.
4. **A queued op drained after another write changed its target**: the drain recomputes
   admission and refuses a now-read-only target instead of writing. Test in Task 8.
5. **Switching format with work pending in either direction, or mixed** (a legacy delete applied before
   the switch, then undo under `new`; a new-format queued edit, then a legacy start): nothing is
   applied, overlaid or inverted across formats. Test in Task 1.

## File structure

- Create `crates/twydo-core/src/own/effects.rs` (`own::effects`), `gate/own.rs`,
  `store/own_plan.rs`, `edit/own/` (turn `edit/own.rs` into `edit/own/mod.rs`; add
  `complete.rs`, `family.rs`).
- Modify `views.rs` (`Snapshot::storage_format`, `compare_items`), `store/{journal,queue,writer,
  history,plan,retired}.rs`, `retired.rs`, `lists/backup.rs`, `sync/{hook,resolve}.rs`,
  `conflicts.rs`, `recur.rs`; daemon `protocol/{wire,methods}.rs`, `server/writes.rs`; `tdo`
  `cli/op.rs`.
- Tests: `tests/common/own.rs` (`OwnEnv`), `tests/own_write.rs`, `tests/own_family.rs`,
  `tests/own_store.rs`, `tests/new_format_fence.rs`, daemon `tests/storage_format.rs`,
  `tests/wire.rs`, `tdo` `tests/cli`.

---

### Task 1: one storage format per durable record

**Files:** `store/{journal,queue,writer,history}.rs`, `retired.rs`, `conflicts.rs`,
`sync/{hook,resolve}.rs`, `views.rs`, daemon `protocol/wire.rs`; tests in `tests/writer.rs`,
`tests/new_format_fence.rs`, `tests/common/store.rs`, daemon `tests/storage_format.rs`,
`tests/wire.rs`.

**Interfaces:**
- Produces:
  - `storage: StorageFormat` on `journal::Entry`, `queue::Item`, the retired archive manifest,
    the sync manifest's deletion evidence,
    `lists::operation::ListOperation`, and each conflict record in `ConflictStore` (tagged at
    detection; `record`'s de-duplication keys on the tag too, so a conflict never changes
    origin); `#[serde(default, skip_serializing_if =
    "StorageFormat::is_legacy")]` (absent = `Legacy`).
  - `journal::foreign_pending(state: &Path, bound: StorageFormat) -> io::Result<Foreign>`
    replacing `has_pending_work`, `enum Foreign { None, One(StorageFormat), Mixed(Vec<String>),
    Unreadable(Vec<String>) }` over the pending work of call 9; the daemon status
    (`server/mod.rs` startup message, currently hard-coded to legacy) renders it per call 9.
  - Validation at use, not only by scan: `Locked::commit`/`run` refuse a `Prepared`/`Entry`
    whose tag differs from the writer's; `enqueue`, requeue, `queue::view` overlay and drain
    check the item, its embedded `Prepared` and a referenced revert entry; sync refuses before
    transfer while unsynced entries or destructive evidence (force-delete) are foreign;
    conflict matching, selection, application, retry and `resolve_with` check the conflict's
    tag; list-operation reconciliation checks the operation's tag.
  - The sync conflict hook receives the sync runner's bound format (an argument or environment
    variable set by `sync/vdirsyncer.rs`) instead of re-reading the config.
  - Every entry creator tags with the bound format: the planner, `Writer::enqueue`, inverses
    (`revert_item`/`revert_inner` copy the **source entry's** tag and refuse when it differs
    from the bound format: "made under the <format> format; undo it there"), conflict restore,
    archive restore, retirement.
  - `Snapshot::storage_format(&self) -> StorageFormat`, from `WireSnapshot.storage` on clients
    (an optional top-level field, omitted when legacy, like `unit_warning`) and from
    `config.storage.format` in the daemon.
- Rules: under a non-empty `foreign_pending`, recovery, drain, `queue::view` overlays, undo/redo
  and the hook all leave every record untouched (call 9). Recovery under either format rolls
  forward same-format entries as today. `revert_inner`'s `CompleteUndo` matrix check runs only
  for `Legacy`. `plan_in` keeps its unconditional new-format refusal until Task 4. The test
  `Store` opens with `try_recover_as(cfg.storage.format)`.

- [ ] **Step 1: Tests**
  - Plan 2's fence tests keep passing (legacy pending work held under `new`).
  - `the_tag_round_trips`: each record with `New` serializes `"storage":"new"`; with `Legacy` the
    bytes equal today's.
  - Both switch directions (Review Focus 5): a `New` prepared entry under a legacy daemon, and a
    `Legacy` one under a new daemon, are held with the right message; a legacy **applied** delete
    then `undo` under `new` is refused and recreates nothing; a queued legacy item is neither
    overlaid in `queue::view` nor drained; an inverse of a `New` entry is tagged `New`.
  - Conflicts: legacy-tagged held and unheld conflicts, first selected under `new` with an
    otherwise empty state dir, are not applied (both temporary files and the conflict state
    unchanged); a `New` conflict under `new` resolves normally; same in reverse; a config flip
    during a sync does not change the hook's format.
  - `Foreign` cases, each **run to completion** by its call 9 remedy: a legacy queue plus a
    prepared entry under `new` (held; finished by one legacy start; then `new` writes work); an
    unreadable record (existing diagnostics, unchanged); a legacy open conflict (chosen and
    synced under `legacy`); a remote-confirmed legacy list delete followed by a restart under
    `new` (held, then reconciled under `legacy`). Under a held state, a new submit, enqueue and
    list operation are refused before anything is written.
  - Sync evidence: the manifest's counted and held-list evidence (`sync/manifest.rs`) carries the
    format it was recorded under (legacy manifests read as `Legacy`, bytes unchanged); after a
    switch with an empty journal, an old manifest covering a remotely emptied list does not
    authorize automatic force-delete (`sync/run.rs::auto_force`).
  - A legacy `Prepared` handed directly to a new writer's `commit` is refused.
  - Plan 2's same-format expectations that this task changes are updated here, not left
    failing.
  - Wire: `to_wire`/JSON/`from_wire` keeps `storage_format()` for both formats; legacy JSON has
    no `storage` key.
- [ ] **Step 2: Implement; Step 3: Verify** `cargo test -p twydo-core`, daemon `storage_format`,
  `wire`, `schema`; workspace once; clippy. **Commit** — `feat(core): bind durable records to
  their storage format`

### Task 2: what an operation would change

**Files:** create `own/effects.rs` (and `own/mod.rs`); tests `tests/own_effects.rs`, fixtures
`tests/data/own/effects/`.

**Interfaces:**
- Produces: `own::effects(snap: &Snapshot, op: &Op, now: DateTime<Utc>) -> Result<Effects,
  Blocked>`, used by both the gate and the planner so they cannot disagree.
  `Effects { target: Subject, changed: Vec<Member>, holds: Vec<usize>, heads: Vec<Head>,
  completion: Option<Completion> }` where
  - `Subject { Existing(usize), New { collection: String, parent: Option<usize> } }` (a create in
    an empty list has no index);
  - `Member { idx: usize, role: Role }`, `Role` one of `Target, OpenSub, CompletedSub,
    ExhaustedSub (completed with RRULE), CancelledSub, Copy, Sibling (rank change)`;
  - `Head { Existing { uid: String, members: BTreeSet<String> }, Allocated { slot: Slot,
    collection: String } }` with `Slot { Created, Copy, Moved(String) }`: a head that does not exist yet
    is symbolic; the planner allocates its UID once and binds it, so the guard names exactly the
    UID it writes;
  - `Completion { Advances, EndsInPlace, OneTime }`, decided once for the task being completed
    from its rule, its repeat basis and the operation instant, with the same steps as the editor
    (`count_exhausted`, `advance` with `Basis::Due` or `Basis::Completion(local day)`,
    `until_passed`); family-member states never use it (they use status and `RRULE`, call 8).
- Validation order: the original target's §10 reason first (Task 3), then lifecycle and
  structure, then a **dry run of the field edits** (`edit::own::apply_changes` on a clone of the
  target's calendar) so an invalid `Edit` (clearing the last repeat anchor) fails in check as in
  plan; `Create`/`CreateAt` are validated by a dry run of `edit::own::new_task` itself (empty
  summary, a type, a repeat without a date all fail in check); `Save` validates the original
  target, the edited task, and the moved result.
- Membership reads the **original** links from `snap.source(path)` with the reader's parent
  predicate (`RELATED-TO` with `RELTYPE=PARENT` **or no `RELTYPE`**, as `model/own.rs` does), not
  `Task.parent` after `classify`'s display repair; only the families the op touches are scanned,
  so an unrelated broken link never vetoes a create; a member whose link cannot be resolved
  uniquely blocks the op.
- The operation instant: `gate::Checker` takes `now: DateTime<Utc>` (today is derived from it in
  the configured zone) and passes it to `effects`; reports and probes pass their own `now`; a
  queued item is revalidated at drain with its original planning instant (`Prepared.entry.
  created`), so a queue that crosses local midnight decides `Completion` as when it was
  planned.
- `changed` lists every resource whose bytes or history the op writes: the target; for family
  ops the §5 members the table changes (untouched cells are not listed); for `CreateAt`/
  `Reorder` every sibling whose rank is rewritten; for `Move`/`Save`-with-move every moved
  member; for a repeating parent's completion the members copied and shifted.
- `holds` lists unchanged resources whose state decided admission or a value (the parent of a
  new subtask, the siblings that set the next rank). `heads` lists the family heads whose
  membership must not change before commit, old and new (the destination head of a move, a
  parent that is currently childless, the copy's head after completion, a newly created task,
  so undoing its creation is refused once a subtask has attached to it).
- Lifecycle and structure refusals happen here: complete only an open task, reopen only a
  completed one; no self-link; a move to the same list; creating or indenting under a subtask
  ("subtasks cannot have subtasks"); indenting a task that has subtasks ("a task with subtasks
  cannot become a subtask"); a parent in another list ("a subtask must be in its parent's
  list"); anchors must be live siblings ("can only reorder among siblings"); `Change::Kind`
  ("the new format has no task types"). `Save` is checked on the task as it would be after its
  edits.

- [ ] **Step 1: Tests**: one per refusal (exact text); `changed` for each §5 cell and for
  reorder (rewritten siblings only); original-link reading (a file whose `classify` repair
  differs from its link; a bare `RELATED-TO` child counts as a member, a `RELTYPE=SIBLING`
  link does not); `Completion` for `COUNT=1`, `UNTIL` just passed, after-done; create in an
  empty vdir; an invalid `Edit` refused by `effects`; a malformed repeating target returns its
  §10 reason, not a recurrence error; a queued completion drained after local midnight keeps
  its planned `Completion`.
- [ ] **Step 2: Implement; Step 3: Verify, commit** — `feat(core): compute the effects of an op on
  the new format`

### Task 3: admission on the new format

**Files:** create `gate/own.rs`; modify `gate.rs` (`check_with` dispatch on
`snap.storage_format()`); tests `tests/own_gate.rs`.

**Interfaces:**
- Consumes: `own::effects`.
- Produces: `gate::own::check(snap, op, now) -> Result<(), Blocked>`: run `effects`; then for
  every `changed` member with `blocked: Some(r)` refuse — the target with `r` verbatim, another
  member with "subtask \"<summary>\" is read-only: <r>". Exception (§10): a `CancelledSub` of a
  parent `Move` or `Delete` passes when its **only** defect is `CANCELLED` (re-run the §10
  checks on its source without the status reason). `check_with` calls this instead of the Plan 2
  refusal; the daemon `check` RPC, probes and reports therefore return these reasons. The gate's
  `today` parameter is replaced on this path by the same `now` the planner gets.

- [ ] **Step 1: Tests**: each reason from Task 2 surfaces through `gate::check`; Review Focus 1
  (overlapping defects on one member; cancelled-only allowed; cancelled plus `RDATE` refused);
  an untouched completed read-only child does not veto a parent completion that ends in place;
  legacy `gate.rs` tests unchanged.
- [ ] **Step 2: Implement; Step 3: Verify, commit** — `feat(core): admit writes on the new format`

### Task 4: planner, creation, field edits, order, leaf delete, notices

**Files:** create `store/own_plan.rs`, `tests/common/own.rs`, `tests/own_write.rs`; modify
`store/plan.rs`, `store/queue.rs`, `store/journal.rs` (`check_family` dispatch), `views.rs`
(`compare_items`), daemon `protocol/methods.rs`, `server/writes.rs` (durable result);
`tdo` `cli/op.rs`; re-bless the schema.

**Interfaces:**
- Consumes: `own::effects`, `edit::own::{new_task, apply_changes, Notice}`, `edit::new_uid`,
  `Plan`, `Target`, `create`.
- Produces:
  - `own_plan::plan(snap, op, now) -> Result<OwnPlan, WriteError>`, `OwnPlan { plan: Plan,
    notices: Vec<String> }`; `plan_in` dispatches on `snap.storage_format()` (keeping its
    explicit `vdir` for relative paths) and copies notices into `Prepared.notices`.
  - Guards from `Effects`: byte holds only on **unchanged** dependencies (`Effects.holds`);
    changed paths are protected by each write's `before`/`after` pair, so undo and roll-forward
    after a crash still apply; a family guard for each `Head` (allocated heads bound to the UID
    the planner wrote), whose member set covers both held and written paths.
    `journal::check_family` evaluates new-format membership with the reader's parent predicate
    (call it from `model::own`), keeps the identity-collision check, and ignores other
    `RELATED-TO` types and 2Do aliases, when the entry's `storage` is `New`; legacy guards are
    unchanged. Guards are stored in the entry so recovery and inverses re-check them.
  - `WriteResult.notices` and the durable request record's notices (both optional, omitted when
    empty), filled for applied and queued writes and rehydrated on a retried request,
    including a queued item that has since drained.
  - `compare_items` uses `Task.order` (then creation time, then UID) when the snapshot is new.
  - `tdo op` on a new-format daemon: no date synthesis (a start-only repeat keeps its start as
    the anchor; a repeat with neither date gets the editor's refusal); notices printed to
    stderr; the operation ID stays on stdout.
  - Test env `OwnEnv::new()`: temp vdir copied from `tests/data/own/vdir/`, `storage.format =
    New`, `timezone = Europe/Warsaw`; `snap()`, `store()`, `file(rel)`, `task(uid)`.

- [ ] **Step 1: Tests** (`tests/own_write.rs`, plus daemon and CLI):
  - `create_top_level`, `create_subtask_appends` (call 3, including no ranked sibling, ties and
    overflow), `create_at_and_reorder_renumber_siblings` and the display order through
    `build_view`.
  - `concurrent_appends`: two creates planned on one snapshot → the second commit fails on the
    parent's family guard, never a duplicate rank.
  - `invalid_create_refused_by_check_and_submit`; `undo_of_a_create_after_a_child_arrived`
    (refused by the created head's guard).
  - `undo_a_single_edit_immediately` and `recovery_after_the_first_write_of_a_family_op`: both
    succeed with the guards above.
  - `edit_returns_notices`: assert `Prepared.notices` (via `writer.plan`) equals the `Notice`
    display text; daemon: the socket reply carries it; after a lost reply and a daemon restart
    the retried request returns it; legacy replies have no `notices` key.
  - `edit_refusal_writes_nothing`, `delete_leaf`, `delete_leaf_after_a_child_arrived` (refused
    by the head guard), `save_without_move`, `check_and_plan_agree` (every Task 3 case).
  - `unknown_and_2do_properties_are_untouched`: edits neither add nor alter `X-2DOAPP-*` or other
    unknown lines present in the input.
  - CLI: `tdo op add --start … --repeat …` on a new-format daemon keeps the start and adds no
    due; with neither date it fails with the editor's message.
- [ ] **Step 2: Implement** `Create`, `CreateAt`, `Reorder`, `Edit`, `Save` (`to: None`) and leaf
  `Delete`; other ops return `Blocked("not yet supported on the new format")` until Tasks 5–7.
  Remove the `plan_in` refusal and the Plan 2 blanket-refusal expectations they replace (keep the
  foreign-format tests).
- [ ] **Step 3: Verify** core, daemon (`writes`, `schema`, `storage_format`), `tdo` CLI, web
  check; **commit** — `feat(core): create, edit and reorder tasks on the new format`

### Task 5: completing and reopening a task

**Files:** create `edit/own/complete.rs`; modify `recur.rs`, `store/own_plan.rs`; tests
`tests/own_write.rs`, `tests/recur.rs`, fixture `tests/data/own/write/`.

**Interfaces:**
- Produces in `recur`:
  - `pub enum Step { Days(i64), Months(i32), Years(i32) }`;
    `pub fn shift(value: &IcalDateTime, by: Step, day: Option<u32>) -> Result<IcalDateTime,
    RecurError>`: one value moved by a signed calendar difference in its own frame, landing on
    `day` (default: its own day) clamped to month end.
  - `pub fn correct_start(start: &IcalDateTime, due: &IcalDateTime, start_day: Option<u32>) ->
    Result<(IcalDateTime, Option<u32>), RecurError>`: the §7 before-due correction against the
    **actual destination due** (a start at or after it moves to the day before, keeping its
    time) and the remembered-day update. `advance` selects the head's next due first, shifts the
    start by the calendar step, then calls `correct_start` with that selected due.
  - `pub fn shift_member(dates: &Dates, by: Step) -> Result<Dates, RecurError>`: for a family
    member: its own due and start each `shift`ed (start on its `start_day`), then
    `correct_start` against the member's own shifted due.
  - `pub fn step_between(from: &IcalDateTime, to: &IcalDateTime, freq: Freq) -> Step`: from the
    dates in each value's stored frame; months or years between year-months for monthly/yearly
    rules, days otherwise.
- Produces in `edit::own`: `complete(cal, now)`, `reopen(cal, now)` (call 5; `reopen` also
  removes `X-TWYDO-COPY-OF`, §7); `complete_repeating(cal, now, tz, copy_uid) ->
  Result<Repeated, EditError>`, `enum Repeated { Advanced { live: Calendar, copy: Calendar },
  Ended(Calendar) }` following `recur::advance`'s documented order and writing `DUE`,
  `DTSTART`, `X-TWYDO-START-DAY` in each value's own form; `reopen_ended(cal, now)` keeps the
  rule. The `Completion` from `own::effects` decides which path runs.

- [ ] **Step 1: Tests** (dates in 2027; each on its own fixture):
  - Head advancement through `complete_repeating`: Jan 1/31 → Feb 1/28 → Mar 1/31 (last day);
    Jan 1/10 → Feb 1/10; `BYMONTHDAY=-1` start Jan 30 / due Jan 31 → Feb 27/28 (corrected,
    remembers 30) → Mar 30/31; weekly Friday, start Wednesday → +7 days; second Tuesday with a
    date-only start Jan 9 / due Jan 12 → due Feb 9, start Feb 8 (corrected against the selected
    due).
  - Member shifting through `shift_member`: start Feb 27 (remembered 30) / due Feb 28 with
    `Months(1)` → due Mar 28, start Mar 27 (corrected against its own due, remembers 30);
    start Jan 9 / due Jan 12 with `Months(1)` → Feb 9 / Feb 12.
  - `complete_one_time_and_reopen`: exact bytes (call 5).
  - `complete_repeating_copies_and_advances`: last-day monthly, start 1 Jan / due 31 Jan →
    live 1 Feb / 28 Feb; the copy as call 7, `X-TWYDO-COPY-OF:<live>`; `uids == [live, copy]`.
  - `yearly_after_done`: start 1 Mar, due 10 Mar 2027, completed 10 May 2027 → due 10 May 2028,
    start 1 Mar 2028.
  - `monthly_selector_changes_the_day`: 2nd Tuesday with a start 3 days before the due.
  - `after_done_uses_the_local_completion_day`: completed 2027-01-31T23:30Z under Warsaw →
    `FREQ=MONTHLY` after done gives due 1 Mar.
  - `count_and_until_end_in_place` (Review Focus 3), `reopen_ended_keeps_the_rule`,
    `reopening_a_copy_makes_it_ordinary`, `completing_a_completed_task_is_refused`.
- [ ] **Step 2: Implement** the leaf `Complete`/`Reopen` arms (kind "complete"/"reopen").
- [ ] **Step 3: Verify, commit** — `feat(core): complete and reopen tasks on the new format`

### Task 6: family operations

**Files:** create `edit/own/family.rs`; modify `store/own_plan.rs`; test `tests/own_family.rs`,
fixtures `tests/data/own/family/`.

**Interfaces:**
- Consumes: Task 5's editors, `recur::{shift_member, step_between}`, `Effects`.
- Produces: the §5 rows (with call 8) for complete parent, reopen parent, parent repeats and
  delete parent, and a repeating subtask's own completion (§7). Members shift by
  `step_between(old anchor, new anchor)` of the **parent's** anchor (its due, else its start):
  each member's pair through `shift_member` with its own `X-TWYDO-START-DAY` (a start-only member
  shifts its start; an undated member does not move); a member's own `RRULE` and `COUNT` are not
  touched. A parent's
  completion that ends in place completes its open subtasks in place. One entry per op.

- [ ] **Step 1: Tests**
  - One test per §5 table cell (exact member states afterwards).
  - `reopening_a_parent_reopens_every_completed_subtask` (call 8): a `COUNT=1`-ended repeating
    child and a one-time completed child both reopen; the repeating one keeps its rule.
  - `completed_repeating_child_in_both_parent_ops`: the same completed child with occurrences
    left stays completed (copied) when the parent repeats, and reopens when the parent is
    reopened.
  - `start_only_parent_shifts_dated_children`; `second_tuesday_parent_shifts_a_member_by_one_
    month` (parent Jan 12 → Feb 9; a member due Jan 20 → Feb 20).
  - `repeating_parent_copies_every_live_subtask`: copies under the parent's copy with
    `X-TWYDO-COPY-OF:<live subtask UID>`, completion time kept or the parent's; dated subtasks
    shifted.
  - `the_worked_example`: §7 P/S steps 1–4 asserting every file, including undo of step 3 then
    step 2 restoring P and S byte for byte (Review Focus 2); then **redo both** and run step 5
    (delete P) leaving P′1, P′2 and their children.
  - `parent_series_end_completes_open_subtasks_in_place`; `read_only_member_refuses_the_whole_op`.
  - `undo_after_a_child_was_added_to_the_copy_head`: refused by the head guard.
- [ ] **Step 2: Implement; Step 3: Verify, commit** — `feat(core): family operations on the new
  format`

### Task 7: move, indent/outdent, save with move, retire and restore

**Files:** modify `edit/own/family.rs`, `store/own_plan.rs`, `store/retired.rs`, `retired.rs`,
`lists/backup.rs`; tests `tests/own_family.rs`, `tests/own_store.rs`.

**Interfaces:**
- Produces:
  - `Move` of a top-level task (§9): each member (live subtasks, their copies, cancelled) gets a
    new UID; within the moved set **every** `RELATED-TO` (any `RELTYPE`, parameters kept) and
    `X-TWYDO-COPY-OF` naming a moved UID is rewritten; unmapped references and files outside the
    set are kept; sources removed; one entry.
  - `Move` of a subtask alone: top-level in the destination, new UID, parent link and
    `X-TWYDO-ORDER` removed; its copies stay under the old parent.
  - `Reparent` per call 2: the parent link (explicit or bare) is replaced or removed; indent
    appends `X-TWYDO-ORDER` (call 3), outdent removes it; `Save` with `to: Some(list)`: edits
    then move, one entry.
  - Retirement and list deletion on the new format (lifting the Plan 2 refusals in `retired.rs`
    and `lists/backup.rs` for same-format work); the archive is loaded with its own tag; restore
    requires archive, saved recovery entry and destination to share a format (including the
    retry shortcut), and remaps `UID`, every `RELATED-TO` and `X-TWYDO-COPY-OF` with **one
    mapping over the whole archive**, all or nothing, idempotent on retry, undoable as today.

- [ ] **Step 1: Tests**: `move_family_relinks_inside_the_set` (P, S, S′, cancelled C, top-level
  P′ stays; a bare-parent child and a `RELTYPE=SIBLING` link between members both follow); `move_subtask_alone`; `indent_and_outdent_keep_the_uid` (another `RELATED-TO` kept);
  `same_list_move_refused`; `save_with_move`; `retire_and_restore_relinks_copies` including a
  top-level copy whose series root is another restored family; `legacy_archive_under_new_is_
  held`; restore retry after a crash.
- [ ] **Step 2: Implement; Step 3: Verify, commit** — `feat(core): move, retire and restore on
  the new format`

### Task 8: write-path regressions on the new format

**Files:** `tests/own_store.rs`, daemon `tests/storage_format.rs`.

- [ ] **Step 1: Tests** (§12 regressions this plan owns; each on `OwnEnv`):
  - `queued_op_is_replayed`: with the vdir lock held, submit an edit → queued; release; drain
    applies it.
  - `queued_op_on_a_now_read_only_task_is_refused` (Review Focus 4): queue an edit, add an
    `RDATE` to the file by hand, drain → refused with the §10 reason, file unchanged.
  - `undo_redo_each_op_kind`: create, edit, complete (repeating and one-time), reopen, delete,
    move, reorder, reparent; undo restores every touched file byte for byte, redo re-applies;
    untouched history files are unchanged throughout.
  - `interrupted_family_op_rolls_forward`: a prepared family completion with half its writes
    applied (fault injection as in `tests/journal.rs`) → recovery completes it.
  - Two desktops (two vdir copies synced through the conflict hook):
    `identical_completion_on_two_desktops` → one advance and two distinct copies, nothing lost;
    `divergent_completion_on_two_desktops` (after-done task completed on different days) →
    both versions kept in the conflict store, the task shows its warning, both copies retained.
  - Daemon over the socket: `submit` for create/edit/complete and `undo` on a new-format daemon;
    `check` returns a §10 reason for a read-only task.
- [ ] **Step 2: Fix what fails** in the owning module; **Step 3: Verify** the workspace once,
  clippy, web check; **commit** — `test(core): cover write regressions on the new format`
