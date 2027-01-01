//! Built-in views as predefined filters: what they match against the same query, where a
//! family's tasks go, and what expanding a parent adds. All content is synthetic.

use std::path::PathBuf;

use chrono::{DateTime, NaiveDate, NaiveDateTime, TimeZone};
use chrono_tz::Tz;
use twydo_core::config::{Config, ListPrefs, Sort, SortField};
use twydo_core::ical::value::IcalDateTime;
use twydo_core::model::{Status, Task};
use twydo_core::search::{Hits, parse};
use twydo_core::vdir::{Collection, LoadReport};
use twydo_core::views::{
    ChildPlaces, DateGroup, Expansion, Layout, Snapshot, View, ViewResult, build_search,
    build_search_in, build_view, build_view_in, child_places, counts, search_child_places,
};

fn local(s: &str) -> NaiveDateTime {
    NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M").unwrap()
}

fn at(tz: Tz, s: &str) -> DateTime<Tz> {
    tz.from_local_datetime(&local(s)).unwrap()
}

/// Wed 2026-11-04 10:00 in the configured timezone of [`snap`].
fn now() -> DateTime<Tz> {
    at(chrono_tz::Europe::Warsaw, "2026-11-04 10:00")
}

fn day(offset: i64) -> IcalDateTime {
    IcalDateTime::Date(now().date_naive() + chrono::Duration::days(offset))
}

fn time(s: &str) -> IcalDateTime {
    IcalDateTime::Floating(local(s))
}

fn utc(s: &str) -> IcalDateTime {
    IcalDateTime::Utc(chrono::Utc.from_utc_datetime(&local(s)))
}

fn task(uid: &str) -> Task {
    Task {
        uid: uid.into(),
        collection: "inbox".into(),
        path: PathBuf::from(format!("inbox/{uid}.ics")),
        summary: uid.into(),
        description: None,
        due: None,
        start: None,
        status: Status::Open,
        completed: None,
        cancelled: None,
        created: None,
        last_modified: None,
        rrule: None,
        parent: None,
        alarms: vec![],
        custom_alert: Default::default(),
        from_completion: false,
        warnings: vec![],
        blocked: None,
        copy_of: None,
        order: None,
        start_day: None,
        series_due: None,
        fields: vec![],
        occurrence: None,
        tags: vec![],
    }
}

fn due(uid: &str, due: IcalDateTime) -> Task {
    Task {
        due: Some(due),
        ..task(uid)
    }
}

fn starts(start: IcalDateTime, t: Task) -> Task {
    Task {
        start: Some(start),
        ..t
    }
}

fn completed(closed: Option<IcalDateTime>, t: Task) -> Task {
    Task {
        status: Status::Completed,
        completed: closed,
        ..t
    }
}

fn cancelled(closed: Option<IcalDateTime>, t: Task) -> Task {
    Task {
        status: Status::Cancelled,
        cancelled: closed,
        ..t
    }
}

fn child(parent: &str, order: i64, t: Task) -> Task {
    Task {
        parent: Some(parent.into()),
        order: Some(order),
        ..t
    }
}

fn in_list(list: &str, t: Task) -> Task {
    Task {
        collection: list.into(),
        path: PathBuf::from(format!("{list}/{}.ics", t.uid)),
        ..t
    }
}

fn snap_in(tz: &str, tasks: Vec<Task>, lists: &[(&str, ListPrefs)]) -> Snapshot {
    let mut config = Config::with_vdir(PathBuf::from("/nonexistent"));
    config.timezone = Some(tz.into());
    for (id, prefs) in lists {
        config.lists.insert(id.to_string(), prefs.clone());
    }
    let names = ["inbox"].into_iter().chain(lists.iter().map(|(id, _)| *id));
    let collections = names
        .map(|id| Collection {
            id: id.into(),
            path: PathBuf::from(id),
            display_name: Some(id.into()),
            color: None,
            order: None,
        })
        .collect();
    let report = LoadReport {
        collections,
        tasks,
        ..LoadReport::default()
    };
    Snapshot::new(report, config)
}

fn snap(tasks: Vec<Task>) -> Snapshot {
    snap_in("Europe/Warsaw", tasks, &[])
}

fn found(s: &Snapshot, query: &str, now: DateTime<Tz>) -> Hits {
    let q = parse(query, s, now.date_naive()).unwrap().unwrap();
    q.hits(s)
}

type Shown<'a> = Vec<(DateGroup, Vec<(&'a str, u8)>)>;

fn shown<'a>(s: &'a Snapshot, r: &ViewResult) -> Shown<'a> {
    let row = |r: &twydo_core::views::Row| (s.tasks[r.task].uid.as_str(), r.depth);
    r.groups
        .iter()
        .map(|(g, rows)| (*g, rows.iter().map(row).collect()))
        .collect()
}

fn view<'a>(s: &'a Snapshot, v: &View, open: &[&str]) -> Shown<'a> {
    shown(s, &build_view(s, v, now(), &expanded(open)))
}

fn expanded(uids: &[&str]) -> Expansion {
    uids.iter().map(|u| u.to_string()).collect()
}

/// A parent and every kind of subtask it can have.
fn family() -> Vec<Task> {
    vec![
        due("release", day(1)),
        child("release", 1, task("notes")),
        child("release", 2, due("follow-up", day(14))),
        child("release", 3, due("publish", day(2))),
        child("release", 4, completed(Some(day(0)), task("outline"))),
        child("release", 5, cancelled(Some(day(-1)), task("room"))),
    ]
}

// ---------- what a view matches ----------

#[test]
fn next_days_equals_its_query_over_the_lists_of_all() {
    let prefs = |f: fn(&mut ListPrefs)| {
        let mut p = ListPrefs::default();
        f(&mut p);
        p
    };
    let lists = [
        ("hidden", prefs(|p| p.hidden = true)),
        ("archived", prefs(|p| p.archived = true)),
        ("apart", prefs(|p| p.show_in_all = false)),
        ("not-today", prefs(|p| p.show_in_today = false)),
    ];
    let mut tasks = vec![
        task("undated"),
        starts(day(-1), task("started-undated")),
        starts(day(30), due("future-start", day(0))),
        completed(Some(day(0)), due("done", day(0))),
        cancelled(Some(day(0)), due("dropped", day(0))),
        due("ahead-of-now", time("2026-11-04 09:59")),
        child("undated", 1, due("step", day(0))),
    ];
    for off in [-40, -1, 0, 1, 2, 6, 7, 8, 13, 29, 30, 364, 365] {
        tasks.push(due(&format!("day{off}"), day(off)));
    }
    for (id, _) in &lists {
        tasks.push(in_list(id, due(&format!("in-{id}"), day(0))));
    }
    let s = snap_in("Europe/Warsaw", tasks, &lists);
    for n in [1, 7, 365] {
        let hits = found(&s, &format!("is:open due:<{n}d"), now());
        // The query alone looks in every list.
        for list in ["hidden", "archived", "apart"] {
            assert!(hits.contains(s.find(&format!("in-{list}")).unwrap()));
        }
        let scoped = format!("is:open due:<{n}d not list:hidden not list:archived not list:apart");
        let scoped = found(&s, &scoped, now());
        assert_eq!(hits.len(), scoped.len() + 3);
        let v = View::NextDays(n);
        for e in [Expansion::default(), Expansion::all(&s)] {
            assert_eq!(
                build_view(&s, &v, now(), &e),
                build_search(&s, &scoped, now(), &e),
                "{n}"
            );
        }
        let rows = scoped.ordered(&s, now());
        let has = |uid: &str| rows.contains(&s.find(uid).unwrap());
        assert!(has(&format!("day{}", n - 1)) || n == 1, "{n}");
        assert!(has("day0") && has("day-40") && has("future-start") && has("step"));
        assert!(has("in-not-today"));
        assert!(!has("undated") && !has("done") && !has("dropped"), "{n}");
        assert_eq!(counts(&s, &v, now()).total, rows.len());
    }
    let rows = |n| build_view(&s, &View::NextDays(n), now(), &Expansion::default());
    let uids = |r: &ViewResult| -> Vec<String> {
        let rows = r.groups.iter().flat_map(|(_, rows)| rows);
        rows.map(|r| s.tasks[r.task].uid.clone()).collect()
    };
    assert!(uids(&rows(7)).contains(&"day6".into()));
    assert!(!uids(&rows(7)).contains(&"day7".into()));
    assert!(!uids(&rows(365)).contains(&"day365".into()));
}

#[test]
fn the_window_ends_at_local_midnight_across_zones_and_dst() {
    for (tz, start, last, first_out) in [
        // 2026-11-10 23:59 and 2026-11-11 00:00 in Warsaw.
        (
            "Europe/Warsaw",
            "2026-11-04 10:00",
            "2026-11-10 22:59",
            "2026-11-10 23:00",
        ),
        // The clocks go back on 2026-11-01: the last day is a local one, not 7 * 24 hours.
        (
            "America/New_York",
            "2026-10-30 23:30",
            "2026-11-06 04:59",
            "2026-11-06 05:00",
        ),
        // They go forward on 2026-03-29.
        (
            "Europe/Warsaw",
            "2026-03-27 00:30",
            "2026-04-02 21:59",
            "2026-04-02 22:00",
        ),
    ] {
        let zone: Tz = tz.parse().unwrap();
        let now = at(zone, start);
        let s = snap_in(
            tz,
            vec![due("last", utc(last)), due("out", utc(first_out))],
            &[],
        );
        let r = build_view(&s, &View::NextDays(7), now, &Expansion::default());
        assert_eq!(
            shown(&s, &r),
            [(DateGroup::Next7Days, vec![("last", 0)])],
            "{tz} {start}"
        );
        let hits = found(&s, "is:open due:<7d", now);
        assert_eq!(build_search(&s, &hits, now, &Expansion::default()), r);
    }
}

// ---------- families in flat views ----------

#[test]
fn expanding_a_parent_shows_what_has_no_row_of_its_own() {
    let s = snap(family());
    let v = View::NextDays(7);
    let parent = s.find("release").unwrap();
    let collapsed = vec![
        (DateGroup::Tomorrow, vec![("release", 0)]),
        (DateGroup::DayAfterTomorrow, vec![("publish", 0)]),
    ];
    assert_eq!(view(&s, &v, &[]), collapsed);
    assert_eq!(
        view(&s, &v, &["release"]),
        [
            (
                DateGroup::Tomorrow,
                vec![
                    ("release", 0),
                    ("notes", 1),
                    ("follow-up", 1),
                    ("outline", 1),
                    ("room", 1),
                ]
            ),
            (DateGroup::DayAfterTomorrow, vec![("publish", 0)]),
        ]
    );
    for e in [&[][..], &["release"]] {
        let r = build_view(&s, &v, now(), &expanded(e));
        assert_eq!((r.counts.total, r.counts.due_or_overdue), (2, 0));
        let publish = &r.groups.last().unwrap().1[0];
        assert_eq!(publish.parent_hint, Some(parent));
    }
    let places = ChildPlaces {
        nested: 4,
        separate: 1,
        left_out: 0,
    };
    assert_eq!(
        child_places(&s, &v, v.built_in_layout(), now(), parent),
        places
    );

    // Into the window: a row of its own, no longer a nested one.
    let mut moved = family();
    moved[2].due = Some(day(3));
    let s = snap(moved);
    let r = build_view(&s, &v, now(), &expanded(&["release"]));
    assert_eq!(r.counts.total, 3);
    assert_eq!(
        shown(&s, &r),
        [
            (
                DateGroup::Tomorrow,
                vec![("release", 0), ("notes", 1), ("outline", 1), ("room", 1)]
            ),
            (DateGroup::DayAfterTomorrow, vec![("publish", 0)]),
            (DateGroup::Next7Days, vec![("follow-up", 0)]),
        ]
    );
}

#[test]
fn a_matching_child_shows_without_its_parent() {
    let mut tasks = family();
    tasks[0].due = Some(day(20));
    let s = snap(tasks);
    let r = build_view(&s, &View::NextDays(7), now(), &expanded(&["release"]));
    assert_eq!(
        shown(&s, &r),
        [(DateGroup::DayAfterTomorrow, vec![("publish", 0)])]
    );
    assert_eq!(r.groups[0].1[0].parent_hint, s.find("release"));
}

#[test]
fn closed_children_and_copies_nest_for_thirty_days() {
    let copy = |t: Task| Task {
        copy_of: Some("parent".into()),
        ..t
    };
    let mut tasks = vec![due("parent", day(0))];
    for (i, off) in [0, -29, -30].into_iter().enumerate() {
        let i = i as i64 * 4;
        let closed = Some(day(off));
        tasks.extend([
            child(
                "parent",
                i,
                completed(closed.clone(), task(&format!("done{off}"))),
            ),
            child(
                "parent",
                i + 1,
                cancelled(closed.clone(), task(&format!("dropped{off}"))),
            ),
            child(
                "parent",
                i + 2,
                copy(completed(closed.clone(), task(&format!("copy{off}")))),
            ),
            child(
                "parent",
                i + 3,
                copy(cancelled(closed, task(&format!("skip{off}")))),
            ),
        ]);
    }
    tasks.push(child("parent", 50, completed(None, task("unknown"))));
    // No longer than since tomorrow, by a clock that is wrong.
    tasks.push(child("parent", 51, completed(Some(day(1)), task("ahead"))));
    let s = snap(tasks);
    let parent = s.find("parent").unwrap();
    let want = [
        "parent",
        "done0",
        "dropped0",
        "copy0",
        "skip0",
        "done-29",
        "dropped-29",
        "copy-29",
        "skip-29",
    ];
    let uids = |r: ViewResult| -> Vec<&str> {
        let rows = shown(&s, &r).into_iter().flat_map(|(_, rows)| rows);
        rows.map(|(uid, _)| uid).collect()
    };
    let open = expanded(&["parent"]);
    for v in [View::Today, View::NextDays(7)] {
        assert_eq!(uids(build_view(&s, &v, now(), &open)), want);
        assert_eq!(
            child_places(&s, &v, v.built_in_layout(), now(), parent).left_out,
            6
        );
    }
    let hits = found(&s, "is:open due:today", now());
    assert_eq!(uids(build_search(&s, &hits, now(), &open)), want);
    assert_eq!(
        search_child_places(&s, &hits, View::Search.built_in_layout(), now(), parent).left_out,
        6
    );

    // A closed task that matches by itself shows however old it is.
    for old in ["done-30", "skip-30", "unknown"] {
        let r = uids(build_view(&s, &View::Done, now(), &Expansion::default()));
        assert!(r.contains(&old), "{old}");
        let hits = found(&s, "not is:open", now());
        let r = uids(build_search(&s, &hits, now(), &Expansion::default()));
        assert!(r.contains(&old), "{old}");
    }
}

#[test]
fn places_tell_apart_separate_and_left_out_children() {
    let old = || completed(Some(day(-60)), task("old"));
    let places = |tasks: Vec<Task>, v: &View| {
        let s = snap(tasks);
        let p = child_places(&s, v, v.built_in_layout(), now(), s.find("p").unwrap());
        (p.nested, p.separate, p.left_out)
    };
    let p = || due("p", day(0));
    for v in [View::Today, View::NextDays(7)] {
        let dated = || child("p", 1, due("dated", day(0)));
        assert_eq!(places(vec![p(), dated()], &v), (0, 1, 0));
        assert_eq!(places(vec![p(), child("p", 1, old())], &v), (0, 0, 1));
        assert_eq!(
            places(vec![p(), dated(), child("p", 2, old())], &v),
            (0, 1, 1)
        );
    }
    // A tree nests a recently closed child as well and leaves older history out.
    let recent = child("p", 1, completed(Some(day(0)), task("recent")));
    let family = vec![p(), recent, child("p", 2, old())];
    assert_eq!(places(family, &View::All), (1, 0, 1));
}

// ---------- Today ----------

#[test]
fn today_groups_started_work_and_keeps_steps_collapsed() {
    let s = snap(vec![
        due("late", time("2026-11-04 09:59")),
        due("right-now", time("2026-11-04 10:00")),
        due("evening", time("2026-11-04 18:00")),
        starts(time("2026-11-04 15:00"), due("day", day(0))),
        starts(day(0), due("tomorrow", day(1))),
        starts(time("2026-11-04 10:00"), task("undated")),
        starts(time("2026-11-04 10:01"), task("not-yet")),
        child("day", 1, task("step")),
        child("day", 2, starts(day(9), task("future-step"))),
        child("day", 3, due("other-day", day(5))),
        child("day", 4, completed(Some(day(0)), task("done-step"))),
    ]);
    let rows = |open: &[&str]| view(&s, &View::Today, open);
    let groups = |day: Vec<(&'static str, u8)>| {
        vec![
            (DateGroup::Overdue, vec![("late", 0)]),
            (DateGroup::InProgress, vec![("tomorrow", 0), ("undated", 0)]),
            (
                DateGroup::LaterToday,
                vec![("right-now", 0), ("evening", 0)],
            ),
            (DateGroup::Today, day),
        ]
    };
    assert_eq!(rows(&[]), groups(vec![("day", 0)]));
    let open = vec![
        ("day", 0),
        ("step", 1),
        ("future-step", 1),
        ("other-day", 1),
        ("done-step", 1),
    ];
    assert_eq!(rows(&["day"]), groups(open));
    let total = |e| build_view(&s, &View::Today, now(), &e).counts;
    assert_eq!(total(Expansion::default()), counts(&s, &View::Today, now()));
    assert_eq!(total(Expansion::all(&s)), counts(&s, &View::Today, now()));
    // The same task in the window of Next 7 Days goes by its due date.
    let week = view(&s, &View::NextDays(7), &[]);
    assert!(week.contains(&(DateGroup::Tomorrow, vec![("tomorrow", 0)])));
}

// ---------- Done ----------

#[test]
fn done_groups_by_day_and_reveals_an_open_child() {
    let archived = ListPrefs {
        archived: true,
        ..ListPrefs::default()
    };
    let on = |s: &str| Some(time(s));
    let s = snap_in(
        "Europe/Warsaw",
        vec![
            completed(on("2026-11-04 08:00"), task("parent")),
            child("parent", 1, task("left")),
            child("parent", 2, cancelled(on("2026-11-04 09:00"), task("step"))),
            completed(on("2026-09-01 09:00"), task("old")),
            completed(None, task("unknown")),
            in_list(
                "put-away",
                completed(on("2026-11-03 09:00"), task("stored")),
            ),
        ],
        &[("put-away", archived)],
    );
    let d = |s: &str| DateGroup::CompletedOn(NaiveDate::parse_from_str(s, "%Y-%m-%d").unwrap());
    let done = |today: Vec<(&'static str, u8)>| {
        vec![
            (d("2026-11-04"), today),
            (d("2026-11-03"), vec![("stored", 0)]),
            (d("2026-09-01"), vec![("old", 0)]),
            (DateGroup::Ungrouped, vec![("unknown", 0)]),
        ]
    };
    assert_eq!(
        view(&s, &View::Done, &[]),
        done(vec![("step", 0), ("parent", 0)])
    );
    assert_eq!(
        view(&s, &View::Done, &["parent"]),
        done(vec![("step", 0), ("parent", 0), ("left", 1)])
    );
    let r = build_view(&s, &View::Done, now(), &Expansion::default());
    assert_eq!((r.counts.total, r.counts.due_or_overdue), (5, 0));
    assert_eq!(r.groups[0].1[0].parent_hint, s.find("parent"));

    // Search has one Done section for the same tasks.
    let hits = found(&s, "not is:open", now());
    let r = build_search(&s, &hits, now(), &Expansion::default());
    assert_eq!(
        shown(&s, &r),
        [(
            DateGroup::Done,
            vec![
                ("step", 0),
                ("parent", 0),
                ("stored", 0),
                ("old", 0),
                ("unknown", 0)
            ]
        )]
    );
}

// ---------- trees ----------

#[test]
fn a_tree_nests_open_and_recently_closed_children_across_date_groups() {
    let mut tasks = family();
    tasks.push(child("release", 6, completed(Some(day(-30)), task("old"))));
    let s = snap(tasks);
    for v in [View::All, View::List("inbox".into())] {
        assert_eq!(
            view(&s, &v, &["release"]),
            [(
                DateGroup::Tomorrow,
                vec![
                    ("release", 0),
                    ("notes", 1),
                    ("follow-up", 1),
                    ("publish", 1),
                    ("outline", 1),
                    ("room", 1)
                ]
            )]
        );
        assert_eq!(
            view(&s, &v, &[]),
            [(DateGroup::Tomorrow, vec![("release", 0)])]
        );
    }
}

#[test]
fn a_tree_keeps_open_children_of_a_closed_parent_out_of_done() {
    let s = snap(vec![
        completed(Some(day(0)), task("parent")),
        child("parent", 1, task("left")),
        child("parent", 2, completed(Some(day(0)), task("step"))),
    ]);
    assert_eq!(
        view(&s, &View::All, &["parent"]),
        [
            (DateGroup::NoDueDate, vec![("left", 0)]),
            (DateGroup::Done, vec![("parent", 0), ("step", 1)]),
        ]
    );
}

// ---------- the other layout ----------

#[test]
fn a_tree_of_next_days_keeps_matches_and_counts_and_still_adds_the_other_steps() {
    let s = snap(vec![
        due("release", day(1)),
        child("release", 1, task("notes")),
        child("release", 2, due("publish", day(2))),
        child("release", 3, due("follow", day(14))),
        child("release", 4, completed(Some(day(0)), task("draft"))),
    ]);
    let v = View::NextDays(7);
    let tree = |open: &[&str]| build_view_in(Layout::Tree, &s, &v, now(), &expanded(open));
    let flat = build_view(&s, &v, now(), &expanded(&["release"]));
    assert_eq!(flat.hidden, 0);
    let closed = tree(&[]);
    assert_eq!(
        shown(&s, &closed),
        [(DateGroup::Tomorrow, vec![("release", 0)])]
    );
    // Only a match is hidden; the steps an expanded parent adds are not.
    assert_eq!(closed.hidden, 1);
    let open = tree(&["release"]);
    let rows = vec![
        ("release", 0),
        ("notes", 1),
        ("publish", 1),
        ("follow", 1),
        ("draft", 1),
    ];
    assert_eq!(shown(&s, &open), [(DateGroup::Tomorrow, rows)]);
    assert_eq!(open.hidden, 0);
    assert_eq!(closed.counts, flat.counts);
    assert_eq!(open.counts, flat.counts);
    let parent = s.find("release").unwrap();
    let places = child_places(&s, &v, Layout::Tree, now(), parent);
    assert_eq!((places.nested, places.separate, places.left_out), (4, 0, 0));
}

#[test]
fn both_layouts_of_every_view_show_each_match_once() {
    let s = snap(vec![
        due("p", day(0)),
        child("p", 1, due("late", day(-2))),
        child("p", 2, due("soon", day(2))),
        child("p", 3, task("undated")),
        child("p", 4, completed(Some(day(-1)), due("was", day(-1)))),
        completed(Some(day(-1)), due("closed", day(-3))),
        child("closed", 1, due("open", day(0))),
        child("closed", 2, completed(Some(day(-3)), task("earlier"))),
        completed(Some(day(-40)), task("old")),
        child("old", 1, completed(Some(day(-2)), task("newer"))),
        due("alone", day(1)),
    ]);
    let hits = found(&s, "not zzz", now());
    let views = [
        View::Today,
        View::NextDays(7),
        View::All,
        View::Done,
        View::List("inbox".into()),
        View::Search,
    ];
    for v in &views {
        let build = |layout, expansion: &Expansion| match v {
            View::Search => build_search_in(layout, &s, &hits, now(), expansion),
            _ => build_view_in(layout, &s, v, now(), expansion),
        };
        let all = Expansion::all(&s);
        // A flat view without open parents has its matches and nothing else.
        let flat = build(Layout::Flat, &Expansion::default());
        let uids = |r: &ViewResult| -> Vec<usize> {
            let mut out: Vec<usize> = r
                .groups
                .iter()
                .flat_map(|(_, r)| r)
                .map(|r| r.task)
                .collect();
            out.sort_unstable();
            out
        };
        let matches = uids(&flat);
        for layout in [Layout::Flat, Layout::Tree] {
            let open = build(layout, &all);
            assert_eq!(open.counts, flat.counts, "{v:?} {layout:?}");
            assert_eq!(open.hidden, 0, "{v:?} {layout:?}");
            let shown = uids(&open);
            let mut once = shown.clone();
            once.dedup();
            assert_eq!(shown, once, "{v:?} {layout:?}");
            assert!(
                matches.iter().all(|t| shown.contains(t)),
                "{v:?} {layout:?}"
            );
            // Every row of its own is in the group it has in the flat layout.
            for (group, rows) in &open.groups {
                for row in rows.iter().filter(|r| r.depth == 0) {
                    let own = flat.groups.iter().find(|(g, _)| g == group);
                    let own = own.is_some_and(|(_, r)| r.iter().any(|r| r.task == row.task));
                    assert!(own, "{v:?} {layout:?} {group:?}");
                }
            }
        }
    }
}

#[test]
fn a_collapsed_tree_counts_closed_matches_but_not_an_open_child_of_a_closed_parent() {
    let s = snap(vec![
        task("p"),
        child("p", 1, task("open")),
        child("p", 2, completed(Some(day(-1)), task("closed"))),
        completed(Some(day(-1)), task("q")),
        child("q", 1, task("left")),
    ]);
    let all = build_view(&s, &View::All, now(), &Expansion::default());
    assert_eq!(all.hidden, 2);
}

#[test]
fn a_flat_list_keeps_its_sort_and_groups() {
    let tasks = || {
        let made = |days, t: Task| Task {
            created: Some(day(days)),
            ..t
        };
        vec![
            made(-3, starts(day(1), due("b", day(9)))),
            made(-2, child("b", 1, starts(day(3), due("a", day(2))))),
            child("b", 2, completed(Some(day(0)), task("z"))),
            made(-5, starts(day(2), due("c", day(1)))),
        ]
    };
    let sorted = |field, descending| {
        let sort = Sort { field, descending };
        let prefs = ListPrefs {
            sort,
            ..ListPrefs::default()
        };
        let s = snap_in("Europe/Warsaw", tasks(), &[("inbox", prefs)]);
        let v = View::List("inbox".into());
        let r = build_view_in(Layout::Flat, &s, &v, now(), &Expansion::default());
        let own = |(g, rows): &(DateGroup, Vec<(&str, u8)>)| {
            assert!(rows.iter().all(|(_, depth)| *depth == 0));
            let uids: Vec<&str> = rows.iter().map(|(u, _)| *u).collect();
            (*g, uids.join(" "))
        };
        shown(&s, &r).iter().map(own).collect::<Vec<_>>()
    };
    let list = |field| sorted(field, false);
    let is = |groups: &[(DateGroup, &str)]| -> Vec<(DateGroup, String)> {
        groups.iter().map(|(g, u)| (*g, u.to_string())).collect()
    };
    let done = (DateGroup::Done, "z");
    assert_eq!(
        list(SortField::Due),
        is(&[
            (DateGroup::Tomorrow, "c"),
            (DateGroup::DayAfterTomorrow, "a"),
            (DateGroup::Next2Weeks, "b"),
            done,
        ])
    );
    assert_eq!(
        list(SortField::Start),
        is(&[
            (DateGroup::Tomorrow, "b"),
            (DateGroup::DayAfterTomorrow, "c"),
            (DateGroup::Next7Days, "a"),
            done,
        ])
    );
    assert_eq!(
        list(SortField::Title),
        is(&[(DateGroup::Ungrouped, "a b c"), done])
    );
    assert_eq!(
        list(SortField::Creation),
        is(&[(DateGroup::Ungrouped, "c b a"), done])
    );
    assert_eq!(
        sorted(SortField::Creation, true),
        is(&[(DateGroup::Ungrouped, "a b c"), done])
    );
}
