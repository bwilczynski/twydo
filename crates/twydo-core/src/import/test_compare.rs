//! Comparing the legacy and the new semantics of an imported account. Synthetic content and
//! fixtures only; each test pins its own `now`.

use crate as twydo_core;

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use super::fixture_support::{fixture, new_config, old_config, snapshot_from, synthetic};
use super::legacy;
use chrono::{DateTime, Duration, TimeZone, Utc};
use twydo_core::config::Config;
use twydo_core::import::classify::{Classified, classify};
use twydo_core::import::compare::{
    Allowed, Difference, Field, NotRun, compare, keys_of, new_snapshot,
};
use twydo_core::import::convert::{Change, ConvertedTask, convert};
use twydo_core::import::snapshot::SourceSnapshot;
use twydo_core::remind::{Settings, timed};
use twydo_core::views::Snapshot;

struct Report {
    c: Classified,
    new: Snapshot,
    diffs: Vec<Difference>,
    not_run: Vec<NotRun>,
}

fn utc(y: i32, mo: u32, d: u32, h: u32, mi: u32) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(y, mo, d, h, mi, 0).unwrap()
}

fn cfg(ids: &[&str]) -> Config {
    let mut c = new_config();
    for id in ids {
        c.lists.insert(id.to_string(), Default::default());
    }
    c
}

/// Snapshots, classifies, converts and compares the lists, after `tamper` changed the
/// converted tasks.
fn run_lists(
    lists: &[(&str, &Path)],
    now: DateTime<Utc>,
    tamper: &dyn Fn(&mut Vec<ConvertedTask>),
) -> Report {
    let dir = snapshot_from(lists);
    let (snap, _) = SourceSnapshot::load(dir.path()).unwrap();
    let ids: Vec<&str> = lists.iter().map(|(n, _)| *n).collect();
    let old_cfg = old_config(&ids);
    let c = classify(&snap, dir.path(), &old_cfg).unwrap();
    let mut out = convert(&c, &snap, dir.path(), old_cfg.tz()).unwrap();
    tamper(&mut out);
    let scratch = tempfile::tempdir().unwrap();
    let mut new_cfg = cfg(&ids);
    new_cfg.storage.format = twydo_core::config::StorageFormat::New;
    let new = new_snapshot(&c, &out, &snap, dir.path(), &new_cfg, scratch.path()).unwrap();
    let keys = keys_of(&c);
    let s = Settings::from_config(&old_cfg);
    let (diffs, not_run) = compare(&c.legacy, &new, &out, &keys, now, &s);
    Report {
        c,
        new,
        diffs,
        not_run,
    }
}

fn run_items(
    items: &[(&str, &str, Vec<u8>)],
    now: DateTime<Utc>,
    tamper: &dyn Fn(&mut Vec<ConvertedTask>),
) -> Report {
    let mut lists: BTreeMap<&str, Vec<(&str, &Vec<u8>)>> = BTreeMap::new();
    for (l, f, b) in items {
        lists.entry(l).or_default().push((f, b));
    }
    let tmps: Vec<(&str, tempfile::TempDir)> = lists
        .iter()
        .map(|(l, files)| {
            let t = tempfile::tempdir().unwrap();
            for (f, b) in files {
                fs::write(t.path().join(f), b).unwrap();
            }
            (*l, t)
        })
        .collect();
    let pairs: Vec<(&str, &Path)> = tmps.iter().map(|(l, t)| (*l, t.path())).collect();
    run_lists(&pairs, now, tamper)
}

fn state_lists(state: &Path) -> Vec<(String, PathBuf)> {
    let mut lists = Vec::new();
    for l in fs::read_dir(state).unwrap() {
        let p = l.unwrap().path();
        if p.is_dir() {
            lists.push((p.file_name().unwrap().to_string_lossy().into_owned(), p));
        }
    }
    lists.sort();
    lists
}

fn run_state(state: &Path, now: DateTime<Utc>) -> Report {
    let lists = state_lists(state);
    let pairs: Vec<(&str, &Path)> = lists
        .iter()
        .map(|(n, p)| (n.as_str(), p.as_path()))
        .collect();
    run_lists(&pairs, now, &|_| {})
}

fn unexpected(r: &Report) -> Vec<&Difference> {
    r.diffs.iter().filter(|d| d.allowed.is_none()).collect()
}

fn named<'a>(r: &'a Report, title: &str) -> &'a legacy::Task {
    r.c.legacy
        .tasks
        .iter()
        .find(|t| t.summary == title)
        .unwrap_or_else(|| panic!("no task {title}"))
}

fn legacy_instants(snap: &legacy::Snapshot, uid: &str) -> Vec<DateTime<Utc>> {
    let i = snap.find(uid).unwrap();
    legacy::timed(&snap.tasks[i], snap.tz())
        .into_iter()
        .map(|t| t.at)
        .collect()
}

fn instants(snap: &Snapshot, uid: &str) -> Vec<DateTime<Utc>> {
    let t = &snap.tasks[snap.find(uid).unwrap()];
    timed(t, snap.tz()).into_iter().map(|x| x.at).collect()
}

fn with_alarms(uid: &str, lines: &[&str], alarms: &[&[&str]]) -> Vec<u8> {
    let mut s = format!(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//t//t//EN\r\nBEGIN:VTODO\r\nUID:{uid}\r\n\
         SUMMARY:{uid}\r\n"
    );
    for l in lines {
        s.push_str(l);
        s.push_str("\r\n");
    }
    for a in alarms {
        s.push_str("BEGIN:VALARM\r\n");
        for l in *a {
            s.push_str(l);
            s.push_str("\r\n");
        }
        s.push_str("END:VALARM\r\n");
    }
    s.push_str("END:VTODO\r\nEND:VCALENDAR\r\n");
    s.into_bytes()
}

fn show(diffs: &[&Difference]) -> String {
    diffs
        .iter()
        .map(|d| format!("{} {} {:?}: {} -> {}", d.key, d.uid, d.field, d.old, d.new))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Every state directory (a directory of list folders) under `fixtures/<case>/<case>/`.
fn states(op: &str) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for case in fs::read_dir(fixture(op)).unwrap() {
        let case = case.unwrap().path();
        if !case.is_dir() {
            continue;
        }
        for state in fs::read_dir(&case).unwrap() {
            let state = state.unwrap().path();
            let has_ics = state.is_dir()
                && state_lists(&state).iter().any(|(_, l)| {
                    fs::read_dir(l)
                        .unwrap()
                        .any(|e| e.unwrap().path().extension().is_some_and(|x| x == "ics"))
                });
            if has_ics {
                out.push(state);
            }
        }
    }
    out.sort();
    out
}

/// The earliest due of the state's tasks.
fn first_due(r: &Report) -> DateTime<Utc> {
    let tz = r.c.legacy.tz();
    r.c.legacy
        .tasks
        .iter()
        .filter_map(|t| t.due.as_ref())
        .map(|d| match d.resolve(tz).0 {
            twydo_core::ical::value::Resolved::Date(d) => tz
                .from_local_datetime(&d.and_hms_opt(0, 0, 0).unwrap())
                .earliest()
                .unwrap()
                .with_timezone(&Utc),
            twydo_core::ical::value::Resolved::Instant(t) => t.with_timezone(&Utc),
        })
        .min()
        .unwrap_or_else(|| utc(2026, 11, 1, 0, 0))
}

/// The unexpected differences of every state of the complete and set-alert fixtures, with
/// `now` a day before the state's first due, and how many deliveries were compared.
fn sweep(skip: &dyn Fn(&Difference) -> bool) -> (Vec<String>, usize) {
    let mut compared = 0;
    let mut bad = Vec::new();
    for op in ["complete", "set-alert"] {
        for state in states(op) {
            // The first pass finds the state's first due; the comparison pins `now` a day before.
            let probe = run_state(&state, utc(2026, 11, 1, 0, 0));
            let now = first_due(&probe) - Duration::days(1);
            let r = run_state(&state, now);
            let (mut any, mut in_window) = (0, 0);
            let (from, to) = (now - Duration::hours(24), now + Duration::days(730));
            for t in &r.c.legacy.tasks {
                let i = r.c.legacy.find(&t.uid).unwrap();
                if legacy::eligible(&r.c.legacy, i) {
                    let tz = r.c.legacy.tz();
                    for x in legacy::timed(t, tz) {
                        any += 1;
                        in_window += usize::from(x.at >= from && x.at <= to);
                    }
                }
            }
            assert!(
                any == 0 || in_window > 0,
                "{}: timed tasks but nothing in the window",
                state.display()
            );
            compared += in_window;
            let u: Vec<&Difference> = unexpected(&r).into_iter().filter(|d| !skip(d)).collect();
            if !u.is_empty() {
                bad.push(format!("{}:\n{}", state.display(), show(&u)));
            }
        }
    }
    (bad, compared)
}

/// The sweep over every fixture state: no unexpected difference anywhere.
#[test]
fn identical_semantics_give_no_unexpected_difference() {
    let (bad, compared) = sweep(&|_| false);
    assert!(compared > 0, "no delivery was compared");
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

#[test]
fn dated_subtasks_follow_their_repeating_parent_as_allowed() {
    for state in [
        "complete/mixed-families/seed",
        "complete/family-lifecycle/create",
    ] {
        let r = run_state(&fixture(state), utc(2026, 12, 1, 0, 0));
        assert!(
            r.diffs
                .iter()
                .any(|d| d.allowed == Some(Allowed::MemberStep)
                    && matches!(
                        d.field,
                        Field::Projection {
                            what: "subtask due",
                            ..
                        }
                    )),
            "{state}: {}",
            show(&r.diffs.iter().collect::<Vec<_>>())
        );
        assert!(unexpected(&r).is_empty(), "{}", show(&unexpected(&r)));
    }
}

#[test]
fn a_subtask_shifted_by_another_step_is_not_allowed() {
    let r_uid = "6b96e35c7223412a9978f6a630477f4e";
    let tamper = |out: &mut Vec<ConvertedTask>| {
        let t = out.iter_mut().find(|t| t.uid == r_uid).unwrap();
        let text = String::from_utf8(t.bytes.clone()).unwrap();
        assert!(text.contains("DUE;VALUE=DATE:20261208"), "{text}");
        // Not the parent's step: the repeat of the subtask itself moves it on one day.
        t.bytes = text
            .replace("DUE;VALUE=DATE:20261208", "DUE;VALUE=DATE:20261209")
            .into_bytes();
    };
    let state = fixture("complete/mixed-families/seed");
    let lists = state_lists(&state);
    let pairs: Vec<(&str, &Path)> = lists
        .iter()
        .map(|(n, p)| (n.as_str(), p.as_path()))
        .collect();
    let r = run_lists(&pairs, utc(2026, 12, 1, 0, 0), &tamper);
    assert!(
        r.diffs.iter().any(|d| d.uid == r_uid
            && matches!(
                d.field,
                Field::Projection {
                    what: "subtask due",
                    ..
                }
            )
            && d.allowed.is_none()),
        "{}",
        show(&r.diffs.iter().collect::<Vec<_>>())
    );
}

#[test]
fn a_monthly_task_already_on_the_28th_is_listed_as_drifted() {
    let body = synthetic("m28", &["DUE;VALUE=DATE:20270128", "RRULE:FREQ=MONTHLY"]);
    let r = run_items(&[("l", "m28.ics", body)], utc(2027, 1, 1, 0, 0), &|_| {});
    assert!(
        r.diffs
            .iter()
            .any(|d| d.uid == "m28" && d.allowed == Some(Allowed::Drifted28)),
        "{}",
        show(&r.diffs.iter().collect::<Vec<_>>())
    );
    assert!(unexpected(&r).is_empty(), "{}", show(&unexpected(&r)));
}

#[test]
fn a1_alert_instant_is_unchanged() {
    let state = fixture("set-alert/phone-encodings/phone-a-batch2");
    let r = run_state(&state, utc(2026, 11, 19, 0, 0));
    assert!(unexpected(&r).is_empty(), "{}", show(&unexpected(&r)));
    let uid = named(&r, "A1 alert").uid.clone();
    let at = utc(2026, 11, 20, 9, 0) - Duration::minutes(30);
    let old = legacy_instants(&r.c.legacy, &uid);
    let new = instants(&r.new, &uid);
    assert!(old.contains(&at), "{old:?}");
    assert!(new.contains(&at), "{new:?}");
}

#[test]
fn nominal_alert_across_the_spring_change_keeps_its_instant() {
    let body = with_alarms(
        "n1",
        &["DUE:20270328T090000"],
        &[&["TRIGGER:-P1D", "ACTION:AUDIO"]],
    );
    let r = run_items(&[("l", "n1.ics", body)], utc(2027, 3, 20, 0, 0), &|_| {});
    assert!(unexpected(&r).is_empty(), "{}", show(&unexpected(&r)));
    let at = utc(2027, 3, 27, 7, 0);
    let uid = "n1";
    let old = legacy_instants(&r.c.legacy, uid);
    let new = instants(&r.new, uid);
    assert!(old.contains(&at), "{old:?}");
    assert!(new.contains(&at), "{new:?}");
}

fn projection_diffs<'a>(r: &'a Report, uid: &str) -> Vec<&'a Difference> {
    r.diffs
        .iter()
        .filter(|d| d.uid == uid && matches!(d.field, Field::Projection { .. }))
        .collect()
}

#[test]
fn m31_projection_returns_to_the_31st_as_allowed() {
    let r = run_state(
        &fixture("complete/recurrence-profiles/seed"),
        utc(2027, 1, 20, 0, 0),
    );
    assert!(unexpected(&r).is_empty(), "{}", show(&unexpected(&r)));
    let uid = named(&r, "M31a").uid.clone();
    let p = projection_diffs(&r, &uid);
    assert!(
        p.iter().any(|d| d.allowed == Some(Allowed::DayReturns)),
        "{}",
        show(&p)
    );
}

#[test]
fn yearly_feb_29_returns_in_the_next_leap_year_as_allowed() {
    let body = synthetic("y1", &["DUE;VALUE=DATE:20310228", "RRULE:FREQ=YEARLY"]);
    let tamper = |out: &mut Vec<ConvertedTask>| {
        let t = &mut out[0];
        let text = String::from_utf8(t.bytes.clone()).unwrap();
        let text = text.replace(
            "RRULE:FREQ=YEARLY;BYMONTHDAY=28;BYMONTH=2",
            "RRULE:FREQ=YEARLY;BYMONTH=2;BYMONTHDAY=-1",
        );
        t.bytes = text.into_bytes();
        for c in &mut t.changes {
            if let Change::DayWritten { to, .. } = c {
                *to = "FREQ=YEARLY;BYMONTH=2;BYMONTHDAY=-1".to_string();
            }
        }
    };
    let r = run_items(&[("l", "y1.ics", body)], utc(2031, 2, 1, 0, 0), &tamper);
    assert!(unexpected(&r).is_empty(), "{}", show(&unexpected(&r)));
    let p = projection_diffs(&r, "y1");
    assert!(
        p.iter()
            .any(|d| d.allowed == Some(Allowed::DayReturns) && d.new.contains("2032-02-29")),
        "{}",
        show(&p)
    );
}

/// The yearly 1 March task of the captured fixture, due 2027-03-01 with a 13 February start.
fn calendar_step_body() -> Vec<u8> {
    let path =
        fixture("complete/mixed-families/seed").join("list1/6f510e7fceb9423585a74beee2d2c108.ics");
    let text = fs::read_to_string(path).unwrap();
    text.replace("20270228T090000", "20270301T090000")
        .into_bytes()
}

#[test]
fn calendar_step_start_is_allowed_and_checked() {
    let body = calendar_step_body();
    let r = run_items(
        &[("list1", "6f.ics", body.clone())],
        utc(2027, 2, 1, 0, 0),
        &|_| {},
    );
    let uid = "6f510e7fceb9423585a74beee2d2c108";
    let p = projection_diffs(&r, uid);
    assert!(
        p.iter().any(|d| d.allowed == Some(Allowed::StartStep)),
        "{}",
        show(&p)
    );
    assert!(unexpected(&r).is_empty(), "{}", show(&unexpected(&r)));

    // A new start that is not the calendar step of the old one is not allowed.
    let tamper = |out: &mut Vec<ConvertedTask>| {
        let text = String::from_utf8(out[0].bytes.clone()).unwrap();
        assert!(text.contains("DTSTART:20270213T000000"), "{text}");
        out[0].bytes = text
            .replace("DTSTART:20270213T000000", "DTSTART:20270212T000000")
            .into_bytes();
    };
    let r = run_items(&[("list1", "6f.ics", body)], utc(2027, 2, 1, 0, 0), &tamper);
    assert!(
        projection_diffs(&r, uid)
            .iter()
            .any(|d| d.allowed.is_none()
                && matches!(d.field, Field::Projection { what: "start", .. })),
        "{}",
        show(&r.diffs.iter().collect::<Vec<_>>())
    );
}

#[test]
fn overdue_task_with_future_start_in_today_is_allowed() {
    let body = synthetic("f1", &["DTSTART:20270312T150000", "DUE:20270312T180000"]);
    let r = run_items(&[("l", "f1.ics", body)], utc(2027, 3, 10, 0, 0), &|_| {});
    let today: Vec<&Difference> = r
        .diffs
        .iter()
        .filter(|d| d.uid == "f1" && d.field == Field::Today)
        .collect();
    assert!(
        today
            .iter()
            .any(|d| d.allowed == Some(Allowed::FutureStart)),
        "{}",
        show(&r.diffs.iter().collect::<Vec<_>>())
    );
    assert!(unexpected(&r).is_empty(), "{}", show(&unexpected(&r)));
}

#[test]
fn checklist_item_dates_removed_are_allowed() {
    // A checklist due on 12 March whose item starts on the 20th: under legacy rules the item
    // is hidden under its parent in Today until then; without dates it is shown.
    let parent = synthetic(
        "cl",
        &[
            "DUE;VALUE=DATE:20270312",
            "X-2DOAPP-METADATA:<2Do Meta>%7B%22TaskType%22%3A1%7D</2Do Meta>",
        ],
    );
    let item = synthetic(
        "it",
        &[
            "RELATED-TO:cl",
            "DTSTART;VALUE=DATE:20270320",
            "DUE;VALUE=DATE:20270325",
        ],
    );
    let r = run_items(
        &[("l", "cl.ics", parent), ("l", "it.ics", item)],
        utc(2027, 3, 10, 0, 0),
        &|_| {},
    );
    let all = r.diffs.iter().collect::<Vec<_>>();
    assert!(
        r.diffs.iter().any(|d| d.uid == "it"
            && d.field == Field::Today
            && d.allowed == Some(Allowed::ItemDates)),
        "{}",
        show(&all)
    );
    assert!(unexpected(&r).is_empty(), "{}", show(&unexpected(&r)));
}

#[test]
fn todays_subtasks_are_compared_without_those_only_expanding_shows() {
    let parent = synthetic(
        "p",
        &[
            "DUE;VALUE=DATE:20270310",
            "X-2DOAPP-METADATA:<2Do Meta>%7B%22TaskType%22%3A2%7D</2Do Meta>",
        ],
    );
    let kid = |uid: &str, lines: &[&str]| synthetic(uid, &[&["RELATED-TO:p"], lines].concat());
    let items = [
        ("l", "p.ics", parent),
        ("l", "step.ics", kid("step", &[])),
        (
            "l",
            "done.ics",
            kid("done", &["STATUS:COMPLETED", "COMPLETED:20270309T080000Z"]),
        ),
        (
            "l",
            "dropped.ics",
            kid(
                "dropped",
                &["STATUS:CANCELLED", "LAST-MODIFIED:20270309T080000Z"],
            ),
        ),
        (
            "l",
            "later.ics",
            kid("later", &["DTSTART;VALUE=DATE:20270320"]),
        ),
    ];
    let now = utc(2027, 3, 10, 0, 0);
    let in_today = |r: &Report, uid: &str| -> Vec<Option<Allowed>> {
        let of = |d: &&Difference| d.uid == uid && d.field == Field::Today;
        r.diffs.iter().filter(of).map(|d| d.allowed).collect()
    };
    let r = run_items(&items, now, &|_| {});
    for uid in ["p", "step", "done", "dropped"] {
        assert_eq!(in_today(&r, uid), [], "{uid}");
    }
    // Its start stays, so both accounts leave it out of Today until that day.
    assert_eq!(in_today(&r, "later"), []);
    let new = |uid: &str| &r.new.tasks[r.new.find(uid).unwrap()];
    assert!(new("later").start.is_some());
    // Both would show beneath the expanded parent.
    assert!(new("done").closed_at().is_some() && new("dropped").closed_at().is_some());

    // A step that left Today with its parent is a difference nothing explains.
    let r = run_items(&items, now, &|out| {
        for task in out {
            let text = String::from_utf8(task.bytes.clone()).unwrap();
            let late = text.replace("DUE;VALUE=DATE:20270310", "DUE;VALUE=DATE:20270910");
            task.bytes = late.into_bytes();
        }
    });
    assert_eq!(in_today(&r, "step"), [None]);
}

#[test]
fn removed_zero_offset_auto_alarm_is_allowed_only_when_the_due_fires_then() {
    let auto = [
        "TRIGGER:PT0S",
        "ACTION:AUDIO",
        "X-2DOAPP-SOUND:Basso",
        "X-2DOAPP-ISAUTO:1",
    ];
    // A timed due delivers at the same instant: the alarm goes and nothing is lost.
    let timed = with_alarms("a1", &["DUE:20270310T090000"], &[&auto]);
    let r = run_items(&[("l", "a1.ics", timed)], utc(2027, 3, 1, 0, 0), &|_| {});
    assert!(unexpected(&r).is_empty(), "{}", show(&unexpected(&r)));
    let removed = r
        .diffs
        .iter()
        .any(|d| d.allowed == Some(Allowed::AutoAlarm));
    assert!(removed, "{}", show(&r.diffs.iter().collect::<Vec<_>>()));

    // A date-only due delivers nothing: dropping its alarm loses the reminder.
    let dated = with_alarms("a2", &["DUE;VALUE=DATE:20270310"], &[&auto]);
    let tamper = |out: &mut Vec<ConvertedTask>| {
        let text = String::from_utf8(out[0].bytes.clone()).unwrap();
        let start = text.find("BEGIN:VALARM").unwrap();
        let end = text.find("END:VALARM\r\n").unwrap() + "END:VALARM\r\n".len();
        out[0].bytes = format!("{}{}", &text[..start], &text[end..]).into_bytes();
        out[0].changes.push(Change::AutoAlarmRemoved { index: 0 });
    };
    let r = run_items(&[("l", "a2.ics", dated)], utc(2027, 3, 1, 0, 0), &tamper);
    assert!(
        r.diffs
            .iter()
            .any(|d| d.field == Field::Delivery && d.allowed.is_none()),
        "{}",
        show(&r.diffs.iter().collect::<Vec<_>>())
    );
}

#[test]
fn related_end_without_a_due_is_an_unexpected_gained_delivery() {
    let body = with_alarms(
        "e1",
        &["DTSTART:20270310T090000"],
        &[&["TRIGGER;RELATED=END:-PT15M", "ACTION:AUDIO"]],
    );
    let r = run_items(&[("l", "e1.ics", body)], utc(2027, 3, 1, 0, 0), &|_| {});
    let d: Vec<&Difference> = r
        .diffs
        .iter()
        .filter(|d| d.uid == "e1" && d.field == Field::Delivery && d.allowed.is_none())
        .collect();
    assert_eq!(d.len(), 1, "{}", show(&r.diffs.iter().collect::<Vec<_>>()));
    assert_eq!(d[0].old, "none");
}

#[test]
fn an_unexplained_missing_instant_is_unexpected() {
    let body = with_alarms(
        "u1",
        &["DUE:20270310T090000"],
        &[&["TRIGGER:-PT15M", "ACTION:AUDIO"]],
    );
    let tamper = |out: &mut Vec<ConvertedTask>| {
        let text = String::from_utf8(out[0].bytes.clone()).unwrap();
        let start = text.find("BEGIN:VALARM").unwrap();
        let end = text.find("END:VALARM\r\n").unwrap() + "END:VALARM\r\n".len();
        out[0].bytes = format!("{}{}", &text[..start], &text[end..]).into_bytes();
    };
    let r = run_items(&[("l", "u1.ics", body)], utc(2027, 3, 1, 0, 0), &tamper);
    let d: Vec<&Difference> = r
        .diffs
        .iter()
        .filter(|d| d.field == Field::Delivery && d.allowed.is_none())
        .collect();
    assert_eq!(d.len(), 1, "{}", show(&r.diffs.iter().collect::<Vec<_>>()));
    assert_eq!(d[0].new, "none");
}

#[test]
fn hidden_list_tasks_produce_no_deliveries_on_either_side() {
    let body = with_alarms(
        "h1",
        &["DUE:20270310T090000"],
        &[&["TRIGGER:-PT15M", "ACTION:AUDIO"]],
    );
    let dir = tempfile::tempdir().unwrap();
    let list = dir.path().join("l");
    fs::create_dir(&list).unwrap();
    fs::write(list.join("h1.ics"), &body).unwrap();
    let snap_dir = snapshot_from(&[("l", &list)]);
    let (snap, _) = SourceSnapshot::load(snap_dir.path()).unwrap();
    let mut old_cfg = old_config(&["l"]);
    old_cfg.lists.get_mut("l").unwrap().hidden = true;
    let c = classify(&snap, snap_dir.path(), &old_cfg).unwrap();
    let out = convert(&c, &snap, snap_dir.path(), old_cfg.tz()).unwrap();
    let scratch = tempfile::tempdir().unwrap();
    let mut new_cfg = cfg(&["l"]);
    new_cfg.lists.get_mut("l").unwrap().hidden = true;
    let new = new_snapshot(&c, &out, &snap, snap_dir.path(), &new_cfg, scratch.path()).unwrap();
    let s = Settings::from_config(&old_cfg);
    let (diffs, _) = compare(
        &c.legacy,
        &new,
        &out,
        &keys_of(&c),
        utc(2027, 3, 1, 0, 0),
        &s,
    );
    assert!(
        diffs.iter().all(|d| d.field != Field::Delivery),
        "{diffs:?}"
    );
    assert!(!legacy::eligible(&c.legacy, 0));
}

#[test]
fn catch_up_window_alert_before_now_is_compared() {
    // The alert fired 30 minutes before `now`: within catch_up_hours, so it is compared; a
    // tampered new side that loses it is reported.
    let body = with_alarms(
        "c1",
        &["DUE:20270310T090000"],
        &[&["TRIGGER:-PT90M", "ACTION:AUDIO"]],
    );
    let drop_alarm = |out: &mut Vec<ConvertedTask>| {
        let text = String::from_utf8(out[0].bytes.clone()).unwrap();
        let start = text.find("BEGIN:VALARM").unwrap();
        let end = text.find("END:VALARM\r\n").unwrap() + "END:VALARM\r\n".len();
        out[0].bytes = format!("{}{}", &text[..start], &text[end..]).into_bytes();
    };
    // Due 09:00 Warsaw = 08:00Z, alert 06:30Z; now 07:00Z.
    let r = run_items(
        &[("l", "c1.ics", body.clone())],
        utc(2027, 3, 10, 7, 0),
        &drop_alarm,
    );
    assert!(
        r.diffs
            .iter()
            .any(|d| d.field == Field::Delivery && d.old.contains("2027-03-10T07:30:00+01:00")),
        "{}",
        show(&r.diffs.iter().collect::<Vec<_>>())
    );
    // Long past (beyond the catch-up window): not compared.
    let r = run_items(
        &[("l", "c1.ics", body)],
        utc(2027, 3, 11, 7, 0),
        &drop_alarm,
    );
    assert!(
        r.diffs.iter().all(|d| d.field != Field::Delivery),
        "{}",
        show(&r.diffs.iter().collect::<Vec<_>>())
    );
}

#[test]
fn legacy_refusal_falls_back_to_dates_only_and_is_reported() {
    // A repeat without 2Do metadata is refused by the legacy completion: only the due is
    // projected, and the report says so.
    let body = synthetic(
        "d1",
        &["DUE;VALUE=DATE:20270105", "RRULE:FREQ=DAILY;INTERVAL=3"],
    );
    let r = run_items(&[("l", "d1.ics", body)], utc(2027, 1, 1, 0, 0), &|_| {});
    assert!(unexpected(&r).is_empty(), "{}", show(&unexpected(&r)));
    assert!(
        r.not_run
            .iter()
            .any(|n| n.check.contains("projections by date only")),
        "{:?}",
        r.not_run
    );
}

#[test]
fn read_only_resources_are_compared_for_deliveries_only() {
    let body = synthetic("ro", &["DUE:20270310T090000", "RDATE:20270311T090000"]);
    let r = run_items(&[("l", "ro.ics", body)], utc(2027, 3, 1, 0, 0), &|_| {});
    assert!(unexpected(&r).is_empty(), "{}", show(&unexpected(&r)));
    assert!(
        r.not_run
            .iter()
            .any(|n| n.why.contains("read-only: not converted") && !n.blocking),
        "{:?}",
        r.not_run
    );
}

#[test]
fn flattened_grandchild_parent_is_allowed_and_a_wrong_one_is_not() {
    let top = synthetic("top", &["DUE;VALUE=DATE:20270320"]);
    let mid = synthetic("mid", &["RELATED-TO:top", "DUE;VALUE=DATE:20270321"]);
    let kid = synthetic("kid", &["RELATED-TO:mid", "DUE;VALUE=DATE:20270322"]);
    let items = [
        ("l", "top.ics", top),
        ("l", "mid.ics", mid),
        ("l", "kid.ics", kid),
    ];
    let r = run_items(&items, utc(2027, 3, 1, 0, 0), &|_| {});
    let p: Vec<&Difference> = r
        .diffs
        .iter()
        .filter(|d| d.field == Field::Parent)
        .collect();
    assert!(
        p.iter()
            .any(|d| d.uid == "kid" && d.allowed == Some(Allowed::Flattened)),
        "{}",
        show(&r.diffs.iter().collect::<Vec<_>>())
    );
    assert!(unexpected(&r).is_empty(), "{}", show(&unexpected(&r)));
    let tamper = |out: &mut Vec<ConvertedTask>| {
        let k = out.iter_mut().find(|t| t.uid == "kid").unwrap();
        let text = String::from_utf8(k.bytes.clone()).unwrap();
        k.bytes = text.replace("RELATED-TO", "RELATED-TO;X=1").into_bytes();
        let text = String::from_utf8(k.bytes.clone()).unwrap();
        k.bytes = text.replace(":top", ":zzz").into_bytes();
    };
    let r = run_items(&items, utc(2027, 3, 1, 0, 0), &tamper);
    assert!(
        r.diffs
            .iter()
            .any(|d| d.uid == "kid" && d.field == Field::Parent && d.allowed.is_none()),
        "{}",
        show(&r.diffs.iter().collect::<Vec<_>>())
    );
}

/// A task with the converted `RRULE` text replaced.
fn with_rule(from: &'static str, to: &'static str) -> impl Fn(&mut Vec<ConvertedTask>) {
    move |out| {
        let text = String::from_utf8(out[0].bytes.clone()).unwrap();
        assert!(text.contains(from), "{text}");
        out[0].bytes = text.replace(from, to).into_bytes();
    }
}

#[test]
fn start_step_needs_the_time_of_day_too() {
    let body = calendar_step_body();
    let uid = "6f510e7fceb9423585a74beee2d2c108";
    // The right date, another time of day.
    let tamper = |out: &mut Vec<ConvertedTask>| {
        let text = String::from_utf8(out[0].bytes.clone()).unwrap();
        out[0].bytes = text
            .replace("DTSTART:20270213T000000", "DTSTART:20270213T010000")
            .into_bytes();
    };
    let r = run_items(&[("list1", "6f.ics", body)], utc(2027, 2, 1, 0, 0), &tamper);
    assert!(
        projection_diffs(&r, uid)
            .iter()
            .any(|d| d.allowed.is_none()
                && matches!(d.field, Field::Projection { what: "start", .. })),
        "{}",
        show(&r.diffs.iter().collect::<Vec<_>>())
    );
    assert!(
        r.diffs
            .iter()
            .all(|d| d.allowed != Some(Allowed::StartStep)),
        "{}",
        show(&r.diffs.iter().collect::<Vec<_>>())
    );
}

#[test]
fn a_lost_repeat_rule_is_an_unexpected_difference() {
    let body = synthetic("r1", &["DUE;VALUE=DATE:20270310", "RRULE:FREQ=DAILY"]);
    let tamper = |out: &mut Vec<ConvertedTask>| {
        let text = String::from_utf8(out[0].bytes.clone()).unwrap();
        out[0].bytes = text.replace("RRULE:FREQ=DAILY\r\n", "").into_bytes();
    };
    let r = run_items(&[("l", "r1.ics", body)], utc(2027, 3, 1, 0, 0), &tamper);
    assert!(
        projection_diffs(&r, "r1")
            .iter()
            .any(|d| d.allowed.is_none()
                && matches!(d.field, Field::Projection { what: "rule", .. })),
        "{}",
        show(&r.diffs.iter().collect::<Vec<_>>())
    );
}

fn ending_run(rule: &str, tamper: &dyn Fn(&mut Vec<ConvertedTask>)) -> Report {
    let body = synthetic("e1", &["DUE;VALUE=DATE:20270310", rule]);
    run_items(&[("l", "e1.ics", body)], utc(2027, 3, 1, 0, 0), tamper)
}

fn ending_unexpected(r: &Report) -> bool {
    r.diffs
        .iter()
        .any(|d| d.allowed.is_none() && matches!(d.field, Field::Projection { what: "ending", .. }))
}

#[test]
fn the_series_end_must_agree() {
    // COUNT.
    let r = ending_run("RRULE:FREQ=DAILY;COUNT=5", &|_| {});
    assert!(!ending_unexpected(&r), "{}", show(&unexpected(&r)));
    let r = ending_run("RRULE:FREQ=DAILY;COUNT=5", &with_rule("COUNT=5", "COUNT=6"));
    assert!(
        ending_unexpected(&r),
        "{}",
        show(&r.diffs.iter().collect::<Vec<_>>())
    );
    // UNTIL.
    let r = ending_run("RRULE:FREQ=DAILY;UNTIL=20270320", &|_| {});
    assert!(!ending_unexpected(&r), "{}", show(&unexpected(&r)));
    let r = ending_run(
        "RRULE:FREQ=DAILY;UNTIL=20270320",
        &with_rule("UNTIL=20270320", "UNTIL=20270325"),
    );
    assert!(
        ending_unexpected(&r),
        "{}",
        show(&r.diffs.iter().collect::<Vec<_>>())
    );
    // Mismatched kinds.
    let r = ending_run(
        "RRULE:FREQ=DAILY;UNTIL=20270320",
        &with_rule("UNTIL=20270320", "COUNT=9"),
    );
    assert!(
        ending_unexpected(&r),
        "{}",
        show(&r.diffs.iter().collect::<Vec<_>>())
    );
}

#[test]
fn an_overdue_task_with_a_later_start_is_in_today_as_a_dropped_start() {
    // Overdue by its date, with a start after the due: legacy rules keep it out of Today
    // until the start; the start cannot be written, so the new side shows it.
    let body = synthetic(
        "od",
        &["DTSTART;VALUE=DATE:20270320", "DUE;VALUE=DATE:20270305"],
    );
    let r = run_items(&[("l", "od.ics", body)], utc(2027, 3, 10, 0, 0), &|_| {});
    assert!(
        r.diffs.iter().any(|d| d.uid == "od"
            && d.field == Field::Today
            && d.allowed == Some(Allowed::DroppedStart)),
        "{}",
        show(&r.diffs.iter().collect::<Vec<_>>())
    );
    assert!(unexpected(&r).is_empty(), "{}", show(&unexpected(&r)));
}

fn start_diffs(r: &Report, uid: &str) -> Vec<Difference> {
    r.diffs
        .iter()
        .filter(|d| d.uid == uid && d.field == Field::Start)
        .cloned()
        .collect()
}

#[test]
fn a_moved_start_on_a_plain_task_is_unexpected() {
    let body = synthetic("s1", &["DTSTART:20270305T090000", "DUE:20270320T090000"]);
    let r = run_items(
        &[("l", "s1.ics", body.clone())],
        utc(2027, 3, 1, 0, 0),
        &|_| {},
    );
    assert!(start_diffs(&r, "s1").is_empty(), "{:?}", r.diffs);
    let tamper = |out: &mut Vec<ConvertedTask>| {
        let text = String::from_utf8(out[0].bytes.clone()).unwrap();
        assert!(text.contains("DTSTART:20270305T090000"), "{text}");
        out[0].bytes = text
            .replace("DTSTART:20270305T090000", "DTSTART:20270306T090000")
            .into_bytes();
    };
    let r = run_items(&[("l", "s1.ics", body)], utc(2027, 3, 1, 0, 0), &tamper);
    let d = start_diffs(&r, "s1");
    assert_eq!(d.len(), 1, "{d:?}");
    assert_eq!(d[0].allowed, None);
}

#[test]
fn a_start_far_beyond_the_views_is_still_checked() {
    let body = synthetic("s4", &["DTSTART:20300305T090000", "DUE:20300320T090000"]);
    let tamper = |out: &mut Vec<ConvertedTask>| {
        let text = String::from_utf8(out[0].bytes.clone()).unwrap();
        out[0].bytes = text
            .replace("DTSTART:20300305T090000", "DTSTART:20300307T090000")
            .into_bytes();
    };
    let r = run_items(&[("l", "s4.ics", body)], utc(2027, 3, 1, 0, 0), &tamper);
    assert_eq!(start_diffs(&r, "s4").len(), 1, "{:?}", r.diffs);
}

#[test]
fn a_time_dropped_beside_a_date_only_due_is_allowed_only_as_the_start_date() {
    let body = synthetic(
        "s2",
        &["DTSTART:20270305T090000", "DUE;VALUE=DATE:20270320"],
    );
    let r = run_items(
        &[("l", "s2.ics", body.clone())],
        utc(2027, 3, 1, 0, 0),
        &|_| {},
    );
    let d = start_diffs(&r, "s2");
    assert_eq!(d.len(), 1, "{:?}", r.diffs);
    assert_eq!(d[0].allowed, Some(Allowed::StartTimeDropped));
    assert!(unexpected(&r).is_empty(), "{}", show(&unexpected(&r)));
    // Another date is not the §4 form.
    let tamper = |out: &mut Vec<ConvertedTask>| {
        let text = String::from_utf8(out[0].bytes.clone()).unwrap();
        assert!(text.contains("DTSTART;VALUE=DATE:20270305"), "{text}");
        out[0].bytes = text
            .replace("DTSTART;VALUE=DATE:20270305", "DTSTART;VALUE=DATE:20270306")
            .into_bytes();
    };
    let r = run_items(&[("l", "s2.ics", body)], utc(2027, 3, 1, 0, 0), &tamper);
    let d = start_diffs(&r, "s2");
    assert_eq!(d.len(), 1, "{:?}", r.diffs);
    assert_eq!(d[0].allowed, None);
}

#[test]
fn an_equal_instant_in_another_form_converts_and_keeps_a_start_relative_alert() {
    // A floating start (Warsaw 09:00 = 08:00Z) beside a UTC due: written as the same instant
    // in UTC; the alert counts from the start and keeps counting from it.
    let body = with_alarms(
        "s3",
        &["DTSTART:20270305T090000", "DUE:20270320T080000Z"],
        &[&["TRIGGER;RELATED=START:-PT1H", "ACTION:AUDIO"]],
    );
    let r = run_items(&[("l", "s3.ics", body)], utc(2027, 3, 1, 0, 0), &|_| {});
    let key = r.c.classes.keys().next().unwrap();
    assert_eq!(
        r.c.classes[key],
        twydo_core::import::classify::Class::Converted
    );
    assert!(start_diffs(&r, "s3").is_empty(), "{:?}", r.diffs);
    assert!(unexpected(&r).is_empty(), "{}", show(&unexpected(&r)));
    let src = r.new.source(&r.new.tasks[0].path).unwrap();
    let text = String::from_utf8_lossy(src);
    assert!(text.contains("DTSTART:20270305T080000Z"), "{text}");
    assert!(text.contains("TRIGGER;RELATED=START:-PT1H"), "{text}");
    assert!(!text.contains("RELATED=END"), "{text}");
}

fn not_run_of<'a>(r: &'a Report, uid: &str) -> Vec<&'a NotRun> {
    let key = twydo_core::import::compare::keys_of(&r.c)[uid].clone();
    r.not_run.iter().filter(|n| n.key == key).collect()
}

#[test]
fn a_projection_the_new_rules_cannot_run_is_blocking() {
    let body = synthetic("n1", &["DUE;VALUE=DATE:20270310", "RRULE:FREQ=DAILY"]);
    let tamper = |out: &mut Vec<ConvertedTask>| {
        let text = String::from_utf8(out[0].bytes.clone()).unwrap();
        out[0].bytes = text.replace("DUE;VALUE=DATE:20270310\r\n", "").into_bytes();
    };
    let r = run_items(&[("l", "n1.ics", body)], utc(2027, 3, 1, 0, 0), &tamper);
    let n = not_run_of(&r, "n1");
    assert!(
        n.iter()
            .any(|n| n.blocking && n.why.contains("converted task has no date")),
        "{n:?}"
    );
}

#[test]
fn a_projection_both_sides_refuse_is_informational() {
    let body = synthetic("x1", &["RRULE:FREQ=DAILY"]);
    let r = run_items(&[("l", "x1.ics", body)], utc(2027, 3, 1, 0, 0), &|_| {});
    let n = not_run_of(&r, "x1");
    assert!(
        n.iter()
            .any(|n| n.why.contains("both refuse") && !n.blocking),
        "{n:?}"
    );
    assert!(n.iter().all(|n| !n.blocking), "{n:?}");
}

#[test]
fn a_start_only_repeat_only_the_legacy_anchor_refuses_is_listed_not_blocking() {
    // The legacy completion refuses a start-only repeat; the new rules complete it.
    let body = synthetic("x2", &["DTSTART;VALUE=DATE:20270310", "RRULE:FREQ=DAILY"]);
    let r = run_items(&[("l", "x2.ics", body)], utc(2027, 3, 1, 0, 0), &|_| {});
    let n = not_run_of(&r, "x2");
    assert!(
        n.iter()
            .any(|n| !n.blocking && n.why.contains("only the old rules refuse")),
        "{n:?}"
    );
    assert!(n.iter().all(|n| !n.blocking), "{n:?}");
    // The dates-only fallback itself is informational.
    assert!(
        n.iter()
            .any(|n| n.check.contains("by date only") && !n.blocking)
    );
}

// ---------- wave B: the projections ----------

fn enc_meta(json: &str) -> String {
    let enc: String = json
        .chars()
        .map(|c| match c {
            '{' => "%7B".to_string(),
            '}' => "%7D".to_string(),
            '"' => "%22".to_string(),
            ':' => "%3A".to_string(),
            ',' => "%2C".to_string(),
            c => c.to_string(),
        })
        .collect();
    format!("X-2DOAPP-METADATA:<2Do Meta>{enc}</2Do Meta>")
}

fn ending_diffs<'a>(r: &'a Report, uid: &str) -> Vec<&'a Difference> {
    r.diffs
        .iter()
        .filter(|d| {
            d.uid == uid
                && d.allowed.is_none()
                && matches!(d.field, Field::Projection { what: "ending", .. })
        })
        .collect()
}

#[test]
fn a_lost_last_occurrence_beyond_the_window_blocks() {
    // A floating daily series ending on 6 January: the legacy rules keep the 6th (they look at
    // the UNTIL date only); an inclusive time boundary of 09:00 loses it, after the three
    // projected steps.
    let body = synthetic(
        "u1",
        &[
            "DUE:20270102T170000",
            "RRULE:FREQ=DAILY;UNTIL=20270106T090000",
        ],
    );
    let r = run_items(
        &[("l", "u1.ics", body.clone())],
        utc(2027, 1, 1, 0, 0),
        &|_| {},
    );
    assert!(
        ending_diffs(&r, "u1").is_empty(),
        "{}",
        show(&unexpected(&r))
    );
    let tamper = |out: &mut Vec<ConvertedTask>| {
        let text = String::from_utf8(out[0].bytes.clone()).unwrap();
        assert!(text.contains("UNTIL=20270106T235959"), "{text}");
        out[0].bytes = text
            .replace("UNTIL=20270106T235959", "UNTIL=20270106T090000")
            .into_bytes();
    };
    let r = run_items(&[("l", "u1.ics", body)], utc(2027, 1, 1, 0, 0), &tamper);
    assert!(
        !ending_diffs(&r, "u1").is_empty(),
        "{}",
        show(&r.diffs.iter().collect::<Vec<_>>())
    );
}

#[test]
fn the_dates_only_path_consumes_count_like_the_real_rules() {
    let body = synthetic("c2", &["DUE:20270105T090000Z", "RRULE:FREQ=DAILY;COUNT=2"]);
    let r = run_items(&[("l", "c2.ics", body)], utc(2027, 1, 1, 0, 0), &|_| {});
    assert!(unexpected(&r).is_empty(), "{}", show(&unexpected(&r)));
}

#[test]
fn a_zoned_date_until_fitted_to_the_end_of_its_day_agrees() {
    let body = synthetic(
        "z1",
        &[
            "DUE;TZID=Europe/Warsaw:20270101T090000",
            "RRULE:FREQ=DAILY;UNTIL=20270103",
        ],
    );
    let r = run_items(&[("l", "z1.ics", body)], utc(2026, 12, 30, 0, 0), &|_| {});
    assert!(unexpected(&r).is_empty(), "{}", show(&unexpected(&r)));
}

#[test]
fn after_done_completes_on_the_local_day_of_a_late_utc_due() {
    // 23:30 UTC is already the next day in Warsaw. Counted from that local day the series
    // moves to the 3rd; a converted task that counts from its due moves to the 2nd.
    let body = synthetic(
        "ad",
        &[
            "DUE:20270301T233000Z",
            "RRULE:FREQ=DAILY",
            &enc_meta(r#"{"RecurrenceFrom":2}"#),
        ],
    );
    let r = run_items(
        &[("l", "ad.ics", body.clone())],
        utc(2027, 2, 20, 0, 0),
        &|_| {},
    );
    assert!(unexpected(&r).is_empty(), "{}", show(&unexpected(&r)));
    let tamper = |out: &mut Vec<ConvertedTask>| {
        let text = String::from_utf8(out[0].bytes.clone()).unwrap();
        assert!(text.contains("X-TWYDO-REPEAT-FROM:COMPLETION"), "{text}");
        out[0].bytes = text
            .replace("X-TWYDO-REPEAT-FROM:COMPLETION\r\n", "")
            .into_bytes();
    };
    let r = run_items(&[("l", "ad.ics", body)], utc(2027, 2, 20, 0, 0), &tamper);
    assert!(
        r.diffs.iter().any(|d| d.uid == "ad"
            && d.allowed.is_none()
            && matches!(d.field, Field::Projection { what: "due", .. })),
        "{}",
        show(&r.diffs.iter().collect::<Vec<_>>())
    );
}

fn family(root: &[&str], kids: &[(&str, &str, Vec<&str>)]) -> Vec<(&'static str, String, Vec<u8>)> {
    let mut v = vec![("l", "root.ics".to_string(), synthetic("root", root))];
    for (uid, parent, lines) in kids {
        let mut l = vec![format!("RELATED-TO:{parent}")];
        l.extend(lines.iter().map(|s| s.to_string()));
        let l: Vec<&str> = l.iter().map(String::as_str).collect();
        v.push(("l", format!("{uid}.ics"), synthetic(uid, &l)));
    }
    v
}

fn run_family(
    items: &[(&'static str, String, Vec<u8>)],
    now: DateTime<Utc>,
    tamper: &dyn Fn(&mut Vec<ConvertedTask>),
) -> Report {
    let refs: Vec<(&str, &str, Vec<u8>)> = items
        .iter()
        .map(|(l, f, b)| (*l, f.as_str(), b.clone()))
        .collect();
    run_items(&refs, now, tamper)
}

fn member_diffs<'a>(r: &'a Report, uid: &str, what: &str) -> Vec<&'a Difference> {
    r.diffs
        .iter()
        .filter(|d| {
            d.uid == uid && matches!(&d.field, Field::Projection { what: w, .. } if *w == what)
        })
        .collect()
}

#[test]
fn a_flattened_grandchild_of_a_repeating_root_is_compared_as_a_member() {
    let items = family(
        &["DUE;VALUE=DATE:20270310", "RRULE:FREQ=DAILY"],
        &[
            ("mid", "root", vec!["DUE;VALUE=DATE:20270311"]),
            (
                "kid",
                "mid",
                vec![
                    "DTSTART:20270312T100000",
                    "BEGIN:VALARM\r\nTRIGGER:-PT15M\r\nACTION:AUDIO\r\nEND:VALARM",
                ],
            ),
        ],
    );
    let r = run_family(&items, utc(2027, 3, 1, 0, 0), &|_| {});
    let due = member_diffs(&r, "kid", "subtask start");
    assert!(
        due.iter().any(|d| d.allowed == Some(Allowed::MemberStep)),
        "{}",
        show(&r.diffs.iter().collect::<Vec<_>>())
    );
    let alerts = member_diffs(&r, "kid", "subtask delivery");
    assert!(
        alerts
            .iter()
            .any(|d| d.allowed == Some(Allowed::MemberStep)),
        "{}",
        show(&r.diffs.iter().collect::<Vec<_>>())
    );
    assert!(unexpected(&r).is_empty(), "{}", show(&unexpected(&r)));
}

#[test]
fn a_member_moved_to_another_instant_with_the_same_wall_time_is_not_allowed() {
    let items = family(
        &["DUE;VALUE=DATE:20270310", "RRULE:FREQ=DAILY"],
        &[("mid", "root", vec!["DUE:20270311T090000"])],
    );
    let tamper = |out: &mut Vec<ConvertedTask>| {
        let t = out.iter_mut().find(|t| t.uid == "mid").unwrap();
        let text = String::from_utf8(t.bytes.clone()).unwrap();
        assert!(text.contains("DUE:20270311T090000"), "{text}");
        t.bytes = text
            .replace("DUE:20270311T090000", "DUE:20270311T090000Z")
            .into_bytes();
    };
    let r = run_family(&items, utc(2027, 3, 1, 0, 0), &tamper);
    assert!(
        member_diffs(&r, "mid", "subtask due")
            .iter()
            .any(|d| d.allowed.is_none()),
        "{}",
        show(&r.diffs.iter().collect::<Vec<_>>())
    );
}

#[test]
fn a_completion_the_application_refuses_is_a_blocking_not_run() {
    // An open child that keeps its own RDATE stays read-only; the application refuses to
    // complete a family it is part of.
    let items = family(
        &["DUE;VALUE=DATE:20270310", "RRULE:FREQ=DAILY"],
        &[("kid", "root", vec!["RDATE:20270312T090000"])],
    );
    let r = run_family(&items, utc(2027, 3, 1, 0, 0), &|_| {});
    assert!(
        not_run_of(&r, "root").iter().any(|n| n.blocking),
        "{:?} {}",
        r.not_run,
        show(&r.diffs.iter().collect::<Vec<_>>())
    );
}

// ---------- wave B: the order of a flattened family ----------

fn order_of(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes)
        .lines()
        .find_map(|l| l.strip_prefix("X-TWYDO-ORDER:"))
        .unwrap_or_else(|| panic!("no order in {}", String::from_utf8_lossy(bytes)))
        .trim()
        .to_string()
}

fn set_order(out: &mut [ConvertedTask], uid: &str, value: &str) {
    let t = out.iter_mut().find(|t| t.uid == uid).unwrap();
    let was = order_of(&t.bytes);
    let text = String::from_utf8(t.bytes.clone()).unwrap();
    t.bytes = text
        .replace(
            &format!("X-TWYDO-ORDER:{was}"),
            &format!("X-TWYDO-ORDER:{value}"),
        )
        .into_bytes();
}

fn flattened_family() -> Vec<(&'static str, String, Vec<u8>)> {
    let mut v = vec![(
        "l",
        "top.ics".to_string(),
        synthetic("top", &["DUE;VALUE=DATE:20270320"]),
    )];
    for (uid, parent) in [
        ("d1", "top"),
        ("m1", "top"),
        ("m2", "top"),
        ("g1", "m1"),
        ("g2", "m2"),
    ] {
        let lines = [format!("RELATED-TO:{parent}")];
        let l: Vec<&str> = lines.iter().map(String::as_str).collect();
        v.push(("l", format!("{uid}.ics"), synthetic(uid, &l)));
    }
    v
}

fn order_diffs(r: &Report) -> Vec<&Difference> {
    r.diffs
        .iter()
        .filter(|d| d.field == Field::Order && d.allowed.is_none())
        .collect()
}

#[test]
fn a_flattened_family_keeps_the_legacy_order_as_a_whole() {
    let items = flattened_family();
    let r = run_family(&items, utc(2027, 3, 1, 0, 0), &|_| {});
    assert!(order_diffs(&r).is_empty(), "{}", show(&order_diffs(&r)));
}

#[test]
fn a_flattened_child_moved_before_a_direct_child_is_an_order_difference() {
    let items = flattened_family();
    let r = run_family(&items, utc(2027, 3, 1, 0, 0), &|out| {
        set_order(out, "g1", "-1")
    });
    assert!(
        !order_diffs(&r).is_empty(),
        "{}",
        show(&r.diffs.iter().collect::<Vec<_>>())
    );
}

#[test]
fn two_flattened_groups_swapped_are_an_order_difference() {
    let items = flattened_family();
    let r = run_family(&items, utc(2027, 3, 1, 0, 0), &|out| {
        let (a, b) = {
            let g = |u: &str| order_of(&out.iter().find(|t| t.uid == u).unwrap().bytes);
            (g("g1"), g("g2"))
        };
        set_order(out, "g1", &b);
        set_order(out, "g2", &a);
    });
    assert!(
        !order_diffs(&r).is_empty(),
        "{}",
        show(&r.diffs.iter().collect::<Vec<_>>())
    );
}

// ---------- wave B: allowed reasons must cause what they excuse ----------

#[test]
fn removed_item_dates_do_not_excuse_a_difference_on_a_plain_task() {
    let body = synthetic("p1", &["DUE;VALUE=DATE:20270305"]);
    let tamper = |out: &mut Vec<ConvertedTask>| {
        let text = String::from_utf8(out[0].bytes.clone()).unwrap();
        out[0].bytes = text
            .replace("DUE;VALUE=DATE:20270305", "DUE;VALUE=DATE:20270306")
            .into_bytes();
        out[0].changes.push(Change::ItemDatesRemoved {
            due: Some("2027-03-05".to_string()),
            start: None,
            alerts: Vec::new(),
        });
    };
    let r = run_items(&[("l", "p1.ics", body)], utc(2027, 3, 5, 0, 0), &tamper);
    assert!(
        !unexpected(&r).is_empty(),
        "{}",
        show(&r.diffs.iter().collect::<Vec<_>>())
    );
    assert!(
        r.diffs
            .iter()
            .all(|d| d.allowed != Some(Allowed::ItemDates)),
        "{}",
        show(&r.diffs.iter().collect::<Vec<_>>())
    );
}

#[test]
fn a_dropped_start_does_not_excuse_a_view_difference_in_the_other_direction() {
    // Overdue with a later start: the dropped start puts the task in Today at once. A due moved
    // far ahead leaves it out of Today when the legacy task would be in it (from the start on):
    // the dropped start cannot explain that.
    let body = synthetic(
        "ds",
        &["DTSTART;VALUE=DATE:20270320", "DUE;VALUE=DATE:20270305"],
    );
    let tamper = |out: &mut Vec<ConvertedTask>| {
        let text = String::from_utf8(out[0].bytes.clone()).unwrap();
        out[0].bytes = text
            .replace("DUE;VALUE=DATE:20270305", "DUE;VALUE=DATE:20270420")
            .into_bytes();
    };
    let r = run_items(&[("l", "ds.ics", body)], utc(2027, 3, 10, 0, 0), &tamper);
    assert!(
        r.diffs.iter().any(|d| d.uid == "ds"
            && d.field == Field::Today
            && d.old.starts_with("in Today")
            && d.allowed.is_none()),
        "{}",
        show(&r.diffs.iter().collect::<Vec<_>>())
    );
}

#[test]
fn a_start_before_the_due_is_not_a_droppable_start() {
    let body = synthetic("sb", &["DTSTART:20270305T090000", "DUE:20270320T090000"]);
    let tamper = |out: &mut Vec<ConvertedTask>| {
        let text = String::from_utf8(out[0].bytes.clone()).unwrap();
        out[0].bytes = text.replace("DTSTART:20270305T090000\r\n", "").into_bytes();
        out[0].changes.push(Change::StartDropped {
            was: "2027-03-05 09:00".to_string(),
        });
    };
    let r = run_items(&[("l", "sb.ics", body)], utc(2027, 3, 1, 0, 0), &tamper);
    assert!(
        r.diffs
            .iter()
            .any(|d| d.field == Field::Start && d.allowed.is_none()),
        "{}",
        show(&r.diffs.iter().collect::<Vec<_>>())
    );
}

// ---------- wave B round 2 ----------

fn after_done(rule: &str) -> Vec<u8> {
    synthetic(
        "ad2",
        &[
            "DUE:20270301T233000Z",
            rule,
            &enc_meta(r#"{"RecurrenceFrom":2}"#),
        ],
    )
}

#[test]
fn an_after_done_series_with_an_end_and_a_late_utc_due_has_no_ending_difference() {
    // 23:30 UTC is already the next day in Warsaw; both walks count from the local day.
    for rule in [
        "RRULE:FREQ=DAILY;COUNT=5",
        "RRULE:FREQ=DAILY;UNTIL=20270310T235959Z",
        "RRULE:FREQ=WEEKLY;COUNT=3",
    ] {
        let r = run_items(
            &[("l", "ad2.ics", after_done(rule))],
            utc(2027, 2, 20, 0, 0),
            &|_| {},
        );
        assert!(
            ending_diffs(&r, "ad2").is_empty(),
            "{rule}: {}",
            show(&unexpected(&r))
        );
        assert!(
            unexpected(&r).is_empty(),
            "{rule}: {}",
            show(&unexpected(&r))
        );
    }
}

#[test]
fn a_walk_error_is_a_blocking_not_run_not_an_ending() {
    // The legacy rules refuse this shape where the new ones run: not the end of the series.
    let body = synthetic(
        "far",
        &[
            "DUE;VALUE=DATE:20270309",
            "RRULE:FREQ=MONTHLY;BYMONTHDAY=15;COUNT=3",
        ],
    );
    let r = run_items(&[("l", "far.ics", body)], utc(2027, 1, 1, 0, 0), &|_| {});
    let n = not_run_of(&r, "far");
    assert!(
        n.iter().any(|n| n.check == "series ending"
            && n.blocking
            && n.why.contains("old rules refuse")),
        "{n:?}"
    );
    assert!(
        ending_diffs(&r, "far").is_empty(),
        "{}",
        show(&unexpected(&r))
    );
}

#[test]
fn a_different_one_sided_legacy_refusal_still_blocks() {
    let body = synthetic(
        "p1",
        &[
            "DUE;VALUE=DATE:20270310",
            "RRULE:FREQ=YEARLY;BYMONTH=3;BYMONTHDAY=4",
        ],
    );
    let r = run_items(&[("l", "p1.ics", body)], utc(2027, 3, 1, 0, 0), &|_| {});
    let n = not_run_of(&r, "p1");
    assert!(
        n.iter()
            .any(|n| n.blocking && n.why.contains("old rules refuse")),
        "{n:?}"
    );
}
