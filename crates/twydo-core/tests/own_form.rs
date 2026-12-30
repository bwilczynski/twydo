//! The edit form on the new format: layouts, and a repeat anchored on the due, else the
//! start, never made due. Synthetic fixtures.

mod common;

use std::fs;

use chrono::{DateTime, NaiveDate, TimeZone, Utc};
use chrono_tz::Tz;
use common::own::OwnEnv;
use twydo_core::config::{Config, StorageFormat};
use twydo_core::details::series_text;
use twydo_core::edit::{Change, Due, NewTask, Op};
use twydo_core::form::{Field, Form, NO_CHANGES, NewTarget, Rebased};
use twydo_core::model::{Per, Unclear};
use twydo_core::own::{DueSave, due_save};
use twydo_core::vdir::LoadReport;
use twydo_core::vdir::load_as;
use twydo_core::views::Snapshot;

const WARSAW: Tz = Tz::Europe__Warsaw;

fn today() -> NaiveDate {
    NaiveDate::from_ymd_opt(2027, 1, 15).unwrap()
}

/// The instant a card's previews are drawn at, on `day`.
fn noon(day: NaiveDate) -> DateTime<Utc> {
    let noon = day.and_hms_opt(12, 0, 0).unwrap();
    noon.and_local_timezone(WARSAW).unwrap().to_utc()
}

fn snap_of(files: &[(&str, &str)]) -> Snapshot {
    let dir = tempfile::tempdir().unwrap();
    let list = dir.path().join("work");
    fs::create_dir_all(&list).unwrap();
    fs::create_dir_all(dir.path().join("home")).unwrap();
    for (uid, body) in files {
        let text = format!(
            "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//twydo test//EN\r\nBEGIN:VTODO\r\nUID:{uid}\r\nSUMMARY:{uid}\r\n{}END:VTODO\r\nEND:VCALENDAR\r\n",
            body.replace('\n', "\r\n")
        );
        fs::write(list.join(format!("{uid}.ics")), text).unwrap();
    }
    let report = load_as(dir.path(), StorageFormat::New, WARSAW).unwrap();
    let mut cfg = Config::with_vdir(dir.path().to_path_buf());
    cfg.storage.format = StorageFormat::New;
    cfg.timezone = Some("Europe/Warsaw".to_string());
    Snapshot::new(report, cfg)
}

fn target(parent: Option<&str>) -> NewTarget {
    NewTarget {
        collection: "work".into(),
        parent: parent.map(str::to_string),
        due_today: false,
    }
}

fn new_form(parent: Option<&str>, _format: StorageFormat) -> Form {
    Form::new_task(target(parent), "New".into(), WARSAW)
}

fn open(s: &Snapshot, uid: &str, is_subtask: bool, _format: StorageFormat) -> Form {
    Form::open(&s.tasks[s.find(uid).unwrap()], is_subtask, WARSAW)
}

#[test]
fn layouts_by_format_and_level() {
    use Field::*;
    let s = snap_of(&[("t", "")]);
    let new = StorageFormat::New;
    assert_eq!(
        new_form(Some("p"), new).fields(),
        [Title, Due, Start, Repeat, Notes]
    );
    assert_eq!(
        new_form(None, new).fields(),
        [Title, List, Due, Start, Repeat, Notes]
    );
    assert_eq!(
        open(&s, "t", true, new).fields(),
        [Title, Due, Start, Repeat, Alert, Notes]
    );
    assert_eq!(
        open(&s, "t", false, new).fields(),
        [Title, List, Due, Start, Repeat, Alert, Notes]
    );
}

fn created(f: &Form) -> twydo_core::edit::NewTask {
    match f.save(today(), &[]).unwrap() {
        Op::Create(t) => t,
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_start_only_repeat_create_makes_nothing_due() {
    let mut f = new_form(None, StorageFormat::New);
    f.set_values({
        let mut v = f.values();
        v.start = "2027-01-20".into();
        v.repeat = "daily".into();
        v
    });
    let t = created(&f);
    assert!(t.due.is_none(), "no due is invented: {:?}", t.due);
    assert!(t.start.is_some());
    assert!(t.repeat.is_some());
    let preview = f.preview(Field::Repeat, noon(today()), &[], true).unwrap();
    assert!(preview.contains("start"), "{preview}");
}

#[test]
fn a_repeat_with_a_due_names_the_due_and_with_no_date_says_so() {
    let mut f = new_form(None, StorageFormat::New);
    let mut v = f.values();
    v.repeat = "daily".into();
    f.set_values(v.clone());
    assert!(
        f.preview(Field::Repeat, noon(today()), &[], true)
            .unwrap()
            .contains("due or start")
    );
    // The form itself does not invent a due; the editor refuses the missing anchor.
    assert!(created(&f).due.is_none());
    v.due = "2027-01-20".into();
    f.set_values(v);
    let preview = f.preview(Field::Repeat, noon(today()), &[], true).unwrap();
    assert!(preview.contains("from due date"), "{preview}");
}

#[test]
fn editing_a_start_only_repeating_task_keeps_no_due() {
    let s = snap_of(&[("r", "DTSTART;VALUE=DATE:20270120\nRRULE:FREQ=DAILY\n")]);
    let mut f = open(&s, "r", false, StorageFormat::New);
    assert_eq!(f.values().due, "");
    let mut v = f.values();
    v.repeat = "weekly".into();
    f.set_values(v);
    let changes = f.changes(today(), &[]).unwrap();
    assert!(
        changes.iter().all(|c| !matches!(c, Change::Due(_))),
        "{changes:?}"
    );
    assert!(changes.iter().any(|c| matches!(c, Change::Repeat(Some(_)))));
}

const LAST_DAY: &str = "DUE;VALUE=DATE:20261231\nRRULE:FREQ=MONTHLY;BYMONTHDAY=-1\n";
/// The last day of December, moved to the 28th on its own.
const MOVED: &str = "DUE;VALUE=DATE:20261228\nRRULE:FREQ=MONTHLY;BYMONTHDAY=-1\n\
    X-TWYDO-SERIES-DUE;VALUE=DATE;X-TWYDO-FOR=20261228:20261231\n";

fn now() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 12, 1, 9, 0, 0).unwrap()
}

fn date(d: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(2026, 12, d).unwrap()
}

fn on(d: u32) -> Due {
    Due::Date(date(d))
}

fn at(d: u32, hour: u32) -> Due {
    Due::Time(date(d).and_hms_opt(hour, 0, 0).unwrap())
}

fn save(changes: Vec<Change>, to: Option<&str>) -> Op {
    Op::Save {
        uid: "t".into(),
        changes,
        to: to.map(str::to_string),
    }
}

fn decide(body: &str, op: Op) -> DueSave {
    due_save(&snap_of(&[("t", body)]), op)
}

#[test]
fn due_save_asks() {
    let title = Change::Summary("Renamed".into());
    let op = save(vec![title.clone(), Change::Due(Some(on(28)))], Some("home"));
    let once = save(vec![title, Change::DueOnce(on(28))], Some("home"));
    assert_eq!(
        decide(LAST_DAY, op.clone()),
        DueSave::Ask { once, series: op }
    );
}

#[test]
fn due_save_asks_for_an_edit_too() {
    let edit = |c| Op::Edit {
        uid: "t".into(),
        changes: vec![c],
    };
    assert_eq!(
        decide(LAST_DAY, edit(Change::Due(Some(on(28))))),
        DueSave::Ask {
            once: edit(Change::DueOnce(on(28))),
            series: edit(Change::Due(Some(on(28)))),
        }
    );
}

#[test]
fn due_save_reads_the_due_in_the_configured_zone() {
    let body = "DUE;TZID=America/New_York:20261231T100000\nRRULE:FREQ=MONTHLY;BYMONTHDAY=-1\n";
    let at = |h| {
        let due = Due::Time(date(31).and_hms_opt(h, 0, 0).unwrap());
        save(vec![Change::Due(Some(due))], None)
    };
    // 10:00 in New York is shown as 16:00.
    assert_eq!(decide(body, at(16)), DueSave::Nothing);
    assert!(matches!(decide(body, at(10)), DueSave::Ask { .. }));
}

#[test]
fn due_save_does_not_ask() {
    let title = Change::Summary("Renamed".into());
    let moved = Change::Due(Some(on(28)));
    let weekly = twydo_core::repeatinput::parse("weekly", date(1), &[]).unwrap();
    let cases = [
        ("no due change", LAST_DAY, save(vec![title], None)),
        ("cleared", LAST_DAY, save(vec![Change::Due(None)], None)),
        (
            "repeat changed",
            LAST_DAY,
            save(vec![moved.clone(), Change::Repeat(weekly)], None),
        ),
        (
            "plain after done",
            "DUE;VALUE=DATE:20261231\nRRULE:FREQ=DAILY\nX-TWYDO-REPEAT-FROM:COMPLETION\n",
            save(vec![moved.clone()], None),
        ),
        (
            "no repeat",
            "DUE;VALUE=DATE:20261231\n",
            save(vec![moved.clone()], None),
        ),
        (
            "start but no due",
            "DTSTART;VALUE=DATE:20261220\nRRULE:FREQ=DAILY\n",
            save(vec![moved], None),
        ),
        (
            "new task",
            LAST_DAY,
            Op::Create(NewTask {
                due: Some(on(28)),
                ..NewTask::plain("work", "New")
            }),
        ),
    ];
    for (name, body, op) in cases {
        assert_eq!(decide(body, op.clone()), DueSave::Write(op), "{name}");
    }
}

#[test]
fn a_retyped_due_is_not_a_change() {
    let same = Change::Due(Some(on(28)));
    let title = Change::Summary("Renamed".into());
    assert_eq!(
        decide(MOVED, save(vec![title.clone(), same.clone()], None)),
        DueSave::Write(save(vec![title], None))
    );
    assert_eq!(
        decide(MOVED, save(vec![same.clone()], None)),
        DueSave::Nothing
    );
    assert_eq!(
        decide(MOVED, save(vec![same], Some("home"))),
        DueSave::Write(save(vec![], Some("home")))
    );
}

#[test]
fn a_retyped_timed_due_is_compared_with_its_time_and_zone() {
    let body = "DUE;TZID=Europe/Warsaw:20261228T090000\nRRULE:FREQ=DAILY\n";
    let op = |hour| save(vec![Change::Due(Some(at(28, hour)))], None);
    assert_eq!(decide(body, op(9)), DueSave::Nothing);
    assert!(matches!(decide(body, op(10)), DueSave::Ask { .. }));
    // Dropping the time is a change.
    assert!(matches!(
        decide(body, save(vec![Change::Due(Some(on(28)))], None)),
        DueSave::Ask { .. }
    ));
}

#[test]
fn due_save_back_to_the_series() {
    assert_eq!(
        decide(MOVED, save(vec![Change::Due(Some(on(31)))], None)),
        DueSave::Write(save(vec![Change::DueOnce(on(31))], None))
    );
}

#[test]
fn due_save_back_to_the_series_with_a_new_repeat_is_left_as_typed() {
    let weekly = twydo_core::repeatinput::parse("weekly", date(1), &[]).unwrap();
    let op = save(
        vec![Change::Due(Some(on(31))), Change::Repeat(weekly)],
        None,
    );
    assert_eq!(decide(MOVED, op.clone()), DueSave::Write(op));
}

#[test]
fn due_save_once_only() {
    // The second Tuesday, moved to a Friday.
    let body = "DUE;VALUE=DATE:20261208\nRRULE:FREQ=MONTHLY;BYDAY=2TU\n";
    let series = save(vec![Change::Due(Some(on(11)))], None);
    let s = snap_of(&[("t", body)]);
    let refused = twydo_core::admission::check(&s, &series, now()).unwrap_err();
    assert_eq!(
        due_save(&s, series),
        DueSave::OnceOnly {
            op: save(vec![Change::DueOnce(on(11))], None),
            why: refused.0,
        }
    );
}

#[test]
fn due_save_both_refused() {
    let body = "DTSTART;VALUE=DATE:20261220\nDUE;VALUE=DATE:20261231\n\
                RRULE:FREQ=MONTHLY;BYMONTHDAY=-1\n";
    let op = save(vec![Change::Due(Some(on(15)))], None);
    assert_eq!(decide(body, op.clone()), DueSave::Write(op));
}

#[test]
fn repeat_preview_uses_the_series_date() {
    let s = snap_of(&[("t", MOVED)]);
    let mut f = open(&s, "t", false, StorageFormat::New);
    let mut v = f.values();
    v.repeat = "monthly".into();
    f.set_values(v.clone());
    let preview = f.preview(Field::Repeat, noon(date(1)), &[], true).unwrap();
    assert!(preview.contains("on the 31st"), "{preview}");
    // A retyped due is the date the rule is read with.
    v.due = "2026-12-27".into();
    f.set_values(v);
    let preview = f.preview(Field::Repeat, noon(date(1)), &[], true).unwrap();
    assert!(preview.contains("on the 27th"), "{preview}");
}

#[test]
fn the_basis_carries_the_series_due() {
    let s = snap_of(&[("t", MOVED)]);
    let basis = open(&s, "t", false, StorageFormat::New).basis();
    assert_eq!(basis.series_due.as_deref(), Some("20261231"));
    let s = snap_of(&[(
        "t",
        "DUE;TZID=Europe/Warsaw:20261228T100000\nRRULE:FREQ=DAILY\n\
         X-TWYDO-SERIES-DUE;TZID=Europe/Warsaw;X-TWYDO-FOR=20261228T100000:20261231T090000\n",
    )]);
    let basis = open(&s, "t", false, StorageFormat::New).basis();
    assert_eq!(
        basis.series_due.as_deref(),
        Some("TZID=Europe/Warsaw:20261231T090000")
    );
}

#[test]
fn series_text_names_the_day_and_a_differing_time() {
    let text = |body: &str| {
        let s = snap_of(&[("t", body)]);
        series_text(&s.tasks[s.find("t").unwrap()], WARSAW)
    };
    assert_eq!(text(LAST_DAY), None);
    assert_eq!(text(MOVED).as_deref(), Some("31 Dec"));
    let timed = |due: &str| {
        format!(
            "DUE:{due}\nRRULE:FREQ=DAILY\n\
             X-TWYDO-SERIES-DUE;X-TWYDO-FOR={due}:20261231T090000\n"
        )
    };
    assert_eq!(
        text(&timed("20261228T100000")).as_deref(),
        Some("31 Dec 09:00")
    );
    assert_eq!(text(&timed("20261228T090000")).as_deref(), Some("31 Dec"));
    // Moved into the next year: the series date names its own.
    let next_year = MOVED.replace("20261228", "20270102");
    assert_eq!(text(&next_year).as_deref(), Some("31 Dec 2026"));
}

/// `s` as a client holds it off the wire: the tasks without their file bytes.
fn without_bytes(s: &Snapshot) -> Snapshot {
    let report = LoadReport {
        collections: s.collections.clone(),
        tasks: s.tasks.clone(),
        ..Default::default()
    };
    let out = Snapshot::new(report, s.config.clone());
    assert!(out.source(&out.tasks[0].path).is_none());
    out
}

#[test]
fn due_save_decides_without_file_bytes() {
    let second_tuesday = "DUE;VALUE=DATE:20261208\nRRULE:FREQ=MONTHLY;BYDAY=2TU\n";
    let due = |d| save(vec![Change::Due(Some(on(d)))], None);
    let starting = "DTSTART;VALUE=DATE:20261220\nDUE;VALUE=DATE:20261231\n\
                    RRULE:FREQ=MONTHLY;BYMONTHDAY=-1\n";
    for (name, body, op) in [
        ("ask", LAST_DAY, due(28)),
        ("once only", second_tuesday, due(11)),
        ("retyped", MOVED, due(28)),
        ("back to the series", MOVED, due(31)),
        ("due before the start", starting, due(15)),
    ] {
        let s = snap_of(&[("t", body)]);
        assert_eq!(
            due_save(&without_bytes(&s), op.clone()),
            due_save(&s, op),
            "{name}"
        );
    }
    let s = without_bytes(&snap_of(&[("t", LAST_DAY)]));
    assert!(matches!(due_save(&s, due(28)), DueSave::Ask { .. }));
    let s = without_bytes(&snap_of(&[("t", second_tuesday)]));
    assert!(matches!(due_save(&s, due(11)), DueSave::OnceOnly { .. }));
}

/// The Repeat preview of task `body` after typing `due`, `start` (kept when empty) and `repeat`.
fn repeat_preview(body: &str, due: &str, start: &str, repeat: &str) -> String {
    let s = snap_of(&[("t", body)]);
    let mut f = open(&s, "t", false, StorageFormat::New);
    let mut v = f.values();
    for (field, text) in [(&mut v.due, due), (&mut v.start, start)] {
        if !text.is_empty() {
            *field = text.into();
        }
    }
    v.repeat = repeat.into();
    f.set_values(v);
    f.preview(Field::Repeat, noon(date(1)), &[], true).unwrap()
}

#[test]
fn repeat_preview_names_the_day_the_rule_is_saved_with() {
    // Shown as 02:00 on the 16th.
    let evening = "DUE;TZID=America/New_York:20270115T200000\n";
    assert_eq!(
        repeat_preview(evening, "", "", "monthly"),
        "→ Monthly on the 15th · from due date (15 Jan in America/New_York)"
    );
    assert_eq!(
        repeat_preview(evening, "2027-01-20 2am", "", "monthly"),
        "→ Monthly on the 19th · from due date (19 Jan in America/New_York)"
    );
    // The same day in both zones needs no zone.
    assert_eq!(
        repeat_preview(evening, "2027-01-20 16:00", "", "monthly"),
        "→ Monthly on the 20th · from due date"
    );
    // 00:30 on the 16th in Warsaw.
    assert_eq!(
        repeat_preview("DUE:20270115T233000Z\n", "", "", "monthly"),
        "→ Monthly on the 15th · from due date (15 Jan in UTC)"
    );
    assert_eq!(
        repeat_preview("DTSTART:20270115T233000Z\n", "", "", "monthly"),
        "→ Monthly on the 15th · from start date (15 Jan in UTC)"
    );
}

#[test]
fn repeat_preview_counts_a_moved_due_from_the_stored_series_day() {
    let moved = "DUE;TZID=America/New_York:20270120T200000\nRRULE:FREQ=MONTHLY;BYMONTHDAY=15\n\
        X-TWYDO-SERIES-DUE;TZID=America/New_York;X-TWYDO-FOR=20270120T200000:20270115T200000\n";
    let want = "→ Monthly on the 15th · from due date (15 Jan in America/New_York)";
    assert_eq!(repeat_preview(moved, "", "", "monthly"), want);
    // The shown due in other words is still the shown due.
    assert_eq!(repeat_preview(moved, "2027-01-21 2am", "", "monthly"), want);
}

#[test]
fn repeat_preview_refuses_a_rule_the_due_is_not_on() {
    // Friday in New York, shown as Saturday.
    let evening = "DUE;TZID=America/New_York:20270115T200000\n";
    let refused = repeat_preview(evening, "", "", "every sat");
    assert!(
        refused.ends_with("the due is not on this repeat's day"),
        "{refused}"
    );
    assert!(repeat_preview(evening, "", "", "every fri").starts_with("→ "));
}

#[test]
fn due_save_leaves_a_moved_due_typed_again() {
    let body = "DUE:20271031T013000Z\nRRULE:FREQ=DAILY\n\
        X-TWYDO-SERIES-DUE;X-TWYDO-FOR=20271031T013000Z:20271030T013000Z\n";
    let shown = NaiveDate::from_ymd_opt(2027, 10, 31).unwrap();
    let due = Due::Time(shown.and_hms_opt(2, 30, 0).unwrap());
    assert_eq!(
        decide(body, save(vec![Change::Due(Some(due))], None)),
        DueSave::Nothing
    );
}

/// The Repeat preview of task `body` after typing `due` and `start`, the rule left alone.
fn kept_preview(body: &str, due: Option<&str>, start: Option<&str>) -> String {
    let s = snap_of(&[("t", body)]);
    let mut f = open(&s, "t", false, StorageFormat::New);
    let mut v = f.values();
    v.due = due.map_or(v.due, str::to_string);
    v.start = start.map_or(v.start, str::to_string);
    f.set_values(v);
    f.preview(Field::Repeat, noon(date(1)), &[], true).unwrap()
}

#[test]
fn repeat_preview_shows_what_a_date_edit_writes() {
    // A start alone takes the rule along without a question.
    let start = "DTSTART;TZID=America/New_York:20270115T200000\n\
        RRULE:FREQ=MONTHLY;BYMONTHDAY=15\n";
    assert_eq!(
        kept_preview(start, None, Some("2027-01-20 02:00")),
        "→ Monthly on the 19th · from start date (19 Jan in America/New_York)"
    );
    // A yearly rule keeps its own date for "only this one".
    let yearly = "DUE;VALUE=DATE:20270115\nRRULE:FREQ=YEARLY;BYMONTH=1;BYMONTHDAY=15\n";
    let both = kept_preview(yearly, Some("2027-02-03"), None);
    let (once, series) = both.split_once("; this and future: ").expect(&both);
    assert!(once.contains("15") && !once.contains("Feb"), "{both}");
    assert!(series.contains("3") && series.contains("Feb"), "{both}");
    // The same rule either way, or a time alone, needs one description.
    for (body, due) in [
        ("DUE;VALUE=DATE:20270115\nRRULE:FREQ=DAILY\n", "2027-01-20"),
        (
            "DUE:20270115T100000\nRRULE:FREQ=MONTHLY;BYMONTHDAY=15\n",
            "2027-01-15 11:00",
        ),
    ] {
        let p = kept_preview(body, Some(due), None);
        assert!(!p.contains("this and future"), "{p}");
    }
    // The series cannot go to a Thursday, so the rule stays.
    let fridays = "DUE;VALUE=DATE:20270115\nRRULE:FREQ=WEEKLY;BYDAY=FR\n";
    assert_eq!(
        kept_preview(fridays, Some("2027-01-14"), None),
        kept_preview(fridays, None, None)
    );
}

#[test]
fn repeat_preview_compares_what_the_save_writes() {
    let both = |body: &str, due: &str| {
        let p = kept_preview(body, Some(due), None);
        let (once, series) = p.split_once("; this and future: ").expect(&p);
        (once.to_string(), series.to_string())
    };
    // Only the time changes, but the last day of February becomes the 28th of every month.
    let last = "DUE;TZID=America/New_York:20270228T100000\nRRULE:FREQ=MONTHLY;BYMONTHDAY=-1\n";
    let (once, series) = both(last, "2027-02-28 17:00");
    assert!(once.contains("last day"), "{once}");
    assert_eq!(series, "Monthly on the 28th");
    // The 30th, on the last day of February, is not a rule for the 28th.
    let clamped = "DUE;TZID=America/New_York:20270228T200000\n\
        RRULE:FREQ=MONTHLY;BYMONTHDAY=28,29,30;BYSETPOS=-1\n";
    let (once, series) = both(clamped, "2027-03-29 02:00");
    assert!(once.contains("on the 30th"), "{once}");
    assert_eq!(series, "Monthly on the 28th (28 Mar in America/New_York)");
    // Nor is 29 February one for the 28th.
    let leap = "DUE;VALUE=DATE:20270228\nRRULE:FREQ=YEARLY;BYMONTH=2;BYMONTHDAY=-1\n";
    let (once, series) = both(leap, "2028-02-28");
    assert!(once.contains("29 Feb"), "{once}");
    assert_eq!(series, "Yearly on 28 Feb");
}

#[test]
fn repeat_preview_names_no_day_that_depends_on_the_answer() {
    let body = "DUE;TZID=America/New_York:20270115T200000\nRRULE:FREQ=WEEKLY;INTERVAL=2\n";
    assert!(kept_preview(body, None, None).ends_with("(15 Jan in America/New_York)"));
    let moved = kept_preview(body, Some("2027-01-19 02:00"), None);
    assert_eq!(moved, "→ Bi-weekly · from due date");
}

#[test]
fn repeat_preview_ends_on_the_last_day_in_the_zone_of_the_due() {
    let body = "DUE;TZID=America/New_York:20270115T090000\n\
        RRULE:FREQ=MONTHLY;BYMONTHDAY=15;UNTIL=20270701T035959Z\n";
    // A date due writes UNTIL=20270630.
    for due in [None, Some("2027-01-15")] {
        let p = kept_preview(body, due, None);
        assert!(p.contains("until 30 Jun 2027"), "{p}");
        assert!(!p.contains("this and future"), "{p}");
    }
}

// Custom fields.

const DUE: &str = "DUE;VALUE=DATE:20261228\nRRULE:FREQ=MONTHLY;BYMONTHDAY=28\n";
const NEXT: &str = "DUE;VALUE=DATE:20270128\nRRULE:FREQ=MONTHLY;BYMONTHDAY=28\n\
    X-TWYDO-OCCURRENCE:next\n";

fn once(name: &str, value: &str) -> String {
    format!("X-TWYDO-FIELD;X-NAME={name};X-PER=OCCURRENCE:{value}\n")
}

fn every(name: &str, value: &str) -> String {
    format!("X-TWYDO-FIELD;X-NAME={name};X-PER=SERIES:{value}\n")
}

fn unknown(name: &str, value: &str) -> String {
    format!("X-TWYDO-FIELD;X-NAME={name}:{value}\n")
}

/// The card of the task with `head` and `fields`, opened on file revision `rev`.
fn card(head: &str, fields: &str, rev: &str) -> Form {
    let s = snap_of(&[("t", &format!("{head}{fields}"))]);
    open(&s, "t", false, StorageFormat::New).with_file(Some(rev), false)
}

/// The card on the task before it was completed.
fn before(fields: &str) -> Form {
    card(DUE, fields, "r1")
}

/// The saved version of the same occurrence, changed meanwhile.
fn saved(fields: &str) -> Form {
    card(DUE, fields, "r2")
}

/// The saved version after the occurrence was completed.
fn advanced(fields: &str) -> Form {
    card(NEXT, fields, "r2")
}

fn type_in(f: &mut Form, row: usize, value: &str) {
    *f.row_text_mut(row).unwrap() = value.into();
}

fn add(f: &mut Form, name: &str, value: &str) -> usize {
    f.custom.adding = name.into();
    let row = f.finish_name().unwrap();
    type_in(f, row, value);
    row
}

fn changes(f: &Form) -> Vec<Change> {
    f.changes(today(), &[]).unwrap()
}

fn set(name: &str, value: Option<&str>, per: Option<Per>, stamp: Option<&str>) -> Change {
    Change::SetField {
        name: name.into(),
        value: value.map(str::to_string),
        per,
        occurrence: stamp.map(str::to_string),
    }
}

fn remove(name: &str, stamp: Option<&str>) -> Change {
    Change::RemoveField {
        name: name.into(),
        occurrence: stamp.map(str::to_string),
    }
}

fn remove_at(index: u32, rev: &str) -> Change {
    Change::RemoveFieldAt {
        index,
        rev: rev.into(),
    }
}

fn expired(texts: &[&str]) -> Rebased {
    Rebased {
        expired: texts.iter().map(|t| t.to_string()).collect(),
        ..Default::default()
    }
}

fn overlapped(names: &[&str]) -> Rebased {
    Rebased {
        field_overlap: names.iter().map(|t| t.to_string()).collect(),
        ..Default::default()
    }
}

fn lost(names: &[&str]) -> Rebased {
    Rebased {
        field_dropped: names.iter().map(|t| t.to_string()).collect(),
        ..Default::default()
    }
}

fn rows(f: &Form) -> Vec<(&str, &str, Option<Per>)> {
    f.custom
        .rows
        .iter()
        .map(|r| (r.name.as_str(), r.value.as_str(), r.per))
        .collect()
}

const THIS: Option<Per> = Some(Per::Occurrence);
const EVERY: Option<Per> = Some(Per::Series);

#[test]
fn a_card_has_a_row_per_field() {
    let f = before(&format!("{}{}", once("Amount", "1"), unknown("Ref", "x")));
    assert_eq!(rows(&f), [("Amount", "1", THIS), ("Ref", "", None)]);
    assert_eq!(f.custom.rows[1].unclear, Some(Unclear::Kind));
    assert!(f.custom.show_add);
    assert!(!before("").custom.show_add);
    assert!(!f.is_dirty());
    assert_eq!(f.save(today(), &[]), Err(NO_CHANGES.into()));
}

#[test]
fn a_save_writes_only_changed_fields() {
    let head = format!("{DUE}X-TWYDO-OCCURRENCE:now\n");
    let fields = format!(
        "{}{}{}{}",
        once("Amount", "1"),
        every("Supplier", "a@example"),
        every("Old", "x"),
        unknown("Ref", "x")
    );
    let mut f = card(&head, &fields, "r1");
    f.remove_row(3).unwrap();
    f.remove_row(2).unwrap();
    type_in(&mut f, 0, "214");
    add(&mut f, "Invoice", "");
    f.toggle_kind(1).unwrap();
    let now = Some("now");
    assert_eq!(
        changes(&f),
        [
            remove_at(3, "r1"),
            remove("Old", now),
            set("Amount", Some("214"), None, now),
            set("Supplier", None, THIS, now),
            set("Invoice", Some(""), THIS, now),
        ]
    );
    f.title = "Renamed".into();
    assert_eq!(changes(&f)[0], Change::Summary("Renamed".into()));
    // Typed back, a value is no change.
    let mut f = card(&head, &fields, "r1");
    type_in(&mut f, 0, "2");
    type_in(&mut f, 0, "1");
    f.toggle_kind(1).unwrap();
    f.toggle_kind(1).unwrap();
    assert_eq!(changes(&f), []);
}

#[test]
fn a_name_without_a_finished_field_is_refused() {
    let mut f = before("");
    f.custom.adding = " Amount ".into();
    assert_eq!(
        f.save(today(), &[]),
        Err("finish the new field \"Amount\" with Enter, or clear it".into())
    );
    f.custom.adding = "  ".into();
    assert_eq!(f.save(today(), &[]), Err(NO_CHANGES.into()));
}

#[test]
fn a_pasted_field_splits_at_the_first_colon() {
    let mut f = before("");
    assert_eq!(f.paste_field("Pay by: 12:30: noon"), Ok(Some(0)));
    assert_eq!(rows(&f), [("Pay by", "12:30: noon", THIS)]);
    assert_eq!(f.custom.adding, "");
    assert_eq!(f.paste_field("Amo"), Ok(None));
    assert_eq!(f.custom.adding, "Amo");
    assert_eq!(f.paste_field("unt:\t214.50\r\nPLN\n"), Ok(Some(1)));
    assert_eq!(rows(&f)[1], ("Amount", "214.50 PLN", THIS));
}

#[test]
fn a_bad_or_used_name_is_refused_and_kept_as_typed() {
    let mut f = before(&once("Amount", "1"));
    for name in [" amount ", "a=b", "   ", &"x".repeat(31)] {
        f.custom.adding = name.into();
        assert!(f.finish_name().is_err(), "{name}");
        assert_eq!(f.custom.adding, name);
    }
    f.custom.adding = "Pay".into();
    assert!(f.paste_field("ment; x: 1").is_err());
    assert!(f.paste_field(&format!(" by: {}", "x".repeat(501))).is_err());
    assert_eq!(f.custom.adding, "Pay");
    assert_eq!(f.custom.rows.len(), 1);

    let full: String = (0..20).map(|i| once(&format!("f{i}"), "")).collect();
    let mut f = before(&full);
    f.custom.adding = "more".into();
    assert_eq!(f.finish_name(), Err("a task has at most 20 fields".into()));
}

#[test]
fn a_removed_and_added_name_starts_again() {
    let mut f = before(&once("Amount", "1"));
    f.remove_row(0).unwrap();
    add(&mut f, "amount", "1");
    assert_eq!(
        changes(&f),
        [remove("Amount", None), set("amount", Some("1"), THIS, None),]
    );
    // A new row that is removed again leaves no trace.
    let mut f = before("");
    add(&mut f, "Amount", "1");
    f.remove_row(0).unwrap();
    assert_eq!(changes(&f), []);
}

#[test]
fn giving_a_kind_starts_empty() {
    let mut f = card("", &unknown("Ref", "old"), "r1");
    assert!(f.row_text_mut(0).is_err());
    assert!(!f.shows_kind());
    f.toggle_kind(0).unwrap();
    assert_eq!(rows(&f), [("Ref", "", THIS)]);
    assert_eq!(changes(&f), [set("Ref", Some(""), THIS, None)]);
    type_in(&mut f, 0, "new");
    assert_eq!(changes(&f), [set("Ref", Some("new"), THIS, None)]);
    assert_eq!(
        f.toggle_kind(0),
        Err("only a repeating task has every-time fields".into())
    );
}

#[test]
fn the_kind_is_shown_where_something_repeats() {
    assert!(before("").shows_kind());
    let mut f = card("", "", "r1");
    assert!(!f.shows_kind());
    assert!(f.clone().with_file(None, true).shows_kind());
    f.repeat = "daily".into();
    assert!(f.shows_kind());
}

#[test]
fn a_doubled_or_badly_named_field_can_only_be_removed() {
    let fields = format!(
        "{}{}{}",
        once("Amount", "1"),
        every("amount", "2"),
        every("\"a=b\"", "3")
    );
    let mut f = before(&fields);
    for row in 0..3 {
        assert!(f.row_text_mut(row).is_err(), "{row}");
        assert!(f.toggle_kind(row).is_err(), "{row}");
    }
    let mut without = f.clone().with_file(None, false);
    assert!(without.remove_row(0).is_err());
    assert_eq!(without.custom.rows.len(), 3);
    f.remove_row(1).unwrap();
    f.custom.adding = "Amount".into();
    assert!(f.finish_name().is_err());
    f.remove_row(0).unwrap();
    // Both removed: the name is free only after the save.
    assert!(f.finish_name().is_err());
    f.custom.adding.clear();
    assert_eq!(changes(&f), [remove_at(1, "r1"), remove_at(0, "r1")]);
}

#[test]
fn fields_make_the_card_dirty() {
    let f = before(&once("Amount", "1"));
    let dirty = |edit: &dyn Fn(&mut Form)| {
        let mut f = f.clone();
        edit(&mut f);
        f.is_dirty()
    };
    assert!(dirty(&|f| type_in(f, 0, "2")));
    assert!(dirty(&|f| f.toggle_kind(0).unwrap()));
    assert!(dirty(&|f| f.remove_row(0).unwrap()));
    assert!(dirty(&|f| f.custom.adding = "Ref".into()));
    assert!(dirty(&|f| {
        add(f, "Ref", "");
    }));
    assert!(!dirty(&|f| f.custom.adding = " ".into()));
}

#[test]
fn an_edit_of_an_untouched_field_is_carried() {
    let fields = format!("{}{}", once("Amount", "1"), unknown("Ref", "x"));
    let mut f = before(&fields);
    type_in(&mut f, 0, "214");
    f.custom.adding = "Inv".into();
    let (mut onto, r) = f.rebase(saved(&fields));
    assert_eq!(r, Rebased::default());
    assert_eq!(onto.custom.adding, "Inv");
    onto.custom.adding.clear();
    assert_eq!(changes(&onto), [set("Amount", Some("214"), None, None)]);
}

#[test]
fn an_every_time_edit_survives_a_completion() {
    let fields = format!("{}{}", every("Supplier", "a"), every("Old", "x"));
    let mut f = before(&fields);
    type_in(&mut f, 0, "b");
    f.remove_row(1).unwrap();
    add(&mut f, "Ref", "7");
    f.toggle_kind(1).unwrap();
    let (onto, r) = f.rebase(advanced(&fields));
    assert_eq!(r, Rebased::default());
    let next = Some("next");
    assert_eq!(
        changes(&onto),
        [
            remove("Old", next),
            set("Supplier", Some("b"), None, next),
            set("Ref", Some("7"), EVERY, next),
        ]
    );
}

#[test]
fn this_time_typing_is_not_carried_to_the_next_occurrence() {
    let fields = format!(
        "{}{}{}",
        once("Amount", "1"),
        once("Code", "c"),
        every("Note", "n")
    );
    let emptied = format!(
        "{}{}{}",
        once("Amount", ""),
        once("Code", ""),
        every("Note", "n")
    );
    let mut f = before(&fields);
    type_in(&mut f, 0, "214");
    f.remove_row(1).unwrap();
    f.toggle_kind(1).unwrap();
    add(&mut f, "Invoice", "");
    let (onto, r) = f.rebase(advanced(&emptied));
    assert_eq!(
        r,
        expired(&[
            "removing Code was for 28 Dec, now completed",
            "Amount 214 was for 28 Dec, now completed",
            "the kind of Note was for 28 Dec, now completed",
            "Invoice — was for 28 Dec, now completed",
        ])
    );
    assert_eq!(onto.save(today(), &[]), Err(NO_CHANGES.into()));

    // Without a due there is no day to name.
    let mut f = card("", &once("Amount", "1"), "r1");
    type_in(&mut f, 0, "214");
    let (_, r) = f.rebase(card("X-TWYDO-OCCURRENCE:next\n", &once("Amount", ""), "r2"));
    assert_eq!(
        r,
        expired(&["Amount 214 was for an occurrence that is now completed"])
    );
}

#[test]
fn a_field_changed_on_both_sides_is_named() {
    let mut f = before(&once("Amount", "1"));
    type_in(&mut f, 0, "214");
    let (onto, r) = f.rebase(saved(&once("Amount", "99")));
    assert_eq!(r, overlapped(&["Amount"]));
    assert_eq!(changes(&onto), [set("Amount", Some("214"), None, None)]);
    // Only what was changed here replaces what is saved.
    let mut f = before(&once("Amount", "1"));
    f.toggle_kind(0).unwrap();
    let (onto, r) = f.rebase(saved(&once("Amount", "99")));
    assert_eq!(r, overlapped(&["Amount"]));
    assert_eq!(changes(&onto), [set("Amount", None, EVERY, None)]);
}

#[test]
fn a_field_removed_elsewhere_is_added_again_with_its_kind() {
    let mut f = before(&every("Supplier", "a"));
    type_in(&mut f, 0, "b");
    // Also when the occurrence was completed: nothing about it is this time.
    for (onto, stamp) in [(saved(""), None), (advanced(""), Some("next"))] {
        let (onto, r) = f.rebase(onto);
        assert_eq!(r, overlapped(&["Supplier"]));
        assert_eq!(changes(&onto), [set("Supplier", Some("b"), EVERY, stamp)]);
    }
    // A removal of what is gone already is nothing to write.
    let mut f = before(&every("Supplier", "a"));
    f.remove_row(0).unwrap();
    let (onto, r) = f.rebase(saved(""));
    assert_eq!(r, Rebased::default());
    assert_eq!(changes(&onto), []);
}

#[test]
fn a_value_already_saved_writes_nothing() {
    let mut f = before(&once("Amount", "1"));
    type_in(&mut f, 0, "214");
    add(&mut f, "Ref", "7");
    let (onto, r) = f.rebase(saved(&format!(
        "{}{}",
        once("Amount", "214"),
        once("Ref", "7")
    )));
    assert_eq!(r, Rebased::default());
    assert_eq!(changes(&onto), []);
}

#[test]
fn a_name_added_on_both_sides_is_named() {
    let mut f = before("");
    add(&mut f, "Ref", "7");
    let (onto, r) = f.rebase(saved(&once("ref", "8")));
    assert_eq!(r, overlapped(&["Ref"]));
    assert_eq!(rows(&onto), [("ref", "7", THIS)]);
    assert_eq!(changes(&onto), [set("ref", Some("7"), None, None)]);
}

#[test]
fn a_field_now_doubled_or_unclear_is_not_written() {
    let doubled = format!("{}{}", once("Amount", "1"), once("Amount", "2"));
    for now in [doubled, unknown("Amount", "1")] {
        let mut f = before(&once("Amount", "1"));
        type_in(&mut f, 0, "214");
        let (onto, r) = f.rebase(saved(&now));
        assert_eq!(r, lost(&["your Amount 214 could not be kept"]), "{now}");
        assert_eq!(changes(&onto), []);
        let mut f = before(&once("Amount", "1"));
        f.remove_row(0).unwrap();
        let (onto, r) = f.rebase(saved(&now));
        assert_eq!(r, lost(&["removing Amount could not be kept"]), "{now}");
        assert_eq!(changes(&onto), []);
    }
}

#[test]
fn a_kind_change_that_cannot_be_kept_is_named_as_one() {
    let mut f = before(&once("Amount", "1"));
    f.toggle_kind(0).unwrap();
    let doubled = format!("{}{}", once("Amount", "1"), once("Amount", "2"));
    let (_, r) = f.rebase(saved(&doubled));
    assert_eq!(r, lost(&["the kind of Amount could not be kept"]));
}

#[test]
fn a_removal_by_position_needs_the_same_file() {
    let fields = unknown("Ref", "x");
    let mut f = card("", &fields, "r1");
    f.remove_row(0).unwrap();
    let (onto, r) = f.rebase(card("", &fields, "r1"));
    assert_eq!(r, Rebased::default());
    assert_eq!(changes(&onto), [remove_at(0, "r1")]);
    let (onto, r) = f.rebase(card("", &fields, "r2"));
    assert_eq!(r, lost(&["removing Ref could not be kept"]));
    assert_eq!(changes(&onto), []);
    // Across a completion it was that occurrence's.
    let (_, r) = f.rebase(card("X-TWYDO-OCCURRENCE:next\n", &fields, "r2"));
    assert_eq!(
        r,
        expired(&["removing Ref was for an occurrence that is now completed"])
    );
}

#[test]
fn a_series_edit_expires_when_the_field_became_this_time() {
    let text = "Code b was for 28 Dec, now completed";
    // Became this time.
    let mut f = before(&every("Code", "a"));
    type_in(&mut f, 0, "b");
    let (onto, r) = f.rebase(advanced(&once("Code", "")));
    assert_eq!(r, expired(&[text]));
    assert_eq!(changes(&onto), []);
    // Was this time, is every time now; and was this time, removed there.
    for now in [every("Code", ""), String::new()] {
        let mut f = before(&once("Code", "a"));
        type_in(&mut f, 0, "b");
        let (onto, r) = f.rebase(advanced(&now));
        assert_eq!(r, expired(&[text]), "{now:?}");
        assert_eq!(changes(&onto), []);
    }
}

#[test]
fn a_removed_and_added_name_is_two_changes_in_a_rebase() {
    let mut f = before(&once("Amount", "214"));
    f.remove_row(0).unwrap();
    add(&mut f, "Amount", "214");
    let (onto, r) = f.rebase(advanced(&once("Amount", "")));
    assert_eq!(
        r,
        expired(&[
            "removing Amount was for 28 Dec, now completed",
            "Amount 214 was for 28 Dec, now completed",
        ])
    );
    assert_eq!(changes(&onto), []);
    // Also when the new one was made every time.
    f.toggle_kind(0).unwrap();
    let (onto, r) = f.rebase(advanced(&every("Amount", "")));
    assert_eq!(r.expired.len(), 2);
    assert_eq!(changes(&onto), []);

    // On the same occurrence both are carried, over a value changed meanwhile.
    let mut f = before(&once("Amount", "1"));
    f.remove_row(0).unwrap();
    add(&mut f, "Amount", "99");
    let (onto, r) = f.rebase(saved(&once("Amount", "99")));
    assert_eq!(r, overlapped(&["Amount"]));
    assert_eq!(
        changes(&onto),
        [
            remove("Amount", None),
            set("Amount", Some("99"), THIS, None)
        ]
    );
}

#[test]
fn an_expired_amount_is_not_written_by_a_second_save() {
    let mut f = before(&once("Amount", ""));
    type_in(&mut f, 0, "214");
    let (onto, r) = f.rebase(advanced(&once("Amount", "")));
    assert_eq!(r, expired(&["Amount 214 was for 28 Dec, now completed"]));
    assert_eq!(onto.save(today(), &[]), Err(NO_CHANGES.into()));
    let (again, r) = onto.rebase(advanced(&once("Amount", "")));
    assert_eq!(r, Rebased::default());
    assert_eq!(again.save(today(), &[]), Err(NO_CHANGES.into()));
}

#[test]
fn a_carried_amount_still_expires_when_the_field_became_every_time() {
    let every_now = saved(&every("Amount", ""));
    let changed = |edit: &dyn Fn(&mut Form)| {
        let mut f = before(&once("Amount", ""));
        edit(&mut f);
        // First refused for a change on the same occurrence, then for a completion.
        let (onto, _) = f.rebase(every_now.clone());
        assert_ne!(changes(&onto), []);
        let (onto, r) = onto.rebase(advanced(&every("Amount", "")));
        assert_eq!(changes(&onto), []);
        r.expired
    };
    assert_eq!(
        changed(&|f| type_in(f, 0, "214")),
        ["Amount 214 was for 28 Dec, now completed"]
    );
    assert_eq!(
        changed(&|f| {
            f.remove_row(0).unwrap();
            add(f, "Amount", "214");
        })
        .len(),
        2
    );
}

/// A repeating task `t` with an empty amount, on disk.
fn bill() -> OwnEnv {
    let text = format!(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VTODO\r\nUID:t\r\nSUMMARY:t\r\n{}\
         END:VTODO\r\nEND:VCALENDAR\r\n",
        format!("{DUE}{}", once("Amount", "")).replace('\n', "\r\n")
    );
    OwnEnv::from_files(&[("work", "t", &text)])
}

#[test]
fn an_expired_amount_stays_off_after_the_completed_copy_is_reopened() {
    let env = bill();
    let mut store = env.store();
    let open_live = || {
        let s = env.snap();
        let i = s.find("t").unwrap();
        Form::open(&s.tasks[i], false, WARSAW).with_file(s.rev(i), false)
    };
    let mut f = open_live();
    type_in(&mut f, 0, "214");
    store
        .apply(&env.snap(), &Op::Complete { uid: "t".into() }, now())
        .unwrap();
    // The write made from the old card is refused by the core too.
    let stale = f.save(today(), &[]).unwrap();
    assert!(store.apply(&env.snap(), &stale, now()).is_err());

    let (onto, r) = f.rebase(open_live());
    assert_eq!(r, expired(&["Amount 214 was for 28 Dec, now completed"]));
    let snap = env.snap();
    let copy = snap
        .tasks
        .iter()
        .find(|t| t.uid != "t")
        .unwrap()
        .uid
        .clone();
    store
        .apply(&snap, &Op::Reopen { uid: copy }, now())
        .unwrap();
    let (again, r) = onto.rebase(open_live());
    assert_eq!(r, Rebased::default());
    assert_eq!(again.save(today(), &[]), Err(NO_CHANGES.into()));
}

#[test]
fn an_edit_expires_when_the_saved_field_is_unclear_after_a_completion() {
    let mut f = before(&every("Code", "a"));
    type_in(&mut f, 0, "b");
    let (onto, r) = f.rebase(advanced(&unknown("Code", "a")));
    assert_eq!(r, expired(&["Code b was for 28 Dec, now completed"]));
    assert_eq!(changes(&onto), []);
}

#[test]
fn the_store_accepts_what_the_card_saves() {
    let env = bill();
    let mut store = env.store();
    let open_live = || {
        let s = env.snap();
        let i = s.find("t").unwrap();
        Form::open(&s.tasks[i], false, WARSAW).with_file(s.rev(i), false)
    };
    let mut f = open_live();
    f.paste_field("Ref: 7").unwrap();
    type_in(&mut f, 0, "214");
    store
        .apply(&env.snap(), &f.save(today(), &[]).unwrap(), now())
        .unwrap();
    let mut f = open_live();
    assert_eq!(rows(&f), [("Amount", "214", THIS), ("Ref", "7", THIS)]);
    f.remove_row(0).unwrap();
    add(&mut f, "Amount", "99");
    f.toggle_kind(0).unwrap();
    store
        .apply(&env.snap(), &f.save(today(), &[]).unwrap(), now())
        .unwrap();
    assert_eq!(
        rows(&open_live()),
        [("Ref", "7", EVERY), ("Amount", "99", THIS)]
    );
}

#[test]
fn a_field_left_by_a_removed_twin_is_edited_only_after_the_save() {
    let refused = Err("save first, then edit \"amount\"".to_string());
    for twin in [every("amount", "2"), unknown("amount", "2")] {
        let fields = format!("{}{twin}", once("Amount", "1"));
        let mut f = before(&fields);
        f.remove_row(0).unwrap();
        assert_eq!(f.row_text_mut(0).map(|_| ()), refused);
        assert_eq!(f.toggle_kind(0), refused);
        // The twin can go too.
        f.remove_row(0).unwrap();
        assert_eq!(changes(&f).len(), 2);
    }
}

#[test]
fn removing_one_twin_saves_and_frees_the_other() {
    let left = "X-TWYDO-FIELD;X-NAME=amount;X-PER=SERIES;X-OTHER=kept:2";
    let text = format!(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VTODO\r\nUID:t\r\nSUMMARY:t\r\n\
         X-TWYDO-FIELD;X-NAME=Amount;X-PER=OCCURRENCE:1\r\n{left}\r\n\
         END:VTODO\r\nEND:VCALENDAR\r\n"
    );
    let env = OwnEnv::from_files(&[("work", "t", &text)]);
    let mut store = env.store();
    let open_live = || {
        let s = env.snap();
        let i = s.find("t").unwrap();
        Form::open(&s.tasks[i], false, WARSAW).with_file(s.rev(i), false)
    };
    let mut f = open_live();
    f.remove_row(0).unwrap();
    store
        .apply(&env.snap(), &f.save(today(), &[]).unwrap(), now())
        .unwrap();
    let saved = env.file("work/t.ics");
    assert!(saved.contains(&format!("\r\n{left}\r\n")), "{saved}");
    assert!(!saved.contains("X-NAME=Amount"), "{saved}");
    let mut f = open_live();
    type_in(&mut f, 0, "3");
    store
        .apply(&env.snap(), &f.save(today(), &[]).unwrap(), now())
        .unwrap();
    assert_eq!(rows(&open_live()), [("amount", "3", EVERY)]);
}

#[test]
fn a_kind_and_value_given_to_an_unknown_field_expire_after_a_completion() {
    let mut f = before(&unknown("Ref", "old"));
    f.toggle_kind(0).unwrap();
    type_in(&mut f, 0, "7");
    let (onto, r) = f.rebase(advanced(&unknown("Ref", "old")));
    assert_eq!(r, expired(&["Ref 7 was for 28 Dec, now completed"]));
    assert_eq!(changes(&onto), []);
}

fn open_tagged(body: &str) -> Form {
    open(&snap_of(&[("t", body)]), "t", false, StorageFormat::New)
}

fn env_of(body: &str) -> OwnEnv {
    let text = format!(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VTODO\r\nUID:t\r\nSUMMARY:t\r\n{}\r\n\
         END:VTODO\r\nEND:VCALENDAR\r\n",
        body.replace('\n', "\r\n")
    );
    OwnEnv::from_files(&[("work", "t", &text)])
}

fn live_card(env: &OwnEnv) -> Form {
    Form::open(&env.task("t"), false, WARSAW)
}

fn write(env: &OwnEnv, op: &Op) {
    env.store().apply(&env.snap(), op, now()).unwrap();
}

/// Change the tags of `t` as another client would.
fn elsewhere(env: &OwnEnv, add: &[&str], remove: &[&str]) {
    let added = add.iter().map(|n| Change::AddTag { name: (*n).into() });
    let removed = remove
        .iter()
        .map(|n| Change::RemoveTag { name: (*n).into() });
    write(env, &save(removed.chain(added).collect(), None));
}

fn tag_add(name: &str) -> Change {
    Change::AddTag { name: name.into() }
}

fn tag_remove(name: &str) -> Change {
    Change::RemoveTag { name: name.into() }
}

#[test]
fn untouched_draft_writes_nothing() {
    let mut f = open_tagged("CATEGORIES:Home,pay later\n");
    assert_eq!(f.tags.text, "Home, pay later");
    assert!(f.tags.kept().is_empty());
    assert!(!f.tags.is_dirty() && !f.is_dirty());
    assert_eq!(f.tags.typed(), Vec::<String>::new());
    assert_eq!(f.save(today(), &[]), Err(NO_CHANGES.into()));

    // Spacing, order, a repeat and a changed capital are no change.
    f.tags.text = " PAY LATER ,home,, Home,".into();
    assert!(!f.is_dirty());
    assert_eq!(f.tags.changes(), Ok(vec![]));

    let bare = open_tagged("");
    assert_eq!(bare.tags.text, "");
}

#[test]
fn title_edit_keeps_unusual_tags() {
    let lines = [
        r"CATEGORIES;LANGUAGE=en:home\,work,#urgent",
        r"CATEGORIES:two\nlines,a tag that is far longer than thirty characters",
    ];
    let env = env_of(&lines.join("\n"));
    let mut f = live_card(&env);
    assert_eq!(
        f.tags.text,
        "a tag that is far longer than thirty characters"
    );
    f.title = "Renamed".into();
    assert_eq!(
        f.changes(today(), &[]),
        Ok(vec![Change::Summary("Renamed".into())])
    );
    write(&env, &f.save(today(), &[]).unwrap());
    let saved = env.file("work/t.ics").replace("\r\n ", "");
    for line in lines {
        assert!(saved.contains(&format!("\r\n{line}\r\n")), "{saved}");
    }
}

#[test]
fn comma_tag_is_kept_apart() {
    let mut f = open_tagged("CATEGORIES:home\\,work,#urgent,two\\nlines,plain\n");
    assert_eq!(f.tags.text, "plain");
    assert_eq!(f.tags.kept(), ["home,work", "#urgent", "two\nlines"]);
    assert!(!f.is_dirty());

    // Clearing the text removes what the row holds, not the kept ones.
    f.tags.text.clear();
    assert_eq!(f.tags.changes(), Ok(vec![tag_remove("plain")]));

    let only_kept = open_tagged("CATEGORIES:home\\,work\n");
    assert_eq!(only_kept.tags.text, "");
    assert_eq!(only_kept.tags.kept(), ["home,work"]);
}

#[test]
fn leading_hash_is_dropped() {
    let mut f = open_tagged("CATEGORIES:open,#urgent\n");
    f.tags.text = "#open, #paid, # due".into();
    assert_eq!(f.tags.changes(), Ok(vec![tag_add("paid"), tag_add("due")]));
    assert_eq!(f.tags.typed(), ["+#paid", "+#due"]);

    // A name equal to a kept tag is no change.
    f.tags.text = "open, ##urgent".into();
    assert_eq!(f.tags.changes(), Ok(vec![]));
    assert!(!f.is_dirty());
}

#[test]
fn only_new_names_are_checked() {
    let long = "a tag that is far longer than thirty characters";
    let mut f = open_tagged(&format!("CATEGORIES:{long},open\n"));
    f.tags.text = format!("{long}, paid");
    assert_eq!(
        f.tags.changes(),
        Ok(vec![tag_remove("open"), tag_add("paid")])
    );
    assert_eq!(f.tags.typed(), ["\u{2212}#open", "+#paid"]);
    assert_eq!(
        f.changes(today(), &[]),
        Ok(vec![tag_remove("open"), tag_add("paid")])
    );

    let bad = "b".repeat(31);
    f.tags.text = format!("{long}, open, {bad}");
    let why = "tags: a tag has at most 30 characters";
    assert_eq!(f.tags.changes(), Err(why.into()));
    assert_eq!(f.save(today(), &[]), Err(why.into()));
    assert!(f.is_dirty());
    assert_eq!(f.tags.typed(), [format!("+#{bad}")]);
}

#[test]
fn rebase_merges_both_sides() {
    let mut mine = open_tagged("CATEGORIES:a,b\n");
    mine.tags.text = "b, c".into();
    let (card, r) = mine.rebase(open_tagged("CATEGORIES:d,C\n"));
    assert_eq!(card.tags.text, "d, C");
    assert_eq!(r, Rebased::default());
    assert!(!card.tags.is_dirty());

    let (card, _) = mine.rebase(open_tagged("CATEGORIES:d,a,x\\,y\n"));
    assert_eq!(card.tags.text, "d, c");
    assert_eq!(card.tags.kept(), ["x,y"]);
    assert_eq!(card.tags.changes(), Ok(vec![tag_remove("a"), tag_add("c")]));

    // Text left alone takes the saved tags as they are.
    let untouched = open_tagged("CATEGORIES:a\n");
    let (card, _) = untouched.rebase(open_tagged(""));
    assert_eq!(card.tags.text, "");
    assert!(!card.is_dirty());
}

#[test]
fn rebase_keeps_invalid_text() {
    let bad = "b".repeat(31);
    let mut mine = open_tagged("CATEGORIES:a\n");
    mine.tags.text = format!("a, ##x, {bad}");
    let (card, _) = mine.rebase(open_tagged("CATEGORIES:a,d\n"));
    assert_eq!(card.tags.text, format!("a, d, ##x, {bad}"));
    assert_eq!(
        card.tags.changes(),
        Err("tags: a tag cannot start with #".into())
    );
}

#[test]
fn second_save_after_rebase() {
    let env = env_of("CATEGORIES:a,b");
    let mut mine = live_card(&env);
    mine.tags.text = "b, c".into();
    elsewhere(&env, &["d", "c"], &[]);
    let (mine, _) = mine.rebase(live_card(&env));
    assert_eq!(mine.tags.text, "b, d, c");
    assert_eq!(mine.tags.changes(), Ok(vec![tag_remove("a")]));

    // The task changes again before the second save.
    elsewhere(&env, &["e"], &["b"]);
    let (mine, _) = mine.rebase(live_card(&env));
    assert_eq!(mine.tags.text, "d, c, e");
    write(&env, &mine.save(today(), &[]).unwrap());
    assert_eq!(env.task("t").tags, ["d", "c", "e"]);
}

#[test]
fn expired_amount_does_not_drop_tags() {
    let env = env_of(
        "DUE;VALUE=DATE:20261228\nRRULE:FREQ=DAILY\nCATEGORIES:a\n\
         X-TWYDO-FIELD;X-NAME=Amount;X-PER=OCCURRENCE:214",
    );
    let mut mine = live_card(&env);
    mine.row_text_mut(0).unwrap().push('5');
    mine.tags.text = "a, paid".into();
    write(&env, &Op::Complete { uid: "t".into() });
    let (mine, r) = mine.rebase(live_card(&env));
    assert_eq!(r.expired.len(), 1, "{r:?}");
    assert_eq!(mine.tags.text, "a, paid");
    assert_eq!(mine.changes(today(), &[]), Ok(vec![tag_add("paid")]));
}

#[test]
fn new_task_gets_tags() {
    let mut f = new_form(None, StorageFormat::New);
    f.tags.text = "#paid, Paid, pay later".into();
    assert_eq!(created(&f).tags, ["paid", "pay later"]);

    f.tags.text = "#, ,".into();
    assert_eq!(created(&f).tags, Vec::<String>::new());
    f.tags.text = "b".repeat(31);
    assert!(f.save(today(), &[]).unwrap_err().starts_with("tags: "));

    // The core refuses more than the limit, and writes nothing.
    let env = env_of("");
    let many: Vec<String> = (0..21).map(|n| format!("t{n}")).collect();
    f.tags.text = many.join(", ");
    let files = env.files();
    let refused = env
        .store()
        .apply(&env.snap(), &f.save(today(), &[]).unwrap(), now());
    let why = format!("{:?}", refused.unwrap_err());
    assert!(why.contains("at most 20 tags"), "{why}");
    assert_eq!(env.files(), files);
}
