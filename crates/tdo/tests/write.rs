//! Client write adaptation and representative TUI workflows against synthetic temp vdirs.
//! Exhaustive write semantics belong to twydo-core; queue/lifecycle semantics to the daemon.

mod common;

use std::fs;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use chrono::{TimeZone, Utc};
use common::WriteDaemon;
use tdo::write::Request;
use twydo_core::config::{Config, SyncConfig};
use twydo_core::edit::Op;
use twydo_core::views::Snapshot;
use twydo_daemon::server::lane::LongKind;

/// One-time task "A2".
const TASK_A: &str = "0a04f22aeb294b719633c978fe1975e5";

struct Env {
    dir: tempfile::TempDir,
}

impl Env {
    fn new() -> Env {
        let dir = tempfile::tempdir().unwrap();
        let vdir = dir.path().join("vdir");
        fs::create_dir_all(vdir.join("list1")).unwrap();
        fs::create_dir_all(vdir.join("list2")).unwrap();
        fs::write(vdir.join(format!("list1/{TASK_A}.ics")), format!(
            "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VTODO\r\nUID:{TASK_A}\r\nSUMMARY:A2\r\nEND:VTODO\r\nEND:VCALENDAR\r\n"
        )).unwrap();
        fs::write(vdir.join("list2/displayname"), "Two").unwrap();
        Env { dir }
    }

    fn vdir(&self) -> PathBuf {
        self.dir.path().join("vdir")
    }

    fn config(&self) -> Config {
        let mut cfg = Config::with_vdir(self.vdir());
        cfg.timezone = Some("America/New_York".into());
        cfg.state_dir = Some(self.dir.path().join("state"));
        cfg
    }

    fn snapshot(&self) -> Snapshot {
        Snapshot::new(twydo_core::vdir::load(&self.vdir()).unwrap(), self.config())
    }

    fn task_file(&self) -> PathBuf {
        self.vdir().join(format!("list1/{TASK_A}.ics"))
    }
}

fn now() -> chrono::DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 11, 4, 15, 0, 0).unwrap()
}

/// An isolated daemon and client.
fn writer(cfg: &Config) -> WriteDaemon {
    WriteDaemon::start(cfg.clone())
}

fn complete_a() -> Request {
    Request::Apply(Op::Complete { uid: TASK_A.into() })
}

#[test]
fn complete_then_undo_then_redo() {
    let env = Env::new();
    let original = fs::read(env.task_file()).unwrap();
    let w = writer(&env.config());
    assert_eq!(w.run_fresh(&complete_a()), Ok("done".into()));
    assert!(
        String::from_utf8(fs::read(env.task_file()).unwrap())
            .unwrap()
            .contains("STATUS:COMPLETED")
    );
    assert_eq!(w.run_fresh(&Request::Undo), Ok("undone: A2".into()));
    assert_eq!(fs::read(env.task_file()).unwrap(), original);
    assert_eq!(w.run_fresh(&Request::Redo), Ok("redone: A2".into()));
    assert_ne!(fs::read(env.task_file()).unwrap(), original);
}

/// Review Focus 1 through the form: a sync that lands while the form is open (here, a
/// phone edit of the title) must make the save fail as stale, not overwrite it.
#[test]
fn sync_while_form_open_is_stale_not_overwritten() {
    use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use tdo::app::{App, Outcome};
    let env = Env::new();
    let w = writer(&env.config());
    let tz = chrono_tz::America::New_York;
    let mut app = App::new(env.snapshot(), now().with_timezone(&tz));
    app.handle_key(KeyEvent::new(KeyCode::Char('2'), KeyModifiers::NONE));
    let row = app
        .visible_rows()
        .iter()
        .position(|r| app.snapshot.tasks[r.task].uid == TASK_A)
        .unwrap();
    app.cursor = row;
    app.handle_key(KeyEvent::new(KeyCode::Char('i'), KeyModifiers::NONE));
    // Title, List, Due, then Start.
    for _ in 0..3 {
        app.handle_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE));
    }
    // Start = "3d".
    app.handle_key(KeyEvent::new(KeyCode::Char('3'), KeyModifiers::NONE));
    app.handle_key(KeyEvent::new(KeyCode::Char('d'), KeyModifiers::NONE));

    // The form was planned on this view.
    let planned = w.revision();
    // The phone renames the task; the sync lands and the watcher reloads.
    let synced = String::from_utf8(fs::read(env.task_file()).unwrap())
        .unwrap()
        .replace("SUMMARY:A2", "SUMMARY:From phone");
    fs::write(env.task_file(), &synced).unwrap();
    app.reload(w.snapshot());

    let Outcome::Write(req) = app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE))
    else {
        panic!("expected a write");
    };
    let result = w.run_at(planned, &req);
    assert!(
        result
            .as_ref()
            .is_err_and(|e| e.contains("changed on disk")),
        "{result:?}"
    );
    assert_eq!(fs::read_to_string(env.task_file()).unwrap(), synced);

    app.write_finished(result);
    let f = app.form.as_ref().expect("form stays open");
    assert_eq!(
        f.title, "From phone",
        "the form now shows the synced version"
    );
    // What the user typed is kept on top of it (#110), so `Esc` would still ask.
    assert_eq!(f.start, "3d");
    assert!(f.is_dirty());
    let error = f.error.as_deref().unwrap();
    assert!(error.contains("changed on disk"), "{error}");
    assert!(
        error.ends_with("the saved version with your changes"),
        "{error}"
    );

    // Saving again now applies against the version the user can see.
    let Outcome::Write(req) = app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE))
    else {
        panic!("expected a write");
    };
    assert_eq!(w.run(&req), Ok("saved".into()));
    let text = fs::read_to_string(env.task_file()).unwrap();
    assert!(text.contains("SUMMARY:From phone"), "{text}");
    // The typed Start (3d) is stored as a date.
    assert!(text.contains("DTSTART;VALUE=DATE:20261107"), "{text}");
}

fn sync_config(env: &Env) -> Config {
    let mut cfg = env.config();
    cfg.sync = Some(SyncConfig::default());
    cfg
}

/// A recovery is a job: during a sync it waits for the lane and runs after it (the backup
/// here does not exist, so the job then fails with its own reason, not "try again").
#[test]
fn recover_during_a_sync_runs_after_it() {
    let env = Env::new();
    let cfg = sync_config(&env);
    let w = writer(&cfg);
    let sync = w.handle.hold_long(LongKind::Test);
    let req = Request::Recover {
        backup: "any-backup".into(),
        to: "list1".into(),
    };
    let (caller, session) = (w.client.caller(), w.client.session().unwrap());
    let based_on = twydo_daemon::protocol::methods::BasedOn {
        epoch: w.epoch.clone(),
        revision: w.revision(),
    };
    let snap = w.fetch();
    let started = Instant::now();
    let job = std::thread::spawn(move || {
        tdo::write::execute(&caller, &session, &based_on, &snap, &req, "recover-1")
    });
    std::thread::sleep(Duration::from_millis(300));
    assert!(!job.is_finished(), "the recovery ran during the sync");
    drop(sync);
    let err = job.join().unwrap().unwrap_err();
    assert!(started.elapsed() >= Duration::from_millis(250));
    assert!(!err.contains("try again"), "{err}");
}

/// Writes a synthetic checklist with two open items and one completed item into list1.
fn add_family(env: &Env) {
    let task = |uid: &str, title: &str, extra: &str| {
        format!(
            "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//synthetic//EN\r\nBEGIN:VTODO\r\n\
             UID:{uid}\r\nSUMMARY:{title}\r\n{extra}END:VTODO\r\nEND:VCALENDAR\r\n"
        )
    };
    let dir = env.vdir().join("list1");
    let files = [
        (
            "fam-p",
            task("fam-p", "Synthetic parent", "STATUS:NEEDS-ACTION\r\n"),
        ),
        (
            "fam-1",
            task(
                "fam-1",
                "Synthetic one",
                "RELATED-TO;RELTYPE=PARENT:fam-p\r\nSTATUS:NEEDS-ACTION\r\n",
            ),
        ),
        (
            "fam-2",
            task(
                "fam-2",
                "Synthetic two",
                "RELATED-TO;RELTYPE=PARENT:fam-p\r\nSTATUS:NEEDS-ACTION\r\n",
            ),
        ),
        (
            "fam-3",
            task(
                "fam-3",
                "Synthetic three",
                "RELATED-TO;RELTYPE=PARENT:fam-p\r\nSTATUS:COMPLETED\r\nCOMPLETED:20261104T120000Z\r\n",
            ),
        ),
    ];
    for (name, body) in files {
        fs::write(dir.join(format!("{name}.ics")), body).unwrap();
    }
}

/// The `Enter` chain against a real store (test mode): each row writes one item under the
/// parent; once the parent is deleted elsewhere, the next save is refused, the row closes,
/// and the items already saved stay (Review Focus 5).
#[test]
fn enter_chain_writes_items_until_the_parent_is_gone() {
    use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use tdo::app::{App, Outcome};
    let key = |c: KeyCode| KeyEvent::new(c, KeyModifiers::NONE);
    let env = Env::new();
    add_family(&env);
    let cfg = env.config();
    let w = writer(&cfg);
    let tz = chrono_tz::America::New_York;
    let mut app = App::new(env.snapshot(), now().with_timezone(&tz));
    app.handle_key(key(KeyCode::Char('2')));
    app.cursor = app
        .visible_rows()
        .iter()
        .position(|r| app.snapshot.tasks[r.task].uid == "fam-p")
        .unwrap();
    app.handle_key(key(KeyCode::Char('a')));
    let save = |app: &mut App, title: &str| {
        for c in title.chars() {
            app.handle_key(key(KeyCode::Char(c)));
        }
        let Outcome::Write(req) = app.handle_key(key(KeyCode::Enter)) else {
            panic!("expected a write");
        };
        let result = w.run(&req);
        if result.is_err() {
            app.write_refused();
        }
        app.reload(w.snapshot());
        app.write_finished(result);
    };
    save(&mut app, "Socks");
    let socks = app
        .snapshot
        .tasks
        .iter()
        .find(|t| t.summary == "Socks")
        .unwrap();
    assert_eq!(socks.parent.as_deref(), Some("fam-p"));
    let socks = socks.uid.clone();
    let row = app.new_row.as_ref().expect("the next row opens");
    assert_eq!(row.anchor.as_deref(), Some(socks.as_str()));

    // Every save uses the same second. Position metadata still keeps entry order,
    // and the chain opens at the end even though the titles would sort differently.
    save(&mut app, "Hat");
    save(&mut app, "Able");
    let p = app.snapshot.find("fam-p").unwrap();
    let items: Vec<_> = app
        .visible_rows()
        .iter()
        .filter(|r| r.depth > 0 && app.snapshot.parent(r.task) == Some(p))
        .map(|r| &app.snapshot.tasks[r.task])
        .collect();
    assert_eq!(
        items.iter().map(|t| t.summary.as_str()).collect::<Vec<_>>(),
        ["Synthetic one", "Synthetic two", "Socks", "Hat", "Able"]
    );
    assert_eq!(
        items[2..]
            .iter()
            .map(|t| t.order.unwrap())
            .collect::<Vec<_>>(),
        [1, 2, 3]
    );
    assert!(
        app.visible_rows()
            .iter()
            .any(|r| { r.depth == 0 && app.snapshot.tasks[r.task].uid == "fam-3" }),
        "the completed item remains visible separately in Done"
    );
    assert_eq!(
        app.new_row.as_ref().unwrap().anchor.as_deref(),
        Some(items.last().unwrap().uid.as_str())
    );

    fs::remove_file(env.vdir().join("list1/fam-p.ics")).unwrap();
    app.reload(w.snapshot());
    save(&mut app, "Gone");
    assert!(app.new_row.is_none(), "the row closes");
    assert_eq!(app.message.as_deref(), Some("parent not found"));
    assert!(app.snapshot.find(&socks).is_some(), "the saved item stays");
    assert!(!app.snapshot.tasks.iter().any(|t| t.summary == "Gone"));
}

#[test]
fn capability_move_card_save_is_atomic_and_retains_refused_text() {
    use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use tdo::app::{App, Outcome};
    let env = Env::new();
    let original = fs::read(env.task_file()).unwrap();
    let tz = chrono_tz::America::New_York;
    let mut app = App::new(env.snapshot(), now().with_timezone(&tz));
    app.handle_key(KeyEvent::new(KeyCode::Char('2'), KeyModifiers::NONE));
    app.cursor = app
        .visible_rows()
        .iter()
        .position(|r| app.snapshot.tasks[r.task].uid == TASK_A)
        .unwrap();
    app.handle_key(KeyEvent::new(KeyCode::Char('i'), KeyModifiers::NONE));
    app.form.as_mut().unwrap().title = "Synthetic moved title".into();
    app.form.as_mut().unwrap().list = "list2".into();
    let Outcome::Write(req) = app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE))
    else {
        panic!("expected card save");
    };
    let w = writer(&env.config());
    let result = w.run(&req);
    assert!(result.is_ok(), "{result:?}");
    assert!(!env.task_file().exists());
    assert!(
        env.snapshot()
            .tasks
            .iter()
            .any(|t| t.collection == "list2" && t.summary == "Synthetic moved title")
    );
    w.run_fresh(&Request::Undo).unwrap();
    assert_eq!(fs::read(env.task_file()).unwrap(), original);
}

#[test]
fn capability_move_refused_schedule_keeps_card_text() {
    use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use tdo::app::{App, Outcome};
    let env = Env::new();
    let original = fs::read(env.task_file()).unwrap();
    let mut app = App::new(
        env.snapshot(),
        now().with_timezone(&chrono_tz::America::New_York),
    );
    app.handle_key(KeyEvent::new(KeyCode::Char('2'), KeyModifiers::NONE));
    app.cursor = app
        .visible_rows()
        .iter()
        .position(|r| app.snapshot.tasks[r.task].uid == TASK_A)
        .unwrap();
    app.handle_key(KeyEvent::new(KeyCode::Char('i'), KeyModifiers::NONE));
    let f = app.form.as_mut().unwrap();
    f.title = "Synthetic retained title".into();
    f.list = "list2".into();
    f.due = "2026-11-10".into();
    f.start = "2026-11-12".into();
    f.repeat = "daily until 2026-12-01".into();
    let Outcome::Write(req) = app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE))
    else {
        panic!("expected proposed save");
    };
    let w = writer(&env.config());
    let result = w.run(&req);
    assert!(result.is_err(), "{result:?}");
    app.write_finished(result);
    let f = app.form.as_ref().unwrap();
    assert_eq!(f.title, "Synthetic retained title");
    assert_eq!(f.list, "list2");
    assert_eq!(f.repeat, "daily until 2026-12-01");
    assert_eq!(fs::read(env.task_file()).unwrap(), original);
    assert!(
        !fs::read_dir(env.vdir().join("list2")).unwrap().any(|p| p
            .unwrap()
            .path()
            .extension()
            .is_some_and(|e| e == "ics"))
    );
}

/// The text of a stale refusal comes from the client's own titles; any other refusal keeps the
/// daemon's message, and so does a stale one whose task the client does not know.
#[test]
fn refusal_text_names_the_task_by_the_clients_title() {
    use twydo_daemon::protocol::rpc::{ErrorKind, RpcError};
    let mut stale = RpcError::refused(ErrorKind::Stale, "the daemon's words");
    stale.data.as_mut().unwrap().uid = Some("u1".into());
    let title = |uid: &str| (uid == "u1").then(|| "Mine".to_string());
    assert_eq!(
        tdo::write::refusal_text(&stale, title),
        "\"Mine\" changed on disk; reload and try again"
    );
    assert_eq!(
        tdo::write::refusal_text(&stale, |_| None),
        "the daemon's words"
    );
    let other = RpcError::refused(ErrorKind::Blocked, "blocked");
    assert_eq!(tdo::write::refusal_text(&other, title), "blocked");
}
