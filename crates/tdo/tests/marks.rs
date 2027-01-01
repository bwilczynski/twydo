//! Marked tasks against an in-process daemon: marking, the keys that are refused, moving and
//! tagging several tasks, and what becomes of the marks. Content is synthetic.

mod common;

use std::fs;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use chrono_tz::Tz;
use common::{TestEnv, link_to};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
use tdo::app::{App, Outcome, Pane, PickerTarget, Written};
use tdo::term::{Session, first_app, step};
use tdo::write::Request;
use twydo_core::edit::{BulkChange, Op};
use twydo_core::views::View;
use twydo_daemon::protocol::methods::BasedOn;
use twydo_daemon::server::DaemonHandle;
use twydo_daemon::server::lane::LongKind;

const BOUND: Duration = Duration::from_secs(20);
const CHANGED: &str = "the view changed; check the selection and try again";
const REFUSED: &str = "not for marked tasks · Esc clear";

fn now() -> DateTime<Tz> {
    Utc::now().with_timezone(&chrono_tz::UTC)
}

fn under(parent: &str) -> String {
    format!("RELATED-TO;RELTYPE=PARENT:{parent}\r\n")
}

/// Two parents make a task read-only.
fn locked() -> String {
    under("x") + &under("y")
}

fn ics(uid: &str, title: &str, extra: &str) -> String {
    format!(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//synthetic//EN\r\nBEGIN:VTODO\r\nUID:{uid}\r\n\
         SUMMARY:{title}\r\n{extra}END:VTODO\r\nEND:VCALENDAR\r\n"
    )
}

/// The TUI on a daemon with the lists `inbox` and `travel`.
struct Tui {
    app: App,
    session: Session,
    daemon: Rc<DaemonHandle>,
    env: TestEnv,
}

impl Tui {
    /// `tasks`: list, UID, title and further lines.
    fn new(tasks: &[(&str, &str, &str, String)]) -> Tui {
        Tui::with_config("timezone = \"UTC\"\n", tasks)
    }

    fn with_config(config: &str, tasks: &[(&str, &str, &str, String)]) -> Tui {
        // Before the tables of the file.
        let env = TestEnv::new("");
        let text = fs::read_to_string(env.config_path()).unwrap();
        fs::write(env.config_path(), format!("{config}{text}")).unwrap();
        for (list, name) in [("inbox", "Inbox"), ("travel", "Travel")] {
            fs::create_dir_all(env.vdir().join(list)).unwrap();
            fs::write(env.vdir().join(list).join("displayname"), name).unwrap();
        }
        for (list, uid, title, extra) in tasks {
            let file = env.vdir().join(format!("{list}/{uid}.ics"));
            fs::write(file, ics(uid, title, extra)).unwrap();
        }
        let daemon = env.in_process_daemon(None);
        let link = link_to(env.socket(), env.instance());
        let mut app = first_app(&link, None, BOUND);
        app.resize(120, 30);
        app.focus = Pane::Tasks;
        let session = Session::new(link, &app);
        let mut t = Tui {
            app,
            session,
            daemon: Rc::new(daemon),
            env,
        };
        t.idle();
        t
    }

    fn event(&mut self, code: KeyCode, with: KeyModifiers) {
        let k = Event::Key(KeyEvent::new(code, with));
        step(&mut self.app, &mut self.session, Some(k), now());
    }

    fn keys(&mut self, keys: &str) {
        for c in keys.chars() {
            self.event(KeyCode::Char(c), KeyModifiers::NONE);
        }
    }

    fn code(&mut self, code: KeyCode) {
        self.event(code, KeyModifiers::NONE);
    }

    fn idle(&mut self) {
        step(&mut self.app, &mut self.session, None, now());
    }

    fn until(&mut self, what: &str, done: impl Fn(&App) -> bool) {
        let end = Instant::now() + BOUND;
        while !done(&self.app) {
            assert!(Instant::now() < end, "never: {what}; {:?}", self.said());
            self.idle();
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// Waits until the link has what `change` makes the daemon publish, unseen by the app.
    fn unseen(&mut self, change: impl FnOnce(&Tui)) {
        let before = self.session.link().based_on().unwrap().revision;
        change(self);
        let newer = |b: BasedOn| b.revision > before;
        let end = Instant::now() + BOUND;
        while !self.session.link().based_on().is_some_and(newer) {
            assert!(Instant::now() < end, "no new snapshot");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn file(&self, name: &str) -> PathBuf {
        self.env.vdir().join(name)
    }

    fn said(&self) -> &str {
        self.app.message.as_deref().unwrap_or_default()
    }

    fn selected(&self) -> &str {
        let i = self.app.selected().expect("a selected task");
        &self.app.snapshot.tasks[i].summary
    }

    fn select(&mut self, title: &str) {
        let at = self.titles().iter().position(|t| t == title);
        self.app.cursor = at.unwrap_or_else(|| panic!("no {title}: {:?}", self.titles()));
    }

    fn titles(&self) -> Vec<String> {
        let rows = self.app.visible_rows();
        let title = |i: usize| self.app.snapshot.tasks[i].summary.clone();
        rows.iter().map(|r| title(r.task)).collect()
    }

    fn line(&mut self, width: u16) -> String {
        self.screen(width, 30).lines().last().unwrap().to_string()
    }

    fn screen(&mut self, width: u16, height: u16) -> String {
        self.app.resize(width, height);
        let mut term = Terminal::new(TestBackend::new(width, height)).unwrap();
        term.draw(|f| tdo::ui::draw(f, &self.app)).unwrap();
        let buf = term.backend().buffer();
        let row = |y| (0..width).map(|x| buf[(x, y)].symbol()).collect::<String>();
        (0..height).map(row).collect::<Vec<_>>().join("\n")
    }
}

type Tasks = Vec<(&'static str, &'static str, &'static str, String)>;

fn plain() -> String {
    String::new()
}

/// In the inbox Alpha, Bravo, Charlie, and Trip with the subtask Pack; Delta in travel.
fn tasks() -> Tasks {
    vec![
        ("inbox", "a", "Alpha", plain()),
        ("inbox", "b", "Bravo", plain()),
        ("inbox", "c", "Charlie", plain()),
        ("inbox", "p", "Trip", plain()),
        ("inbox", "s", "Pack", under("p")),
        ("travel", "d", "Delta", plain()),
    ]
}

impl Tui {
    /// The TUI on the list `inbox`.
    fn inbox(tasks: &Tasks) -> Tui {
        let mut t = Tui::new(tasks);
        t.go("inbox");
        t
    }

    fn go(&mut self, list: &str) {
        self.app.focus = Pane::Sidebar;
        let of_list = |v: &View| matches!(v, View::List(id) if id == list);
        let at = self.app.sidebar_items().iter().position(of_list).unwrap();
        self.app.sidebar_cursor = at;
        self.code(KeyCode::Enter);
        assert_eq!(self.app.focus, Pane::Tasks);
    }

    fn mark(&mut self, titles: &[&str]) {
        for title in titles {
            self.select(title);
            self.keys(" ");
        }
    }

    fn all(&mut self) {
        self.event(KeyCode::Char('a'), KeyModifiers::CONTROL);
    }

    fn redo(&mut self) {
        self.event(KeyCode::Char('r'), KeyModifiers::CONTROL);
    }

    fn marked(&self) -> Vec<String> {
        let title = |i: usize| self.app.snapshot.tasks[i].summary.clone();
        let mut out: Vec<String> = self.app.marked().into_iter().map(title).collect();
        out.sort();
        out
    }

    fn task(&self, title: &str) -> &twydo_core::model::Task {
        let mut found = self
            .app
            .snapshot
            .tasks
            .iter()
            .filter(|t| t.summary == title);
        found.next().unwrap_or_else(|| panic!("no {title}"))
    }

    fn list_of(&self, title: &str) -> &str {
        &self.task(title).collection
    }

    /// Choose the picker's entry `label`.
    fn choose(&mut self, label: &str) {
        let at = self.targets().iter().position(|l| l.trim() == label);
        let p = self.app.picker.as_mut().expect("the picker");
        p.cursor = at.unwrap_or_else(|| panic!("no {label}"));
        self.code(KeyCode::Enter);
    }

    fn targets(&self) -> Vec<String> {
        let p = self.app.picker.as_ref().expect("the picker");
        let label = |t: &PickerTarget| t.label(&self.app.snapshot).trim().to_string();
        p.targets.iter().map(label).collect()
    }

    fn title(&mut self, width: u16) -> String {
        self.screen(width, 30).lines().next().unwrap().to_string()
    }

    fn message(&self) -> Option<&str> {
        self.app.message.as_deref()
    }

    /// Every file, to see that nothing was written.
    fn files(&self) -> Vec<(PathBuf, String)> {
        let mut out = Vec::new();
        for list in ["inbox", "travel"] {
            for f in fs::read_dir(self.file(list)).unwrap() {
                let f = f.unwrap().path();
                out.push((f.clone(), fs::read_to_string(f).unwrap()));
            }
        }
        out.sort();
        out
    }
}

#[test]
fn space_marks_and_moves_down_and_never_writes() {
    let mut t = Tui::inbox(&tasks());
    let before = t.files();
    t.select("Alpha");
    t.keys("  ");
    assert_eq!(t.marked(), ["Alpha", "Bravo"]);
    assert_eq!(t.selected(), "Charlie");
    t.keys("k ");
    assert_eq!(t.marked(), ["Alpha"]);
    // It answers no question about open subtasks, but drops it and marks.
    t.code(KeyCode::Esc);
    t.select("Trip");
    t.keys("x");
    assert!(t.said().contains("open subtask"), "{}", t.said());
    t.keys(" ");
    assert_eq!((t.message(), t.marked()), (None, vec!["Trip".to_string()]));
    assert_eq!(t.files(), before);
}

#[test]
fn space_and_ctrl_a_do_nothing_outside_the_tasks_pane() {
    let mut t = Tui::inbox(&tasks());
    for pane in [Pane::Details, Pane::Sidebar] {
        t.app.focus = pane;
        t.keys(" ");
        t.all();
        assert!(t.marked().is_empty(), "{pane:?}");
    }
}

#[test]
fn ctrl_a_adds_the_open_tasks_with_a_row() {
    let mut set = tasks();
    set.push(("inbox", "done", "Old", "STATUS:COMPLETED\r\n".into()));
    let mut t = Tui::inbox(&set);
    if t.titles().contains(&"Pack".to_string()) {
        t.select("Trip");
        t.code(KeyCode::Enter);
    }
    assert!(!t.titles().contains(&"Pack".to_string()));
    t.all();
    assert_eq!(t.marked(), ["Alpha", "Bravo", "Charlie", "Trip"]);
    t.code(KeyCode::Esc);
    t.code(KeyCode::Esc);
    t.keys("/a");
    t.code(KeyCode::Enter);
    t.all();
    assert_eq!(t.marked(), ["Alpha", "Bravo", "Charlie", "Pack"]);
}

/// The lines of a task closed just now.
fn closed(status: &str) -> String {
    let at = now().format("%Y%m%dT%H%M%SZ");
    format!("STATUS:{status}\r\nCOMPLETED:{at}\r\n")
}

/// The tasks of [`tasks`], with one completed and one cancelled in the inbox.
fn with_closed() -> Tasks {
    let mut set = tasks();
    set.push(("inbox", "done", "Old", closed("COMPLETED")));
    set.push(("inbox", "off", "Off", closed("CANCELLED")));
    set
}

#[test]
fn a_second_ctrl_a_adds_the_closed_tasks() {
    let mut t = Tui::inbox(&with_closed());
    let open = ["Alpha", "Bravo", "Charlie", "Trip"];
    assert_eq!(t.titles().len(), 6, "{:?}", t.titles());
    t.all();
    assert_eq!(t.marked(), open);
    assert_eq!(t.said(), "4 open marked · ^a again adds 2 closed");
    t.all();
    let all = ["Alpha", "Bravo", "Charlie", "Off", "Old", "Trip"];
    assert_eq!(t.marked(), all);
    assert_eq!(t.message(), None, "the old one is no longer true");
    t.all();
    assert_eq!(t.marked(), all, "a further one takes none away");
}

#[test]
fn what_the_next_ctrl_a_adds_is_said_only_while_it_is_true() {
    let offer = "4 open marked · ^a again adds 2 closed";
    let mut t = Tui::inbox(&with_closed());
    t.all();
    t.keys("j");
    assert_eq!(t.said(), offer, "moving changes nothing of it");
    // An open task is unmarked: the next press takes that one.
    t.select("Alpha");
    t.keys(" ");
    assert_eq!(t.message(), None);
    assert!(t.line(120).contains("^a all open"), "{}", t.line(120));
    t.all();
    assert_eq!((t.said(), t.marked().len()), (offer, 4));
    // A filter hides one of the closed ones.
    t.keys("/l");
    t.code(KeyCode::Enter);
    assert_eq!(t.message(), None);
    assert!(t.line(120).contains("^a add closed"), "{}", t.line(120));
    t.code(KeyCode::Esc);
    t.code(KeyCode::Esc);
    // A task that another program adds.
    t.all();
    assert_eq!(t.said(), offer);
    fs::write(t.file("inbox/new.ics"), ics("new", "New", "")).unwrap();
    t.until("the new task", |a| a.snapshot.find("new").is_some());
    assert_eq!(t.message(), None);
}

#[test]
fn a_refusal_takes_the_place_of_what_the_next_ctrl_a_adds() {
    let mut t = Tui::inbox(&with_closed());
    t.go("travel");
    let daemon = Rc::clone(&t.daemon);
    let job = daemon.hold_long(LongKind::Test);
    t.keys("t");
    t.until("the queued due date", |a| {
        a.snapshot
            .tasks
            .iter()
            .any(|t| t.uid == "d" && t.due.is_some())
    });
    fs::write(t.file("travel/d.ics"), ics("d", "Delta too", "")).unwrap();
    t.go("inbox");
    t.all();
    assert_eq!(t.said(), "4 open marked · ^a again adds 2 closed");
    drop(job);
    t.until("the refusal", |a| {
        let m = a.message.as_deref();
        m.is_some_and(|m| m.contains("Not saved"))
    });
    assert!(!t.said().contains("^a"), "{}", t.said());
}

#[test]
fn nothing_is_said_of_ctrl_a_when_no_row_fits() {
    let mut t = Tui::inbox(&with_closed());
    t.all();
    let screen = t.screen(120, 3);
    assert!(!screen.contains("^a"), "{screen}");
    t.all();
    assert_eq!(t.marked().len(), 4);
    t.code(KeyCode::Esc);
    t.screen(120, 30);
    t.mark(&["Alpha"]);
    let screen = t.screen(120, 3);
    assert!(!screen.contains("^a"), "{screen}");
}

#[test]
fn an_open_task_that_cannot_be_told_apart_does_not_keep_the_closed_ones_out() {
    let mut set = with_closed();
    set.push(("inbox", "twin", "Twin", plain()));
    let mut t = Tui::new(&set);
    fs::write(t.file("travel/twin.ics"), ics("twin", "Twin too", "")).unwrap();
    t.until("the twin", |a| {
        a.snapshot.tasks.iter().any(|t| t.summary == "Twin too")
    });
    t.go("inbox");
    t.all();
    let left_out = "1 task left out: UID missing or shared";
    assert_eq!(t.said(), format!("{left_out} · ^a again adds 2 closed"));
    t.all();
    assert_eq!((t.said(), t.marked().len()), (left_out, 6));
}

#[test]
fn ctrl_a_says_nothing_of_closed_tasks_where_there_are_none() {
    let mut t = Tui::inbox(&tasks());
    t.all();
    assert_eq!((t.marked().len(), t.message()), (4, None));
}

#[test]
fn one_ctrl_a_adds_the_closed_tasks_when_no_open_one_is_left() {
    let mut t = Tui::inbox(&with_closed());
    t.mark(&["Alpha", "Bravo", "Charlie", "Trip"]);
    assert!(t.line(120).contains("^a add closed"), "{}", t.line(120));
    t.all();
    assert_eq!(t.marked().len(), 6);
    assert!(!t.line(120).contains("^a"), "{}", t.line(120));
    t.code(KeyCode::Esc);
    // Only closed ones in the view.
    t.keys("flist:inbox is:done");
    t.code(KeyCode::Enter);
    assert_eq!(t.titles(), ["Old"]);
    t.all();
    assert_eq!(t.marked(), ["Old"]);
}

#[test]
fn ctrl_a_adds_only_closed_tasks_that_match_the_filter() {
    let mut t = Tui::inbox(&with_closed());
    t.keys("/l");
    t.code(KeyCode::Enter);
    t.all();
    assert_eq!(t.marked(), ["Alpha", "Charlie"]);
    assert_eq!(t.said(), "2 open marked · ^a again adds 1 closed");
    t.all();
    assert_eq!(t.marked(), ["Alpha", "Charlie", "Old"]);
}

#[test]
fn ctrl_a_leaves_out_closed_tasks_that_cannot_be_told_apart() {
    let mut set = with_closed();
    set.push(("inbox", "twin", "Twin", closed("COMPLETED")));
    set.push(("travel", "twin2", "Twin too", plain()));
    let mut t = Tui::new(&set);
    fs::write(t.file("travel/twin2.ics"), ics("twin", "Twin too", "")).unwrap();
    t.until("the twin", |a| {
        a.snapshot.tasks.iter().filter(|t| t.uid == "twin").count() == 2
    });
    t.go("inbox");
    t.all();
    assert_eq!(t.said(), "4 open marked · ^a again adds 2 closed");
    t.all();
    assert_eq!(t.said(), "1 task left out: UID missing or shared");
    assert_eq!(t.marked().len(), 6);
}

#[test]
fn a_search_moves_a_whole_list_with_its_closed_tasks_in_one_step() {
    let old = "STATUS:COMPLETED\r\nCOMPLETED:20200102T080000Z\r\n";
    let mut set = tasks();
    let rule = "DUE;VALUE=DATE:20300101\r\nRRULE:FREQ=WEEKLY\r\n";
    set.push(("inbox", "r", "Water", rule.into()));
    let copy = format!("{old}X-TWYDO-COPY-OF:r\r\n");
    set.push(("inbox", "rc", "Watered", copy));
    set.push(("inbox", "old", "Old", old.into()));
    let mut t = Tui::inbox(&set);
    assert!(!t.titles().contains(&"Old".to_string()), "closed long ago");
    let before = t.files();
    t.keys("flist:inbox");
    t.code(KeyCode::Enter);
    t.all();
    t.all();
    for title in ["Old", "Watered", "Water", "Trip", "Alpha"] {
        assert!(t.marked().contains(&title.to_string()), "{title}");
    }
    t.keys("m");
    t.choose("Travel");
    assert!(t.said().starts_with("moved "), "{}", t.said());
    assert_eq!(
        fs::read_dir(t.file("inbox"))
            .unwrap()
            .filter(|f| {
                f.as_ref()
                    .unwrap()
                    .path()
                    .extension()
                    .is_some_and(|e| e == "ics")
            })
            .count(),
        0
    );
    let series = t.task("Water").uid.clone();
    assert_ne!(series, "r");
    assert_eq!(t.task("Watered").copy_of.as_ref(), Some(&series));
    t.keys("u");
    assert!(t.said().starts_with("undone: "), "{}", t.said());
    assert_eq!(t.files(), before);
}

#[test]
fn a_task_that_cannot_be_told_apart_is_not_marked() {
    let mut set = tasks();
    set.push(("inbox", "twin", "Twin", plain()));
    let mut t = Tui::new(&set);
    fs::write(t.file("travel/twin.ics"), ics("twin", "Twin too", "")).unwrap();
    t.until("the twin", |a| {
        a.snapshot.tasks.iter().any(|t| t.summary == "Twin too")
    });
    t.go("inbox");
    t.select("Twin");
    t.keys(" ");
    assert_eq!(
        t.said(),
        "cannot mark \"Twin\": another file has the same UID"
    );
    assert!(t.marked().is_empty());
    t.all();
    assert_eq!(t.said(), "1 task left out: UID missing or shared");
    assert_eq!(
        t.marked().len(),
        t.titles().iter().filter(|x| *x != "Twin").count()
    );
}

#[test]
fn the_dots_the_numbers_and_the_hints_are_there_only_with_marks() {
    let mut t = Tui::inbox(&tasks());
    assert!(!t.screen(120, 30).contains('●'));
    t.mark(&["Alpha", "Charlie"]);
    let screen = t.screen(120, 30);
    assert_eq!(screen.matches('●').count(), 2, "{screen}");
    let row = screen.lines().find(|l| l.contains("Alpha")).unwrap();
    assert!(row.contains("▌● ○ Alpha"), "{row}");
    assert!(
        t.title(120).contains(" Inbox · 2 marked "),
        "{}",
        t.title(120)
    );
    let line = t.line(120);
    assert!(
        line.contains("2 marked   m move  # tags  ^a all open  Esc clear"),
        "{line}"
    );
    t.keys("/alp");
    t.code(KeyCode::Enter);
    let title = t.title(120);
    assert!(
        title.contains(" Inbox · /alp · 2 marked · 1 hidden "),
        "{title}"
    );
    // The numbers stay whole.
    let title = t.title(60);
    assert!(title.contains("· 2 marked · 1 hidden "), "{title}");
    // The first Esc clears the marks, the next one the filter.
    t.code(KeyCode::Esc);
    let title = t.title(120);
    assert!(title.contains(" Inbox · /alp · Esc clear "), "{title}");
    t.code(KeyCode::Esc);
    assert!(!t.title(120).contains("alp"));
}

#[test]
fn keys_for_one_task_are_refused_while_tasks_are_marked() {
    let mut t = Tui::inbox(&tasks());
    let before = t.files();
    t.mark(&["Bravo"]);
    for pane in [Pane::Tasks, Pane::Details] {
        for c in "xXcdtT][}{JK><irADSeFoOa".chars() {
            t.select("Alpha");
            t.app.focus = pane;
            t.keys(&c.to_string());
            assert_eq!(t.said(), REFUSED, "{pane:?} {c}");
            assert!(t.app.form.is_none() && t.app.new_row.is_none(), "{c}");
        }
        t.app.message = None;
        t.code(KeyCode::Enter);
        assert_eq!(t.said(), REFUSED);
        assert!(t.app.form.is_none());
    }
    // A parent still opens and closes.
    t.app.focus = Pane::Tasks;
    t.app.message = None;
    t.select("Trip");
    let rows = t.titles().len();
    t.code(KeyCode::Enter);
    assert_ne!(t.titles().len(), rows);
    assert_eq!((t.message(), t.files()), (None, before));
    // Without marks all is as before.
    t.code(KeyCode::Esc);
    t.select("Alpha");
    t.keys("i");
    assert!(t.app.form.is_some());
}

#[test]
fn marks_go_with_another_view_and_stay_over_a_filter_and_a_query() {
    let mut t = Tui::inbox(&tasks());
    t.mark(&["Alpha"]);
    t.keys("h");
    assert_eq!(t.marked(), ["Alpha"], "the focus alone changes nothing");
    t.keys("j");
    assert!(t.marked().is_empty(), "the sidebar opened another view");
    t.go("inbox");
    t.mark(&["Alpha"]);
    t.keys("3");
    assert!(t.marked().is_empty());

    t.keys("falpha");
    t.code(KeyCode::Enter);
    t.all();
    assert_eq!(t.marked(), ["Alpha"]);
    t.keys("f");
    t.event(KeyCode::Char('u'), KeyModifiers::CONTROL);
    t.keys("bravo");
    t.code(KeyCode::Enter);
    t.all();
    assert_eq!(t.marked(), ["Alpha", "Bravo"]);
    assert!(
        t.title(120).contains("2 marked · 1 hidden"),
        "{}",
        t.title(120)
    );
}

#[test]
fn a_move_its_undo_and_redo_keep_the_marks() {
    let mut t = Tui::inbox(&tasks());
    t.mark(&["Alpha", "Trip"]);
    t.keys("m");
    let screen = t.screen(120, 30);
    assert!(screen.contains(" Move 2 tasks "), "{screen}");
    assert!(
        screen.contains("no parents: \"Trip\" has subtasks"),
        "{screen}"
    );
    assert_eq!(t.targets(), ["Travel"]);
    t.choose("Travel");
    assert_eq!(t.said(), "moved 2 to Travel · u undo");
    for title in ["Alpha", "Trip", "Pack"] {
        assert_eq!(t.list_of(title), "travel");
    }
    assert_eq!(t.marked(), ["Alpha", "Trip"]);
    assert!(
        t.title(120).contains("2 marked · 2 hidden"),
        "{}",
        t.title(120)
    );
    for _ in 0..2 {
        t.keys("u");
        assert_eq!(t.said(), "undone: 2 tasks");
        assert_eq!((t.list_of("Pack"), t.marked().len()), ("inbox", 2));
        t.redo();
        assert_eq!(t.said(), "redone: 2 tasks");
        assert_eq!((t.list_of("Pack"), t.marked().len()), ("travel", 2));
    }
    // They can be acted on although none has a row.
    t.keys("#work");
    t.code(KeyCode::Enter);
    assert_eq!(t.said(), "changed tags on 2 tasks · u undo");
    assert_eq!(t.task("Trip").tags, ["work"]);
    assert!(t.task("Pack").tags.is_empty());
}

#[test]
fn the_cursor_follows_a_task_that_moved_with_its_parent() {
    let mut t = Tui::inbox(&tasks());
    t.keys("3");
    t.mark(&["Trip"]);
    if !t.titles().contains(&"Pack".to_string()) {
        t.select("Trip");
        t.code(KeyCode::Enter);
    }
    t.select("Pack");
    t.keys("m");
    t.choose("Travel");
    assert_eq!((t.list_of("Pack"), t.selected()), ("travel", "Pack"));
    t.keys("u");
    assert_eq!((t.list_of("Pack"), t.selected()), ("inbox", "Pack"));
    t.redo();
    assert_eq!((t.list_of("Pack"), t.selected()), ("travel", "Pack"));
}

#[test]
fn several_tasks_go_under_a_parent_in_the_order_shown() {
    let mut t = Tui::inbox(&tasks());
    t.mark(&["Charlie", "Alpha"]);
    t.keys("m");
    assert_eq!(t.targets(), ["↳ Bravo", "↳ Trip", "Travel"]);
    t.choose("↳ Trip");
    assert_eq!(t.said(), "moved 2 under \"Trip\" · u undo");
    if !t.titles().contains(&"Pack".to_string()) {
        t.select("Trip");
        t.code(KeyCode::Enter);
    }
    assert_eq!(t.titles(), ["Bravo", "Trip", "Pack", "Alpha", "Charlie"]);
    assert_eq!(t.marked(), ["Alpha", "Charlie"]);
    // All are under it now, so it is not offered again; their list takes them out.
    t.keys("m");
    assert_eq!(t.targets(), ["↳ Bravo", "Inbox", "Travel"]);
    t.choose("Inbox");
    assert_eq!(t.said(), "moved 2 to Inbox · u undo");
    assert_eq!(t.task("Alpha").parent, None);
}

#[test]
fn the_picker_says_why_there_are_no_parents() {
    let mut set = tasks();
    set.push(("inbox", "l", "Locked", locked()));
    let done = "STATUS:COMPLETED\r\nCOMPLETED:20991231T090000Z\r\n";
    set.push(("inbox", "o", "Old", done.into()));
    let mut t = Tui::inbox(&set);
    t.keys("3");
    for (titles, why) in [
        (["Alpha", "Delta"], "tasks are in 2 lists"),
        (["Alpha", "Trip"], "\"Trip\" has subtasks"),
        (["Alpha", "Locked"], "\"Locked\" is read-only"),
    ] {
        t.mark(&titles);
        t.keys("m");
        let screen = t.screen(120, 30);
        assert!(screen.contains(&format!("no parents: {why}")), "{screen}");
        assert!(!t.targets().iter().any(|l| l.contains('↳')));
        t.code(KeyCode::Esc);
        t.code(KeyCode::Esc);
        assert!(t.marked().is_empty());
    }
}

#[test]
fn a_new_snapshot_closes_the_picker_and_keeps_the_marks() {
    let mut t = Tui::inbox(&tasks());
    t.mark(&["Alpha", "Bravo"]);
    t.keys("m");
    t.unseen(|t| fs::write(t.file("inbox/n.ics"), ics("n", "New", "")).unwrap());
    t.idle();
    t.code(KeyCode::Enter);
    assert!(t.app.picker.is_none());
    assert_eq!(t.said(), "the tasks changed while choosing; press m again");
    assert_eq!(t.marked(), ["Alpha", "Bravo"]);
}

#[test]
fn a_mark_without_its_task_is_not_counted_and_comes_back_with_it() {
    let mut t = Tui::inbox(&tasks());
    t.mark(&["Alpha", "Bravo"]);
    fs::remove_file(t.file("inbox/a.ics")).unwrap();
    t.until("Alpha goes", |a| a.marked().len() == 1);
    assert!(t.title(120).contains("· 1 marked "), "{}", t.title(120));
    fs::write(t.file("inbox/a.ics"), ics("a", "Alpha", "")).unwrap();
    t.until("Alpha is back", |a| a.marked().len() == 2);
    // Starting again with none in sight forgets the old ones.
    for f in ["a", "b"] {
        fs::remove_file(t.file(&format!("inbox/{f}.ics"))).unwrap();
    }
    t.until("both go", |a| a.marked().is_empty());
    t.mark(&["Charlie"]);
    fs::write(t.file("inbox/a.ics"), ics("a", "Alpha", "")).unwrap();
    t.until("Alpha is back", |a| a.snapshot.find("a").is_some());
    assert_eq!(t.marked(), ["Charlie"]);
}

#[test]
fn a_queued_move_that_is_refused_later_gives_the_marks_back() {
    let mut t = Tui::inbox(&tasks());
    t.mark(&["Alpha", "Bravo"]);
    let daemon = Rc::clone(&t.daemon);
    let job = daemon.hold_long(LongKind::Test);
    t.keys("m");
    t.choose("Travel");
    t.until("the queued rows", |a| {
        let s = &a.snapshot;
        let moved = |t: &twydo_core::model::Task| t.collection == "travel";
        s.tasks.iter().filter(|t| moved(t)).count() == 3
    });
    assert_eq!(t.marked(), ["Alpha", "Bravo"]);
    fs::write(t.file("inbox/b.ics"), ics("b", "Bravo too", "")).unwrap();
    drop(job);
    t.until("the refusal", |a| {
        a.snapshot.find("a").is_some() && a.snapshot.find("b").is_some()
    });
    assert_eq!(t.marked(), ["Alpha", "Bravo too"]);
    t.until("why", |a| {
        a.message
            .as_deref()
            .is_some_and(|m| m.starts_with("Not saved"))
    });
    let why = "Not saved: 2 tasks, nothing was changed: one changed on another device";
    assert_eq!(t.said(), why);
}

/// The next key after a queued bulk edit: its own rows are no news.
#[test]
fn a_queued_move_of_our_own_does_not_drop_the_next_key() {
    let uids = || vec!["a".to_string(), "b".to_string()];
    for op in [
        Op::Bulk {
            uids: uids(),
            change: BulkChange::Under("p".into()),
        },
        Op::Edit {
            uid: "a".into(),
            changes: Vec::new(),
        },
    ] {
        let mut t = Tui::inbox(&tasks());
        t.mark(&["Alpha", "Bravo"]);
        let own = matches!(op, Op::Bulk { .. });
        let revs = |r: &str| ["a", "b"].map(|u| (u.to_string(), r.to_string())).into();
        let base = t.app.snapshot.clone().with_revs(revs("r0"));
        t.app.reload(base.clone());
        let target = t.app.write_target(&Request::Apply(op)).unwrap();
        t.app.write_queued(target);
        let drawn = t.app.drawn();
        let mut shown = base.with_revs(revs("r1"));
        for uid in uids() {
            let i = shown.find(&uid).unwrap();
            shown.tasks[i].parent = Some("p".into());
        }
        t.app
            .reload(shown.with_pending(uids().into_iter().collect()));
        let key = KeyEvent::new(KeyCode::Char('#'), KeyModifiers::NONE);
        assert_eq!(t.app.key_drawn(key, now(), &drawn), Outcome::Continue);
        assert_eq!(t.app.tag_card.is_some(), own);
        assert_eq!(t.said() == CHANGED, !own);
    }
}

#[test]
fn m_and_tags_act_only_on_the_marks_that_were_seen() {
    type Change = fn(&Tui);
    let cases: [(&str, Change, bool); 4] = [
        (
            "one is gone",
            |t| fs::remove_file(t.file("inbox/a.ics")).unwrap(),
            true,
        ),
        (
            "a new subtask",
            |t| fs::write(t.file("inbox/n.ics"), ics("n", "New", &under("a"))).unwrap(),
            true,
        ),
        (
            "one is done",
            |t| {
                fs::write(
                    t.file("inbox/a.ics"),
                    ics("a", "Alpha", "STATUS:COMPLETED\r\n"),
                )
                .unwrap()
            },
            true,
        ),
        (
            "another due",
            |t| {
                let due = "DUE;VALUE=DATE:20991231\r\n";
                fs::write(t.file("inbox/a.ics"), ics("a", "Alpha", due)).unwrap()
            },
            false,
        ),
    ];
    for (what, change, dropped) in cases {
        for key in ["m", "#"] {
            let mut t = Tui::inbox(&tasks());
            t.mark(&["Alpha", "Bravo"]);
            t.select("Charlie");
            t.unseen(change);
            t.keys(key);
            let opened = t.app.picker.is_some() || t.app.tag_card.is_some();
            assert_eq!(opened, !dropped, "{what} {key}: {}", t.said());
            assert_eq!(t.said() == CHANGED, dropped, "{what} {key}");
            assert!(!t.marked().is_empty());
        }
    }
}

#[test]
fn space_marks_only_the_task_that_was_under_the_cursor() {
    let mut t = Tui::inbox(&tasks());
    t.select("Alpha");
    t.unseen(|t| fs::remove_file(t.file("inbox/a.ics")).unwrap());
    t.keys(" ");
    assert_eq!((t.said(), t.marked().len()), (CHANGED, 0));
    // A change of the same task does not matter.
    t.select("Bravo");
    t.unseen(|t| fs::write(t.file("inbox/b.ics"), ics("b", "Bravo", "LOCATION:x\r\n")).unwrap());
    t.keys(" ");
    assert_eq!(t.marked(), ["Bravo"]);
}

#[test]
fn an_answer_after_the_wait_still_tells_where_the_tasks_went() {
    let mut t = Tui::inbox(&tasks());
    t.keys("3");
    t.mark(&["Bravo"]);
    t.select("Alpha");
    let mut s = t.app.snapshot.clone();
    for t in &mut s.tasks {
        match t.uid.as_str() {
            "a" => t.uid = "a2".into(),
            "b" => t.uid = "b2".into(),
            _ => {}
        }
    }
    // The rows come before the answer that says which is which.
    t.app.reload(tdo_snapshot(s));
    assert!(t.marked().is_empty());
    let moved = [("a", "a2"), ("b", "b2")].map(|(a, b)| (a.to_string(), b.to_string()));
    t.app.tasks_moved(&moved);
    assert_eq!(
        (t.marked(), t.selected()),
        (vec!["Bravo".to_string()], "Alpha")
    );
    // One UID that leads to two tasks stands for none, also when one leads to the other.
    t.app.tasks_moved(&[("b".into(), "c".into())]);
    assert!(t.marked().is_empty());
}

/// The snapshot with its indexes built anew.
fn tdo_snapshot(s: twydo_core::views::Snapshot) -> twydo_core::views::Snapshot {
    twydo_daemon::protocol::wire::from_wire(twydo_daemon::protocol::wire::to_wire(&s, 99))
}

#[test]
fn a_cursor_that_was_moved_meanwhile_stays() {
    let mut t = Tui::inbox(&tasks());
    t.keys("3");
    t.select("Alpha");
    let mut s = t.app.snapshot.clone();
    let i = s.find("a").unwrap();
    s.tasks[i].uid = "a2".into();
    t.app.reload(tdo_snapshot(s));
    t.app
        .handle_key(KeyEvent::new(KeyCode::Char('j'), KeyModifiers::NONE));
    let here = t.selected().to_string();
    t.app.write_answered(
        Ok("moved".into()),
        Written {
            moved: vec![("a".into(), "a2".into())],
            ..Written::default()
        },
    );
    assert_eq!(t.selected(), here);
}

fn tagged(name: &str) -> String {
    format!("CATEGORIES:{name}\r\n")
}

/// Alpha and Bravo have #film, Bravo #weekend too; Locked, read-only, has #film and #old.
fn films() -> Tasks {
    vec![
        ("inbox", "a", "Alpha", tagged("film")),
        ("inbox", "b", "Bravo", tagged("film,weekend")),
        ("inbox", "c", "Charlie", tagged("other")),
        ("inbox", "l", "Locked", locked() + &tagged("film,old")),
    ]
}

#[test]
fn the_card_renames_a_tag_on_the_marked_tasks() {
    let mut t = Tui::inbox(&films());
    t.mark(&["Alpha", "Bravo", "Locked"]);
    t.keys("#");
    let screen = t.screen(120, 30);
    for part in [
        " Tags · 3 tasks ",
        "› Add",
        "  Remove",
        "now: #film 3 · #old 1 · #weekend 1",
        " Enter save · Esc ",
    ] {
        assert!(screen.contains(part), "{part}: {screen}");
    }
    t.keys("movie");
    t.code(KeyCode::Down);
    t.keys("fi");
    // Remove offers only what they have, and Tab completes it.
    let screen = t.screen(120, 30);
    assert!(screen.contains("Tab complete"), "{screen}");
    t.code(KeyCode::Tab);
    let card = t.app.tag_card.as_ref().unwrap();
    assert_eq!((&*card.add.text, &*card.remove.text), ("movie", "film"));
    t.code(KeyCode::Enter);
    assert_eq!(
        t.said(),
        "skipped 1 (read-only), changed tags on 2 tasks · u undo"
    );
    assert!(t.app.tag_card.is_none());
    assert_eq!(t.task("Alpha").tags, ["movie"]);
    assert_eq!(t.task("Bravo").tags, ["weekend", "movie"]);
    t.keys("u");
    assert_eq!(t.said(), "undone: 2 tasks");
    assert_eq!(t.task("Bravo").tags, ["film", "weekend"]);
}

#[test]
fn the_card_keeps_its_text_when_it_cannot_save() {
    let mut t = Tui::inbox(&films());
    let before = t.files();
    t.mark(&["Alpha", "Bravo", "Locked"]);
    for (add, remove, why) in [
        ("", "", "type a tag to add or remove"),
        ("movie", "flim", "no marked task has #flim"),
        ("movie", "other", "no marked task has #other"),
        ("movie", "old", "only read-only tasks have #old"),
        ("Film", "film", "#Film is in both rows"),
    ] {
        t.keys("#");
        t.keys(add);
        t.code(KeyCode::Down);
        t.keys(remove);
        t.code(KeyCode::Enter);
        let card = t.app.tag_card.clone().expect(why);
        assert_eq!(card.error.as_deref(), Some(why));
        assert_eq!((&*card.add.text, &*card.remove.text), (add, remove));
        assert!(t.screen(120, 30).contains(why));
        // Esc asks when something was typed.
        t.code(KeyCode::Esc);
        if !add.is_empty() {
            assert!(t.screen(120, 30).contains("Discard changes?"));
            t.keys("n");
            assert!(t.app.tag_card.is_some());
            t.code(KeyCode::Esc);
            t.keys("y");
        }
        assert!(t.app.tag_card.is_none());
        assert_eq!(t.marked().len(), 3);
    }
    assert_eq!(t.files(), before);
}

#[test]
fn the_card_checks_the_marks_again_when_they_changed() {
    let mut t = Tui::inbox(&films());
    t.mark(&["Alpha", "Bravo"]);
    t.keys("#x");
    t.unseen(|t| fs::remove_file(t.file("inbox/a.ics")).unwrap());
    t.code(KeyCode::Enter);
    let card = t.app.tag_card.as_ref().expect("open");
    let why = "the marked tasks changed; check and save again";
    assert_eq!((card.error.as_deref(), &*card.add.text), (Some(why), "x"));
    assert!(t.screen(120, 30).contains(" Tags · 1 task "));
    t.code(KeyCode::Enter);
    assert_eq!(t.said(), "changed tags on 1 task · u undo");
}

#[test]
fn a_paste_goes_into_the_focused_row_as_one_line() {
    let mut t = Tui::inbox(&films());
    t.mark(&["Alpha"]);
    t.keys("#");
    t.app.paste("one,\ntwo");
    assert!(
        t.app
            .tag_card
            .as_ref()
            .unwrap()
            .add
            .text
            .starts_with("one,")
    );
    assert_eq!(t.app.tag_card.as_ref().unwrap().add.names(), ["one", "two"]);
}

#[test]
fn an_undo_refused_for_one_changed_task_says_that_nothing_was_undone() {
    let mut t = Tui::inbox(&tasks());
    t.mark(&["Alpha", "Bravo"]);
    t.keys("#x");
    t.code(KeyCode::Enter);
    fs::write(t.file("inbox/b.ics"), ics("b", "Bravo", "LOCATION:x\r\n")).unwrap();
    t.until("the change", |a| {
        let i = a.snapshot.find("b").unwrap();
        a.snapshot.tasks[i].tags.is_empty()
    });
    t.keys("u");
    assert_eq!(t.said(), "\"Bravo\" changed on disk; nothing was undone");
    assert_eq!(t.task("Alpha").tags, ["x"]);
}

#[test]
fn small_screens_show_the_card_and_the_picker() {
    let mut t = Tui::inbox(&films());
    t.mark(&["Alpha", "Bravo"]);
    for key in ["m", "#"] {
        t.keys(key);
        for (w, h) in [(80, 24), (40, 8), (20, 5), (10, 4), (4, 3), (1, 1)] {
            t.screen(w, h);
        }
        t.code(KeyCode::Esc);
    }
}

/// The snapshot with the UID `from` in place of `to`.
fn renamed(t: &Tui, from: &str, to: &str) -> twydo_core::views::Snapshot {
    let mut s = t.app.snapshot.clone();
    let i = s.find(from).unwrap();
    s.tasks[i].uid = to.into();
    tdo_snapshot(s)
}

fn link(from: &str, to: &str) -> [(String, String); 1] {
    [(from.into(), to.into())]
}

#[test]
fn a_mark_stands_for_none_of_two_tasks_along_one_chain() {
    let mut t = Tui::inbox(&tasks());
    t.keys("3");
    t.mark(&["Alpha"]);
    // Alpha went from a to b and on to c, and a sync brought b back.
    t.app.reload(renamed(&t, "a", "gone"));
    t.app.tasks_moved(&link("a", "b"));
    t.app.tasks_moved(&link("b", "c"));
    assert!(t.marked().is_empty());
}

#[test]
fn a_late_answer_that_brings_a_mark_back_closes_the_picker() {
    let mut t = Tui::inbox(&tasks());
    t.keys("3");
    t.mark(&["Alpha", "Bravo"]);
    t.app.reload(renamed(&t, "b", "b2"));
    t.keys("m");
    assert!(t.app.picker.is_some());
    t.app.tasks_moved(&link("b", "b2"));
    assert!(t.app.picker.is_none());
    assert_eq!(t.said(), "the marks changed while choosing; press m again");
    assert_eq!(t.marked(), ["Alpha", "Bravo"]);
}

#[test]
fn a_mark_that_comes_back_closes_a_picker_for_the_selected_task() {
    let mut t = Tui::inbox(&tasks());
    t.keys("3");
    t.mark(&["Alpha"]);
    t.app.reload(renamed(&t, "a", "a2"));
    assert!(t.marked().is_empty());
    t.select("Bravo");
    t.keys("m");
    assert!(t.app.picker.is_some());
    t.app.tasks_moved(&link("a", "a2"));
    assert!(t.app.picker.is_none());
    assert_eq!(t.marked(), ["Alpha"]);
}

#[test]
fn a_moved_family_changed_elsewhere_is_not_taken_for_our_own() {
    // Trip (p) with its subtask goes to travel; its subtask gets the UID c2 or is another one,
    // and Trip stays a top-level task or gets a parent.
    for (kid, parent, opened) in [
        ("c2", None, true),
        ("x", None, false),
        ("c2", Some("d"), false),
    ] {
        let mut t = Tui::inbox(&tasks());
        t.keys("3");
        let title = |uid: &str| {
            let s = &t.app.snapshot;
            s.tasks[s.find(uid).unwrap()].summary.clone()
        };
        let (family, sub) = (
            title("p"),
            t.app.snapshot.children(t.app.snapshot.find("p").unwrap())[0],
        );
        let old = t.app.snapshot.tasks[sub].uid.clone();
        t.mark(&[family.as_str()]);
        let change = BulkChange::MoveTo("travel".into());
        let uids = vec!["p".to_string()];
        let target = t
            .app
            .write_target(&Request::Apply(Op::Bulk { uids, change }));
        t.app.write_queued(target.unwrap());
        t.app
            .tasks_moved(&[("p".into(), "p2".into()), (old.clone(), "c2".into())]);
        let drawn = t.app.drawn();
        let mut s = t.app.snapshot.clone();
        s.tasks
            .retain(|t| t.parent.as_deref() != Some("p") || t.uid == old);
        for (from, to, parent) in [("p", "p2", parent), (old.as_str(), kid, Some("p2"))] {
            let i = s.find(from).unwrap();
            s.tasks[i].uid = to.into();
            s.tasks[i].collection = "travel".into();
            s.tasks[i].parent = parent.map(Into::into);
        }
        let s = tdo_snapshot(s);
        t.app
            .reload(s.with_pending(["p2".to_string(), kid.to_string()].into()));
        assert_eq!(t.marked().len(), 1);
        let key = KeyEvent::new(KeyCode::Char('#'), KeyModifiers::NONE);
        t.app.key_drawn(key, now(), &drawn);
        assert_eq!(t.app.tag_card.is_some(), opened, "{kid} {parent:?}");
    }
}

#[test]
fn the_cursor_follows_a_move_after_an_earlier_task_went() {
    let mut t = Tui::inbox(&tasks());
    t.keys("3");
    t.select("Alpha");
    let mut s = t.app.snapshot.clone();
    s.tasks.retain(|t| t.uid != "a");
    t.app.reload(tdo_snapshot(s));
    let (here, uid) = (t.selected().to_string(), {
        let i = t.app.selected().unwrap();
        t.app.snapshot.tasks[i].uid.clone()
    });
    let mut s = renamed(&t, &uid, "z");
    // Its row is another one now.
    let i = s.find("z").unwrap();
    s.tasks[i].summary = "Zulu".into();
    t.app.reload(tdo_snapshot(s));
    assert_ne!(t.selected(), "Zulu", "{here}");
    t.app.tasks_moved(&link(&uid, "z"));
    assert_eq!(t.selected(), "Zulu");
}

#[test]
fn a_queued_move_elsewhere_is_not_taken_for_our_own() {
    for (parent, opened) in [("p", true), ("c", false)] {
        let mut t = Tui::inbox(&tasks());
        t.mark(&["Alpha"]);
        let change = BulkChange::Under("p".into());
        let uids = vec!["a".to_string()];
        let target = t
            .app
            .write_target(&Request::Apply(Op::Bulk { uids, change }));
        t.app.write_queued(target.unwrap());
        let drawn = t.app.drawn();
        let mut s = t.app.snapshot.clone();
        let i = s.find("a").unwrap();
        s.tasks[i].parent = Some(parent.into());
        t.app.reload(s.with_pending(["a".to_string()].into()));
        let key = KeyEvent::new(KeyCode::Char('#'), KeyModifiers::NONE);
        t.app.key_drawn(key, now(), &drawn);
        assert_eq!(t.app.tag_card.is_some(), opened, "{parent}");
    }
}

#[test]
fn the_numbers_stay_in_a_narrow_title() {
    let mut t = Tui::inbox(&tasks());
    t.mark(&["Alpha", "Bravo"]);
    t.keys("/Charlie");
    t.code(KeyCode::Enter);
    let screen = t.screen(24, 12);
    assert!(screen.contains("2 · 2 hidden"), "{screen}");
    for key in ["m", "#"] {
        t.keys(key);
        for width in [20, 24, 40] {
            let screen = t.screen(width, 12);
            assert!(
                screen.contains("2 · 2 hidden") || screen.contains("2 tasks · 2 hidden"),
                "{screen}"
            );
        }
        t.code(KeyCode::Esc);
    }
}

#[test]
fn numbers_of_several_digits_are_never_cut() {
    let tasks: Tasks = (0..100)
        .map(|i| ("inbox", &*format!("n{i}").leak(), "Many", plain()))
        .collect();
    let mut t = Tui::inbox(&tasks);
    t.event(KeyCode::Char('a'), KeyModifiers::CONTROL);
    t.keys("/Charlie");
    t.code(KeyCode::Enter);
    let screen = t.screen(18, 12);
    assert!(screen.contains("100·100"), "{screen}");
}
