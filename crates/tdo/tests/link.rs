//! The TUI link against an in-process daemon. Every test has its own socket; content is
//! synthetic and no real vdirsyncer runs.

mod common;

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use common::{TestEnv, link_to, list_env};
use serde_json::json;
use tdo::app::{ListAction, ListCompletion, SYNC_DONE};
use tdo::term::link::{Command, Connector, Link, Update, WriteRequest, sync_message};
use tdo::write::Request;
use twydo_core::config::Config;
use twydo_core::edit::{Change, Op};
use twydo_core::lists::{ListRequest, ListResult};
use twydo_daemon::protocol::events::Cause;
use twydo_daemon::protocol::methods::{SyncState, SyncView, WireCollState};
use twydo_daemon::protocol::sync::{SyncOutcome, SyncResult};
use twydo_daemon::server::{Daemon, DaemonOptions};

const BOUND: Duration = Duration::from_secs(20);

fn link_for(env: &TestEnv) -> Link {
    link_to(env.socket(), env.instance())
}

/// Updates until `pick` accepts one, within [`BOUND`].
fn until<T>(link: &Link, mut pick: impl FnMut(Update) -> Option<T>) -> T {
    let end = Instant::now() + BOUND;
    loop {
        let left = end.saturating_duration_since(Instant::now());
        let Some(u) = link.next_update(left) else {
            panic!("no matching update within {BOUND:?}");
        };
        if let Some(t) = pick(u) {
            return t;
        }
    }
}

fn task_ics(uid: &str, summary: &str) -> String {
    format!(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//synthetic//EN\r\nBEGIN:VTODO\r\nUID:{uid}\r\n\
         SUMMARY:{summary}\r\nEND:VTODO\r\nEND:VCALENDAR\r\n"
    )
}

#[test]
fn link_delivers_the_first_snapshot_and_status() {
    let env = TestEnv::new("");
    fs::write(
        env.vdir().join("inbox/a.ics"),
        task_ics("uid-a", "Synthetic"),
    )
    .unwrap();
    let _daemon = env.in_process_daemon(None);
    let link = link_for(&env);
    let mut seen = Vec::new();
    let (mut snapshot, mut status) = (None, None);
    until(&link, |u| {
        match u {
            Update::Connected { restarted, .. } => {
                assert!(!restarted);
                seen.push("connected");
            }
            Update::Snapshot {
                based_on,
                snapshot: s,
                ..
            } => {
                seen.push("snapshot");
                snapshot = Some((based_on.revision, s.tasks.len()));
            }
            Update::Status(s) => {
                seen.push("status");
                status = Some(s);
            }
            other => panic!("unexpected {other:?}"),
        }
        (snapshot.is_some() && status.is_some()).then_some(())
    });
    assert_eq!(seen[0], "connected");
    assert_eq!(snapshot.unwrap().1, 1);
    // No [sync]: the status has no sync part.
    assert!(status.unwrap().sync.is_none());
    let based_on = link.based_on().unwrap();
    assert_eq!(based_on.revision, snapshot.unwrap().0);
    assert!(link.caller().is_some());
}

#[test]
fn an_outside_change_arrives_as_a_snapshot_with_cause_outside() {
    let env = TestEnv::new("");
    let daemon = env.in_process_daemon(None);
    let link = link_for(&env);
    until(&link, |u| matches!(u, Update::Status(_)).then_some(()));
    fs::write(
        env.vdir().join("inbox/b.ics"),
        task_ics("uid-b", "From outside"),
    )
    .unwrap();
    daemon
        .reload_for_test_with(Cause::Outside, vec!["uid-b".into()])
        .unwrap();
    let (cause, uids, tasks) = until(&link, |u| match u {
        Update::Snapshot {
            cause,
            uids,
            snapshot,
            ..
        } if cause == Cause::Outside => Some((cause, uids, snapshot.tasks.len())),
        _ => None,
    });
    assert_eq!(cause, Cause::Outside);
    assert_eq!(uids, vec!["uid-b".to_string()]);
    assert_eq!(tasks, 1);
}

#[test]
fn link_reconnects_and_reports_a_restart() {
    let env = TestEnv::new("");
    let first = env.in_process_daemon(None);
    let link = link_for(&env);
    until(&link, |u| matches!(u, Update::Status(_)).then_some(()));
    first.shutdown();
    drop(first);
    let begun = Instant::now();
    let down = until(&link, |u| match u {
        Update::Down(t) => Some(t),
        _ => None,
    });
    assert!(
        begun.elapsed() < Duration::from_secs(2),
        "{:?}",
        begun.elapsed()
    );
    assert!(down.contains("daemon not running"), "{down}");
    assert!(down.ends_with("retrying"), "{down}");
    assert!(link.caller().is_none());
    let _second = env.in_process_daemon(None);
    let restarted = until(&link, |u| match u {
        Update::Connected { restarted, .. } => Some(restarted),
        _ => None,
    });
    assert!(restarted);
    until(&link, |u| {
        matches!(u, Update::Snapshot { .. }).then_some(())
    });
    assert!(link.caller().is_some());
}

#[test]
fn missed_events_refetch_snapshot_and_status() {
    let env = TestEnv::new("");
    let cfg = Config::load(&env.config_path()).unwrap();
    let mut opts = DaemonOptions::new(env.socket());
    opts.schedule = false;
    opts.event_buffer = 1;
    let daemon = Daemon::start(cfg, env.instance(), opts).unwrap();
    assert!(daemon.wait_ready(Duration::from_secs(10)));
    let link = link_for(&env);
    until(&link, |u| matches!(u, Update::Status(_)).then_some(()));
    let mut last = 0;
    for i in 0..12 {
        let uid = format!("uid-{i}");
        fs::write(
            env.vdir().join(format!("inbox/{uid}.ics")),
            task_ics(&uid, "Burst"),
        )
        .unwrap();
        last = daemon.reload_for_test(Cause::Outside).unwrap();
    }
    let tasks = until(&link, |u| match u {
        Update::Snapshot {
            based_on, snapshot, ..
        } if based_on.revision == last => Some(snapshot.tasks.len()),
        _ => None,
    });
    assert_eq!(tasks, 12);
    assert_eq!(link.based_on().unwrap().revision, last);
}

#[test]
fn a_write_through_the_link_is_answered_and_refetched() {
    let env = TestEnv::new("");
    fs::write(env.vdir().join("inbox/a.ics"), task_ics("uid-a", "Before")).unwrap();
    let _daemon = env.in_process_daemon(None);
    let link = link_for(&env);
    until(&link, |u| matches!(u, Update::Status(_)).then_some(()));
    let based_on = link.based_on().unwrap();
    link.send(Command::Write {
        seq: 7,
        write: WriteRequest {
            request: Request::Apply(Op::Edit {
                uid: "uid-a".into(),
                changes: vec![Change::Summary("After".into())],
            }),
            based_on,
        },
    });
    // The answer comes after the snapshot it refers to (cause `op`, with the uids when the
    // daemon's event came first).
    let mut snapshot = None;
    let (seq, written) = until(&link, |u| match u {
        Update::Snapshot {
            snapshot: s, cause, ..
        } => {
            snapshot = Some((s.tasks[0].summary.clone(), cause));
            None
        }
        Update::Written { seq, result, .. } => Some((seq, result)),
        _ => None,
    });
    assert_eq!(seq, 7);
    assert!(written.is_ok(), "{written:?}");
    let (title, cause) = snapshot.expect("the snapshot came before the answer");
    assert_eq!(title, "After");
    assert_eq!(cause, Cause::Op);
}

#[test]
fn a_write_resent_after_a_reconnect_applies_once() {
    let env = TestEnv::new("");
    fs::write(env.vdir().join("inbox/a.ics"), task_ics("uid-a", "Before")).unwrap();
    let _daemon = env.in_process_daemon(None);
    let (proxy, submitted) =
        common::lossy_proxy(env.socket(), env.sock_dir.path(), common::Lose::First);
    let link = link_to(proxy, env.instance());
    until(&link, |u| matches!(u, Update::Status(_)).then_some(()));
    let based_on = link.based_on().unwrap();
    link.send(Command::Write {
        seq: 1,
        write: WriteRequest {
            request: Request::Apply(Op::Edit {
                uid: "uid-a".into(),
                changes: vec![Change::Summary("After".into())],
            }),
            based_on,
        },
    });
    // The first answer is lost with the connection; the link reconnects and asks again.
    let (seq, result) = until(&link, |u| match u {
        Update::Written { seq, result, .. } => Some((seq, result)),
        _ => None,
    });
    assert_eq!(seq, 1);
    assert!(result.is_ok(), "{result:?}");
    // Exactly one reply, however long we wait.
    while let Some(u) = link.next_update(Duration::from_millis(500)) {
        assert!(
            !matches!(u, Update::Written { .. }),
            "a second reply: {u:?}"
        );
    }
    let ids = submitted.lock().unwrap().clone();
    assert_eq!(ids.len(), 2, "{ids:?}");
    assert_eq!(ids[0], ids[1], "the resend must reuse the request id");
    // Applied once: one journal entry for it, and the task changed.
    let c = env.connect(&env.socket());
    let entries: Vec<twydo_daemon::protocol::admin::JournalEntryView> =
        c.call("journal.list", json!({})).unwrap();
    let ours: Vec<_> = entries
        .iter()
        .filter(|e| e.request_id.as_deref() == Some(ids[0].as_str()))
        .collect();
    assert_eq!(ours.len(), 1, "{entries:?}");
    assert_eq!(entries.len(), 1, "{entries:?}");
    let text = fs::read_to_string(env.vdir().join("inbox/a.ics")).unwrap();
    assert!(text.contains("SUMMARY:After"), "{text}");
}

/// A proxy to `target` that answers the first call of `method` itself with `error`, without
/// passing it on; it records the request id of every such call it sees.
fn refusing_proxy(
    target: PathBuf,
    dir: &Path,
    method: &'static str,
    error: serde_json::Value,
) -> (PathBuf, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};
    let path = dir.join("busy.sock");
    let listener = UnixListener::bind(&path).unwrap();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let refused = Arc::new(AtomicBool::new(false));
    let record = Arc::clone(&seen);
    std::thread::spawn(move || {
        for client in listener.incoming() {
            let Ok(client) = client else { return };
            let Ok(daemon) = UnixStream::connect(&target) else {
                continue;
            };
            let (mut to_daemon, from_client) =
                (daemon.try_clone().unwrap(), client.try_clone().unwrap());
            let mut to_client_early = client.try_clone().unwrap();
            let record = Arc::clone(&record);
            let error = error.clone();
            let refused = Arc::clone(&refused);
            std::thread::spawn(move || {
                for line in BufReader::new(from_client).lines() {
                    let Ok(line) = line else { break };
                    if let Ok(v) = serde_json::from_str::<serde_json::Value>(&line)
                        && v["method"] == method
                    {
                        record.lock().unwrap().push(
                            v["params"]["request_id"]
                                .as_str()
                                .unwrap_or_default()
                                .into(),
                        );
                        if !refused.swap(true, Ordering::SeqCst) {
                            let reply = json!({
                                "jsonrpc": "2.0",
                                "id": v["id"],
                                "error": error,
                            });
                            if writeln!(to_client_early, "{reply}").is_err() {
                                break;
                            }
                            continue;
                        }
                    }
                    if writeln!(to_daemon, "{line}").is_err() {
                        break;
                    }
                }
            });
            std::thread::spawn(move || {
                let mut to_client = client;
                for line in BufReader::new(daemon).lines() {
                    let Ok(line) = line else { break };
                    if writeln!(to_client, "{line}").is_err() {
                        break;
                    }
                }
            });
        }
    });
    (path, seen)
}

#[test]
fn a_mid_commit_refusal_is_retried_not_reported() {
    let env = TestEnv::new("");
    fs::write(env.vdir().join("inbox/a.ics"), task_ics("uid-a", "Before")).unwrap();
    let _daemon = env.in_process_daemon(None);
    let busy = json!({
        "code": -32000,
        "message": "the write is still being applied; try again",
        "data": {"kind": "unavailable"}
    });
    let dir = env.sock_dir.path();
    let (proxy, submitted) = refusing_proxy(env.socket(), dir, "op.submit", busy);
    let link = link_to(proxy, env.instance());
    until(&link, |u| matches!(u, Update::Status(_)).then_some(()));
    let based_on = link.based_on().unwrap();
    link.send(Command::Write {
        seq: 1,
        write: WriteRequest {
            request: Request::Apply(Op::Edit {
                uid: "uid-a".into(),
                changes: vec![Change::Summary("After".into())],
            }),
            based_on,
        },
    });
    let (seq, result) = until(&link, |u| match u {
        Update::Written { seq, result, .. } => Some((seq, result)),
        _ => None,
    });
    assert_eq!(seq, 1);
    assert!(result.is_ok(), "{result:?}");
    while let Some(u) = link.next_update(Duration::from_millis(500)) {
        assert!(
            !matches!(u, Update::Written { .. }),
            "a second reply: {u:?}"
        );
    }
    let ids = submitted.lock().unwrap().clone();
    assert_eq!(ids.len(), 2, "{ids:?}");
    assert_eq!(ids[0], ids[1], "the resend must reuse the request id");
    let c = env.connect(&env.socket());
    let entries: Vec<twydo_daemon::protocol::admin::JournalEntryView> =
        c.call("journal.list", json!({})).unwrap();
    assert_eq!(entries.len(), 1, "{entries:?}");
    let text = fs::read_to_string(env.vdir().join("inbox/a.ics")).unwrap();
    assert!(text.contains("SUMMARY:After"), "{text}");
}

fn sync_result(outcome: SyncOutcome, problems: &[&str], warnings: &[&str]) -> SyncResult {
    SyncResult {
        outcome,
        problems: problems.iter().map(|s| s.to_string()).collect(),
        warnings: warnings.iter().map(|s| s.to_string()).collect(),
        notes: Vec::new(),
        new_conflicts: 0,
        drained: 0,
    }
}

/// The sync state after a run that ended with `last_error`, each of `lists` in error.
fn sync_state(last_error: &str, lists: &[(&str, &str)]) -> SyncView {
    SyncView {
        state: SyncState::Idle,
        auto: true,
        last_success: None,
        last_attempt: None,
        next_attempt: None,
        failures: 1,
        last_error: Some(last_error.into()),
        job_id: None,
        collections: lists
            .iter()
            .map(|(id, message)| {
                let message = message.to_string();
                (id.to_string(), WireCollState::Error { message })
            })
            .collect(),
        metasync_error: None,
        discovery_error: None,
    }
}

#[test]
fn sync_message_matches_tdo_sync_wording() {
    let said = |outcome, problems: &[&str], warnings: &[&str]| {
        sync_message(&sync_result(outcome, problems, warnings), None).unwrap()
    };
    assert_eq!(
        said(SyncOutcome::Failed, &["one", "two"], &["careful"]),
        "one · two · warning: careful"
    );
    assert_eq!(said(SyncOutcome::Ok, &[], &[]), SYNC_DONE);
    assert_eq!(said(SyncOutcome::Failed, &[], &[]), "sync failed");
    assert_eq!(said(SyncOutcome::Stopped, &[], &[]), "sync stopped");
    assert_eq!(said(SyncOutcome::Unknown, &[], &[]), "sync stopped");
    assert_eq!(said(SyncOutcome::Ok, &[], &["w"]), "warning: w");
}

#[test]
fn sync_message_leaves_out_a_missing_list_the_status_line_names() {
    const GONE: &str = "Unknown error occurred: Not Found";
    let report = |id: &str| {
        format!(
            "list \"Old\" ({id}): server returned Not Found; if you deleted this list on another \
             device, run :forget-list to choose a list (or :forget-list {id})"
        )
    };
    let (old, older) = (report("old"), report("older"));
    let transient = format!("sync failed: old: {GONE}");
    let discovery = "list discovery stopped: list \"Old\" (old) no longer exists on the server; \
                     if you deleted it, run :forget-list old";
    let mut state = sync_state(&format!("old: {GONE}"), &[("old", GONE)]);
    state.discovery_error = Some(discovery.into());
    let said = |problems: &[&str], warnings: &[&str], state: &SyncView| {
        sync_message(
            &sync_result(SyncOutcome::Failed, problems, warnings),
            Some(state),
        )
    };

    assert_eq!(said(&[&old, &transient], &[discovery], &state), None);
    assert_eq!(
        said(&[&old, &transient, "metasync failed: x"], &["w"], &state).as_deref(),
        Some("metasync failed: x · warning: w"),
        "what the line does not say stays"
    );
    assert_eq!(
        said(&[&older], &[], &state),
        Some(older.clone()),
        "another list, not recorded as missing"
    );

    // The line names the missing list only, not a different failure of the same run.
    let state = sync_state("connection refused", &[("old", GONE)]);
    assert_eq!(
        said(&[&old, "sync failed: connection refused"], &[], &state).as_deref(),
        Some("sync failed: connection refused")
    );

    let refused = "upload refused for task :forget-list old";
    let state = sync_state(refused, &[("old", GONE)]);
    let transient = format!("sync failed: {refused}");
    assert_eq!(said(&[&old, &transient], &[], &state), Some(transient));

    // An id may end like the report does.
    let state = sync_state(&format!("old): {GONE}"), &[("old)", GONE)]);
    assert_eq!(said(&[&report("old)")], &[], &state), None);

    // A failed discovery is in `:errors`, where the line points.
    let failed = "list discovery failed; use :forget-list to choose other lists you deleted";
    let state = sync_state(failed, &[("old", GONE)]);
    let transient = format!("sync failed: {failed}");
    assert_eq!(said(&[&old, &transient], &[], &state), None);
}

#[test]
fn sync_message_leaves_out_the_failure_the_status_line_shows() {
    let state = sync_state("connection refused", &[]);
    let said = |problem: &str| {
        sync_message(
            &sync_result(SyncOutcome::Failed, &[problem], &[]),
            Some(&state),
        )
    };
    assert_eq!(said("sync failed: connection refused"), None);
    assert_eq!(
        said("sync failed: other").as_deref(),
        Some("sync failed: other")
    );
}

/// The screen on `cfg` with sync state `status`, after `change`.
fn drawn(
    cfg: Config,
    status: Option<tdo::app::ClientSync>,
    change: impl FnOnce(&mut tdo::app::App),
) -> String {
    let vdir = twydo_core::vdir::load(&cfg.vdir).unwrap();
    let now = chrono::Utc::now().with_timezone(&chrono_tz::UTC);
    let mut app = tdo::app::App::new(twydo_core::views::Snapshot::new(vdir, cfg), now);
    app.set_sync(status);
    change(&mut app);
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(200, 30)).unwrap();
    terminal.draw(|f| tdo::ui::draw(f, &app)).unwrap();
    let cells = terminal.backend().buffer().content();
    cells.iter().map(|c| c.symbol()).collect()
}

#[test]
fn a_sync_that_finds_a_list_missing_says_so_once() {
    let env = TestEnv::with_sync(
        "case \"$*\" in *sync*) \
         echo 'error: Unknown error occurred for twydo/inbox: Not Found' >&2; exit 1;; esac",
    );
    let cfg = Config::load(&env.config_path()).unwrap();
    let _daemon = env.in_process_daemon(None);
    let link = link_for(&env);
    until(&link, |u| matches!(u, Update::Status(_)).then_some(()));
    // No list helper here: the failed discovery is a second problem, which only the message
    // has, so the message comes.
    link.send(Command::Sync {
        force_delete: Vec::new(),
        discover: true,
    });
    let mut status = None;
    let message = until(&link, |u| match u {
        Update::Status(s) => {
            status = Some(s);
            None
        }
        Update::SyncDone(m) => Some(m),
        _ => None,
    });
    assert!(message.contains("list discovery"), "{message}");
    let text = drawn(cfg, status, |a| a.sync_finished(message));
    assert_eq!(text.matches(":forget-list").count(), 1, "{text}");
    assert!(text.contains("list \"inbox\": Not Found"), "{text}");
}

#[test]
fn a_sync_through_the_link_reports_its_message() {
    let env = TestEnv::with_sync("exit 0");
    let _daemon = env.in_process_daemon(None);
    // The daemon's startup discovery marker would make this first sync discover (and this
    // environment has no list helper): the message under test is the plain sync's.
    std::fs::remove_file(env.state().join("sync/discover")).unwrap();
    let link = link_for(&env);
    until(&link, |u| matches!(u, Update::Status(_)).then_some(()));
    link.send(Command::Sync {
        force_delete: Vec::new(),
        discover: false,
    });
    let done = until(&link, |u| match u {
        Update::SyncDone(m) => Some(m),
        _ => None,
    });
    assert_eq!(done, SYNC_DONE);
}

#[test]
fn a_list_save_through_the_link_reports_its_result() {
    let e = list_env();
    let _ = &e.daemon;
    let link = link_to(e.socket.clone(), e.instance.clone());
    until(&link, |u| matches!(u, Update::Status(_)).then_some(()));
    let action = ListAction::Save(ListRequest::Create {
        id: "c3".into(),
        name: "Synthetic three".into(),
        color: (0x37, 0x94, 0x17),
    });
    link.send(Command::List(action.clone()));
    let done: ListCompletion = until(&link, |u| match u {
        Update::ListDone(c) => Some(c),
        _ => None,
    });
    assert_eq!(done.action, action);
    match done.result {
        Ok(ListResult::Saved { state, .. }) => {
            assert_eq!(state.id, "c3");
            assert_eq!(state.name, "Synthetic three");
            assert_eq!(state.color, Some((0x37, 0x94, 0x17)));
        }
        other => panic!("expected a saved list: {other:?}"),
    }
    assert_eq!(done.pending, None);
}

#[test]
fn a_failed_list_job_reports_its_message() {
    let e = list_env();
    let link = link_to(e.socket.clone(), e.instance.clone());
    until(&link, |u| matches!(u, Update::Status(_)).then_some(()));
    // `c1` exists already: creating it is refused.
    link.send(Command::List(ListAction::Save(ListRequest::Create {
        id: "c1".into(),
        name: "Again".into(),
        color: (1, 2, 3),
    })));
    let done = until(&link, |u| match u {
        Update::ListDone(c) => Some(c),
        _ => None,
    });
    assert!(done.result.is_err(), "{done:?}");
}

#[test]
fn a_reorder_through_the_link_delivers_a_fresh_snapshot_before_its_completion() {
    let e = list_env();
    let link = link_to(e.socket.clone(), e.instance.clone());
    until(&link, |u| matches!(u, Update::Status(_)).then_some(()));
    let state = |id: &str, name: &str| twydo_core::lists::ListState {
        id: id.into(),
        name: name.into(),
        color: Some((0x32, 0x89, 0xd2)),
        archived: false,
        order: None,
    };
    link.send(Command::List(ListAction::Reorder {
        ids: vec!["c2".into(), "c1".into()],
        moved: "c2".into(),
        expected: vec![state("c1", "Synthetic one"), state("c2", "Synthetic two")],
    }));
    // The completion must find the snapshot that already shows the saved order.
    let mut newest = None;
    let done = until(&link, |u| match u {
        Update::Snapshot { snapshot, .. } => {
            let order = |id: &str| {
                snapshot
                    .collections
                    .iter()
                    .find(|c| c.id == id)
                    .and_then(|c| c.order)
            };
            newest = Some((order("c2"), order("c1")));
            None
        }
        Update::ListDone(c) => Some(c),
        _ => None,
    });
    assert!(
        matches!(done.result, Ok(ListResult::Reordered { .. })),
        "{done:?}"
    );
    let (c2, c1) = newest.expect("a snapshot arrived before the completion");
    assert!(c2.is_some() && c2 < c1, "{c2:?} {c1:?}");
}

#[test]
fn a_filter_change_delivers_the_new_sidebar_before_its_answer() {
    use twydo_core::filters::{CHANGED, Change as FilterChange, Filter};
    let env = TestEnv::new("");
    let _daemon = env.in_process_daemon(None);
    let link = link_for(&env);
    until(&link, |u| matches!(u, Update::Status(_)).then_some(()));
    let filter = |query: &str| Filter {
        name: "Open".into(),
        query: query.into(),
    };
    let create = FilterChange::Create(filter("is:open"));
    link.send(Command::Filter(create.clone()));
    let mut newest = Vec::new();
    let mut answer = || {
        until(&link, |u| match u {
            Update::Snapshot { snapshot, .. } => {
                newest = snapshot.config.filters.list.clone();
                None
            }
            Update::FilterDone { change, result } => Some((change, result, newest.clone())),
            _ => None,
        })
    };
    assert_eq!(answer(), (create, Ok(()), vec![filter("is:open")]));
    let stale = FilterChange::Delete(filter("is:done"));
    link.send(Command::Filter(stale.clone()));
    let (change, result, _) = answer();
    assert_eq!((change, result), (stale, Err(CHANGED.into())));
}

#[test]
fn a_daemon_without_filters_is_named_as_the_reason() {
    use twydo_core::filters::{Change as FilterChange, Filter};
    let env = TestEnv::new("");
    let _daemon = env.in_process_daemon(None);
    let unknown = json!({"code": -32601, "message": "unknown method"});
    let dir = env.sock_dir.path();
    let (proxy, _) = refusing_proxy(env.socket(), dir, "filters.create", unknown);
    let link = link_to(proxy, env.instance());
    until(&link, |u| matches!(u, Update::Status(_)).then_some(()));
    let create = FilterChange::Create(Filter {
        name: "A".into(),
        query: "is:open".into(),
    });
    // The connection stays: the second try reaches the daemon.
    for works in [false, true] {
        link.send(Command::Filter(create.clone()));
        let result = until(&link, |u| match u {
            Update::FilterDone { result, .. } => Some(result),
            _ => None,
        });
        match works {
            true => assert_eq!(result, Ok(())),
            false => assert!(result.unwrap_err().why.contains("run tdo daemon stop")),
        }
    }
}

#[test]
fn forget_through_the_link_reports_the_backup() {
    let e = list_env();
    let link = link_to(e.socket.clone(), e.instance.clone());
    until(&link, |u| matches!(u, Update::Status(_)).then_some(()));
    link.send(Command::Forget {
        name: "c1".into(),
        collection: "c1".into(),
    });
    let message = until(&link, |u| match u {
        Update::Forgot(m) => Some(m),
        _ => None,
    });
    assert!(message.starts_with("preserved "), "{message}");
    assert!(message.contains("recover with :recover"), "{message}");
}

/// Forgets list `gone`, with a `command` for the sync that follows; returns the message and
/// what the status line then shows.
fn forget_then_sync(command: &str) -> (String, String) {
    let env = TestEnv::with_sync(command);
    fs::create_dir(env.vdir().join("gone")).unwrap();
    let cfg = Config::load(&env.config_path()).unwrap();
    let _daemon = env.in_process_daemon(None);
    let link = link_for(&env);
    until(&link, |u| matches!(u, Update::Status(_)).then_some(()));
    link.send(Command::Forget {
        name: "gone".into(),
        collection: "gone".into(),
    });
    let mut status = None;
    let message = until(&link, |u| match u {
        Update::Status(s) => {
            status = Some(s);
            None
        }
        Update::Forgot(m) => Some(m),
        _ => None,
    });
    let text = drawn(cfg, status, |a| a.message = Some(message.clone()));
    (message, text)
}

#[test]
fn forgetting_a_list_says_once_that_another_is_missing() {
    let (message, text) = forget_then_sync(
        "case \"$*\" in *sync*) \
         echo 'error: Unknown error occurred for twydo/inbox: Not Found' >&2; exit 1;; esac",
    );
    assert!(message.starts_with("preserved \"gone\" as "), "{message}");
    assert!(message.ends_with(" <destination-list>"), "{message}");
    assert_eq!(text.matches(":forget-list").count(), 1, "{text}");
    assert!(text.contains("list \"inbox\": Not Found"), "{text}");
    assert!(text.contains("recover with :recover"), "{text}");
}

#[test]
fn forgetting_a_list_reports_a_failure_the_status_line_does_not_show() {
    let (message, _) = forget_then_sync(
        "case \"$*\" in *sync*) \
         echo 'error: Unknown error occurred for twydo/inbox: Not Found' >&2; \
         echo 'critical: synthetic failure' >&2; exit 1;; esac",
    );
    assert!(message.starts_with("preserved "), "{message}");
    assert!(
        message.ends_with(" · sync failed: synthetic failure"),
        "{message}"
    );
}

#[test]
fn a_final_connect_error_stops_the_link_without_retrying() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    let tries = Arc::new(AtomicUsize::new(0));
    let count = Arc::clone(&tries);
    let connect: Connector = Box::new(move |_| {
        count.fetch_add(1, Ordering::SeqCst);
        Err(tdo::client::ConnectError::TooOld {
            client: "1".into(),
            daemon: "2".into(),
        })
    });
    let link = Link::start_with(connect);
    let Some(Update::Down(m)) = link.next_update(Duration::from_secs(5)) else {
        panic!("no Down update");
    };
    assert_eq!(m, "tdo was upgraded; restart it");
    // A write is refused with that message, and nothing connects again.
    link.send(Command::Write {
        seq: 1,
        write: WriteRequest {
            request: Request::Undo,
            based_on: twydo_daemon::protocol::methods::BasedOn {
                epoch: "e".into(),
                revision: 0,
            },
        },
    });
    let Some(Update::Written { result, .. }) = link.next_update(Duration::from_secs(5)) else {
        panic!("no answer");
    };
    assert_eq!(result.unwrap_err(), m);
    std::thread::sleep(Duration::from_secs(3));
    assert_eq!(tries.load(Ordering::SeqCst), 1);
    assert!(link.next_update(Duration::from_millis(10)).is_none());
}

#[test]
fn a_daemon_that_never_answers_hello_shows_down_and_retries() {
    let env = TestEnv::new("");
    let listener = std::os::unix::net::UnixListener::bind(env.socket()).unwrap();
    let held = std::thread::spawn(move || {
        let mut keep = Vec::new();
        while let Ok((s, _)) = listener.accept() {
            keep.push(s);
        }
    });
    let link = link_for(&env);
    let begun = Instant::now();
    let Some(Update::Down(m)) = link.next_update(Duration::from_secs(10)) else {
        panic!("no Down update within 10 s");
    };
    assert!(m.contains("did not answer"), "{m}");
    assert!(m.ends_with("retrying"), "{m}");
    assert!(begun.elapsed() < Duration::from_secs(10));
    // It tries again (a second connect is another hello the fake never answers), and the
    // thread is not stuck: it takes Quit.
    link.send(Command::Quit);
    // Nothing answers there for the teardown to stop.
    let _ = fs::remove_file(env.socket());
    drop(held);
}
