# Issue 205: your own list order, synced across devices

## Intent

The sidebar shows the lists under "Lists" sorted by name, and under each `[[groups]]` heading
in the order the config file names them. Neither can be changed from the TUI, and neither
travels between machines. The user wants to choose the order of their lists and have every
device (each desktop and the phone's Views tab) show the same order.

## Goals

- The user sets the order of lists from the TUI sidebar.
- The order is stored on the CalDAV server, so every Twydo device shows it after its next sync.
- One explicit save per reorder; nothing reaches the server until the user confirms.

## Non-goals

- Reordering on the phone. List management stays desktop-only (`docs/gateway.md`); the phone
  only shows the new order, which it gets from `views.list` unchanged.
- Syncing groups. `[[groups]]` stays a local config setting.
- Moving a list into or out of a group from the TUI; that is still a config edit.
- Reordering the fixed entries (Inbox, Today, Next 7 Days, All, Done).
- Undo of a saved reorder (list renames and recolours have none either).

## Anti-goals

- A reorder that writes more of the server than it must, or writes it without the user's save.
- An order that differs between devices once each has synced.
- Breaking a config that uses `[[groups]]`.

## Constraints

- Server writes go through the existing list-operation path (`crates/twydo-core/src/lists/`),
  which is best-effort like rename and recolour: the server offers no atomic precondition, so a
  concurrent change on another device may be overwritten. Twydo reads back and confirms, and an
  interrupted save is recoverable through the card's existing pending-save choices.
- The user's CalDAV server keeps `calendar-order`: a user-approved probe (2026-12-19) on the
  synthetic test list set it, read it back, removed it and confirmed it gone, all with 207 and
  per-property 200; an unset property reads as 404 in its propstat. No further production
  server or phone round is authorized by this design; tests use the isolated test setup and
  `twydo-testdav`.

## Approaches considered

When a move reaches the server:

- **A. Each J/K press writes at once.** Matches subtask J/K, but every key waits on the server,
  needs a connection, and an interrupted series leaves a list halfway.
- **B. Instant local moves, background save.** Smoothest and works offline, but needs a new
  queue for collection properties and its own handling of a reorder made elsewhere before the
  save lands. Most machinery, most failure modes.
- **C. A move mode with one explicit save. Chosen.** Mirrors the list card's Save to CalDAV:
  moves are instant on screen, Enter writes once, Esc cancels, and failures reuse the existing
  pending-save recovery.

How groups fit:

- **Drop groups.** Considered because nobody uses them now; rejected because it removes built
  behaviour the user may want later and saves almost nothing.
- **One synced order, groups only add headings.** Confusing when a group's lists are not
  adjacent in the order.
- **One synced order applied within each heading. Chosen.** Groups decide membership and heading
  order; the synced order sorts lists inside each heading, including "Lists".

## Design (decided)

### Where the order lives

Each list's position is the CalDAV property `calendar-order` (namespace
`http://apple.com/ns/ical/`), the one Apple clients use. Twydo adds `"order"` to the
`metadata` line of its generated vdirsyncer config (`sync/vdirsyncer.rs`), so vdirsyncer keeps
an `order` file in each collection directory, beside `displayname` and `color`. The vdir loader
reads it into a new `Collection::order`. A value that is not an integer is treated as absent.

### Sidebar order

The fixed entries stay first: the visible Inbox, then Today, Next 7 Days, All and Done. Then each
`[[groups]]` heading in config order, then "Lists". Inside every heading, lists sort by
`order` ascending; lists without one come after those with one, by display name; ties break by
display name, then collection id.

Changed behaviour: the order of ids in a group's `lists = [...]` no longer sets their order; it
only says which lists belong to the group. `docs/config.md` says so.

`views.list` (and so the phone and the dashboard) follows automatically because it uses
`views::sidebar`.

### Move mode in the TUI

- `m` on an ordinary list in the sidebar enters move mode for that list. On a fixed entry or a
  heading it shows a short message instead.
- `j`/`k`, `J`/`K` and the arrow keys move the list one place within its heading; it stops at
  the heading's edges. `gg`/`G` move it to the top/bottom of its heading.
- While moving, the sidebar does not open the list under the cursor; the moved list stays
  selected and visibly marked, and the status line shows the keys (Enter save, Esc cancel).
- Esc restores the original order and writes nothing. Enter with the list in its original place
  leaves move mode and writes nothing.
- Enter otherwise saves to CalDAV, even when automatic sync is off, like the list card. On
  success the message confirms; on refusal the sidebar returns to the server's order and the
  message gives the reason.
- The help overlay and `docs/tui.md` list `m` under the sidebar keys.

### What a save writes

A save writes only the lists whose number changes:

1. If the heading's lists already all have numbers and an integer fits strictly between the new
   neighbours, only the moved list gets a new number.
2. Otherwise the lists of that heading are renumbered in their new order with evenly spaced
   integers, and each list whose number changed is written.

Hidden and archived lists, and lists in other headings, are not written.

Only the visible lists of the heading take part: hidden and archived lists are neither written
nor counted as neighbours (a hidden list keeps its number and, when shown again, lands wherever
that number falls). Existing numbers set elsewhere (another client, duplicates, negatives,
values out of range) are respected for sorting; when they leave no integer gap, or any is
outside `0..=i32::MAX`, rule 2 applies. Written numbers stay within `0..=i32::MAX` for other
clients' sake. *(Builder-check calls.)*

The first save in a heading that has unnumbered lists writes every visible list of that heading
(rule 2). This is intended.

### Protocol and daemon

A new daemon method (working name `lists.reorder`) takes the request id, the heading's list ids
in their new order and, for each, the state the client saw (the existing `WireListState`, gaining
`order`), so a list changed since the client loaded it is refused ("list changed; reload and try
again", as for a list edit) before anything is written. The daemon computes the writes (above) and runs one list operation
per changed list through the existing engine, sending a `PROPPATCH` of `calendar-order` and
confirming it by read-back, then updating the local `order` file. It is not offered to the phone
role. The protocol schema and `docs/protocol.md` are updated.

The daemon validates the ids against its own `views::sidebar`: they must be exactly the
visible members of one heading, else the request is refused before any write. The stale check
compares each list's client-seen state with the daemon's local state (the vdir) for every list
in the heading; each list actually written also gets the engine's existing per-operation
server check. A concurrent reorder on another device that touched only unwritten lists is not
detected; that is accepted as best-effort. The new field and method are additive (old clients
ignore `order`); no protocol generation bump unless the compatibility tests show one is needed.
*(Builder-check calls.)*

The engine runs one list operation at a time, so a save is a sequence of single-list
operations in a fixed order, stopping at the first refusal. If a save is refused or fails
part-way, the lists already written keep their new numbers; the rest keep the old ones. The
TUI reloads the order from disk and reports how many were saved; an uncertain operation shows
in the existing pending-save choices for that list. The daemon's reply says how many lists were
written; the lists after the failed one were never started.

No progress is persisted for the sequence as a whole. If the daemon stops during a save, the
job ends as interrupted and the TUI says so and shows the order the lists have on disk, without
a count. Each list's own operation record is already durable, so an operation left uncertain by
the stop is preserved and recovered through that list's pending-save choices; the tail of the
sequence is never retried automatically.
*(Builder-check call.)*

## Left to the builder

- The exact spacing of numbers when renumbering, and whether renumbering starts at the heading's
  current smallest number.
- The method name, the exact message wording, and the moved-list marker in the sidebar.
- Whether `same_metadata`-style comparison is needed for `order` (integers compared as numbers,
  not strings).

## Documentation to update

`docs/tui.md` (keys, move mode, best-effort wording), `docs/config.md` (`[[groups]]` order no
longer sets list order), `docs/sync.md` (the `order` metadata), `docs/protocol.md`,
`docs/gateway.md` if it names the sidebar order. `python3 tools/check_links.py` must pass.
