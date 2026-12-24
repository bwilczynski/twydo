//! The TUI loop on the link, driven without a terminal against an in-process daemon. Every
//! test has its own socket; content is synthetic and no real vdirsyncer runs.

mod common;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use chrono::Utc;
use common::TestEnv;
use ratatui::crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
use tdo::app::{App, Pane, SYNC_DONE};
use tdo::form::Field;
use tdo::term::link::{Connector, Link};
use tdo::term::{Flow, Session, first_app, step, unit_notice};
use twydo_daemon::client::Client;
use twydo_daemon::protocol::events::Cause;
use twydo_daemon::protocol::methods::{HelloParams, Instance};
use twydo_daemon::server::DaemonHandle;
use twydo_daemon::server::lane::LongKind;

const BOUND: Duration = Duration::from_secs(20);

fn task_ics(uid: &str, summary: &str) -> String {
    format!(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//synthetic//EN\r\nBEGIN:VTODO\r\nUID:{uid}\r\n\
         SUMMARY:{summary}\r\nEND:VTODO\r\nEND:VCALENDAR\r\n"
    )
}

/// A link that connects to `socket` as `instance`; no daemon is started for it and no
/// configuration is read.
fn link_to(socket: PathBuf, instance: Instance) -> Link {
    let connect: Connector = Box::new(move |session| {
        let hello = HelloParams {
            client: "tui-test".into(),
            version: "0".into(),
            protocol: twydo_daemon::PROTOCOL,

            session,
            instance: instance.clone(),
        };
        Client::connect(&socket, hello)
            .map_err(|e| tdo::client::ConnectError::Unavailable(e.to_string()))
    });
    Link::start_with(connect)
}

/// An app on the first snapshot of the daemon for `env`, and its session.
fn open(env: &TestEnv) -> (App, Session) {
    let link = link_to(env.socket(), env.instance());
    let mut app = first_app(&link, None, BOUND);
    // The TUI starts in the sidebar; these tests press task keys.
    app.focus = Pane::Tasks;
    let session = Session::new(link, &app);
    (app, session)
}

fn now() -> chrono::DateTime<chrono_tz::Tz> {
    Utc::now().with_timezone(&chrono_tz::UTC)
}

fn key(c: char) -> Event {
    Event::Key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE))
}

fn code(c: KeyCode) -> Event {
    Event::Key(KeyEvent::new(c, KeyModifiers::NONE))
}

fn ctrl(c: char) -> Event {
    Event::Key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL))
}

/// Steps the loop until `done` holds, within [`BOUND`].
fn pump(app: &mut App, session: &mut Session, what: &str, done: impl Fn(&App) -> bool) {
    let end = Instant::now() + BOUND;
    while !done(app) {
        assert!(
            Instant::now() < end,
            "never: {what}; message {:?}",
            app.message
        );
        step(app, session, None, now());
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn tui_keeps_running_while_the_daemon_is_down() {
    let env = TestEnv::new("");
    fs::write(
        env.vdir().join("inbox/a.ics"),
        task_ics("uid-a", "Synthetic"),
    )
    .unwrap();
    let daemon = env.in_process_daemon(None);
    let (mut app, mut session) = open(&env);
    assert_eq!(app.snapshot.tasks.len(), 1);

    daemon.shutdown();
    pump(&mut app, &mut session, "the down message", |a| {
        a.message
            .as_deref()
            .is_some_and(|m| m.contains("daemon not running"))
    });
    for _ in 0..5 {
        let t = Instant::now();
        assert_eq!(
            step(&mut app, &mut session, Some(key('j')), now()),
            Flow::Continue
        );
        assert!(t.elapsed() < Duration::from_millis(50), "{:?}", t.elapsed());
    }
    assert_eq!(
        app.snapshot.tasks.len(),
        1,
        "the rows stay while it is down"
    );

    let _again = env.in_process_daemon(None);
    pump(&mut app, &mut session, "the connection is back", |a| {
        a.message
            .as_deref()
            .is_none_or(|m| !m.contains("daemon not running"))
    });
    assert_eq!(app.message.as_deref(), Some("daemon restarted"));
    assert_eq!(app.snapshot.tasks.len(), 1);
}

#[test]
fn a_list_preference_change_reaches_the_tui_without_a_restart() {
    let env = TestEnv::new("");
    let _daemon = env.in_process_daemon(None);
    let (mut app, mut session) = open(&env);
    assert!(app.snapshot.config.lists.is_empty());
    let before = app.sidebar_items();

    let mut text = fs::read_to_string(env.config_path()).unwrap();
    text.push_str("[lists.inbox]\nhidden = true\n");
    fs::write(env.config_path(), text).unwrap();

    pump(&mut app, &mut session, "the hidden preference", |a| {
        a.snapshot
            .config
            .lists
            .get("inbox")
            .is_some_and(|p| p.hidden)
    });
    assert_ne!(
        app.sidebar_items(),
        before,
        "the sidebar follows the preference"
    );
}

#[test]
fn a_binding_change_tells_the_user_to_restart_the_daemon() {
    let env = TestEnv::new("");
    let _daemon = env.in_process_daemon(None);
    let (mut app, mut session) = open(&env);

    let text = fs::read_to_string(env.config_path()).unwrap();
    fs::write(
        env.config_path(),
        text.replace("/state\"", "/other-state\""),
    )
    .unwrap();

    pump(&mut app, &mut session, "the restart note", |a| {
        a.message
            .as_deref()
            .is_some_and(|m| m.contains("restart the daemon"))
    });
    let shown = app.message.clone().unwrap();
    assert!(
        shown.contains("restart the daemon (tdo daemon stop) and reopen tdo"),
        "{shown}"
    );
    assert!(shown.contains("state_dir"), "{shown}");
}

#[test]
fn refusals_are_shown_once_and_acknowledged() {
    let env = TestEnv::new("");
    let file = env.vdir().join("inbox/a.ics");
    fs::write(&file, task_ics("uid-a", "Synthetic")).unwrap();
    let daemon = env.in_process_daemon(None);
    let (mut app, mut session) = open(&env);
    // The task is in the "All" view; completing it during a long job queues the edit.
    app.view = twydo_core::views::View::All;

    let job = daemon.hold_long(LongKind::Test);
    step(&mut app, &mut session, Some(key('x')), now());
    assert!(
        app.message.as_deref().is_some_and(|m| m.contains("queued")),
        "{:?}",
        app.message
    );
    // Another device changes the task before the queue is written.
    fs::write(&file, task_ics("uid-a", "From phone")).unwrap();
    drop(job);

    let refusal = "Not saved: \"Synthetic\" changed on another device";
    pump(&mut app, &mut session, "the refusal", |a| {
        a.message.as_deref().is_some_and(|m| m.contains(refusal))
    });
    // The loop acknowledged it: the daemon's status no longer lists it.
    let c = env.connect(&env.socket());
    let end = Instant::now() + BOUND;
    loop {
        let st: twydo_daemon::protocol::methods::StatusView =
            c.call("status.get", serde_json::json!({})).unwrap();
        if st.refusals.is_empty() {
            break;
        }
        step(&mut app, &mut session, None, now());
        assert!(Instant::now() < end, "never acknowledged: {st:?}");
        std::thread::sleep(Duration::from_millis(20));
    }
    // Shown once: after the message is replaced, later status updates do not bring it back.
    app.message = Some("something else".into());
    for _ in 0..20 {
        step(&mut app, &mut session, None, now());
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(app.message.as_deref(), Some("something else"));
}

/// The refusals the daemon still lists: the ones no client has acknowledged.
fn unacknowledged(env: &TestEnv) -> usize {
    let st: twydo_daemon::protocol::methods::StatusView = env
        .connect(&env.socket())
        .call("status.get", serde_json::json!({}))
        .unwrap();
    st.refusals.len()
}

/// Waits until `n` refusals are listed, and for the link to have passed them on.
fn await_refusals(env: &TestEnv, n: usize) {
    let end = Instant::now() + BOUND;
    while unacknowledged(env) != n {
        assert!(Instant::now() < end, "never {n} refusals");
        std::thread::sleep(Duration::from_millis(20));
    }
    std::thread::sleep(Duration::from_millis(500));
}

#[test]
fn refusals_wait_until_the_open_card_is_closed() {
    let env = TestEnv::new("");
    let file = |uid: &str| env.vdir().join(format!("inbox/{uid}.ics"));
    for (uid, title) in [("a", "One"), ("b", "Two"), ("c", "Three")] {
        fs::write(file(uid), task_ics(uid, title)).unwrap();
    }
    let daemon = env.in_process_daemon(None);
    let (mut app, mut session) = open(&env);
    app.view = twydo_core::views::View::All;

    let job = daemon.hold_long(LongKind::Test);
    for _ in 0..2 {
        step(&mut app, &mut session, Some(key('x')), now());
        let message = app.message.clone().unwrap_or_default();
        assert!(message.contains("queued"), "{message}");
        step(&mut app, &mut session, Some(key('j')), now());
    }
    step(&mut app, &mut session, Some(key('F')), now());
    assert!(app.form.is_some());
    let before = app.message.clone();
    // Another device changes both tasks before the queue is written.
    for (uid, title) in [("a", "One"), ("b", "Two"), ("c", "Three")] {
        let done = fs::read_to_string(file(uid)).unwrap();
        fs::write(file(uid), done.replace(title, &format!("{title} phone"))).unwrap();
    }
    drop(job);
    await_refusals(&env, 2);
    for _ in 0..20 {
        step(&mut app, &mut session, None, now());
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(
        app.message, before,
        "nothing to read while the card is open"
    );
    assert_eq!(unacknowledged(&env), 2, "unseen, so not acknowledged");

    step(&mut app, &mut session, Some(code(KeyCode::Esc)), now());
    assert!(app.form.is_none());
    let shown = app.message.clone().unwrap_or_default();
    assert_eq!(shown.matches("Not saved: ").count(), 2, "{shown}");
    await_refusals(&env, 0);
}

/// The last row of the screen as drawn at 80x24.
fn bottom_row(app: &mut App) -> String {
    use ratatui::{Terminal, backend::TestBackend};
    app.resize(80, 24);
    let mut term = Terminal::new(TestBackend::new(80, 24)).unwrap();
    term.draw(|f| tdo::ui::draw(f, app)).unwrap();
    let buf = term.backend().buffer();
    (0..80).map(|x| buf[(x, 23)].symbol()).collect()
}

#[test]
fn refusals_wait_until_help_no_longer_covers_the_message_line() {
    let env = TestEnv::new("");
    let file = env.vdir().join("inbox/a.ics");
    fs::write(&file, task_ics("uid-a", "Synthetic")).unwrap();
    let daemon = env.in_process_daemon(None);
    let (mut app, mut session) = open(&env);
    app.view = twydo_core::views::View::All;
    app.resize(80, 24);

    let job = daemon.hold_long(LongKind::Test);
    step(&mut app, &mut session, Some(key('x')), now());
    step(&mut app, &mut session, Some(key('?')), now());
    assert!(app.show_help);
    fs::write(&file, task_ics("uid-a", "From phone")).unwrap();
    drop(job);
    await_refusals(&env, 1);
    for _ in 0..20 {
        step(&mut app, &mut session, None, now());
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(!bottom_row(&mut app).contains("Not saved"));
    assert_eq!(unacknowledged(&env), 1, "covered, so not acknowledged");

    step(&mut app, &mut session, Some(code(KeyCode::Esc)), now());
    assert!(!app.show_help);
    let row = bottom_row(&mut app);
    assert!(row.contains("Not saved: \"Synthetic\""), "{row}");
    await_refusals(&env, 0);
}

#[test]
fn a_refusal_that_arrives_with_a_write_is_not_replaced_by_its_result() {
    let env = TestEnv::new("");
    let file = env.vdir().join("inbox/a.ics");
    fs::write(&file, task_ics("uid-a", "Synthetic")).unwrap();
    fs::write(
        env.vdir().join("inbox/b.ics"),
        task_ics("uid-b", "Untouched"),
    )
    .unwrap();
    let daemon = env.in_process_daemon(None);
    let (mut app, mut session) = open(&env);
    app.view = twydo_core::views::View::All;

    let job = daemon.hold_long(LongKind::Test);
    step(&mut app, &mut session, Some(key('x')), now());
    fs::write(&file, task_ics("uid-a", "From phone")).unwrap();
    step(&mut app, &mut session, Some(key('j')), now());
    drop(job);
    await_refusals(&env, 1);

    // The same turn takes the refusal and makes another write.
    step(&mut app, &mut session, Some(key('x')), now());
    let shown = app.message.clone().unwrap_or_default();
    assert!(shown.starts_with("Not saved: "), "{shown}");
    assert!(
        shown.contains(" \u{b7} "),
        "with the write's result: {shown}"
    );
    await_refusals(&env, 0);
}

#[test]
fn tui_never_opens_the_config_file() {
    let env = TestEnv::new("");
    let file = env.vdir().join("inbox/a.ics");
    fs::write(&file, task_ics("uid-a", "Synthetic")).unwrap();
    let _daemon = env.in_process_daemon(None);
    fs::set_permissions(env.config_path(), fs::Permissions::from_mode(0o000)).unwrap();

    let (mut app, mut session) = open(&env);
    assert_eq!(app.snapshot.tasks.len(), 1);
    app.view = twydo_core::views::View::All;
    step(&mut app, &mut session, Some(key('x')), now());
    let saved = fs::read_to_string(&file).unwrap();
    assert!(saved.contains("STATUS:COMPLETED"), "{saved}");
    pump(&mut app, &mut session, "the completed task", |a| {
        a.snapshot.tasks[0].status == twydo_core::model::Status::Completed
    });
    fs::set_permissions(env.config_path(), fs::Permissions::from_mode(0o600)).unwrap();
}

#[test]
fn a_write_answer_follows_its_snapshot_so_the_new_row_is_followed() {
    let env = TestEnv::new("");
    fs::write(
        env.vdir().join("inbox/a.ics"),
        task_ics("uid-a", "Synthetic"),
    )
    .unwrap();
    let _daemon = env.in_process_daemon(None);
    let (mut app, mut session) = open(&env);
    app.view = twydo_core::views::View::List("inbox".into());
    let revision = app.snapshot_based_on.revision;
    // `o` opens the new row; type a title; Enter saves.
    for e in [key('o'), key('N'), key('e'), key('w')] {
        step(&mut app, &mut session, Some(e), now());
    }
    step(
        &mut app,
        &mut session,
        Some(Event::Key(KeyEvent::new(
            KeyCode::Enter,
            KeyModifiers::NONE,
        ))),
        now(),
    );
    assert!(
        app.snapshot_based_on.revision > revision,
        "the snapshot came with the answer"
    );
    assert_eq!(app.snapshot.tasks.len(), 2);
    let selected = app
        .selected()
        .map(|i| app.snapshot.tasks[i].summary.clone());
    assert_eq!(selected.as_deref(), Some("New"));
    assert_ne!(app.message.as_deref(), Some(SYNC_DONE));
}

#[test]
fn warns_once_without_a_unit() {
    let env = TestEnv::new("");
    let _daemon = env.in_process_daemon(None);
    let (mut app, _session) = open(&env);
    unit_notice(&mut app, true);
    assert_eq!(app.message, None, "a unit is installed");
    unit_notice(&mut app, false);
    assert_eq!(
        app.message.as_deref(),
        Some("daemon won't start at login; run tdo daemon install")
    );
}

#[test]
fn the_warning_can_be_switched_off() {
    let env = TestEnv::new("[daemon]\nunit_warning = false\n");
    let _daemon = env.in_process_daemon(None);
    let (mut app, _session) = open(&env);
    assert!(!app.snapshot.config.daemon.unit_warning);
    unit_notice(&mut app, false);
    assert_eq!(app.message, None);
}

#[test]
fn the_warning_switch_reaches_the_tui_live() {
    let env = TestEnv::new("");
    let _daemon = env.in_process_daemon(None);
    let (mut app, mut session) = open(&env);
    assert!(app.snapshot.config.daemon.unit_warning);

    let mut text = fs::read_to_string(env.config_path()).unwrap();
    text.push_str("[daemon]\nunit_warning = false\n");
    fs::write(env.config_path(), text).unwrap();

    pump(&mut app, &mut session, "the switch", |a| {
        !a.snapshot.config.daemon.unit_warning
    });
}

/// An app on a task due on the last day of the month, its card open with `due` typed over the
/// Due field.
fn card_on_the_last_day_task(env: &TestEnv, due: &str) -> (App, Session) {
    let (mut app, mut session) = open(env);
    step(&mut app, &mut session, Some(key('3')), now());
    step(&mut app, &mut session, Some(key('i')), now());
    while app.form.as_ref().expect("card").focus() != Some(Field::Due) {
        step(&mut app, &mut session, Some(code(KeyCode::Tab)), now());
    }
    step(&mut app, &mut session, Some(ctrl('u')), now());
    for c in due.chars() {
        step(&mut app, &mut session, Some(key(c)), now());
    }
    (app, session)
}

fn last_day_env() -> (TestEnv, PathBuf) {
    let env = TestEnv::new("");
    let file = env.vdir().join("inbox/t.ics");
    fs::write(
        &file,
        task_ics("uid-t", "Invoice").replace(
            "END:VTODO",
            "DUE;VALUE=DATE:20301231\r\nRRULE:FREQ=MONTHLY;BYMONTHDAY=-1\r\nEND:VTODO",
        ),
    )
    .unwrap();
    (env, file)
}

fn asked(app: &App) -> bool {
    app.form.as_ref().is_some_and(|f| f.due_question.is_some())
}

#[test]
fn a_moved_due_asks_and_enter_writes_this_occurrence_only() {
    let (env, file) = last_day_env();
    let _daemon = env.in_process_daemon(None);
    let (mut app, mut session) = card_on_the_last_day_task(&env, "2030-12-28");
    let before = fs::read_to_string(&file).unwrap();
    step(&mut app, &mut session, Some(ctrl('s')), now());
    assert!(asked(&app), "{:?}", app.form);
    assert_eq!(fs::read_to_string(&file).unwrap(), before);
    step(&mut app, &mut session, Some(code(KeyCode::Enter)), now());
    assert!(app.form.is_none(), "{:?}", app.form);
    let after = fs::read_to_string(&file).unwrap();
    assert!(after.contains("DUE;VALUE=DATE:20301228"), "{after}");
    assert!(after.contains("BYMONTHDAY=-1"), "{after}");
    assert!(
        after.contains("X-TWYDO-SERIES-DUE;VALUE=DATE;X-TWYDO-FOR=20301228:20301231"),
        "{after}"
    );
}

#[test]
fn a_stale_due_answer_is_refused_and_the_next_save_asks_again() {
    let (env, file) = last_day_env();
    let daemon = env.in_process_daemon(None);
    let (mut app, mut session) = card_on_the_last_day_task(&env, "2030-12-28");
    step(&mut app, &mut session, Some(ctrl('s')), now());
    assert!(asked(&app));
    let synced = fs::read_to_string(&file)
        .unwrap()
        .replace("SUMMARY:Invoice", "SUMMARY:From phone");
    fs::write(&file, &synced).unwrap();
    daemon.reload_for_test(Cause::Unknown).expect("reload");
    pump(&mut app, &mut session, "the synced title", |a| {
        a.snapshot.tasks[0].summary == "From phone"
    });
    assert!(asked(&app), "the reload leaves the question");
    step(&mut app, &mut session, Some(code(KeyCode::Enter)), now());
    assert_eq!(fs::read_to_string(&file).unwrap(), synced);
    let f = app.form.as_ref().expect("card stays open");
    assert!(f.due_question.is_none());
    assert_eq!(
        (f.title.as_str(), f.due.as_str()),
        ("From phone", "2030-12-28")
    );
    assert!(f.error.is_some());
    step(&mut app, &mut session, Some(ctrl('s')), now());
    assert!(asked(&app), "{:?}", app.form);
}

#[test]
fn a_card_left_open_past_the_kept_revisions_saves_on_the_second_try() {
    let (env, file) = last_day_env();
    let daemon = env.in_process_daemon(None);
    let (mut app, mut session) = card_on_the_last_day_task(&env, "2030-12-28");
    // More publishes than the daemon keeps, none of them touching the task.
    let other = env.vdir().join("inbox/u.ics");
    for n in 0..40 {
        fs::write(&other, task_ics("uid-u", &format!("Other {n}"))).unwrap();
        daemon.reload_for_test(Cause::Unknown).expect("reload");
    }
    pump(&mut app, &mut session, "the last publish", |a| {
        a.snapshot.tasks.iter().any(|t| t.summary == "Other 39")
    });
    let before = fs::read_to_string(&file).unwrap();
    step(&mut app, &mut session, Some(ctrl('s')), now());
    step(&mut app, &mut session, Some(code(KeyCode::Enter)), now());
    assert_eq!(fs::read_to_string(&file).unwrap(), before);
    let f = app.form.as_ref().expect("card stays open");
    assert!(f.error.is_some());
    assert_eq!(
        (f.due.as_str(), f.focus()),
        ("2030-12-28", Some(Field::Due))
    );
    step(&mut app, &mut session, Some(ctrl('s')), now());
    step(&mut app, &mut session, Some(code(KeyCode::Enter)), now());
    assert!(app.form.is_none(), "{:?}", app.form);
    let after = fs::read_to_string(&file).unwrap();
    assert!(after.contains("DUE;VALUE=DATE:20301228"), "{after}");
}

/// Replace the daemon with a new one over files changed meanwhile (its revisions start again),
/// and wait until the app shows them.
fn restart_with_a_changed_title(
    env: &TestEnv,
    file: &PathBuf,
    daemon: DaemonHandle,
    app: &mut App,
    session: &mut Session,
) -> (DaemonHandle, String) {
    daemon.shutdown();
    drop(daemon);
    let synced = fs::read_to_string(file)
        .unwrap()
        .replace("SUMMARY:Invoice", "SUMMARY:From phone");
    fs::write(file, &synced).unwrap();
    let again = env.in_process_daemon(None);
    pump(app, session, "the new daemon's snapshot", |a| {
        a.snapshot.tasks[0].summary == "From phone"
    });
    (again, synced)
}

#[test]
fn a_card_saved_after_a_restart_is_refused_and_writes_nothing() {
    let (env, file) = last_day_env();
    let daemon = env.in_process_daemon(None);
    let (mut app, mut session) = card_on_the_last_day_task(&env, "2030-12-28");
    let (_again, synced) =
        restart_with_a_changed_title(&env, &file, daemon, &mut app, &mut session);
    step(&mut app, &mut session, Some(ctrl('s')), now());
    step(&mut app, &mut session, Some(code(KeyCode::Enter)), now());
    assert_eq!(fs::read_to_string(&file).unwrap(), synced);
    let f = app.form.as_ref().expect("card stays open");
    assert!(f.error.is_some());
    assert_eq!(
        (f.title.as_str(), f.due.as_str()),
        ("From phone", "2030-12-28")
    );
    step(&mut app, &mut session, Some(ctrl('s')), now());
    step(&mut app, &mut session, Some(code(KeyCode::Enter)), now());
    assert!(app.form.is_none(), "{:?}", app.form);
    let after = fs::read_to_string(&file).unwrap();
    assert!(after.contains("DUE;VALUE=DATE:20301228"), "{after}");
}

#[test]
fn a_due_question_open_across_a_restart_is_dropped_and_asked_again() {
    let (env, file) = last_day_env();
    let daemon = env.in_process_daemon(None);
    let (mut app, mut session) = card_on_the_last_day_task(&env, "2030-12-28");
    step(&mut app, &mut session, Some(ctrl('s')), now());
    assert!(asked(&app));
    let (_again, _) = restart_with_a_changed_title(&env, &file, daemon, &mut app, &mut session);
    let f = app.form.as_ref().expect("card stays open");
    assert!(f.due_question.is_none());
    assert_eq!(
        (f.title.as_str(), f.due.as_str()),
        ("From phone", "2030-12-28")
    );
    step(&mut app, &mut session, Some(ctrl('s')), now());
    assert!(asked(&app), "{:?}", app.form);
    step(&mut app, &mut session, Some(code(KeyCode::Enter)), now());
    assert!(app.form.is_none(), "{:?}", app.form);
    let after = fs::read_to_string(&file).unwrap();
    assert!(after.contains("DUE;VALUE=DATE:20301228"), "{after}");
}

#[test]
fn a_due_question_about_a_task_gone_after_a_restart_says_so() {
    let (env, file) = last_day_env();
    let daemon = env.in_process_daemon(None);
    let (mut app, mut session) = card_on_the_last_day_task(&env, "2030-12-28");
    step(&mut app, &mut session, Some(ctrl('s')), now());
    assert!(asked(&app));
    daemon.shutdown();
    drop(daemon);
    fs::remove_file(&file).unwrap();
    let _again = env.in_process_daemon(None);
    pump(&mut app, &mut session, "the new daemon's snapshot", |a| {
        a.snapshot.tasks.is_empty()
    });
    assert!(app.form.is_none(), "{:?}", app.form);
    assert_eq!(app.message.as_deref(), Some("the task no longer exists"));
}
