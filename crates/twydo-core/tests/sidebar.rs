//! The sidebar order and view names shared by the TUI and the daemon.

use std::path::PathBuf;

use twydo_core::config::{Config, Group, ListPrefs};
use twydo_core::vdir::{Collection, LoadReport};
use twydo_core::views::{SidebarEntry, Snapshot, View, heading_lists, sidebar, view_name};

fn snap(hide_inbox: bool) -> Snapshot {
    let mut cfg = Config::with_vdir(PathBuf::from("unused"));
    cfg.groups = vec![Group {
        name: "G".into(),
        lists: vec!["home".into()],
    }];
    if hide_inbox {
        cfg.lists.insert(
            "inbox".into(),
            ListPrefs {
                hidden: true,
                ..ListPrefs::default()
            },
        );
    }
    ordered(
        &[
            ("inbox", Some("Inbox"), None),
            ("work", None, None),
            ("home", None, None),
        ],
        cfg,
    )
}

/// A snapshot over `(id, display name, order)` collections.
fn ordered(lists: &[(&str, Option<&str>, Option<i64>)], cfg: Config) -> Snapshot {
    let collections = lists
        .iter()
        .map(|(id, name, order)| Collection {
            id: id.to_string(),
            path: PathBuf::from(id),
            display_name: name.map(str::to_string),
            color: None,
            order: *order,
        })
        .collect();
    Snapshot::new(
        LoadReport {
            collections,
            ..Default::default()
        },
        cfg,
    )
}

fn config(groups: &[(&str, &[&str])]) -> Config {
    let mut cfg = Config::with_vdir(PathBuf::from("unused"));
    cfg.groups = groups
        .iter()
        .map(|(name, lists)| Group {
            name: name.to_string(),
            lists: lists.iter().map(|l| l.to_string()).collect(),
        })
        .collect();
    cfg
}

fn list(id: &str) -> SidebarEntry {
    SidebarEntry::Item(View::List(id.into()))
}

#[test]
fn sidebar_order() {
    let item = SidebarEntry::Item;
    let head = |s: &str| SidebarEntry::Heading(s.into());
    assert_eq!(
        sidebar(&snap(false)),
        vec![
            list("inbox"),
            item(View::Today),
            item(View::NextDays(7)),
            item(View::All),
            item(View::Done),
            head("G"),
            list("home"),
            head("Lists"),
            list("work"),
        ]
    );
}

#[test]
fn hidden_inbox_left_out() {
    let entries = sidebar(&snap(true));
    assert_eq!(entries[0], SidebarEntry::Item(View::Today));
    assert!(!entries.contains(&list("inbox")));
}

#[test]
fn view_names() {
    let s = snap(false);
    let n = |v| view_name(&s, &v);
    assert_eq!(n(View::Today), "Today");
    assert_eq!(n(View::All), "All");
    assert_eq!(n(View::Done), "Done");
    assert_eq!(n(View::NextDays(7)), "Next 7 Days");
    assert_eq!(n(View::NextDays(1)), "Next 1 Day");
    assert_eq!(n(View::NextDays(14)), "Next 14 Days");
    assert_eq!(n(View::List("work".into())), "work");
    assert_eq!(n(View::List("inbox".into())), "Inbox");
}

fn ids(entries: &[SidebarEntry]) -> Vec<&str> {
    entries
        .iter()
        .filter_map(|e| match e {
            SidebarEntry::Item(View::List(id)) => Some(id.as_str()),
            _ => None,
        })
        .collect()
}

#[test]
fn lists_sort_by_order_then_name() {
    let s = ordered(
        &[
            ("b", None, Some(2048)),
            ("a", None, None),
            ("c", None, Some(1024)),
            ("d", None, None),
        ],
        config(&[]),
    );
    assert_eq!(ids(&sidebar(&s)), ["c", "b", "a", "d"]);
}

#[test]
fn group_members_sort_by_order_not_config_order() {
    let s = ordered(
        &[("x", None, Some(2)), ("y", None, Some(1))],
        config(&[("G", &["x", "y"])]),
    );
    assert_eq!(
        sidebar(&s),
        vec![
            SidebarEntry::Item(View::Today),
            SidebarEntry::Item(View::NextDays(7)),
            SidebarEntry::Item(View::All),
            SidebarEntry::Item(View::Done),
            SidebarEntry::Heading("G".into()),
            list("y"),
            list("x"),
        ]
    );
}

#[test]
fn ties_and_odd_orders_are_stable() {
    let s = ordered(
        &[
            ("p", Some("Beta"), Some(5)),
            ("q", Some("alpha"), Some(5)),
            ("r", None, Some(-3)),
            ("s", None, Some(3_000_000_000)),
        ],
        config(&[]),
    );
    assert_eq!(ids(&sidebar(&s)), ["r", "q", "p", "s"]);
}

#[test]
fn heading_lists_names_the_visible_members() {
    let mut cfg = config(&[("G", &["g2", "g1", "gh", "ga"]), ("H", &["g1", "h1"])]);
    for (id, hidden, archived) in [("gh", true, false), ("ga", false, true)] {
        cfg.lists.insert(
            id.into(),
            ListPrefs {
                hidden,
                archived,
                ..ListPrefs::default()
            },
        );
    }
    let s = ordered(
        &[
            ("inbox", Some("Inbox"), None),
            ("g1", None, Some(1)),
            ("g2", None, Some(2)),
            ("gh", None, Some(3)),
            ("ga", None, Some(4)),
            ("h1", None, None),
            ("z", None, None),
        ],
        cfg,
    );
    assert_eq!(
        heading_lists(&s, "g2"),
        Some(vec!["g1".into(), "g2".into()])
    );
    assert_eq!(
        heading_lists(&s, "g1"),
        Some(vec!["g1".into(), "g2".into()]),
        "a list named in two groups belongs to the first only"
    );
    assert_eq!(heading_lists(&s, "h1"), Some(vec!["h1".into()]));
    assert_eq!(heading_lists(&s, "z"), Some(vec!["z".into()]));
    assert_eq!(heading_lists(&s, "inbox"), None);
    assert_eq!(heading_lists(&s, "gh"), None);
    assert_eq!(heading_lists(&s, "ga"), None);
    assert_eq!(heading_lists(&s, "nope"), None);
}
