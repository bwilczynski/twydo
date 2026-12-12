# Twydo's own data model: Plan 5 (removal, docs and breaking release)

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Ship Twydo's own task format as the sole runtime format, with a verified one-time
import from 2Do, a complete cutover guide and a held breaking release candidate.

**Architecture:** The normal daemon, CLI, TUI and gateway use the new reader, writer and
protocol generation. The old reader and the comparison semantics live privately under
`import`. Devices sync one last time with their installed 0.7.x binary and stop before
upgrading. The new binary checks the stopped source state offline. The importer writes
create-only to the new account, and the normal daemon fills the new vdir on its first sync.

**Tech Stack:** Rust workspace (`twydo-core`, `twydo-daemon`, `tdo`, `twydo-gateway`,
`twydo-testdav`), vdirsyncer, TypeScript/Preact, OpenRPC, Python documentation checks,
release-plz and cargo-dist.

**Spec:** [Own data model design](../specs/2026-12-09-own-data-model-design.md), especially
§§10–13 and the amended import contract. It takes precedence over the
[roadmap](2026-12-10-own-data-model.md), [Plan 2](2026-12-10-own-data-model-plan2.md),
[Plan 3a](2026-12-10-own-data-model-plan3a.md), [Plan 3b](2026-12-10-own-data-model-plan3b.md),
[Plan 4a](2026-12-11-own-data-model-plan4a.md) and
[Plan 4b](2026-12-11-own-data-model-plan4b.md).

## Global Constraints

- Use synthetic data only. Keep real configs, URLs, credentials, snapshots, quarantine and
  device state out of git. Inspect the staged diff before each commit.
- Only local fixtures and loopback servers are in scope. Isolate `XDG_CONFIG_HOME`,
  `XDG_STATE_HOME` and `TWYDO_SOCKET` for daemons and stop only those daemons. Keep Cargo's
  target directory outside `/tmp`. The §13 round and production migration require separate
  user approval.
- Commit messages and the PR title pass commitlint. Use a lowercase subject, a header of at
  most 100 characters, no trailing full stop, a blank line before any body and body lines
  of at most 100 characters. Omit agent attribution.
- Work lands on `own-model` first. The integration to `main` holds the generated release
  PR unmerged. Publication requires a passing §13 check on the candidate and authorization.
- Preserve the notification delivery contract, exact-byte preservation, conflict copies and
  existing recovery protections on the new format. Missing old state tags still mean legacy
  on disk. Keep existing new tags readable. A default for new operations must never change
  how old records decode.
- Preserve the landed Plan 4b fixes. They cover path overlap and directory durability, snapshot
  ownership, strict DAV listings and account identity, resume admission, destination body
  inspection and exact first-pull assertions. Keep the freeze check account-bound and
  incapable of starting a daemon, using the released binary's evidence per Decision 1.
  The implementation review's remaining first-pull gap is the transport in Task 5.

## Review Focus

1. **A stopped 0.7.x source** can pass using its existing status and generated pairing.
   A running daemon, pending work or a different URL or username blocks the check. A
   second desktop's last upload reaches the snapshot. Tasks 1 and 5.
2. **Preserved 2Do bytes in the destination** stay read-only and still deliver reminders based
   on standard properties. Unrelated unknown properties survive an ordinary edit. Task 2.
3. **A collection holding an unsupported resource only on the server** is protected even when
   the local vdir looks writable. Task 4.
4. **A cached phone page and a saved Scheduled view** exercise different paths. The old page
   is closed before forwarding, and a current page restores Today. Task 3.
5. **A switch near the digest or catch-up deadline** has a documented rollback while the old
   notifier still has time to deliver. Task 6.

## Decisions

1. **Offline source check (user revision to §11).** The installed 0.7.x binary performs
   the final sync before the upgrade. The release that ships import checks the stopped old state with
   `tdo status --freeze-check --config <old-config>`. The available proof is the
   vdirsyncer config generated for the final run together with the recorded last success.
   This checks saved local evidence and cannot verify current server permissions or
   independently prove which server a past process reached. The operator keeps the old
   config and pairing unchanged after the final sync and makes the old account read-only.
2. **Config versus state.** Require `[storage] format = "new"` for a normal configured vdir
   so a pre-upgrade config which omitted the table cannot silently sync the archive. Keep
   this local opt-in separate from serialized state tags and from task files, which have no
   format marker. The offline freeze check and `--old-config` accept an omitted format or
   explicit `"legacy"` and tolerate the historical `[writes]` table only as input.
   Destination import still requires new format and unused state. Never retag existing
   state to get past a refusal.
3. **Protocol.** Promote the already implemented generation 6 to the sole generation.
   Remove transitional negotiation while retaining the lifecycle contract used by daemon
   discovery and shutdown. Old socket clients get the existing version error and old pages
   get close 4006. Keep the saved-view recovery for the literal `scheduled` at the phone's
   saved-state boundary only.
4. **History and releases.** Retire the two compatibility guides with historical pointers
   at their existing paths, so older plans and specs keep their links. Keep the 2Do reference
   and synthetic import inputs. Target `0.8.0` from the checked-in `0.7.5`. If another release
   lands before integration, calculate the next pre-1.0 minor from that tag.

---

### Task 1: check the stopped 0.7.x source offline

**Files:**
- Modify: `crates/tdo/src/{main.rs,cli/sync.rs,cli/import.rs,cli/config/init.rs,client/mod.rs}`,
  `crates/twydo-core/src/{config.rs,sync/freeze.rs,sync/run.rs,sync/status.rs,sync/vdirsyncer.rs,import/command.rs,import/run.rs}`,
  `crates/twydo-daemon/src/{protocol/methods.rs,server/publish.rs,server/dispatch.rs,server/mod.rs}`.
- Test: `crates/tdo/tests/{cli,import_cli}.rs`,
  `crates/twydo-core/tests/{freeze,sync_run}.rs`.
- Regenerate: `schema/tdo.openrpc.json` and web types via the commands in Task 3.

**Interfaces:**
- Consumes: `sync::freeze::offline`, `FreezeFacts::problems`, `SyncStatus::load`,
  `sync::vdirsyncer::{config_path, REMOTE_STORAGE}` and `lists::dav::normalized` (the
  same URL normalization as `import::account`).
- Produces: `tdo status --freeze-check --config <old-config>`, sharing the source
  config loader and offline check with fresh `tdo import` (including dry run).
  Exit 0 for clean evidence, 1 for an unfrozen source (including a held daemon lock),
  2 for usage or I/O errors. Ordinary `tdo status` continues to use the daemon.

- [ ] **Step 1: Add failing regressions.**
  - Adapt `freeze_check_exits_one_and_names_the_pending_edit` to use stopped 0.7.x
    state. Add `freeze_check_accepts_clean_released_state_without_a_daemon` (new, CLI)
    with a clean status lacking URL/username fields, an existing unlocked daemon lock,
    the generated CalDAV pairing and an old config without a storage table. Assert exit
    0 even with unparseable task bytes, unchanged source files, and no socket or process
    launch. With no existing lock, assert refusal and no created lock. Keep
    `offline_refuses_while_the_daemon_runs_and_creates_no_lock_file`.
  - Adapt `a_clean_sync_of_the_same_account_is_frozen` and
    `a_clean_sync_of_another_account_or_of_none_known_is_not_frozen` to read the generated
    file. Accept default-port, percent-encoded path and trailing-slash aliases. Refuse a
    different username or target, missing or malformed config, ambiguous URL/username,
    a non-CalDAV remote and pending rediscovery. Keep the tests for queued or unreadable
    work, unsynced journal entries, conflicts, failed syncs and unhealthy collections.
    Adapt `a_clean_sync_of_another_account_stops_the_import_before_the_download` to
    mismatch the generated account and assert no DAV calls or snapshot.
  - `normal_start_refuses_an_old_config_before_sync_or_recovery` (new, CLI) covers
    both an omitted and an explicit legacy format on a configured old vdir. The error
    points to migration and leaves config, vdir, sync status and journal bytes unchanged.
    Daemon auto-start and service restarts get the same refusal.

- [ ] **Step 2: Run** `cargo test -p tdo --test cli --test import_cli` and
  `cargo test -p twydo-core --test freeze --test sync_run`. Expect the changed evidence
  and CLI cases to fail against the current online check.

- [ ] **Step 3: Implement the offline path.** Require `--config` with `--freeze-check`
  and resolve vdir and state from that file without a vdir override. Have both CLI paths
  use the same old-config parsing rules (Decision 2). Under the existing per-vdir daemon lock taken by
  `sync::freeze::offline`, require an empty live queue, no unfinished journal entries
  (already-synced history may remain), no unresolved conflicts and a clean last sync
  covering the latest write. Keep the existing collection, list-operation and running-sync
  checks. Read `config_path` without regenerating it. Extract the unique `url` and
  `username` from the generated CalDAV remote storage section, decode the quoted values,
  compare two valid normalized URLs and compare usernames exactly. Refuse an outstanding
  `sync/rediscover` marker because config regeneration may precede a completed sync.
  Report missing or mismatched evidence with the remedy to run a clean sync with 0.7.x on
  the intended account and stop it again. Create no files, load no tasks, connect to no
  socket and run no password command. In fresh import retain the old daemon lock
  through snapshot download. Resume continues to use the recorded snapshot and binding.

- [ ] **Step 4: Remove the transitional online check.** Remove `SyncStatus.sync_url`
  and `sync_username` and the runner's writes to them. Their only consumer was the freeze
  check, and old status files containing them remain readable. Remove the online
  `StatusView.freeze`/`FreezeView` and `Publisher::status_fresh` plumbing and the now-unused
  `connect_running` helper. Keep ordinary status reporting. Make `tdo config init` emit
  the new opt-in for fresh configs, preserve the original source config for migration
  and apply the normal-start guard before recovery or sync. Update synthetic normal
  configs that need the opt-in.

- [ ] **Step 5: Regenerate the schema and web types and verify** the focused suites above.
  A clean stopped legacy state passes
  both clients' check and a held old lock blocks a fresh import. The destination's
  unfinished-import fence still returns exit 11.

- [ ] **Step 6: Commit.**

  ```bash
  git add -u -- crates/tdo crates/twydo-daemon crates/twydo-core schema/tdo.openrpc.json web
  git diff --cached --check
  git commit -m "fix(import): check the frozen source from released sync state"
  ```

### Task 2: isolate the oracle and remove compatibility policy

**Files:**
- Move: `crates/twydo-core/src/legacy.rs` to `crates/twydo-core/src/import/legacy/mod.rs` (new
  private module, with private files for reader, recurrence, views and reminders).
- Modify: `crates/twydo-core/src/{lib,config,vdir,views,remind,form,details,format,retired,conflicts}.rs`,
  the existing `import/`, `model/`, `edit/`, `store/`, `lists/` and `sync/` modules.
- Remove: `compat/`, `crates/twydo-core/src/compat.rs`, `crates/twydo-core/src/compat/`,
  `crates/twydo-core/src/gate.rs`, `crates/twydo-core/src/gate/` and
  `crates/twydo-core/src/model/meta_edit.rs`. Move the structural checks in `gate/own.rs`
  to the normal admission path before removing the directory. Remove the old location
  `crates/twydo-core/src/model/meta.rs` after moving its reader.
- Test: `crates/twydo-core/tests/{import_boundary,import_snapshot,import_classify,import_convert,import_compare,own_gate,own_write,own_store,own_remind,own_retired,storage_tag,new_format_fence}.rs`
  and affected workspace callers and tests.

**Interfaces:**
- Consumes: the Plan 4a `legacy` facade and `import::plan_import`, the retained iCalendar
  parser, and `model::own`, `own::effects` and `edit::own`.
- Produces: the existing import API backed by a private `import::legacy`. The normal planner
  and `Writer` have no matrix or write mode. A single structural admission path serves check,
  planning and queued replanning. Collection operations keep their DAV and recovery checks.

- [ ] **Step 1: Pin the boundary and the structural behaviour.** Extend
  `importer_reaches_2do_only_through_legacy`,
  `legacy_facade_names_are_used_only_by_the_importer` and
  `the_boundary_check_sees_grouped_mixed_and_aliased_imports` for the private path. Catch
  caller imports, aliases and re-exports of the legacy reader and oracle, and explicit
  2Do decode/write paths elsewhere. Allow generic iCalendar helpers, the new reader's
  presence-only `X-2DOAPP-METADATA` classification, and property names used for import
  conversion and verification. Move tests that genuinely need private legacy types under
  the importer as unit tests, or exercise them through the public import API. Keep the
  byte and same-instant assertions in `unknown_and_2do_properties_are_untouched` and
  `subtasks_and_read_only_tasks_fire`. Assert read-only `2Do format` resources use just
  their standard dates/alarms, even if metadata claims a different date, and cannot be
  changed by either a direct edit or a family operation.

- [ ] **Step 2: Run** `cargo test -p twydo-core --test import_boundary --test own_write --test own_remind`.
  The tightened ownership test should identify the current facade and shared legacy paths.

- [ ] **Step 3: Move the actual code.** Give the importer a private legacy task/snapshot
  representation for metadata, type, order, legacy relationships, mirrored anchors and
  RUID resolution. Move the JSON and `@key:value` readers, lenient RRULE reading, `next_due`,
  the occurrence projection used by `complete_recurring`, old Today/Next 3 Days and family
  ordering, and old scheduled-delivery and digest planning there. Replace the facade's
  delegation to the production loader, views, notifier and `gate::json_meta` with those
  private implementations. Keep common property/date/alarm primitives, shared rule values
  and neutral serialization in the common modules. If projection needs a legacy transform
  to reproduce the next occurrence, keep it in memory under the importer. Remove general
  2Do create/edit/complete/move/delete paths and metadata serializers. Keep ordinary writes
  on `edit::own`; remove legacy `Task`/form/view branches, preserving the distinct standard
  task status and copy semantics. Preserve legacy disk tags only where freeze/rollback
  evidence, foreign-record fencing or decoding requires them. Normal recovery never
  replays foreign bytes and conflict resolution never applies a foreign record.

- [ ] **Step 4: Remove compatibility policy and migrate tests by behaviour.** Delete matrix
  loading, embedded rules, policy/config types, gate-only refusals and old operation/type
  dispatch. Keep §10 structural and family checks, stale bases, date/repeat validation,
  server preconditions, backup verification and compare-before-delete. Retire tests that
  solely assert old gates or encodings. Port surviving assertions for queue replay and
  pruning, interrupted operations, list recovery, retired restore, undo/redo and sync
  conflicts to standard task fixtures. Keep `fixtures/` for the importer and its historical
  provenance. No normal product test obtains permission from a capture.

- [ ] **Step 5: Verify** the `import_*` integration tests and import CLI/replay suites.
  Specifically retain `a1_capture_alert_becomes_related_end_with_the_same_offset`,
  `m31_monthly_on_31_becomes_the_last_day_rule`, `drifted_monthly_on_28_is_reported_and_keeps_28`,
  `ruid_capture_resolves_through_the_live_task`, `checklist_items_lose_dates_and_alerts_with_values_reported`,
  `three_level_family_is_flattened_and_renumbered_in_legacy_order`,
  `duplicate_uid_quarantines_every_copy_across_collections` and
  `a_lost_put_reply_is_found_equal_on_the_rerun`. Run the retained new-format suites,
  including `the_worked_example` in `crates/twydo-core/tests/own_family.rs` (§7 P/S),
  `queued_op_is_replayed`, `undo_redo_each_op_kind`,
  `interrupted_family_op_rolls_forward`, `retire_and_restore_relinks_copies`,
  `identical_completion_on_two_desktops` (one advance, two copies) and
  `divergent_completion_on_two_desktops` (both versions survive). Audit normal source for
  legacy decoding and compatibility hooks.

- [ ] **Step 6: Commit with Task 3.** Perform the core and its public caller changes in the
  same buildable commit. Keep a single review of the ownership move and the deleted callers.

### Task 3: one CLI, TUI, phone and protocol generation

**Files:**
- Modify: `crates/tdo/src/{main.rs,write.rs,cli/,app.rs,app/,client/mod.rs,ui/}`,
  `crates/twydo-daemon/src/{lib.rs,client.rs,protocol/,server/,schema.rs}`,
  `crates/twydo-gateway/src/{lib,ws}.rs`, `web/src/`, `web/e2e/{setup.ts,app.spec.ts}`,
  `schema/tdo.openrpc.json`.
- Remove: `crates/tdo/src/cli/check.rs`, and the CLI-only compatibility report through
  `crates/twydo-daemon/src/{protocol,server}/reports.rs` (keep unrelated reports).
- Test: `crates/tdo/tests/{cli,cli_op,own_tui}.rs`,
  `crates/twydo-daemon/tests/{own_views,storage_format,schema}.rs`,
  `crates/twydo-gateway/tests/ws.rs`, `web/src/components/App.test.tsx`.

**Interfaces:**
- Consumes: Task 2 structural admission; the existing generation 6 view/form/write fields.
- Produces: `PROTOCOL = 6`, one live schema, `tdo op check` with structural read-only
  reasons, and the phone's Today fallback after a saved view disappears.

- [ ] **Step 1: Update interface tests.** Add `compatibility_commands_and_flags_are_gone`
  (new, CLI): top-level `check`, `--matrix` and `[writes]` rejected by the normal product
  without starting work. Preserve
  `check_returns_the_read_only_reason_on_the_new_format` as a single-runtime case.
  Adapt `scheduled_is_refused_on_the_new_format_only` to assert Scheduled is absent from
  `views.list` and `views.get` refuses it as `invalid`; CLI and TUI selectors also omit it.
  Keep `a_page_without_a_generation_is_closed_by_a_new_format_daemon` and
  `a_current_page_is_served_by_a_new_format_daemon` as sole-generation cases, exercise
  generation 5 over the socket, and retain the phone test for a current page with Scheduled
  saved landing on Today (`a Scheduled view that is refused lands on Today and is remembered`).
  Verify refused requests cause no writes.

- [ ] **Step 2: Remove obsolete interfaces.** Remove `tdo check`, permission reports and
  their RPC/schema fields, every hidden `--matrix` hook and legacy help text. Keep
  `tdo op check` and show the actual structural reason. Drop checklist/project type
  controls, legacy kind fields and Scheduled from TUI, CLI, protocol and web routing.
  Promote the new generation, remove `PROTOCOL_NEW`, the format-based `generation`
  selection and dual `accepts` negotiation. Check the released lifecycle schema before
  removing fields and use the generation error for unsupported clients. Preserve lifecycle
  compatibility per
  `a_new_generation_still_freezes_lifecycle_methods`. Update project-owned E2E fixtures
  to standard VTODOs. Keep unsupported tasks visible with their reason.

- [ ] **Step 3: Regenerate and verify.** Run
  `TWYDO_BLESS=1 cargo test -p twydo-daemon --test schema`, `npm --prefix web run gen`,
  `npm --prefix web run check` and `cargo test --workspace`. Leave
  `schema/released.openrpc.json` as the released baseline until the release workflow
  refreshes it. Verify the gateway and current page use the same generation. Diagnose
  the known refusal-test failure under Task 4 before the final workspace run.

- [ ] **Step 4: Commit Tasks 2–3.**

  ```bash
  git add -u -- compat crates schema/tdo.openrpc.json web
  git add crates/twydo-core/src/import/legacy
  git diff --cached --check
  git commit -m "feat(core)!: make the twydo task format the sole runtime format"
  ```

### Task 4: carry the remaining read-only and sync regressions

**Files:**
- Modify: `crates/twydo-core/src/{retired,views}.rs`,
  `crates/twydo-core/src/{lists/backup,store/queue,sync/reconcile}.rs` as needed,
  `crates/twydo-daemon/src/server/notifier/mod.rs`, `crates/tdo/src/cli/sync.rs` if implicated.
- Test: `crates/twydo-core/tests/{own_retired,lists_remote,own_views,own_remind}.rs`,
  `crates/twydo-daemon/tests/notifier.rs`, `crates/tdo/tests/cli.rs`.

**Interfaces:**
- Consumes: `retired::check_deletable`, the remote resource bodies in the deletion backup,
  `Snapshot`'s `ParentIndex`, existing notifier and refusal reporting.
- Produces: consistent local and remote deletion admission and pinned post-drain notification
  and refusal-reporting behaviour.

- [ ] **Step 1: Add tests for the Plan 4a carry list.**
  - `delete_preview_refuses_remote_only_read_only_resources` (new): locally empty or
    writable calendar, remote-only VTODO with `RDATE` or 2Do metadata, and a malformed body
    case. Refuse with the resource and reason, with no DELETE or retirement and all remote
    bytes intact. A current writable preview must also refuse a newly added or changed
    remote body before DELETE. Keep `retire_allows_a_cancelled_only_subtask_of_a_writable_parent`.
  - `check_deletable_refuses_a_vdir_root_load_error` (new): unavailable or unreadable vdir
    root gives the root error before any collection operation is prepared.
  - `drained_completion_updates_conflict_reminder_eligibility` (new, daemon): a queued
    completion suppresses stored alternatives for its UID. After a successful drain and
    republish, a still-unresolved open alternative follows normal eligibility, delivers its
    alert once and does not suppress the next living occurrence. Keep
    `a_queued_recurring_completion_silences_the_stored_versions_but_not_the_next_occurrence`
    and `both_versions_of_a_two_desktop_conflict_deliver_once_and_the_row_is_marked`.

- [ ] **Step 2: Fix the deletion and notification cases.** Apply the canonical structural
  classifier to the captured remote inventory in its account/list context before offering
  deletion, and at confirmation retain the existing fresh inventory comparison. Classify
  each side without counting a local and remote copy of the same resource as two tasks.
  If safety cannot be established, refuse. Preserve the existing propagation of errors
  returned by the vdir loader and cover the case at the list boundary. Keep the
  notifier's suppression revision tied to pending completion and republish after drain.
  Remove the duplicate family link parse where the new reader/classifier already has the
  necessary raw link facts. Preserve the difference between source membership and repaired
  display membership, and keep the existing family/view tests. Task 3 owns old help wording.

- [ ] **Step 3: Diagnose and fix or justify**
  `cargo test -p tdo --test cli sync::sync_prints_unshown_refusals_once -- --exact --nocapture`.
  Inspect fixture age and tag first: `record_refusal` uses a fixed November 2026 instant,
  and sync reconciliation prunes refusals by retention before CLI reporting. Confirm the
  cause by replaying with a refusal inside retention and matching the vdir, account and
  state in use. If fixture aging is the cause, seed a current refusal and retain both
  assertions (message once, absent on the second sync). If still failing, trace publication,
  printing and acknowledgement and fix the first divergent layer. A justified replacement
  must identify the superseding contract and assert it end to end.

- [ ] **Step 4: Verify** the named tests and
  `cargo test -p twydo-core --test own_retired --test lists_remote --test own_views --test own_remind`,
  `cargo test -p twydo-daemon --test notifier` and `cargo test -p tdo --test cli`.

- [ ] **Step 5: Commit.**

  ```bash
  git add -u -- crates/twydo-core crates/twydo-daemon crates/tdo
  git diff --cached --check
  git commit -m "fix(core): preserve read-only resources during list deletion and sync"
  ```

### Task 5: exercise the cutover through CalDAV

**Files:**
- Modify: `crates/tdo/tests/import_cli.rs`, `crates/twydo-testdav/src/lib.rs`,
  `crates/twydo-testdav/tests/put.rs` if the DAV fake needs extensions.

**Interfaces:**
- Consumes: Task 1 offline check, `FakeDav`, the configured-home path of vdirsyncer and
  `tdo sync`, `tdo status --freeze-check --config <old-config>`, `tdo import` and normal
  destination daemon startup.
- Produces: loopback integration coverage with two source desktops and a
  downloaded destination vdir on local loopback.

- [ ] **Step 1: Upgrade the tests.** In
  `the_first_normal_sync_reads_the_imported_tasks_and_reminders`, remove manual collection
  creation, the filesystem export and `TWYDO_TEST_REMOTE_DIR`. Start with an empty vdir,
  apply printed config, use normal discovery and first sync against the configured
  calendar home, then assert remote discovery and body download in the DAV log. Assert
  the exact UID-to-destination-list mapping from the import record and no duplicate
  resource or upload. Retain the exact delivered
  key `t:synthetic-alarm@2027-01-21T07:45:00Z` and the fixture alarm key already in the
  test. Verify first-sync status for the new account.
  Add `the_second_desktops_final_upload_is_in_the_frozen_snapshot` (new): two old
  vdirs, one shared synthetic DAV account. Use the existing 0.7.x generated config and
  status layout for both stopped source fixtures, with no newer account fields. Check
  the first offline, then use vdirsyncer to upload an edit from the second and record
  its final clean 0.7.x state. Check the second offline, then make the fake source
  read-only. Import from the first desktop and assert the second's upload is present
  in both the snapshot and destination, even though its bytes are absent from the first
  vdir. During download only PROPFIND/GET reach the old account. Preserve
  `a_kill_after_each_server_write_resumes_without_duplicates` and
  `a_rerun_refuses_a_vdir_that_gained_data_since_the_interruption`.

- [ ] **Step 2: Extend the fake only as required.** Support the DAV discovery and read
  requests the configured-home vdirsyncer path issues and the conditional upload needed
  by the second desktop case. Keep create-only import PUT tests independent of normal
  sync routes and assert they still reject unexpected writes. Run with a real
  vdirsyncer executable and loopback access. A skipped case under `require_vdirsyncer!`
  or a loopback sandbox failure does not count as verification.

- [ ] **Step 3: Verify** `cargo test -p twydo-testdav` and
  `cargo test -p tdo --test import_cli -- --nocapture`.

- [ ] **Step 4: Commit.**

  ```bash
  git add -u -- crates/tdo/tests/import_cli.rs crates/twydo-testdav
  git diff --cached --check
  git commit -m "test(import): exercise freeze and first pull through caldav"
  ```

### Task 6: publish the as-is docs and the operator procedure

**Files:**
- Create: `docs/import.md`.
- Modify: `README.md`, `AGENTS.md`, `docs/{README,install,tasks,tui,sync,config,gateway,architecture,data-model,protocol,testing,compatibility}.md`,
  `docs/reference/{README,evidence}.md`, `docs/demo/tui.tape`, `mise.toml`, and the
  workspace description in `Cargo.toml`.
- Audit examples: `docs/demo/{render.sh,common.tape}`, `tools/demo_vdir.py`,
  `contrib/{docker,systemd,launchd}/`, `.github/workflows/image.yml`. Update examples that
  depend on the old format or assume a normal config without the new-format opt-in.
- Retire: `tools/check_evidence.py`, its matrix-specific validator in `tools/evidence.py`
  and corresponding tests. Preserve any fixture-capture validation still used by the
  retained tools; the release suite has no dependency on the deleted matrix.

**Interfaces:**
- Consumes: actual CLI help and exit codes, the generated schema and the §11 rollout as
  amended by Plan 4b decision 9 and its implemented review fixes.
- Produces: indexed import instructions and an as-is reference for the sole runtime format.

- [ ] **Step 1: Update the as-is pages.** Describe iCalendar fields and preservation,
  two-level families, date typing and validation, repeat encodings and examples, alert
  anchors and fallbacks, Today/Next 3 Days and counting, structural read-only reasons,
  family confirmation, current keys and config. Update sync, recovery, daemon startup,
  generation 6, cached-page handling and gateway pairing/state. Strip compatibility claims
  from README, package description, help, development handoff and examples. Replace the
  live compatibility and evidence guides with pointers to the import guide or reference
  index and their history. Keep `docs/reference/2do/` as observed history and remove the
  compatibility evidence quality gate from `mise run test`. Preserve the synthetic-data,
  commitlint and device-consent rules in `AGENTS.md`. Walk the README demo after replacing
  its type-conversion steps with adding subtasks.

- [ ] **Step 2: Write the operator sequence in `docs/import.md`.**
  1. Prepare an empty separate account and its exact calendar-home URL, fresh config,
     vdir and state. Preserve each prior binary and original config/state for rollback.
     Schedule the switch just after a completed daily digest, with time to finish the
     import, first destination sync and notifier restart before the next digest and
     within `catch_up_hours` from old notifier shutdown. Use the configured timezone
     and digest time. Prepare paths and config ahead of the pause.
  2. Let 2Do finish syncing and disconnect it. Stop the NAS gateway first and close every
     TUI. On **every** desktop and the NAS, drain queued writes and resolve pending
     operations or conflicts with the installed 0.7.x binary, let a final clean sync
     finish, and stop its daemon. Keep the old vdir, config and state together and
     leave the generated pairing unchanged. Upgrade the binary and run
     `tdo status --freeze-check --config <old-config>` on every stopped device.
     Require exit 0. Explain that this reads the generated pairing's URL and username
     alongside the recorded last success and pending-work checks. It does not start
     or contact a daemon. If evidence is missing or mismatched, go back to 0.7.x to
     fix the old config or pending work, sync the intended account and stop again.
     The importer checks the stopped import desktop itself. The operator confirms
     every other device.
  3. The user makes the old account read-only in Synology. With the new config selected
     on the import desktop, run
     `tdo import --snapshot <fresh-dir> --old-config <file> --dry-run`.
     It downloads and checks the frozen account, reports mapped names and losses allowed
     by the spec and discards its temporary snapshot. Review preserved read-only resources,
     expected differences and quarantine obligations. Explain how to accept the exact
     printed keys after deciding how to preserve those obligations. Run the same command
     without `--dry-run` and with any needed repeated
     `--accept-quarantine <key>` flags. An interrupted write resumes by rerunning that
     exact write command with the same paths, settings and keys. Document exits 0/1/2,
     byte-exact reconciliation, the create-only destination, the retained snapshot and
     quarantine, and the unfinished-import daemon fence.
  4. Finish the import before **both** deadlines. Apply the printed list/group/default
     mapping by hand. Start the new daemon on the import desktop and let first sync finish
     and the notifier catch up. Switch every other already-updated device to the new
     account and new vdir/state and apply the mapping before starting it. Finish in one
     sitting. Start the gateway with unchanged origin and gateway state, reload the
     phone app, and verify pairing, `tdo notify test` and one push as part of the user's
     separately authorized rollout. Fresh delivery history can cause catch-up duplicates.
  5. If either deadline is at risk, roll back early enough for the old notifier to deliver.
     Stop the new services, restore the previous binaries, configs and states, have the
     user restore write access to the old account, and restart the old daemons and gateway.
     New-account changes do not flow back. Retain the old account, snapshot, quarantine,
     state and binaries until the user chooses to remove them.

- [ ] **Step 3: Verify** `python3 tools/check_links.py`,
  `python3 -m unittest discover -s tools/tests -t .`, CLI help and the generated protocol.
  Read the new guide through once for a clean run, an interrupted upload and a missed
  deadline. Review every live doc hit for `2Do`, `Scheduled`, `--matrix` and `[writes]`
  for either an accurate migration/history context or removal.

- [ ] **Step 4: Commit.**

  ```bash
  git add -u -- README.md AGENTS.md docs mise.toml Cargo.toml tools contrib .github/workflows/image.yml
  git add docs/import.md
  git diff --cached --check
  git commit -m "docs(import): document the twydo format and account cutover"
  ```

### Task 7: prepare the breaking release and hold publication

**Files:**
- Release PR: `Cargo.toml`, `Cargo.lock`, `CHANGELOG.md`, `schema/released.openrpc.json`.
- Pipeline references: `release-plz.toml`, `.github/workflows/{release-plz,release,image}.yml`,
  `tools/refresh_released_schema.sh`, `.commitlintrc.json`.

**Interfaces:**
- Consumes: Tasks 1–6, green local and CI checks, the generation 6 schema, and the current
  release-plz workflow on `main`.
- Produces: the next minor release PR and a reproducible candidate revision/build with the
  embedded phone bundle. Publication is a separate authorized operation after §13.

- [ ] **Step 1: Verify integration.** Run `mise run lint`, `mise run test`,
  `mise run web-check` and `mise run web-e2e` with isolated synthetic inputs. Confirm the
  named DAV test really ran. Test commit messages with
  `npx --yes -p @commitlint/cli -p @commitlint/config-conventional commitlint --from=origin/main --to=HEAD`
  and pipe the integration PR title through the same command without the range flags.
  Use a breaking conventional title such as
  `feat(core)!: make the twydo task format the sole runtime format`. Rebase onto
  `main` as required by the roadmap. Check the actual merge/squash message keeps a breaking
  marker before the authorized integration to `main`.

- [ ] **Step 2: Hold the release PR.** Let release-plz prepare the workspace version and
  lockfile bump and refresh the released schema on the release branch. Verify the target
  is `0.8.0` on the current baseline, the package versions agree and the PR stays
  unmerged. Include a breaking changelog entry linking the migration guide and naming
  the separate account, freeze sequence, import requirement, removed gates and Scheduled
  view, generation 6 and rollback. Correct a generated version/changelog on the release
  PR if needed and verify it after any bot refresh. Do not tag from `own-model` or push
  a release tag to build a candidate.

  If a manual release-branch correction is needed and the release process permits it:

  ```bash
  git add Cargo.toml Cargo.lock CHANGELOG.md schema/released.openrpc.json
  git diff --cached --check
  git commit -m "chore(release): prepare the breaking twydo format release"
  ```

- [ ] **Step 3: Build the candidate locally** from the held release revision with
  `mise run web-build` and `cargo build --locked --release -p tdo`. Verify the embedded
  client and schema.
  Record candidate commit, version and artifact identity in the release PR. The user-approved
  §13 checklist is one bounded round on synthetic lists in the new account: exact
  round-trip of `DTSTART`/`DUE`, `X-TWYDO-*`, `RELATED=END` and each §7 rule encoding,
  and create, rename, recolour, preview deletion, delete and discover. Leave the PR held
  and present that checklist for separate approval. This plan performs no real-server,
  device or production check.

- [ ] **Step 4: Record the release condition.** Once the approved §13 round passes on the
  release candidate and release is authorized, the release owner merges the held PR and
  verifies release-plz's single version tag, cargo-dist artifacts and gateway image. A
  candidate change affecting checked behaviour invalidates that check. The production
  rollout requires its own authorization.

## Not in this plan

- Running §13, authorizing publication or operating the production migration, old account,
  phone or NAS. The held release is the implementation handoff.
- Removing the importer, its private oracle or the synthetic inputs. That happens together
  in a later release.
- Handling a server that rewrites uploaded bytes. Reconciliation refuses and reports the
  difference. No relaxed comparison or new dry-run/restart protocol.
- The parked `scan_pending` cache, duplicate-UID task-screen selection, extreme recurrence
  dates and broader parser changes outside the existing new-format contract.
