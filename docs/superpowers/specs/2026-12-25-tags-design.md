# Tags on tasks

Date: 2026-12-25. Status: approved by the user on 2026-12-25; built.

Decided by the user: standard `CATEGORIES` as storage, existing categories shown as tags, tags shown
in the task list, and tag search in the language of the
[search design](2026-12-25-search-design.md), which was built first.
Points marked *(my call)* are proposals. The plan was reviewed by Codex before the build.

## 1. Goals, non-goals, anti-goals

**Goals:** put tags on tasks and take them off in the TUI and the CLI; see them in the list and in
Details; find tasks across lists with `#invoice`.

**Non-goals for this version:** a tag list in the sidebar, colours, nested tags, renaming a tag
everywhere, completion while typing, editing on the phone.

**Anti-goals:** a tag from another program that is split, renamed or lost by an unrelated edit; a query
that works today and means something else afterwards; a longer card for tasks without tags.

## 2. Approaches

| | Approach | Trade-off | Outcome |
|---|---|---|---|
| 1 | **`CATEGORIES`** (RFC 5545) | The standard property, also used by other programs, so their values must be handled with care | **Chosen by the user** |
| 2 | A custom field named `Tags` | No new storage; one text value that cannot be matched tag by tag, and a kind (every/this time) that makes no sense | Not chosen |
| 3 | `X-TWYDO-TAG` | Full control; invisible to other programs, and old categories would need a conversion | Not chosen |

## 3. Storage

- A task may have several `CATEGORIES` lines, each a list of escaped TEXT values separated by commas,
  with parameters such as `LANGUAGE`. All lines of the VTODO count, in file order. Those of a `VALARM`
  do not.
- **Same tag:** names are compared trimmed and in lowercase; accents count. The first spelling in the
  file is the one shown. Blank values are skipped, but stay in the file.
- **A new tag** has 1 to 30 characters after trimming, no comma and no control character, and does not
  start with `#`. A task gets at most 20 *(my calls)*. The limits apply only to tags that are added:
  others are read, shown and searched whatever they look like.
- **Adding** appends to the first line without parameters, else writes a new line after the last one,
  so a new tag never takes over a language that is not its own.
- **Removing** takes out every value that is the same tag, on every line. A line left without values
  goes. Any existing tag can be removed, also one that could not be added.
- Untouched lines keep their bytes. A changed line keeps its other values as written and its
  parameters, but may be folded or quoted differently.

How other CalDAV programs show or rewrite these lines has not been tested.

## 4. Rules

| Action | Tags |
|---|---|
| Complete a repeating task | The copy and the live task both keep them |
| Edit tags later | Only that task: old copies keep what they had |
| Complete, reopen, move, reparent, undo | Unchanged, or restored with the file |
| Add a subtask | It gets none from its parent |
| Add a tag that is there, remove one that is not | Nothing: no write, no queued edit, no undo step |

- One operation removes first, then adds, then checks the limit if a tag was really added. Adding and
  removing the same tag in one operation is refused.
- An operation in which nothing has an effect is refused with `no changes`. When something else in it
  has one, that part is written, a move included.
- Changing only the case of a tag is no change *(my call)*. To respell it, remove it and save, then add it.
- Tags alone need no upgrade of every device: a released Twydo keeps categories when it writes. The
  upgrade that custom fields and moved occurrences need still applies.

## 5. TUI

- **Card:** a Tags row between Alert and the custom fields, with the names separated by commas. It is
  there when the task has tags, on the card of a new task, and after `#`. A leading `#` typed before a
  name is dropped, and after it the quotes and escapes of the list's form (§7): `#"pay later"` is
  `pay later`. A comma separates names, quoted or not.
- A tag that the row cannot give back unchanged, such as one with a comma, is shown dim after the text
  and is never written. The CLI can remove it.
- **`#`** in Tasks or Details opens the card on that row. It acts only on a row that was seen selected,
  as the other task keys do. In any text it is a character; `#` in a title means nothing.
- **If the task changed meanwhile,** the card takes the saved tags, minus those removed here, plus those
  added here. If the task is gone, the message names what was typed.
- **List:** dim tags after the title, whole ones only, in cells that are otherwise free. They never
  shorten a title, `(queued)` or the parent's name, and are the first to go. A tag is written as the
  search reads it: `#invoice`, `#"pay later"`.
- **Details:** a Tags line above the custom fields, with all tags.
- **Conflicts:** the panel and `tdo conflicts show` list the tags that only one side has; the command
  also lists all tags of each version.

## 6. CLI, daemon, phone

- `tdo op add --tag NAME`, `tdo op edit --tag NAME --remove-tag NAME`, each repeatable, one name per
  option. One leading `#` is dropped, and after it the quotes of the list's form, as on the card. This
  does not depend on the task's tags, so a repeated command never takes another tag; `##due` is the tag
  `#due`. An edit without effect prints `no changes` and exits 0.
- The operation gains the changes `AddTag {name}` and `RemoveTag {name}`, and `NewTask` gains `tags`, empty
  when missing. Snapshot, `tasks.get`, `export-json` and `tdo query` gain `tags`; in the last three it is
  always there. The schema numbers of the two JSON outputs stay.
- `conflicts.list` and `conflicts.show` gain `tags`: what only one side has, and all of each version.
- Protocol generation 8 is not released yet and stays, if both ship together. Otherwise this is 9.
- The phone shows tags and cannot edit them. `tasks.form` does not know them, so an edit on the phone
  leaves them alone. The gateway does not check for them *(my call)*: a phone may already write
  everything else on a task.

## 7. Search

| Term | Matches |
|---|---|
| `#invoice`, `#"pay later"` | tasks with this whole tag |
| `tag:invoice`, `tag:"pay later"` | the same |
| `tag:none` | tasks without tags |
| `#none`, `tag:"none"` | the tag called none |

- Case is ignored, and a capital in a tag does not make the query case-sensitive. `not` works as before
  any term.
- An unquoted name that starts with `(` or ends with `)` stays reserved. `#a:b` is one tag.
- An unknown tag gives a notice, `no task has a tag named "x"`, not an error.
- Plain words and `/` do not look at tags, and `has:tag` still means a custom field, so that queries kept
  in scripts mean the same. When no task has such a field, the notice points to `not tag:none`.
