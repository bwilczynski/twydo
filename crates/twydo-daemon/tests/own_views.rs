//! Views, task results and the generation check on the new format. Synthetic fixtures from
//! `twydo-core/tests/data/own`.

mod common;

use std::fs;

use chrono::{TimeZone, Utc};
use common::{FakeClock, Fixture, TestDaemon};
use serde_json::{Value, json};
use twydo_core::config::{ListPrefs, SortField, StorageFormat};
use twydo_core::edit::Op;
use twydo_daemon::protocol::views::{SectionKey, ViewRow, ViewsGetResult, ViewsListResult};
use twydo_daemon::protocol::wire::{WireSnapshot, from_wire};

fn data(case: &str) -> String {
    format!(
        "{}/../twydo-core/tests/data/own/{case}",
        env!("CARGO_MANIFEST_DIR")
    )
}

/// The core fixture `case` copied into a fresh vdir.
fn fixture(case: &str) -> Fixture {
    let fx = Fixture::new(&[]);
    for list in fs::read_dir(data(case)).unwrap() {
        let list = list.unwrap();
        for file in fs::read_dir(list.path()).unwrap() {
            let file = file.unwrap();
            fx.write(
                &format!(
                    "{}/{}",
                    list.file_name().to_string_lossy(),
                    file.file_name().to_string_lossy()
                ),
                &fs::read_to_string(file.path()).unwrap(),
            );
        }
    }
    fx
}

/// 2027-01-15 10:00 in Warsaw.
fn clock() -> std::sync::Arc<FakeClock> {
    FakeClock::at(Utc.with_ymd_and_hms(2027, 1, 15, 9, 0, 0).unwrap())
}

fn start(fx: &Fixture, format: StorageFormat) -> TestDaemon {
    let mut cfg = fx.config();
    cfg.storage.format = format;
    cfg.timezone = Some("Europe/Warsaw".into());
    let mut later = ListPrefs::default();
    later.sort.field = SortField::Start;
    cfg.lists.insert("later".to_string(), later);
    TestDaemon::start_cfg(fx, cfg, |o| o.clock = clock())
}

fn get(td: &TestDaemon, view: &str) -> ViewsGetResult {
    td.client()
        .call("views.get", json!({ "view": view }))
        .unwrap()
}

fn rows_in(v: &ViewsGetResult, key: SectionKey) -> Vec<&ViewRow> {
    v.sections
        .iter()
        .filter(|s| s.group == key)
        .flat_map(|s| s.rows.iter())
        .collect()
}

fn all_rows(v: &ViewsGetResult) -> Vec<&ViewRow> {
    v.sections.iter().flat_map(|s| s.rows.iter()).collect()
}

fn row<'a>(v: &'a ViewsGetResult, uid: &str) -> &'a ViewRow {
    all_rows(v)
        .into_iter()
        .find(|r| r.uid == uid)
        .unwrap_or_else(|| panic!("no row {uid}"))
}

#[test]
fn today_counts_and_sidebar_follow_the_one_predicate() {
    let fx = fixture("views");
    let td = start(&fx, StorageFormat::New);
    let today = get(&td, "today");
    assert_eq!(today.open_count, 7);
    let list: ViewsListResult = td.client().call("views.list", json!({})).unwrap();
    let item = |name: &str| -> (usize, usize) {
        list.entries
            .iter()
            .find_map(|e| match e {
                twydo_daemon::protocol::views::ViewsEntry::View(i) if i.name == name => {
                    Some((i.open_count, i.due_count))
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("no entry {name}"))
    };
    assert_eq!(item("Today"), (7, 5));
    assert!(
        list.entries.iter().all(|e| !matches!(e,
            twydo_daemon::protocol::views::ViewsEntry::View(i) if i.name == "Scheduled")),
        "no Scheduled in the sidebar"
    );
}

#[test]
fn scheduled_is_refused_without_writing() {
    let fx = fixture("views");
    let td = start(&fx, StorageFormat::New);
    let before = common::snapshot(&td.client()).revision;
    let err = td
        .client()
        .call::<_, Value>("views.get", json!({"view": "scheduled"}))
        .unwrap_err();
    assert_eq!(
        common::kind(&err),
        twydo_daemon::protocol::rpc::ErrorKind::Invalid
    );
    assert_eq!(common::snapshot(&td.client()).revision, before);
}

#[test]
fn the_dashboard_shows_each_today_root_once_and_the_future_start_in_upcoming() {
    let fx = fixture("views");
    let td = start(&fx, StorageFormat::New);
    let today = get(&td, "today");
    let roots: Vec<String> = today
        .sections
        .iter()
        .flat_map(|s| {
            s.rows
                .iter()
                .filter(|r| r.depth == 0)
                .map(|r| r.uid.clone())
        })
        .collect();
    assert_eq!(roots.len(), 7, "{roots:?}");
    let dash = get(&td, "dashboard");
    let mut shown: Vec<String> = rows_in(&dash, SectionKey::Overdue)
        .into_iter()
        .chain(rows_in(&dash, SectionKey::Today))
        .filter(|r| r.depth == 0)
        .map(|r| r.uid.clone())
        .collect();
    shown.sort();
    let mut want = roots.clone();
    want.sort();
    assert_eq!(shown, want, "each exactly once");
    let all: Vec<&str> = all_rows(&dash).iter().map(|r| r.uid.as_str()).collect();
    for uid in &roots {
        assert_eq!(all.iter().filter(|u| *u == uid).count(), 1, "{uid}");
    }
    let upcoming: Vec<&str> = dash
        .sections
        .iter()
        .filter(|s| {
            !matches!(
                s.group,
                SectionKey::Overdue
                    | SectionKey::Today
                    | SectionKey::Tomorrow
                    | SectionKey::DayAfterTomorrow
                    | SectionKey::Completed
            )
        })
        .flat_map(|s| s.rows.iter().map(|r| r.uid.as_str()))
        .collect();
    assert!(upcoming.contains(&"future-start-due-5d"), "{upcoming:?}");
}

#[test]
fn rows_and_task_details_carry_the_family_facts() {
    let fx = fixture("views");
    let td = start(&fx, StorageFormat::New);
    let today = get(&td, "today");
    let parent = row(&today, "parent");
    let count = parent.subtasks.expect("subtasks");
    assert_eq!((count.done, count.total), (1, 3));
    let family = parent.family.expect("family");
    assert_eq!((family.open_subtasks, family.addable), (2, true));
    let all = get(&td, "all");
    let r = row(&all, "future-start-due-5d");
    assert!(r.starts.is_some(), "a due task whose start is ahead");
    let detail: Value = td
        .client()
        .call("tasks.get", json!({"uid": "sub-undated"}))
        .unwrap();
    assert_eq!(detail["task"]["family"]["addable"], json!(false));
    assert!(detail["task"].get("kind").is_none());
    let detail: Value = td
        .client()
        .call("tasks.get", json!({"uid": "parent"}))
        .unwrap();
    assert_eq!(detail["task"]["subtasks"], json!({"done": 1, "total": 3}));
    assert_eq!(detail["task"]["family"]["open_subtasks"], json!(2));
}

#[test]
fn an_orphan_row_names_its_reason_and_takes_no_subtask() {
    let fx = fixture("orphan");
    let td = start(&fx, StorageFormat::New);
    let all = get(&td, "all");
    let r = row(&all, "orphan");
    assert_eq!(r.blocked.as_deref(), Some("parent not found"));
    assert_eq!(r.family.map(|f| f.addable), Some(false));
}

#[test]
fn the_wire_snapshot_keeps_the_family_facts_for_a_repaired_display() {
    let fx = fixture("views");
    let td = start(&fx, StorageFormat::New);
    let snap: WireSnapshot = td.client().call("snapshot.get", json!({})).unwrap();
    let family = |w: &WireSnapshot, uid: &str| {
        w.tasks
            .iter()
            .find(|t| t.task.uid == uid)
            .and_then(|t| t.family)
    };
    let parent = family(&snap, "parent").expect("family on the wire");
    assert_eq!((parent.open_subtasks, parent.addable), (2, true));
    let back = from_wire(snap.clone());
    let at = |uid: &str| back.family(back.find(uid).unwrap());
    assert_eq!(at("parent"), Some(parent));
    assert_eq!(at("sub-undated").map(|f| f.addable), Some(false));
}

#[test]
fn a_repaired_display_keeps_the_files_own_family_on_the_wire() {
    let fx = Fixture::new(&[
        ("work", "top", "Top", None),
        ("work", "mid", "Mid", Some("top")),
        ("work", "deep", "Deep", Some("mid")),
    ]);
    let td = start(&fx, StorageFormat::New);
    let snap: WireSnapshot = td.client().call("snapshot.get", json!({})).unwrap();
    let back = from_wire(snap);
    let top = back.find("top").unwrap();
    // The display shows the third level under the top task; the files do not.
    assert_eq!(back.children(top).len(), 2, "display repaired");
    let f = back.family(top).expect("family");
    assert_eq!((f.open_subtasks, f.addable), (1, true));
    assert_eq!(
        back.family(back.find("deep").unwrap()).map(|f| f.addable),
        Some(false)
    );
    // Completing the middle task completes only itself, so it promises no open subtasks, and
    // every count equals what the completion would actually change beside the task.
    let mid = back.family(back.find("mid").unwrap()).expect("family");
    assert_eq!(mid.open_subtasks, 0);
    let now = Utc.with_ymd_and_hms(2030, 1, 1, 0, 0, 0).unwrap();
    // The effects need the files' bytes, which the wire does not carry: load them.
    let mut cfg = fx.config();
    cfg.storage.format = StorageFormat::New;
    let loaded = twydo_core::vdir::load_as(&fx.vdir(), StorageFormat::New, cfg.tz()).unwrap();
    let local = twydo_core::views::Snapshot::new(loaded, cfg);
    for uid in ["top", "mid"] {
        let promised = back.family(back.find(uid).unwrap()).unwrap().open_subtasks;
        let fx = twydo_core::own::effects(&local, &Op::Complete { uid: uid.into() }, now).unwrap();
        assert_eq!(
            promised as usize,
            fx.changed.len() - 1,
            "{uid} promises what completion changes"
        );
    }
}

fn form_call(td: &TestDaemon, params: Value) -> Value {
    td.client().call("tasks.form", params).unwrap()
}

fn new_params(values: Value) -> Value {
    json!({"new": {"collection": "work", "parent": null, "due": null}, "values": values})
}

fn values(title: &str, due: &str, start: &str, repeat: &str) -> Value {
    json!({"title": title, "list": "work", "due": due, "start": start,
           "repeat": repeat, "alert": "", "notes": ""})
}

fn work_with(files: &[(&str, &str)]) -> Fixture {
    let fx = Fixture::new(&[]);
    for (uid, body) in files {
        fx.write(
            &format!("work/{uid}.ics"),
            &format!(
                "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//twydo test//EN\r\nBEGIN:VTODO\r\n\
                 UID:{uid}\r\nSUMMARY:{uid}\r\n{}END:VTODO\r\nEND:VCALENDAR\r\n",
                body.replace('\n', "\r\n")
            ),
        );
    }
    fx
}

#[test]
fn the_form_keeps_a_start_only_repeat_without_a_due() {
    let fx = work_with(&[("anchor", "")]);
    let td = start(&fx, StorageFormat::New);
    let r = form_call(&td, new_params(values("Water", "", "2027-01-20", "daily")));
    assert_eq!(r["error"], Value::Null, "{r}");
    let task = &r["op"]["Create"];
    assert_eq!(task["due"], Value::Null);
    assert!(!task["start"].is_null());
    assert!(!task["repeat"].is_null());
    assert_eq!(r["form"]["fields"][2], json!("due"), "no Type field: {r}");
}

#[test]
fn the_form_refuses_a_repeat_with_no_date() {
    let fx = work_with(&[("anchor", "")]);
    let td = start(&fx, StorageFormat::New);
    let r = form_call(&td, new_params(values("Water", "", "", "daily")));
    assert!(r["op"].is_null(), "{r}");
    assert!(
        r["error"]
            .as_str()
            .is_some_and(|e| e.contains("date first")),
        "{r}"
    );
}

#[test]
fn the_form_refuses_a_start_at_or_after_the_due() {
    let fx = work_with(&[("anchor", "")]);
    let td = start(&fx, StorageFormat::New);
    let r = form_call(
        &td,
        new_params(values("Plan", "2027-01-20", "2027-01-25", "")),
    );
    assert!(r["op"].is_null(), "{r}");
    assert!(
        r["error"]
            .as_str()
            .is_some_and(|e| e.contains("before the due")),
        "{r}"
    );
    let ok = form_call(
        &td,
        new_params(values("Plan", "2027-01-25", "2027-01-20", "")),
    );
    assert_eq!(ok["error"], Value::Null, "{ok}");
    assert!(ok["op"].is_object());
}

#[test]
fn the_form_refuses_clearing_a_due_an_alert_depends_on() {
    let fx = work_with(&[(
        "alerted",
        "DUE:20270120T120000\nBEGIN:VALARM\nACTION:DISPLAY\nTRIGGER;RELATED=END:PT0S\nEND:VALARM\n",
    )]);
    let td = start(&fx, StorageFormat::New);
    let open = form_call(&td, json!({"uid": "alerted"}));
    assert_eq!(open["error"], json!("no changes"), "{open}");
    let mut v = open["form"]["values"].clone();
    v["due"] = json!("");
    let r = form_call(
        &td,
        json!({"uid": "alerted", "initial": open["form"]["values"], "opened": open["form"]["basis"], "values": v}),
    );
    assert!(r["op"].is_null(), "{r}");
    assert!(
        r["error"].as_str().is_some_and(|e| e.contains("alert")),
        "{r}"
    );
}

#[test]
fn the_form_returns_the_editors_notices() {
    let fx = work_with(&[("anchor", "")]);
    let td = start(&fx, StorageFormat::New);
    let r = form_call(
        &td,
        new_params(values("Plan", "2027-01-25", "2027-01-20 09:00", "")),
    );
    assert_eq!(r["error"], Value::Null, "{r}");
    assert_eq!(
        r["notices"],
        json!(["The start time was dropped: the due date has no time."]),
        "{r}"
    );
    let clean = form_call(
        &td,
        new_params(values("Plan", "2027-01-25", "2027-01-20", "")),
    );
    assert!(clean.get("notices").is_none(), "{clean}");
}

#[test]
fn a_start_only_repeat_never_names_a_due_date() {
    let fx = work_with(&[
        (
            "timed",
            "DTSTART;TZID=Europe/Warsaw:20270120T090000\nRRULE:FREQ=DAILY;UNTIL=20270301T100000Z\n",
        ),
        ("yearly", "DTSTART;VALUE=DATE:20270314\nRRULE:FREQ=YEARLY\n"),
    ]);
    let td = start(&fx, StorageFormat::New);
    // A date-time UNTIL cannot round-trip through the field, so the rule is kept.
    let r: Value = td
        .client()
        .call("tasks.get", json!({"uid": "timed"}))
        .unwrap();
    let repeat = r["form"]["previews"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["field"] == "repeat")
        .map(|p| p["text"].as_str().unwrap().to_string())
        .expect("repeat preview");
    assert!(repeat.contains("(kept)"), "{repeat}");
    assert!(repeat.contains("from start date"), "{repeat}");
    assert!(!repeat.contains("due"), "{repeat}");
    // The detail line counts a start-only yearly rule from the start date.
    let r: Value = td
        .client()
        .call("tasks.get", json!({"uid": "yearly"}))
        .unwrap();
    let text = r["task"]["repeat"].as_str().unwrap();
    assert!(text.contains("14 Mar") || text.contains("Mar 14"), "{text}");
}

#[test]
fn the_form_refuses_a_move_the_writer_would_refuse_for_a_read_only_child() {
    let fx = work_with(&[
        ("p", ""),
        (
            "c",
            "RELATED-TO;RELTYPE=PARENT:p\nX-TWYDO-ORDER:1\nRDATE:20270401T100000Z\n",
        ),
        ("q", ""),
        (
            "d",
            "RELATED-TO;RELTYPE=PARENT:q\nX-TWYDO-ORDER:1\nSTATUS:CANCELLED\n",
        ),
    ]);
    fx.write("other/displayname", "Other");
    let td = start(&fx, StorageFormat::New);
    let move_to_other = |uid: &str| {
        let open = form_call(&td, json!({"uid": uid}));
        let mut v = open["form"]["values"].clone();
        v["list"] = json!("other");
        form_call(
            &td,
            json!({"uid": uid, "initial": open["form"]["values"], "opened": open["form"]["basis"], "values": v}),
        )
    };
    let r = move_to_other("p");
    assert!(r["op"].is_null(), "{r}");
    assert!(
        r["error"]
            .as_str()
            .is_some_and(|e| e.starts_with("subtask \"c\" is read-only")),
        "{r}"
    );
    // A cancelled-only child travels with its parent.
    let r = move_to_other("q");
    assert_eq!(r["error"], Value::Null, "{r}");
    assert!(r["op"].is_object(), "{r}");
}

#[test]
fn the_form_edits_a_due_in_another_zone() {
    // Warsaw is configured: shown as 02:00 on 21 January.
    let fx = work_with(&[(
        "away",
        "DUE;TZID=America/New_York:20270120T200000\nRRULE:FREQ=MONTHLY;BYMONTHDAY=20\n",
    )]);
    let td = start(&fx, StorageFormat::New);
    let open = form_call(&td, json!({"uid": "away"}));
    let initial = &open["form"]["values"];
    assert_eq!(initial["due"], json!("2027-01-21 02:00"), "{open}");
    let send = |due: &str| {
        let mut v = initial.clone();
        v["due"] = json!(due);
        form_call(
            &td,
            json!({"uid": "away", "initial": initial, "opened": open["form"]["basis"], "values": v}),
        )
    };
    let same = send("2027-01-21 2am");
    assert!(same["op"].is_null(), "{same}");

    let moved = send("2027-01-23 02:00");
    let repeat = |r: &Value| {
        let previews = r["form"]["previews"].as_array().unwrap();
        let repeat = previews.iter().find(|p| p["field"] == "repeat").unwrap();
        repeat["text"].as_str().unwrap().to_string()
    };
    assert_eq!(
        repeat(&open),
        "→ Monthly on the 20th · from due date (20 Jan in America/New_York) (kept)"
    );
    // What each answer to "which occurrences?" leaves or writes.
    assert_eq!(
        repeat(&moved),
        "→ Monthly on the 20th · from due date (20 Jan in America/New_York) (kept); \
         this and future: Monthly on the 22nd (22 Jan in America/New_York)"
    );
    let series: Op = serde_json::from_value(moved["op"].clone()).unwrap();
    common::submit(&td.client(), series).unwrap();
    let s = fx.read("work/away.ics");
    assert!(
        s.contains("DUE;TZID=America/New_York:20270122T200000"),
        "{s}"
    );
    assert!(s.contains("BYMONTHDAY=22"), "{s}");
}
