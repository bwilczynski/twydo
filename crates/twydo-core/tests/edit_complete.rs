//! Completion, reopen and recurring copy-and-advance against the iPhone captures.

mod common;

use chrono::{DateTime, NaiveDate, TimeZone, Utc};
use twydo_core::edit::{
    Change, Due, EditError, apply_changes, complete_one_time, complete_recurring, next_due,
    reopen_one_time,
};
use twydo_core::ical::{Calendar, parse, serialize};
use twydo_core::model::meta_edit::MetaJson;
use twydo_core::model::repeat::parse_rrule;

use common::{
    Line, check_in_place, check_lines, dtstamp, fixture, is_stamp, lines, sorted, stamp, todo,
    with_completed_now,
};

const A: &str = "0a04f22aeb294b719633c978fe1975e5";
const E: &str = "44123b09407c4ea1adae8f2ecdb64d49";
const E_COPY: &str = "7d0349b58c3545d2ba6c8d87bcc45e85";
const MONTHLY: &str = "5c072ad90a8f44f1a974e170a8a950e7";
const MONTHLY_COPY: &str = "6f19ef6b404644a38451520da5804e9f";
const YEARLY: &str = "c3e7283649dd413abf3f73745121bce5";
const YEARLY_COPY: &str = "8c164aa9120c42df846a5680e1788e5f";
const L1: &str = "complete/standalone-lifecycle";
const P6: &str = "complete/family-lifecycle";
const L: &str = "441bfb76e9e14d93a024aceaebee05e7";
const L_COPY1: &str = "e6e12fe5069f4f7895a8d2f61f34e8fb";
const L_COPY2: &str = "8a33f149c12143b183bcdbf446cb5268";
const S: &str = "06c9664dd9144be185b7436957745800";
const S_COPY: &str = "108f857c7247424bae7a6a82fee5c778";
const T: &str = "094c6d401ec74cfd848329c3359e2283";
const T_COPY: &str = "cd6ab25e6f2643ec827a61ce798a119d";
const Y: &str = "d27d9dc0b8954b9687896bf711797856";
const Y_COPY: &str = "602bb1883b974d728f4dff6d8e5f8da0";

fn date(y: i32, m: u32, d: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(y, m, d).unwrap()
}

fn now() -> DateTime<Utc> {
    DateTime::parse_from_rfc3339("2026-11-01T15:00:00Z")
        .unwrap()
        .with_timezone(&Utc)
}

fn today() -> NaiveDate {
    now().date_naive()
}

/// Complete a repeat that advances: (live, history copy), the completion day = `now`'s.
fn advance(cal: &Calendar, now: DateTime<Utc>, copy_uid: &str) -> (Calendar, Calendar) {
    let (live, copy) = complete_recurring(cal, now, now.date_naive(), copy_uid).unwrap();
    (live, copy.expect("a history copy"))
}

fn unsupported(err: &EditError) -> &str {
    match err {
        EditError::Unsupported(m) => m,
        e => panic!("expected Unsupported, got {e:?}"),
    }
}

#[test]
fn one_time_complete_and_reopen_match_2do() {
    type Op = fn(&mut Calendar, DateTime<Utc>) -> Result<(), EditError>;
    let cases: [(&str, &str, Op, &[&str]); 2] = [
        (
            "edit/list1",
            "complete/list1",
            complete_one_time,
            &["STATUS", "PERCENT-COMPLETE", "COMPLETED"],
        ),
        (
            "complete/list1",
            "reopen/list1",
            reopen_one_time,
            &["STATUS", "PERCENT-COMPLETE", "COMPLETED"],
        ),
    ];
    for (from, to, op, changed) in cases {
        let input = fixture(L1, from, A);
        let evidence = parse(&fixture(L1, to, A)).unwrap();
        let now = dtstamp(&evidence);
        let mut cal = parse(&input).unwrap();
        op(&mut cal, now).unwrap();
        let out = serialize(&cal);
        check_in_place(
            &format!("A {from}->{to}"),
            &input,
            &out,
            &evidence,
            now,
            changed,
        );
    }
}

#[test]
fn complete_places_percent_and_completed_after_status() {
    let mut cal = parse(&fixture(L1, "edit/list1", A)).unwrap();
    complete_one_time(&mut cal, now()).unwrap();
    let out = String::from_utf8(serialize(&cal)).unwrap();
    assert!(
        out.contains(
            "\nSTATUS:COMPLETED\nPERCENT-COMPLETE:100\nCOMPLETED:20261101T150000Z\nCREATED:"
        ),
        "{out}"
    );
}

#[test]
fn history_copy_reopen_matches_2do() {
    let input = fixture(L1, "complete/list1", E_COPY);
    let evidence = parse(&fixture(L1, "reopen/list1", E_COPY)).unwrap();
    let now = dtstamp(&evidence);
    let mut cal = parse(&input).unwrap();
    reopen_one_time(&mut cal, now).unwrap();
    let out = serialize(&cal);
    check_in_place(
        "E copy 03->04",
        &input,
        &out,
        &evidence,
        now,
        &["STATUS", "PERCENT-COMPLETE", "COMPLETED"],
    );
}

/// Complete `<scenario>/<from>/<uid>` with `now` = the evidence's live DTSTAMP and check the
/// live result and the copy against `<scenario>/<to>/`.
fn check_copy_and_advance(
    scenario: &str,
    from: &str,
    to: &str,
    uid: &str,
    copy_uid: &str,
    live_due: &str,
    changed: &[&str],
) {
    check_copy_and_advance_with(scenario, from, to, uid, copy_uid, live_due, changed, |_| {});
}

/// [`check_copy_and_advance`], with `fix_copy` applied to 2Do's copy before comparing.
#[allow(clippy::too_many_arguments)]
fn check_copy_and_advance_with(
    scenario: &str,
    from: &str,
    to: &str,
    uid: &str,
    copy_uid: &str,
    live_due: &str,
    changed: &[&str],
    fix_copy: impl Fn(&mut Calendar),
) {
    let ctx = format!("{scenario} {from}->{to} {uid}");
    let input = fixture(scenario, from, uid);
    let want_live = parse(&fixture(scenario, to, uid)).unwrap();
    let mut want_copy = parse(&fixture(scenario, to, copy_uid)).unwrap();
    fix_copy(&mut want_copy);
    let now = dtstamp(&want_live);
    let cal = parse(&input).unwrap();
    let before = cal.clone();

    let (live, copy) = advance(&cal, now, copy_uid);
    assert_eq!(cal, before, "{ctx}: input untouched");

    // Live: only the stamps, DTSTART and DUE change, to 2Do's values.
    assert_eq!(todo(&want_live).prop("DUE").unwrap().value, live_due);
    let live_out = serialize(&live);
    check_in_place(
        &format!("{ctx} live"),
        &input,
        &live_out,
        &want_live,
        now,
        changed,
    );

    // Copy: same properties as 2Do's history copy (COMPLETED and the stamps = now; 2Do
    // stamps the copy and the live task a second apart in some captures).
    let copy = parse(&serialize(&copy)).unwrap();
    let mut want = with_completed_now(lines(&want_copy), now);
    for l in want.iter_mut().filter(|l| is_stamp(&l.1)) {
        l.3 = stamp(now);
    }
    assert_eq!(sorted(lines(&copy)), sorted(want), "{ctx}: copy");
    assert_eq!(todo(&copy).prop("UID").unwrap().value, copy_uid);

    // Child components (VALARM) are carried over untouched, live and copy.
    let input_cal = parse(&input).unwrap();
    let kids = &todo(&input_cal).children;
    assert_eq!(&todo(&live).children, kids, "{ctx}: live children");
    assert_eq!(&todo(&copy).children, kids, "{ctx}: copy children");
}

#[test]
fn monthly_copy_and_advance_matches_2do_plan4() {
    check_copy_and_advance(
        L1,
        "edit/list1",
        "complete/list1",
        E,
        E_COPY,
        "20270110",
        &["DTSTART", "DUE"],
    );
}

#[test]
fn monthly_copy_and_advance_matches_2do() {
    check_copy_and_advance(
        "complete/monthly-calendar",
        "create/list1",
        "complete/list1",
        MONTHLY,
        MONTHLY_COPY,
        "20261210",
        &["DTSTART", "DUE"],
    );
    let evidence = parse(&fixture(
        "complete/monthly-calendar",
        "complete/list1",
        MONTHLY,
    ))
    .unwrap();
    assert_eq!(stamp(dtstamp(&evidence)), "20261101T121650Z");
}

#[test]
fn yearly_copy_and_advance_matches_2do() {
    check_copy_and_advance(
        "complete/yearly-calendar",
        "create/list1",
        "complete/list1",
        YEARLY,
        YEARLY_COPY,
        "20271115",
        &["DTSTART", "DUE"],
    );
}

#[test]
fn next_due_intervals() {
    let monthly2 = parse_rrule("FREQ=MONTHLY;INTERVAL=2").unwrap();
    assert_eq!(
        next_due(date(2026, 12, 10), &monthly2, None)
            .unwrap()
            .unwrap(),
        date(2027, 2, 10)
    );
    let yearly2 = parse_rrule("FREQ=YEARLY;INTERVAL=2").unwrap();
    assert_eq!(
        next_due(date(2026, 11, 15), &yearly2, None)
            .unwrap()
            .unwrap(),
        date(2028, 11, 15)
    );
    let bymonthday = parse_rrule("FREQ=MONTHLY;BYMONTHDAY=10").unwrap();
    let err = next_due(date(2026, 12, 10), &bymonthday, None).unwrap_err();
    assert!(
        unsupported(&err).starts_with("repeat rule shape not verified: "),
        "{err:?}"
    );
}

#[test]
fn next_due_refuses_shapes_twydo_does_not_write() {
    for r in [
        "FREQ=YEARLY;BYMONTH=11",
        "FREQ=MONTHLY;WKST=MO",
        "FREQ=MONTHLY;BYMONTHDAY=-1",
        "FREQ=MONTHLY;BYDAY=MO,TU,WE,TH,FR;BYSETPOS=-1",
        "FREQ=MONTHLY;BYDAY=SA,SU;BYSETPOS=1",
        "FREQ=MONTHLY;INTERVAL=2;BYDAY=2TU",
        "FREQ=MONTHLY;BYDAY=6TU",
        "FREQ=WEEKLY;INTERVAL=2;BYDAY=MO",
        "FREQ=DAILY;BYDAY=MO",
    ] {
        let rule = parse_rrule(r).unwrap();
        let err = next_due(date(2026, 12, 10), &rule, None).unwrap_err();
        assert!(
            unsupported(&err).starts_with("repeat rule shape not verified: "),
            "{r}: {err:?}"
        );
    }
}

const PLAIN: &str = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VTODO\r\nUID:synthetic-1\r\nSUMMARY:Synthetic\r\nSTATUS:NEEDS-ACTION\r\nCREATED:20261101T100000Z\r\nDUE;VALUE=DATE:20261125\r\nEND:VTODO\r\nEND:VCALENDAR\r\n";

#[test]
fn one_time_state_and_rrule_checks() {
    // Reopen of an open task.
    let mut cal = parse(PLAIN.as_bytes()).unwrap();
    let before = cal.clone();
    assert!(unsupported(&reopen_one_time(&mut cal, now()).unwrap_err()).contains("not completed"));
    assert_eq!(cal, before);

    // Complete twice.
    complete_one_time(&mut cal, now()).unwrap();
    let done = cal.clone();
    let err = complete_one_time(&mut cal, now()).unwrap_err();
    assert!(unsupported(&err).contains("already completed"), "{err:?}");
    assert_eq!(cal, done);

    // Repeating task.
    let rep = PLAIN.replace("END:VTODO", "RRULE:FREQ=MONTHLY\r\nEND:VTODO");
    let mut cal = parse(rep.as_bytes()).unwrap();
    let before = cal.clone();
    let err = complete_one_time(&mut cal, now()).unwrap_err();
    assert_eq!(
        unsupported(&err),
        "use complete_recurring for repeating tasks"
    );
    assert_eq!(cal, before);
}

#[test]
fn reopen_inserts_percent_after_status_when_absent() {
    let s = PLAIN.replace(
        "STATUS:NEEDS-ACTION\r\n",
        "STATUS:COMPLETED\r\nCOMPLETED:20261101T120000Z\r\n",
    );
    let mut cal = parse(s.as_bytes()).unwrap();
    reopen_one_time(&mut cal, now()).unwrap();
    let out = String::from_utf8(serialize(&cal)).unwrap();
    assert!(
        out.contains("\r\nSTATUS:NEEDS-ACTION\r\nPERCENT-COMPLETE:0\r\nCREATED:"),
        "{out}"
    );
    assert!(!out.contains("\r\nCOMPLETED:"), "{out}");
}

/// The monthly fixture with `f` applied to its text.
fn monthly_with(f: impl Fn(String) -> String) -> Calendar {
    let s = String::from_utf8(fixture(
        "complete/monthly-calendar",
        "create/list1",
        MONTHLY,
    ))
    .unwrap();
    parse(f(s).as_bytes()).unwrap()
}

fn set_meta(cal: &mut Calendar, key: &str, v: i64) {
    let t = cal.root.children_named_mut("VTODO").next().unwrap();
    let p = t.prop_mut("X-2DOAPP-METADATA").unwrap();
    let mut m = MetaJson::parse(&p.value).unwrap();
    m.set_i64(key, v);
    p.set_value(&m.encode());
}

/// A completed monthly-fixture task whose series ended by its count: `COUNT=1`, JSON end type
/// 2 with one repetition, `rrule` and `code` (the phone's `RecurrenceType`) swapped in, the
/// task type `task_type`, repeating `from` (1 the due date, 2 completion).
fn ended_by_count(rrule: &str, code: i64, from: i64, task_type: i64) -> Calendar {
    let mut cal = monthly_with(|s| {
        s.replace("RRULE:FREQ=MONTHLY", &format!("RRULE:{rrule};COUNT=1"))
            .replace(
                "STATUS:NEEDS-ACTION",
                "STATUS:COMPLETED\nPERCENT-COMPLETE:100\nCOMPLETED:20261105T100000Z",
            )
    });
    for (k, v) in [
        ("RecurrenceType", code),
        ("RecurrenceFrom", from),
        ("RecurrenceEndType", 2),
        ("RecurrenceEndRepetitions", 1),
        ("RecurrenceEndRepetitionsOrig", 1),
        ("TaskType", task_type),
    ] {
        set_meta(&mut cal, k, v);
    }
    cal
}

/// Reopening the last occurrence changes only the lifecycle and the stamps: the count, the
/// rule, the due date and the metadata stay as they were.
#[test]
fn reopen_ended_count_task_changes_only_lifecycle() {
    let reopened = |cal: &Calendar| {
        let mut got = cal.clone();
        twydo_core::edit::reopen_ended(&mut got, now()).unwrap();
        got
    };
    for (name, cal) in [
        ("monthly", ended_by_count("FREQ=MONTHLY", 258, 1, 0)),
        ("yearly", ended_by_count("FREQ=YEARLY", 259, 1, 0)),
        ("weekly", ended_by_count("FREQ=WEEKLY", 257, 1, 0)),
        ("daily", ended_by_count("FREQ=DAILY", 256, 1, 0)),
        (
            "monthly after done",
            ended_by_count("FREQ=MONTHLY", 258, 2, 0),
        ),
        (
            "monthly checklist",
            ended_by_count("FREQ=MONTHLY", 258, 1, 1),
        ),
        ("monthly project", ended_by_count("FREQ=MONTHLY", 258, 1, 2)),
    ] {
        let got = reopened(&cal);
        let t = todo(&got);
        assert_eq!(t.prop("STATUS").unwrap().value, "NEEDS-ACTION", "{name}");
        assert!(t.prop("COMPLETED").is_none(), "{name}");
        let keep = |l: &Line| {
            !is_stamp(&l.1) && !matches!(l.1.as_str(), "STATUS" | "PERCENT-COMPLETE" | "COMPLETED")
        };
        let before: Vec<_> = lines(&cal).into_iter().filter(keep).collect();
        let after: Vec<_> = lines(&got).into_iter().filter(keep).collect();
        assert_eq!(after, before, "{name}: every other line is unchanged");
        assert_eq!(t.prop("DTSTAMP").unwrap().value, stamp(now()), "{name}");
    }
}

/// The writer rewrites the first `STATUS` and `PERCENT-COMPLETE` and drops every
/// `COMPLETED`: with a duplicate of any of them the lifecycle is ambiguous, so the whole
/// reopen is refused and the calendar is left as it was.
#[test]
fn reopen_ended_refuses_duplicate_lifecycle_properties() {
    for dup in [
        "STATUS:NEEDS-ACTION",
        "PERCENT-COMPLETE:50",
        "COMPLETED:20261105T110000Z",
    ] {
        let cal = monthly_with(|s| {
            s.replace("RRULE:FREQ=MONTHLY", "RRULE:FREQ=MONTHLY;COUNT=1")
                .replace(
                    "STATUS:NEEDS-ACTION",
                    &format!(
                        "STATUS:COMPLETED\nPERCENT-COMPLETE:100\nCOMPLETED:20261105T100000Z\n{dup}"
                    ),
                )
        });
        let mut cal = cal;
        for (k, v) in [
            ("RecurrenceType", 258),
            ("RecurrenceFrom", 1),
            ("RecurrenceEndType", 2),
            ("RecurrenceEndRepetitions", 1),
            ("RecurrenceEndRepetitionsOrig", 1),
        ] {
            set_meta(&mut cal, k, v);
        }
        let before = cal.clone();
        assert!(
            twydo_core::edit::reopen_ended(&mut cal, now()).is_err(),
            "{dup}"
        );
        assert_eq!(lines(&cal), lines(&before), "{dup}: unchanged");
    }
}

#[test]
fn reopen_ended_refuses_a_live_series() {
    let live_count = ended_by_count("FREQ=MONTHLY", 258, 1, 0);
    let mut live_count = live_count;
    {
        let t = live_count.root.children_named_mut("VTODO").next().unwrap();
        t.prop_mut("RRULE")
            .unwrap()
            .set_value("FREQ=MONTHLY;COUNT=2");
    }
    set_meta(&mut live_count, "RecurrenceEndRepetitions", 2);
    let mut until_after_due = ended_by_count("FREQ=MONTHLY", 258, 1, 0);
    {
        let t = until_after_due
            .root
            .children_named_mut("VTODO")
            .next()
            .unwrap();
        t.prop_mut("RRULE")
            .unwrap()
            .set_value("FREQ=MONTHLY;UNTIL=20270301");
    }
    set_meta(&mut until_after_due, "RecurrenceEndType", 1);
    set_meta(&mut until_after_due, "RecurrenceEndDate", 1_803_902_400);
    for (name, cal) in [
        ("COUNT=2", live_count),
        ("UNTIL after the due", until_after_due),
    ] {
        let mut got = cal.clone();
        let err = twydo_core::edit::reopen_ended(&mut got, now()).unwrap_err();
        assert_eq!(unsupported(&err), twydo_core::edit::REOPEN_ENDED, "{name}");
        assert_eq!(got, cal, "{name}: no partial edit");
    }
}

#[test]
fn complete_recurring_refuses_unverified_cases() {
    let cases: Vec<(&str, Calendar)> = vec![
        ("no RRULE", parse(PLAIN.as_bytes()).unwrap()),
        (
            "BYMONTHDAY",
            monthly_with(|s| s.replace("RRULE:FREQ=MONTHLY", "RRULE:FREQ=MONTHLY;BYMONTHDAY=10")),
        ),
        (
            "UTC due time",
            monthly_with(|s| {
                s.replace("DTSTART;VALUE=DATE:20261110", "DTSTART:20261110T090000Z")
                    .replace("DUE;VALUE=DATE:20261110", "DUE:20261110T090000Z")
            }),
        ),
        (
            "own DTSTART",
            monthly_with(|s| {
                s.replace("DTSTART;VALUE=DATE:20261110", "DTSTART;VALUE=DATE:20261105")
            }),
        ),
        (
            "no metadata",
            monthly_with(|s| {
                let start = s.find("X-2DOAPP-METADATA").unwrap();
                let end = s.find("X-2DOAPP-SYNC-IMAGE").unwrap();
                format!("{}{}", &s[..start], &s[end..])
            }),
        ),
        (
            "no DUE",
            monthly_with(|s| s.replace("DUE;VALUE=DATE:20261110\n", "")),
        ),
        (
            "completed",
            monthly_with(|s| s.replace("STATUS:NEEDS-ACTION", "STATUS:COMPLETED")),
        ),
        ("unknown RecurrenceFrom", {
            let mut c = monthly_with(|s| s);
            set_meta(&mut c, "RecurrenceFrom", 3);
            c
        }),
        ("end type without COUNT", {
            let mut c = monthly_with(|s| s);
            set_meta(&mut c, "RecurrenceEndType", 2);
            c
        }),
        ("COUNT without its end type", {
            monthly_with(|s| s.replace("RRULE:FREQ=MONTHLY", "RRULE:FREQ=MONTHLY;COUNT=3"))
        }),
        ("UNTIL without its end type", {
            monthly_with(|s| s.replace("RRULE:FREQ=MONTHLY", "RRULE:FREQ=MONTHLY;UNTIL=20270630"))
        }),
        ("type mismatch", {
            let mut c = monthly_with(|s| s);
            set_meta(&mut c, "RecurrenceType", 259);
            c
        }),
        ("value mismatch", {
            let mut c = monthly_with(|s| s);
            set_meta(&mut c, "RecurrenceValue", 3);
            c
        }),
        ("copy uid = uid", monthly_with(|s| s)),
    ];
    for (name, cal) in cases {
        let copy_uid = if name == "copy uid = uid" {
            MONTHLY
        } else {
            MONTHLY_COPY
        };
        let before = cal.clone();
        let Err(err) = complete_recurring(&cal, now(), today(), copy_uid) else {
            panic!("{name}: accepted");
        };
        assert_eq!(cal, before, "{name}");
        assert!(matches!(err, EditError::Unsupported(_)), "{name}: {err:?}");
    }
}

#[test]
fn copy_without_ruid_gets_original_uid() {
    let mut cal = monthly_with(|s| s);
    {
        let t = cal.root.children_named_mut("VTODO").next().unwrap();
        let p = t.prop_mut("X-2DOAPP-METADATA").unwrap();
        let mut m = MetaJson::parse(&p.value).unwrap();
        m.remove("RUID");
        p.set_value(&m.encode());
    }
    let (_, copy) = advance(&cal, now(), MONTHLY_COPY);
    let m = MetaJson::parse(&todo(&copy).prop("X-2DOAPP-METADATA").unwrap().value).unwrap();
    assert_eq!(m.get_str("RUID"), Some(MONTHLY));
    assert!(todo(&copy).prop("RRULE").is_none());
}

const META_ALL: &[&str] = &["DTSTART", "DUE", "X-2DOAPP-METADATA"];

#[test]
fn missed_monthly_advances_one_interval() {
    let d = &["DTSTART", "DUE"];
    check_copy_and_advance(
        P6,
        "edit/list1",
        "complete-child/list1",
        L,
        L_COPY1,
        "20260915",
        d,
    );
    check_copy_and_advance(
        P6,
        "complete-child/list1",
        "reopen-child/list1",
        L,
        L_COPY2,
        "20261015",
        d,
    );
}

#[test]
fn monthly_with_start_shifts_start_date() {
    check_copy_and_advance(
        P6,
        "edit/list1",
        "complete-child/list1",
        S,
        S_COPY,
        "20270105",
        META_ALL,
    );
}

#[test]
fn timed_monthly_with_start_and_alert_matches_2do() {
    check_copy_and_advance(
        P6,
        "edit/list1",
        "complete-child/list1",
        T,
        T_COPY,
        "20270120T090000",
        META_ALL,
    );
}

#[test]
fn timed_yearly_with_start_and_alert_matches_2do() {
    check_copy_and_advance(
        P6,
        "edit/list1",
        "complete-child/list1",
        Y,
        Y_COPY,
        "20280228T090000",
        META_ALL,
    );
}

const GAP: &str = "complete/mixed-families";
const GAP_Y: &str = "6f510e7fceb9423585a74beee2d2c108";
const GAP_Y_COPY: &str = "c676c622cacf4cfaa351327fffdc3cf3";

/// Gap session round 04: due 2027-03-01 09:00 moves 366 days (2028 is a leap year), so 2Do
/// moves the start 366 days too: 2027-02-13 -> 2028-02-14, not one calendar year to 02-13.
#[test]
fn start_date_moves_by_the_due_dates_days() {
    let input = parse(&fixture(GAP, "twydo-reopen/list1", GAP_Y)).unwrap();
    let created = todo(&input).prop("CREATED").unwrap().value.clone();
    check_copy_and_advance_with(
        GAP,
        "twydo-reopen/list1",
        "phone-complete/list1",
        GAP_Y,
        GAP_Y_COPY,
        "20280301T090000",
        META_ALL,
        // `Y` was seeded from the server, and the phone gave the copy the time it first
        // received `Y`, not the file's CREATED. Twydo copies the file's CREATED.
        |copy| {
            let vtodo = copy
                .root
                .children
                .iter_mut()
                .find(|c| c.name == "VTODO")
                .unwrap();
            let p = vtodo
                .props
                .iter_mut()
                .find(|p| p.name == "CREATED")
                .unwrap();
            p.value = created.clone();
        },
    );
}

fn p6_text(uid: &str) -> String {
    String::from_utf8(fixture(P6, "edit/list1", uid)).unwrap()
}

#[test]
fn zoned_due_time_is_refused() {
    let t = p6_text(T);
    for (due, start) in [
        (
            "DUE;TZID=Europe/Warsaw:20261220T090000",
            "DTSTART;TZID=Europe/Warsaw:20261220T090000",
        ),
        ("DUE:20261220T080000Z", "DTSTART:20261220T080000Z"),
    ] {
        let s = t
            .replace("DUE:20261220T090000", due)
            .replace("DTSTART:20261220T090000", start);
        let cal = parse(s.as_bytes()).unwrap();
        let err = complete_recurring(&cal, now(), today(), T_COPY).unwrap_err();
        assert_eq!(
            unsupported(&err),
            "completing a repeat with a zoned due time is not verified",
            "{due}"
        );
    }
}

#[test]
fn start_on_day_31_moves_by_the_due_dates_days() {
    // StartDate 2026-10-31 (UTC midnight), due 2026-11-05 -> 2026-12-05 (30 days), so the
    // start moves to 2026-11-30.
    let s = p6_text(S)
        .replace(
            "%22StartDate%22%3A1796083200",
            "%22StartDate%22%3A1793404800",
        )
        .replace("20261205", "20261105");
    let cal = parse(s.as_bytes()).unwrap();
    let (live, _) = advance(&cal, now(), S_COPY);
    let start = date(2026, 11, 30)
        .and_hms_opt(0, 0, 0)
        .unwrap()
        .and_utc()
        .timestamp();
    let out = String::from_utf8(serialize(&live))
        .unwrap()
        .replace("\n ", "");
    assert!(
        out.contains(&format!("%22StartDate%22%3A{start}%2C")),
        "start moves to 2026-11-30"
    );
}

#[test]
fn unusual_start_date_is_refused() {
    // 0 and negative. A value off a UTC midnight is a start time (`set-start/phone-encodings`).
    for secs in ["0", "-86400"] {
        let s = p6_text(S).replace(
            "%22StartDate%22%3A1796083200",
            &format!("%22StartDate%22%3A{secs}"),
        );
        assert!(s.contains(&format!("StartDate%22%3A{secs}")), "{secs}");
        let cal = parse(s.as_bytes()).unwrap();
        let err = complete_recurring(&cal, now(), today(), S_COPY).unwrap_err();
        assert_eq!(
            unsupported(&err),
            "completing a repeat with an unusual start date is not verified",
            "{secs}"
        );
    }
}

const R: &str = "8f603cfaa41f4c229b9adcd6223e7393";
const R_COPY: &str = "14b5a37a52224e8c959b5002e2275fc9";

fn json_uid(cal: &Calendar) -> Option<String> {
    let m = MetaJson::parse(&todo(cal).prop("X-2DOAPP-METADATA").unwrap().value).unwrap();
    m.get_str("uid").map(str::to_string)
}

#[test]
fn recurring_project_copy_rewrites_json_uid() {
    check_copy_and_advance(
        P6,
        "reopen-child/list1",
        "complete-parent/list1",
        R,
        R_COPY,
        "20270115",
        &["DTSTART", "DUE"],
    );
    let input = parse(&fixture(P6, "reopen-child/list1", R)).unwrap();
    assert_eq!(json_uid(&input).as_deref(), Some(R), "fixture carries uid");
    let (live, copy) = advance(&input, now(), R_COPY);
    assert_eq!(json_uid(&live).as_deref(), Some(R));
    assert_eq!(json_uid(&copy).as_deref(), Some(R_COPY));
}

#[test]
fn foreign_json_uid_is_kept_in_the_copy() {
    let mut cal = parse(&fixture(P6, "reopen-child/list1", R)).unwrap();
    {
        let t = cal.root.children_named_mut("VTODO").next().unwrap();
        let p = t.prop_mut("X-2DOAPP-METADATA").unwrap();
        let mut m = MetaJson::parse(&p.value).unwrap();
        m.set_str("uid", "someone-else");
        p.set_value(&m.encode());
    }
    let (_, copy) = advance(&cal, now(), R_COPY);
    assert_eq!(json_uid(&copy).as_deref(), Some("someone-else"));
}

// ---- Every repeat kind Twydo can create (Task 14) ----

fn next(due: NaiveDate, rule: &str, from: Option<NaiveDate>) -> Option<NaiveDate> {
    next_due(due, &parse_rrule(rule).unwrap(), from).unwrap()
}

#[test]
fn next_due_days() {
    assert_eq!(
        next(date(2026, 12, 7), "FREQ=DAILY", None),
        Some(date(2026, 12, 8))
    );
    assert_eq!(
        next(date(2026, 12, 7), "FREQ=DAILY;INTERVAL=3", None),
        Some(date(2026, 12, 10))
    );
    assert_eq!(
        next(date(2026, 12, 31), "FREQ=DAILY", None),
        Some(date(2027, 1, 1))
    );
}

#[test]
fn next_due_weeks() {
    assert_eq!(
        next(date(2026, 12, 7), "FREQ=WEEKLY", None),
        Some(date(2026, 12, 14))
    );
    assert_eq!(
        next(date(2026, 12, 7), "FREQ=WEEKLY;INTERVAL=2", None),
        Some(date(2026, 12, 21))
    );
}

#[test]
fn next_due_weekdays_set() {
    // 2026-12-07 is a Monday.
    let mon_thu = "FREQ=WEEKLY;BYDAY=MO,TH";
    assert_eq!(
        next(date(2026, 12, 7), mon_thu, None),
        Some(date(2026, 12, 10))
    );
    assert_eq!(
        next(date(2026, 12, 10), mon_thu, None),
        Some(date(2026, 12, 14))
    );
    let work = "FREQ=WEEKLY;BYDAY=MO,TU,WE,TH,FR";
    assert_eq!(
        next(date(2026, 12, 11), work, None),
        Some(date(2026, 12, 14))
    );
    assert_eq!(next(date(2026, 12, 7), work, None), Some(date(2026, 12, 8)));
    // A due off the set (a Sunday) moves to the set's next day.
    assert_eq!(
        next(date(2026, 12, 13), mon_thu, None),
        Some(date(2026, 12, 14))
    );
}

#[test]
fn next_due_month_day_29_31() {
    // As `M31` on the phone (session B round 03): Dec 31 -> Jan 31.
    assert_eq!(
        next(date(2026, 12, 31), "FREQ=MONTHLY", None),
        Some(date(2027, 1, 31))
    );
    // Confirmed by session C (`complete/recurrence-profiles/phone-complete/list1`, `M31a`): the phone adds
    // a calendar month and keeps the last day of a shorter month: Jan 31 -> Feb 28 (Feb 29
    // in a leap year, by the same arithmetic).
    assert_eq!(
        next(date(2027, 1, 31), "FREQ=MONTHLY", None),
        Some(date(2027, 2, 28))
    );
    assert_eq!(
        next(date(2028, 1, 31), "FREQ=MONTHLY", None),
        Some(date(2028, 2, 29))
    );
    assert_eq!(
        next(date(2026, 12, 31), "FREQ=MONTHLY;INTERVAL=2", None),
        Some(date(2027, 2, 28))
    );
    // Confirmed by session C (`complete/recurrence-profiles/phone-m31-again/list1`, `M31a` again): 2Do
    // keeps no memory of the 31st. The next date comes from the current due alone, so after
    // a short month the day drifts: Feb 28 -> Mar 28, not Mar 31.
    assert_eq!(
        next(date(2027, 2, 28), "FREQ=MONTHLY", None),
        Some(date(2027, 3, 28))
    );
    assert_eq!(
        next(date(2026, 10, 30), "FREQ=MONTHLY", None),
        Some(date(2026, 11, 30))
    );
}

#[test]
fn next_due_nth_weekday() {
    // `N2`: 2nd Tuesday, Dec 8 -> Jan 12.
    assert_eq!(
        next(date(2026, 12, 8), "FREQ=MONTHLY;BYDAY=2TU", None),
        Some(date(2027, 1, 12))
    );
    // Last Friday: Dec 25 -> Jan 29.
    assert_eq!(
        next(date(2026, 12, 25), "FREQ=MONTHLY;BYDAY=-1FR", None),
        Some(date(2027, 1, 29))
    );
    // 1st Sunday: Dec 6 -> Jan 3.
    assert_eq!(
        next(date(2026, 12, 6), "FREQ=MONTHLY;BYDAY=1SU", None),
        Some(date(2027, 1, 3))
    );
    // A month without a 5th Tuesday is skipped (RFC 5545). Dec 29 2026 is one; Jan 2027 has
    // none (5, 12, 19, 26), March 2027 does (30).
    assert_eq!(
        next(date(2026, 12, 29), "FREQ=MONTHLY;BYDAY=5TU", None),
        Some(date(2027, 3, 30))
    );
}

#[test]
fn next_due_feb_29() {
    // Confirmed by session C (`complete/recurrence-profiles/phone-complete/list1`, `Y29a`): 2Do moves the
    // due by a calendar year, so 29 Feb lands on 28 Feb in a common year (not 2032-02-29),
    // and then stays on the 28th (stateless, as monthly on the 31st).
    assert_eq!(
        next(date(2028, 2, 29), "FREQ=YEARLY", None),
        Some(date(2029, 2, 28))
    );
    assert_eq!(
        next(date(2028, 2, 29), "FREQ=YEARLY;INTERVAL=4", None),
        Some(date(2032, 2, 29))
    );
    assert_eq!(
        next(date(2029, 2, 28), "FREQ=YEARLY", None),
        Some(date(2030, 2, 28))
    );
}

#[test]
fn next_due_from_completion_uses_the_completion_day() {
    // As `FC`: due Dec 7, completed Nov 4 -> Dec 4.
    let nov4 = Some(date(2026, 11, 4));
    assert_eq!(
        next(date(2026, 12, 7), "FREQ=MONTHLY", nov4),
        Some(date(2026, 12, 4))
    );
    assert_eq!(
        next(date(2026, 12, 7), "FREQ=DAILY;INTERVAL=3", nov4),
        Some(date(2026, 11, 7))
    );
    // 2026-11-04 is a Wednesday.
    assert_eq!(
        next(date(2026, 12, 7), "FREQ=WEEKLY;BYDAY=MO,TH", nov4),
        Some(date(2026, 11, 5))
    );
    assert_eq!(
        next(date(2026, 12, 8), "FREQ=MONTHLY;BYDAY=2TU", nov4),
        Some(date(2026, 11, 10))
    );
}

#[test]
fn next_due_count_and_until() {
    let dec7 = date(2026, 12, 7);
    assert_eq!(
        next(dec7, "FREQ=MONTHLY;COUNT=3", None),
        Some(date(2027, 1, 7))
    );
    assert_eq!(
        next(dec7, "FREQ=MONTHLY;COUNT=2", None),
        Some(date(2027, 1, 7))
    );
    // The last occurrence: completing it ends the series.
    assert_eq!(next(dec7, "FREQ=MONTHLY;COUNT=1", None), None);
    let until = "FREQ=MONTHLY;UNTIL=20270630";
    assert_eq!(
        next(date(2027, 5, 30), until, None),
        Some(date(2027, 6, 30))
    );
    assert_eq!(next(date(2027, 6, 30), until, None), None);
    assert_eq!(next(date(2027, 6, 7), until, None), None);
    assert_eq!(
        next(date(2027, 6, 7), "FREQ=WEEKLY;UNTIL=20270621T120000Z", None),
        Some(date(2027, 6, 14))
    );
}

const B: &str = "set-repeat/encoding-roundtrip";
const M31: &str = "2efdb1dfa22440b3ba534691e1af4cc9";
const M31_COPY: &str = "98227f2a00e6492489f6e19e700c1260";
const FC: &str = "6b70ef35984e4d7596f49aeca80446ba";
const FC_COPY: &str = "901d489189364fd39205c3f33f3b16fc";
const CT: &str = "2630b1beda5847018f0a12a9e561bd92";
const CT_COPY: &str = "da76e526ae2647248b429c64870ca3d4";
const UN: &str = "2dff793258bc472ca6860c76249970a3";
const UN_COPY: &str = "0123456789abcdef0123456789abcdef";

/// Lines the phone adds when it rewrites a file; Twydo neither writes nor needs them.
const PHONE_LAYOUT: &[&str] = &[
    "PRODID",
    "X-2DOAPP-SYNC-IMAGE",
    "X-2DOAPP-SYNC-AUDIO",
    "X-2DOAPP-AUDIO-DURATION",
];

fn without_layout(v: Vec<Line>) -> Vec<Line> {
    v.into_iter()
        .filter(|l| !PHONE_LAYOUT.contains(&l.1.as_str()))
        .collect()
}

/// Complete session B's `02-twydo-reshape/<uid>` as the phone did in `03-phone-act` (now =
/// its live DTSTAMP, completion day = that day) and compare the live task and the history
/// copy with the phone's, leaving out stamps and the phone's layout lines. The phone gave the
/// copy the time it first received the task as CREATED; Twydo copies the file's CREATED.
fn check_phone_completion(uid: &str, copy_uid: &str, live_due: &str, changed: &[&str]) {
    let ctx = format!("{B} {uid}");
    let input = fixture(B, "twydo-reshape/list1", uid);
    let want_live = parse(&fixture(B, "phone-act/list1", uid)).unwrap();
    let want_copy = parse(&fixture(B, "phone-act/list1", copy_uid)).unwrap();
    let now = dtstamp(&want_live);
    let cal = parse(&input).unwrap();
    let (live, copy) = advance(&cal, now, copy_uid);

    assert_eq!(todo(&live).prop("DUE").unwrap().value, live_due, "{ctx}");
    let want = with_completed_now(lines(&want_live), now);
    check_lines(&ctx, &input, &serialize(&live), want, changed, PHONE_LAYOUT);

    let created = todo(&cal).prop("CREATED").unwrap().value.clone();
    let mut want = without_layout(with_completed_now(lines(&want_copy), now));
    for l in &mut want {
        if is_stamp(&l.1) {
            l.3 = stamp(now);
        }
        if l.1 == "CREATED" {
            l.3 = created.clone();
        }
    }
    let copy = parse(&serialize(&copy)).unwrap();
    assert_eq!(
        sorted(without_layout(lines(&copy))),
        sorted(want),
        "{ctx}: copy"
    );
    assert_eq!(todo(&copy).prop("UID").unwrap().value, copy_uid);
}

#[test]
fn month_day_31_completion_matches_the_phone() {
    check_phone_completion(M31, M31_COPY, "20270131", &["DTSTART", "DUE"]);
}

#[test]
fn from_completion_counts_from_the_completion_day() {
    check_phone_completion(FC, FC_COPY, "20261204", &["DTSTART", "DUE"]);
}

#[test]
fn count_counts_down() {
    check_phone_completion(
        CT,
        CT_COPY,
        "20270107",
        &["DTSTART", "DUE", "RRULE", "X-2DOAPP-METADATA"],
    );
    let want = parse(&fixture(B, "phone-act/list1", CT)).unwrap();
    assert_eq!(
        todo(&want).prop("RRULE").unwrap().value,
        "FREQ=MONTHLY;COUNT=2"
    );
}

/// Complete `cal` where the series ends: the task itself is completed in place, no copy.
/// Confirmed by session C (`complete/recurrence-profiles/phone-complete/list1`, `C1a` and `UNa`): `RRULE`,
/// due, start and metadata kept, no history copy.
fn check_series_ends(cal: &Calendar, rrule: &str, due: &str) {
    let before = cal.clone();
    let (live, copy) =
        complete_recurring(cal, now(), today(), "0123456789abcdef0123456789abcdef").unwrap();
    assert_eq!(cal, &before);
    assert!(copy.is_none(), "no history copy when the series ends");
    let t = todo(&live);
    let v = |n: &str| t.prop(n).map(|p| p.value.clone());
    assert_eq!(v("STATUS").as_deref(), Some("COMPLETED"));
    assert_eq!(v("PERCENT-COMPLETE").as_deref(), Some("100"));
    assert_eq!(v("COMPLETED"), Some(stamp(now())));
    assert_eq!(v("RRULE").as_deref(), Some(rrule), "RRULE kept");
    assert_eq!(v("DUE").as_deref(), Some(due), "due not moved");
    assert_eq!(v("UID"), todo(&before).prop("UID").map(|p| p.value.clone()));
    // Nothing else changes: same metadata, same start.
    for name in ["X-2DOAPP-METADATA", "DTSTART", "SUMMARY"] {
        assert_eq!(t.prop(name), todo(&before).prop(name), "{name}");
    }
}

#[test]
fn count_at_one_ends_the_series() {
    let s = String::from_utf8(fixture(B, "twydo-reshape/list1", CT))
        .unwrap()
        .replace("COUNT=3", "COUNT=1");
    let mut cal = parse(s.as_bytes()).unwrap();
    set_meta(&mut cal, "RecurrenceEndRepetitions", 1);
    check_series_ends(&cal, "FREQ=MONTHLY;COUNT=1", "20261207");
}

fn un_with_due(due: &str) -> Calendar {
    let s = String::from_utf8(fixture(B, "twydo-create/list1", UN))
        .unwrap()
        .replace("20261207", due);
    parse(s.as_bytes()).unwrap()
}

#[test]
fn until_ends_after_the_date() {
    // Due on the end date: the next (Jul 30) is past it.
    check_series_ends(
        &un_with_due("20270630"),
        "FREQ=MONTHLY;UNTIL=20270630",
        "20270630",
    );
    // Before it, the task advances, and RRULE is kept as it is.
    let cal = un_with_due("20270530");
    let (live, copy) = advance(&cal, now(), UN_COPY);
    let t = todo(&live);
    assert_eq!(t.prop("DUE").unwrap().value, "20270630");
    assert_eq!(
        t.prop("RRULE").unwrap().value,
        "FREQ=MONTHLY;UNTIL=20270630"
    );
    assert_eq!(
        t.prop("X-2DOAPP-METADATA"),
        todo(&cal).prop("X-2DOAPP-METADATA")
    );
    // The copy drops the end as `CT`'s copy does (`RecurrenceEndType` 0), and its
    // `RecurrenceEndDate` with it. Not confirmed: session C's `UN` ended at once (no copy),
    // and no capture yet shows the phone's copy of an "until" series that goes on.
    let m = MetaJson::parse(&todo(&copy).prop("X-2DOAPP-METADATA").unwrap().value).unwrap();
    assert_eq!(m.get_i64("RecurrenceEndType"), Some(0));
    assert_eq!(m.get_i64("RecurrenceEndDate"), None);
    assert!(todo(&copy).prop("RRULE").is_none());
}

#[test]
fn every_kind_completes_with_its_metadata() {
    // A repeat Twydo writes (the codes `set_repeat` gives) completes for every kind.
    let cases = [
        ("FREQ=DAILY", 256, 1, "20261208"),
        ("FREQ=DAILY;INTERVAL=3", 256, 3, "20261210"),
        ("FREQ=WEEKLY", 257, 1, "20261214"),
        ("FREQ=WEEKLY;INTERVAL=2", 257, 2, "20261221"),
        ("FREQ=WEEKLY;BYDAY=MO,TH", 72, 1, "20261210"),
        ("FREQ=WEEKLY;BYDAY=MO,TU,WE,TH,FR", 124, 1, "20261208"),
        // A due off the rule (Mon Dec 7) moves to the rule's next day: 2nd Tue Dec 8.
        ("FREQ=MONTHLY;BYDAY=2TU", 261, 2, "20261208"),
        ("FREQ=MONTHLY;BYDAY=-1FR", 264, 6, "20261225"),
        ("FREQ=YEARLY", 259, 1, "20271207"),
    ];
    for (rule, kind, value, due) in cases {
        let s = String::from_utf8(fixture(B, "twydo-reshape/list1", M31))
            .unwrap()
            .replace("20261231", "20261207")
            .replace("RRULE:FREQ=MONTHLY", &format!("RRULE:{rule}"));
        let mut cal = parse(s.as_bytes()).unwrap();
        set_meta(&mut cal, "RecurrenceType", kind);
        set_meta(&mut cal, "RecurrenceValue", value);
        let (live, copy) = advance(&cal, now(), M31_COPY);
        assert_eq!(todo(&live).prop("DUE").unwrap().value, due, "{rule}");
        assert_eq!(todo(&live).prop("DTSTART").unwrap().value, due, "{rule}");
        assert_eq!(todo(&copy).prop("DUE").unwrap().value, "20261207", "{rule}");
        // The wrong codes are refused.
        set_meta(&mut cal, "RecurrenceType", 258);
        set_meta(&mut cal, "RecurrenceValue", 1);
        let err = complete_recurring(&cal, now(), today(), M31_COPY).unwrap_err();
        assert!(
            unsupported(&err).contains("RecurrenceType"),
            "{rule}: {err:?}"
        );
    }
}

// ---- Session C: Twydo's completion of each `b` twin against the phone's of its `a` twin ----

const C: &str = "complete/recurrence-profiles";

/// A twin pair seeded by Twydo in `00-seed`: the phone completed `a` (`01-phone-complete`),
/// leaving the history copy `a_copy` (none when the series ended).
struct Twin {
    name: &'static str,
    a: &'static str,
    b: &'static str,
    a_copy: Option<&'static str>,
    live_due: &'static str,
}

const TWINS: &[Twin] = &[
    Twin {
        name: "D1",
        a: "49124a81ed184ba5a3534aefa0562edf",
        b: "028468cf600f4c86ae21fa2f95d4ecd5",
        a_copy: Some("505e89478cb641b3a5aade4da8612abc"),
        live_due: "20261208",
    },
    Twin {
        name: "D3",
        a: "66388acfb2ca4f51addeac12e3cda557",
        b: "79fa6a89c59a41d1ab739f8713a09add",
        a_copy: Some("ad70a14151234631a2dea472cb2cf6b8"),
        live_due: "20261210",
    },
    Twin {
        name: "W1",
        a: "b8e9aaed8ac947ccaf63b0adc19ed40f",
        b: "025bac248a7a41079785640ee3aa7ed9",
        a_copy: Some("c90011ca3342437cb46b68f680c3ffc0"),
        live_due: "20261214",
    },
    Twin {
        name: "W2",
        a: "87ba1b9478bb468987cde48fff10396f",
        b: "9a198bf958b049aab2b21ea1da78d28a",
        a_copy: Some("9fd9934d4ba74e9882d3be399a7597d9"),
        live_due: "20261221",
    },
    Twin {
        name: "WD",
        a: "f185e284a0b5440ca955c04fcb82a8b8",
        b: "9f4b28de4b9d4bc895137fa09bb684e3",
        a_copy: Some("361f78d162f849309d3f961170a0c0f5"),
        live_due: "20261210",
    },
    Twin {
        name: "WK",
        a: "03543b2fcd0d4966aeab92b1a1b8de49",
        b: "8de07cc8ffa14dcc84c99e3d5523a9d3",
        a_copy: Some("36b876e2f8c9448997a475959fd767ec"),
        live_due: "20261208",
    },
    Twin {
        name: "N2",
        a: "0c6980e28e1d4b0ea8b1d7ed1edb5d34",
        b: "200243c3e116428e8eb384093bd6d3a4",
        a_copy: Some("5515f69e2ff9486197e3bc2d8eac7b19"),
        live_due: "20270112",
    },
    Twin {
        name: "LF",
        a: "5ba7f6d622684798af5b5653f6e93c76",
        b: "51669367831c4dfdb821d9ae4596dd73",
        a_copy: Some("15f65ba21ff84ef792dbdccc811c031c"),
        live_due: "20270129",
    },
    Twin {
        name: "M31",
        a: "7c5d9635a8f2474bb61fc4a8bbebc74c",
        b: "1cb424ee6131495faec30b2c6427beb1",
        a_copy: Some("4617b532dd6b40fc9f700437232ffcea"),
        live_due: "20270228",
    },
    Twin {
        name: "Y29",
        a: "a8de681d08c44d8dbebdf2bc370b1f67",
        b: "f1558b658fc247349b07f78cf2efcfa0",
        a_copy: Some("68993a9a84694087aa67f84274c1af8a"),
        live_due: "20290228",
    },
    Twin {
        name: "FC",
        a: "167f5dec42cd4562b346cc8b968c6603",
        b: "bbf4f5271e584311a20d756bad8b2448",
        a_copy: Some("b735a627d799456badc2a59049345ee9"),
        live_due: "20261204",
    },
    Twin {
        name: "FS",
        a: "58a9e9a947c24e5c8d5cbf48d340a934",
        b: "18bf7119d60f4187a5fa3ddfe7f29b1b",
        a_copy: Some("7aff4d3d04ae4f7f83e724031d6673e0"),
        live_due: "20261204",
    },
    Twin {
        name: "C1",
        a: "85949c5b1d0343f98d9fa1e3217b3a46",
        b: "37192f1b5e3e47adb5dd371e2c723e37",
        a_copy: None,
        live_due: "20261207",
    },
    Twin {
        name: "UN",
        a: "7e2bab7a104e480aac9354b0bcaf88bf",
        b: "b43659e5f58646f1b81a14eb6e6aacf2",
        a_copy: None,
        live_due: "20261207",
    },
    Twin {
        name: "OR",
        a: "e06f35c27a8b46a39ecbf511efbb35dc",
        b: "d81cd1f904fc45a4a7b83f3925c8ca70",
        a_copy: Some("3dc7801dbe7d4aea8be235ff50ca7cb2"),
        live_due: "20261210",
    },
];

/// `M31a`'s second completion on the phone (`04-phone-m31-again`): Feb 28 -> Mar 28.
const M31A_COPY2: &str = "379987b8da2a468587693054f97688d1";

fn twin(name: &str) -> &'static Twin {
    TWINS.iter().find(|t| t.name == name).unwrap()
}

/// `cal`'s lines made comparable between twins and devices: the `a` UID mapped to the `b`
/// one (UID, RUID), `SUMMARY:<name>a` to `<name>b`, the phone's layout lines left out, the
/// stamps and COMPLETED blanked (Twydo uses one `now`; checked apart), the live task's CREATED
/// (the twins were seeded seconds apart) and the copy's CREATED (the phone gives the copy the
/// time it first received the task) set to `created`, and the metadata line's value set
/// aside: its JSON is compared as data, as the phone re-serialises it in its own key order.
fn twin_lines(cal: &Calendar, t: &Twin, created: &str) -> (Vec<Line>, MetaJson) {
    let mut meta = None;
    let mut out = Vec::new();
    for mut l in without_layout(lines(cal)) {
        l.3 = l.3.replace(t.a, t.b);
        match l.1.as_str() {
            "SUMMARY" if l.3 == format!("{}a", t.name) => l.3 = format!("{}b", t.name),
            "DTSTAMP" | "LAST-MODIFIED" | "COMPLETED" => l.3 = String::from("<stamp>"),
            "CREATED" => l.3 = created.to_string(),
            "X-2DOAPP-METADATA" => {
                meta = MetaJson::parse(&l.3);
                l.3 = String::from("<meta>");
            }
            _ => {}
        }
        out.push(l);
    }
    (sorted(out), meta.expect("2Do metadata"))
}

/// Complete `input` (the `b` twin) at the phone's live stamp of `step`, and compare live and
/// copy with the phone's `a` result there. Returns Twydo's live result.
fn check_twin_step(
    t: &Twin,
    input: &[u8],
    step: &str,
    a_copy: Option<&str>,
    live_due: &str,
) -> Vec<u8> {
    let ctx = format!("{} {step}", t.name);
    let cal = parse(input).unwrap();
    let created = todo(&cal).prop("CREATED").unwrap().value.clone();
    let want_live = parse(&fixture(C, step, t.a)).unwrap();
    let now = dtstamp(&want_live);
    let copy_uid = a_copy.unwrap_or("0123456789abcdef0123456789abcdef");
    let (live, copy) = complete_recurring(&cal, now, now.date_naive(), copy_uid).unwrap();

    let got = parse(&serialize(&live)).unwrap();
    assert_eq!(
        todo(&got).prop("DUE").unwrap().value,
        live_due,
        "{ctx}: due"
    );
    // `twin_lines` sets CREATED aside; the live task keeps its own.
    assert_eq!(
        todo(&got).prop("CREATED").unwrap().value,
        created,
        "{ctx}: live CREATED"
    );
    assert_eq!(
        twin_lines(&got, t, &created),
        twin_lines(&want_live, t, &created),
        "{ctx}: live"
    );
    let completed = todo(&got).prop("COMPLETED").map(|p| p.value.clone());
    let done = todo(&want_live).prop("COMPLETED").is_some();
    assert_eq!(completed, done.then(|| stamp(now)), "{ctx}: live COMPLETED");

    match (a_copy, copy) {
        (None, None) => {}
        (Some(a_copy), Some(copy)) => {
            let want = parse(&fixture(C, step, a_copy)).unwrap();
            let got = parse(&serialize(&copy)).unwrap();
            assert_eq!(
                twin_lines(&got, t, &created),
                twin_lines(&want, t, &created),
                "{ctx}: copy"
            );
            assert_eq!(
                todo(&got).prop("COMPLETED").unwrap().value,
                stamp(now),
                "{ctx}"
            );
        }
        (want, got) => panic!("{ctx}: copy expected {want:?}, got {:?}", got.is_some()),
    }
    serialize(&live)
}

fn check_twin(name: &str) {
    let t = twin(name);
    // The twins were seeded alike: same lines but for the mapped ones.
    let a = parse(&fixture(C, "seed/list1", t.a)).unwrap();
    let input = fixture(C, "seed/list1", t.b);
    let b = parse(&input).unwrap();
    let created = todo(&b).prop("CREATED").unwrap().value.clone();
    assert_eq!(
        twin_lines(&a, t, &created),
        twin_lines(&b, t, &created),
        "{name}: seeds"
    );
    check_twin_step(t, &input, "phone-complete/list1", t.a_copy, t.live_due);
}

#[test]
fn twin_daily_matches_the_phone() {
    check_twin("D1");
}

#[test]
fn twin_every_3_days_matches_the_phone() {
    check_twin("D3");
}

#[test]
fn twin_weekly_matches_the_phone() {
    check_twin("W1");
}

#[test]
fn twin_every_2_weeks_matches_the_phone() {
    check_twin("W2");
}

#[test]
fn twin_mon_thu_matches_the_phone() {
    check_twin("WD");
}

#[test]
fn twin_workdays_matches_the_phone() {
    check_twin("WK");
}

#[test]
fn twin_2nd_tuesday_matches_the_phone() {
    check_twin("N2");
}

#[test]
fn twin_last_friday_matches_the_phone() {
    check_twin("LF");
}

#[test]
fn twin_yearly_on_29_feb_matches_the_phone() {
    check_twin("Y29");
}

#[test]
fn twin_from_completion_matches_the_phone() {
    check_twin("FC");
}

/// From completion with a start date (Dec 20) later than the completion day (Nov 4): the
/// phone counts from the completion day all the same (due Dec 7 -> Dec 4), and moves the start
/// by as many days as the due (Dec 20 -> Dec 17).
#[test]
fn twin_from_completion_with_a_later_start_matches_the_phone() {
    check_twin("FS");
}

#[test]
fn twin_count_last_occurrence_matches_the_phone() {
    check_twin("C1");
}

#[test]
fn twin_until_last_occurrence_matches_the_phone() {
    check_twin("UN");
}

#[test]
fn twin_due_off_its_rule_matches_the_phone() {
    check_twin("OR");
}

/// Monthly on the 31st, completed twice: Jan 31 -> Feb 28 (`01`), then Feb 28 -> Mar 28
/// (`04-phone-m31-again`): 2Do keeps no memory of the 31st.
#[test]
fn twin_monthly_on_the_31st_matches_the_phone_twice() {
    let t = twin("M31");
    let input = fixture(C, "seed/list1", t.b);
    let once = check_twin_step(t, &input, "phone-complete/list1", t.a_copy, "20270228");
    check_twin_step(
        t,
        &once,
        "phone-m31-again/list1",
        Some(M31A_COPY2),
        "20270328",
    );
}

/// 2Do's own code for "last" in the Nth-weekday class is `RecurrenceValue` 6 (the phone
/// rewrote `LFa`'s -1, what Twydo wrote before session C, to 6 when it completed it; session
/// A's `R09` trace shows 6 too). Twydo completes such a task, from the phone's result: Jan 29
/// -> Feb 26 (2027). Files Twydo wrote with -1 still complete (`twin_last_friday_*`), and the
/// completion writes 6.
#[test]
fn last_weekday_with_the_phones_code_completes() {
    let t = twin("LF");
    let cal = parse(&fixture(C, "phone-complete/list1", t.a)).unwrap();
    let m = MetaJson::parse(&todo(&cal).prop("X-2DOAPP-METADATA").unwrap().value).unwrap();
    assert_eq!(m.get_i64("RecurrenceValue"), Some(6));
    let (live, _) = advance(&cal, now(), "0123456789abcdef0123456789abcdef");
    assert_eq!(todo(&live).prop("DUE").unwrap().value, "20270226");
    let m = MetaJson::parse(&todo(&live).prop("X-2DOAPP-METADATA").unwrap().value).unwrap();
    assert_eq!(m.get_i64("RecurrenceValue"), Some(6));
    // Any other ordinal code is still refused for a last-weekday rule.
    let mut odd = cal.clone();
    set_meta(&mut odd, "RecurrenceValue", 7);
    let err = complete_recurring(&odd, now(), today(), "0123456789abcdef0123456789abcdef");
    assert!(unsupported(&err.unwrap_err()).contains("RecurrenceValue"));
}

/// JSON `RecurrenceEndDate` (2Do writes noon UTC of the end day: `UNa`/`UNb` 1797768000 =
/// 2026-12-20 12:00 UTC for `UNTIL=20261220`) must name the RRULE's UNTIL day.
#[test]
fn until_must_match_the_json_end_date() {
    let t = twin("UN");
    let seed = parse(&fixture(C, "seed/list1", t.b)).unwrap();
    let copy = "0123456789abcdef0123456789abcdef";
    // Another time on the same UTC day is the same end.
    let mut same_day = seed.clone();
    set_meta(&mut same_day, "RecurrenceEndDate", 1_797_724_800);
    complete_recurring(&same_day, now(), today(), copy).unwrap();
    // A day later (2026-12-21 12:00 UTC), or none at all, is refused.
    let mut other = seed.clone();
    set_meta(&mut other, "RecurrenceEndDate", 1_797_854_400);
    let mut missing = seed.clone();
    {
        let t = missing.root.children_named_mut("VTODO").next().unwrap();
        let p = t.prop_mut("X-2DOAPP-METADATA").unwrap();
        let mut m = MetaJson::parse(&p.value).unwrap();
        m.remove("RecurrenceEndDate");
        p.set_value(&m.encode());
    }
    for (name, cal) in [("other day", other), ("missing", missing)] {
        let err = complete_recurring(&cal, now(), today(), copy).unwrap_err();
        assert!(
            unsupported(&err).contains("RecurrenceEndDate"),
            "{name}: {err:?}"
        );
    }
}

// Native phone round trips; see the capture log's regression-test map.
mod recurrence_phone_captures {
    use crate::common::recurrence::*;
    use crate::common::{completed, dtstamp, fixture, todo};
    use std::collections::BTreeMap;
    use twydo_core::edit;
    use twydo_core::ical::Property;
    use twydo_core::model::meta_edit::MetaJson;

    #[test]
    fn until_continuation_inclusive_boundary_end_reopen_and_recompletion_match_phone() {
        for uid in [U1, U2] {
            let mut input = cal(SEED, uid);
            for (from, to) in [
                (SEED, SET),
                (SET, ADVANCE),
                (ADVANCE, END),
                (REOPEN, REMOVE),
            ] {
                if from == REOPEN {
                    let want = cal(REOPEN, uid);
                    let now = dtstamp(&want);
                    edit::reopen_ended(&mut input, now).unwrap();
                    same("ended until reopen", &input, &want, &BTreeMap::new());
                    stamped(&input, now);
                }
                let before_files = step_files(from);
                let after_files = step_files(to);
                let copies: Vec<_> = after_files
                    .iter()
                    .filter(|(id, c)| {
                        !before_files.contains_key(*id)
                            && todo(c).prop("SUMMARY").unwrap().value
                                == todo(&input).prop("SUMMARY").unwrap().value
                    })
                    .collect();
                let want = cal(to, uid);
                let now = copies
                    .first()
                    .map_or_else(|| completed(&want), |(_, c)| completed(c));
                let copy_uid = copies
                    .first()
                    .map_or("0123456789abcdef0123456789abcdef", |(id, _)| id.as_str());
                let (live, copy) =
                    edit::complete_recurring(&input, now, now.date_naive(), copy_uid).unwrap();
                same(&format!("{uid} {to} live"), &live, &want, &BTreeMap::new());
                stamped(&live, now);
                preserved_created(&input, &live);
                match (copies.first(), copy) {
                    (Some((_, want)), Some(got)) => {
                        same("until history", &got, want, &BTreeMap::new());
                        stamped(&got, now);
                        preserved_created(&input, &got);
                    }
                    (None, None) => {}
                    _ => panic!("wrong history-copy count for {uid} {to}"),
                }
                input = live;
            }
        }
    }

    #[test]
    fn reopening_until_history_does_not_reopen_the_ended_original() {
        for (uid, history_uid) in [
            (U1, "7435cbd64d9443888f9eb8ebc84518f4"),
            (U2, "84df3db1133a47c583278e7ec8c07bcc"),
        ] {
            let before = cal(REMOVE, history_uid);
            let want = cal(HISTORY, history_uid);
            let mut got = before.clone();
            edit::reopen_one_time(&mut got, dtstamp(&want)).unwrap();
            same("history reopen", &got, &want, &BTreeMap::new());
            assert_eq!(
                fixture(SCENARIO, REMOVE, uid),
                fixture(SCENARIO, HISTORY, uid)
            );
        }
    }

    #[test]
    fn ended_until_reopen_refuses_uncaptured_or_inconsistent_shapes_atomically() {
        for case in [
            "count",
            "interval",
            "native-start",
            "metadata-start",
            "yearly",
            "open",
            "not-final",
            "timed",
            "parent",
            "metadata-parent",
            "wrong-end",
            "duplicate-rule",
        ] {
            let mut input = cal(END, U1);
            let t = input.root.children_named_mut("VTODO").next().unwrap();
            match case {
                "interval" => t
                    .prop_mut("RRULE")
                    .unwrap()
                    .set_value("FREQ=DAILY;INTERVAL=2;UNTIL=20261120"),
                "native-start" => t.prop_mut("DTSTART").unwrap().set_value("20261119"),
                "count" => t.prop_mut("RRULE").unwrap().set_value("FREQ=DAILY;COUNT=1"),
                "yearly" => t
                    .prop_mut("RRULE")
                    .unwrap()
                    .set_value("FREQ=YEARLY;UNTIL=20261120"),
                "open" => t.prop_mut("STATUS").unwrap().set_value("NEEDS-ACTION"),
                "not-final" => t.prop_mut("DUE").unwrap().set_value("20261119"),
                "timed" => {
                    t.prop_mut("DUE").unwrap().set_params(Vec::new());
                    t.prop_mut("DUE").unwrap().set_value("20261120T090000");
                }
                "parent" => t.insert_prop(
                    Property::new("RELATED-TO", Vec::new(), "some-parent"),
                    Some("UID"),
                ),
                "duplicate-rule" => t.insert_prop(
                    Property::new("RRULE", Vec::new(), "FREQ=DAILY;UNTIL=20261120"),
                    Some("DUE"),
                ),
                _ => {
                    let p = t.prop_mut("X-2DOAPP-METADATA").unwrap();
                    let mut m = MetaJson::parse(&p.value).unwrap();
                    match case {
                        "metadata-start" => m.set_i64("StartDate", 1_795_132_800),
                        "metadata-parent" => m.set_str("parentuid", "some-parent"),
                        "wrong-end" => m.set_i64("RecurrenceEndDate", 1_795_262_400),
                        _ => unreachable!(),
                    }
                    p.set_value(&m.encode());
                }
            }
            let before = input.clone();
            let now = dtstamp(&input);
            assert!(edit::reopen_ended(&mut input, now).is_err(), "{case}");
            assert_eq!(input, before, "{case}: no partial edit");
        }
    }
}

#[test]
fn edited_from_completion_tasks_advance_and_copy_history_like_phone() {
    use common::recurrence::{preserved_created, same};
    use std::collections::BTreeMap;
    use twydo_core::edit::{Change, apply_changes};
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/set-due/from-completion");
    for (case, from, to, clear_start, expected_due) in [
        (
            "interval-p",
            "phone-first-actions/list1",
            "phone-start-and-completions/list1",
            false,
            "20270104",
        ),
        (
            "offset-p",
            "phone-first-actions/list1",
            "phone-start-and-completions/list1",
            false,
            "20261204",
        ),
        (
            "fields-p",
            "phone-start-changed/list1",
            "phone-fields-completed/list1",
            true,
            "20261204",
        ),
        (
            "interval-t",
            "twydo-weekly-and-removal/list1",
            "phone-weekly-removal-and-completions/list1",
            false,
            "20270104",
        ),
        (
            "offset-t",
            "twydo-weekly-and-removal/list1",
            "phone-weekly-removal-and-completions/list1",
            false,
            "20261204",
        ),
    ] {
        let uid = format!("twydo-p8-rfra-{case}");
        let mut input = parse(&fixture("set-due/from-completion", from, &uid)).unwrap();
        let want = parse(&fixture("set-due/from-completion", to, &uid)).unwrap();
        let history = std::fs::read_dir(root.join(to))
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| p.extension().is_some_and(|e| e == "ics"))
            .map(|p| parse(&std::fs::read(p).unwrap()).unwrap())
            .find(|c| {
                todo(c)
                    .prop("STATUS")
                    .is_some_and(|p| p.value == "COMPLETED")
                    && todo(c).prop("SUMMARY") == todo(&want).prop("SUMMARY")
            })
            .unwrap();
        let completed = todo(&history).prop("COMPLETED").unwrap();
        let now = chrono::NaiveDateTime::parse_from_str(&completed.value, "%Y%m%dT%H%M%SZ")
            .unwrap()
            .and_utc();
        if clear_start {
            apply_changes(&mut input, &[Change::Start(None)], now).unwrap();
            let meta =
                MetaJson::parse(&todo(&history).prop("X-2DOAPP-METADATA").unwrap().value).unwrap();
            assert_eq!(
                meta.get_i64("StartDate"),
                None,
                "history records cleared start"
            );
        }
        let copy_uid = &todo(&history).prop("UID").unwrap().value;
        let (live, copy) = complete_recurring(&input, now, now.date_naive(), copy_uid).unwrap();
        assert_eq!(todo(&live).prop("DUE").unwrap().value, expected_due);
        preserved_created(&input, &live);
        same(case, &live, &want, &BTreeMap::new());
        same(case, &copy.unwrap(), &history, &BTreeMap::new());
    }
}

#[test]
fn edited_from_completion_live_and_history_match_phone_after_followup_note_exports_advance() {
    use common::recurrence::{preserved_created, same};
    use std::collections::BTreeMap;
    use twydo_core::edit::{Change, apply_changes};
    let uid = "twydo-p8-rfra-fields-t";
    let before = parse(&fixture(
        "set-due/from-completion",
        "twydo-weekly-due-anchor/list1",
        uid,
    ))
    .unwrap();
    let want = parse(&fixture(
        "set-due/from-completion",
        "phone-fields-live-note/list1",
        uid,
    ))
    .unwrap();
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/set-due/from-completion/phone-fields-live-note/list1");
    let history = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "ics"))
        .map(|p| parse(&std::fs::read(p).unwrap()).unwrap())
        .find(|c| {
            todo(c)
                .prop("STATUS")
                .is_some_and(|p| p.value == "COMPLETED")
        })
        .unwrap();
    let now = common::completed(&history);
    let copy_uid = &todo(&history).prop("UID").unwrap().value;
    let (mut live, copy) = complete_recurring(&before, now, now.date_naive(), copy_uid).unwrap();
    assert_eq!(todo(&history).prop("DUE").unwrap().value, "20261210");
    assert_eq!(todo(&live).prop("DUE").unwrap().value, "20261204");
    same(
        "clean fields history",
        &copy.unwrap(),
        &history,
        &BTreeMap::new(),
    );
    // The phone displayed December 4 immediately, but the advanced live resource
    // reached the server only with this later note save; do not treat 360 as final.
    apply_changes(
        &mut live,
        &[Change::Description(Some("RFRA live check".into()))],
        dtstamp(&want),
    )
    .unwrap();
    preserved_created(&before, &live);
    same(
        "clean fields live after note",
        &live,
        &want,
        &BTreeMap::new(),
    );
}

#[test]
fn converted_checklist_history_gets_new_parent_identity_while_live_keeps_its_own() {
    use common::recurrence::same;
    use std::collections::BTreeMap;
    const CHECKLIST_B: &str = "complete/checklist-reset";
    const CHECKLIST_B_UID: &str = "twydo-p8-c29-b";
    const COPY: &str = "c73764e2f37140829c3f36d495afbc80";
    let input = parse(&fixture(
        CHECKLIST_B,
        "phone-delete-items/list1",
        CHECKLIST_B_UID,
    ))
    .unwrap();
    let want = parse(&fixture(CHECKLIST_B, "phone-family-complete/list1", COPY)).unwrap();
    let at = common::completed(&want);
    let (live, copy) = complete_recurring(&input, at, at.date_naive(), COPY).unwrap();
    let copy = copy.unwrap();
    same(
        "converted checklist history identity",
        &copy,
        &want,
        &BTreeMap::new(),
    );
    let after = parse(&fixture(
        CHECKLIST_B,
        "phone-family-complete/list1",
        CHECKLIST_B_UID,
    ))
    .unwrap();
    same(
        "converted checklist live identity",
        &live,
        &after,
        &BTreeMap::new(),
    );
    assert_eq!(json_uid(&live), json_uid(&input));
    assert_eq!(json_uid(&copy).as_deref(), Some(COPY));
}

#[test]
fn history_task_capability_preserves_schedule_and_series() {
    for schedule in [
        "DUE;VALUE=DATE:20261110\r\n",
        "DTSTART:20261110T090000\r\nDUE:20261110T100000\r\nBEGIN:VALARM\r\nACTION:DISPLAY\r\nTRIGGER;RELATED=END:-PT15M\r\nDESCRIPTION:Synthetic\r\nEND:VALARM\r\n",
        "DTSTART:20261110T090000Z\r\nDUE:20261110T100000Z\r\nBEGIN:VALARM\r\nACTION:DISPLAY\r\nTRIGGER;VALUE=DATE-TIME:20261110T090000Z\r\nDESCRIPTION:Synthetic\r\nEND:VALARM\r\n",
    ] {
        let input = fixture(L1, "complete/list1", E_COPY);
        let mut cal = parse(&input).unwrap();
        let component = cal
            .root
            .children
            .iter_mut()
            .find(|c| c.name == "VTODO")
            .unwrap();
        component
            .props
            .retain(|p| p.name != "DUE" && p.name != "DTSTART");
        let input = String::from_utf8(serialize(&cal))
            .unwrap()
            .replace("END:VTODO", &format!("{schedule}END:VTODO"));
        let mut cal = parse(input.as_bytes()).unwrap();
        let original = lines(&cal);
        reopen_one_time(&mut cal, now()).unwrap();
        let preserved = |ls: Vec<Line>| {
            sorted(
                ls.into_iter()
                    .filter(|l| {
                        !is_stamp(&l.1)
                            && !["STATUS", "PERCENT-COMPLETE", "COMPLETED"].contains(&l.1.as_str())
                    })
                    .collect(),
            )
        };
        assert_eq!(preserved(lines(&cal)), preserved(original));
        assert_eq!(todo(&cal).prop("STATUS").unwrap().value, "NEEDS-ACTION");
    }
}

/// Weekly S7 (due 18:00) and S8 (date-only due), both starting 23 Nov 09:00, completed on the
/// phone: the live start moves 7 days and keeps 09:00, the copy keeps the old start
/// (`set-start/phone-encodings`).
#[test]
fn completes_weekly_timed_start_like_phone() {
    const CASE: &str = "set-start/phone-encodings";
    for (uid, copy, due) in [
        (
            "b42a79b674184d66bded898223236ed1",
            "7f6b3ab4dbd746ba89be0c514960767c",
            "20261130T180000",
        ),
        (
            "d3afe2df1f4b47848edec337dc134f7a",
            "77b660b62ac94910a4acd4070e50ad26",
            "20261130",
        ),
    ] {
        check_copy_and_advance(
            CASE,
            "phone-a-batch1/list1",
            "phone-a-batch2/list1",
            uid,
            copy,
            due,
            &["DTSTART", "DUE", "X-2DOAPP-METADATA"],
        );
    }
}

#[test]
fn yearly_after_done_completion_advances_from_today() {
    let text = String::from_utf8(fixture("complete/yearly-calendar", "create/list1", YEARLY))
        .unwrap()
        .replace("20261115", "20261210");
    let mut cal = parse(text.as_bytes()).unwrap();
    set_meta(&mut cal, "RecurrenceFrom", 2);
    let done = DateTime::parse_from_rfc3339("2026-12-05T15:00:00Z")
        .unwrap()
        .with_timezone(&Utc);
    let (live, copy) = complete_recurring(&cal, done, done.date_naive(), YEARLY_COPY).unwrap();
    assert_eq!(todo(&live).prop("DUE").unwrap().value, "20271205");
    assert_eq!(todo(&live).prop("STATUS").unwrap().value, "NEEDS-ACTION");
    let copy = copy.expect("one history copy");
    assert_eq!(todo(&copy).prop("UID").unwrap().value, YEARLY_COPY);
    assert_eq!(todo(&copy).prop("STATUS").unwrap().value, "COMPLETED");
}

/// The parent of a started recurring checklist: a plain monthly or an every-3-months after-done
/// rule, due 2026-12-10, started 2026-12-07 through the start edit.
fn started_checklist(rrule: &str, from_completion: bool) -> Calendar {
    const CHECKLIST: &str = "61ed74be3ba34212ab7476b698de1263";
    let mut cal = parse(&fixture(
        "complete/checklist-and-until",
        "first-phone-actions/list1",
        CHECKLIST,
    ))
    .unwrap();
    let rule = parse_rrule(rrule).unwrap();
    set_meta(&mut cal, "RecurrenceValue", i64::from(rule.interval));
    set_meta(
        &mut cal,
        "RecurrenceFrom",
        if from_completion { 2 } else { 1 },
    );
    let todo = cal
        .root
        .children
        .iter_mut()
        .find(|c| c.name == "VTODO")
        .unwrap();
    todo.prop_mut("RRULE").unwrap().set_value(rrule);
    apply_changes(
        &mut cal,
        &[Change::Start(Some(Due::Date(date(2026, 12, 7))))],
        now(),
    )
    .unwrap();
    cal
}

#[test]
fn checklist_start_moves_with_its_due_on_completion() {
    let completed = Utc.with_ymd_and_hms(2026, 12, 5, 9, 0, 0).unwrap();
    for (rrule, from_completion, due, start) in [
        ("FREQ=MONTHLY", false, "20270110", 1_799_280_000),
        ("FREQ=MONTHLY;INTERVAL=3", true, "20270305", 1_803_945_600),
    ] {
        let input = started_checklist(rrule, from_completion);
        assert_eq!(
            json_i64(&input, "StartDate"),
            Some(1_796_601_600),
            "{rrule}: the start edit wrote 2026-12-07"
        );
        let (live, copy) =
            complete_recurring(&input, completed, completed.date_naive(), "synthetic-copy")
                .unwrap();
        assert_eq!(todo(&live).prop("DUE").unwrap().value, due, "{rrule}: due");
        assert_eq!(json_i64(&live, "StartDate"), Some(start), "{rrule}: start");
        let copy = copy.unwrap();
        assert_eq!(
            json_i64(&copy, "StartDate"),
            Some(1_796_601_600),
            "{rrule}: the history copy keeps the old start"
        );
        assert_eq!(todo(&copy).prop("DUE").unwrap().value, "20261210");
    }
}

/// An after-done completion can move the due backwards (here 2027-12-10 to 2027-03-02, three
/// months from 2026-12-02). A start of 1970-01-02 would move before the epoch, which 2Do's
/// `StartDate` cannot hold (it reads back as no start): the completion is refused whole.
#[test]
fn checklist_start_shifted_before_the_epoch_is_refused() {
    let completed = Utc.with_ymd_and_hms(2026, 12, 2, 9, 0, 0).unwrap();
    let mut input = started_checklist("FREQ=MONTHLY;INTERVAL=3", true);
    {
        let todo = input
            .root
            .children
            .iter_mut()
            .find(|c| c.name == "VTODO")
            .unwrap();
        todo.prop_mut("DUE").unwrap().set_value("20271210");
        todo.prop_mut("DTSTART").unwrap().set_value("20271210");
    }
    apply_changes(
        &mut input,
        &[Change::Start(Some(Due::Date(date(1970, 1, 2))))],
        now(),
    )
    .unwrap();
    assert_eq!(json_i64(&input, "StartDate"), Some(86_400));
    let err = complete_recurring(&input, completed, completed.date_naive(), "synthetic-copy")
        .unwrap_err();
    assert!(err.to_string().contains("1970-01-01"), "{err}");
    // The same checklist started a year later moves its start and completes.
    let mut later = input.clone();
    apply_changes(
        &mut later,
        &[Change::Start(Some(Due::Date(date(1971, 1, 2))))],
        now(),
    )
    .unwrap();
    assert!(
        complete_recurring(&later, completed, completed.date_naive(), "synthetic-copy").is_ok()
    );
}

fn json_i64(cal: &Calendar, key: &str) -> Option<i64> {
    let raw = todo(cal).prop("X-2DOAPP-METADATA")?.value.clone();
    MetaJson::parse(&raw)?.get_i64(key)
}

/// The monthly fixture as a recurring task of `task_type` (1 checklist, 2 project) due
/// 2026-12-10, with `rrule` and its end metadata (`end_type` 2 count, 1 until).
fn ending_series(rrule: &str, task_type: i64, end: &[(&str, i64)]) -> Calendar {
    let mut cal = monthly_with(|s| {
        s.replace("RRULE:FREQ=MONTHLY", &format!("RRULE:{rrule}"))
            .replace("20261110", "20261210")
    });
    set_meta(&mut cal, "TaskType", task_type);
    for (k, v) in end {
        set_meta(&mut cal, k, *v);
    }
    cal
}

#[test]
fn count_checklist_completes_then_ends_in_place() {
    let first = ending_series(
        "FREQ=MONTHLY;COUNT=2",
        1,
        &[("RecurrenceEndType", 2), ("RecurrenceEndRepetitions", 2)],
    );
    let (live, copy) =
        complete_recurring(&first, now(), now().date_naive(), "synthetic-copy").unwrap();
    let copy = copy.expect("the first completion leaves a history copy");
    assert_eq!(todo(&live).prop("DUE").unwrap().value, "20270110");
    assert_eq!(
        todo(&live).prop("RRULE").unwrap().value,
        "FREQ=MONTHLY;COUNT=1"
    );
    assert_eq!(todo(&live).prop("STATUS").unwrap().value, "NEEDS-ACTION");
    assert_eq!(todo(&copy).prop("DUE").unwrap().value, "20261210");
    assert_eq!(todo(&copy).prop("STATUS").unwrap().value, "COMPLETED");

    let (ended, copy) =
        complete_recurring(&live, now(), now().date_naive(), "synthetic-copy-2").unwrap();
    assert!(copy.is_none(), "the last occurrence leaves no history copy");
    assert_eq!(todo(&ended).prop("STATUS").unwrap().value, "COMPLETED");
    assert_eq!(todo(&ended).prop("DUE").unwrap().value, "20270110");
    assert_eq!(
        todo(&ended).prop("RRULE").unwrap().value,
        "FREQ=MONTHLY;COUNT=1"
    );
}

#[test]
fn ending_project_completes_in_place() {
    for (name, rrule, end) in [
        (
            "count",
            "FREQ=MONTHLY;COUNT=1",
            vec![("RecurrenceEndType", 2), ("RecurrenceEndRepetitions", 1)],
        ),
        (
            "until",
            "FREQ=MONTHLY;UNTIL=20261220",
            vec![
                ("RecurrenceEndType", 1),
                ("RecurrenceEndDate", 1_797_768_000),
            ],
        ),
    ] {
        let input = ending_series(rrule, 2, &end);
        let (ended, copy) =
            complete_recurring(&input, now(), now().date_naive(), "synthetic-copy").unwrap();
        assert!(copy.is_none(), "{name}: no history copy");
        assert_eq!(
            todo(&ended).prop("STATUS").unwrap().value,
            "COMPLETED",
            "{name}"
        );
        assert_eq!(
            todo(&ended).prop("DUE").unwrap().value,
            "20261210",
            "{name}"
        );
        assert_eq!(todo(&ended).prop("RRULE").unwrap().value, rrule, "{name}");
    }
}
