//! What a backup differs in from another state, and finding a task in many backups.
use std::collections::BTreeMap;

use chrono::{DateTime, Duration, TimeZone, Utc};
use chrono_tz::Tz;
use twydo_core::backup::compare::{Diff, Filter, Kind, Side, diff};
use twydo_core::backup::find::find;
use twydo_core::backup::store::{Affected, Draft, Reason, Store};

type Files = BTreeMap<String, Vec<u8>>;

fn ics(uid: &str, title: &str, extra: &str) -> Vec<u8> {
    format!(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Twydo//Test//EN\r\nBEGIN:VTODO\r\nUID:{uid}\r\n\
         DTSTAMP:20261201T080000Z\r\nCREATED:20261201T0800{:02}Z\r\nSUMMARY:{title}\r\n{extra}END:VTODO\r\nEND:VCALENDAR\r\n",
        uid.len()
    )
    .into_bytes()
}

fn files(list: &[(&str, Vec<u8>)]) -> Files {
    let mut out: Files = list
        .iter()
        .map(|(n, b)| (format!("data/{n}"), b.clone()))
        .collect();
    out.insert("data/home/displayname".into(), b"Home".to_vec());
    out
}

fn compare(before: &[(&str, Vec<u8>)], after: &[(&str, Vec<u8>)], filter: &Filter) -> Diff {
    let side = |f: &[(&str, Vec<u8>)]| Side::new(&files(f), Tz::Europe__Warsaw);
    diff(&side(before), &side(after), filter).unwrap()
}

fn kinds(d: &Diff) -> Vec<(Kind, &str)> {
    d.tasks.iter().map(|t| (t.kind, t.title.as_str())).collect()
}

#[test]
fn missing_added_and_unchanged_tasks_are_told_apart() {
    let same = ("home/a.ics", ics("a", "Same", ""));
    let d = compare(
        &[same.clone(), ("home/b.ics", ics("b", "Gone", ""))],
        &[same, ("home/c.ics", ics("c", "New", ""))],
        &Filter::default(),
    );
    assert_eq!(kinds(&d), [(Kind::Missing, "Gone"), (Kind::Added, "New")]);
    assert_eq!(d.tasks[0].list, "Home");
}

#[test]
fn a_task_with_the_same_title_and_creation_under_a_new_uid_is_maybe_moved() {
    // Same uid length, so the same CREATED.
    let d = compare(
        &[("home/a.ics", ics("a", "Water filter", ""))],
        &[("work/x.ics", ics("x", "Water filter", ""))],
        &Filter::default(),
    );
    assert_eq!(kinds(&d), [(Kind::MaybeMoved, "Water filter")]);
    let d = compare(
        &[("home/a.ics", ics("a", "Water filter", ""))],
        &[("work/xyz.ics", ics("xyz", "Water filter", ""))],
        &Filter::default(),
    );
    assert_eq!(d.tasks[0].kind, Kind::Missing);
}

#[test]
fn a_file_that_cannot_be_read_any_more_is_unreadable_not_missing() {
    let d = compare(
        &[("home/a.ics", ics("a", "Cut", ""))],
        &[("home/a.ics", b"BEGIN:VCAL".to_vec())],
        &Filter::default(),
    );
    assert_eq!(kinds(&d), [(Kind::Unreadable, "Cut")]);
}

#[test]
fn a_task_twydo_can_no_longer_edit_says_why() {
    let d = compare(
        &[(
            "home/a.ics",
            ics("a", "Doubled", "DUE;VALUE=DATE:20270101\r\n"),
        )],
        &[(
            "home/a.ics",
            ics(
                "a",
                "Doubled",
                "DUE;VALUE=DATE:20270101\r\nDUE;VALUE=DATE:20270102\r\n",
            ),
        )],
        &Filter::default(),
    );
    assert_eq!(d.tasks[0].kind, Kind::Changed);
    assert!(d.tasks[0].read_only.as_deref().unwrap().contains("DUE"));
}

fn fields(before: &str, after: &str) -> Vec<(String, Option<String>, Option<String>)> {
    let d = compare(
        &[("home/a.ics", ics("a", "T", before))],
        &[("home/a.ics", ics("a", "T", after))],
        &Filter::default(),
    );
    d.tasks[0]
        .fields
        .iter()
        .map(|f| (f.name.clone(), f.before.clone(), f.after.clone()))
        .collect()
}

#[test]
fn a_task_cancelled_again_shows_both_times_even_when_they_read_alike() {
    let at = |s: &str| format!("STATUS:CANCELLED\r\nX-TWYDO-CANCELLED:{s}\r\n");
    for (first, second) in [
        ("20261220T080005Z", "20261220T080035Z"),
        // Each clock change of autumn 2026 repeats an hour: Europe, then North America.
        ("20261025T003005Z", "20261025T013005Z"),
        ("20261101T053005Z", "20261101T063005Z"),
    ] {
        for (more, count) in [("", 1), ("DESCRIPTION:note\r\n", 2)] {
            let got = fields(&at(first), &format!("{}{more}", at(second)));
            assert_eq!(got.len(), count, "{got:?}");
            let (name, before, after) = &got[0];
            assert_eq!(name, "cancelled");
            assert!(
                before.is_some() && after.is_some() && before != after,
                "{got:?}"
            );
        }
    }
}

#[test]
fn changed_fields_are_shown_one_by_one() {
    let s = |t: &str| Some(t.to_string());
    for (before, after, want) in [
        (
            "DUE;VALUE=DATE:20261228\r\n",
            "DUE;VALUE=DATE:20270104\r\n",
            ("due", s("2026-12-28"), s("2027-01-04")),
        ),
        (
            "",
            "DUE:20261228T080000Z\r\n",
            ("due", None, s("2026-12-28 09:00")),
        ),
        (
            "DESCRIPTION:one\r\n",
            "DESCRIPTION:two\r\n",
            ("notes", s("one"), s("two")),
        ),
        (
            "STATUS:NEEDS-ACTION\r\n",
            "STATUS:COMPLETED\r\n",
            ("status", s("open"), s("completed")),
        ),
        (
            "CATEGORIES:x\r\n",
            "CATEGORIES:x,y\r\n",
            ("tags", s("x"), s("x, y")),
        ),
        (
            "RELATED-TO;RELTYPE=PARENT:p\r\n",
            "",
            ("parent", s("p"), None),
        ),
        (
            "X-OTHER:1\r\n",
            "X-OTHER:2\r\n",
            ("other properties", None, None),
        ),
    ] {
        let (name, b, a) = want;
        assert_eq!(fields(before, after), [(name.to_string(), b, a)]);
    }
}

#[test]
fn a_custom_field_of_unknown_kind_never_shows_its_value() {
    let got = fields(
        "X-TWYDO-FIELD;X-NAME=Pin:secret-one\r\n",
        "X-TWYDO-FIELD;X-NAME=Pin:secret-two\r\n",
    );
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].0, "Pin");
    assert_eq!((&got[0].1, &got[0].2), (&None, &None));
    assert!(!format!("{got:?}").contains("secret"));
}

#[test]
fn a_custom_field_that_only_changed_its_kind_says_so() {
    let got = fields(
        "X-TWYDO-FIELD;X-NAME=Amount;X-PER=SERIES:10\r\n",
        "X-TWYDO-FIELD;X-NAME=Amount;X-PER=OCCURRENCE:10\r\n",
    );
    let s = |t: &str| Some(t.to_string());
    let want = (
        "Amount".to_string(),
        s("10 (every time)"),
        s("10 (this time)"),
    );
    assert_eq!(got, [want]);
}

#[test]
fn a_repeat_change_is_in_words() {
    let due = "DUE;VALUE=DATE:20261228\r\n";
    let got = fields(
        &format!("{due}RRULE:FREQ=DAILY\r\n"),
        &format!("{due}RRULE:FREQ=WEEKLY\r\n"),
    );
    assert_eq!(got[0].0, "repeat");
    assert!(!got[0].1.as_deref().unwrap().contains("FREQ"));
}

#[test]
fn a_list_or_a_task_narrows_the_comparison() {
    let before = [
        ("home/a.ics", ics("a", "A", "")),
        ("work/b.ics", ics("b", "B", "")),
    ];
    for (filter, want) in [
        (
            Filter {
                list: Some("Home".into()),
                task: None,
            },
            "A",
        ),
        (
            Filter {
                list: Some("work".into()),
                task: None,
            },
            "B",
        ),
        (
            Filter {
                list: None,
                task: Some("b".into()),
            },
            "B",
        ),
    ] {
        assert_eq!(
            kinds(&compare(&before, &[], &filter)),
            [(Kind::Missing, want)]
        );
    }
    let side = Side::new(&files(&before), Tz::UTC);
    let unknown = Filter {
        list: Some("Nowhere".into()),
        task: None,
    };
    assert!(diff(&side, &side, &unknown).is_err());
}

fn at(day: i64) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 12, 1, 6, 0, 0).unwrap() + Duration::days(day)
}

#[test]
fn find_names_the_last_backup_with_a_task_and_every_version() {
    let tmp = tempfile::tempdir().unwrap();
    let store = Store::create(&tmp.path().join("s")).unwrap();
    let mut ids = Vec::new();
    for (day, title, notes) in [
        (0, "Water filter", "buy the blue one"),
        (1, "Water filter", "buy the blue one"),
        (2, "Water filter kitchen", "buy the red one"),
    ] {
        let mut d = Draft::new(Reason::Auto, at(day));
        let text = ics("a", title, &format!("DESCRIPTION:{notes}\r\n"));
        d.files = files(&[("home/a.ics", text)]);
        d.lists.insert("home".into(), 1);
        ids.push(store.publish(&d).unwrap().id);
    }
    let mut empty = Draft::new(Reason::Auto, at(3));
    empty.lists.insert("home".into(), 0);
    store.publish(&empty).unwrap();

    let r = find(&store, "WATER").unwrap();
    assert_eq!(r.found.len(), 1);
    let f = &r.found[0];
    assert_eq!(
        (f.title.as_str(), f.list.as_str()),
        ("Water filter kitchen", "Home")
    );
    assert_eq!(f.last_in.id, ids[2]);
    let versions: Vec<_> = f
        .versions
        .iter()
        .map(|v| (&v.first.id, &v.last.id))
        .collect();
    assert_eq!(versions, [(&ids[2], &ids[2]), (&ids[0], &ids[1])]);

    // Notes of an old version count too; the answer still names the newest copy.
    let r = find(&store, "blue").unwrap();
    assert_eq!(r.found[0].last_in.id, ids[2]);
    assert!(find(&store, "nothing").unwrap().found.is_empty());
}

#[test]
fn find_goes_on_past_a_damaged_backup_and_names_it() {
    let tmp = tempfile::tempdir().unwrap();
    let store = Store::create(&tmp.path().join("s")).unwrap();
    let mut d = Draft::new(Reason::Auto, at(0));
    d.files = files(&[("home/a.ics", ics("a", "Filter", ""))]);
    d.lists.insert("home".into(), 1);
    store.publish(&d).unwrap();
    let bad = store.publish(&d).unwrap().id;
    std::fs::write(store.path().join(&bad).join("data/home/a.ics"), "x").unwrap();
    let r = find(&store, "filter").unwrap();
    assert_eq!(r.found.len(), 1);
    assert_eq!(r.damaged, [bad]);
}

#[test]
fn a_moved_task_shows_from_both_lists_and_a_doubled_one_is_added() {
    let before = [("home/a.ics", ics("a", "Water filter", ""))];
    let after = [("work/x.ics", ics("x", "Water filter", ""))];
    for f in [
        Filter {
            list: Some("work".into()),
            task: None,
        },
        Filter {
            list: Some("home".into()),
            task: None,
        },
        Filter {
            list: None,
            task: Some("x".into()),
        },
    ] {
        assert_eq!(
            kinds(&compare(&before, &after, &f)),
            [(Kind::MaybeMoved, "Water filter")],
            "{f:?}"
        );
    }
    let a = ("home/a.ics", ics("a", "Twice", ""));
    let d = compare(
        std::slice::from_ref(&a),
        &[a.clone(), ("home/z.ics", ics("a", "Twice", ""))],
        &Filter::default(),
    );
    assert_eq!(kinds(&d), [(Kind::Added, "Twice")]);
    assert_eq!(d.tasks[0].path, "home/z.ics");
}

#[test]
fn a_second_task_with_the_id_of_a_moved_one_is_still_shown() {
    let before = [("home/a.ics", ics("a", "Water filter", ""))];
    for other in ["zzz/z.ics", "aaa/z.ics"] {
        let after = [
            ("work/x.ics", ics("x", "Water filter", "")),
            (other, ics("x", "Something else", "")),
        ];
        let d = compare(&before, &after, &Filter::default());
        assert_eq!(
            kinds(&d),
            [
                (Kind::MaybeMoved, "Water filter"),
                (Kind::Added, "Something else")
            ],
            "{other}"
        );
    }
}

#[test]
fn a_doubt_about_where_a_task_moved_is_shown() {
    let before = [("home/a.ics", ics("a", "Water filter", ""))];
    let after = [("work/x.ics", ics("x", "Water filter", ""))];
    let mut d = compare(&before, &after, &Filter::default());
    let doubt = |path: &str| Affected {
        path: path.into(),
        why: "unfinished".into(),
    };
    d.doubt(vec![doubt("work/x.ics"), doubt("work/other.ics")]);
    assert_eq!(d.incomplete, [doubt("work/x.ics")]);
}

#[test]
fn a_version_no_backup_vouches_for_is_marked() {
    let tmp = tempfile::tempdir().unwrap();
    let store = Store::create(&tmp.path().join("store")).unwrap();
    let publish = |day: i64, title: &str, doubtful: bool| {
        let mut d = Draft::new(Reason::Auto, at(day));
        d.lists.insert("home".into(), 1);
        d.files
            .insert("data/home/a.ics".into(), ics("a", title, ""));
        if doubtful {
            d.incomplete = vec![Affected {
                path: "home/a.ics".into(),
                why: "unfinished".into(),
            }];
        }
        store.publish(&d).unwrap();
    };
    publish(1, "Filter one", true);
    publish(2, "Filter two", true);
    publish(3, "Filter two", false);
    let r = find(&store, "filter").unwrap();
    let doubts: Vec<_> = r.found[0]
        .versions
        .iter()
        .map(|v| v.doubt.as_deref())
        .collect();
    assert_eq!(doubts, [None, Some("unfinished")]);
}

#[test]
fn a_link_to_a_sibling_is_no_parent() {
    let link = |to: &str| ics("a", "A", &format!("RELATED-TO;RELTYPE=SIBLING:{to}\r\n"));
    let d = compare(
        &[("home/a.ics", link("x"))],
        &[("home/a.ics", link("y"))],
        &Filter::default(),
    );
    let names: Vec<_> = d.tasks[0].fields.iter().map(|f| f.name.as_str()).collect();
    assert_eq!(names, ["other properties"]);
}
