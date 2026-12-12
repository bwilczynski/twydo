//! `export` semantics over synthetic fixtures.

mod common;

use common::{Fixture, TestDaemon};
use twydo_daemon::protocol::reports::ExportResult;
use twydo_daemon::server::lane::LongKind;

fn ics(uid: &str, extra: &str) -> String {
    format!(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VTODO\r\nUID:{uid}\r\nSUMMARY:Synthetic {uid}\r\n{extra}END:VTODO\r\nEND:VCALENDAR\r\n"
    )
}

fn fx() -> Fixture {
    let fx = Fixture::new(&[]);
    fx.write(
        "c/weekly.ics",
        &ics("weekly", "DUE;VALUE=DATE:20261107\r\nRRULE:FREQ=WEEKLY\r\n"),
    );
    // A completed hourly task: the model keeps it read-only.
    fx.write(
        "c/blocked.ics",
        &ics("blocked", "STATUS:COMPLETED\r\nRRULE:FREQ=HOURLY\r\n"),
    );
    fx
}

fn export(c: &twydo_daemon::client::Client) -> ExportResult {
    c.call("export", serde_json::json!({})).unwrap()
}

#[test]
fn export_matches_schema_v2() {
    let fx = fx();
    fx.write(
        "a/own.ics",
        &ics(
            "own",
            "X-TWYDO-ORDER:7\r\nDUE;VALUE=DATE:20261107\r\nRRULE:FREQ=MONTHLY;BYMONTHDAY=7\r\n",
        ),
    );
    fx.write(
        "c/weekly.ics",
        &ics("weekly", "DUE;TZID=America/New_York:20261106T090000\r\nRRULE:FREQ=WEEKLY\r\nBEGIN:VALARM\r\nACTION:DISPLAY\r\nTRIGGER:-PT15M\r\nEND:VALARM\r\n"),
    );
    fx.write("a/displayname", "A");
    fx.write("a/color", "#102030");
    let td = TestDaemon::start(&fx);
    let r = export(&td.client());
    assert_eq!(r.skipped, 0);
    let d = &r.document;
    assert_eq!(d["schema"], 2);
    let cols: Vec<&str> = d["collections"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["id"].as_str().unwrap())
        .collect();
    let mut sorted = cols.clone();
    sorted.sort();
    assert_eq!(cols, sorted);
    assert!(cols.contains(&"a") && cols.contains(&"c"), "{cols:?}");
    let a = d["collections"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["id"] == "a")
        .unwrap();
    assert_eq!(a["color"], "#102030");
    assert_eq!(a["display_name"], "A");
    let keys: Vec<(String, String)> = d["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| {
            (
                t["collection"].as_str().unwrap().into(),
                t["uid"].as_str().unwrap().into(),
            )
        })
        .collect();
    let mut sorted = keys.clone();
    sorted.sort();
    assert_eq!(keys, sorted);
    assert_eq!(keys.len(), 3);
    let own = d["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["uid"] == "own")
        .unwrap();
    assert_eq!(own["order"], 7);
    assert_eq!(own["rrule"], "FREQ=MONTHLY;BYMONTHDAY=7");
    assert_eq!(own["due"], "2026-11-07");
    assert_eq!(own["due_is_date"], true);
    let timed = d["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["uid"] == "weekly")
        .unwrap();
    assert_eq!(timed["due"], "2026-11-06T09:00:00-05:00");
    assert_eq!(timed["alarms"][0]["relative_seconds"], -900);
    assert_eq!(timed["alarms"][0]["related_end"], false);
}

#[test]
fn export_ignores_queued_edits() {
    let fx = fx();
    let td = TestDaemon::start(&fx);
    let c = td.client();
    let job = td.handle().hold_long(LongKind::Test);
    let r = common::submit(&c, common::edit_title("weekly", "Edited")).unwrap();
    assert_eq!(
        r.outcome,
        twydo_daemon::protocol::methods::WriteOutcome::Queued
    );
    // The published (planning) view shows the edit; the export does not.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        let snap: twydo_daemon::protocol::wire::WireSnapshot =
            c.call("snapshot.get", serde_json::json!({})).unwrap();
        if snap.tasks.iter().any(|t| t.task.summary == "Edited") {
            break;
        }
        assert!(std::time::Instant::now() < deadline, "edit never shown");
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let doc = export(&c).document;
    let titles: Vec<&str> = doc["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["summary"].as_str().unwrap())
        .collect();
    assert!(titles.contains(&"Synthetic weekly"), "{titles:?}");
    assert!(!titles.contains(&"Edited"), "{titles:?}");
    drop(job);
}

#[test]
fn export_counts_unparseable_files() {
    let fx = fx();
    fx.write("c/broken.ics", "this is not a calendar\r\n");
    let td = TestDaemon::start(&fx);
    let r = export(&td.client());
    assert_eq!(r.skipped, 1);
    assert_eq!(r.document["tasks"].as_array().unwrap().len(), 2);
}
