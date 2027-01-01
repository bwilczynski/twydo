//! Terminal loop: raw mode, key events, and the daemon's updates through the [`link`].
//!
//! The loop owns the [`App`]. The daemon owns the data: snapshots, sync status, refusals and
//! the answers to writes arrive as [`Update`]s from the link thread, and every action the user
//! takes that needs the daemon leaves as a [`Command`]. Nothing here reads the vdir, the
//! configuration or a lock file.

pub mod backend;
pub mod link;

use std::collections::HashSet;
use std::io;
use std::path::Path;
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use chrono_tz::Tz;
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use ratatui::crossterm::event::{
    self, DisableBracketedPaste, EnableBracketedPaste, Event, KeyEventKind,
};
use twydo_core::config::Config;
use twydo_core::sync::resolve::Keep;
use twydo_core::views::Snapshot;
use twydo_daemon::protocol::admin::WireKeep;
use twydo_daemon::protocol::methods::ConfigStatus;

use crate::app::{App, ClientSync, Mode, Outcome, Pane, SYNC_DONE, WriteTarget, Written};
use crate::ui;
use crate::write::Request;
use link::{Command, Link, NO_ANSWER, Update, WriteRequest};

/// How long the loop waits for a key before it looks at the daemon's updates again.
const POLL: Duration = Duration::from_millis(100);
const TICK_EVERY: Duration = Duration::from_secs(30);
/// How long a write waits for the daemon's answer (longer than the link's own 5 s call limit, so a slow fetch after a saved edit is not reported as a failure).
const WRITE_WAIT: Duration = Duration::from_secs(8);
/// The message of a TUI that has not heard from the daemon yet.
const CONNECTING: &str = "connecting to the daemon…";
/// Said when a binding setting of the configuration changed under a running daemon.
const RESTART: &str = "restart the daemon (tdo daemon stop) and reopen tdo";

/// What the loop does after a [`step`].
#[derive(Debug, PartialEq, Eq)]
pub enum Flow {
    Continue,
    Quit,
    /// Edit these notes in `$EDITOR`, then report back with [`App::notes_edited`].
    EditNotes(String),
}

/// What stands between two messages on the status line.
const SEPARATOR: &str = " \u{b7} ";

/// The answer to a write: the result, what else it says, and the clone it makes.
type Answer = (Result<String, String>, Written, Option<String>);

/// The loop's side of the link: the link itself and what the loop remembers between steps.
pub struct Session {
    link: Link,
    /// The `seq` of the next write.
    seq: u64,
    /// The write the loop is waiting for, and its answer once it came.
    awaiting: Option<u64>,
    answer: Option<Answer>,
    /// The last write that was queued: its id, and what the status line said of it.
    waits: Option<(String, String)>,
    /// The `Down` text on the status line, cleared when the link connects.
    down: Option<String>,
    /// Refusals already shown (and acknowledged) in this run.
    seen_refusals: HashSet<String>,
    /// Refusals the status line has not shown, as `(id, message)`; not acknowledged.
    unshown: Vec<(String, String)>,
    /// The line with the refusals last shown, to tell whether it still stands.
    told: Option<String>,
    /// The daemon's notes about its configuration and queue, as last shown.
    notes: Vec<String>,
    /// Whether the daemon's last status said a sync is running.
    running: bool,
    last_tick: Instant,
}

impl Session {
    /// A session over `link` for `app`. An app that has not seen a snapshot ([`first_app`]
    /// without a daemon) carries a message about the connection, which the first
    /// `Connected` or snapshot clears.
    pub fn new(link: Link, app: &App) -> Session {
        Session {
            link,
            seq: 0,
            awaiting: None,
            answer: None,
            waits: None,
            down: (app.snapshot_based_on.revision == 0)
                .then(|| app.message.clone())
                .flatten(),
            seen_refusals: HashSet::new(),
            unshown: Vec::new(),
            told: None,
            notes: Vec::new(),
            running: false,
            last_tick: Instant::now(),
        }
    }

    pub fn link(&self) -> &Link {
        &self.link
    }

    /// Whether `message` is what was said when the last write queued. It is never joined with
    /// another: it goes once its time is up, or when that write is refused.
    fn waits_for(&self, message: &str) -> bool {
        self.waits.as_ref().is_some_and(|(_, said)| said == message)
    }

    /// Whether `message` is of a queued write that was refused since: neither its outcome nor
    /// its undo hint, which would undo another write, holds any more.
    fn refuses(&self, message: &str) -> bool {
        let id = self.waits.as_ref().map(|(id, _)| id);
        self.waits_for(message) && self.unshown.iter().any(|(refused, _)| Some(refused) == id)
    }

    /// Whether the line says that the connection is lost, also when a key added something to it.
    fn says_down(&self, app: &App) -> bool {
        let said = app.message.as_deref();
        let down = self.down.as_deref();
        said.zip(down)
            .is_some_and(|(said, down)| said.starts_with(down))
    }

    /// Whether `message` can stay beside a refusal or a note. What the next `Ctrl-a` adds cannot:
    /// joined to another text it would stand when it is no longer true.
    fn stays(&self, app: &App, message: &str) -> bool {
        message != SYNC_DONE && !self.waits_for(message) && !app.is_closed_offer(message)
    }
}

/// Warns once that the daemon will not start at login, unless the configuration turns the
/// warning off (`[daemon] unit_warning = false`). Without a first snapshot the switch is
/// unknown and the connection message stays.
pub fn unit_notice(app: &mut App, unit_installed: bool) {
    if !unit_installed
        && app.snapshot_based_on.revision != 0
        && app.snapshot.config.daemon.unit_warning
    {
        let warning = "daemon won't start at login; run tdo daemon install";
        // After a warning about the configuration, which is said only once and so stays.
        match app.message.take() {
            Some(first) => app.message = Some(format!("{first}; {warning}")),
            None => app.notice(warning),
        }
    }
}

/// The app to start with: built from the first snapshot the link delivers within `wait`.
/// Without one (the daemon is down, or slow to start) the app starts empty with a message
/// about the connection; the loop fills it in when the link connects. Configuration warnings
/// are the first status-line message.
pub fn first_app(link: &Link, vdir: Option<&Path>, wait: Duration) -> App {
    let end = Instant::now() + wait;
    let mut down = None;
    let mut first = None;
    loop {
        match link.next_update(end.saturating_duration_since(Instant::now())) {
            Some(Update::Snapshot {
                based_on, snapshot, ..
            }) => {
                first = Some((Some(based_on), snapshot));
                break;
            }
            Some(Update::Down(m)) => {
                down = Some(m);
                break;
            }
            Some(_) => {}
            None => break,
        }
    }
    let (based_on, snapshot) = first.unwrap_or_else(|| {
        let vdir = vdir.map(Path::to_path_buf).unwrap_or_default();
        (None, Snapshot::empty(Config::with_vdir(vdir)))
    });
    let tz = snapshot.tz();
    let warnings = snapshot.config.warnings();
    let mut app = App::new(snapshot, Utc::now().with_timezone(&tz));
    // The usual first move is to pick a view or list.
    app.focus = Pane::Sidebar;
    if let Some(based_on) = based_on {
        app.snapshot_based_on = based_on;
    }
    if app.snapshot_based_on.revision == 0 {
        app.message = Some(down.unwrap_or_else(|| CONNECTING.into()));
    } else if !warnings.is_empty() {
        app.message = Some(warnings.join("; "));
    }
    app
}

/// Run the TUI until the user quits. The terminal is restored on exit and on panic.
pub fn run(mut app: App, link: Link, tz: Tz) -> io::Result<()> {
    let mut session = Session::new(link, &app);
    let mut terminal = init_terminal();
    let result = event_loop(&mut terminal, &mut app, &mut session, tz);
    restore_terminal();
    // Quitting starts no sync: the daemon decides when to sync.
    result
}

fn event_loop(terminal: &mut Tui, app: &mut App, session: &mut Session, tz: Tz) -> io::Result<()> {
    let size = terminal.size()?;
    app.resize(size.width, size.height);
    loop {
        terminal.draw(|f| ui::draw(f, app))?;
        let event = if event::poll(POLL)? {
            Some(event::read()?)
        } else {
            None
        };
        match step(app, session, event, Utc::now().with_timezone(&tz)) {
            Flow::Continue => {}
            Flow::Quit => return Ok(()),
            Flow::EditNotes(notes) => {
                restore_terminal();
                let editor = crate::editor::editor_command(
                    std::env::var("VISUAL").ok().as_deref(),
                    std::env::var("EDITOR").ok().as_deref(),
                );
                let result = crate::editor::edit_text(&editor, &notes);
                *terminal = init_terminal();
                terminal.clear()?;
                let size = terminal.size()?;
                app.resize(size.width, size.height);
                app.notes_edited(result);
            }
        }
    }
}

/// One turn of the loop: apply the daemon's updates, then the event (a key, a paste, a resize),
/// then the clock. Never waits for the daemon, except for the answer to a write the event
/// asked for (up to [`WRITE_WAIT`]; the next key is not handled before it).
pub fn step(app: &mut App, session: &mut Session, event: Option<Event>, now: DateTime<Tz>) -> Flow {
    // Before the updates: a key is meant for the last frame, not for what they bring.
    let drawn = app.drawn();
    let typed = match &event {
        Some(Event::Key(k)) => k.kind != KeyEventKind::Release,
        Some(Event::Paste(_)) => true,
        _ => false,
    };
    if typed {
        app.stop_following();
    }
    let updates: Vec<Update> = session.link.try_updates().collect();
    for update in updates {
        apply(app, session, update);
    }
    let mut flow = Flow::Continue;
    let mut ticked = false;
    match event {
        Some(Event::Key(k)) if typed => {
            let o = app.key_drawn(k, now, &drawn);
            flow = outcome(app, session, o);
            ticked = true;
        }
        Some(Event::Paste(text)) => {
            app.paste_drawn(&text, &drawn);
            ticked = true;
        }
        Some(Event::Resize(w, h)) => {
            app.resize(w, h);
            ticked = true;
        }
        _ => {}
    }
    // What the event or an update made the backups panel ask.
    for (n, ask) in app.backup_asks() {
        session.link.send(Command::Backups(n, ask));
    }
    app.sync_activity.observe(session.running, Instant::now());
    app.expire_message(now);
    if ticked || session.last_tick.elapsed() >= TICK_EVERY {
        app.tick(now);
        session.last_tick = Instant::now();
    }
    app.drop_old_offer();
    // Last, so nothing replaces them before the loop draws.
    if flow == Flow::Continue {
        show_refusals(app, session);
    }
    flow
}

/// Sends what `o` asks of the daemon.
fn outcome(app: &mut App, session: &mut Session, o: Outcome) -> Flow {
    let link = &session.link;
    match o {
        Outcome::Continue => {}
        Outcome::Quit => return Flow::Quit,
        Outcome::EditNotes(notes) => return Flow::EditNotes(notes),
        // `sync.run` waits its turn behind a running job, so nothing is refused here.
        Outcome::Sync {
            force_delete,
            discover,
        } => link.send(Command::Sync {
            force_delete: force_delete.into_iter().collect(),
            discover,
        }),
        Outcome::SyncSwitch(on) => link.send(Command::SetAuto(on)),
        Outcome::Resolve { id, keep } => link.send(Command::Resolve {
            id,
            keep: match keep {
                Keep::Local => WireKeep::Local,
                Keep::Remote => WireKeep::Remote,
                Keep::Current => WireKeep::Current,
            },
        }),
        Outcome::ForgetList(preview) => link.send(Command::Forget {
            name: preview.name,
            collection: preview.collection,
        }),
        Outcome::ManageList(action) => link.send(Command::List(action)),
        Outcome::ManageFilter(change) => link.send(Command::Filter(change)),
        Outcome::Restore(call) => link.send(Command::Restore(call)),
        Outcome::Write(request) => write(app, session, request),
    }
    Flow::Continue
}

/// Sends a write and waits for its answer (see [`WRITE_WAIT`]), handling other updates meanwhile.
fn write(app: &mut App, session: &mut Session, request: Request) {
    if session.link.based_on().is_none() {
        // The daemon never sent a snapshot: nothing here can be planned against it.
        app.write_refused();
        let why = session
            .down
            .clone()
            .unwrap_or_else(|| "daemon not running; try again".into());
        return app.write_finished(Err(why));
    }
    // The pair of the snapshot the write was planned on, never the link's newest: the link
    // may already be on a restarted daemon whose snapshot the app has not handled.
    let based_on = app.write_based_on();
    let target = app.write_target(&request);
    session.seq += 1;
    let seq = session.seq;
    session.awaiting = Some(seq);
    session.answer = None;
    session.link.send(Command::Write {
        seq,
        write: WriteRequest { request, based_on },
    });
    let end = Instant::now() + WRITE_WAIT;
    let answer = loop {
        if let Some(r) = session.answer.take() {
            break r;
        }
        let left = end.saturating_duration_since(Instant::now());
        if left.is_zero() {
            // The link still holds the write and sends it again after it reconnects; a late
            // answer is ignored, and the data arrives as a snapshot.
            break (Err(NO_ANSWER.to_string()), Written::default(), None);
        }
        if let Some(update) = session.link.next_update(left) {
            apply(app, session, update);
        }
    };
    session.awaiting = None;
    answered(app, session, target, answer);
}

/// Takes the answer to a write into the app. `target` is the task a queued one is about.
fn answered(app: &mut App, session: &mut Session, target: Option<WriteTarget>, answer: Answer) {
    let (result, written, cloned) = answer;
    if result.is_err() {
        app.write_refused();
    }
    let queued = written.queued.clone();
    if queued.is_some()
        && let Some(target) = target
    {
        app.write_queued(target);
    }
    app.write_answered(result, written);
    // The refusal can come before the answer.
    tell_refused(app, session);
    // Any other write may leave what was said of the queued one on the line.
    if queued.is_some() {
        session.waits = queued.zip(app.message.clone());
    }
    if let Some(uid) = cloned {
        app.follow_clone(uid);
    }
}

/// Tells the app which queued writes were refused, so that it offers nothing of them.
fn tell_refused(app: &mut App, session: &Session) {
    let ids: Vec<&str> = session.unshown.iter().map(|(id, _)| id.as_str()).collect();
    app.writes_refused(&ids);
}

/// Applies one update from the link to the app, as a turn of its own.
pub fn handle(app: &mut App, session: &mut Session, update: Update) {
    apply(app, session, update);
    show_refusals(app, session);
}

/// Puts the refusals nobody has seen on the status line and acknowledges them, once the user
/// can read it (see [`ui::message_visible`]). Until then they stay unacknowledged, so a later
/// run shows them.
///
/// A question waits for its answer first: the next key gives it, so it must stay in sight. So
/// does what was said of a write that is still queued, for the seconds it shows, and what is said
/// of a lost connection, which the next one clears. Refusals that do not fit beside what is on
/// the line wait until that is dismissed.
fn show_refusals(app: &mut App, session: &mut Session) {
    if session.unshown.is_empty() || app.asking() {
        return;
    }
    if session.says_down(app) {
        return;
    }
    if app.holds_refusals() {
        return;
    }
    let visible = ui::message_visible(app);
    if (visible || app.mode == Mode::Normal)
        && let Some(said) = &app.message
        && session.waits_for(said)
    {
        if !session.refuses(said) {
            return;
        }
        app.message = None;
    }
    if !visible {
        return;
    }
    let beside = app
        .message
        .clone()
        .filter(|m| session.told.as_ref() == Some(m) || session.stays(app, m));
    let line = |n: usize| {
        let new = session.unshown[..n].iter().map(|(_, text)| text.as_str());
        new.chain(beside.as_deref())
            .collect::<Vec<_>>()
            .join(SEPARATOR)
    };
    let least = usize::from(beside.is_none());
    let fits = |n: &usize| *n == least || ui::message_fits(app, &line(*n));
    let n = (least..=session.unshown.len()).take_while(fits).last();
    let Some(n) = n.filter(|n| *n > 0) else {
        return;
    };
    let shown = line(n);
    let ids = session.unshown.drain(..n).map(|(id, _)| id).collect();
    session.link.send(Command::Ack(ids));
    session.told = Some(shown.clone());
    app.message = Some(shown);
}

/// The link is connected: takes what was said about the connection off the status line.
fn clear_down(app: &mut App, session: &mut Session) {
    if session.says_down(app) {
        app.message = None;
    }
    session.down = None;
}

fn apply(app: &mut App, session: &mut Session, update: Update) {
    match update {
        Update::Snapshot {
            based_on, snapshot, ..
        } => {
            // `first_app` may have taken the `Connected` before a snapshot that came late.
            clear_down(app, session);
            app.snapshot_based_on = based_on;
            let known = app.snapshot.config.warnings();
            app.reload(snapshot);
            let warnings = app.snapshot.config.warnings();
            if !warnings.is_empty() && warnings != known {
                app.message = Some(warnings.join("; "));
            }
        }
        Update::Status(status) => status_update(app, session, status),
        Update::Down(message) => {
            app.stop_awaiting();
            session.down = Some(message.clone());
            app.message = Some(message);
        }
        Update::Connected { restarted, .. } => {
            clear_down(app, session);
            if restarted {
                app.daemon_restarted();
            }
        }
        Update::Written {
            seq,
            result,
            written,
            cloned,
        } => {
            if session.awaiting == Some(seq) {
                session.answer = Some((result, written, cloned));
            } else {
                app.tasks_moved(&written.moved);
            }
        }
        // A sync that went well says nothing; the status line shows the new state.
        Update::SyncDone(message) if message == SYNC_DONE => {}
        Update::SyncDone(message) => app.sync_finished(message),
        Update::Forgot(message) => app.message = Some(message),
        Update::FilterDone { change, result } => app.filter_finished(&change, result),
        Update::ListDone(completion) => app.list_finished(completion),
        Update::Backups(n, answer) => app.backup_answer(n, answer),
        Update::Restore(end) => app.restore_ended(end),
    }
}

/// The daemon's status: the sync summary for the status line and the conflict overlay, the
/// refusals nobody has seen (kept for [`show_refusals`]), and what is wrong with its
/// configuration or queue (shown once per change).
fn status_update(app: &mut App, session: &mut Session, status: ClientSync) {
    session.running = status.running();
    let before = session.unshown.len();
    let fresh = status
        .refusals
        .iter()
        .filter(|r| session.seen_refusals.insert(r.id.clone()));
    session
        .unshown
        .extend(fresh.map(|r| (r.id.clone(), r.message.clone())));
    tell_refused(app, session);
    let notes = notes_of(&status);
    if notes != session.notes {
        if !notes.is_empty() {
            let mut shown = notes.clone();
            // Refusals about to be shown keep what the line said, but for a question: beside a note
            // it can no longer be answered.
            if session.unshown.len() > before && !app.asking() {
                let offers = app.offers_follow();
                let said = app.message.take();
                shown.extend(said.filter(|m| !offers && session.stays(app, m)));
            }
            app.message = Some(shown.join(" \u{b7} "));
        }
        session.notes = notes;
    }
    app.backup = status.backup.clone();
    let configured = status.sync.is_some();
    app.set_sync(configured.then_some(status));
}

/// What the status says is wrong, one line each.
fn notes_of(status: &ClientSync) -> Vec<String> {
    let ConfigStatus {
        error,
        restart_needed,
    } = &status.config;
    let mut notes = Vec::new();
    if let Some(e) = error {
        notes.push(format!("Cannot reload list preferences: {e}"));
    }
    if !restart_needed.is_empty() {
        notes.push(format!(
            "Configuration changed ({}); {RESTART} to use it",
            restart_needed.join(", ")
        ));
    }
    if let Some(e) = &status.drain_error {
        notes.push(format!("queued edits not saved: {e}"));
    }
    if let Some(e) = &status.notifier_error {
        notes.push(e.clone());
    }
    if let Some(b) = &status.backup {
        // The details are in `:errors`.
        if b.error.is_some() {
            notes.push("no backups are being made (:errors)".into());
        }
        if !b.warnings.is_empty() {
            notes.push("a warning about the backups (:errors)".into());
        }
    }
    notes
}

/// The TUI's terminal: crossterm on stdout, behind [`backend::WideSafe`].
type Tui = Terminal<backend::WideSafe<CrosstermBackend<io::Stdout>>>;

/// Raw mode and the alternate screen, with bracketed paste so a paste arrives as one
/// event rather than as keys.
fn init_terminal() -> Tui {
    // `ratatui::init` sets up raw mode, the alternate screen and the panic hook that restores
    // them; its terminal is replaced by one whose backend positions cells after wide emoji.
    drop(ratatui::init());
    let _ = ratatui::crossterm::execute!(io::stdout(), EnableBracketedPaste);
    Terminal::new(backend::WideSafe(CrosstermBackend::new(io::stdout())))
        .expect("failed to initialize terminal")
}

fn restore_terminal() {
    let _ = ratatui::crossterm::execute!(io::stdout(), DisableBracketedPaste);
    ratatui::restore();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::ConnectError;
    use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use twydo_core::views::View;
    use twydo_daemon::protocol::events::Cause;
    use twydo_daemon::protocol::methods::{BasedOn, RefusalView, SyncState, SyncView};

    const FORCE_DELETE: &str = "list \"inbox\" was emptied on the server; to apply that here run: tdo sync --force-delete \"inbox\"";

    /// A link that never connects, so nothing but the test feeds the loop.
    fn offline() -> Link {
        Link::start_with(Box::new(|_| Err(ConnectError::Unavailable("test".into()))))
    }

    fn snapshot(titles: &[&str]) -> Snapshot {
        let dir = tempfile::tempdir().unwrap();
        let list = dir.path().join("inbox");
        std::fs::create_dir_all(&list).unwrap();
        for (i, t) in titles.iter().enumerate() {
            std::fs::write(
                list.join(format!("t{i}.ics")),
                format!(
                    "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VTODO\r\nUID:synthetic-{i}\r\nSUMMARY:{t}\r\nEND:VTODO\r\nEND:VCALENDAR\r\n"
                ),
            )
            .unwrap();
        }
        let cfg = Config::with_vdir(dir.path().to_path_buf());
        Snapshot::new(twydo_core::vdir::load(dir.path()).unwrap(), cfg)
    }

    fn update(revision: u64, titles: &[&str]) -> Update {
        Update::Snapshot {
            based_on: BasedOn {
                epoch: "e".into(),
                revision,
            },
            snapshot: snapshot(titles),
            cause: Cause::Unknown,
            uids: Vec::new(),
        }
    }

    /// An app and session on a first snapshot with one task in `inbox`.
    fn inbox() -> (App, Session) {
        let first = snapshot(&["Synthetic task"]);
        let mut app = App::new(first, Utc::now().with_timezone(&chrono_tz::UTC));
        app.view = View::List("inbox".into());
        app.snapshot_based_on.revision = 1;
        assert_eq!(app.visible_rows().len(), 1);
        let session = Session::new(offline(), &app);
        (app, session)
    }

    fn later() -> DateTime<Tz> {
        Utc::now().with_timezone(&chrono_tz::UTC) + chrono::Duration::hours(1)
    }

    fn refusal(id: &str, message: &str) -> crate::app::ClientSync {
        let mut s = status();
        s.refusals.push(RefusalView {
            id: id.into(),
            message: message.into(),
            session: None,
            request_id: None,
            at: Utc::now(),
        });
        s
    }

    fn status() -> ClientSync {
        ClientSync {
            sync: None,
            unsynced: 0,
            queued: 0,
            conflicts: Vec::new(),
            refusals: Vec::new(),
            config: ConfigStatus::default(),
            drain_error: None,
            notifier_error: None,
            backup: None,
        }
    }

    #[test]
    fn the_notes_name_a_failed_reminder_delivery() {
        let mut s = status();
        assert!(notes_of(&s).is_empty());
        s.drain_error = Some("disk full".into());
        s.notifier_error = Some("cannot deliver reminders: no bus".into());
        assert_eq!(
            notes_of(&s),
            [
                "queued edits not saved: disk full",
                "cannot deliver reminders: no bus"
            ]
        );
    }

    /// The daemon can refuse a queued write before the answer to it is handled.
    #[test]
    fn a_refusal_before_the_answer_leaves_no_offer() {
        let (mut app, mut session) = inbox();
        let uid = app.snapshot.tasks[0].uid.clone();
        let revs = [(uid.clone(), "written".to_string())].into();
        app.snapshot = app.snapshot.clone().with_revs(revs);
        app.view = View::List("inbox".into());
        app.focus = Pane::Tasks;
        let postpone = KeyEvent::new(KeyCode::Char('T'), KeyModifiers::NONE);
        for refused in [false, true] {
            assert!(matches!(app.handle_key(postpone), Outcome::Write(_)));
            if refused {
                apply(
                    &mut app,
                    &mut session,
                    Update::Status(refusal("item-1", "Not saved: it")),
                );
            }
            app.view = View::Done;
            let written = Written {
                task: Some(twydo_daemon::protocol::methods::Created {
                    uid: uid.clone(),
                    rev: "written".into(),
                }),
                queued: Some("item-1".into()),
                ..Written::default()
            };
            answered(
                &mut app,
                &mut session,
                None,
                (Ok("saved".into()), written, None),
            );
            assert_eq!(app.offers_follow(), !refused, "{:?}", app.message);
            app.view = View::List("inbox".into());
        }
        app.view = View::Done;
        app.resize(80, 24);
        session.waits = None;
        app.message = None;
        show_refusals(&mut app, &mut session);
        assert_eq!(app.message.as_deref(), Some("Not saved: it"));
    }

    #[test]
    fn sync_completion_after_an_emptied_list_shows_no_rows_and_no_message() {
        let (mut app, mut session) = inbox();
        // The daemon applied an empty server list and sent the snapshot, then the sync ended.
        handle(&mut app, &mut session, update(2, &[]));
        handle(&mut app, &mut session, Update::SyncDone(SYNC_DONE.into()));

        assert!(app.visible_rows().is_empty());
        assert!(app.snapshot.tasks.is_empty());
        assert_eq!(app.snapshot_based_on.revision, 2);
        assert_eq!(app.view, View::List("inbox".into()));
        assert_eq!(app.message, None);
    }

    #[test]
    fn a_failed_sync_keeps_its_message_after_the_snapshot() {
        let (mut app, mut session) = inbox();
        handle(&mut app, &mut session, update(2, &["Synthetic task"]));
        handle(
            &mut app,
            &mut session,
            Update::SyncDone(FORCE_DELETE.into()),
        );

        assert_eq!(app.message.as_deref(), Some(FORCE_DELETE));
        app.expire_message(later());
        assert_eq!(app.message.as_deref(), Some(FORCE_DELETE), "errors stay");
    }

    #[test]
    fn a_good_sync_leaves_the_message_alone() {
        let (mut app, mut session) = inbox();
        app.message = Some("undone: Synthetic task".into());
        handle(&mut app, &mut session, Update::SyncDone(SYNC_DONE.into()));
        assert_eq!(app.message.as_deref(), Some("undone: Synthetic task"));
    }

    #[test]
    fn the_down_message_stays_until_the_link_connects() {
        let (mut app, mut session) = inbox();
        let down = "daemon not running: gone; retrying";
        handle(&mut app, &mut session, Update::Down(down.into()));
        assert_eq!(app.message.as_deref(), Some(down));
        app.expire_message(later());
        assert_eq!(app.message.as_deref(), Some(down));

        handle(
            &mut app,
            &mut session,
            Update::Connected {
                epoch: "e".into(),
                restarted: false,
            },
        );
        assert_eq!(app.message, None);

        // Another message is not the daemon's to clear.
        handle(&mut app, &mut session, Update::Down(down.into()));
        app.message = Some("something else".into());
        handle(
            &mut app,
            &mut session,
            Update::Connected {
                epoch: "e".into(),
                restarted: false,
            },
        );
        assert_eq!(app.message.as_deref(), Some("something else"));
    }

    #[test]
    fn a_restarted_daemon_is_announced_once_and_the_note_clears_itself() {
        let (mut app, mut session) = inbox();
        handle(
            &mut app,
            &mut session,
            Update::Connected {
                epoch: "e2".into(),
                restarted: true,
            },
        );
        assert_eq!(app.message.as_deref(), Some("daemon restarted"));
        app.expire_message(Utc::now().with_timezone(&chrono_tz::UTC));
        app.expire_message(later());
        assert_eq!(app.message, None);
    }

    /// Revisions start again after a restart, so the move picker's revision check cannot see
    /// a change: the restart itself closes the picker.
    #[test]
    fn a_restart_closes_an_open_move_picker() {
        let (mut app, mut session) = inbox();
        app.picker = Some(crate::app::ListPicker {
            action: crate::app::ListPickerAction::Move("synthetic".into()),
            targets: vec![crate::app::PickerTarget::List("elsewhere".into())],
            based_on: app.snapshot_based_on.clone(),
            cursor: 0,
            query: String::new(),
            query_caret: Default::default(),
            filtering: false,
            note: None,
        });
        handle(
            &mut app,
            &mut session,
            Update::Connected {
                epoch: "e2".into(),
                restarted: true,
            },
        );
        assert!(app.picker.is_none());
        assert_eq!(
            app.message.as_deref(),
            Some("daemon restarted; press m again")
        );
    }

    #[test]
    fn the_tui_starts_with_the_sidebar_focused() {
        let app = first_app(&offline(), None, Duration::from_millis(50));
        assert_eq!(app.focus, Pane::Sidebar);
    }

    #[test]
    fn an_app_that_started_without_the_daemon_drops_its_message_on_connect() {
        let link = offline();
        let app = first_app(&link, None, Duration::from_millis(50));
        assert_eq!(app.snapshot_based_on.revision, 0);
        let mut app = app;
        assert!(app.message.is_some(), "it says what it is waiting for");
        let mut session = Session::new(link, &app);
        handle(
            &mut app,
            &mut session,
            Update::Connected {
                epoch: "e".into(),
                restarted: false,
            },
        );
        assert_eq!(app.message, None);
    }

    /// The daemon answered the connection in time but not the first snapshot, so `first_app`
    /// has already taken the `Connected` update.
    #[test]
    fn a_first_snapshot_that_comes_late_clears_the_connecting_message() {
        let link = Link::scripted(vec![Update::Connected {
            epoch: "e".into(),
            restarted: false,
        }]);
        let mut app = first_app(&link, None, Duration::from_millis(50));
        assert_eq!(app.message.as_deref(), Some(CONNECTING));
        let mut session = Session::new(link, &app);

        handle(&mut app, &mut session, update(1, &["Synthetic task"]));
        assert_eq!(app.message, None);
    }

    #[test]
    fn a_late_first_snapshot_leaves_another_message() {
        let link = Link::scripted(Vec::new());
        let mut app = first_app(&link, None, Duration::from_millis(50));
        let mut session = Session::new(link, &app);
        app.message = Some("something else".into());

        handle(&mut app, &mut session, update(1, &["Synthetic task"]));
        assert_eq!(app.message.as_deref(), Some("something else"));
    }

    #[test]
    fn refusals_wait_for_a_screen_wide_enough_to_say_them() {
        let (mut app, mut session) = inbox();
        app.resize(12, 24);
        handle(
            &mut app,
            &mut session,
            Update::Status(refusal("op-1", "first")),
        );
        assert_eq!(app.message, None);
        app.resize(80, 24);
        handle(&mut app, &mut session, Update::Status(status()));
        assert_eq!(app.message.as_deref(), Some("first"));
    }

    #[test]
    fn a_refusal_waits_while_a_first_d_covers_the_line() {
        let (mut app, mut session) = inbox();
        app.resize(80, 24);
        app.view = View::All;
        let press = |app: &mut App, code| {
            app.handle_key(KeyEvent::new(code, KeyModifiers::NONE));
        };
        press(&mut app, KeyCode::Char('d'));
        handle(
            &mut app,
            &mut session,
            Update::Status(refusal("op-1", "first")),
        );
        assert_eq!(app.message, None);
        assert_eq!(session.unshown.len(), 1, "not acknowledged");

        press(&mut app, KeyCode::Esc);
        show_refusals(&mut app, &mut session);
        assert_eq!(app.message.as_deref(), Some("first"));
    }

    #[test]
    fn a_refusal_waits_for_the_connection_and_does_not_keep_the_down_message() {
        let (mut app, mut session) = inbox();
        app.resize(12, 24);
        handle(
            &mut app,
            &mut session,
            Update::Status(refusal("op-1", "first")),
        );
        let down = "daemon not running: gone; retrying";
        handle(&mut app, &mut session, Update::Down(down.into()));
        app.resize(120, 24);
        show_refusals(&mut app, &mut session);
        assert_eq!(app.message.as_deref(), Some(down));
        assert_eq!(session.unshown.len(), 1, "not acknowledged");

        handle(
            &mut app,
            &mut session,
            Update::Connected {
                epoch: "e".into(),
                restarted: false,
            },
        );
        assert_eq!(app.message.as_deref(), Some("first"));
    }

    #[test]
    fn refusals_show_once_and_never_again_in_this_run() {
        let (mut app, mut session) = inbox();
        let r = refusal(
            "op-1",
            "Not saved: \"Synthetic task\" changed on another device",
        );
        handle(&mut app, &mut session, Update::Status(r.clone()));
        assert_eq!(
            app.message.as_deref(),
            Some("Not saved: \"Synthetic task\" changed on another device")
        );
        app.message = None;
        handle(&mut app, &mut session, Update::Status(r.clone()));
        assert_eq!(app.message, None, "the same refusal is not shown again");

        // Two new ones are joined; the older one is not repeated.
        let mut two = refusal("op-1", "first");
        two.refusals.push(r.refusals[0].clone());
        two.refusals[1].id = "op-2".into();
        two.refusals[1].message = "second".into();
        two.refusals.push(r.refusals[0].clone());
        two.refusals[2].id = "op-3".into();
        two.refusals[2].message = "third".into();
        handle(&mut app, &mut session, Update::Status(two));
        assert_eq!(app.message.as_deref(), Some("second · third"));
    }

    #[test]
    fn a_refusal_behind_a_warning_as_wide_as_it_is_drawn_waits() {
        let (mut app, mut session) = inbox();
        app.resize(80, 24);
        let mut s = refusal("op-1", "Not saved: changed on disk");
        // Pairs that join into one cell when measured together and are drawn in two.
        s.sync = Some(SyncView {
            state: SyncState::Idle,
            auto: true,
            last_success: None,
            last_attempt: None,
            next_attempt: None,
            failures: 1,
            last_error: Some("\u{644}\u{627}".repeat(30)),
            job_id: None,
            collections: Default::default(),
            metasync_error: None,
            discovery_error: None,
        });
        handle(&mut app, &mut session, Update::Status(s.clone()));
        assert_eq!(app.message, None);
        assert_eq!(session.unshown.len(), 1, "not acknowledged");
        app.resize(120, 24);
        handle(&mut app, &mut session, Update::Status(s));
        assert_eq!(app.message.as_deref(), Some("Not saved: changed on disk"));
    }

    #[test]
    fn refusals_and_config_notes_in_one_status_are_both_shown() {
        let (mut app, mut session) = inbox();
        let mut s = refusal(
            "op-1",
            "Not saved: \"Synthetic task\" changed on another device",
        );
        s.config.restart_needed = vec!["vdir".into()];
        handle(&mut app, &mut session, Update::Status(s));
        let shown = app.message.unwrap();
        assert!(shown.starts_with("Not saved: "), "{shown}");
        assert!(shown.contains(" · Configuration changed (vdir)"), "{shown}");
    }

    #[test]
    fn a_note_and_a_refusal_together_leave_no_question_that_cannot_be_answered() {
        let (mut app, mut session) = inbox();
        app.ask('D', "delete \"Trip\"? d to confirm".into());
        let mut s = refusal("op-1", "Not saved: \"Rake\"");
        s.drain_error = Some("disk full".into());
        handle(&mut app, &mut session, Update::Status(s));
        assert!(!app.asking());
        let shown = app.message.as_deref();
        assert_eq!(
            shown,
            Some("Not saved: \"Rake\" · queued edits not saved: disk full")
        );
    }

    #[test]
    fn a_note_and_a_refusal_together_leave_nothing_of_the_next_ctrl_a() {
        let (mut app, mut session) = inbox();
        let at = Utc::now().format("%Y%m%dT%H%M%SZ");
        let closed = format!("Old\r\nSTATUS:COMPLETED\r\nCOMPLETED:{at}");
        app.reload(snapshot(&["Synthetic task", &closed]));
        app.focus = crate::app::Pane::Tasks;
        app.resize(120, 24);
        app.handle_key(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::CONTROL));
        let offer = "1 open marked · ^a again adds 1 closed";
        assert_eq!(app.message.as_deref(), Some(offer));
        let mut s = refusal("op-1", "Not saved: \"Rake\"");
        s.drain_error = Some("disk full".into());
        handle(&mut app, &mut session, Update::Status(s));
        assert_eq!(
            app.message.as_deref(),
            Some("Not saved: \"Rake\" · queued edits not saved: disk full")
        );
    }

    #[test]
    fn a_note_in_place_of_a_question_is_not_hidden_by_the_refusal_that_waited() {
        let (mut app, mut session) = inbox();
        app.resize(80, 24);
        app.ask('D', "delete \"Trip\"? d to confirm".into());
        let question = app.message.clone();
        let refused = "Not saved: \"Water plants on the terrace now\" changed on another device";
        let mut s = refusal("op-1", refused);
        handle(&mut app, &mut session, Update::Status(s.clone()));
        assert_eq!(app.message, question);

        s.config.restart_needed = vec!["vdir".into()];
        handle(&mut app, &mut session, Update::Status(s.clone()));
        let shown = app.message.take().unwrap();
        assert!(shown.starts_with("Configuration changed"), "{shown}");
        assert_eq!(session.unshown.len(), 1, "not acknowledged");
        // Dismissed, it makes room for the refusal.
        handle(&mut app, &mut session, Update::Status(s));
        assert_eq!(app.message.as_deref(), Some(refused));
    }

    #[test]
    fn a_configuration_problem_is_shown_once_per_change() {
        let (mut app, mut session) = inbox();
        let mut s = status();
        s.config.restart_needed = vec!["vdir".into()];
        handle(&mut app, &mut session, Update::Status(s.clone()));
        let shown = app.message.clone().unwrap();
        assert!(
            shown.contains("restart the daemon (tdo daemon stop) and reopen tdo"),
            "{shown}"
        );
        assert!(shown.contains("vdir"), "{shown}");

        app.message = None;
        handle(&mut app, &mut session, Update::Status(s.clone()));
        assert_eq!(app.message, None, "unchanged: not shown again");

        s.config.error = Some("bad".into());
        handle(&mut app, &mut session, Update::Status(s));
        assert!(
            app.message
                .unwrap()
                .contains("Cannot reload list preferences: bad")
        );
    }

    #[test]
    fn a_stale_answer_is_ignored_and_the_status_drives_the_sync_state() {
        let (mut app, mut session) = inbox();
        handle(
            &mut app,
            &mut session,
            Update::Written {
                seq: 9,
                result: Ok("late".into()),
                written: Written::default(),
                cloned: None,
            },
        );
        assert_eq!(app.message, None);
        assert!(session.answer.is_none());

        // Without `[sync]` the app keeps no sync state; with it, the status is kept.
        handle(&mut app, &mut session, Update::Status(status()));
        assert!(app.sync.is_none());
    }

    #[test]
    fn a_write_refused_at_once_while_down_leaves_the_card_with_the_reason() {
        let (mut app, mut session) = inbox();
        let down = "daemon not running: gone; retrying";
        handle(&mut app, &mut session, Update::Down(down.into()));
        // No snapshot was ever sent through this link, so nothing is planned against one.
        write(
            &mut app,
            &mut session,
            Request::Apply(twydo_core::edit::Op::Complete {
                uid: "synthetic-0".into(),
            }),
        );
        assert_eq!(app.message.as_deref(), Some(down));
    }
}
