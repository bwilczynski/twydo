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
use twydo_daemon::protocol::methods::{BasedOn, HelloParams, Instance};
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
    // Without what was said when it queued: "u to undo" would undo an older write now.
    assert_eq!(app.message.as_deref(), Some(refusal));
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
fn the_unit_warning_leaves_the_one_about_a_filter() {
    let env = TestEnv::new("[[filters]]\nname = \"A\"\n");
    let _daemon = env.in_process_daemon(None);
    let (mut app, _session) = open(&env);
    unit_notice(&mut app, false);
    let said = app.message.clone().unwrap();
    assert!(said.contains("filter 1 is left out"), "{said}");
    assert!(said.contains("tdo daemon install"), "{said}");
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

const CHANGED: &str = "the view changed; check the selection and try again";

/// A task with extra property lines.
fn task_with(uid: &str, summary: &str, extra: &str) -> String {
    task_ics(uid, summary).replace("END:VTODO", &format!("{extra}END:VTODO"))
}

/// An app on the "All" view of an environment holding `files` (name, content) in `inbox`.
fn on_all(files: &[(&str, String)]) -> (TestEnv, DaemonHandle, App, Session) {
    let env = TestEnv::new("");
    for (name, text) in files {
        fs::write(env.vdir().join(format!("inbox/{name}.ics")), text).unwrap();
    }
    let daemon = env.in_process_daemon(None);
    let (mut app, session) = open(&env);
    app.view = twydo_core::views::View::All;
    (env, daemon, app, session)
}

/// Waits, without stepping the app, until its link holds a snapshot `arrived` accepts, so the
/// next step applies it together with its key.
fn await_link(session: &Session, what: &str, arrived: impl Fn(&BasedOn) -> bool) {
    let end = Instant::now() + BOUND;
    while !session.link().based_on().is_some_and(|b| arrived(&b)) {
        assert!(Instant::now() < end, "never: {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// Waits until the daemon publishes a change `done` accepts, seen by a second client, and for
/// the first app's link to have it too.
fn published_unseen(env: &TestEnv, session: &Session, done: impl Fn(&App) -> bool) {
    let (mut other, mut second) = open(env);
    pump(&mut other, &mut second, "the change", done);
    let revision = other.snapshot_based_on.revision;
    await_link(session, "the change", |b| b.revision >= revision);
}

fn titles(app: &App) -> Vec<String> {
    app.visible_rows()
        .iter()
        .map(|r| app.snapshot.tasks[r.task].summary.clone())
        .collect()
}

fn selected_title(app: &App) -> Option<String> {
    app.selected()
        .map(|i| app.snapshot.tasks[i].summary.clone())
}

fn two_tasks() -> [(&'static str, String); 2] {
    [
        (
            "a",
            task_with("uid-a", "One", "DUE;VALUE=DATE:20300101\r\n"),
        ),
        (
            "b",
            task_with("uid-b", "Two", "DUE;VALUE=DATE:20300102\r\n"),
        ),
    ]
}

fn file_of(env: &TestEnv, name: &str) -> String {
    fs::read_to_string(env.vdir().join(format!("inbox/{name}.ics"))).unwrap()
}

/// A finished checklist, cloned from Done: applied at once, or queued behind a sync.
#[test]
fn c_clones_a_finished_checklist_and_goes_to_it() {
    use twydo_daemon::server::lane::LongKind;
    let finished = [
        (
            "a",
            task_with(
                "uid-a",
                "Trip",
                "STATUS:COMPLETED\r\nCOMPLETED:20300102T080000Z\r\n",
            ),
        ),
        (
            "s",
            task_with(
                "uid-s",
                "Passport",
                "RELATED-TO;RELTYPE=PARENT:uid-a\r\nSTATUS:COMPLETED\r\n\
                 COMPLETED:20300101T080000Z\r\n",
            ),
        ),
    ];
    for queued in [false, true] {
        let (env, daemon, mut app, mut session) = on_all(&finished);
        app.view = twydo_core::views::View::Done;
        assert_eq!(selected_title(&app).as_deref(), Some("Trip"));
        let sync = queued.then(|| daemon.hold_long(LongKind::Test));
        step(&mut app, &mut session, Some(key('c')), now());
        let said = app.message.clone().unwrap();
        assert!(
            said.starts_with("cloned: \"Trip\" and 1 item · u to undo"),
            "{said}"
        );
        assert_eq!(said.contains("queued"), queued, "{said}");
        pump(&mut app, &mut session, "the clone selected", |a| {
            a.selected()
                .is_some_and(|i| a.snapshot.tasks[i].uid != "uid-a")
        });
        assert_eq!(app.view, twydo_core::views::View::List("inbox".into()));
        assert_eq!(selected_title(&app).as_deref(), Some("Trip"));
        let i = app.selected().unwrap();
        assert_eq!(app.snapshot.children(i).len(), 1);
        assert_eq!(app.snapshot.is_pending(i), queued);
        drop(sync);
        pump(&mut app, &mut session, "the clone written", |a| {
            a.selected().is_some_and(|i| !a.snapshot.is_pending(i))
        });
        assert_eq!(app.snapshot.tasks.len(), 4);
        step(&mut app, &mut session, Some(key('u')), now());
        assert_eq!(app.snapshot.tasks.len(), 2, "{:?}", app.message);
        assert!(file_of(&env, "a").contains("STATUS:COMPLETED"));
    }
}

fn done_at(uid: &str, title: &str, day: u32) -> String {
    let stamp = format!("STATUS:COMPLETED\r\nCOMPLETED:203001{day:02}T080000Z\r\n");
    task_with(uid, title, &stamp)
}

/// Done with "Trip" above "Another", and an open "Unrelated" with a due, on the row of "Trip".
fn on_done() -> (TestEnv, DaemonHandle, App, Session) {
    let (env, daemon, mut app, session) = on_all(&[
        ("a", done_at("uid-a", "Trip", 2)),
        ("b", done_at("uid-b", "Another", 1)),
        ("c", task_with("uid-c", "Unrelated", "")),
    ]);
    app.view = twydo_core::views::View::Done;
    assert_eq!(selected_title(&app).as_deref(), Some("Trip"));
    (env, daemon, app, session)
}

fn change_trip(env: &TestEnv) {
    let text = done_at("uid-a", "Trip", 2).replace("END:VTODO", "LOCATION:Here\r\nEND:VTODO");
    fs::write(env.vdir().join("inbox/a.ics"), text).unwrap();
}

/// The clone opened its list, then its original changed: the cursor goes back, and the line no
/// longer offers an undo, which would take back another write.
#[test]
fn a_refused_clone_takes_back_the_cursor_and_the_undo_hint() {
    use twydo_core::views::View;
    use twydo_daemon::server::lane::LongKind;
    let (env, daemon, mut app, mut session) = on_done();
    let sync = daemon.hold_long(LongKind::Test);
    step(&mut app, &mut session, Some(key('c')), now());
    pump(&mut app, &mut session, "the pending clone", |a| {
        a.view == View::List("inbox".into())
    });
    change_trip(&env);
    pump(&mut app, &mut session, "the way back", |a| {
        a.view == View::Done
    });
    assert_eq!(selected_title(&app).as_deref(), Some("Trip"));
    drop(sync);
    pump(&mut app, &mut session, "the refusal", |a| {
        a.message
            .as_deref()
            .is_some_and(|m| m.contains("Not saved"))
    });
    assert_eq!(
        app.message.as_deref(),
        Some("Not saved: \"Trip\" changed on another device")
    );
    assert_eq!(app.view, View::Done);
}

#[test]
fn a_refused_clone_leaves_a_user_who_went_on_where_they_are() {
    use twydo_core::views::View;
    use twydo_daemon::server::lane::LongKind;
    let (env, daemon, mut app, mut session) = on_done();
    let _sync = daemon.hold_long(LongKind::Test);
    step(&mut app, &mut session, Some(key('c')), now());
    pump(&mut app, &mut session, "the pending clone", |a| {
        a.view == View::List("inbox".into())
    });
    step(&mut app, &mut session, Some(key('k')), now());
    change_trip(&env);
    pump(&mut app, &mut session, "the clone gone", |a| {
        a.snapshot.tasks.len() == 3
    });
    assert_eq!(app.view, View::List("inbox".into()));
}

/// The way back from a refused clone also brings back the filter over a saved filter and the
/// families that were open there.
#[test]
fn a_refused_clone_takes_back_the_open_families_of_a_saved_filter() {
    use twydo_core::views::View;
    use twydo_daemon::server::lane::LongKind;
    let env = TestEnv::new("[[filters]]\nname = \"Closed\"\nquery = \"is:done\"\n");
    let under = |uid: &str, title: &str, parent: &str, rest: &str| {
        task_with(uid, title, &format!("RELATED-TO:{parent}\r\n{rest}"))
    };
    let done = "STATUS:COMPLETED\r\nCOMPLETED:20300101T080000Z\r\n";
    for (name, text) in [
        ("a", done_at("uid-a", "Trip", 2)),
        ("b", under("uid-b", "Socks", "uid-a", "")),
        ("c", task_with("uid-c", "Errands", "")),
        ("d", under("uid-d", "Passport", "uid-c", done)),
    ] {
        fs::write(env.vdir().join(format!("inbox/{name}.ics")), text).unwrap();
    }
    let daemon = env.in_process_daemon(None);
    let (mut app, mut session) = open(&env);
    let closed = View::Filter("Closed".into());
    app.view = closed.clone();
    app.cursor = titles(&app).iter().position(|t| t == "Trip").unwrap();
    app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    let rows = titles(&app);
    assert!(rows.contains(&"Socks".to_string()), "{rows:?}");
    for c in "/passport".chars() {
        app.handle_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
    }
    app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    let shared = app.expansion.clone();

    let sync = daemon.hold_long(LongKind::Test);
    step(&mut app, &mut session, Some(key('c')), now());
    pump(&mut app, &mut session, "the pending clone", |a| {
        a.view == View::List("inbox".into())
    });
    let text = under("uid-d", "Passport", "uid-c", done);
    let text = text.replace("END:VTODO", "LOCATION:Here\r\nEND:VTODO");
    fs::write(env.vdir().join("inbox/d.ics"), text).unwrap();
    pump(&mut app, &mut session, "the way back", |a| a.view == closed);
    assert_eq!(app.search.as_deref(), Some("passport"));
    assert_eq!(selected_title(&app).as_deref(), Some("Passport"));
    assert_eq!(app.expansion, shared);
    app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
    assert_eq!(titles(&app), rows);
    drop(sync);
}

/// Queues a clone of "Trip" that `app` waits for: its link has the row, `app` has not seen it.
fn clone_unseen(env: &TestEnv, app: &mut App, session: &Session) {
    let (mut other, mut second) = open(env);
    other.view = twydo_core::views::View::Done;
    step(&mut other, &mut second, Some(key('c')), now());
    let pending = |a: &App| (0..a.snapshot.tasks.len()).find(|&i| a.snapshot.is_pending(i));
    pump(&mut other, &mut second, "the pending clone", |a| {
        pending(a).is_some()
    });
    let uid = other.snapshot.tasks[pending(&other).unwrap()].uid.clone();
    let revision = other.snapshot_based_on.revision;
    await_link(session, "the pending clone", |b| b.revision >= revision);
    app.follow_clone(uid);
    assert_eq!(app.view, twydo_core::views::View::Done);
}

/// The key was meant for the view on screen, not for the one the clone would open.
#[test]
fn a_key_that_comes_with_the_pending_clone_stays_in_its_view() {
    use twydo_core::views::View;
    use twydo_daemon::server::lane::LongKind;
    let (env, daemon, mut app, mut session) = on_done();
    let _sync = daemon.hold_long(LongKind::Test);
    clone_unseen(&env, &mut app, &session);
    step(&mut app, &mut session, Some(key('j')), now());
    assert_eq!(app.view, View::Done);
    assert_eq!(selected_title(&app).as_deref(), Some("Another"));
}

/// Some terminals report that `c` was let go: that is not a new key.
#[test]
fn letting_go_of_c_does_not_stop_the_cursor() {
    use ratatui::crossterm::event::KeyEventKind;
    use twydo_core::views::View;
    use twydo_daemon::server::lane::LongKind;
    let let_go = || {
        let k = KeyEvent::new_with_kind(
            KeyCode::Char('c'),
            KeyModifiers::NONE,
            KeyEventKind::Release,
        );
        Some(Event::Key(k))
    };
    let (env, daemon, mut app, mut session) = on_done();
    let _sync = daemon.hold_long(LongKind::Test);
    clone_unseen(&env, &mut app, &session);
    step(&mut app, &mut session, let_go(), now());
    assert_eq!(app.view, View::List("inbox".into()));
    // Nor does it forget the way back.
    step(&mut app, &mut session, let_go(), now());
    change_trip(&env);
    pump(&mut app, &mut session, "the way back", |a| {
        a.view == View::Done
    });
}

#[test]
fn c_is_dropped_when_a_sync_removed_the_selected_task() {
    let (env, _daemon, mut app, mut session) = on_all(&two_tasks());
    fs::remove_file(env.vdir().join("inbox/a.ics")).unwrap();
    published_unseen(&env, &session, |a| a.snapshot.tasks.len() == 1);
    step(&mut app, &mut session, Some(key('c')), now());
    assert_eq!(app.message.as_deref(), Some(CHANGED));
    assert_eq!(app.snapshot.tasks.len(), 1);
}

#[test]
fn x_is_dropped_when_a_sync_removed_the_selected_task() {
    let (env, _daemon, mut app, mut session) = on_all(&two_tasks());
    assert_eq!(selected_title(&app).as_deref(), Some("One"));
    fs::remove_file(env.vdir().join("inbox/a.ics")).unwrap();
    published_unseen(&env, &session, |a| a.snapshot.tasks.len() == 1);

    step(&mut app, &mut session, Some(key('x')), now());
    assert_eq!(app.message.as_deref(), Some(CHANGED));
    assert!(!file_of(&env, "b").contains("STATUS:COMPLETED"));
}

#[test]
fn x_is_dropped_when_a_sync_completed_it() {
    let (env, _daemon, mut app, mut session) = on_all(&two_tasks());
    let done = task_with("uid-a", "One", "STATUS:COMPLETED\r\n");
    fs::write(env.vdir().join("inbox/a.ics"), &done).unwrap();
    published_unseen(&env, &session, |a| {
        a.snapshot
            .tasks
            .iter()
            .any(|t| t.status == twydo_core::model::Status::Completed)
    });

    step(&mut app, &mut session, Some(key('x')), now());
    assert_eq!(app.message.as_deref(), Some(CHANGED));
    assert_eq!(file_of(&env, "a"), done, "not reopened");
}

#[test]
fn x_is_dropped_when_the_repeat_moved_on() {
    let weekly = |due: &str, extra: &str| {
        task_with(
            "uid-a",
            "Weekly",
            &format!("DUE;VALUE=DATE:{due}\r\nRRULE:FREQ=WEEKLY\r\n{extra}"),
        )
    };
    let (env, _daemon, mut app, mut session) = on_all(&[("a", weekly("20300101", ""))]);
    let next = weekly("20300108", "X-TWYDO-OCCURRENCE:20300108\r\n");
    fs::write(env.vdir().join("inbox/a.ics"), &next).unwrap();
    published_unseen(&env, &session, |a| a.snapshot.tasks[0].occurrence.is_some());

    step(&mut app, &mut session, Some(key('x')), now());
    assert_eq!(app.message.as_deref(), Some(CHANGED));
    assert_eq!(file_of(&env, "a"), next);
}

#[test]
fn x_still_works_when_tasks_only_reorder() {
    let (env, _daemon, mut app, mut session) = on_all(&two_tasks());
    let earlier = task_with("uid-b", "Two", "DUE;VALUE=DATE:20290101\r\n");
    fs::write(env.vdir().join("inbox/b.ics"), earlier).unwrap();
    published_unseen(&env, &session, |a| {
        a.snapshot.tasks.iter().any(|t| {
            t.due
                .as_ref()
                .is_some_and(|d| format!("{d:?}").contains("2029"))
        })
    });

    step(&mut app, &mut session, Some(key('x')), now());
    assert_eq!(titles(&app)[0], "Two", "the rows reordered in that step");
    assert!(file_of(&env, "a").contains("STATUS:COMPLETED"));
    assert!(!file_of(&env, "b").contains("STATUS:COMPLETED"));
}

#[test]
fn reorder_is_dropped_when_the_neighbour_changed() {
    let sub = |uid: &str, title: &str, order: u32| {
        task_with(
            uid,
            title,
            &format!("RELATED-TO:uid-p\r\nX-TWYDO-ORDER:{order}\r\n"),
        )
    };
    let (env, _daemon, mut app, mut session) = on_all(&[
        ("p", task_ics("uid-p", "Parent")),
        ("a", sub("uid-a", "First", 100)),
        ("b", sub("uid-b", "Second", 200)),
        ("c", sub("uid-c", "Third", 300)),
    ]);
    step(&mut app, &mut session, Some(code(KeyCode::Enter)), now());
    step(&mut app, &mut session, Some(key('j')), now());
    assert_eq!(titles(&app), ["Parent", "First", "Second", "Third"]);
    assert_eq!(selected_title(&app).as_deref(), Some("First"));
    let third = sub("uid-c", "Third", 150);
    fs::write(env.vdir().join("inbox/c.ics"), third).unwrap();
    published_unseen(&env, &session, |a| {
        a.snapshot.tasks.iter().any(|t| t.order == Some(150))
    });
    let before = file_of(&env, "a");

    step(&mut app, &mut session, Some(key('J')), now());
    assert_eq!(app.message.as_deref(), Some(CHANGED));
    assert_eq!(file_of(&env, "a"), before);
}

#[test]
fn j_ctrl_d_and_redo_go_through_after_a_change() {
    let (env, _daemon, mut app, mut session) = on_all(&two_tasks());
    // Something to redo: complete "Two" and undo it.
    for event in [key('j'), key('x'), key('u')] {
        step(&mut app, &mut session, Some(event), now());
    }
    assert!(!file_of(&env, "b").contains("STATUS:COMPLETED"));
    for (round, event) in [key('j'), ctrl('d'), ctrl('r')].into_iter().enumerate() {
        app.cursor = 0;
        app.message = None;
        let title = format!("Renamed {round}");
        let text = task_with("uid-a", &title, "DUE;VALUE=DATE:20300101\r\n");
        fs::write(env.vdir().join("inbox/a.ics"), text).unwrap();
        published_unseen(&env, &session, |a| {
            a.snapshot.tasks.iter().any(|t| t.summary == title)
        });

        step(&mut app, &mut session, Some(event), now());
        assert_ne!(app.message.as_deref(), Some(CHANGED), "round {round}");
        if round < 2 {
            assert_eq!(app.cursor, 1, "round {round}");
        } else {
            let message = app.message.clone().unwrap_or_default();
            assert!(message.starts_with("redone"), "{message}");
            assert!(file_of(&env, "b").contains("STATUS:COMPLETED"));
        }
    }
}

#[test]
fn sidebar_enter_goes_through() {
    let (env, _daemon, mut app, mut session) = on_all(&two_tasks());
    app.focus = Pane::Sidebar;
    fs::remove_file(env.vdir().join("inbox/a.ics")).unwrap();
    published_unseen(&env, &session, |a| a.snapshot.tasks.len() == 1);

    step(&mut app, &mut session, Some(code(KeyCode::Enter)), now());
    assert_eq!(app.focus, Pane::Tasks);
    assert_ne!(app.message.as_deref(), Some(CHANGED));
}

#[test]
fn enter_is_dropped_when_the_picker_closed() {
    let env = TestEnv::new("");
    fs::create_dir_all(env.vdir().join("other")).unwrap();
    fs::write(
        env.vdir().join("inbox/a.ics"),
        task_ics("uid-a", "Synthetic"),
    )
    .unwrap();
    let daemon = env.in_process_daemon(None);
    let (mut app, mut session) = open(&env);
    app.view = twydo_core::views::View::List("inbox".into());
    step(&mut app, &mut session, Some(key('m')), now());
    assert!(app.picker.is_some());
    // A restarted daemon closes the move picker.
    daemon.shutdown();
    let _again = env.in_process_daemon(None);
    let old = app.snapshot_based_on.epoch.clone();
    await_link(&session, "the restarted daemon", |b| b.epoch != old);

    step(&mut app, &mut session, Some(code(KeyCode::Enter)), now());
    assert!(app.picker.is_none());
    assert!(app.form.is_none(), "Enter did not open the task");
    assert_eq!(
        app.message.as_deref(),
        Some("daemon restarted; press m again")
    );
}

#[test]
fn an_open_card_keeps_its_input() {
    let (env, _daemon, mut app, mut session) = on_all(&two_tasks());
    step(&mut app, &mut session, Some(key('i')), now());
    assert!(app.form.is_some());
    fs::remove_file(env.vdir().join("inbox/a.ics")).unwrap();
    published_unseen(&env, &session, |a| a.snapshot.tasks.len() == 1);

    step(&mut app, &mut session, Some(key('z')), now());
    let title = app.form.as_ref().map(|f| f.form.title.clone());
    assert_eq!(title.as_deref(), Some("Onez"));
}

/// Presses `]` and waits, without stepping, for the queued row to reach the app's link.
fn shift_due_once(app: &mut App, session: &mut Session) {
    // The link may be ahead of the app already, so its revision is the one to pass.
    let revision = session.link().based_on().map_or(0, |b| b.revision);
    step(app, session, Some(key(']')), now());
    let message = app.message.clone().unwrap_or_default();
    assert!(message.contains("queued"), "{message}");
    await_link(session, "the queued row", |b| b.revision > revision);
}

#[test]
fn three_quick_due_shifts_during_a_sync_all_count() {
    let (env, daemon, mut app, mut session) = on_all(&two_tasks());
    let job = daemon.hold_long(LongKind::Test);
    for _ in 0..3 {
        shift_due_once(&mut app, &mut session);
    }
    drop(job);
    pump(&mut app, &mut session, "the three shifts", |_| {
        file_of(&env, "a").contains("20300104")
    });
}

#[test]
fn three_quick_due_shifts_of_a_repeating_task_all_count() {
    let text = task_with(
        "uid-a",
        "Weekly",
        "DTSTART;VALUE=DATE:20291225\r\nDUE;VALUE=DATE:20300101\r\nRRULE:FREQ=WEEKLY\r\n\
         BEGIN:VALARM\r\nACTION:DISPLAY\r\nDESCRIPTION:Weekly\r\n\
         TRIGGER;RELATED=END:-PT15M\r\nEND:VALARM\r\n",
    );
    let (env, daemon, mut app, mut session) = on_all(&[("a", text)]);
    let job = daemon.hold_long(LongKind::Test);
    for _ in 0..3 {
        shift_due_once(&mut app, &mut session);
    }
    drop(job);
    pump(&mut app, &mut session, "the three shifts", |_| {
        file_of(&env, "a").contains("DUE;VALUE=DATE:20300104")
    });
}

#[test]
fn x_is_dropped_when_a_change_follows_the_queued_row() {
    let (env, daemon, mut app, mut session) = on_all(&two_tasks());
    let job = daemon.hold_long(LongKind::Test);
    shift_due_once(&mut app, &mut session);
    // The queued row arrives and is drawn.
    step(&mut app, &mut session, None, now());
    let other = task_with("uid-a", "From phone", "DUE;VALUE=DATE:20300101\r\n");
    fs::write(env.vdir().join("inbox/a.ics"), other).unwrap();
    drop(job);
    published_unseen(&env, &session, |a| {
        a.snapshot.tasks.iter().any(|t| t.summary == "From phone")
    });

    step(&mut app, &mut session, Some(key('x')), now());
    let message = app.message.clone().unwrap_or_default();
    assert!(message.contains(CHANGED), "{message}");
    assert!(!file_of(&env, "a").contains("STATUS:COMPLETED"));
}

#[test]
fn keys_that_open_a_card_do_nothing_under_a_panel() {
    for event in [code(KeyCode::Enter), key('A'), key('F')] {
        let (_env, _daemon, mut app, mut session) = on_all(&two_tasks());
        app.show_conflicts = true;
        step(&mut app, &mut session, Some(event.clone()), now());
        assert!(app.form.is_none(), "{event:?} opened a card");
        assert_eq!(app.message, None);
    }
}

#[test]
fn hash_is_dropped_when_a_sync_removed_the_task() {
    let (env, _daemon, mut app, mut session) = on_all(&two_tasks());
    assert_eq!(selected_title(&app).as_deref(), Some("One"));
    fs::remove_file(env.vdir().join("inbox/a.ics")).unwrap();
    published_unseen(&env, &session, |a| a.snapshot.tasks.len() == 1);

    step(&mut app, &mut session, Some(key('#')), now());
    assert_eq!(app.message.as_deref(), Some(CHANGED));
    assert!(app.form.is_none());
}

const WEEKLY: &str = "DUE;VALUE=DATE:20990101\r\nRRULE:FREQ=WEEKLY;COUNT=2\r\n";

#[test]
fn closing_a_repeating_task_says_when_it_is_next() {
    for (k, how, ended) in [('x', "Done", "Done"), ('X', "Skipped", "Cancelled")] {
        let (env, _daemon, mut app, mut session) =
            on_all(&[("a", task_with("uid-a", "Water plants", WEEKLY))]);
        step(&mut app, &mut session, Some(key(k)), now());
        let next = format!("{how} · \"Water plants\" · Next Thu 8 Jan 2099 · u undo");
        assert_eq!(app.message.as_deref(), Some(&next[..]));
        assert!(file_of(&env, "a").contains("20990108"));

        step(&mut app, &mut session, Some(key('u')), now());
        assert_eq!(app.message.as_deref(), Some("undone: Water plants"));
        assert!(file_of(&env, "a").contains("20990101"));

        step(&mut app, &mut session, Some(key(k)), now());
        assert_eq!(app.message.as_deref(), Some(&next[..]));
        app.view = twydo_core::views::View::All;
        pump(&mut app, &mut session, "the next one selected", |a| {
            a.selected()
                .is_some_and(|i| a.snapshot.tasks[i].uid == "uid-a")
        });
        step(&mut app, &mut session, Some(key(k)), now());
        let last = format!("{ended} · \"Water plants\" · Series ended · u undo");
        assert_eq!(app.message.as_deref(), Some(&last[..]));
    }
}

#[test]
fn a_queued_completion_says_it_waits_and_a_refused_one_loses_its_date() {
    let (env, daemon, mut app, mut session) =
        on_all(&[("a", task_with("uid-a", "Water plants", WEEKLY))]);
    let sync = daemon.hold_long(LongKind::Test);
    step(&mut app, &mut session, Some(key('x')), now());
    let said = app.message.clone().unwrap();
    assert!(
        said.starts_with("Done · \"Water plants\" · Next Thu 8 Jan 2099 · u undo · queued"),
        "{said}"
    );
    let changed = task_with("uid-a", "From phone", WEEKLY);
    fs::write(env.vdir().join("inbox/a.ics"), changed).unwrap();
    drop(sync);
    pump(&mut app, &mut session, "the refusal", |a| {
        a.message
            .as_deref()
            .is_some_and(|m| m.contains("Not saved"))
    });
    assert!(!app.message.unwrap().contains("Next"));
}

/// Waits until the row of the task `uid` is drawn as `shown` accepts, so that no change of it can
/// come with the next key, which would then be dropped.
fn settle(app: &mut App, session: &mut Session, uid: &str, shown: impl Fn(&App, usize) -> bool) {
    pump(app, session, "the row as it will stay", |a| {
        a.snapshot.find(uid).is_some_and(|i| shown(a, i))
    });
}

/// The row of a task another device changed, once its queued write was refused.
fn from_phone(app: &App, i: usize) -> bool {
    app.snapshot.tasks[i].summary == "From phone" && !app.snapshot.is_pending(i)
}

#[test]
fn a_refusal_without_room_takes_back_the_date_it_refuses() {
    let (env, daemon, mut app, mut session) =
        on_all(&[("a", task_with("uid-a", "Water plants", WEEKLY))]);
    let sync = daemon.hold_long(LongKind::Test);
    step(&mut app, &mut session, Some(key('x')), now());
    let said = app.message.clone().unwrap();
    // Warnings that leave no room for the refusal: too many cells before the message.
    app.resize(20, 24);
    fs::write(
        env.vdir().join("inbox/a.ics"),
        task_with("uid-a", "From phone", WEEKLY),
    )
    .unwrap();
    drop(sync);
    pump(&mut app, &mut session, "the promise gone", |a| {
        a.message.as_ref() != Some(&said)
    });
    assert_eq!(app.message, None);
    assert_eq!(unacknowledged(&env), 1, "unseen, so not acknowledged");
    app.resize(200, 24);
    pump(&mut app, &mut session, "the refusal", |a| {
        a.message
            .as_deref()
            .is_some_and(|m| m.contains("Not saved"))
    });
}

#[test]
fn a_refusal_without_room_leaves_other_messages_alone() {
    let (env, daemon, mut app, mut session) = on_all(&[
        ("a", task_with("uid-a", "Water plants", WEEKLY)),
        ("b", task_with("uid-b", "Sweep", WEEKLY)),
        ("c", task_ics("uid-c", "Water · queued (a sync is running)")),
        (
            "d",
            task_with("uid-d", "Can", "RELATED-TO;RELTYPE=PARENT:uid-c\r\n"),
        ),
    ]);
    let select = |app: &mut App, uid: &str| {
        let rows = app.visible_rows();
        let at = rows
            .iter()
            .position(|r| app.snapshot.tasks[r.task].uid == uid);
        app.cursor = at.unwrap();
    };
    let sync = daemon.hold_long(LongKind::Test);
    select(&mut app, "uid-a");
    step(&mut app, &mut session, Some(key('x')), now());
    app.resize(20, 24);
    fs::write(
        env.vdir().join("inbox/a.ics"),
        task_with("uid-a", "From phone", WEEKLY),
    )
    .unwrap();
    drop(sync);
    pump(&mut app, &mut session, "the refusal waiting", |a| {
        a.message.is_none()
    });
    settle(&mut app, &mut session, "uid-a", from_phone);

    // Another write that queues while the refusal waits.
    let sync = daemon.hold_long(LongKind::Test);
    select(&mut app, "uid-b");
    step(&mut app, &mut session, Some(key('x')), now());
    let said = app.message.clone().unwrap();
    assert!(
        said.starts_with("Done · \"Sweep\"") && said.contains("queued"),
        "{said}"
    );
    for _ in 0..5 {
        step(&mut app, &mut session, None, now());
    }
    assert_eq!(app.message.as_deref(), Some(&said[..]));
    drop(sync);

    // A question naming a task whose title reads like such a message.
    pump(&mut app, &mut session, "the write applied", |a| {
        a.snapshot.find("uid-b").is_some_and(|i| {
            let due = a.snapshot.tasks[i].due.as_ref();
            !a.snapshot.is_pending(i) && format!("{due:?}").contains("2099-01-08")
        })
    });
    select(&mut app, "uid-c");
    step(&mut app, &mut session, Some(key('d')), now());
    step(&mut app, &mut session, Some(key('d')), now());
    let asked = app.message.clone().unwrap();
    assert!(asked.contains("Water · queued"), "{asked}");
    for _ in 0..5 {
        step(&mut app, &mut session, None, now());
    }
    assert_eq!(app.message, Some(asked.clone()));
    // With room for the refusal the question still goes first.
    app.resize(200, 24);
    for _ in 0..5 {
        step(&mut app, &mut session, None, now());
    }
    assert_eq!(app.message, Some(asked));
    assert_eq!(unacknowledged(&env), 1);
    // The answer queues a write: what it says stays its time, then the refusal is shown.
    let sync = daemon.hold_long(LongKind::Test);
    step(&mut app, &mut session, Some(key('d')), now());
    let shown = app.message.clone().unwrap();
    assert!(shown.starts_with("deleted \"Water · queued"), "{shown}");
    for _ in 0..5 {
        step(&mut app, &mut session, None, now());
    }
    assert_eq!(app.message, Some(shown));
    assert_eq!(unacknowledged(&env), 1);
    let refusal = "Not saved: \"Water plants\" changed on another device";
    let later = now() + chrono::Duration::seconds(30);
    for _ in 0..3 {
        step(&mut app, &mut session, None, later);
    }
    assert_eq!(app.message.as_deref(), Some(refusal));
    await_refusals(&env, 0);
    drop(sync);
}

#[test]
fn a_second_refusal_takes_back_its_own_message_only() {
    let (env, daemon, mut app, mut session) = on_all(&[
        ("a", task_with("uid-a", "Water plants", WEEKLY)),
        ("b", task_with("uid-b", "Sweep", WEEKLY)),
    ]);
    for (name, title) in [("a", "Water plants"), ("b", "Sweep")] {
        let uid = format!("uid-{name}");
        let rows = app.visible_rows();
        let at = rows
            .iter()
            .position(|r| app.snapshot.tasks[r.task].uid == uid);
        app.cursor = at.unwrap();
        let sync = daemon.hold_long(LongKind::Test);
        step(&mut app, &mut session, Some(key('x')), now());
        let said = app.message.clone().unwrap();
        assert!(
            said.starts_with(&format!("Done · \"{title}\" · Next")),
            "{said}"
        );
        // The first refusal finds no room and waits.
        app.resize(20, 24);
        let file = env.vdir().join(format!("inbox/{name}.ics"));
        fs::write(file, task_with(&uid, "From phone", WEEKLY)).unwrap();
        drop(sync);
        pump(&mut app, &mut session, "the message withdrawn", |a| {
            a.message.is_none()
        });
        settle(&mut app, &mut session, &uid, from_phone);
    }
    app.resize(200, 24);
    pump(&mut app, &mut session, "both refusals", |a| {
        a.message
            .as_deref()
            .is_some_and(|m| m.matches("Not saved").count() == 2)
    });
    assert!(!app.message.unwrap().contains("Next"));
}

#[test]
fn refusals_that_do_not_fit_together_are_shown_one_after_the_other() {
    let long = "Water plants on the top floor balcony";
    // Whether the line gets its room between the refusals or after both.
    for between in [true, false] {
        let (env, daemon, mut app, mut session) = on_all(&[
            ("a", task_with("uid-a", long, WEEKLY)),
            ("b", task_with("uid-b", "Sweep", WEEKLY)),
        ]);
        for (name, wide) in [("a", false), ("b", between)] {
            let uid = format!("uid-{name}");
            let rows = app.visible_rows();
            let at = rows
                .iter()
                .position(|r| app.snapshot.tasks[r.task].uid == uid);
            app.cursor = at.unwrap();
            let sync = daemon.hold_long(LongKind::Test);
            step(&mut app, &mut session, Some(key('x')), now());
            app.resize(if wide { 80 } else { 20 }, 24);
            let said = app.message.clone();
            let file = env.vdir().join(format!("inbox/{name}.ics"));
            fs::write(file, task_with(&uid, "From phone", WEEKLY)).unwrap();
            drop(sync);
            pump(&mut app, &mut session, "the message withdrawn", |a| {
                a.message != said
            });
            settle(&mut app, &mut session, &uid, from_phone);
        }
        app.resize(80, 24);
        for (title, left) in [(long, 1), ("Sweep", 0)] {
            pump(&mut app, &mut session, "a refusal", |a| a.message.is_some());
            await_refusals(&env, left);
            for _ in 0..5 {
                step(&mut app, &mut session, None, now());
            }
            let row = bottom_row(&mut app);
            assert!(row.contains(&format!("Not saved: \"{title}\"")), "{row}");
            assert_eq!(unacknowledged(&env), left);
            step(&mut app, &mut session, Some(code(KeyCode::Esc)), now());
        }
    }
}

#[test]
fn a_save_refused_meanwhile_does_not_keep_a_stale_date() {
    let (env, daemon, mut app, mut session) = on_all(&[
        ("a", task_with("uid-a", "Water plants", WEEKLY)),
        ("b", task_ics("uid-b", "Sweep")),
    ]);
    let select = |app: &mut App, uid: &str| {
        let rows = app.visible_rows();
        let at = rows
            .iter()
            .position(|r| app.snapshot.tasks[r.task].uid == uid);
        app.cursor = at.unwrap();
    };
    let sync = daemon.hold_long(LongKind::Test);
    select(&mut app, "uid-a");
    step(&mut app, &mut session, Some(key('x')), now());
    let said = app.message.clone().unwrap();
    assert!(said.contains("Next"), "{said}");
    settle(&mut app, &mut session, "uid-a", |a, i| {
        a.snapshot.is_pending(i)
    });
    // An alert needs a due date: the save is refused and the card stays open.
    select(&mut app, "uid-b");
    for k in ['A', '1', '0', 'm'] {
        step(&mut app, &mut session, Some(key(k)), now());
    }
    step(&mut app, &mut session, Some(code(KeyCode::Enter)), now());
    assert!(app.form.is_some(), "{:?}", app.message);
    step(&mut app, &mut session, Some(code(KeyCode::Esc)), now());
    step(&mut app, &mut session, Some(key('y')), now());
    assert!(app.form.is_none());
    assert_eq!(app.message.as_deref(), Some(&said[..]));

    let changed = task_with("uid-a", "From phone", WEEKLY);
    fs::write(env.vdir().join("inbox/a.ics"), changed).unwrap();
    drop(sync);
    pump(&mut app, &mut session, "the refusal", |a| {
        a.message
            .as_deref()
            .is_some_and(|m| m.contains("Not saved"))
    });
    let refusal = "Not saved: \"Water plants\" changed on another device";
    assert_eq!(app.message.as_deref(), Some(refusal));
}

#[test]
fn a_configuration_note_takes_the_answer_of_a_question_away() {
    for (keys, answer) in [("dd", 'd'), ("x", 'x'), ("X", 'X')] {
        let (env, _daemon, mut app, mut session) = on_all(&[
            ("a", task_ics("uid-a", "Trip")),
            (
                "b",
                task_with("uid-b", "Passport", "RELATED-TO;RELTYPE=PARENT:uid-a\r\n"),
            ),
        ]);
        let before = [file_of(&env, "a"), file_of(&env, "b")];
        assert_eq!(selected_title(&app).as_deref(), Some("Trip"));
        for k in keys.chars() {
            step(&mut app, &mut session, Some(key(k)), now());
        }
        assert!(app.message.as_deref().unwrap().contains("\"Trip\""));
        let text = fs::read_to_string(env.config_path()).unwrap();
        let moved = text.replace("/state\"", "/other-state\"");
        fs::write(env.config_path(), moved).unwrap();
        pump(&mut app, &mut session, "the restart note", |a| {
            a.message
                .as_deref()
                .is_some_and(|m| m.contains("restart the daemon"))
        });
        step(&mut app, &mut session, Some(key(answer)), now());
        assert_eq!([file_of(&env, "a"), file_of(&env, "b")], before, "{keys}");
    }
}

#[test]
fn a_task_added_during_a_sync_says_that_it_waits() {
    let (_env, daemon, mut app, mut session) = on_all(&two_tasks());
    app.view = twydo_core::views::NEXT_7_DAYS;
    let sync = daemon.hold_long(LongKind::Test);
    step(&mut app, &mut session, Some(key('o')), now());
    for k in "Rake".chars() {
        step(&mut app, &mut session, Some(key(k)), now());
    }
    step(&mut app, &mut session, Some(code(KeyCode::Enter)), now());
    let said = app.message.clone().unwrap();
    assert!(said.contains("queued (a sync is running)"), "{said}");
    drop(sync);
}
