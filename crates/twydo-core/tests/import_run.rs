//! Running the import against two fake servers. Content is synthetic.

mod common;

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use common::import::{fixture, new_config, old_config, synthetic};
use tempfile::TempDir;
use twydo_core::config::{Config, SyncConfig};
use twydo_core::import::ImportError;
use twydo_core::import::download::download;
use twydo_core::import::record;
use twydo_core::import::run::{RunInputs, RunResult, lock_new, run};
use twydo_core::import::snapshot::SourceSnapshot;
use twydo_core::store::bind_vdir_state;
use twydo_testdav::{FakeDav, add_collection, add_resource, calls, collections, flag, resources};

struct Server {
    root: TempDir,
    dav: FakeDav,
}

fn server() -> Server {
    let root = tempfile::tempdir().unwrap();
    let dav = FakeDav::start(root.path());
    Server { root, dav }
}

fn sync(s: &Server, user: &str) -> SyncConfig {
    SyncConfig {
        url: s.dav.url(),
        username: user.into(),
        password_command: vec!["printf".into(), "secret".into()],
        ..SyncConfig::default()
    }
}

struct World {
    old: Server,
    new: Server,
    _tmp: TempDir,
    old_cfg: Config,
    new_cfg: Config,
    snapshot: PathBuf,
}

fn seed() -> PathBuf {
    fixture("complete/recurrence-profiles/seed/list1")
}

fn world_with(extra: &dyn Fn(&Path)) -> World {
    let old = server();
    add_collection(old.root.path(), "list1", "Home", "#112233FF");
    let mut names: Vec<String> = fs::read_dir(seed())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|f| f.ends_with(".ics"))
        .collect();
    names.sort();
    for (n, name) in names.iter().enumerate() {
        let body = fs::read_to_string(seed().join(name)).unwrap();
        add_resource(old.root.path(), "list1", name, &format!("\"e{n}\""), &body);
    }
    add_collection(old.root.path(), "list2", "Errands", "#44556680");
    extra(old.root.path());
    let new = server();
    let tmp = tempfile::tempdir().unwrap();
    let snapshot = tmp.path().join("snapshot");
    download(&sync(&old, "alice"), &snapshot).unwrap();
    let mut old_cfg = old_config(&["list1", "list2"]);
    old_cfg.sync = Some(sync(&old, "alice"));
    let mut new_cfg = new_config();
    new_cfg.sync = Some(sync(&new, "alice"));
    new_cfg.vdir = tmp.path().join("vdir");
    new_cfg.state_dir = Some(tmp.path().join("state"));
    World {
        old,
        new,
        _tmp: tmp,
        old_cfg,
        new_cfg,
        snapshot,
    }
}

fn world() -> World {
    world_with(&|_| {})
}

fn go(w: &World, dry_run: bool) -> Result<RunResult, ImportError> {
    go_accepting(w, dry_run, BTreeSet::new())
}

fn go_accepting(
    w: &World,
    dry_run: bool,
    accept: BTreeSet<String>,
) -> Result<RunResult, ImportError> {
    let lock = lock_new(&w.new_cfg)?;
    run(RunInputs {
        old: &w.old_cfg,
        new: &w.new_cfg,
        snapshot: &w.snapshot,
        accept,
        dry_run,
        lock: &lock,
    })
}

fn rec_dir(w: &World) -> PathBuf {
    let state = bind_vdir_state(&w.new_cfg.state_dir(), &w.new_cfg.vdir).unwrap();
    record::dir_of(&state)
}

fn refused(r: Result<RunResult, ImportError>) -> String {
    match r {
        Err(ImportError::Refused(m)) => m,
        other => panic!("expected a refusal, got {other:?}"),
    }
}

fn done(r: Result<RunResult, ImportError>) -> (String, String) {
    match r {
        Ok(RunResult::Done { report, config }) => (report, config),
        other => panic!("expected Done, got {other:?}"),
    }
}

fn count(root: &Path, method: &str) -> usize {
    calls(root).iter().filter(|c| *c == method).count()
}

#[test]
fn an_import_creates_every_list_and_uploads_every_payload_once() {
    let w = world();
    let (report, config) = done(go(&w, false));
    assert!(report.contains("Lists"));
    let rec = record::load(&rec_dir(&w)).unwrap().unwrap();
    assert!(rec.done);
    assert_eq!(rec.lists.len(), 2);
    for l in &rec.lists {
        assert!(config.contains(&l.new_id), "{} not in {config}", l.new_id);
    }
    let on_server = collections(w.new.root.path());
    assert_eq!(on_server.len(), 2);
    for l in &rec.lists {
        let (name, color, _) = &on_server[&l.new_id];
        assert_eq!(name.as_deref(), Some(l.name.as_str()));
        assert_eq!(color.as_deref(), Some(l.color.as_str()));
        let mut want: Vec<(String, String)> = rec
            .resources
            .iter()
            .filter(|r| r.list == l.new_id)
            .map(|r| {
                (
                    r.file.clone(),
                    record::payload(&rec_dir(&w), &r.sha256).unwrap(),
                )
            })
            .collect();
        want.sort();
        assert_eq!(resources(w.new.root.path(), &l.new_id), want);
    }
    assert!(
        rec.lists
            .iter()
            .any(|l| l.name == "Errands" && l.alpha_dropped)
    );
    assert!(report.contains("transparency"), "{report}");
    assert_eq!(count(w.new.root.path(), "PUT"), rec.resources.len());
    assert_eq!(count(w.new.root.path(), "MKCALENDAR"), 2);
    assert!(fs::read_dir(&w.new_cfg.vdir).unwrap().next().is_none());

    // Finished: a rerun answers from the record and writes nothing.
    let before = calls(w.new.root.path()).len();
    done(go(&w, false));
    assert!(
        calls(w.new.root.path())[before..]
            .iter()
            .all(|c| c == "PROPFIND" || c == "GET")
    );
}

#[test]
fn a_blocked_plan_or_a_dry_run_writes_nothing() {
    let w = world();
    match go(&w, true).unwrap() {
        RunResult::DryRun { report, config } => {
            assert!(report.contains("Lists"));
            assert!(config.contains("[lists.Home]"), "{config}");
            assert!(config.contains("[lists.Errands]"), "{config}");
        }
        other => panic!("expected a dry run, got {other:?}"),
    }
    assert!(record::load(&rec_dir(&w)).unwrap().is_none());
    let sent = calls(w.new.root.path());
    assert!(
        sent.iter().all(|c| c == "PROPFIND" || c == "GET"),
        "{sent:?}"
    );
    assert!(collections(w.new.root.path()).is_empty());

    // An unparseable resource with obligations the user has not accepted blocks the plan.
    let w = world_with(&|root| {
        add_resource(root, "list2", "bad.ics", "\"b1\"", "not a calendar");
    });
    match go(&w, false).unwrap() {
        RunResult::Blocked { reasons, .. } => {
            assert!(
                reasons.iter().any(|r| r.contains("quarantined")),
                "{reasons:?}"
            );
        }
        other => panic!("expected Blocked, got {other:?}"),
    }
    assert!(record::load(&rec_dir(&w)).unwrap().is_none());
    let sent = calls(w.new.root.path());
    assert!(
        sent.iter().all(|c| c == "PROPFIND" || c == "GET"),
        "{sent:?}"
    );
}

#[test]
fn a_lost_put_reply_is_found_equal_on_the_rerun() {
    let w = world();
    flag(w.new.root.path(), "fail_put_once");
    refused(go(&w, false));
    let rec = record::load(&rec_dir(&w)).unwrap().unwrap();
    assert!(!rec.done);
    // The write whose reply was lost is on the server with exactly the recorded payload, and
    // no other resource is: the rerun meets it as an equal resource.
    let has = |r: &record::PlannedResource| {
        resources(w.new.root.path(), &r.list)
            .iter()
            .any(|(name, _)| *name == r.file)
    };
    let first = &rec.resources[0];
    let stored = resources(w.new.root.path(), &first.list);
    let body = record::payload(&rec_dir(&w), &first.sha256).unwrap();
    assert!(
        stored.iter().any(|(n, b)| *n == first.file && *b == body),
        "{stored:?}"
    );
    assert!(rec.resources.iter().skip(1).all(|r| !has(r)));
    done(go(&w, false));
    let rec = record::load(&rec_dir(&w)).unwrap().unwrap();
    assert!(rec.done);
    let total: usize = rec
        .lists
        .iter()
        .map(|l| resources(w.new.root.path(), &l.new_id).len())
        .sum();
    assert_eq!(total, rec.resources.len());
    // The rerun created no list twice.
    assert_eq!(count(w.new.root.path(), "MKCALENDAR"), 2);
}

#[test]
fn a_different_body_at_a_planned_href_stops_the_import() {
    let w = world();
    flag(w.new.root.path(), "fail_put_once");
    refused(go(&w, false));
    let rec = record::load(&rec_dir(&w)).unwrap().unwrap();
    let first = &rec.resources[0];
    add_resource(
        w.new.root.path(),
        &first.list,
        &first.file,
        "\"other\"",
        "different",
    );
    let m = refused(go(&w, false));
    assert!(m.contains("differs from the import's"), "{m}");
    assert!(!record::load(&rec_dir(&w)).unwrap().unwrap().done);
}

#[test]
fn a_rewritten_body_fails_the_reconcile_with_the_line() {
    let w = world();
    flag(w.new.root.path(), "normalize_put");
    match go(&w, false).unwrap() {
        RunResult::Blocked { reasons, .. } => {
            assert!(
                reasons.iter().any(|r| r.contains("first differing line")),
                "{reasons:?}"
            );
        }
        other => panic!("expected Blocked, got {other:?}"),
    }
    assert!(!record::load(&rec_dir(&w)).unwrap().unwrap().done);
}

#[test]
fn changed_inputs_on_a_rerun_are_refused() {
    let w = world();
    flag(w.new.root.path(), "fail_put_once");
    refused(go(&w, false));

    let mut other = World {
        old_cfg: w.old_cfg.clone(),
        new_cfg: w.new_cfg.clone(),
        snapshot: w.snapshot.clone(),
        ..world_stub(&w)
    };
    // Reminder settings.
    other.new_cfg.morning_time = chrono::NaiveTime::from_hms_opt(7, 30, 0).unwrap();
    other.old_cfg.morning_time = other.new_cfg.morning_time;
    assert!(refused(go(&other, false)).contains("inputs changed"));
    // Only the new configuration's reminder settings.
    let mut other = World {
        old_cfg: w.old_cfg.clone(),
        new_cfg: w.new_cfg.clone(),
        snapshot: w.snapshot.clone(),
        ..world_stub(&w)
    };
    other.new_cfg.morning_time = chrono::NaiveTime::from_hms_opt(6, 15, 0).unwrap();
    assert!(refused(go(&other, false)).contains("inputs changed"));
    // Old list preferences.
    let mut other = World {
        old_cfg: w.old_cfg.clone(),
        new_cfg: w.new_cfg.clone(),
        snapshot: w.snapshot.clone(),
        ..world_stub(&w)
    };
    other.old_cfg.lists.get_mut("list1").unwrap().hidden = true;
    assert!(refused(go(&other, false)).contains("inputs changed"));
    // The new account.
    let mut other = World {
        old_cfg: w.old_cfg.clone(),
        new_cfg: w.new_cfg.clone(),
        snapshot: w.snapshot.clone(),
        ..world_stub(&w)
    };
    let elsewhere = server();
    other.new_cfg.sync = Some(sync(&elsewhere, "alice"));
    assert!(refused(go(&other, false)).contains("inputs changed"));
    // The snapshot.
    let file = w.snapshot.join("files/list1/r0.ics");
    let body = fs::read(&file).unwrap();
    fs::write(&file, b"changed").unwrap();
    assert!(go(&w, false).is_err());
    fs::write(&file, body).unwrap();
    // Nothing changed: the run resumes and finishes.
    done(go(&w, false));
}

/// A `World` sharing nothing but the directories of `w` (only its configurations and snapshot
/// path are used by `go`).
fn world_stub(w: &World) -> World {
    World {
        old: Server {
            root: tempfile::tempdir().unwrap(),
            dav: FakeDav::start(w.old.root.path()),
        },
        new: Server {
            root: tempfile::tempdir().unwrap(),
            dav: FakeDav::start(w.new.root.path()),
        },
        _tmp: tempfile::tempdir().unwrap(),
        old_cfg: w.old_cfg.clone(),
        new_cfg: w.new_cfg.clone(),
        snapshot: w.snapshot.clone(),
    }
}

#[test]
fn a_dry_run_with_an_unfinished_record_refuses_and_writes_nothing() {
    let w = world();
    flag(w.new.root.path(), "fail_put_once");
    refused(go(&w, false));
    let before = fs::read(rec_dir(&w).join("record.json")).unwrap();
    let writes = calls(w.new.root.path());
    let m = refused(go(&w, true));
    assert!(m.contains("without --dry-run"), "{m}");
    assert_eq!(fs::read(rec_dir(&w).join("record.json")).unwrap(), before);
    assert_eq!(calls(w.new.root.path()), writes);
}

#[test]
fn a_used_new_state_or_a_legacy_new_config_is_refused() {
    let mut w = world();
    w.new_cfg.storage.format = twydo_core::config::StorageFormat::Legacy;
    assert!(refused(go(&w, false)).contains("format = \"new\""));
    w.new_cfg.storage.format = twydo_core::config::StorageFormat::New;

    fs::create_dir_all(&w.new_cfg.vdir).unwrap();
    fs::create_dir(w.new_cfg.vdir.join("inbox")).unwrap();
    assert!(refused(go(&w, false)).contains("not empty"));
    fs::remove_dir(w.new_cfg.vdir.join("inbox")).unwrap();

    let state = bind_vdir_state(&w.new_cfg.state_dir(), &w.new_cfg.vdir).unwrap();
    fs::write(state.join("journal.log"), b"x").unwrap();
    assert!(refused(go(&w, false)).contains("in use"));
    assert!(calls(w.new.root.path()).iter().all(|c| c != "MKCALENDAR"));
}

#[test]
fn an_unexpected_collection_fails_the_reconcile() {
    let w = world();
    flag(w.new.root.path(), "fail_put_once");
    refused(go(&w, false));
    add_collection(w.new.root.path(), "stray", "Stray", "#000000");
    match go(&w, false).unwrap() {
        RunResult::Blocked { reasons, .. } => {
            assert!(
                reasons.iter().any(|r| r.contains("not the planned ones")),
                "{reasons:?}"
            );
        }
        other => panic!("expected Blocked, got {other:?}"),
    }
}

#[test]
fn quarantined_originals_are_archived_and_never_uploaded() {
    let w = world_with(&|root| {
        add_resource(root, "list2", "bad.ics", "\"b1\"", "not a calendar");
    });
    let (snap, _) = SourceSnapshot::load(&w.snapshot).unwrap();
    let col = snap.collections.iter().find(|c| c.id == "list2").unwrap();
    let res = col
        .resources
        .iter()
        .find(|r| r.href.ends_with("bad.ics"))
        .unwrap();
    let accept = BTreeSet::from([col.key(res).to_string()]);
    done(go_accepting(&w, false, accept));
    let archived = rec_dir(&w).join("quarantine/list2").join(&res.file);
    assert_eq!(fs::read(archived).unwrap(), b"not a calendar");
    let rec = record::load(&rec_dir(&w)).unwrap().unwrap();
    assert!(
        rec.resources
            .iter()
            .all(|r| r.collection != "list2" || r.source_href != res.href)
    );
    for l in &rec.lists {
        for (_, body) in resources(w.new.root.path(), &l.new_id) {
            assert_ne!(body, "not a calendar");
        }
    }
}

#[test]
fn an_unreadable_record_is_an_error_not_a_fresh_import() {
    let w = world();
    flag(w.new.root.path(), "fail_put_once");
    refused(go(&w, false));
    fs::write(rec_dir(&w).join("record.json"), b"{not json").unwrap();
    let before = calls(w.new.root.path()).len();
    assert!(go(&w, false).is_err());
    assert_eq!(calls(w.new.root.path()).len(), before);

    // A missing payload is an error too.
    let w = world();
    flag(w.new.root.path(), "fail_put_once");
    refused(go(&w, false));
    let payloads = rec_dir(&w).join("payloads");
    let one = fs::read_dir(&payloads)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    fs::remove_file(one).unwrap();
    assert!(record::load(&rec_dir(&w)).is_err());
}

#[test]
fn a_running_daemon_for_the_new_vdir_refuses_the_import() {
    let w = world();
    let held = lock_new(&w.new_cfg).unwrap();
    let m = match lock_new(&w.new_cfg) {
        Err(ImportError::Refused(m)) => m,
        other => panic!("expected a refusal, got {other:?}"),
    };
    assert_eq!(m, "a daemon is running for the new vdir; stop it first");
    drop(held);
    lock_new(&w.new_cfg).unwrap();
}

#[test]
fn a_start_only_repeat_refused_only_by_legacy_is_listed_not_blocking() {
    let body = String::from_utf8(synthetic(
        "s1",
        &["DTSTART;VALUE=DATE:20270310", "RRULE:FREQ=DAILY"],
    ))
    .unwrap();
    let w = world_with(&|root| add_resource(root, "list2", "s1.ics", "\"s1\"", &body));
    match go(&w, true).unwrap() {
        RunResult::DryRun { report, .. } => {
            assert!(report.contains("Checks not run"), "{report}");
            assert!(
                report.contains("s1 (list2/") && report.contains("only the old rules refuse"),
                "{report}"
            );
        }
        other => panic!("expected a dry run, got {other:?}"),
    }
}

#[test]
fn a_list_without_a_usable_colour_is_named_in_the_report() {
    let w = world_with(&|root| add_collection(root, "list3", "Plain", ""));
    let (report, _) = done(go(&w, false));
    assert!(
        report.contains("no colour in the old account; written as #808080"),
        "{report}"
    );
    let rec = record::load(&rec_dir(&w)).unwrap().unwrap();
    let plain: Vec<_> = rec.lists.iter().filter(|l| l.color_defaulted).collect();
    assert_eq!(plain.len(), 1);
    assert_eq!(plain[0].name, "Plain");
}

#[test]
fn a_rerun_with_other_accept_keys_is_refused() {
    let w = world();
    flag(w.new.root.path(), "fail_put_once");
    refused(go(&w, false));
    let m = refused(go_accepting(&w, false, BTreeSet::from(["x".to_string()])));
    assert!(m.contains("different --accept-quarantine keys"), "{m}");
    done(go(&w, false));
}

#[test]
fn leftovers_of_a_run_that_saved_no_record_are_cleared_before_planning() {
    let w = world();
    fs::create_dir_all(&w.new_cfg.vdir).unwrap();
    let dir = rec_dir(&w);
    fs::create_dir_all(dir.join("payloads")).unwrap();
    fs::create_dir_all(dir.join("quarantine/list1")).unwrap();
    fs::write(dir.join("payloads/stale.ics"), "old").unwrap();
    fs::write(dir.join("quarantine/list1/stale.ics"), "old").unwrap();
    go(&w, true).unwrap();
    assert!(!dir.join("payloads/stale.ics").exists());
    assert!(!dir.join("quarantine/list1/stale.ics").exists());
}

#[test]
fn a_dry_run_after_a_done_import_says_it_is_done() {
    let w = world();
    done(go(&w, false));
    let m = refused(go(&w, true));
    assert!(m.contains("is done"), "{m}");
}
