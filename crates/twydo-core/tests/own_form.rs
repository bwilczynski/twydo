//! The edit form on the new format: layouts, and a repeat anchored on the due, else the
//! start, never made due. Synthetic fixtures.

use std::fs;

use chrono::{DateTime, NaiveDate, TimeZone, Utc};
use chrono_tz::Tz;
use twydo_core::config::{Config, StorageFormat};
use twydo_core::details::series_text;
use twydo_core::edit::{Change, Due, NewTask, Op};
use twydo_core::form::{Field, Form, NewTarget};
use twydo_core::own::{DueSave, due_save};
use twydo_core::vdir::LoadReport;
use twydo_core::vdir::load_as;
use twydo_core::views::Snapshot;

const WARSAW: Tz = Tz::Europe__Warsaw;

fn today() -> NaiveDate {
    NaiveDate::from_ymd_opt(2027, 1, 15).unwrap()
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
    let preview = f.preview(Field::Repeat, today(), &[], true).unwrap();
    assert!(preview.contains("start"), "{preview}");
}

#[test]
fn a_repeat_with_a_due_names_the_due_and_with_no_date_says_so() {
    let mut f = new_form(None, StorageFormat::New);
    let mut v = f.values();
    v.repeat = "daily".into();
    f.set_values(v.clone());
    assert!(
        f.preview(Field::Repeat, today(), &[], true)
            .unwrap()
            .contains("due or start")
    );
    // The form itself does not invent a due; the editor refuses the missing anchor.
    assert!(created(&f).due.is_none());
    v.due = "2027-01-20".into();
    f.set_values(v);
    let preview = f.preview(Field::Repeat, today(), &[], true).unwrap();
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
    let preview = f.preview(Field::Repeat, date(1), &[], true).unwrap();
    assert!(preview.contains("on the 31st"), "{preview}");
    // A retyped due is the date the rule is read with.
    v.due = "2026-12-27".into();
    f.set_values(v);
    let preview = f.preview(Field::Repeat, date(1), &[], true).unwrap();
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
    f.preview(Field::Repeat, date(1), &[], true).unwrap()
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
    f.preview(Field::Repeat, date(1), &[], true).unwrap()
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
