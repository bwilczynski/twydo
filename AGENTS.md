# Agent handoff

Continue building Twydo (`tdo`), a terminal task app that stores tasks as iCalendar on CalDAV.
Twydo's own data model has replaced 2Do compatibility. The one-time migration process is in
[docs/import.md](docs/import.md); never use ordinary sync to convert an old account.

## Read in this order

1. [Main design](docs/superpowers/specs/2026-10-31-terminal-tasks-design.md) for fixed user
   decisions and preservation, conflict, recovery and notification contracts.
2. [Own data model design](docs/superpowers/specs/2026-12-09-own-data-model-design.md), which
   takes precedence wherever it differs from the main design.
3. [Current documentation](docs/README.md), updating the matching page when behavior changes.
   `python3 tools/check_links.py` must pass.
4. [Import guide](docs/import.md) before changing import or account-switch behavior.

The 2Do format reference and compatibility evidence are retained historical material under
`docs/reference/2do/` and `docs/reference/evidence.md`. Their observed/inferred/unknown labels
remain significant as historical claims; they are not current compatibility rules or permission
to access a device or service.

## Current work

Twydo uses the new iCalendar task model: one task type, at most one level of subtasks, typed due
and start dates, RFC 5545 repeats, VALARM alerts, and read-only handling for unsupported
structures. The daemon owns configuration, data, sync and scheduling; TUI/CLI clients use its
Unix socket. The import CLI copies a frozen old account into a separate new account and is
resumable. The own data model shipped in 0.8.0; open GitHub issues track what is next. Read the
as-is documentation before choosing new work. Do not revive the retired operation compatibility matrix as a write-policy gate.

Executed plans live in git history (`git log -- docs/superpowers/plans`); the specs
are the current references. New plans in `docs/superpowers/plans/` are gitignored local files: never
force-add one, and fold any decision worth keeping into the spec or the commit message.

Tests must isolate `XDG_CONFIG_HOME`, `XDG_STATE_HOME` and `TWYDO_SOCKET`. Stop only an isolated test daemon
with `tdo daemon stop`. A new-format config must explicitly use `[storage] format = "new"` and
must point to its own fresh account and vdir.

When a feature is finished, run `mise run try --prepare`, add synthetic tasks that show it with
`mise run try op add …`, and offer to open `mise run try tui` in a pane beside the user. It runs the
current build and its own daemon in `target/try/` ([testing](docs/testing.md#trying-a-build-by-hand)).

## Device and data boundaries

The [§13 server check](docs/superpowers/specs/2026-12-09-own-data-model-design.md#13-server-check-needs-the-users-approval)
passed on 2026-12-15, before the 0.8.0 release; repeating it needs fresh user approval. No phone/server rounds are authorized by this handoff. Preserve synthetic lists/families and
private backups/session state outside git. Do not change accounts, global write mode or other
data. Any further device scope needs a bounded unresolved question and fresh approval; ask before
production 2Do, NAS or iPhone access. Existing captures and local preservation tests should be
reused first. Do not repeat completed device or server rounds. The import rollout and any production account switch also require the user's
separate authorization.

## Ground rules

- **No personal data in this repository.** Never commit real task titles, list names, notes, dates
  of real obligations, people's names, addresses, account identifiers, credentials, CalDAV
  URLs/usernames, or raw exports (Dropbox `2Do/` folder, decoded JSON, `.ics` from the user's
  production calendars). Test fixtures must come from the **isolated test account** with synthetic
  content, or be anonymised before committing. `.gitignore` blocks the common cases; check
  `git diff --staged` anyway.
- The spec refers to acceptance cases **P1, P2, L1** by label. Their real names live outside the
  repo in `../rea-private/acceptance-cases.md` (on the user's machine only). You may read it locally
  for acceptance testing; never copy its contents into the repo.
- **Commit messages and PR titles must pass commitlint** (`.commitlintrc.json`,
  `@commitlint/config-conventional`); PR validation checks every commit and the PR title. Use
  `type(scope): subject` with a lowercase type such as `feat`, `fix`, `docs`, `test`, `refactor`,
  `ci` or `chore`. The subject must not start with a capital letter, even for a key or proper
  name: write `feat(tui): toggle parents with Enter`, not `feat(tui): Enter toggles parents`.
  No trailing full stop, header at most 100 characters, a blank line before the body, and body
  lines at most 100 characters. Before pushing, run
  `npx --yes -p @commitlint/cli -p @commitlint/config-conventional commitlint --from=origin/main --to=HEAD`
  and check the PR title with
  `printf '%s\n' "<title>" | npx --yes -p @commitlint/cli -p @commitlint/config-conventional commitlint`.
- Code lives in this repository as a Cargo workspace at the root:
  - `crates/twydo-core/`: core library (data model, storage, views)
    Store-style core tests use `crates/twydo-core/tests/common/store.rs`.
  - `crates/tdo/`: the `tdo` binary (CLI and TUI)
  - `web/`: the phone web app (TypeScript in `web/src/`); also the `twydo-web` Cargo package,
    whose `build.rs` embeds `web/dist` for the gateway
  - `fixtures/`: synthetic historical cases used by importer tests
  - `contrib/`: example configuration for external tools (vdirsyncer, systemd, launchd, Docker)
  - `tools/`: helper scripts (tests in `tools/tests/`)
  - `docs/`: current as-is pages, historical references, demo and specs
- User decisions in the applicable design spec are fixed. Proposals may be refined with
  justification except where the spec marks them binding, including preservation, conflict,
  recovery and notification contracts.
