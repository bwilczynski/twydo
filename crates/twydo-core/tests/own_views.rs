//! Views on the new format: the one Today predicate, groups, expansion and the sidebar.

use std::collections::BTreeSet;
use std::path::Path;

use chrono::{DateTime, TimeZone};
use chrono_tz::Tz;
use twydo_core::config::{Config, ListPrefs, SortField, StorageFormat};
use twydo_core::details::subtask_count;
use twydo_core::edit::{Change, Due, own::apply_changes};
use twydo_core::ical::{parse, serialize};
use twydo_core::remind::timed;
use twydo_core::vdir::load_as;
use twydo_core::views::{Counts, DateGroup, Expansion, Row, Snapshot, View, build_view, counts};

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
fn parent_starts_expanded_in_today() {
    let s = snap();
    let e = Expansion::default();
    let r = build_view(&s, &View::Today, now(), &e);
    let nested: Vec<String> = r
        .groups
        .iter()
        .flat_map(|(_, v)| v.iter().filter(|x| x.depth > 0).map(|x| uid(&s, x)))
        .collect();
    assert_eq!(nested, ["sub-undated"]);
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

fn roots(s: &Snapshot, v: &View, e: &Expansion) -> BTreeSet<String> {
    build_view(s, v, now(), e)
        .groups
        .iter()
        .flat_map(|(_, rows)| rows.iter().filter(|r| r.depth == 0).map(|r| uid(s, r)))
        .collect()
}

#[test]
fn next_days_is_all_trimmed_by_due_date() {
    let s = snap();
    let e = Expansion::default();
    let week = View::NextDays(7);
    let r = build_view(&s, &week, now(), &e);
    assert_eq!(
        group(&s, &r.groups, DateGroup::Overdue),
        ["overdue-start-future"]
    );
    assert_eq!(
        group(&s, &r.groups, DateGroup::Today)
            .into_iter()
            .collect::<BTreeSet<_>>(),
        set(&["due-today", "due-1800-start-1500", "parent"])
    );
    assert_eq!(
        group(&s, &r.groups, DateGroup::Next7Days),
        ["future-start-due-5d"]
    );
    // started-due-later is due today + 7: out of a 7-day window, in an 8-day one.
    assert!(!roots(&s, &week, &e).contains("started-due-later"));
    assert!(roots(&s, &View::NextDays(8), &e).contains("started-due-later"));
    for gone in [
        "far",
        "started-undated",
        "future-start-undated",
        "start-far",
    ] {
        assert!(!roots(&s, &week, &e).contains(gone), "{gone}");
    }
    // Counts include the eligible child sub-due-today regardless of expansion.
    let all_open: Expansion = s.tasks.iter().map(|t| t.uid.clone()).collect();
    let six = Counts {
        total: 6,
        due_or_overdue: 5,
    };
    assert_eq!(counts(&s, &week, now()), six);
    assert_eq!(build_view(&s, &week, now(), &e).counts, six);
    assert_eq!(build_view(&s, &week, now(), &all_open).counts, six);
    assert_eq!(roots(&s, &week, &e), roots(&s, &week, &all_open));
    // Expanded, the parent gains exactly its due child, nested.
    let nested: Vec<String> = build_view(&s, &week, now(), &all_open)
        .groups
        .iter()
        .flat_map(|(_, v)| v.iter().filter(|r| r.depth == 1).map(|r| uid(&s, r)))
        .collect();
    assert_eq!(nested, ["sub-due-today"]);
}

#[test]
fn next_days_follows_all_list_preferences() {
    type Tweak = (&'static str, fn(&mut ListPrefs));
    let tweaks: [Tweak; 3] = [
        ("show_in_all", |p| p.show_in_all = false),
        ("hidden", |p| p.hidden = true),
        ("archived", |p| p.archived = true),
    ];
    for (label, tweak) in tweaks {
        let mut s = snap();
        let mut p = ListPrefs::default();
        tweak(&mut p);
        s.config.lists.insert("work".into(), p);
        assert!(
            all_uids(&s, &View::NextDays(7), &Expansion::default()).is_empty(),
            "{label}"
        );
    }
    let mut s = snap();
    let p = ListPrefs {
        show_in_today: false,
        ..ListPrefs::default()
    };
    s.config.lists.insert("work".into(), p);
    assert!(roots(&s, &View::NextDays(7), &Expansion::default()).contains("due-today"));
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

#[test]
fn views_and_reminders_use_the_changed_due() {
    // A series on the last day, started on the 14th, with an alert one day before the due.
    let text = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//t//t//EN\r\nBEGIN:VTODO\r\nUID:t\r\n\
                SUMMARY:t\r\nDTSTART;VALUE=DATE:20270114\r\nDUE;VALUE=DATE:20270131\r\n\
                RRULE:FREQ=MONTHLY;BYMONTHDAY=-1\r\nBEGIN:VALARM\r\nACTION:DISPLAY\r\n\
                DESCRIPTION:x\r\nTRIGGER;RELATED=END:-P1D\r\nEND:VALARM\r\nEND:VTODO\r\n\
                END:VCALENDAR\r\n";
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("l")).unwrap();
    let load = |bytes: &[u8]| {
        std::fs::write(dir.path().join("l/t.ics"), bytes).unwrap();
        let report = load_as(dir.path(), StorageFormat::New, WARSAW).unwrap();
        assert!(report.errors.is_empty(), "{:?}", report.errors);
        let mut cfg = Config::with_vdir(dir.path().to_path_buf());
        cfg.storage.format = StorageFormat::New;
        cfg.timezone = Some("Europe/Warsaw".to_string());
        Snapshot::new(report, cfg)
    };
    let today = |s: &Snapshot, g| {
        group(
            s,
            &build_view(s, &View::Today, now(), &Expansion::default()).groups,
            g,
        )
    };
    let in_next_7_days =
        |s: &Snapshot| all_uids(s, &View::NextDays(7), &Expansion::default()).contains("t");
    let alert = |s: &Snapshot| timed(&s.tasks[0], WARSAW)[0].at.to_rfc3339();

    let before = load(text.as_bytes());
    assert_eq!(today(&before, DateGroup::InProgress), ["t"]);
    assert!(!in_next_7_days(&before));
    assert_eq!(alert(&before), "2027-01-29T23:00:00+00:00");

    let mut cal = parse(text.as_bytes()).unwrap();
    let due = Due::Date(now().date_naive());
    apply_changes(&mut cal, &[Change::DueOnce(due)], now().to_utc(), WARSAW).unwrap();
    let written = String::from_utf8(serialize(&cal)).unwrap();
    let moved = load(written.as_bytes());
    assert_eq!(today(&moved, DateGroup::Today), ["t"]);
    assert!(today(&moved, DateGroup::InProgress).is_empty());
    assert!(in_next_7_days(&moved));
    assert_eq!(alert(&moved), "2027-01-13T23:00:00+00:00");

    let kept = |s: &str| {
        let alarm = &s[s.find("BEGIN:VALARM").unwrap()..s.find("END:VALARM").unwrap()];
        let start = s.lines().find(|l| l.starts_with("DTSTART")).unwrap();
        (alarm.to_string(), start.to_string())
    };
    assert_eq!(kept(&written), kept(text));
}
