# Due "Only this one" Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Change the due of one occurrence of a repeating task without changing its series.

**Architecture:** The live task remembers the date its series gave it in `X-TWYDO-SERIES-DUE`. One reader validates that property for the model and the editors, and the repeat engine counts from it. One core function decides whether to ask "Only this one" or "This and future"; the TUI and the daemon both call it.

**Tech Stack:** Rust workspace (ratatui, serde, schemars), Preact and TypeScript, Vitest, Playwright.

**Spec:** `docs/superpowers/specs/2026-12-23-due-only-this-one-design.md` (approved 2026-12-23)

## Global Constraints

- Property, exactly: `X-TWYDO-SERIES-DUE;VALUE=DATE;X-TWYDO-FOR=20261228:20261231`. A timed value has no `VALUE`; a zoned one carries `TZID`.
- An invalid or stale property is ignored. It never makes a task read-only.
- `Change::Due` keeps its meaning ("This and future").
- Protocol generation goes from 6 to 7. `schema/released.openrpc.json` is not edited.
- One save is one write and one undo step.
- Synthetic fixtures only. Tests isolate `XDG_CONFIG_HOME`, `XDG_STATE_HOME` and `TWYDO_SOCKET`. No production server or phone round.
- Never put the cargo target directory in `/tmp`.
- Commits pass commitlint: lowercase subject, no full stop, header and body lines at most 100 characters. No agent attribution.
- Copy: `Only this one`, `This and future`, `only this one; series stays on 31 Dec`.

## Review Focus

Each line has a test in the task named.

1. Another app changes `DUE` and leaves our property behind: read the task as if the property were absent (Task 1).
2. The due moves into the next month and the task has a start or subtasks: they must still move one month (Tasks 2 and 4).
3. A date-only series gets a timed due once: the next due and start are date-only again (Task 4).
4. The task changes elsewhere while the question is open: nothing typed is lost and the stale answer is refused (Tasks 6 and 7).
5. Saving with the same due typed again must not move the series (Task 5).

## Spec clarifications (approved 2026-12-23)

These answers are also in the spec:

1. "After done" repeats count from the completion date only, even when that gives a date before the changed due.
2. "After both dates" compares calendar days. A changed due with a time is read in the series date's time zone; a date-only one is taken as written.
3. If the current due is already off the rule's days (a subtask moved by its parent, or another app's edit), "Only this one" keeps the rule and stores no series date. The next due is the first rule date after the changed due.
4. Moving the due back to the series date keeps the rule and asks nothing.
5. On completion the start returns to the series' form, so a time typed during a one-off timed due is dropped when the series is date-only.
6. Known limit: another app that changes only the time zone of `DUE`, or moves it away and back, is not detected.

## Before Task 1

- [ ] Offer a live diff review (`hunk diff --watch` in the worktree) and wait for the answer.
- [ ] Create a worktree on branch `feat/due-only-this-one` from `origin/main`. Copy in the spec, and this plan as `docs/superpowers/plans/2026-12-23-due-only-this-one.md`. Set the spec's status to approved and add the clarifications above.
- [ ] Run `mise run test` for a baseline, then commit: `docs(spec): plan one-off due changes for repeating tasks`.

### Task 1: Read the series date

**Files:**
- Modify: `crates/twydo-core/src/model/task.rs`, `crates/twydo-core/src/model/own.rs`
- Modify: every `Task { .. }` literal the compiler names (`details.rs`, `import/legacy/reader.rs`, tests)
- Modify: `crates/twydo-daemon/src/server/reports.rs`, beside `start_day`
- Modify: `crates/twydo-daemon/src/lib.rs` (`PROTOCOL = 7`), `web/src/data.ts` (`PAGE_GENERATION`) and the schema, because `Task` is part of the TUI snapshot
- Modify: hard-coded generation 6 in `crates/twydo-daemon/tests/rpc.rs`, `tests/views.rs`, `crates/tdo/tests/gateway.rs`, `web/src/data.test.ts`
- Test: `crates/twydo-core/tests/own_read.rs`, `own_classify.rs`, `own_roundtrip.rs`

**Interfaces:**
- Produces: `PROTOCOL = 7`
- Produces: `Task.series_due: Option<IcalDateTime>`
- Produces: `Task::series_anchor(&self) -> Option<&IcalDateTime>`, the first of `series_due`, `due`, `start`
- Produces: `pub(crate) const SERIES_DUE: &str = "X-TWYDO-SERIES-DUE"` in `model::own`
- Produces: `pub(crate) fn series_due(todo: &Component) -> Option<IcalDateTime>` in `model::own`, the only reader

- [ ] **Step 1: Write failing tests**
  - `series_due_is_read_when_it_matches_the_due`: the spec's three-line example gives `Some(Date(2026-12-31))`.
  - `series_due_is_ignored_when`: a case for each of two properties, an unparsable value, no `X-TWYDO-FOR`, two `X-TWYDO-FOR` values, `FOR=20261229`, no `DUE`, an `UNTIL` that fits the due but not the series value, no `RRULE`, an unsupported `RRULE`, and a value of `20261230` with `BYMONTHDAY=-1`. Each gives `None`; only the unsupported rule blocks the task. Two properties leave it writable.
  - `until_is_checked_against_the_series_due`: timed `DUE`, date-only series, date `UNTIL`: not blocked.
  - Add a file with the property to the byte-for-byte round-trip fixtures.
- [ ] **Step 2:** Run `cargo test -p twydo-core --test own_read --test own_classify --test own_roundtrip`. Expected: the new tests fail to compile.
- [ ] **Step 3: Implement.** `series_due` compares `X-TWYDO-FOR` with the raw trimmed `DUE` value, then requires `repeat_problem` to accept the rule with the series value as anchor, and `recur::selects` to accept its civil date. The repeated-property check in `facts` exempts `SERIES_DUE` only. The `repeat_problem` call in the classifier takes `t.series_anchor()`.
- [ ] **Step 4:** Run the same command. Expected: PASS.
- [ ] **Step 5:** Run `TWYDO_BLESS=1 cargo test -p twydo-daemon --test schema` and `npm --prefix web run gen`. The schema diff holds only the new field and the generation.
- [ ] **Step 6:** Run `cargo test --workspace` and `npm --prefix web run check`. Expected: PASS.
- [ ] **Step 7:** Commit `feat(core)!: read the series date of a moved occurrence`, with a `BREAKING CHANGE:` line saying all devices must be upgraded together.

### Task 2: Count from the series date

**Files:**
- Modify: `crates/twydo-core/src/recur.rs`
- Modify: every `Dates { .. }` literal (`own/effects.rs`, `edit/own/complete.rs`, `edit/own/family.rs`, `import/compare.rs`), passing `None` for now
- Test: `crates/twydo-core/tests/recur.rs`

**Interfaces:**
- Produces: `Dates.after: Option<NaiveDate>`, the civil date of a changed due. When set, `Dates.due` is the **series** value and `start` has its form. The dates that `advance`, `occurrence` and `shift_member` return have `after: None`.

- [ ] **Step 1: Write failing tests**
  - `moved_due_advances_from_the_series`, date-only, as rule / series / due / next:
    - last day / 2026-12-31 / 2026-12-28 / 2027-01-31
    - last day / 2026-12-31 / 2027-01-02 / 2027-01-31
    - last day / 2026-12-31 / 2027-02-05 / 2027-02-28
    - `FREQ=WEEKLY;BYDAY=FR` / 2027-01-01 / 2026-12-31 / 2027-01-08
    - `FREQ=WEEKLY;INTERVAL=2` / 2027-01-01 / 2027-01-04 / 2027-01-15
    - daily / 2026-12-23 / 2026-12-24 / 2026-12-25
    - yearly on 31 Dec / 2026-12-31 / 2027-01-02 / 2027-12-31
  - `start_steps_from_the_series_due`: start 2026-12-01, series 2026-12-31, due 2027-01-02, last day: next start is 2027-01-01.
  - `next_due_has_the_series_time_and_form`: series 09:00 and due 15:00 give 09:00, for floating, UTC and `TZID` values; a date-only series with a timed due gives a date.
  - `after_done_ignores_the_moved_due`: last day after done, completed 2027-01-05, gives 2027-02-28.
  - `until_and_count_use_the_series`: with `UNTIL=20270131`, a due moved to 2027-01-02 gives 2027-01-31 (inclusive) and one moved to 2027-02-05 ends the series; `COUNT=1` ends it. Repeat the `UNTIL` case for floating, UTC and zoned values.
  - `clamped_days_come_back`: the 29th, 30th and last-day rules, each moved once in February 2027, return to 29, 30 and 31 March; the leap-day yearly rule returns to 29 February 2028.
  - `a_passed_over_month_moves_the_start_two`: start 2026-12-01, series 2026-12-31, due 2027-02-05: next start is 2027-02-01.
- [ ] **Step 2:** Run `cargo test -p twydo-core --test recur`. Expected: FAIL.
- [ ] **Step 3: Implement.** In `advance`, `Basis::Due` calls `next_after(rule, anchor, max(anchor, after))`. Nothing else in the engine changes.
- [ ] **Step 4:** Run `cargo test -p twydo-core --test recur --test recur_differential`. Expected: PASS.
- [ ] **Step 5:** Commit `feat(core): count a moved occurrence from its series date`.

### Task 3: Write the change

**Files:**
- Modify: `crates/twydo-core/src/edit/mod.rs`, `crates/twydo-core/src/edit/own.rs`
- Test: `crates/twydo-core/tests/own_edit.rs`

**Interfaces:**
- Consumes: `model::own::{SERIES_DUE, series_due}`
- Produces: `Change::DueOnce(Due)`
- Produces: `pub(super) fn drop_ignored_series_due(todo: &mut Component) -> bool` in `edit::own`
- Produces: `pub fn plain_after_done(rule: &RRule, from_completion: bool) -> bool` in `recur`: after done, and shape `Every`

- [ ] **Step 1: Write failing tests** (task due 2026-12-31, `BYMONTHDAY=-1`, unless stated)
  - `due_once_keeps_the_rule`: `DueOnce(2026-12-28)` writes the spec's three lines exactly; every other line keeps its bytes apart from the stamps.
  - `due_once_twice_keeps_the_first_series_date`: 28 then 29 December gives series 31 December, `X-TWYDO-FOR=20261229`.
  - `due_once_back_to_the_series_removes_the_property`: the compared value is the full value, so 31 December at another time still counts as moved.
  - `due_once_allows_a_day_off_the_pattern`: `2nd tue` moved to a Friday.
  - `due_once_is_refused`: no repeat: `this task does not repeat`; no due: `set a due date first`; with `Due`, `Repeat` or a second `DueOnce` in one operation, in either order: `one due change at a time`; timed start with a date-only due: `this would drop the start's time: change the start first`; start not before the due: today's message. Bytes stay unchanged.
  - `due_once_on_plain_after_done_acts_as_due`: same bytes as `Due`, no property.
  - `due_moves_the_series_and_forgets`: after `DueOnce`, `Due(2026-12-29)` removes the property and writes the 29th's rule.
  - `repeat_change_uses_the_series_date`: after `DueOnce(28)`, `last day every 2m` is accepted and the property stays; `monthly` writes `BYMONTHDAY=-1`.
  - `clearing_forgets`: removing the repeat, or the due of a task that also has a start, removes the property.
  - `due_once_keeps_a_zone`: a zoned series given a date once, then a time once, is written with the series' `TZID`.
  - `due_once_off_the_pattern_stores_nothing`: due on a Monday with `BYDAY=FR`: the due changes, the rule stays, no property is written.
  - `due_keeps_a_zone_after_a_date`: a zoned series given a date once, then `Due` with a time, keeps the series' `TZID`.
  - `interval_change_keeps_a_valid_series_date`.
  - `stale_property_is_removed`: `Due`, `DueOnce`, `Repeat` and `RepeatInterval` each remove every one that is ignored; `Summary` leaves its bytes alone.
- [ ] **Step 2:** Run `cargo test -p twydo-core --test own_edit`. Expected: FAIL.
- [ ] **Step 3: Implement** `set_due_once(todo, due, tz, notes)`. The series value is `series_due(todo)`, else the current `DUE`; pass it as `old` to `to_ical_due`. Leave `RRULE` alone. Write the property after `RRULE`. Check the list of changes in `apply_changes` before applying any. In `set_due`, read the series value first, and pass it as `old` to `to_ical_due` and as the old anchor to `refit_rule`; remove the property last. In `set_repeat`, the anchor is the series value, else the due, else the start. Let `write_date` accept the `TZID` of either `DUE` or a **valid** series value. Add `drop_ignored_series_due(todo) -> bool`, true when it removed something. Bless the schema for the new variant, as in Task 1.
- [ ] **Step 4:** Run the same command. Expected: PASS.
- [ ] **Step 5:** Commit `feat(core): change the due of one occurrence only`.

### Task 4: Complete, reopen and families

**Files:**
- Modify: `crates/twydo-core/src/edit/own/complete.rs`, `edit/own/family.rs`, `edit/own.rs`
- Modify: `crates/twydo-core/src/own/effects.rs`, `crates/twydo-core/src/store/own_plan.rs`
- Test: `crates/twydo-core/tests/own_write.rs`, `own_family.rs`, `own_effects.rs`

**Interfaces:**
- Consumes: `Dates.after`, `Change::DueOnce`, `drop_ignored_series_due`
- Produces: `pub(crate) fn series_dates(due, start, start_day, series_due, tz) -> Result<Dates, EditError>` in `edit::own`, which sets `after`, reading a timed due in the series value's zone, and puts the start in the series value's form through `reconcile_form`; used by the effects and the editors
- Changes: `advance_member` takes `tz: Tz` before `now` (callers: `own_plan.rs` and `own_write.rs` tests)

- [ ] **Step 1: Write failing tests**
  - `completing_a_moved_occurrence`: the copy has due 2026-12-28 and neither the rule nor the property; the live task has due 2027-01-31, its rule bytes unchanged, and no property.
  - `a_date_only_series_returns_to_dates`: start 2026-12-01, due moved to 2027-01-02 17:00; next is start 2027-01-01 and due 2027-01-31, both dates.
  - `subtasks_step_from_the_series`: parent moved to 2027-01-02, plain subtask due 2026-12-20: the subtask becomes due 2027-01-20.
  - `a_moved_subtask_returns_then_steps`: weekly subtask with series 2026-12-25 and due 2026-12-27 under a monthly parent: live due 2027-01-25 and no property; its copy has due 2026-12-27 and no property.
  - `a_moved_last_occurrence_ends_in_place`: `COUNT=1`: completed with the property kept; reopening gives back the changed due and the series date.
  - `a_count_drops_by_one`: `COUNT=10`, series 2026-12-31 moved to 2027-02-05: next is 2027-02-28 with `COUNT=9`.
  - `ignored_properties_go_on_completion`: a one-time task, a series that ends in place, a subtask completed in place with its parent, and a member moved by a zero step each lose a stale property. Members that already ended, and cancelled ones, keep their bytes.
  - `a_utc_series_near_midnight`: series 2026-12-31 23:30 UTC with a one-off date, read in Europe/Warsaw, gives 2027-01-31 23:30 UTC.
  - `reopening_the_copy_is_ordinary`: no rule, no property.
  - `undo_and_redo_restore_the_property`: exact bytes, for `DueOnce` and for completing.
  - `moving_lists_keeps_the_property`: new UID, same property bytes.
  - `effects_and_plan_agree`: add moved occurrences to the existing check-against-plan matrix.
- [ ] **Step 2:** Run `cargo test -p twydo-core --test own_write --test own_family --test own_effects`. Expected: FAIL.
- [ ] **Step 3: Implement.** Add the property to both lists of names a copy drops. `family::anchor` prefers the series value, so `parent_step` counts from it. A live member with a series date is set to that value before `shift_member`, and is written even when the step is zero. Every completion path calls `drop_ignored_series_due`, and a removal forces the write. A `VTIMEZONE` the series uses stays.
- [ ] **Step 4:** Run `cargo test -p twydo-core`. Expected: PASS.
- [ ] **Step 5:** Commit `feat(core): complete moved occurrences and their families`.

### Task 5: Decide when to ask, and the protocol

**Files:**
- Create: `crates/twydo-core/src/own/due_save.rs`, exported from `own`
- Modify: `crates/twydo-core/src/details.rs`, `crates/twydo-core/src/form.rs`
- Modify: `crates/twydo-daemon/src/protocol/tasks.rs`, `server/tasks.rs`
- Modify: `web/src/formFixtures.ts` and the task fixtures in `web/src/components/App.test.tsx`
- Test: `crates/twydo-core/tests/own_form.rs`, `crates/twydo-daemon/tests/tasks.rs`, `writes.rs`, `schema.rs`, `crates/twydo-gateway/tests/bridge.rs`, `ws.rs`

**Interfaces:**
- Produces: `pub enum DueSave { Nothing, Write(Op), Ask { once: Op, series: Op }, OnceOnly { op: Op, why: String } }`
- Produces: `pub fn due_save(snap: &Snapshot, op: Op, now: DateTime<Utc>) -> DueSave`
- Produces: `pub fn series_text(t: &Task, tz: Tz) -> Option<String>` in `details`: `31 Dec`, or `31 Dec 09:00` when the time differs from the due's
- Produces: `TasksFormResult.once: Option<OnceSave>` with `OnceSave { op: Op, notices: Vec<String> }`; when present, `op` and `notices` are for "This and future"
- Produces: `FormBasis.series_due: Option<String>`, the property's raw value and `TZID`, so a remote change to it alone counts as a change
- Produces: `series_due: Option<String>` beside `due` on the task in the `tasks.get` result

- [ ] **Step 1: Write failing tests**
  - `due_save_asks`: last day, 31 to 28 December, with a title change too. Both operations keep the title change and the list move; only the due change differs.
  - `due_save_does_not_ask`: a case for each of no due change, due cleared, `Repeat` changed in the same save, plain after done, no repeat, a start but no due, and a new task. Each gives `Write(op)` unchanged.
  - `a_retyped_due_is_not_a_change`: 28 December typed again on a moved occurrence drops the due change, keeps the others, and gives `Nothing` when there are none. The series date stays.
  - `due_save_back_to_the_series`: gives `Write` with `DueOnce`.
  - `due_save_once_only`: `2nd tue` to a Friday; `why` is the series refusal.
  - `due_save_both_refused`: a due before the start gives `Write(op)`, so today's error shows, not a once-only notice.
  - `repeat_preview_uses_the_series_date`: due unchanged at 28 December, series 31 December, typing `monthly`: the preview names the last day.
  - Daemon: `tasks.form` returns `once` for the asking case and a notice containing `only this one` for the once-only case; `tasks.get` returns `series_due` `31 Dec`; a remote change to the property alone sets `changed_since`; each choice carries its own notices.
  - Gateway: the phone may `save` with `DueOnce`; `edit` stays refused; a generation 6 page is closed with 4006.
- [ ] **Step 2:** Run `cargo test -p twydo-core --test own_form` and `cargo test -p twydo-daemon -p twydo-gateway`. Expected: FAIL.
- [ ] **Step 3: Implement.** `due_save` looks only at `Op::Save` and `Op::Edit`. It swaps `Due(Some(d))` for `DueOnce(d)` and tests both operations with `effects_with_notices` and `admission::admit`. `Nothing` becomes the existing `no changes` error. Series refused and once accepted gives `OnceOnly`; once refused and series accepted still asks, and the refusal shows if chosen. `details::repeat_text` describes the rule from `series_anchor()`.
- [ ] **Step 4:** Run `TWYDO_BLESS=1 cargo test -p twydo-daemon --test schema`, check that the schema diff has only the additions above, then run `npm --prefix web run gen`.
- [ ] **Step 5:** Run `cargo test --workspace` and `npm --prefix web run check`. Expected: PASS.
- [ ] **Step 6:** Commit `feat(protocol): offer a one-off due change in the task form`.

### Task 6: TUI and CLI

**Files:**
- Modify: `crates/tdo/src/form.rs`, `app.rs`, `ui/card.rs`, `ui/status.rs`, `ui/details.rs`, `cli/op.rs`, and the in-app help text
- Test: `crates/tdo/tests/form.rs`, `app_keys.rs`, `write_adapter.rs`, `ui_render.rs`, `cli_op.rs`

**Interfaces:**
- Consumes: `due_save`, `DueSave`, `series_text`, `Change::DueOnce`
- Produces: `EditForm.due_question: Option<(Op, Op)>`, once then series, modelled on `discarding`

- [ ] **Step 1: Write failing tests**
  - `saving_a_moved_due_asks`: `Ctrl-s` writes nothing and shows `Enter only this one · f this and future · Esc back`.
  - `the_question_answers`: `Enter` sends `DueOnce`, `f` sends `Due`, `Esc` returns with the text and focus unchanged, and any other key does nothing.
  - `enter_twice_writes_once`: the second `Enter` sends no request.
  - `a_stale_answer_is_refused`: the task changes while the question is open. The answer is sent against the card's own revision and refused, the card shows the saved version with the typing on top, and the next save asks again.
  - `a_refused_answer_keeps_the_card`: also after a timeout. Neither sends anything again by itself.
  - `once_only_says_so`: no question; the status line contains `only this one`.
  - `quick_keys_move_one_occurrence`: each of `t T ] [ } {` sends `DueOnce` on a repeating task with a due, and `Due` otherwise, including plain after done; the status line reads `only this one; series stays on 31 Dec`.
  - `three_presses_keep_the_series`: `]]]` from 31 December gives 3 January and series 31 December.
  - Rendering: the footer keeps `Enter`, `f` and `Esc` at the card's minimum width of 40; Details shows `(series: 31 Dec)`.
  - CLI: `--due 2026-12-28 --only-this` sends `DueOnce`; without the flag it sends `Due`; `--only-this` without `--due`, or with `--clear-due`, `--repeat` or `--no-repeat`, is a usage error.
- [ ] **Step 2:** Run `cargo test -p tdo --test form --test app_keys --test write_adapter --test ui_render --test cli_op`. Expected: FAIL.
- [ ] **Step 3: Implement.** Call `due_save` in the `FormAction::Save` arm of `form_key` with `write_snapshot()`, never the newest snapshot. Take the question out of the form before sending. Show the quick-key message only after the write succeeds and only when a series date was stored; name that date.
- [ ] **Step 4:** Run `cargo test -p tdo`. Expected: PASS.
- [ ] **Step 5:** Commit `feat(tui): ask whether a moved due is for this one only`.

### Task 7: Phone app

**Files:**
- Create: `web/src/components/DueSheet.tsx`, using the `backdrop` and `confirm` classes of `ConfirmSheet`
- Modify: `web/src/components/TaskForm.tsx`, `TaskScreen.tsx`
- Test: `web/src/components/TaskForm.test.tsx`, `web/src/components/App.test.tsx`, `web/e2e/app.spec.ts`

**Interfaces:**
- Consumes: `once` from `tasks.form`, `series_due` from `tasks.get`
- Produces: `DueSheet({ onOnce, onSeries, onCancel })`

- [ ] **Step 1: Write failing tests**
  - Save with `once` opens a sheet with **Only this one**, **This and future** and **Cancel**, and sends nothing.
  - The first button submits `once`, the second submits `op`, and Cancel returns with the typing kept.
  - Without `once`, Save submits at once.
  - The sheet sends the operation, basis and values it opened with, even if a newer answer has arrived; a stale refusal shows in the form, keeps the typing and checks again.
  - Two taps before the next render send one write.
  - The notices shown are those of the choice made.
  - The task screen shows `(series: 31 Dec)`.
  - End to end: move a last-day task once, complete it, and see the next month's last day.
- [ ] **Step 2:** Run `npm --prefix web run check`. Expected: FAIL.
- [ ] **Step 3: Implement.** Opening the sheet captures `{op, once, notices, basis, values}`; `save` takes its operation, basis, values and notices from there. Guard sending with a ref, not only the `busy` state.
- [ ] **Step 4:** Run `mise run web-check` and `mise run web-e2e`. Expected: PASS.
- [ ] **Step 5:** Commit `feat(web): ask whether a moved due is for this one only`.

### Task 8: Sync check, documentation and final run

**Files:**
- Modify: `docs/tasks.md`, `data-model.md`, `tui.md`, `protocol.md`, `gateway.md`
- Modify: `docs/superpowers/specs/2026-12-09-own-data-model-design.md` §7, a pointer only
- Test: `crates/twydo-daemon/tests/sync.rs` (uses `twydo-testdav`), `crates/twydo-core/tests/own_remind.rs`, `own_views.rs`

- [ ] **Step 1:** Add `series_due_survives_sync`: push moved occurrences, one date-only and one with a `TZID`, to the loopback CalDAV server and pull them into a second vdir. The property and its parameter survive and `Task.series_due` is set. Then change `DUE` on the server and pull: `series_due` is `None`.
- [ ] **Step 2:** Add `views_and_reminders_use_the_changed_due`: Today, Next 7 Days, the dashboard and an alert one day before the due all follow the changed due; `VALARM` and `DTSTART` bytes are unchanged.
- [ ] **Step 3:** Run `cargo test -p twydo-daemon --test sync` with vdirsyncer on PATH, and `cargo test -p twydo-core --test own_remind --test own_views`. Expected: PASS, not skipped.
- [ ] **Step 4:** Document the two choices, completing, the quick keys, `--only-this`, the property and when it is ignored, generation 7, and the need to upgrade all devices first.
- [ ] **Step 5:** Run `python3 tools/check_links.py`, `mise run test`, `mise run lint`, `mise run web-check`, `mise run web-e2e`, and commitlint from `origin/main` to `HEAD`. Expected: all pass.
- [ ] **Step 6:** Commit `docs: describe one-off due changes`. Then offer the diff for review with `git diff origin/main HEAD | hunk patch`; do not push or open a PR unasked.
