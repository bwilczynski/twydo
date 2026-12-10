# Twydo's own data model: Plan 3a (writes on the new format)

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Every task write Twydo offers works on a new-format vdir: create, edit, complete
(copies and series end), reopen, delete, move, reorder, indent/outdent and list restore, with
§10 admission, undo/redo and the write queue. 2Do-format data behaves as today.

**Architecture:** The roadmap's Plan 3 is split. **3a** (this plan) is the core write path;
**3b** (written after 3a merges) is views (§6 Today predicate, Future, counts, badge, Scheduled
hidden, protocol generation), the notifier (§8), the TUI and the phone, plus the two-desktop
reminder regression. On the new format, the gate dispatches to a structural admission function
(`gate::own`), and the planner dispatches to a new-format planner (`store::own_plan`) that builds
the same `Plan`/`Entry` of whole-file writes from `edit::own` editors. Journal, queue, history
and recovery stay format-agnostic; pending work is tagged with its storage format so the Plan 2
fence only holds back unfinished **legacy** work.

**Tech Stack:** Rust (`twydo-core`, `twydo-daemon`).

**Spec:** `docs/superpowers/specs/2026-12-09-own-data-model-design.md` (§5, §7 completion,
copies and reopening, §9, §10 read-only and family refusals, §12 regressions). Earlier plans:
[roadmap and Plan 1](2026-12-10-own-data-model.md), [Plan 2](2026-12-10-own-data-model-plan2.md).

## Global Constraints

The roadmap's and Plan 2's global constraints apply unchanged. In particular:
- No personal data in the repository: synthetic titles and dates only (`AGENTS.md`).
- Commit messages pass commitlint: `type(scope): subject`, lowercase subject, no full stop,
  header ≤ 100 characters, body lines ≤ 100 characters. No agent attribution lines.
- Cargo target directory is never under `/tmp`. Tests that start a daemon isolate
  `XDG_CONFIG_HOME` and `TWYDO_SOCKET`.
- With `format = "legacy"` (the default) every existing suite (core, daemon, `tdo`, web) passes
  unchanged and Twydo writes the same bytes for 2Do data. `schema/tdo.openrpc.json` gains
  optional fields only (re-bless with `TWYDO_BLESS=1 cargo test -p twydo-daemon --test schema`).
- No new-format path writes `X-2DOAPP-*`, and none calls a legacy editor (`edit::{apply_changes,
  new_task, complete_*, reopen_*, moved_copy, reparented_copy}`, `edit::family`).
- Format decisions read `snap.config.storage.format` (the daemon's startup format, which also
  travels to clients in the wire config), never `LoadReport.format` (a client's `from_wire`
  report is labelled `New` as an "already normalized" flag).
- Known pre-existing failure, out of scope: `tdo --test cli sync::sync_prints_unshown_refusals_once`.

## Calls made in this plan (for the user's review)

1. Plan 3 is split into 3a (writes) and 3b (views, notifier, TUI, phone); the roadmap row is
   updated. 3a's tests drive ops through the core `Store` wrapper and the daemon's `submit`.
2. Indent/outdent on the new format rewrites `RELATED-TO` in place and **keeps the UID** (the
   legacy new-UID rewrite existed for 2Do); dates are kept. Indent appends (`X-TWYDO-ORDER` =
   last sibling + 1); outdent removes `X-TWYDO-ORDER`.
3. New subtasks get `X-TWYDO-ORDER` = highest live sibling order + 1 (copies excluded, §5);
   top-level tasks get none. `CreateAt`/`Reorder` renumber siblings with the same placement
   rules as `store::order::plan_order`, written to `X-TWYDO-ORDER`.
4. Field-edit notices (`edit::own::Notice`) reach the user through an optional
   `notices: Vec<String>` on `Prepared` and on the daemon's `WriteResult`; 3b shows them in the
   TUI and phone.
5. A completed one-time task keeps its `RELATED-TO`, `X-TWYDO-ORDER` and alarms; the completion
   writes `STATUS:COMPLETED`, `COMPLETED:<now UTC>` and `PERCENT-COMPLETE:100` only, and
   reopening removes exactly those (as the legacy one-time pair does, minus 2Do metadata).
6. The completion day for after-done rules is `now` in the configured `timezone` (§7).
7. A copy (`X-TWYDO-COPY-OF`) keeps the live task's alarms (it is completed, so none fire) and
   drops `RRULE`, `X-TWYDO-REPEAT-FROM` and `X-TWYDO-START-DAY`.

## Review Focus

1. **A family operation meeting a read-only member** (a subtask with `RDATE`, a `duplicate UID`
   child): complete/reopen/move of the parent is refused before writing, naming the member;
   a **cancelled** subtask is the exception for move and delete (§10). Test in Task 2.
2. **Undo after a repeating family completion** (P with S, S′1, S′2): undo removes P′ and S″
   and restores P and S byte for byte; redo re-applies. Test in Task 5.
3. **Completing the last occurrence** (`COUNT=1`, or next due after `UNTIL`): no copy; the task
   and its open subtasks are completed in place; reopening restores the rule. Test in Task 4.
4. **A queued op drained after another write changed its target**: the drain re-checks admission
   on the new format and refuses a now-read-only target instead of writing. Test in Task 7.
5. **Legacy pending work under the new format** (journal entry or queued op created by a legacy
   daemon): still held, still reported; new-format pending work no longer counts. Test in Task 1.

## File structure

- Create `crates/twydo-core/src/gate/own.rs`: `pub(crate) fn check(snap: &Snapshot, op: &Op) ->
  Result<(), Blocked>`.
- Create `crates/twydo-core/src/store/own_plan.rs`: the new-format planner.
- Create `crates/twydo-core/src/edit/own/` by turning `edit/own.rs` into `edit/own/mod.rs`
  (field edits, creation: unchanged) plus `edit/own/complete.rs` (complete, copies, reopen)
  and `edit/own/family.rs` (family complete/reopen, member shift, move copies, reparent).
- Modify `store/journal.rs`, `store/queue.rs`, `retired.rs` (format tags), `store/plan.rs` and
  `gate.rs` (dispatch), `store/writer.rs`, `sync/hook.rs`, `store/retired.rs` (fences, restore),
  `views.rs` (`compare_items` reads `Task.order` on the new format), `recur.rs` (step helper).
- Daemon: `protocol/methods.rs` (`WriteResult.notices`), `server/writes.rs`.
- Tests: `crates/twydo-core/tests/common/own.rs` (new-format test env), `tests/own_write.rs`
  (single-task ops), `tests/own_family.rs` (families), `tests/own_store.rs` (queue, undo,
  recovery, restore), daemon `tests/storage_format.rs`.

---

### Task 1: tag pending work with its storage format

**Files:** `store/journal.rs`, `store/queue.rs`, `retired.rs` (archive manifest), `store/plan.rs`
(set the tag), `store/writer.rs`, `sync/hook.rs`, `store/retired.rs`; tests in
`tests/writer.rs`, `tests/new_format_fence.rs`, daemon `tests/storage_format.rs`.

**Interfaces:**
- Produces: `Entry.storage: StorageFormat`, `Item.storage: StorageFormat` and the retired
  archive's `storage: StorageFormat`, each `#[serde(default)]` (absent = `Legacy`) and omitted
  when `Legacy` (`skip_serializing_if`), so legacy files are byte-identical.
  `journal::has_legacy_pending_work(state: &Path) -> io::Result<bool>` replaces
  `has_pending_work` at every caller: counts only `Legacy`-tagged prepared/unreadable entries,
  queued/claimed/unreadable items and unfinished retirements (unreadable counts, fail closed).

- [ ] **Step 1: Tests**
  - `legacy_pending_work_is_still_held_on_the_new_format`: the existing journal, queue and
    retirement cases from Plan 2 keep passing unchanged (files untouched, drain refused,
    message names `format = "legacy"`).
  - `new_format_entries_do_not_block`: a `Prepared` entry and a queued item tagged `New` in the
    state dir → `has_legacy_pending_work` is false; under `New`, `recover_locked_as` rolls the
    `New` entry forward (applies its writes) and leaves a `Legacy` one alone.
  - `the_tag_round_trips`: an `Entry`/`Item` with `storage: New` serializes `"storage":"new"`
    and reads back; one with `Legacy` serializes without the key (bytes equal to today's).
- [ ] **Step 2: Implement.** The planner tags each `Entry` with `snap.config.storage.format`;
  `Writer::enqueue` tags each `Item` with `self.format`; `retire` tags the archive. Recovery
  under `New` rolls forward `New` entries and refuses only while legacy work is pending.
  `refuse_new_format` (writer `push`/`run`, `recover_list`) and the hook fence refuse only while
  `has_legacy_pending_work` is true; `plan_in` keeps its unconditional refusal until Task 3.
- [ ] **Step 3: Verify** `cargo test -p twydo-core` and `cargo test -p twydo-daemon --test
  storage_format`, then the workspace once and clippy.
- [ ] **Step 4: Commit** — `feat(core): tag pending work with its storage format`

### Task 2: admission on the new format

**Files:** create `gate/own.rs`; modify `gate.rs` (`check_with` dispatch); tests
`tests/own_gate.rs`.

**Interfaces:**
- Consumes: `Task.blocked`, `Task.parent`, `Task.copy_of`, `Task.status`, `Snapshot::children`.
- Produces: `gate::own::check(snap, op) -> Result<(), Blocked>`; `check_with` calls it first when
  `snap.config.storage.format == New` (replacing the Plan 2 refusal), so the planner, the drain,
  `tdo op check`, probes and reports all use it. Plan 2's ruling ("check returns the temporary
  refusal") is replaced: check returns these reasons.

Rules, in order (the first failing one is the reason):
1. Unknown target UID or list → the existing "no task with UID" / unknown-list texts.
2. Target `blocked: Some(r)` → `Blocked(r)` (the §10 reason, verbatim).
3. `Change::Kind` in an edit or save → "the new format has no task types".
4. Family ops (complete or reopen of a parent, move or delete of a parent, a repeating parent's
   completion): any member they would change that is read-only → "subtask \"<summary>\" is
   read-only: <reason>". Members a §5 row leaves untouched (copies; cancelled for
   complete/reopen) are not checked; a **cancelled** member of a move or delete is allowed
   (§10).
5. Structure: creating under, or indenting under, a task that has a parent → "subtasks cannot
   have subtasks"; indenting a task that has subtasks → "a task with subtasks cannot become a
   subtask"; a parent in another list → "a subtask must be in its parent's list".
6. Reorder/CreateAt anchors: anchor and target must be siblings (same parent, both live, not
   copies) → "can only reorder among siblings".
7. Everything else is allowed.

- [ ] **Step 1: Tests** (fixture vdirs under `tests/data/own/classify/` and a new
  `tests/data/own/gate/` built from synthetic tasks): one test per rule, each asserting the
  exact reason string; legacy `gate.rs` tests unchanged. (Check/plan agreement is asserted in
  Task 3, once `plan_in` stops refusing.)
- [ ] **Step 2: Implement**; no `Matrix`, contract or 2Do-metadata lookup on the new path.
- [ ] **Step 3: Verify, commit** — `feat(core): admit writes on the new format`

### Task 3: new-format planner, creation, field edits and leaf delete

**Files:** create `store/own_plan.rs`, `tests/common/own.rs`, `tests/own_write.rs`; modify
`store/plan.rs` (dispatch), `store/queue.rs` (`Prepared.notices`), `views.rs`
(`compare_items`), daemon `protocol/methods.rs`, `server/writes.rs`; re-bless the schema.

**Interfaces:**
- Consumes: `gate::own::check`, `edit::own::{new_task, apply_changes, Notice}`,
  `edit::new_uid`, `Plan`, `Target`, `create`.
- Produces: `own_plan::plan(snap: &Snapshot, op: &Op, now: DateTime<Utc>) -> Result<OwnPlan,
  WriteError>` where `OwnPlan { plan: Plan, notices: Vec<String> }`; `plan_in` dispatches on
  `snap.config.storage.format` and copies `notices` into `Prepared.notices`
  (`#[serde(default, skip_serializing_if = "Vec::is_empty")]`). `WriteResult.notices` (same
  attributes) is filled from it by `run_submit` for applied and queued writes.
  Test env: `OwnEnv::new()` copies `tests/data/own/vdir/` into a temp vdir, config
  `storage.format = New`, `timezone = Europe/Warsaw`; `snap()`, `store()` (the common `Store`
  wrapper), `file(rel)`, `task(uid)`.

- [ ] **Step 1: Tests** (`tests/own_write.rs`, all through `Store::apply`):
  - `create_top_level` and `create_subtask_appends`: file `<list>/<uid>.ics`, no
    `X-TWYDO-ORDER` at top level; a subtask's order = highest live sibling + 1, copies ignored.
  - `create_at_and_reorder_renumber_siblings`: placement before/after as in the legacy
    `store_order.rs` cases, asserted on `X-TWYDO-ORDER` values; `views::build_view` lists
    subtasks in that order (`compare_items` uses `Task.order`, then creation time, then UID).
  - `edit_returns_notices`: a timed start with a date due → `Prepared.notices ==
    ["…time dropped…"]` (the `Notice` display text); the daemon `WriteResult` carries it.
  - `edit_refusal_writes_nothing`, `delete_leaf`, `save_without_move` (edit-only `Save`).
  - `check_and_plan_agree`: for every Task 2 refusal case, `Store::apply` refuses with the same
    reason and writes nothing.
  - `no_legacy_bytes`: no written file contains `X-2DOAPP`.
- [ ] **Step 2: Implement** the `Create`, `CreateAt`, `Reorder`, `Edit`, `Save` (with `to:
  None`) and leaf `Delete` arms; other ops return `Blocked("not yet supported on the new
  format")` until Tasks 4–6. Remove the `plan_in` refusal.
- [ ] **Step 3: Verify** core, daemon (`writes`, `schema`), web check; **commit** —
  `feat(core): create, edit and reorder tasks on the new format`

### Task 4: completing and reopening a task

**Files:** create `edit/own/complete.rs`; modify `recur.rs`, `store/own_plan.rs`; tests
`tests/own_write.rs`, `tests/recur.rs`.

**Interfaces:**
- Produces in `recur`: `pub fn step(dates: &Dates, from: NaiveDate, to: NaiveDate, freq:
  Freq) -> Result<Dates, RecurError>`, the start-moving rule of §7 ("How the start moves")
  extracted from `advance` (which now calls it): monthly/yearly by the signed month/year
  difference of `from`→`to` applied to each date's own day with clamp and `start_day`; daily and
  weekly by the day difference; times kept. Used by Task 5 for members.
- Produces in `edit::own`:
  - `complete(cal: &mut Calendar, now: DateTime<Utc>)` and `reopen(cal: &mut Calendar, now)`
    for one-time tasks and copies (`reopen` also removes `X-TWYDO-COPY-OF`, §7 Reopening).
  - `complete_repeating(cal: &Calendar, now, tz: Tz, copy_uid: &str) -> Result<Repeated,
    EditError>`, `enum Repeated { Advanced { live: Calendar, copy: Calendar }, Ended(Calendar) }`:
    `count_exhausted` → `Ended`; else `advance` with `Basis::Due` or
    `Basis::Completion(now in tz)`; `until_passed` → `Ended`; else `decrement_count`, write the
    new `DUE`/`DTSTART`/`X-TWYDO-START-DAY` (in each value's own form), and build the copy
    (call 7). `Ended` completes in place keeping `RRULE`.
  - `reopen_ended(cal, now)`: reopens an `Ended` series with its rule.

- [ ] **Step 1: Tests**
  - `recur::step`: the five §7 "start moves" table rows, through `step` directly.
  - `complete_one_time_and_reopen`: exact bytes (call 5).
  - `complete_repeating_copies_and_advances`: last-day monthly, start 1 Jan / due 31 Jan →
    live start 1 Feb / due 28 Feb; copy has new UID, `X-TWYDO-COPY-OF:<live>`, completed, no
    `RRULE`/`X-TWYDO-REPEAT-FROM`/`X-TWYDO-START-DAY`; `uids == [live, copy]`.
  - `after_done_uses_the_local_completion_day`: `FREQ=MONTHLY` from completion, completed
    2027-01-31T23:30Z under Warsaw (1 Feb local) → due 1 Mar.
  - `count_and_until_end_in_place` (Review Focus 3) and `reopen_ended_keeps_the_rule`.
  - `reopening_a_copy_makes_it_ordinary`: `X-TWYDO-COPY-OF` removed, no `RRULE`, stays where it
    is (top level, or under its parent).
- [ ] **Step 2: Implement** the leaf `Complete`/`Reopen` arms in `own_plan` (kind "complete" /
  "reopen", writes `[create(copy), update(live)]`).
- [ ] **Step 3: Verify, commit** — `feat(core): complete and reopen tasks on the new format`

### Task 5: family operations

**Files:** create `edit/own/family.rs`; modify `store/own_plan.rs`; test
`tests/own_family.rs`, fixtures `tests/data/own/family/`.

**Interfaces:**
- Consumes: Task 4's `complete_repeating`, `complete`, `reopen`, `recur::step`.
- Produces: the §5 table rows for **complete parent**, **reopen parent**, **parent repeats**
  and **delete parent**, and a repeating subtask's own completion (§7 "A repeating subtask").
  Members = live children of the parent (tasks whose `parent` is it), split into open,
  completed, exhausted repeating (completed with `RRULE`), cancelled and copies
  (`copy_of.is_some()`). All writes of one op are one entry with a family guard
  (`Plan::with_family_guard`), as legacy family ops are.

- [ ] **Step 1: Tests**
  - One test per §5 table cell for complete, reopen, repeats and delete (exact member states
    afterwards).
  - `repeating_parent_copies_every_live_subtask`: copies parented to the parent's copy, each
    `X-TWYDO-COPY-OF:<live subtask UID>`, keeping its completion time if done, else the
    parent's; dated subtasks shift by the parent's calendar step (`recur::step`).
  - `the_worked_example`: the §7 P/S steps 1–5 in order, asserting every file after each step,
    including undo of step 3 and of step 2 restoring P and S byte for byte (Review Focus 2) and
    step 5's delete leaving P′1, P′2 and their children.
  - `parent_series_end_completes_open_subtasks_in_place`.
  - `read_only_member_refuses_the_whole_op` (Review Focus 1), with the cancelled exceptions.
- [ ] **Step 2: Implement**; **Step 3: Verify, commit** — `feat(core): family operations on
  the new format`

### Task 6: move, indent/outdent, save with move, list restore

**Files:** modify `edit/own/family.rs`, `store/own_plan.rs`, `store/retired.rs`; tests
`tests/own_family.rs`, `tests/own_store.rs`.

**Interfaces:**
- Produces:
  - `Move` of a top-level task (§9): every member (live subtasks, their copies, cancelled)
    gets a new UID in the destination; within the moved set every `RELATED-TO` and
    `X-TWYDO-COPY-OF` naming a moved UID is rewritten; links from outside are kept; sources
    removed; one entry.
  - `Move` of a subtask alone: top-level in the destination, new UID, `RELATED-TO` and
    `X-TWYDO-ORDER` removed; its copies stay under the old parent.
  - `Reparent` (indent/outdent) per call 2, same list only.
  - `Save` with `to: Some(list)`: the edit, then the move, as one entry.
  - `recover_list` on the new format: the same per-task moves into the destination, remapping
    `UID`, `RELATED-TO` and `X-TWYDO-COPY-OF` only (no JSON keys); copies keep their series
    (§7 Reopening, last sentence).

- [ ] **Step 1: Tests**: `move_family_relinks_inside_the_set` (P, S, S′, cancelled C, and a
  top-level P′ that stays); `move_subtask_alone`; `indent_and_outdent_keep_the_uid`;
  `indent_refusals` (Task 2's structure reasons through the planner); `save_with_move`;
  `retired_list_restore_relinks_copies` (retire a new-format list, restore it, the copy's
  `X-TWYDO-COPY-OF` names the restored live task).
- [ ] **Step 2: Implement**; **Step 3: Verify, commit** — `feat(core): move and restore tasks
  on the new format`

### Task 7: write-path regressions on the new format

**Files:** `tests/own_store.rs`, daemon `tests/storage_format.rs`.

- [ ] **Step 1: Tests** (§12 regressions this plan owns; each on `OwnEnv`):
  - `queued_op_is_replayed`: with the vdir lock held, submit an edit → queued; release; drain
    applies it.
  - `queued_op_on_a_now_read_only_task_is_refused` (Review Focus 4): queue an edit, then write
    an `RDATE` into the file by hand, drain → refused with the §10 reason, file unchanged.
  - `undo_redo_each_op_kind`: create, edit, complete (repeating and one-time), reopen, delete,
    move, reorder, reparent; undo restores every touched file byte for byte, redo re-applies.
  - `interrupted_family_op_rolls_forward`: a prepared family-complete entry with half its writes
    applied (fault injection as in `tests/journal.rs`) → recovery completes it.
  - `divergent_completion_on_two_desktops`: two copies of the vdir complete the same after-done
    task on different days; the sync conflict hook keeps both versions in the conflict store and
    the task shows the conflict warning (reminders from both versions are Plan 3b's test).
  - Daemon: a new-format daemon applies `submit` for create/edit/complete and `undo` over the
    socket; `check` returns a §10 reason for a read-only task.
- [ ] **Step 2: Fix what fails** (in the owning module); **Step 3: Verify** the workspace once,
  clippy, web check; **commit** — `test(core): cover write regressions on the new format`
