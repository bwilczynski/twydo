//! `filters.*`: a change is in the file and in the next snapshot when the answer comes; a stale
//! or wrong one changes nothing. Synthetic fixtures.

mod common;

use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use common::{Fixture, Points, TestDaemon, kind, snapshot};
use serde_json::{Value, json};
use twydo_core::filters::Filter;
use twydo_core::store::fsio::VdirLock;
use twydo_daemon::client::{Client, ClientError};
use twydo_daemon::protocol::filters::FiltersResult;
use twydo_daemon::protocol::rpc::ErrorKind;

fn text(fx: &Fixture, extra: &str) -> String {
    format!(
        "vdir = {:?}\nstate_dir = {:?}\n\n[storage]\nformat = \"new\"\n{extra}",
        fx.vdir(),
        fx.config().state_dir(),
    )
}

/// A daemon whose config file is a link into `dots/`; returns the target.
fn start(extra: &str) -> (Fixture, TestDaemon, PathBuf) {
    let fx = Fixture::new(&[("c1", "u1", "One", None)]);
    let path = fx.instance().config;
    let dots = path.parent().unwrap().join("dots");
    fs::create_dir_all(&dots).unwrap();
    let target = dots.join("config.toml");
    fs::write(&target, text(&fx, extra)).unwrap();
    std::os::unix::fs::symlink(&target, &path).unwrap();
    let td = TestDaemon::start(&fx);
    (fx, td, target)
}

/// [`start`] with test points.
fn start_points() -> (Fixture, TestDaemon, Arc<Points>) {
    let fx = Fixture::new(&[("c1", "u1", "One", None)]);
    fs::write(fx.instance().config, text(&fx, "")).unwrap();
    let points = Arc::new(Points::default());
    let hook = points.hook();
    let td = TestDaemon::start_with(&fx, |o| o.test_point = Some(hook));
    (fx, td, points)
}

fn call(c: &Client, method: &str, params: Value) -> Result<FiltersResult, ClientError> {
    c.call(&format!("filters.{method}"), params)
}

fn f(name: &str, query: &str) -> Value {
    json!({"name": name, "query": query})
}

fn names(c: &Client) -> Vec<String> {
    let filters: Vec<Filter> = snapshot(c).filters;
    filters.into_iter().map(|f| f.name).collect()
}

#[test]
fn every_change_is_in_the_next_snapshot_and_in_the_linked_file() {
    let (fx, td, target) = start("");
    let c = td.client();
    let r = call(&c, "create", json!({"filter": f("A", "is:open")})).unwrap();
    assert_eq!(snapshot(&c).revision, r.revision);
    call(&c, "create", json!({"filter": f("B", "#b")})).unwrap();
    assert_eq!(names(&c), ["A", "B"]);
    let expected = json!([f("A", "is:open"), f("B", "#b")]);
    call(
        &c,
        "reorder",
        json!({"expected": expected, "names": ["B", "A"]}),
    )
    .unwrap();
    assert_eq!(names(&c), ["B", "A"]);
    let p = json!({"expected": f("A", "is:open"), "filter": f("C", "is:done")});
    call(&c, "update", p).unwrap();
    call(&c, "delete", json!({"expected": f("B", "#b")})).unwrap();
    assert_eq!(names(&c), ["C"]);
    let entry = "\n[[filters]]\nname = \"C\"\nquery = \"is:done\"\n";
    assert_eq!(fs::read_to_string(target).unwrap(), text(&fx, entry));
    assert!(
        fs::symlink_metadata(fx.instance().config)
            .unwrap()
            .is_symlink()
    );
}

#[test]
fn a_second_client_cannot_overwrite_what_the_first_changed() {
    let (_fx, td, target) = start("[[filters]]\nname = \"A\"\nquery = \"a\"\n");
    let (one, two) = (td.client(), td.client());
    let change = |q: &str| json!({"expected": f("A", "a"), "filter": f("A", q)});
    call(&one, "update", change("b")).unwrap();
    let before = fs::read(&target).unwrap();
    for (method, params) in [
        ("update", change("c")),
        ("delete", json!({"expected": f("A", "a")})),
        (
            "reorder",
            json!({"expected": [f("A", "a")], "names": ["A"]}),
        ),
        ("create", json!({"filter": f("a", "x")})),
    ] {
        let e = call(&two, method, params).unwrap_err();
        assert_eq!(kind(&e), ErrorKind::Invalid, "{method}: {e}");
    }
    assert_eq!(fs::read(&target).unwrap(), before);
}

#[test]
fn a_change_made_by_hand_a_moment_ago_counts() {
    let (fx, td, target) = start("[[filters]]\nname = \"A\"\nquery = \"a\"\n");
    let c = td.client();
    // The watcher waits for a quiet moment; the daemon still shows the old query.
    let by_hand = text(&fx, "[[filters]]\nname = \"A\"\nquery = \"new\"\n");
    fs::write(&target, &by_hand).unwrap();
    let p = json!({"expected": f("A", "a"), "filter": f("A", "mine")});
    assert!(call(&c, "update", p).is_err());
    assert_eq!(fs::read_to_string(&target).unwrap(), by_hand);
    let deadline = Instant::now() + Duration::from_secs(5);
    while snapshot(&c).filters[0].query != "new" {
        assert!(Instant::now() < deadline, "the edit by hand never arrived");
        std::thread::sleep(Duration::from_millis(25));
    }
}

#[test]
fn a_wrong_query_is_refused_but_a_broken_filter_can_be_renamed() {
    let (_fx, td, _) = start("[[filters]]\nname = \"Old\"\nquery = \"list:gone\"\n");
    let c = td.client();
    for q in ["", "  ", "due<7d", "list:gone"] {
        let e = call(&c, "create", json!({"filter": f("X", q)})).unwrap_err();
        assert_eq!(kind(&e), ErrorKind::Invalid, "{q:?}: {e}");
    }
    let p = json!({"expected": f("Old", "list:gone"), "filter": f("New", "list:gone")});
    call(&c, "update", p).unwrap();
    assert_eq!(names(&c), ["New"]);
}

#[test]
fn a_change_does_not_wait_for_a_sync() {
    let (fx, td, _) = start("");
    let c = td.client();
    let _sync = VdirLock::exclusive(&fx.state()).unwrap();
    let begun = Instant::now();
    call(&c, "create", json!({"filter": f("A", "is:open")})).unwrap();
    assert_eq!(names(&c), ["A"]);
    assert!(begun.elapsed() < Duration::from_secs(3));
}

#[test]
fn without_a_file_or_with_another_vdir_in_it_nothing_is_written() {
    let fx = Fixture::new(&[("c1", "u1", "One", None)]);
    let td = TestDaemon::start(&fx);
    let c = td.client();
    let create = || call(&c, "create", json!({"filter": f("A", "is:open")}));
    let e = create().unwrap_err();
    assert!(e.to_string().contains("no configuration file"), "{e}");
    let path = fx.instance().config;
    assert!(!path.exists());
    let other = path.with_file_name("other");
    fs::create_dir_all(&other).unwrap();
    let theirs = format!("vdir = {other:?}\n");
    fs::write(&path, &theirs).unwrap();
    let e = create().unwrap_err();
    assert!(e.to_string().contains("different vdir"), "{e}");
    assert_eq!(fs::read_to_string(&path).unwrap(), theirs);
}

#[test]
fn each_change_is_published_before_the_next_is_written() {
    let (fx, td, points) = start_points();
    let (one, two) = (td.client(), td.client());
    points.arm("config:written");
    std::thread::scope(|scope| {
        let first = scope.spawn(move || call(&one, "create", json!({"filter": f("A", "is:open")})));
        points.wait("config:written");
        let second =
            scope.spawn(move || call(&two, "delete", json!({"expected": f("A", "is:open")})));
        std::thread::sleep(Duration::from_millis(150));
        let file = fs::read_to_string(fx.instance().config).unwrap();
        points.release("config:written");
        assert!(file.contains("is:open"), "deleted before it was published");
        let (first, second) = (first.join().unwrap(), second.join().unwrap());
        assert!(first.unwrap().revision < second.unwrap().revision);
    });
    assert!(names(&td.client()).is_empty());
}

#[test]
fn a_change_waiting_when_the_daemon_stops_is_not_written() {
    let (fx, td, points) = start_points();
    let (one, two) = (td.client(), td.client());
    points.arm("config:written");
    std::thread::scope(|scope| {
        let first = scope.spawn(move || call(&one, "create", json!({"filter": f("A", "is:open")})));
        points.wait("config:written");
        let late = scope.spawn(move || call(&two, "create", json!({"filter": f("B", "is:open")})));
        std::thread::sleep(Duration::from_millis(150));
        let stop = scope.spawn(|| td.handle().shutdown());
        std::thread::sleep(Duration::from_millis(150));
        points.release("config:written");
        assert!(late.join().unwrap().is_err());
        // Written and never shown: no success.
        assert!(first.join().unwrap().is_err());
        stop.join().unwrap();
    });
    let file = fs::read_to_string(fx.instance().config).unwrap();
    assert!(file.contains("\"A\"") && !file.contains("\"B\""), "{file}");
}

#[test]
fn a_configuration_whose_folder_leads_elsewhere_by_now_is_not_changed() {
    let fx = Fixture::new(&[("c1", "u1", "One", None)]);
    let link = fx.instance().config.with_file_name("tasks");
    std::os::unix::fs::symlink(fx.vdir(), &link).unwrap();
    let mut cfg = fx.config();
    cfg.vdir = link.clone();
    let file = format!(
        "vdir = {link:?}\nstate_dir = {:?}\n\n[storage]\nformat = \"new\"\n",
        cfg.state_dir()
    );
    fs::write(fx.instance().config, &file).unwrap();
    let td = TestDaemon::start_cfg(&fx, cfg, |_| {});
    let c = td.client();
    call(&c, "create", json!({"filter": f("A", "is:open")})).unwrap();
    let before = fs::read_to_string(fx.instance().config).unwrap();
    let other = fx.instance().config.with_file_name("other");
    fs::create_dir(&other).unwrap();
    fs::remove_file(&link).unwrap();
    std::os::unix::fs::symlink(&other, &link).unwrap();
    let e = call(&c, "create", json!({"filter": f("B", "is:open")})).unwrap_err();
    assert!(e.to_string().contains("different vdir"), "{e}");
    assert_eq!(fs::read_to_string(fx.instance().config).unwrap(), before);
}

#[test]
fn an_edit_by_hand_right_after_a_change_does_not_hide_that_it_was_made() {
    let (fx, td, points) = start_points();
    let (one, before) = (td.client(), snapshot(&td.client()).revision);
    points.arm("config:written");
    std::thread::scope(|scope| {
        let first = scope.spawn(move || call(&one, "create", json!({"filter": f("A", "is:open")})));
        points.wait("config:written");
        fs::write(fx.instance().config, text(&fx, "")).unwrap();
        points.release("config:written");
        assert!(first.join().unwrap().unwrap().revision > before);
    });
    let c = td.client();
    let deadline = Instant::now() + Duration::from_secs(5);
    while !names(&c).is_empty() {
        assert!(Instant::now() < deadline, "the edit by hand never arrived");
        std::thread::sleep(Duration::from_millis(25));
    }
}

#[test]
fn a_lock_held_by_another_program_blocks_neither_a_change_nor_shutdown_for_long() {
    let (fx, td, _points) = start_points();
    let lock = fx.instance().config.with_file_name(".twydo-config.lock");
    let lock = fs::File::create(lock).unwrap();
    lock.lock().unwrap();
    let before = fs::read(fx.instance().config).unwrap();
    let (one, two) = (td.client(), td.client());
    let e = call(&one, "create", json!({"filter": f("A", "is:open")})).unwrap_err();
    assert!(e.to_string().contains("another program"), "{e}");
    assert_eq!(kind(&e), ErrorKind::Invalid, "a plain refusal");
    std::thread::scope(|scope| {
        let late = scope.spawn(move || call(&two, "create", json!({"filter": f("B", "is:open")})));
        std::thread::sleep(Duration::from_millis(100));
        let t = Instant::now();
        td.handle().shutdown();
        assert!(t.elapsed() < Duration::from_secs(6), "{:?}", t.elapsed());
        assert!(late.join().unwrap().is_err());
    });
    drop(lock);
    assert_eq!(fs::read(fx.instance().config).unwrap(), before);
}

#[test]
fn a_read_only_configuration_is_a_plain_refusal() {
    use std::os::unix::fs::PermissionsExt;
    let (_fx, td, target) = start("");
    let before = fs::read(&target).unwrap();
    fs::set_permissions(&target, fs::Permissions::from_mode(0o444)).unwrap();
    let e = call(&td.client(), "create", json!({"filter": f("A", "is:open")})).unwrap_err();
    assert_eq!(kind(&e), ErrorKind::Invalid, "{e}");
    assert!(e.to_string().contains("cannot write"), "{e}");
    assert_eq!(fs::read(&target).unwrap(), before);
}
