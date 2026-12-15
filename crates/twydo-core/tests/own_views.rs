//! Views on the new format: the one Today predicate, groups, expansion and the sidebar.

use std::collections::BTreeSet;
use std::path::Path;

use chrono::{DateTime, TimeZone};
use chrono_tz::Tz;
use twydo_core::config::{Config, ListPrefs, SortField, StorageFormat};
use twydo_core::details::{shown_kind, subtask_count};
use twydo_core::model::TaskKind;
use twydo_core::vdir::load_as;
use twydo_core::views::{
    Counts, DateGroup, Expansion, Row, SidebarEntry, Snapshot, View, build_view, counts, sidebar,
};

const WARSAW: Tz = Tz::Europe__Warsaw;

fn at(h: u32) -> DateTime<Tz> {
    WARSAW.with_ymd_and_hms(2027, 1, 15, h, 0, 0).unwrap()
}

fn now() -> DateTime<Tz> {
    at(10)
}

fn snap_in(case: &str, format: StorageFormat) -> Snapshot {
    let root = format!("{}/tests/data/own/{case}", env!("CARGO_MANIFEST_DIR"));
    let report = load_as(Path::new(&root), format, WARSAW).unwrap();
    assert!(report.errors.is_empty(), "{:?}", report.errors);
    let mut cfg = Config::with_vdir(root.into());
    cfg.storage.format = format;
    cfg.timezone = Some("Europe/Warsaw".to_string());
    let mut later = ListPrefs::default();
    later.sort.field = SortField::Start;
    cfg.lists.insert("later".to_string(), later);
    Snapshot::new(report, cfg)
}

fn snap() -> Snapshot {
    snap_in("views", StorageFormat::New)
}

fn uid(s: &Snapshot, r: &Row) -> String {
    s.tasks[r.task].uid.clone()
}

fn group(s: &Snapshot, rows: &[(DateGroup, Vec<Row>)], g: DateGroup) -> Vec<String> {
    rows.iter()
        .filter(|(k, _)| *k == g)
        .flat_map(|(_, v)| v.iter().filter(|r| r.depth == 0).map(|r| uid(s, r)))
        .collect()
}

fn all_uids(s: &Snapshot, view: &View, e: &Expansion) -> BTreeSet<String> {
    build_view(s, view, now(), e)
        .groups
        .iter()
        .flat_map(|(_, v)| v.iter().map(|r| uid(s, r)))
        .collect()
}

fn set(v: &[&str]) -> BTreeSet<String> {
    v.iter().map(|s| s.to_string()).collect()
}

#[test]
fn today_follows_the_one_predicate() {
    let s = snap();
    let r = build_view(&s, &View::Today, now(), &Expansion::default());
    let order: Vec<DateGroup> = r.groups.iter().map(|(g, _)| *g).collect();
    assert_eq!(
        order,
        [
            DateGroup::Overdue,
            DateGroup::InProgress,
            DateGroup::LaterToday,
            DateGroup::Today
        ]
    );
    assert_eq!(
        group(&s, &r.groups, DateGroup::Overdue),
        ["overdue-start-future"]
    );
    assert_eq!(
        group(&s, &r.groups, DateGroup::InProgress),
        ["started-due-later", "started-undated"]
    );
    assert_eq!(
        group(&s, &r.groups, DateGroup::LaterToday),
        ["due-1800-start-1500"]
    );
    assert_eq!(
        group(&s, &r.groups, DateGroup::Today),
        ["due-today", "parent", "sub-due-today"]
    );
    let depths: Vec<(String, u8)> = r
        .groups
        .iter()
        .flat_map(|(_, v)| v.iter().map(|x| (uid(&s, x), x.depth)))
        .filter(|(u, _)| u == "sub-undated")
        .collect();
    assert_eq!(depths, [("sub-undated".to_string(), 1)]);
    let seen = all_uids(&s, &View::Today, &Expansion::default());
    for gone in [
        "future-start-due-5d",
        "future-start-undated",
        "far",
        "sub-done",
        "sub-copy",
        "sub-cancelled",
    ] {
        assert!(!seen.contains(gone), "{gone}");
    }
}

#[test]
fn today_count_is_the_predicate() {
    let s = snap();
    let want = Counts {
        total: 7,
        due_or_overdue: 5,
    };
    assert_eq!(counts(&s, &View::Today, now()), want);
    let seven = [
        "overdue-start-future",
        "started-due-later",
        "started-undated",
        "due-1800-start-1500",
        "due-today",
        "parent",
        "sub-due-today",
    ];
    let mut with_nested = seven.to_vec();
    with_nested.push("sub-undated");
    let open = Expansion::default();
    assert_eq!(all_uids(&s, &View::Today, &open), set(&with_nested));
    let mut shut = Expansion::default();
    // The new default opens `parent`; collapsing it hides only the nested step.
    let p = s.find("parent").unwrap();
    assert!(open.is_open(&s, &View::Today, p));
    shut.toggle(&s, &View::Today, p);
    assert!(!shut.is_open(&s, &View::Today, p));
    assert_eq!(all_uids(&s, &View::Today, &shut), set(&seven));
    assert_eq!(counts(&s, &View::Today, now()), want);
    let r = build_view(&s, &View::Today, now(), &shut);
    assert_eq!(r.counts, want);
}

#[test]
fn parent_starts_expanded_in_today_and_next_3_days() {
    let s = snap();
    let e = Expansion::default();
    for v in [View::Today, View::Next3Days] {
        let r = build_view(&s, &v, now(), &e);
        let nested: Vec<String> = r
            .groups
            .iter()
            .flat_map(|(_, v)| v.iter().filter(|x| x.depth > 0).map(|x| uid(&s, x)))
            .collect();
        assert_eq!(nested, ["sub-undated"], "{v:?}");
    }
    let p = s.find("parent").unwrap();
    assert!(!e.is_open(&s, &View::All, p));
    let r = build_view(&s, &View::All, now(), &e);
    assert!(r.groups.iter().all(|(_, v)| {
        v.iter()
            .all(|x| x.depth == 0 || uid(&s, x) != "sub-undated")
    }));
}

fn in_group(s: &Snapshot, view: &View, g: DateGroup, u: &str) -> bool {
    let r = build_view(s, view, now(), &Expansion::default());
    group(s, &r.groups, g).iter().any(|x| x == u)
}

#[test]
fn all_has_no_start_future() {
    let s = snap();
    let w = View::List("work".to_string());
    assert!(in_group(
        &s,
        &w,
        DateGroup::Next7Days,
        "future-start-due-5d"
    ));
    assert!(in_group(
        &s,
        &w,
        DateGroup::NoDueDate,
        "future-start-undated"
    ));
    assert!(in_group(&s, &w, DateGroup::Future, "far"));
    let r = build_view(&s, &w, now(), &Expansion::default());
    assert_eq!(group(&s, &r.groups, DateGroup::Future), ["far"]);
    let l = View::List("later".to_string());
    assert!(in_group(&s, &l, DateGroup::Future, "start-far"));
}

#[test]
fn scheduled_is_gone() {
    let s = snap();
    assert!(!sidebar(&s).contains(&SidebarEntry::Item(View::Scheduled)));
    assert_eq!(counts(&s, &View::Scheduled, now()), Counts::default());
    let r = build_view(&s, &View::Scheduled, now(), &Expansion::default());
    assert!(r.groups.is_empty());
    let legacy = snap_in("views", StorageFormat::Legacy);
    assert!(sidebar(&legacy).contains(&SidebarEntry::Item(View::Scheduled)));
}

#[test]
fn next_3_days_unchanged() {
    let s = snap();
    let early = all_uids(&s, &View::Next3Days, &Expansion::default());
    assert!(!early.contains("due-1800-start-1500"));
    let r = build_view(&s, &View::Next3Days, at(15), &Expansion::default());
    let late: BTreeSet<String> = r
        .groups
        .iter()
        .flat_map(|(_, v)| v.iter().map(|x| uid(&s, x)))
        .collect();
    assert!(late.contains("due-1800-start-1500"));
}

#[test]
fn orphan_is_a_root_with_its_reason() {
    let s = snap_in("orphan", StorageFormat::New);
    let r = build_view(&s, &View::Today, now(), &Expansion::default());
    let rows: Vec<&Row> = r.groups.iter().flat_map(|(_, v)| v.iter()).collect();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].depth, 0);
    assert_eq!(
        s.tasks[rows[0].task].blocked.as_deref(),
        Some("parent not found")
    );
}

#[test]
fn subtask_count_counts_live_subtasks() {
    let s = snap();
    let p = s.find("parent").unwrap();
    assert_eq!(subtask_count(&s, p), Some((1, 3)));
    assert_eq!(subtask_count(&s, s.find("far").unwrap()), None);
    assert_eq!(shown_kind(&s, p), TaskKind::Task);
    let legacy = snap_in("views", StorageFormat::Legacy);
    assert_eq!(subtask_count(&legacy, legacy.find("parent").unwrap()), None);
}

#[test]
fn family_facts_come_from_the_files_own_links() {
    use twydo_core::views::FamilyFacts;
    let s = snap();
    let f = |uid: &str| s.family(s.find(uid).unwrap());
    assert_eq!(
        f("parent"),
        Some(FamilyFacts {
            open_subtasks: 2,
            addable: true
        })
    );
    assert_eq!(f("sub-undated").map(|f| f.addable), Some(false));
    assert_eq!(f("due-today").map(|f| f.open_subtasks), Some(0));
    let o = snap_in("orphan", StorageFormat::New);
    assert_eq!(
        o.family(o.find("orphan").unwrap()).map(|f| f.addable),
        Some(false)
    );
    // Legacy has none.
    let l = snap_in("views", StorageFormat::Legacy);
    assert!(l.family(0).is_none());
}

#[test]
fn family_facts_are_none_without_the_files_bytes_or_sent_facts() {
    use twydo_core::views::FamilyFacts;
    let s = snap();
    let p = s.find("parent").unwrap();
    assert!(s.family(p).is_some());
    let root = format!("{}/tests/data/own/views", env!("CARGO_MANIFEST_DIR"));
    let mut report = load_as(Path::new(&root), StorageFormat::New, WARSAW).unwrap();
    report.sources.clear();
    let bare = Snapshot::new(report, s.config.clone());
    let p = bare.find("parent").unwrap();
    assert!(bare.family(p).is_none());
    let sent = vec![
        Some(FamilyFacts {
            open_subtasks: 2,
            addable: true
        });
        bare.tasks.len()
    ];
    assert_eq!(
        bare.with_family(sent).family(p).map(|f| f.open_subtasks),
        Some(2)
    );
}
