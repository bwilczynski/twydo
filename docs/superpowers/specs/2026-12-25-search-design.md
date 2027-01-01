# Search across lists: one query for the user and for scripts

Date: 2026-12-25. Status: approved by the user on 2026-12-25; built. Which closed
subtasks an expanded parent shows is now in the [predefined views design](2027-01-01-predefined-views-design.md).

Decided by the user: one query language for the TUI and scripts; a view of its own for searching
across lists, while `/` stays the search inside the open list; search in titles and custom fields,
later in tags; a capital letter makes a search case-sensitive; a `not` operator; approach 1 below; the
forms taken from GitHub and Kibana in [§3.1](#31-an-existing-language).
Points marked *(my call)* are proposals.

## 1. Why

Tasks can be found only by a plain text match inside the open view, and scripts cannot ask for tasks
at all. The user wants to find tasks by a field, such as `supplier: Company1`, or invoices that have
no amount yet. The bills script (`2026-12-24-bills-from-email-design.md`, pull request 232) needs the
same questions answered as JSON.

## 2. Goals, non-goals, anti-goals

**Goals:** the same text finds the same tasks in the TUI and in `tdo query`; field names work as
filters without any setup; tags, `or` and brackets can be added later without changing what a working
query means today.

**Non-goals for this version:** tags (they came with the [tags design](2026-12-25-tags-design.md),
which added their terms to §4); saved searches; `or` and brackets; comparing amounts or other
field values as numbers; fuzzy search; the phone; the `--if-rev` edit guard, which belongs to the
bills work.

**Anti-goals:** a mistake in a query that looks like "nothing found"; a task left out by a hidden
default; a change to how `/` works.

## 3. Approaches

| | Approach | Trade-off | Outcome |
|---|---|---|---|
| 1 | **Search code in `twydo-core`**, run by the TUI on its own snapshot and by the daemon for `tdo query` | Results on every key, one set of rules; a small parser to maintain | **Chosen by the user** |
| 2 | Search only in the daemon | One place that runs it; a request per key, and no results while the daemon restarts | Not chosen |
| 3 | A search index (SQLite full-text) | Fast on huge collections; a second copy of the data to keep in step, no help with dates | Not chosen |

### 3.1 An existing language

No existing language or parser fits as it is, so the parser is our own and the syntax follows
[GitHub issue search](https://docs.github.com/en/issues/tracking-your-work-with-issues/using-issues/filtering-and-searching-issues-and-pull-requests)
and Kibana's [KQL](https://www.elastic.co/docs/reference/query-languages/kql) where they have an answer:

- From GitHub: `is:`, `has:`, a space as "and", comparisons after the colon (`due:<7d`), and
  `field.<name>:` for custom fields.
- From KQL: `not` as a word in any case, a space after a field's colon, `\"` in quotes, and the order
  `not`, `and`, `or`.
- Our own: `supplier: x` without `field.`, the rule for capitals, and values matched in part.

GitHub's syntax alone was not chosen: it would need `field.supplier:` for every field and `-` for `not`.
Two Rust parsers were read, not run. `tantivy-query-grammar` takes lowercase `not` and `or` as text, has
no quoted field names, does not read a space as "and", and its errors do not help the user.
`mail-query` has a fixed set of fields.

## 4. The query

A query is a list of terms separated by spaces. A task is found when **all** of them match.

| Term | Matches |
|---|---|
| `electricity` | the text in the title, the notes or any field value |
| `"pay rent"` | the same, for text with spaces, or text that would otherwise be a filter |
| `supplier: Company1` | the `Supplier` field contains the text |
| `#invoice`, `#"pay later"`, `tag:invoice`, `tag:"pay later"` | a task with this whole tag ([tags design](2026-12-25-tags-design.md)) |
| `tag:none` | a task without tags; `#none` and `tag:"none"` are the tag called none |
| `"invoices from": billing@` | the same, for a field name with spaces |
| `has:amount`, `has:"invoices from"` | the field exists and has a value |
| `is:open`, `is:done`, `is:cancelled`, `is:repeating` | the status, or a task with a repeat |
| `list:bills`, `list:"Home bills"` | the list with this whole id or name |
| `due:<7d`, `due:<=fri`, `due:>today`, `due:>=2026-12-01`, `due:tomorrow` | the due day, compared with a date |
| `due:none` | no due date |
| `field.due: x`, `field."start date": x` | always the custom field; needed when its name is also a filter (`is`, `list`, `has`, `due`, `tag`) or reserved ([§4.4](#44-room-to-grow)) |
| `not` before any term | the opposite of that one term |

Invoices without an amount: `has:"invoices from" not has:amount`.

### 4.1 Rules

- **Capital letters.** If all searched text in the query is lowercase, case does not matter. One
  capital anywhere in it makes the whole query case-sensitive: `Company1 pay` does not find "Pay".
  Searched text means words and field values. Field names, list names, tags and filter words always
  ignore case, and a capital in them does not count *(my call: field names are already unique ignoring
  case)*. Accents always count, as with `/`.
- **`not`** applies to the next term only: `not pay rent` means without "pay", and with "rent". It
  must be followed by a term. `"not"` in quotes is the word.
- **A task without the field** does not match `supplier: x`, so it does match `not supplier: x`.
- **Spaces.** One or more spaces may follow a field's colon. The value is then the next word or quoted
  text: `supplier: Company 1` looks for `Company` in the field and `1` anywhere. Built-in filters take
  no space.
- **Values are parts, names are whole:** `supplier: comp` finds `Company1`; `supp: comp` does not.
- **Quotes.** Inside quotes `\"` is a quote and `\\` a backslash. Any other backslash, and every one outside
  quotes, is an ordinary character.
- **Lists.** Case is ignored. An id wins over a name, so `list:<id>` in a script always means that list.
  If several ids, or several names, are equal, the query is an error. If the list with that id is deleted
  and another list has the name, the query then means the other one.
- **Repeating** means that the task has a repeat rule, also one that Twydo cannot edit.
- **Dates** use the words of the date field (`today`, `tom`, `fri`, `7d`, `2w`, `15th`, `2026-12-01`),
  without times, in the configured time zone. `due:<7d` is the same window as Next 7 Days. A task
  without a due date matches no comparison. The due is the one in force, also when only this
  occurrence was moved.
- **Unclear fields** ([data-model.md](../../data-model.md#custom-fields)). A field whose kind is
  unknown has no readable value, so no text matches it. `has:` counts it as having a value, so
  `not has:amount` never offers a task whose amount is only unreadable. With two fields of one name,
  either can match. A value of only spaces is no value.

### 4.2 Everything is searched

A query looks at every readable task: open, completed at any time and cancelled, in every list,
hidden and archived ones included *(my call)*. `is:open` or `not list:old` narrows it. A default that
left some out would make the script miss a duplicate invoice, and make you think a task is gone.

### 4.3 Mistakes

An **error** means that the query cannot be answered. The message says what to write instead:

| Query | Message |
|---|---|
| `or`, `(`, `amount:>100`, `start:` | reserved for later: see [§4.4](#44-room-to-grow) |
| `due:<banana` | `can't read date "banana"` |
| `due<7d` | `write due:<7d` |
| `-is:done`, `-paid` | `write not is:done`, or quote the text; a `-` alone is a word |
| `no:amount` | `write not has:amount` |
| `is:late` | `unknown is:late; use open, done, cancelled or repeating` |
| `list:nope` | `unknown list: nope` |
| `list:bills`, when two lists have that name | `several lists are named bills; use the id` |
| `#` with no name | `# needs a tag name` |
| `""`, `has:""`, `#""` | `nothing between the quotes` |
| `not not x` | `write a single not` |
| `supplier:` | `supplier: needs a value; use has:supplier for any value` |
| `supplier: is:open`, `supplier: not …`, `supplier: 10:30` | the same, and `quote the value if you mean it`: after a space, `not`, `or`, `and` and any word with a `:` in it are not taken as the value |
| `not` at the end, an unclosed `"` | `not needs something after it`, `missing closing "` |

A **notice** goes with a normal result: `no task has a field named "suplier"`. It is not an error,
because `not has:amount` is a fair question before the first amount exists. So `10:30` typed as text
gives no tasks and this notice, which also suggests `"10:30"`. A tag that no task has gives
`no task has a tag named "x"`. When `has:tag` finds no field called `tag`, the notice adds
`write not tag:none for tasks with tags`.

### 4.4 Room to grow

A query that works today must mean the same in later versions, since scripts keep them. So syntax that
may come later is an error now, and quotes always give the plain text:

| Reserved when unquoted | For | Today's message |
|---|---|---|
| `or`, `and` | alternatives | `"or" is not supported yet; quote it to search for the word` |
| a word, or a built-in filter's value as in `has:x)`, starting with `(` or ending with `)` | grouping | `brackets are not supported yet; quote the text` |
| a field's value starting with `(` or ending with `)` | grouping, as in `supplier:(a or b)` | the same |
| a field's value starting with `<`, `>` or `=` | comparing fields, as in `amount:>100` | `only due can be compared; quote the value to search for the text` |
| `title:`, `notes:`, `start:`, `completed:`, `created:`, `repeat:`, `parent:` | more filters | `start: is reserved; use field.start: for a custom field` |

- Apart from comparisons and brackets, these rules are for terms, not for the value after a field's colon:
  `invoice: #12` works.
- `field.<name>:` always means the custom field. A filter added later under a name not reserved here
  would take that name from a custom field, so scripts should use this form, and a new filter
  outside the list counts as a breaking change.
- The order is fixed now: `not` first, then `and` (or a space), then `or`. So `a b or c` will mean
  `(a b) or c`. With grouping, a bracket counts as one term for `not`.
- New `is:` values and new forms of `due` are errors today, so they can be added freely.

### 4.5 How a query is read

From left to right, one term at a time. The first row that fits decides:

| A term starting with | Is |
|---|---|
| `"…"` followed directly by `:` | a custom field with that name, then its value |
| `"…"` | text; whatever follows the closing quote is a new term |
| `field.` with a `:` later in the word, or `field."…":` | a custom field; the name ends at the first `:`, so `field.field.x: y` is the field `field.x` |
| `#` | a tag: the quoted text or the word after it |
| `(`, or `-` and more | an error ([§4.3](#43-mistakes), [§4.4](#44-room-to-grow)) |
| the whole word `not`, `or`, `and`, in any case | the operator, or an error |
| `due` and `<`, `>` or `=` | an error that shows the right form |
| a word with a `:` after its first character | split at the first `:`: a built-in filter, a reserved name, or a custom field |
| a word ending in `)` | an error |
| anything else | text, up to the next space |

A quote is special only where a term, name or value starts, so `5"pipe` is text. The value of a field:

| Written | Means |
|---|---|
| `supplier:or`, `supplier:is:open`, `supplier:#12` | the literal text: nothing stands between the colon and the value |
| `supplier: or`, `supplier: AND`, `supplier: not`, `supplier: is:open`, `supplier: foo:bar` | an error: the value seems to be missing |
| `supplier: "or"`, `amount:">100"` | the quoted text |
| `amount:>100`, `amount: >100`, `supplier:(a`, `supplier:a)` | an error: reserved |

- An opening quote is read to its closing one before anything else, so `field."a:b": x` is the field `a:b`.
  Whatever follows a closing quote is a new term, after a value too: `supplier:"a"or` ends in the word `or`.
- `field.`, filter names, reserved names and `due<` ignore case. A quoted name is always a custom field, so
  `"due": x` and `field.due: x` are the same.
- A filter's quoted value means the same as the unquoted one, except for brackets and `tag:"none"`.
  `due:` takes one day; in `due:today 5pm`, `5pm` is text.

Operators added later are read only where a term can start. So `a(b`, `pay#rent` and `a)or(b` stay text.

## 5. The Search view

```
╭ Views ───────╮╭ Search ─────────────────────────────────╮╭ Details ────────────╮
│ ▌ Inbox   1│2││ › has:"invoices from" not has:amount    ││ Pay electricity     │
│ ◷ Today  2│3 ││                                         ││                     │
│   Next 7 Days││ TODAY                                 1 ││ List    Bills       │
│   All   2│10 ││ ▌↺ Pay water        Bills        Today  ││ Due     28 Dec      │
│   Done      2││ NEXT 7 DAYS                           1 ││ Repeat  monthly     │
│ ⌕ Search     ││ ▌↺ Pay electricity  Bills       28 Dec  ││ Invoices from  …    │
╰──────────────╯╰─────────────────────────────────────────╯╰─────────────────────╯
```

- **Opening.** `f` opens it from any pane, with the cursor in the query line. It is also in the
  sidebar after Done, without a count. Moving onto it there shows it and keeps focus in the sidebar;
  `Enter` or `l` then goes to the query line if it is empty, else to the results.
- **Typing.** The line is an ordinary [text field](../../tui.md#editing-text). Results change on each
  key. `Enter` or `Esc` goes to the results and keeps the query; `f` returns to it.
- **An unfinished or wrong query** keeps the results of the last good one, dimmed, and shows the error
  under the line. `Enter` then does nothing, and `Esc` puts back the last good query and goes to its
  results. So keys never act on dimmed rows. If the last good query has turned wrong too, because the
  list it names was deleted, there are no rows, and `Esc` empties the line. Opening Search from the
  sidebar with a wrong query goes to the line.
- **A key acts only on a task you have seen selected.** If a sync removes or changes the selected task in
  the moment before a key arrives, a key that changes or opens a task does nothing and says
  `the view changed; check the selection and try again`. This holds in every view: today only the
  clock is guarded. A changed task is one with another status, occurrence or content; for `J`, `K`, `>>`
  and `<<` its neighbours count too. The conflicts panel follows the same rule for the conflict shown as
  selected, and a key meant for a card, picker or question that has just closed does nothing.
- **An empty query** shows a few example queries instead of tasks. A query that finds nothing says
  `No tasks found`, with the notice if there is one.
- **Rows** look and work as in other views, and also name their list; on a narrow pane that column goes
  first, by the pane's width. Open tasks come first, under the usual date groups, by due. Completed ones
  follow under DONE, newest first, then cancelled ones.
- **Subtasks** that match are rows of their own, once. A parent that matches starts collapsed, whatever it
  is elsewhere; `Enter` shows its other subtasks of any status below it. They are context, not results.
- **Changes.** A task that no longer matches after an edit leaves the results, as in Today. `o` works
  as in Today: beside a subtask it adds a sibling, else it adds to the default list, and the status line
  says where the task went when the results do not show it. A task added there gets no
  due date of its own.
- **`/`** does here what it does everywhere: a plain text filter on the rows shown. It gets no
  filters. Editing the query clears it, so it never hides new results.
- **On a short pane** the line under the query goes first, and an error then shows in the status line. The
  selected row stays visible. With one line, it shows the query while you type in it, else the row. With
  none, keys that act on a task do nothing.
- **The query stays** while the TUI runs, also when you open other views, and is not saved.

## 6. `tdo query`

```sh
tdo query 'has:"invoices from" is:open is:repeating'
```

It takes exactly one argument, so a query forgotten outside quotes is a usage error, not another
search. It prints JSON, and nothing else on stdout:

```json
{
  "schema": 1,
  "healthy": true, "problems": [],
  "pending": 0, "conflicts": 0,
  "notices": [],
  "tasks": [
    {"uid": "…", "rev": "…", "title": "Pay electricity",
     "list": "bills", "list_name": "Bills", "status": "open", "completed": null,
     "due": "2026-12-28", "series_due": null,
     "repeat": "FREQ=MONTHLY;BYMONTHDAY=28", "after_done": false,
     "fields": [{"name": "Amount", "value": "", "per": "occurrence"}],
     "tags": ["invoice"],
     "occurrence": null, "copy_of": null, "parent": null, "subtasks": [],
     "pending": false, "conflict": false, "blocked": null}
  ]
}
```

- `fields`, dates and `occurrence` are written as in `tdo export-json`. `repeat` is the raw rule.
  `parent` is a UID and `subtasks` a list of UIDs. `rev` is that of `snapshot.get`.
- Notes are left out *(my call)*: the script has no use for them, and less private text is passed around.
- Tasks come in the order of the Search view, without its groups.
- `pending` and `conflicts` count **all** affected tasks (`pending` counts task ids), each once and not
  only those found, because the script must not archive while any is unsettled. Queued deletes count
  too. Each task's own flags say whether it is one of them.
- **Only a healthy answer is complete.** With `healthy: true` it shows the tasks as every edit confirmed
  before the query left them. An edit still waiting in the queue is in `pending`; one that was refused or
  undone since is gone. A script must not act on any other answer.
- `healthy` is false, with a reason in `problems`, when:
  - the last sync or list discovery failed, also before it could save its status, or an emptied list is held;
  - a conflict or a queued edit cannot be matched to a task, or a queued edit no longer fits its file;
  - a sync or a list change is running, or the task folder stays locked for 2 seconds;
  - a write, a list change or a queue item is unfinished or unreadable (an edit that only waits for the next
    sync is finished);
  - a task file cannot be read, or two files have the same task id;
  - the configuration, as the daemon last read it, has an error or waits for a restart.
- Pending edits, conflicts and automatic sync being off have their own signals and do not make it false. No
  sync set up at all is healthy.
- `problems` are fixed sentences. They never contain names, paths, addresses or raw error texts;
  `tdo status` has the detail.

**Exit codes:** 0 when the query was answered, also with no tasks or `healthy: false`; 2 for a wrong or
empty query, or when the daemon cannot be reached, with the message on stderr and nothing on stdout. Like
other commands, `tdo query` starts the daemon when none runs, and replaces an older one.

## 7. How it is built

- **`twydo-core`** gets the parser and the matching. A query is parsed once against a snapshot's lists
  and a date, and gives either terms with notices, or one error. Grouping and order reuse the views.
- **The TUI** runs it on its own snapshot. When data or the day changes, it runs the query again.
- **The daemon** gets one method, `tasks.query {query}`. It reads the task files, the
  queue, the journal and the conflicts from disk, under the lock that every write takes, and does not use
  the published snapshot: that one can lag behind a confirmed edit for a moment. If it cannot get the lock,
  it answers from the published snapshot and says that this is not healthy. A wrong query is refused as
  `invalid`. The method is an addition, so the protocol generation stays 8. A daemon without the method
  gives an error that says to restart it.
- **Unchanged:** `views.list` and `views.get`. The Search entry is the TUI's own, so a phone or display
  never receives a view it does not know. The gateway does not allow `tasks.query` for either.

Left to the builder: names, modules, how the TUI holds the query beside its `View`, and the exact colours.

## 8. What changes for the bills design

| Pull request 232 has | This design gives |
|---|---|
| `tdo query tasks --list <ID>` | `list:<ID>` |
| `--open`, `--completed` | `is:open`, `is:done` |
| `--repeating` | `is:repeating` |
| `--has-field <NAME>` | `has:"<NAME>"` |

The output has everything its section 7 asks for. Its text should be updated to this command. Finding a
bill still open without an amount becomes one query: `has:"invoices from" not has:amount is:open`.

## 9. Order of work

1. A key acts only on a task seen selected, in every view (§5).
2. The parser and matching in core, then order and groups, with their tests.
3. The settled answer in the daemon, `tasks.query` and `tdo query`. The bills work can start after this.
4. The Search view.
5. Documentation: `tui.md`, `tasks.md`, `protocol.md`. `tui.md` also says that `/` searches titles only,
   but it searches notes too; correct that.

All of it goes into one pull request.

## 10. Tests

- **Query:** each reserved form of §4.4, unquoted, quoted and as a field's value; each row of §4 and each rule of §4.1; every message of §4.3; a capital in a word, a value,
  a field name and a list name; `not` before each kind of term; non-Latin text and accents.
- **Fields:** every unclear case; an empty value against a missing field; a field named `due`.
- **Dates:** the edges of `due:<7d` against Next 7 Days; a timed due near midnight in another zone; a
  moved occurrence.
- **Scope:** hidden and archived lists; old completed tasks; cancelled tasks; subtasks.
- **`tdo query`:** the same tasks as the view for the same text; each reason for not `healthy`; no paths
  or credentials; a queued edit; each exit code.
- **TUI:** typing through an unfinished query; a write key while rows are dimmed; the last match
  completed under `is:open`; `/` inside Search; a narrow pane; a data change while typing.
- **Protocol:** the released schema still accepted; `views.list` unchanged; the gateway refuses the method.
