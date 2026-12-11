# Twydo's own data model: Plan 4b (the import transport)

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** `tdo import` moves a frozen 2Do-format account into a fresh account in Twydo's own
format, end to end and resumable: freeze check, snapshot download, a daemon in import mode,
list creation, journalled writes, upload, reconcile against a fresh download, report and
printed list config, and the cutover to a normal daemon (spec §11 steps 1–8, freeze, rollout
and rollback).

**Architecture:** The offline engine of Plan 4a (`import::plan_import`) decides every byte. This
plan adds the transport around it. The CLI downloads the snapshot over a read-only DAV
interface and checks the freeze of this desktop's old daemon offline. A daemon started with
`tdo daemon --import` is fenced (no ordinary clients, no notifier, no scheduler) and runs one
`import.run` job. The job freezes its inputs in an immutable plan under the new state directory,
then advances a durable progress record through `Lists → Written → Uploaded → Reconciled`. A
later normal start checks that the applied list config matches the printed one before it
records `Done` and lets the notifier run. Every stage can be resumed from the record after a
crash, and every uncertain step is classified against recorded intent before it is repeated.

**Tech Stack:** Rust (`twydo-core`, `twydo-daemon`, `tdo`, `twydo-testdav`), `ureq` (the
existing DAV client), `sha2`, `serde_json`, `toml`; vdirsyncer for uploads.

**Spec:** `docs/superpowers/specs/2026-12-09-own-data-model-design.md` (§11 whole, §10, §8
catch-up). Plan 4a: [2026-12-11-own-data-model-plan4a.md](2026-12-11-own-data-model-plan4a.md)
(its "Plan 4b input" section is this plan's requirement list; every item is answered below).
Roadmap: [2026-12-10-own-data-model.md](2026-12-10-own-data-model.md).

## Global Constraints

The roadmap's and earlier plans' constraints apply unchanged. In particular:
- No personal data in the repository: synthetic titles, list names and dates only. Tests use
  the synthetic fixtures under `fixtures/` and fake servers on 127.0.0.1 (`twydo-testdav`).
  No test touches a real server, the NAS, production 2Do or a phone.
- Commit messages pass commitlint: `type(scope): subject`, lowercase subject, no full stop,
  header ≤ 100 characters, body lines ≤ 100 characters. No agent attribution lines.
- Cargo target directory is never under `/tmp`.
- Tests that start a daemon isolate `XDG_CONFIG_HOME`, `XDG_STATE_HOME` and `TWYDO_SOCKET` and
  stop only their own daemon.
- Legacy behaviour is unchanged: every existing suite passes. The import never writes the old
  config, the old vdir or the old state directory (proven by a tree hash in Task 9).
- No external tools in tests beyond what CI already installs: no `curl`; real vdirsyncer only
  behind the `require_vdirsyncer!()` skip, as `sync_e2e.rs` does.
- The import reaches 2Do semantics only through `twydo_core::legacy` (Plan 4a boundary test).
- Known pre-existing failure, out of scope: `tdo --test cli sync::sync_prints_unshown_refusals_once`.

## Calls made in this plan (for the user's review)

1. **DAV capture instead of a vdirsyncer pull (needs the user's approval; spec §11 "Snapshot
   from the server").** The snapshot is downloaded with Twydo's own DAV client
   (`lists::dav`, the code that already backs list backups): PROPFIND listings and
   etag-checked GETs, nothing else. It records hrefs and etags exactly, can prove the listing is
   complete and can ask the server for the account's privileges, none of which a vdirsyncer
   pull reports. If the user refuses, Task 3 is replaced by a vdirsyncer pull into a temporary
   vdir followed by the same completeness check through `Dav::list_home_raw`.
2. **Read-only proof, with an attestation flag (needs the user's approval).** The source counts
   as read-only when every collection's `current-user-privilege-set` holds `read` and none of
   `write`, `write-content`, `write-properties`, `bind`, `unbind` or `all`. If the server does
   not return the property, the download refuses unless `--source-read-only` is given; the
   snapshot then records `attested` instead of `verified` and the report says so. Synology's
   answer is unknown until the §13 server check.
3. **Import mode is a daemon flag plus a durable record.** `tdo daemon --import` admits a fresh
   import (empty new vdir and state) or resumes the one recorded under
   `<vdir-state>/import/`. A normal start with an unfinished import refuses with exit code 11.
   A normal start after `Reconciled` is the cutover (call 9). The CLI never starts an import
   daemon on demand: the user starts it (`tdo daemon --import --detach`), and `tdo import`
   refuses with that instruction when none answers.
4. **The plan is immutable and holds the payloads.** Before the first mutation the job writes
   `import/plan.json` and `import/payloads/<sha256>.ics`: format, plan id, snapshot hash,
   both account bindings, the old config's hash and effective settings, the freeze clock
   (`now`), the accepted keys, the old→new list map with intended hrefs, names and colours,
   every destination path with its payload hash and class, quarantine paths and hashes, the
   report text and the printed config. A resume loads it and refuses if any input it names has
   changed; nothing is recomputed. Every file is written as temp, `fsync`, rename, `fsync` of the
   parent.
5. **Writes are batched journal entries with stable request ids.** Each list's payloads are
   committed in batches of at most 200 files, one journal entry per batch, through the
   daemon's `Writer` (`kind = "import"`, `storage = New`, `before = None`). The request id
   `import:<plan id>:<new list id>:<batch>` makes a replay find the applied entry instead of
   writing twice. This keeps the commit cost (a recovery check and a vdir scan per commit)
   linear in the number of batches.
6. **Uploads are ordinary vdirsyncer syncs of the whole pair.** vdirsyncer cannot sync a
   chosen subset of collections; the new account holds only the lists the import created plus
   collections that already existed and were verified empty at admission. A resource the
   server already holds with the same bytes and no vdirsyncer status is adopted by vdirsyncer
   as equal (regression test against real vdirsyncer); a different body is a conflict, recorded
   by the conflict hook and never resolved by the import. Foreign resources are therefore never
   overwritten; any conflict leaves the import unfinished.
7. **Remote identity is the UID, not a predicted href.** vdirsyncer chooses the remote href of
   an uploaded file. The plan records the local path, UID and payload hash; upload receipts
   record the href the reconcile actually finds. Each planned UID must appear exactly once in
   the new account, in its intended collection.
8. **Pre-existing collections in the new account are never adopted.** An empty collection the
   new account already has (Synology's default calendar) is recorded by href at admission, left
   alone, and must still be empty at reconcile. It appears as an empty list after the import;
   the report names it so the user can delete it. Every old list gets a new collection whose id
   Twydo chooses (`edit::new_uid()`), as the list client does. (Spec §11 step 5 allows reuse
   only under a condition; this plan never reuses.)
9. **Cutover is checked, not trusted.** After `Reconciled` the import daemon stays fenced. The
   user applies the printed config and restarts the daemon normally; that start compares the
   live `[lists]`, `[[groups]]` and `default_list` with the plan's printed config, records
   `Done` and only then starts the notifier. A mismatch refuses the start (exit 11) and names
   the first differing key. The freeze clock is the plan's `now`; reminders between it and the
   restart are delivered by the normal catch-up.
10. **Colours lose alpha.** The list client writes `#RRGGBB`. An old colour with an alpha other
    than `FF` is written without it and listed in the report under "colours normalised".
11. **Server normalisation needs explicit acceptance.** The reconcile compares downloaded bytes
    with the persisted payload exactly. Any difference is reported with the differing lines and
    keeps the import unfinished; `--accept-normalized <new key>…` on a later `--resume` accepts
    named resources only when the difference is confined to `PRODID`, `DTSTAMP`, line folding
    and line endings (the server check of §13 will tell what Synology rewrites). Anything else
    cannot be accepted.
12. **A repeat that only 2Do could not project is listed, not blocking** (carried from 4a): when
    the legacy oracle refuses a converted start-only repeating task and the new rules project
    it, the `NotRun` is informational, because there is no legacy behaviour to preserve.
13. **Exit codes.** `tdo import`: 0 done (or a clean dry run), 1 blocked (unexpected
    differences, unaccepted quarantine, a freeze not clean, reconcile mismatches), 2 usage or
    internal error, 3 interrupted (resume with `--resume`). `tdo daemon`: 11 when a normal start
    meets an unfinished import or a cutover mismatch.
14. **Dry run.** `--dry-run` needs no daemon. It may download the snapshot (the only artifact it
    leaves), runs the offline freeze check, inspects the new account read-only, runs
    `plan_import` with a scratch directory beside the snapshot (removed afterwards), and prints
    the report and the config with lists named. `--dry-run --resume` is a usage error.

## Review Focus

1. **A crash between a remote side effect and its record** (MKCALENDAR done, record not
   written; journal entry applied, reply lost; sync uploaded, receipt not written): resume
   classifies the actual state and continues without a duplicate list or task. Tests in Tasks
   6, 7 and 9 put a crash hook inside each window.
2. **The user starts the daemon normally in the middle of an import** (an on-demand start by a
   TUI or the gateway): the start refuses with exit 11, writes nothing, and the import resumes
   later. Test in Task 5.
3. **The new account is not empty or overlaps the old one** (same server and home, or the
   user's own old account pasted into the new config): admission refuses before anything is
   written. Test in Task 3.
4. **The old desktop's daemon is still running, or stopped with an unsynced edit**: the freeze
   check refuses and names the fact. Test in Task 2.
5. **Relative paths given to `tdo import` while the daemon runs detached in `/`**: the CLI
   sends absolute, canonical paths, and refuses overlapping snapshot, old and new directories.
   Test in Task 8.

---

## File structure

- `crates/twydo-testdav/`: PUT, resource DELETE, `current-user-privilege-set`, new flags;
  `src/bin/testdav-sync.rs`, a status-aware sync helper the fake vdirsyncer calls (Task 1).
- `crates/twydo-core/src/sync/freeze.rs`: freeze facts (Task 2).
- `crates/twydo-core/src/lists/dav.rs`: `Collection::{privileges, components}`, `ReadDav`
  (Task 3).
- `crates/twydo-core/src/import/account.rs` (bindings, overlap), `download.rs` (snapshot
  download), `destination.rs` (new-account inspection) (Task 3).
- `crates/twydo-core/src/import/record.rs`: `ImportPlan`, `Progress`, durable file helpers
  (Task 4).
- `crates/twydo-core/src/store/journal.rs`: `Entry::imported` (Task 4).
- `crates/twydo-daemon/src/server/import.rs`: admission, fence, cutover check (Task 5), the
  job (Tasks 6–7). `protocol/jobs.rs`, `protocol/methods.rs`, `schema.rs`, `server/mod.rs`,
  `server/dispatch.rs`, `server/lane.rs`, `lib.rs`.
- `crates/tdo/src/cli/import.rs`, `cli/daemon.rs`, `cli/sync.rs` (`--freeze-check`),
  `main.rs` (Tasks 2, 5, 8).
- Tests: `crates/twydo-core/tests/{freeze,import_download,import_record}.rs`,
  `crates/twydo-daemon/tests/import_{mode,job}.rs`, `crates/tdo/tests/import_cli.rs`,
  `crates/tdo/tests/import_e2e.rs`, a case in `crates/tdo/tests/sync_e2e.rs`.

---

### Task 1: test servers that accept uploads

**Files:**
- Modify: `crates/twydo-testdav/src/lib.rs`
- Create: `crates/twydo-testdav/src/bin/testdav-sync.rs`
- Test: `crates/twydo-testdav/tests/upload.rs`

**Interfaces:**
- Produces: FakeDav routes `PUT <collection>/<name>` (honours `If-None-Match: *` and
  `If-Match`, answers 201/204 with an etag, 412 on a failed precondition), `DELETE
  <collection>/<name>`, and `current-user-privilege-set` in a depth-0 PROPFIND of a collection
  (`read`, `write`, `write-content`, `bind`, `unbind`). New flags: `read_only` (privileges hold
  only `read`; PUT, DELETE, MKCALENDAR and PROPPATCH answer 403), `no_privileges` (the property
  is answered 404 in its propstat), `normalize_put` (the stored body has `PRODID` replaced by
  `PRODID:-//testdav//EN`), `vevent_only:<collection>` (the collection's
  supported-calendar-component-set is VEVENT only).
- Produces: `twydo_testdav::resources(root, collection) -> Vec<(String /*name*/, String
  /*body*/)>` for assertions.
- Produces: the binary `testdav-sync`, `testdav-sync <vdirsyncer config path>`: reads the
  `[storage twydo_remote]` `url` and the `[storage twydo_local]` `path` and `status_path` from
  the config and syncs over plain HTTP (a small client on `TcpStream`, no `curl`). For each
  file `<coll>/<ident>.ics` on either side: present on one side with no status → copied
  (PUT with `If-None-Match: *`, or written locally) and recorded in
  `<status_path>/testdav-sync.json`; present on both with equal bytes and no status →
  recorded; present on both with different bytes and no status → `error: conflict <coll>/<ident>`
  on stderr and exit 1; a remote collection missing locally gets its directory with
  `displayname`. Deletions are out of scope: a status entry with a missing side exits 1.
- Produces: `fake_vdirsyncer(root)` gains `sync` behaviour when the environment variable
  `TESTDAV_SYNC` is `upload`: it runs `testdav-sync "$VDIRSYNCER_CONFIG"` (path to the binary
  baked in at generation, from `env!("CARGO_BIN_EXE_testdav-sync")` in a build of the test
  crate, or passed as `fake_vdirsyncer_with(root, sync_bin)`). Without it, `sync` keeps today's
  log-only behaviour, so existing tests are unchanged.

- [ ] **Step 1: Write the failing tests**

```rust
#[test] fn put_creates_and_honours_preconditions() {
    // PUT If-None-Match:* → 201 and etag; second identical PUT If-None-Match:* → 412;
    // PUT If-Match:<old etag> after a change → 412.
}
#[test] fn read_only_flag_reports_read_privilege_and_refuses_writes() {}
#[test] fn no_privileges_flag_answers_the_property_404() {}
#[test] fn normalize_put_rewrites_prodid() {}
#[test] fn sync_helper_uploads_new_local_files_and_records_status() {}
#[test] fn sync_helper_adopts_equal_bodies_without_status() {}
#[test] fn sync_helper_refuses_differing_bodies_without_status() {
    // exit code 1, stderr contains "error: conflict c1/t1", remote body unchanged
}
#[test] fn sync_helper_reads_the_endpoint_from_the_config() {
    // two FakeDav instances; the config names the second; only the second receives the PUT
}
```

- [ ] **Step 2: Run them to see them fail**

Run: `cargo test -p twydo-testdav --test upload`
Expected: FAIL (routes, flags and binary missing).

- [ ] **Step 3: Implement the routes, flags, `resources` and `testdav-sync`**

- [ ] **Step 4: Run the tests and the existing suites that use FakeDav**

Run: `cargo test -p twydo-testdav && cargo test -p tdo --test lists && cargo test -p twydo-core --test lists_dav`
Expected: PASS.

- [ ] **Step 5: Commit** — `test(testdav): accept uploads and report privileges in the fake server`

---

### Task 2: freeze facts and `tdo status --freeze-check`

**Files:**
- Create: `crates/twydo-core/src/sync/freeze.rs`
- Modify: `crates/twydo-core/src/sync/mod.rs`, `crates/twydo-core/src/store/mod.rs`
  (`DAEMON_LOCK_FILE = "daemon.lock"`, used by `twydo-daemon/src/paths.rs` too),
  `crates/twydo-daemon/src/protocol/methods.rs` (`StatusView.freeze: Option<FreezeView>`),
  `crates/twydo-daemon/src/server/publish.rs`, `crates/tdo/src/main.rs`,
  `crates/tdo/src/cli/sync.rs`
- Test: `crates/twydo-core/tests/freeze.rs`, a case in `crates/tdo/tests/cli.rs`

**Interfaces:**
- Produces: `pub struct FreezeFacts { pub queued: usize, pub unfinished: usize /* Prepared or
  Applied-unsynced journal entries */, pub conflicts: usize, pub list_operation: Option<String>,
  pub collections_not_ok: Vec<String>, pub discovery_error: Option<String>, pub last_write:
  Option<DateTime<Utc>>, pub last_success: Option<DateTime<Utc>>, pub last_attempt_failed:
  bool, pub sync_configured: bool }` and `impl FreezeFacts { pub fn problems(&self) ->
  Vec<String> }` (empty = frozen).
- Produces: `pub fn facts(cfg: &Config, state: &Path) -> io::Result<FreezeFacts>` (reads only;
  the caller holds whatever lock it needs) and `pub fn offline(cfg: &Config) ->
  io::Result<FreezeFacts>`, which resolves `existing_vdir_state(cfg.state_dir(), cfg.vdir)`,
  takes `<state>/daemon.lock` non-blocking (refusing with "a daemon is still running for
  <vdir>" when held), computes `facts` and releases the lock.
- `last_write` is the newest of: every journal entry's `created`, and the newest modification
  time of any file under the vdir. `problems` names each of: anything queued, unfinished,
  conflicting, an active list operation, a collection not `Ok`, a discovery error, no
  `last_success`, `last_success < last_write`, a failed last attempt, sync not configured.
- Produces: `StatusView.freeze` (the daemon adds `running_job: bool` from its runner to the
  same facts; a running job is a problem), and `tdo status --freeze-check`: prints each
  problem on its own line, or `frozen: last sync <time> covers every write`, and exits 0 when
  frozen, 1 otherwise, 2 when the daemon is unreachable.

- [ ] **Step 1: Write the failing tests**

```rust
#[test] fn a_synced_idle_state_is_frozen() {}
#[test] fn an_applied_unsynced_entry_is_not_frozen() {}
#[test] fn a_prepared_entry_is_not_frozen() {}
#[test] fn a_write_after_the_last_success_is_not_frozen_even_with_an_empty_journal() {
    // journal pruned; a vdir file's mtime is after status.last_success
}
#[test] fn a_failed_last_attempt_conflicts_queue_and_list_operation_are_each_named() {}
#[test] fn offline_refuses_while_the_daemon_lock_is_held() {}
// tdo/tests/cli.rs
#[test] fn freeze_check_exits_one_and_names_the_pending_edit() {}
```

- [ ] **Step 2: Run them to see them fail** — `cargo test -p twydo-core --test freeze`
- [ ] **Step 3: Implement `freeze.rs`, the status field and the CLI flag**
- [ ] **Step 4: Run** `cargo test -p twydo-core --test freeze && cargo test -p tdo --test cli freeze`
  Expected: PASS.
- [ ] **Step 5: Commit** — `feat(sync): report whether a device is frozen for the import`

---

### Task 3: account bindings, the snapshot download, the destination check

**Files:**
- Modify: `crates/twydo-core/src/lists/dav.rs`, `crates/twydo-core/src/import/snapshot.rs`,
  `crates/twydo-core/src/import/mod.rs`
- Create: `crates/twydo-core/src/import/{account,download,destination}.rs`
- Test: `crates/twydo-core/tests/import_download.rs`

**Interfaces:**
- Produces in `dav.rs`: `Collection::privileges(&self) -> Result<Option<Vec<String>>, Refused>`
  (`None` when the property is not returned), `Collection::components(&self) ->
  Result<Option<Vec<String>>, Refused>` (`None` = no restriction), `Dav::principal(&self) ->
  Result<String, Refused>`, and `pub struct ReadDav(Dav)` exposing only `home`, `principal`,
  `list_home_raw`, `collection(..).{read_properties_any, components, privileges, capture}`
  — no method of `ReadDav` can send anything but PROPFIND and GET. `read_properties_any`
  returns name and colour without requiring VTODO.
- Produces in `account.rs`: `pub struct Binding { pub url: String, pub username: String, pub
  principal: String, pub home: String }`, `pub fn bind(sync: &SyncConfig) -> Result<Binding,
  ImportError>` and `pub fn disjoint(a: &Binding, b: &Binding) -> Result<(), ImportError>`
  (refuses equal principals, and homes that are equal or where one is a path prefix of the
  other on the same origin).
- Produces in `snapshot.rs`: `SourceSnapshot` gains `binding: Binding` and `read_only:
  ReadOnly { Verified, Attested }`; `FORMAT` becomes 2 (unreleased). `load` refuses any
  symlink, including a symlinked directory, using `symlink_metadata` for every path it visits.
- Produces in `download.rs`: `pub fn download(sync: &SyncConfig, dir: &Path, attest: bool) ->
  Result<String /*snapshot hash*/, ImportError>`. It refuses if `dir` exists. It downloads into
  a sibling `.<name>.partial-<random>` directory, then renames it to `dir` and fsyncs the
  parent. Steps: `bind`; `list_home_raw`; refuse an empty listing ("the source account lists
  no calendars"); keep collections whose `components` include VTODO or are unrestricted; for
  each, `privileges` (call 2); `read_properties_any` and `capture`; build `SourceSnapshot`
  with collection ids from the listing and resource bodies from the capture; re-list after
  the captures and refuse if the collection set or any etag changed. Resources larger than the
  capture limit, or a capture refusal, abort the download with the DAV refusal's wording.
- Produces in `destination.rs`: `pub struct Destination { pub binding: Binding, pub existing:
  Vec<(String /*id*/, String /*href*/)> }` and `pub fn inspect(sync: &SyncConfig) ->
  Result<Destination, ImportError>`: refuses when any VTODO-capable collection holds a
  resource; records every collection by href.

- [ ] **Step 1: Write the failing tests** (two FakeDav instances: `old` with the `fixtures/`
  synthetic lists added through `add_collection`/`add_resource`, `new` empty)

```rust
#[test] fn download_captures_every_vtodo_collection_byte_for_byte() {
    // every fixture resource body equals its snapshot body; hrefs and etags recorded
}
#[test] fn download_skips_vevent_only_calendars() {}
#[test] fn download_refuses_an_empty_listing() {}
#[test] fn download_refuses_a_writable_source() {}
#[test] fn download_without_privileges_needs_the_attestation() {
    // no_privileges: Err without attest; Ok and ReadOnly::Attested with attest
}
#[test] fn download_leaves_no_directory_after_a_failure_and_refuses_an_existing_one() {}
#[test] fn download_refuses_when_the_listing_changes_during_capture() {}
#[test] fn snapshot_load_refuses_a_symlinked_collection_directory() {}
#[test] fn bindings_on_the_same_home_or_nested_homes_are_refused() {}
#[test] fn destination_with_a_task_is_refused_and_empty_collections_are_recorded() {}
#[test] fn read_dav_sends_only_propfind_and_get() {
    // FakeDav calls log after download and inspect holds no PUT, DELETE, MKCALENDAR, PROPPATCH
}
```

- [ ] **Step 2: Run them to see them fail** — `cargo test -p twydo-core --test import_download`
- [ ] **Step 3: Implement**
- [ ] **Step 4: Run** `cargo test -p twydo-core` — Expected: PASS (the snapshot format change
  updates the 4a helpers in `tests/common/import.rs`).
- [ ] **Step 5: Commit** — `feat(core): download the frozen account over a read-only dav interface`

---

### Task 4: the immutable plan and the progress record

**Files:**
- Create: `crates/twydo-core/src/import/record.rs`
- Modify: `crates/twydo-core/src/import/mod.rs`, `crates/twydo-core/src/import/compare.rs`
  (call 12), `crates/twydo-core/src/store/journal.rs`
- Test: `crates/twydo-core/tests/import_record.rs`

**Interfaces:**
- Consumes: `plan_import`, `Outcome`, `Outcome::blocking`, `ListConfig::render`,
  `SourceSnapshot::load`, `Destination`, `Binding`, `FreezeFacts`.
- Produces:

```rust
pub const RECORD_FORMAT: u32 = 1;
pub struct ImportPlan {
    pub format: u32, pub id: String /* 16 hex of the plan hash */,
    pub snapshot_dir: PathBuf, pub snapshot_hash: String,
    pub source: Binding, pub destination: Binding, pub existing: Vec<(String, String)>,
    pub old_config_hash: String, pub old_state: PathBuf, pub vdir: PathBuf,
    pub now: DateTime<Utc> /* the freeze clock */, pub accept: BTreeSet<String>,
    pub lists: Vec<PlannedList>, pub resources: Vec<PlannedResource>,
    pub quarantine: Vec<(String /*key*/, String /*file*/, String /*sha256*/)>,
    pub report: String, pub config: String /* rendered with new ids */,
}
pub struct PlannedList { pub old: String, pub new: String, pub href: String,
    pub name: String, pub color: Option<(u8, u8, u8)>, pub alpha_dropped: bool }
pub struct PlannedResource { pub key: String /* ResourceKey display */, pub path: String
    /* "<new id>/<file>.ics" */, pub uid: String, pub sha256: String, pub read_only: bool }
pub enum Stage { Planned, Lists, Written, Uploaded, Reconciled, Done }
pub struct Progress { pub format: u32, pub plan_id: String, pub stage: Stage,
    pub list_ops: BTreeMap<String /*new id*/, String /*operation id*/>,
    pub batches: Vec<String /* applied request ids */>,
    pub receipts: BTreeMap<String /*uid*/, String /*remote href*/>,
    pub mismatches: Vec<String>, pub accepted_normalized: BTreeSet<String> }
pub fn build(outcome: &Outcome, inputs: &PlanInputs) -> Result<(ImportPlan, Vec<(String, Vec<u8>)> /*payload files*/), ImportError>;
pub fn save_plan(dir: &Path, plan: &ImportPlan, payloads: &[(String, Vec<u8>)]) -> io::Result<()>;
pub fn load_plan(dir: &Path) -> Result<ImportPlan, ImportError>; // verifies every payload hash
pub fn payload(dir: &Path, sha256: &str) -> Result<String, ImportError>; // UTF-8 or Refused
pub fn save_progress(dir: &Path, p: &Progress) -> io::Result<()>;
pub fn load_progress(dir: &Path) -> Result<Option<Progress>, ImportError>;
pub fn check_inputs(plan: &ImportPlan, old_config_bytes: &[u8]) -> Result<(), ImportError>;
```

  `dir` is `<vdir-state>/import`. All writes are temp file, `fsync`, rename, `fsync` of
  `dir`. `build` refuses when `outcome.blocking(opts)` is non-empty. Destination file names:
  the source href's last segment when it matches `^[A-Za-z0-9._@-]{1,200}\.ics$` and is unique
  in its new collection, else `<first 32 hex of sha256(uid)>.ics`. `check_inputs` refuses
  "the import inputs changed: <what>" when the snapshot hash or the old config hash differs.
  `payload` refuses a non-UTF-8 payload with the key named (4a quarantines non-UTF-8 bodies,
  so this is a guard). `PlanInputs` carries the snapshot dir and hash, both bindings, the
  existing collections, the old config bytes, the old state dir, the vdir, `now`, `accept`, the
  old→new id map (`edit::new_uid()` per old list, chosen by the caller) and the destination home.
- Produces in `journal.rs`: `pub fn Entry::imported(writes: Vec<Write>, uids: Vec<String>) ->
  Entry` (`kind = "import"`, `storage = New`, `stage = Prepared`, no holds or families).
- Call 12 in `compare.rs`: a `NotRun` whose old side refused and whose new side projected is
  `blocking: false` when the task is converted and start-only repeating; still blocking when
  the new side refused.

- [ ] **Step 1: Write the failing tests**

```rust
#[test] fn a_plan_round_trips_and_verifies_its_payloads() {}
#[test] fn a_changed_payload_file_refuses_to_load() {}
#[test] fn build_refuses_a_blocked_outcome() {}
#[test] fn destination_names_keep_safe_hrefs_and_hash_the_rest() {
    // "t-1.ics" kept; "a b.ics" and a duplicate become sha256(uid)[..32] + ".ics"
}
#[test] fn check_inputs_names_a_changed_snapshot_or_old_config() {}
#[test] fn progress_round_trips_and_a_torn_temp_file_is_ignored() {}
#[test] fn the_printed_config_in_the_plan_uses_the_new_ids() {}
#[test] fn a_start_only_repeat_that_only_legacy_refuses_is_listed_not_blocking() {}
```

- [ ] **Step 2: Run them to see them fail** — `cargo test -p twydo-core --test import_record`
- [ ] **Step 3: Implement**
- [ ] **Step 4: Run** `cargo test -p twydo-core` — Expected: PASS.
- [ ] **Step 5: Commit** — `feat(core): freeze the import plan and record its progress durably`

---

### Task 5: import mode in the daemon

**Files:**
- Create: `crates/twydo-daemon/src/server/import.rs`
- Modify: `crates/twydo-daemon/src/server/{mod,dispatch}.rs`, `crates/twydo-daemon/src/lib.rs`
  (`EXIT_IMPORT_UNFINISHED = 11`), `crates/tdo/src/main.rs`, `crates/tdo/src/cli/daemon.rs`
  (`--import`, passed through `detach_daemon`), `crates/twydo-daemon/src/protocol/methods.rs`
- Test: `crates/twydo-daemon/tests/import_mode.rs`, a case in `crates/tdo/tests/daemon_process.rs`

**Interfaces:**
- Produces: `DaemonOptions.import: bool`; `StartError::Import(String)`.
- Startup, right after the daemon lock and before `Writer::open` and any recovery: read
  `<vdir-state>/import/` with `load_progress` / `load_plan`.
  - Normal start, no record or `Done`: unchanged.
  - Normal start, stage before `Reconciled`: `StartError::Import("an import is unfinished;
    run tdo daemon --import and tdo import --resume")`.
  - Normal start, `Reconciled`: the cutover check (call 9) — `ListConfig` parsed from
    `plan.config` against `cfg.lists`, `cfg.groups`, `cfg.default_list`; equal → write stage
    `Done` and start normally; else `StartError::Import("the list configuration does not match
    the import's: <key>")`.
  - Import start, `Done`: `StartError::Import("the import is done")`.
  - Import start, no record: admission requires the vdir to have no collection directory and
    the state to have no journal entry, queue item, conflict, list operation or sync status;
    else `StartError::Import("import mode needs a new, empty vdir and state")`.
  - Import start, a record: `load_plan` must succeed and `plan.vdir` must equal the canonical
    vdir and `plan.destination.url`/`username` the config's `[sync]`; else refuse. A corrupt
    record refuses (never treated as absent).
  - The CLI maps `StartError::Import` to exit 11 with the message on stderr.
- In import mode: no notifier thread, no scheduler, no startup sync, no `request_drain`;
  `SyncDone::finish` must not touch a notifier that was never started. Journal recovery and
  list-operation deferral run as today.
- Fence in `dispatch`, after the readiness check: in import mode only `status.get`, `job.get`,
  `events.subscribe`, `events.unsubscribe`, `import.run` and `import.status` are answered; every
  other method gets `RpcError::refused(Unavailable, "the daemon is importing; only tdo import
  can use it")`. `StatusView.import: Option<ImportView { stage: String, plan_id: Option<String> }>`.

- [ ] **Step 1: Write the failing tests**

```rust
#[test] fn a_normal_start_refuses_an_unfinished_import() {}
#[test] fn a_normal_start_after_reconcile_checks_the_list_config() {
    // mismatched [lists] → refuse naming the key; matching → stage Done, notifier running
}
#[test] fn import_mode_refuses_a_used_vdir_or_state() {}
#[test] fn import_mode_refuses_a_corrupt_or_foreign_record() {}
#[test] fn import_mode_fences_ordinary_methods() {
    // op.submit, views.get, sync.run, lists.create → Unavailable "the daemon is importing"
}
#[test] fn import_mode_starts_no_notifier_and_no_scheduler() {
    // RecordingSink receives nothing for a due alarm; no sync job is created
}
// daemon_process.rs
#[test] fn tdo_daemon_exits_11_on_an_unfinished_import() {}
#[test] fn import_flag_survives_detach() {}
```

- [ ] **Step 2: Run them to see them fail** — `cargo test -p twydo-daemon --test import_mode`
- [ ] **Step 3: Implement**
- [ ] **Step 4: Run** `cargo test -p twydo-daemon && cargo test -p tdo --test daemon_process` —
  Expected: PASS.
- [ ] **Step 5: Commit** — `feat(daemon): add a fenced import mode with admission and cutover checks`

---

### Task 6: the import job — plan, lists and writes

**Files:**
- Modify: `crates/twydo-daemon/src/server/import.rs`, `protocol/jobs.rs` (`JobKind::Import`,
  `JobResult::Import(ImportResult)`), `protocol/methods.rs` (`ImportRunParams`), `schema.rs`,
  `server/lane.rs` (`LongKind::Import`), `server/dispatch.rs`
- Test: `crates/twydo-daemon/tests/import_job.rs`

**Interfaces:**
- Produces: method `import.run` with `ImportRunParams { snapshot: PathBuf, old_config: PathBuf,
  old_state: PathBuf, accept: Vec<String>, accept_normalized: Vec<String>, freeze:
  FreezeFacts, resume: bool }` (absolute paths; relative ones are refused as `Invalid`),
  started through `Shared::start_job_with(request_id, session, JobKind::Import,
  LongKind::Import, prepare)`; one import job at a time (a second one while one runs is
  refused `Blocked`). `ImportResult { stage: String, report: String, config: String, blocking:
  Vec<String>, mismatches: Vec<String> }`. `import.status` returns the stage and plan id.
- The job body, each step checking the stop flag between lists and batches (a stop returns
  `Interrupted` with the record intact):
  1. **Plan** (no record, `resume = false`): require `freeze.problems()` empty; `load` the
     snapshot; `Destination::inspect` with the daemon's `[sync]`; `disjoint(source,
     destination)`; `Config::load(old_config)`; `plan_import` with scratch
     `<vdir-state>/import-scratch`; `record::build`; `save_plan`; `save_progress(Planned)`.
     Blockers end the job with `stage = "none"` and the blockers listed; no record is written.
     With a record and `resume = false`: refuse "an import is recorded; use --resume".
     With `resume = true`: `load_plan`, `check_inputs`, continue from the recorded stage.
  2. **Lists** (stage `Planned`): for each `PlannedList` in order: if `progress.list_ops` has
     no entry and `operation::active` is none, call `ListService::execute(ListRequest::Create
     { id: new, name, color })` and record the returned operation id; if an operation is
     active, `ListService::reconcile(its collection)` first and record its id. Then classify:
     local `vdir/<new>` present and the remote collection at `href` present with `name` →
     done; both absent → create again; anything else → fail "list <name> is in an unexpected
     state: <local>, <remote>". After the loop, `retry_deferred_recovery`; stage `Lists`.
  3. **Writes** (stage `Lists`): per list, per batch of ≤ 200 planned resources in plan order:
     request id `import:<plan id>:<new id>:<n>`; if `Journal::by_request` finds it `Applied`,
     check each file equals its payload and skip; else classify each local path (absent →
     write; equal → omit from the batch; different → fail naming the path) and commit
     `Entry::imported(writes, uids)` through `writes::with_gate` and `writer.lock_waiting()`
     with `Ctx { now: Utc::now(), request: Some(RequestRef { session: "import", request_id }),
     config }`. Read-only resources are written with their original bytes the same way.
     Quarantined bodies are copied to `<vdir-state>/import/quarantine/<file>` (hash checked),
     never to the vdir. Append the request id to `progress.batches`; stage `Written`.
- Test hook: `DaemonOptions.import_crash: Option<&'static str>` aborts the process at a named
  point (`after-plan`, `after-mkcalendar`, `after-list-record`, `in-batch-after-commit`); the
  CLI flag `--test-import-crash <point>` sets it (hidden, passed through `--detach`).

- [ ] **Step 1: Write the failing tests** (in-process daemon, two FakeDav instances, fake
  vdirsyncer with `TESTDAV_SYNC=upload`, a downloaded synthetic snapshot)

```rust
#[test] fn a_fresh_import_creates_every_list_and_writes_every_payload_once() {
    // each new list dir exists with displayname; each planned path equals its payload;
    // journal holds ceil(n/200) import entries per list; progress stage Written
}
#[test] fn a_blocked_outcome_writes_nothing_and_returns_the_blockers() {}
#[test] fn an_unfrozen_device_refuses_before_planning() {}
#[test] fn resume_refuses_changed_inputs() {}
#[test] fn a_lost_list_record_after_mkcalendar_is_reconciled_not_duplicated() {
    // simulate: remote collection created, progress without its op id → one collection
}
#[test] fn a_replayed_batch_is_found_by_request_id() {}
#[test] fn a_local_file_that_differs_from_its_payload_stops_the_import() {}
#[test] fn quarantined_bodies_go_to_the_quarantine_directory_only() {}
#[test] fn a_second_import_job_is_refused_while_one_runs() {}
```

- [ ] **Step 2: Run them to see them fail** — `cargo test -p twydo-daemon --test import_job`
- [ ] **Step 3: Implement**
- [ ] **Step 4: Run** `cargo test -p twydo-daemon` — Expected: PASS.
- [ ] **Step 5: Commit** — `feat(daemon): run the import job through lists and journalled writes`

---

### Task 7: upload, reconcile, report

**Files:**
- Modify: `crates/twydo-daemon/src/server/import.rs`, `crates/twydo-core/src/import/destination.rs`
  (`capture_all`)
- Test: `crates/twydo-daemon/tests/import_job.rs`

**Interfaces:**
- Produces in `destination.rs`: `pub fn capture_all(sync: &SyncConfig) -> Result<Vec<(String
  /*id*/, String /*href*/, Option<String> /*name*/, Option<String> /*color*/,
  Vec<(String /*href*/, Vec<u8>)>)>, ImportError>` over `ReadDav`.
- The job continues:
  4. **Upload** (stage `Written`): `run_sync(shared, job, SyncReason::Import, RunOptions {
     background: false, ..Default::default() })` then `defer_sync_end`, up to 3 passes, until
     every import journal entry (`progress.batches`) is `synced` and every planned collection's
     state is `Ok`. A conflict or a collection error ends the job (stage stays `Written`) with
     the conflicts listed. Stage `Uploaded`.
  5. **Reconcile** (stage `Uploaded`): `capture_all` of the new account. Each planned UID must
     appear exactly once, in its planned collection (`receipts` records its href); its bytes
     must equal the payload, else a mismatch with the first differing line, unless the key is
     in `accept_normalized` and the difference is confined to call 11's properties; list name
     and colour must equal the plan's (colour compared as `#RRGGBB`); every `existing`
     collection must still hold no resource; no other resource may exist. Mismatches are
     saved in `progress.mismatches` and end the job (stage stays `Uploaded`). Otherwise stage
     `Reconciled`.
  6. **Report**: the result carries `plan.report`, `plan.config`, the colours normalised
     (call 10) and the pre-existing collections (call 8). A `--resume` at `Reconciled` returns
     the same result without doing anything (reprint after a lost reply).
- New `SyncReason::Import` (reported like `List`).
- Crash points added: `after-sync-before-receipt`, `after-reconcile-before-stage`.

- [ ] **Step 1: Write the failing tests**

```rust
#[test] fn an_import_uploads_and_reconciles_to_reconciled() {
    // every payload present once on the new FakeDav; progress Reconciled; receipts complete
}
#[test] fn a_server_that_rewrites_prodid_leaves_the_import_unfinished_until_accepted() {
    // normalize_put: mismatches name the key; resume with accept_normalized → Reconciled
}
#[test] fn a_body_change_beyond_the_allowed_properties_cannot_be_accepted() {}
#[test] fn a_foreign_resource_in_a_preexisting_collection_stops_the_reconcile() {}
#[test] fn an_upload_conflict_leaves_the_stage_written() {}
#[test] fn resume_after_reconcile_returns_the_same_report_and_config() {}
```

- [ ] **Step 2: Run them to see them fail** — `cargo test -p twydo-daemon --test import_job`
- [ ] **Step 3: Implement**
- [ ] **Step 4: Run** `cargo test -p twydo-daemon` — Expected: PASS.
- [ ] **Step 5: Commit** — `feat(daemon): upload and reconcile the import against a fresh download`

---

### Task 8: `tdo import`

**Files:**
- Create: `crates/tdo/src/cli/import.rs`
- Modify: `crates/tdo/src/main.rs`, `crates/tdo/src/cli/mod.rs`
- Test: `crates/tdo/tests/import_cli.rs`

**Interfaces:**
- Produces: `tdo import --snapshot <dir> --old-config <path> [--old-state <dir>]
  [--accept-quarantine <key>…] [--accept-normalized <key>…] [--source-read-only] [--dry-run]
  [--resume]`.
  1. Make every path absolute (against the current directory) and canonical where it exists.
     Refuse (exit 2) when any two of the snapshot dir, the old vdir, the new vdir, the old state
     and the new state are equal or nested. `--dry-run --resume` is a usage error.
  2. Load the old config; `--old-state` defaults to the old config's `state_dir()` and is
     printed.
  3. Unless `--resume`: if the snapshot dir does not exist, `download(old [sync], dir,
     --source-read-only)`; run `freeze::offline(old config)` (problems → print, exit 1).
  4. Dry run: no daemon. `Destination::inspect(new [sync])`, `disjoint`, `plan_import` with a
     scratch directory created beside the snapshot and removed, print the report and
     `render(by_name = true)`; exit 0 when `blocking` is empty, else print the blockers and
     exit 1.
  5. Otherwise `probe` the import daemon; not running → "start the import daemon first: tdo
     daemon --import --detach" (exit 2); running normally → "the daemon is not in import mode"
     (exit 2). Call `import.run` (request id `import-<random>`), wait as `cli/sync.rs::await_job`
     does, print the report, the mismatches or blockers, and the config. Exit per call 13
     (`Interrupted` → 3 with "run tdo import --resume").

- [ ] **Step 1: Write the failing tests**

```rust
#[test] fn dry_run_downloads_prints_the_report_and_needs_no_daemon() {}
#[test] fn dry_run_exits_one_on_an_unaccepted_quarantine_with_a_reminder() {}
#[test] fn dry_run_with_resume_is_a_usage_error() {}
#[test] fn relative_paths_are_sent_absolute_to_a_detached_daemon() {}
#[test] fn overlapping_snapshot_and_vdir_are_refused() {}
#[test] fn import_without_an_import_daemon_says_how_to_start_it() {}
#[test] fn a_running_old_daemon_fails_the_freeze_check() {}
#[test] fn accept_quarantine_takes_the_printed_key() {
    // the key printed by the dry run, passed back verbatim, clears that blocker
}
```

- [ ] **Step 2: Run them to see them fail** — `cargo test -p tdo --test import_cli`
- [ ] **Step 3: Implement**
- [ ] **Step 4: Run** `cargo test -p tdo --test import_cli` — Expected: PASS.
- [ ] **Step 5: Commit** — `feat(cli): add tdo import with a daemonless dry run`

---

### Task 9: end-to-end — crashes, cutover, rollback, two desktops

**Files:**
- Create: `crates/tdo/tests/import_e2e.rs`
- Modify: `crates/tdo/tests/sync_e2e.rs`

**Interfaces:**
- Consumes everything above through the `tdo` binary (real daemon processes, two FakeDav
  instances, the fake vdirsyncer with `TESTDAV_SYNC=upload`, a `[notifications].command`
  recording sink as in `daemon_process.rs::notifying_env`).

- [ ] **Step 1: Write the failing tests**

```rust
#[test] fn a_kill_at_every_crash_point_resumes_to_one_copy_of_everything() {
    // for each point in after-plan, after-mkcalendar, after-list-record, in-batch-after-commit,
    // after-sync-before-receipt, after-reconcile-before-stage: start --import with the point,
    // run tdo import (exit != 0), restart --import without it, tdo import --resume → exit 0;
    // new FakeDav holds each planned UID once and one collection per old list
}
#[test] fn a_normal_start_mid_import_refuses_and_changes_nothing() {}
#[test] fn cutover_applies_the_printed_config_and_delivers_reminders_by_catch_up() {
    // append the printed TOML to the new config; Config::load succeeds; hidden and archived
    // lists and groups and default_list map to the new ids; restart normally → stage Done;
    // an alarm one hour before the freeze clock (within catch_up_hours) and one after the
    // restart are each delivered once by the recording sink
}
#[test] fn rollback_restores_the_old_daemon_untouched() {
    // tree hash of the old config, vdir and state is equal before and after the import;
    // the old daemon starts with them and delivers the alarm missed during the import
}
#[test] fn the_snapshot_holds_the_other_desktops_final_upload() {
    // desktop B (legacy, old FakeDav): edit, sync, stop; freeze check on B passes only after
    // its daemon stopped (fails while running); desktop A downloads (old FakeDav read_only)
    // and the edited body is in the snapshot
}
// sync_e2e.rs (real vdirsyncer, skipped when absent)
#[test] fn identical_items_on_both_sides_without_status_sync_without_conflict() {}
```

- [ ] **Step 2: Run them to see them fail** — `cargo test -p tdo --test import_e2e`
- [ ] **Step 3: Fix what the tests find** (in the module that owns the behaviour; each fix with
  its own failing test there)
- [ ] **Step 4: Run the workspace** — `cargo test --workspace` and
  `cargo clippy --workspace --all-targets -- -D warnings`. Expected: PASS except the known
  `sync_prints_unshown_refusals_once`.
- [ ] **Step 5: Commit** — `test(import): prove resume, cutover and rollback end to end`

---

## Not in this plan

- Docs for `tdo import`, `tdo status --freeze-check` and the rollout: Plan 5 (with the other
  §12 removals and the physical move behind `twydo_core::legacy`).
- The §13 server check and any run against the real server: needs the user's approval.
- Reusing an existing empty collection in the new account (call 8).
