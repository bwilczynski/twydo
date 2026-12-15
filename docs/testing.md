# Testing

Run `mise run test` for the Rust workspace, Python development-script tests and
documentation links. Run `mise run lint` for Clippy and formatting, and
`mise run web-check` and `mise run web-e2e` for the phone client.

Use synthetic data and isolated configuration, state and Unix sockets. The
loopback CalDAV fixture is `crates/twydo-testdav`. Tests that exercise real
vdirsyncer require it on PATH and need permission to bind a loopback socket. A
skipped run leaves that integration unverified.

## Coverage by layer

| Tests | Contract |
|---|---|
| `twydo-core/tests/own_*` | Structural admission, byte preservation, families, repeats, alerts and views in the Twydo format |
| `twydo-core/tests/{writer,history,journal,lists_*}.rs` | Stale dependencies, queueing, inverse operations, collection backup and recovery |
| `twydo-core/tests/import_*` and unit tests in `twydo_core::import` | Legacy reading, conversion, account binding, restart and byte-exact reconciliation |
| `twydo-daemon/tests/` | Socket contracts, replay, jobs, scheduling and notifier behavior with a fake clock and recording sink |
| `tdo/tests/` | CLI exits, TUI interaction and daemon lifecycle |
| `tdo/tests/import_cli.rs` | Released-state freeze evidence, two source desktops, interrupted writes and first destination pull through CalDAV |
| `tdo/tests/sync_e2e.rs` | Real vdirsyncer, the conflict hook and two filesystem storages |
| `web/src/` and `web/e2e/` | Phone views and edits, pairing, connection and generation handling |

Use the lowest layer that observes the behavior. Add a client integration
case when it protects routing, identity, presentation or event ordering across
a boundary. Preserve byte and instant assertions when adapting a format fixture.
Check the [historical reference](reference/evidence.md) for capture provenance.

After changing a current socket contract, update the schema with
`TWYDO_BLESS=1 cargo test -p twydo-daemon --test schema`, then run
`npm --prefix web run gen`. The released schema remains the comparison baseline
until the release workflow refreshes it.
