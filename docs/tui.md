# The TUI

`tdo` (or `tdo tui`) opens the terminal UI through the daemon for the selected config and vdir.
`?` shows the keys and commands.

![The Twydo TUI](demo/tui.gif)

## The screen

```
╭ Views ───────╮╭ Today · Monday 2 Nov ────────────────╮╭ Details ──────────────╮
│ ▌ Inbox   1│2││ OVERDUE                            1 ││ Renew library books   │
│ ◷ Today  2│3 ││ ▌○   Renew library books   Yesterday ││                       │
│   Next 7 Days││                                      ││ List    Inbox         │
│   All   2│10 ││ TODAY                              2 ││ Type    Task          │
│   Done      2││ ▌↺   Water plants      weekly  Today ││ Due     Yesterday     │
│ ─ Lists ──── ││ ▌○ Packing list [2/3]          Today ││                       │
│ ▌ Bills     6││                                      ││                       │
│ ▌ Personal1│2││                                      ││                       │
│              ││                                      ││                       │
│              ││                                      ││                       │
╰──────────────╯╰──────────────────────────────────────╯╰───────────────────────╯
 NORMAL  j/k move  x done  t today  o new  / filter  f search all  : cmd  ? help
```

- **Views** (left): the focus lists (your Inbox, then Today, Next 7 Days, All and Done),
  [`⌕ Search`](#search) under Done, without a count, your [saved filters](#saved-filters) and your other lists with their colour bars.
  The Inbox is the `default_list` from [config.md](config.md), else the list named Inbox; without either, the focus lists start at Today. `2│3` is
  "due today or overdue │ all"; see [tasks.md](tasks.md#views-and-date-groups) for what each view
  shows. List groups come from `[[groups]]` in [config.md](config.md).
- **Tasks** (middle): the current view under date-group headers. Each row starts with its
  status: `○` open, `✓` done, `✗` cancelled, `↺` repeating (with its rule on the right). A
  A parent shows its live subtask count, for example `[2/3]`. The bar on the left is
  the list's colour. Overdue rows are red. Titles of completed and cancelled tasks are struck through, including
  selected rows, parents and subtasks. A task's [tags](#tags) follow its title, dim.
  Dates end at the right edge. The list name, subtask count and repeat rule stand just before a
  row's own date, and the title takes the cells the row leaves free, so they line up only between
  rows of equal widths. A title that still does not fit ends in `…`.
  `›` marks the selected task, dim while Details has focus and hidden while the sidebar has it.
  A new row's title scrolls before the cells of the date or list name the saved row will show there.
- **Details** (right): the selected task's list, dates, repeat, alerts, [tags](#tags), [custom fields](#custom-fields), warnings, its subtasks and notes. A completed task has a `Done` line with the day and time it was completed, as in `Mon 2 Nov 14:32`, when they are recorded; a cancelled one has a `Cancelled` line. The pane appears when the terminal is at least 110 columns wide, and is empty while the sidebar has focus. While you [add a task](#adding-tasks) it shows that task.
- **Status line**: the mode (`NORMAL`, `INSERT`, `COMMAND`), the focused pane, key hints or the
  last message, and the open view with the task cursor's position in it (only the
  view's name while the sidebar has focus). An indicator appears when files could not be read
  (`:errors`). With `[sync]` it shows the sync state (`synced 3m ago · 2 pending`, conflicts,
  failures; the count includes edits queued during a sync); while automatic sync is off it starts
  with `sync off` in yellow, whatever the pending count ([sync.md](sync.md#when-edits-sync)).
  An animated spinner and `Syncing…` replace the last-sync age during manual and background
  syncs, including runs started outside this TUI. When the run ends, the usual status returns:
  `synced just now`, then `synced 1m ago`, and so on after a successful sync. Errors, conflicts,
  and pending counts remain visible. Editing or entering a command does not clear sync activity.
- **Key hints**: in the Tasks and Details panes they follow the selected task. A parent adds
  `Enter expand` or `Enter collapse`, and `a subtask` when it takes one; an open repeating task
  with another occurrence adds `X skip`. A completed or cancelled task shows `x reopen`; without a
  selected task, or on a read-only one, the keys that write it are left out. `/ filter` narrows the open view; `f search all` searches
  [every task](#search). When the line is too short, the more general keys go first, starting with
  `] +1d` and `j/k move`. Messages, questions and sync warnings are not cut for hints.

The focused pane has a bold blue border; `tdo` starts with the sidebar focused. The sidebar
takes a fifth of the width (24 to 40 columns), or a third below 60 columns. Details takes two
fifths of the rest (36 to 80 columns), so a wide terminal shows more of a task's notes.

Colours come from your terminal's 16-colour palette, so the TUI follows your terminal theme and
re-colours live when it changes. Only the list bars and the list card's color swatches use true
colours.

The TUI shows what the daemon holds ([architecture.md](architecture.md#the-daemon)). It starts
the daemon when none runs, and reloads when the daemon says the data changed: an edit, a sync
(whoever started it), or a change made outside. Every minute it moves its clock on, so
"today" and the groups stay current.

**The daemon.** When the TUI loses the daemon (it was stopped or crashed) the status line says
`daemon not running: <reason>; retrying`; the TUI reconnects by itself and says
`daemon restarted` when it is back. Edits you make meanwhile are refused with the same
reason. If no service unit is installed, the status line says once per run `daemon won't start
at login; run tdo daemon install` (turn it off with `[daemon] unit_warning = false`,
[config.md](config.md#daemon)). `tdo was upgraded; restart it` means a newer `tdo` replaced the daemon; quit and
start `tdo` again (the TUI does not retry then). After you change `timezone`, `work_days`,
`vdir`, `state_dir`, `[storage]` or `[sync]` in the config, it says
`restart the daemon (tdo daemon stop) and reopen tdo`; other settings apply live. If a save
gets no answer within 8 seconds, it says
`daemon did not answer; the save may still apply — check before retrying`. (`tdo op status
<request-id>` looks up a request from the command line; see [sync.md](sync.md#stopping-a-sync).)

## Keys

### Moving around

| Key | What it does |
|---|---|
| `j` / `k` or `↓` / `↑`, `gg` / `G`, `Ctrl-d` / `Ctrl-u` | move down / up, to the top / bottom, half a page. With Details focused they scroll it instead |
| `h` / `l` or `←` / `→` | focus the previous / next pane |
| `Tab` / `Shift-Tab` | cycle forward / backward through the panes on the screen, round the ends; Details is one of them from 110 columns |
| `q`, `Ctrl-c` | quit. `q` quits from the panes, and from `:backups` and `:deleted-lists`; other panels, questions, prompts, cards and pickers keep their own keys. After a question about a task or a first `d`, the first `q` only drops it |
| `0` | the Inbox, even when it is hidden or archived (like `:list`) |
| `1`–`4` | Today, Next 7 Days, All, Done |
| moving in the sidebar | opens the view or list under the cursor; focus stays in the sidebar |
| `Enter` / `l` in the sidebar | focus the opened view's tasks |
| `/` in the sidebar | [find an entry](#finding-a-sidebar-entry) by name: type a part of it, `Enter` opens it |
| `o` / `i` in the sidebar | create a list / edit the list or [filter](#saved-filters) |
| `dd` in the sidebar | delete the list or filter, after a question |
| `Ctrl-s` in Search | save the search as a [filter](#saved-filters) |
| `m` in the sidebar | move the selected list or [filter](#saved-filters) within its heading ([Reordering lists](#reordering-lists)) |
| `Enter` on a parent | expand or collapse its items, in every view; when there are none to show beneath it, the status line says [where they are](#views-and-completed-work); not while a `/` filter is on, which shows the matching ones anyway |
| `f` | [search](#search) across all lists, from any pane; on a saved filter, with its query |
| `gf` | with Tasks or Details focused, [go to the task in its own list](#following-a-task-to-its-list) |
| `Ctrl-o` | back to where `gf` was pressed |
| `/` | with Tasks or Details focused, filter the current view by title and notes, [subtasks of collapsed parents](#filtering-subtasks) included; `Enter` keeps the filter, `Esc` clears it. `Esc` while typing, or `Enter` or `Backspace` leaving no text, returns to the task selected before; clearing an applied filter keeps the selected match, or selects its parent when that is collapsed. With no match selected the task from before the prompt is selected again, or if it is gone the task on its row. The pane's title shows it while it is on (`Today · /water · Esc clear`); when it hides every task, the pane says how many. The filter is edited like any [text field](#editing-text) |
| `?` | help: the keys by where they work, the focused pane first, then the commands. `j` / `k`, the arrows, `Ctrl-d` / `Ctrl-u` and `gg` / `G` scroll it; `Esc` or `?` closes it and changes nothing else. Every other key but `Ctrl-c` does nothing while it is open |

### Following a task to its list

A task you postpone in Today leaves it, and the cursor is then on another one. The status line offers the way:

```
Renew library books · Due tomorrow · gf follow · u undo
```

`gf` opens that task's list with the cursor on it, and `Ctrl-o` comes back to the view, its query, `/` filter and place.

- **The offer** comes after a new task, a move, a changed due date, `x` on a closed task or any other edit whose
  task the open view does not show. It lasts until the next key, not a set time; `Esc` only dismisses it. While a sync is
  running the line ends in `queued` in place of `u undo`.
- **Without an offer** `gf` goes to the selected task, from any view. A collapsed parent that hides it there is expanded, and `Ctrl-o`
  collapses it again. A subtask that the [`/` filter](#filtering-subtasks) shows under a collapsed parent counts as shown. In the sidebar it does nothing.
- If the offered task was deleted, or a write that waited for a sync was not saved as it was, the line says so and
  `gf` goes nowhere until another key. A later change from another device does not end the offer.
- A list shows tasks closed in the last 30 days, so `gf` on an older one says that and stays.
- When a sync or a message changes what `gf` is about between its two keys, it goes nowhere and says so.
- **`Ctrl-o`** goes back one jump at a time, up to 20, also after edits and other views. The places are forgotten
  when the TUI closes. The key hints show `^o back` in the list a jump opened.

### Finding a sidebar entry

`/` in the sidebar leaves only the entries whose name has the typed text, ignoring case: views, Search, lists
and [saved filters](#saved-filters), each under its heading. So `/inv` and `Enter` land in the tasks of
"Invoices this week". Hidden and archived lists are not in the sidebar; `:list` opens them.

- The first match is selected; `↑` and `↓` choose another. Letters, `j` and `k` too, are typed, as in any
  [text field](#editing-text).
- `Enter` opens the selected entry and focuses its tasks. The tasks pane does not change before that.
- `Esc` brings the whole sidebar back, on the entry you came from. The open view keeps its cursor and `/` filter.
- If the selected entry goes away meanwhile (a sync, another window), none is selected and `Enter` does
  nothing until you press an arrow or type. If it changes just before `Enter`, the line says `the view changed;
  check the selection and try again`.

### Changing tasks

These act when the Tasks or Details pane has focus.

| Key | What it does |
|---|---|
| `Space`, `Ctrl-a` | [mark](#marking-several-tasks) the selected task and move down; mark all open tasks in the view, pressed again the closed ones too (Tasks pane only) |
| `x` | complete the selected task; on a completed or cancelled task, reopen it. On a parent with open subtasks it asks first: `x` completes them too, `X` [cancels](#cancelling-a-task) them, any other key means no |
| `X` | [cancel](#cancelling-a-task) the task: it is not needed. On a repeating task, skip this occurrence; on a cancelled task, reopen it |
| `t` / `T` | due today / tomorrow (a timed due keeps its time; on a repeating task, [only this occurrence](#due-keys-on-a-repeating-task)) |
| `]` / `[` | due one day later / earlier (no due date: counts from today) |
| `}` / `{` | due one week later / earlier |
| `c` | [clone](#cloning-a-task) the task with its subtasks |
| `dd` | delete |
| `u` / `Ctrl-r` | undo / redo the last write of this session |
| `m` | with tasks marked, [move them all](#marking-several-tasks); else choose a destination: another list, or (`↳`) an eligible parent in the same list (an open, writable top-level task, not the current parent). Parents are offered only to an open, writable task without subtasks; to put a task under a parent in another list, move it there first. On a subtask, its own list moves it back to the top level and another list moves it there alone. A read-only task opens no picker. `j`/`k` or arrows navigate, typing filters (the filter is a [text field](#editing-text)), `Enter` chooses, `Esc` cancels. While a filter is being typed `j` and `k` are letters, so only the arrows move; `/` starts a filter that begins with one of them. The picker's last line names the keys that work at the moment, and says `no match` when the filter leaves no destination. Moving a parent moves its subtasks with it |
| `>>` / `<<` | indent the selected task under the preceding eligible task / outdent it, subject to the one-level nesting rule |
| `o` / `O` | new task below / above the selected one ([Adding tasks](#adding-tasks)) |
| `J` / `K` | move a subtask after/before its next/previous visible sibling in the Tasks pane |
| `a` | add a subtask at the end of the selected task |

| `i`, or `Enter` on a task without subtasks | edit card |
| `r` | edit card, on the Repeat field |
| `A` | edit card, on the Alert field |
| `D` / `S` | edit card, on the Due / Start field |
| `e` | [notes](#edit-card) straight in your editor, then back on the edit card, on Notes, to review and save |
| `F` | edit card, on the first "this time" [custom field](#custom-fields), else on `+ field` |
| `#` | edit card, on the [Tags](#tags) row; with tasks marked, [add and remove tags](#marking-several-tasks) on them all |

On a parent, family operations act on its subtasks; see
[tasks.md](tasks.md#completing-reopening-moving-deleting).

A key acts only on a task you have seen selected. If a sync removes or changes the selected task just
before a key arrives, a key that changes or opens a task does nothing, and the status line says
`the view changed; check the selection and try again`. For `J`, `K`, `>>` and `<<` a change of the
neighbouring rows counts too, and so does one of the parent or sibling the move aims at. The conflicts panel does the same for its selected conflict, and a key
meant for a card, picker or question that has just closed does nothing. Your own change that waits
for a sync does not count when it appears, so `]]]` keeps working; anything else that changed with it
does. On a terminal too short to show the selected conflict or preserved list, the keys that choose it
do nothing.

After one `d` the status line says `d … delete task · Esc cancel` (in the sidebar, `list` or
`filter`) for as long as the second `d` is awaited, however long that is. The second `d` deletes;
`Esc` drops the first one and leaves the selection, the `/` filter and the message as they were;
any other key drops it and does what it usually does. A sync that brings new data drops it too.
On a narrow line the `Esc` part goes first. A message that arrives meanwhile shows once the line
is gone.

A question on the status line (`dd`, `x` or `X` on a parent with open subtasks) can be answered only while it
is there. When another message takes its place, press the key again to be asked again.

### Marking several tasks

```
╭ Personal · 3 marked ──────────────────────╮
│  ▌● ○ Renew passport                      │
│ ›▌  ○ Call the plumber                    │
│  ▌● ○ Watch a film                        │
│  ▌● ○ Read a book                         │
╰───────────────────────────────────────────╯
 NORMAL  3 marked   m move  # tags  ^a all open  Esc clear
```

`Space` in the Tasks pane marks or unmarks the selected task and moves down; `Ctrl-a` marks every open task that has a
row, so under a [`/` filter](#filtering-subtasks) exactly the matches. Then `m` moves and `#` tags all marked tasks in
one step, which one `u` takes back. `Space` completes nothing: that is `x`.

When no open task is left to mark, `Ctrl-a` marks the completed and cancelled ones that have a row. So a second press
adds them, as the status line says: `12 open marked · ^a again adds 48 closed`. In a search such as
`list:bills is:done` the first press does.

**To move a whole list**, for example before deleting it, search for it (`f`, `list:bills`), press `Ctrl-a` twice and then
`m`. The list's own view shows only tasks closed in the last 30 days. Move open and closed tasks in one step: a move gives
them new UIDs, and completed copies stay linked to their repeating task only when both move together.

- **How long marks last.** Until `Esc`, or until you open another view, also by moving in the sidebar. They stay over an action,
  a sync, and a changed `/` filter or query, so the tasks you have just tagged can be moved next. `Esc` clears
  the marks first and the `/` filter with the next press.
- **Hidden marks count.** The title says how many have no row now: `Personal · /film · 5 marked · 2 hidden`. They are
  acted on too, and the picker and the card say the same numbers.
- **Other keys that change or open a task** are refused while tasks are marked: `not for marked tasks · Esc clear`. Moving
  around, `Enter` on a parent, `/`, `f`, `gf`, `:`, `u` and `Ctrl-r` work as always.
- A task without a UID, or with one that another file has too, cannot be marked.

**`m`** opens the picker for all of them. To a list, a parent takes its subtasks along, a marked subtask whose parent is not
marked becomes a top-level task, and what is there already stays. Parents (`↳`) are offered when every marked task can become
a subtask and all are in one list; otherwise the picker says why not, as in `no parents: "Trip to Oslo" has subtasks`. The
tasks go after the subtasks the parent has, in the order the view shows them.

**`#`** opens a card with two rows of names, separated by commas:

```
╭ Tags · 5 tasks ───────────────────╮
│› Add     movie                    │
│  Remove  film                     │
│                                   │
│  now: #film 5 · #weekend 2        │
╰───────────────── Enter save · Esc ╯
```

Every other tag stays, and subtasks that are not marked get none. Filling in both rows renames a tag on these tasks. `Tab`
completes a name, or else goes to the other row; Remove offers the tags the marked tasks have. A name in Remove that
none of them has keeps the card open.

The status line counts the marked tasks: `skipped 1 (read-only), moved 11 to Someday, 2 already there · u undo`. A
task is skipped when it or one of its subtasks is read-only, or when a new tag would be one too many. If a sync changes
one of the tasks before a waiting edit is saved, or before `u`, nothing of the step is done and the line says so.

### Cancelling a task

`X` closes a task you do not need ([what is written](tasks.md#cancelling)). The row gets `✗`.

- On a parent with open subtasks it asks: `cancel "Trip to Oslo" and its 3 open subtasks? press X again`.
- `x` on such a parent offers both: `complete "Trip to Oslo"? 3 open subtasks: x complete them · X cancel them`.
  Take the second when the rest of a checklist was not needed this time. On a narrow terminal the title
  is shortened, never the answers.
- On a repeating task it skips this occurrence, and the status line
  [names the next one](#closing-a-repeating-task).
- On a completed task nothing is written: reopen it first.
- `u` takes back the whole step.

### Closing a repeating task

After `x` or `X` on a repeating task the status line names the task and its next date, with the time
if it has one:

- `Done · "Water plants" · Next Tue 5 Jan · u undo`
- `Skipped · "Water plants" · Next Tue 5 Jan 09:00 · u undo`
- `Done · "Water plants" · Series ended · u undo` when there is no next one. `X` says `Cancelled` then.

Subtasks that change with it are counted after the title. The year is given for a date 11 months or more away.
During a sync the line ends in `queued (a sync is running)`: the change is not written yet. On a narrow terminal the
title is shortened first, then the reason for waiting and `u undo` go.

### Cloning a task

`c` makes a new, open task from the selected one, with all its subtasks open and without dates, repeat or
alerts ([what is kept](tasks.md#cloning)). It works on open, completed and cancelled tasks and does not
ask. So a finished checklist is used again like this: `f`, search for `#travel`, select it, `c`, and
edit the clone.

- The cursor goes to the clone. When the view does not show it, as in Done or in a search for completed tasks,
  its list opens. `f` goes back to the search.
- During a sync the clone waits like any other change. The cursor goes to it when its row arrives, unless you
  pressed a key meanwhile.
- `u` removes the clone with its subtasks.
- In `:conflicts`, `c` keeps the current version, as before.

### Due keys on a repeating task

On a repeating task `t` `T` `]` `[` `}` `{` move only this occurrence and never ask, so `]]]` moves
it three days. The status line says `only this one; series stays on 31 Dec`; it names the series
date only while one is kept, not when the due is back on it. To move the series, change Due on the
[edit card](#the-edit-card) and choose this and future. On an `after done` repeat with no weekday or
day of the month, or a task with no due, there is no series date to keep and the keys just set the
due. See [tasks.md](tasks.md#moving-one-occurrence).

### Editing text

Every text field — the [new row](#adding-tasks), the [edit card](#the-edit-card)'s fields, the
list card's name and colour, the [query line](#search), the `/` filter, the `:` command line and the
picker's filter — has
a movable block cursor, drawn in reverse video over the character it stands before (or on a
blank cell after the last one), and the keys of a shell prompt. A character is what the
terminal draws as one symbol, so an accented letter or an emoji such as 👩‍💻 moves and deletes
as one, even when it is made of several code points:

| Key | What it does |
|---|---|
| `←` / `→`, `Ctrl-b` / `Ctrl-f` | one character left / right |
| `Alt-b` / `Alt-f`, `Ctrl-←` / `Ctrl-→`, `Alt-←` / `Alt-→` | one word left / right |
| `Home` / `End`, `Ctrl-a` / `Ctrl-e` | the start / end |
| `Backspace` | delete the character before the cursor |
| `Delete`, `Ctrl-d` | delete the character under the cursor |
| `Ctrl-w` | delete the word before the cursor (the space before it stays, as in a shell) |
| `Ctrl-u` / `Ctrl-k` | delete to the start / end |

Typing and pasting insert at the cursor; a paste goes in as one line. A field starts with the
cursor at its end each time it gets focus. On the list card's colour, bare `←` / `→` cycle the
presets instead. `Alt` keys and modified arrows depend on the terminal: on macOS, set the
terminal to use Option as Meta.

Outside the text fields, `Alt` with a character is bound to nothing: `Alt-x` does not complete a
task, `Alt-d` is neither half of `dd`, and neither answers a question. It counts as any other key
that does nothing, so it ends a `dd` or `gg` begun and drops the question about subtasks. The same
goes everywhere for a `Ctrl` key with a further modifier, and `Shift` only tells which character
was typed.

### Commands

| Command | What it does |
|---|---|
| `:list <name>` | open a list by name (or collection id), also a hidden one |
| `:view tree` / `:view flat` / `:view toggle` / `:view reset` | show subtasks beneath their parents or on rows of their own, in this view and [until you quit](#flat-and-tree); any other argument shows the usage |
| `:sync` | sync now; behind a sync that is already running, it waits and then runs (needs `[sync]` in the config; [sync.md](sync.md)) |
| `:sync on` / `:sync off` | switch automatic sync on or off ([sync.md](sync.md#when-edits-sync)); on starts a sync when edits are unsynced; any other argument shows the usage |
| `:sync! <list>` | sync and accept that a list was emptied on purpose ([sync.md](sync.md)) |
| `:discover` | find lists created on another device (local folders only), then sync, and reload the lists ([sync.md](sync.md#new-lists-from-other-devices)); any argument shows the usage |
| `:conflicts` | show sync conflicts, with the [tags and custom fields](sync.md#conflicts) that differ; `j`/`k` move, `l` keeps the local version, `r` the remote one, `c` the current one |
| `:errors` | show unreadable files and sync errors; `j`/`k` or arrows scroll |
| `:lists` | manage all lists, including hidden and archived lists, or resume a pending list save |
| `:backups` | see what changed since an automatic backup, and [restore from it](#backups) |
| `:deleted-lists` | show the copies made before a list was deleted from the server |
| `:export-deleted-list <id> <directory>` | copy a deleted list's files, exactly as they were, into a new directory outside the vdir |
| `:forget-list [list]` | choose a list, confirm it was deleted remotely, preserve its local copy, and refresh the synced list set |
| `:recover` | browse preserved lists; Enter previews tasks and notes, r chooses a destination |
| `:recover <backup-id> <destination-list>` | preview and confirm recovery into a named existing list |
| `:q`, `:quit` | quit |

While `:errors` or `:conflicts` is open it takes every key. Besides the keys above, `Esc` closes it and
keeps the `/` filter, `?` opens help over it, `:` types a command, `f` leaves it for
[search](#search) and `/` with the sidebar focused leaves it to find an entry. `Ctrl-c` quits. Every
other key does nothing, so the task, selection, focus and view behind it stay as they are. Opening one
of the two panels closes the other.

Behind the text the line lists what can be typed next: the commands with what they take, then the lists
of `:list` and `:forget-list` (in the sidebar's order, hidden and archived ones last) and `on · off` for
`:sync`. Names that start with the typed text come before those that contain it. While `Tab` stands at the end
of the line, the key puts in the first; otherwise it does nothing, and `Enter` always runs the text as typed.

```
 COMMAND :li         list <name> · lists · conflicts · forget-list [list] …     Tab
 COMMAND :list bi    Bills · Birthdays                                         Tab
```

A list whose name another list has too is shown with its id and written by it: `Bills (a1b2)`. `:sync!`
offers only the lists the last sync found emptied, always by id; any other can still be typed. On a line too
narrow for the first name there is no hint.

In the sidebar, `o` opens a new list card and `i` edits the selected ordinary list.
Use Tab to move between name, color and actions. Color accepts `#RRGGBB`; Left/Right
cycles the 11 preset colors. A swatch before the value shows the color as you type, hollow (`░░`)
while the value is not a color and dark grey for a list without one. The row below shows every
preset, with brackets around the current one; a card too narrow for it leaves it out. A pending
save shows swatches for the requested and the server color too. **Save to CalDAV** applies immediately, even when automatic
sync is off. Creating a list writes it to CalDAV. Renaming and recoloring an existing list
is best-effort: the server offers no atomic precondition, so a concurrent change on another
device may be overwritten. Twydo reads back and confirms the result.
A refusal retains the card input. Pending saves offer **Check pending save** and
**Keep server values**; these inspect the recorded target without repeating a write.

**Archive on this desktop** is a separate action: it saves no pending name/color edits
and works offline. It changes `archived` in `config.toml`, also through a symlink. Unfinished or unreadable tasks require confirmation. Use `:lists`
to unarchive. An archived selected list returns to Today. Other running Twydo windows
reload the saved list preferences while retaining active card input.

Sidebar `dd`, or the deletion action in a list card, requests a fresh remote inventory
and a private backup before confirmation. The backup includes server-only resources,
unparseable content, local files, collection properties and relevant journal/conflict
evidence. An incomplete or changing inventory is refused. The confirmation defaults to
cancel (Enter, Esc and `n` cancel; only `y` deletes) and states that deletion is
**best-effort**: the server offers no protection against concurrent remote edits, so a
change made on another device at the same moment can be lost. `y` revalidates the list
against the backup and deletes it from CalDAV and all devices. If it changed since the
backup the deletion is refused with the reason; close the card and press `dd` again for a
fresh backup and preview. On success the list leaves the sidebar (an open list returns to
Today) and the message names the backup kept. The backup stays exportable with
`:export-deleted-list`; restoring one into CalDAV is not available yet (#75). The local copy
is preserved like a forgotten list, so it also appears in `:recover`. An interrupted
deletion is finished or released from the card's pending-save choices.

Some servers do not support deleting lists over CalDAV. Delete the list with your
server's own tools, then use `:forget-list` when sync reports Not Found.

`:deleted-lists` shows these copies and `:export-deleted-list` takes the files out of one.
They are separate from task undo and the existing `:recover` retirement backups.
Collection restore and acceptance of a vanished pending-create/edit target remain pending
the lifecycle checkpoint; a backup export preserves every resource in the meantime.

Run `:forget-list` to choose a list by name with j/k or the arrow keys, then Enter.
The chooser includes hidden, archived, and empty lists. Duplicate names show collection
IDs beside them; unnamed lists use their IDs. Lists with a recorded Not Found sync
error show `· Not Found`; this is the last sync report, not proof of remote deletion.
Esc cancels the chooser. Selecting a list opens a compact confirmation sized to its
text; preserving and removing the local list still requires `y`.

A missing-list sync error points to `:forget-list` to choose a list. The status line says it
once: the message after a manual sync or `:forget-list` leaves out the failure shown beside it. The errors panel
and CLI sync report also include the local name, collection id, and direct
`:forget-list <id>` shortcut. A Not Found response alone does not prove a list was deleted:
only confirm if you deleted it on another device. Both forgetting and recovery require
`y`; `n` or Esc cancels without writing. List arguments accept a collection id or unique
display name, including spaces. Recovery always needs an existing destination, for example
`:recover 20261105T120000Z-ab12cd34 Personal Tasks`.

The recovery preview shows the preserved local snapshot. Historical conflict alternatives
remain in the backup; they are not selected or merged automatically. Recovery validates the saved snapshot and applies supported operations without a partial import.
The backup remains after recovery. `u` undoes a recovery and Ctrl-r redoes it; repeating
`:recover` cannot overwrite later edits or import the same backup into another list.
See [deleted lists and recovery](sync.md#deleted-lists-and-recovery) for storage and sync details.

### Backups

`:backups` lists the [automatic backups](backup.md), newest first, with the time, the reason and the number of
lists and tasks. `sudden loss` marks one made after many tasks had gone, `incomplete` one that is in doubt
about some tasks, and `damaged` one that cannot be used. What is wrong with the selected one stands below.

| Key | What it does |
|---|---|
| `j` / `k`, `gg` / `G`, `Ctrl-d` / `Ctrl-u` | move, or scroll the preview |
| `Enter` | on a backup: show what changed since |
| `r` | on a task: restore it as it was; on a list: restore what is missing from it |
| `R` | restore everything that is missing |
| `y` | in the preview: restore |
| `u` | right after a restore: take it back |
| `Esc` | one step back |

`r` and `R` show a preview first and write nothing. It says what comes back into which list and what stays, with the
reasons. When an old version replaces a task, it shows everything that differs, the present version first.
The question `y restore` appears once you have seen the end of the preview. `y` counts from half a second later, and
only if no `y` came in the second before, so a held key confirms nothing.
If something it relied on changed meanwhile, nothing is restored; look again.

Only `r` on a single task brings back an old version. To do that for a whole list or for everything, use
[`tdo backup restore`](backup.md#putting-old-versions-back).

`u` works while the panel says `u takes it back`. The panel can be closed while a restore runs; the status line then
tells how it ended. Afterwards `u` in the task
list takes it back too, if it was your last change.

### Reordering lists

Sidebar `m` starts moving the selected list within its heading ("Lists" or a configured
group); the Inbox and the fixed views cannot be moved. `j` / `k` (or `J` / `K`, the arrow
keys) move it one place, `gg` / `G` to the top or bottom, `Enter` saves and `Esc` cancels. The
order is saved to CalDAV and syncs to other devices through list metadata sync (`[sync]
metasync`, on by default): once devices have synced, they show the same order under a heading,
provided they group and hide the same lists, because a group's `lists` and `hidden` are local
configuration. A device with `metasync = false` does not adopt orders from others, but its own saves still write
the server, so devices with metasync on receive them. `Enter` saves at once, even
with automatic sync off; the next sync spreads it.
Like renaming and recoloring, the write is best-effort: the server offers no atomic
precondition, so a concurrent change on another device may be overwritten. Twydo reads the
result back and confirms it. If a list in the heading changes meanwhile (on another device or
by a sync), an unsaved move is cancelled; if the save is refused or only partly written, the
message says how many positions were saved and the sidebar shows the order the lists actually
have. A list whose own save was left uncertain is recovered through the usual pending-save
choices on its list card (keep my change, keep the server's, and so on).

## Views and completed work

No Scheduled view exists. Future-start tasks remain visible in All and their lists. Today includes started open tasks, placed in In Progress unless due today or overdue. Next 7 Days shows open tasks due within the next seven days, overdue ones included, from the lists that All shows. All and list views include tasks completed or cancelled in the last 30 days: subtasks beneath their open parent, the others under Done. The Done view includes all of them, grouped by the day they were closed.

Sidebar counts describe unfinished work, including future-start tasks; completed rows do not
increase them. The dedicated Done view shows its completed total.

Parents start collapsed. Unless you [switch the layout](#flat-and-tree), in Today, Next 7 Days, Done, [Search](#search)
and saved filters a subtask that belongs in the view has a row of its own, with its parent's name, and `Enter` on the parent shows the others beneath it
([tasks.md](tasks.md#subtasks-in-a-view)):

```
TOMORROW                                               4
▌○ Prepare release                                Tomorrow
▌  ○ Check notes
▌  ○ Follow up                                       18 Jan
▌  ✓ Draft outline
DAY AFTER TOMORROW                                     1
▌○ Publish  ↳ Prepare release                         6 Jan
```

When `Enter` has nothing to show beneath a parent, it says whether its subtasks have their own rows in the view, are left
out of it, or some of both. The number beside a date heading is that of the rows under it; the sidebar counts Prepare release and Publish, expanded or not.
In All and lists an open parent has all of these beneath it, with no separate rows.
A parent expanded in one view is expanded in the others; Search and saved filters keep their own.

### Flat and tree

Today, Next 7 Days, Done, Search and saved filters are flat: each subtask that belongs in the view has a row of its own.
All and lists are trees: it is beneath its parent, unless that is closed and the subtask open. `:view tree`, `:view flat` and `:view toggle` switch the open view,
and `:view reset` goes back to the layout above. Next 7 Days as a tree, with the parent expanded:

```
 Next 7 Days · tree
 TOMORROW                                               5
▌○ Prepare release                                Tomorrow
▌  ○ Check notes
▌  ○ Publish                                        6 Jan
▌  ○ Follow up                                     18 Jan
▌  ✓ Draft outline
```

- The view keeps its tasks, its count and the way it sorts and groups rows. A subtask beneath its parent is under the
  parent's date heading, and a heading left without rows is not shown. `Enter` on a parent adds the same further
  subtasks in both.
- `J` and `K` move only subtasks shown beneath their parent, so in a flat list those with rows of their own stay put.
- Each view, list and saved filter has its own layout until the TUI closes; nothing is written to the config. The title
  names it while it is not the usual one. A filter renamed here keeps it.
- Parents stay expanded or collapsed as they were. The status line counts what went out of sight:
  `tree · 3 matching subtasks under collapsed parents`. The cursor goes to the parent if its task is among them.

Completing or cancelling a task or item selects the next open one below it, also when the closed one stays in
sight, moves beneath its parent or repeats on a later date. At the end of open
work, it selects the nearest open row above if one remains; otherwise it clamps to the remaining
rows.

### Filtering subtasks

The `/` filter finds the subtasks that expanding their parent would show in the open view, whether the parent is
expanded or not. A match whose parent the filter hides names it:

```
 Personal · /passport · Esc clear
 NO DUE DATE                          1
›▌○ Passport  ↳ Packing list
```

Siblings that do not match stay hidden. Subtasks that have rows of their own anyway look as they do without the
filter. In [Search](#search) and saved filters the filter also finds the other
subtasks of a parent among the results, which need not match the query. Subtasks closed more than 30 days ago are found
only where they have rows of their own.

The filter leaves every family expanded or collapsed as it was, and so do the keys pressed under it: `a` adds a
subtask without expanding its parent. Only a clone that the filtered view does not show opens its list with its
parent expanded. When nothing matches, the number of hidden tasks is that of the rows `Esc` brings back.

## Search

`f` opens the Search view with the cursor in its query line. It finds tasks in all lists, by text,
tag, field, status, list or due date; [tasks.md](tasks.md#search) has the query language. `⌕ Search` in
the sidebar opens the same view: moving onto it shows it, and `Enter` or `l` goes to the query line if
it is empty or wrong, else to the results.

```
› has:"invoices from" not has:amount
TODAY                                                  1
▌↺ Pay water                            Bills      Today
NEXT 7 DAYS                                            1
▌↺ Pay electricity                      Bills     28 Dec
```

- **Typing.** Results change with every key. `Enter` or `Esc` goes to the results and keeps the query;
  `f` returns to the line. An empty line shows example queries. A query that finds nothing says
  `No tasks found`, with a notice if there is one.
- **What can come next.** The line under the query lists what fits at the cursor: filters and custom fields that
  start with the word (`li` offers `list:`, `am` offers `Amount:`), the values of `is:`, `due:`, `list:` and
  `has:`, and the existing tags in `#pa` or `tag:pa`. Lists, fields and tags come with the number of tasks the
  term finds: `#"pay later" 4 · #paid 2`. While `Tab` stands at the end of that line, the key puts in the first, with
  quotes if it needs them; otherwise it does nothing. The search itself takes only whole names. The line
  takes the place of an error or notice until the name is whole or the cursor leaves it. A field is offered
  only at the end of the query, because it takes the next word as its value. A very short pane has no such line.
- **A wrong or unfinished query** shows its error under the line and keeps the last good results,
  dimmed; no key acts on them. `Enter` does nothing. `Esc` puts the last good query back and goes to
  its results. If that one is wrong by now too (its list was deleted, say), `Esc` empties the line.
- **Rows** work as in other views and name their list; a narrow pane drops that column first. Open
  tasks come first, in the usual date groups, by due. Completed and cancelled ones follow together under
  DONE, newest first; those without a known time come last.
- **Subtasks** that match have rows of their own, unless you [switch to a tree](#flat-and-tree). A parent that matches starts collapsed; `Enter`
  shows its other subtasks: the open ones and those closed in the last 30 days.
- **A task that stops matching** after an edit leaves the results.
- **`/`** filters the results by title and notes, as in any view. `Esc` clears that filter and keeps the
  query; editing the query clears it too.
- **The query is kept** while the TUI runs, also while you look at other views. `Ctrl-s` saves it as a
  [filter](#saved-filters).

### Saved filters

Searches kept in `[[filters]]` of [config.md](config.md#filters) stand under **Filters** in the sidebar, below
Search, in the order of the file. Moving onto one shows its tasks, wherever their lists are, hidden and archived
lists included.

```
│ ⌕ Search               ││   #invoice is:open due:<7d              │
│ ─ Filters ──────────── ││ TODAY                                 1 │
│ ⌕ Invoices this week 1│2│ ▌↺ Pay water        Bills        Today  │
│ ⌕ Missing amount      !││ NEXT 7 DAYS                           1 │
```

- **The view** is that of Search for the same query, which stands dim above the rows. `Enter`, `/` and the
  other task keys work as there. A task that stops matching leaves the view.
- **The count** is "due today or overdue │ all" of the open tasks found, so a filter for completed tasks
  has none.
- **`!`** means that the query cannot be answered, for example because the list it names was renamed or
  deleted. The view then says why and has no rows. It works again when the list is back.
- **Saving.** `Ctrl-s` in Search, in the line or on the results, opens a card with the query and a name to
  fill in. An empty or wrong query cannot be saved. If the name exists, the card asks before it replaces that
  filter's query.
- **Changing.** `i` on a filter in the sidebar opens the card with its name and query. `f` on a filter, or in
  its tasks, opens Search with its query instead, so that you see the results while you change it; `Ctrl-s` there
  offers the same name. This replaces the query Search held.
- **Deleting.** `dd` in the sidebar, then `y`. The tasks stay.
- **Finding one.** `/` in the sidebar and a part of its name ([Finding a sidebar entry](#finding-a-sidebar-entry)).
- **Reordering.** `m` moves a filter among the others, with the keys of [Reordering lists](#reordering-lists).
  `Enter` saves the order to `config.toml`; if the filters changed meanwhile, the move is cancelled.
- On the card, `Tab` moves between the fields, `Enter` or `Ctrl-s` saves and `Esc` closes; it asks first if you
  changed something. `u` does not undo a change of a filter.
- These write `config.toml`, also through a symlink, and leave the rest of the file as it is. If the filter was
  changed in the file or by another window meanwhile, nothing is written; the card keeps your text and shows the
  other query. Twydo does not commit or push your dotfiles.
- A filter that is taken out of the config while it is open gives way to Today.

On a very short pane the error or notice moves to the status line, where the error of a wrong query
goes before other messages.

## Adding tasks

`o` opens an empty row below the selected task, `O` above it. Type the title straight into the
list; the status line shows where the task will go and when it is due:
`Inbox · Due Today · Enter save  Tab more  Esc cancel`, or `Under Plan trip · …` for a subtask.

When the open view will not show the new task, the line says why, and that `Tab` opens the card to change it:
`Inbox · No due date · Next 7 Days needs a due date · Tab card`. The reason can also be the `/` filter, a query
the title does not match yet, or a list that the view leaves out. On a narrow terminal the other keys, the sync
state and the end of a long name give way to it.

Details shows the new task as it will be saved, not the selected one, until the row closes.

| Where the cursor is | The new task |
|---|---|
| a list | goes into that list |
| Today | goes to the default list, due today |
| All, Done, Next 7 Days, [Search](#search), a [saved filter](#saved-filters) | goes to the default list, with no dates |
| a selected task | `a` adds a subtask under it |

The default list is `default_list` from the config ([config.md](config.md)), else the list named
Inbox, else the first list.

On a subtask, `o` and `O` insert after or before that sibling in the parent's
`X-TWYDO-ORDER` sequence, including when Tab opens the card. On the closed copy of a repeating
subtask, which has no place in that sequence, they add at the end, as `a` does. The view's sort
determines where a standalone task appears.

On the row:

- `Enter` saves. The cursor goes to the new task; when the view does not show it (a task
  without dates added in a date-filtered view, say), the status line says `… · Added to Inbox · gf follow · u undo` and the
  cursor stays; `gf` [goes to it](#following-a-task-to-its-list). A long title is shortened before the list's name. During a
  sync the line ends in `queued (a sync is running)`. `Enter` on an empty row closes it.
- When adding subtasks, each saved row is its own write and undo step.
- `Tab` opens the [edit card](#the-edit-card) for the new task, keeping the title.
- `Esc` closes the row and writes nothing. Items already saved by `Enter` stay.
- The title is edited with the [text keys](#editing-text); a paste goes in as one line.

`a` adds a subtask to the selected task. A subtask cannot itself have subtasks.

If a save is refused, the row stays with your text and the status line shows why. When the
parent was deleted meanwhile (on the phone, say), the row closes instead: there is nothing left
to add items to.

## The edit card

The task's row opens in place into a card; the rows below move down, and the list and the
Details pane stay in view. The view scrolls so the whole card shows.

On a new task's card, Details follows what you type: a date it cannot read yet says `can't be read yet`. The
status line starts with the reason while the open view would not show the task.

```
│ LATER TODAY                                     1 │
│ ╭───────────────────────────────────────────────╮ │
│ │ Call the dentist█                             │ │
│ │ ▌Inbox ▸                                      │ │
│ │ Due     2026-11-04 15:00  → Wed 4 Nov 15:00   │ │
│ │ Start   —                                     │ │
│ │ Repeat  none                                  │ │
│ │ Alert   none                                  │ │
│ │ Tags    (none)                                │ │
│ │ Notes   —                                     │ │
│ ╰ Ctrl-s save · Tab next · Esc cancel ──────────╯ │
│ TODAY                                           1 │
```

Fields, in `Tab` order:

| Field | Input |
|---|---|
| Title | text; must not be empty |
| List | the list, in its colour. `Enter` opens the list picker (as `m`); the choice is saved with the rest, as a move |
| Due, Start | a date (below) |
| Repeat | a typed rule (below); `none` when the task does not repeat |
| Alert | how long before the due date or time to remind (below); `none` for no alert. Not shown on the blank new-task card |
| Tags | names separated by commas ([Tags](#tags)) |
| Notes | `Enter` opens `$VISUAL` or `$EDITOR` (else `vi`); save and quit to bring the text back. `e` on a task does both steps. Nothing is written until you save the card; on a read-only task `e` shows the card and its reason without starting the editor |

A task's [custom fields](#custom-fields) are rows before Notes, after Tags.

A subtask has no List field because it lives in its parent's list. It otherwise has the same task fields.

- `Tab` / `Shift-Tab` (or `↓` / `↑`) move between fields (in Tags, `Tab` first
  [completes](#tags) a name); `Enter` saves (on List and Notes it
  opens the picker or the editor), `Ctrl-s` saves from any field.
- `Esc` cancels and writes nothing. An unchanged card closes at once. If you changed anything
  (the list too), or a new task has a title, the footer asks
  `Discard changes? y discard · n/Esc keep editing`: `y` closes the card, `n` or `Esc` goes back
  to it with everything you typed.
- Text fields are edited with the [text keys](#editing-text). Pasted text goes into the focused
  field as one line.
- `?` on Due, Start, Repeat or Alert shows that field's formats below it, an example with
  its meaning on each line (the tables below in short). While one of those fields is focused, the
  footer shows `? help` and the status line `? format help`. A card too narrow or too short for
  that table lists the examples alone; when even they do not fit, it says `no room for help`. The help
  follows `Tab` to the other three fields and comes back when you return to them from Title, List
  or Notes. `?` or `Esc` hides it and leaves the card open; with the help hidden, `Esc` cancels as
  usual. These formats never contain a `?`, so the key is free there; in Title, `?` is typed
  as text. Only a bare or shifted `?` opens the help.
- Only the fields you changed are written, as one save: the changes and the move are written
  together or not at all, and `u` undoes them in one step. If any part is refused, nothing is
  written, and the card stays open with what you typed and the reason.

Saving a changed Due on a repeating task asks, on the card's bottom border, which occurrences it
is for:

```
│ │ Due     2026-12-28        → Mon 28 Dec        │ │
│ │ Repeat  last day                              │ │
│ ╰ Enter only this one · f this and future · Esc back ╯ │
```

`Enter` moves only this occurrence, `f` moves the series too, and `Esc` goes back to the card with
your text. A narrow card shortens the labels and keeps the keys. Nothing is asked when Due did not
change or was cleared, when Repeat changed too, when a repeating task that had only a start gets a
due (it changes the series), when the repeat is `after done` with no weekday or day of the month, or
when Due moved back to the series date. When the rule cannot take the new day, only this occurrence
moves and the status line says `only this one; the series can't move: …`. See
[tasks.md](tasks.md#moving-one-occurrence).

When the Tasks pane is narrower than 40 columns or too short for the card, the same card opens
centred over the screen instead, titled `Edit task`. When the terminal is too short for the whole
card, it scrolls to keep the focused field and an error in sight.

Due and Start take:

| Input | Means |
|---|---|
| empty | no date |
| `today` `tod` `tomorrow` `tom` | that day |
| `3d` `2w` `1m` `1y` | from today (`m` is months; month ends clamp: Jan 31 + 1m = Feb 28) |
| `15th` | the next 15th after today |
| `fri`, `friday` | the next Friday, never today |
| `2026-11-20` | that date |
| a time after any of these, or alone (today) | `5pm`, `930a`, `9:30 pm`, `14:30`, `noon`, `midnight` |

A bare number such as `9` is rejected as ambiguous. Start takes the same input as Due, time
included. A bare start date has no time, except next to a due with a time: there it is midnight in
the due's stored form (see [data-model.md](data-model.md#dates-and-repeats)). The text beside
each date shows how it was read (`→ Fri 6 Nov 10:00`).

Times are shown and typed in the configured [`timezone`](config.md), also for a task whose due is
stored in another zone; see [data-model.md](data-model.md#dates-and-repeats). When the stored day
differs from the one shown, the text beside Repeat names the day it counts from
(`from due date (15 Jan in America/New_York)`). A new rule whose days do not include that day is
refused there too. When a changed Due would change the rule, the text names both: the rule that
stays with `only this one`, then the one `this and future` writes.

Repeat takes a rule, then any modifiers:

| Input | Repeats |
|---|---|
| empty, `none` | never (on a repeating task: removes the repeat) |
| `daily`, `3d`, `every 3 days` | every N days |
| `weekly`, `biweekly`, `2w`, `every 2 weeks` | every N weeks |
| `monthly`, `3m`, `every 3 months` | every N months, on the due date's day |
| `yearly`, `2y`, `every 2 years` | every N years, on the due date |
| `mon thu`, `mon,thu`, `every mon and thu`, `workdays` | on those weekdays (`workdays` is the config's `work_days`, default Monday to Friday) |
| `last day`, `last day every 2m` | on the last day of the month |
| `2nd tue`, `last fri` | on that weekday of each month |
| `1st weekday`, `last weekend day` | on that workday (Monday to Friday) or weekend day of each month |
| modifiers: `after done`, `until 2027-06-01`, `10 times` | from the completion date; until a date; that many times |

**Alert** input:

| Input | Means |
|---|---|
| empty, `none` | no alert (on a task with one: removes it) |
| `15m`, `15min`, `4h`, `1d`, `2w` | that long before the due date or time; a date-only task counts from midnight |
| `15 min`, `2 hours`, `1 day`, `1h 30m` | the same, with spaces or words |
| `1h30m`, `1d2h` | units combined, largest first |
| `at due` | an alert at the due time |
| a trailing `before` | ignored: `15m before` is `15m` |

Beside the field the card shows when the alert fires, from what Due holds now, in the configured
[`timezone`](config.md): `→ Mon 28 Dec 23:45`. After it:

| Note | Means |
|---|---|
| `past` | that time has gone by; it does not say whether the reminder was sent |
| `no due time: from 00:00` | the due date has no time, so the alert counts from midnight |
| `from the start` | the task has no due date; an alert another program stored counts from the start |
| `start has no time: from 00:00` | the same, from a start date with no time |

While Due cannot be read or saved, the line says why instead. See
[desktop reminders](tasks.md#desktop-reminders).

The card shows the stored alert in the largest unit that divides it (`24h` reads back as `1d`),
and saving it unchanged writes nothing. On a task with alerts Twydo can't write back the field is
read-only ([tasks.md](tasks.md#alerts)).

Tasks use one task form; the Type field is gone. The form has Title, List, Due, Start, Repeat,
Alert and Notes, the [Tags](#tags) row, and rows for [custom fields](#custom-fields). On a subtask, List is inherited. A parent has **+ Add subtask**. Date, repeat and
alert input is parsed and previewed before saving. Invalid data or a structural read-only reason
leaves the form open with the typed values.

## Tags

The card has a **Tags** row for the task's [tags](tasks.md#tags), between Alert and the custom
fields. `#` in the Tasks or Details pane opens the card on it, or a
[card of its own](#marking-several-tasks) while tasks are marked.

```
│ │ Alert     none                                │ │
│ │ Tags      invoice, pa█                        │ │
│ │           pay later, paid, parents        Tab │ │
│ │ Notes     —                                   │ │
```

- **Existing tags** are listed under the row while it has focus: the most used first, and once you type,
  those that start with the name at the cursor, then those that contain it. While `Tab` stands at the
  end of that line, the key replaces the name with the first tag. Otherwise it goes to the next field,
  as when the name is whole, fits no tag, or the first tag does not fit on the line; the footer says
  which. Under a name no task has yet, the line says `new tag`.
- To make a new tag that is part of another, such as `pay` beside `pay later`, press `Enter`, leave the
  row with `↓`, or type a comma: only `Tab` completes.

- Type the names separated by commas, also inside quotes. A `#` before a name is dropped, and after
  it a name may be quoted as the list shows it: `#"pay later"` is `pay later`. A `#` in a title
  means nothing.
- A tag the row could not give back as it is, such as one with a comma or one that starts with `#`,
  is shown dim after the text, with `…` when not all of them fit, and is never written.
  [`tdo op`](tasks.md#tags-from-a-script) can remove it.
- The tags are saved with the rest of the card, in one write and one undo step.
- **When the task changed meanwhile** and a save is refused, the card takes the saved tags, without
  those you removed and with those you added. If the task is gone, the message names what you typed,
  as in `not saved: −#open, +#paid; …`.

In the task list, tags follow the title as the search reads them: `#invoice`, `#"pay later"`. Only
whole tags that fit in otherwise free cells are shown: they never shorten a title, `(queued)` or a
parent's name, and are the first to go on a narrow pane. The Details pane has a Tags line with all of
them, above the custom fields.

## Custom fields

The card of an existing task lists its [custom fields](tasks.md#custom-fields), one row each. The
card for a new task has none.

```
│ │ Alert     none                                │ │
│ │ Supplier  billing@supplier.example every time │ │
│ │ Amount    214.50 PLN█               this time │ │
│ │ + field                                       │ │
│ │ Notes     —                                   │ │
│ ╰ Ctrl-s save · Ctrl-t every/this · Ctrl-x remove ╯ │
```

- **Fill in.** `F` in the Tasks or Details pane opens the card on the first "this time" field, or on
  `+ field` when there is none. Filling in an amount is `F`, the amount, `Enter`. It is always the
  same field, also when it already has a value: the cursor is at its end, and `Ctrl-u` clears it.
  `Tab` goes on to the next.
- **Add.** On `+ field` type the name, then `Enter` or `:`, then the value; `Enter` then saves the
  card. `Enter` on an empty `+ field` saves too. Pasting `Amount: 214.50 PLN` there fills in both,
  split at the first colon, and does not save. A name that did not become a field is refused on save.
  `+ field` is there when the task has fields, or after `F`.
  While `+ field` has the keys, the line under it lists the field names other tasks use, the most used first,
  without those on the card. As in [Tags](#tags), `Tab` puts in the first while it stands at the end of that line,
  and `new field` says that no task uses the name yet. Only the name is filled in.
- **Kind.** On a repeating task or a subtask of a repeating parent, and while Repeat on the card has
  text, each row shows `this time` or `every time`, and `Ctrl-t` switches. A new field is for this
  time.
- **Remove.** `Ctrl-x` removes the row with the next save. Emptying a value keeps the field. To
  rename a field, remove it and add another. After removing one of two fields with the same name,
  save before editing the other or adding that name again.
- A focused name too long for its column is given in full above its value.
- The card's changes are one save and one undo step.

A field another program wrote may be [unclear](data-model.md#custom-fields), and its row says why.
With `kind unknown` the value is not shown; `Ctrl-t` gives the field a kind, "this time" first, and
an empty value. A field whose name is used twice or is not valid can only be removed. Removing an
unclear field is refused if the task's file changed since the card was opened.

**When the task changed meanwhile** and a save is refused, the card shows the saved version with your
typing on top, matching fields by name; the message names the fields your next save replaces. If the
occurrence was completed, "this time" changes are not carried over: the card says what you typed, as
in `Amount 214 was for 28 Dec, now completed`, and saving again does not write it.

The Details pane lists the fields after the dates, one line each. A long value ends in `…`; the card
has the whole text. An empty value shows as `—`, and "this time" fields are marked on a repeating
task. The task list shows no fields. Below 110 columns there is no Details pane, so the fields are on
the card only.

## Reordering items

In the Tasks pane, `J` moves a subtask after its next visible sibling and `K` before
its previous visible sibling. At either end, a message is shown and nothing is saved.
The closed copies of a repeating subtask are passed over. Selection follows the moved item. Moves stay within the same parent and displayed section;
independently shown subtasks in flat date views and detached children cannot be moved
with these keys. Sidebar/Details focus and overlays do not issue moves.

With a search hiding siblings, the move is relative to the next visible sibling in the full
saved sequence. For example, A,B,C,D with B hidden becomes B,C,A,D when A moves past C.
Hidden siblings keep their relative order. Details uses the resulting sibling sequence.
Each move is one undo step; a move during sync is queued and appears immediately, like other
edits. Refused stale queued moves are reported through the normal queue feedback.

Subtask order is stored in `X-TWYDO-ORDER`; the phone and TUI use the same order.

## Not in the TUI yet

Natural-language input on the new row (dates typed with the title).
