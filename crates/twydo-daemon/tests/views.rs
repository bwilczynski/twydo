//! `views.get`: the Inbox and Today views for thin clients. Synthetic fixture content.

mod common;

use chrono::{NaiveDate, TimeZone, Utc};
use common::{FakeClock, Fixture, TestDaemon, empty, kind};
use serde_json::json;
use twydo_core::conflicts::{ConflictKind, ConflictStore, NewConflict, Side};
use twydo_core::edit::{Change, Op};
use twydo_core::store::bind_vdir_state;
use twydo_core::store::fsio::VdirLock;
use twydo_core::views::{
    Expansion, SidebarEntry, View, build_view, counts, group_label, sidebar, view_name,
};
use twydo_daemon::protocol::methods::DaemonInfo;
use twydo_daemon::protocol::rpc::ErrorKind;
use twydo_daemon::protocol::views::{
    SectionKey, SettingsGetResult, ViewName, ViewsEntry, ViewsGetParams, ViewsGetResult,
    ViewsListItem, ViewsListResult,
};
use twydo_daemon::protocol::wire::WireSnapshot;
use twydo_daemon::server::schedule::Clock;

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
        "inbox/late.ics",
        &ics(
            "late",
            "Late one",
            "DUE;VALUE=DATE:20261116\r\nDESCRIPTION:Bring the form\r\n",
        ),
    );
    fx.write(
        "inbox/now.ics",
        &ics("now", "Due today", "DUE:20261117T170000\r\n"),
    );
    fx.write(
        "work/next.ics",
        &ics("next", "Due tomorrow", "DUE;VALUE=DATE:20261118\r\n"),
    );
    fx.write("work/loose.ics", &ics("loose", "No date", ""));
    fx
}

fn start(fx: &Fixture, f: impl FnOnce(&mut twydo_core::config::Config)) -> TestDaemon {
    let mut cfg = fx.config();
    cfg.timezone = Some("UTC".into());
    f(&mut cfg);
    TestDaemon::start_cfg(fx, cfg, |o| o.clock = morning())
}

fn get(td: &TestDaemon, view: &str) -> ViewsGetResult {
    td.client()
        .call("views.get", json!({ "view": view }))
        .unwrap()
}

fn uids(v: &ViewsGetResult) -> Vec<String> {
    v.sections
        .iter()
        .flat_map(|s| s.rows.iter().map(|r| r.uid.clone()))
        .collect()
}

fn row<'a>(v: &'a ViewsGetResult, uid: &str) -> &'a twydo_daemon::protocol::views::ViewRow {
    v.sections
        .iter()
        .flat_map(|s| &s.rows)
        .find(|r| r.uid == uid)
        .unwrap_or_else(|| panic!("no row {uid}"))
}

#[test]
fn today_matches_build_view() {
    let fx = fx();
    let td = start(&fx, |_| {});
    let v = get(&td, "today");
    let snap = fx.snapshot();
    let now = Utc
        .with_ymd_and_hms(2026, 11, 17, 9, 0, 0)
        .unwrap()
        .with_timezone(&snap.tz());
    let want = build_view(&snap, &View::Today, now, &Expansion::default());
    let want_uids: Vec<_> = want
        .groups
        .iter()
        .flat_map(|(_, rows)| rows.iter().map(|r| snap.tasks[r.task].uid.clone()))
        .collect();
    assert_eq!(uids(&v), want_uids);
    assert!(!want_uids.is_empty());
    assert_eq!(v.sections.len(), want.groups.len());
    for (sec, (g, _)) in v.sections.iter().zip(&want.groups) {
        assert_eq!(sec.label, group_label(*g, now.date_naive()));
    }
    let want_keys: Vec<SectionKey> = want
        .groups
        .iter()
        .map(|(g, _)| SectionKey::from(*g))
        .collect();
    let got_keys: Vec<SectionKey> = v.sections.iter().map(|s| s.group).collect();
    assert_eq!(got_keys, want_keys);
    assert_eq!(v.sections[0].group, SectionKey::Overdue);
    assert_eq!(v.title, "Today");
    assert_eq!(v.open_count, want.counts.total);
    assert_eq!(v.today, NaiveDate::from_ymd_opt(2026, 11, 17).unwrap());
}

#[test]
fn inbox_lists_the_inbox_collection() {
    let td = start(&fx(), |_| {});
    let v = get(&td, "inbox");
    let mut got = uids(&v);
    got.sort();
    assert_eq!(got, ["late", "now"]);
    assert_eq!(v.title, "inbox");
    assert_eq!(row(&v, "late").list.id, "inbox");
}

#[test]
fn inbox_uses_configured_default_list() {
    let td = start(&fx(), |c| c.default_list = Some("work".into()));
    let v = get(&td, "inbox");
    let mut got = uids(&v);
    got.sort();
    assert_eq!(got, ["loose", "next"]);
    assert_eq!(v.capture.unwrap().collection, "work");
}

#[test]
fn capture_targets() {
    let td = start(&fx(), |_| {});
    let today = get(&td, "today").capture.unwrap();
    assert_eq!(today.collection, "inbox");
    assert_eq!(today.due, NaiveDate::from_ymd_opt(2026, 11, 17));
    let inbox = get(&td, "inbox").capture.unwrap();
    assert_eq!(inbox.collection, "inbox");
    assert_eq!(inbox.due, None);
}

#[test]
fn row_fields() {
    let fx = fx();
    fx.write(
        "inbox/rep.ics",
        &ics(
            "rep",
            "Weekly",
            "DUE:20261117T170000\r\nRRULE:FREQ=WEEKLY\r\nDTSTART:20261125T090000\r\n",
        ),
    );
    let td = start(&fx, |_| {});
    let v = get(&td, "inbox");
    let late = row(&v, "late");
    assert!(late.overdue);
    assert!(!late.due_today);
    assert_eq!(late.due.as_deref(), Some("Yesterday"));
    assert_eq!(late.note.as_deref(), Some("Bring the form"));
    assert!(!late.repeats);
    let now = row(&v, "now");
    assert!(now.due_today && !now.overdue);
    let rep = row(&v, "rep");
    assert!(rep.repeats);
    assert!(rep.start.is_some());
}

#[test]
fn completed_rows_are_flagged() {
    let fx = fx();
    fx.write(
        "inbox/fin.ics",
        &ics(
            "fin",
            "Finished today",
            "DUE:20261117T080000Z\r\nSTATUS:COMPLETED\r\nCOMPLETED:20261117T080000Z\r\n",
        ),
    );
    let td = start(&fx, |_| {});
    let v = get(&td, "inbox");
    let done = v
        .sections
        .iter()
        .find(|s| s.group == SectionKey::Done)
        .expect("done section");
    assert!(done.rows.iter().any(|r| r.uid == "fin" && r.completed));
    assert!(
        v.sections
            .iter()
            .filter(|s| s.group != SectionKey::Done)
            .all(|s| s.rows.iter().all(|r| !r.completed))
    );
    assert!(!row(&v, "now").completed);
}

#[test]
fn completed_days_are_told_apart_by_date() {
    let fx = fx();
    for (uid, day) in [("fin1", "20261117"), ("fin2", "20261116")] {
        fx.write(
            &format!("inbox/{uid}.ics"),
            &ics(
                uid,
                "Finished",
                &format!("STATUS:COMPLETED\r\nCOMPLETED:{day}T080000Z\r\n"),
            ),
        );
    }
    let td = start(&fx, |_| {});
    let v = get(&td, "done");
    let dates: Vec<_> = v
        .sections
        .iter()
        .filter(|s| s.group == SectionKey::Completed)
        .map(|s| s.date)
        .collect();
    let d = |day| chrono::NaiveDate::from_ymd_opt(2026, 11, day);
    assert_eq!(dates, vec![d(17), d(16)]);
    assert!(
        v.sections
            .iter()
            .filter(|s| s.group != SectionKey::Completed)
            .all(|s| s.date.is_none())
    );
}

#[test]
fn queued_write_shows_pending() {
    let fx = fx();
    let cfg = fx.config();
    let state = bind_vdir_state(&cfg.state_dir(), &cfg.vdir).unwrap();
    let _lock = VdirLock::exclusive(&state).unwrap();
    let op = Op::Edit {
        uid: "now".into(),
        changes: vec![Change::Summary("Due today, queued".into())],
    };
    let at = Utc.with_ymd_and_hms(2026, 11, 9, 12, 0, 0).unwrap();
    common::queue_op(&cfg, &fx.snapshot(), &op, "edit", None, at);
    drop(_lock);
    let _sync = VdirLock::shared(&state).unwrap();
    let td = start(&fx, |_| {});
    let v = get(&td, "inbox");
    let r = row(&v, "now");
    assert!(r.pending);
    assert_eq!(r.title, "Due today, queued");
    assert!(!row(&v, "late").pending);
}

#[test]
fn conflict_flag_set_for_unresolved_conflict() {
    let fx = fx();
    let text = ics("late", "Late one", "DUE;VALUE=DATE:20261116\r\n");
    ConflictStore::open_as(&fx.state(), twydo_core::config::StorageFormat::New)
        .unwrap()
        .record(
            NewConflict {
                uid: "late".into(),
                collection: "inbox".into(),
                path: "inbox/late.ics".into(),
                kind: ConflictKind::BothChanged,
                held: false,
                vdir_holds: Side::Remote,
                local: Some(text.clone()),
                remote: Some(text),
            },
            Utc::now(),
        )
        .unwrap();
    let td = start(&fx, |_| {});
    let v = get(&td, "inbox");
    assert!(row(&v, "late").conflict);
    assert!(!row(&v, "now").conflict);
}

#[test]
fn zoned_due_is_dated_in_the_daemon_timezone() {
    let fx = fx();
    // 2026-11-18 00:30 in Auckland (UTC+13) is 2026-11-17 11:30 UTC: today, not tomorrow.
    fx.write(
        "inbox/nz.ics",
        &ics(
            "nz",
            "Zoned",
            "DUE;TZID=Pacific/Auckland:20261118T003000\r\n",
        ),
    );
    // 2026-11-17 22:00 in New York (UTC-5) is 2026-11-18 03:00 UTC: tomorrow, not today.
    fx.write(
        "inbox/ny.ics",
        &ics(
            "ny",
            "Zoned west",
            "DUE;TZID=America/New_York:20261117T220000\r\n",
        ),
    );
    let td = start(&fx, |_| {});
    let v = get(&td, "inbox");
    let nz = row(&v, "nz");
    assert!(nz.due_today);
    assert_eq!(nz.due.as_deref(), Some("Today 11:30"));
    assert_eq!(nz.due_date, NaiveDate::from_ymd_opt(2026, 11, 17));
    let ny = row(&v, "ny");
    assert!(!ny.due_today);
    assert_eq!(ny.due.as_deref(), Some("Tomorrow 03:00"));
    assert_eq!(ny.due_date, NaiveDate::from_ymd_opt(2026, 11, 18));
}

#[test]
fn row_due_date_is_the_day_in_daemon_timezone() {
    let fx = fx();
    let td = start(&fx, |_| {});
    let today = get(&td, "today");
    assert_eq!(
        row(&today, "late").due_date,
        NaiveDate::from_ymd_opt(2026, 11, 16)
    );
    assert_eq!(
        row(&today, "now").due_date,
        NaiveDate::from_ymd_opt(2026, 11, 17)
    );
    let all = get(&td, "all");
    assert_eq!(row(&all, "loose").due_date, None);
}

#[test]
fn today_follows_daemon_timezone() {
    let fx = fx();
    let mut cfg = fx.config();
    cfg.timezone = Some("Pacific/Auckland".into());
    let td = TestDaemon::start_cfg(&fx, cfg, |o| {
        o.clock = FakeClock::at(Utc.with_ymd_and_hms(2026, 11, 17, 13, 0, 0).unwrap());
    });
    let v = get(&td, "today");
    assert_eq!(v.today, NaiveDate::from_ymd_opt(2026, 11, 18).unwrap());
    assert_eq!(v.now.offset().local_minus_utc(), 13 * 3600);
}

#[test]
fn no_lists_gives_empty_inbox_without_capture() {
    let fx = Fixture::new(&[]);
    let td = start(&fx, |_| {});
    let v = get(&td, "inbox");
    assert!(v.sections.is_empty());
    assert_eq!(v.capture, None);
    assert_eq!(v.title, "Inbox");
    assert_eq!(v.open_count, 0);
}

#[test]
fn unknown_view_is_invalid_params() {
    let td = start(&fx(), |_| {});
    let e = td
        .client()
        .call::<_, ViewsGetResult>("views.get", json!({ "view": "someday" }))
        .unwrap_err();
    assert_eq!(kind(&e), ErrorKind::Invalid);
}

#[test]
fn revision_and_epoch_match_snapshot_get() {
    let td = start(&fx(), |_| {});
    let c = td.client();
    let snap: WireSnapshot = c.call("snapshot.get", empty()).unwrap();
    let info: DaemonInfo = c.call("daemon.info", empty()).unwrap();
    let v: ViewsGetResult = c.call("views.get", json!({ "view": "today" })).unwrap();
    assert_eq!(v.revision, snap.revision);
    assert_eq!(v.epoch, info.epoch);
}

#[test]
fn a_view_has_the_rows_of_collapsed_parents_with_parent_hints() {
    let fx = fx();
    fx.write(
        "inbox/list.ics",
        &ics("chk", "Packing", "DUE:20261117T170000\r\n"),
    );
    fx.write(
        "inbox/step.ics",
        &ics("step", "Socks", "RELATED-TO;RELTYPE=PARENT:chk\r\n"),
    );
    fx.write(
        "inbox/dated.ics",
        &ics(
            "dated",
            "Tickets",
            "RELATED-TO;RELTYPE=PARENT:chk\r\nDUE;VALUE=DATE:20261117\r\n",
        ),
    );
    let td = start(&fx, |_| {});
    let week = get_ref(&td, json!({"view": "next_days", "days": 7}));
    let three = get_ref(&td, json!({"view": "next_3_days"}));
    assert_eq!(week.open_count, uids(&week).len());
    assert_eq!(three.open_count, uids(&three).len());
    for v in [get(&td, "today"), week, three, dashboard(&td)] {
        assert!(!uids(&v).contains(&"step".to_string()));
        let child = row(&v, "dated");
        assert_eq!(child.depth, 0);
        let parent = child.parent.as_ref().expect("parent hint");
        assert_eq!((&*parent.uid, &*parent.title), ("chk", "Packing"));
        assert_eq!(row(&v, "chk").depth, 0);
    }
}

#[test]
fn sync_absent_without_sync_config() {
    let fx = fx();
    let td = start(&fx, |_| {});
    assert_eq!(get(&td, "today").sync, None);
}

#[test]
fn sync_summary_reports_failure() {
    let fx = fx();
    let cfg = fx.with_sync("exit 0");
    let status = twydo_core::sync::status::SyncStatus {
        last_error: Some("Cannot reach the server".into()),
        failures: 1,
        // Far ahead of the test clock, so no background run replaces it.
        next_attempt: Some(Utc.with_ymd_and_hms(2026, 11, 18, 0, 0, 0).unwrap()),
        ..Default::default()
    };
    status.save(&fx.state()).unwrap();
    let td = TestDaemon::start_cfg(&fx, cfg, |o| o.clock = morning());
    let sync = get(&td, "inbox").sync.expect("sync summary");
    assert!(sync.attention, "{sync:?}");
    assert_eq!(sync.headline, "Sync failing");
}

#[test]
fn reminders_absent_without_notifier_error() {
    let fx = fx();
    let td = start(&fx, |_| {});
    assert_eq!(get(&td, "today").reminders, None);
}

#[test]
fn reminders_carry_the_notifier_error() {
    let fx = Fixture::new(&[]);
    fx.write_reminder("inbox/r1.ics", "r1", "Ping", "20261117T090000");
    let sink = std::sync::Arc::new(common::RecordingSink::default());
    sink.fail.store(true, std::sync::atomic::Ordering::SeqCst);
    let mut cfg = fx.config();
    cfg.timezone = Some("UTC".into());
    cfg.morning_time = chrono::NaiveTime::from_hms_opt(23, 0, 0).unwrap();
    let s2 = std::sync::Arc::clone(&sink);
    let td = TestDaemon::start_cfg(&fx, cfg, move |o| {
        o.clock = morning();
        o.notify = Some(s2 as std::sync::Arc<dyn twydo_daemon::server::notifier::Sink>);
    });
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let reminders = loop {
        if let Some(r) = get(&td, "inbox").reminders {
            break r;
        }
        assert!(std::time::Instant::now() < deadline, "no reminders summary");
        std::thread::sleep(std::time::Duration::from_millis(20));
    };
    assert!(!reminders.error.is_empty());
    assert!(!reminders.error.contains("Ping"), "never names a title");
    let status: twydo_daemon::protocol::methods::StatusView =
        td.client().call("status.get", empty()).unwrap();
    assert_eq!(Some(reminders.error), status.notifier_error);
}

fn get_ref(td: &TestDaemon, params: serde_json::Value) -> ViewsGetResult {
    td.client().call("views.get", params).unwrap()
}

#[test]
fn every_view_matches_build_view() {
    let fx = fx();
    fx.write(
        "work/fin.ics",
        &ics(
            "fin",
            "Finished",
            "STATUS:COMPLETED\r\nCOMPLETED:20261116T080000Z\r\n",
        ),
    );
    let td = start(&fx, |_| {});
    let snap = fx.snapshot();
    let now = Utc
        .with_ymd_and_hms(2026, 11, 17, 9, 0, 0)
        .unwrap()
        .with_timezone(&snap.tz());
    let cases = [
        (json!({"view": "all"}), View::All),
        (json!({"view": "done"}), View::Done),
        (json!({"view": "next_days", "days": 7}), View::NextDays(7)),
        (json!({"view": "next_days", "days": 14}), View::NextDays(14)),
        (json!({"view": "next_3_days"}), View::NextDays(3)),
        (
            json!({"view": "list", "list": "work"}),
            View::List("work".into()),
        ),
    ];
    for (params, view) in cases {
        let v = get_ref(&td, params.clone());
        let want = build_view(&snap, &view, now, &Expansion::default());
        let want_uids: Vec<_> = want
            .groups
            .iter()
            .flat_map(|(_, rows)| rows.iter().map(|r| snap.tasks[r.task].uid.clone()))
            .collect();
        assert_eq!(uids(&v), want_uids, "{params}");
        let got: Vec<_> = v
            .sections
            .iter()
            .map(|s| (s.group, s.label.clone()))
            .collect();
        let exp: Vec<_> = want
            .groups
            .iter()
            .map(|(g, _)| (SectionKey::from(*g), group_label(*g, now.date_naive())))
            .collect();
        assert_eq!(got, exp, "{params}");
        assert_eq!(v.title, view_name(&snap, &view), "{params}");
        assert_eq!(v.open_count, counts(&snap, &view, now).total, "{params}");
    }
    assert!(!uids(&get_ref(&td, json!({"view": "all"}))).is_empty());
}

#[test]
fn capture_for_new_views() {
    let td = start(&fx(), |_| {});
    let c = get_ref(&td, json!({"view": "list", "list": "work"}))
        .capture
        .unwrap();
    assert_eq!((c.collection.as_str(), c.due), ("work", None));
    for params in [
        json!({"view": "all"}),
        json!({"view": "done"}),
        json!({"view": "next_days", "days": 7}),
        json!({"view": "next_3_days"}),
    ] {
        let c = get_ref(&td, params.clone()).capture.unwrap();
        assert_eq!((c.collection.as_str(), c.due), ("inbox", None), "{params}");
    }
}

#[test]
fn list_param_must_match_view() {
    let td = start(&fx(), |_| {});
    for params in [
        json!({"view": "list"}),
        json!({"view": "today", "list": "work"}),
        json!({"view": "list", "list": "nope"}),
    ] {
        let e = td
            .client()
            .call::<_, ViewsGetResult>("views.get", params.clone())
            .unwrap_err();
        assert_eq!(kind(&e), ErrorKind::Invalid, "{params}");
    }
}

#[test]
fn days_param_must_match_view() {
    let td = start(&fx(), |_| {});
    for params in [
        json!({"view": "next_days"}),
        json!({"view": "next_days", "days": null}),
        json!({"view": "next_days", "days": 0}),
        json!({"view": "next_days", "days": 366}),
        json!({"view": "next_days", "days": -1}),
        json!({"view": "next_days", "days": 1.5}),
        json!({"view": "next_days", "days": "7"}),
        json!({"view": "next_days", "days": 7, "list": "work"}),
        json!({"view": "today", "days": 7}),
        json!({"view": "list", "list": "work", "days": 7}),
        json!({"view": "dashboard", "days": 7}),
        json!({"view": "next_3_days", "days": 3}),
    ] {
        let e = td
            .client()
            .call::<_, ViewsGetResult>("views.get", params.clone())
            .unwrap_err();
        assert_eq!(kind(&e), ErrorKind::Invalid, "{params}");
    }
    for params in [
        json!({"view": "next_days", "days": 1}),
        json!({"view": "next_days", "days": 365}),
        json!({"view": "today", "days": null}),
    ] {
        get_ref(&td, params);
    }
    assert_eq!(
        get_ref(&td, json!({"view": "next_days", "days": 1})).title,
        "Next 1 Day"
    );
}

#[test]
fn views_list_offers_next_7_days_after_today() {
    let td = start(&fx(), |_| {});
    let r = list_entries(&td);
    let views = items(&r);
    let at = views
        .iter()
        .position(|i| i.view.view == ViewName::Today)
        .unwrap();
    let next = &views[at + 1];
    assert_eq!(
        next.view,
        ViewsGetParams {
            view: ViewName::NextDays,
            list: None,
            days: Some(7),
        }
    );
    assert_eq!(next.name, "Next 7 Days");
    assert_eq!(next.color, None);
    assert!(
        views
            .iter()
            .filter(|i| i.view.view != ViewName::NextDays)
            .all(|i| i.view.days.is_none())
    );
    assert!(
        !r.entries
            .iter()
            .any(|e| matches!(e, ViewsEntry::Heading { heading } if heading == "Smart lists"))
    );
    // The entry opens through views.get as sent.
    let v = get_ref(&td, serde_json::to_value(&next.view).unwrap());
    assert_eq!(v.title, "Next 7 Days");
}

#[test]
fn hidden_list_is_served_by_id() {
    let fx = fx();
    let mut cfg = fx.config();
    cfg.timezone = Some("UTC".into());
    cfg.lists.insert(
        "work".into(),
        twydo_core::config::ListPrefs {
            hidden: true,
            ..Default::default()
        },
    );
    let td = TestDaemon::start_cfg(&fx, cfg, |o| o.clock = morning());
    let v = get_ref(&td, json!({"view": "list", "list": "work"}));
    let mut got = uids(&v);
    got.sort();
    assert_eq!(got, ["loose", "next"]);
}

fn list_entries(td: &TestDaemon) -> ViewsListResult {
    td.client().call("views.list", json!({})).unwrap()
}

fn items(r: &ViewsListResult) -> Vec<&ViewsListItem> {
    r.entries
        .iter()
        .filter_map(|e| match e {
            ViewsEntry::View(i) => Some(i),
            ViewsEntry::Heading { .. } => None,
        })
        .collect()
}

#[test]
fn views_list_matches_sidebar() {
    let fx = fx();
    let td = start(&fx, |c| {
        c.groups = vec![twydo_core::config::Group {
            name: "G".into(),
            lists: vec!["work".into()],
        }];
    });
    let r = list_entries(&td);
    let mut snap = fx.snapshot();
    snap.config.groups = vec![twydo_core::config::Group {
        name: "G".into(),
        lists: vec!["work".into()],
    }];
    let side = sidebar(&snap);
    assert_eq!(r.entries.len(), side.len());
    let now = morning().now().with_timezone(&snap.tz());
    for (got, want) in r.entries.iter().zip(&side) {
        match (got, want) {
            (ViewsEntry::Heading { heading }, SidebarEntry::Heading(h)) => assert_eq!(heading, h),
            (ViewsEntry::View(i), SidebarEntry::Item(v)) => {
                assert_eq!(i.name, view_name(&snap, v));
                let c = counts(&snap, v, now);
                assert_eq!(i.open_count, c.total);
                assert_eq!(i.due_count, c.due_or_overdue);
            }
            other => panic!("mismatch: {other:?}"),
        }
    }
    assert_eq!(
        items(&r)[0].view,
        ViewsGetParams {
            view: ViewName::Inbox,
            list: None,
            days: None,
        }
    );
    assert!(
        r.entries
            .iter()
            .any(|e| matches!(e, ViewsEntry::Heading { heading } if heading == "G"))
    );
}

#[test]
fn views_list_omits_hidden_inbox() {
    let fx = fx();
    let td = start(&fx, |c| {
        c.lists.insert(
            "inbox".into(),
            twydo_core::config::ListPrefs {
                hidden: true,
                ..Default::default()
            },
        );
    });
    let r = list_entries(&td);
    let it = items(&r);
    assert_eq!(it[0].view.view, ViewName::Today);
    assert!(it.iter().all(|i| i.view.view != ViewName::Inbox));
}

#[test]
fn views_list_item_round_trips() {
    let fx = fx();
    let td = start(&fx, |_| {});
    let r = list_entries(&td);
    assert!(items(&r).len() >= 6);
    for i in items(&r) {
        let v = get_ref(&td, serde_json::to_value(&i.view).unwrap());
        assert_eq!(v.title, i.name);
    }
}

#[test]
fn views_list_colors() {
    let fx = fx();
    fx.write("work/color", "#336699\n");
    let td = start(&fx, |_| {});
    let r = list_entries(&td);
    let it = items(&r);
    let work = it
        .iter()
        .find(|i| i.view.list.as_deref() == Some("work"))
        .unwrap();
    assert_eq!(work.color.as_deref(), Some("#336699"));
    let today = it.iter().find(|i| i.view.view == ViewName::Today).unwrap();
    assert_eq!(today.color, None);
}

/// A start later today is still ahead: the row says when, with its time.
#[test]
fn row_shows_a_start_later_today_with_its_time() {
    let fx = fx();
    fx.write(
        "inbox/tyre.ics",
        &ics("tyre", "Change tyres", "DTSTART:20261117T150000\r\n"),
    );
    let td = start(&fx, |_| {});
    let v = get(&td, "inbox");
    assert_eq!(row(&v, "tyre").start.as_deref(), Some("Today 15:00"));
}

fn settings(td: &TestDaemon) -> SettingsGetResult {
    td.client().call("settings.get", json!({})).unwrap()
}

#[test]
fn settings_without_sync() {
    let fx = fx();
    let td = start(&fx, |_| {});
    let s = settings(&td);
    let info: DaemonInfo = td.client().call("daemon.info", json!({})).unwrap();
    assert_eq!(s.version, info.version);
    assert_eq!(s.protocol, 8);
    assert_eq!(s.server, None);
    assert_eq!(s.sync, None);
    assert_eq!(s.reminders, None);
}

#[test]
fn settings_with_sync() {
    let fx = fx();
    let mut cfg = fx.with_sync("exit 0");
    cfg.sync.as_mut().unwrap().url = "https://user@dav.example.net/dav/".into();
    let status = twydo_core::sync::status::SyncStatus {
        // Far ahead of the test clock, so no background run replaces it.
        next_attempt: Some(Utc.with_ymd_and_hms(2026, 11, 18, 0, 0, 0).unwrap()),
        ..Default::default()
    };
    status.save(&fx.state()).unwrap();
    let td = TestDaemon::start_cfg(&fx, cfg, |o| o.clock = morning());
    let s = settings(&td);
    assert_eq!(s.server.as_deref(), Some("dav.example.net"));
    assert!(s.sync.is_some());
    assert_eq!(s.sync, get(&td, "inbox").sync);
}

#[test]
fn settings_carry_the_notifier_error() {
    let fx = Fixture::new(&[]);
    fx.write_reminder("inbox/r1.ics", "r1", "Ping", "20261117T090000");
    let sink = std::sync::Arc::new(common::RecordingSink::default());
    sink.fail.store(true, std::sync::atomic::Ordering::SeqCst);
    let mut cfg = fx.config();
    cfg.timezone = Some("UTC".into());
    cfg.morning_time = chrono::NaiveTime::from_hms_opt(23, 0, 0).unwrap();
    let s2 = std::sync::Arc::clone(&sink);
    let td = TestDaemon::start_cfg(&fx, cfg, move |o| {
        o.clock = morning();
        o.notify = Some(s2 as std::sync::Arc<dyn twydo_daemon::server::notifier::Sink>);
    });
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let reminders = loop {
        if let Some(r) = settings(&td).reminders {
            break r;
        }
        assert!(std::time::Instant::now() < deadline, "no reminders summary");
        std::thread::sleep(std::time::Duration::from_millis(20));
    };
    assert!(!reminders.error.is_empty());
}

#[test]
fn settings_never_carry_sync_credentials() {
    let fx = fx();
    let mut cfg = fx.with_sync("exit 0");
    cfg.sync.as_mut().unwrap().url = "https://alice:s3cret@dav.example.net/private/dav/".into();
    let status = twydo_core::sync::status::SyncStatus {
        last_error: Some(
            "Unexpected status 401 for https://alice:s3(cret@dav.example.net/private(alice)/dav/"
                .into(),
        ),
        failures: 1,
        // Far ahead of the test clock, so no background run replaces it.
        next_attempt: Some(Utc.with_ymd_and_hms(2026, 11, 18, 0, 0, 0).unwrap()),
        ..Default::default()
    };
    status.save(&fx.state()).unwrap();
    let td = TestDaemon::start_cfg(&fx, cfg, |o| o.clock = morning());
    let raw: serde_json::Value = td.client().call("settings.get", json!({})).unwrap();
    let text = raw.to_string();
    for secret in ["alice", "s3cret", "s3(cret", "/private", "/dav"] {
        assert!(!text.contains(secret), "{secret} in {text}");
    }
    assert!(text.contains("dav.example.net"), "{text}");
}

/// One task of each dashboard kind, at 2026-11-17 in UTC.
fn dash_fx() -> Fixture {
    let fx = Fixture::new(&[]);
    let due = |uid: &str, day: &str| {
        fx.write(
            &format!("inbox/{uid}.ics"),
            &ics(uid, "Synthetic", &format!("DUE;VALUE=DATE:{day}\r\n")),
        );
    };
    due("late", "20261116");
    due("now", "20261117");
    due("next", "20261118");
    due("after", "20261119");
    due("week", "20261121");
    due("month", "20261205");
    fx.write(
        "work/fin.ics",
        &ics(
            "fin",
            "Synthetic done",
            "DUE;VALUE=DATE:20261117\r\nSTATUS:COMPLETED\r\nCOMPLETED:20261117T080000Z\r\n",
        ),
    );
    fx.write("work/loose.ics", &ics("loose", "No date", ""));
    fx
}

fn dashboard(td: &TestDaemon) -> ViewsGetResult {
    get(td, "dashboard")
}

fn upcoming_keys() -> [SectionKey; 4] {
    [
        SectionKey::Next7Days,
        SectionKey::Next2Weeks,
        SectionKey::Next30Days,
        SectionKey::Future,
    ]
}

fn upcoming_uids(v: &ViewsGetResult) -> Vec<String> {
    v.sections
        .iter()
        .filter(|s| upcoming_keys().contains(&s.group))
        .flat_map(|s| s.rows.iter().map(|r| r.uid.clone()))
        .collect()
}

/// All's rows filtered as the dashboard's upcoming rows are, in All's order.
fn all_upcoming(td: &TestDaemon) -> Vec<String> {
    let limit = NaiveDate::from_ymd_opt(2026, 11, 19).unwrap();
    get(td, "all")
        .sections
        .iter()
        .filter(|s| upcoming_keys().contains(&s.group))
        .flat_map(|s| &s.rows)
        .filter(|r| !r.completed && r.depth == 0 && r.due_date.is_some_and(|d| d > limit))
        .map(|r| r.uid.clone())
        .take(10)
        .collect()
}

/// A display that knows nothing of cancelling would show the row as done.
#[test]
fn the_dashboard_leaves_cancelled_tasks_out() {
    let fx = dash_fx();
    fx.write(
        "work/skip.ics",
        &ics(
            "skip",
            "Synthetic cancelled",
            "DUE;VALUE=DATE:20261117\r\nSTATUS:CANCELLED\r\nX-TWYDO-CANCELLED:20261117T080000Z\r\n",
        ),
    );
    let td = start(&fx, |_| {});
    let uids = |v: &ViewsGetResult| -> Vec<String> {
        let rows = v.sections.iter().flat_map(|s| &s.rows);
        rows.map(|r| r.uid.clone()).collect()
    };
    let dash = uids(&dashboard(&td));
    assert!(dash.contains(&"fin".to_string()), "{dash:?}");
    assert!(!dash.contains(&"skip".to_string()), "{dash:?}");
    let done = get(&td, "done");
    let (skip, fin) = (row(&done, "skip"), row(&done, "fin"));
    assert!(skip.completed && skip.cancelled);
    assert!(fin.completed && !fin.cancelled);
}

#[test]
fn dashboard_sections_in_order() {
    let td = start(&dash_fx(), |_| {});
    let v = dashboard(&td);
    let keys: Vec<_> = v.sections.iter().map(|s| s.group).collect();
    assert_eq!(
        keys,
        vec![
            SectionKey::Overdue,
            SectionKey::Today,
            SectionKey::Completed,
            SectionKey::Tomorrow,
            SectionKey::DayAfterTomorrow,
            SectionKey::Next7Days,
            SectionKey::Next30Days,
        ]
    );
    let per: Vec<Vec<String>> = v
        .sections
        .iter()
        .map(|s| s.rows.iter().map(|r| r.uid.clone()).collect())
        .collect();
    assert_eq!(
        per,
        vec![
            vec!["late"],
            vec!["now"],
            vec!["fin"],
            vec!["next"],
            vec!["after"],
            vec!["week"],
            vec!["month"],
        ]
    );
    let today = NaiveDate::from_ymd_opt(2026, 11, 17).unwrap();
    assert_eq!(v.sections[2].date, Some(today));
    assert!(v.sections[2].rows[0].completed);
    assert_eq!(v.title, "Dashboard");
    let c = v.capture.expect("capture");
    assert_eq!((c.collection.as_str(), c.due), ("inbox", None));
    // Not a sidebar entry.
    let listed = td
        .client()
        .call::<_, ViewsListResult>("views.list", json!({}))
        .unwrap();
    assert!(
        items(&listed)
            .iter()
            .all(|i| i.view.view != ViewName::Dashboard)
    );
}

#[test]
fn dashboard_upcoming_follows_all_order() {
    let fx = Fixture::new(&[]);
    fx.write(
        "inbox/a.ics",
        &ics("a", "Synthetic", "DUE;VALUE=DATE:20261121\r\n"),
    );
    fx.write(
        "inbox/b.ics",
        &ics("b", "Synthetic", "DUE;VALUE=DATE:20261205\r\n"),
    );
    fx.write(
        "inbox/s.ics",
        &ics(
            "s",
            "Synthetic",
            "DTSTART;VALUE=DATE:20261119\r\nDUE;VALUE=DATE:20270122\r\n",
        ),
    );
    let td = start(&fx, |_| {});
    let v = dashboard(&td);
    let got = upcoming_uids(&v);
    assert_eq!(got, all_upcoming(&td));
    assert_eq!(got.len(), 3);
    let future = v
        .sections
        .iter()
        .find(|s| s.group == SectionKey::Future)
        .expect("future section");
    assert_eq!(future.rows[0].uid, "s");
    let pos = |u: &str| got.iter().position(|x| x == u).unwrap();
    assert!(pos("a") < pos("s"));
}

#[test]
fn dashboard_upcoming_capped_at_ten() {
    let fx = Fixture::new(&[]);
    let first = NaiveDate::from_ymd_opt(2026, 11, 21).unwrap();
    for i in 0..12 {
        let day = first + chrono::Days::new(i);
        let uid = format!("u{i:02}");
        fx.write(
            &format!("inbox/{uid}.ics"),
            &ics(
                &uid,
                "Synthetic",
                &format!("DUE;VALUE=DATE:{}\r\n", day.format("%Y%m%d")),
            ),
        );
    }
    let td = start(&fx, |_| {});
    let got = upcoming_uids(&dashboard(&td));
    assert_eq!(got.len(), 10);
    assert_eq!(got, all_upcoming(&td));
}

#[test]
fn dashboard_skips_children() {
    let fx = Fixture::new(&[]);
    fx.write(
        "inbox/p.ics",
        &ics("p", "Synthetic parent", "DUE;VALUE=DATE:20261125\r\n"),
    );
    fx.write(
        "inbox/c.ics",
        &ics("c", "Synthetic child", "RELATED-TO;RELTYPE=PARENT:p\r\n"),
    );
    fx.write(
        "inbox/chk.ics",
        &ics("chk", "Synthetic checklist", "DUE;VALUE=DATE:20261118\r\n"),
    );
    fx.write(
        "inbox/item.ics",
        &ics(
            "item",
            "Synthetic item",
            "RELATED-TO;RELTYPE=PARENT:chk\r\n",
        ),
    );
    let td = start(&fx, |_| {});
    // The undated item is not in Next 7 Days at all.
    assert!(!uids(&get_ref(&td, json!({"view": "next_days", "days": 7}))).contains(&"item".into()));
    let v = dashboard(&td);
    assert!(
        v.sections
            .iter()
            .flat_map(|s| &s.rows)
            .all(|r| r.depth == 0)
    );
    let got = uids(&v);
    assert!(got.contains(&"p".to_string()) && got.contains(&"chk".to_string()));
    assert!(!got.contains(&"c".to_string()) && !got.contains(&"item".to_string()));
}

#[test]
fn dashboard_lists_dated_children_on_their_own_days() {
    let fx = Fixture::new(&[]);
    fx.write(
        "inbox/p.ics",
        &ics("p", "Synthetic parent", "DUE;VALUE=DATE:20261118\r\n"),
    );
    for (uid, dates) in [
        ("soon", "DUE;VALUE=DATE:20261119\r\n"),
        ("in-five", "DUE;VALUE=DATE:20261122\r\n"),
        (
            "started",
            "DTSTART;VALUE=DATE:20261116\r\nDUE;VALUE=DATE:20261118\r\n",
        ),
    ] {
        let extra = format!("RELATED-TO;RELTYPE=PARENT:p\r\n{dates}");
        fx.write(
            &format!("inbox/{uid}.ics"),
            &ics(uid, "Synthetic child", &extra),
        );
    }
    let td = start(&fx, |_| {});
    let v = dashboard(&td);
    let section = |k: SectionKey| -> Vec<String> {
        v.sections
            .iter()
            .filter(|s| s.group == k)
            .flat_map(|s| s.rows.iter().map(|r| r.uid.clone()))
            .collect()
    };
    // A started child is in progress today, and is not repeated on its due day.
    assert_eq!(section(SectionKey::Today), ["started"]);
    assert_eq!(section(SectionKey::Tomorrow), ["p"]);
    assert_eq!(section(SectionKey::DayAfterTomorrow), ["soon"]);
    // All nests this one beneath its open parent, so Upcoming has no row for it.
    assert!(!uids(&v).contains(&"in-five".to_string()));
}

#[test]
fn dashboard_follows_next_days_rules() {
    let fx = Fixture::new(&[]);
    fx.write(
        "inbox/later-start.ics",
        &ics(
            "later-start",
            "Synthetic",
            "DUE;VALUE=DATE:20261118\r\nDTSTART;VALUE=DATE:20261119\r\n",
        ),
    );
    fx.write(
        "quiet/q-now.ics",
        &ics("q-now", "Synthetic", "DUE;VALUE=DATE:20261117\r\n"),
    );
    fx.write(
        "quiet/q-next.ics",
        &ics("q-next", "Synthetic", "DUE;VALUE=DATE:20261118\r\n"),
    );
    fx.write(
        "quiet/q-after.ics",
        &ics("q-after", "Synthetic", "DUE;VALUE=DATE:20261119\r\n"),
    );
    let td = start(&fx, |c| {
        let p = twydo_core::config::ListPrefs {
            show_in_all: false,
            ..Default::default()
        };
        c.lists.insert("quiet".into(), p);
    });
    let v = dashboard(&td);
    let section = |k: SectionKey| -> Vec<String> {
        v.sections
            .iter()
            .filter(|s| s.group == k)
            .flat_map(|s| s.rows.iter().map(|r| r.uid.clone()))
            .collect()
    };
    assert_eq!(section(SectionKey::Tomorrow), ["later-start"]);
    assert!(section(SectionKey::DayAfterTomorrow).is_empty());
    assert_eq!(section(SectionKey::Today), ["q-now"]);
}

#[test]
fn dashboard_open_count_excludes_upcoming() {
    let td = start(&dash_fx(), |_| {});
    let v = dashboard(&td);
    assert_eq!(v.open_count, 4);
    let day_rows = v
        .sections
        .iter()
        .filter(|s| {
            matches!(
                s.group,
                SectionKey::Overdue
                    | SectionKey::Today
                    | SectionKey::Tomorrow
                    | SectionKey::DayAfterTomorrow
            )
        })
        .flat_map(|s| &s.rows)
        .filter(|r| !r.completed)
        .count();
    assert_eq!(v.open_count, day_rows);
}

#[test]
fn dashboard_refuses_list_param() {
    let td = start(&dash_fx(), |_| {});
    let e = td
        .client()
        .call::<_, ViewsGetResult>("views.get", json!({"view": "dashboard", "list": "inbox"}))
        .unwrap_err();
    assert_eq!(kind(&e), ErrorKind::Invalid);
}

#[test]
fn the_dashboard_uses_the_changed_due() {
    // The series gives 30 November; this occurrence was moved to today.
    let fx = Fixture::new(&[]);
    fx.write(
        "inbox/moved.ics",
        &ics(
            "moved",
            "Synthetic",
            "DUE;VALUE=DATE:20261117\r\nRRULE:FREQ=MONTHLY;BYMONTHDAY=-1\r\n\
             X-TWYDO-SERIES-DUE;VALUE=DATE;X-TWYDO-FOR=20261117:20261130\r\n",
        ),
    );
    let td = start(&fx, |c| {
        c.storage.format = twydo_core::config::StorageFormat::New
    });
    let r = get_ref(&td, json!({"view": "dashboard"}));
    let today = r
        .sections
        .iter()
        .find(|s| s.group == SectionKey::Today)
        .unwrap();
    assert_eq!(today.rows.len(), 1);
    assert_eq!(today.rows[0].uid, "moved");
}
