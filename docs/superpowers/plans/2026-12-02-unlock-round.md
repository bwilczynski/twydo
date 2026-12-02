# Unlock Round Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Yearly after-done repeats (#181), date-only starts on recurring checklists (#188),
ending recurring projects, yearly and count-ended checklists, and reopening ended series (#176
round 1), verified in one phone round.

**Architecture:** As in the repeat round. The gate is widened behind new or existing matrix
contracts that stay `unverified` in `compat/matrix.toml`. The writer gains a general reopen of
an ended last occurrence. A private candidate matrix lets a branch daemon seed and handle the
"b" twins. After one phone round, each contract flips to `pass` only on its own match, backed by
promoted fixtures and twin tests. All round-created resources are then removed from "Twydo
test".

**Tech Stack:** Rust workspace (`twydo-core`, `tdo`), Python evidence tools, vdirsyncer through
the daemon, 2Do on the iPhone.

**Spec:** `docs/superpowers/specs/2026-12-02-unlock-round-design.md`

## Global Constraints

- The device scope is exactly the spec's round (Y1, K1–K3, PU, PC, CY, CC, RM, RY, RW, RF), on
  the production account's synthetic "Twydo test" list only. No other list, account or global
  write-mode change. The user approves the Task 7 checklist before anything is uploaded.
- The phone does no typing and creates nothing. Twydo seeds every task.
- Private staging, backups, aliases, notes and the candidate matrix live in
  `~/twydo-unlock-round/`, never in git. Every staged state passes
  `tools/capture_fixture.py scan`, and the user confirms it is synthetic before promotion.
- No contract is `pass` in `compat/matrix.toml` before its own round result matches.
- Encodings are unchanged unless a twin shows the phone writes otherwise. Such a writer fix
  enables its shape only after a fresh, approved re-check (spec "Round mechanics").
- Admit only what a twin observes. These stay refused:
  - yearly after done with a start, on a project, or by a cross-frequency change (for example
    monthly after done → yearly after done)
  - after-done families that end, and after-done checklists with a `COUNT`
  - starts on checklists that end (UNTIL or `COUNT`) or repeat yearly, and timed
    starts/alerts/delays on checklists
  - weekly `COUNT` checklists (only monthly `COUNT=2` is seeded)
  - yearly × interval / after done / end on checklists
  - ended shapes that were not seeded: daily `COUNT`, weekly/yearly UNTIL tasks, after-done
    UNTIL, and after-done ended families
- Ending a project is admitted only on its last occurrence (`COUNT=1`, or a date-only UNTIL with
  no next due), which is the case PU and PC observe.
- Branch daemon scope, as in the approved repeat and start-time rounds: the production
  `twydo.service` is stopped first, `tdo status` shows no pending edits, and only then are the
  backup and the baseline taken. Sync stays account-wide (there is no per-list sync), so writes
  are confined to "Twydo test" by issuing operations only against UIDs in `aliases.txt` (no
  `--all` on lists, no list operations).
- The user asked for automatic cleanup. When the round is done (after Task 8's captures and
  scan), Task 9 deletes the round's resources from "Twydo test". It uses an allowlist built from
  `aliases.txt` plus each seed's items and history copies, never "everything newer than the
  baseline". Anything else that appeared in the list is reported, not deleted.
- Commits pass commitlint (`type(scope): subject`, lowercase subject, ≤100 chars) and carry no
  agent attribution. The Cargo target dir is under `~/.cache`, never `/tmp`. Tests isolate
  `XDG_CONFIG_HOME` and `TWYDO_SOCKET`. Test names describe behaviour and never name a reviewer.

## Review Focus

1. A card save that sets a valid date-only checklist start together with a refused field (an
   alert) writes nothing: bytes and journal are unchanged. Test:
   `store_family::checklist_start_with_refused_alert_writes_nothing` (Task 4).
2. Monthly after done → yearly after done stays refused, while yearly → yearly after done passes.
   Test rows in `yearly_after_done_follows_the_observed_transitions` (Task 3).
3. A start on or after the checklist's due is refused, including a later due edit that would
   move the due onto or before a held start. Test rows in
   `checklist_start_admits_only_date_only_starts_before_due` (Task 4).
4. Reopening an ended family whose items are partly completed reopens the parent and only its
   completed items, and holds the open ones. Test: `store_family::reopen_ended_family_reopens_completed_items_only`
   (Task 6).
5. Undo of a reopen of an ended series restores the exact completed bytes. Test:
   `store_family::undo_reopen_ended_series_restores_bytes` (Task 6).

---

### Task 1: Reproduce both refusals and add unverified contracts

**Files:**
- Modify: `crates/twydo-core/src/compat/contracts.rs` (`contracts!` list), `compat/matrix.toml`
- Test: `crates/twydo-core/tests/gate.rs`, `crates/twydo-core/tests/contracts.rs`,
  `crates/twydo-core/tests/gate_contract_parity.rs`

**Interfaces:**
- Produces these contract ids, each `unverified` in all three directions with `evidence = []` and
  notes naming the unlock round:
  - `ContractId::SetRepeatYearlyFromCompletion` (`"set-repeat.yearly-from-completion"`, SetRepeat,
    "repeating a task yearly from completion")
  - `ContractId::SetStartRecurringChecklist` (`"set-start.recurring-checklist"`, SetStart,
    "setting a start date on a recurring checklist")
  - `ContractId::CompleteRecurringProjectEnded` (`"complete.recurring-project-ended"`, Complete,
    "completing the last occurrence of a recurring project that ends")
  - `ContractId::CreateRecurringChecklistYearlyCount` (`"create.recurring-checklist-yearly-count"`,
    Create, "creating or converting a yearly or count-ended recurring checklist")
  - `ContractId::CompleteRecurringChecklistYearlyCount` (`"complete.recurring-checklist-yearly-count"`,
    Complete, "completing a yearly or count-ended recurring checklist")
  - `ContractId::ReopenEndedProject` (`"reopen.ended-project"`, Reopen, "reopening the last
    occurrence of an ended recurring project")
- The existing reopen rows (`reopen.recurring-checklist`, `reopen.repeating-calendar`,
  `reopen.repeating-other`, `reopen.from-completion`) are unchanged here.
- Produces in `tests/gate.rs`: `fn unlock_candidate() -> Matrix`, the embedded matrix with the
  six new rows and the four existing reopen rows at `pass` in all directions. Later tasks reuse
  it, and Task 7 writes the same rows to the private candidate matrix.
- Produces in `tests/gate.rs`: `fn pre_unlock() -> Matrix`, the embedded matrix with those ten
  rows at their pre-round verdicts. This follows `pre_round()`: boundary tests use it, so they
  keep their meaning after Task 10 flips the rows.

- [ ] **Step 1: Reproduce.** First reproduce both refusals through an isolated daemon
  (`XDG_CONFIG_HOME`/`TWYDO_SOCKET` under `~/.cache/twydo-unlock-dry/`, shipped matrix):
  - `tdo op add` with "yearly after done"
  - `tdo op add` plain yearly, then `tdo op edit` to "yearly after done"
  - `tdo op edit --start` on a plain monthly checklist

  Record which of them are refused, and with what text. Then write
  `user_refusals_reproduce_on_the_shipped_matrix` in `tests/gate.rs` with synthetic resources (a
  plain yearly date-only task due 2026-12-10, and a plain monthly checklist due on day 10 with two
  items):
  - `Op::Edit` yearly → "yearly after done" is refused on `Matrix::embedded()`, and the reason
    contains "from-completion edits".
  - `Op::Create` with "yearly after done" and `Op::Complete` of a yearly after-done task: pin the
    actual results as `assert_eq!` on `is_ok()`. Create returns before
    `captured_from_completion_edit`, and completion checks only the independent yearly and
    from-completion profiles (gate.rs ~404, ~534, ~936). If either is admitted today, Task 3
    fences that combined shape behind `SetRepeatYearlyFromCompletion` as well (see Task 3).
  - `Op::Edit` with `Change::Start(Some(Due::Date(2026-12-07)))` on the checklist is refused, and
    the reason contains "checklist creation and text editing".
- [ ] **Step 2:** Run `cargo test -p twydo-core --test gate user_refusals`. Expected: PASS (it pins
  today's behaviour). If the yearly after-done create is refused, note it in the commit body. It
  becomes a Task 3 row.
- [ ] **Step 3:** Add the ids and matrix rows. Run
  `cargo test -p twydo-core --test contracts --test gate_contract_parity` and
  `python3 tools/check_evidence.py`. Expected: pass (add the ids wherever the parity test
  enumerates rows).
- [ ] **Step 4:** Commit `feat(compat): add unverified contracts for the unlock round`.

### Task 2: General reopen of an ended last occurrence (writer)

**Files:**
- Modify: `crates/twydo-core/src/edit/complete.rs` (`reopen_ended_until` → `reopen_ended`),
  `crates/twydo-core/src/edit/mod.rs` (re-export), `crates/twydo-core/src/store/plan.rs`
  (`Op::Reopen`), `crates/twydo-core/src/store/family.rs` (`plan_family_reopen`)
- Test: `crates/twydo-core/tests/edit_complete.rs`, `crates/twydo-core/tests/store_family.rs`

**Interfaces:**
- Produces `pub fn reopen_ended(cal: &mut Calendar, now: DateTime<Utc>) -> Result<(), EditError>`.
  It reopens a completed VTODO that keeps one `RRULE` whose series has no next occurrence
  (`next_due(due, rule, None)` is `None` for UNTIL; `COUNT=1` for count ends). Frequencies:
  daily, weekly, monthly, yearly. Interval 1, no selectors, date-only due (monthly day 1–28),
  due-anchored or from completion (`RecurrenceFrom` 2). It changes only the lifecycle and stamps,
  as `reopen_ended_until` does today: `COUNT`, `RRULE` and meta are left unchanged. The families
  allowed are top-level tasks, checklists and projects. A `parentuid` refuses. Error text:
  `REOPEN_ENDED`.
- `reopen_ended_until` is removed, and its callers use `reopen_ended`.
- `plan_family_reopen` uses `reopen_ended` for a repeating parent and `reopen_one_time`
  otherwise. Items are unchanged in behaviour (completed items → `reopen_member`, open items
  held).

- [ ] **Step 1: Write the failing tests** (`edit_complete.rs`; synthetic calendars built with the
  file's existing helpers):
  - `reopen_ended_count_task_changes_only_lifecycle`: a completed monthly `COUNT=1` task, a
    yearly `COUNT=1` task, a weekly `COUNT=1` task and a monthly after-done `COUNT=1` task each
    reopen, with `STATUS:NEEDS-ACTION` and no `COMPLETED`, and every other line byte-equal
    except `DTSTAMP`/`LAST-MODIFIED`.
  - `reopen_ended_refuses_a_live_series`: monthly `COUNT=2` completed is refused with
    `REOPEN_ENDED`, and so is an UNTIL after the due.
  - The existing `reopen_ended_until` tests keep passing under the new name.
  - `store_family::reopen_ended_family_reopens_completed_items_only` (a monthly `COUNT=1`
    checklist completed in place with one completed and one open item) and
    `store_family::undo_reopen_ended_series_restores_bytes`.
- [ ] **Step 2:** Run `cargo test -p twydo-core --test edit_complete --test store_family reopen`.
  Expected: the new tests FAIL.
- [ ] **Step 3:** Implement `reopen_ended`, and switch `store/plan.rs` and `plan_family_reopen`
  to it.
- [ ] **Step 4:** Run `cargo test -p twydo-core`. Expected: pass. Commit
  `feat(core): reopen the last occurrence of any ended series`.

### Task 3: Yearly after done, behind its contract (Y1)

**Files:**
- Modify: `crates/twydo-core/src/gate.rs` (`captured_from_completion_edit`, `fc_transition_ok`,
  and the create path if Task 1 found the create refused)
- Test: `crates/twydo-core/tests/gate.rs`, `crates/twydo-core/tests/edit_complete.rs`

**Interfaces:**
- Consumes: `unlock_candidate()` and `ContractId::SetRepeatYearlyFromCompletion` (Task 1).
- Produces `fn yearly_after_done_edit(snap: &Snapshot, m: &Matrix, mode: WriteMode, i: usize, changes: &[Change]) -> Option<Result<(), Blocked>>`
  in `gate.rs`. It returns `Some` only for a standalone, open, top-level `TaskKind::Task` with a
  date-only due on day 1–28, no start, alert, delay or end, whose transition is one of:
  none → yearly after done, yearly → yearly after done, yearly after done → none, yearly after
  done → yearly after done with another interval (`Repeat` or `RepeatInterval`). It is checked
  before both `plain_repeat_transition` (gate.rs ~339, which would otherwise refuse the
  yearly → yearly after done reshape) and `captured_from_completion_edit`, and it requires
  `SetRepeatYearlyFromCompletion`. Every other yearly after-done edit (projects, starts,
  cross-frequency) falls through to today's refusals. `fc_transition_ok` and the `plain`
  closure are unchanged.
- If Task 1 found creating or completing a yearly after-done task admitted today, add
  `SetRepeatYearlyFromCompletion` to the create path for that class and to the yearly
  from-completion completion path. The shipped matrix then refuses both until the round, and
  `pre_unlock()` pins that.

- [ ] **Step 1: Write the failing tests:**
  - `yearly_after_done_follows_the_observed_transitions` (synthetic standalone tasks;
    `unlock_candidate()`, Verified).
    - These pass: none → "yearly after done", "yearly" → "yearly after done", "yearly after
      done" → none, and "yearly after done" → "2y after done" (as `Repeat` and as
      `RepeatInterval(2)`).
    - These are refused: "monthly after done" → "yearly after done", "yearly after done" →
      "weekly after done", "yearly after done until 2027-06-01", "yearly after done" on a task
      with a date-only start, "2y after done" with a start, and "yearly" → "yearly after done"
      on a project.
    - With `embedded()`, every yearly after-done row is refused.
  - In `verified_from_completion_edit_rows_do_not_enable_uncaptured_shapes`, keep
    `("yearly after done", false)` and `("2y after done", false)` on `embedded()`.
  - `edit_complete::yearly_after_done_completion_advances_from_today`: a task due 2026-12-10,
    "yearly after done", completed on 2026-12-05, gets a live due of 2027-12-05 and one history
    copy.
- [ ] **Step 2:** Run `cargo test -p twydo-core --test gate --test edit_complete yearly`.
  Expected: FAIL.
- [ ] **Step 3:** Implement `yearly_after_done_edit` and call it where the Interfaces block says
  (plus the create/completion fence if Task 1 found one). Leave `REASON` unchanged.
- [ ] **Step 4:** Run `cargo test -p twydo-core`. Expected: pass. Commit
  `feat(gate): admit yearly after-done repeats behind their contract`.

### Task 4: Date-only starts on recurring checklists, behind their contract (K1–K3)

**Files:**
- Modify: `crates/twydo-core/src/gate.rs` (`date_only_schedule`, `captured_schedule`,
  `captured_checklist_write`, `checklist_repeat_shape`, the recurring-checklist completion guards
  in `check_with`, and the contract mapping for `Change::Start` on a checklist, ~line 1265),
  `crates/twydo-core/src/gate/checklist_edit.rs` (`date_only_meta` users)
- Possibly modify: `crates/twydo-core/src/edit/complete.rs` and `edit/family.rs`, only if the
  family completion test below shows the parent's start is not moved
- Test: `crates/twydo-core/tests/gate.rs`, `crates/twydo-core/tests/edit_complete.rs`

**Interfaces:**
- Consumes: `unlock_candidate()` and `ContractId::SetStartRecurringChecklist` (Task 1).
- The start encoding is unchanged: the start lives only in JSON `StartDate` (a UTC midnight for a
  date); raw `DTSTART` is absent or mirrors `DUE` (edit/mod.rs `set_start`, model/task.rs ~225).
  `complete_recurring` already moves `StartDate` by the due's days and refuses an independent
  `DTSTART` (edit/complete.rs ~518–577).
- Produces `fn checklist_start_shape(t: &Task, start_after: Option<NaiveDate>, due_after: NaiveDate, m: &Matrix, mode: WriteMode) -> bool`
  in `gate.rs`. It checks the effective start after the edit: either none, or a date-only start
  (`StartDate` a positive UTC midnight, no own `DTSTART`) strictly before the due after the edit.
  The rule must be plain monthly interval 1 due-anchored without an end (K1/K2), or every-N-months
  after done without an end (K3; only if K3 matches). It also requires no `duetime`, no alerts, a
  `StartDayDelay` of 0, and `SetStartRecurringChecklist` to pass.
- It is used only for the K operations: setting, changing or removing the start, text edits,
  item additions, and completion of a checklist that has a start. The scheduling guards in
  `gate/checklist_edit.rs` (due and interval edits, ~41–45 and ~92–121) and the member guards
  stay as they are, so a due or interval edit on a checklist with a start stays refused.
- `Change::Start` on a top-level recurring checklist maps to `SetStartRecurringChecklist` (not
  `SetStartTask`), and only `Some(Due::Date(_))` or `None` is admitted.

- [ ] **Step 1: Write the failing tests** (synthetic top-level checklist, two plain items, one
  completed; due 2026-12-10):
  - `checklist_start_admits_only_date_only_starts_before_due` (`unlock_candidate()`).
    - These pass: setting the start to 2026-12-07 on plain monthly and "3m after done"
      checklists, changing it from 2026-12-07 to 2026-12-05, a start plus a title in one save
      (the control), then a title edit, an item add and a start removal on the checklist that
      has the start.
    - These are refused:
      - a start of 2026-12-10 or 2026-12-12, or a timed start
      - a start on "2w", "monthly until 2026-12-10", "monthly 2 times" and yearly checklists, and
        on a project
      - a due edit to 2026-12-06 on a checklist whose start is 2026-12-07
      - an interval edit on a checklist that has a start
    - With `pre_unlock()` (the shipped rows at their pre-round verdicts), every start change is
      refused with the Task 1 reason.
  - `store_family::checklist_start_with_refused_alert_writes_nothing`: an `Op::Save` with a valid
    date-only start plus an alert, through the test store (`tests/common/store.rs`), is refused.
    The checklist's bytes and the journal are unchanged.
  - `completing_a_checklist_with_a_start_needs_its_contract`: refused on `embedded()`, passes
    on `unlock_candidate()` for monthly and "3m after done".
  - `edit_complete::checklist_start_moves_with_its_due_on_completion`: monthly, due 2026-12-10,
    start 2026-12-07, completed 2026-12-05 → live due 2027-01-10 and start 2027-01-07. Items are
    reset with no dates of their own, and the history copy keeps the old start. For "3m after
    done", completed 2026-12-05 → due 2027-03-05 and start 2027-03-02.
- [ ] **Step 2:** Run `cargo test -p twydo-core --test gate --test edit_complete checklist_start`.
  Expected: FAIL.
- [ ] **Step 3:** Implement `checklist_start_shape`, and use it in the K paths and the contract
  mapping. If the completion test fails only on the start, make family completion move the
  parent's `StartDate` the way `complete_recurring` does for a task.
- [ ] **Step 4:** Run `cargo test -p twydo-core`. Expected: pass. Commit
  `feat(gate): admit date-only starts on recurring checklists behind their contract`.

### Task 5: Ending projects, yearly and count-ended checklists, and ended reopen, behind contracts

**Files:**
- Modify: `crates/twydo-core/src/gate.rs` (the `PROJECT_END` block; `checklist_variant` and its
  users; rule 5b reopen; the `Op::Reopen` contract mapping, ~line 1248)
- Test: `crates/twydo-core/tests/gate.rs`, `crates/twydo-core/tests/edit_complete.rs`

**Interfaces:**
- Consumes: Task 1 ids, `unlock_candidate()`, and `reopen_ended` (Task 2).
- `checklist_variant` returns a new tri-state: `enum ChecklistRule { Plain, Variant, YearlyCount }`
  wrapped in `Option`. `YearlyCount` is yearly (interval 1, due-anchored, no end, no selectors)
  or monthly interval 1, due-anchored, with `End::Count(_)`. Due day 1–28. It needs
  `CreateRecurringChecklistYearlyCount` (create, convert, repeat change) or
  `CompleteRecurringChecklistYearlyCount` (completion). Weekly `COUNT` is not included.
- Produces `fn ending_project_last(snap: &Snapshot, i: usize, today: NaiveDate) -> bool`. It is
  true for a top-level flat project with a monthly interval-1, due-anchored, date-only rule on
  day 1–28, no start/alert/delay, plain items, that is at its last occurrence: `COUNT=1`, or a
  date-only `UNTIL` with `next_due(due, rule, None) == None`. Both completion blockers use it:
  the `PROJECT_END` block, and the UNTIL blocker at gate.rs ~505–515, whose `captured_until`
  accepts only standalone tasks. With `CompleteRecurringProjectEnded` and no cancelled item, it
  admits. A live UNTIL, `COUNT=2` and after-done endings stay refused.
- Produces `fn ended_reopen_case(snap: &Snapshot, i: usize) -> Option<ContractId>`. Rule 5b
  (gate.rs ~259–299) enforces it itself, because rule 5b returns before `operation_contracts`.
  It maps only the seeded combinations, after checking the end, the anchor and a plain
  interval-1 date-only schedule on day 1–28:
  - a monthly `COUNT=1` checklist → `ReopenRecurringChecklist`
  - a monthly project at `COUNT=1` or at its last UNTIL → `ReopenEndedProject`
  - a monthly after-done `COUNT=1` task → `ReopenFromCompletion`
  - a monthly or yearly due-anchored `COUNT=1` task → `ReopenRepeatingCalendar`
  - a weekly due-anchored `COUNT=1` task → `ReopenRepeatingOther`
  - the two legacy daily/monthly UNTIL tasks keep their current rows
  - anything else → `REOPEN_ENDED`

  For `ReopenRepeatingCalendar`, which already has baseline and readback `pass`, the path
  requires the `twydo_to_iphone` direction explicitly in every write mode, so Test mode does not
  admit it before the round (`Matrix::require` ignores that direction in Test mode,
  contracts.rs ~358–380).

- [ ] **Step 1: Write the failing tests** (`unlock_candidate()` versus `embedded()`):
  - `ending_projects_complete_behind_their_contract` (completion only; creating an ending
    project is already admitted):
    - "until <due>" and "monthly 1 time" projects pass on the candidate and are refused on
      `pre_unlock()`.
    - These are refused on both matrices: an UNTIL project with a next date left, "monthly 2
      times", "monthly after done 1 time", "2m 1 time", a project with a start, a project with a
      timed due, and a project with a cancelled item.
  - `yearly_and_count_checklists_follow_their_contracts`:
    - These pass on the candidate: creating "yearly" and "monthly 2 times" checklists,
      converting a yearly task, and completing each.
    - These are refused: "weekly 2 times", "2y", "yearly after done", "yearly until …",
      "monthly after done 2 times", and a yearly checklist due on the 29th.
    - With `pre_unlock()` all of them are refused, and plain monthly still passes.
  - `ended_series_reopen_maps_to_its_row`: one row per mapping case, in both Verified and Test
    mode. Each passes on the candidate and is refused on `pre_unlock()` naming its row. These stay
    refused: daily `COUNT=1`, weekly and yearly UNTIL tasks, after-done UNTIL, and an after-done
    ended checklist.
  - `edit_complete::count_checklist_completes_then_ends_in_place`: monthly "2 times" due
    2026-12-10 is completed → live due 2027-01-10 with a history copy and `COUNT=1`, then
    completed again → completed in place with no new history copy (matching C3's in-place end).
  - `edit_complete::ending_project_completes_in_place`: for UNTIL and `COUNT=1`.
- [ ] **Step 2:** Run `cargo test -p twydo-core --test gate --test edit_complete`. Expected: the
  new tests FAIL.
- [ ] **Step 3:** Implement the guards and mappings.
- [ ] **Step 4:** Run `cargo test -p twydo-core`. Expected: pass. Commit
  `feat(gate): admit ending families, yearly and count checklists and ended reopen behind contracts`.

### Task 6: Twydo-side dry run

**Files:** none in the repo; private `~/twydo-unlock-round/` (`candidate-matrix.toml`,
`seed.sh`, `twins.sh`).

**Interfaces:**
- Consumes: Tasks 1–5, built with `cargo build --release -p tdo`.
- Produces `candidate-matrix.toml`: `compat/matrix.toml` with the `unlock_candidate()` rows at
  `pass`.
- Produces `seed.sh`. It creates every seed through `tdo op add` / `tdo op edit` /
  `tdo op complete` against the running daemon, with synthetic titles `Y1a unlock` … `RFb unlock`
  and items `item 1`, `item 2` (item 1 completed by Twydo). Dues are 2026-12-10, except as noted:
  - Y1: plain yearly, then edited to "yearly after done".
  - K1: plain monthly checklist, then start edited to 2026-12-07.
  - K2: plain monthly checklist.
  - K3: "3m after done" checklist, then start edited to 2026-12-07.
  - PU: monthly project "until 2026-12-10".
  - PC: monthly project "monthly 1 time".
  - CY: yearly task, converted with `--kind checklist`.
  - CC: checklist "monthly 2 times".
  - RM / RY / RW / RF: "monthly 1 time" / "yearly 1 time" / "weekly 1 time" / "monthly after
    done 1 time" tasks, then completed.
  - It writes `aliases.txt` (alias → UID).
- Produces `twins.sh` in three stages, each followed by `tdo sync` and a capture point:
  1. Complete Y1b, K1b, K3b, PUb, PCb and CYb, and CCb once. Family parents use
     `tdo op complete --all` (cli/op.rs ~581).
  2. Complete CCb a second time.
  3. Reopen PUb, PCb, CCb, RMb, RYb, RWb and RFb.
- In `seed.sh`, mark which operations are setup on already-verified paths (plain creates,
  conversions, `complete.count` on the R seeds) and which need the candidate matrix.

- [ ] **Step 1:** Run `seed.sh` and then `twins.sh` against an isolated test daemon
  (`XDG_CONFIG_HOME` and `TWYDO_SOCKET` under `~/.cache/twydo-unlock-dry/`, started with
  `--matrix ~/twydo-unlock-round/candidate-matrix.toml`). Expected: every op is admitted. Stop it
  with `tdo daemon stop`. Fix the gate (in its task's file, with a test) for any refusal, and
  re-run.
- [ ] **Step 2:** Run the same scripts against the shipped matrix, in Verified and in Test mode.
  Expected: setup operations pass and every candidate operation is refused. This proves nothing
  is reachable before the round.

### Task 7: Round checklist (stops for approval)

**Files:** private `~/twydo-unlock-round/checklist.md`, `notes.md`.

- [ ] **Step 1:** Write `checklist.md`:
  - **Prepare:**
    - Run `tdo sync` and check that `tdo status` shows no pending edits.
    - Stop `twydo.service`.
    - Back up `~/.local/share/twydo/vdir` and the daemon state to
      `~/twydo-unlock-round/backup-<UTC stamp>/`.
    - Record the "Twydo test" pre-round member list in `baseline-members.txt`.
    - Start the branch daemon with
      `TWYDO_NOTIFIER=off tdo daemon --matrix ~/twydo-unlock-round/candidate-matrix.toml`.
    - Run `seed.sh`, then `tdo sync`, then capture `twydo-seeded`.
  - **Phone steps** (the spec's 1–7), with a capture after each: `phone-viewed-and-k2`,
    `phone-completed-once` (after CCa's first completion, before the rest), `phone-completed`,
    `phone-reopened`, `twydo-completed-once`, `twydo-completed`, `twydo-reopened`,
    `phone-checked`. Each step lists the expected resource count for "Twydo test", and records
    the local day of each phone completion.
  - **Restore** the mise `tdo` and `twydo.service`.
  - **Cleanup** (Task 9).
  - **Rollback:** a local rollback (stop the branch daemon, restore the backup, restart
    `twydo.service`) does not undo what was already uploaded. Anything uploaded is removed by the
    Task 9 cleanup, from its allowlist.
- [ ] **Step 2: Checkpoint.** Show the user `checklist.md`, the phone actions and the rollback.
  Wait for explicit approval before Task 8.

### Task 8: The round (human-in-the-loop)

**Files:** private staging only.

- [ ] **Step 1:** Prepare as in the checklist, then capture `twydo-seeded` with
  `python3 tools/capture_fixture.py capture … --collection <Twydo test id>` and every seed
  `--resource`.
- [ ] **Step 2:** Ask the user to sync, open Y1a/Y1b, K1a/K1b and K3a/K3b and report the repeat
  and start of each (QA1, QB1), then set K2's start to 2026-12-07. Run `tdo sync` and capture.
  If the phone shows any Twydo write wrongly, stop and report to the user.
- [ ] **Step 3:** Ask the user to complete CCa once. Run `tdo sync` and capture
  `phone-completed-once`. Then ask them to complete Y1a, K1a, K3a, PUa, PCa and CYa, and CCa
  again (confirming "complete all items" if asked). Run `tdo sync`, capture `phone-completed`,
  and note the local day.
- [ ] **Step 4:** Ask the user to reopen PUa, PCa, CCa, RMa, RYa, RWa and RFa. Run `tdo sync` and
  capture.
- [ ] **Step 5:** The same day, run `twins.sh` stage by stage, capturing `twydo-completed-once`,
  `twydo-completed` and `twydo-reopened`. Ask the user to open each "b" twin and say whether it
  matches its "a" twin (QE). Capture `phone-checked`, and record the answers in `notes.md`.
- [ ] **Step 6:** Restore the mise `tdo` and restart `twydo.service`. Run
  `capture_fixture.py scan` and show the result to the user for synthetic confirmation.

### Task 9: Clear the round from "Twydo test"

**Files:** private `~/twydo-unlock-round/cleanup.txt`.

- [ ] **Step 1:** Build the allowlist in `cleanup.txt`:
  - every UID in `aliases.txt`
  - every item of a seeded family (its parent link names a seed)
  - every history copy whose JSON `RUID` names a seed, plus the items of a family history copy

  Take each UID from the final capture and confirm it is in that capture.
- [ ] **Step 2:** With the restored production `tdo`, delete them with `tdo op delete <uid>`.
  Families are deleted as a whole, after checking that the family's members on disk equal the
  allowlisted ones. Standalone resources are deleted one by one. Record each result, then run
  `tdo sync`.
- [ ] **Step 3:** Expected: none of the allowlisted UIDs remain in "Twydo test". Report to the
  user anything else that differs from `baseline-members.txt`, without deleting it. Report any
  deletion the shipped matrix refuses, and do not force it.

### Task 10: Evidence, verdicts and twin tests

**Files:**
- Create the fixtures `set-repeat/yearly-from-completion/` (Y1), `set-start/recurring-checklist/`
  (K1–K3), `complete/ending-projects/` (PU, PC), `complete/checklist-yearly-count/` (CY, CC) and
  `reopen/ended-series/` (PU, PC, CC, RM, RY, RW, RF). Each holds the states from Task 8 and a
  `case.toml` written as in `fixtures/complete/checklist-variants/case.toml`.
- Modify: `compat/matrix.toml`, `crates/twydo-core/tests/edit_complete.rs`,
  `crates/twydo-core/tests/gate.rs` (`pre_round()`-style `pre_unlock()` for boundary tests), and
  the spec's `## Round results` section

- [ ] **Step 1: Twin tests.** Y1 is standalone and uses the `check_twin_step` pattern
  (`tests/edit_complete.rs`). The families (K1, K3, PU, PC, CY, CC with both completions, and the
  family reopens) and the standalone reopens are replayed through `store::plan` with the test
  wrapper (`tests/common/store.rs`), starting from the "b" state before the operation and using
  the phone operation's recorded local day. Each `twin_<alias>_matches_the_phone` compares
  against the phone's "a" state:
  - the full family membership
  - normalized parent/child links
  - the live and history bytes of the parent and every item
  - the exact `COUNT` transition

  Identity and stamps are masked. For K2, `checklist_start_set_on_the_phone_reads_as_date_only`
  checks a start of 2026-12-07 and unchanged items. The seeded families end with every item
  completed, so the mixed-item reopen test from Task 2 stays a local preservation check and is
  not cited as phone evidence.
- [ ] **Step 2:** Run them. Expected: pass for the matching shapes. A writer mismatch (bytes
  differ while the phone displays correctly) leaves that shape's row `unverified` and goes into
  `## Round results` as a known failure. The writer may be fixed, but it is enabled only after a
  fresh, approved re-check.
- [ ] **Step 3:** Promote the cases (scan clean, user confirmed). There is one commit per shape
  group whose twins matched: Y1; K (and K3 separately, if only K1/K2 matched); PU/PC; CY/CC; and
  each reopen row. Each commit flips that group's rows to `pass` with its case in `evidence`,
  narrows a guard with a test row if only part of a row's shapes matched, and moves that group's
  boundary tests onto `pre_unlock()` (including the yearly rows in
  `verified_from_completion_edit_rows_do_not_enable_uncaptured_shapes`). After each commit, run
  `python3 tools/check_evidence.py` and `cargo test --workspace`. Expected: pass. Message:
  `test(evidence): verify <group>`.

### Task 11: Docs and finish

**Files:**
- Modify: `docs/compatibility.md` (the recurring checklist/project and repeat-from-completion
  table rows, the operations table, and the remaining-limits paragraphs), `docs/tasks.md` (where
  it describes refused starts, ending projects and reopening), `docs/reference/evidence.md`
  (remaining restrictions and the new cases), `AGENTS.md` ("Current work": this round complete),
  and the spec status.

- [ ] **Step 1:** Update the pages. Run `python3 tools/check_links.py`. Expected: pass.
- [ ] **Step 2:** Run `cargo test --workspace`, `cargo clippy --workspace -- -D warnings`, and
  commitlint from `origin/main`. Expected: pass.
- [ ] **Step 3:** Commit `docs: describe yearly after done, checklist starts and ended series`.
  The PR body closes #181 only if Y1 matched and #188 only if K1/K2 matched. It ticks only the
  #176 round-1 boxes whose groups matched, and lists the rest as known failures (#176 stays open
  for round 2).
