//! `plan_import`: the outcome, the report and the printed list config. Synthetic content and
//! fixtures only.

use crate as twydo_core;

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

use super::fixture_support::{fixture, new_config, old_config, snapshot_from, synthetic};
use chrono::{DateTime, TimeZone, Utc};
use twydo_core::config::{Config, Group, ListPrefs};
use twydo_core::import::classify::Class;
use twydo_core::import::compare::NotRun;
use twydo_core::import::report::{Entry, ListConfig, Report};
use twydo_core::import::snapshot::SourceSnapshot;
use twydo_core::import::{
    ImportError, Options, Outcome, Quarantine, ResourceKey, plan_import, plan_import_with,
};

fn now() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2027, 3, 1, 0, 0, 0).unwrap()
}

fn opts(accept: &[&str]) -> Options {
    Options {
        accept: accept
            .iter()
            .map(|s| s.to_string())
            .collect::<BTreeSet<_>>(),
        now: now(),
    }
}

type Change = Box<dyn Fn(&mut Config)>;
type Items<'a> = [(&'a str, &'a str, Vec<u8>)];

fn plan_with(
    items: &Items,
    old: &Config,
    new: &Config,
    o: &Options,
) -> (Result<Outcome, ImportError>, tempfile::TempDir) {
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
    let dir = snapshot_from(&pairs);
    let (snap, _) = SourceSnapshot::load(dir.path()).unwrap();
    let scratch = tempfile::tempdir().unwrap();
    let r = plan_import(&snap, dir.path(), old, new, scratch.path(), o);
    (r, scratch)
}

fn plan(items: &Items, accept: &[&str]) -> Outcome {
    let ids: BTreeSet<&str> = items.iter().map(|i| i.0).collect();
    let ids: Vec<&str> = ids.into_iter().collect();
    let (r, _s) = plan_with(items, &old_config(&ids), &new_config(), &opts(accept));
    r.unwrap()
}

#[test]
fn settings_mismatch_is_refused_before_classifying() {
    let body = synthetic("a", &["DUE:20270310T090000"]);
    let items = [("l", "a.ics", body)];
    let old = old_config(&["l"]);
    let cases: [(&str, Change); 3] = [
        ("timezone", Box::new(|c| c.timezone = Some("UTC".into()))),
        (
            "morning_time",
            Box::new(|c| c.morning_time = chrono::NaiveTime::from_hms_opt(7, 0, 0).unwrap()),
        ),
        (
            "catch_up_hours",
            Box::new(|c| c.notifications.catch_up_hours += 1),
        ),
    ];
    for (field, change) in cases {
        let mut new = new_config();
        change(&mut new);
        let (r, _s) = plan_with(&items, &old, &new, &opts(&[]));
        match r {
            Err(ImportError::Refused(m)) => assert!(m.contains(field), "{field}: {m}"),
            other => panic!("{field}: {other:?}"),
        }
    }
}

#[test]
fn quarantined_resource_with_obligations_blocks_until_accepted_by_key_or_uid() {
    let items = [
        ("l", "a.ics", synthetic("dup", &["DUE:20270310T090000"])),
        ("l", "b.ics", synthetic("dup", &["DUE:20270311T090000"])),
        ("l", "c.ics", synthetic("solo", &["DUE:20270312T090000"])),
        ("l", "d.ics", synthetic("solo", &["DUE:20270313T090000"])),
    ];
    let o = plan(&items, &[]);
    assert_eq!(o.quarantined.len(), 4);
    assert!(o.quarantined.iter().all(|q| !q.obligations.is_empty()));
    assert_eq!(
        o.blocking(&opts(&[])).len(),
        4,
        "{:?}",
        o.blocking(&opts(&[]))
    );
    // by key
    let keys: Vec<String> = o.quarantined.iter().map(|q| q.key.to_string()).collect();
    let all: Vec<&str> = keys.iter().map(String::as_str).collect();
    assert!(o.blocking(&opts(&all)).is_empty());
    assert_eq!(o.blocking(&opts(&all[..3])).len(), 1);
    // a UID shared by two resources is not a valid acceptance
    assert_eq!(o.blocking(&opts(&["dup"])).len(), 4);
}

#[test]
fn a_quarantined_resource_with_a_unique_uid_is_accepted_by_that_uid() {
    // No built-in reason quarantines a single VTODO with a unique UID, so the predicate is
    // driven with entries built by hand: two such resources, one accepted by its UID.
    let entry = |name: &str, uid: &str| Quarantine {
        key: ResourceKey {
            collection: "l".into(),
            href: format!("https://dav.example.test/l/{name}"),
        },
        uid: Some(uid.into()),
        reason: "set aside".into(),
        title: uid.into(),
        obligations: vec!["DUE:20270310T090000".into()],
    };
    let o = Outcome {
        payloads: Vec::new(),
        converted: Vec::new(),
        read_only: Vec::new(),
        quarantined: vec![entry("a.ics", "solo-a"), entry("b.ics", "solo-b")],
        differences: Vec::new(),
        not_run: Vec::new(),
        byte_failures: Vec::new(),
        report: Report::default(),
        config: ListConfig::default(),
    };
    assert_eq!(o.blocking(&opts(&[])).len(), 2);
    // Accepting one by its UID leaves the adjacent resource blocking.
    let left = o.blocking(&opts(&["solo-a"]));
    assert_eq!(left.len(), 1, "{left:?}");
    assert!(left[0].contains("b.ics"), "{left:?}");
    assert!(o.blocking(&opts(&["solo-a", "solo-b"])).is_empty());
}

#[test]
fn a_mixed_uid_resource_is_accepted_by_key_only() {
    // a mixed-UID resource carries two UIDs: quarantined, accepted by key only
    let two = b"BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VTODO\r\nUID:x\r\nDUE:20270310T090000\r\n\
END:VTODO\r\nBEGIN:VTODO\r\nUID:y\r\nEND:VTODO\r\nEND:VCALENDAR\r\n"
        .to_vec();
    let items = [("l", "m.ics", two)];
    let o = plan(&items, &[]);
    assert_eq!(o.quarantined.len(), 1);
    assert_eq!(o.quarantined[0].uid, None);
    assert_eq!(o.blocking(&opts(&["x"])).len(), 1);
    let key = o.quarantined[0].key.to_string();
    assert!(o.blocking(&opts(&[&key])).is_empty());
}

#[test]
fn unparseable_quarantine_is_accepted_by_its_key() {
    let items = [("l", "junk.ics", b"not a calendar at all".to_vec())];
    let o = plan(&items, &[]);
    assert_eq!(o.quarantined.len(), 1);
    assert_eq!(o.quarantined[0].obligations, vec!["unparseable: unknown"]);
    assert_eq!(o.blocking(&opts(&[])).len(), 1);
    let key = o.quarantined[0].key.to_string();
    assert!(o.blocking(&opts(&[&key])).is_empty());
}

#[test]
fn quarantined_resource_without_obligations_does_not_block() {
    let items = [
        ("l", "a.ics", synthetic("dup", &[])),
        ("l", "b.ics", synthetic("dup", &[])),
    ];
    let o = plan(&items, &[]);
    assert_eq!(o.quarantined.len(), 2);
    assert!(o.quarantined.iter().all(|q| q.obligations.is_empty()));
    assert!(o.blocking(&opts(&[])).is_empty());
}

#[test]
fn read_only_resource_whose_deliveries_change_blocks() {
    // under the old rules an end-relative alert on a task without a due fires nothing; the new
    // reader counts it from the start
    let body = synthetic(
        "ro",
        &[
            "DTSTART:20270310T090000",
            "RDATE:20270311T090000",
            "BEGIN:VALARM",
            "ACTION:DISPLAY",
            "DESCRIPTION:x",
            "TRIGGER;RELATED=END:-PT1H",
            "END:VALARM",
        ],
    );
    let o = plan(&[("l", "ro.ics", body)], &[]);
    assert_eq!(o.read_only.len(), 1);
    assert!(
        o.differences.iter().any(|d| d.allowed.is_none()),
        "{:?}",
        o.differences
    );
    assert!(!o.blocking(&opts(&[])).is_empty());
}

#[test]
fn every_resource_has_one_outcome() {
    let items = [
        ("l", "ok.ics", synthetic("ok", &["DUE:20270310T090000"])),
        ("l", "ro.ics", synthetic("ro", &["RDATE:20270311T090000"])),
        ("l", "d1.ics", synthetic("dup", &[])),
        ("l", "d2.ics", synthetic("dup", &[])),
        ("m", "j.ics", b"junk".to_vec()),
    ];
    let o = plan(&items, &[]);
    assert_eq!(o.converted.len(), 1);
    assert_eq!(o.read_only.len(), 1);
    assert_eq!(o.quarantined.len(), 3);
    assert_eq!(o.payloads.len(), 2);
}

#[test]
fn converted_resources_read_writable_and_preserved_ones_read_only() {
    let state = fixture("complete/mixed-families/seed");
    let lists: Vec<(String, std::path::PathBuf)> = fs::read_dir(&state)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.is_dir())
        .map(|p| (p.file_name().unwrap().to_string_lossy().into_owned(), p))
        .collect();
    let pairs: Vec<(&str, &Path)> = lists
        .iter()
        .map(|(n, p)| (n.as_str(), p.as_path()))
        .collect();
    let dir = snapshot_from(&pairs);
    let (snap, _) = SourceSnapshot::load(dir.path()).unwrap();
    let ids: Vec<&str> = lists.iter().map(|(n, _)| n.as_str()).collect();
    let scratch = tempfile::tempdir().unwrap();
    let o = plan_import(
        &snap,
        dir.path(),
        &old_config(&ids),
        &new_config(),
        scratch.path(),
        &opts(&[]),
    )
    .unwrap();
    assert!(!o.converted.is_empty());
    assert!(
        o.blocking(&opts(&[])).is_empty(),
        "{:?}",
        o.blocking(&opts(&[]))
    );
    // a read-only one is preserved byte for byte
    let items = [("l", "ro.ics", synthetic("ro", &["RDATE:20270311T090000"]))];
    let o = plan(&items, &[]);
    assert_eq!(o.read_only.len(), 1);
    assert_eq!(o.payloads[0].1, items[0].2);
}

#[test]
fn byte_check_failure_blocks() {
    let items = [("l", "a.ics", synthetic("a", &["DUE:20270310T090000"]))];
    let o = plan(&items, &[]);
    assert!(o.blocking(&opts(&[])).is_empty());
    let mut bad = o;
    bad.byte_failures
        .push((bad.converted[0].key.clone(), "changed".into()));
    assert_eq!(bad.blocking(&opts(&[])).len(), 1);
}

fn mapping_config() -> Config {
    let mut c = old_config(&[]);
    c.lists.insert(
        "a".into(),
        ListPrefs {
            archived: true,
            ..ListPrefs::default()
        },
    );
    c.lists.insert(
        "b".into(),
        ListPrefs {
            hidden: true,
            ..ListPrefs::default()
        },
    );
    c.groups.push(Group {
        name: "G".into(),
        lists: vec!["a".into(), "b".into()],
    });
    c.default_list = Some("b".into());
    c
}

fn outcome_for(old: &Config, items: &Items) -> Outcome {
    let (r, _s) = plan_with(items, old, &new_config(), &opts(&[]));
    r.unwrap()
}

fn two_lists() -> Vec<(&'static str, &'static str, Vec<u8>)> {
    vec![
        ("a", "1.ics", synthetic("t1", &[])),
        ("b", "2.ics", synthetic("t2", &[])),
    ]
}

#[test]
fn printed_config_maps_ids_with_archived_hidden_groups_and_default() {
    let o = outcome_for(&mapping_config(), &two_lists());
    let ids: BTreeMap<String, String> = [("a", "X"), ("b", "Y")]
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
    let text = o.config.render(&ids, false).unwrap();
    let v: toml::Table = toml::from_str(&text).unwrap();
    assert_eq!(v["lists"]["X"]["archived"].as_bool(), Some(true));
    assert_eq!(v["lists"]["Y"]["hidden"].as_bool(), Some(true));
    assert_eq!(v["groups"][0]["name"].as_str(), Some("G"));
    let g: Vec<&str> = v["groups"][0]["lists"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x.as_str().unwrap())
        .collect();
    assert_eq!(g, ["X", "Y"]);
    assert_eq!(v["default_list"].as_str(), Some("Y"));
    assert!(text.contains("# a") || text.contains("# "), "{text}");
}

#[test]
fn printed_config_escapes_names_and_drops_missing_lists() {
    let mut old = mapping_config();
    old.lists.insert("gone".into(), ListPrefs::default());
    old.groups[0].lists.push("gone".into());
    let o = outcome_for(&old, &two_lists());
    assert_eq!(o.report.missing_lists, vec!["gone".to_string()]);
    let ids: BTreeMap<String, String> = [("a", "X\"\n[evil]"), ("b", "Y")]
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
    let text = o.config.render(&ids, false).unwrap();
    let v: toml::Table = toml::from_str(&text).unwrap();
    assert!(v["lists"].as_table().unwrap().contains_key("X\"\n[evil]"));
    assert!(!v["lists"].as_table().unwrap().contains_key("gone"));
    assert_eq!(v["groups"][0]["lists"].as_array().unwrap().len(), 2);
    assert!(!text.contains("gone"));
}

#[test]
fn dry_run_config_names_lists_and_disambiguates_duplicates() {
    let dir = tempfile::tempdir().unwrap();
    for (id, name) in [("a", "Work"), ("b", "Work"), ("c", "Home")] {
        let p = dir.path().join(id);
        fs::create_dir(&p).unwrap();
        fs::write(p.join("displayname"), name).unwrap();
        fs::write(
            p.join(format!("{id}.ics")),
            synthetic(&format!("t{id}"), &[]),
        )
        .unwrap();
    }
    let pairs: Vec<(&str, &Path)> = ["a", "b", "c"]
        .iter()
        .map(|i| (*i, dir.path().join(i)))
        .map(|(i, p)| (i, Box::leak(Box::new(p)) as &Path))
        .collect();
    let snapdir = snapshot_from(&pairs);
    let (snap, _) = SourceSnapshot::load(snapdir.path()).unwrap();
    let mut old = old_config(&["a", "b", "c"]);
    old.default_list = Some("c".into());
    let scratch = tempfile::tempdir().unwrap();
    let o = plan_import(
        &snap,
        snapdir.path(),
        &old,
        &new_config(),
        scratch.path(),
        &opts(&[]),
    )
    .unwrap();
    let text = o.config.render(&BTreeMap::new(), true).unwrap();
    let v: toml::Table = toml::from_str(&text).unwrap();
    let names: BTreeSet<&str> = v["lists"]
        .as_table()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(
        names,
        BTreeSet::from(["Work (1)", "Work (2)", "Home"]),
        "{text}"
    );
    assert_eq!(v["default_list"].as_str(), Some("Home"));
}

#[test]
fn plan_import_leaves_nothing_in_scratch() {
    let items = [("l", "a.ics", synthetic("a", &["DUE:20270310T090000"]))];
    let (r, scratch) = plan_with(&items, &old_config(&["l"]), &new_config(), &opts(&[]));
    r.unwrap();
    assert_eq!(fs::read_dir(scratch.path()).unwrap().count(), 0);
}

#[test]
fn report_lists_every_section() {
    let items = [
        ("l", "ok.ics", synthetic("ok", &["DUE:20270310T090000"])),
        ("l", "ro.ics", synthetic("ro", &["RDATE:20270311T090000"])),
        ("l", "d1.ics", synthetic("dup", &["DUE:20270312T090000"])),
        ("l", "d2.ics", synthetic("dup", &[])),
        (
            "l",
            "fut.ics",
            synthetic(
                "fut",
                &["DUE;VALUE=DATE:20270301", "DTSTART;VALUE=DATE:20270305"],
            ),
        ),
        (
            "l",
            "elapsed.ics",
            synthetic(
                "elapsed",
                &[
                    "DUE:20270320T090000",
                    "BEGIN:VALARM",
                    "ACTION:DISPLAY",
                    "DESCRIPTION:x",
                    "TRIGGER:-P1D",
                    "END:VALARM",
                ],
            ),
        ),
        (
            "l",
            "top.ics",
            synthetic("top", &["DUE;VALUE=DATE:20270320"]),
        ),
        (
            "l",
            "mid.ics",
            synthetic("mid", &["RELATED-TO:top", "DUE;VALUE=DATE:20270321"]),
        ),
        (
            "l",
            "kid.ics",
            synthetic("kid", &["RELATED-TO:mid", "DUE;VALUE=DATE:20270322"]),
        ),
    ];
    let old = old_config(&["l", "ghost"]);
    let (r, _s) = plan_with(&items, &old, &new_config(), &opts(&[]));
    let o = r.unwrap();
    let text = o.report.to_string();
    for needle in [
        "Lists",
        "Quarantined",
        "Read-only",
        "Flattened to the top task",
        "Alerts made elapsed",
        "Starts dropped",
        "Allowed differences",
        "Checks not run",
        "Lists missing from the account",
        "ghost",
    ] {
        assert!(text.contains(needle), "missing {needle:?}:\n{text}");
    }
    assert!(!o.report.elapsed_alerts.is_empty(), "{text}");
    assert!(!o.report.flattened.is_empty(), "{text}");
    // the sections no small account reaches
    let entry = |text: &str| Entry {
        key: ResourceKey {
            collection: "l".into(),
            href: "h/x.ics".into(),
        },
        title: "Title".into(),
        text: text.into(),
    };
    let full = Report {
        items_cleared: vec![entry("a")],
        drifted_28: vec![entry("b")],
        history_orphans: vec![entry("c")],
        future_start_overdue: vec![entry("d")],
        unexpected: vec![entry("e")],
        ..Report::default()
    };
    let text = full.to_string();
    for needle in [
        "Checklist items without dates or alerts",
        "Drifted to the 28th",
        "History without a live series",
        "Overdue or due today with a future start",
        "Unexpected differences",
        "Title (l/h/x.ics): e",
    ] {
        assert!(text.contains(needle), "missing {needle:?}:\n{text}");
    }
}

#[test]
fn every_fixture_state_plans_without_refusal() {
    let root = fixture("complete");
    let mut n = 0;
    for case in fs::read_dir(&root).unwrap() {
        for state in fs::read_dir(case.unwrap().path()).unwrap() {
            let state = state.unwrap().path();
            if !state.is_dir() {
                continue;
            }
            let lists: Vec<(String, std::path::PathBuf)> = fs::read_dir(&state)
                .unwrap()
                .map(|e| e.unwrap().path())
                .filter(|p| p.is_dir())
                .map(|p| (p.file_name().unwrap().to_string_lossy().into_owned(), p))
                .collect();
            let pairs: Vec<(&str, &Path)> = lists
                .iter()
                .map(|(n, p)| (n.as_str(), p.as_path()))
                .collect();
            let dir = snapshot_from(&pairs);
            let (snap, _) = SourceSnapshot::load(dir.path()).unwrap();
            let ids: Vec<&str> = lists.iter().map(|(n, _)| n.as_str()).collect();
            let scratch = tempfile::tempdir().unwrap();
            let o = plan_import(
                &snap,
                dir.path(),
                &old_config(&ids),
                &new_config(),
                scratch.path(),
                &Options {
                    accept: BTreeSet::new(),
                    now: first_due(&snap, dir.path(), &old_config(&ids))
                        - chrono::Duration::days(1),
                },
            )
            .unwrap_or_else(|e| panic!("{}: {e}", state.display()));
            let blocking = o.blocking(&opts(&[]));
            assert!(blocking.is_empty(), "{}: {blocking:?}", state.display());
            n += 1;
        }
    }
    assert!(n > 10);
}

/// The earliest due of the snapshot's tasks, as the old rules read them.
fn first_due(snap: &SourceSnapshot, dir: &Path, old: &Config) -> DateTime<Utc> {
    use twydo_core::ical::value::Resolved;
    let c = twydo_core::import::classify::classify(snap, dir, old).unwrap();
    let tz = old.tz();
    c.legacy
        .tasks
        .iter()
        .filter_map(|t| t.due.as_ref())
        .map(|d| match d.resolve(tz).0 {
            Resolved::Date(d) => tz
                .from_local_datetime(&d.and_hms_opt(0, 0, 0).unwrap())
                .earliest()
                .unwrap()
                .with_timezone(&Utc),
            Resolved::Instant(t) => t.with_timezone(&Utc),
        })
        .min()
        .unwrap_or_else(|| Utc.with_ymd_and_hms(2026, 11, 1, 0, 0, 0).unwrap())
}

#[test]
fn blocking_not_runs_block_with_their_reason_and_informational_ones_do_not() {
    let items = [("l", "a.ics", synthetic("a", &["DUE:20270310T090000"]))];
    let mut o = plan(&items, &[]);
    assert!(o.blocking(&opts(&[])).is_empty());
    let key = o.converted[0].key.clone();
    o.not_run.push(NotRun {
        key: key.clone(),
        check: "projections".into(),
        why: "both refuse: x".into(),
        blocking: false,
    });
    assert!(o.blocking(&opts(&[])).is_empty());
    o.not_run.push(NotRun {
        key,
        check: "projections".into(),
        why: "new rules refuse: boom".into(),
        blocking: true,
    });
    let b = o.blocking(&opts(&[]));
    assert_eq!(b.len(), 1);
    assert!(b[0].contains("new rules refuse: boom"), "{b:?}");
}

#[test]
fn a_hidden_or_archived_old_list_does_not_block_its_alerts() {
    let alarm = [
        "BEGIN:VALARM",
        "ACTION:DISPLAY",
        "DESCRIPTION:x",
        "TRIGGER:-PT15M",
        "END:VALARM",
    ];
    let mut lines = vec!["DUE:20270310T090000"];
    lines.extend(alarm);
    let items = [
        ("a", "1.ics", synthetic("t1", &lines)),
        ("b", "2.ics", synthetic("t2", &lines)),
        ("c", "3.ics", synthetic("t3", &lines)),
    ];
    let mut old = old_config(&["a", "b", "c"]);
    old.lists.get_mut("a").unwrap().hidden = true;
    old.lists.get_mut("b").unwrap().archived = true;
    let (r, _s) = plan_with(&items, &old, &new_config(), &opts(&[]));
    let o = r.unwrap();
    assert_eq!(o.converted.len(), 3);
    assert!(
        o.blocking(&opts(&[])).is_empty(),
        "{:?}",
        o.blocking(&opts(&[]))
    );
}

fn plan_tampered(
    items: &Items,
    tamper: &dyn Fn(
        &mut twydo_core::import::classify::Classified,
        &mut Vec<twydo_core::import::convert::ConvertedTask>,
    ),
) -> Result<Outcome, ImportError> {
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
    let dir = snapshot_from(&pairs);
    let (snap, _) = SourceSnapshot::load(dir.path()).unwrap();
    let ids: Vec<&str> = lists.keys().copied().collect();
    let scratch = tempfile::tempdir().unwrap();
    plan_import_with(
        &snap,
        dir.path(),
        &old_config(&ids),
        &new_config(),
        scratch.path(),
        &opts(&[]),
        tamper,
    )
}

#[test]
fn a_real_byte_check_failure_blocks_through_plan_import() {
    let items = [("l", "a.ics", synthetic("a", &["DUE:20270310T090000"]))];
    let o = plan_tampered(&items, &|_, out| {
        let text = String::from_utf8(out[0].bytes.clone()).unwrap();
        out[0].bytes = text.replace("SUMMARY:a", "SUMMARY:changed").into_bytes();
    })
    .unwrap();
    assert_eq!(o.byte_failures.len(), 1, "{:?}", o.byte_failures);
    let b = o.blocking(&opts(&[]));
    assert!(
        b.iter().any(|m| m.contains("converted bytes differ")),
        "{b:?}"
    );
}

#[test]
fn a_converted_resource_the_new_reader_blocks_is_refused() {
    // The converted bytes carry a calendar the new reader reads as read-only.
    let items = [("l", "a.ics", synthetic("a", &["DUE:20270310T090000"]))];
    let r = plan_tampered(&items, &|_, out| {
        let text = String::from_utf8(out[0].bytes.clone()).unwrap();
        out[0].bytes = text
            .replace(
                "DUE:20270310T090000",
                "DUE:20270310T090000\r\nRDATE:20270311T090000",
            )
            .into_bytes();
    });
    match r {
        Err(ImportError::Refused(m)) => assert!(m.contains("the new reader blocks it"), "{m}"),
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_read_only_resource_the_new_reader_would_edit_is_refused() {
    let items = [("l", "a.ics", synthetic("a", &["DUE:20270310T090000"]))];
    let r = plan_tampered(&items, &|c, _| {
        for class in c.classes.values_mut() {
            *class = Class::ReadOnly("forced".into());
        }
    });
    match r {
        Err(ImportError::Refused(m)) => assert!(m.contains("would let it be edited"), "{m}"),
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_converted_class_without_converted_bytes_or_a_missing_class_is_an_error() {
    let items = [("l", "a.ics", synthetic("a", &["DUE:20270310T090000"]))];
    // Nothing converted for a resource classed as converted.
    let r = plan_tampered(&items, &|_, out| out.clear());
    assert!(matches!(r, Err(ImportError::Refused(_))), "{r:?}");
    // A resource with no class at all.
    let r = plan_tampered(&items, &|c, _| c.classes.clear());
    match r {
        Err(ImportError::Refused(m)) => assert!(m.contains("no class"), "{m}"),
        other => panic!("{other:?}"),
    }
}

#[test]
fn hrefs_with_the_same_last_segment_have_distinct_keys() {
    let a = ResourceKey {
        collection: "l".into(),
        href: "https://dav.example.test/dav/alice/l/x.ics".into(),
    };
    let b = ResourceKey {
        collection: "l".into(),
        href: "/dav/alice/l/x.ics".into(),
    };
    let c = ResourceKey {
        collection: "l".into(),
        href: "https://dav.example.test/dav/alice/l/other/x.ics".into(),
    };
    let names: BTreeSet<String> = [&a, &b, &c].iter().map(|k| k.to_string()).collect();
    assert_eq!(names.len(), 3);
}

// ---- Codex review wave A ----

#[test]
fn a_trigger_changed_to_another_offset_blocks_although_the_marker_is_kept() {
    let mut body = String::from_utf8(synthetic("a", &["DUE:20300310T090000"])).unwrap();
    body = body.replace(
        "END:VTODO",
        "BEGIN:VALARM\r\nTRIGGER:-PT15M\r\nACTION:AUDIO\r\nEND:VALARM\r\nEND:VTODO",
    );
    let items = [("l", "a.ics", body.into_bytes())];
    let o = plan_tampered(&items, &|_, out| {
        let text = String::from_utf8(out[0].bytes.clone()).unwrap();
        assert!(text.contains("RELATED=END:-PT15M"), "{text}");
        out[0].bytes = text.replace("-PT15M", "-PT45M").into_bytes();
    })
    .unwrap();
    assert_eq!(o.byte_failures.len(), 1, "{:?}", o.byte_failures);
    assert!(
        o.blocking(&opts(&[]))
            .iter()
            .any(|m| m.contains("converted bytes differ"))
    );
}

#[test]
fn a_parent_in_another_list_and_a_cancelled_parent_do_not_refuse_the_plan() {
    let items = [
        ("a", "p.ics", synthetic("p", &[])),
        ("b", "c.ics", synthetic("c", &["RELATED-TO:p"])),
        ("a", "ro.ics", synthetic("ro", &["STATUS:CANCELLED"])),
        ("a", "ch.ics", synthetic("ch", &["RELATED-TO:ro"])),
    ];
    let o = plan(&items, &[]);
    let ro: Vec<&str> = o.read_only.iter().map(|(_, w)| w.as_str()).collect();
    assert!(ro.iter().any(|w| w.contains("another list")), "{ro:?}");
}

#[test]
fn a_native_start_in_the_second_dst_fold_beside_a_zoned_due_does_not_refuse_the_plan() {
    // 2027-10-31 02:30 Warsaw occurs twice; the UTC start is the second (CET) one.
    let items = [(
        "l",
        "a.ics",
        synthetic(
            "a",
            &[
                "DTSTART:20271031T013000Z",
                "DUE;TZID=Europe/Warsaw:20271031T030000",
            ],
        ),
    )];
    let (r, _s) = plan_with(&items, &old_config(&["l"]), &new_config(), &opts(&[]));
    r.unwrap();
}

#[test]
fn an_escaped_series_id_reads_back_as_the_live_task() {
    let live = synthetic(r"series\,a", &["DUE:20270310T090000", "RRULE:FREQ=DAILY"]);
    let copy = synthetic(
        "copy",
        &[
            "STATUS:COMPLETED",
            "X-2DOAPP-METADATA:<2Do Meta>%7B%22RUID%22%3A%22series%5C%5C%2Ca%22%7D</2Do Meta>",
        ],
    );
    let o = plan(&[("l", "a.ics", live), ("l", "b.ics", copy)], &[]);
    assert!(o.byte_failures.is_empty(), "{:?}", o.byte_failures);
    let copy = o
        .converted
        .iter()
        .find(|t| t.uid == "copy")
        .expect("the copy is converted");
    assert!(
        String::from_utf8_lossy(&copy.bytes).contains(r"X-TWYDO-COPY-OF:series\\\,a"),
        "{}",
        String::from_utf8_lossy(&copy.bytes)
    );
}

// ---------- wave B: the printed configuration ----------

fn tricky(names: &[(&str, &str)]) -> ListConfig {
    let hidden = ListPrefs {
        hidden: true,
        ..ListPrefs::default()
    };
    ListConfig {
        names: names
            .iter()
            .map(|(i, n)| (i.to_string(), n.to_string()))
            .collect(),
        lists: names
            .iter()
            .map(|(i, _)| (i.to_string(), hidden.clone()))
            .collect(),
        groups: vec![Group {
            name: "G\"\n[x]\nkey = 1".into(),
            lists: names.iter().map(|(i, _)| i.to_string()).collect(),
        }],
        default_list: names.first().map(|(i, _)| i.to_string()),
    }
}

#[test]
fn a_literal_label_is_reserved_before_duplicates_are_numbered() {
    let cfg = tricky(&[("a", "Work"), ("b", "Work"), ("c", "Work (1)")]);
    let text = cfg.render(&BTreeMap::new(), true).unwrap();
    let v: toml::Table = toml::from_str(&text).unwrap();
    let keys: BTreeSet<&str> = v["lists"]
        .as_table()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(keys.len(), 3, "{text}");
    assert!(keys.contains("Work (1)"), "{text}");
    let group: Vec<&str> = v["groups"][0]["lists"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x.as_str().unwrap())
        .collect();
    assert_eq!(group.iter().collect::<BTreeSet<_>>().len(), 3, "{text}");
}

#[test]
fn tricky_names_round_trip_through_toml() {
    let names = [
        ("a", "a.b\"c\\d"),
        ("b", "[lists.evil]\nhidden = false"),
        ("c", "tab\tand # hash"),
        ("d", "zażółć \u{2028} gęślą"),
    ];
    let cfg = tricky(&names);
    for (by_name, ids) in [
        (true, BTreeMap::new()),
        (
            false,
            names
                .iter()
                .map(|(i, _)| (i.to_string(), format!("new\"{i}\n")))
                .collect(),
        ),
    ] {
        let text = cfg.render(&ids, by_name).unwrap();
        let v: toml::Table = toml::from_str(&text).unwrap_or_else(|e| panic!("{e}\n{text}"));
        assert_eq!(v["lists"].as_table().unwrap().len(), 4, "{text}");
        assert!(v.get("evil").is_none(), "{text}");
        assert_eq!(
            v["groups"][0]["lists"].as_array().unwrap().len(),
            4,
            "{text}"
        );
        assert_eq!(v["groups"][0]["name"].as_str(), Some("G\"\n[x]\nkey = 1"));
    }
}

#[test]
fn actual_ids_must_cover_every_list_once() {
    let cfg = tricky(&[("a", "A"), ("b", "B")]);
    let ids = |pairs: &[(&str, &str)]| -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    };
    assert!(cfg.render(&ids(&[("a", "X"), ("b", "Y")]), false).is_ok());
    assert!(cfg.render(&ids(&[("a", "X")]), false).is_err());
    assert!(cfg.render(&ids(&[("a", "X"), ("b", "X")]), false).is_err());
}

// ---------- wave B: staging ----------

#[test]
fn staging_never_touches_an_existing_directory() {
    let items = [("l", "a.ics", synthetic("a", &["DUE:20270310T090000"]))];
    let lists = tempfile::tempdir().unwrap();
    fs::write(lists.path().join("a.ics"), &items[0].2).unwrap();
    let dir = snapshot_from(&[("l", lists.path())]);
    let (snap, _) = SourceSnapshot::load(dir.path()).unwrap();
    let scratch = tempfile::tempdir().unwrap();
    let existing = scratch.path().join("import-stage");
    fs::create_dir(&existing).unwrap();
    fs::write(existing.join("keep.txt"), "mine").unwrap();
    // A plan that completes.
    plan_import(
        &snap,
        dir.path(),
        &old_config(&["l"]),
        &new_config(),
        scratch.path(),
        &opts(&[]),
    )
    .unwrap();
    assert_eq!(
        fs::read_to_string(existing.join("keep.txt")).unwrap(),
        "mine"
    );
    // A plan that is refused after staging.
    let r = plan_import_with(
        &snap,
        dir.path(),
        &old_config(&["l"]),
        &new_config(),
        scratch.path(),
        &opts(&[]),
        &|c, _| {
            for class in c.classes.values_mut() {
                *class = Class::ReadOnly("tampered".into());
            }
        },
    );
    assert!(matches!(r, Err(ImportError::Refused(_))), "{r:?}");
    assert_eq!(
        fs::read_to_string(existing.join("keep.txt")).unwrap(),
        "mine"
    );
    // Only the caller's own directory is left in scratch.
    assert_eq!(fs::read_dir(scratch.path()).unwrap().count(), 1);
}

#[test]
fn two_plans_in_one_scratch_do_not_share_a_directory() {
    let items = [("l", "a.ics", synthetic("a", &["DUE:20270310T090000"]))];
    let lists = tempfile::tempdir().unwrap();
    fs::write(lists.path().join("a.ics"), &items[0].2).unwrap();
    let dir = snapshot_from(&[("l", lists.path())]);
    let (snap, _) = SourceSnapshot::load(dir.path()).unwrap();
    let scratch = tempfile::tempdir().unwrap();
    std::thread::scope(|s| {
        let run = || {
            for _ in 0..4 {
                plan_import(
                    &snap,
                    dir.path(),
                    &old_config(&["l"]),
                    &new_config(),
                    scratch.path(),
                    &opts(&[]),
                )
                .unwrap();
            }
        };
        let (a, b) = (s.spawn(run), s.spawn(run));
        a.join().unwrap();
        b.join().unwrap();
    });
    assert_eq!(fs::read_dir(scratch.path()).unwrap().count(), 0);
}

// ---------- wave B: the report ----------

fn json_checklist_item() -> Vec<(&'static str, &'static str, Vec<u8>)> {
    vec![
        (
            "l",
            "cl.ics",
            synthetic(
                "cl",
                &[
                    "DUE;VALUE=DATE:20270312",
                    "X-2DOAPP-METADATA:<2Do Meta>%7B%22TaskType%22%3A1%7D</2Do Meta>",
                ],
            ),
        ),
        (
            "l",
            "it.ics",
            synthetic(
                "it",
                &[
                    "RELATED-TO:cl",
                    "DTSTART:20270320T090000",
                    "DUE:20270325T090000",
                    "X-2DOAPP-METADATA:<2Do Meta>%7B%22TaskType%22%3A0%7D</2Do Meta>",
                ],
            ),
        ),
    ]
}

#[test]
fn the_report_prints_every_removed_checklist_value_as_written() {
    let o = plan(&json_checklist_item(), &[]);
    let text = o.report.to_string();
    assert!(text.contains("DTSTART:20270320T090000"), "{text}");
    assert!(text.contains("DUE:20270325T090000"), "{text}");
}

#[test]
fn the_report_prints_the_reminders_of_a_read_only_resource() {
    let items = [(
        "l",
        "ro.ics",
        synthetic("ro", &["DUE:20270310T090000", "RDATE:20270311T090000"]),
    )];
    let text = plan(&items, &[]).report.to_string();
    assert!(text.contains("DUE:20270310T090000"), "{text}");
}

#[test]
fn the_report_prints_start_notices_and_quarantine_titles() {
    let items = [
        (
            "l",
            "s.ics",
            synthetic("s", &["DTSTART:20270305T090000", "DUE;VALUE=DATE:20270320"]),
        ),
        ("l", "d1.ics", synthetic("dup", &["DUE:20270312T090000"])),
        ("l", "d2.ics", synthetic("dup", &[])),
    ];
    let o = plan(&items, &[]);
    let text = o.report.to_string();
    assert!(text.contains("Starts rewritten"), "{text}");
    assert!(!o.report.starts_written.is_empty(), "{text}");
    assert!(
        o.report.quarantined.iter().all(|e| e.title == "dup"),
        "{:?}",
        o.report.quarantined
    );
}

#[test]
fn the_report_prints_byte_failures() {
    let items = [("l", "a.ics", synthetic("a", &["DUE:20270310T090000"]))];
    let lists = tempfile::tempdir().unwrap();
    fs::write(lists.path().join("a.ics"), &items[0].2).unwrap();
    let dir = snapshot_from(&[("l", lists.path())]);
    let (snap, _) = SourceSnapshot::load(dir.path()).unwrap();
    let scratch = tempfile::tempdir().unwrap();
    let o = plan_import_with(
        &snap,
        dir.path(),
        &old_config(&["l"]),
        &new_config(),
        scratch.path(),
        &opts(&[]),
        &|_, converted| {
            let text = String::from_utf8(converted[0].bytes.clone()).unwrap();
            converted[0].bytes = text
                .replace("DUE:20270310T090000", "DUE:20270310T100000")
                .into_bytes();
        },
    )
    .unwrap();
    assert!(!o.byte_failures.is_empty());
    let text = o.report.to_string();
    assert!(text.contains("differ from the source"), "{text}");
    assert!(!o.report.byte_failures.is_empty(), "{text}");
}
