//! The import download and the inspection of the new account. Content is synthetic.

mod common;

use std::fs;
use std::path::Path;

use common::import::fixture;
use tempfile::TempDir;
use twydo_core::config::SyncConfig;
use twydo_core::import::ImportError;
use twydo_core::import::account::{Binding, bind, different};
use twydo_core::import::destination::inspect;
use twydo_core::import::download::{download, download_with_hook};
use twydo_core::import::snapshot::SourceSnapshot;
use twydo_testdav::{FakeDav, add_collection, add_resource, calls, flag, flag_value};

struct Server {
    root: TempDir,
    dav: FakeDav,
}

fn server() -> Server {
    let root = tempfile::tempdir().unwrap();
    let dav = FakeDav::start(root.path());
    Server { root, dav }
}

fn sync(s: &Server) -> SyncConfig {
    SyncConfig {
        url: s.dav.url(),
        username: "alice".into(),
        password_command: vec!["printf".into(), "secret".into()],
        ..SyncConfig::default()
    }
}

fn seed() -> std::path::PathBuf {
    fixture("complete/recurrence-profiles/seed/list1")
}

fn names() -> Vec<String> {
    let mut n: Vec<String> = fs::read_dir(seed())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|f| f.ends_with(".ics"))
        .collect();
    n.sort();
    n
}

/// An old account holding the fixture list as `list1` and a second small list.
fn old_account(s: &Server) {
    add_collection(s.root.path(), "list1", "Home", "#112233");
    for (n, name) in names().iter().enumerate() {
        let body = fs::read_to_string(seed().join(name)).unwrap();
        add_resource(s.root.path(), "list1", name, &format!("\"e{n}\""), &body);
    }
    add_collection(s.root.path(), "list2", "Errands", "#445566");
    add_resource(
        s.root.path(),
        "list2",
        "x.ics",
        "\"x1\"",
        "BEGIN:VCALENDAR\r\nEND:VCALENDAR\r\n",
    );
}

fn refused(r: Result<impl std::fmt::Debug, ImportError>) -> String {
    match r {
        Err(ImportError::Refused(m)) => m,
        other => panic!("expected a refusal, got {other:?}"),
    }
}

fn target(parent: &Path) -> std::path::PathBuf {
    parent.join("snapshot")
}

#[test]
fn download_captures_every_task_collection_byte_for_byte() {
    let s = server();
    old_account(&s);
    let out = tempfile::tempdir().unwrap();
    let dir = target(out.path());
    let hash = download(&sync(&s), &dir).unwrap();
    let (snap, loaded) = SourceSnapshot::load(&dir).unwrap();
    assert_eq!(hash, loaded);
    assert_eq!(snap.format, 2);
    assert_eq!(snap.collections.len(), 2);
    let list1 = snap.collections.iter().find(|c| c.id == "list1").unwrap();
    assert_eq!(list1.name.as_deref(), Some("Home"));
    assert_eq!(list1.color.as_deref(), Some("#112233"));
    assert_eq!(list1.resources.len(), names().len());
    for r in &list1.resources {
        let name = r.href.rsplit('/').next().unwrap();
        let key = list1.key(r);
        assert_eq!(
            snap.body(&dir, &key).unwrap(),
            fs::read(seed().join(name)).unwrap()
        );
    }
    assert_eq!(snap.binding.username, "alice");
    assert!(snap.binding.principal.ends_with("/dav/principals/alice/"));
    assert!(snap.binding.home.ends_with("/dav/alice/"));
    assert!(
        fs::read_dir(out.path())
            .unwrap()
            .all(|e| e.unwrap().file_name() == "snapshot")
    );
}

#[test]
fn download_skips_vevent_only_calendars_and_refuses_an_empty_result() {
    let s = server();
    old_account(&s);
    add_collection(s.root.path(), "events", "Events", "#000000");
    flag(s.root.path(), "vevent_only:events");
    let out = tempfile::tempdir().unwrap();
    download(&sync(&s), &target(out.path())).unwrap();
    let (snap, _) = SourceSnapshot::load(&target(out.path())).unwrap();
    assert!(snap.collections.iter().all(|c| c.id != "events"));

    let only = server();
    add_collection(only.root.path(), "events", "Events", "#000000");
    flag(only.root.path(), "vevent_only:events");
    let out = tempfile::tempdir().unwrap();
    let m = refused(download(&sync(&only), &target(out.path())));
    assert!(m.contains("lists no task calendars"), "{m}");
    assert!(!target(out.path()).exists());
}

#[test]
fn download_refuses_an_existing_directory_and_leaves_none_after_a_failure() {
    let s = server();
    old_account(&s);
    let out = tempfile::tempdir().unwrap();
    let dir = target(out.path());
    fs::create_dir(&dir).unwrap();
    refused(download(&sync(&s), &dir));
    assert!(fs::read_dir(&dir).unwrap().next().is_none());
    fs::remove_dir(&dir).unwrap();

    // A staging directory that is already there is refused and left alone.
    let partial = out.path().join(".snapshot.partial");
    fs::create_dir(&partial).unwrap();
    refused(download(&sync(&s), &dir));
    assert!(partial.exists());
    fs::remove_dir(&partial).unwrap();

    flag_value(s.root.path(), "inventory_fault", "failed");
    refused(download(&sync(&s), &dir));
    assert!(!dir.exists());
    assert!(!partial.exists());
}

#[test]
fn download_refuses_when_an_etag_changes_during_the_download() {
    let s = server();
    old_account(&s);
    let out = tempfile::tempdir().unwrap();
    let dir = target(out.path());
    let root = s.root.path().to_path_buf();
    let m = refused(download_with_hook(&sync(&s), &dir, &|| {
        add_resource(
            &root,
            "list2",
            "x.ics",
            "\"x2\"",
            "BEGIN:VCALENDAR\r\nEND:VCALENDAR\r\n",
        );
    }));
    assert!(m.contains("changed during the download"), "{m}");
    assert!(!dir.exists());
    assert!(!out.path().join(".snapshot.partial").exists());

    // A calendar added during the download is a change too.
    let m = refused(download_with_hook(&sync(&s), &dir, &|| {
        add_collection(&root, "late", "Late", "#000000");
    }));
    assert!(m.contains("changed during the download"), "{m}");

    // The capture's own revalidation is reported the same way.
    flag_value(s.root.path(), "inventory_fault", "changed");
    let m = refused(download(&sync(&s), &dir));
    assert!(m.contains("changed during the download"), "{m}");
}

#[test]
fn download_sends_only_propfind_and_get() {
    let s = server();
    old_account(&s);
    let out = tempfile::tempdir().unwrap();
    download(&sync(&s), &target(out.path())).unwrap();
    let sent = calls(s.root.path());
    assert!(!sent.is_empty());
    assert!(
        sent.iter().all(|c| c == "PROPFIND" || c == "GET"),
        "{sent:?}"
    );
}

#[test]
fn a_failed_row_or_an_href_outside_the_home_refuses() {
    let s = server();
    old_account(&s);
    let out = tempfile::tempdir().unwrap();
    flag(s.root.path(), "home_row_failed");
    refused(download(&sync(&s), &target(out.path())));
    fs::remove_file(s.root.path().join("flags/home_row_failed")).unwrap();
    flag_value(
        s.root.path(),
        "foreign_list_origin",
        "http://other.example.test",
    );
    refused(download(&sync(&s), &target(out.path())));
    assert!(!target(out.path()).exists());
}

#[test]
fn an_ambiguous_listing_or_principal_refuses_instead_of_dropping_a_calendar() {
    for (name, value) in [
        ("row_without_resourcetype:list2", ""),
        ("bad_component_set:list2", ""),
        ("home_rows", "0"),
        ("home_rows", "2"),
        ("two_principals", ""),
    ] {
        let s = server();
        old_account(&s);
        let out = tempfile::tempdir().unwrap();
        flag_value(s.root.path(), name, value);
        refused(download(&sync(&s), &target(out.path())));
        assert!(!target(out.path()).exists(), "{name}");
    }
}

#[test]
fn a_calendar_that_stops_holding_tasks_during_the_download_refuses() {
    let s = server();
    old_account(&s);
    let out = tempfile::tempdir().unwrap();
    let m = match download_with_hook(&sync(&s), &target(out.path()), &|| {
        flag(s.root.path(), "vevent_only:list2");
    }) {
        Err(ImportError::Refused(m)) => m,
        other => panic!("expected a refusal, got {other:?}"),
    };
    assert!(m.contains("changed"), "{m}");
    assert!(!target(out.path()).exists());
}

#[test]
fn a_new_account_whose_url_is_not_its_home_is_refused() {
    let s = server();
    let mut config = sync(&s);
    config.url = s.dav.url().replace("/dav/alice/", "/dav/principals/alice/");
    let m = refused(inspect(&config));
    assert!(m.contains("[sync].url"), "{m}");
    // The home itself is accepted as written.
    inspect(&sync(&s)).unwrap();
}

#[test]
fn snapshot_load_refuses_a_symlinked_collection_directory() {
    let s = server();
    old_account(&s);
    let out = tempfile::tempdir().unwrap();
    let dir = target(out.path());
    download(&sync(&s), &dir).unwrap();
    let real = out.path().join("elsewhere");
    fs::rename(dir.join("files/list2"), &real).unwrap();
    std::os::unix::fs::symlink(&real, dir.join("files/list2")).unwrap();
    refused(SourceSnapshot::load(&dir));

    let again = tempfile::tempdir().unwrap();
    let dir = target(again.path());
    download(&sync(&s), &dir).unwrap();
    let moved = again.path().join("moved");
    fs::rename(dir.join("files"), &moved).unwrap();
    std::os::unix::fs::symlink(&moved, dir.join("files")).unwrap();
    refused(SourceSnapshot::load(&dir));
}

fn binding(url: &str, principal: &str, home: &str) -> Binding {
    Binding {
        url: url.into(),
        username: "alice".into(),
        principal: principal.into(),
        home: home.into(),
    }
}

#[test]
fn the_same_or_a_nested_account_is_refused() {
    let a = binding(
        "https://a.test/dav/alice/",
        "https://a.test/dav/principals/alice/",
        "https://a.test/dav/alice/",
    );
    let other = binding(
        "https://b.test/dav/bob/",
        "https://b.test/dav/principals/bob/",
        "https://b.test/dav/bob/",
    );
    different(&a, &other).unwrap();
    let same_principal = Binding {
        home: "https://a.test/dav/other/".into(),
        ..a.clone()
    };
    refused(different(&a, &same_principal));
    let same_home = Binding {
        principal: "https://a.test/dav/principals/bob/".into(),
        ..a.clone()
    };
    refused(different(&a, &same_home));
    let nested = Binding {
        principal: "https://a.test/dav/principals/bob/".into(),
        home: "https://a.test/dav/alice/sub/".into(),
        ..a.clone()
    };
    refused(different(&a, &nested));
    refused(different(&nested, &a));
    // A sibling whose name only starts the same is not nested.
    let sibling = Binding {
        principal: "https://a.test/dav/principals/bob/".into(),
        home: "https://a.test/dav/alice2/".into(),
        ..a.clone()
    };
    different(&a, &sibling).unwrap();

    // The same account spelled differently: a default port, a host in capitals, escapes.
    let alias = Binding {
        principal: "https://A.test:443/dav/principals/%61lice".into(),
        home: "https://a.test:443/dav/%61lice/".into(),
        ..other.clone()
    };
    refused(different(&a, &alias));
    let alias_nested = Binding {
        principal: "https://b.test/dav/principals/bob/".into(),
        home: "https://A.TEST/dav/%61lice/sub/".into(),
        ..other.clone()
    };
    refused(different(&a, &alias_nested));

    let s = server();
    let b = bind(&sync(&s)).unwrap();
    refused(different(&b, &b));
}

#[test]
fn a_new_account_with_a_task_is_refused_and_empty_calendars_are_recorded() {
    let s = server();
    add_collection(s.root.path(), "default", "Calendar", "#000000");
    add_collection(s.root.path(), "events", "Events", "#000000");
    flag(s.root.path(), "vevent_only:events");
    add_resource(
        s.root.path(),
        "events",
        "e.ics",
        "\"e\"",
        "BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nUID:e\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n",
    );
    let d = inspect(&sync(&s)).unwrap();
    let ids: Vec<&str> = d.existing.iter().map(|(id, _)| id.as_str()).collect();
    assert_eq!(ids, ["default", "events"]);
    assert!(d.existing[0].1.ends_with("/dav/alice/default/"));
    assert!(d.binding.home.ends_with("/dav/alice/"));

    add_resource(
        s.root.path(),
        "default",
        "t.ics",
        "\"t\"",
        "BEGIN:VCALENDAR\r\nEND:VCALENDAR\r\n",
    );
    let m = refused(inspect(&sync(&s)));
    assert!(m.contains("default"), "{m}");
}

#[test]
fn a_task_inside_a_calendar_advertised_as_events_only_is_refused() {
    let s = server();
    add_collection(s.root.path(), "events", "Events", "#000000");
    flag(s.root.path(), "vevent_only:events");
    add_resource(
        s.root.path(),
        "events",
        "t.ics",
        "\"t\"",
        "BEGIN:VCALENDAR\r\nBEGIN:VTODO\r\nUID:t\r\nEND:VTODO\r\nEND:VCALENDAR\r\n",
    );
    let m = refused(inspect(&sync(&s)));
    assert!(m.contains("events"), "{m}");
    // A body whose type cannot be established is refused as well.
    let s = server();
    add_collection(s.root.path(), "odd", "Odd", "#000000");
    flag(s.root.path(), "vevent_only:odd");
    add_resource(
        s.root.path(),
        "odd",
        "o.ics",
        "\"o\"",
        "BEGIN:VCALENDAR\r\nEND:VCALENDAR\r\n",
    );
    let m = refused(inspect(&sync(&s)));
    assert!(m.contains("odd"), "{m}");
}

#[test]
fn a_lowercase_component_name_still_counts_as_a_task_calendar() {
    let s = server();
    old_account(&s);
    flag(s.root.path(), "lowercase_vtodo");
    let out = tempfile::tempdir().unwrap();
    download(&sync(&s), &target(out.path())).unwrap();
    let (snap, _) = SourceSnapshot::load(&target(out.path())).unwrap();
    assert_eq!(snap.collections.len(), 2);
}

#[test]
fn a_new_account_calendar_with_a_lowercase_component_name_is_checked_for_tasks() {
    let s = server();
    add_collection(s.root.path(), "default", "Calendar", "#000000");
    flag(s.root.path(), "lowercase_vtodo");
    add_resource(
        s.root.path(),
        "default",
        "t.ics",
        "\"t\"",
        "BEGIN:VCALENDAR\r\nEND:VCALENDAR\r\n",
    );
    let m = refused(inspect(&sync(&s)));
    assert!(m.contains("default"), "{m}");
}

#[test]
fn a_home_that_is_itself_a_calendar_is_refused() {
    let s = server();
    old_account(&s);
    flag(s.root.path(), "home_is_calendar");
    let out = tempfile::tempdir().unwrap();
    let m = refused(download(&sync(&s), &target(out.path())));
    assert!(m.contains("calendar home is itself a calendar"), "{m}");
    assert!(!target(out.path()).exists());
}
