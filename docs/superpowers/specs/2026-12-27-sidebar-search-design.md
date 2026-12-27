# Searching the sidebar

Date: 2026-12-27. Status: approved by the user on 2026-12-27.
Issue [#261](https://github.com/bwilczynski/twydo/issues/261).

With many lists and saved filters, reaching one means pressing `j` or `k` until the cursor gets there. This
design makes `/` in the sidebar narrow its entries by name, so that `/inv` and `Enter` land in the tasks of
"Invoices this week". It changes only the TUI: no protocol, config or phone change.

## 1. Goals, non-goals, anti-goals

**Goals**

- Reach any sidebar entry, saved filters above all, with a few letters and `Enter`.
- Changing your mind costs nothing: `Esc` leaves the tasks pane as it was.

**Non-goals**

- Hidden and archived lists: they are not in the sidebar, and `:list` opens them.
- Matching heading names, notes, tags or a filter's query; fuzzy matching or ranking.
- Previewing matches in the tasks pane, and a sidebar that stays narrowed.

**Anti-goal:** opening an entry other than the one shown as selected.

## 2. Approaches

| | Approach | Trade-off | Outcome |
|---|---|---|---|
| A | **Narrow while typing; `Enter` opens the match and ends the search** | One `Enter` to the tasks. To see what a match holds you have to open it | **Chosen by the user** |
| A2 | Narrow as `/` does on tasks: `Enter` keeps the filter, then `j`/`k` show each match | Compares similar filters. Costs a second `Enter`, and showing a view resets the task cursor and task filter of the one left | Not chosen |
| B | Keep the sidebar whole and jump between matches with `n`/`N` | Keeps the surroundings. Unlike `/` on tasks, and more keys | Not chosen |

## 3. Behaviour

```
│ ─ Filters ──────────── │
│ ⌕ Invoices this week 1│2│  ← selected
│ ─ Lists ────────────── │
│ ▌ Invoices archive   4 │

 SEARCH  /inv
```

**Opening.** `/` with the sidebar focused opens the `/` prompt in the status line, empty. The sidebar is
whole and its current entry stays selected. Help, the errors and the conflicts close, as with `f`. In the
other panes `/` filters tasks as before; from the sidebar that is now `l`, then `/`.

**Matching.** An entry matches when the typed text is any part of its name, ignoring case. This covers views,
Search, lists and saved filters. The full name counts, also where the sidebar cuts it off. Matches keep
their order, counts and marks, and a heading is shown only above a match.

**Selection**

- Each change of the text, a paste included, selects the first match.
- Without text the whole sidebar is shown, with the entry `Esc` returns to selected.
- `↑` and `↓` move between matches and stop at the ends. `j`, `k`, `n` and `N` are typed.
- With no match the sidebar says `No matches`, dim, and nothing is selected.
- The sidebar scrolls to keep the selected match in view.

**Keys that end it**

| Key | Effect |
|---|---|
| `Enter` | Does what `Enter` in the sidebar does today for the selected entry: opens it and focuses its tasks. The whole sidebar is back, with the cursor on that entry |
| `Enter`, nothing selected or no room for any row of the sidebar | Nothing; the prompt stays open |
| `Esc` | The whole sidebar is back, with the cursor on the entry the search started on |

`Enter` therefore keeps the task filter and cursor when the entry is already open, and on Search with an
empty or wrong query it goes to the query line. All other keys edit the text as in any text field.

**The tasks pane** does not change until `Enter`: the view, its cursor, expanded parents and its own `/`
filter stay. Today `/` in the sidebar clears that filter; it no longer does.

## 4. Changes while typing

A sync, another client or an edit of `config.toml` can change the entries while the prompt is open.

- The selection belongs to an entry, not to a position. While the entry still matches it stays selected,
  wherever it moves.
- If it is gone or no longer matches, nothing is selected, also when other matches are shown. `Enter` does
  nothing until `↑`, `↓` or a change of the text selects one; either arrow selects the first match.
- If the change arrives after the last frame was drawn, `Enter` opens nothing when the selection is no longer
  what was on screen: another entry or none, another name (a renamed list), or a filter with another query.
  `the view changed; check the selection and try again` then stands behind the typed text, cut to the room
  there, until the next key. The text and a surviving selection stay, so a second `Enter` opens it.
- After `Esc`, the cursor is where a reload would have put it without the search.
- Losing the open view, a deleted list or filter, takes the tasks pane to Today as usual. The prompt stays
  open with its text, and its selection follows the rules above.

## 5. Text on screen and docs

- The sidebar's hints gain `/ find`.
- Help says that `/` finds an entry in the sidebar, and searches the view elsewhere.
- `docs/tui.md`: the key table, and the Saved filters section, which mentions `/` as the quick way there.

## 6. Left to the implementation

- The search has its own mode and state beside the task filter, holding the selected entry, not an index. The real
  sidebar cursor does not move while typing, which gives `Esc` its behaviour.
- `sidebar_entries` stays the whole sidebar, because `:list`, moves and reloads read it. Drawing and
  the search's keys share one narrowed list.
- The prompt's pasting and key handling must not write into the task filter.
- The check of what the last frame showed (`app/drawn.rs`) also covers the search's selected entry.

## 7. Tests

With synthetic names, through the key handler and the renderer:

- matching of a view, a list and a filter, ignoring case; a name cut off on screen; headings; `No matches`;
- first match after typing and after a paste; arrows and their ends; the starting entry after deleting the text;
- `Enter` on another entry, the open one, Search with an empty query, and with no match;
- `Esc` keeping the view, task cursor, task filter and expanded parents;
- a reload that moves, renames or removes the selected entry, or changes the selected filter's query, before
  and after the next frame, with the warning on screen; surviving matches with none selected, then an arrow;
- the open filter deleted while another entry, or that filter, is selected; deleting the text after that;
- no room for a row of the sidebar;
- `/` in Tasks and Details unchanged; a selected match below the visible part of a short sidebar.

Afterwards, a try by hand with `mise run try` and several synthetic filters.
