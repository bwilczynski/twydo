use std::io::{Read, Write};
use std::net::TcpStream;

use twydo_testdav::{FakeDav, add_collection, export_dir, flag, flag_value, resources};

const AUTH: &str = "Authorization: Basic YWxpY2U6c2VjcmV0\r\n";
const NEW: &str = "If-None-Match: *\r\n";

fn request(dav: &FakeDav, method: &str, path: &str, headers: &str, body: &str) -> (u16, String) {
    let port = dav
        .url()
        .split(':')
        .nth(2)
        .unwrap()
        .split('/')
        .next()
        .unwrap()
        .to_string();
    let mut stream = TcpStream::connect(format!("127.0.0.1:{port}")).unwrap();
    let text = format!(
        "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1\r\n{AUTH}{headers}Content-Length: {}\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(text.as_bytes()).unwrap();
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).unwrap();
    let raw = String::from_utf8_lossy(&raw).into_owned();
    let status = raw.split(' ').nth(1).unwrap().parse().unwrap();
    (status, raw)
}

const BODY: &str = "BEGIN:VCALENDAR\r\nPRODID:-//other//EN\r\nEND:VCALENDAR\r\n";

#[test]
fn put_creates_once_and_refuses_an_existing_name() {
    let root = tempfile::tempdir().unwrap();
    let dav = FakeDav::start(root.path());
    add_collection(root.path(), "a", "A", "#112233");
    let (status, raw) = request(&dav, "PUT", "/dav/alice/a/x.ics", NEW, BODY);
    assert_eq!(status, 201);
    assert!(raw.to_ascii_lowercase().contains("\r\netag: "), "{raw}");
    assert_eq!(
        resources(root.path(), "a"),
        vec![("x.ics".to_string(), BODY.to_string())]
    );
    let (status, _) = request(&dav, "PUT", "/dav/alice/a/x.ics", NEW, "other");
    assert_eq!(status, 412);
    assert_eq!(resources(root.path(), "a")[0].1, BODY);
}

#[test]
fn put_without_if_none_match_is_refused() {
    let root = tempfile::tempdir().unwrap();
    let dav = FakeDav::start(root.path());
    add_collection(root.path(), "a", "A", "#112233");
    let (status, _) = request(&dav, "PUT", "/dav/alice/a/x.ics", "", BODY);
    assert_eq!(status, 403);
    assert!(resources(root.path(), "a").is_empty());
}

#[test]
fn conditional_updates_are_separate_from_import_puts_and_honour_read_only() {
    let root = tempfile::tempdir().unwrap();
    let dav = FakeDav::start(root.path());
    add_collection(root.path(), "a", "A", "#112233");
    let path = "/dav/alice/a/x.ics";
    let (_, reply) = request(&dav, "PUT", path, NEW, BODY);
    let etag = reply
        .lines()
        .find_map(|line| line.strip_prefix("ETag: "))
        .unwrap();
    let condition = format!("If-Match: {etag}\r\n");
    let updated = BODY.replace("other", "updated");
    assert_eq!(request(&dav, "PUT", path, &condition, &updated).0, 403);
    flag(root.path(), "sync_updates");
    assert_eq!(
        request(&dav, "PUT", path, "If-Match: \"stale\"\r\n", &updated).0,
        412
    );
    assert_eq!(request(&dav, "PUT", path, &condition, &updated).0, 204);
    flag(root.path(), "read_only");
    assert_eq!(request(&dav, "PUT", "/dav/alice/a/y.ics", NEW, BODY).0, 403);
    assert_eq!(
        resources(root.path(), "a"),
        vec![("x.ics".to_string(), updated)]
    );
}

#[test]
fn fail_put_once_stores_the_body_and_answers_500() {
    let root = tempfile::tempdir().unwrap();
    let dav = FakeDav::start(root.path());
    add_collection(root.path(), "a", "A", "#112233");
    flag(root.path(), "fail_put_once");
    let (status, _) = request(&dav, "PUT", "/dav/alice/a/x.ics", NEW, BODY);
    assert_eq!(status, 500);
    assert_eq!(resources(root.path(), "a").len(), 1);
    let (status, _) = request(&dav, "PUT", "/dav/alice/a/y.ics", NEW, BODY);
    assert_eq!(status, 201);
}

#[test]
fn normalize_put_rewrites_prodid() {
    let root = tempfile::tempdir().unwrap();
    let dav = FakeDav::start(root.path());
    add_collection(root.path(), "a", "A", "#112233");
    flag(root.path(), "normalize_put");
    request(&dav, "PUT", "/dav/alice/a/x.ics", NEW, BODY);
    let stored = &resources(root.path(), "a")[0].1;
    assert!(stored.contains("PRODID:-//testdav//EN"), "{stored}");
    assert!(!stored.contains("other"));
}

#[test]
fn vevent_only_reports_vevent_components() {
    let root = tempfile::tempdir().unwrap();
    let dav = FakeDav::start(root.path());
    add_collection(root.path(), "a", "A", "#112233");
    add_collection(root.path(), "b", "B", "#112233");
    flag_value(root.path(), "vevent_only:a", "");
    let (_, a) = request(&dav, "PROPFIND", "/dav/alice/a/", "Depth: 0\r\n", "");
    let (_, b) = request(&dav, "PROPFIND", "/dav/alice/b/", "Depth: 0\r\n", "");
    assert!(
        a.contains("name=\"VEVENT\"") && !a.contains("name=\"VTODO\""),
        "{a}"
    );
    assert!(b.contains("name=\"VTODO\""), "{b}");
}

#[test]
fn export_dir_writes_a_filesystem_layout() {
    let root = tempfile::tempdir().unwrap();
    let _dav = FakeDav::start(root.path());
    add_collection(root.path(), "a", "Alpha", "#112233");
    twydo_testdav::add_resource(root.path(), "a", "x.ics", "\"1\"", BODY);
    let out = tempfile::tempdir().unwrap();
    export_dir(root.path(), out.path());
    assert_eq!(
        std::fs::read_to_string(out.path().join("a/x.ics")).unwrap(),
        BODY
    );
    assert_eq!(
        std::fs::read_to_string(out.path().join("a/displayname")).unwrap(),
        "Alpha"
    );
}

#[test]
fn a_resource_is_deleted_only_for_a_sync_that_knows_its_version() {
    let root = tempfile::tempdir().unwrap();
    let dav = FakeDav::start(root.path());
    add_collection(root.path(), "a", "A", "#112233");
    twydo_testdav::add_resource(root.path(), "a", "x.ics", "\"v1\"", BODY);
    let at = "/dav/alice/a/x.ics";
    let (now, old) = ("If-Match: \"v1\"\r\n", "If-Match: \"v0\"\r\n");
    assert_eq!(request(&dav, "DELETE", at, now, "").0, 403);
    flag(root.path(), "sync_updates");
    assert_eq!(request(&dav, "DELETE", at, "", "").0, 412);
    assert_eq!(request(&dav, "DELETE", at, old, "").0, 412);
    assert_eq!(resources(root.path(), "a").len(), 1);
    assert_eq!(request(&dav, "DELETE", at, now, "").0, 204);
    assert!(resources(root.path(), "a").is_empty());
    assert_eq!(request(&dav, "DELETE", at, now, "").0, 404);
}

#[test]
fn uploads_at_the_same_time_all_arrive() {
    let root = tempfile::tempdir().unwrap();
    let dav = FakeDav::start(root.path());
    add_collection(root.path(), "a", "A", "#112233");
    std::thread::scope(|s| {
        for i in 0..40 {
            let dav = &dav;
            s.spawn(move || {
                let at = format!("/dav/alice/a/{i}.ics");
                assert_eq!(request(dav, "PUT", &at, NEW, BODY).0, 201);
            });
        }
    });
    assert_eq!(resources(root.path(), "a").len(), 40);
}

#[test]
fn an_upload_over_the_limit_is_not_applied() {
    let root = tempfile::tempdir().unwrap();
    let dav = FakeDav::start(root.path());
    add_collection(root.path(), "a", "A", "#112233");
    flag_value(root.path(), "hang_puts_after", "0");
    flag_value(root.path(), "hang_seconds", "0.1");
    let port = dav
        .url()
        .split(':')
        .nth(2)
        .unwrap()
        .split('/')
        .next()
        .unwrap()
        .to_string();
    let mut stream = TcpStream::connect(format!("127.0.0.1:{port}")).unwrap();
    let text = format!(
        "PUT /dav/alice/a/x.ics HTTP/1.1\r\n{AUTH}{NEW}Content-Length: {}\r\n\r\n{BODY}",
        BODY.len()
    );
    stream.write_all(text.as_bytes()).unwrap();
    let mut raw = Vec::new();
    let _ = stream.read_to_end(&mut raw);
    assert!(raw.is_empty());
    assert!(resources(root.path(), "a").is_empty());
}
