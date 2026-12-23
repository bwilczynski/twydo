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
