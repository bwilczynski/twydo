# Twydo's own data model: Plan 3b (views, reminders, TUI and phone on the new format)

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** On a new-format vdir, every view, count, badge and reminder follows the design (§6
Today predicate, no Scheduled, Future by due only, §8 reminders), and the TUI, CLI and phone work
with one kind of task and its subtasks, asking before a family completion. 2Do-format data
behaves as today.

**Architecture:** Plan 3a made every write work on the new format. 3b changes the read side.
`views.rs` branches on `Snapshot::storage_format()` for membership, groups, expansion and the
sidebar. Facts that need a family's **source bytes** (open subtasks to confirm, whether a task
takes subtasks) are computed once in the daemon from a parent index and travel on the wire,
because clients rebuild snapshots without sources (`protocol::wire::from_wire`). `remind.rs`
gains nominal-day alarms and the other versions of unresolved conflicts. The phone gets explicit
display facts and a generation check at the gateway. It ends with the write-path items 3a
deferred.

**Tech Stack:** Rust (`twydo-core`, `twydo-daemon`, `twydo-gateway`, `tdo`), TypeScript/Preact
(`web/`, vitest).

**Spec:** `docs/superpowers/specs/2026-12-09-own-data-model-design.md` (§3.5 and §5 family
completion and display, §4 date rules in forms, §6, §8, §10 display, §12 regressions: old phone
page, conflicts with reminders from both versions, divergent two-desktop completion). Earlier
plans: [roadmap and Plan 1](2026-12-10-own-data-model.md), [Plan 2](2026-12-10-own-data-model-plan2.md),
[Plan 3a](2026-12-10-own-data-model-plan3a.md). Reviewed by Codex before work started; this
version folds in that review.

## Global Constraints

The roadmap's, Plan 2's and Plan 3a's global constraints apply unchanged. In particular:
- No personal data in the repository: synthetic titles and dates only (`AGENTS.md`).
- Commit messages pass commitlint: `type(scope): subject`, lowercase subject, no full stop,
  header ≤ 100 characters, body lines ≤ 100 characters. No agent attribution lines.
- Cargo target directory is never under `/tmp`. Tests that start a daemon isolate
  `XDG_CONFIG_HOME` and `TWYDO_SOCKET`.
- With `format = "legacy"` (the default) every existing suite (core, daemon, gateway, `tdo`,
  web) passes unchanged: same rows, groups, counts, sidebar, reminders, wire JSON **results**
  (new result fields omitted when legacy), phone rendering and TUI text.
  `schema/tdo.openrpc.json` gains optional fields only (re-bless with
  `TWYDO_BLESS=1 cargo test -p twydo-daemon --test schema`); web types are regenerated with
  `npm --prefix web run gen`; the web check is `npm --prefix web run check`.
- Format decisions use `Snapshot::storage_format()`, never `LoadReport.format`.
- Source-dependent family facts are computed only where sources exist (the daemon); a client
  never derives them from display children.
- Docs for the new format are written in Plan 5 (§12); this plan adds none.
- Known pre-existing failure, out of scope: `tdo --test cli sync::sync_prints_unshown_refusals_once`.

## Calls made in this plan (for the user's review)

1. **Subtask count** `[d/n]`: from the display structure; *n* counts the parent's subtasks that
   are neither completed copies (`X-TWYDO-COPY-OF`) nor cancelled, *d* those of them completed.
   Shown when *n* > 0 in the TUI row (replacing `[n]` and ▤/≡), TUI details, phone row and phone
   task screen (`2 of 5 done`).
2. **Family facts** (daemon-computed, new format only): `open_subtasks` = direct subtasks by
   the file's parent links that `Complete` would complete (`own::effects` `OpenSub` members), and
   `addable` = top-level by its links ∧ not blocked ∧ not a completed copy. A **completed** parent
   still takes subtasks (nothing in the spec forbids it); a completed copy does not, and
   `own::effects` refuses it ("a completed copy takes no subtasks"), also through `CreateAt`
   anchored on its child and `Reparent`.
3. **Asking before a family completion** (§3.5) everywhere: TUI `x`, `tdo op complete` without
   `--all`, and on the phone both the row checkbox and the task screen. The count comes from
   `open_subtasks` of the revision the user saw; the write carries that revision as its basis, so
   a sibling arriving in between makes the write stale and it is refused as today.
4. **Not-yet-started hint**, new format only: TUI rows with a due and a start still ahead get a
   dim `starts <relative date>` after the due (start-only rows already show the start). The
   phone gets an explicit `starts` row field and shows `due · starts …`.
5. **Default expansion** in Today and Next 3 Days: a parent starts expanded when it has an open,
   undated (no due, no start), non-copy subtask (§5 "the current checklist behaviour").
6. **Dashboard**: its Overdue is Today's `Overdue` roots; its Today section is Today's
   `InProgress`, `LaterToday` and `Today` roots, claimed before Tomorrow and Day after (from Next
   3 Days) and Upcoming (from All). So every Today-eligible root shows once in a Today-related
   section. `open_count` keeps counting the open rows of the overdue and day sections.
7. **Protocol generation**: `PROTOCOL` stays 5 (legacy); `PROTOCOL_NEW = 6` is what a
   new-format daemon speaks. Every hello this build sends carries `protocol: 5, accepts: [6]`; a
   daemon accepts when its generation equals `protocol` or is in `accepts`, and reports its own
   generation in `hello`, `daemon.info` and `settings.get`. An older socket client is refused by
   a new-format daemon with the existing `protocol` error. **Phone pages**: the page opens its
   WebSocket with `?generation=6`; the gateway closes a connection whose page generation is
   missing or lower than the daemon's with close code 4006, reason `reload: Twydo was updated`,
   before forwarding anything. A current page shows "Twydo was updated. Reload." and stops
   reconnecting on 4006. A cached old page cannot reach a new-format daemon. Plan 5 collapses all
   of this to one generation.
8. **Scheduled on the new format**: not in the sidebar, the number keys or `views.list`;
   `views.get {"view":"scheduled"}` is refused as `invalid` ("unknown view"). The phone treats
   that refusal for its open view like a gone list: drops the cache entry, opens Today and saves
   it (§6).
9. **Reminders from both conflict versions** (main design conflict contract, §12), new format
   only: for each unresolved conflict **tagged with the bound format**, every stored version
   (local and remote) whose bytes differ from the vdir's current file for that UID is read with
   the new reader and planned beside the snapshot. Same eligibility as snapshot tasks (list prefs,
   status, pending-completion suppression by UID), so a version that is completed, cancelled or in
   a hidden list does not fire. Timed triggers share the key `t:<uid>@<instant>`, so an identical
   trigger fires once; the morning digest lists a UID once if any version qualifies, under its
   earliest qualifying due. A record or store that cannot be read is skipped and logged; snapshot
   deliveries and wake scheduling go on. Legacy keeps today's behaviour, a known gap.
10. **Nominal alarm days** (§14, RFC 5545 §3.3.6), new format only: a relative trigger's `days`
    moves the anchor by calendar days in the anchor's own frame (a `Zoned` value in its `TZID`,
    a `Floating` or `Date` value in the configured zone, a `Utc` value by 24 h per day), then the
    elapsed remainder is added; gaps and folds resolve as `local_instant` does.
11. **Alert anchor** (§8), new format: `RELATED=END` counts from the due, any other relative
    trigger from the start. When the named anchor is absent (invalid per RFC 5545 §3.8.6.3), the
    other date is used and the task gets the warning `alert counted from the due: no start`
    (or `… from the start: no due`), so data from elsewhere never loses a reminder (anti-goal).
    The alert description (`describe_alarm`) names the anchor actually used.
12. **Retiring or deleting a list that holds a read-only resource is refused** before anything is
    written, naming the first such task ("\"<summary>\" is read-only: <reason>; fix or delete it
    first"), except a subtask whose only defect is `CANCELLED` and whose parent is writable (it
    travels with its parent, §10). This replaces 3a's "restore with a read-only top-level task"
    question: §10 forbids Twydo deleting a read-only resource, and archives then never hold one,
    so restore needs no raw-byte path. The existing restore refusal stays for archives made
    before this plan.
13. **Undo after another device added a sibling** (3a deferred): an inverse guards a family
    head's member set only when the original op changed that membership (create, delete, move,
    reparent, a completion that created copies). Per-file `before`/`after` guards, recovery and
    roll-forward dependency checks are unchanged.
14. **Cancelled tasks** stay as today (§7 "shown as today"): not rows of their own, counted
    nowhere, no reminders. Unchanged by this plan.

## Review Focus

1. **A task due today whose start is later today, and a started task due next week**: both in
   Today (Later Today, In Progress), counted once in the sidebar, badge and a Today-related
   dashboard section. Tests in Task 2 and Task 4.
2. **Completing a parent with open subtasks on the phone, from the row and the task screen**:
   asks first; cancel writes nothing; a sibling added between the prompt and the tap makes the
   write stale. Test in Task 6 (and daemon side in Task 4).
3. **A start-only repeating task created or edited through the form**: no due is invented, the
   start stays the anchor, and a start at or after the due is refused by `tasks.form` before
   `op.submit`. Test in Task 4.
4. **A phone page cached before the switch**: cannot submit through the upgraded gateway; a
   current page with Scheduled saved lands on Today. Tests in Task 4 (gateway) and Task 6.
5. **An orphan subtask (missing parent)**: shown top-level with its read-only reason on the TUI
   card and phone screen, no add/indent/complete controls, reminders still fire. Tests in
   Tasks 3, 4, 5 and 6.

## File structure

- Core: `views.rs` (membership, groups, expansion, sidebar, `uid` map, `ParentIndex`, family
  facts), `own/effects.rs` (index, copy-parent refusal), `details.rs` (`subtask_count`,
  `shown_kind` on the new format), `form.rs` (format-aware fields and repeat anchor),
  `format.rs` (`describe_alarm` anchor), `model/task.rs` (`alert_anchor` on the new format),
  `remind.rs`, `conflicts.rs`, `store/history.rs`, `retired.rs`, `edit/own.rs`,
  `edit/own/family.rs`, `store/journal.rs` (`held_message`).
- Daemon: `lib.rs`, `protocol/{methods,views,tasks,admin,wire}.rs`,
  `server/{dispatch,settings,views,tasks,admin}.rs`, `server/notifier/mod.rs`, `client.rs`.
- Gateway: `lib.rs` (connector hello), `ws.rs` (page generation).
- `tdo`: `client/mod.rs`, `app.rs`, `app/{newrow,structure}.rs`, `ui/{tasks,details,mod,conflicts}.rs`,
  `write.rs`, `cli/{op,conflicts}.rs`.
- Web: `src/gen/*`, `src/data.ts`, `src/App.tsx`, `components/{TaskRow,TaskScreen,TaskForm}.tsx`.
- Tests: core `tests/own_views.rs`, `tests/own_remind.rs`, fixtures `tests/data/own/views/`,
  `tests/data/own/orphan/`; daemon `tests/own_views.rs`; gateway `tests/`; `tdo`
  `tests/own_tui.rs`; web `src/*.test.ts(x)`.

Shared clock for the new view tests: `now = 2027-01-15 10:00 Europe/Warsaw` (a Friday).

---

### Task 1: one parent index per snapshot

**Files:** `views.rs`, `own/effects.rs`; test `tests/own_effects.rs`.

**Interfaces:**
- `Snapshot` gains a `uid → first index` map built in `new` (and kept by `with_revs`,
  `with_pending`); `find` uses it.
- `Snapshot::links(&self) -> &ParentIndex`, built on first use (`OnceLock`), reset by
  `set_source`. Per resource (by task index) it keeps: `Source::{Absent, Unparseable,
  Links(Vec<String>)}` read from the file's original bytes with the reader's parent predicate
  (`RELATED-TO` with `RELTYPE=PARENT` or no `RELTYPE`, folded lines included), plus `by_parent:
  HashMap<String, Vec<usize>>` in task order, each candidate listed once even with two matching
  links.
- `Cx::{links, members, head, parent_of}` read the index. `members(i)` returns exactly what
  today's scan returns, **including its refusals and their order**: walking candidates in task
  order, skipping `i` itself, an `Absent` source in `i`'s list refuses "unreadable"; a task in
  `i`'s list classified `unreadable` whose bytes do not name the UID refuses "a task in this list
  cannot be read"; an `Unparseable` candidate naming the UID refuses with its error in `i`'s
  list and is skipped elsewhere. To keep "bytes name the UID" exact without a quadratic scan,
  the index also records, per resource, the set of UIDs its bytes mention as a `RELATED-TO`
  value (unfolded); a resource whose bytes cannot be parsed keeps its raw bytes for the old
  `mentions` check, which then runs only on those resources. `mentions` unfolds only when a fold
  exists.

- [ ] **Step 1: Tests**: all `own_*` suites pass unchanged; new
  `members_match_the_old_scan`: the old `members` (kept verbatim in the test file as a reference)
  and the indexed one agree on result **and refusal text** for every task of every
  `tests/data/own/` fixture and a new fixture `tests/data/own/index/` holding a self-link, a
  duplicate link in one file, an unparseable file naming the parent, an unparseable file not
  naming it, a blocked candidate, a task with no source, and an unreadable file in another list;
  `index_follows_set_source`: warm the index, `set_source` a file that adds a link, the next
  `members` sees it; `find_uses_the_map`: duplicate UIDs still return the first index.
- [ ] **Step 2: Implement; Step 3: Verify** `cargo test -p twydo-core`, daemon `reports`;
  **commit** — `perf(core): index parent links once per snapshot`

### Task 2: views on the new format

**Files:** `views.rs`, `details.rs`; test `tests/own_views.rs`, fixtures.

Fixture `tests/data/own/views/` (one list `work`, Warsaw), each `SUMMARY` equal to its file name
so ties sort predictably: `due-today` (date Jan 15); `due-1800-start-1500` (`TZID=Europe/Warsaw`
due 18:00 and start 15:00 today; §4 forbids a timed start on a date-only due's day);
`overdue-start-future` (due Jan 14, start Jan 20 — **intentionally malformed** data from
elsewhere: the reader marks it "start and due do not fit together", it is read-only and still
shown); `started-due-later` (start Jan 10, due Jan 22); `started-undated` (start Jan 10);
`future-start-due-5d` (start Jan 18, due Jan 20); `future-start-undated` (start Jan 18); `far`
(due Mar 1); `parent` (due Jan 15) with `sub-undated`, `sub-due-today` (due Jan 15), `sub-done`
(completed), `sub-copy` (`X-TWYDO-COPY-OF:sub-done`, completed), `sub-cancelled`. A second list
`later`, sorted by start: `start-far` (start Apr 1, no due). Fixture `tests/data/own/orphan/`:
`orphan` (link to a missing UID, due Jan 15 09:00 timed, one `RELATED=END` `-PT30M` alert).

**Interfaces:**
- When `s.storage_format() == New` (legacy branches unchanged):
  - `eligible`, Today: open ∧ visible ∧ `show_in_today` ∧ (overdue ∨ due today ∨ started); no
    "current" restriction. Scheduled: never. Others unchanged.
  - `group_by` with `in_today`: Overdue; else due today → Later Today (timed, still ahead) or
    Today; else started → In Progress; else the bucket as today.
  - `tree_section`: no `Future` section for a future start; `DateGroup::Future` then comes from
    `bucket` alone, by the list's sort field.
  - `Expansion::opens_by_default`: call 5.
  - `sidebar`: no `View::Scheduled`.
- `details::subtask_count(snap, idx) -> Option<(usize, usize)>` (call 1; `None` on legacy or
  *n* = 0). `details::shown_kind` returns `TaskKind::Task` on the new format.

- [ ] **Step 1: Tests** (`own_views.rs`, at the shared clock):
  - `today_follows_the_one_predicate`: Today's groups in `DateGroup` order with their depth-0
    rows: Overdue `[overdue-start-future]`, In Progress `[started-due-later, started-undated]`,
    Later Today `[due-1800-start-1500]`, Today `[due-today, parent, sub-due-today]` (assert the
    exact order `build_view` gives; depths asserted separately). Not rows: `future-start-*`,
    `far`, `sub-undated`, `sub-done`, `sub-copy`, `sub-cancelled` (Review Focus 1).
  - `today_count_is_the_predicate`: `counts(Today) == {total: 7, due_or_overdue: 5}`; the set of
    distinct UIDs in `build_view(Today)` is the same 7 + `sub-undated` (nested) with the default
    expansion and with `parent` collapsed minus `sub-undated`; the count is identical in both.
  - `parent_starts_expanded_in_today_and_next_3_days`: nested rows `[sub-undated]` only in both
    views; collapsed by default in All.
  - `all_has_no_start_future`: in `List("work")`, `future-start-due-5d` in Next 7 Days,
    `future-start-undated` in No Due Date, `far` in Future, nothing else in Future; in
    `List("later")` (sort by start) `start-far` is in Future by its start bucket.
  - `scheduled_is_gone`; `next_3_days_unchanged` (`due-1800-start-1500` absent at 10:00, present
    at 15:00); `orphan_is_a_root_with_its_reason` (orphan fixture: top-level row in Today,
    `blocked == Some("parent not found")`).
  - `subtask_count_counts_live_subtasks`: `parent` → `Some((1, 3))`; legacy → `None`.
  - Legacy `views`, `sidebar`, `views_labels` unchanged.
- [ ] **Step 2: Implement; Step 3: Verify** core; **commit** — `feat(core): today predicate and
  views on the new format`

### Task 3: reminders on the new format

**Files:** `remind.rs`, `model/task.rs`, `format.rs`, `conflicts.rs`, daemon
`server/notifier/mod.rs`; tests `tests/own_remind.rs`, daemon `tests/notifier.rs`.

**Interfaces:**
- `Task::alert_anchor_in(&self, related_end: bool, format) -> Option<(&IcalDateTime, Fallback)>`
  per call 11 (`alert_anchor` = legacy); the warning is added by `model::own::classify`.
- `remind::timed_in(task, tz, format) -> Vec<Timed>` (call 10 and 11); `timed` = `Legacy`.
- `remind::plan_with(snap, others: &[Task], sent, now, s) -> Plan`; `plan` = `&[]`. `others` follow
  call 9 for timed keys and the digest.
- `ConflictStore::unresolved_lenient(&self) -> (Vec<Conflict>, Vec<String>)`: never fails as a
  whole (a missing or unreadable store gives one error string); `unresolved_records` unchanged.
- Notifier, new-format daemon: per tick, `unresolved_lenient`, keep `storage == bound`, select
  versions by call 9 against the published snapshot's current bytes (`Snapshot::source`, absent
  when the file was deleted), parse with `model::own::tasks_from_calendar` (list and path of the
  conflict), pass as `others`; log each skipped record once per process. `today_open` stays
  `counts(Today)`.

- [ ] **Step 1: Tests** (timed fixtures use `TRIGGER;RELATED=END`; digest keys are excluded from
  timed assertions by setting `morning` after the instants tested):
  - `nominal_day_keeps_wall_time_across_dst`: due 2027-10-31T09:00 Europe/Warsaw (08:00Z):
    `-P1D` → 2027-10-30T07:00Z, `-PT24H` → 2027-10-30T08:00Z (autumn); due 2027-03-28T09:00
    Warsaw (07:00Z): `-P1D` → 2027-03-27T08:00Z, `-PT24H` → 2027-03-27T07:00Z (spring);
    `-P1DT2H` on a date-only due 2027-01-15 → 2027-01-13T21:00Z.
  - `nominal_day_into_a_gap_and_a_fold`: due 2027-03-29T02:30 Warsaw with `-P1D` → 02:30 on
    Mar 28 does not exist; one hour later, 03:30 CEST = 2027-03-28T01:30Z. Due
    2027-11-01T02:30 with `-P1D` → 02:30 on Oct 31 is ambiguous; the earlier, 2027-10-31T00:30Z.
  - `nominal_day_in_the_anchors_zone`: a `TZID=America/New_York` due with `-P1D` across the
    2027-11-07 US change, configured zone Warsaw: wall time kept in New York.
  - `legacy_alarm_arithmetic_unchanged`.
  - `alert_anchor_rules` (call 11): unqualified trigger with start → from start; `RELATED=END` →
    from due; unqualified with no start → from due plus warning; `RELATED=END` with no due → from
    start plus warning; legacy fallback unchanged; `describe_alarm` names the anchor used.
  - `subtasks_and_read_only_tasks_fire`: a dated subtask fires; an undated subtask with a
    relative alert does not, with an absolute alert does; a task blocked by `RDATE` fires; the
    orphan fixture fires at 08:00Z (Review Focus 5); cancelled and completed copy do not.
  - `other_versions` (planner level): snapshot due 09:00 + other version due 10:00 → two keys;
    identical → one; other version completed, cancelled or in a hidden list → none; a date-only
    other version due today → the digest lists the UID once.
  - Daemon `notifier.rs` (new-format daemon, conflict state from the conflict store helpers):
    remote version with an earlier timed due → both delivered; current file deleted (edit vs
    delete) → the stored version still delivers; current file equal to one stored side → that
    side not planned twice; a legacy-tagged record ignored; a corrupt second record → the first
    still delivers and snapshot reminders continue; a queued completion of that UID suppresses
    both; `TWYDO_TODAY_OPEN` equals Task 2's count over the Task 2 fixture.
- [ ] **Step 2: Implement; Step 3: Verify** core, daemon `notifier`; **commit** —
  `feat(core): reminders on the new format`

### Task 4: daemon results, forms and the generation check

**Files:** daemon `lib.rs`, `protocol/{methods,views,tasks,wire}.rs`, `server/{dispatch,settings,
views,tasks}.rs`, `client.rs`; gateway `lib.rs`, `ws.rs`; core `views.rs` (family facts),
`own/effects.rs` (copy parent), `form.rs`; `tdo` `client/mod.rs`; schema; tests daemon
`tests/own_views.rs`, `tests/rpc.rs`, `tests/wire.rs`, gateway tests, core form tests,
`tests/own_effects.rs`.

**Interfaces:**
- `PROTOCOL_NEW`, `generation(f)`, `HelloParams.accepts: Vec<u32>` (`#[serde(default,
  skip_serializing_if = "Vec::is_empty")]`) per call 7. The one production hello builder in
  `tdo/src/client/mod.rs`, the daemon `client.rs` hello and the gateway connector set
  `accepts: vec![PROTOCOL_NEW]`; test harness literals add `accepts`.
- Gateway: the page's `generation` query parameter is compared with the daemon generation from
  the connector's `HelloResult.protocol` before the first frame is forwarded (call 7).
- `pub struct FamilyFacts { pub open_subtasks: u32, pub addable: bool }`;
  `Snapshot::family(&self, idx) -> Option<FamilyFacts>`: daemon-side computed from Task 1's index
  (call 2) on the new format; on clients read from `WireTask.family` (optional, new format only),
  set by `to_wire` and restored by `from_wire`.
- `own::effects` refuses a completed copy as a parent in `Create`, `CreateAt` (anchor's parent)
  and `Reparent` with "a completed copy takes no subtasks".
- Results: `ViewRow.subtasks: Option<SubtaskCount>`, `ViewRow.starts: Option<String>` (call 4),
  `ViewRow.family: Option<FamilyFacts>`, `ViewRow.blocked: Option<String>`; `TaskDetail.subtasks`,
  `TaskDetail.family`; `ChildRow.blocked`. `SubtaskCount { done: u32, total: u32 }`. All absent
  on legacy. `tasks.get`'s `kind` uses the new `shown_kind` (always `Task` on the new format).
- `views::resolve`: `Scheduled` on the new format → `invalid("unknown view")`. Dashboard per
  call 6.
- `Form::with_format(self, f) -> Form` (default `Legacy`), applied to every opened, new, inline
  and rebased form (TUI card and `tasks.form`). On `New`: no `Field::Type`; subtask fields Title,
  Due, Start, Repeat, Alert, Notes; top-level as legacy without Type; **no due is synthesised**
  for a repeat (the anchor is the due, else the start; neither → the editor's refusal), and the
  repeat preview names that anchor. `tasks.form` on the new format runs `own::effects` on the op
  it would return (the §4 pairing, dependent alerts and rules, the editor's normalisation) and
  returns its refusal or notices before the client submits.

- [ ] **Step 1: Tests**
  - `rpc.rs`: legacy daemon accepts `{protocol:5}` and `{protocol:5,accepts:[6]}`, reports 5; a
    new-format daemon refuses `{protocol:5}` (kind `protocol`, `data.protocol == 6`), accepts
    `{protocol:5,accepts:[6]}`, reports 6 in `hello`, `daemon.info`, `settings.get`.
  - Gateway: page without `generation` on a new-format daemon → close 4006 before any reply;
    `generation=6` → served; legacy daemon with either page → served (Review Focus 4).
  - `own_views.rs` over the Task 2 fixture: `views.get today` sections and `open_count == 7`;
    `views.list` Today counts `7/5`, no Scheduled; `views.get scheduled` → `invalid`; dashboard:
    the 7 Today-eligible roots each appear once across Overdue and Today, plus
    `future-start-due-5d` in Upcoming; `parent` row `subtasks {1,3}`, `family {open_subtasks: 2,
    addable: true}` (`sub-undated`, `sub-due-today`); `future-start-due-5d` row `starts`
    set; `tasks.get` of `sub-undated` `addable: false`; orphan fixture row `blocked` and
    `addable: false`.
  - Wire round trip: `from_wire(to_wire(snap))` keeps `family` for a parent whose display was
    repaired (a third-level child shown under the top) and an ordinary parent; legacy JSON has no
    `family`.
  - Forms: field layouts for subtask, top-level, legacy (Type kept); start-only repeat create and
    edit keep no due (Review Focus 3); a repeat with no date refused; start ≥ due refused by
    `tasks.form`; clearing the due of a task with a `RELATED=END` alert refused by `tasks.form`;
    legacy due-today default for a new repeat unchanged.
  - `own_effects.rs`: creating under a completed copy, `CreateAt` beside its child, reparenting
    onto it → refused; under a completed parent → allowed.
  - Legacy JSON: no `subtasks`, `starts`, `family`, `blocked` keys in results.
- [ ] **Step 2: Implement**, re-bless schema, `npm --prefix web run gen`; **Step 3: Verify**
  daemon, gateway, `tdo`, `npm --prefix web run check`; **commit** — `feat(daemon): views, task
  results and forms on the new format`

### Task 5: the TUI and CLI on the new format

**Files:** `tdo` `app.rs`, `app/{newrow,structure}.rs`, `ui/{tasks,details,mod}.rs`, `write.rs`,
`cli/op.rs`; test `tests/own_tui.rs` — an `App` over a snapshot that went through
`to_wire`/`from_wire` (as the live TUI's does), Task 2 and orphan fixtures, shared clock.

**Interfaces:**
- `numbered_views(f) -> &'static [View]`: legacy unchanged; new `[Today, All, Done, Next3Days]`
  on 1–4; help text from the same table.
- `a`: on a task with `family.addable`, a subtask row at its end without `ASK_ITEMS`; on a
  subtask, a sibling subtask row; otherwise the reason (`"<summary>" is read-only: <reason>` or
  "a completed copy takes no subtasks").
- `c` then `t`/`p`/`c`: "the new format has no task types", no write.
- `>>`/`<<`: parent eligible when `family.addable` ∧ same list; the selected row must be open,
  unblocked and have no subtasks.
- `x` on an open task with `family.open_subtasks = N > 0`: "complete \"P\" and its N open
  subtask(s)" + `CONFIRM_X`; `tdo op complete` without `--all` refuses with "has N open
  subtask(s); pass --all to complete them too", N from `family` (3a deferred item).
- Rows: `[d/n]`; dim `starts …` per call 4. Details: no Kind line; `Subtasks d/n`; `Read-only:
  <reason>` for a blocked task. Opening the edit card on a blocked task shows the same reason.
- `write::result_text(r: &WriteResult) -> String`: `message`, then `" · "` and the notices joined
  with `"; "`; used everywhere `tdo` turns a `WriteResult` into text.

- [ ] **Step 1: Tests**: `number_keys_skip_scheduled`; `a_opens_a_subtask_row` (Enter yields
  `Op::Create` with `parent`); `a_on_a_subtask_adds_a_sibling`; `a_on_the_orphan_is_refused`
  (Review Focus 5); `type_keys_are_refused`; `indent_under_a_plain_task`;
  `confirm_uses_family_facts` (count 2 for `parent`; a repaired family's count comes from
  `family`, not display children); `row_shows_count_and_start_hint` (no duplicated date on a
  start-only row); `details_and_card_show_read_only_reason`; `notices_reach_the_status_line`;
  CLI `complete_without_all_names_subtasks`. Legacy `app_keys`, `ui_render`, `tui` unchanged.
- [ ] **Step 2: Implement; Step 3: Verify** `tdo` tests, clippy; **commit** — `feat(tui): tasks
  and subtasks on the new format`

### Task 6: the phone on the new format

**Files:** `web/src/data.ts`, `App.tsx`, `components/{TaskRow,TaskScreen,TaskForm}.tsx`, tests.

**Interfaces:**
- `data.ts`: the WebSocket URL carries `generation=6`; close code 4006 sets a terminal
  `updated` state (no reconnect) that `App` shows as "Twydo was updated. Reload." with a reload
  button. `fetchVisible`'s gone-view event covers an `invalid` refusal for a current
  `{view:"scheduled"}` target, including a background refresh: drop its cache entry, retarget
  to `{view:"today"}`, fetch it, and let `App` persist the choice; a late rejection after the
  user navigated away changes nothing (call 8).
- `TaskRow`: `row.subtasks` shown as a `d/n` marker (aria-label "d of n subtasks done") instead
  of the Project/Checklist icons; `row.starts` appended as `· starts …` (legacy rows have no
  `starts`, so their text is unchanged); `row.blocked` disables the checkbox.
- `TaskScreen`: `addable = task.family?.addable ?? (kind is Project or Checklist)`; meta line
  `d of n done` with `task.subtasks`; `task.blocked` shown as `Read-only: <reason>` and disables
  the checkbox, Edit and Delete (back navigation stays); a child with `blocked` has its checkbox
  disabled.
- Family completion (call 3): `App.toggle` for an open row or task whose `family.open_subtasks
  = N > 0` shows a confirm sheet "Complete \"P\" and its N open subtasks?" with Complete/Cancel;
  Complete submits with the revision the row came from as its basis.
- `TaskForm`: `onSaved(title, values, notices)`; `App` shows a non-empty `notices` as its own
  banner after the save banner, keeping the save banner's Undo.

- [ ] **Step 1: Tests** (vitest, real `data.ts` against the existing fake socket in `testutil`):
  4006 → updated state, no reconnect; Scheduled first load and reconnect → Today persisted; late
  rejection after navigation ignored (Review Focus 4); row marker, `starts`, legacy row text
  unchanged; `addable` from `family` and the legacy fallback; blocked task screen controls
  (Review Focus 5); confirmation from the row and the task screen: cancel sends nothing, confirm
  sends one `complete` with the row's revision, zero open subtasks completes without asking, a
  stale refusal is shown as today (Review Focus 2); an applied and a queued save with a notice
  show it, and Undo remains.
- [ ] **Step 2: Implement; Step 3: Verify** `npm --prefix web run check`, `cargo test -p
  twydo-web`; **commit** — `feat(web): subtasks, confirmations and notices on the new format`

### Task 7: two-desktop regressions on the read side

**Files:** core `tests/own_store.rs`, daemon `tests/notifier.rs`, `tests/own_views.rs`.

- [ ] **Step 1: Tests** (both cases get a timed due `TZID=Europe/Warsaw` 09:00 and a
  `RELATED=END` `-PT30M` alert, so each version produces timed triggers):
  - Core: `divergent_completion_on_two_desktops` keeps its file and conflict-store assertions and
    adds: `remind::plan_with` over desktop A's snapshot plus the conflict's other version, at a
    clock past both next occurrences' 08:30 alerts within `catch_up_hours`, yields one alert key
    per version (`t:<uid>@<instant>` with the two different instants) and none for the copies.
  - `identical_completion_on_two_desktops`: one live task, two copies; the planner over the
    snapshot (and the no-op conflict, if any) yields one key per instant.
  - Daemon: a new-format daemon over that conflict state delivers both alerts once each across
    two ticks (sent keys respected), and `views.get` of the list returns the task row with
    `conflict: true`.
- [ ] **Step 2: Fix what fails** in the owning module; **Step 3: Verify; commit** —
  `test(core): cover two-desktop conflicts on the read side`

### Task 8: write-path items deferred from 3a

**Files:** `store/{history,journal}.rs`, `retired.rs`, `lists/backup.rs`, `edit/own.rs`,
`edit/own/family.rs`, daemon `protocol/admin.rs`, `server/admin.rs`, `tdo` `cli/conflicts.rs`,
`ui/conflicts.rs`; tests `tests/own_store.rs`, `tests/own_retired.rs`, `tests/new_format_fence.rs`,
daemon `tests/admin.rs`.

**Interfaces:**
- Retirement/deletion admission per call 12; inverse guards per call 13.
- `held_message` remedies: held manifest evidence → "start with `[storage] format =
  \"<origin>\"`, fix the reported list or sync error, and let one sync succeed before switching
  back"; applied-but-unsynced entries → "they are confirmed only by a successful sync under
  <origin>; switching back before that keeps them held".
- One rank helper `edit::own::rank(cal, rank, now)` used by `set_order` and
  `family::reparented`.
- `ConflictView.storage: Option<StorageFormat>` (omitted when legacy); `tdo conflicts` and the
  TUI conflicts pane add `(new format)` after the title when `New`.

- [ ] **Step 1: Tests**:
  - `drain_after_midnight_keeps_the_planned_completion`: a daily date-only repeat **after done**
    (`X-TWYDO-REPEAT-FROM:COMPLETION`), due Jan 10, `UNTIL=20270116`; submit the completion at
    Jan 15 23:59 Warsaw with the vdir lock held (queued); drain at Jan 16 00:01. Planned on
    Jan 15 it advances to Jan 16 (≤ `UNTIL`); replanned on Jan 16 it would target Jan 17 and end
    in place. Assert the persisted `DUE;VALUE=DATE:20270116`, status open and one history copy.
  - `retire_refused_with_a_read_only_task` (names it, writes nothing);
    `retire_allows_a_cancelled_only_subtask_of_a_writable_parent`.
  - `undo_subtask_edit_reorder_and_plain_completion_after_a_sibling_arrived` all succeed;
    `undo_subtask_create_after_a_sibling_arrived_is_refused`; a recovery roll-forward of a
    family op still re-checks its guards.
  - `held_messages_name_their_remedy`, for an erroring and a recovered collection.
  - `conflict_listing_labels_the_format`.
- [ ] **Step 2: Implement; Step 3: Verify** the workspace once, clippy, web check; **commit** —
  `fix(core): write-path follow-ups on the new format`

## Not in this plan

- Docs for the new format (Plan 5, §12).
- Reusing one `scan_pending` per lock (3a deferred, performance only): the scanned inputs are
  written by other lock holders (`Writer::enqueue`), so a safe cache needs per-producer
  invalidation; no measured cost justifies it now.
- `tasks.get` by UID when a UID is duplicated across lists (pre-existing; the read-only copies
  are visible in their lists, the task screen opens the first).
- The extreme-date shift case parked by 3a (~year 9999).
- Plan 2 carry items not touched here (seconds truncation in `edit::own`, strict singleton checks
  beyond `UID`, `from_wire` using `StorageFormat::New` as a normalisation flag): Plan 4's importer
  tests exercise them.
- Conflict-version reminders on the legacy format (call 9).
