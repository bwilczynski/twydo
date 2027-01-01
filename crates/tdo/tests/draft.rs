//! What the new row and the new task's card say of the task before it is saved: the status line,
//! Details, and that both agree with what a real write gives. Synthetic names; Monday
//! 2026-11-02 10:00 in Warsaw.

mod common;

use std::fs;

use chrono::{DateTime, TimeZone};
use chrono_tz::Tz;
use common::WriteDaemon;
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::buffer::Buffer;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use tdo::app::{App, Outcome, Pane};
use tdo::ui::draw;
use twydo_core::config::{Config, ListPrefs, StorageFormat};
use twydo_core::filters::Filter;
use twydo_core::model::Task;
use twydo_core::store::queue;
use twydo_core::views::{NEXT_7_DAYS, View};

const WARSAW: Tz = chrono_tz::Europe::Warsaw;

fn now() -> DateTime<Tz> {
    WARSAW.with_ymd_and_hms(2026, 11, 2, 10, 0, 0).unwrap()
}

struct Env {
    _tmp: tempfile::TempDir,
    cfg: Config,
}

impl Env {
    /// Lists `inbox` and `work`: an overdue book and a trip with two subtasks, one of them due.
    fn new() -> Env {
        let tmp = tempfile::tempdir().unwrap();
        let vdir = tmp.path().join("vdir");
        for (list, uid, rest) in [
            (
                "inbox",
                "Renew library books",
                "DUE;VALUE=DATE:20261101\r\n",
            ),
            ("work", "Plan trip", "DUE;VALUE=DATE:20261103\r\n"),
            (
                "work",
                "Book hotel",
                "DUE;VALUE=DATE:20261102\r\nRELATED-TO:Plan trip\r\nX-TWYDO-ORDER:1\r\n",
            ),
            (
                "work",
                "Pack bags",
                "RELATED-TO:Plan trip\r\nX-TWYDO-ORDER:2\r\n",
            ),
        ] {
            fs::create_dir_all(vdir.join(list)).unwrap();
            let file = vdir
                .join(list)
                .join(format!("{}.ics", uid.replace(' ', "-")));
            let body = format!(
                "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//twydo test//EN\r\nBEGIN:VTODO\r\n\
                 UID:{uid}\r\nSUMMARY:{uid}\r\n{rest}END:VTODO\r\nEND:VCALENDAR\r\n"
            );
            fs::write(file, body).unwrap();
        }
        let mut cfg = Config::with_vdir(vdir);
        cfg.timezone = Some("Europe/Warsaw".into());
        cfg.state_dir = Some(tmp.path().join("state"));
        cfg.storage.format = StorageFormat::New;
        Env { _tmp: tmp, cfg }
    }

    fn app(&self, view: View) -> App {
        let vdir = &self.cfg.vdir;
        let report = twydo_core::vdir::load_as(vdir, StorageFormat::New, WARSAW).unwrap();
        let mut a = App::new(queue::view(report, self.cfg.clone()), now());
        a.view = view;
        a.focus = Pane::Tasks;
        a.expansion.open("Plan trip");
        a
    }
}

fn key(c: char) -> KeyEvent {
    KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE)
}

fn code(c: KeyCode) -> KeyEvent {
    KeyEvent::new(c, KeyModifiers::NONE)
}

fn press(a: &mut App, keys: &str) -> Outcome {
    let mut last = Outcome::Continue;
    for c in keys.chars() {
        last = a.handle_key(key(c));
    }
    last
}

fn tab(a: &mut App, times: usize) {
    for _ in 0..times {
        a.handle_key(code(KeyCode::Tab));
    }
}

fn select(a: &mut App, title: &str) {
    let rows = a.visible_rows();
    let at = |r: &twydo_core::views::Row| a.snapshot.tasks[r.task].summary == title;
    a.cursor = rows.iter().position(at).expect("a row");
}

fn frame(a: &mut App, w: u16) -> Buffer {
    a.resize(w, 30);
    let mut term = Terminal::new(TestBackend::new(w, 30)).unwrap();
    term.draw(|f| draw(f, a)).unwrap();
    term.backend().buffer().clone()
}

fn cells(buf: &Buffer, from: u16, y: u16) -> String {
    let row: String = (from..buf.area.width)
        .map(|x| buf[(x, y)].symbol())
        .collect();
    row.trim_end().to_string()
}

fn status(a: &mut App, w: u16) -> String {
    cells(&frame(a, w), 0, 29)
}

/// The lines of the Details pane at 120 columns, without its border and the empty ones.
fn details(a: &mut App) -> Vec<String> {
    let buf = frame(a, 120);
    let left = (1..120)
        .rev()
        .find(|&x| buf[(x, 0)].symbol() == "╭")
        .unwrap();
    (1..28)
        .map(|y| cells(&buf, left, y))
        .map(|l| l.trim_matches(['│', ' ']).to_string())
        .filter(|l| !l.is_empty())
        .collect()
}

/// Save what is open and check the draft against the task written, and what it says of the
/// view against the reloaded one.
fn save_and_compare(env: &Env, a: &mut App, save: KeyEvent) -> Task {
    let draft = a.draft().expect("a draft");
    assert_eq!(draft.unread, []);
    let before: Vec<String> = a.snapshot.tasks.iter().map(|t| t.uid.clone()).collect();
    let Outcome::Write(request) = a.handle_key(save) else {
        panic!("nothing written: {:?} {:?}", a.new_row, a.form)
    };
    let daemon = WriteDaemon::start(env.cfg.clone());
    daemon.run(&request).unwrap();
    a.reload(daemon.snapshot());
    let idx = (0..a.snapshot.tasks.len())
        .find(|&i| !before.contains(&a.snapshot.tasks[i].uid))
        .expect("the new task");
    let saved = a.snapshot.tasks[idx].clone();
    let shown = a.visible_rows().iter().any(|r| r.task == idx);
    assert_eq!(draft.hidden.is_none(), shown, "{:?}", draft.hidden);
    // What only a file has.
    let task = Task {
        uid: saved.uid.clone(),
        path: saved.path.clone(),
        created: saved.created.clone(),
        last_modified: saved.last_modified.clone(),
        order: saved.order,
        ..draft.task
    };
    assert_eq!(task, saved);
    saved
}

fn ctrl_s() -> KeyEvent {
    KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL)
}

#[test]
fn an_undated_row_in_next_7_days_says_it_will_not_be_shown() {
    let env = Env::new();
    let mut a = env.app(NEXT_7_DAYS);
    select(&mut a, "Renew library books");
    press(&mut a, "oCheck filter");
    let line = "inbox · No due date · Next 7 Days needs a due date · Tab card";
    assert!(status(&mut a, 80).contains(line), "{}", status(&mut a, 80));
    let wide = status(&mut a, 120);
    assert!(
        wide.contains(&format!("{line}  Enter save  Esc cancel")),
        "{wide}"
    );
    assert_eq!(
        details(&mut a),
        [
            "Check filter",
            "List    inbox",
            "Due     No due date",
            "! Next 7 Days needs a due date",
        ]
    );
    let saved = save_and_compare(&env, &mut a, code(KeyCode::Enter));
    assert_eq!((saved.collection.as_str(), saved.due), ("inbox", None));
}

#[test]
fn a_row_in_today_says_it_is_due_today() {
    let env = Env::new();
    let mut a = env.app(View::Today);
    select(&mut a, "Renew library books");
    press(&mut a, "oWater plants");
    for w in [80, 120] {
        let s = status(&mut a, w);
        assert!(
            s.contains("inbox · Due Today · Enter save  Tab more  Esc cancel"),
            "{s}"
        );
    }
    assert_eq!(
        details(&mut a),
        ["Water plants", "List    inbox", "Due     Today"]
    );
    assert!(
        save_and_compare(&env, &mut a, code(KeyCode::Enter))
            .due
            .is_some()
    );
}

#[test]
fn a_sibling_subtask_names_its_parent() {
    // Beneath its expanded parent it is shown without a date.
    let env = Env::new();
    let mut a = env.app(NEXT_7_DAYS);
    select(&mut a, "Book hotel");
    press(&mut a, "oBook train");
    assert_eq!(a.draft().unwrap().hidden, None);
    save_and_compare(&env, &mut a, code(KeyCode::Enter));

    let env = Env::new();
    let mut a = env.app(NEXT_7_DAYS);
    a.expansion = Default::default();
    select(&mut a, "Book hotel");
    press(&mut a, "oBook train");
    for w in [80, 120] {
        let s = status(&mut a, w);
        assert!(
            s.contains("Under Plan trip · No due date · Next 7 Days needs a due date · Tab card"),
            "{s}"
        );
    }
    assert_eq!(
        details(&mut a),
        [
            "Book train",
            "List    work",
            "Parent  Plan trip",
            "Due     No due date",
            "! Next 7 Days needs a due date",
        ]
    );
    let saved = save_and_compare(&env, &mut a, code(KeyCode::Enter));
    assert_eq!(saved.parent.as_deref(), Some("Plan trip"));

    // In Today the sibling is due today and shown.
    let env = Env::new();
    let mut a = env.app(View::Today);
    select(&mut a, "Book hotel");
    press(&mut a, "OBook train");
    let s = status(&mut a, 80);
    assert!(
        s.contains("Under Plan trip · Due Today · Enter save"),
        "{s}"
    );
    save_and_compare(&env, &mut a, code(KeyCode::Enter));
}

#[test]
fn the_card_is_followed_and_the_reason_goes_with_a_date() {
    let env = Env::new();
    let mut a = env.app(NEXT_7_DAYS);
    press(&mut a, "oCall bank");
    tab(&mut a, 1);
    let s = status(&mut a, 80);
    assert!(s.contains("Next 7 Days needs a due date · "), "{s}");
    tab(&mut a, 1);
    // Half a word is no date, and says nothing of the view.
    press(&mut a, "tomor");
    assert_eq!(
        details(&mut a),
        ["Call bank", "List    inbox", "Due     can't be read yet"]
    );
    assert!(!status(&mut a, 120).contains("Next 7 Days needs"));
    press(&mut a, "row");
    assert_eq!(
        details(&mut a),
        ["Call bank", "List    inbox", "Due     Tomorrow"]
    );
    assert!(!status(&mut a, 120).contains("Next 7 Days needs"));
    tab(&mut a, 1);
    press(&mut a, "today");
    tab(&mut a, 1);
    press(&mut a, "every week");
    tab(&mut a, 2);
    a.form.as_mut().unwrap().set_notes("Ask about fees".into());
    a.form.as_mut().unwrap().tags.text = "money, phone".into();
    let shown = details(&mut a);
    for line in [
        "Start   Today",
        "Tags    #money #phone",
        "── Notes ──",
        "Ask about fees",
    ] {
        assert!(shown.iter().any(|l| l == line), "{line}: {shown:?}");
    }
    assert!(shown.iter().any(|l| l.starts_with("Repeat  ")), "{shown:?}");
    let saved = save_and_compare(&env, &mut a, ctrl_s());
    assert!(saved.rrule.is_some() && saved.tags.len() == 2);
}

#[test]
fn a_repeat_without_a_date_says_what_it_needs() {
    let env = Env::new();
    let mut a = env.app(View::All);
    press(&mut a, "oCall bank");
    a.handle_key(code(KeyCode::Tab));
    a.form.as_mut().unwrap().repeat = "every week".into();
    let shown = details(&mut a);
    // It wraps in the pane.
    let shown = shown.join(" ");
    assert!(
        shown.contains("Repeat  set a due or start date first"),
        "{shown}"
    );
}

#[test]
fn each_view_gives_its_reason() {
    let reason = |a: &App| a.draft().unwrap().hidden;
    let card = |a: &mut App, change: &dyn Fn(&mut tdo::form::EditForm)| {
        press(a, "oCall bank");
        a.handle_key(code(KeyCode::Tab));
        change(a.form.as_mut().unwrap());
    };

    let mut env = Env::new();
    for (view, change, want) in [
        (NEXT_7_DAYS, "2026-12-20", "due after Next 7 Days"),
        (
            View::Today,
            "tomorrow",
            "Today needs a due or start date by today",
        ),
    ] {
        let mut a = env.app(view);
        card(&mut a, &|f| f.due = change.into());
        assert_eq!(reason(&a).as_deref(), Some(want));
        save_and_compare(&env, &mut a, ctrl_s());
    }

    let mut a = env.app(View::Done);
    press(&mut a, "oCall bank");
    let want = "Done shows only closed tasks";
    assert_eq!(reason(&a).as_deref(), Some(want));

    let mut a = env.app(View::List("work".into()));
    press(&mut a, "gg");
    card(&mut a, &|f| f.set_list("inbox".into()));
    assert_eq!(reason(&a).as_deref(), Some("not in the open list"));
    save_and_compare(&env, &mut a, ctrl_s());

    // The `/` filter, until the title matches it.
    let mut a = env.app(View::All);
    a.search = Some("book".into());
    press(&mut a, "gg");
    press(&mut a, "oCall");
    assert_eq!(reason(&a).as_deref(), Some("does not match /book"));
    press(&mut a, " the Bookshop");
    assert_eq!(reason(&a), None);
    save_and_compare(&env, &mut a, code(KeyCode::Enter));

    let list = Filter {
        name: "Calls".into(),
        query: "call is:open".into(),
    };
    env.cfg.filters.list = vec![list];
    let mut a = env.app(View::Filter("Calls".into()));
    press(&mut a, "oVisit");
    assert_eq!(reason(&a).as_deref(), Some("does not match this filter"));
    press(&mut a, " or call");
    assert_eq!(reason(&a), None);
    save_and_compare(&env, &mut a, code(KeyCode::Enter));

    let mut a = env.app(View::Today);
    press(&mut a, "ftrain");
    a.handle_key(code(KeyCode::Enter));
    press(&mut a, "oVisit");
    assert_eq!(reason(&a).as_deref(), Some("does not match the search"));

    let hidden = ListPrefs {
        show_in_today: false,
        ..ListPrefs::default()
    };
    env.cfg.lists.insert("inbox".into(), hidden);
    let mut a = env.app(View::Today);
    // With no row selected the task goes to the default list; the view's reason comes first.
    a.search = Some("nothing here".into());
    press(&mut a, "oCall bank");
    assert_eq!(reason(&a).as_deref(), Some("Today leaves out inbox"));
    save_and_compare(&env, &mut a, code(KeyCode::Enter));
}

#[test]
fn a_draft_hides_once_its_collapsed_parent_is_open_again() {
    let env = Env::new();
    let mut a = env.app(View::List("work".into()));
    a.expansion = Default::default();
    let hotel = a.snapshot.find("Book hotel").unwrap();
    let parent = a.snapshot.parent(hotel).unwrap();
    let open = a.snapshot.tasks[parent].clone();
    // An open subtask of a closed parent has a row of its own, and so has one added there.
    let due = a.snapshot.tasks[hotel].due.clone();
    a.snapshot.tasks[parent].status = twydo_core::model::Status::Completed;
    a.snapshot.tasks[parent].completed = due;
    select(&mut a, "Book hotel");
    press(&mut a, "oBook train");
    assert_eq!(a.draft().unwrap().hidden, None);
    a.snapshot.tasks[parent] = open;
    let why = a.draft().unwrap().hidden;
    assert_eq!(why.as_deref(), Some("its parent is collapsed"));
}

#[test]
fn esc_brings_the_selected_task_back() {
    let env = Env::new();
    let mut a = env.app(NEXT_7_DAYS);
    select(&mut a, "Renew library books");
    let before = details(&mut a);
    assert_eq!(before[0], "Renew library books");
    press(&mut a, "o");
    assert_eq!(details(&mut a)[0], "New task");
    assert_eq!(a.handle_key(code(KeyCode::Esc)), Outcome::Continue);
    assert_eq!(details(&mut a), before);

    press(&mut a, "oCheck filter");
    tab(&mut a, 1);
    assert_eq!(details(&mut a)[0], "Check filter");
    a.handle_key(code(KeyCode::Esc));
    a.handle_key(key('y'));
    assert!(a.form.is_none());
    assert_eq!(details(&mut a), before);
}

#[test]
fn the_card_of_an_existing_task_changes_nothing_beside_it() {
    let env = Env::new();
    let mut a = env.app(NEXT_7_DAYS);
    select(&mut a, "Renew library books");
    let before = details(&mut a);
    press(&mut a, "i");
    press(&mut a, " today");
    assert!(a.form.is_some() && a.draft().is_none());
    assert_eq!(details(&mut a), before);
    let s = status(&mut a, 120);
    assert!(
        s.contains("Tasks · Tab next field  Enter save  Esc cancel"),
        "{s}"
    );
}

#[test]
fn the_reason_goes_before_the_sync_state_and_a_long_name() {
    let env = Env::new();
    let mut a = env.app(NEXT_7_DAYS);
    a.expansion = Default::default();
    let trip = a.snapshot.find("Plan trip").unwrap();
    a.snapshot.tasks[trip].summary = "Plan the long summer trip to the mountains".into();
    a.set_sync(Some(common::client_sync(&twydo_core::sync::SyncSummary {
        status: twydo_core::sync::status::SyncStatus {
            last_error: Some("the server at the other end did not answer in time".into()),
            ..Default::default()
        },
        pending: 0,
        conflicts: Vec::new(),
        off: false,
        queued: 0,
    })));
    assert!(status(&mut a, 80).contains("sync failed"));
    select(&mut a, "Book hotel");
    press(&mut a, "oBook train");
    let facts = "… · No due date · Next 7 Days needs a due date · Tab card";
    let s = status(&mut a, 80);
    assert!(s.contains("Under Plan the") && s.contains(facts), "{s}");
    tab(&mut a, 1);
    let s = status(&mut a, 80);
    assert!(s.contains("Next 7 Days needs a due date"), "{s}");
    // No width panics or loses the line altogether.
    a.handle_key(code(KeyCode::Esc));
    a.handle_key(key('y'));
    press(&mut a, "o");
    for w in 1..80 {
        status(&mut a, w);
    }
}

#[test]
fn a_repeat_beside_an_unreadable_date_stays_as_typed() {
    let env = Env::new();
    let mut a = env.app(View::All);
    press(&mut a, "oCall bank");
    tab(&mut a, 1);
    a.form.as_mut().unwrap().due = "tomor".into();
    a.form.as_mut().unwrap().repeat = "every week".into();
    let shown = details(&mut a);
    for line in ["Due     can't be read yet", "Repeat  every week"] {
        assert!(shown.iter().any(|l| l == line), "{shown:?}");
    }
    // Tags keep their own reason.
    let tags: Vec<String> = (0..21).map(|n| format!("t{n}")).collect();
    a.form.as_mut().unwrap().tags.text = tags.join(", ");
    let shown = details(&mut a).join(" ");
    assert!(shown.contains("Tags    a task has at most 20"), "{shown}");
    a.form.as_mut().unwrap().tags.text.clear();
    a.form.as_mut().unwrap().repeat = "every wee".into();
    let shown = details(&mut a);
    assert!(
        shown.iter().any(|l| l == "Repeat  can't be read yet"),
        "{shown:?}"
    );
}

#[test]
fn a_view_without_a_working_query_does_not_blame_the_title() {
    let mut env = Env::new();
    env.cfg.filters.list = vec![Filter {
        name: "Bad".into(),
        query: "list:gone".into(),
    }];
    let mut a = env.app(View::Filter("Bad".into()));
    press(&mut a, "oCall");
    let why = a.draft().unwrap().hidden;
    assert_eq!(why.as_deref(), Some("this filter has an error"));

    let mut a = env.app(View::Today);
    press(&mut a, "f");
    a.handle_key(code(KeyCode::Enter));
    press(&mut a, "oCall");
    let why = a.draft().unwrap().hidden;
    assert_eq!(why.as_deref(), Some("the search is empty"));
}

#[test]
fn questions_and_help_on_a_new_card_keep_the_line() {
    let env = Env::new();
    let mut a = env.app(NEXT_7_DAYS);
    press(&mut a, "oCall");
    tab(&mut a, 1);
    a.handle_key(code(KeyCode::Esc));
    let s = status(&mut a, 80);
    assert!(
        s.contains("Discard changes?  y discard  n/Esc keep editing") && !s.contains("needs a due"),
        "{s}"
    );
    a.handle_key(key('n'));
    tab(&mut a, 1);
    press(&mut a, "?");
    let s = status(&mut a, 80);
    assert!(
        s.contains("?/Esc hide help") && !s.contains("needs a due"),
        "{s}"
    );
}

#[test]
fn names_are_measured_as_they_are_drawn() {
    // Two letters that join into one cell when measured together, and are drawn in two.
    let wide = "\u{644}\u{627}".repeat(20);
    let mut env = Env::new();
    let mut a = env.app(NEXT_7_DAYS);
    a.expansion = Default::default();
    let trip = a.snapshot.find("Plan trip").unwrap();
    a.snapshot.tasks[trip].summary = wide;
    select(&mut a, "Book hotel");
    press(&mut a, "oBook train");
    let s = status(&mut a, 80);
    assert!(
        s.contains("… · No due date · Next 7 Days needs a due date · Tab card"),
        "{s}"
    );

    // One quoted in the reason leaves the key its place.
    let hidden = ListPrefs {
        show_in_all: false,
        ..ListPrefs::default()
    };
    env.cfg.lists.insert("inbox".into(), hidden);
    let mut a = env.app(NEXT_7_DAYS);
    a.search = Some("nothing here".into());
    let inbox = a.snapshot.collections.iter_mut().find(|c| c.id == "inbox");
    // 16 cells measured together, 32 as drawn.
    inbox.unwrap().display_name = Some("\u{644}\u{627}".repeat(16));
    press(&mut a, "oCall bank");
    let s = status(&mut a, 80);
    assert!(
        s.contains("Next 7 Days leaves out ") && s.contains("… · Tab card"),
        "{s}"
    );
}

#[test]
fn a_refused_save_says_why_before_the_sync_state() {
    let env = Env::new();
    let mut a = env.app(NEXT_7_DAYS);
    a.set_sync(Some(common::client_sync(&twydo_core::sync::SyncSummary {
        status: twydo_core::sync::status::SyncStatus {
            last_error: Some("the server at the other end did not answer in time".into()),
            ..Default::default()
        },
        pending: 0,
        conflicts: Vec::new(),
        off: false,
        queued: 0,
    })));
    press(&mut a, "oCall bank");
    a.handle_key(code(KeyCode::Enter));
    a.write_finished(Err("disk full: nothing was written".into()));
    for w in [80, 100, 120] {
        let s = status(&mut a, w);
        let line = "disk full: nothing was written · Enter save  Esc cancel";
        assert!(s.contains(line), "{w}: {s}");
    }
    // The keys go before the reason.
    let s = status(&mut a, 45);
    assert!(s.contains("disk full: nothing was written"), "{s}");
    for w in 1..45 {
        status(&mut a, w);
    }
}
