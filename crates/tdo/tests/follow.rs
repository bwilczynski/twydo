//! `gf` and `Ctrl-o` against an in-process daemon: the offer after a write that takes its task
//! out of the view, the jump to the task's list, and the way back. Content is synthetic.

mod common;

use std::fs;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

use chrono::{DateTime, Days, Utc};
use chrono_tz::Tz;
use common::{TestEnv, link_to};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
use tdo::app::{App, Pane};
use tdo::term::link::Update;
use tdo::term::{Session, first_app, handle, step};
use twydo_core::views::{NEXT_7_DAYS, View};
use twydo_daemon::protocol::methods::BasedOn;
use twydo_daemon::server::DaemonHandle;
use twydo_daemon::server::lane::LongKind;

const BOUND: Duration = Duration::from_secs(20);
const CHANGED: &str = "the view changed; check the selection and try again";
const BOOKS: &str = "Renew library books";

fn now() -> DateTime<Tz> {
    Utc::now().with_timezone(&chrono_tz::UTC)
}

/// `DUE` this many days from today.
fn due(days: u64) -> String {
    let day = now().date_naive() + Days::new(days);
    format!("DUE;VALUE=DATE:{}\r\n", day.format("%Y%m%d"))
}

fn under(parent: &str) -> String {
    format!("RELATED-TO;RELTYPE=PARENT:{parent}\r\n")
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

    fn back(&mut self) {
        self.event(KeyCode::Char('o'), KeyModifiers::CONTROL);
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

    fn list(&self) -> &str {
        match &self.app.view {
            View::List(id) => id,
            v => panic!("not a list: {v:?}"),
        }
    }
}

fn library() -> Vec<(&'static str, &'static str, &'static str, String)> {
    vec![
        ("inbox", "a", BOOKS, due(0)),
        ("inbox", "b", "Water plants", due(0)),
        ("travel", "c", "Book the train", due(0)),
    ]
}

#[test]
fn a_postponed_task_is_followed_edited_and_left_again() {
    let mut t = Tui::new(&library());
    t.select(BOOKS);
    t.keys("T");
    let offer = "Renew library books · Due tomorrow · gf follow · u undo";
    assert_eq!(t.said(), offer);
    assert!(t.line(80).contains(offer), "{}", t.line(80));
    assert_eq!(t.app.view, View::Today);
    let next = t.selected().to_string();
    assert_ne!(next, BOOKS);
    t.keys("gf");
    assert_eq!((t.list(), t.selected()), ("inbox", BOOKS));
    assert_eq!(t.app.focus, Pane::Tasks);
    assert_eq!(t.said(), "Ctrl-o back to Today");
    t.keys("A");
    t.keys("1d");
    t.code(KeyCode::Enter);
    assert!(t.app.form.is_none(), "{:?}", t.app.form);
    let text = fs::read_to_string(t.file("inbox/a.ics")).unwrap();
    assert!(text.contains("BEGIN:VALARM"), "{text}");
    assert!(t.app.can_go_back());
    t.back();
    assert_eq!((&t.app.view, t.selected()), (&View::Today, next.as_str()));
    assert_eq!(t.said(), "");
    t.back();
    assert_eq!(t.said(), "nothing to go back to");
}

#[test]
fn the_offer_works_from_an_empty_view_and_from_details() {
    let mut t = Tui::new(&[("inbox", "a", BOOKS, due(0))]);
    t.app.focus = Pane::Details;
    t.keys("T");
    assert!(t.titles().is_empty());
    t.keys("gf");
    assert_eq!((t.list(), t.selected()), ("inbox", BOOKS));
    assert_eq!(t.app.focus, Pane::Tasks);
    t.back();
    assert_eq!((&t.app.view, t.app.focus), (&View::Today, Pane::Details));
    // Below 110 columns there is no such pane.
    t.keys("2");
    t.keys("gf");
    t.app.resize(80, 30);
    t.back();
    assert_eq!((&t.app.view, t.app.focus), (&NEXT_7_DAYS, Pane::Tasks));
}

#[test]
fn undo_works_before_and_after_the_jump() {
    for follow in [false, true] {
        let mut t = Tui::new(&library());
        t.select(BOOKS);
        t.keys("T");
        if follow {
            t.keys("gf");
        }
        t.keys("u");
        assert_eq!(t.said(), format!("undone: {BOOKS}"));
        t.keys("1");
        assert!(t.titles().contains(&BOOKS.to_string()));
    }
}

#[test]
fn a_new_task_outside_the_view_is_followed_by_its_identity() {
    // One with the same title is there already.
    let mut t = Tui::new(&[
        ("inbox", "a", "Rake leaves", String::new()),
        ("inbox", "b", "Water plants", due(0)),
    ]);
    t.keys("2o");
    t.keys("Rake leaves");
    t.code(KeyCode::Enter);
    assert_eq!(
        t.said(),
        "Rake leaves · Added to Inbox · gf follow · u undo"
    );
    assert_eq!(t.selected(), "Water plants");
    t.keys("gf");
    let i = t.app.selected().unwrap();
    assert_eq!(t.selected(), "Rake leaves");
    assert_ne!(t.app.snapshot.tasks[i].uid, "a");
}

/// Picks the list or parent `name` in the `m` picker.
fn move_to(t: &mut Tui, name: &str) {
    t.keys("m");
    t.keys("/");
    t.keys(name);
    t.code(KeyCode::Enter);
}

#[test]
fn a_moved_family_is_followed_under_its_new_uid() {
    let mut t = Tui::new(&[
        ("inbox", "p", "Trip to Oslo", String::new()),
        ("inbox", "s1", "Passport", under("p")),
        ("inbox", "s2", "Tickets", under("p")),
    ]);
    t.keys("0");
    t.select("Trip to Oslo");
    move_to(&mut t, "Trav");
    assert_eq!(
        t.said(),
        "Trip to Oslo · Moved to Travel with 2 subtasks · gf follow · u undo"
    );
    t.keys("gf");
    assert_eq!((t.list(), t.selected()), ("travel", "Trip to Oslo"));
    let i = t.app.selected().unwrap();
    assert_ne!(t.app.snapshot.tasks[i].uid, "p");
    t.back();
    assert_eq!(t.list(), "inbox");
}

/// The cursor used to stay on the row's number, on whatever task that was then.
#[test]
fn a_moved_task_still_in_view_keeps_the_cursor() {
    let mut t = Tui::new(&library());
    t.select(BOOKS);
    move_to(&mut t, "Trav");
    assert_eq!(t.said(), "moved to Travel");
    assert_eq!((&t.app.view, t.selected()), (&View::Today, BOOKS));
}

#[test]
fn a_card_that_changes_list_and_due_says_where_the_task_went() {
    let mut t = Tui::new(&library());
    t.keys("0");
    t.select(BOOKS);
    t.keys("D");
    t.event(KeyCode::Char('u'), KeyModifiers::CONTROL);
    t.keys("3d");
    t.code(KeyCode::BackTab);
    t.code(KeyCode::Enter);
    t.keys("/Trav");
    t.code(KeyCode::Enter);
    t.event(KeyCode::Char('s'), KeyModifiers::CONTROL);
    assert_eq!(
        t.said(),
        "Renew library books · Moved to Travel · gf follow · u undo"
    );
    t.keys("gf");
    assert_eq!((t.list(), t.selected()), ("travel", BOOKS));
}

#[test]
fn a_task_put_under_a_collapsed_parent_is_shown_in_its_own_list() {
    let mut t = Tui::new(&[
        ("inbox", "p", "A trip", due(1)),
        ("inbox", "s", "Tickets", under("p") + &due(1)),
        ("inbox", "x", "Passport", due(1)),
    ]);
    t.keys("0");
    t.select("Passport");
    move_to(&mut t, "A trip");
    assert_eq!(t.titles(), ["A trip"]);
    assert_eq!(t.said(), "Passport · Under A trip · gf follow · u undo");
    t.keys("gf");
    assert_eq!((t.list(), t.selected()), ("inbox", "Passport"));
    assert_eq!(t.said(), "Ctrl-o back to Inbox");
    t.back();
    assert_eq!(t.titles(), ["A trip"], "closed again");
    // One that is a row of its own there needs no following.
    let mut t = Tui::new(&[
        ("inbox", "p", "A trip", due(0)),
        ("inbox", "x", "Passport", due(0)),
    ]);
    t.select("Passport");
    move_to(&mut t, "A trip");
    assert_eq!(
        (t.said(), t.selected()),
        ("relocated · u to undo", "Passport")
    );
}

/// Today opens the parent of an undated subtask by itself, its list does not.
#[test]
fn the_way_back_leaves_a_parent_as_the_view_had_it() {
    let mut t = Tui::new(&[
        ("inbox", "p", "A trip", due(0)),
        ("inbox", "s", "Tickets", under("p") + &due(0)),
        ("inbox", "q", "Another trip", due(0)),
        ("inbox", "r", "Hotel", under("q")),
    ]);
    t.select("Another trip");
    t.code(KeyCode::Enter);
    let before = (t.titles(), t.app.expansion.clone());
    t.select("Tickets");
    t.keys("gf");
    assert_eq!((t.list(), t.selected()), ("inbox", "Tickets"));
    t.back();
    assert_eq!(t.selected(), "Tickets");
    assert_eq!((t.titles(), t.app.expansion.clone()), before);
}

#[test]
fn without_an_offer_gf_follows_the_selected_task_from_every_view() {
    let filters = "timezone = \"UTC\"\nfilters = [{ name = \"Trains\", query = \"train\" }]\n";
    let mut tasks = library();
    let stamp = now().format("%Y%m%dT%H%M%SZ");
    let closed = format!("STATUS:COMPLETED\r\nCOMPLETED:{stamp}\r\n");
    tasks.push(("travel", "d", "Finished train trip", closed));
    let mut t = Tui::with_config(filters, &tasks);
    for (keys, title) in [
        ("1", "Book the train"),
        ("2", "Book the train"),
        ("3", "Book the train"),
        ("4", "Finished train trip"),
    ] {
        t.keys(keys);
        let view = t.app.view.clone();
        t.select(title);
        t.keys("gf");
        assert_eq!((t.list(), t.selected()), ("travel", title), "{view:?}");
        t.keys("gf");
        assert_eq!(t.said(), "already in Travel");
        t.back();
        assert_eq!((&t.app.view, t.selected()), (&view, title));
    }
    t.keys("ftrain");
    t.code(KeyCode::Enter);
    t.keys("gf");
    assert_eq!((t.list(), t.selected()), ("travel", "Book the train"));
    t.app.view = View::Filter("Trains".into());
    t.app.cursor = 0;
    t.keys("gf");
    assert_eq!((t.list(), t.selected()), ("travel", "Book the train"));
    t.back();
    assert_eq!(t.app.view, View::Filter("Trains".into()));
}

#[test]
fn ctrl_o_brings_back_the_query_the_filter_and_the_place() {
    let mut t = Tui::new(&[
        ("inbox", "a", "Paint the fence", String::new()),
        ("inbox", "b", "Paint the shed", String::new()),
        ("inbox", "c", "Paint the door", String::new()),
        ("travel", "d", "Book the train", String::new()),
    ]);
    t.keys("fpaint");
    t.code(KeyCode::Enter);
    t.keys("/the");
    t.code(KeyCode::Enter);
    t.select("Paint the shed");
    t.keys("gf");
    assert_eq!(t.app.search, None);
    t.keys("ftrain");
    t.code(KeyCode::Enter);
    t.keys("1");
    t.back();
    assert_eq!(t.app.view, View::Search);
    assert_eq!(t.app.query.text, "paint");
    assert_eq!(t.app.search.as_deref(), Some("the"));
    assert_eq!((t.titles().len(), t.selected()), (3, "Paint the shed"));
    // The row is gone: the one in its place.
    let at = t.app.cursor;
    t.keys("gf");
    t.keys("dd");
    t.back();
    assert_eq!((t.titles().len(), t.app.cursor), (2, at.min(1)));
}

#[test]
fn the_query_comes_back_with_the_filter_it_is_from() {
    let filters = "timezone = \"UTC\"\nfilters = [{ name = \"Trains\", query = \"train\" }, \
                   { name = \"Books\", query = \"books\" }]\n";
    let mut t = Tui::with_config(filters, &library());
    t.app.view = View::Filter("Trains".into());
    t.keys("f");
    t.code(KeyCode::Enter);
    t.keys("gf");
    t.app.view = View::Filter("Books".into());
    t.keys("f");
    t.code(KeyCode::Enter);
    t.back();
    assert_eq!(t.app.query.text, "train");
    assert_eq!(t.app.query.filter.as_deref(), Some("Trains"));
    assert_eq!(t.titles(), ["Book the train"]);
    t.event(KeyCode::Char('s'), KeyModifiers::CONTROL);
    let screen = t.screen(120, 30);
    assert!(screen.contains("Enter save"), "{screen}");
    // In the sidebar and as the name on the card.
    assert_eq!(screen.matches("Trains").count(), 2, "{screen}");
}

#[test]
fn two_jumps_take_two_ways_back_and_a_list_that_is_gone_is_said() {
    let mut t = Tui::new(&library());
    t.select("Book the train");
    t.keys("gf");
    move_to(&mut t, "Inbox");
    t.keys("gf");
    assert_eq!((t.list(), t.selected()), ("inbox", "Book the train"));
    t.back();
    assert_eq!(t.list(), "travel");
    t.back();
    assert_eq!(t.app.view, View::Today);

    let mut t = Tui::new(&library());
    t.app.view = View::List("travel".into());
    move_to(&mut t, "Inbox");
    t.keys("gf");
    fs::remove_dir_all(t.file("travel")).unwrap();
    t.until("the list gone", |a| a.snapshot.collections.len() == 1);
    t.back();
    assert_eq!(t.said(), "the list is no longer there");
    assert_eq!((t.list(), t.selected()), ("inbox", "Book the train"));
}

#[test]
fn an_old_closed_task_is_not_in_its_list() {
    let old = "STATUS:COMPLETED\r\nCOMPLETED:20200102T080000Z\r\n".to_string();
    let mut t = Tui::new(&[("inbox", "a", BOOKS, old)]);
    t.keys("4gf");
    assert_eq!(
        t.said(),
        "Inbox does not show \"Renew library books\": lists show tasks closed in the last 30 days"
    );
    assert_eq!(t.app.view, View::Done);
    t.back();
    assert_eq!(t.said(), "nothing to go back to");
    // Reopened, it leaves Done.
    t.keys("x");
    assert_eq!(
        t.said(),
        "Renew library books · Reopened · gf follow · u undo"
    );
}

#[test]
fn any_other_key_ends_the_offer() {
    for key in ["j", "l", "u", "gg", "gx", "?", "/", "w"] {
        let mut t = Tui::new(&library());
        t.select(BOOKS);
        t.keys("T");
        t.keys(key);
        assert!(!t.app.offers_follow(), "{key}: {:?}", t.said());
        assert!(!t.said().contains("gf follow"), "{key}");
    }
    let mut t = Tui::new(&library());
    t.keys("/e");
    t.code(KeyCode::Enter);
    t.select(BOOKS);
    t.keys("T");
    t.code(KeyCode::Esc);
    assert_eq!((t.said(), t.app.search.as_deref()), ("", Some("e")));
    t.code(KeyCode::Esc);
    assert_eq!(t.app.search, None);
    // Then `gf` is about the selected task again.
    let selected = t.selected().to_string();
    t.keys("gf");
    assert_eq!(t.selected(), selected);
    assert_ne!(selected, BOOKS);
}

#[test]
fn time_does_not_end_the_offer() {
    let mut t = Tui::new(&library());
    t.select(BOOKS);
    t.keys("T");
    for secs in [1, 6, 60] {
        let later = now() + chrono::Duration::seconds(secs);
        step(&mut t.app, &mut t.session, None, later);
    }
    assert!(t.app.offers_follow());
}

#[test]
fn gf_is_no_command_in_text_or_in_the_sidebar() {
    let mut t = Tui::new(&library());
    t.keys("ogf");
    assert_eq!(t.app.new_row.as_ref().unwrap().title, "gf");
    t.code(KeyCode::Esc);
    t.keys("fgf");
    assert_eq!(t.app.query.text, "gf");
    t.code(KeyCode::Enter);
    t.keys("1hgf");
    assert_eq!(t.said(), "gf works in Tasks and Details");
    assert_eq!(t.app.view, View::Today);
    t.keys("f");
    assert_eq!(t.app.view, View::Search, "alone it still searches");
}

#[test]
fn a_change_between_the_keys_follows_nothing_and_opens_no_search() {
    for seen in [false, true] {
        // The selected task goes, and another takes its row.
        let mut t = Tui::new(&library());
        t.select(BOOKS);
        t.keys("g");
        t.unseen(|t| fs::remove_file(t.file("inbox/a.ics")).unwrap());
        if seen {
            t.idle();
        }
        t.keys("f");
        assert_eq!((t.said(), &t.app.view), (CHANGED, &View::Today));

        // Another message takes the line from the offer.
        let mut t = Tui::new(&library());
        t.select(BOOKS);
        t.keys("T");
        t.keys("g");
        t.app.message = Some("Configuration changed".into());
        if seen {
            t.idle();
        }
        t.keys("f");
        let both = format!("Configuration changed · {CHANGED}");
        assert_eq!((t.said(), &t.app.view), (both.as_str(), &View::Today));

        // The line has no room for it any more.
        let mut t = Tui::new(&library());
        t.select(BOOKS);
        t.keys("T");
        t.keys("g");
        t.app.resize(20, 30);
        t.keys("f");
        assert_eq!((t.said(), &t.app.view), (CHANGED, &View::Today));

        // A reload that leaves the task alone does not matter.
        let mut t = Tui::new(&library());
        t.select(BOOKS);
        t.keys("g");
        t.unseen(|t| fs::write(t.file("inbox/n.ics"), ics("n", "New", "")).unwrap());
        if seen {
            t.idle();
        }
        t.keys("f");
        assert_eq!((t.list(), t.selected()), ("inbox", BOOKS));
    }
}

#[test]
fn an_offered_task_that_is_gone_is_not_replaced_by_another() {
    for twin in [false, true] {
        let mut t = Tui::new(&library());
        t.select(BOOKS);
        t.keys("T");
        t.unseen(|t| {
            if twin {
                fs::rename(t.file("inbox/a.ics"), t.file("travel/a.ics")).unwrap();
            } else {
                fs::remove_file(t.file("inbox/a.ics")).unwrap();
            }
        });
        let file = t.file("inbox/a.ics");
        t.until("the change", |a| {
            a.snapshot.tasks.iter().all(|t| t.path != file)
        });
        let gone = "\"Renew library books\" is no longer there";
        assert_eq!(t.said(), gone);
        t.keys("gf");
        assert_eq!((t.said(), &t.app.view), (gone, &View::Today));
        t.keys("gf");
        assert_eq!((t.said(), &t.app.view), (gone, &View::Today));
        t.keys("jgf");
        assert_ne!(t.app.view, View::Today);
    }
}

#[test]
fn a_queued_write_is_offered_when_its_row_comes() {
    let mut t = Tui::new(&library());
    t.select(BOOKS);
    let daemon = t.daemon.clone();
    let sync = daemon.hold_long(LongKind::Test);
    t.keys("T");
    t.until("the offer", |a| a.offers_follow());
    let offer = "Renew library books · Due tomorrow · gf follow · queued (a sync is running)";
    assert_eq!(t.said(), offer);
    t.keys("gf");
    assert_eq!((t.list(), t.selected()), ("inbox", BOOKS));
    drop(sync);
    t.until("the write", |a| {
        a.selected().is_some_and(|i| !a.snapshot.is_pending(i))
    });
    assert_eq!(t.selected(), BOOKS);
    t.back();
    assert_eq!(t.app.view, View::Today);

    // The drain leaves an offer that waits alone.
    let daemon = t.daemon.clone();
    let sync = daemon.hold_long(LongKind::Test);
    t.select("Water plants");
    move_to(&mut t, "Trav");
    t.until("the pending row", |a| {
        a.selected().is_some_and(|i| a.snapshot.is_pending(i))
    });
    assert_eq!(
        t.selected(),
        "Water plants",
        "still in view, under a new UID"
    );
    t.keys("T");
    t.until("the offer", |a| a.offers_follow());
    drop(sync);
    t.until("the writes", |a| {
        (0..a.snapshot.tasks.len()).all(|i| !a.snapshot.is_pending(i))
    });
    assert!(t.app.offers_follow(), "{}", t.said());
    t.keys("gf");
    assert_eq!((t.list(), t.selected()), ("travel", "Water plants"));
}

#[test]
fn a_key_before_the_row_of_a_queued_write_means_no_offer() {
    let mut t = Tui::new(&library());
    t.select(BOOKS);
    let daemon = t.daemon.clone();
    let _sync = daemon.hold_long(LongKind::Test);
    t.keys("T");
    if !t.app.offers_follow() {
        t.keys("j");
        t.until("the pending row", |a| {
            (0..a.snapshot.tasks.len()).any(|i| a.snapshot.is_pending(i))
        });
    } else {
        t.keys("j");
    }
    assert!(!t.app.offers_follow());
}

/// The task as someone else changed it, so that the queued write cannot apply.
fn change_books(t: &Tui) {
    let text = ics("a", BOOKS, &(due(0) + "LOCATION:Here\r\n"));
    fs::write(t.file("inbox/a.ics"), text).unwrap();
}

#[test]
fn a_refused_write_is_not_offered_any_more() {
    let mut t = Tui::new(&library());
    t.select(BOOKS);
    let daemon = t.daemon.clone();
    let sync = daemon.hold_long(LongKind::Test);
    t.keys("T");
    t.until("the offer", |a| a.offers_follow());
    change_books(&t);
    drop(sync);
    t.until("the refusal", |a| {
        a.message
            .as_deref()
            .is_some_and(|m| m.contains("Not saved"))
    });
    assert_eq!(
        t.said(),
        "Not saved: \"Renew library books\" changed on another device"
    );
    assert!(!t.app.offers_follow());

    // After the jump the cursor stays on the task, and the way back is open.
    let mut t = Tui::new(&library());
    t.select(BOOKS);
    let daemon = t.daemon.clone();
    let sync = daemon.hold_long(LongKind::Test);
    t.keys("T");
    t.until("the offer", |a| a.offers_follow());
    t.keys("gf");
    change_books(&t);
    drop(sync);
    t.until("the refusal", |a| {
        a.message
            .as_deref()
            .is_some_and(|m| m.contains("Not saved"))
    });
    assert_eq!((t.list(), t.selected()), ("inbox", BOOKS));
    t.back();
    assert_eq!(t.app.view, View::Today);
}

#[test]
fn a_repeating_task_says_that_only_this_one_moved() {
    let weekly = format!("{}RRULE:FREQ=WEEKLY\r\n", due(0));
    let mut t = Tui::new(&[("inbox", "a", "Water plants", weekly)]);
    t.keys("T");
    let said = t.said().to_string();
    assert!(
        said.starts_with("Water plants · Due tomorrow · only this one; series stays on "),
        "{said}"
    );
    assert!(said.ends_with(" · gf follow · u undo"), "{said}");
}

#[test]
fn the_followed_list_shows_the_way_back_and_help_names_both_keys() {
    let mut t = Tui::new(&library());
    t.select("Book the train");
    t.keys("gf");
    let later = now() + chrono::Duration::seconds(1);
    step(&mut t.app, &mut t.session, None, later);
    step(
        &mut t.app,
        &mut t.session,
        None,
        later + chrono::Duration::seconds(6),
    );
    assert_eq!(t.said(), "");
    assert!(t.line(120).contains("^o back"), "{}", t.line(120));
    t.keys("1");
    assert!(!t.line(120).contains("^o back"), "{}", t.line(120));
    t.keys("?");
    let help = t.screen(100, 90);
    assert!(help.contains("gf ") && help.contains("Ctrl-o "), "{help}");
}

#[test]
fn an_answer_that_names_no_task_offers_nothing_for_a_new_one() {
    let mut t = Tui::new(&library());
    t.keys("o");
    t.keys("Rake leaves");
    let out = t
        .app
        .handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert!(matches!(out, tdo::app::Outcome::Write(_)));
    t.app.write_finished(Ok("added".into()));
    assert_eq!(t.said(), "added · cannot tell which task to follow");
    // An edit just says what it said before.
    let postpone = KeyEvent::new(KeyCode::Char('T'), KeyModifiers::NONE);
    assert!(matches!(
        t.app.handle_key(postpone),
        tdo::app::Outcome::Write(_)
    ));
    t.app.write_finished(Ok("saved".into()));
    assert_eq!(t.said(), "saved");
}

/// `T` on the books, answered as a queued write whose row has not come.
fn answered_before_the_row(t: &mut Tui) -> twydo_daemon::protocol::methods::Created {
    let postpone = KeyEvent::new(KeyCode::Char('T'), KeyModifiers::NONE);
    assert!(matches!(
        t.app.handle_key(postpone),
        tdo::app::Outcome::Write(_)
    ));
    let task = twydo_daemon::protocol::methods::Created {
        uid: "a".into(),
        rev: "the-new-one".into(),
    };
    let written = tdo::app::Written {
        task: Some(task.clone()),
        queued: Some("item-1".into()),
        ..Default::default()
    };
    t.app
        .write_answered(Ok("saved · queued (a sync is running)".into()), written);
    task
}

/// The snapshot with the books in revision `rev`, due tomorrow.
fn row_of(t: &Tui, rev: &str) -> twydo_core::views::Snapshot {
    let mut s = t.app.snapshot.clone();
    let i = s.find("a").unwrap();
    let day = now().date_naive() + Days::new(1);
    s.tasks[i].due = Some(twydo_core::ical::value::IcalDateTime::Date(day));
    let of = |t: &twydo_core::model::Task| if t.uid == "a" { rev } else { "other" };
    let revs = s.tasks.iter().map(|t| (t.uid.clone(), of(t).to_string()));
    let revs = revs.collect();
    s.with_revs(revs)
}

#[test]
fn only_the_row_with_the_written_revision_makes_the_offer() {
    let mut t = Tui::new(&library());
    t.select(BOOKS);
    let task = answered_before_the_row(&mut t);
    let waits = "saved · queued (a sync is running)";
    // A reload for something else, then one with a third version.
    t.app.reload(t.app.snapshot.clone());
    assert_eq!(t.said(), waits);
    t.app.reload(row_of(&t, "a third one"));
    assert_eq!(t.said(), waits);
    let pending = row_of(&t, &task.rev).with_pending(["a".to_string()].into());
    t.app.reload(pending);
    assert!(t.app.offers_follow(), "{}", t.said());
    // Written, but not as it was planned.
    t.app
        .reload(row_of(&t, "a third one").with_pending(Default::default()));
    let changed = "\"Renew library books\" changed meanwhile";
    assert_eq!(t.said(), changed);
    t.keys("gf");
    assert_eq!((t.said(), &t.app.view), (changed, &View::Today));
}

#[test]
fn a_key_a_warning_or_a_refusal_ends_the_wait_for_the_row() {
    for what in ["key", "warning", "refusal", "connection"] {
        let mut t = Tui::new(&library());
        t.select(BOOKS);
        let task = answered_before_the_row(&mut t);
        match what {
            "key" => t.keys("j"),
            "warning" => t.app.message = Some("a warning".into()),
            "refusal" => t.app.writes_refused(&["item-1"]),
            _ => {
                handle(&mut t.app, &mut t.session, Update::Down("gone".into()));
                let epoch = "e".to_string();
                let restarted = false;
                let connected = Update::Connected { epoch, restarted };
                handle(&mut t.app, &mut t.session, connected);
            }
        }
        let said = t.said().to_string();
        t.app.reload(row_of(&t, &task.rev));
        assert!(!t.app.offers_follow(), "{what}");
        assert_eq!(t.said(), said, "{what}");
    }
}

#[test]
fn a_refusal_of_another_write_waits_until_the_offer_was_read() {
    let mut t = Tui::new(&library());
    t.select(BOOKS);
    // The answer comes long after the key, whose turn began before.
    let key = KeyEvent::new(KeyCode::Char('T'), KeyModifiers::NONE);
    let before = now() - chrono::Duration::hours(1);
    step(&mut t.app, &mut t.session, Some(Event::Key(key)), before);
    t.app.writes_refused(&["another"]);
    let start = now();
    t.app.expire_message(start);
    assert!(t.app.holds_refusals());
    // Something over the line: the time starts again.
    t.app.resize(20, 30);
    t.app.expire_message(start + chrono::Duration::seconds(3));
    t.app.resize(120, 30);
    t.app.expire_message(start + chrono::Duration::seconds(3));
    t.app.expire_message(start + chrono::Duration::seconds(4));
    t.app.expire_message(start + chrono::Duration::seconds(8));
    assert!(t.app.holds_refusals() && t.app.offers_follow());
    t.app.expire_message(start + chrono::Duration::seconds(9));
    assert!(!t.app.holds_refusals());
    assert_eq!((t.said(), t.app.offers_follow()), ("", false));
}

#[test]
fn files_that_share_a_uid_are_followed_by_their_file() {
    let mut t = Tui::new(&[
        ("inbox", "a", BOOKS, due(0)),
        ("inbox", "b", "Water plants", due(0)),
    ]);
    fs::write(
        t.file("travel/a.ics"),
        ics("a", "Renew them there", &due(0)),
    )
    .unwrap();
    t.until("the twin", |a| a.snapshot.tasks.len() == 3);
    for (title, list) in [(BOOKS, "inbox"), ("Renew them there", "travel")] {
        t.keys("1");
        t.select(title);
        t.keys("gf");
        assert_eq!((t.list(), t.selected()), (list, title));
        t.back();
        assert_eq!((&t.app.view, t.selected()), (&View::Today, title));
    }
}

#[test]
fn only_twenty_places_are_kept() {
    let mut t = Tui::new(&library());
    for _ in 0..25 {
        t.keys("1");
        t.select(BOOKS);
        t.keys("gf");
    }
    for _ in 0..20 {
        t.back();
        assert_eq!(t.said(), "");
    }
    t.back();
    assert_eq!(t.said(), "nothing to go back to");
}

#[test]
fn a_filter_that_is_gone_is_said() {
    let filters = "timezone = \"UTC\"\nfilters = [{ name = \"Trains\", query = \"train\" }]\n";
    let mut t = Tui::with_config(filters, &library());
    t.app.view = View::Filter("Trains".into());
    t.keys("gf");
    let mut s = t.app.snapshot.clone();
    s.config.filters.list.clear();
    t.app.reload(s);
    t.app
        .handle_key(KeyEvent::new(KeyCode::Char('o'), KeyModifiers::CONTROL));
    assert_eq!(t.said(), "the filter is no longer there");
    assert_eq!((t.list(), t.selected()), ("travel", "Book the train"));
}

#[test]
fn a_line_that_something_else_has_offers_nothing() {
    let mut t = Tui::new(&library());
    t.select(BOOKS);
    t.keys("T");
    assert!(t.line(80).contains("gf follow"));
    assert!(!t.line(20).contains("gf follow"));
    let before = t.selected().to_string();
    t.keys("gf");
    assert_eq!(t.selected(), before, "the selected task, at 20 columns");
    assert!(matches!(t.app.view, View::List(_)));
}

#[test]
fn an_offer_there_is_no_room_for_holds_nothing_back() {
    let mut t = Tui::new(&library());
    t.keys("/book");
    t.code(KeyCode::Enter);
    t.select(BOOKS);
    t.keys("T");
    assert!(!t.screen(120, 30).contains("Esc clear"));
    t.app.resize(20, 30);
    assert!(!t.app.holds_refusals());
    let mut t = Tui::new(&library());
    t.keys("/book");
    t.code(KeyCode::Enter);
    t.select(BOOKS);
    t.keys("T");
    t.app.resize(20, 30);
    t.code(KeyCode::Esc);
    assert_eq!(t.app.search, None, "the filter goes at once");
}

#[test]
fn the_width_that_shows_the_key_is_the_width_where_it_works() {
    for width in [32, 33, 42, 120] {
        let mut t = Tui::new(&library());
        t.select(BOOKS);
        t.keys("T");
        let shown = t.line(width).contains(" · gf follow");
        assert_eq!(shown, width >= 33, "{}", t.line(width));
        t.keys("gf");
        assert_eq!(t.selected() == BOOKS, shown, "{width}");
    }
}

#[test]
fn a_parent_toggled_after_the_jump_stays_as_it_is() {
    for toggles in [0, 1, 2] {
        let mut t = Tui::new(&[
            ("inbox", "p", "A trip", due(0)),
            ("inbox", "s", "Tickets", under("p") + &due(0)),
        ]);
        t.select("Tickets");
        t.keys("gf");
        t.select("A trip");
        for _ in 0..toggles {
            t.code(KeyCode::Enter);
        }
        t.back();
        t.keys("0");
        assert_eq!(
            t.titles().len(),
            if toggles == 2 { 2 } else { 1 },
            "{toggles}"
        );
    }
}

#[test]
fn a_subtask_nested_with_the_key_is_followed_in_the_same_list() {
    let mut t = Tui::new(&[
        ("inbox", "p", "A trip", due(1)),
        ("inbox", "s", "Tickets", under("p") + &due(1)),
        ("inbox", "x", "Passport", due(1)),
    ]);
    t.keys("0");
    t.select("Passport");
    t.keys(">>");
    assert_eq!(t.said(), "Passport · Under A trip · gf follow · u undo");
    t.keys("gf");
    assert_eq!((t.list(), t.selected()), ("inbox", "Passport"));
    t.back();
    assert_eq!(t.titles(), ["A trip"]);
}

#[test]
fn a_write_another_daemon_answered_for_has_no_undo_hint() {
    let mut t = Tui::new(&library());
    t.select(BOOKS);
    let task = answered_before_the_row(&mut t);
    t.keys("k");
    let postpone = KeyEvent::new(KeyCode::Char('T'), KeyModifiers::NONE);
    t.select(BOOKS);
    t.app.handle_key(postpone);
    t.app.snapshot = row_of(&t, &task.rev);
    let written = tdo::app::Written {
        task: Some(task),
        no_undo: true,
        ..Default::default()
    };
    t.app.write_answered(Ok("already applied".into()), written);
    assert_eq!(t.said(), "Renew library books · Due tomorrow · gf follow");
}

/// On a short pane the error of a wrong query has the line, so nothing is offered there.
#[test]
fn a_wrong_query_on_a_short_pane_leaves_no_room_for_the_offer() {
    let mut t = Tui::new(&library());
    t.keys("fdue:today");
    t.code(KeyCode::Enter);
    t.select(BOOKS);
    t.keys("T");
    assert!(t.app.offers_follow(), "{}", t.said());
    t.app.query.error = Some("unknown word".into());
    let screen = t.screen(120, 5);
    assert!(!screen.contains("gf follow"), "{screen}");
    t.keys("gf");
    assert_eq!(
        (t.said(), &t.app.view),
        ("no task to follow", &View::Search)
    );
}

#[test]
fn an_esc_meant_for_an_offer_that_was_just_replaced_does_nothing_else() {
    let mut t = Tui::new(&library());
    t.keys("/book");
    t.code(KeyCode::Enter);
    t.select(BOOKS);
    t.keys("T");
    let drawn = t.app.drawn();
    t.app.message = Some("Configuration changed".into());
    let esc = KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE);
    t.app.key_drawn(esc, now(), &drawn);
    assert_eq!(t.said(), "Configuration changed");
    assert_eq!(t.app.search.as_deref(), Some("book"));
    t.code(KeyCode::Esc);
    assert_eq!(t.app.search, None);

    // The same when the offer itself says that the task is gone.
    let mut t = Tui::new(&library());
    t.select(BOOKS);
    t.keys("T");
    t.unseen(|t| fs::remove_file(t.file("inbox/a.ics")).unwrap());
    t.code(KeyCode::Esc);
    let gone = "\"Renew library books\" is no longer there";
    assert_eq!(t.said(), gone);
    t.code(KeyCode::Esc);
    assert_eq!(t.said(), "");
}

#[test]
fn a_message_that_came_and_went_ends_the_wait_for_the_row() {
    let later = |secs| now() + chrono::Duration::seconds(secs);
    for replaced in [false, true] {
        let mut t = Tui::new(&library());
        t.select(BOOKS);
        let task = answered_before_the_row(&mut t);
        t.app.expire_message(later(0));
        t.app.expire_message(later(6));
        assert_eq!(t.said(), "");
        if replaced {
            t.app.notice("something else");
            t.app.expire_message(later(7));
            t.app.expire_message(later(13));
            assert_eq!(t.said(), "");
        }
        t.app.reload(row_of(&t, &task.rev));
        assert_eq!(t.app.offers_follow(), !replaced);
    }
}

/// Two families in Inbox, the first due today, with a subtask of one title in each.
fn families() -> Tui {
    Tui::new(&[
        ("inbox", "trip", "Plan trip", due(0)),
        ("inbox", "pass", "Passport", under("trip")),
        ("inbox", "socks", "Socks", under("trip")),
        ("inbox", "work", "Work trip", String::new()),
        ("inbox", "work-pass", "Passport", under("work")),
    ])
}

/// `/text` and `Enter`.
fn filter(t: &mut Tui, text: &str) {
    t.keys("/");
    t.keys(text);
    t.code(KeyCode::Enter);
}

fn selected_uid(t: &Tui) -> &str {
    &t.app.snapshot.tasks[t.app.selected().unwrap()].uid
}

#[test]
fn gf_on_a_match_opens_its_parent_and_ctrl_o_closes_it_under_the_filter() {
    // From the task's own list and from All, by the second of two equal titles.
    for view in [":list inbox", "3"] {
        let mut t = families();
        t.keys(view);
        if view.starts_with(':') {
            t.code(KeyCode::Enter);
        }
        t.app.focus = Pane::Tasks;
        let (from, before) = (t.app.view.clone(), t.app.expansion.clone());
        let rows = t.titles();
        filter(&mut t, "passport");
        assert_eq!(t.titles(), ["Passport", "Passport"]);
        t.app.cursor = 1;
        assert_eq!(selected_uid(&t), "work-pass");
        t.keys("gf");
        assert_eq!((t.list(), selected_uid(&t)), ("inbox", "work-pass"));
        assert_eq!(t.app.search, None);
        assert!(t.app.expansion.expanded.contains("work"));
        assert!(t.titles().contains(&"Work trip".to_string()));
        t.back();
        assert_eq!((&t.app.view, &t.app.expansion), (&from, &before));
        assert_eq!(t.app.search.as_deref(), Some("passport"));
        assert_eq!(t.titles(), ["Passport", "Passport"]);
        assert_eq!(selected_uid(&t), "work-pass");
        // The way back did not touch what clearing the filter returns to.
        t.code(KeyCode::Esc);
        assert_eq!((selected_uid(&t), t.titles()), ("work", rows));
    }
}

#[test]
fn gf_on_a_match_comes_back_to_the_closed_family_of_a_search() {
    let mut t = families();
    t.keys("fwork");
    t.code(KeyCode::Enter);
    assert_eq!(t.titles(), ["Work trip"]);
    filter(&mut t, "passport");
    assert_eq!(selected_uid(&t), "work-pass");
    t.keys("gf");
    assert_eq!((t.list(), selected_uid(&t)), ("inbox", "work-pass"));
    t.back();
    assert_eq!(
        (&t.app.view, selected_uid(&t)),
        (&View::Search, "work-pass")
    );
    assert_eq!(t.app.query.text, "work");
    assert!(t.app.query.expansion.expanded.is_empty());
    assert!(t.app.expansion.expanded.is_empty());
    t.code(KeyCode::Esc);
    assert_eq!(t.titles(), ["Work trip"]);
}

#[test]
fn a_match_under_a_closed_parent_is_in_sight_and_gets_no_offer() {
    for filtered in [true, false] {
        let mut t = Tui::new(&[
            ("inbox", "trip", "Plan trip", due(0)),
            (
                "inbox",
                "pass",
                "Passport",
                format!("{}{}", under("trip"), due(0)),
            ),
        ]);
        if filtered {
            filter(&mut t, "passport");
        }
        t.select("Passport");
        // Due tomorrow, it is no row of its own in Today, but one of its closed parent's.
        t.keys("T");
        if filtered {
            assert!(!t.app.offers_follow(), "{}", t.said());
            assert_eq!(selected_uid(&t), "pass");
            t.keys("gf");
            assert_eq!((t.list(), selected_uid(&t)), ("inbox", "pass"));
            t.back();
            assert_eq!(selected_uid(&t), "pass");
        } else {
            assert!(t.app.offers_follow(), "{}", t.said());
        }
        assert!(t.app.expansion.expanded.is_empty());
    }
}

#[test]
fn a_new_subtask_that_the_filter_hides_is_offered_once_no_row_is_open() {
    let mut t = families();
    t.keys("3");
    filter(&mut t, "socks");
    t.keys("oShoes");
    t.code(KeyCode::Enter);
    // The next row is open and takes the keys.
    assert_eq!(t.said(), "Shoes · Added to Inbox · u undo");
    assert!(!t.app.offers_follow());
    t.code(KeyCode::Esc);
    assert_eq!(
        (t.titles(), selected_uid(&t)),
        (vec!["Socks".into()], "socks")
    );
    // From the card there is no next row.
    t.keys("oBoots");
    t.code(KeyCode::Tab);
    t.code(KeyCode::Enter);
    assert!(t.app.form.is_none(), "{:?}", t.app.form);
    assert_eq!(t.said(), "Boots · Added to Inbox · gf follow · u undo");
    assert!(t.app.offers_follow());
    assert_eq!(
        (t.titles(), selected_uid(&t)),
        (vec!["Socks".into()], "socks")
    );
    assert!(t.app.expansion.expanded.is_empty());
    t.keys("gf");
    assert_eq!((t.list(), t.selected()), ("inbox", "Boots"));
    assert!(t.titles().contains(&"Shoes".into()));
    t.back();
    assert_eq!(
        (t.titles(), selected_uid(&t)),
        (vec!["Socks".into()], "socks")
    );
    assert!(t.app.expansion.expanded.is_empty());
}

#[test]
fn a_matching_subtask_added_during_a_sync_gets_the_cursor_with_its_row() {
    let mut t = families();
    t.keys("3");
    filter(&mut t, "socks");
    let held = t.daemon.clone();
    let sync = held.hold_long(LongKind::Test);
    t.keys("aWarm socks");
    t.code(KeyCode::Enter);
    t.until("the pending row", |a| a.visible_rows().len() == 2);
    assert_eq!(t.selected(), "Warm socks");
    assert!(t.app.expansion.expanded.is_empty());
    t.code(KeyCode::Esc);
    assert_eq!(t.selected(), "Warm socks");
    drop(sync);
}

#[test]
fn a_subtask_that_leaves_a_tree_beside_its_closed_parent_is_offered() {
    let closed = format!(
        "{}STATUS:COMPLETED\r\nCOMPLETED:{}T080000Z\r\n",
        due(0),
        now().format("%Y%m%d")
    );
    let step = format!("{}{}", under("p"), due(0));
    let mut t = Tui::new(&[
        ("inbox", "p", "Pack", closed),
        ("inbox", "s", "Buy socks", step),
    ]);
    t.keys("f");
    t.keys("due:today");
    t.code(KeyCode::Enter);
    t.keys(":view tree");
    t.code(KeyCode::Enter);
    t.select("Buy socks");
    t.keys("T");
    assert_eq!(t.titles(), ["Pack"]);
    assert!(t.said().contains("gf follow"), "{}", t.said());
}
