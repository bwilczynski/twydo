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
- Stays refused: yearly after done with a start, after-done families that end, after-done
  checklists with a `COUNT`, timed starts/alerts/delays on checklists, yearly × interval / after
  done / end on checklists, and ended shapes not seeded (for example daily `COUNT`).
- When the round is done (after Task 8's captures and scan), every resource the round created in
  "Twydo test" is deleted (Task 9). The list then holds exactly its pre-round members.
- Commits pass commitlint (`type(scope): subject`, lowercase subject, ≤100 chars) and carry no
  agent attribution. The Cargo target dir is under `~/.cache`, never `/tmp`. Tests isolate
  `XDG_CONFIG_HOME` and `TWYDO_SOCKET`. Test names describe behaviour and never name a reviewer.

## Review Focus

1. A card save that sets a checklist start together with a refused field (a timed start, or an
   alert) writes nothing. Test: `gate::checklist_start_mixed_save_with_refused_field_refuses_whole_save`
   (Task 4).
2. Monthly after done → yearly after done stays refused, while none → yearly after done passes.
   Test rows in `yearly_after_done_follows_the_observed_transitions` (Task 3).
3. A start on or after the checklist's due is refused. Test row in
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

- [ ] **Step 1: Reproduce.** Write `user_refusals_reproduce_on_the_shipped_matrix` in
  `tests/gate.rs`, using the `fixtures/set-due/from-completion` seed already used by
  `verified_from_completion_edit_rows_do_not_enable_uncaptured_shapes`, and a synthetic plain
  monthly checklist (date-only due on day 10, two items):
  - `Op::Edit` with `Change::Repeat(Some(repeat("yearly after done")))` is refused on
    `Matrix::embedded()`, and the reason contains "from-completion edits".
  - `Op::Create` of a task due 2026-12-10 with "yearly after done": record the actual result in
    the test as an `assert_eq!` on `is_ok()`.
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
- `fc_transition_ok` gains a `yearly: bool` parameter (whether `SetRepeatYearlyFromCompletion`
  passes). With it, these pairs are added: `(None, Some((Yearly, true)))`,
  `(Some((Yearly, false)), Some((Yearly, true)))` and `(Some((Yearly, true)), None)`, plus
  same-pair interval changes.

- [ ] **Step 1: Write the failing tests:**
  - `yearly_after_done_follows_the_observed_transitions` (the from-completion seed;
    `unlock_candidate()`, Verified). These pass: none → "yearly after done", "yearly" → "yearly
    after done", "yearly after done" → none, "yearly after done" → "2y after done" (as `Repeat`
    and as `RepeatInterval(2)`). These are refused: "monthly after done" → "yearly after done",
    "yearly after done" → "weekly after done", "yearly after done until 2027-06-01", "yearly
    after done" with a date-only start. With `embedded()` every yearly row is refused.
  - In `verified_from_completion_edit_rows_do_not_enable_uncaptured_shapes`, keep
    `("yearly after done", false)` and `("2y after done", false)` on `embedded()`.
  - `edit_complete::yearly_after_done_completion_advances_from_today`: a task due 2026-12-10,
    "yearly after done", completed on 2026-12-05, gets a live due of 2027-12-05 and one history
    copy.
- [ ] **Step 2:** Run `cargo test -p twydo-core --test gate --test edit_complete yearly`.
  Expected: FAIL.
- [ ] **Step 3:** In `captured_from_completion_edit`, the `plain` closure accepts Yearly when
  `require(m, mode, SetRepeatYearlyFromCompletion)` passes. Pass that flag to `fc_transition_ok`.
  The start guard (`date_start`) stays monthly/weekly only. Update `REASON` to "from-completion
  edits are verified only for standalone monthly/weekly/yearly rules without an end, within the
  captured anchor changes", and fix the tests that pin the old text.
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
- Produces `fn checklist_start_ok(t: &Task, m: &Matrix, mode: WriteMode) -> bool` in `gate.rs`. It
  is true when the checklist has no start, or when it has a date-only `DTSTART` before its due, a
  JSON `StartDate` on a UTC midnight that agrees with it, no `duetime`, no alerts, a
  `StartDayDelay` of 0, and `SetStartRecurringChecklist` passes. Every checklist guard that
  today requires "no start" uses it instead.
- `Change::Start` on a top-level recurring checklist maps to `SetStartRecurringChecklist` (not
  `SetStartTask`), and only `Some(Due::Date(_))` or `None` is admitted.

- [ ] **Step 1: Write the failing tests** (synthetic top-level checklist, two plain items, one
  completed; due 2026-12-10):
  - `checklist_start_admits_only_date_only_starts_before_due` (`unlock_candidate()`). These pass:
    setting the start to 2026-12-07 on plain monthly, "2w", "3m after done" and "monthly until
    2026-12-10" checklists; then a title edit, an item add and a start removal on the checklist
    with the start. These are refused: a start of 2026-12-10 or 2026-12-12, a timed start, a
    start on a yearly checklist, and a start on a project. With `embedded()` every start change
    is refused, with the Task 1 reason.
  - `checklist_start_mixed_save_with_refused_field_refuses_whole_save`: a title change plus a
    timed start is refused.
  - `completing_a_checklist_with_a_start_needs_its_contract`: refused on `embedded()`, passes
    on `unlock_candidate()` for monthly and "3m after done".
  - `edit_complete::checklist_start_moves_with_its_due_on_completion`: monthly, due 2026-12-10,
    start 2026-12-07, completed 2026-12-05 → live due 2027-01-10 and start 2027-01-07. Items are
    reset with no dates of their own, and the history copy keeps the old start. For "3m after
    done", completed 2026-12-05 → due 2027-03-05 and start 2027-03-02.
- [ ] **Step 2:** Run `cargo test -p twydo-core --test gate --test edit_complete checklist_start`.
  Expected: FAIL.
- [ ] **Step 3:** Implement `checklist_start_ok`, and use it in the guards and the contract
  mapping. If the completion test fails only on the start, make family completion move the
  parent's `DTSTART`/`StartDate` by the due's days, as `complete_recurring` does for a task.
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
  wrapped in `Option`. `YearlyCount` is either yearly (interval 1, due-anchored, no end, no
  selectors) or weekly/monthly at interval 1, due-anchored, with `End::Count(_)`. Due day 1–28.
  `YearlyCount` needs `CreateRecurringChecklistYearlyCount` (create, convert, repeat change) or
  `CompleteRecurringChecklistYearlyCount` (completion).
- Ending projects: a top-level flat project with a monthly interval-1, due-anchored, date-only
  rule ending in a date-only `UNTIL` or a `COUNT` completes when `CompleteRecurringProjectEnded`
  passes and it has no cancelled item. After done plus an end stays refused (`PROJECT_END`).
- Reopen mapping for a completed resource that keeps its `RRULE` (rule 5b), via `reopen_ended`'s
  shape. The existing UNTIL daily/monthly top-level tasks keep their current rows. Otherwise:
  - a recurring checklist → `ReopenRecurringChecklist`
  - a recurring project → `ReopenEndedProject`
  - a task that repeats from completion → `ReopenFromCompletion`
  - a monthly or yearly task → `ReopenRepeatingCalendar`
  - a weekly task → `ReopenRepeatingOther`
  - anything else → `REOPEN_ENDED`

- [ ] **Step 1: Write the failing tests** (`unlock_candidate()` versus `embedded()`):
  - `ending_projects_complete_behind_their_contract`: monthly "until <due>" and "monthly 1 time"
    projects pass on the candidate and are refused on embedded with `PROJECT_END`. "Monthly after
    done 1 time" is refused on both. A cancelled item is refused.
  - `yearly_and_count_checklists_follow_their_contracts`: creating "yearly", "monthly 2 times"
    and "weekly 2 times" checklists, converting a yearly task, and completing each pass on the
    candidate. "2y", "yearly after done", "yearly until …", "monthly after done 2 times" and a
    yearly checklist due on the 29th are refused. With embedded all of them are refused, and
    plain monthly still passes.
  - `ended_series_reopen_maps_to_its_row`: one row per mapping case above. Each passes on the
    candidate, is refused on embedded naming its row, and a daily `COUNT=1` task stays refused.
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
- Produces `twins.sh`. It runs step 6 of the spec on the "b" twins: complete Y1b, K1b, K3b, PUb,
  PCb and CYb, complete CCb twice, then reopen PUb, PCb, CCb, RMb, RYb, RWb and RFb.

- [ ] **Step 1:** Run `seed.sh` and then `twins.sh` against an isolated test daemon
  (`XDG_CONFIG_HOME` and `TWYDO_SOCKET` under `~/.cache/twydo-unlock-dry/`, started with
  `--matrix ~/twydo-unlock-round/candidate-matrix.toml`). Expected: every op is admitted. Stop it
  with `tdo daemon stop`. Fix the gate (in its task's file, with a test) for any refusal, and
  re-run.
- [ ] **Step 2:** Run the same seed against the shipped matrix. Expected: every new shape is
  refused, which proves nothing is reachable before the round.

### Task 7: Round checklist (stops for approval)

**Files:** private `~/twydo-unlock-round/checklist.md`, `notes.md`.

- [ ] **Step 1:** Write `checklist.md`:
  - **Prepare:**
    - Back up `~/.local/share/twydo/vdir` and the daemon state to
      `~/twydo-unlock-round/backup-<UTC stamp>/`.
    - Record the "Twydo test" pre-round member list in `baseline-members.txt`.
    - Stop `twydo.service` and start the branch daemon with
      `TWYDO_NOTIFIER=off tdo daemon --matrix ~/twydo-unlock-round/candidate-matrix.toml`.
    - Run `seed.sh`, then `tdo sync`, then capture `twydo-seeded`.
  - **Phone steps** (the spec's 1–7), with a capture after each: `phone-viewed-and-k2`,
    `phone-completed`, `phone-reopened`, `twydo-twins`, `phone-checked`. Each step lists the
    expected resource count for "Twydo test".
  - **Restore** the mise `tdo` and `twydo.service`.
  - **Cleanup** (Task 9).
  - **Rollback:** stop the branch daemon, restore the backup, and restart `twydo.service`.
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
- [ ] **Step 3:** Ask the user to complete Y1a, K1a, K3a, PUa, PCa and CYa, and CCa twice
  (confirming "complete all items" if asked). Run `tdo sync`, capture, and note the date.
- [ ] **Step 4:** Ask the user to reopen PUa, PCa, CCa, RMa, RYa, RWa and RFa. Run `tdo sync` and
  capture.
- [ ] **Step 5:** The same day, run `twins.sh`, then `tdo sync`, and capture. Ask the user to
  open each "b" twin and say whether it matches its "a" twin (QE). Capture again, and record the
  answers in `notes.md`.
- [ ] **Step 6:** Restore the mise `tdo` and restart `twydo.service`. Run
  `capture_fixture.py scan` and show the result to the user for synthetic confirmation.

### Task 9: Clear the round from "Twydo test"

**Files:** private `~/twydo-unlock-round/cleanup.txt`.

- [ ] **Step 1:** Using the restored production `tdo`, list the "Twydo test" members, and take
  every resource not in `baseline-members.txt`: the seeds, their items, their history copies and
  K2.
- [ ] **Step 2:** Delete them with `tdo op delete <uid>`: families as a whole (which removes their
  items) and standalone resources one by one. Record each UID and its result in `cleanup.txt`.
  Then run `tdo sync`.
- [ ] **Step 3:** Expected: the "Twydo test" members equal `baseline-members.txt`. Report any
  deletion the shipped matrix refuses to the user, and do not force it.

### Task 10: Evidence, verdicts and twin tests

**Files:**
- Create the fixtures `set-repeat/yearly-from-completion/` (Y1), `set-start/recurring-checklist/`
  (K1–K3), `complete/ending-projects/` (PU, PC), `complete/checklist-yearly-count/` (CY, CC) and
  `reopen/ended-series/` (PU, PC, CC, RM, RY, RW, RF). Each holds the states from Task 8 and a
  `case.toml` written as in `fixtures/complete/checklist-variants/case.toml`.
- Modify: `compat/matrix.toml`, `crates/twydo-core/tests/edit_complete.rs`,
  `crates/twydo-core/tests/gate.rs` (`pre_round()`-style `pre_unlock()` for boundary tests), and
  the spec's `## Round results` section

- [ ] **Step 1: Twin tests.** For each of Y1, K1, K3, PU, PC, CY, CC (both completions), and each
  reopen: `twin_<alias>_matches_the_phone`. Each one takes the "b" state before the operation,
  applies Twydo's operation with the phone's date, and compares lines and meta with the phone's
  "a" (the `check_twin_step` pattern, identity fields masked). For K2:
  `checklist_start_set_on_the_phone_reads_as_date_only` (start 2026-12-07, items unchanged).
- [ ] **Step 2:** Run them. Expected: pass for the matching shapes. A writer mismatch (bytes
  differ while the phone displays correctly) leaves that shape's row `unverified` and goes into
  `## Round results` as a known failure. The writer may be fixed, but it is enabled only after a
  fresh, approved re-check.
- [ ] **Step 3:** Promote the cases (scan clean, user confirmed). Flip to `pass`, each with its
  case in `evidence`, only the rows whose shapes matched. Narrow a guard with a test row before
  flipping if only part of a row's shapes matched. Run `python3 tools/check_evidence.py` and
  `cargo test --workspace`. Expected: pass. Commit
  `test(evidence): verify yearly after done, checklist starts and ended series`.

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
  The PR body closes #181 and #188, and ticks #176's round-1 boxes (#176 stays open for round 2).
