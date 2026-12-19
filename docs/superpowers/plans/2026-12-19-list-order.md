# Synced List Order Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Let the user reorder lists in the TUI sidebar and store the order on CalDAV
(`calendar-order`) so every device shows it.

**Architecture:** `calendar-order` becomes a third list metadata key beside `displayname` and
`color`: vdirsyncer syncs it into an `order` file, the vdir loader reads it, the daemon snapshot
carries it, and the sidebar sorts by it inside each heading. The existing best-effort list-edit
operation writes it. A pure planner decides which lists get new numbers; a new daemon method
runs one order-only edit per changed list under the list job lane; a TUI move mode collects the
new order and saves it once.

**Tech Stack:** Rust workspace (`twydo-core`, `twydo-daemon`, `tdo`, `twydo-testdav`,
`twydo-gateway`), vdirsyncer 0.21 metadata, OpenRPC schema + generated TypeScript in `web/`.

**Spec:** `docs/superpowers/specs/2026-12-19-list-order-design.md`

## Global Constraints

- Property: `calendar-order`, namespace `http://apple.com/ns/ical/` (the `A` const in
  `lists/dav.rs`); local file `order`; vdirsyncer metadata key `"order"`.
- Written numbers are integers in `0..=i32::MAX` (`MAX = 2147483647`). Renumber step
  `STEP = 1024`, values `step * (position + 1)` where `step = min(STEP, MAX / (n + 1))` for a
  heading of `n` lists.
- A non-integer `order` file or property value is treated as absent (no warning).
- Lists without an order sort after those with one; ties by lower-cased display name, then id.
- Inbox and the fixed views are never reordered; hidden and archived lists, and lists of other
  headings, are never written and never count as neighbours.
- Writes go through the existing list operation (prepare → PROPPATCH → read-back → local
  finalize); no new queue. Refusals keep the existing edit wording and error kind
  (`ListError::Refused` → job `blocked`, "list changed; reload and try again"). Wording stays
  server-neutral.
- `lists.reorder` is not on the phone or display allowlist (`twydo-gateway/src/bridge.rs`).
- **Every task ends with `cargo build --workspace --all-targets` green**: a task that adds a
  field or variant updates every constructor and exhaustive match it breaks, in all crates.
- Schema: after a task changes a wire type, run
  `TWYDO_BLESS=1 cargo test -p twydo-daemon --test schema` and `npm --prefix web run gen`;
  `schema/released.openrpc.json` stays unchanged and
  `cargo test -p twydo-daemon --test schema no_breaking_change_against_the_released_schema`
  must pass. No protocol generation bump (new fields are optional; `JobKind`/`JobResult` are
  open enums).
- Tests isolate `XDG_CONFIG_HOME`, `XDG_STATE_HOME`, `TWYDO_SOCKET`; no production server use;
  fixtures synthetic. Cargo target never in `/tmp`.
- Commits pass commitlint and carry no agent attribution; inspect `git diff --staged` content
  for personal data before each commit.
- Docs: update the matching page; `python3 tools/check_links.py` must pass.

## Review Focus

1. **Operation records written by the previous version** (receipt without an `order` key,
   request without `order`) still finalize and reconcile, leaving any `order` file alone.
   Tests in Task 3.
2. **A rename, recolour or archive is never refused because only the order changed** (an old
   or new client's `expected` with or without `order`). Tests in Task 4.
3. **A reorder planned against a heading that changed before it ran** (a sync or another job
   added, hid or renamed a member) is refused before any write, both at request time and when
   the job runs. Tests in Tasks 5 and 6.
4. **Keys and reloads during a save:** a second Enter sends nothing; a reload neither cancels
   the in-flight save nor moves the cursor off the moved list. Tests in Task 6.
5. **Orders from another client** that tie, are negative or exceed `i32::MAX` still display in
   a stable order, and the next save renumbers within range. Tests in Tasks 1 and 2.

---

### Task 1: Read `order`, carry it in the snapshot, sort the sidebar

**Files:**
- Modify: `crates/twydo-core/src/vdir.rs` (`Collection`, `load_as`)
- Modify: `crates/twydo-core/src/views.rs:434-480` (`sidebar`), add `heading_lists`
- Modify: `crates/twydo-core/src/sync/vdirsyncer.rs:304` (metadata line)
- Modify: `crates/twydo-daemon/src/protocol/wire.rs:48` (`WireCollection.order`) and both
  conversions (~l.93, ~l.141)
- Modify: `crates/tdo/src/app/lists.rs:374-389` (Saved completion builds/updates a
  `Collection`; keep `order` there), every other `Collection { .. }` literal (compiler-guided)
- Modify: `crates/twydo-testdav/src/lib.rs:125-140` (`export_dir` writes an `order` file;
  `collections()` returns it — change the tuple to a small struct if clearer)
- Test: `crates/twydo-core/tests/sidebar.rs`, `crates/twydo-core/tests/sync_vdirsyncer.rs:26`,
  a wire round-trip test beside existing `wire.rs` tests in `crates/twydo-daemon`
- Docs: `docs/config.md` (`[[groups]]` `lists` sets membership, not order), `docs/sync.md`
  (list name, colour and order sync as list metadata)

**Interfaces:**
- Produces: `Collection { pub order: Option<i64>, .. }`;
  `WireCollection { .., #[serde(default, skip_serializing_if = "Option::is_none")] pub order: Option<i64> }`;
  `pub fn heading_lists(snap: &Snapshot, id: &str) -> Option<Vec<String>>` in `views.rs` — the
  visible list ids of the heading (a group or "Lists") that shows `id`, in display order;
  `None` for the Inbox at the top, a hidden/archived list or an unknown id.

- [ ] **Step 1: Write failing tests** in `tests/sidebar.rs` (extend `snap` with an order per
  collection):
  - `lists_sort_by_order_then_name`: "Lists" holds `b` (2048), `a` (none), `c` (1024), `d`
    (none) → `c, b, a, d`.
  - `group_members_sort_by_order_not_config_order`: group `G` lists `["x", "y"]`, `y` order 1,
    `x` order 2 → under `G`: `y, x`.
  - `ties_and_odd_orders_are_stable`: `p` (5, "Beta"), `q` (5, "alpha"), `r` (-3),
    `s` (3000000000) → `r, q, p, s`.
  - `heading_lists_names_the_visible_members`: group member → its group's visible ids;
    `"inbox"` → `None`; hidden → `None`; archived → `None`; a list named in two groups belongs to
    the first only.
  - `sync_vdirsyncer.rs`: expected line `metadata = ["displayname", "color", "order"]`.
  - Loader case (temp vdir): `order` file `"  42\n"` → `Some(42)`; `"1.5"` → `None`.
  - Daemon wire round trip: a snapshot whose collection has `order: Some(1536)` survives
    `WireSnapshot` → JSON → `from_wire`; JSON without `order` gives `None`.
- [ ] **Step 2: Run** `cargo test -p twydo-core --test sidebar --test sync_vdirsyncer` — FAIL.
- [ ] **Step 3: Implement.** Loader: `read_trimmed(&dir.join("order")).and_then(|s| s.parse().ok())`.
  `sidebar`: sort each group's members and the rest by
  `(order.is_none(), order, name.to_lowercase(), id)`; headings keep config order.
  `heading_lists` derives from `sidebar(snap)`: the run of `Item(View::List)` between headings
  containing `id`, skipping the leading focus section. Update the `App::sidebar_entries` doc
  comment (`crates/tdo/src/app.rs:320`). Bless the schema and regenerate web types.
- [ ] **Step 4: Run** `cargo build --workspace --all-targets`, `cargo test -p twydo-core -p twydo-daemon`,
  `cargo test -p tdo --test ui_render`, `npm --prefix web run check` — PASS.
- [ ] **Step 5: Commit** `feat(core): sort sidebar lists by their synced order`

### Task 2: The order planner

**Files:**
- Create: `crates/twydo-core/src/lists/order.rs` (declare `pub mod order;` in `lists.rs`)
- Test: unit tests in the same file

**Interfaces:**
- Produces: `pub const STEP: i64 = 1024; pub const MAX: i64 = i32::MAX as i64;`
  `pub fn is_single_move(current: &[String], new: &[String], moved: &str) -> bool` — `new` is
  `current` with only `moved` relocated (same ids, no duplicates);
  `pub fn plan(current: &[(String, Option<i64>)], new: &[String], moved: &str) -> Vec<(String, i64)>`
  — `current` is the heading in display order with each list's order; caller guarantees
  `is_single_move`. Returns the writes in `new` order.

- [ ] **Step 1: Write failing tests** (`a`,`b`,`c` in that display order; moved list in
  brackets):
  - unchanged order → `[]`
  - all `None`, `[c,a,b]` (c) → `[(c,1024),(a,2048),(b,3072)]`
  - `1024/2048/3072`, `[a,c,b]` (c) → `[(c,1536)]`
  - same, `[c,a,b]` (c) → `[(c,512)]`
  - same, `[b,c,a]` (a) → `[(a,4096)]`
  - `1/2/3`, `[a,c,b]` (c) → `[(a,1024),(c,2048),(b,3072)]`
  - `5/5/7`, `[c,a,b]` (c) → `[(c,1024),(a,2048),(b,3072)]` (stationary lists tie)
  - `5/5/7`, `[b,a,c]` (b) → `[(b,2)]` (stationary 5, 7 still increase)
  - `-1/2048/3072`, `[a,c,b]` (c) → `[(a,1024),(c,2048),(b,3072)]`
  - `1024/2048/MAX`, `[b,c,a]` (a) → `[(b,1024),(c,2048),(a,3072)]`
  - `1024/2048/MAX+1`, `[a,c,b]` (c) → renumber (out of range)
  - `1024/2048/i64::MAX`, `[c,a,b]` (c) → renumber
  - `0/2048/3072`, `[b,a,c]` (b) → `[(b,1024),(a,2048)]`
  - `1024/1025/3072`, `[a,c,b]` (c) → `[(c,2048),(b,3072)]`
  - `1024/1026/3072`, `[a,c,b]` (c) → `[(c,1025)]` (exact single gap)
  - a heading of 3,000,000 ids all `None`, last moved to top → every value ≤ `MAX`, strictly
    increasing
  - `is_single_move`: `[b,a,c]` with moved `a` and moved `b` both true; `[c,b,a]` (a) false;
    duplicates false; a missing id false.
- [ ] **Step 2: Run** `cargo test -p twydo-core lists::order` — FAIL.
- [ ] **Step 3: Implement.** Rule 1 applies when every `current` order is `Some` in `0..=MAX`
  and the stationary lists' orders strictly increase. With `lo`/`hi` the new neighbours'
  orders: both → `(lo+hi)/2` if strictly between; only `hi` → `hi/2` if `hi >= 1`; only `lo` →
  `min(lo+STEP, MAX)` if `> lo`. Otherwise rule 2 with the bounded step from Global
  Constraints, keeping only changed values.
- [ ] **Step 4: Run** the same command — PASS.
- [ ] **Step 5: Commit** `feat(core): plan the fewest list order writes`

### Task 3: `calendar-order` through the list edit operation

**Files:**
- Modify: `crates/twydo-core/src/lists/dav.rs` (`Properties`, `Changes`, `read_properties`,
  `properties_any`, `write_metadata` ~l.1143-1190, `same_metadata`)
- Modify: `crates/twydo-core/src/lists/call.rs` (`RemoteRequest.order: Option<i64>`, serde default)
- Modify: `crates/twydo-core/src/lists/engine.rs` (validation ~l.60-90, `local_matches`
  ~l.126-169, `comparable` FIELDS ~l.96-121, `differs`, `properties_of`, result JSON
  ~l.500-520, constructors ~l.466)
- Modify: `crates/twydo-core/src/lists/operation.rs` (two-key loops ~l.265-288, receipt mapping
  ~l.572-646, `observed` ~l.209)
- Modify: `crates/twydo-daemon/src/protocol/lists.rs:280-306` (`PendingListOp.order`,
  `observed_order`), `crates/tdo/src/ui/listcard.rs:44` and `crates/tdo/src/term/link.rs:940`
  (show a pending/observed position line when present)
- Modify: `crates/twydo-testdav/src/lib.rs` (PROPPATCH ~l.684, PROPFIND ~l.728,
  `collection_props`)
- Test: `crates/twydo-core/tests/lists_dav.rs`, `lists_operations.rs`, `lists_recovery.rs`,
  `lists_engine.rs`

**Interfaces:**
- Produces: `Properties { name, color, order: Option<String> }`,
  `Changes { name, color, order: Option<String> }` (decimal text); `RemoteRequest.order`;
  engine result JSON gains `"order"`; receipt key `"order"`;
  `pub(crate) const METADATA: [(&str, &str); 3] = [("displayname","name"),("color","color"),("order","order")]`
  in `operation.rs`, used by `operation.rs` and `engine.rs` alike;
  `pub fn observed_order(record: &ListOperation) -> Option<Option<String>>` (`observed` keeps
  its signature); `PendingListOp { .., order: Option<i64>, observed_order: Option<String> }`
  (both optional on the wire).

- [ ] **Step 1: Write failing tests.**
  - `lists_dav.rs::order_is_written_and_read_back`: `write_metadata(Changes{order:Some("1536")..}, expected order None)`
    → `Ok(p)`, `p.order == Some("1536")`; `read_properties()` agrees.
  - `lists_dav.rs::order_compares_as_a_number`: server `"0042"`, expected `Some("42")` → not stale.
  - `lists_dav.rs::order_change_refused_when_server_order_differs`: server `"7"`, expected
    `None` → `Err("stale")`, PROPPATCH count 0.
  - `lists_dav.rs::absent_and_malformed_order_read_as_none`.
  - `lists_dav.rs::ignored_or_forbidden_order_write_fails`: testdav `ignore_write` → `Err(dav)`
    marked sent; `fail_status` → `Err` marked sent.
  - `lists_dav.rs::name_edit_keeps_the_order`: server order `"9"`, rename → order still `"9"`.
  - `lists_operations.rs::order_edit_finalizes_the_local_order_file`: `edit` with only
    `order = Some(2048)` → `<vdir>/<id>/order` = `"2048"`, other files unchanged.
  - `lists_operations.rs::receipt_null_order_removes_the_file`.
  - `lists_recovery.rs::old_remote_confirmed_record_keeps_the_order_file`: a hand-written
    RemoteConfirmed record whose request has no `order` and receipt only `name`/`color`
    finalizes and leaves an existing `order` file byte-identical.
  - `lists_recovery.rs::old_complete_record_reconciles` (same shape, phase Complete).
  - `lists_recovery.rs::owned_order_temp_is_recognised`: interrupted order finalize leaving a
    prefix in `.order.tdo-tmp` reconciles; an unowned `.order.tdo-tmp` is refused.
  - `lists_engine.rs::legacy_request_without_order_compares_equal` (`comparable` drops
    absent/null `order`).
  - Pending op: an interrupted order edit appears in `PendingListOp` with `order` and, after a
    `choice` refusal, `observed_order`; "Keep server values" with the property absent
    completes.
- [ ] **Step 2: Run** `cargo test -p twydo-core --test lists_dav --test lists_operations --test lists_recovery --test lists_engine` — FAIL.
- [ ] **Step 3: Implement.** `write_metadata`: the empty-change refusal counts `order`; the
  stale check, the multistatus confirmation (`(A, "calendar-order")` must be confirmed) and
  the read-back each include `order`, compared as `i64` (unparseable = absent).
  `calendar-order` may be 404 in `read_properties`. Engine accepts `edit` with any of
  name/colour/order; `order` must be in `0..=MAX`. Receipt finalization: an absent `order` key
  keeps the held bytes of `order` as they are; `null` removes the file; a string writes it.
  `name`/`color` stay required as today. testdav stores, echoes, 404s and lists `order`.
  Bless the schema and regenerate web types (PendingListOp changed).
- [ ] **Step 4: Run** `cargo build --workspace --all-targets`, `cargo test -p twydo-core -p twydo-testdav -p twydo-daemon -p tdo` — PASS.
- [ ] **Step 5: Commit** `feat(core): write list order with the best-effort list edit`

### Task 4: `ListService::reorder`

**Files:**
- Modify: `crates/twydo-core/src/lists.rs` (`ListState.order`, `state()`)
- Modify: `crates/twydo-core/src/lists/remote.rs` (`ListResult::Reordered`, private
  `execute_order`, `reorder`; Edit stale check ignores `order`)
- Modify: `crates/twydo-core/src/lists/prefs.rs` or wherever `set_archived` compares
  `expected` (ignore `order`)
- Modify: `crates/twydo-daemon/src/protocol/lists.rs:15-60` (`WireListState.order`, both
  conversions), `protocol/jobs.rs` (`JobResult::ListsReordered`), `server/lists.rs:56`
  (`job_result` arm)
- Modify: `crates/tdo/src/term/link.rs` (map `ListsReordered` → `ListResult::Reordered`),
  `crates/tdo/src/app/lists.rs` (a no-op arm until Task 6)
- Modify: `crates/twydo-testdav/src/lib.rs` (flag `fail_after_writes` = PROPPATCHes accepted
  before answering 403, beside `fail_status`)
- Test: `crates/twydo-core/tests/lists_remote.rs`, `crates/twydo-daemon/tests/lists.rs`

**Interfaces:**
- Consumes: `order::{plan, is_single_move}` (Task 2); `RemoteRequest.order` (Task 3).
- Produces:
  - `ListState { id, name, color, archived, order: Option<i64> }`; `fn same_except_order(&self, other: &ListState) -> bool`.
  - `WireListState { .., #[serde(default, skip_serializing_if = "Option::is_none")] order: Option<i64> }`.
  - `ListResult::Reordered { written: usize, states: Vec<ListState> }`;
    `JobResult::ListsReordered { written: u32, states: Vec<WireListState> }`.
  - `pub fn reorder(&mut self, current: Vec<String>, new: Vec<String>, moved: String, expected: Vec<ListState>) -> Result<ListResult, ListError>`.
  - The order-only edit stays private to `ListService` (no new public `ListRequest` variant).

- [ ] **Step 1: Write failing tests** (testdav-backed; fixtures include a hidden list, an
  archived list and a list of another heading, each with an `order`):
  - `reorder_writes_only_planned_lists`: `1024/2048/3072`, `c` moved between → `written: 1`,
    one PROPPATCH, only `c`'s `order` becomes `1536`; hidden, archived and other-heading files
    and server properties unchanged.
  - `first_reorder_numbers_every_list`: no orders, `[c,a,b]` (c) → `written: 3`.
  - `reorder_refuses_a_changed_list_before_writing`: one `expected` with a stale name →
    `Err("list changed; reload and try again")`, zero PROPPATCH.
  - `reorder_refuses_an_order_change_it_did_not_see`: `expected.order` differs from disk →
    same refusal.
  - `reorder_refuses_mismatched_ids_or_multi_moves`: id missing from `expected`, duplicate id,
    `moved` not in the heading, or `!is_single_move` → `Err`, zero writes.
  - `partial_reorder_reports_progress`: `fail_after_writes = 1` on a 3-write plan → `Err`
    starting `saved 1 of 3 list positions:`; first list's file updated, others not; only two
    operations were started.
  - `unchanged_reorder_writes_nothing` → `Reordered { written: 0 }`, no operation recorded.
  - `rename_and_archive_ignore_order`: after a reorder, `Edit` and `set_archived` with an
    `expected` whose `order` is `None` (old client) or stale succeed.
  - Daemon `tests/lists.rs::old_client_update_without_order`: raw `lists.update` JSON whose
    `expected` lacks `order`, on a numbered list → saved.
- [ ] **Step 2: Run** `cargo test -p twydo-core --test lists_remote` — FAIL.
- [ ] **Step 3: Implement** `reorder`: `validate_binding`; check ids/`moved`/`is_single_move`;
  refuse if any `self.state(id)? != expected` (full equality, `order` included); `plan` with
  orders from `expected`; for each write call `execute_order(id, order, &expected_for_id)` with
  the client's original expected state, in order, wrapping every failure (including `state()`
  I/O) as `ListError::Refused(format!("saved {k} of {n} list positions: {e}"))`. Return
  `Reordered` with `state()` of every id in `new` order. `Edit` and `set_archived` compare with
  `same_except_order`. Bless the schema and regenerate web types.
- [ ] **Step 4: Run** `cargo build --workspace --all-targets`, `cargo test -p twydo-core -p twydo-daemon` — PASS.
- [ ] **Step 5: Commit** `feat(core): reorder a heading's lists as sequential list edits`

### Task 5: Daemon method `lists.reorder`

**Files:**
- Modify: `crates/twydo-daemon/src/protocol/lists.rs` (`ListReorderParams`),
  `protocol/jobs.rs` (`JobKind::ListReorder`), `server/lists.rs` (`reorder`),
  `server/dispatch.rs:146` (route), `schema.rs` (entry after `lists.update`)
- Test: `crates/twydo-daemon/tests/lists.rs`, `crates/twydo-gateway/tests/bridge.rs:65`
- Docs: `docs/protocol.md` (method, params, result, refusals)

**Interfaces:**
- Consumes: `ListService::reorder` (Task 4); `views::heading_lists` (Task 1);
  `order::is_single_move` (Task 2).
- Produces: `ListReorderParams { request_id: String, ids: Vec<String>, moved: String, expected: Vec<WireListState> }`.

- [ ] **Step 1: Write failing tests**:
  - `reorder_job_saves_and_reports`: `lists.reorder` → job finishes with
    `ListsReordered { written, states }` in the new order; `views.list` then shows that order.
  - `reorder_refuses_ids_that_are_not_one_heading`: empty `ids`; ids spanning a group and
    "Lists"; a visible member missing; the Inbox; a multi-list permutation → `Invalid` error,
    no job started.
  - `reorder_revalidates_when_the_job_runs`: queue the reorder behind a held list job (or
    slow sync) that adds a visible list to the heading → the reorder job fails before any
    PROPPATCH.
  - Gateway: add `lists.reorder` to the refused cases for both `Role::Phone` and the display
    role; a gateway `views.list` passes through the ordered entries unchanged.
- [ ] **Step 2: Run** `cargo test -p twydo-daemon --test lists && cargo test -p twydo-gateway` — FAIL.
- [ ] **Step 3: Implement** `reorder(shared, conn, p)`. A shared check
  `fn heading_matches(snap: &Snapshot, ids: &[String], moved: &str) -> Result<Vec<String>, RpcError>`
  (non-empty `ids`, `ids.first()` resolves via `heading_lists` to the same id set and length,
  `moved` among them, `is_single_move`) returns `current` in display order. Call it in
  `prepare` on `shared.publisher.current().1.snap` for an early `Invalid`, and again inside the
  job action on the then-current snapshot, passing that `current` to `s.reorder`. Convert
  `expected` with `p.expected.into_iter().map(expected).collect::<Result<Vec<_>, _>>()`.
  Bless the schema and regenerate web types.
- [ ] **Step 4: Run** `cargo build --workspace --all-targets`, `cargo test -p twydo-daemon -p twydo-gateway`,
  `npm --prefix web run check` — PASS.
- [ ] **Step 5: Commit** `feat(daemon): add lists.reorder`

### Task 6: TUI move mode

**Files:**
- Create: `crates/tdo/src/app/list_move.rs` (`ListMove`, key handling)
- Modify: `crates/tdo/src/app.rs` (field `list_move`, `sidebar_entries` applies it,
  `normal_key` routes to it first, `reload` keeps the cursor on the moved list and cancels a
  stale idle move)
- Modify: `crates/tdo/src/app/lists.rs` (`m` in `sidebar_list_key`, `ListAction::Reorder`,
  completion handled before the list-card match ~l.313)
- Modify: `crates/tdo/src/term/link.rs` (`ListAction::Reorder` → `lists.reorder`)
- Modify: `crates/tdo/src/ui/sidebar.rs` (marker), `crates/tdo/src/ui/status.rs:19-81` (hint
  and busy state), `crates/tdo/src/ui/mod.rs:256` (help line)
- Test: `crates/tdo/tests/list_move.rs` (new), `crates/tdo/tests/ui_render.rs`
- Docs: `docs/tui.md` (sidebar keys table and a "Reordering lists" paragraph with the
  best-effort wording)

**Interfaces:**
- Consumes: `views::heading_lists`; `ListResult::Reordered`; `ListState.order`.
- Produces: `pub struct ListMove { pub id: String, pub expected: Vec<ListState>, pub order: Vec<String>, pub busy: bool }`
  (`expected` captured when the mode starts, in original display order);
  `ListAction::Reorder { ids: Vec<String>, moved: String, expected: Vec<ListState> }`.

- [ ] **Step 1: Write failing tests** in `tests/list_move.rs` (build `App` as `app_keys.rs` does):
  - `m_starts_moving_the_selected_list`; `m` on Today or the Inbox → message
    `"only lists under a heading can be moved"`, no mode.
  - `keys_move_within_the_heading_and_stop_at_its_edges`: `j`/`k`, `J`/`K`, Down/Up, `gg`/`G`;
    the sidebar cursor stays on the moved list; the open view does not change.
  - `esc_restores_and_writes_nothing`; `enter_unmoved_writes_nothing`.
  - `enter_sends_one_reorder` → `Outcome::ManageList(ListAction::Reorder { ids, moved, expected })`
    with the new order, the list's id and the states captured at `m`.
  - `keys_during_a_save_do_nothing`: after Enter, Enter and `j` change nothing and send nothing.
  - `success_applies_states_and_leaves_move_mode`: completion `Reordered` → message
    `"List order saved"`, snapshot collections carry the returned orders, entries in the new
    order.
  - `failure_leaves_move_mode_with_the_reason`: completion `Err("saved 1 of 3 list positions: …")`
    → message is that text, move mode gone, entries follow the snapshot.
  - `an_idle_move_is_cancelled_when_its_heading_changes`: reload with a list added, or a
    member renamed or re-ordered by another device → mode gone, message
    `"lists changed; move cancelled"`.
  - `a_reload_keeps_the_cursor_on_the_moved_list`: unchanged heading, open view elsewhere.
  - `a_reload_during_a_save_keeps_waiting`: busy move survives a membership-changing reload
    until its completion arrives.
  - `ui_render.rs`: the moved list carries the marker; the status line shows
    `move list: j/k move · Enter save · Esc cancel`, and `saving list order…` while busy.
- [ ] **Step 2: Run** `cargo test -p tdo --test list_move --test ui_render` — FAIL.
- [ ] **Step 3: Implement.** `sidebar_entries` replaces the heading's run of items with
  `ListMove.order` while moving. On reload of an idle move, compare `heading_lists` and each
  member's current state with `expected`; any difference cancels. Help line:
  `("m", "move the list within its heading (sidebar)", false)`.
- [ ] **Step 4: Run** `cargo build --workspace --all-targets`, `cargo test -p tdo` — PASS.
- [ ] **Step 5: Commit** `feat(tui): reorder lists in the sidebar with a move mode`

### Task 7: Whole-branch verification

**Files:** none new.

- [ ] **Step 1:** `cargo fmt --check && cargo clippy --workspace --all-targets -- -D warnings`
- [ ] **Step 2:** `cargo test --workspace` (includes
  `no_breaking_change_against_the_released_schema`) and `npm --prefix web run check` — PASS;
  `git diff origin/main -- schema/released.openrpc.json` is empty.
- [ ] **Step 3:** `python3 tools/check_links.py` — PASS.
- [ ] **Step 4:** `npx --yes -p @commitlint/cli -p @commitlint/config-conventional commitlint --from=origin/main --to=HEAD` — PASS.
- [ ] **Step 5:** Read `git diff origin/main` content for personal data (no real list names,
  URLs, usernames or ids); fixtures synthetic.
