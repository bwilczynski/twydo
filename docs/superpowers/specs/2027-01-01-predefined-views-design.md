# Predefined views and search filters

2027-01-01 · [#322](https://github.com/bwilczynski/twydo/issues/322) and
[#321](https://github.com/bwilczynski/twydo/issues/321) · Design for implementation

## 1. Purpose

A parent due tomorrow with two undated steps currently cannot be expanded in
Next 7 Days. Enter claims the steps have their own rows, yet neither appears.
A saved filter for `is:open due:<7d` finds the same parent and lets the user
see both steps. The difference comes from how the view places children.

Give built-in views and queries a common way to select tasks and present the
results. A user should be able to predict which tasks count, where to find a
dated subtask and what expanding a parent will show.

## 2. Decisions agreed with the user

- Two layouts. All and individual lists use a tree. Today, Next N Days, Done,
  Search and saved filters use a flat layout.
- Three grouping modes for flat results. Today keeps its special groups, Done
  groups by closure day, and the rest group by due date.
- Every flat view gives each match its own row. Parents start collapsed.
  Expanding reveals all remaining open subtasks, including undated and
  future-start ones, plus those closed in the last 30 local calendar days
  including today. The same window applies to completed and cancelled
  recurrence copies. Today loses automatic expansion even for undated steps.
  Done can reveal an open child under a closed parent.
- In All and lists too, children closed in the last 30 days stay beneath their
  open parent, in manual order, rather than under Done (added after the first
  implementation, when the two layouts proved confusing side by side).

These replace the Today expansion rules in the
[own data model design](2026-12-09-own-data-model-design.md), the Today
exception requested in #321, and the tree layout and associated dashboard
behavior in the [Next N Days design](2026-12-18-next-days-view-design.md).
The [Search](2026-12-25-search-design.md) and
[saved filter](2026-12-27-saved-filters-design.md) layouts supply the model
for flat results. Their nested history now follows the same 30-day rule.
Remaining implementation choices below are proposals.

## 3. What each view matches

Apply list scope and the task predicate to each task independently, including
subtasks. Use one snapshot, configured time zone and instant for each evaluation.
Keep the existing membership rules and named views.

| View | List scope | Task predicate | Presentation |
|---|---|---|---|
| Today | Visible, `show_in_today` | Open and either due by the end of today or started by now | Flat · Today |
| Next N Days | Visible, `show_in_all` | Open with local due day before today + N days | Flat · Due |
| Done | Not hidden, `show_in_done`, including archived | Completed or cancelled | Flat · Closed |
| Search and saved filters | All lists, including hidden and archived | User query | Flat · Due |
| All | Visible, `show_in_all` | Open or recently closed | Tree · default due sort |
| Individual list, including Inbox | Selected list | Open or recently closed | Tree · list sort |

Visible means neither hidden nor archived. Recently closed means closed during
the last 30 local calendar days including today. A date-only start is reached at
the start of that day. A timed start is reached at its instant. A task due today
qualifies for Today even if its start is later today.

Next 7 Days is `is:open due:<7d` within its list scope. Overdue tasks and tasks
starting in the future qualify. Undated tasks do not. Use calendar days across
DST. Keep N from 1 through 365, the sidebar at 7 and the existing legacy alias.

Count matching open tasks, including independently matching children, with the
existing due-or-overdue subtotal. Done counts closed matches with no due subtotal.
Search and saved filters keep their existing result totals and open counts.
Opening a parent never changes membership, counts, badges or notifications.

## 4. Rows and expansion

### Flat

Each match has a top-level row, even when its parent matches. Show the parent
hint on an independent subtask. For expansion, skip children with independent
rows first. Of the rest, insert open or recently closed children immediately
beneath the parent in manual item order. Reuse `Clock::recently_closed` from All
and lists. A missing closure date cannot qualify a closed child for expansion.
The window applies only to extra nested rows. Done, Search and saved filters
still show older or undated closed matches independently. There is no count
cap in this version. If frequent repeats make expansion noisy, a later change
could also limit the number of recent closed children per parent.

Nested children
stay in the parent's group and retain their actual dates and status. Collapsing
hides only those inserted rows. A child matching without its parent still appears
on its own. Use the existing family relationships and read-only protections.

For example, consider Next 7 Days with a parent due tomorrow. Its five children
are undated, due in 14 days, due in two days, completed today and cancelled yesterday, respectively.
The expanded result looks like this.

```text
TOMORROW
  ▾ Prepare release
      Check notes           no due date
      Follow up             due in 14 days
    ✓ Draft outline
    × Book room

DAY AFTER TOMORROW
    Publish                 ↳ Prepare release
```

The count is two. Collapsing leaves Prepare release and Publish. If Follow up
moves into the window, it moves to its own date group and the count becomes
three. It disappears from the nested rows in the same refresh.

### Tree

Nest matching children beneath a matching parent, even across active date
buckets, with open and recently closed children together in manual order. Two
kinds of children get independent rows: an open child of a closed parent, which
keeps it out of the Done section, and a child whose parent does not match. Closed
copies of a repeating child take no part in reordering: J and K pass over them,
and a task added beside one goes to the end. Preserve per-list sort direction,
start and due grouping, ungrouped title and creation sorts, the Done section
and manual order beneath parents.

### Expansion state

Collapsed is the default when no explicit choice exists. Keep ordinary views'
shared expansion state and the separate Search and saved filter state with
their existing reset rules. Switching views does not discard an explicit choice
in shared state. Adding a child and following a task may still open its parent.
Preserve restoration after following and any subsequent manual toggle.

## 5. Grouping and order

Only independent rows determine groups. Omit empty groups. Keep existing
tie-breakers and local time comparisons. A timed deadline becomes overdue
strictly after its instant, a date-only deadline on the following local day.

| Mode | Groups in display order | Order within groups |
|---|---|---|
| Due | Overdue, Today, Tomorrow, Day After Tomorrow, Next 7 Days (+3–6), Next 2 Weeks (+7–13), Next 30 Days (+14–29), Future (+30 onward), No Due Date, Done | Open by due ascending, timed before date-only on the same day. Closed newest first in Done |
| Today | Overdue, In Progress, Later Today, Today | Due ascending, undated last |
| Closed | Today, Yesterday, then earlier closure dates newest first. Missing closure timestamps follow without a heading | Newest closure first, completed and cancelled together |

In Today, overdue wins. In Progress holds started tasks due after today or
undated. Later Today holds timed deadlines today at or after now. Today holds
date-only deadlines today. A started task due tomorrow thus appears in In
Progress in Today and Tomorrow in Next 7 Days. A saved filter containing only
closed matches still uses Due and shows one Done section.

## 6. Implementation proposal

In `crates/twydo-core/src/views.rs` keep the existing layout builder. Give it
a set of matches and one presentation choice, `Tree(Sort)` or `Flat(GroupBy)`,
where `GroupBy` is Due, Today or Closed. Replace the automatic expansion flag
and per-view flat child tests with the single rule in §4. Use the same row
decisions for rendering, expansion feedback and finding nested children.
Store just the set of expanded parent UIDs in each expansion state. Remove the
separate collapsed set. Adapt follow/return and refused-clone restoration to
preserve explicit toggles and restore previously open families.

Represent built-in filters in code. Share typed status and local due-day tests
with `search.rs`, including the exclusive cutoff used by Next N Days. Compute
the cutoff once per evaluation. Keep the one Today predicate for rows, counts,
dashboard, badge and notifier. Retain per-task evaluation for capture feedback.
Pass search hits directly to the same layout builder. Keep query parsing at
the user-input boundary.

Keep the [import self-check](../../import.md) independent of presentation.
In `crates/twydo-core/src/import/compare.rs`, replace the fully expanded Today
rendering with a comparison helper preserving the pre-change set at each sample
instant. Include Today matches and recursively include their open children
without a future start. Never add a closed or future-start child solely because
it can now be expanded. Preserve the frozen legacy calculation, allowed
differences and blocking checks.

Generating query strings for every view would require new syntax for alternative
conditions, exact start instants and closure history. Defer those extensions,
`in:today`, configurable grouping and changes to saved filter storage. No new
public query syntax, protocol fields, data migration or CalDAV writes.

## 7. Clients and interaction

- **TUI.** Keep names, keys, capture destinations and date defaults. Enter edits
  a leaf and toggles a parent with nested children. With none to nest, report
  that all children have their own rows only when true. Otherwise distinguish
  all excluded from some separate and some excluded. This remains relevant in
  trees and flat views with older closed children. Base the explanation on
  view membership. Update the TUI row renderer to draw parent hints for
  independent Done subtasks too, with and without the local filter.
- **Cursor after closing work.** After a successful completion or cancellation,
  including completing or skipping a repeat whose live task advances, select
  the next still visible open task in the previous visible order, otherwise
  the nearest preceding one. Track identity across refresh and exclude the
  acted-on UID from both searches. A newly nested copy cannot displace the
  target. If neither exists, keep the existing fallback. Preserve selection
  on refused writes.
- **Finding and editing.** Preserve [#312](https://github.com/bwilczynski/twydo/issues/312).
  The local `/` filter searches what expansion would reveal even under collapsed
  parents, using the same history window for nested rows. Keep independent
  matches searchable regardless of age. With the filter active Enter on a
  parent explains the filter instead of toggling. Preserve expansion on clear
  and when adding under the filter. `J` and `K` reorder only nested siblings in the same
  section. On an independent child, `a` targets its actual parent when addable,
  including when the parent is absent. Preserve existing write restrictions.
  For a new task outside Next N Days retain the specific list, missing due date
  or later due date explanation.
- **Phone.** Keep `views.get` using default expansion. Return the same independent
  rows as a fresh TUI view. Today loses automatically shown steps. The task
  screen continues to provide subtasks. No new phone expansion control.
- **Dashboard.** Keep top-level rows only. Today supplies its current groups,
  Next N Days supplies Tomorrow and Day After Tomorrow, All supplies Upcoming.
  A child due tomorrow or the day after now reaches its own day even when its
  parent matches. Keep Upcoming unchanged. A child due in five days nested
  under a matching open parent in All still has no separate Upcoming row.
  Preserve UID deduplication and section precedence, including a started child
  already shown in Today's In Progress.

## 8. Acceptance checks

1. Compare Next N Days match IDs, order, groups and counts with the scoped
   query for N = 1, 7 and 365. Cover overdue, today, last included and first
   excluded days, future starts, no due date, midnight across zones, DST and
   each list exclusion. Check that unrestricted Search still finds excluded lists.
2. Exercise the family in §4 collapsed, expanded and after changing a date.
   Include a matching child without its parent. Assert each UID appears once,
   parent hints, manual order and unchanged counts across expansion. Test
   ordinary children and recurrence copies closed today, 29 and 30 local days
   ago, and missing closure dates. Only today and 29 days ago qualify for
   nesting. Verify older direct matches remain visible in Done, Search and
   saved filters and that Enter explains when all remaining history is hidden.
3. In Today cover timed boundaries, a started undated task and a future-start
   task due today. Check initial collapse with undated steps, all eligible
   children on expansion and stable counts across all Today consumers.
4. In Done cover an open child, a separately matching closed child, archived
   lists, parent hints with and without `/`, missing closure time and newest-first grouping. Compare with Search's
   single Done group. Preserve tree sorting and 30-day history.
5. Check Enter in all three no-nesting cases, local filtering, add and reorder
   on nested and independent rows, capture explanations, shared expansion,
   Search and filter resets, and follow/return with a manual toggle.
6. Verify daemon and phone default rows, legacy requests, dashboard day
   placement and deduplication. Cover siblings due in two and five days.
7. Complete and cancel a nested step that stays visible and an independent
   child that moves under its parent. Check the next open task by identity,
   including the preceding fallback at the end and with `/` active. Complete
   and skip a repeating subtask whose closed copy nests above the next task.
   Verify selection stays with that next task even as the live repeat advances.
8. Test import comparison with a Today parent and completed, cancelled,
   future-start and open undated children. Verify unchanged comparison results
   and that a genuine unexplained difference still blocks import. Use isolated
   synthetic fixtures only. No live import or account access.
9. Update the TUI, task, gateway and protocol guides for changed behavior.
   Run the project lint and test suites and `python3 tools/check_links.py`.
