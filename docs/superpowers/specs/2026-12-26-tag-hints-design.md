# Showing the tags that exist

Date: 2026-12-26. Status: approved by the user on 2026-12-26. Issue #243.

Why, in the user's words: "when tagging a task, I forget which tags exist", and on the search form a
hint is missing when looking for a specific tag. Builds on the [tags design](2026-12-25-tags-design.md)
and the [search design](2026-12-25-search-design.md). Points marked *(my call)* are proposals.

## 1. Goals, non-goals, anti-goals

**Goals:** see the existing tags while typing one, on the card's Tags row and in the Search line; finish
a name with `Tab`; notice a typo before saving it; list all tags with `tdo tags`.

**Non-goals:** tags in the sidebar, renaming a tag everywhere, hints on the phone, hints for field or
list names, a warning when `tdo op --tag` makes a new tag, shell completion.

**Anti-goals:** a completion that writes something the user did not see in the field; a card that needs
more keys than today for someone who ignores the hint; a query whose meaning changes.

## 2. Approaches

| | Approach | Trade-off | Outcome |
|---|---|---|---|
| A | **A hint line, `Tab` completes** | Stays out of the way; a long list needs a letter or two typed | **Chosen by the user** |
| B | A picker with tags to tick | Shows every tag; an extra step on each edit, covers the results, needs its own way to make a tag | Not chosen |
| C | The hint line without completion | Smallest; names and their quotes are still typed in full | Not chosen |

## 3. Which tags, in which order

- The tags of every task the client has: any status, any list, hidden and archived ones too. They are
  collected from the snapshot; nothing is stored.
- Names are one entry when the search takes them for one: trimmed, in lowercase, and with a control
  character read as a space. When tasks spell it differently, the most used spelling is shown; on a tie,
  the first in code point order *(my call)*. The card takes the most used spelling it can write.
- A tag's count is the number of tasks that `#tag` finds, each once, so completed copies of a repeating
  task count.
- **Matching** ignores case and takes the whole name the cursor is in, also when the cursor is in the
  middle of it. Names that start with the typed text come first, then names that contain
  it. Within each group: highest count first, then by name.

## 4. The card

```
│ │ Tags    invoice, pa█                          │ │
│ │         pay later, paid, parents          Tab │ │
```

- While Tags has focus, one dim line under it lists tags. The line is always there then, so the card
  does not change height while typing.
- It is about the name the cursor is in, between two commas, read exactly as a save reads it: one leading
  `#` is dropped, and quotes only when they follow it and are closed. The first line that fits decides:

| The name at the cursor | The line | `Tab` |
|---|---|---|
| empty | the most used tags | next field, as today |
| a whole existing tag, in the row already or not | blank | next field |
| part of one or more tags | those tags, and `Tab` at the right edge | replaces the name with the first one |
| matches nothing, but could be a tag | `new tag` | next field |
| matches nothing and is no valid name | blank; a save says why, as today | next field |

- With no tags on any task and nothing typed, the line says `no tags yet`.
- Tags already in the row are left out, and so are those the row cannot write: with a comma, a leading
  `#`, or more than 30 characters.
- The names are separated by commas, which no name in the row can hold, so that a tag called
  `paid · parents` does not look like two.
- Only whole names are listed, as many as fit, then `…`. If not even the first fits, it is
  cut.
- **Only what was seen is completed.** `Tab` takes the name that the last drawn screen showed first and in
  full. When that name was cut, or the card is too short for the line, `Tab` goes to the next field and
  no `Tab` is shown. The same holds in Search, where it then does nothing.
- `Tab` replaces everything between the commas but the spaces around it, a leading `#` included. The cursor
  then stands behind the name, with no comma added. A second `Tab` goes to the next
  field, since the name is now whole.
- `Enter`, `Ctrl-s`, `↓`, `↑` and `Shift-Tab` never complete. To make a new tag `pay` when `pay later`
  exists, leave the row with one of them, or type a comma first.
- When `Tab` would complete, the footer and the status line say `Tab complete` instead of `Tab next`.

## 5. The Search line

```
› is:open #pa█
  #"pay later" 4 · #paid 2 · #parents 1       Tab
```

- The hint shows while the cursor is in a tag term: `#…`, `#"…`, `tag:…` or `tag:"…`, also after `not`
  and with the quote still open. A `#` in quoted text or in a field's value (`invoice: #12`) is not
  one: the query parser decides, not a second set of rules.
- It uses the line under the query, where errors and notices go. While there are matches to show it
  replaces them, such as `# needs a tag name` for a lone `#`. If the name is whole or nothing matches,
  the line is theirs again, so a typo gives today's `no task has a tag named "pya"`.
- Tags are written as the search reads them, each with its count.
- `Tab` replaces the whole name with the first match and keeps the form: `#pay` becomes `#"pay later"`,
  `tag:pay` becomes `tag:"pay later"`, and a tag called none becomes `tag:"none"`. The name is quoted if it
  needs to be or was already: in `#"pa"is:open` the quotes are what ends the term. The other terms keep
  their meaning. Only a name that is partly typed is completed; otherwise `Tab` does nothing, as today.
- `tag:none` without quotes, in any case, is the filter for tasks without tags. It is whole and has no
  hint, also when a tag's name contains it.
- Results still change with every key and still need the whole tag: `#pa` finds nothing until it is
  completed. The hint does not make a tag term match parts.
- A pane too short for the line under the query has no hint *(my call)*.

## 6. `tdo tags`

```
$ tdo tags
12  #invoice
 4  #"pay later"
```

- Highest count first, then by name, written as the search reads them. Without tags it prints
  `no tags` to stderr and nothing to stdout.
- `--json` prints `{"schema": 1, "healthy": true, "problems": [], "tags": [{"name": "pay later",
  "tasks": 4}]}`, with plain names. `healthy` and `problems` mean what they do in `tdo query`.
- Without `--json`, problems go to stderr and the tags are still printed.
- Exit codes are those of `tdo query`: `0` when answered, `2` when the daemon cannot answer.
- It asks the daemon for `tasks.query` with `not tag:none` and counts the answer itself. The protocol
  does not change, and no daemon has to be upgraded *(my call)*.

## 7. Left to the builder

Collecting, matching and finding the tag term at the cursor belong in `twydo-core`, shared by the card,
the Search line and the command. Names and signatures are open.

## 8. Tests and docs

- Core: spellings and counts, order, matching, names the card cannot write, the term at the cursor for
  every form in §5 and for the texts that only look like one. Each completion is parsed again as a whole
  query and must find that tag, with the other terms unchanged.
- TUI: every row of the table in §4, a second `Tab`, `Enter` on a half-typed name saving it as typed,
  narrow and short cards, and the line shared with errors and notices.
- CLI: text, `--json`, no tags, an unhealthy answer; each count equals the tasks `tdo query` finds.
- Docs: `docs/tui.md` (Tags, Search) and `docs/tasks.md` (Tags, `tdo tags`).
