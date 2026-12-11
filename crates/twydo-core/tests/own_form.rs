//! The edit form on the new format: layouts, and a repeat anchored on the due, else the
//! start, never made due. Synthetic fixtures.

use std::fs;

use chrono::NaiveDate;
use chrono_tz::Tz;
use twydo_core::config::{Config, StorageFormat};
use twydo_core::edit::{Change, Op};
use twydo_core::form::{Field, Form, NewTarget};
use twydo_core::model::TaskKind;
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
        parent_kind: parent.map(|_| TaskKind::Task),
        due_today: false,
    }
}

fn new_form(parent: Option<&str>, format: StorageFormat) -> Form {
    Form::new_task(target(parent), "New".into(), WARSAW).with_format(format)
}

fn open(s: &Snapshot, uid: &str, item_of: Option<TaskKind>, format: StorageFormat) -> Form {
    Form::open(&s.tasks[s.find(uid).unwrap()], item_of, WARSAW).with_format(format)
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
        open(&s, "t", Some(TaskKind::Task), new).fields(),
        [Title, Due, Start, Repeat, Alert, Notes]
    );
    assert_eq!(
        open(&s, "t", None, new).fields(),
        [Title, List, Due, Start, Repeat, Alert, Notes]
    );
    // Legacy keeps its Type.
    let legacy = StorageFormat::Legacy;
    assert_eq!(
        new_form(None, legacy).fields(),
        [Title, List, Type, Due, Start, Repeat, Notes]
    );
    assert!(open(&s, "t", None, legacy).fields().contains(&Type));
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
    let mut f = open(&s, "r", None, StorageFormat::New);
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

#[test]
fn legacy_still_makes_a_new_repeat_due_today() {
    let mut f = new_form(None, StorageFormat::Legacy);
    let mut v = f.values();
    v.repeat = "daily".into();
    f.set_values(v);
    assert_eq!(created(&f).due, Some(twydo_core::edit::Due::Date(today())));
}
