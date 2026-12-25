//! `tasks.get`: one task and its children for a thin client. Synthetic fixture content.

mod common;

use chrono::{TimeZone, Utc};
use common::{FakeClock, Fixture, TestDaemon, based, empty, kind, submit_at};
use serde_json::json;
use twydo_core::conflicts::{ConflictKind, ConflictStore, NewConflict, Side};
use twydo_core::details;
use twydo_core::edit::{Change, NewTask, Op};
use twydo_core::model::Per;
use twydo_core::store::bind_vdir_state;
use twydo_core::store::fsio::VdirLock;
use twydo_daemon::protocol::methods::{
    BasedOn, CheckParams, CheckResult, DaemonInfo, WriteOutcome, WriteResult,
};
use twydo_daemon::protocol::rpc::ErrorKind;
use twydo_daemon::protocol::tasks::{TaskDetail, TasksFormResult, TasksGetResult};
use twydo_daemon::protocol::wire::WireSnapshot;

fn ics(uid: &str, summary: &str, extra: &str) -> String {
    format!(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//synthetic//EN\r\nBEGIN:VTODO\r\nUID:{uid}\r\n\
         SUMMARY:{summary}\r\n{extra}END:VTODO\r\nEND:VCALENDAR\r\n"
    )
}

/// 2026-11-17 09:00 UTC.
fn morning() -> std::sync::Arc<FakeClock> {
    FakeClock::at(Utc.with_ymd_and_hms(2026, 11, 17, 9, 0, 0).unwrap())
}

fn fx() -> Fixture {
    let fx = Fixture::new(&[]);
    fx.write(
        "inbox/chk.ics",
        &ics(
            "chk",
            "Pack",
            "DUE:20261117T170000\r\n\
             DESCRIPTION:Bring the form\r\n",
        ),
    );
    for (uid, extra) in [
        ("i1", "RELATED-TO;RELTYPE=PARENT:chk\r\n"),
        (
            "i2",
            "RELATED-TO;RELTYPE=PARENT:chk\r\nDESCRIPTION:Mind the size\r\n",
        ),
        (
            "i3",
            "RELATED-TO;RELTYPE=PARENT:chk\r\nSTATUS:COMPLETED\r\nCOMPLETED:20261116T100000Z\r\n",
        ),
    ] {
        fx.write(
            &format!("inbox/{uid}.ics"),
            &ics(uid, &format!("Item {uid}"), extra),
        );
    }
    fx.write(
        "inbox/rep.ics",
        &ics(
            "rep",
            "Water plants",
            "DUE:20261117T180000\r\nRRULE:FREQ=DAILY\r\n\
             BEGIN:VALARM\r\nACTION:DISPLAY\r\nTRIGGER:-PT15M\r\nEND:VALARM\r\n",
        ),
    );
    fx
}

fn start(fx: &Fixture) -> TestDaemon {
    let mut cfg = fx.config();
    cfg.timezone = Some("UTC".into());
    TestDaemon::start_cfg(fx, cfg, |o| o.clock = morning())
}

fn get(td: &TestDaemon, uid: &str) -> TasksGetResult {
    td.client()
        .call("tasks.get", json!({ "uid": uid }))
        .unwrap()
}

#[test]
fn parent_with_children() {
    let fx = fx();
    let td = start(&fx);
    let r = get(&td, "chk");
    assert_eq!(r.task.due.as_deref(), Some("Today 17:00"));
    assert!(r.task.due_today);
    assert!(!r.task.overdue);
    assert_eq!(r.task.note.as_deref(), Some("Bring the form"));
    assert!(r.task.parent.is_none());
    let uids: Vec<_> = r.children.iter().map(|c| c.uid.as_str()).collect();
    assert_eq!(uids, ["i1", "i2", "i3"]);
    assert!(r.children[2].completed);
    assert!(!r.children[0].completed);
    assert!(r.children[1].has_note);
    assert!(!r.children[0].has_note);
    let c = td.client();
    let snap: WireSnapshot = c.call("snapshot.get", empty()).unwrap();
    let info: DaemonInfo = c.call("daemon.info", empty()).unwrap();
    assert_eq!(r.revision, snap.revision);
    assert_eq!(r.epoch, info.epoch);
}

#[test]
fn item_names_its_parent() {
    let td = start(&fx());
    let r = get(&td, "i1");
    let p = r.task.parent.expect("parent");
    assert_eq!(p.uid, "chk");
    assert_eq!(p.title, "Pack");
    assert!(r.children.is_empty());
}

#[test]
fn repeat_and_alerts_worded_like_the_tui() {
    let fx = fx();
    let td = start(&fx);
    let r = get(&td, "rep");
    let snap = fx.snapshot();
    let idx = snap.tasks.iter().position(|t| t.uid == "rep").unwrap();
    let t = &snap.tasks[idx];
    assert!(details::repeat_text(t, snap.tz()).is_some());
    assert_eq!(r.task.repeat, details::repeat_text(t, snap.tz()));
    assert_eq!(r.task.alerts, details::alert_lines(t, snap.tz()));
    assert_eq!(r.task.alerts.len(), 1);
}

#[test]
fn conflict_and_pending_flags() {
    let fx = fx();
    let text = ics("rep", "Water plants", "DUE:20261117T180000\r\n");
    ConflictStore::open_as(&fx.state(), twydo_core::config::StorageFormat::New)
        .unwrap()
        .record(
            NewConflict {
                uid: "rep".into(),
                collection: "inbox".into(),
                path: "inbox/rep.ics".into(),
                kind: ConflictKind::BothChanged,
                held: false,
                vdir_holds: Side::Remote,
                local: Some(text.clone()),
                remote: Some(text),
            },
            Utc::now(),
        )
        .unwrap();
    let cfg = fx.config();
    let state = bind_vdir_state(&cfg.state_dir(), &cfg.vdir).unwrap();
    let lock = VdirLock::exclusive(&state).unwrap();
    let op = Op::Edit {
        uid: "chk".into(),
        changes: vec![Change::Summary("Pack, queued".into())],
    };
    let at = Utc.with_ymd_and_hms(2026, 11, 9, 12, 0, 0).unwrap();
    common::queue_op(&cfg, &fx.snapshot(), &op, "edit", None, at);
    drop(lock);
    let _sync = VdirLock::shared(&state).unwrap();
    let td = start(&fx);
    assert!(get(&td, "rep").task.conflict);
    assert!(!get(&td, "rep").task.pending);
    let chk = get(&td, "chk");
    assert!(chk.task.pending);
    assert!(!chk.task.conflict);
    assert_eq!(chk.task.title, "Pack, queued");
}

#[test]
fn unknown_uid_is_invalid() {
    let td = start(&fx());
    let err = td
        .client()
        .call::<_, TasksGetResult>("tasks.get", json!({ "uid": "nope" }))
        .unwrap_err();
    assert_eq!(kind(&err), ErrorKind::Invalid);
}

fn field_names(r: &TasksGetResult) -> Vec<String> {
    r.form
        .fields
        .iter()
        .map(|f| {
            serde_json::to_value(f)
                .unwrap()
                .as_str()
                .unwrap()
                .to_string()
        })
        .collect()
}

fn preview_of(r: &TasksGetResult, field: &str) -> Option<String> {
    r.form
        .previews
        .iter()
        .find(|p| serde_json::to_value(p.field).unwrap() == field)
        .map(|p| p.text.clone())
}

#[test]
fn form_block_for_a_task() {
    let fx = Fixture::new(&[]);
    fx.write(
        "inbox/wk.ics",
        &ics(
            "wk",
            "Weekly",
            "DUE;VALUE=DATE:20261118\r\nRRULE:FREQ=WEEKLY\r\n",
        ),
    );
    let td = start(&fx);
    let r = get(&td, "wk");
    assert_eq!(
        field_names(&r),
        ["title", "list", "due", "start", "repeat", "alert", "notes"]
    );
    assert_eq!(r.form.values.due, "2026-11-18");
    assert!(!r.form.values.repeat.is_empty());
    assert!(preview_of(&r, "repeat").unwrap().starts_with('→'));
    assert!(r.form.alert_editable);
}

#[test]
fn form_block_for_a_subtask() {
    let fx = fx();
    let td = start(&fx);
    let r = get(&td, "i1");
    assert_eq!(
        field_names(&r),
        ["title", "due", "start", "repeat", "alert", "notes"]
    );
    assert!(r.form.basis.is_subtask);
}

#[test]
fn form_block_keeps_unwritable_rule() {
    let rule = "FREQ=MONTHLY;BYSETPOS=2;BYDAY=MO,TU";
    assert_eq!(twydo_core::repeatinput::to_text(rule, false), None);
    let fx = Fixture::new(&[]);
    fx.write(
        "inbox/kr.ics",
        &ics(
            "kr",
            "Odd rule",
            &format!("DUE;VALUE=DATE:20261118\r\nRRULE:{rule}\r\n"),
        ),
    );
    let td = start(&fx);
    let r = get(&td, "kr");
    assert_eq!(r.form.values.repeat, "");
    assert!(preview_of(&r, "repeat").unwrap().ends_with("(kept)"));
}

#[test]
fn form_block_alert_read_only() {
    let fx = Fixture::new(&[]);
    let alarm =
        |t: &str| format!("BEGIN:VALARM\r\nACTION:DISPLAY\r\nTRIGGER:{t}\r\nEND:VALARM\r\n");
    fx.write(
        "inbox/two.ics",
        &ics(
            "two",
            "Two alarms",
            &format!(
                "DUE:20261118T100000\r\n{}{}",
                alarm("-PT15M"),
                alarm("-PT1H")
            ),
        ),
    );
    let td = start(&fx);
    let r = get(&td, "two");
    assert!(!r.form.alert_editable);
}

fn form_call(td: &TestDaemon, params: serde_json::Value) -> TasksFormResult {
    td.client().call("tasks.form", params).unwrap()
}

fn values_of(r: &TasksGetResult) -> serde_json::Value {
    serde_json::to_value(&r.form.values).unwrap()
}

fn typed(r: &TasksGetResult, edits: serde_json::Value) -> serde_json::Value {
    let mut v = values_of(r);
    for (k, x) in edits.as_object().unwrap() {
        v[k] = x.clone();
    }
    v
}

fn fields_of(r: &TasksFormResult) -> Vec<String> {
    r.form
        .fields
        .iter()
        .map(|f| {
            serde_json::to_value(f)
                .unwrap()
                .as_str()
                .unwrap()
                .to_string()
        })
        .collect()
}

#[test]
fn form_previews_and_op_for_an_edit() {
    let td = start(&fx());
    let g = get(&td, "rep");
    let r = form_call(
        &td,
        json!({ "uid": "rep", "initial": values_of(&g), "values": typed(&g, json!({"due": "tomorrow"})) }),
    );
    let due = r
        .form
        .previews
        .iter()
        .find(|p| serde_json::to_value(p.field).unwrap() == "due")
        .unwrap();
    assert_eq!(due.text, "→ Wed 18 Nov");
    let op = serde_json::to_value(r.op.as_ref().unwrap()).unwrap();
    assert_eq!(op["Save"]["uid"], "rep");
    assert_eq!(op["Save"]["to"], serde_json::Value::Null);
    assert_eq!(op["Save"]["changes"].as_array().unwrap().len(), 1);
    assert!(op["Save"]["changes"][0].get("Due").is_some());
    assert!(!r.changed_since);
    assert!(r.rebased.is_none());
    assert_eq!(
        (r.revision, r.epoch.as_str()),
        (g.revision, g.epoch.as_str())
    );
}

#[test]
fn form_errors() {
    let td = start(&fx());
    let g = get(&td, "rep");
    let r = form_call(&td, json!({ "uid": "rep", "values": values_of(&g) }));
    assert!(r.op.is_none());
    assert_eq!(r.error.as_deref(), Some("no changes"));
    let r = form_call(
        &td,
        json!({ "uid": "rep", "values": typed(&g, json!({"title": ""})) }),
    );
    assert_eq!(r.error.as_deref(), Some("title must not be empty"));
    let r = form_call(
        &td,
        json!({ "uid": "rep", "values": typed(&g, json!({"due": "zzz"})) }),
    );
    assert!(r.op.is_none());
    assert!(r.error.unwrap().starts_with("due:"));
    let p = r
        .form
        .previews
        .iter()
        .find(|p| serde_json::to_value(p.field).unwrap() == "due")
        .unwrap();
    assert!(!p.text.starts_with('→'));
}

#[test]
fn form_for_a_new_task() {
    let td = start(&fx());
    let r = form_call(
        &td,
        json!({ "new": {"collection": "inbox", "due": "2026-11-17"} }),
    );
    assert_eq!(r.form.values.due, "today");
    assert!(!fields_of(&r).contains(&"alert".to_string()));
    assert!(r.op.is_none());
    let mut v = serde_json::to_value(&r.form.values).unwrap();
    v["title"] = json!("Synthetic new");
    let r = form_call(
        &td,
        json!({ "new": {"collection": "inbox", "due": "2026-11-17"}, "values": v }),
    );
    let op = serde_json::to_value(r.op.unwrap()).unwrap();
    assert_eq!(op["Create"]["due"], json!({"Date": "2026-11-17"}));
    // Another date is ignored.
    let r = form_call(
        &td,
        json!({ "new": {"collection": "inbox", "due": "2026-11-20"} }),
    );
    assert_eq!(r.form.values.due, "");
}

#[test]
fn form_for_a_new_item() {
    let td = start(&fx());
    let r = form_call(
        &td,
        json!({ "new": {"collection": "inbox", "parent": "chk"} }),
    );
    let mut v = serde_json::to_value(&r.form.values).unwrap();
    v["title"] = json!("Synthetic item");
    let r = form_call(
        &td,
        json!({ "new": {"collection": "inbox", "parent": "chk"}, "values": v }),
    );
    let op = serde_json::to_value(r.op.unwrap()).unwrap();
    assert_eq!(op["Create"]["parent"], "chk");
}

#[test]
fn changed_elsewhere_rebases() {
    let fx = fx();
    let td = start(&fx);
    let g = get(&td, "rep");
    let rev = td.touch_outside(
        "inbox/rep.ics",
        &ics(
            "rep",
            "Water elsewhere",
            "DUE:20261117T180000\r\nRRULE:FREQ=DAILY\r\nDESCRIPTION:Elsewhere\r\n",
        ),
    );
    assert!(rev > g.revision);
    let r = form_call(
        &td,
        json!({
            "uid": "rep",
            "initial": values_of(&g),
            "values": typed(&g, json!({"title": "Typed title", "notes": "Typed notes"})),
        }),
    );
    assert!(r.changed_since);
    let rb = r.rebased.unwrap();
    let over: Vec<_> = rb
        .overwritten
        .iter()
        .map(|f| serde_json::to_value(f).unwrap())
        .collect();
    assert_eq!(over, [json!("title"), json!("notes")]);
    assert_eq!(rb.initial.title, "Water elsewhere");
    assert_eq!(r.form.values.title, "Typed title");
    let op = serde_json::to_value(r.op.unwrap()).unwrap();
    let changes = op["Save"]["changes"].as_array().unwrap();
    assert_eq!(changes.len(), 2);
    assert!(changes.iter().all(|c| {
        let k = c.as_object().unwrap().keys().next().unwrap().as_str();
        k == "Summary" || k == "Description"
    }));
    // Reviewed: the rebased starting point is current, so the next check is clean.
    let r = follow_up(&td, json!({ "uid": "rep" }), &r.form.values, &rb);
    assert!(!r.changed_since);
    assert!(r.rebased.is_none());
    assert_eq!(change_keys(&r), ["Summary", "Description"]);
}

/// The next check after Review: the rebased `initial` and `basis` with the typed values.
fn follow_up(
    td: &TestDaemon,
    target: serde_json::Value,
    values: &twydo_core::form::FormValues,
    rb: &twydo_daemon::protocol::tasks::RebasedForm,
) -> TasksFormResult {
    let mut p = target;
    p["initial"] = serde_json::to_value(&rb.initial).unwrap();
    p["opened"] = serde_json::to_value(&rb.basis).unwrap();
    p["values"] = serde_json::to_value(values).unwrap();
    form_call(td, p)
}

fn names(fields: &[twydo_core::form::Field]) -> Vec<String> {
    fields.iter().map(|f| f.name().to_string()).collect()
}

/// The change kinds of a `Save` op, in order.
fn change_keys(r: &TasksFormResult) -> Vec<String> {
    let op = serde_json::to_value(r.op.as_ref().expect("an op")).unwrap();
    op["Save"]["changes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c.as_object().unwrap().keys().next().unwrap().clone())
        .collect()
}

#[test]
fn repeat_changed_elsewhere_is_reviewed() {
    let fx = fx();
    fx.write(
        "inbox/plain.ics",
        &ics("plain", "Sort mail", "DUE:20261117T180000\r\n"),
    );
    let td = start(&fx);
    let g = get(&td, "plain");
    td.touch_outside(
        "inbox/plain.ics",
        &ics(
            "plain",
            "Sort mail",
            "DUE:20261117T180000\r\nRRULE:FREQ=WEEKLY;UNTIL=20261231T170000\r\n",
        ),
    );
    // The field cannot show a timed end: the starting text is unchanged, the rule is not.
    assert_eq!(get(&td, "plain").form.values, g.form.values);
    let r = form_call(
        &td,
        json!({
            "uid": "plain",
            "initial": values_of(&g),
            "opened": g.form.basis,
            "values": typed(&g, json!({"repeat": "weekly"})),
        }),
    );
    assert!(r.changed_since);
    let rb = r.rebased.clone().unwrap();
    assert_eq!(names(&rb.overwritten), ["repeat"]);
    assert!(rb.dropped.is_empty());
    assert_eq!(rb.basis, r.form.basis);
    assert_ne!(rb.basis, g.form.basis);
    let r = follow_up(&td, json!({ "uid": "plain" }), &r.form.values, &rb);
    assert!(!r.changed_since);
    assert_eq!(change_keys(&r), ["Repeat"]);
    let c = td.client();
    let based = BasedOn {
        epoch: r.epoch.clone(),
        revision: r.revision,
    };
    let w = submit_at(&c, based, &c.next_request_id(), r.op.unwrap()).unwrap();
    assert_eq!(w.outcome, WriteOutcome::Applied);
    let text = fx.read("inbox/plain.ics");
    assert!(text.contains("RRULE:FREQ=WEEKLY"), "{text}");
    assert!(!text.contains("UNTIL"), "{text}");
}

#[test]
fn edit_rebases_when_a_task_becomes_a_subtask() {
    let fx = fx();
    fx.write("inbox/free.ics", &ics("free", "Book van", ""));
    fx.write("other/displayname", "Other");
    let td = start(&fx);
    let g = get(&td, "free");
    assert!(!g.form.basis.is_subtask);
    td.touch_outside(
        "inbox/free.ics",
        &ics("free", "Book van", "RELATED-TO;RELTYPE=PARENT:chk\r\n"),
    );
    let r = form_call(
        &td,
        json!({
            "uid": "free",
            "initial": values_of(&g),
            "opened": g.form.basis,
            "values": typed(&g, json!({"title": "Book a van", "list": "other"})),
        }),
    );
    assert!(r.changed_since);
    assert!(r.form.basis.is_subtask);
    let rb = r.rebased.unwrap();
    assert_eq!(names(&rb.dropped), ["list"]);
    assert!(rb.overwritten.is_empty());
    let r = follow_up(&td, json!({"uid": "free"}), &r.form.values, &rb);
    assert!(!r.changed_since);
    assert_eq!(change_keys(&r), ["Summary"]);
}

#[test]
fn queued_edit_shows_in_the_form() {
    let fx = fx();
    let cfg = fx.config();
    let state = bind_vdir_state(&cfg.state_dir(), &cfg.vdir).unwrap();
    let lock = VdirLock::exclusive(&state).unwrap();
    let op = Op::Edit {
        uid: "chk".into(),
        changes: vec![Change::Summary("Pack, queued".into())],
    };
    let at = Utc.with_ymd_and_hms(2026, 11, 9, 12, 0, 0).unwrap();
    common::queue_op(&cfg, &fx.snapshot(), &op, "edit", None, at);
    drop(lock);
    // A sync holds the vdir: the queued edit is not written yet.
    let _sync = VdirLock::shared(&state).unwrap();
    let td = start(&fx);
    let g = get(&td, "chk");
    assert!(g.task.pending);
    assert_eq!(g.form.values.title, "Pack, queued");
    let first = form_call(&td, json!({ "uid": "chk" }));
    assert_eq!(first.form.values, g.form.values);
    assert_eq!(first.form.basis, g.form.basis);
    let r = form_call(
        &td,
        json!({
            "uid": "chk",
            "initial": values_of(&g),
            "opened": g.form.basis,
            "values": typed(&g, json!({"notes": "Typed notes"})),
        }),
    );
    assert!(!r.changed_since);
    assert_eq!(r.form.values.title, "Pack, queued");
    assert_eq!(change_keys(&r), ["Description"]);
}

#[test]
fn form_unknown_uid_and_bad_params() {
    let td = start(&fx());
    for params in [
        json!({ "uid": "nope" }),
        json!({}),
        json!({ "uid": "rep", "new": {"collection": "inbox"} }),
        json!({ "new": {"collection": "inbox", "parent": "nope"} }),
    ] {
        let err = td
            .client()
            .call::<_, TasksFormResult>("tasks.form", params)
            .unwrap_err();
        assert_eq!(kind(&err), ErrorKind::Invalid);
    }
}

const MOVED: &str = "DUE;VALUE=DATE:20261228\r\nRRULE:FREQ=MONTHLY;BYMONTHDAY=-1\r\n\
    X-TWYDO-SERIES-DUE;VALUE=DATE;X-TWYDO-FOR=20261228:20261231\r\n";

/// The fixture with one task `t`, its current form and a daemon.
fn with_task(extra: &str) -> (Fixture, TestDaemon, TasksGetResult) {
    let fx = Fixture::new(&[]);
    fx.write("inbox/t.ics", &ics("t", "Invoice", extra));
    let td = start(&fx);
    let g = get(&td, "t");
    (fx, td, g)
}

fn check_due(td: &TestDaemon, g: &TasksGetResult, due: &str) -> TasksFormResult {
    form_call(
        td,
        json!({ "uid": "t", "initial": values_of(g), "values": typed(g, json!({"due": due})) }),
    )
}

#[test]
fn a_moved_due_is_offered_both_ways_with_their_own_notices() {
    let (_fx, td, g) =
        with_task("DUE;VALUE=DATE:20261231\r\nRRULE:FREQ=MONTHLY;BYMONTHDAY=-1;UNTIL=20271231\r\n");
    let r = check_due(&td, &g, "2026-12-28 09:00");
    let op = serde_json::to_value(r.op.as_ref().unwrap()).unwrap();
    assert!(op["Save"]["changes"][0].get("Due").is_some(), "{op}");
    let once = r.once.expect("once");
    let op = serde_json::to_value(&once.op).unwrap();
    assert!(op["Save"]["changes"][0].get("DueOnce").is_some(), "{op}");
    let until = "The repeat now ends at the end of its last day.";
    assert_eq!(r.notices, [until]);
    assert!(once.notices.is_empty(), "{:?}", once.notices);
}

#[test]
fn a_day_the_rule_cannot_take_is_saved_once_only() {
    let (fx, td, g) = with_task("DUE;VALUE=DATE:20261208\r\nRRULE:FREQ=MONTHLY;BYDAY=2TU\r\n");
    let r = check_due(&td, &g, "2026-12-11");
    assert!(r.once.is_none());
    assert!(r.error.is_none(), "{:?}", r.error);
    let op = serde_json::to_value(r.op.as_ref().unwrap()).unwrap();
    assert!(op["Save"]["changes"][0].get("DueOnce").is_some(), "{op}");
    assert!(
        r.notices[0].starts_with("only this one; the series can't move: "),
        "{:?}",
        r.notices
    );
    let c = td.client();
    let based = BasedOn {
        epoch: r.epoch.clone(),
        revision: r.revision,
    };
    let w = submit_at(&c, based, &c.next_request_id(), r.op.unwrap()).unwrap();
    assert_eq!(w.outcome, WriteOutcome::Applied);
    assert!(fx.read("inbox/t.ics").contains("X-TWYDO-SERIES-DUE"));
}

#[test]
fn a_retyped_moved_due_is_no_change() {
    let (_fx, td, g) = with_task(MOVED);
    let r = check_due(&td, &g, "2026-12-28 ");
    assert!(r.op.is_none());
    assert!(r.once.is_none());
    assert_eq!(r.error.as_deref(), Some("no changes"));
}

#[test]
fn the_task_screen_names_the_series_date() {
    let (_fx, _td, g) = with_task(MOVED);
    assert_eq!(g.task.series_due.as_deref(), Some("31 Dec"));
    let repeat = g.task.repeat.unwrap();
    assert!(repeat.contains("last day"), "{repeat}");
}

#[test]
fn a_series_date_changed_elsewhere_is_reviewed() {
    let (_fx, td, g) = with_task(MOVED);
    let rev = td.touch_outside(
        "inbox/t.ics",
        &ics("t", "Invoice", &MOVED.replace(":20261231", ":20261130")),
    );
    assert!(rev > g.revision);
    let r = form_call(
        &td,
        json!({
            "uid": "t",
            "initial": values_of(&g),
            "opened": g.form.basis,
            "values": typed(&g, json!({"title": "Invoice all"})),
        }),
    );
    assert!(r.changed_since);
    assert_eq!(r.form.values.due, g.form.values.due);
}

#[test]
fn a_form_that_moves_the_due_and_replaces_the_repeat_is_saved() {
    for repeat in ["daily", ""] {
        let (fx, td, g) = with_task(
            "DUE;VALUE=DATE:20270115\r\nRRULE:FREQ=MONTHLY;BYDAY=2TU\r\n\
             X-TWYDO-SERIES-DUE;VALUE=DATE;X-TWYDO-FOR=20270115:20270112\r\n",
        );
        let r = form_call(
            &td,
            json!({
                "uid": "t",
                "initial": values_of(&g),
                "values": typed(&g, json!({"due": "2027-01-20", "repeat": repeat})),
            }),
        );
        assert!(r.once.is_none(), "{repeat}");
        assert!(r.error.is_none(), "{repeat}: {:?}", r.error);
        let c = td.client();
        let based = BasedOn {
            epoch: r.epoch.clone(),
            revision: r.revision,
        };
        let w = submit_at(&c, based, &c.next_request_id(), r.op.unwrap()).unwrap();
        assert_eq!(w.outcome, WriteOutcome::Applied, "{repeat}");
        let written = fx.read("inbox/t.ics");
        assert!(written.contains("DUE;VALUE=DATE:20270120"), "{written}");
        assert_eq!(
            written.contains("FREQ=DAILY"),
            repeat == "daily",
            "{written}"
        );
        assert_eq!(written.contains("RRULE"), repeat == "daily", "{written}");
        assert!(!written.contains("X-TWYDO-SERIES-DUE"), "{written}");
    }
}

const FIELDS: &str = "X-TWYDO-FIELD;X-NAME=Supplier;X-PER=SERIES;X-FOO=bar:billing@supplier.example\r\n\
    X-TWYDO-FIELD;X-NAME=Amount;X-PER=OCCURRENCE:214.50 PLN\r\n\
    X-TWYDO-FIELD;X-NAME=Other:hidden\r\n";

fn set_field(name: &str, value: Option<&str>, per: Option<Per>, stamp: Option<&str>) -> Change {
    Change::SetField {
        name: name.into(),
        value: value.map(Into::into),
        per,
        occurrence: stamp.map(Into::into),
    }
}

#[test]
fn the_phone_form_keeps_fields() {
    let (fx, td, g) = with_task(FIELDS);
    let r = form_call(
        &td,
        json!({ "uid": "t", "initial": values_of(&g), "values": typed(&g, json!({"title": "Pay"})) }),
    );
    let c = td.client();
    let based = BasedOn {
        epoch: r.epoch.clone(),
        revision: r.revision,
    };
    let w = submit_at(&c, based, &c.next_request_id(), r.op.unwrap()).unwrap();
    assert_eq!(w.outcome, WriteOutcome::Applied);
    let after = fx.read("inbox/t.ics");
    assert!(after.contains("SUMMARY:Pay\r\n"), "{after}");
    assert!(after.contains(FIELDS), "{after}");
}

#[test]
fn an_old_stamp_is_refused_on_the_current_revision() {
    let file = |stamp: &str| {
        ics(
            "t",
            "Invoice",
            &format!("{FIELDS}X-TWYDO-OCCURRENCE:{stamp}\r\n"),
        )
    };
    let fx = Fixture::new(&[]);
    fx.write("inbox/t.ics", &file("first"));
    let td = start(&fx);
    // Another device completed the occurrence; the client has seen that revision.
    td.touch_outside("inbox/t.ics", &file("second"));
    let c = td.client();
    let guarded = |stamp: Option<&str>| {
        [
            set_field("Amount", Some("1"), None, stamp),
            Change::RemoveField {
                name: "Amount".into(),
                occurrence: stamp.map(Into::into),
            },
            set_field("Amount", None, Some(Per::Series), stamp),
            set_field("Supplier", None, Some(Per::Occurrence), stamp),
            set_field("Invoice", Some("1"), None, stamp),
            set_field("Other", None, Some(Per::Series), stamp),
        ]
    };
    let edit = |change: Change| Op::Edit {
        uid: "t".into(),
        changes: vec![change],
    };
    let check = |op: Op| -> CheckResult {
        c.call(
            "op.check",
            CheckParams {
                based_on: based(&c),
                op,
            },
        )
        .unwrap()
    };
    for stale in [Some("first"), None] {
        for change in guarded(stale) {
            let r = check(edit(change.clone()));
            assert!(!r.allowed, "{change:?}");
            let reason = r.reason.unwrap();
            assert!(
                reason.contains("was for an occurrence that is now completed"),
                "{reason}"
            );
            let err = submit_at(&c, based(&c), &c.next_request_id(), edit(change)).unwrap_err();
            assert!(
                err.to_string()
                    .contains("was for an occurrence that is now completed"),
                "{err}"
            );
        }
    }
    assert_eq!(fx.read("inbox/t.ics"), file("second"));
    for change in guarded(Some("second")) {
        assert!(check(edit(change.clone())).allowed, "{change:?}");
    }
}

#[test]
fn field_changes_survive_the_socket() {
    for value in [None, Some(""), Some("214.50 PLN")] {
        let op = Op::Edit {
            uid: "t".into(),
            changes: vec![
                set_field("Amount", value, Some(Per::Occurrence), Some("first")),
                set_field("Supplier", value, None, None),
                Change::RemoveField {
                    name: "Old".into(),
                    occurrence: Some("first".into()),
                },
                Change::RemoveField {
                    name: "Older".into(),
                    occurrence: None,
                },
                Change::RemoveFieldAt {
                    index: 2,
                    rev: "0123456789abcdef".into(),
                },
            ],
        };
        let json = serde_json::to_string(&op).unwrap();
        assert_eq!(serde_json::from_str::<Op>(&json).unwrap(), op);
        let set = &serde_json::to_value(&op).unwrap()["Edit"]["changes"][1]["SetField"];
        assert_eq!(set.get("value").and_then(|v| v.as_str()), value);
        assert!(set.get("per").is_none() && set.get("occurrence").is_none());
    }
    let old: NewTask = serde_json::from_value(json!({
        "collection": "inbox", "summary": "Old client", "description": null,
        "due": null, "start": null, "parent": null, "repeat": null
    }))
    .unwrap();
    assert_eq!(old, NewTask::plain("inbox", "Old client"));

    // An unclear field reaches a client without its value.
    let (_fx, td, _) = with_task(FIELDS);
    let s: serde_json::Value = td.client().call("snapshot.get", empty()).unwrap();
    assert!(!s.to_string().contains("hidden"), "{s}");
    let snap: WireSnapshot = serde_json::from_value(s).unwrap();
    let t = snap.tasks.iter().find(|t| t.task.uid == "t").unwrap();
    let other = &t.task.fields[2];
    assert_eq!(
        (other.name.as_str(), &other.value, other.per),
        ("Other", &None, None)
    );
}

#[test]
fn export_json_and_tasks_get_list_fields() {
    let fx = fx();
    fx.write(
        "inbox/bill.ics",
        &ics(
            "bill",
            "Synthetic bill",
            "X-TWYDO-FIELD;X-NAME=Amount;X-PER=OCCURRENCE:10\r\n\
             X-TWYDO-FIELD;X-NAME=Odd;X-PER=SOMETIMES:hidden-raw-value\r\n\
             X-TWYDO-OCCURRENCE:5aae6b3e8744417c8bbe0488fb83dce5\r\n",
        ),
    );
    let td = start(&fx);
    let fields = json!([
        {"name": "Amount", "value": "10", "per": "occurrence"},
        {"name": "Odd", "value": null, "per": null, "unclear": "kind"},
    ]);
    let stamp = "5aae6b3e8744417c8bbe0488fb83dce5";

    let r = get(&td, "bill");
    assert_eq!(serde_json::to_value(&r.task.fields).unwrap(), fields);
    assert_eq!(r.task.occurrence.as_deref(), Some(stamp));

    let export: serde_json::Value = td.client().call("export", empty()).unwrap();
    let tasks = export["document"]["tasks"].as_array().unwrap();
    let task = |uid: &str| tasks.iter().find(|t| t["uid"] == uid).unwrap();
    assert_eq!(task("bill")["fields"], fields);
    assert_eq!(task("bill")["occurrence"], stamp);
    assert_eq!(task("chk")["fields"], json!([]));
    assert_eq!(task("chk")["occurrence"], serde_json::Value::Null);

    for text in [
        export.to_string(),
        serde_json::to_string(&r).unwrap(),
        td.client()
            .call::<_, serde_json::Value>("snapshot.get", empty())
            .unwrap()
            .to_string(),
    ] {
        assert!(!text.contains("hidden-raw-value"), "{text}");
    }
}

#[test]
fn task_detail_has_tags() {
    let fx = fx();
    fx.write(
        "inbox/tag.ics",
        &ics("tag", "Synthetic bill", "CATEGORIES:invoice,pay later\r\n"),
    );
    let td = start(&fx);
    assert_eq!(get(&td, "tag").task.tags, ["invoice", "pay later"]);

    let r: serde_json::Value = td
        .client()
        .call("tasks.get", json!({ "uid": "chk" }))
        .unwrap();
    assert_eq!(r["task"]["tags"], json!([]));
    let mut older = r["task"].clone();
    older.as_object_mut().unwrap().remove("tags");
    let older: TaskDetail = serde_json::from_value(older).unwrap();
    assert!(older.tags.is_empty());
}

#[test]
fn old_create_without_tags_is_accepted() {
    let fx = fx();
    let td = start(&fx);
    let c = td.client();
    let w: WriteResult = c
        .call(
            "op.submit",
            json!({
                "session": c.session().unwrap(),
                "request_id": c.next_request_id(),
                "based_on": based(&c),
                "op": { "Create": {
                    "collection": "inbox", "summary": "Old client", "description": null,
                    "due": null, "start": null, "parent": null, "repeat": null
                }},
            }),
        )
        .unwrap();
    assert_eq!(w.outcome, WriteOutcome::Applied);
}

#[test]
fn a_title_edit_leaves_tags_changed_elsewhere() {
    let (fx, td, g) = with_task("CATEGORIES:invoice\r\n");
    td.touch_outside("inbox/t.ics", &ics("t", "Invoice", "CATEGORIES:paid\r\n"));
    let r = form_call(
        &td,
        json!({
            "uid": "t",
            "initial": values_of(&g),
            "opened": g.form.basis,
            "values": typed(&g, json!({"title": "Typed title"})),
        }),
    );
    let op = serde_json::to_value(r.op.as_ref().unwrap()).unwrap();
    assert_eq!(op["Save"]["changes"], json!([{"Summary": "Typed title"}]));
    let c = td.client();
    let based = BasedOn {
        epoch: r.epoch.clone(),
        revision: r.revision,
    };
    let w = submit_at(&c, based, &c.next_request_id(), r.op.unwrap()).unwrap();
    assert_eq!(w.outcome, WriteOutcome::Applied);
    assert!(fx.read("inbox/t.ics").contains("CATEGORIES:paid\r\n"));
}
