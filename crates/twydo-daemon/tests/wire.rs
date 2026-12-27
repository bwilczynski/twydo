mod common;

use twydo_core::config::Config;
use twydo_core::edit::{Change, Op};
use twydo_daemon::protocol::wire::{from_wire, to_wire};

#[test]
fn wire_round_trip_keeps_what_views_need() {
    let fx = common::Fixture::new(&[
        ("inbox", "p1", "Synthetic project", None),
        ("inbox", "c1", "Synthetic item one", Some("p1")),
        ("inbox", "c2", "Synthetic item two", Some("p1")),
    ]);
    let snap = fx.snapshot().with_pending(["c1".to_string()].into());
    let back = from_wire(
        serde_json::from_str(&serde_json::to_string(&to_wire(&snap, 7)).unwrap()).unwrap(),
    );
    assert_eq!(
        back.config,
        fx.config(),
        "the client's configuration comes from the snapshot"
    );
    assert_eq!(back.tasks.len(), 3);
    let p = back.find("p1").unwrap();
    assert_eq!(
        back.children(p).len(),
        2,
        "parent links resolve on the client"
    );
    assert!(back.is_pending(back.find("c1").unwrap()));
    assert_eq!(back.tasks[p].path, fx.vdir().join("inbox/p1.ics"));
    assert_eq!(back.rev(p), snap.rev(snap.find("p1").unwrap()));
}

#[test]
fn wire_paths_are_vdir_relative_and_carry_no_bytes() {
    let fx = common::Fixture::new(&[("inbox", "u1", "Synthetic", None)]);
    let json = serde_json::to_value(to_wire(&fx.snapshot(), 1)).unwrap();
    assert_eq!(json["tasks"][0]["path"], "inbox/u1.ics");
    assert!(!json.to_string().contains("BEGIN:VCALENDAR"));
    assert_eq!(json["tasks"][0]["rev"].as_str().unwrap().len(), 16);
}

#[test]
fn a_full_config_round_trips() {
    // every table set: lists prefs, groups, writes, sync, week_start, work_days, morning_time
    let cfg = common::full_config();
    let mut back: Config = serde_json::from_value(serde_json::to_value(&cfg).unwrap()).unwrap();
    back.storage = cfg.storage;
    assert_eq!(back, cfg);
}

#[test]
fn queued_op_encoding_is_unchanged() {
    // Queue files written before this change must still read.
    let op = Op::Edit {
        uid: "u1".into(),
        changes: vec![Change::Summary("X".into())],
    };
    assert_eq!(
        serde_json::to_string(&op).unwrap(),
        r#"{"Edit":{"uid":"u1","changes":[{"Summary":"X"}]}}"#
    );
}

const ALARM_ICS: &str = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//synthetic//EN\r\nBEGIN:VTODO\r\nUID:alarm\r\nSUMMARY:With alarm\r\nDUE:20261114T093000Z\r\nBEGIN:VALARM\r\nACTION:DISPLAY\r\nDESCRIPTION:x\r\nTRIGGER;VALUE=DATE-TIME:20261114T083000Z\r\nEND:VALARM\r\nEND:VTODO\r\nEND:VCALENDAR\r\n";
const RRULE_ICS: &str = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//synthetic//EN\r\nBEGIN:VTODO\r\nUID:until\r\nSUMMARY:Repeats\r\nDUE;VALUE=DATE:20261114\r\nRRULE:FREQ=WEEKLY;UNTIL=20271231T000000Z\r\nEND:VTODO\r\nEND:VCALENDAR\r\n";
const ZONED_ICS: &str = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//synthetic//EN\r\nBEGIN:VTODO\r\nUID:zoned\r\nSUMMARY:Zoned\r\nDUE;TZID=Europe/Berlin:20261114T093000\r\nEND:VTODO\r\nEND:VCALENDAR\r\n";
const DATE_ICS: &str = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//synthetic//EN\r\nBEGIN:VTODO\r\nUID:dateonly\r\nSUMMARY:Date only\r\nDUE;VALUE=DATE:20261114\r\nEND:VTODO\r\nEND:VCALENDAR\r\n";

#[test]
fn wire_round_trip_keeps_alarms_rrule_and_zoned_due() {
    let fx = common::Fixture::new(&[]);
    fx.write("inbox/alarm.ics", ALARM_ICS);
    fx.write("inbox/until.ics", RRULE_ICS);
    fx.write("inbox/zoned.ics", ZONED_ICS);
    fx.write("inbox/dateonly.ics", DATE_ICS);
    let snap = fx.snapshot();
    assert_eq!(snap.tasks.len(), 4, "{:?}", snap.errors);
    let back = from_wire(
        serde_json::from_str(&serde_json::to_string(&to_wire(&snap, 3)).unwrap()).unwrap(),
    );
    for t in &snap.tasks {
        let b = &back.tasks[back.find(&t.uid).unwrap()];
        let mut want = t.clone();
        want.path = fx.vdir().join(&t.path);
        assert_eq!(b, &want, "task {} changed on the wire", t.uid);
        let i = back.find(&t.uid).unwrap();
        assert_eq!(
            back.rev(i),
            snap.rev(snap.find(&t.uid).unwrap()),
            "revision of {}",
            t.uid
        );
    }
    let alarm = &back.tasks[back.find("alarm").unwrap()];
    assert!(!alarm.alarms.is_empty(), "{alarm:?}");
    let until = &back.tasks[back.find("until").unwrap()];
    assert!(
        until.rrule.as_deref().is_some_and(|r| r.contains("UNTIL")),
        "{until:?}"
    );
}

#[test]
fn an_empty_wire_rev_stays_unknown() {
    let fx = common::Fixture::new(&[("inbox", "u1", "Synthetic", None)]);
    let mut wire = to_wire(&fx.snapshot(), 1);
    assert_eq!(wire.tasks[0].rev.len(), 16);
    wire.tasks[0].rev = String::new();
    let back = from_wire(wire);
    assert_eq!(back.rev(back.find("u1").unwrap()), None);
}

#[test]
fn wire_config_never_carries_the_daemon_table() {
    let fx = common::Fixture::new(&[("inbox", "u1", "Synthetic", None)]);
    let mut snap = fx.snapshot();
    snap.config.daemon.unit_warning = false;
    let wire = to_wire(&snap, 1);
    let json = serde_json::to_value(&wire.config).unwrap();
    assert!(json.get("daemon").is_none(), "{json}");
    assert!(!wire.unit_warning);
    let back = from_wire(serde_json::from_str(&serde_json::to_string(&wire).unwrap()).unwrap());
    assert!(!back.config.daemon.unit_warning);
}

#[test]
fn filters_travel_beside_the_config_and_come_back() {
    let fx = common::Fixture::new(&[("inbox", "u1", "Synthetic", None)]);
    let mut snap = fx.snapshot();
    let none = serde_json::to_value(to_wire(&snap, 1)).unwrap();
    assert!(none.get("filters").is_none(), "{none}");
    snap.config.filters = twydo_core::filters::Filters {
        list: vec![twydo_core::filters::Filter {
            name: "A".into(),
            query: "is:open".into(),
        }],
        left_out: vec!["config: filter 2 is left out: query is missing".into()],
    };
    let json = serde_json::to_value(to_wire(&snap, 1)).unwrap();
    // A client of 0.10.1 refuses keys of `config` that it does not know, and only those.
    let known = none["config"].as_object().unwrap();
    for key in json["config"].as_object().unwrap().keys() {
        assert!(known.contains_key(key) && key != "filters", "{key}");
    }
    let back = from_wire(serde_json::from_value(json).unwrap());
    assert_eq!(back.config.filters, snap.config.filters);
    assert!(
        from_wire(serde_json::from_value(none).unwrap())
            .config
            .filters
            .list
            .is_empty()
    );
}

#[test]
fn a_snapshot_without_unit_warning_decodes_as_true() {
    let fx = common::Fixture::new(&[("inbox", "u1", "Synthetic", None)]);
    let mut json = serde_json::to_value(to_wire(&fx.snapshot(), 1)).unwrap();
    json.as_object_mut()
        .unwrap()
        .remove("unit_warning")
        .unwrap();
    let wire: twydo_daemon::protocol::wire::WireSnapshot = serde_json::from_value(json).unwrap();
    assert!(wire.unit_warning);
    assert!(from_wire(wire).config.daemon.unit_warning);
}

#[test]
fn a_new_format_family_survives_publication_and_the_client_rebuild() {
    use twydo_core::config::StorageFormat;
    use twydo_core::vdir::load_as;
    use twydo_core::views::Snapshot;
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../twydo-core/tests/data/own/classify");
    for case in ["clean-family", "third-level"] {
        let dir = root.join(case);
        let report = load_as(&dir, StorageFormat::New, chrono_tz::UTC).unwrap();
        let config = Config::with_vdir(root.clone());
        let classified = report.tasks.clone();
        let snap = Snapshot::new(report, config);
        let back = from_wire(
            serde_json::from_str(&serde_json::to_string(&to_wire(&snap, 1)).unwrap()).unwrap(),
        );
        assert_eq!(back.tasks.len(), classified.len(), "{case}");
        for (a, b) in classified.iter().zip(&back.tasks) {
            assert_eq!(
                (&a.uid, &a.blocked, &a.parent, &a.warnings),
                (&b.uid, &b.blocked, &b.parent, &b.warnings),
                "{case}"
            );
        }
    }
}

#[test]
fn a_snapshot_keeps_blocked_and_warnings_through_the_wire() {
    // The client must show the same reason and warnings as the daemon.
    let fx = common::Fixture::new(&[
        ("inbox", "p1", "Synthetic parent", None),
        ("inbox", "c1", "Synthetic child", Some("p1")),
        ("inbox", "r1", "Synthetic repeat", None),
    ]);
    let text = fx.read("inbox/r1.ics");
    fx.write(
        "inbox/r1.ics",
        &text.replace("END:VTODO", "RRULE:FREQ=NOPE\r\nEND:VTODO"),
    );
    let td = common::TestDaemon::start(&fx);
    let wire = common::snapshot(&td.client());
    let published: Vec<_> = wire
        .tasks
        .iter()
        .map(|t| {
            (
                t.task.uid.clone(),
                t.task.blocked.clone(),
                t.task.warnings.clone(),
            )
        })
        .collect();
    let r = published.iter().find(|t| t.0 == "r1").unwrap();
    assert!(r.1.is_some(), "{published:?}");
    let back = from_wire(wire);
    let client: Vec<_> = back
        .tasks
        .iter()
        .map(|t| (t.uid.clone(), t.blocked.clone(), t.warnings.clone()))
        .collect();
    assert_eq!(client, published);
}

#[test]
fn the_storage_format_survives_the_wire() {
    use twydo_core::config::StorageFormat;
    let fx = common::Fixture::new(&[("inbox", "u1", "Synthetic", None)]);
    let json = serde_json::to_value(to_wire(&fx.snapshot(), 1)).unwrap();
    assert_eq!(json["storage"], "new");
    let back = from_wire(serde_json::from_value(json).unwrap());
    assert_eq!(back.storage_format(), StorageFormat::New);
}

#[test]
fn a_list_order_survives_the_wire_and_may_be_absent() {
    let fx = common::Fixture::new(&[("inbox", "u1", "Synthetic", None)]);
    fx.write("inbox/order", "1536\n");
    fx.write("other/order", "x");
    let snap = fx.snapshot();
    let json = serde_json::to_string(&to_wire(&snap, 1)).unwrap();
    let back = from_wire(serde_json::from_str(&json).unwrap());
    let order = |id: &str| back.collections.iter().find(|c| c.id == id).unwrap().order;
    assert_eq!((order("inbox"), order("other")), (Some(1536), None));

    let mut value: serde_json::Value = serde_json::from_str(&json).unwrap();
    for c in value["collections"].as_array_mut().unwrap() {
        assert_eq!(c.get("order").is_some(), c["id"] == "inbox");
        c.as_object_mut().unwrap().remove("order");
    }
    let back = from_wire(serde_json::from_value(value).unwrap());
    assert!(back.collections.iter().all(|c| c.order.is_none()));
}
