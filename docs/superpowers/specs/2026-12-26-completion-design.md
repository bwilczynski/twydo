# Completion in the TUI and the shell

Date: 2026-12-26. Status: approved by the user on 2026-12-26. Issue #100.

The user asked for shell completion and for completion inside the TUI, "in command mode, search query
etc.", and misses it mostly in the TUI. Extends the [tag hints design](2026-12-26-tag-hints-design.md) and the
[search design](2026-12-25-search-design.md). Points marked *(my call)* are proposals.

## 1. Goals, non-goals, anti-goals

**Goals:** see what can be typed next on the `:` line, in the Search line and in `+ field`; finish it with
`Tab`; see what a command takes before running it; complete `tdo` in zsh, bash and fish.

**Non-goals:** the `/` filter and the pickers, which narrow their rows as you type; values of custom
fields; backup ids and directories; task UIDs, queries, field names and conflict ids in the shell;
picking a match other than the first; the phone; list names where `tdo op` takes an id.

**Anti-goals:** a completion that writes something the user did not see, or runs anything; a `Tab` in the
shell that starts, restarts or waits long for the daemon; a query or command whose meaning changes.

## 2. Approaches

| | Approach | Trade-off | Outcome |
|---|---|---|---|
| A | **The hint line of the tags, everywhere** | One meaning of `Tab`; covers nothing; only the first match can be taken | **Chosen by the user** |
| B | A pop-up menu with descriptions | Best for discovery; covers tasks, and its keys clash with the card's | Not chosen |
| C | The hint line, `Tab` cycles | Reaches every match; on the card a second `Tab` is already "next field" | Not chosen |

For the shell *(my call)*: `clap_complete` calls `tdo` on each `Tab`, so lists and tags can be offered. A script
generated once knows only subcommands and flags. The cost is its `unstable-dynamic` feature:
the script must come from the same `tdo` that answers, so it is made at shell start (§6).

## 3. Rules for every hint in the TUI

- One dim line of matches, whole ones only, as many as fit, then `…`. `Tab` stands at its right edge when the key
  would complete, and takes the first match only if the last frame showed it in full.
- Matching ignores case. Matches that start with the typed text come first, then those that contain it,
  except where §4 and §5 say "starts with" only.
- With nothing typed yet, the line lists what is possible and `Tab` completes nothing. Whenever `Tab` completes
  nothing, it does what it does today: nothing on the `:` and Search lines, next field on the card.
- `Tab` replaces the whole word or name the cursor is in; the cursor then stands behind it.
- No other key completes. `Enter` always takes the text as typed.
- **Each completion is read again** by the code that runs the command or query, and must give the thing the
  line showed. Each command and the search look a list up in their own way, so each is asked in its
  own way. A list is written by name when that finds this list, else by its id. A list that neither finds is left
  out.
- A list written by its id is shown as `Bills (a1b2)`, id included, so two lists with one name can be told apart.
  The id counts as part of what must have been seen in full.
- Hints come from the snapshot the TUI already has. Drawing one never calls the daemon.

## 4. The `:` line

```
 COMMAND :li█       list <name> · lists · list-backups …          Tab
 COMMAND :list bi█  Bills · Birthdays                             Tab
 COMMAND :sync █    on · off
 COMMAND :sync! █   sync! <list>
```

- The hint stands two cells behind the text, on the same line. It takes the place of the focus label and the
  position at the right. The typed text goes first, then warnings and the sync state, then the hint. If
  the first match does not fit in full, there is no hint and `Tab` does nothing.
- **The command.** Matches are listed with what they take, in the order of one table *(my call)*: `list <name>`,
  `lists`, `sync [on|off]`, `sync! <list>`, `discover`, `conflicts`, `errors`, `recover [<backup-id> <list>]`,
  `forget-list [list]`, `list-backups`, `export-list-backup <backup-id> <directory>`, `quit`. `q` still
  works, and is not listed.
- `Tab` writes the name only, not the `<…>` part, and a space behind it when the command takes something and has
  none yet. A name typed in full comes first, so `Tab` on `:list` gives `:list ` and on `:sync` gives `:sync `.
  A full name that takes nothing has no `Tab`; other commands that match it are still listed.
- **What it takes.** Behind the command:

| Command | Hint |
|---|---|
| `list` | all lists, in the sidebar's order, then hidden and archived ones |
| `forget-list` | the same |
| `sync` | `on`, `off` |
| `sync!` | only lists whose last sync found them emptied; with none, its usage |
| `recover`, `export-list-backup` | the usage, without `Tab` |
| the others | none |

- `sync!` can empty a list for good, and asks nothing. It therefore offers no list that is not waiting for that
  answer *(my call)*, and always writes the id: a name typed here means a directory of that name first, which
  a sync can add between `Tab` and `Enter`. Any list can still be typed.
- An argument that is whole has no hint. An unknown command has none either; `Enter` says why, as today.
- Commands, their usage messages and the hints come from the same table, so they cannot drift apart.

## 5. The Search line and `+ field`

```
› is:open li█                   › list:pe█                      › not has:in█
  list:                  Tab      Personal 12 · Pets 3    Tab     "invoices from" 9         Tab
```

The query parser decides which term the cursor is in, as it does for tags. The line under the query is shared
with errors and notices as it is for tags: it is the hint's while there are matches to show, and the name
at the cursor is not whole.

| At the cursor | Hint | `Tab` writes |
|---|---|---|
| a bare word, at least one letter | filters, then field names, that **start with** it: `is:`, `due:`, `list:`, `tag:`, `has:`, `Amount:` | the name with its colon, no space |
| `is:` | `open`, `done`, `cancelled`, `repeating` | the value |
| `due:` | `today`, `tomorrow`, the weekdays, `none`; after `<`, `<=`, `>`, `>=` without `none` | the value, the sign kept |
| `list:` | lists, with the number of tasks the term finds | the name, quoted if needed |
| `has:`, `field.` | names of custom fields; `has:` with the number of tasks | the name, quoted if needed; `field.` also the colon |
| `#`, `tag:` | tags, unchanged | unchanged |

- A bare word is also ordinary text. The hint does not change what is searched, and nothing is completed
  without `Tab`.
- Quoted text and the value of a custom field have no hint, and neither does a bare word with a sign such as
  `-` or `(` in front.
- **A field name is offered only at the end of the query**, with nothing but spaces behind it. A field takes the next
  word as its value also after a space, so completing `am` in `am invoice` would swallow `invoice`. The built-in
  filters do not, and are offered anywhere.
- A name with its colon is not a whole term yet, and gives today's "needs a value" error until one is typed.
- A field called like a filter or a reserved name is written `field.due:`. Names are quoted where the parser
  needs it: `"invoices from":`.
- Every short form the parser reads (`tod`, `mon`, `3d`, a date) stays valid. A `due:` value that can be read
  already is whole, so `due:mon` has no hint.
- `not` itself is not offered *(my call)*: it is as short to type as to complete.

**`+ field` on the card** gets the same line under it as Tags has, there for as long as the row has focus:

| Typed | The line | `Tab` |
|---|---|---|
| nothing | the most used field names, or `no fields yet` | next field, as today |
| part of one or more names | those names | writes the first; `Enter` or `:` then goes to the value |
| a whole name | blank | next field |
| matches nothing, but could be a name | `new field` | next field |
| no valid name | blank | next field |

Field names are collected like tags: from every task, one entry for names that are the same to the search, the most used
spelling, the most used name first. Names the card cannot write or already has are left out. A
completed name gets no value and no kind from other tasks; a new field is still for this time.

The footer and the status line say `Tab complete` when `Tab` would, as for tags.

## 6. The shell

```sh
eval "$(tdo completions zsh)"     # ~/.zshrc, after compinit
eval "$(tdo completions bash)"    # ~/.bashrc
tdo completions fish | source     # ~/.config/fish/completions/tdo.fish
```

- `tdo completions <zsh|bash|fish>` prints the script, the form the user has in `synoctl` (decided by the user). It
  needs no configuration and no daemon, and is listed in `tdo --help`. Another shell's name is a usage error, exit 2.
- The script calls `tdo` again on each `Tab`, marked by the environment variable `TWYDO_COMPLETE`. That is
  internal: clap's usual `COMPLETE` is not used, so one that is set for something else does not change what `tdo` does
  *(my call)*. The script calls `tdo` as it was called itself, so a plain `tdo` is looked up on the `PATH`
  each time and an upgrade does not leave an old path behind.

- Subcommands, flags and fixed values complete with their help. Hidden commands and flags are offered only when
  nothing visible matches what is typed, which is how clap does it.
- **Lists**, as ids with the name as description: `op add --list`, `op move --to`, `op reparent --list`. zsh and
  fish show the description. The shell matches what is typed against the id, so the way to choose by
  name is `Tab` on the empty value.
- `sync --force-delete` offers no lists, for the reason `:sync!` is narrow *(my call)*.
- **Tags**, as plain names, the most used first: `op add --tag`, `op edit --tag`, `op edit --remove-tag`.
- A tag is offered only if the command reads it back as that same tag. A foreign tag `#paid` is left out, because
  `--remove-tag "#paid"` takes off `paid`. For `--tag` the name must also be one that can be written.
- **One argument, whatever the name holds.** zsh and fish quote what they insert. clap's bash script does not, so
  in bash, values with anything but letters, digits and `_ - . / % +` are left out: `pay later` would
  become two arguments, and `a;b` two commands. That holds for paths too. No shell gets names that start with `-` or `~`.
- Paths complete as files where a flag takes a path.
- **The daemon.** Lists and tags are asked from a daemon that is already running and speaks this
  protocol, on one connection, with one limit of half a second for connecting, hello and answer together. An
  older daemon with the same protocol is asked too, and is not replaced as other commands do. Otherwise there are no
  lists and tags, silently: nothing is started, replaced, logged or printed, and the rest still completes.
- When the line names another setup with `--vdir` or `--socket`, lists and tags are not offered *(my call)*:
  they would be another setup's names. All words the shell passes are looked at. fish passes none behind the
  cursor, so there an option further right goes unnoticed.
- Without `TWYDO_COMPLETE` in the environment the other commands behave exactly as before. The check
  runs before anything else in `main`.
- The protocol does not change.

## 7. Left to the builder

Names, modules and signatures. What reads the query, collects field names and writes quoted names belongs in
`twydo-core` beside the tag index; the command table belongs to the TUI. The tag offer becomes one
offer shared by all hints rather than a second mechanism.

## 8. Tests and docs

- **Core:** the term at the cursor for every row in §5, in finished, unfinished and wrong queries, also after `not`.
  Each completion is parsed again as a whole query and must find what the hint said, with the other
  terms unchanged; for a name with its colon, after a value is added. A field name before another word. Lists with the same name, a name equal to another list's id, names with quotes and spaces.
- **TUI:** every row of the tables in §4 and §5; the cursor in the middle of a word; narrow terminals with a
  long sync state; `Tab` after the snapshot changed; `Enter` on a half-typed command. Every command in the
  table is known to the command line, and each `:list` completion opens the list shown.
- **Shell:** the binary is called as each shell's script calls it, against an isolated daemon, for
  subcommands, lists and tags, with the script taken from `tdo completions`. Without a daemon: static answers, exit 0, nothing on stderr and no daemon afterwards.
  With a daemon that does not answer, or answers each step late: back within the one limit. With an older daemon, or
  one that refuses the protocol: still the same daemon afterwards. In a real bash and zsh, where installed, names
  with spaces, `;`, `*`, `$` and quotes are completed and the arguments that arrive are compared.
- **Docs:** `docs/tui.md` (Commands, Search, Custom fields), `docs/install.md` (shell completion) and
  `docs/tasks.md`, where it lists the options for scripts. macOS stays untested, as noted there.

## 9. Order of work

One branch, four `feat` commits, each complete with tests and docs: the `:` line, the Search line, `+ field`,
the shell. Closes #100.
