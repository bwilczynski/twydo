# Flat and tree layouts per view

2027-01-01 · [#328](https://github.com/bwilczynski/twydo/issues/328) · Design for approval

## 1. Purpose

In Next 7 Days the user plans deadlines with each matching subtask under its own date, then wants
to see the same work by parent. The [predefined views design](2027-01-01-predefined-views-design.md)
gives each view one fixed layout. Let the user switch the open view between the two for the rest of
the TUI session.

## 2. Decisions agreed with the user

- The layout lasts for the running TUI session. Saving it is
  [#337](https://github.com/bwilczynski/twydo/issues/337): no `:view save`, no new configuration
  key.
- Switching to a tree opens no parent: those that are collapsed stay so. The status line counts the
  matching subtasks this puts out of sight.

Everything else below is a proposal.

## 3. Approaches

- **A layout argument to the shared builder (chosen).** The TUI keeps the choice and passes it to
  `views.rs`, which already builds both layouts. Rows, counts and expansion stay in one place.
- **Regroup the finished rows in the TUI.** No core change, but a second set of placement rules
  that would drift from the first.
- **Hold the choice in the daemon.** Every client would share it, though it belongs to one session.

## 4. Commands

| Command | Effect on the open view | Status line |
|---|---|---|
| `:view tree` | Tree for this session | `tree · 3 matching subtasks under collapsed parents`, or `tree layout` when there are none |
| `:view flat` | Flat for this session | `flat layout` |
| `:view toggle` | The other layout | As above |
| `:view reset` | The built-in layout | `built-in layout: flat`, or `built-in layout: tree · 3 matching …` with the count |

Anything else, `:view` alone included, shows the usage. Completion and Help list the command. While
the layout differs from the built-in one, the Tasks title names it: `Next 7 Days · tree`.

The count is of matches, open or closed, that nest beneath a collapsed parent. The extra subtasks of
section 5 are not in it. It is given whenever a command leaves the view in a tree, except under `/`.

Each named view, Search, list and saved filter has its own choice. It survives navigation and
reloads and is gone when the TUI exits. A filter renamed in this TUI takes its choice along, and a
new query under the same name keeps it. A refused rename changes nothing. The choice of a filter that
is no longer in the configuration is dropped, so a later filter of that name starts afresh.

## 5. Rows

Matches, list scope, counts, groups and order within groups belong to the view and do not change
with the layout. The layout decides only which matches have a row of their own.

- **Flat.** Every match has one.
- **Tree.** A match whose parent also matches goes beneath that parent, in its group and in manual
  order. An open child of a closed parent keeps its own row, as in All today.

What else `Enter` reveals also belongs to the view, not the layout. Today, Next N Days, Done, Search
and filters add the parent's other open or recently closed subtasks. All and lists add nothing. So
undated steps stay reachable in a Next 7 Days tree, and no task appears twice.

Next 7 Days with the example of the earlier design, as a tree with the parent expanded:

```text
TOMORROW
  ▾ Prepare release
      Check notes           no due date
      Publish               due in 2 days
      Follow up             due in 14 days
    ✓ Draft outline
    × Book room
```

The count stays two. A flat list keeps its sort and groups, with `↳ parent` on each subtask.

## 6. Interaction

- A switch never changes which parents are expanded. A parent opened before, here or in another view
  that shares the state, shows its subtasks at once in the tree. Nothing collapses, since that would
  undo choices made in other views.
- The cursor stays on its task. If that task is beneath a collapsed parent, the cursor goes to the
  parent. This one rule also covers clearing a `/` filter, with or without results, and `Ctrl-o` to a
  view whose layout changed meanwhile.
- The `/` filter and marks stay. With `/` active a collapsed parent hides nothing, so the status line
  gives no count.
- `gf` finds its target in the effective layout of the destination list. It opens the parent only
  when the target is beneath it there, and only then does `Ctrl-o` collapse it again.
- When a reload puts the selected task beneath a collapsed parent because the family was reopened,
  that parent opens, in the expansion state of the open view. This holds in any tree and never for a
  task with a row of its own.
- `Enter`, `J`/`K`, `a`, the new row preview and the cursor after closing work follow
  the effective layout where they now assume the view's fixed one.
- `>>`/`<<` still need a list view and work in either layout.

## 7. Implementation

In `views.rs` split `Presentation` into a public `Layout` (`Tree`, `Flat`) and the view's grouping
and sort. `build_view`, `build_search` and the child place functions take the layout, and
`View::built_in_layout` gives the default. The TUI keeps a map from view to layout.

The daemon, phone, dashboard, `tdo query` and import comparison always pass the built-in layout. No
protocol, configuration or data change.

## 8. Acceptance checks

1. Switch Next 7 Days to tree, visit Today and return: still a tree, Today unchanged. Restart: flat.
   `config.toml` keeps its bytes throughout.
2. For every kind of view, both layouts have the same matching task IDs, counts and grouping rules.
   With all parents expanded no task appears twice.
3. In a tree a nested match is under its parent's heading. In flat it is in its own group.
4. Changing one list or filter leaves the others alone. Cover a filter renamed, refused a rename, given
   a new query and deleted, and a new filter under the old name after a rename and after a delete.
5. An undated step is reachable with `Enter` in a Next 7 Days tree.
6. Switch with the parent collapsed and already expanded: expansion is the same before and after, here
   and in Today. Repeat under `/`, then clear it, with and without results.
7. The count is one for the collapsed family in section 5 and two in All for an open and a recently
   closed child. An open child of a closed parent is not in it. Cover `tree`, `toggle` and `reset`.
8. `gf` into a tree and a flat list selects the target and opens a parent only when needed. `Ctrl-o`
   restores expansion, also after a layout change in between.
9. Reopen a family in a tree of a saved filter and in a flat list: the cursor stays on the subtask,
   and the flat list opens no parent.
10. Cover the title, usage and completion.
11. Flat lists sorted by due, start, title and creation keep their groups and order.
12. Existing tests of built-in layouts pass unchanged in meaning. Update `docs/tui.md`.
