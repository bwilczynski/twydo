# Unlock round design (issues #181, #188, #176 round 1)

Status: implemented; round passed 2026-12-02.

## Intent

In daily use Twydo refused the user twice, and both times they had to finish in 2Do on the phone:

- #181: a task that repeats yearly after done ("from-completion edits are verified only for
  standalone monthly/weekly rules …").
- #188: setting a start date on a monthly checklist that has a due date ("checklist creation
  and text editing are verified only for open plain monthly date-only checklists …").

They want both to work in Twydo. In the same phone session they also want everything in #176
round 1: ending recurring projects, yearly and count-ended recurring checklists, and reopening
repeating resources. They chose this full round (option 3) over a smaller one that left
reopening out. #176 round 2 (family structure) is a separate, later round.

As in the repeat round, the session must be cheap for the user. Twydo seeds every task, and the
phone only looks, picks dates, completes and reopens. Nothing gets typed. Existing captures are
reused wherever they already prove something.

## Goals

- Set, change and remove a yearly "after done" rule on a standalone task, and complete it (#181).
- Set, change and remove a date-only start date on a recurring checklist, keep it through text
  edits and item additions, and complete the checklist with it (#188).
- Complete a flat recurring project at the last occurrence of a date-only UNTIL rule and of a
  COUNT rule (#176).
- Create (directly or by converting a task) and complete plain yearly and count-ended recurring
  checklists, both on an ordinary occurrence and on the last one (#176).
- Reopen the last occurrence of an ended series, completed in place, for: recurring checklists,
  recurring projects, monthly/yearly tasks, weekly tasks and after-done tasks (#176).

## What "reopen" means here

Today a live repeating resource is never completed in place. Completion advances it and leaves
a completed history copy, which already reopens (`reopen.history-task`,
`reopen.history-family`). The only completed resource that still carries its `RRULE` is the
last occurrence of an ended series. That is what this round reopens, and it is what the four
open rows `reopen.recurring-checklist`, `reopen.repeating-calendar` (Twydo to phone),
`reopen.repeating-other` and `reopen.from-completion` cover. Twydo can reopen only daily/monthly
UNTIL tasks today (`reopen_ended_until`; `reopen.ended-daily`, `reopen.ended-monthly`). The
round observes reopening on the resources that the completion part of the round ends, so
reopening needs no extra seeds beyond the standalone ones below.

## Non-goals

- #176 round 2: moving items into or out of families, independently recurring children,
  project/checklist type changes.
- Timed starts, alerts and start-day delays on checklists. Starts on projects.
- Daily after-done rules. Yearly rules with weekday or month selectors. 29 February
  after-done dates.
- Reopening a series that has not ended (it is never completed in place), and reopening single
  items of a completed family.
- The three known misread repeat encodings and the two conversions 2Do does not support (see
  #176). They stay refused.
- Any change to the encodings Twydo writes, except where the round shows the phone writes
  something else. In that case the finding is recorded and that shape stays refused (see
  Outcomes).

## Anti-goals

- Admitting a shape only because a neighbouring one passed, where the phone could plausibly
  behave differently (family reset, history copies, completion-anchored dates, count
  bookkeeping).
- Asking the user to type on the phone, or to create tasks there.
- A partial write: a save with a refused part still writes nothing.
- Touching anything outside the synthetic "Twydo test" list.

## Constraints

- AGENTS.md device boundary: the user approves the round's checklist explicitly before it
  runs. As in the alerts, start-time and repeat rounds, it runs on the production account's
  synthetic "Twydo test" list. No other lists, no account changes, no global write-mode
  changes.
- Evidence: complete named states under `fixtures/<operation>/<case>/`, captured with
  `tools/capture_fixture.py`. The user scans them and confirms they are synthetic before
  promotion. `python3 tools/check_evidence.py` and `python3 tools/check_links.py` pass.
- Spec §11 contracts (compatibility gate, preservation) cannot be overridden. A matrix verdict
  becomes `pass` only with an observation behind it.

## Approaches

1. **Just #181 and #188.** About 8 taps. #176 stays open.
2. **#181, #188 and the completion half of #176 round 1.** About 15 taps. Reopening is left out,
   because undo already covers a mistaken tick.
3. **#181, #188 and all of #176 round 1 (chosen by the user).** About 25 taps, no typing. It
   closes round 1 completely. Reopening chains onto the round's own final-occurrence
   completions, so it costs taps but few seeds.

## Part 0: reproduce both refusals (no phone)

Before any seeding, reproduce #181 and #188 against an isolated test daemon with the shipped
matrix. Record the exact operation each one produces (for #181: a create with the rule, or a
create followed by a repeat edit; for #188: `Change::Start` on a top-level plain monthly
checklist) and the refusal text. Each becomes a failing gate test that the round's result turns
green. If either refusal turns out to need no phone evidence, it ships ahead of the round, as
the repeat round's Part 1 did.

## Part 1: the phone round

### Questions the round answers (and nothing else)

- QA1 (#181, Twydo to phone): does the phone show and keep a yearly after-done rule that Twydo
  set by an edit?
- QA2 (#181): what does the phone write when it completes a yearly after-done task (next due one
  year from the completion day, the history copy), and does Twydo's completion match it?
- QB1 (#188, Twydo to phone): does the phone show and keep a date-only start that Twydo wrote on
  a plain monthly checklist? Are the items untouched?
- QB2 (#188, phone to Twydo): what does the phone write when it sets a start date on a plain
  monthly checklist (`DTSTART`, `StartDate`, anything on the items), and does Twydo read it
  correctly?
- QB3 (#188): when a monthly checklist with a start is completed, how does the phone move the
  start (by the due's days, as for T1 in the repeat round), what does the history copy keep, and
  what happens to the items' dates? Does Twydo match? The same question for an after-done
  checklist with a start (K3).
- QC1 (#176): does a flat project at the last occurrence of an UNTIL rule, and of a COUNT rule,
  complete in place? Is a history copy created? Are item links and statuses preserved? Does
  Twydo match? Compare with the observed ending checklist C3 (`complete/checklist-variants`).
- QC2 (#176): what does the phone write when it completes a plain yearly checklist (next
  occurrence, item reset, history copy), and does Twydo match?
- QC3 (#176): the same for a count-ended checklist: once on an ordinary occurrence (`COUNT`
  bookkeeping), and once on the last occurrence (in place).
- QD1 (#176): what does the phone write when it reopens the last occurrence of an ended series:
  the ended project (UNTIL and COUNT) and checklist (COUNT, with its items), and ended
  standalone monthly, yearly, weekly and after-done tasks (COUNT)? Is the `COUNT` restored? Is
  any history created or removed? What happens to the items? Does Twydo's reopen match?
- QE: does the phone show every Twydo-written twin ("b") the same as its own phone-handled
  twin ("a")?

### Seeds (Twydo writes all of them before the round)

Each family has two open items, one already ticked by Twydo, so that the reset is visible. Twins
are byte-for-byte equal apart from identity. Every due is date-only, on day 1–28, and in the
future, except where a row says otherwise.

| Alias | Shape | How Twydo makes it | Answers |
|---|---|---|---|
| Y1a, Y1b | Task, yearly after done | Created as plain yearly, then the repeat is edited | QA1, QA2 |
| K1a, K1b | Checklist, plain monthly, start 3 days before due | Created without a start, then a start edit | QB1, QB3 |
| K2 | Checklist, plain monthly, no start | Created | QB2 |
| K3a, K3b | Checklist, every 3 months after done, start 3 days before due | Created, then a start edit | QB3 |
| PUa, PUb | Project, monthly, UNTIL its own due | Created | QC1, QD1 |
| PCa, PCb | Project, monthly, `COUNT=1` | Created | QC1, QD1 |
| CYa, CYb | Checklist, plain yearly | Created as a yearly task, then converted | QC2 |
| CCa, CCb | Checklist, monthly, `COUNT=2` | Created | QC3, QD1 |
| RMa, RMb | Task, monthly, `COUNT=1`, completed by Twydo | Created and completed | QD1 |
| RYa, RYb | Task, yearly, `COUNT=1`, completed by Twydo | Created and completed | QD1 |
| RWa, RWb | Task, weekly, `COUNT=1`, completed by Twydo | Created and completed | QD1 |
| RFa, RFb | Task, monthly after done, `COUNT=1`, completed by Twydo | Created and completed | QD1 |

`COUNT` counts down on each completion, and `COUNT=1` is the last occurrence (`CT`, session B;
`complete/recurrence-profiles`). The R seeds are completed by Twydo before the round because
completing a standalone count-ended task already passes (`complete.count`). Only their reopening
is new.

Twydo writes these with a private candidate matrix in test mode (never the shipped matrix), on
a branch daemon pointed at the "Twydo test" list.

### Phone actions (no typing)

1. Sync. Open Y1a/Y1b, K1a/K1b and K3a/K3b, and look at their repeat and start (QA1, QB1).
2. K2: set a start date 3 days before its due with the date picker (QB2).
3. Complete Y1a, K1a, K3a, PUa, PCa, CYa, and CCa twice (QA2, QB3, QC1–QC3).
4. Twydo captures the state.
5. Reopen PUa, PCa, CCa, RMa, RYa, RWa and RFa (QD1).
6. Twydo captures the state, then does the same to the "b" twins the same day (complete Y1b,
   K1b, K3b, PUb, PCb, CYb, CCb twice; reopen PUb, PCb, CCb, RMb, RYb, RWb, RFb) and uploads.
7. Open every "b" twin and say in chat whether it matches its "a" twin (QE).

The detailed checklist (aliases, dates, expected resource counts after each step, capture
commands, rollback) belongs to the implementation plan. The user approves it before the round
runs.

### Round mechanics (my calls)

- **Twydo is ready before the round.** All Twydo-side code the round exercises lands on the
  branch first: the widened gate behind its contracts, start movement on family completion
  (generalizing T1), and the general ended-series reopen. Reopen is written on the best
  available guess: lifecycle and stamps only, `COUNT` left as it is, items untouched, exactly
  as `reopen_ended_until` does today. That code runs only under the private candidate matrix.
  The shipped `compat/matrix.toml` rows stay `unverified` until the round passes, so nothing
  becomes reachable early. No code is written during the session.
- **Comparison.** The evidence is a byte-level twin comparison in tests, in the style of the
  `edit_complete.rs` twin tests: the phone's "a" result against Twydo's "b" result from the same
  input, with identity and stamps normalized. The user's chat verdict (step 7) covers display
  only (QE).
- **Stop versus refuse.** Work stops and comes back to the user only when the phone shows a
  Twydo-written resource wrongly or loses data from it: a wrong date, rule, start or type, a
  missing or extra item, or a lost field. A "b" twin that the phone displays correctly but that
  differs from its "a" twin in bytes is a writer mismatch. Only that shape group stays refused,
  and the finding is recorded. The writer may be corrected, but that shape is enabled only after
  a fresh, approved re-check.
- **#181 scope.** Both a direct create with "yearly after done" and an edit to it are in scope.
  Part 0 shows which one the user hit. The create path already composes the yearly and
  after-done encodings, so if Part 0 shows creation is refused, that refusal is fixed with the
  same evidence as Y1.
- **After-done with an end.** RF is a standalone task, and reopening it says nothing about
  families. No after-done family with an end (project or checklist) is admitted by this round,
  and neither is an after-done checklist with a `COUNT`.

### Reused evidence (why the round is this size)

- Rule advancement for yearly, count, until and after done on plain tasks:
  `complete/recurrence-profiles`, `complete/yearly-calendar`, `complete/checklist-and-until`.
- Moving a start by the due's days on an after-done task: `complete/from-completion-start` (T1).
- Item reset, family history copies and identity: `complete/family-lifecycle`,
  `complete/checklist-reset`, `complete/project-from-completion`, `complete/checklist-variants`
  (including C3, an ending checklist completed in place).
- Reopening a daily/monthly UNTIL task in place: `reopen.ended-daily`, `reopen.ended-monthly`.
- Start encodings on tasks: `set-start/phone-encodings`, `set-start/twydo-roundtrip`.
- Task-to-checklist conversion preserves recurrence bytewise (CY extends it to yearly).

The round only observes these pieces combined in the shapes above.

## Outcomes (my calls)

Each shape is enabled by its own commit, and only if its own twins match.

- **Y1 (#181).** The after-done edit check admits yearly next to monthly and weekly. The
  admitted transitions are the observed and neighbouring ones: none → yearly after done, yearly
  → yearly after done, yearly after done → none, and interval changes within yearly after done
  (the interval is one encoded field, as in the repeat round's Part 1). Other transitions into
  or out of yearly after done (for example monthly after done → yearly after done) stay refused.
  The existing shape guards stay: standalone, open, date-only, no end or alert. Yearly after
  done with a start stays refused, because it was not observed.
- **K1/K2/K3 (#188).** A date-only start is admitted on a top-level recurring checklist whose
  rule the checklist guards already admit. Due-anchored rules (monthly, weekly, any interval)
  follow from K1 and K2. After-done rules follow from K3. The start must lie before the due.
  Text edits, item additions and completion keep working with the start present. Timed starts,
  alerts and delays on checklists stay refused. If K3 mismatches, only after-done checklists
  with a start stay refused.
- **PU/PC (#176).** Ending projects (UNTIL on a date, and COUNT) complete when the round shows
  completion in place, matching C3. `PROJECT_END` stops refusing those two shapes. After-done
  projects that also end stay refused, because they were not observed.
- **CY/CC (#176).** The checklist variant rule widens to plain yearly (due-anchored, interval 1,
  no selectors) and to monthly/weekly COUNT ends, for creation, conversion, repeat change and
  completion. Count ends are admitted only due-anchored. Yearly × interval, yearly × after done
  and yearly × end stay refused.
- **Reopen (#176).** For each shape whose twins match, the matching row becomes `pass` and
  Twydo's reopen writes what the phone wrote. The current `reopen_ended_until` grows into a
  general reopen of an ended last occurrence (UNTIL and COUNT, tasks and flat families) with
  per-shape guards. If the phone restores `COUNT` or does anything beyond the lifecycle and
  stamps, the writer does the same. Ended shapes not seeded (for example a daily COUNT task)
  stay refused.
- **Any mismatch.** That shape stays refused, the finding is recorded as a known failure in
  `docs/reference/evidence.md`, and the rest still ships. If the phone misreads a Twydo write
  (QA1, QB1, QE), work stops and comes back to the user before anything else is built.
- **Fixtures (names are the builder's call within this layout):** `set-repeat/yearly-from-completion/`,
  `set-start/recurring-checklist/`, `complete/ending-projects/`, `complete/checklist-yearly-count/`
  and `reopen/ended-series/`.

## Design touch points

- `crates/twydo-core/src/gate.rs`: `captured_from_completion_edit` and `fc_transition_ok` (Y1);
  `captured_checklist_write`, `date_only_schedule`/`captured_schedule`, `checklist_repeat_shape`
  and `checklist_variant` (K, CY, CC); the `PROJECT_END` and recurring-family completion guards
  (PU, PC); rule 5b and the reopen rows (reopen).
- `crates/twydo-core/src/edit/complete.rs`: start movement on family completion (if K1/K3 show
  something `complete_recurring` does not do); `reopen_ended_until` generalized.
- `compat/matrix.toml`: the four reopen rows, plus new rows where a shape needs its own named
  verdict (for example a yearly after-done set-repeat row, `set-start.recurring-checklist`, or
  ending-project completion). The builder names them, following the existing ids.
- Docs: `docs/compatibility.md` (tables and the remaining-limits paragraphs),
  `docs/reference/evidence.md`, `docs/tasks.md` if the edit vocabulary changes. The issues the
  PR closes: #181, #188, and #176's round-1 boxes (#176 itself stays open for round 2).
- No protocol or encoding change is expected, so no breaking release.

## Order and stop points (my calls)

- Part 0 comes first. Anything that turns out to need no phone ships on its own.
- The plan then prepares the round: a seed script, a private candidate matrix, staging outside
  git (`~/twydo-unlock-round/`, as in earlier rounds) and the step-by-step checklist. It stops
  there for the user's approval.
- I run the round with the user. A branch daemon runs on the "Twydo test" list with the
  production `twydo.service` stopped, and the service is restored afterwards. Seeds stay in
  "Twydo test", like earlier rounds' synthetic tasks, and the user deletes them whenever they
  like.
- After the round, each shape group (Y1, K, PU/PC, CY/CC, each reopen row) is enabled by its own
  commit, conditional on its own outcome.

## Left to the builder

- Exact due dates (day 1–28, in the future, so the twins advance identically, and on the same
  day for the after-done twins).
- Test layout, following the existing gate and `edit_complete.rs` twin tests.
- Matrix row names and how the new guards are factored inside `gate.rs`.

## Round results

The round ran on 2026-12-02 (2Do 3.8 on the iPhone, production account, synthetic "Twydo test"
list, renamed `list1` in the fixtures). Every question passed: the phone showed every
Twydo-written twin like its own ("b" like "a", user-confirmed for all eleven pairs), and every
twin is equal to the phone's result field by field in `crates/twydo-core/tests/unlock_round.rs`
(the whole family, links as roles that must stay inside it, every property including `SEQUENCE`
and the metadata, the exact `RRULE`; every other resource kept byte for byte). Masked or left
out: identity, stamps, and 2Do's attachment-sync markers `X-2DOAPP-SYNC-IMAGE:1`,
`X-2DOAPP-SYNC-AUDIO:1` and `X-2DOAPP-AUDIO-DURATION:0.000000`, which 2Do adds with these fixed
values to every resource it uploads and Twydo never writes on its own. Each shape group was
enabled by its own commit.

- QA1/QA2 (`set-repeat/yearly-from-completion`, row `set-repeat.yearly-from-completion`): the
  phone showed and kept yearly after done, and completing Y1a moved the due 2026-12-10 to
  2027-12-02 with one completed history copy; Y1b equals it.
- QB1-QB3 (`set-start/recurring-checklist`, row `set-start.recurring-checklist`): the phone
  showed the date-only starts Twydo wrote on K1 (monthly) and K3 (every 3 months after done) and
  rewrote nothing. Its own start on K2 (2026-12-07) is a `StartDate` on the checklist alone.
  Completion moved the start by the due's days (K1 due 2027-01-10, start 2027-01-07; K3 due
  2027-03-02, start 2027-02-27), reset the items and wrote a family copy; both twins equal.
- QC1 (`complete/ending-projects`, row `complete.recurring-project-ended`): PU (`UNTIL`) and PC
  (`COUNT=1`) completed in place with no history copy and kept their items' links and statuses.
- QC2/QC3 (`complete/checklist-yearly-count`, rows `create.recurring-checklist-yearly-count` and
  `complete.recurring-checklist-yearly-count`): CY advanced to 2027-12-10 with a family copy.
  CC went `COUNT=2` to `COUNT=1` (due 2027-01-10, family copy), then completed in place on its
  last occurrence with `COUNT=1` kept.
- QD1 (`reopen/ended-series`, rows `reopen.ended-project`, `reopen.ended-checklist`,
  `reopen.repeating-calendar`, `reopen.repeating-other`, `reopen.from-completion`): the phone's
  reopen of the last occurrence puts the lifecycle back and leaves the rule, `COUNT` (stays 1) and
  `UNTIL` as they were, with no history created or removed. The phone first reopened CCa's history
  copy by mistake, then the live CCa and re-completed the copy; only that corrected sequence
  (`phone-reopened-cc`) is the checklist evidence. Twydo's reopen equals it for every shape.

Not covered by the round, and left as they were:

- `reopen.recurring-checklist` stays `unverified`: it now gates only reopening one item of an open
  recurring checklist, which the round did not observe. The seeded families end with every item
  completed, so the mixed-item reopen is a local preservation check, not phone evidence.
- The repeating-reopen rows also gated reopening a cancelled repeating task, which the round did
  not observe. That reopen stays refused on the shipped matrix by its own guard
  (`REOPEN_REPEATING_NOT_ENDED`), in test mode too except for the calendar row, as before.
- No writer mismatch was found; no known failure is recorded.
