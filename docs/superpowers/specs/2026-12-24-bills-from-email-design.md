# Bills from email: an agent that fills in repeating tasks

Date: 2026-12-24, updated 2026-12-25. Status: design for review; not approved. The parts of Twydo it needs are
built, except `--if-rev` ([§7](#7-twydo-changes)).

This replaces the first draft, which proposed a general MCP server. The user's need is narrower:
chores in private life, not project work, which stays in GitHub issues.
[§10](#10-mcp-later-if-needed) keeps what is still useful from that research. Codex reviewed this
design as an opponent; [§13](#13-what-the-review-changed) lists the outcome. Points marked
*(my call)* are proposals.

It builds on [custom fields](2026-12-24-custom-fields-design.md), on [tags](2026-12-25-tags-design.md)
and on `tdo query` from the [search design](2026-12-25-search-design.md). All three are built.

## 1. Summary

The user has a repeating task for each bill. The invoice comes by email. Today the user connects
the two by hand. The goal:

1. an invoice is matched to its task, and the amount, payment date and number go into fields of that
   occurrence, never of the whole series;
2. when the task is closed, on any device, the email is archived.

**Phase 1** is a daily run on the user's machine: a script, started by a systemd timer, that uses
Claude Code with the user's Gmail connector to read mail and to archive it. It asks
Twydo with `tdo query` and writes with a guarded edit. **Phase 2** adds a
command that the daemon runs when such a task is completed, so that archiving takes about a minute
instead of up to a day.

## 2. What the user sees

The tag `#invoice` makes a repeating task a bill, and one "every time" field says who sends the
invoice. The user adds both once, on the edit card or with
`tdo op edit <UID> --tag invoice --every-time "Invoices from=billing@supplier.example"`:

```
Pay electricity
Due            in 4 days (28 Dec)
Repeat         monthly
Tags           invoice
Invoices from  billing@supplier.example
```

After the invoice arrives:

```
Pay electricity
Due            in 4 days (28 Dec)
Repeat         monthly
Tags           invoice
Invoices from  billing@supplier.example
Amount         214.50 PLN                 · this time
Pay by         2026-12-29                 · this time
Invoice        FV/12/2026                 · this time
Account        ends 1234                  · this time
Email          gmail:18c2f0a1b2c3d4e5     · this time
```

The user pays and completes the task. The completed
copy keeps the values; the next occurrence starts with these fields empty, so each month has its own
amount. Both keep the tag and the sender. The email leaves the inbox. It is archived, not deleted. Notes are never touched.

`#invoice` in the Search view lists all bills, open and paid, and `#invoice is:open not has:amount`
those that still wait for an invoice. Removing the tag pauses a bill: the script links no new invoices
to it, and the sender stays for later.

If something needs a person, one task, "Check bill emails", lists it.

## 3. Goals, non-goals, anti-goals

**Goals:** no copying from invoices; an inbox without paid invoices; nothing guessed.

**Non-goals:** paying; creating bill tasks; moving due dates; mail providers other than Gmail; a
general agent interface.

**Anti-goals:** an invoice on the wrong month or bill; an old invoice shown as the current one; an
email that makes the agent do something; mail code in Twydo.

## 4. What was checked

On 2026-12-24 with `tdo` 0.9.0 (isolated daemon, synthetic data) and Claude Code 2.1.356.

| Finding | Consequence |
|---|---|
| Completing a repeating task copies the note to the completed copy and leaves it on the live task. | The copy is a good record, but a note cannot hold data of one occurrence. Custom fields can. |
| `claude -p` started through the systemd user manager connected to Gmail with the existing claude.ai login. | No second Gmail login is needed. Lingering is on, so a timer also works without a session. |
| With `--setting-sources user --tools Read` and a deny list, the only Gmail tools in the run were `search_threads`, `get_thread`, `get_message` and `download_gmail_attachment`. With `--setting-sources ""` the connectors did not load. | A run can be limited to reading. |
| `--json-schema` returned a validated object. | The script can take data from the model instead of letting it act. |
| In `dontAsk` mode, a `PreToolUse` hook that approves one exact call let that call run; another call with the same tool was denied. A hook that crashed denied both. Tested with a harmless shell command. | The arguments of a call can be enforced before it runs, and a fault blocks. |
| `unlabel_message` takes a message ID and accepts `INBOX` (from its description). | Archiving is possible per message. |

**Not checked, because it touches the real mailbox:** reading a PDF attachment, archiving a message,
the hook with Gmail tools, and the shape of tool results in the run's output. Phase 0 checks these on one email the user picks.

## 5. Approaches

| | Approach | For | Against | Outcome |
|---|---|---|---|---|
| A | **Scheduled local agent run** | Reads any invoice layout; uses existing logins; little new code in Twydo | Archiving waits for the next run; the machine must be on; mail content goes to Anthropic | **Chosen**, phase 1 |
| B | **A, plus a command on completion** | Archives in about a minute | A small new daemon feature | **Chosen**, phase 2 |
| C | Mail support in the daemon (IMAP, rules) | Immediate; no model | A parser per supplier, PDFs, mail credentials and new fields in every client, for one kind of chore | Rejected |
| D | One agent run with mail and `tdo` tools | Least script code | Text from strangers and the power to write would meet in one run | Rejected in favour of A's split |
| E | A cloud agent on a schedule | The machine may be off | Cannot reach the daemon; needs remote access | Rejected |

## 6. Architecture

```
systemd timer ─▶ twydo-bills (script)
                   ├─ tdo query / tdo op ──socket──▶ tdo daemon ──▶ sync ──▶ other devices
                   ├─ claude -p  "read"     approved searches and messages ──▶ JSON
                   └─ claude -p  "archive"  approved message IDs, INBOX only
```

The script decides and writes; the model only reads. The read run sees email but has no tool that
changes anything. The archive run gets only message IDs as input and can only remove `INBOX` from
the messages the script approved. Neither has a shell or `tdo`.

The script is an example in `contrib/bills/`, not part of the `tdo` binary *(my call)*. It has no
personal data: senders are in the tasks. Its record is in `$XDG_STATE_HOME/twydo-bills/`:
the data read from each message, what it wrote (message ID, task UID, stamp, exact values), messages archived, messages reported, and the UID of the report task.

It runs on one machine only, with its own lock.

## 7. Twydo changes

Built already:

- **Custom fields** hold the data. Their rules keep the values on the completed copy, empty them on the
  next occurrence, and refuse a write meant for an occurrence that has been completed.
- **[Tags](../../tasks.md#tags)** mark the bills. Completing a repeating task keeps them on the copy and
  on the next occurrence.
- **[`tdo query`](../../tasks.md#tdo-query)** answers a search as JSON, with everything the script needs
  from a task: the revision, dates, repeat, tags, fields, occurrence stamp, family, and whether an edit is
  queued or in conflict. It searches every list and status, so nothing is left out by a default.

The script asks four questions:

| Query | For |
|---|---|
| `#invoice is:open` | the bills to fill |
| `has:"invoices from"` | every task with a sender, tagged or not, open and completed: invoice numbers already used, the last account, bills that share a sender |
| `has:email` | every task that names an email: what to archive, and messages already linked |
| `is:open` | whether the report task is still open, by its UID ([§8.3](#83-reporting-and-failures)) |

The tag alone decides only which bills are filled *(my call)*. The second question does not use it,
because a copy completed before the user added the tag has none, and because a paused bill can share a
sender with an active one. Nor does archiving: a linked invoice is archived when its task is closed,
also if the tag is gone by then. The script never adds or removes a tag.

It applies the rules of §8 to the answers itself.

Only an answer with `healthy: true` is complete, and the script acts on no other. `pending` and
`conflicts` count all tasks, not only those found.

Amounts are thus data for scripts: an open task gives the current one, and the completed copies, found
by `copy_of`, give the earlier ones. Totals are not part of this design.

**Still to build**, one option:

```
tdo op edit <UID> --this-time <NAME=VALUE>… --occurrence <STAMP> --if-rev <REV> --wait
```

`--occurrence` exists, and is required once a task has repeated. It protects only against another occurrence.
`--if-rev` refuses the edit if the task's file changed in any way since the query, for example when the user
typed the amount meanwhile. `REV` is the `rev` of the query. The check uses the same
snapshot that the edit is submitted against, and refuses a task with a queued write. If a sync makes
the edit wait, the write queue compares the file again before it applies the edit. The script writes
all its fields in one edit, uses `--wait`, and records them only when the edit is applied.

**Families are left out** at first *(my call)*. Completing a repeating parent also completes and
advances its subtasks, which says nothing about whether their bills are paid. The script ignores tasks
that have a parent or subtasks.

The user can empty or remove `Email`. The invoice is then no longer linked, and nothing is archived.

## 8. The daily run

1. **Sync and query.** Run `tdo sync`, which waits for the result, then query. Stop if the sync or a query
   fails. An answer that is not `healthy` can be caused by another sync that is just running, so ask again for up to two minutes
   *(my call)*, then stop. Leave out tasks that are `pending` or in `conflict`, but count their
   references when looking for duplicates.
2. **Archive** the emails of closed bills ([§8.2](#82-archiving)).
3. **Read** new invoices ([§8.1](#81-reading)), if any bill to fill has a sender in `Invoices from`.
4. **Check** each result by the rules below, and write the fields with `--occurrence` and `--if-rev`.
5. **Report** ([§8.3](#83-reporting-and-failures)).

### 8.1 Reading

The inbox is the work queue: `in:inbox from:(…)` with the senders of the bills to fill, with no date limit and all pages. An email is out
of the queue when it is archived. A long absence therefore loses nothing.

One run does the search. The script takes the message IDs and senders from the tool output, not from
the model, and drops messages that are linked already. If a page is missing, it stops.

Then **each new message is read in a run of its own**, so an email cannot influence what is read from
another. The hook approves only that message and its attachments. The run gets no task data. It returns
`kind` (`invoice`, `reminder`, `correction`, `other`), `number`, `amount`, `currency`, `pay_by`,
`customer`, `account_last4` and `unclear`. The script already knows the message ID and the sender, and
finds the bill itself. `amount` is what is to be paid now, not the net amount or a subtotal; if the
invoice shows several candidates, such as an earlier balance, it is `unclear`. There are a few invoices a month, so the extra runs cost little.

The result is kept in the record. Each message is read once, but its rules are checked in every run
while it is in the inbox: an invoice that comes before last month's bill is closed is linked after
that.

A message is linked only if all of this holds. Otherwise it is reported and stays in the inbox.

| Rule | Why |
|---|---|
| The bill is open and has the tag `invoice`, and the sender is exactly one that it declares | Not a similar name or address |
| Open tasks that share a sender, tagged or not, have a `Customer no` field, and the bill's matches | One supplier can bill gas and electricity, and one of the two may be paused |
| Neither the message nor the same sender and invoice number is in any task | An invoice is used once, also when it is sent again |
| `kind` is `invoice` and nothing is `unclear` | Reminders and corrections need a person |
| It is the only invoice for this bill, and the task's own fields for it are empty | Two invoices are a question, not a choice |
| `pay_by` is within 10 days of the due, or of the series due if the occurrence was moved | An invoice for a month already closed must not land on the next *(10 days is my call)* |
| The task repeats monthly or less often, by its due and not `after done` | Otherwise 10 days do not tell two occurrences apart |
| Each value has its strict form: a number, an ISO date, a currency code, a short identifier | No free text or web address from an email gets into a task |

The script writes the values in one edit, `Amount` first. If the account ending differs from the last
completed copy's, `Account` says `ends 1234, CHANGED`, and it is reported. The due date is never changed.

### 8.2 Archiving

A message is archived when its task

- is completed, for more than one minute, with a `gmail:` value in `Email`;
- is the task the script wrote this message ID to, or a completed copy of it, by its record,
  and has the same occurrence stamp, or like then none;
- is not in a family, and no other task has the same reference;
- is not recorded as archived.

If `pending` or `conflicts` of the answer is not 0, nothing is archived in this run: a completed copy
can look clean while its original conflicts. The script queries again right before the archive run.

The run gets the message IDs, and the hook approves `unlabel_message` with exactly one of those IDs and `INBOX`, once per ID. It works per
message, not per thread: Gmail can put several months of invoices in one thread, and archiving the
thread would hide an unpaid one.

The script records a message when the tool result shows success. If the run stops between Gmail and
the record, the next run repeats the call. That matters only if the user moved the email back in
between, which would undo that choice once. After that, an email moved back stays in the inbox. If the
record is lost, nothing linked before is archived automatically.

Reopening a task does not bring the email back. Deleting or cancelling a task archives nothing.

### 8.3 Reporting and failures

An open repeating task with the tag but no sender is a problem too, and is reported once. A task with
the tag that does not repeat is ignored.

Problems go into the note of one open task, "Check bill emails", in the default list. The script
finds it by the UID in its record, never by title, and creates a new one when it is no longer open.
`tdo query` leaves notes out and `tdo op edit --notes` replaces the whole note, so the script writes it from
its record each time; text the user adds to that one note is lost *(my call)*. Each
message is reported once, so completing the task dismisses it. A message counts as reported when the
edit is applied.

After two runs in a row that failed or stopped, for example because a login expired, the same task
says so. If the daemon is the problem, the systemd unit fails and its log says why.
`Persistent=true` runs a missed timer when the machine is next on.

### 8.4 Limits on the runs

- `--permission-mode dontAsk` with the hook as the only approval: a call it does not recognise, and
  a fault in the hook, are both denied. A permission rule in the user's settings could still approve
  a call, so every other tool is also denied by name, connectors included.
- The script compares the tool list at the start of the run with the expected one, and stops the run
  on a difference. This catches tools added to a connector later.
- Read run: the four Gmail read tools, and `Read` only for the files the attachment tool saved.
  Archive run: `unlabel_message` only.
- An empty working directory, a time limit and a cost limit.

If phase 0 cannot show the hook working with the Gmail tools, archiving stays manual.

## 9. Safety and privacy

- **Prompt injection.** Anyone can write an email. An instruction in one can make its run return
  wrong fields for that email. It cannot affect another email, write a task, change mail, or put free
  text in a task.
- **Wrong month.** The 10-day window is a plausibility check, not proof. A very late invoice could
  still pass for the next month. The task shows its number and date before the user pays, and the
  email stays in the inbox until then.
- **Fake invoices.** A forged sender address passes the sender rule if Gmail lets the message
  through. The connector does not show the authentication result. The amount is therefore what the
  email says, not a confirmed bill. The user pays to their own saved recipient. A changed account is
  flagged only if the model read it correctly.
- **Wrong amounts.** The model can misread a PDF. The email stays in the inbox until the bill is
  closed, so the user can compare.
- **A completion can be wrong or change later,** for example when another device reopens the task
  after the email was archived. The email is still in Gmail, and `Email` names it.
- **Privacy.** Emails from the declared senders and their attachments go to Anthropic. Task data does
  not, apart from the senders' addresses. The values are stored in the task and sync to the CalDAV
  server. Only the last four digits of an account are kept.
- **Repository.** Tests use invented suppliers and emails only.

## 10. MCP, later if needed

This design needs no MCP server for Twydo: the script calls `tdo`. The earlier research found:

- Codex's sandbox blocked the daemon socket for shell commands, but not for an MCP server it
  started. An interactive agent without a shell would also need one.
- If it is built, it should use the code behind `tdo query`, over stdio, with a few read tools and
  no delete tool. `op.submit` completes a parent's open subtasks without asking, and reverting an
  undo redoes the change, so those need guards.
- Claude on the phone or the web would need remote access to the daemon.

Revisit it when the user wants to talk to an agent about tasks, instead of a scheduled chore. The
first draft, with tool definitions, is commit `8dedc54` in the history of pull request 232.

**Other chores** can use the same parts: a tag, fields, a query and a script. Examples are a parcel to
collect or a booking to check in for. Each gets its own design.

## 11. Phases

| Phase | Contents | Continue when |
|---|---|---|
| 0 | On one email the user picks: read its PDF, archive it with the hook, look at the run's output | All three work. If PDFs do not, stop and reconsider |
| 1 | `--if-rev`, the script and the timer. Custom fields, tags and `tdo query` are built. At first without archiving: the log says what it would archive, and nothing is recorded as archived | A month of bills with nothing on the wrong task |
| 2 | The completion command | The delay bothers the user |

### 11.1 Phase 2: a command on completion

```toml
[on_complete]
field = "Email"
command = ["twydo-bills", "archive"]
```

- The daemon compares each state it publishes with the one before. A task that is now completed, and
  has a value in the field named by `field`, starts the command. This covers the TUI, the phone and other devices
  through sync. The first state after a start runs nothing.
- It waits one minute from when it first saw the completion applied, not queued. Reopening the task
  cancels it. Before it runs, it checks the UID, the value and the completion again.
- It runs without a shell and outside the daemon's locks, one at a time and with a time limit. The
  value is the last argument and `TWYDO_TASK_UID` is set, like the
  [notification command](../../config.md#notifications).
- It is best effort, with nothing stored and no retries. A restart within the minute, or a task
  reopened and closed quickly, can be missed. The daily run catches those. `tdo status` shows the
  last failure.
- `twydo-bills archive` is step 2 of the daily run for one reference, with the same checks, record
  and lock, so running both does no harm.
- Set it on one machine only.

## 12. Tests

With synthetic data, an isolated daemon, and a fake `claude` that prints recorded output:

- **Edit:** `--if-rev` with a completion or another edit in between, also when queued. The query, the
  tags and the fields have their own tests.
- **Bills:** the tag in another case; a sender without the tag; the tag without a sender, or on a task
  that does not repeat; a completed copy without the tag that has the same invoice number; a paused
  bill that shares a sender; the tag removed after the invoice was linked.
- **Answers:** one that is not `healthy`, once and for good; a queued edit or a conflict on a task the query
  did not find; the amount of each occurrence after several completions.
- **Rules:** each row of §8.1; several pages; a message the model left out; an email with
  instructions; a run given one message that asks for another.
- **Hook:** another message, label or search; the same ID twice; a crash; a rule in the user's
  settings that allows more.
- **Archiving:** an `Email` value copied to another task, or to
  another month of the same bill; a lost record; two months in one thread; a failed call; a stop before the record; an unexpected
  tool; a pending, conflicting or reopened task; an email moved back.
- **Phase 2:** restart, completion by sync, undo within the minute, a command that hangs.

## 13. What the review changed

| Codex's point | Outcome |
|---|---|
| The archive run could change another message or label before the script noticed | **Accepted.** A hook approves exact calls before they run; tested with another tool |
| A queued or conflicting completion, or an old sync, could hide an unpaid bill | **Accepted.** A sync first, no archiving while anything is queued or in conflict, and a second query |
| One email could change what is read from another (second pass) | **Accepted.** One run per message, and the script assigns the bill |
| A pasted or edited reference could archive the wrong email (second pass) | **Accepted.** It must match the script's record |
| Linking should need independent evidence of the billing period, or a confirmation (second pass) | **Partly.** The user sees the values before paying, and phase 1 starts without archiving. Confirming each invoice would replace one chore with another |
| Completing a parent says nothing about its subtasks' bills | **Accepted.** Families are left out |
| A property and a note block can disagree | **Accepted.** Data is only in fields, shown apart from the note. The user decided this after a version with a block in the note |
| The run could read unrelated data, and free text could reach a note | **Accepted.** Approved searches and messages only, strict fields, and corrected claims in §9 |
| Neighbouring dates cannot be computed for every repeat | **Accepted.** A fixed window; `after done` and short repeats are reported |
| The same due can be another occurrence | **Accepted.** `--occurrence` and `--if-rev` replace the date guard |
| Repairing what an old version left is a guess | **Accepted.** It is reported, not repaired |
| A 60-day window loses work | **Accepted.** The inbox is the queue, and every message must be accounted for |
| Record an intent before each archive call, and ask when the outcome is unknown | **Rejected.** A repeated call can undo a move back to the inbox once, as §8.2 says. Codex agreed that this is a fair trade |
| Phase 2 needs stored deadlines and a stored baseline | **Rejected.** It is best effort instead; the daily run and the script's record cover the rest |

## 14. Decisions for the user

1. **Which machine runs it?** It needs `tdo`, Claude Code with your login, and to be on most days.
2. **Are the tag `#invoice` and an `Invoices from` field on each bill acceptable?** They are the only
   setup. The tag turns a bill on; the field is the list of senders the agent trusts.
3. **May matched invoices go to Anthropic?** The design depends on it.
