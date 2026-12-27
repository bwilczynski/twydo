# Saved filters: a search query kept under a name

Date: 2026-12-27. Status: approved by the user on 2026-12-27. Issue #253. Builds on the
[search design](2026-12-25-search-design.md).

Decided by the user: filters live in `config.toml`, which the user shares between machines through a
dotfiles repository; no CalDAV sync; the same style as `[[groups]]`; editing groups in the TUI may come
later; filters can be reordered in the TUI from the first version, in the same way as lists. Everything marked *(my call)* is a proposal.

## 1. Why

A query is lost when the TUI closes, so one used often, such as `#invoice is:open due:<7d`, is typed again
each time.

## 2. Goals, non-goals, anti-goals

**Goals:** save the query in Search under a name; open it from the sidebar like a list; rename it, change
its query, reorder and delete it in the TUI; keep the rest of the config file as the user wrote it.

**Non-goals for this version** *(my call)*: filters on the phone; `tdo query` by filter name; editing groups in the TUI; new query syntax; git commands run by Twydo.

**Anti-goals:** a dotfiles symlink replaced by a plain file; lost comments; a broken filter that looks like
"nothing found"; a bad filter that stops the daemon from starting.

## 3. Approaches

**Storage.** `config.toml` was chosen by the user over a dedicated CalDAV list (syncs by itself, but must
be hidden everywhere and other apps can damage it) and local state (no way to share it).

**Editing.**

| | Approach | Trade-off | Outcome |
|---|---|---|---|
| A | **The TUI edits filters, the daemon writes the file** | Saving is one key from Search; the daemon needs a careful config writer, which group editing can use later | **Proposed** |
| B | Filters are edited by hand only, as groups are today | Much smaller; the query must be copied out of the TUI, so saving is still a chore | Not proposed |
| C | The TUI writes the file itself | No new daemon methods; breaks the rule that the daemon owns configuration | Not proposed |

## 4. The file

```toml
[[filters]]
name = "Invoices this week"
query = "#invoice is:open due:<7d"

[[filters]]
name = "Missing amount"
query = 'has:"invoices from" not has:amount'
```

- Both keys are required strings. The order in the file is the order in the sidebar. An edit by hand
  applies to the running daemon at once, as for groups.
- **A name** is trimmed, not empty, on one line, and unique ignoring case. In a hand-edited file, a filter
  that breaks this is left out with a configuration warning, and of two equal names the first counts. So is
  one with a missing key, a value that is not a string or a key Twydo does not know. A git merge can easily
  produce such a file, and it must not stop the daemon *(my call)*.
- **A query** that is a string is not checked when the file is loaded, because whether it is right depends on the lists and
  the day. [§6](#6-a-filter-that-stops-working) says what a wrong one shows.
- The text is kept exactly as typed. List ids come from the server, so `list:<id>` means the same list on
  every machine and survives a rename; `list:<name>` does not survive one.

**Upgrade every machine first.** An older `tdo` refuses a config with a key it does not know. Once a file
with `[[filters]]` is pulled there, a running older daemon keeps its last good configuration and reports an
error, and it does not start again until upgraded. `config.md` and the release notes must say so.

### 4.1 Writing it

The only code that changes the config from the TUI today, list archiving, refuses a symlink. With a
stow-style dotfiles setup that would refuse every save. `tdo config init` already writes through one.
The new writer:

- follows the symlink and replaces its target atomically, so the link stays and the change shows up in the
  dotfiles repository, uncommitted. Committing and pushing remain the user's;
- changes only the filter concerned, keeping comments, order and formatting elsewhere. A new filter goes
  after the last one. Reordering moves whole `[[filters]]` entries among the places they already have, each
  with the comments directly above it, so tables between them stay where they are;
- reads the file afresh under the config lock, and refuses if that filter is no longer as the TUI showed it:
  `the filter changed; check it and try again`. Other changes in the file do not matter. Reordering refuses if the filters or
  their order are no longer as shown;
- refuses, with the reason and without writing, if the file cannot be parsed, is not writable, belongs to
  another vdir, does not exist (`tdo --vdir`), or has filters in the inline form `filters = [...]`;
- checks that the whole result still loads, and shows exactly the filters intended, before replacing anything.
  With two equal names in the file, a change that would bring the hidden one up is refused, and the message
  asks to fix the names in the file;
- keeps every byte it does not mean to change, line endings included;
- works on one target from start to end: if the link points elsewhere by the time of the replacement, it
  refuses.

`tdo config init` takes the same lock and refuses to write if the file changed while its questions were open.
The lock belongs to the path Twydo was given: two different links to one file are not protected from each
other.

Archiving moves to the same writer, so it works through a symlink too *(my call: it is the same code and
the same limit)*. It gets a commit of its own.

## 5. In the TUI

```
╭ Views ─────────────────╮╭ Invoices this week ─────────────────────╮
│ ▌ Inbox             1│2││ #invoice is:open due:<7d                │
│   Today             2│3││                                         │
│   Next 7 Days         5││ TODAY                                 1 │
│   All              2│10││ ▌↺ Pay water        Bills        Today  │
│   Done                2││ NEXT 7 DAYS                           1 │
│ ⌕ Search               ││ ▌↺ Pay electricity  Bills       28 Dec  │
│ ─ Filters ──────────── ││                                         │
│ ⌕ Invoices this week 1│2│                                         │
│ ⌕ Missing amount      !││                                         │
│ ─ Lists ────────────── ││                                         │
╰────────────────────────╯╰─────────────────────────────────────────╯
```

- **Sidebar.** Filters have their own heading, between Search and the lists. Without filters there is no
  heading. The count is `due│total` of the **open** tasks found, as for lists, so a filter for completed
  tasks shows none.
- **The view** has the rows, order and groups of Search, with the query as one dim line on top. Hidden and
  archived lists are searched too. Completing a task that then no longer matches removes it from the view.
  `/` filters the rows shown. Parents start collapsed.
- **`o`** works as in Search: a new task goes to the default list with no dates, and the status line says
  where it went when the filter does not show it. Guessing a tag or list from the query is left for later.

| Where | Key | What it does |
|---|---|---|
| Search, in the line or the results | `Ctrl-s` | opens the filter card with this query. An empty or wrong query cannot be saved |
| a filter's tasks, or the filter in the sidebar | `f` | opens Search with the filter's query, to try changes with live results |
| the sidebar, on a filter | `i` | opens the card to change its name or query |
| the sidebar, on a filter | `m` | starts moving it among the filters |
| the sidebar, on a filter | `dd` | asks `Delete filter "…"? Its tasks stay.`; `y` deletes |

- `f` replaces the query that Search held. From any other view it keeps it, as today *(my call)*.
- **The card** has two fields, Name and Query, and the keys of other cards. A wrong query shows its error
  there and is not saved. When Search was opened from a filter, `Ctrl-s` fills in that filter's name.
- **Saving under a name that exists** asks `Replace "…"?` first; `y` replaces its query in place, and any
  other key returns to the card. Renaming a filter to another one's name is refused.
- After a save the TUI opens the filter. If the save is refused, the card stays with the text and the
  reason. `u` does not undo filter changes: it undoes task edits only.
- If the open filter disappears from the file, the TUI goes to Today and says so. A rename made elsewhere
  looks the same, since the name is all that identifies a filter.
- **Moving** works as in [reordering lists](../../tui.md#reordering-lists): `↕` marks the filter, `j` / `k`
  (or `J` / `K`, the arrow keys) move it one place, `gg` / `G` to the top or bottom, `Enter` saves and `Esc`
  cancels. Filters stay under their heading. If the filters change meanwhile, the move is cancelled with a
  message. Unlike the order of lists, this one is in the config file, so other machines get it through the
  dotfiles repository. A filter left out for a bad or repeated name keeps its place in the file.

## 6. A filter that stops working

When its query cannot be read, for example because `list:bills` was renamed or deleted, the sidebar shows
`!` in place of the count. The view has no rows and shows the search error, `unknown list: bills`, with
`i in the sidebar to edit`. Nothing is changed in the file: the list may come back with the next sync. A
notice such as `no task has a tag named "x"` shows under the query, as in Search.

## 7. How it is built

- **`twydo-core`:** `filters` in the config, its warnings, and the shared config writer. Parsing, matching
  and layout are those of Search.
- **The daemon:** four methods, `filters.create`, `filters.update`, `filters.delete` and `filters.reorder`.
  Update and delete carry the filter as the client saw it; reorder carries all filters as it saw them and
  the new order of names. They return after the new configuration is published, also while a sync holds the
  task files. They are additions,
  so the protocol generation stays 8; with an older daemon the TUI says to restart it.
- **The wire:** an older client rejects unknown keys inside `config`, so `filters` travels beside it in the
  snapshot, as `unit_warning` does.
- **The TUI** runs the filters on its own snapshot, again when the data, the config or the day changes, and
  keeps the results: drawing the sidebar must not run every query on each frame. The two numbers also
  follow the clock, since a task due at 15:00 becomes overdue then.
- **Unchanged:** `views.list`, `views.get` and `tdo query`. The gateway refuses the new methods, so a phone
  or display sees no change.

Scripts keep their query in their own text *(my call)*: otherwise an edit in the TUI would silently change
what a script does. A `--filter` option can be added later.

Left to the builder: names, modules, how the TUI holds the open filter, and exact colours.

## 8. Order of work

1. The shared config writer, with archiving moved to it.
2. Filters in the config, the wire and the daemon methods.
3. Sidebar and view.
4. Saving, editing, moving and deleting.
5. `config.md`, `tui.md`, `tasks.md`, `protocol.md` and the config example; `tui.md` no longer says that a
   query cannot be saved.

All of it goes into one pull request.

## 9. Tests

- **Writer:** a relative and an absolute symlink stay links; comments and unrelated tables keep their bytes;
  quotes in a query; file permissions; each refusal leaves the file untouched; an unrelated edit made
  meanwhile survives.
- **Reordering:** comments move with their filter; filters with other tables between them; a left-out filter
  keeps its place; a stale order is refused; every key of a list move; a filter added during a move.
- **Config:** equal names, an empty name, a missing key, a wrong query; the order.
- **Daemon:** a stale filter; two clients; a hand edit applied live; the released schema still accepted; an
  older client reads the snapshot; the gateway refuses the methods.
- **TUI:** the same tasks as Search for the same text; counts after an edit and across midnight; a list
  renamed and back; the open filter removed; replace, rename and delete; a refused save keeps the text; a
  narrow and a short terminal.
- **By hand:** `mise run try` with sample filters. The real dotfiles setup is not touched by tests.
