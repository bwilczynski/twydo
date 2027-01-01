//! Families in the flat views: what `Enter` says when nothing nests, and the parent a row names.

use std::fs;

use chrono::{DateTime, Duration, Utc};
use chrono_tz::Tz;
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use tdo::app::{App, Mode, Outcome, Pane};
use tdo::ui::draw;
use twydo_core::config::{Config, StorageFormat};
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
    let recent = || ("recent", "p", done(1));
    let old = || ("old", "p", done(60));
    let flat = || [View::Today, NEXT_7_DAYS];
    let tree = || [View::All, View::List("home".into())];
    for (views, tasks, why) in [
        (flat(), vec![parent(), dated()], OWN_ROWS),
        (flat(), vec![parent(), old()], LEFT_OUT),
        (flat(), vec![parent(), dated(), old()], SOME_OF_BOTH),
        (tree(), vec![parent(), recent()], OWN_ROWS),
        (tree(), vec![parent(), old()], LEFT_OUT),
        (tree(), vec![parent(), recent(), old()], SOME_OF_BOTH),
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
