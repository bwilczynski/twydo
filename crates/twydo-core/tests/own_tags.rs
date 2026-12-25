//! Tags in `CATEGORIES` (tags design, sections 3, 4 and 6).

mod common;

use std::fs;

use chrono::{DateTime, TimeZone, Utc};
use chrono_tz::Tz;
use common::own::OwnEnv;
use common::store::Store;
use twydo_core::config::StorageFormat;
use twydo_core::conflicts::{TagDiff, tag_differences, tags_of};
use twydo_core::edit::own::{apply_changes, new_task};
use twydo_core::edit::{Change, NewTask, Op, has_effect};
use twydo_core::form::Form;
use twydo_core::ical::{self, Calendar};
use twydo_core::model::Task;
use twydo_core::model::tags::{
    MAX_TAG, MAX_TAGS, check_tag, read_tags, same_tag, segments, shown, typed_name,
};
use twydo_core::store::WriteError;
use twydo_core::store::fsio::VdirLock;
use twydo_core::store::journal::Journal;
use twydo_core::store::queue::Queue;
use twydo_core::vdir::load_as;

/// Loads one task with these extra lines in its VTODO.
fn load(lines: &[&str]) -> Task {
    let dir = tempfile::tempdir().unwrap();
    let list = dir.path().join("work");
    fs::create_dir(&list).unwrap();
    let ics = [
        "BEGIN:VCALENDAR",
        "VERSION:2.0",
        "BEGIN:VTODO",
        "UID:t",
        "SUMMARY:Synthetic task",
    ]
    .iter()
    .chain(lines)
    .chain(&["END:VTODO", "END:VCALENDAR", ""])
    .copied()
    .collect::<Vec<_>>()
    .join("\r\n");
    fs::write(list.join("t.ics"), ics).unwrap();
    let mut report = load_as(dir.path(), StorageFormat::New, Tz::Europe__Warsaw).unwrap();
    assert!(report.errors.is_empty(), "{:?}", report.errors);
    assert_eq!(report.tasks.len(), 1);
    report.tasks.remove(0)
}

#[test]
fn several_lines_are_one_list() {
    let task = load(&[
        "CATEGORIES:invoice, travel ,,   ",
        "PRIORITY:1",
        "CATEGORIES;LANGUAGE=en:home",
    ]);
    assert_eq!(task.tags, ["invoice", "travel", "home"]);
    assert!(load(&[]).tags.is_empty());
    assert!(load(&["CATEGORIES:"]).tags.is_empty());
}

#[test]
fn escaped_comma_is_part_of_a_tag() {
    assert_eq!(segments(r"a\,b,c"), [r"a\,b", "c"]);
    let task = load(&[r"CATEGORIES:paid\, not filed,semi\;colon"]);
    assert_eq!(task.tags, ["paid, not filed", "semi;colon"]);
}

#[test]
fn comma_after_an_escaped_backslash_separates() {
    assert_eq!(segments(r"a\\,b"), [r"a\\", "b"]);
    assert_eq!(segments("a\\"), ["a\\"]);
    let task = load(&[r"CATEGORIES:a\\,b"]);
    assert_eq!(task.tags, [r"a\", "b"]);
}

#[test]
fn case_duplicates_show_the_first() {
    let task = load(&[
        "CATEGORIES:Invoice,zażółć",
        "CATEGORIES:INVOICE, invoice ,ZAŻÓŁĆ,zazolc",
    ]);
    assert_eq!(task.tags, ["Invoice", "zażółć", "zazolc"]);
    assert!(same_tag(" Invoice ", "invoice"));
    assert!(!same_tag("zażółć", "zazolc"));
}

#[test]
fn folded_non_latin_tag() {
    let task = load(&["CATEGORIES:пок", " упки,買い", "\t物"]);
    assert_eq!(task.tags, ["покупки", "買い物"]);
}

#[test]
fn long_and_many_tags_are_read() {
    let long = "x".repeat(MAX_TAG + 1);
    let many: Vec<String> = (0..=MAX_TAGS).map(|i| format!("t{i}")).collect();
    let line = format!("CATEGORIES:{long},#hash,{}", many.join(","));
    let task = load(&[&line]);
    assert_eq!(task.tags.len(), MAX_TAGS + 3);
    assert_eq!(task.tags[0], long);
    assert_eq!(task.tags[1], "#hash");
}

#[test]
fn alarm_categories_are_not_tags() {
    let task = load(&[
        "CATEGORIES:mine",
        "BEGIN:VALARM",
        "ACTION:DISPLAY",
        "TRIGGER;VALUE=DATE-TIME:20261201T080000Z",
        "CATEGORIES:theirs",
        "END:VALARM",
    ]);
    assert_eq!(task.tags, ["mine"]);
}

#[test]
fn shown_quotes_when_needed() {
    assert_eq!(shown("invoice"), "#invoice");
    assert_eq!(shown("a:b"), "#a:b");
    assert_eq!(shown("a(b)c"), "#a(b)c");
    assert_eq!(shown("5\"pipe"), "#5\"pipe");
    assert_eq!(shown("pay later"), "#\"pay later\"");
    assert_eq!(shown("(maybe"), "#\"(maybe\"");
    assert_eq!(shown("maybe)"), "#\"maybe)\"");
    assert_eq!(shown("two\nlines\tof"), "#\"two lines of\"");
    // Inside quotes the search reads `\"` as a quote and `\\` as a backslash.
    assert_eq!(shown("\"best\""), r#"#"\"best\"""#);
    assert_eq!(shown(r"a \ b"), r#"#"a \\ b""#);
}

#[test]
fn a_typed_name_may_be_as_the_list_shows_it() {
    for tag in ["invoice", "pay later", "\"best\"", r"a \ b", "(maybe"] {
        assert_eq!(typed_name(&shown(tag)), tag);
    }
    assert_eq!(typed_name(" #invoice "), "invoice");
    assert_eq!(typed_name("#\" pay later \""), "pay later");
    // Without the `#`, quotes are part of the name, and so is one quote alone.
    assert_eq!(typed_name("\"pay later\""), "\"pay later\"");
    assert_eq!(typed_name("#\""), "\"");
    assert_eq!(typed_name("#\"pay"), "\"pay");
}

#[test]
fn a_new_tag_is_checked() {
    assert_eq!(check_tag("  pay later "), Ok("pay later".to_string()));
    assert_eq!(check_tag(&"ż".repeat(MAX_TAG)), Ok("ż".repeat(MAX_TAG)));
    assert_eq!(check_tag("a#b"), Ok("a#b".to_string()));
    let why = |name: &str| check_tag(name).unwrap_err();
    assert_eq!(why("   "), "a tag needs a name");
    assert_eq!(
        why(&"x".repeat(MAX_TAG + 1)),
        "a tag has at most 30 characters"
    );
    assert_eq!(why("a,b"), "a tag cannot hold a comma");
    assert_eq!(why("a\u{7}b"), "a tag cannot hold control characters");
    assert_eq!(why(" #invoice"), "a tag cannot start with #");
}

#[test]
fn tags_are_left_out_of_json_when_there_are_none() {
    let mut task = load(&["CATEGORIES:invoice"]);
    assert_eq!(serde_json::to_value(&task).unwrap()["tags"][0], "invoice");
    task.tags.clear();
    let json = serde_json::to_value(&task).unwrap();
    assert!(json.get("tags").is_none());
    assert_eq!(serde_json::from_value::<Task>(json).unwrap(), task);
}

// Writing (design sections 3 and 4).

fn now() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2027, 1, 12, 8, 0, 0).unwrap()
}

fn at(minutes: i64) -> DateTime<Utc> {
    now() + chrono::Duration::minutes(minutes)
}

fn add(name: &str) -> Change {
    Change::AddTag { name: name.into() }
}

fn remove(name: &str) -> Change {
    Change::RemoveTag { name: name.into() }
}

/// A resource `uid` with these lines in its VTODO.
fn resource(uid: &str, lines: &[&str]) -> String {
    let head = [
        "BEGIN:VCALENDAR".to_string(),
        "VERSION:2.0".to_string(),
        "BEGIN:VTODO".to_string(),
        format!("UID:{uid}"),
        format!("SUMMARY:{uid}"),
    ];
    head.iter()
        .map(String::as_str)
        .chain(lines.iter().copied())
        .chain(["END:VTODO", "END:VCALENDAR", ""])
        .collect::<Vec<_>>()
        .join("\r\n")
}

fn calendar(lines: &[&str]) -> Calendar {
    ical::parse(resource("t", lines).as_bytes()).unwrap()
}

fn text(cal: &Calendar) -> String {
    String::from_utf8(ical::serialize(cal)).unwrap()
}

fn apply(cal: &mut Calendar, changes: &[Change]) -> Result<(), String> {
    apply_changes(cal, changes, now(), Tz::Europe__Warsaw)
        .map(drop)
        .map_err(|e| e.to_string())
}

/// The VTODO lines after `UID` and `SUMMARY`, without the two that every edit stamps.
fn edited(lines: &[&str], changes: &[Change]) -> Vec<String> {
    let mut cal = calendar(lines);
    apply(&mut cal, changes).unwrap();
    let all: Vec<String> = text(&cal)
        .lines()
        .filter(|l| !l.starts_with("DTSTAMP") && !l.starts_with("LAST-MODIFIED"))
        .map(str::to_string)
        .collect();
    all[5..all.len() - 2].to_vec()
}

/// The refusal, after checking that not a byte changed.
fn refused(lines: &[&str], changes: &[Change]) -> String {
    let mut cal = calendar(lines);
    let was = text(&cal);
    let why = apply(&mut cal, changes).expect_err("refused");
    assert_eq!(text(&cal), was);
    why
}

#[test]
fn add_goes_to_a_plain_line() {
    let lines = [
        "CATEGORIES;LANGUAGE=en:home",
        "CATEGORIES:invoice",
        "CATEGORIES:travel",
    ];
    assert_eq!(
        edited(&lines, &[add(" paid; twice "), add("Invoice")]),
        [
            "CATEGORIES;LANGUAGE=en:home",
            r"CATEGORIES:invoice,paid\; twice",
            "CATEGORIES:travel",
        ]
    );
    assert_eq!(edited(&["CATEGORIES:"], &[add("a")]), ["CATEGORIES:a"]);
    assert_eq!(edited(&["CATEGORIES:  "], &[add("a")]), ["CATEGORIES:  ,a"]);
    assert_eq!(
        edited(&["PRIORITY:1"], &[add("a"), add("b"), add("A")]),
        ["PRIORITY:1", "CATEGORIES:a,b"]
    );
    // A backslash at the end of a line must not swallow the comma.
    assert_eq!(
        edited(&[r"CATEGORIES:odd\"], &[add("a")]),
        [r"CATEGORIES:odd\", "CATEGORIES:a"]
    );
}

#[test]
fn add_leaves_a_language_line_alone() {
    let lines = [
        "CATEGORIES;LANGUAGE=en:home",
        "CATEGORIES;LANGUAGE=pl:dom",
        "PRIORITY:1",
    ];
    assert_eq!(
        edited(&lines, &[add("paid")]),
        [
            "CATEGORIES;LANGUAGE=en:home",
            "CATEGORIES;LANGUAGE=pl:dom",
            "CATEGORIES:paid",
            "PRIORITY:1",
        ]
    );
}

#[test]
fn remove_takes_every_spelling() {
    let lines = [
        "CATEGORIES:Paid,home",
        "CATEGORIES;LANGUAGE=en: PAID ,travel,paid",
    ];
    assert_eq!(
        edited(&lines, &[remove("paid")]),
        ["CATEGORIES:home", "CATEGORIES;LANGUAGE=en:travel"]
    );
    // Any tag can be removed, also one that could not be added.
    let long = "x".repeat(MAX_TAG + 10);
    let line = format!(r"CATEGORIES:#hash,a\,b,{long},kept");
    let changes = [remove("#hash"), remove("a,b"), remove(&long)];
    assert_eq!(edited(&[&line], &changes), ["CATEGORIES:kept"]);
}

#[test]
fn remove_keeps_other_raw_values() {
    let lines = [r"CATEGORIES;LANGUAGE=en: a\;b ,paid,,c\Nd,  "];
    assert_eq!(
        edited(&lines, &[remove("paid")]),
        [r"CATEGORIES;LANGUAGE=en: a\;b ,,c\Nd,  "]
    );
    let blank = ["CATEGORIES:, ,"];
    assert_eq!(edited(&blank, &[remove("")]), blank);
}

#[test]
fn emptied_line_goes() {
    let lines = [
        "CATEGORIES:paid, ,",
        "PRIORITY:1",
        "CATEGORIES;LANGUAGE=en:Paid",
        "CATEGORIES:",
    ];
    assert_eq!(
        edited(&lines, &[remove("paid")]),
        ["PRIORITY:1", "CATEGORIES:"]
    );
}

#[test]
fn other_lines_keep_their_bytes() {
    let lines = [
        "CATEGORIES:paid,home",
        "X-OTHER;X-A=\"b\":folded ",
        " value",
        "categories;LANGUAGE=en:tr",
        " avel",
        "BEGIN:VALARM",
        "ACTION:DISPLAY",
        "CATEGORIES:paid",
        "END:VALARM",
    ];
    let mut want = lines.map(str::to_string).to_vec();
    want[0] = "CATEGORIES:home".into();
    assert_eq!(edited(&lines, &[remove("paid")]), want);
}

#[test]
fn mixed_line_endings_stay() {
    let ics = "BEGIN:VCALENDAR\r\nVERSION:2.0\nBEGIN:VTODO\r\nUID:t\nSUMMARY:t\r\n\
               CATEGORIES;LANGUAGE=en:home\nPRIORITY:1\r\nCATEGORIES:a,b\nDESCRIPTION:d\n\
               END:VTODO\r\nEND:VCALENDAR\n";
    let mut cal = ical::parse(ics.as_bytes()).unwrap();
    apply(&mut cal, &[remove("a")]).unwrap();
    let out = text(&cal);
    for kept in [
        "BEGIN:VCALENDAR\r\nVERSION:2.0\nBEGIN:VTODO\r\nUID:t\nSUMMARY:t\r\n",
        "CATEGORIES;LANGUAGE=en:home\nPRIORITY:1\r\nCATEGORIES:b",
        "DESCRIPTION:d\n",
        "END:VTODO\r\nEND:VCALENDAR\n",
    ] {
        assert!(out.contains(kept), "{kept:?} in {out:?}");
    }
}

#[test]
fn a_new_task_takes_tags() {
    let task = NewTask {
        tags: vec![" paid ".into(), "home".into(), "PAID".into()],
        ..NewTask::plain("work", "Synthetic task")
    };
    let (cal, _) = new_task(&task, "t", None, now(), Tz::Europe__Warsaw).unwrap();
    assert!(text(&cal).contains("\r\nCATEGORIES:paid,home\r\n"));
    let bad = NewTask {
        tags: vec!["a,b".into()],
        ..task
    };
    let why = new_task(&bad, "t", None, now(), Tz::Europe__Warsaw).unwrap_err();
    assert_eq!(why.to_string(), "a tag cannot hold a comma");
    let plain = serde_json::to_value(NewTask::plain("work", "x")).unwrap();
    assert!(plain.get("tags").is_none());
    assert!(
        serde_json::from_value::<NewTask>(plain)
            .unwrap()
            .tags
            .is_empty()
    );
}

// Rules (design section 4).

fn many(n: usize) -> String {
    let tags: Vec<String> = (0..n).map(|i| format!("t{i}")).collect();
    format!("CATEGORIES:{}", tags.join(","))
}

/// The tags after `changes`.
fn tags_after(lines: &[&str], changes: &[Change]) -> Vec<String> {
    let mut cal = calendar(lines);
    apply(&mut cal, changes).unwrap();
    read_tags(cal.root.children_named("VTODO").next().unwrap())
}

#[test]
fn limits_count_only_additions() {
    let line = many(MAX_TAGS + 5);
    let lines = [line.as_str()];
    assert_eq!(tags_after(&lines, &[add("T1")]).len(), MAX_TAGS + 5);
    assert_eq!(tags_after(&lines, &[remove("t0")]).len(), MAX_TAGS + 4);
    let same = [remove("t0"), add("t1")];
    assert_eq!(tags_after(&lines, &same).len(), MAX_TAGS + 4);
    assert_eq!(
        refused(&lines, &[add("more")]),
        "a task has at most 20 tags"
    );
    // A tag already there is not checked as a new one.
    let odd = ["CATEGORIES:#hash"];
    assert_eq!(edited(&odd, &[add("#HASH")]), odd);
    assert_eq!(refused(&odd, &[add("#new")]), "a tag cannot start with #");
}

#[test]
fn replacing_at_the_limit_works() {
    let line = many(MAX_TAGS);
    let tags = tags_after(&[&line], &[add("new"), remove("t0")]);
    assert_eq!(tags.len(), MAX_TAGS);
    assert_eq!((tags[0].as_str(), tags[19].as_str()), ("t1", "new"));
    refused(&[&line], &[add("new")]);
    // Each spelling counts once.
    let first = many(MAX_TAGS - 1);
    let twice = [first.as_str(), "CATEGORIES:T0,T1"];
    assert_eq!(tags_after(&twice, &[add("new")]).len(), MAX_TAGS);
}

#[test]
fn add_and_remove_of_one_tag_is_refused() {
    let want = "\"Paid\" is both added and removed";
    for lines in [&["CATEGORIES:paid"][..], &[][..]] {
        assert_eq!(refused(lines, &[add("Paid"), remove("paid")]), want);
        assert_eq!(refused(lines, &[remove("paid"), add("Paid")]), want);
    }
}

#[test]
fn failed_batch_changes_nothing() {
    let lines = ["CATEGORIES:paid"];
    let title = Change::Summary("Other".into());
    refused(&lines, &[title, remove("paid"), add("ok"), add("a,b")]);
}

#[test]
fn only_a_change_of_the_set_has_an_effect() {
    let tags = vec!["Paid".to_string()];
    assert!(!has_effect(&tags, &[]));
    assert!(!has_effect(&tags, &[add(" paid "), remove("other")]));
    assert!(has_effect(&tags, &[add("other")]));
    assert!(has_effect(&tags, &[remove("PAID")]));
    assert!(has_effect(
        &tags,
        &[add("paid"), Change::Summary("x".into())]
    ));
}

fn env(tasks: &[(&str, &[&str])]) -> OwnEnv {
    let files: Vec<(&str, String)> = tasks
        .iter()
        .map(|(uid, lines)| (*uid, resource(uid, lines)))
        .collect();
    let mut files: Vec<(&str, &str, &str)> = files
        .iter()
        .map(|(uid, text)| ("work", *uid, text.as_str()))
        .collect();
    let other = resource("elsewhere", &[]);
    files.push(("home", "elsewhere", &other));
    OwnEnv::from_files(&files)
}

fn run(env: &OwnEnv, store: &mut Store, op: &Op, minutes: i64) {
    store
        .apply(&env.snap(), op, at(minutes))
        .unwrap_or_else(|e| panic!("{op:?}: {e:?}"));
}

fn all(env: &OwnEnv) -> Vec<(String, String)> {
    env.files()
        .into_iter()
        .map(|f| (f.clone(), env.file(&f)))
        .collect()
}

fn edit(uid: &str, changes: Vec<Change>) -> Op {
    Op::Edit {
        uid: uid.into(),
        changes,
    }
}

fn save(uid: &str, changes: Vec<Change>, to: Option<&str>) -> Op {
    Op::Save {
        uid: uid.into(),
        changes,
        to: to.map(str::to_string),
    }
}

#[test]
fn no_effect_leaves_journal_queue_and_undo_alone() {
    let env = env(&[("t", &["CATEGORIES:paid"])]);
    let mut store = env.store();
    let was = all(&env);
    let same = || vec![add("Paid"), remove("open")];
    for op in [edit("t", same()), save("t", same(), None)] {
        let held = VdirLock::exclusive(&env.state).unwrap();
        let queued = store.submit(&env.snap(), &op, "t", "op", now());
        drop(held);
        let applied = store.apply(&env.snap(), &op, now());
        for why in [queued.unwrap_err(), applied.unwrap_err()] {
            assert!(matches!(why, WriteError::Edit(_)), "{why:?}");
            assert_eq!(why.to_string(), "no changes");
        }
    }
    assert_eq!(all(&env), was);
    assert!(
        Journal::open(&env.state)
            .unwrap()
            .list()
            .unwrap()
            .is_empty()
    );
    assert!(Queue::open(&env.state).unwrap().is_empty().unwrap());
    assert!(matches!(
        store.undo_last(now()),
        Err(WriteError::NothingToUndo)
    ));
    // Another change in the same operation is written.
    let changes = vec![add("paid"), Change::Summary("Renamed".into())];
    run(&env, &mut store, &edit("t", changes), 1);
    let file = env.file("work/t.ics");
    assert!(file.contains("SUMMARY:Renamed") && file.contains("CATEGORIES:paid\r\n"));
}

#[test]
fn a_save_with_a_move_and_a_bad_tag_changes_nothing() {
    let env = env(&[("t", &["CATEGORIES:paid"])]);
    let mut store = env.store();
    let was = all(&env);
    let op = save("t", vec![add("a,b")], Some("home"));
    let why = store.apply(&env.snap(), &op, at(1)).unwrap_err();
    assert!(why.to_string().contains("comma"), "{why}");
    assert_eq!(all(&env), was);
}

#[test]
fn move_with_a_tag_already_there_still_moves() {
    let env = env(&[("t", &["CATEGORIES:paid"])]);
    let mut store = env.store();
    let op = save("t", vec![add("PAID"), remove("open")], Some("home"));
    run(&env, &mut store, &op, 1);
    assert!(!env.exists("work/t.ics"));
    let moved: Vec<Task> = env
        .snap()
        .tasks
        .iter()
        .filter(|t| t.summary == "t")
        .cloned()
        .collect();
    assert_eq!(moved.len(), 1);
    assert_eq!(moved[0].collection, "home");
    assert_eq!(moved[0].tags, ["paid"]);
}

// Life cycle.

/// Every task's title and tags, sorted.
fn tagged(env: &OwnEnv) -> Vec<(String, bool, Vec<String>)> {
    let mut out: Vec<_> = env
        .snap()
        .tasks
        .iter()
        .filter(|t| t.summary != "elsewhere")
        .map(|t| {
            let open = t.completed.is_none();
            (t.summary.clone(), open, t.tags.clone())
        })
        .collect();
    out.sort();
    out
}

fn row(summary: &str, open: bool, tags: &[&str]) -> (String, bool, Vec<String>) {
    let tags = tags.iter().map(|t| t.to_string()).collect();
    (summary.to_string(), open, tags)
}

const MONTHLY: [&str; 2] = ["DUE;VALUE=DATE:20270105", "RRULE:FREQ=MONTHLY;BYMONTHDAY=5"];

#[test]
fn completing_keeps_tags_on_copy_and_next() {
    let lines = [MONTHLY[0], MONTHLY[1], "CATEGORIES:paid"];
    let env = env(&[("p", &lines)]);
    let mut store = env.store();
    run(&env, &mut store, &Op::Complete { uid: "p".into() }, 1);
    assert_eq!(
        tagged(&env),
        [row("p", false, &["paid"]), row("p", true, &["paid"])]
    );
    // A later edit is of the live task only.
    run(&env, &mut store, &edit("p", vec![remove("paid")]), 2);
    assert_eq!(
        tagged(&env),
        [row("p", false, &["paid"]), row("p", true, &[])]
    );
}

#[test]
fn family_members_keep_their_own_tags() {
    let head = [MONTHLY[0], MONTHLY[1], "CATEGORIES:head"];
    let member = ["RELATED-TO;RELTYPE=PARENT:p", "CATEGORIES:member"];
    let env = env(&[("p", &head), ("m", &member)]);
    let mut store = env.store();
    run(&env, &mut store, &Op::Complete { uid: "p".into() }, 1);
    assert_eq!(
        tagged(&env),
        [
            row("m", false, &["member"]),
            row("m", true, &["member"]),
            row("p", false, &["head"]),
            row("p", true, &["head"]),
        ]
    );
    let mut child = NewTask::plain("work", "child");
    child.parent = Some("p".into());
    run(&env, &mut store, &Op::Create(child), 2);
    assert!(tagged(&env).contains(&row("child", true, &[])));
}

#[test]
fn reopen_undo_and_move_keep_tags() {
    let env = env(&[("t", &["CATEGORIES;LANGUAGE=en:paid"])]);
    let mut store = env.store();
    let line = "CATEGORIES;LANGUAGE=en:paid\r\n";
    run(&env, &mut store, &Op::Complete { uid: "t".into() }, 1);
    run(&env, &mut store, &Op::Reopen { uid: "t".into() }, 2);
    assert!(env.file("work/t.ics").contains(line));
    let was = all(&env);
    run(&env, &mut store, &edit("t", vec![remove("paid")]), 3);
    assert!(env.task("t").tags.is_empty());
    store.undo_last(at(4)).unwrap();
    assert_eq!(all(&env), was);
    let op = Op::Move {
        uid: "t".into(),
        to: "home".into(),
    };
    run(&env, &mut store, &op, 5);
    let moved = all(&env)
        .into_iter()
        .find(|(_, text)| text.contains("SUMMARY:t\r\n"))
        .unwrap();
    assert!(moved.0.starts_with("home/") && moved.1.contains(line));
}

/// An `.ics` text of one task with these extra lines in its VTODO.
fn conflict_version(lines: &[&str]) -> String {
    ["BEGIN:VCALENDAR", "VERSION:2.0", "BEGIN:VTODO", "UID:t"]
        .iter()
        .chain(lines)
        .chain(&["END:VTODO", "END:VCALENDAR", ""])
        .copied()
        .collect::<Vec<_>>()
        .join("\r\n")
}

fn names(names: &[&str]) -> Vec<String> {
    names.iter().map(|n| n.to_string()).collect()
}

#[test]
fn each_side_lists_only_its_own_tags_in_file_order() {
    let local = conflict_version(&["CATEGORIES:Zeta,Home,Pay Later", "CATEGORIES:alpha"]);
    let remote = conflict_version(&["CATEGORIES:home,Work"]);
    assert_eq!(
        tag_differences(&local, &remote),
        Some(TagDiff {
            local: names(&["Zeta", "Pay Later", "alpha"]),
            remote: names(&["Work"]),
        })
    );
}

#[test]
fn same_tags_in_other_case_do_not_differ() {
    let local = conflict_version(&["CATEGORIES:Home,invoice"]);
    let remote = conflict_version(&["CATEGORIES:Invoice", "CATEGORIES: HOME "]);
    assert_eq!(tag_differences(&local, &remote), None);
    assert_eq!(
        tag_differences(&conflict_version(&[]), &conflict_version(&[])),
        None
    );
}

#[test]
fn an_unreadable_version_has_no_tag_difference() {
    let readable = conflict_version(&["CATEGORIES:home"]);
    for unreadable in [
        "not a calendar",
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nEND:VCALENDAR\r\n",
    ] {
        assert_eq!(tag_differences(unreadable, &readable), None, "{unreadable}");
        assert_eq!(tag_differences(&readable, unreadable), None, "{unreadable}");
        assert_eq!(tags_of(unreadable), None, "{unreadable}");
    }
}

#[test]
fn a_rebase_keeps_the_typing_when_the_saved_tags_did_not_change() {
    let task = load(&["CATEGORIES:home,work"]);
    let other_order = load(&["CATEGORIES:work,home"]);
    let open = |t: &Task| Form::open(t, false, Tz::Europe__Warsaw);
    let mut here = open(&task);
    for typed in ["home, work, ", "home, work, invo", "Home,work", "home,"] {
        here.tags.text = typed.into();
        for saved in [&task, &other_order] {
            let (card, _) = here.rebase(open(saved));
            assert_eq!(card.tags.text, typed);
        }
    }
}

#[test]
fn the_card_reads_a_quoted_tag() {
    let task = load(&["CATEGORIES:pay later"]);
    let mut card = Form::open(&task, false, Tz::Europe__Warsaw);
    let changes = |card: &Form| card.tags.changes().unwrap();
    card.tags.text = r##"#"pay later""##.into();
    assert_eq!(changes(&card), []);
    card.tags.text = r##"#"a \"b\"", #"pay later""##.into();
    assert_eq!(changes(&card), [add(r#"a "b""#)]);
    card.tags.text = String::new();
    assert_eq!(changes(&card), [remove("pay later")]);
    // A comma separates names, quoted or not.
    card.tags.text = r##"pay later, #"c,d""##.into();
    assert_eq!(changes(&card), [add("\"c"), add("d\"")]);
}
