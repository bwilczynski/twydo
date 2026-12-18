# Next N days view design

Status: approved, 2026-12-18.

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
- A new task captured in Next 7 Days goes to the default list with no dates, as Next 3 Days
  did.

### Daemon protocol

- `ViewName::Next3Days` (`next_3_days`) is replaced by `next_days`, with a required `days`
  parameter (an integer from 1 to 365). `days` is refused (error kind `invalid`) for every
  other view. A missing or out-of-range value for `next_days` is refused the same way, as is
  done today for `list`.
- `views.list` sends `{view: "next_days", days: 7}` as the entry after Today. Its colour is
  null, as for the other main views.
- `views.get` with `next_days` returns the "Next N Days" title and captures to the default list.
- The view set is documented as open, so no new protocol generation is needed. My call: the
  gateway embeds the web app built with the same release, so no old phone code sends
  `next_3_days` to a new daemon. A stale request is refused as unknown, the documented
  behaviour.
- Dashboard (the display device's view): Tomorrow and Day After Tomorrow come from
  `NextDays(7)`'s groups. The user wants the display to follow the same rules as the TUI and the
  phone, so the dashboard has no special rule of its own. Accepted consequence: a task due
  tomorrow whose start is still in the future now appears there, as it already does in the
  upcoming sections.
- Refresh the generated protocol schema and the TypeScript types in `web/src/gen/`.

### Web app (`web/src/App.tsx`)

- Replace `next_3_days` with `next_days` in the known views. A saved view is valid when `list`
  is present exactly for `list` and `days` exactly for `next_days`. A saved `next_3_days` is
  already rejected as unknown, which falls back to the Views list. Add a test for that.

### Docs

Update `docs/tui.md` (sidebar sketch, keys, view rules, capture table), `docs/tasks.md`,
`docs/config.md` (`hidden`), `docs/protocol.md`, `docs/gateway.md`, `docs/architecture.md`
and `README.md`. `python3 tools/check_links.py` must pass.

## Left to the builder

- Exact test cases, and where the old Next 3 Days tests are adapted or replaced.
- Whether `days` is a `u32` or `u16` in the protocol type, within the 1–365 range.
