# Twydo's own data model: roadmap and Plan 1 (repeat engine)

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Implement the [own data model design](../specs/2026-12-09-own-data-model-design.md) in
five plans; this document fixes their order and details Plan 1, a standalone repeat engine for
the new model.

**Architecture:** Production data stays in 2Do format until the import (Plan 4) runs, so every
plan before Plan 5 leaves today's behaviour on 2Do data unchanged, and nothing is published
until Plan 5. Plan 1 adds a pure module, `recur`, beside the legacy `edit::complete::next_due`
(which production keeps using); Plan 3 wires it in for new-format data and Plan 4 compares the
two.

**Tech Stack:** Rust (workspace crate `twydo-core`), `chrono`, `chrono-tz`; `rrule` 0.14 as a
dev-dependency for differential tests (a runtime dependency only if Task 5 decides so).

**Spec:** `docs/superpowers/specs/2026-12-09-own-data-model-design.md` (§7 for Plan 1).

## Global Constraints

- No personal data in the repository: synthetic titles and dates only (`AGENTS.md`).
- Commit messages pass commitlint: `type(scope): subject`, lowercase subject, no full stop,
  header ≤ 100 characters, body lines ≤ 100 characters. No agent attribution lines.
- Cargo target directory is never under `/tmp` (quota tmpfs; the linker crashes there).
- Tests that start a daemon isolate `XDG_CONFIG_HOME` and `TWYDO_SOCKET`.
- Plans 1–4 merge into the long-lived integration branch `own-model`, never into `main`:
  `.github/workflows/release-plz.yml` runs on every push to `main`. `own-model` is rebased on
  `main` after each plan merge, so fixes on `main` keep flowing.
- Until Plan 5, a build of `own-model` used with 2Do-format data behaves exactly like the current
  release: the new format, views and protocol changes apply only when the vdir's format is
  `new` (config, default `legacy`). The existing legacy suites (core, daemon, `tdo`, web) stay
  green on every plan.
- No device or server access without the user's explicit approval (spec §13).

## Roadmap

Each later plan is written in full (with `superpowers:writing-plans`) when the previous one is
merged into `own-model`, against the code as it then is, and is reviewed by Codex before work
starts.

| Plan | Scope (spec sections) | Exit criterion |
|---|---|---|
| **1. Repeat engine** (below) | §7: the closed list of supported shapes, next occurrence by period, after done, writing the day, `UNTIL` by anchor form, calendar-step start with times, `rrule` comparison | `recur` module and tests merged into `own-model`; engine decision recorded |
| **2. New-format model** ([plan](2026-12-10-own-data-model-plan2.md)) | `[storage] format = "legacy" \| "new"` per vdir (default `legacy`); strict raw `RRULE` parsing for the new format (duplicate parts, ranges, `WKST`, §7 subset) beside the lenient legacy parser; §4 reader and writer (`DTSTART` as start, `RELATED-TO;RELTYPE=PARENT`, `X-TWYDO-*`, `RELATED=END` triggers, nominal vs elapsed alarm durations, `VTIMEZONE` for introduced `TZID`s); unified task (no type); §4 start/due table, `UNTIL` forms and orphan-edit refusals; §10 read-only classification; two-level limit | New-format test vdirs load, edit and round-trip byte for byte outside changed properties; every legacy suite green |
| **3. Behaviour on the new format** (split: [3a writes](2026-12-10-own-data-model-plan3a.md); [3b views, notifier, TUI, phone](2026-12-10-own-data-model-plan3b.md)) | §5 family table and `a`; §7 completion, copies (`X-TWYDO-COPY-OF`), reopen; §6 Today predicate, Future, counts and badge; Scheduled hidden and protocol generation bumped **for new-format vdirs only**; §8 alerts; §9 moves (relinking `COPY-OF` within the moved set) and deletes; TUI and phone | On new-format vdirs: the §7 P/S worked example, the §6 predicate, and the §12 regressions this plan owns — queue replay, conflicts with reminders from both versions, undo/redo, interrupted family operations, retired-list restore, divergent two-desktop completion; legacy suites green |
| **4a. Import engine** ([plan](2026-12-11-own-data-model-plan4a.md)) / **4b. Import transport** | 4a: §11 steps 1–4 and 7 offline: the snapshot directory, check, classification with precedence, conversion, comparison against the legacy semantics with `--old-config`, verify-before-writing and the report, over a frozen snapshot and without a daemon or server. 4b: snapshot download, freeze check (`tdo status --freeze-check`), import mode (fenced clients, held notifier), writes, intent manifest, `--resume`, reconcile, printed config, `tdo import` | 4a: importer suite over the synthetic fixtures (A1, M31, RUID, checklist dates, families, duplicate UIDs) and the `import_boundary` tests. 4b: a test CalDAV transport that **stores and returns task bodies** with separate source and destination accounts and fault injection between a remote success and its local receipt; resume after each step; a second run reconciles the same data; dry run, freeze check, held notifier, mapped archive preferences and rollback covered |
| **5. Removal, docs, release candidate, server check, release** | §12 removals (keeping the importer's legacy module: the code behind `twydo_core::legacy` moved into it; `import_boundary` tests stay green), docs rewritten, `own-model` merged to `main` **with the release PR held**; release candidate built; with the user's approval the §13 server check; only then the breaking release is published | Importer suite still green after the removals; server check passed; release published. The user's production migration (§11 rollout) is a separate, separately authorized step |

---

# Plan 1: repeat engine

All code in this plan is new and unused by production paths; `edit::complete::next_due` and
`model::repeat` stay as they are. The engine lives in its own module so the legacy path cannot
change by accident (spec §7, Engine). It executes only the spec's **supported shapes** (§7) and
reports everything else as unsupported.

## Review Focus

1. **A due that does not match its rule** (edited by hand, a drifted 2Do date): the next
   occurrence is the first selected date after it, never the same date. Test in Task 1.
2. **Interval > 1 across a year boundary with clamping** (every 2 months, last day, from
   Nov 30): Jan 31, then Mar 31. Test in Task 1.
3. **`UNTIL` exactly at the next occurrence** is inclusive; one second later ends; DST gap and
   fold values resolve as the spec's policy says. Test in Task 2.
4. **A UTC due near midnight** (Sunday 23:30Z on a Monday rule): the day is the value's own UTC
   date, never the configured zone's. Test in Task 3.
5. **After done with an interval and a selector** (every 2 months, 2nd Tuesday, completed Wed
   20 Jan 2027): 9 Mar, not 13 Apr. Test in Task 3.

## File structure

- Create `crates/twydo-core/src/recur.rs`: the engine. Pure functions over `NaiveDate`,
  `IcalDateTime` and the existing `RRule` (`model/repeat.rs`); no I/O, no 2Do metadata, no
  `EditError`.
- Modify `crates/twydo-core/src/lib.rs`: `pub mod recur;`.
- Create `crates/twydo-core/tests/recur.rs`: behaviour tests.
- Create `crates/twydo-core/tests/recur_differential.rs`: comparison with the `rrule` crate.
- Modify `crates/twydo-core/Cargo.toml` and `Cargo.lock`: `rrule = "0.14"` under
  `[dev-dependencies]`.

Test helpers used throughout `tests/recur.rs`: `d(y, m, day) -> NaiveDate`,
`r(text) -> RRule` (`parse_rrule(text).unwrap()`), `fl(y, m, day, h, min) -> IcalDateTime`
(floating), `warsaw(y, m, day, h, min, s) -> IcalDateTime` (`Zoned { local, tzid:
"Europe/Warsaw" }`), `utc(y, m, day, h, min) -> IcalDateTime`, `tz() -> chrono_tz::Tz`
(Europe/Warsaw), `D` = `IcalDateTime::Date`.

### Task 1: supported shapes and next occurrence

**Files:**
- Create: `crates/twydo-core/src/recur.rs`
- Modify: `crates/twydo-core/src/lib.rs`
- Test: `crates/twydo-core/tests/recur.rs`

**Interfaces:**
- Consumes: `twydo_core::model::repeat::{RRule, Freq, End, parse_rrule}` (public).
- Produces:
  - `#[derive(Debug, PartialEq, Eq, thiserror::Error)] pub enum RecurError { Unsupported(String), NeverHappens, OutOfRange }`.
  - `pub enum Shape { Every, WeekdaySet(Vec<Weekday>), MonthDay(MonthDay), NthWeekday(i8, Weekday), NthOfSet(i8, Vec<Weekday>), YearlyDate(u32, YearDay) }`
    with `pub enum MonthDay { Day(u32), Clamp29, Clamp30, Last, Skip(u32) }` and
    `pub enum YearDay { Day(u32), FebLast }`: the spec §7 supported-shapes table, one variant per
    row (`Every` is the plain no-`BY` shape of any frequency).
  - `pub fn shape(rule: &RRule) -> Result<Shape, RecurError>`: classifies, checking `INTERVAL`
    1–1000, ordinals 1–5 or -1, `BYMONTHDAY=1–28` for `Day`, a yearly day that month always has,
    and `unknown` empty or exactly `WKST=MO`. Anything else is `Unsupported` naming the part.
  - `pub fn next_after(rule: &RRule, anchor: NaiveDate, after: NaiveDate) -> Result<NaiveDate, RecurError>`:
    period 0 is `anchor`'s period (day, ISO week from Monday, month, year); the search starts at
    the first candidate period (0, interval, 2×interval, …) containing or following `after`,
    computed arithmetically; returns the first selected date strictly after `after`; skips
    periods with no selected date; `NeverHappens` after 400 years of candidate periods with
    none. `Every` inherits the weekday (weekly), day (monthly, clamped to the month end) or
    month and day (yearly, 29 February clamped) from `anchor`. Ignores `COUNT`/`UNTIL`.
  - `pub fn selects(rule: &RRule, date: NaiveDate) -> Result<bool, RecurError>`: whether `date`
    is selected in its own period with `date` as anchor (selector membership, no phase).

- [ ] **Step 1: Write the failing tests**

```rust
#[test]
fn clamped_month_days_return_to_their_day() {
    let day31 = r("FREQ=MONTHLY;BYMONTHDAY=-1");
    assert_eq!(next_after(&day31, d(2027, 1, 31), d(2027, 1, 31)).unwrap(), d(2027, 2, 28));
    assert_eq!(next_after(&day31, d(2027, 2, 28), d(2027, 2, 28)).unwrap(), d(2027, 3, 31));
    let day30 = r("FREQ=MONTHLY;BYMONTHDAY=28,29,30;BYSETPOS=-1");
    assert_eq!(next_after(&day30, d(2027, 1, 30), d(2027, 1, 30)).unwrap(), d(2027, 2, 28));
    assert_eq!(next_after(&day30, d(2028, 1, 30), d(2028, 1, 30)).unwrap(), d(2028, 2, 29));
    assert_eq!(next_after(&day30, d(2028, 2, 29), d(2028, 2, 29)).unwrap(), d(2028, 3, 30));
    let day29 = r("FREQ=MONTHLY;BYMONTHDAY=28,29;BYSETPOS=-1");
    assert_eq!(next_after(&day29, d(2027, 1, 29), d(2027, 1, 29)).unwrap(), d(2027, 2, 28));
    let leap = r("FREQ=YEARLY;BYMONTH=2;BYMONTHDAY=-1");
    assert_eq!(next_after(&leap, d(2028, 2, 29), d(2028, 2, 29)).unwrap(), d(2029, 2, 28));
    assert_eq!(next_after(&leap, d(2031, 2, 28), d(2031, 2, 28)).unwrap(), d(2032, 2, 29));
}

#[test]
fn plain_day_30_skips_february() {
    let plain = r("FREQ=MONTHLY;BYMONTHDAY=30");
    assert_eq!(next_after(&plain, d(2027, 1, 30), d(2027, 1, 30)).unwrap(), d(2027, 3, 30));
}

#[test]
fn weekday_selectors() {
    let last_workday = r("FREQ=MONTHLY;BYDAY=MO,TU,WE,TH,FR;BYSETPOS=-1");
    assert_eq!(next_after(&last_workday, d(2027, 1, 29), d(2027, 1, 29)).unwrap(), d(2027, 2, 26));
    let second_weekend_day = r("FREQ=MONTHLY;BYDAY=SA,SU;BYSETPOS=2");
    assert_eq!(next_after(&second_weekend_day, d(2027, 1, 3), d(2027, 1, 3)).unwrap(), d(2027, 2, 7));
    let fifth_tue = r("FREQ=MONTHLY;BYDAY=5TU");
    assert_eq!(next_after(&fifth_tue, d(2027, 3, 30), d(2027, 3, 30)).unwrap(), d(2027, 6, 29));
    let mon_thu = r("FREQ=WEEKLY;BYDAY=MO,TH;WKST=MO");
    assert_eq!(next_after(&mon_thu, d(2027, 1, 6), d(2027, 1, 6)).unwrap(), d(2027, 1, 7));
}

#[test]
fn intervals_step_from_the_anchor_period() {
    let every3 = r("FREQ=DAILY;INTERVAL=3");
    assert_eq!(next_after(&every3, d(2027, 2, 27), d(2027, 2, 27)).unwrap(), d(2027, 3, 2));
    assert_eq!(next_after(&every3, d(2027, 1, 1), d(2100, 1, 1)).unwrap(), d(2100, 1, 2));
    let two_months_last = r("FREQ=MONTHLY;INTERVAL=2;BYMONTHDAY=-1");
    assert_eq!(next_after(&two_months_last, d(2026, 11, 30), d(2026, 11, 30)).unwrap(), d(2027, 1, 31));
    assert_eq!(next_after(&two_months_last, d(2027, 1, 31), d(2027, 1, 31)).unwrap(), d(2027, 3, 31));
    assert_eq!(next_after(&r("FREQ=YEARLY;INTERVAL=51"), d(2027, 1, 1), d(2027, 1, 1)).unwrap(), d(2078, 1, 1));
}

#[test]
fn a_due_off_the_rule_moves_to_the_next_selected_date() {
    let tenth = r("FREQ=MONTHLY;BYMONTHDAY=10");
    assert_eq!(next_after(&tenth, d(2027, 1, 4), d(2027, 1, 4)).unwrap(), d(2027, 1, 10));
    assert!(!selects(&tenth, d(2027, 1, 4)).unwrap());
    assert!(selects(&tenth, d(2027, 1, 10)).unwrap());
}

#[test]
fn a_fifth_weekday_only_in_non_leap_februaries_never_happens() {
    // Every 4 years from February 2027: always a 28-day February, never a fifth Tuesday.
    let rule = r("FREQ=MONTHLY;INTERVAL=48;BYDAY=5TU");
    assert_eq!(next_after(&rule, d(2027, 2, 1), d(2027, 2, 1)), Err(RecurError::NeverHappens));
}

#[test]
fn shapes_outside_the_supported_list_are_unsupported() {
    for bad in ["FREQ=MONTHLY;BYHOUR=9", "FREQ=WEEKLY;WKST=SU", "FREQ=MONTHLY;BYSETPOS=1",
                "FREQ=WEEKLY;BYDAY=2TU", "FREQ=DAILY;INTERVAL=1001", "FREQ=YEARLY;BYMONTHDAY=1",
                "FREQ=YEARLY;BYMONTH=2", "FREQ=MONTHLY;BYMONTHDAY=-1;BYDAY=4MO",
                "FREQ=YEARLY;BYMONTH=2;BYMONTHDAY=29", "FREQ=YEARLY;BYMONTH=4;BYMONTHDAY=31",
                "FREQ=MONTHLY;BYDAY=MO;BYSETPOS=6"] {
        match parse_rrule(bad) {
            Ok(rule) => assert!(matches!(shape(&rule), Err(RecurError::Unsupported(_))), "{bad}"),
            Err(_) => {} // rejected one layer earlier: also not executed
        }
    }
    assert!(shape(&r("FREQ=WEEKLY;BYDAY=MO;WKST=MO")).is_ok());
    assert!(shape(&r("FREQ=YEARLY;BYMONTH=8;BYMONTHDAY=30")).is_ok());
}
```

- [ ] **Step 2: Run to verify they fail**

Run: `cargo test -p twydo-core --test recur`
Expected: compile error, `recur` not found.

- [ ] **Step 3: Implement `RecurError`, `Shape`, `shape`, `next_after` and `selects`** in
  `src/recur.rs` and add `pub mod recur;` to `lib.rs`. Each shape has a direct per-period
  selection (no general expand/limit engine).

- [ ] **Step 4: Run to verify they pass**

Run: `cargo test -p twydo-core --test recur`
Expected: 7 passed.

- [ ] **Step 5: Commit**

```bash
git add crates/twydo-core/src/recur.rs crates/twydo-core/src/lib.rs crates/twydo-core/tests/recur.rs
git commit -m "feat(core): add a standalone repeat engine for the new model"
```

### Task 2: series end and DST resolution

**Files:**
- Modify: `crates/twydo-core/src/recur.rs`
- Test: `crates/twydo-core/tests/recur.rs`

**Interfaces:**
- Consumes: `twydo_core::ical::value::{IcalDateTime, Resolved}`.
- Produces:
  - `pub fn count_exhausted(rule: &RRule) -> bool`: `COUNT` ≤ 1. Checked **before** computing a
    next date: completing the last counted occurrence finishes in place.
  - `pub fn instant(v: &IcalDateTime) -> Result<DateTime<Utc>, RecurError>` for `Utc` and
    `Zoned` values, with the spec §7 DST policy: a nonexistent wall time uses the offset before
    the gap, an ambiguous one the first (earlier) instant; an unknown `TZID` is `Unsupported`.
    Implemented in `recur` with `chrono-tz` directly, not through the shared resolver.
  - `pub fn until_passed(rule: &RRule, next: &IcalDateTime) -> Result<bool, RecurError>`:
    `false` without `UNTIL`. Pairs (spec §4): `Date` with `Date` (compare dates), `Floating` with
    `Floating` (compare wall times), `Utc`/`Zoned` with `Utc` (compare `instant`s); any other
    pair is `Err(Unsupported("UNTIL form does not match the repeat's date"))`. Inclusive.

- [ ] **Step 1: Write the failing tests**

```rust
#[test]
fn until_matches_its_anchor_form_and_is_inclusive() {
    let utc_end = r("FREQ=WEEKLY;UNTIL=20270115T120000Z");
    assert!(!until_passed(&utc_end, &warsaw(2027, 1, 15, 13, 0, 0)).unwrap()); // = 12:00:00Z
    assert!(until_passed(&utc_end, &warsaw(2027, 1, 15, 13, 0, 1)).unwrap()); // one second later
    let date_end = r("FREQ=MONTHLY;BYMONTHDAY=-1;UNTIL=20270331");
    assert!(!until_passed(&date_end, &D(d(2027, 3, 31))).unwrap());
    assert!(until_passed(&date_end, &D(d(2027, 4, 30))).unwrap());
    let floating_end = r("FREQ=DAILY;UNTIL=20270110T090000");
    assert!(!until_passed(&floating_end, &fl(2027, 1, 10, 9, 0)).unwrap());
    assert!(until_passed(&floating_end, &fl(2027, 1, 11, 9, 0)).unwrap());
    assert!(until_passed(&date_end, &fl(2027, 3, 31, 9, 0)).is_err());
    assert!(until_passed(&utc_end, &D(d(2027, 1, 15))).is_err());
}

#[test]
fn count_is_checked_before_the_next_date() {
    assert!(count_exhausted(&r("FREQ=MONTHLY;INTERVAL=48;BYDAY=5TU;COUNT=1")));
    assert!(!count_exhausted(&r("FREQ=DAILY;COUNT=2")));
    assert!(!count_exhausted(&r("FREQ=DAILY")));
}

#[test]
fn dst_gap_and_fold_follow_the_policy() {
    // 2027-03-28 (Sunday): 02:00 -> 03:00 in Warsaw. 02:30 uses the offset before the gap.
    assert_eq!(instant(&warsaw(2027, 3, 28, 2, 30, 0)).unwrap(), "2027-03-28T01:30:00Z".parse().unwrap());
    // 2027-10-31 (Sunday): 03:00 -> 02:00. 02:30 is the first of the two.
    assert_eq!(instant(&warsaw(2027, 10, 31, 2, 30, 0)).unwrap(), "2027-10-31T00:30:00Z".parse().unwrap());
    let spring_end = r("FREQ=WEEKLY;UNTIL=20270328T013000Z");
    assert!(!until_passed(&spring_end, &warsaw(2027, 3, 28, 2, 30, 0)).unwrap());
    assert!(until_passed(&r("FREQ=WEEKLY;UNTIL=20270328T012959Z"), &warsaw(2027, 3, 28, 2, 30, 0)).unwrap());
    let fall_end = r("FREQ=WEEKLY;UNTIL=20271031T003000Z");
    assert!(!until_passed(&fall_end, &warsaw(2027, 10, 31, 2, 30, 0)).unwrap());
    assert!(until_passed(&r("FREQ=WEEKLY;UNTIL=20271031T002959Z"), &warsaw(2027, 10, 31, 2, 30, 0)).unwrap());
}
```

- [ ] **Step 2: Run to verify they fail**

Run: `cargo test -p twydo-core --test recur`
Expected: FAIL, `until_passed` not found.

- [ ] **Step 3: Implement `count_exhausted`, `instant` and `until_passed`.**

- [ ] **Step 4: Run to verify they pass**

Run: `cargo test -p twydo-core --test recur`
Expected: all passed.

- [ ] **Step 5: Commit** — `feat(core): end repeat series by count and until form`

### Task 3: advancing a task's dates

**Files:**
- Modify: `crates/twydo-core/src/recur.rs`
- Test: `crates/twydo-core/tests/recur.rs`

**Interfaces:**
- Consumes: `next_after` (Task 1), `instant` (Task 2).
- Produces:
  - `pub struct Dates { pub due: Option<IcalDateTime>, pub start: Option<IcalDateTime>, pub start_day: Option<u32> }`
    (`start_day` is `X-TWYDO-START-DAY`; `None` means the start's own day).
  - `pub enum Basis { Due, Completion(NaiveDate) }` — the completion's local calendar day in the
    configured `timezone`, supplied by the caller.
  - `pub fn advance(dates: &Dates, rule: &RRule, basis: Basis) -> Result<Dates, RecurError>`:
    the next occurrence's dates, each keeping its form, frame and time of day. `COUNT`/`UNTIL`
    are the caller's (Task 2). Errors if both dates are `None`.
- Rules (spec §7):
  - Civil dates are read **in each value's own frame** (UTC date of a `Utc` value, wall date of
    a `Zoned` or `Floating` value, the date of a `Date`); the configured zone is never used.
  - The anchor is the due's date, or the start's when there is no due.
  - `Basis::Due`: new anchor date `next_after(rule, anchor, anchor)`.
  - `Basis::Completion(c)`: shape `Every` gives `c` moved by the interval in the rule's unit
    (months and years clamp to the month end); any other shape gives the first selected date in
    the period *interval* periods after `c`'s period, skipping by another interval while a
    period has none (`next_after(rule, c, last day of c's period)` with the search starting at
    period *interval*).
  - The start (when there is a due) moves by the calendar step: MONTHLY by the signed difference
    in months between the old and new due's year-month, YEARLY by the signed difference in years,
    applied to `start_day` or the start's day and clamped to the month end; DAILY/WEEKLY by the
    same number of days. `start_day` is only ever set for MONTHLY/YEARLY rules, and only when
    the new start's day differs from the remembered day.
  - The new start is compared with the new due by `instant` (timed values) or as wall values
    (date and floating); only a start at or after the due moves to the day before the due,
    keeping its time.

- [ ] **Step 1: Write the failing tests**

```rust
fn dd(due: NaiveDate, start: NaiveDate) -> Dates {
    Dates { due: Some(D(due)), start: Some(D(start)), start_day: None }
}
fn due_only(due: IcalDateTime) -> Dates { Dates { due: Some(due), start: None, start_day: None } }
fn pair(x: &Dates) -> (IcalDateTime, IcalDateTime) { (x.start.clone().unwrap(), x.due.clone().unwrap()) }

#[test]
fn start_follows_the_calendar_step() {
    let last_day = r("FREQ=MONTHLY;BYMONTHDAY=-1");
    let mut x = dd(d(2027, 1, 31), d(2027, 1, 1));
    let mut seen = vec![];
    for _ in 0..3 {
        x = advance(&x, &last_day, Basis::Due).unwrap();
        seen.push(pair(&x));
    }
    assert_eq!(seen, vec![(D(d(2027, 2, 1)), D(d(2027, 2, 28))), (D(d(2027, 3, 1)), D(d(2027, 3, 31))), (D(d(2027, 4, 1)), D(d(2027, 4, 30)))]);
}

#[test]
fn a_late_start_clamps_before_the_due_and_comes_back() {
    let last_day = r("FREQ=MONTHLY;BYMONTHDAY=-1");
    let feb = advance(&dd(d(2027, 1, 31), d(2027, 1, 30)), &last_day, Basis::Due).unwrap();
    assert_eq!((pair(&feb), feb.start_day), ((D(d(2027, 2, 27)), D(d(2027, 2, 28))), Some(30)));
    let mar = advance(&feb, &last_day, Basis::Due).unwrap();
    assert_eq!((pair(&mar), mar.start_day), ((D(d(2027, 3, 30)), D(d(2027, 3, 31))), None));
}

#[test]
fn start_and_due_are_compared_with_their_times() {
    let fri = r("FREQ=WEEKLY;BYDAY=FR");
    let same_day = Dates { due: Some(fl(2027, 1, 8, 17, 0)), start: Some(fl(2027, 1, 8, 9, 0)), start_day: None };
    assert_eq!(pair(&advance(&same_day, &fri, Basis::Due).unwrap()), (fl(2027, 1, 15, 9, 0), fl(2027, 1, 15, 17, 0)));
    let last_day = r("FREQ=MONTHLY;BYMONTHDAY=-1");
    let early = Dates { due: Some(fl(2027, 1, 31, 9, 0)), start: Some(fl(2027, 1, 30, 8, 0)), start_day: None };
    let feb = advance(&early, &last_day, Basis::Due).unwrap();
    assert_eq!((pair(&feb), feb.start_day), ((fl(2027, 2, 28, 8, 0), fl(2027, 2, 28, 9, 0)), Some(30)));
    let late = Dates { due: Some(fl(2027, 1, 31, 9, 0)), start: Some(fl(2027, 1, 30, 17, 0)), start_day: None };
    assert_eq!(pair(&advance(&late, &last_day, Basis::Due).unwrap()), (fl(2027, 2, 27, 17, 0), fl(2027, 2, 28, 9, 0)));
}

#[test]
fn weekly_start_keeps_its_day_gap_and_no_start_day() {
    let fri = r("FREQ=WEEKLY;BYDAY=FR");
    let x = advance(&dd(d(2027, 1, 8), d(2027, 1, 6)), &fri, Basis::Due).unwrap();
    assert_eq!((pair(&x), x.start_day), ((D(d(2027, 1, 13)), D(d(2027, 1, 15))), None));
}

#[test]
fn days_are_read_in_the_values_own_frame() {
    // Sunday 31 Jan 23:30Z is already Monday in Warsaw; the UTC date decides.
    let mon = r("FREQ=WEEKLY;BYDAY=MO");
    assert_eq!(advance(&due_only(utc(2027, 1, 31, 23, 30)), &mon, Basis::Due).unwrap().due, Some(utc(2027, 2, 1, 23, 30)));
    // A generated time inside the spring gap keeps its wall time (resolved by `instant`).
    let sun = r("FREQ=WEEKLY;BYDAY=SU");
    assert_eq!(advance(&due_only(warsaw(2027, 3, 21, 2, 30, 0)), &sun, Basis::Due).unwrap().due, Some(warsaw(2027, 3, 28, 2, 30, 0)));
}

#[test]
fn after_done_counts_periods_from_completion() {
    let monthly = r("FREQ=MONTHLY");
    let x = advance(&dd(d(2027, 1, 31), d(2027, 1, 1)), &monthly, Basis::Completion(d(2027, 1, 31))).unwrap();
    assert_eq!(pair(&x), (D(d(2027, 2, 1)), D(d(2027, 2, 28))));
    assert_eq!(advance(&due_only(D(d(2027, 2, 20))), &monthly, Basis::Completion(d(2027, 1, 5))).unwrap().due, Some(D(d(2027, 2, 5))));
    let yearly = r("FREQ=YEARLY");
    let y = advance(&dd(d(2027, 3, 10), d(2027, 3, 1)), &yearly, Basis::Completion(d(2027, 5, 10))).unwrap();
    assert_eq!(pair(&y), (D(d(2028, 3, 1)), D(d(2028, 5, 10))));
    let two_months_2nd_tue = r("FREQ=MONTHLY;INTERVAL=2;BYDAY=2TU");
    assert_eq!(advance(&due_only(D(d(2027, 1, 12))), &two_months_2nd_tue, Basis::Completion(d(2027, 1, 20))).unwrap().due, Some(D(d(2027, 3, 9))));
    let fortnight_mon_thu = r("FREQ=WEEKLY;INTERVAL=2;BYDAY=MO,TH");
    assert_eq!(advance(&due_only(D(d(2027, 1, 7))), &fortnight_mon_thu, Basis::Completion(d(2027, 1, 6))).unwrap().due, Some(D(d(2027, 1, 18))));
    let fifth_tue = r("FREQ=MONTHLY;BYDAY=5TU");
    assert_eq!(advance(&due_only(D(d(2027, 3, 30))), &fifth_tue, Basis::Completion(d(2027, 3, 30))).unwrap().due, Some(D(d(2027, 6, 29))));
    let last_day = r("FREQ=MONTHLY;BYMONTHDAY=-1");
    assert_eq!(advance(&due_only(D(d(2027, 1, 31))), &last_day, Basis::Completion(d(2027, 1, 20))).unwrap().due, Some(D(d(2027, 2, 28))));
}

#[test]
fn start_only_tasks_repeat_their_start() {
    let tenth = r("FREQ=MONTHLY;BYMONTHDAY=10");
    let x = advance(&Dates { due: None, start: Some(D(d(2027, 1, 10))), start_day: None }, &tenth, Basis::Due).unwrap();
    assert_eq!((x.start, x.due), (Some(D(d(2027, 2, 10))), None));
}
```

  In the yearly after-done case the due moves 14 months (10 Mar 2027 → 10 May 2028) but the
  start moves by the signed **year** difference (1), so 1 Mar 2028 (spec §7 table).

- [ ] **Step 2: Run to verify they fail**

Run: `cargo test -p twydo-core --test recur`
Expected: FAIL, `advance` not found.

- [ ] **Step 3: Implement `Dates`, `Basis` and `advance`.**

- [ ] **Step 4: Run to verify they pass**

Run: `cargo test -p twydo-core --test recur`
Expected: all passed.

- [ ] **Step 5: Commit** — `feat(core): advance due and start by the calendar step`

### Task 4: writing the day into a rule

**Files:**
- Modify: `crates/twydo-core/src/recur.rs`
- Test: `crates/twydo-core/tests/recur.rs`

**Interfaces:**
- Consumes: `shape`, `selects`, `advance` (Tasks 1, 3); `twydo_core::edit::complete::rule_text`
  (public; part order FREQ, INTERVAL, BYDAY, BYMONTHDAY, BYMONTH, BYSETPOS, COUNT/UNTIL, unknown).
- Produces: `pub enum DayEdit { Chosen, DueEdited }` and
  `pub fn with_day(rule: &RRule, due: NaiveDate, from_completion: bool, how: DayEdit) -> Result<RRule, RecurError>`,
  the spec §7 "Writing the day" table, first matching row wins:
  1. `DayEdit::Chosen` and the rule has a `BY` part: kept if `selects(rule, due)`, else
     `Err(Unsupported("the due is not on this repeat's day"))`;
  2. due-based, MONTHLY, shape `Every` or `MonthDay(Day|Clamp29|Clamp30|Last)`: replaced by the
     due's month-day encoding;
  3. due-based, YEARLY, shape `Every` or `YearlyDate`: replaced by `BYMONTH=<m>;BYMONTHDAY=<d>`,
     29 February → `BYMONTH=2;BYMONTHDAY=-1`;
  4. from completion, shape `Every` of MONTHLY/YEARLY: unchanged;
  5. any other supported shape: kept if it selects the due, else the refusal of row 1;
  6. DAILY/WEEKLY `Every`: unchanged.
  Unsupported shapes are `Err`. Interval and end are kept.

- [ ] **Step 1: Write the failing tests**

```rust
fn text(rule: &RRule) -> String { twydo_core::edit::complete::rule_text(rule) }
use DayEdit::{Chosen, DueEdited};

#[test]
fn days_are_written_with_their_encodings() {
    let monthly = r("FREQ=MONTHLY;INTERVAL=2;COUNT=5");
    assert_eq!(text(&with_day(&monthly, d(2027, 1, 15), false, Chosen).unwrap()), "FREQ=MONTHLY;INTERVAL=2;BYMONTHDAY=15;COUNT=5");
    assert_eq!(text(&with_day(&monthly, d(2027, 1, 30), false, Chosen).unwrap()), "FREQ=MONTHLY;INTERVAL=2;BYMONTHDAY=28,29,30;BYSETPOS=-1;COUNT=5");
    assert_eq!(text(&with_day(&monthly, d(2027, 1, 31), false, Chosen).unwrap()), "FREQ=MONTHLY;INTERVAL=2;BYMONTHDAY=-1;COUNT=5");
    assert_eq!(text(&with_day(&r("FREQ=YEARLY"), d(2028, 2, 29), false, Chosen).unwrap()), "FREQ=YEARLY;BYMONTHDAY=-1;BYMONTH=2");
    assert_eq!(text(&with_day(&r("FREQ=YEARLY"), d(2027, 8, 30), false, Chosen).unwrap()), "FREQ=YEARLY;BYMONTHDAY=30;BYMONTH=8");
}

#[test]
fn editing_the_due_rewrites_twydo_encodings() {
    let clamp30 = r("FREQ=MONTHLY;INTERVAL=2;BYMONTHDAY=28,29,30;BYSETPOS=-1;COUNT=5");
    assert_eq!(text(&with_day(&clamp30, d(2027, 1, 15), false, DueEdited).unwrap()), "FREQ=MONTHLY;INTERVAL=2;BYMONTHDAY=15;COUNT=5");
    let last_day = r("FREQ=MONTHLY;BYMONTHDAY=-1");
    assert_eq!(text(&with_day(&last_day, d(2027, 1, 15), false, DueEdited).unwrap()), "FREQ=MONTHLY;BYMONTHDAY=15");
    let yearly = r("FREQ=YEARLY;BYMONTH=3;BYMONTHDAY=1");
    assert_eq!(text(&with_day(&yearly, d(2027, 6, 15), false, DueEdited).unwrap()), "FREQ=YEARLY;BYMONTHDAY=15;BYMONTH=6");
    assert_eq!(text(&with_day(&r("FREQ=MONTHLY"), d(2027, 1, 22), true, DueEdited).unwrap()), "FREQ=MONTHLY");
}

#[test]
fn chosen_selectors_and_after_done_days_are_kept_or_refused() {
    let last_day = r("FREQ=MONTHLY;BYMONTHDAY=-1");
    assert_eq!(with_day(&last_day, d(2027, 1, 31), true, Chosen).unwrap(), last_day);
    assert!(with_day(&last_day, d(2027, 1, 15), true, Chosen).is_err());
    assert!(with_day(&last_day, d(2027, 1, 15), true, DueEdited).is_err());
    assert!(with_day(&last_day, d(2027, 1, 15), false, Chosen).is_err());
    let second_tue = r("FREQ=MONTHLY;BYDAY=2TU");
    assert_eq!(with_day(&second_tue, d(2027, 1, 12), false, DueEdited).unwrap(), second_tue);
    assert!(with_day(&second_tue, d(2027, 1, 13), false, DueEdited).is_err());
    assert!(with_day(&r("FREQ=WEEKLY;BYDAY=MO,TH"), d(2027, 1, 12), true, Chosen).is_err()); // a Tuesday
    let skip30 = r("FREQ=MONTHLY;BYMONTHDAY=30");
    assert_eq!(with_day(&skip30, d(2027, 3, 30), false, DueEdited).unwrap(), skip30);
    assert!(with_day(&skip30, d(2027, 3, 15), false, DueEdited).is_err());
}

#[test]
fn a_written_rule_survives_serialize_parse_advance() {
    let written = with_day(&r("FREQ=YEARLY"), d(2027, 8, 30), false, Chosen).unwrap();
    let reparsed = parse_rrule(&text(&written)).unwrap();
    assert_eq!(advance(&Dates { due: Some(D(d(2027, 8, 30))), start: None, start_day: None }, &reparsed, Basis::Due).unwrap().due, Some(D(d(2028, 8, 30))));
    let after_done = with_day(&r("FREQ=MONTHLY"), d(2027, 1, 15), true, Chosen).unwrap();
    let reparsed = parse_rrule(&text(&after_done)).unwrap();
    assert_eq!(advance(&Dates { due: Some(D(d(2027, 1, 15))), start: None, start_day: None }, &reparsed, Basis::Completion(d(2027, 1, 22))).unwrap().due, Some(D(d(2027, 2, 22))));
}
```

- [ ] **Step 2: Run to verify they fail**

Run: `cargo test -p twydo-core --test recur`
Expected: FAIL, `with_day` not found.

- [ ] **Step 3: Implement `DayEdit` and `with_day`.**

- [ ] **Step 4: Run to verify they pass**

Run: `cargo test -p twydo-core --test recur`
Expected: all passed.

- [ ] **Step 5: Commit** — `feat(core): write the due's day into repeat rules`

### Task 5: differential check against the rrule crate, and the engine decision

**Files:**
- Modify: `crates/twydo-core/Cargo.toml`, `Cargo.lock` (`rrule = "0.14"` in `[dev-dependencies]`)
- Create: `crates/twydo-core/tests/recur_differential.rs`
- Modify: this plan file (the "Engine decision" section)

**Interfaces:**
- Consumes: `next_after`, `count_exhausted`, `until_passed` (Tasks 1–2).

- [ ] **Step 1: Write the tests.** The adapter builds the crate's set from
  `DTSTART:<yyyymmdd>T000000Z` plus the rule with any `UNTIL` written as a UTC date-time
  (`UNTIL=<yyyymmdd>T000000Z`, as RFC 5545 requires for a UTC start), and compares the **UTC
  civil dates** of its occurrences. Nothing uses the machine's local zone.
  - `consecutive_occurrences_agree`: for each `(rule, synchronized start)` below, expand 40
    occurrences with the crate; assert there are at least 2; for every consecutive pair
    `(a, b)` assert `next_after(rule, start, a) == b` (the anchor stays the series start, so
    interval phase is tested). Rules and starts: `FREQ=DAILY;INTERVAL=3` 2027-01-01;
    `FREQ=WEEKLY;BYDAY=MO,TH` 2027-01-04; `FREQ=WEEKLY;INTERVAL=2;BYDAY=MO,TH` 2027-01-04;
    `FREQ=MONTHLY;BYMONTHDAY=15` 2027-01-15; `FREQ=MONTHLY;BYMONTHDAY=30` 2027-01-30;
    `FREQ=MONTHLY;BYMONTHDAY=-1` 2027-01-31; `FREQ=MONTHLY;BYMONTHDAY=28,29,30;BYSETPOS=-1`
    2027-01-30; `FREQ=MONTHLY;BYMONTHDAY=28,29;BYSETPOS=-1` 2027-01-29;
    `FREQ=MONTHLY;INTERVAL=2;BYMONTHDAY=-1` 2027-01-31; `FREQ=MONTHLY;BYDAY=5TU` 2027-03-30;
    `FREQ=MONTHLY;INTERVAL=2;BYDAY=2TU` 2027-01-12; `FREQ=MONTHLY;BYDAY=-1FR` 2027-01-29;
    `FREQ=MONTHLY;BYDAY=MO,TU,WE,TH,FR;BYSETPOS=-1` 2027-01-29;
    `FREQ=MONTHLY;BYDAY=SA,SU;BYSETPOS=2` 2027-01-03; `FREQ=YEARLY;BYMONTH=2;BYMONTHDAY=-1`
    2028-02-29; `FREQ=YEARLY;BYMONTH=8;BYMONTHDAY=30` 2027-08-30; `FREQ=YEARLY;INTERVAL=51`
    2027-01-01 (2 occurrences).
  - `count_and_until_agree`: `FREQ=MONTHLY;BYMONTHDAY=-1;COUNT=4` from 2027-01-31 gives
    Jan 31, Feb 28, Mar 31, Apr 30 in both engines (ours: repeated `next_after`, stopping when
    `count_exhausted` on a rule whose `COUNT` is decremented after each step);
    `FREQ=WEEKLY;BYDAY=FR;UNTIL=20270226` (crate side: `UNTIL=20270226T000000Z`) from
    2027-01-01 gives the nine Fridays Jan 1 … Feb 26 in both (ours: stop when `until_passed`
    with `IcalDateTime::Date`).
  The DST policy is a deliberate deviation from RFC 5545 §3.3.10 (spec §7) and is pinned by
  explicit expectations in Task 2, not by the crate. Twydo's off-rule policy (a due not on the
  rule) has no RFC reference and is covered only by `tests/recur.rs`.

- [ ] **Step 2: Run it**

Run: `cargo test -p twydo-core --test recur_differential`
Expected: PASS. A mismatch is a finding: read RFC 5545 §3.3.10, decide which engine is right,
fix ours or record the crate's behaviour in the test with a comment, and add the case to
`tests/recur.rs`.

- [ ] **Step 3: Record the engine decision** below: keep the hand-rolled engine if the
  comparison passed with no change to the crate's results; otherwise explain, and if the crate
  is the safer choice, say that Plan 3 makes it a runtime dependency behind the same `recur`
  interface.

- [ ] **Step 4: Run the whole workspace's tests**

Run: `cargo test --workspace`
Expected: all passed (no existing behaviour changed).

- [ ] **Step 5: Commit** — `test(core): compare the repeat engine with the rrule crate`

## Engine decision

Keep the hand-rolled engine (`recur.rs`). `tests/recur_differential.rs` compares it with the
`rrule` crate (0.14.0, a dev-dependency only) on 17 rule/start pairs (40 consecutive occurrences
each, 2 for `INTERVAL=51`), plus a `COUNT` case and an `UNTIL` case. Every occurrence agreed,
with the anchor kept as the series start so interval phase is covered. There was no mismatch,
so neither engine changed. The crate stays out of the runtime dependencies: Twydo's DST policy
and off-rule policy deliberately differ from RFC 5545 section 3.3.10 and the crate, and are
pinned by `tests/recur.rs`. If a later plan finds the engine wrong, Plan 3 can make the crate
a runtime dependency behind the same `recur` interface.
