//! Families in the flat views: what `Enter` says when nothing nests, the parent a row names, and
//! where the cursor goes when work is closed, and `:view`, which changes the layout. Writes go through a daemon, so dates are real.

mod common;

use std::fs;

use chrono::{DateTime, Duration, Utc};
use chrono_tz::Tz;
use common::WriteDaemon;
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use tdo::app::{App, Mode, Outcome, Pane};
use tdo::ui::draw;
use tdo::write::Request;
use twydo_core::config::{Config, StorageFormat};
use twydo_core::edit::Op;
use twydo_core::filters::Filter;
use twydo_core::store::queue;
use twydo_core::views::{NEXT_7_DAYS, Snapshot, View};

const OWN_ROWS: &str = "its tasks are shown on their own rows in this view";
const LEFT_OUT: &str = "this view leaves out its subtasks";
const SOME_OF_BOTH: &str =
    "some of its subtasks have their own rows; this view leaves out the rest";

fn now() -> DateTime<Tz> {
    Utc::now().with_timezone(&chrono_tz::UTC)
}

fn due(days: i64) -> String {
    let day = now().date_naive() + Duration::days(days);
    format!("DUE;VALUE=DATE:{}\r\n", day.format("%Y%m%d"))
}

fn done(days_ago: i64) -> String {
    let at = now() - Duration::days(days_ago);
    format!(
        "STATUS:COMPLETED\r\nCOMPLETED:{}\r\n",
        at.format("%Y%m%dT%H%M%SZ")
    )
}

struct Env {
    _tmp: tempfile::TempDir,
    cfg: Config,
}

impl Env {
    /// The list `home` with `(uid, parent or "", other lines)`; siblings keep this order.
    fn new(tasks: &[(&str, &str, String)]) -> Env {
        let tmp = tempfile::tempdir().unwrap();
        let mut cfg = Config::with_vdir(tmp.path().join("vdir"));
        cfg.timezone = Some("UTC".into());
        cfg.state_dir = Some(tmp.path().join("state"));
        cfg.storage.format = StorageFormat::New;
        cfg.default_list = Some("home".into());
        fs::create_dir_all(cfg.vdir.join("home")).unwrap();
        let env = Env { _tmp: tmp, cfg };
        for (n, (uid, parent, extra)) in tasks.iter().enumerate() {
            env.write(n, uid, parent, extra);
        }
        env
    }

    fn write(&self, order: usize, uid: &str, parent: &str, extra: &str) {
        let parent = match parent {
            "" => String::new(),
            p => format!("RELATED-TO:{p}\r\nX-TWYDO-ORDER:{order}\r\n"),
        };
        let body = format!(
            "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//twydo test//EN\r\nBEGIN:VTODO\r\n\
             UID:{uid}\r\nSUMMARY:{uid}\r\n{parent}{extra}END:VTODO\r\nEND:VCALENDAR\r\n"
        );
        fs::write(self.cfg.vdir.join(format!("home/{uid}.ics")), body).unwrap();
    }

    fn snapshot(&self) -> Snapshot {
        let vdir = &self.cfg.vdir;
        let report = twydo_core::vdir::load_as(vdir, StorageFormat::New, chrono_tz::UTC).unwrap();
        queue::view(report, self.cfg.clone())
    }

    fn app(&self, view: View, open: &[&str]) -> App {
        let mut a = App::new(self.snapshot(), now());
        a.view = view;
        a.focus = Pane::Tasks;
        for uid in open {
            a.expansion.open(uid);
        }
        a
    }
}

fn press(a: &mut App, keys: &str) -> Outcome {
    let mut last = Outcome::Continue;
    for c in keys.chars() {
        last = a.handle_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
    }
    last
}

fn code(a: &mut App, c: KeyCode) -> Outcome {
    a.handle_key(KeyEvent::new(c, KeyModifiers::NONE))
}

fn uids(a: &App) -> Vec<String> {
    let rows = a.visible_rows();
    let uid = |t: usize| a.snapshot.tasks[t].uid.clone();
    rows.iter().map(|r| uid(r.task)).collect()
}

fn select(a: &mut App, uid: &str) {
    let at = uids(a).iter().position(|u| u == uid);
    a.cursor = at.unwrap_or_else(|| panic!("no row {uid}: {:?}", uids(a)));
}

fn screen(a: &mut App) -> String {
    a.resize(100, 24);
    let mut term = Terminal::new(TestBackend::new(100, 24)).unwrap();
    term.draw(|f| draw(f, a)).unwrap();
    let buf = term.backend().buffer();
    let line = |y| (0..100).map(|x| buf[(x, y)].symbol()).collect::<String>();
    (0..24).map(line).collect::<Vec<_>>().join("\n")
}

// ---------- Enter with nothing to nest ----------

#[test]
fn enter_says_where_the_subtasks_are() {
    let parent = || ("p", "", due(0));
    let dated = || ("dated", "p", due(0));
    let old = || ("old", "p", done(60));
    let flat = || [View::Today, NEXT_7_DAYS];
    let tree = || [View::All, View::List("home".into())];
    for (views, tasks, why) in [
        (flat(), vec![parent(), dated()], OWN_ROWS),
        (flat(), vec![parent(), old()], LEFT_OUT),
        (flat(), vec![parent(), dated(), old()], SOME_OF_BOTH),
        (tree(), vec![parent(), old()], LEFT_OUT),
    ] {
        let env = Env::new(&tasks);
        for view in views {
            let mut a = env.app(view.clone(), &[]);
            select(&mut a, "p");
            let rows = uids(&a);
            assert_eq!(code(&mut a, KeyCode::Enter), Outcome::Continue);
            assert_eq!(a.message.as_deref(), Some(why), "{view:?}");
            assert_eq!((uids(&a), a.mode), (rows, Mode::Normal), "{view:?}");
            assert!(a.expansion.expanded.is_empty());
        }
    }
}

#[test]
fn enter_in_next_7_days_shows_undated_subtasks() {
    let env = Env::new(&[
        ("p", "", due(1)),
        ("one", "p", String::new()),
        ("two", "p", String::new()),
    ]);
    let mut a = env.app(NEXT_7_DAYS, &[]);
    assert_eq!(uids(&a), ["p"]);
    code(&mut a, KeyCode::Enter);
    assert_eq!(
        (uids(&a), a.message.clone()),
        (vec!["p".into(), "one".into(), "two".into()], None)
    );
    // The choice goes with the parent into the other views.
    press(&mut a, "3");
    assert_eq!(uids(&a), ["p", "one", "two"]);
}

#[test]
fn a_closed_parent_in_done_opens_on_its_open_child() {
    let env = Env::new(&[("p", "", done(1)), ("left", "p", String::new())]);
    let mut a = env.app(View::Done, &[]);
    assert_eq!(uids(&a), ["p"]);
    code(&mut a, KeyCode::Enter);
    assert_eq!(uids(&a), ["p", "left"]);
}

#[test]
fn a_subtask_on_its_own_row_in_done_names_its_parent() {
    let env = Env::new(&[("Packing", "", due(3)), ("Socks", "Packing", done(1))]);
    let mut a = env.app(View::Done, &[]);
    assert!(screen(&mut a).contains("Socks  ↳ Packing"));
    press(&mut a, "/sock");
    code(&mut a, KeyCode::Enter);
    assert!(screen(&mut a).contains("Socks  ↳ Packing"));
}

#[test]
fn a_saved_filter_shows_old_closed_work_only_where_it_matches() {
    let mut env = Env::new(&[
        ("parent", "", due(0)),
        ("step", "parent", String::new()),
        ("old", "parent", done(30)),
    ]);
    let filter = |name: &str, query: &str| twydo_core::filters::Filter {
        name: name.into(),
        query: query.into(),
    };
    env.cfg.filters.list = vec![filter("Week", "is:open due:<7d"), filter("Old", "old")];
    let week = View::Filter("Week".into());
    let mut a = env.app(View::Today, &[]);
    a.focus = Pane::Sidebar;
    let go = |a: &mut App, to: &View| {
        let at = |a: &App| a.sidebar_items().iter().position(|v| v == to).unwrap();
        while a.sidebar_cursor != at(a) {
            let down = a.sidebar_cursor < at(a);
            press(a, if down { "j" } else { "k" });
        }
        assert_eq!(a.view, *to);
    };
    go(&mut a, &week);
    assert_eq!(uids(&a), ["parent"]);
    code(&mut a, KeyCode::Tab);
    code(&mut a, KeyCode::Enter);
    assert_eq!(uids(&a), ["parent", "step"]);
    a.focus = Pane::Sidebar;
    go(&mut a, &View::Filter("Old".into()));
    assert_eq!(uids(&a), ["old"]);
    assert!(screen(&mut a).contains("old  ↳ parent"));
    // Coming back, the family is collapsed again.
    go(&mut a, &week);
    assert_eq!(uids(&a), ["parent"]);
}

// ---------- the cursor after closing work ----------

fn written(a: &App, outcome: Outcome) -> Request {
    match outcome {
        Outcome::Write(request) => request,
        o => panic!("nothing written: {o:?} {:?}", a.message),
    }
}

/// Write what the key asked for and reload, as the loop does.
fn save(env: &Env, a: &mut App, outcome: Outcome) {
    let request = written(a, outcome);
    let daemon = WriteDaemon::start(env.cfg.clone());
    let result = daemon.run(&request);
    assert!(result.is_ok(), "{result:?}");
    common::answer_with(a, daemon.snapshot(), result);
}

/// The rows by title, which a copy of a repeating task keeps.
fn titles(a: &App) -> Vec<String> {
    let rows = a.visible_rows();
    let title = |t: usize| a.snapshot.tasks[t].summary.clone();
    rows.iter().map(|r| title(r.task)).collect()
}

fn selected(a: &App) -> &str {
    &a.snapshot.tasks[a.selected().expect("a selected task")].uid
}

/// A parent due today with open steps, and a task after it.
fn steps() -> Env {
    Env::new(&[
        ("before", "", due(-1)),
        ("p", "", due(0)),
        ("one", "p", String::new()),
        ("two", "p", String::new()),
        ("zebra", "", due(0)),
    ])
}

#[test]
fn closing_a_step_that_stays_in_sight_goes_on_with_the_next_one() {
    for (keys, view) in [("x", NEXT_7_DAYS), ("X", NEXT_7_DAYS), ("x", View::Today)] {
        let env = steps();
        let mut a = env.app(view, &["p"]);
        let rows = ["before", "p", "one", "two", "zebra"];
        assert_eq!(uids(&a), rows);
        for (step, next) in [("one", "two"), ("two", "zebra")] {
            select(&mut a, step);
            let write = press(&mut a, keys);
            save(&env, &mut a, write);
            assert_eq!(
                (uids(&a), selected(&a)),
                (rows.map(String::from).to_vec(), next)
            );
        }
        // Nothing open below: the nearest one above, past the closed steps.
        let write = press(&mut a, keys);
        save(&env, &mut a, write);
        assert_eq!(selected(&a), "p", "{keys}");
    }
}

#[test]
fn a_closed_subtask_that_moves_up_under_its_parent_keeps_the_next_task_selected() {
    for (keys, filter) in [("x", ""), ("X", ""), ("x", "a"), ("X", "a")] {
        let env = Env::new(&[
            ("a-parent", "", due(0)),
            ("a-plain", "", due(0)),
            ("b-bag", "a-parent", due(1)),
            ("c-mail", "", due(1)),
            ("d-last", "", due(2)),
        ]);
        let mut a = env.app(NEXT_7_DAYS, &["a-parent"]);
        if !filter.is_empty() {
            press(&mut a, "/");
            press(&mut a, filter);
            code(&mut a, KeyCode::Enter);
        }
        let rows = ["a-parent", "a-plain", "b-bag", "c-mail", "d-last"];
        assert_eq!(uids(&a), rows);
        select(&mut a, "b-bag");
        let write = press(&mut a, keys);
        save(&env, &mut a, write);
        let rows = ["a-parent", "b-bag", "a-plain", "c-mail", "d-last"];
        assert_eq!(uids(&a), rows, "{keys} {filter:?}");
        assert_eq!(selected(&a), "c-mail", "{keys} {filter:?}");
        select(&mut a, "d-last");
        let write = press(&mut a, keys);
        save(&env, &mut a, write);
        assert_eq!(selected(&a), "c-mail", "{keys} {filter:?}");
    }
}

#[test]
fn the_copy_of_a_repeating_subtask_does_not_take_the_cursor() {
    for (keys, filter) in [("x", ""), ("X", ""), ("x", "a"), ("X", "a")] {
        let env = Env::new(&[
            ("a-parent", "", due(0)),
            ("b-water", "a-parent", due(1) + "RRULE:FREQ=DAILY\r\n"),
            ("c-mail", "", due(1)),
            ("d-last", "", due(6)),
        ]);
        let mut a = env.app(NEXT_7_DAYS, &["a-parent"]);
        if !filter.is_empty() {
            press(&mut a, "/");
            press(&mut a, filter);
            code(&mut a, KeyCode::Enter);
        }
        select(&mut a, "b-water");
        let write = press(&mut a, keys);
        save(&env, &mut a, write);
        let rows = ["a-parent", "b-water", "c-mail", "b-water", "d-last"];
        assert_eq!(titles(&a), rows, "{keys} {filter:?}");
        assert_eq!(a.visible_rows()[1].depth, 1, "its copy");
        assert_eq!(selected(&a), "c-mail", "{keys} {filter:?}");
    }
}

#[test]
fn a_closed_step_stays_in_its_place_in_every_view() {
    for view in [NEXT_7_DAYS, View::All, View::List("home".into())] {
        for (keys, mark) in [("x", '✓'), ("X", '✗')] {
            let env = steps();
            let mut a = env.app(view.clone(), &["p"]);
            let rows = uids(&a);
            select(&mut a, "one");
            let write = press(&mut a, keys);
            save(&env, &mut a, write);
            assert_eq!(uids(&a), rows, "{view:?} {keys}");
            assert_eq!(selected(&a), "two", "{view:?} {keys}");
            assert!(screen(&mut a).contains(&format!("{mark} one")));
        }
    }
}

#[test]
fn a_reopened_family_opens_for_the_selected_subtask() {
    for view in [View::All, View::List("home".into())] {
        let env = Env::new(&[
            ("p", "", done(31)),
            ("step", "p", done(1)),
            ("other", "", due(0)),
        ]);
        let mut a = env.app(view, &[]);
        assert_eq!(uids(&a), ["other", "step"]);
        select(&mut a, "step");
        env.write(0, "p", "", "");
        env.write(1, "step", "p", "");
        a.reload(env.snapshot());
        assert_eq!(uids(&a), ["other", "p", "step"]);
        assert_eq!(selected(&a), "step");
    }
}

#[test]
fn a_new_subtask_is_saved_below_the_copy_of_one_that_left() {
    for keys in ["o", "O", "a"] {
        let env = Env::new(&[("p", "", due(0)), ("one", "p", String::new())]);
        env.write(3, "copy", "p", &(done(0) + "X-TWYDO-COPY-OF:gone\r\n"));
        let mut a = env.app(View::All, &["p"]);
        select(&mut a, "copy");
        press(&mut a, &format!("{keys}New"));
        let write = code(&mut a, KeyCode::Enter);
        save(&env, &mut a, write);
        code(&mut a, KeyCode::Esc);
        assert_eq!(titles(&a), ["p", "one", "copy", "New"], "{keys}");
    }
}

#[test]
fn moving_and_adding_pass_over_the_copies_of_a_repeating_subtask() {
    let copy = || done(0) + "X-TWYDO-COPY-OF:b\r\n";
    for view in [NEXT_7_DAYS, View::All] {
        let env = Env::new(&[
            ("p", "", due(0)),
            ("a", "p", String::new()),
            ("a-copy", "p", copy()),
            ("b", "p", String::new()),
        ]);
        let mut a = env.app(view, &["p"]);
        assert_eq!(uids(&a), ["p", "a", "a-copy", "b"]);
        for (uid, k, anchor) in [("a", "J", "b"), ("b", "K", "a")] {
            select(&mut a, uid);
            let outcome = press(&mut a, k);
            let Request::Apply(Op::Reorder { anchor: to, .. }) = written(&a, outcome) else {
                panic!("no move")
            };
            assert_eq!(to, anchor);
            a.write_finished(Err("not sent".into()));
        }
        // Beside a copy a new subtask goes to the end, as with `a`.
        select(&mut a, "a-copy");
        press(&mut a, "oNew");
        let write = code(&mut a, KeyCode::Enter);
        save(&env, &mut a, write);
        code(&mut a, KeyCode::Esc);
        assert_eq!(titles(&a), ["p", "a", "a-copy", "b", "New"]);
    }
}

#[test]
fn a_snapshot_from_before_the_write_leaves_the_cursor_on_its_task() {
    let env = steps();
    let mut a = env.app(NEXT_7_DAYS, &["p"]);
    select(&mut a, "one");
    let request = press(&mut a, "x");
    let request = written(&a, request);
    // Another change is published first.
    env.write(9, "early", "", &due(-2));
    a.reload(env.snapshot());
    assert_eq!((uids(&a)[0].as_str(), selected(&a)), ("early", "one"));
    let daemon = WriteDaemon::start(env.cfg.clone());
    let result = daemon.run(&request);
    common::answer_with(&mut a, daemon.snapshot(), result);
    assert_eq!(selected(&a), "two");
}

/// `x` on `one` of [`steps`], not answered yet.
fn closing_one(env: &Env) -> (App, Request) {
    let mut a = env.app(NEXT_7_DAYS, &["p"]);
    select(&mut a, "one");
    let outcome = press(&mut a, "x");
    let request = written(&a, outcome);
    (a, request)
}

/// The answer to a write that waits as the item `id`.
fn waits(a: &mut App, id: &str) {
    let answer = tdo::app::Written {
        queued: Some(id.into()),
        ..Default::default()
    };
    a.write_answered(Ok("Done".into()), answer);
}

#[test]
fn another_change_of_the_task_does_not_take_the_cursor_from_it() {
    // The change of another device comes first and the write is refused as out of date.
    let env = steps();
    let (mut a, _) = closing_one(&env);
    env.write(2, "one", "p", "DESCRIPTION:Changed\r\n");
    a.reload(env.snapshot());
    assert_eq!(selected(&a), "one");
    a.write_refused();
    a.write_finished(Err("changed meanwhile".into()));
    a.reload(env.snapshot());
    assert_eq!(selected(&a), "one");

    // An edit of this session that waited until now, on a repeating task.
    let env = Env::new(&[
        ("one", "", due(0) + "RRULE:FREQ=DAILY\r\n"),
        ("two", "", due(0)),
    ]);
    let (mut a, request) = {
        let mut a = env.app(NEXT_7_DAYS, &[]);
        a.reload(env.snapshot().with_pending(["one".to_string()].into()));
        select(&mut a, "one");
        let outcome = press(&mut a, "x");
        let request = written(&a, outcome);
        (a, request)
    };
    a.reload(env.snapshot());
    assert_eq!(selected(&a), "one");
    save(&env, &mut a, Outcome::Write(request));
    assert_eq!(selected(&a), "two");
}

#[test]
fn a_key_before_the_row_shows_closed_leaves_the_cursor_to_go_on() {
    let env = steps();
    let (mut a, _) = closing_one(&env);
    waits(&mut a, "item-1");
    let outcome = press(&mut a, "]");
    written(&a, outcome);
    a.write_refused();
    a.write_finished(Err("changed meanwhile".into()));
    env.write(2, "one", "p", &done(0));
    a.reload(env.snapshot());
    assert_eq!(selected(&a), "two");
}

#[test]
fn a_queued_write_that_is_refused_brings_the_cursor_back() {
    for (refused_first, key_between, back) in [
        (true, false, "one"),
        (false, false, "one"),
        (true, true, "two"),
        (false, true, "two"),
    ] {
        let env = steps();
        let (mut a, _) = closing_one(&env);
        env.write(2, "one", "p", &done(0));
        a.reload(env.snapshot());
        waits(&mut a, "item-1");
        assert_eq!(selected(&a), "two");
        if key_between {
            // As the loop does for every key.
            a.stop_following();
        }
        a.writes_refused(&["another"]);
        if refused_first {
            a.writes_refused(&["item-1"]);
            assert_eq!(selected(&a), "two", "still shown as closed");
        }
        env.write(2, "one", "p", "DESCRIPTION:Changed\r\n");
        a.reload(env.snapshot());
        if !refused_first {
            a.writes_refused(&["item-1"]);
        }
        assert_eq!(selected(&a), back, "{refused_first} {key_between}");
    }
}

/// A repeating `water`, in its first occurrence or a later one.
fn water(days: i64, stamp: &str) -> String {
    let stamp = match stamp {
        "" => String::new(),
        s => format!("X-TWYDO-OCCURRENCE:{s}\r\n"),
    };
    due(days) + "RRULE:FREQ=DAILY\r\n" + &stamp
}

#[test]
fn a_refused_second_write_leaves_the_cursor_where_the_first_one_put_it() {
    let env = Env::new(&[("water", "", water(0, "")), ("next", "", due(1))]);
    let mut a = env.app(NEXT_7_DAYS, &[]);
    for (keys, id) in [("x", "item-1"), ("X", "item-2")] {
        let outcome = press(&mut a, keys);
        written(&a, outcome);
        waits(&mut a, id);
    }
    env.write(0, "water", "", &water(1, "second"));
    a.reload(env.snapshot());
    assert_eq!(selected(&a), "next");
    a.writes_refused(&["item-2"]);
    assert_eq!(selected(&a), "next", "the first write stands");
    env.write(0, "water", "", &water(0, ""));
    a.reload(env.snapshot());
    a.writes_refused(&["item-1"]);
    assert_eq!(selected(&a), "water", "neither does");
}

#[test]
fn the_copy_of_an_earlier_occurrence_does_not_take_the_cursor() {
    let env = Env::new(&[("water", "", water(0, "second")), ("next", "", due(1))]);
    let mut a = env.app(NEXT_7_DAYS, &[]);
    let outcome = press(&mut a, "x");
    written(&a, outcome);
    env.write(1, "copy", "", &(done(1) + "X-TWYDO-COPY-OF:water\r\n"));
    a.reload(env.snapshot());
    assert_eq!(selected(&a), "water");
    env.write(0, "water", "", &water(1, "third"));
    a.reload(env.snapshot());
    assert_eq!(selected(&a), "next");
}

#[test]
fn a_refused_repeat_that_had_left_the_view_gets_the_cursor_back() {
    for refused_first in [true, false] {
        let env = Env::new(&[("b-water", "", water(6, "")), ("c-mail", "", due(6))]);
        let mut a = env.app(NEXT_7_DAYS, &[]);
        select(&mut a, "b-water");
        let outcome = press(&mut a, "x");
        written(&a, outcome);
        waits(&mut a, "item-1");
        env.write(0, "b-water", "", &water(7, "second"));
        a.reload(env.snapshot());
        assert_eq!(uids(&a), ["c-mail"]);
        if refused_first {
            a.writes_refused(&["item-1"]);
        }
        env.write(0, "b-water", "", &water(6, ""));
        a.reload(env.snapshot());
        if !refused_first {
            a.writes_refused(&["item-1"]);
        }
        assert_eq!(selected(&a), "b-water", "{refused_first}");
    }
}

#[test]
fn the_next_task_is_found_in_a_renamed_file() {
    let env = steps();
    let (mut a, _) = closing_one(&env);
    env.write(2, "one", "p", &done(0));
    let home = env.cfg.vdir.join("home");
    fs::rename(home.join("two.ics"), home.join("renamed.ics")).unwrap();
    a.reload(env.snapshot());
    assert_eq!(selected(&a), "two");
}

#[test]
fn a_refused_write_keeps_the_selection() {
    let env = steps();
    let mut a = env.app(NEXT_7_DAYS, &["p"]);
    select(&mut a, "one");
    let request = press(&mut a, "x");
    written(&a, request);
    a.write_refused();
    env.write(9, "early", "", &due(-2));
    a.reload(env.snapshot());
    assert_eq!(selected(&a), "one");
}

// ---------- :view ----------

const TREE_ONE: &str = "tree · 1 matching subtask under a collapsed parent";

fn week() -> Env {
    Env::new(&[
        ("release", "", due(1)),
        ("notes", "release", String::new()),
        ("publish", "release", due(2)),
        ("zoo", "", due(3)),
    ])
}

fn command(a: &mut App, line: &str) {
    press(a, ":");
    press(a, line);
    code(a, KeyCode::Enter);
}

fn filtered(a: &mut App, text: &str) {
    press(a, "/");
    press(a, text);
    code(a, KeyCode::Enter);
}

fn said(a: &App) -> &str {
    a.message.as_deref().unwrap_or_default()
}

fn ctrl_o(a: &mut App) {
    a.handle_key(KeyEvent::new(KeyCode::Char('o'), KeyModifiers::CONTROL));
}

#[test]
fn view_switches_one_view_until_the_app_ends() {
    let env = week();
    let mut a = env.app(NEXT_7_DAYS, &[]);
    assert_eq!(uids(&a), ["release", "publish", "zoo"]);
    command(&mut a, "view tree");
    assert_eq!(uids(&a), ["release", "zoo"]);
    assert_eq!(said(&a), TREE_ONE);
    assert!(screen(&mut a).contains("Next 7 Days · tree"));
    // The undated step is still there to be reached.
    select(&mut a, "release");
    code(&mut a, KeyCode::Enter);
    assert_eq!(uids(&a), ["release", "notes", "publish", "zoo"]);
    code(&mut a, KeyCode::Enter);

    press(&mut a, "1");
    assert_eq!(a.view, View::Today);
    let title = screen(&mut a);
    let title = title.lines().find(|l| l.contains("Today · ")).unwrap();
    assert!(!title.contains("· tree"), "{title}");
    press(&mut a, "2");
    assert_eq!(uids(&a), ["release", "zoo"]);
    a.reload(env.snapshot());
    assert_eq!(uids(&a), ["release", "zoo"]);

    command(&mut a, "view toggle");
    assert_eq!(said(&a), "flat layout");
    assert_eq!(uids(&a), ["release", "publish", "zoo"]);
    assert!(!screen(&mut a).contains("Next 7 Days · flat"));
    command(&mut a, "view toggle");
    command(&mut a, "view reset");
    assert_eq!(said(&a), "built-in layout: flat");
    assert_eq!(uids(&a), ["release", "publish", "zoo"]);

    assert_eq!(uids(&env.app(NEXT_7_DAYS, &[])).len(), 3);
}

#[test]
fn a_list_can_be_flat_and_reset_counts_what_goes_beneath_again() {
    let env = Env::new(&[
        ("p", "", due(1)),
        ("open", "p", due(2)),
        ("closed", "p", done(1)),
    ]);
    let home = View::List("home".into());
    let mut a = env.app(home, &[]);
    command(&mut a, "view flat");
    assert_eq!(uids(&a), ["p", "open", "closed"]);
    let drawn = screen(&mut a);
    assert!(drawn.contains("· flat") && drawn.contains("↳ p"), "{drawn}");
    command(&mut a, "view reset");
    let said_reset = "built-in layout: tree · 2 matching subtasks under collapsed parents";
    assert_eq!(said(&a), said_reset);
    assert_eq!(uids(&a), ["p"]);
    press(&mut a, "3");
    assert_eq!((&a.view, uids(&a)), (&View::All, vec!["p".to_string()]));
}

#[test]
fn view_without_a_known_word_shows_the_usage() {
    let env = week();
    let mut a = env.app(NEXT_7_DAYS, &[]);
    for line in ["view", "view save", "view tree now"] {
        command(&mut a, line);
        assert_eq!(said(&a), "usage: :view <tree|flat|toggle|reset>", "{line}");
        assert_eq!(uids(&a).len(), 3);
    }
}

#[test]
fn a_switch_opens_and_closes_no_parent_and_keeps_the_cursor() {
    let env = week();
    // Collapsed: the cursor goes to the parent.
    let mut a = env.app(NEXT_7_DAYS, &[]);
    select(&mut a, "publish");
    command(&mut a, "view tree");
    assert_eq!(selected(&a), "release");
    assert!(a.expansion.expanded.is_empty());
    // Expanded: it stays, and nothing is hidden.
    let mut a = env.app(NEXT_7_DAYS, &["release"]);
    select(&mut a, "publish");
    command(&mut a, "view tree");
    assert_eq!(selected(&a), "publish");
    assert_eq!(said(&a), "tree layout");
    assert!(a.expansion.is_open("release"));
    command(&mut a, "view flat");
    assert_eq!(selected(&a), "publish");
    assert!(a.expansion.is_open("release"));
}

#[test]
fn clearing_a_filter_after_a_switch_goes_to_the_collapsed_parent() {
    let env = week();
    for text in ["publish", "nothing"] {
        let mut a = env.app(NEXT_7_DAYS, &[]);
        select(&mut a, "publish");
        filtered(&mut a, text);
        command(&mut a, "view tree");
        assert_eq!(said(&a), "tree layout", "{text}");
        code(&mut a, KeyCode::Esc);
        if a.active_filter().is_some() {
            code(&mut a, KeyCode::Esc);
        }
        assert_eq!(a.active_filter(), None);
        assert_eq!(uids(&a), ["release", "zoo"]);
        assert_eq!(selected(&a), "release", "{text}");
    }
}

#[test]
fn following_to_a_list_opens_a_parent_only_when_the_task_is_beneath_it() {
    let env = week();
    let home = View::List("home".into());
    for (layout, opens) in [("view flat", false), ("view tree", true)] {
        let mut a = env.app(home.clone(), &[]);
        command(&mut a, layout);
        press(&mut a, "2");
        a.focus = Pane::Tasks;
        select(&mut a, "publish");
        press(&mut a, "gf");
        assert_eq!(a.view, home);
        assert_eq!(selected(&a), "publish", "{layout}");
        assert_eq!(a.expansion.is_open("release"), opens, "{layout}");
        ctrl_o(&mut a);
        assert_eq!(a.view, NEXT_7_DAYS);
        assert_eq!(selected(&a), "publish");
        assert!(!a.expansion.is_open("release"));
    }
}

#[test]
fn going_back_to_a_view_that_became_a_tree_selects_the_collapsed_parent() {
    let env = week();
    let mut a = env.app(NEXT_7_DAYS, &[]);
    select(&mut a, "publish");
    press(&mut a, "gf");
    let list = a.view.clone();
    press(&mut a, "2");
    command(&mut a, "view tree");
    a.view = list;
    ctrl_o(&mut a);
    assert_eq!(a.view, NEXT_7_DAYS);
    assert_eq!(selected(&a), "release");
}

#[test]
fn a_reopened_family_opens_in_the_tree_of_a_filter_and_not_in_a_flat_list() {
    const TAG: &str = "CATEGORIES:x\r\n";
    // The parent gets the tag only as it is reopened, so a filter has the subtask alone before.
    let env = || {
        Env::new(&[
            ("p", "", done(31)),
            ("step", "p", format!("{TAG}{}", done(1))),
            ("other", "", format!("{TAG}{}", due(0))),
        ])
    };
    let reopen = |env: &Env, a: &mut App| {
        select(a, "step");
        env.write(0, "p", "", TAG);
        env.write(1, "step", "p", TAG);
        a.reload(env.snapshot());
        assert_eq!(selected(a), "step", "{:?}", uids(a));
    };

    let mut e = env();
    let all = Filter {
        name: "F".into(),
        query: "tag:x".into(),
    };
    e.cfg.filters.list = vec![all];
    let mut a = App::new(e.snapshot(), now());
    a.view = View::Filter("F".into());
    a.focus = Pane::Tasks;
    command(&mut a, "view tree");
    reopen(&e, &mut a);
    assert_eq!(uids(&a), ["other", "p", "step"]);
    assert!(a.expansion.expanded.is_empty());

    let e = env();
    let mut a = e.app(View::List("home".into()), &[]);
    command(&mut a, "view flat");
    reopen(&e, &mut a);
    assert!(a.expansion.expanded.is_empty());
}

#[test]
fn an_open_subtask_stays_selected_when_only_its_parent_is_reopened() {
    let env = Env::new(&[
        ("p", "", format!("{}{}", due(3), done(1))),
        ("step", "p", due(0)),
        ("other", "", due(1)),
    ]);
    let mut a = env.app(NEXT_7_DAYS, &[]);
    command(&mut a, "view tree");
    assert_eq!(uids(&a), ["step", "other"]);
    select(&mut a, "step");
    env.write(0, "p", "", &due(3));
    a.reload(env.snapshot());
    assert_eq!(uids(&a), ["other", "p", "step"]);
    assert_eq!(selected(&a), "step");
}

#[test]
fn a_subtask_that_leaves_a_tree_does_not_open_its_closed_parent() {
    let closed = || format!("{}{}", due(0), done(1));
    let env = Env::new(&[("p", "", closed()), ("step", "p", due(0))]);
    let mut a = env.app(View::Search, &[]);
    press(&mut a, "f");
    press(&mut a, "due:today");
    code(&mut a, KeyCode::Enter);
    command(&mut a, "view tree");
    assert_eq!(uids(&a), ["step", "p"]);
    select(&mut a, "step");
    env.write(1, "step", "p", &due(1));
    a.reload(env.snapshot());
    assert_eq!(uids(&a), ["p"]);
    assert!(a.query.expansion.expanded.is_empty());
}
