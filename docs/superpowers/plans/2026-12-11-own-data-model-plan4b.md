# Twydo's own data model: Plan 4b (the import transport)

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** `tdo import` copies a frozen 2Do-format account into a fresh account in Twydo's own
format: freeze check, snapshot download, the 4a engine, create-only uploads, reconcile, report and
printed list config. Rerunning the same command resumes an interrupted import (spec §11, as
amended on 2026-12-11).

**Architecture:** One process does everything. `tdo import` holds the **new** vdir's daemon lock
for the whole run, so no daemon, sync, client or notifier can run for the new account meanwhile. It
downloads the old account with Twydo's own CalDAV client (PROPFIND and GET only), runs
`import::plan_import` (Plan 4a), records the plan (payloads and target hrefs) under the new state
directory, then writes only to the server: `MKCALENDAR` on absent hrefs and `PUT If-None-Match: *`.
Every step is checked against the server before it is done, so a rerun skips what exists and stops
on anything unexpected. The local vdir stays empty; the first normal sync after cutover fills it. A
normal daemon start refuses while the import is unfinished.

**Tech Stack:** Rust (`twydo-core`, `twydo-daemon`, `tdo`, `twydo-testdav`), the existing `ureq`
DAV client in `lists::dav`, `sha2`, `serde_json`.

**Spec:** `docs/superpowers/specs/2026-12-09-own-data-model-design.md` §11 (amended: own CalDAV
download, a single process holding the new daemon lock, create-only server writes, local vdir
filled by the first normal sync, existing default calendar left alone). Plan 4a:
[2026-12-11-own-data-model-plan4a.md](2026-12-11-own-data-model-plan4a.md).

## Global Constraints

The roadmap's and earlier plans' constraints apply unchanged. In particular:
- **Single-use feature: keep it simple** (user, 2026-12-11). No import mode in the daemon, no
  job API, no journal writes, no vdirsyncer during the import. Prefer refusing with a clear
  message over handling a rare case.
- No personal data in the repository: synthetic titles, list names and dates only. Tests use
  `fixtures/` and `twydo-testdav` servers on 127.0.0.1. No test touches a real server.
- Commit messages pass commitlint: `type(scope): subject`, lowercase subject, no full stop,
  header ≤ 100 characters, body lines ≤ 100 characters. No agent attribution lines.
- Cargo target directory is never under `/tmp`. Tests that start a daemon isolate
  `XDG_CONFIG_HOME`, `XDG_STATE_HOME` and `TWYDO_SOCKET`.
- The import never writes the old config, old vdir, old state or the old account; it writes the
  snapshot directory, `<new vdir state>/import/` and the new account only.
- Known pre-existing failure, out of scope: `tdo --test cli sync::sync_prints_unshown_refusals_once`.

## Decisions (user, 2026-12-11: "keep it simple, it's a single-use feature")

1. Download with Twydo's own CalDAV client, not a vdirsyncer pull. No privilege check: the user
   makes the old account read-only (rollout); the download re-lists after fetching and refuses
   if any collection or etag changed.
2. Server writes are create-only, to hrefs Twydo chooses: collection `<home>/<new id>/` (built by
   the list client's target function), resource `<collection>/<file>` where `<file>` is the
   snapshot file name `r<n>.ics` of the source resource. A rerun classifies each target against
   the server: absent → create; present with the planned bytes (resources) or planned name
   (collections) → done; anything else → stop, naming it.
3. Reconcile is byte-exact. A server that rewrites uploaded bytes stops the import with the first
   differing line; that is handled after the §13 server check if it happens.
4. An existing collection in the new account (the default calendar) is left alone, must hold no
   VTODO resource, and is named in the report.
5. Colours are written as `#RRGGBB` (the list client's form); an alpha other than `FF` is dropped
   and named in the report.
6. A converted start-only repeating task whose projection only the legacy oracle refuses (the
   unsupported-anchor refusal) is listed, not blocking; any other one-sided refusal still blocks
   (carried from 4a).
7. **Fresh inputs only.** A fresh import always downloads into a snapshot directory that does not
   exist yet; an existing snapshot directory is accepted only to resume the record that names it.
   The old config must be `format = "legacy"`, the new one `format = "new"`, and the new vdir and
   its state must be unused (no collection directory, journal entry, queue item, conflict, sync
   or vdirsyncer status). A rerun refuses when the formats, the reminder settings, the old list
   preferences (a digest recorded in the plan) or either account binding changed. The checks
   that need no download (formats, unused new vdir and state, both `[sync]` tables) come before
   the freeze check and the download and refuse with exit 2. A snapshot is kept only when a
   `record.json` names it: an invocation that ends without a record (a dry run, a blocked plan,
   a crash before the record) removes the snapshot it downloaded itself, and the next run
   downloads again. A directory the invocation did not create is never removed.
8. **Exact account listing.** Each account is listed at exactly its bound calendar home (from the
   principal's `calendar-home-set`); a failed or ambiguous row, or an href outside the home,
   refuses. The new config's `[sync].url` must be that home (so the first normal sync discovers
   the imported calendars). Reconcile requires exactly the planned collections plus the recorded
   existing ones.
9. **The rollout must finish before the next daily digest** and within `catch_up_hours`
   (a digest is only considered for the current local day); otherwise roll back while the old
   notifier can still deliver it. This is an operational rule for the Plan 5 rollout docs.
10. Exit codes of `tdo import`: 0 done or clean dry run; 1 blocked (freeze, differences,
   unaccepted quarantine, server state not as planned, reconcile mismatch); 2 usage or I/O error.
   A normal `tdo daemon` start with an unfinished import exits 11. `--dry-run` with an
   unfinished record refuses (exit 2) and prints the plain rerun command; with a done record it
   says the import is done.

## Review Focus

1. **The process is killed between a server write and the next step**: a rerun finds the list or
   task already there with the planned content and continues; nothing is created twice. Task 4.
2. **The user starts the daemon (or a TUI starts it on demand) during the import**: it cannot,
   because `tdo import` holds the daemon lock; after a crash, the normal start refuses with exit
   11 until the import finishes. Tasks 4 and 5.
3. **The new account is the old account, or already holds tasks**: refused before any write.
   Task 3.
4. **This desktop's old daemon is still running, or stopped with an unsynced edit**: refused
   before the download. Task 2.
5. **Relative paths, or a snapshot directory inside a vdir**: paths are made absolute and
   overlapping directories are refused. Task 5.

---

## File structure

- `crates/twydo-testdav/src/lib.rs`: `PUT` with `If-None-Match: *`, flags (Task 1).
- `crates/twydo-core/src/sync/freeze.rs`: freeze facts; `crates/tdo/src/cli/sync.rs`:
  `tdo status --freeze-check` (Task 2).
- `crates/twydo-core/src/lists/dav.rs`: `Dav::principal`, `Collection::{components, put_new,
  get}`, `create` usable with a chosen href; `lists/engine.rs`: `create_target(home, id)` shared
  (Tasks 3–4).
- `crates/twydo-core/src/import/{account,download,destination,record,run}.rs` (Tasks 3–4).
- `crates/twydo-daemon/src/server/mod.rs`, `crates/twydo-daemon/src/lib.rs`: refuse a normal
  start during an import (Task 4).
- `crates/tdo/src/cli/import.rs`, `crates/tdo/src/main.rs` (Task 5).
- Tests: `crates/twydo-testdav/tests/put.rs`, `crates/twydo-core/tests/{freeze,import_download,
  import_run}.rs`, `crates/tdo/tests/import_cli.rs`.

---

### Task 1: the fake server accepts create-only uploads

**Files:** Modify `crates/twydo-testdav/src/lib.rs`; Test `crates/twydo-testdav/tests/put.rs`

**Interfaces:**
- Produces: route `PUT <collection>/<name>`: with `If-None-Match: *` answers 201 and an `ETag`
  when absent, 412 when present; refuses (403) without that header. Flags: `fail_put_once` (500
  after storing the body: the "server wrote, client lost the reply" case), `normalize_put` (stores
  the body with its `PRODID` line replaced by `PRODID:-//testdav//EN`). A depth-0 collection
  PROPFIND already reports `supported-calendar-component-set`; add flag `vevent_only:<id>`.
- Produces: `pub fn resources(root: &Path, collection: &str) -> Vec<(String, String)>` (name,
  body) for assertions. Existing tests are unchanged.

- [ ] **Step 1: Write the failing tests**

```rust
#[test] fn put_creates_once_and_refuses_an_existing_name() {} // 201 + etag, then 412
#[test] fn put_without_if_none_match_is_refused() {}           // 403, nothing stored
#[test] fn fail_put_once_stores_the_body_and_answers_500() {}
#[test] fn normalize_put_rewrites_prodid() {}
#[test] fn vevent_only_reports_vevent_components() {}
#[test] fn export_dir_writes_a_filesystem_layout() {}
```

- [ ] **Step 2:** `cargo test -p twydo-testdav --test put` — FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** `cargo test -p twydo-testdav && cargo test -p tdo --test lists` — PASS.
- Produces: `pub fn export_dir(root: &Path, into: &Path)` writing each collection as
  `<into>/<id>/<name>` plus `displayname`, the layout vdirsyncer's filesystem storage reads, so a
  test can run the first normal sync against what the import uploaded (Task 5).

- [ ] **Step 5: Commit** — `test(testdav): accept create-only uploads in the fake server`

---

### Task 2: freeze facts and `tdo status --freeze-check`

**Files:** Create `crates/twydo-core/src/sync/freeze.rs`; Modify `sync/mod.rs`,
`crates/twydo-daemon/src/protocol/methods.rs`, `server/publish.rs`, `crates/tdo/src/main.rs`,
`crates/tdo/src/cli/sync.rs`; Test `crates/twydo-core/tests/freeze.rs`, a case in
`crates/tdo/tests/cli.rs`

**Interfaces:**
- Produces: `pub struct FreezeFacts { pub queued: usize, pub unfinished: usize /* journal entries
  Prepared, or Applied and not synced */, pub conflicts: usize, pub list_operation: bool, pub
  collections_not_ok: Vec<String>, pub last_write: Option<DateTime<Utc>>, pub last_success:
  Option<DateTime<Utc>>, pub last_attempt_failed: bool, pub sync_errors: Vec<String> /*
  discovery or metadata */, pub sync_running: bool /* a recorded vdirsyncer child still alive */,
  pub unreadable: Vec<String> }` and `pub fn problems(&self) -> Vec<String>`: one line for each
  of anything queued or unreadable, unfinished, conflicting, an unfinished list operation, a
  local collection whose sync state is missing or not `Ok`, a discovery or metadata error, a
  running sync, no successful sync, `last_success < last_write`, a failed last attempt. Empty
  means frozen.
- `last_write` = the newest journal entry `created` (every Twydo write goes through the
  journal; file mtimes are not used, because a clean sync that downloads also touches files).
  Reads never create anything: use the non-creating journal and queue scans.
- Produces: `pub fn facts(cfg: &Config, state: &Path) -> io::Result<FreezeFacts>` (reads only)
  and `pub fn offline(cfg: &Config) -> io::Result<FreezeFacts>`: finds the existing per-vdir state
  (`existing_vdir_state`; none → error "no state for <vdir>; was a daemon ever run?"), opens the
  existing `daemon.lock` without creating it and takes it non-blocking (held → error "the daemon
  for <vdir> is still running; stop it first"), computes `facts`, releases.
- Produces: `StatusView.freeze: Option<FreezeView>` (the facts plus `running_job: bool`, which is
  a problem) and `tdo status --freeze-check`: connects without starting a daemon (absent → exit
  2), prints each problem, or `frozen: the last sync covers every write`; exit 0 frozen, 1 not.
  Plain `tdo status` is unchanged.

- [ ] **Step 1: Write the failing tests**

```rust
#[test] fn a_synced_idle_state_is_frozen() {}
#[test] fn an_unsynced_or_prepared_entry_is_not_frozen() {}
#[test] fn a_journal_entry_newer_than_the_last_success_is_not_frozen() {}
#[test] fn a_local_collection_missing_from_the_sync_states_is_not_frozen() {}
#[test] fn discovery_errors_and_unreadable_queue_items_are_named() {}
#[test] fn queue_conflicts_list_operation_and_failed_attempt_are_each_named() {}
#[test] fn offline_refuses_while_the_daemon_runs_and_creates_no_lock_file() {}
// tdo/tests/cli.rs
#[test] fn freeze_check_exits_one_and_names_the_pending_edit() {}
```

- [ ] **Step 2:** `cargo test -p twydo-core --test freeze` — FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** `cargo test -p twydo-core --test freeze && cargo test -p tdo --test cli freeze` — PASS.
- [ ] **Step 5: Commit** — `feat(sync): report whether a device is frozen for the import`

---

### Task 3: download the old account and inspect the new one

**Files:** Modify `crates/twydo-core/src/lists/dav.rs`, `import/snapshot.rs`, `import/mod.rs`;
Create `import/{account,download,destination}.rs`; Test `crates/twydo-core/tests/import_download.rs`

**Interfaces:**
- Produces in `dav.rs`: `Dav::principal(&self) -> Result<String, Refused>`;
  `Dav::list_home_exact(&self) -> Result<(String /*home*/, Vec<Listed>), Refused>`: the home from
  the principal's `calendar-home-set` (exactly one, successful), a depth-1 PROPFIND of it, every
  row with a 2xx propstat, unique, directly under the home, else `Refused`;
  `Collection::components(&self) -> Result<Option<Vec<String>>, Refused>` (`None` = no
  restriction); `Collection::properties_any(&self) -> Result<Properties, Refused>` (name and
  colour without requiring VTODO).
- Produces in `account.rs`: `pub struct Binding { pub url: String, pub username: String, pub
  principal: String /* absolute URL */, pub home: String /* absolute URL */ }`, `pub fn
  bind(sync: &SyncConfig) -> Result<Binding, ImportError>`, `pub fn different(old: &Binding, new:
  &Binding) -> Result<(), ImportError>` (refuses equal principals, and homes that are equal or
  where one is a prefix of the other).
- `SourceSnapshot` gains `binding: Binding`; `FORMAT` becomes 2 (unreleased). `load` uses
  `symlink_metadata` for every directory and file it visits and refuses any symlink.
- Produces in `download.rs`: `pub fn download(sync: &SyncConfig, dir: &Path) -> Result<String
  /*snapshot hash*/, ImportError>`: refuses an existing `dir`; downloads into a sibling
  `.<name>.partial` created exclusively (`create_dir`, an existing one refuses) and renames it to
  `dir` at the end, then fsyncs the parent; every directory created inside is fsynced with its
  parent. On failure it removes only the staging directory it created.
  Steps: `bind`; `list_home_exact`; keep collections whose `components` include VTODO or are
  `None`; refuse when none is left ("the old account lists no task calendars"); per collection
  `properties_any` and `capture`; build and `save` the snapshot; list again and refuse "the old
  account changed during the download" if the collection set or any href/etag differs.
- Produces in `destination.rs`: `pub struct Destination { pub binding: Binding, pub existing:
  Vec<(String /*id*/, String /*href*/)> }`, `pub fn inspect(sync: &SyncConfig) ->
  Result<Destination, ImportError>`: lists with `list_home_exact`; refuses when `[sync].url` is
  not the home, or any VTODO-capable collection holds a resource; records every collection.

- [ ] **Step 1: Write the failing tests** (two FakeDav servers; the old one filled from
  `fixtures/` synthetic lists)

```rust
#[test] fn download_captures_every_task_collection_byte_for_byte() {}
#[test] fn download_skips_vevent_only_calendars_and_refuses_an_empty_result() {}
#[test] fn download_refuses_an_existing_directory_and_leaves_none_after_a_failure() {}
#[test] fn download_refuses_when_an_etag_changes_during_the_download() {}
#[test] fn download_sends_only_propfind_and_get() {} // FakeDav calls log
#[test] fn a_failed_row_or_an_href_outside_the_home_refuses() {}
#[test] fn a_new_account_whose_url_is_not_its_home_is_refused() {}
#[test] fn snapshot_load_refuses_a_symlinked_collection_directory() {}
#[test] fn the_same_or_a_nested_account_is_refused() {}
#[test] fn a_new_account_with_a_task_is_refused_and_empty_calendars_are_recorded() {}
```

- [ ] **Step 2:** `cargo test -p twydo-core --test import_download` — FAIL.
- [ ] **Step 3:** Implement (update `tests/common/import.rs` for the snapshot format).
- [ ] **Step 4:** `cargo test -p twydo-core` — PASS.
- [ ] **Step 5: Commit** — `feat(core): download the frozen account and inspect the new one`

---

### Task 4: run the import (record, lists, uploads, reconcile)

**Files:** Create `crates/twydo-core/src/import/{record,run}.rs`; Modify `lists/dav.rs`,
`lists/engine.rs`, `import/mod.rs`, `import/compare.rs` (decision 6),
`crates/twydo-daemon/src/server/mod.rs`, `crates/twydo-daemon/src/lib.rs`, `crates/tdo/src/cli/daemon.rs`;
Test `crates/twydo-core/tests/import_run.rs`, a case in `crates/tdo/tests/daemon_process.rs`

**Interfaces:**
- Produces in `dav.rs`: `Collection::put_new(&self, name: &str, body: &str) -> Result<PutOutcome,
  Refused>` with `enum PutOutcome { Created, Exists }` (412 → `Exists`); `Collection::get(&self,
  name: &str) -> Result<Option<String>, Refused>`; `Collection::create` used with
  `create_target(home, id)`, now `pub(crate) fn create_target(home: &str, id: &str) -> String` in
  `engine.rs` and used by the list engine too.
- Produces in `record.rs`, under `dir = <new vdir state>/import/`:

```rust
pub struct ImportRecord {
    pub format: u32, pub snapshot_dir: PathBuf, pub snapshot_hash: String,
    pub old: Binding, pub new: Binding, pub existing: Vec<(String, String)>,
    pub now: DateTime<Utc>, pub accept: BTreeSet<String>,
    pub inputs_digest: String,           // formats, reminder settings, old list preferences
    pub lists: Vec<PlannedList>,          // old id, new id, href, name, colour, alpha_dropped
    pub resources: Vec<PlannedResource>,  // key, new list id, file name, sha256 of the payload
    pub report: String, pub config: String, // printed config with the new ids
    pub done: bool,
}
pub fn save(dir: &Path, rec: &ImportRecord, payloads: &[(String /*sha256*/, String)]) -> io::Result<()>;
pub fn load(dir: &Path) -> Result<Option<ImportRecord>, ImportError>; // verifies payload hashes
pub fn payload(dir: &Path, sha256: &str) -> Result<String, ImportError>;
pub fn mark_done(dir: &Path) -> io::Result<()>;
```

  Payloads are stored as `payloads/<sha256>.ics` and quarantined originals as
  `quarantine/<collection>/<file>`; every file is written temp, `fsync`, rename, then `fsync` of
  its directory, and every newly created directory is fsynced into its parent up to an existing
  ancestor; `record.json` is written last and `mark_done` replaces it atomically, so a record that
  exists is complete. An unreadable record or a missing payload is an error, never "no record". A
  payload that is not UTF-8 is refused (4a quarantines such bodies).
- Produces in `run.rs`: `pub struct RunInputs<'a> { pub old: &'a Config, pub new: &'a Config,
  pub snapshot: &'a Path, pub accept: BTreeSet<String>, pub dry_run: bool }`, `pub enum RunResult
  { Done { report: String, config: String }, Blocked { report: String, reasons: Vec<String> },
  DryRun { report: String, config: String } }` and `pub fn run(inputs: RunInputs) ->
  Result<RunResult, ImportError>`:
  The caller (Task 5) passes the new vdir's daemon lock, already held; `run` keeps it until
  return.
  1. If a record exists: `--dry-run` refuses; the snapshot hash, both live bindings and the
     inputs digest must match (else refuse "the import inputs changed"); if `done`, return
     `Done` with its report and config; else go to step 3.
  2. Plan (decision 7 checks first: formats, unused new vdir and state):
     `Destination::inspect(new)`, `different(snapshot.binding, dest.binding)`,
     `plan_import` (scratch `<dir>/scratch`), choose new list ids with `edit::new_uid()`, render
     the config. Blockers → `Blocked` (nothing saved). Dry run → `DryRun` with the config rendered
     by name (nothing saved). Else copy the quarantined originals and `save`.
  3. Lists, in record order: classify `href` on the server — absent → `MKCALENDAR` with name
     and colour; present with the planned name → done; else refuse "collection <href> exists
     and is not the one this import created". Each recorded href must equal
     `create_target(live home, new id)`.
  4. Resources, in record order: `put_new`; `Exists` → `get` and compare with the payload: equal
     → done, different → refuse "<href> on the server differs from the import's". A transport
     error stops the run (rerun resumes).
  5. Reconcile: `list_home_exact` must show exactly the planned and existing collections;
     `capture` each; each planned resource present
     once at its href with exactly the payload bytes; planned collections hold nothing else;
     `existing` collections hold no VTODO resource; names equal. Mismatch → `Blocked` with the
     first differing line per resource.
  6. `mark_done`; return `Done`.
- Test hook: env `TWYDO_TEST_IMPORT_ABORT=<n>` aborts the process after the n-th server write
  (`std::process::abort`), read only in `debug_assertions` builds; exercised by Task 5 through
  the `tdo` binary.
- Daemon: right after taking its daemon lock, `Daemon::start` loads `import::record::load` for
  its vdir state; a record that is not `done` → `StartError::Import("an import into this vdir is
  unfinished; rerun tdo import")`, which `tdo daemon` maps to exit 11 (`EXIT_IMPORT_UNFINISHED`).
- Decision 6 in `compare.rs`: today the legacy refusal (`completing a repeat without a due date
  is not verified`, `edit/complete.rs`) is replaced by the dates-only fallback's "no due date"
  before the decision. Carry the original legacy refusal to the `Err(old), Ok(new)` branch;
  non-blocking only for that refusal on a converted start-only repeating task. Update the
  existing assertion in `tests/import_compare.rs` (the start-only case) and keep a case where a
  different one-sided refusal still blocks.

- [ ] **Step 1: Write the failing tests** (two FakeDav servers, a snapshot downloaded in Task 3's
  way, new config `format = "new"` pointing at the second server)

```rust
#[test] fn an_import_creates_every_list_and_uploads_every_payload_once() {
    // new server: one collection per old list with its name; resources() equal the payloads;
    // record done; the new vdir is still empty
}
#[test] fn a_blocked_plan_or_a_dry_run_writes_nothing() {} // no record, no server calls but PROPFIND/GET
#[test] fn a_lost_put_reply_is_found_equal_on_the_rerun() {} // fail_put_once
#[test] fn a_different_body_at_a_planned_href_stops_the_import() {}
#[test] fn a_rewritten_body_fails_the_reconcile_with_the_line() {} // normalize_put
#[test] fn changed_inputs_on_a_rerun_are_refused() {} // snapshot, binding, format, settings
#[test] fn a_dry_run_with_an_unfinished_record_refuses_and_writes_nothing() {}
#[test] fn a_used_new_state_or_a_legacy_new_config_is_refused() {}
#[test] fn an_unexpected_collection_fails_the_reconcile() {}
#[test] fn quarantined_originals_are_archived_and_never_uploaded() {}
#[test] fn an_unreadable_record_is_an_error_not_a_fresh_import() {}
#[test] fn a_running_daemon_for_the_new_vdir_refuses_the_import() {}
#[test] fn a_start_only_repeat_refused_only_by_legacy_is_listed_not_blocking() {}
// tdo/tests/daemon_process.rs
#[test] fn tdo_daemon_exits_11_while_an_import_is_unfinished() {}
```

- [ ] **Step 2:** `cargo test -p twydo-core --test import_run` — FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** `cargo test -p twydo-core && cargo test -p twydo-daemon && cargo test -p tdo --test daemon_process` — PASS.
- [ ] **Step 5: Commit** — `feat(core): run the import with create-only server writes`

---

### Task 5: `tdo import` and the end-to-end check

**Files:** Create `crates/tdo/src/cli/import.rs`; Modify `crates/tdo/src/main.rs`; Test
`crates/tdo/tests/import_cli.rs`

**Interfaces:**
- Produces: `tdo import --snapshot <dir> --old-config <path> [--accept-quarantine <key>…]
  [--dry-run]`:
  1. Make paths absolute and canonical (a missing path through its nearest existing ancestor);
     load the old config and the new one; refuse (exit 2) when any two of the snapshot dir and its
     staging dir, the old vdir, the new vdir, the old per-vdir state, the new per-vdir state and
     the old config file are equal or nested.
  2. Take the new vdir's daemon lock (bind the new state; held → "a daemon is running for the
     new vdir; stop it first", exit 2) and hold it to the end.
  3. If no record exists: the snapshot dir must not exist (decision 7); the format, unused-new-
     vdir/state and `[sync]` checks (exit 2); `freeze::offline(old)` (problems → print, exit 1),
     keeping the old daemon lock until the download ends; `download(old [sync], dir)`. A dry run
     does the same, and when the invocation ends without a `record.json` the snapshot it
     downloaded is removed (a dry run keeps no snapshot).
  4. `import::run::run`; print the report, then the blockers or the config. Exit per decision 10.
- The config and state work lives in core (`import::run`, `freeze`); `cli/import.rs` gets the
  same narrow exception in `tests/no_direct_reads.rs` that other offline commands have, and is
  declared in `cli/mod.rs`.
- The printed config says where it goes: `default_list` at the top level of the new config, the
  `[lists."…"]` and `[[groups]]` tables after it; then start the daemon.

- [ ] **Step 1: Write the failing tests** (real `tdo` binary, two FakeDav servers)

```rust
#[test] fn dry_run_downloads_and_prints_the_report_and_named_config() {}
#[test] fn dry_run_exits_one_on_an_unaccepted_quarantine_and_the_printed_key_accepts_it() {}
#[test] fn a_running_old_daemon_fails_the_freeze_check() {}
#[test] fn relative_paths_work_and_a_snapshot_inside_a_vdir_is_refused() {}
#[test] fn a_kill_after_each_server_write_resumes_without_duplicates() {
    // for n in 1..=writes: tdo import with TWYDO_TEST_IMPORT_ABORT=n, then a plain rerun;
    // the new server ends with exactly the planned collections and resources
}
#[test] fn import_leaves_the_old_side_untouched_and_a_normal_start_is_allowed() {
    // old config, vdir and state trees hash the same as before; FakeDav log of the old server
    // holds only PROPFIND and GET; tdo daemon starts (not 11) after the printed config is merged
}
#[test] fn the_first_normal_sync_reads_the_imported_tasks_and_reminders() {
    // require_vdirsyncer!(); export_dir of the new server, TWYDO_TEST_REMOTE_DIR at it, printed
    // config merged and loaded; tdo sync fills the empty vdir; views.get shows a fixture task in
    // its list and the notifier plan holds its reminder
}
```

- [ ] **Step 2:** `cargo test -p tdo --test import_cli` — FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** `cargo test --workspace` and `cargo clippy --workspace --all-targets -- -D warnings`
  — PASS except the known `sync_prints_unshown_refusals_once`.
- [ ] **Step 5: Commit** — `feat(cli): add tdo import`

---

## Not in this plan

- Docs for `tdo import`, `tdo status --freeze-check` and the rollout: Plan 5.
- The §13 server check and any run against the real server: needs the user's approval.
- Checking that the user applied the printed config before the first normal start; handling a
  server that rewrites uploaded bytes (decision 3).
- The digest/catch-up timing (decision 9) is an operational rule written into the Plan 5 rollout.
