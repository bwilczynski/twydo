# Next N days view design

Status: approved, 2026-12-18. The tree layout and what follows from it on the dashboard are replaced by
the [predefined views design](2027-01-01-predefined-views-design.md).

## Intent

The sidebar's "Smart lists" section is left over from the port from 2Do. Its only entry, Next 3
Days, uses filtering rules of its own that match neither Today nor All. The user wants the section
gone. In its place is a Next 7 Days view among the main views, which filters the way All does and
is trimmed to the coming week. The wire contract should take the number of days as a parameter,
so a later view such as two weeks needs no protocol change.

## Goals

- No "Smart lists" heading in the TUI sidebar or in `views.list`.
- A Next 7 Days view placed right after Today: Inbox, Today, Next 7 Days, All, Done.
- Its membership is All's, trimmed by due date, so `show_in_all`, `hidden` and `archived` mean
  the same thing in both views.
- One parameterised view on the wire, `{view: "next_days", days: n}`, in place of `next_3_days`.

## Non-goals

- A config setting for n, or more than one Next N view in the sidebar. The sidebar shows n = 7
  only, set in code. Adding another view later is one more sidebar line.
- Changes to Today, All, Done or list views.

## Anti-goals

- A third set of membership rules. The view must stay "All, trimmed", not grow rules of its own.
- Breaking a phone that saved the old view. It must fall back, not show an error.

## Approaches

1. **Today, extended to a week:** Today's rules (`show_in_today`, overdue, started tasks) with
   the due window widened to 7 days. Not chosen.
2. **All, trimmed to a week:** chosen by the user. It has one rule: what All shows, limited by
   due date.
3. **Keep Next 3 Days as is and rename it:** rejected. It keeps the inconsistent rules this
   change exists to remove.

On the wire, the user chose a parameterised `next_days` view with `days` over a fixed
`next_7_days` value, so that adding a 14-day view needs no new contract.

## Design

### Core (`crates/twydo-core/src/views.rs`)

- `View::Next3Days` becomes `View::NextDays(u32)`.
- Membership for `NextDays(n)`: the task is All-eligible (`visible && show_in_all`), **open**,
  and has a due date no later than today + (n − 1) in the configured timezone. Overdue tasks are
  included. Undated tasks are excluded. Future-start tasks are included, as they are in All.
  Completed tasks are excluded, so the view has no Done section.
- Layout and sort are All's: the default sort, as a tree view with expansion, not the flat
  Today layout.
- Groups are All's due-date groups (`group_by` with `in_today = false`): Overdue, Today,
  Tomorrow, Day After Tomorrow, Next 7 Days, and so on for larger n. Existing buckets already
  cover any n.
- Name: "Next {n} Days", or "Next 1 Day" when n = 1.
- Sidebar: `[inbox] Today, NextDays(7), All, Done`, then groups and "Lists". The "Smart lists"
  heading and its entry are removed.
- Counts work unchanged through `eligible`.

### TUI (`crates/tdo`)

- Keys `1`–`4` become Today, Next 7 Days, All, Done, following the sidebar order.
- A subtask in the window whose parent is not in the view is a row of its own with its parent
  hint (`↳ parent`), as in All.
- A new task captured in Next 7 Days goes to the default list with no dates, as Next 3 Days
  did.

### Daemon protocol

- `next_days` is added, with a `days` parameter (an integer from 1 to 365). `days` is required
  for `next_days` and refused (error kind `invalid`) for every other view, except the alias
  below. A missing or out-of-range value is refused the same way, as is done today for `list`.
  `days: null` counts as absent, as `list: null` does today.
- `next_3_days` stays accepted as a deprecated alias for `{view: "next_days", days: 3}`, and
  takes no `days`. Removing it would be a breaking change under the schema check
  (`no_breaking_change_against_the_released_schema`, "enum value removed"), which would need a
  new protocol generation and would make open phone pages reload. Keeping the alias costs one
  match arm. The daemon never sends it, and the sidebar no longer lists it.
- `views.list` sends `{view: "next_days", days: 7}` as the entry after Today. Its colour is
  null, as for the other main views.
- `views.get` with `next_days` returns the "Next N Days" title and captures to the default list.
- The view set is documented as open, and only values are added, so there is no new protocol
  generation.
- Dashboard (the display device's view): Tomorrow and Day After Tomorrow come from
  `NextDays(7)`'s groups. The user wants the display to follow the same rules as the TUI and the
  phone, so the dashboard has no special rule of its own. Accepted consequence: a task due
  tomorrow whose start is still in the future now appears there, as it already does in the
  upcoming sections.
  Two further consequences, also accepted: a list with `show_in_all = false` no longer feeds
  Tomorrow and Day After Tomorrow (Today's sections still follow `show_in_today`), and a dated
  subtask under a parent in the view is listed with its parent, not as a dashboard row of its
  own.
- Refresh the generated protocol schema and the TypeScript types in `web/src/gen/`.

### Web app (`web/src/App.tsx`)

- Replace `next_3_days` with `next_days` in the known views. A saved view is valid when `list`
  is present exactly for `list` and `days` exactly for `next_days`. A saved `next_3_days` is
  rewritten to `{view: "next_days", days: 7}`, so the phone reopens the view that replaced it.
  This follows the existing rewrite of a saved `scheduled` view to `today`. An end-to-end test
  pins it.
- Requests and the view cache carry `days`, so 7- and 14-day views never share an entry.
- Known limitation, accepted: a phone page left open through the upgrade runs the old code,
  which drops `days` when opening the new sidebar entry and gets an error until it reloads.
  Bumping the protocol generation would force that reload, but it costs a breaking change for
  one rarely hit case.

### Import comparison

The import's self-check compared Today and Next 3 Days membership between the old and the new
account. The user has moved every device to the new format and will not import again, so the
Next 3 Days part of the comparison is removed: Today is compared as before. The legacy Next 3
Days membership rule goes with it. Removing the import as a whole is later, separate work.

### Docs

Update `docs/tui.md` (sidebar sketch, keys, view rules, capture table), `docs/tasks.md`,
`docs/config.md` (`hidden`), `docs/protocol.md`, `docs/gateway.md`, `docs/architecture.md`
and `README.md`. `python3 tools/check_links.py` must pass.

## Left to the builder

- Exact test cases, and where the old Next 3 Days tests are adapted or replaced.
