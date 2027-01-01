# The daemon protocol

`tdo daemon` serves the TUI and the CLI over a Unix socket. You can write your own client
against the same protocol. This page is the short version; the design has the detail
([§6](superpowers/specs/2026-11-09-daemon-design.md#6-the-protocol), with later generations in the current schema), and the schema files below
are the reference. The protocol is generation 8, as declared by the daemon. The generated schema is the reference for client integrations. Read the schema before building an independent client; method results evolve with the generation.

## The socket

`--socket`, else the `TWYDO_SOCKET` environment variable, else `$XDG_RUNTIME_DIR/twydo/tdo.sock`
(`$TMPDIR/twydo/tdo.sock` on macOS). The socket is `0600` in a `0700` directory. The daemon
refuses connections from other users, and a client should check the daemon's user the same way.
A client may start the daemon with `tdo daemon --detach`, or through the service unit
`tdo daemon install` writes ([install.md](install.md#start-it-at-login)).

Messages are JSON-RPC 2.0, one per line (UTF-8, `\n`-terminated), in both directions. Requests
may be pipelined; responses carry the request's `id`. Messages without an `id` from the daemon
are notifications.

To see the traffic, use [`tools/tdo-sniff.sh`](../tools/tdo-sniff.sh) (needs `socat` and
`jq`). It logs each message as one JSON line, `{"t", "conn", "from": "tdo"|"daemon", "msg"}`.
Run without arguments, it is a standalone proxy that writes the traffic to stdout until Ctrl-C:
start `tdo` (the TUI too) in another terminal with the `TWYDO_SOCKET` it prints, and filter with
jq, for example `tools/tdo-sniff.sh | jq -c '{from, m: .msg.method, id: .msg.id}'`.
`tools/tdo-sniff.sh status` runs one command and writes its traffic to stderr, or to a file with
`TDO_SNIFF_LOG=<file>`. To ask a running daemon directly, `daemon.info` answers before any
`hello`:

```sh
echo '{"jsonrpc":"2.0","id":1,"method":"daemon.info","params":{}}' \
  | socat - UNIX-CONNECT:"$XDG_RUNTIME_DIR/twydo/tdo.sock"
```

## `hello`

The first call. It names the client and the instance it means:

```json
{"jsonrpc":"2.0","id":1,"method":"hello","params":{"client":"my-client","version":"0.1.0",
 "protocol":8,"session":null,
 "instance":{"config":"/home/user/.config/twydo/config.toml","vdir":null}}}
```

The result has `daemon` (its version), `protocol`, `epoch`, `session` and `vdir`.

- `instance` is the absolute config file path (from `XDG_CONFIG_HOME` or `HOME`) and the
  `--vdir` override, if any. A daemon serving another configuration answers with error kind
  `wrong_instance`, so a client with the wrong socket setting never reads or writes the wrong
  data. Do not stop or restart a daemon that refused you this way.
- A `protocol` that does not match is refused with error kind `protocol`.
- `epoch` identifies the daemon process. If it changes after a reconnect, every revision number
  has restarted and every session is gone.
- `session` is the undo session. Pass the previous one when you reconnect to keep your undo
  stack.
- Before a successful `hello` only `hello`, `rpc.discover`, `daemon.info` and `daemon.shutdown`
  work.

## Data, writes and events

- `views.get` takes `{view, list?}` and returns a finished view for thin clients
  (a phone, a display) that hold no view logic: dated sections with labels (a `completed`
  section also carries its `date`, since a view can have several), rows with relative due text,
  overdue and pending flags, and the `capture` target for a new task. Rows also carry `due_date`, the due day in the
  configured timezone (absent without a due date), for clients that format dates themselves. Dates and
  groups follow the daemon's clock in the configured timezone (`now`, `today`). A client that
  writes from a view sends `based_on` built from the result's `epoch` and `revision`. The result
  also carries `sync` (absent without `[sync]`): `attention`, a `headline`, an optional `detail`
  (at most 300 characters; any URL in it is cut to its host, so no username, password or
  path reaches a phone) and `last_success`. `attention` is true when sync needs a person: a
  failing sync, failed list discovery, a list emptied and not applied (with the
  `tdo sync --force-delete` command), conflicts or automatic sync off. It informs only.
  `reminders` (`{error}`) is present while the notifier cannot deliver; `error` is the daemon's
  `notifier_error` text, and a phone shows it as a warning.
  `view` is `inbox`, `today`, `all`, `done`, `next_days`, `list` or
  `dashboard`; the set is open, so a client treats an unknown value it receives as unknown.
  `list` names one list by its collection id in `list`, which is required for `list` and
  refused (error kind `invalid`) for every other view. A list id that does not exist, an
  unknown `view` and a missing `list` are refused the same way.
  `next_days` covers the next `days` days (an integer from 1 to 365): the open tasks of All's lists
  due no later than today + `days` − 1, overdue included, by due date in All's date groups. A subtask among them
  is a row of its own (`depth` 0, with `parent`) also when its parent is one. `days` is
  required for `next_days` and refused for every other view; `days: null` counts as absent,
  like `list: null`. `next_3_days` is a deprecated alias for `{view: "next_days", days: 3}`,
  still accepted and never sent.
  The rows are those of a view with every parent collapsed: `today` and `next_days` have no row for a
  subtask that is not in the view by itself (`tasks.get` has a task's subtasks). The `title` of any other view is its
  sidebar name; for `next_days` that is "Next N Days" for any `days`, also one the sidebar does
  not list. `capture` is the list that view's new tasks go to (the named list for `list`, the
  default list for the others; `today` also sets its due date).
- `dashboard` is for a display device: one result composed from the core views, with its own
  title, `Dashboard` (it is not a sidebar view), with the default list as `capture`. Its sections come in this order: `overdue`
  (Today's overdue group), `today`, `completed` (Done's group for today without the cancelled tasks, with `date` set to
  today), `tomorrow`, `day_after_tomorrow` (Next 7 Days' groups), then All's `next7_days`,
  `next2_weeks`, `next30_days` and `future`. Only top-level rows (`depth` 0) appear: a
  subtask has one in the overdue, completed and day sections, but none in the upcoming ones while its parent is an open task of All. A
  task appears once: completed today wins over overdue, overdue over a day, a day over
  upcoming. The upcoming sections hold open tasks due after the day after tomorrow, in All's
  order (not re-sorted by date), at most 10 in all. `today`, `tomorrow` and
  `day_after_tomorrow` are always present, even empty; the other sections only when they have
  rows. `open_count` is the open rows in `overdue` and the three day sections; upcoming rows
  are not counted. `dashboard` takes no `list` and is not a `views.list` entry.
- `views.list` takes no parameters and returns the sidebar for a view picker: `epoch`,
  `revision`, `now`, `today` and `entries`, in display order. An entry is a heading
  (`{heading}`, such as a configured group or "Lists") or a view `{view, name, color,
  open_count, due_count}`. `view` is the `views.get` params that open it, so a client passes it
  back unchanged. The focus lists come first (the Inbox list as `{view: "inbox"}`, then
  `today`, `{view: "next_days", days: 7}`, `all`, `done`), then the other visible lists as
  `{view: "list", list}` under their headings. Hidden and archived lists are left out. `color` is `#rrggbb` for a list (the Inbox entry carries its list's
  colour) and null for Today, Next 7 Days, All and Done.
  `open_count` and `due_count` are the counts the TUI sidebar shows: the open tasks, and those
  due today or overdue.
- `settings.get` takes no parameters and returns what a phone's Settings screen shows: the
  daemon's `version`, the `protocol` generation, `server` (the CalDAV server's host, with the
  port only when it is not the scheme's default; never the username, path or credentials;
  absent without `[sync]`), and `sync` and `reminders` exactly as `views.get` carries them.
- `tasks.get` takes `{uid}` and returns one task for a thin client's task screen, with the daemon
  clock and snapshot revision. `task` includes UID, title, list, due and start text, overdue and
  due-today flags, repeat text, alerts, load warnings, edit-block reason, conflict/pending state,
  completion state (`completed` is true for a cancelled task too, which also has `cancelled`; so do
  view rows and `children`), note, parent, subtask count and family-link facts. `children` lists subtasks
  (open in sibling order, then completed and cancelled newest first), with their due/status and edit-block
  details. `form` contains the fields, starting values, previews, alert editability and opaque
  basis needed to open the TUI-equivalent edit form. Unknown UIDs are refused as invalid.
- `tasks.query` takes `{query}`, a [search query](tasks.md#search), and returns the matching tasks:
  what [`tdo query`](tasks.md#tdo-query) prints, without `schema`. It reads the task files afresh, not
  the published snapshot, so act only on an answer with `healthy: true`. A wrong or empty query is
  refused (error kind `invalid`). Paired phones and display devices cannot call it. It is an addition
  to generation 8: a daemon without it answers that the method is unknown.
- `filters.create` (`{filter}`), `filters.update` (`{expected, filter}`), `filters.delete` (`{expected}`) and
  `filters.reorder` (`{expected, names}`) change `[[filters]]` in [`config.toml`](config.md#filters). A filter is
  `{name, query}`. `expected` is what the client saw: one filter, or for a reorder all of them in their old
  order; if the file no longer agrees, nothing is written (error kind `invalid`). A new query that is empty
  or wrong is refused too. The answer is `{revision}`, that of a snapshot with the change; it does not wait
  for a running sync. Without a config file, or when that file names another vdir than the daemon's,
  they are refused. `snapshot.get` carries the filters in `filters`, beside `config`, and what was left out in
  `config_warnings`. Paired phones and display devices cannot call these methods. They are an addition to
  generation 8, like `tasks.query`.
- `backup.status`, `backup.create`, `backup.init`, `backup.list`, `backup.lists` (`{id}`: the lists of one backup
  with id, name and number of tasks), `backup.find` (`{text}`), `backup.diff`
  (`{id, against?, list?, task?}`), `backup.verify` (`{id?}`), `backup.dismiss` (`{id}`) and
  `backup.settle` (`{operation}`) are what [`tdo backup`](backup.md) calls. The `id` of `backup.diff`, its `against` and that of
  `backup.verify` may be `latest`, as may that of `backup.lists`.
  `backup.create` and `backup.init` answer when they are done, which may be after a running sync; sending
  `backup.create` again makes another backup. `status.get` has `backup`: the last backup and check, the
  `error` that keeps backups from being made and `warnings` about sudden losses.
- `backup.preview` (`{id, selection}`, with `selection` one of `{tasks: [uid]}`, `{list}` or `{all: true}`)
  says what a restore would do and returns a `digest` of everything it relied on. `backup.restore`
  (`{request_id, id, selection, digest}`) is a job that does it, or fails when the digest would now be another. It
  finishes with a `restored` result: the `op_id` for `journal.revert`, and how many `tasks`. It is also a step
  for `op.undo` of the calling session. An item of the preview that replaces a task has `fields`: each difference with
  the task as it is now (`before`) and as it would be (`after`). With `to` in the selection, the id or name
  of a list that exists, the tasks are copied there under new UIDs: each item has a `copy`, and `still_here` stands
  for a task that still exists and was not named. `from` beside `selection` names another backup folder by its
  whole path, as the daemon sees it; only the daemon reads it, and nothing is written there. `backup.restore` needs
  the same `from`. The preview gives the list as `to`, the folder without links as `store`, and repeats the two
  request fields in `asked`. A daemon that does not know them ignores them: a client that sent one must not go on
  unless `asked` has it. Edits made while
  it runs are queued. A job cut off by a crash ends as `restored` when recovery finished its operation. Paired phones and display
  devices cannot call these methods. They are additions to generation 8, as are `to`, `from` and `backup.lists`.
- `tasks.form` uses the daemon's form parser for edits and new tasks. Pass exactly one of `uid`
  or `new` (`{collection, parent?, due?}`), optional `initial` and `opened` from when the form was
  opened, and typed `values`. It returns `epoch` and `revision` for submission, the interpreted
  form, a proposed `op` if all fields validate and something changes, or an `error`. If the saved
  task changed since opening, the daemon rebases the typed form and reports `changed_since`,
  `rebased` (new initial values/basis, overwritten and dropped fields), plus any date conversion
  `notices`. The method reads one published snapshot and does not write.
- One occurrence of a repeating task can have its due changed on its own
  ([tasks.md](tasks.md#moving-one-occurrence)). In a `save` or `edit` op the change
  `{"DueOnce": due}` moves this occurrence only, and `{"Due": due}` moves the series.
  `DueOnce` takes the same value as `Due`, but not `null`. It is refused on a task without a
  repeat or a due, or in one op with `Due` or `Repeat`; on an `after done` repeat with no
  weekday or day of the month it does what `Due` does. When a client should ask which is meant,
  `tasks.form` sets `once` (`{op, notices}`): `op` and `notices` beside it are then "This and
  future", and those inside it "Only this one". Without `once`, submit `op` as it is.
  `tasks.get` returns `series_due` (`31 Dec`, with the time when it differs from the due's) on a
  moved occurrence.
- [Custom fields](tasks.md#custom-fields). Tasks in `snapshot.get`, `tasks.get` and `export` have
  `fields` (`{name, value, per, unclear?}`, in file order) and `occurrence`, the stamp of the
  occurrence ([data-model.md](data-model.md#custom-fields)). `snapshot.get` leaves both out when
  empty; in `tasks.get` and `export` they are always there. `per` is `series` or `occurrence`;
  `value` and `per` are `null` when the kind is unknown. In a `save` or `edit` op:
  `{"SetField": {name, value?, per?, occurrence?}}` sets or adds a field and leaves what is not
  given (a new field is empty and for this time);
  `{"RemoveField": {name, occurrence?}}` removes one; `{"RemoveFieldAt": {index, rev}}` removes an
  unclear one by its position in the task's `fields`, counted from 0, `rev` being the task's `rev`
  from `snapshot.get`, and is refused if the file changed. `RemoveFieldAt` is applied before every
  other change; the others are applied in the order given, so removals go first: they make room
  under the limit, and a removed name can then be added again. `occurrence` is the stamp the client
  saw, left out if the task had none; `""` is not the same as left out and matches no task. It must
  match when the change sets or removes a "this time" field, sets a field of unknown kind, adds a
  "this time" field or changes a kind; a client that leaves it out on a task that has repeated is
  refused. A new task takes `fields` (`{name, value, per?}`). `tasks.form`
  takes no field input: the `op` it returns leaves fields as they are.
- [Tags](tasks.md#tags). Tasks in `snapshot.get`, `tasks.get`, `tasks.query` and `export` have
  `tags`, a list of names, each once, as first spelled. `snapshot.get` leaves it out when empty; in
  the others it is always there. In a `save` or `edit` op, `{"AddTag": {name}}` adds a tag and
  `{"RemoveTag": {name}}` removes every spelling of one. All removals of an op are applied before
  its additions, and one tag in both is refused. An op in which no change has an effect (adding a
  tag that is there, removing one that is not) is refused with `no changes`; when something else
  has one, such as another change or a move, that is written. A new task takes `tags`, a list of
  names, empty when left out. `tasks.form` takes no tag input: the `op` it returns leaves tags as
  they are.
- `snapshot.get` returns the whole loaded vdir with a `revision`; `status.get` returns sync,
  conflict, journal and refusal state with a `status_rev`.
- `events.subscribe` starts notifications: `event` (with a rising `seq`: `data.changed`,
  `status.changed`, `op.finished`, `sync.started`, `sync.finished`, `job.finished`), `missed`
  when events were dropped (refetch from the revisions it names) and `heartbeat`. An event says
  that something changed; fetch the snapshot instead of trusting the event's hints.
- `op.submit` carries your `session`, a `request_id` and `based_on` (`epoch` and `revision` of
  the snapshot you planned against). The answer is `applied`, `queued` or `satisfied`; a queued
  write ends with an `op.finished` event. Resending the same `request_id` returns the original
  outcome and never writes twice, so a client may retry after a lost answer. `op.get` looks an
  outcome up by `op_id` or `request_id`. A refusal names a kind and a message to show as is.
  `{"Clone": {"uid": "trip"}}` is an addition to generation 8: its answer names the new task in `created`, also
  when it is `queued`. `{"Cancel": {"uid": "trip"}}` [cancels](tasks.md#cancelling) a task with its open
  subtasks, and `{"CompleteCancelRest": {"uid": "trip"}}` completes a parent and cancels them; they are
  additions too. In the schema only the calls list these and `Bulk`, as no answer carries them.
  `{"Bulk": {"uids": ["a", "b"], "change": …}}`, one more addition, makes one change to several tasks as one write and one
  undo step. `change` is `{"MoveTo": "someday"}`, `{"Under": "trip"}` (in the order of `uids`, after the subtasks there) or
  `{"Tags": {"add": ["movie"], "remove": ["film"]}}`. Tasks that already are as asked, and those a move to a list or a tag
  change cannot write, are left out when the operation is submitted; if none is left it is refused, and later the write
  goes through whole or not at all. The answer's `bulk` has `moved` (`from` and `uid` of each task with a new UID, subtasks
  that went along included), the counts `changed` and `unchanged` of the named tasks, and `skipped` (`uid` and `reason`).
  A resent request gets the same `bulk`; the answers of `op.undo` and `op.redo` have none. A paired phone may not send it.
  The answer to `op.submit` also carries `task` (`uid` and `rev`), an addition to generation 8: the task as its file is
  after the write, `queued` or not. A move, and a save that changes the list, give it a new UID. It is absent for a
  delete and a `Bulk`, and in the answers of `op.undo` and `op.redo`. The row that shows the write has that UID and that `rev`.
- Read-only reports: `op.check` checks a proposed operation against a snapshot. It takes `based_on` and `op`, and
  returns `{allowed, reason?}`; it does not write.
  `export` returns `{skipped, document}`, the schema 2 document of `tdo export-json`.
  `conflicts.list` and `conflicts.show {id}` return conflicts and the detail of one (properties and
  file paths of the local, remote and current copies). A conflict's `fields` lists the custom fields
  its two versions differ in (`{name, local, remote, local_per?, remote_per?}`; a `null` side has no
  such field, and the kinds are given when they differ). A conflict's `tags` (`{local, remote}`) lists
  the tags only one of the two versions has; it is absent when they have the same ones or a version
  was deleted. Each version in `conflicts.show` has all of its own `tags`. `local` and `remote` are words to show,
  not stored values: an empty value is `—` and an unknown kind `kind unknown`. `status.get` also
  carries the journal entries still unfinished.
- `notify.test` (no parameters) sends one fixed notification through the sink the daemon uses
  (the configured `[notifications] command`, else the platform command), even when reminders are
  disabled, and records nothing. It returns `{}`, or an `invalid` refusal whose message is the
  reason (the daemon has no sink, the command failed or timed out). `status.get` carries
  `notifier_error` while a reminder cannot be delivered or its record cannot be saved: a text
  to show as is, never naming a task, and absent when all is well.
- Syncs and list operations are jobs: they answer at once with a `job_id` and end with a
  `job.finished` event; `job.get` returns the outcome later. There is no `job.progress` yet.
  `sync.stop` asks the running sync to stop; its result then reports the outcome `stopped`.

## List deletion result

`lists.preview_delete` finishes with a `delete_preview` result (a private backup id and its
counts). `lists.delete` finishes with `list_deleted` (`operation`, `collection`, `name`,
`backup`), as does `lists.reconcile` of an interrupted deletion. The deletion is
best-effort and the backup is kept (exportable with `lists.export`, not yet restorable).

## List order

`views.list` returns the lists of each heading in the synced order (`calendar-order`; lists
without one last, then by name). `lists.reorder {request_id, ids, moved, expected}` saves a new
order and is a list job. `ids` are the visible lists of one sidebar heading (a group or
"Lists") in the new order, `moved` is the one list that was relocated, and `expected` is every
list of that heading as the client saw it (`id`, `name`, `color`, `archived`, `order`). It
finishes with `lists_reordered {written, states}`: the number of lists whose order was written
(only as many as needed; a heading may be renumbered when no gap is left) and the heading's
lists in the new order. It is refused with `invalid` ("invalid list order") when `ids` are not
exactly one heading's visible lists with only `moved` relocated (empty, the Inbox, a hidden or
archived list, lists of two headings, a missing member, or a move of more than one list). The
heading is checked again when the job runs; if it changed, or any `expected` list changed, the
job fails as `blocked` with "list changed; reload and try again" before anything is written.
That second check reads the vdir directory and `config.toml` afresh, not the last published
snapshot, and the binding is checked again before each write. The Inbox is refused with
"the Inbox stays at the top". The phone and display gateway roles cannot call it.

The lists are written one at a time. A failure part-way ends the job as `blocked` with
"saved N of M list positions: <reason>"; the first N writes stay, the rest were never
started. If all writes were confirmed but reading the lists back failed, the message is
"saved all N list positions, but reading them back failed: <reason>". A list whose own write
was left uncertain keeps its operation record: `lists.pending` returns it and `lists.reconcile`
recovers it. In `lists.pending`, `observed_order` is the position the server reported and
`observed_order_known` says whether the record observed one at all: true with no
`observed_order` means the server held none, false means unknown (an older record). If the
daemon stops during a save, the job ends as interrupted; no count of finished writes is
kept, so a client reloads and shows the order on disk.

Every list job publishes the vdir again when it ends. If that fails, the snapshot a client
fetches is stale. A failed job's message then gains "; the sidebar could not be refreshed:
<why>". Only `lists.reorder` turns a success into a failure for this: it fails as `internal`
with "the list job finished, but the sidebar could not be refreshed: <why>", since its client
shows the order from that snapshot. Every other list job keeps its typed result.

## Schema files and open enums

- `schema/tdo.openrpc.json` in the repository describes every method, result, error and event,
  and is generated from the Rust types. `tdo daemon schema` prints the same
  document without a daemon, and a running daemon returns it for `rpc.discover`.
- `schema/released.openrpc.json` is the schema of the last release; a test rejects changes that
  would break a client built against it.
- Enums a client receives (outcomes, operation states, error kinds, the event `type`, causes) are
  open, marked `"x-open": true`. Read a value you do not know as `Unknown` and act
  conservatively: an unknown outcome or state is not known to be applied, an unknown error kind
  is a refusal to show as is, an unknown event is a reason to refetch. A newer daemon may add
  such values without a new protocol generation.
