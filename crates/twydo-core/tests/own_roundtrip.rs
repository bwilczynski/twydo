//! Round trip over a synthetic new-format vdir: load it, edit every field, and compare the
//! whole output bytes with the input plus named line replacements.

use std::fs;
use std::path::{Path, PathBuf};

use chrono::{NaiveDate, TimeZone, Utc};
use chrono_tz::Tz;
use twydo_core::config::{Config, StorageFormat};
use twydo_core::edit::own::{Notice, apply_changes};
use twydo_core::edit::{Change, Due};
use twydo_core::ical::value::IcalDateTime;
use twydo_core::ical::{parse, serialize};
use twydo_core::model::alert::CustomAlert;
use twydo_core::model::own::tasks_from_calendar;
use twydo_core::model::repeat::{End, Freq, RRule};
use twydo_core::model::{AlertOffset, Task};
use twydo_core::repeatinput::RepeatSpec;
use twydo_core::vdir::load_as;
use twydo_core::views::Snapshot;

const TZ: Tz = Tz::Europe__Warsaw;
const FILES: [&str; 9] = [
    "work/parent.ics",
    "work/sub-dated.ics",
    "work/sub-undated.ics",
    "work/sub-done.ics",
    "home/last-day.ics",
    "home/zoned.ics",
    "home/utc.ics",
    "home/twodo.ics",
    "home/moved.ics",
];

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/own/vdir")
}

fn read(file: &str) -> Vec<u8> {
    fs::read(root().join(file)).unwrap()
}

fn now() -> chrono::DateTime<Utc> {
    Utc.with_ymd_and_hms(2027, 1, 1, 12, 0, 0).unwrap()
}

fn day(y: i32, m: u32, d: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(y, m, d).unwrap()
}

fn date(y: i32, m: u32, d: u32) -> Option<Due> {
    Some(Due::Date(day(y, m, d)))
}

fn monthly() -> RRule {
    RRule {
        freq: Freq::Monthly,
        interval: 1,
        by_day: vec![],
        by_month_day: vec![],
        by_month: vec![],
        by_set_pos: vec![],
        end: End::Never,
        unknown: vec![],
    }
}

/// The input with each `(old, new)` pair applied: `old` is a run of physical lines that must
/// occur exactly once, `new` replaces it (empty deletes; repeating the anchor line inserts).
/// The stamps every edit touches are applied first, so they are not listed in each case:
/// `DTSTAMP` takes `now` and `LAST-MODIFIED` takes it or, when absent, follows `DTSTAMP`.
/// Anchors name the stamped lines. New lines get the file's own line terminator.
fn expected(input: &[u8], replacements: &[(&[&str], &[&str])]) -> Vec<u8> {
    let text = String::from_utf8(input.to_vec()).unwrap();
    let eol = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let mut lines: Vec<String> = text
        .split_inclusive('\n')
        .map(|l| l.trim_end_matches(['\r', '\n']).to_string())
        .collect();
    let stamp = "20270101T120000Z";
    let mut all: Vec<(Vec<String>, Vec<String>)> = Vec::new();
    all.push((
        vec!["DTSTAMP:20261201T080000Z".into()],
        if lines.iter().any(|l| l.starts_with("LAST-MODIFIED:")) {
            vec![format!("DTSTAMP:{stamp}")]
        } else {
            vec![format!("DTSTAMP:{stamp}"), format!("LAST-MODIFIED:{stamp}")]
        },
    ));
    if lines.iter().any(|l| l.starts_with("LAST-MODIFIED:")) {
        all.push((
            vec!["LAST-MODIFIED:20261201T080000Z".into()],
            vec![format!("LAST-MODIFIED:{stamp}")],
        ));
    }
    for (old, new) in replacements {
        all.push((
            old.iter().map(|s| s.to_string()).collect(),
            new.iter().map(|s| s.to_string()).collect(),
        ));
    }
    for (old, new) in all {
        let at: Vec<usize> = (0..lines.len())
            .filter(|&i| lines[i..].starts_with(&old))
            .collect();
        assert_eq!(at.len(), 1, "{old:?} must occur once in the input");
        lines.splice(at[0]..at[0] + old.len(), new);
    }
    lines
        .iter()
        .map(|l| format!("{l}{eol}"))
        .collect::<String>()
        .into_bytes()
}

fn read_back(bytes: &[u8], file: &str) -> Task {
    let cal = parse(bytes).unwrap();
    let collection = file.split('/').next().unwrap();
    let mut v = tasks_from_calendar(&cal, collection, Path::new(file));
    assert_eq!(v.len(), 1);
    v.remove(0)
}

fn copy_dir(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for e in fs::read_dir(from).unwrap() {
        let e = e.unwrap();
        let target = to.join(e.file_name());
        if e.file_type().unwrap().is_dir() {
            copy_dir(&e.path(), &target);
        } else {
            fs::copy(e.path(), target).unwrap();
        }
    }
}

/// The task as published: the vdir with `file` replaced by `bytes`, loaded and classified.
fn published(file: &str, bytes: &[u8], uid: &str) -> Task {
    let dir = tempfile::tempdir().unwrap();
    copy_dir(&root(), dir.path());
    fs::write(dir.path().join(file), bytes).unwrap();
    let report = load_as(dir.path(), StorageFormat::New, TZ).unwrap();
    assert!(report.errors.is_empty(), "{:?}", report.errors);
    let snap = Snapshot::new(report, Config::with_vdir(dir.path().to_path_buf()));
    snap.tasks.iter().find(|t| t.uid == uid).unwrap().clone()
}

type Replacements<'a> = &'a [(&'a [&'a str], &'a [&'a str])];

struct Case<'a> {
    name: &'a str,
    file: &'a str,
    uid: &'a str,
    changes: Vec<Change>,
    notices: Vec<Notice>,
    replacements: Replacements<'a>,
    check: fn(&Task),
}

#[test]
fn loads_the_vdir() {
    let report = load_as(&root(), StorageFormat::New, TZ).unwrap();
    assert!(report.errors.is_empty(), "{:?}", report.errors);
    let mut ids: Vec<&str> = report.collections.iter().map(|c| c.id.as_str()).collect();
    ids.sort();
    assert_eq!(ids, ["home", "work"]);
    assert_eq!(report.tasks.len(), 9);
    let task = |uid: &str| report.tasks.iter().find(|t| t.uid == uid).unwrap();

    let parent = task("parent-1");
    assert_eq!((parent.parent.as_deref(), parent.order), (None, Some(1)));
    assert!(
        parent
            .description
            .as_deref()
            .unwrap()
            .ends_with("calendar client.")
    );
    for (uid, order) in [("sub-1", 1), ("sub-2", 2), ("sub-3", 3)] {
        let t = task(uid);
        assert_eq!(
            (t.parent.as_deref(), t.order),
            (Some("parent-1"), Some(order))
        );
        assert_eq!(t.collection, "work");
    }
    let dated = task("sub-1");
    assert_eq!(dated.start, Some(IcalDateTime::Date(day(2027, 3, 1))));
    assert_eq!(dated.due, Some(IcalDateTime::Date(day(2027, 3, 10))));
    assert!(task("sub-2").start.is_none() && task("sub-2").due.is_none());
    let done = task("sub-3");
    assert_eq!(done.copy_of.as_deref(), Some("sub-1"));
    assert!(done.completed.is_some());

    let repeat = task("repeat-1");
    assert_eq!(repeat.rrule.as_deref(), Some("FREQ=MONTHLY;BYMONTHDAY=-1"));
    assert_eq!(repeat.start_day, Some(31));
    assert_eq!(repeat.start, Some(IcalDateTime::Date(day(2027, 1, 30))));
    assert_eq!(repeat.alarms.len(), 1);
    assert_eq!(
        repeat.custom_alert,
        CustomAlert::One(AlertOffset::new(30).unwrap())
    );

    assert_eq!(
        task("zoned-1").due,
        Some(IcalDateTime::Zoned {
            local: day(2027, 3, 10).and_hms_opt(17, 0, 0).unwrap(),
            tzid: "Europe/Warsaw".into()
        })
    );

    assert_eq!(
        task("moved-1").series_due,
        Some(IcalDateTime::Date(day(2026, 12, 31)))
    );

    let blocked: Vec<(&str, &str)> = report
        .tasks
        .iter()
        .filter_map(|t| Some((t.uid.as_str(), t.blocked.as_deref()?)))
        .collect();
    assert_eq!(blocked, [("twodo-1", "2Do format")]);
    for t in &report.tasks {
        assert!(t.warnings.is_empty(), "{}: {:?}", t.uid, t.warnings);
    }
}

#[test]
fn serialize_of_an_unedited_file_is_identical() {
    for file in FILES {
        let bytes = read(file);
        assert_eq!(serialize(&parse(&bytes).unwrap()), bytes, "{file}");
    }
}

#[test]
fn every_field_edit_round_trips() {
    let cases = vec![
        Case {
            name: "title",
            file: "work/parent.ics",
            uid: "parent-1",
            changes: vec![Change::Summary("New title".into())],
            notices: vec![],
            replacements: &[(&["SUMMARY:Synthetic parent"], &["SUMMARY:New title"])],
            check: |t| assert_eq!(t.summary, "New title"),
        },
        Case {
            name: "folded notes replaced",
            file: "work/parent.ics",
            uid: "parent-1",
            changes: vec![Change::Description(Some("Short".into()))],
            notices: vec![],
            replacements: &[(
                &[
                    "DESCRIPTION:A synthetic note that is long enough to be folded across more t",
                    " han one physical line when it is written out by a calendar client.",
                ],
                &["DESCRIPTION:Short"],
            )],
            check: |t| assert_eq!(t.description.as_deref(), Some("Short")),
        },
        Case {
            name: "folded notes cleared",
            file: "work/parent.ics",
            uid: "parent-1",
            changes: vec![Change::Description(None)],
            notices: vec![],
            replacements: &[(
                &[
                    "DESCRIPTION:A synthetic note that is long enough to be folded across more t",
                    " han one physical line when it is written out by a calendar client.",
                ],
                &[],
            )],
            check: |t| assert_eq!(t.description, None),
        },
        Case {
            name: "due moved",
            file: "work/sub-dated.ics",
            uid: "sub-1",
            changes: vec![Change::Due(date(2027, 3, 20))],
            notices: vec![],
            replacements: &[(&["DUE;VALUE=DATE:20270310"], &["DUE;VALUE=DATE:20270320"])],
            check: |t| assert_eq!(t.due, Some(IcalDateTime::Date(day(2027, 3, 20)))),
        },
        Case {
            name: "due cleared",
            file: "work/sub-dated.ics",
            uid: "sub-1",
            changes: vec![Change::Due(None)],
            notices: vec![],
            replacements: &[(&["DUE;VALUE=DATE:20270310"], &[])],
            check: |t| assert_eq!(t.due, None),
        },
        Case {
            name: "start cleared",
            file: "work/sub-dated.ics",
            uid: "sub-1",
            changes: vec![Change::Start(None)],
            notices: vec![],
            replacements: &[(&["DTSTART;VALUE=DATE:20270301"], &[])],
            check: |t| assert_eq!(t.start, None),
        },
        Case {
            name: "due and alert together",
            file: "home/last-day.ics",
            uid: "repeat-1",
            changes: vec![
                Change::Due(date(2027, 2, 15)),
                Change::Alert(AlertOffset::new(60)),
            ],
            notices: vec![],
            replacements: &[
                (&["DUE;VALUE=DATE:20270131"], &["DUE;VALUE=DATE:20270215"]),
                (
                    &["RRULE:FREQ=MONTHLY;BYMONTHDAY=-1"],
                    &["RRULE:FREQ=MONTHLY;BYMONTHDAY=15"],
                ),
                (
                    &["TRIGGER;RELATED=END:-PT30M"],
                    &["TRIGGER;RELATED=END:-PT60M"],
                ),
            ],
            check: |t| {
                assert_eq!(t.due, Some(IcalDateTime::Date(day(2027, 2, 15))));
                assert_eq!(t.rrule.as_deref(), Some("FREQ=MONTHLY;BYMONTHDAY=15"));
                assert_eq!(
                    t.custom_alert,
                    CustomAlert::One(AlertOffset::new(60).unwrap())
                );
            },
        },
        Case {
            name: "alert removed with its component",
            file: "home/last-day.ics",
            uid: "repeat-1",
            changes: vec![Change::Alert(None)],
            notices: vec![],
            replacements: &[(
                &[
                    "BEGIN:VALARM",
                    "ACTION:DISPLAY",
                    "DESCRIPTION:Reminder",
                    "TRIGGER;RELATED=END:-PT30M",
                    "END:VALARM",
                ],
                &[],
            )],
            check: |t| assert_eq!(t.custom_alert, CustomAlert::None),
        },
        Case {
            name: "repeat removed with its start day",
            file: "home/last-day.ics",
            uid: "repeat-1",
            changes: vec![Change::Repeat(None)],
            notices: vec![],
            replacements: &[(
                &["RRULE:FREQ=MONTHLY;BYMONTHDAY=-1", "X-TWYDO-START-DAY:31"],
                &[],
            )],
            check: |t| assert_eq!((t.rrule.clone(), t.start_day), (None, None)),
        },
        Case {
            name: "interval",
            file: "home/last-day.ics",
            uid: "repeat-1",
            changes: vec![Change::RepeatInterval(2)],
            notices: vec![],
            replacements: &[(
                &["RRULE:FREQ=MONTHLY;BYMONTHDAY=-1"],
                &["RRULE:FREQ=MONTHLY;INTERVAL=2;BYMONTHDAY=-1"],
            )],
            check: |t| {
                assert_eq!(
                    t.rrule.as_deref(),
                    Some("FREQ=MONTHLY;INTERVAL=2;BYMONTHDAY=-1")
                )
            },
        },
        Case {
            name: "repeat from completion",
            file: "home/last-day.ics",
            uid: "repeat-1",
            changes: vec![Change::Repeat(Some(RepeatSpec {
                rule: monthly(),
                from_completion: true,
            }))],
            notices: vec![],
            replacements: &[(
                &["RRULE:FREQ=MONTHLY;BYMONTHDAY=-1", "X-TWYDO-START-DAY:31"],
                &["RRULE:FREQ=MONTHLY", "X-TWYDO-REPEAT-FROM:COMPLETION"],
            )],
            check: |t| assert!(t.from_completion && t.start_day.is_none()),
        },
        Case {
            name: "zoned due keeps its zone",
            file: "home/zoned.ics",
            uid: "zoned-1",
            changes: vec![Change::Due(Some(Due::Time(
                day(2027, 3, 11).and_hms_opt(9, 0, 0).unwrap(),
            )))],
            notices: vec![],
            replacements: &[(
                &["DUE;TZID=Europe/Warsaw:20270310T170000"],
                &["DUE;TZID=Europe/Warsaw:20270311T090000"],
            )],
            check: |t| {
                let local = day(2027, 3, 11).and_hms_opt(9, 0, 0).unwrap();
                assert_eq!(
                    t.due,
                    Some(IcalDateTime::Zoned {
                        local,
                        tzid: "Europe/Warsaw".into()
                    })
                );
            },
        },
        Case {
            name: "utc due reads the typed time in the configured zone",
            file: "home/utc.ics",
            uid: "utc-1",
            changes: vec![Change::Due(Some(Due::Time(
                day(2027, 3, 11).and_hms_opt(9, 0, 0).unwrap(),
            )))],
            notices: vec![],
            replacements: &[(&["DUE:20270310T160000Z"], &["DUE:20270311T080000Z"])],
            check: |t| {
                let at = Utc.with_ymd_and_hms(2027, 3, 11, 8, 0, 0).unwrap();
                assert_eq!(t.due, Some(IcalDateTime::Utc(at)));
            },
        },
        Case {
            name: "zoned start and due edited together",
            file: "home/zoned.ics",
            uid: "zoned-1",
            changes: vec![
                Change::Start(date(2027, 3, 1)),
                Change::Due(Some(Due::Time(
                    day(2027, 3, 11).and_hms_opt(9, 0, 0).unwrap(),
                ))),
            ],
            notices: vec![Notice::StartAtMidnight],
            replacements: &[
                (
                    &["LAST-MODIFIED:20270101T120000Z"],
                    &[
                        "LAST-MODIFIED:20270101T120000Z",
                        "DTSTART;TZID=Europe/Warsaw:20270301T000000",
                    ],
                ),
                (
                    &["DUE;TZID=Europe/Warsaw:20270310T170000"],
                    &["DUE;TZID=Europe/Warsaw:20270311T090000"],
                ),
            ],
            check: |t| {
                assert!(
                    matches!(&t.start, Some(IcalDateTime::Zoned { tzid, .. }) if tzid == "Europe/Warsaw")
                );
                assert!(
                    matches!(&t.due, Some(IcalDateTime::Zoned { tzid, .. }) if tzid == "Europe/Warsaw")
                );
            },
        },
        Case {
            name: "date due gains a time and stays floating",
            file: "work/sub-dated.ics",
            uid: "sub-1",
            changes: vec![Change::Due(Some(Due::Time(
                day(2027, 3, 10).and_hms_opt(9, 0, 0).unwrap(),
            )))],
            notices: vec![Notice::StartAtMidnight],
            replacements: &[
                (
                    &["DTSTART;VALUE=DATE:20270301"],
                    &["DTSTART:20270301T000000"],
                ),
                (&["DUE;VALUE=DATE:20270310"], &["DUE:20270310T090000"]),
            ],
            check: |t| assert!(matches!(t.due, Some(IcalDateTime::Floating(_)))),
        },
        Case {
            name: "zoned start follows the due's zone",
            file: "home/zoned.ics",
            uid: "zoned-1",
            changes: vec![Change::Start(date(2027, 3, 1))],
            notices: vec![Notice::StartAtMidnight],
            replacements: &[(
                &["LAST-MODIFIED:20270101T120000Z"],
                &[
                    "LAST-MODIFIED:20270101T120000Z",
                    "DTSTART;TZID=Europe/Warsaw:20270301T000000",
                ],
            )],
            check: |t| {
                assert!(
                    matches!(&t.start, Some(IcalDateTime::Zoned { tzid, .. }) if tzid == "Europe/Warsaw")
                )
            },
        },
        Case {
            name: "alert inserted",
            file: "home/zoned.ics",
            uid: "zoned-1",
            changes: vec![Change::Alert(AlertOffset::new(30))],
            notices: vec![],
            replacements: &[(
                &["END:VTODO"],
                &[
                    "BEGIN:VALARM",
                    "ACTION:DISPLAY",
                    "DESCRIPTION:Synthetic timed task",
                    "TRIGGER;RELATED=END:-PT30M",
                    "END:VALARM",
                    "END:VTODO",
                ],
            )],
            check: |t| {
                assert_eq!(
                    t.custom_alert,
                    CustomAlert::One(AlertOffset::new(30).unwrap())
                )
            },
        },
        Case {
            name: "repeat inserted on the due's day",
            file: "home/zoned.ics",
            uid: "zoned-1",
            changes: vec![Change::Repeat(Some(RepeatSpec {
                rule: monthly(),
                from_completion: false,
            }))],
            notices: vec![],
            replacements: &[(
                &["DUE;TZID=Europe/Warsaw:20270310T170000"],
                &[
                    "DUE;TZID=Europe/Warsaw:20270310T170000",
                    "RRULE:FREQ=MONTHLY;BYMONTHDAY=10",
                ],
            )],
            check: |t| assert_eq!(t.rrule.as_deref(), Some("FREQ=MONTHLY;BYMONTHDAY=10")),
        },
        Case {
            name: "due cleared keeps the supplied timezone",
            file: "home/zoned.ics",
            uid: "zoned-1",
            changes: vec![Change::Due(None)],
            notices: vec![],
            replacements: &[(&["DUE;TZID=Europe/Warsaw:20270310T170000"], &[])],
            check: |t| assert_eq!(t.due, None),
        },
        Case {
            name: "line feed file, due added",
            file: "work/sub-undated.ics",
            uid: "sub-2",
            changes: vec![Change::Due(date(2027, 3, 20))],
            notices: vec![],
            replacements: &[(
                &["LAST-MODIFIED:20270101T120000Z"],
                &["LAST-MODIFIED:20270101T120000Z", "DUE;VALUE=DATE:20270320"],
            )],
            check: |t| assert_eq!(t.due, Some(IcalDateTime::Date(day(2027, 3, 20)))),
        },
        Case {
            name: "line feed file, start added",
            file: "work/sub-undated.ics",
            uid: "sub-2",
            changes: vec![Change::Start(date(2027, 3, 20))],
            notices: vec![],
            replacements: &[(
                &["LAST-MODIFIED:20270101T120000Z"],
                &[
                    "LAST-MODIFIED:20270101T120000Z",
                    "DTSTART;VALUE=DATE:20270320",
                ],
            )],
            check: |t| assert_eq!(t.start, Some(IcalDateTime::Date(day(2027, 3, 20)))),
        },
        Case {
            name: "line feed file, title",
            file: "work/sub-undated.ics",
            uid: "sub-2",
            changes: vec![Change::Summary("LF title".into())],
            notices: vec![],
            replacements: &[(
                &["SUMMARY:Synthetic undated subtask"],
                &["SUMMARY:LF title"],
            )],
            check: |t| assert_eq!(t.summary, "LF title"),
        },
        Case {
            name: "completed copy keeps its status and copy link",
            file: "work/sub-done.ics",
            uid: "sub-3",
            changes: vec![Change::Summary("Done title".into())],
            notices: vec![],
            replacements: &[(
                &["SUMMARY:Synthetic dated subtask"],
                &["SUMMARY:Done title"],
            )],
            check: |t| assert_eq!(t.copy_of.as_deref(), Some("sub-1")),
        },
        Case {
            name: "title keeps the series date",
            file: "home/moved.ics",
            uid: "moved-1",
            changes: vec![Change::Summary("Moved title".into())],
            notices: vec![],
            replacements: &[(
                &["SUMMARY:Synthetic moved occurrence"],
                &["SUMMARY:Moved title"],
            )],
            check: |t| assert_eq!(t.series_due, Some(IcalDateTime::Date(day(2026, 12, 31)))),
        },
    ];

    for c in cases {
        let input = read(c.file);
        let want = expected(&input, c.replacements);
        let mut cal = parse(&input).unwrap();
        let notices = apply_changes(&mut cal, &c.changes, now(), TZ)
            .unwrap_or_else(|e| panic!("{}: {e:?}", c.name));
        assert_eq!(notices, c.notices, "{}", c.name);
        let got = serialize(&cal);
        assert_eq!(
            String::from_utf8_lossy(&got),
            String::from_utf8_lossy(&want),
            "{}",
            c.name
        );
        assert_eq!(got, want, "{}", c.name);

        let raw = read_back(&got, c.file);
        assert_eq!(raw.blocked, None, "{}", c.name);
        (c.check)(&raw);
        let shown = published(c.file, &got, c.uid);
        assert_eq!(shown.blocked, None, "{}", c.name);
        (c.check)(&shown);
    }
}

#[test]
fn refused_edits_preserve_the_input() {
    let refused: Vec<(&str, &str, Vec<Change>)> = vec![
        (
            "start after due",
            "work/sub-dated.ics",
            vec![Change::Start(date(2027, 3, 15))],
        ),
        (
            "due before start",
            "work/sub-dated.ics",
            vec![Change::Due(date(2027, 2, 1))],
        ),
        (
            "alert without due",
            "work/sub-undated.ics",
            vec![Change::Alert(AlertOffset::new(30))],
        ),
        (
            "repeat without due",
            "work/sub-undated.ics",
            vec![Change::Repeat(Some(RepeatSpec {
                rule: monthly(),
                from_completion: false,
            }))],
        ),
        (
            "a due in a spring-forward gap, zoned",
            "home/zoned.ics",
            vec![Change::Due(Some(Due::Time(
                day(2027, 3, 28).and_hms_opt(2, 30, 0).unwrap(),
            )))],
        ),
        (
            "a due in a spring-forward gap, UTC",
            "home/utc.ics",
            vec![Change::Due(Some(Due::Time(
                day(2027, 3, 28).and_hms_opt(2, 30, 0).unwrap(),
            )))],
        ),
        (
            "a late refusal undoes the earlier changes",
            "work/sub-undated.ics",
            vec![
                Change::Summary("Never written".into()),
                Change::Due(date(2027, 3, 20)),
                Change::Start(date(2027, 3, 25)),
            ],
        ),
    ];
    for (name, file, changes) in refused {
        let input = read(file);
        let mut cal = parse(&input).unwrap();
        assert!(
            apply_changes(&mut cal, &changes, now(), TZ).is_err(),
            "{name}"
        );
        assert_eq!(serialize(&cal), input, "{name}");
    }
}
