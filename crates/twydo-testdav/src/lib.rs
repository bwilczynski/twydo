//! A fake CalDAV server and a fake `vdirsyncer` script for Twydo's tests.
//!
//! All state lives in files under a root directory, so a daemon in another process and the
//! shell script see what the server sees:
//!
//! - `server.json`: `{"collections": {id: {"name", "color", "order", "resources": {name: {"etag",
//!   "body"}}}}}`, rewritten atomically.
//! - `collections.txt`: the collection ids, one per line, for the shell script.
//! - `flags/<name>`: presence means set, the content is the value. `_once` flags are deleted
//!   when used.
//! - `home_rows` (0 or 2): the depth-1 listing of the home answers for the home that many times.
//! - `slow_write` (a flag with the seconds as its value): a PROPPATCH sleeps that long, after
//!   it is logged and before it is applied.
//! - `delete_status_once`: return this status for the next collection DELETE without deleting.
//! - `sync_updates`: allow changing and deleting a resource with `If-Match`, as ordinary sync
//!   does; without it an upload can only create.
//! - `hang_puts_after` (a number): once a collection has that many resources, a PUT is not
//!   applied and gets no answer for `hang_seconds`.
//! - `calls.log`: one line per authenticated request method, plus `DISCOVER`, `SYNC` and
//!   `METASYNC` from the script.

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use serde_json::{Value, json};

const BASIC_ALICE: &str = "Basic YWxpY2U6c2VjcmV0";
const HOME: &str = "/dav/alice/";
const PRINCIPAL: &str = "/dav/principals/alice/";
const OVERSIZE: usize = 5 * 1024 * 1024;

// ---------------------------------------------------------------------------------------
// State files
// ---------------------------------------------------------------------------------------

fn read_state(root: &Path) -> Value {
    fs::read_to_string(root.join("server.json"))
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_else(|| json!({"collections": {}}))
}

fn replace_file(path: &Path, content: &str) {
    static WRITES: AtomicU64 = AtomicU64::new(0);
    let unique = WRITES.fetch_add(1, Ordering::SeqCst);
    let tmp = path.with_extension(format!("tmp{}-{unique}", std::process::id()));
    fs::write(&tmp, content).expect("write state file");
    fs::rename(&tmp, path).expect("replace state file");
}

fn write_state(root: &Path, state: &Value) {
    fs::create_dir_all(root).expect("create root");
    let ids: String = state["collections"]
        .as_object()
        .map(|c| c.keys().map(|id| format!("{id}\n")).collect())
        .unwrap_or_default();
    replace_file(&root.join("collections.txt"), &ids);
    replace_file(&root.join("server.json"), &state.to_string());
}

fn flag_get(root: &Path, name: &str) -> Option<String> {
    fs::read_to_string(root.join("flags").join(name))
        .ok()
        .map(|v| v.trim().to_string())
}

fn flag_take(root: &Path, name: &str) -> Option<String> {
    let value = flag_get(root, name)?;
    let _ = fs::remove_file(root.join("flags").join(name));
    Some(value)
}

fn log_call(root: &Path, name: &str) {
    let mut file = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(root.join("calls.log"))
        .expect("open calls.log");
    file.write_all(format!("{name}\n").as_bytes())
        .expect("append call");
}

/// Adds (or replaces) a collection with no resources.
pub fn add_collection(root: &Path, id: &str, name: &str, color: &str) {
    let mut state = read_state(root);
    state["collections"][id] = json!({"name": name, "color": color, "resources": {}});
    write_state(root, &state);
}

/// Sets a collection's `calendar-order` as the server holds it (any text, even a malformed one).
pub fn set_order(root: &Path, id: &str, order: &str) {
    let mut state = read_state(root);
    state["collections"][id]["order"] = Value::String(order.to_string());
    write_state(root, &state);
}

/// Removes a collection, as if it had been deleted from the server by another device.
pub fn remove_collection(root: &Path, id: &str) {
    let mut state = read_state(root);
    if let Some(all) = state["collections"].as_object_mut() {
        all.remove(id);
    }
    write_state(root, &state);
}

/// Adds a resource to a collection. The etag is stored as given, quotes included.
pub fn add_resource(root: &Path, id: &str, name: &str, etag: &str, body: &str) {
    let mut state = read_state(root);
    state["collections"][id]["resources"][name] = json!({"etag": etag, "body": body});
    write_state(root, &state);
}

/// The resources of a collection as `(name, body)`, in name order.
pub fn resources(root: &Path, collection: &str) -> Vec<(String, String)> {
    let state = read_state(root);
    let mut all: Vec<(String, String)> = state["collections"][collection]["resources"]
        .as_object()
        .into_iter()
        .flatten()
        .map(|(name, r)| (name.clone(), r["body"].as_str().unwrap_or("").to_string()))
        .collect();
    all.sort();
    all
}

/// Writes every collection as `<into>/<id>/<name>` plus a `displayname` file: the layout
/// vdirsyncer's filesystem storage reads.
pub fn export_dir(root: &Path, into: &Path) {
    let state = read_state(root);
    for (id, c) in state["collections"].as_object().into_iter().flatten() {
        let dir = into.join(id);
        fs::create_dir_all(&dir).expect("create collection dir");
        if let Some(name) = c["name"].as_str() {
            fs::write(dir.join("displayname"), name).expect("write displayname");
        }
        if let Some(order) = order_text(&c["order"]) {
            fs::write(dir.join("order"), order).expect("write order");
        }
        for (name, body) in resources(root, id) {
            fs::write(dir.join(name), body).expect("write resource");
        }
    }
}

/// A collection's name, colour and order as the server holds them.
pub type Listing = (Option<String>, Option<String>, Option<String>);

/// A stored `order` value (string or number) as text.
fn order_text(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

/// Every collection as `id -> (name, color, order)`.
pub fn collections(root: &Path) -> BTreeMap<String, Listing> {
    let state = read_state(root);
    let text = |v: &Value| v.as_str().map(str::to_string);
    state["collections"]
        .as_object()
        .map(|all| {
            all.iter()
                .map(|(id, c)| {
                    (
                        id.clone(),
                        (text(&c["name"]), text(&c["color"]), order_text(&c["order"])),
                    )
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Sets a flag with an empty value.
pub fn flag(root: &Path, name: &str) {
    flag_value(root, name, "");
}

/// Sets a flag with a value.
pub fn flag_value(root: &Path, name: &str, value: &str) {
    let dir = root.join("flags");
    fs::create_dir_all(&dir).expect("create flags dir");
    fs::write(dir.join(name), value).expect("write flag");
}

/// The request methods and script subcommands logged so far, in order.
pub fn calls(root: &Path) -> Vec<String> {
    fs::read_to_string(root.join("calls.log"))
        .map(|text| text.lines().map(str::to_string).collect())
        .unwrap_or_default()
}

/// Authenticated DAV requests as method and path, in order.
pub fn requests(root: &Path) -> Vec<String> {
    fs::read_to_string(root.join("requests.log"))
        .map(|text| text.lines().map(str::to_string).collect())
        .unwrap_or_default()
}

// ---------------------------------------------------------------------------------------
// The fake vdirsyncer
// ---------------------------------------------------------------------------------------

/// Writes an executable `sh` script that logs its subcommand and answers `discover` from the
/// server's collection list. It needs `TWYDO_SYNC_VDIR` and uses `VDIRSYNCER_CONFIG`.
pub fn fake_vdirsyncer(root: &Path) -> PathBuf {
    fs::create_dir_all(root).expect("create root");
    let quoted = root.to_string_lossy().replace('\'', "'\\''");
    let script = format!(
        r#"#!/bin/sh
ROOT='{quoted}'
case "$1" in
  discover) echo DISCOVER >> "$ROOT/calls.log" ;;
  sync) echo SYNC >> "$ROOT/calls.log" ;;
  metasync) echo METASYNC >> "$ROOT/calls.log" ;;
esac
[ "$1" = discover ] || exit 0
# Record whether stdin is a terminal and whether a read from it ends at once. The read is
# bounded, so a stdin that never ends cannot hang the script.
tty=no
[ -t 0 ] && tty=yes
( dd bs=1 count=1 2>/dev/null | wc -c > "$ROOT/discover.read" ) <&0 &
reader=$!
tries=0
while kill -0 "$reader" 2>/dev/null && [ "$tries" -lt 30 ]; do
  sleep 0.1
  tries=$((tries + 1))
done
eof=no
if kill -0 "$reader" 2>/dev/null; then
  kill "$reader" 2>/dev/null
elif [ "$(tr -d ' \n' < "$ROOT/discover.read")" = 0 ]; then
  eof=yes
fi
echo "tty=$tty eof=$eof" > "$ROOT/discover.stdin"
if [ -f "$ROOT/flags/fail_refresh_once" ]; then
  rm -f "$ROOT/flags/fail_refresh_once"
  echo "error: synthetic interrupted discovery" >&2
  exit 1
fi
if [ -f "$ROOT/flags/error_line_exit_zero" ]; then
  echo "error: synthetic logged failure" >&2
  exit 0
fi
[ -f "$ROOT/flags/discover_sleep" ] && sleep "$(cat "$ROOT/flags/discover_sleep")"
[ -f "$ROOT/flags/hang_after_adopt" ] && sleep "$(cat "$ROOT/flags/hang_after_adopt")"
V="$TWYDO_SYNC_VDIR"
missing=
if [ -f "$ROOT/collections.txt" ]; then
  while IFS= read -r id; do
    [ -z "$id" ] && continue
    [ -d "$V/$id" ] || missing=1
  done < "$ROOT/collections.txt"
fi
for d in "$V"/*/; do
  [ -d "$d" ] || continue
  grep -qxF -- "$(basename "$d")" "$ROOT/collections.txt" 2>/dev/null || missing=1
done
if [ -n "$missing" ]; then
  echo "error: Unable to find or create collection" >&2
  exit 1
fi
status="$(dirname "${{VDIRSYNCER_CONFIG:-./config}}")/status"
mkdir -p "$status"
echo "verified synthetic discovery" > "$status/twydo.collections"
exit 0
"#
    );
    let path = root.join("vdirsyncer");
    // Rewriting a script another thread is about to run can fail with ETXTBSY.
    if fs::read_to_string(&path).ok().as_deref() != Some(script.as_str()) {
        let tmp = root.join("vdirsyncer.tmp");
        fs::write(&tmp, &script).expect("write script");
        fs::set_permissions(&tmp, fs::Permissions::from_mode(0o755)).expect("chmod script");
        fs::rename(&tmp, &path).expect("install script");
    }
    path
}

// ---------------------------------------------------------------------------------------
// The server
// ---------------------------------------------------------------------------------------

/// Listens on a local port this process has not used before. The system hands a closed port out
/// again at once, so with port 0 a client of a stopped server could reach the server of another
/// test. These ports are below the ranges Linux and macOS assign from, and start at a different
/// place in each process.
fn listen() -> TcpListener {
    const FIRST: u32 = 20_000;
    const COUNT: u32 = 12_000;
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let start = std::process::id() % COUNT * 64;
    loop {
        let offset = NEXT.fetch_add(1, Ordering::SeqCst);
        assert!(offset < COUNT, "every port for fake servers was used");
        let port = FIRST + (start + offset) % COUNT;
        if let Ok(listener) = TcpListener::bind(("127.0.0.1", port as u16)) {
            return listener;
        }
    }
}

/// The fake server. Dropping it stops it.
pub struct FakeDav {
    port: u16,
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl FakeDav {
    /// Starts serving on a free local port, with its state under `root`.
    pub fn start(root: &Path) -> FakeDav {
        fs::create_dir_all(root).expect("create root");
        if !root.join("server.json").exists() {
            write_state(root, &json!({"collections": {}}));
        }
        let listener = listen();
        let port = listener.local_addr().expect("local addr").port();
        let stop = Arc::new(AtomicBool::new(false));
        let server = Server {
            root: root.to_path_buf(),
            stop: stop.clone(),
            inventories: Arc::default(),
            writing: Arc::default(),
            port,
        };
        let handle = thread::spawn(move || server.run(listener));
        FakeDav {
            port,
            stop,
            handle: Some(handle),
        }
    }

    /// The value for `[sync].url`.
    pub fn url(&self) -> String {
        format!("http://127.0.0.1:{}{HOME}", self.port)
    }
}

impl Drop for FakeDav {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect(("127.0.0.1", self.port));
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

struct Request {
    method: String,
    path: String,
    headers: HashMap<String, String>,
    body: String,
}

enum Reply {
    Response {
        status: u16,
        headers: Vec<(&'static str, String)>,
        body: Vec<u8>,
    },
    /// Close the connection without answering: a transport failure.
    Drop,
}

fn reply(status: u16, body: impl Into<Vec<u8>>) -> Reply {
    Reply::Response {
        status,
        headers: Vec::new(),
        body: body.into(),
    }
}

struct Resource {
    name: String,
    etag: String,
    body: String,
}

#[derive(Clone)]
struct Server {
    root: PathBuf,
    stop: Arc<AtomicBool>,
    /// Depth-1 listings of a collection since its last named property read: the `changed`
    /// fault alters the listing from the second one on.
    inventories: Arc<Mutex<HashMap<String, u32>>>,
    /// Held while a resource is changed: a sync sends several at once.
    writing: Arc<Mutex<()>>,
    port: u16,
}

impl Server {
    fn run(self, listener: TcpListener) {
        for stream in listener.incoming() {
            if self.stop.load(Ordering::SeqCst) {
                break;
            }
            let Ok(stream) = stream else { continue };
            // A request that hangs must not block the others.
            let mut server = self.clone();
            thread::spawn(move || server.serve(stream));
        }
    }

    /// The `gone_after_write` fault: stops listening before answering a write, so the write is
    /// applied and every later connection is refused. Closing the listener is not enough: a
    /// process another test is spawning holds a copy of it until it execs, and a connection
    /// made meanwhile is accepted and then reset. So this waits until one is refused.
    fn go_away(&self) {
        self.stop.store(true, Ordering::SeqCst);
        let until = std::time::Instant::now() + Duration::from_secs(5);
        // The first connection also wakes the accept loop, which then closes the listener.
        while !matches!(
            TcpStream::connect(("127.0.0.1", self.port)),
            Err(e) if e.kind() == std::io::ErrorKind::ConnectionRefused
        ) {
            assert!(
                std::time::Instant::now() < until,
                "the fake server's port still accepts connections"
            );
            thread::sleep(Duration::from_millis(5));
        }
    }

    fn serve(&mut self, mut stream: TcpStream) {
        let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
        let Some(request) = read_request(&mut stream) else {
            return;
        };
        let answer = self.handle(&request);
        let wrote = matches!(
            request.method.as_str(),
            "MKCALENDAR" | "PROPPATCH" | "DELETE"
        );
        if wrote && flag_get(&self.root, "gone_after_write").is_some() {
            self.go_away();
        }
        if let Reply::Response {
            status,
            headers,
            body,
        } = answer
        {
            let mut head = format!(
                "HTTP/1.1 {status} {}\r\nContent-Type: application/xml; charset=utf-8\r\n\
                 Content-Length: {}\r\nConnection: close\r\n",
                reason(status),
                body.len()
            );
            for (name, value) in headers {
                head.push_str(&format!("{name}: {value}\r\n"));
            }
            head.push_str("\r\n");
            let _ = stream.write_all(head.as_bytes());
            let _ = stream.write_all(&body);
        }
        // Otherwise the stream is dropped unanswered.
    }

    fn sleep(&self, seconds: f64) {
        let mut left = Duration::from_secs_f64(seconds);
        let step = Duration::from_millis(50);
        while !left.is_zero() && !self.stop.load(Ordering::SeqCst) {
            let now = left.min(step);
            thread::sleep(now);
            left -= now;
        }
    }

    /// The flag `lowercase_vtodo` makes every calendar report its component as `vtodo`.
    fn lower_case(&self) -> bool {
        flag_get(&self.root, "lowercase_vtodo").is_some()
    }

    /// The flags `row_without_resourcetype:<id>` and `bad_component_set:<id>` break one
    /// calendar's properties in every answer, as a faulty server might.
    fn tampered(&self, id: &str, props: String) -> String {
        let props = if flag_get(&self.root, &format!("row_without_resourcetype:{id}")).is_some() {
            props.replace(
                "<d:resourcetype><d:collection/><c:calendar/></d:resourcetype>",
                "",
            )
        } else {
            props
        };
        if flag_get(&self.root, &format!("bad_component_set:{id}")).is_some() {
            props.replace("<c:comp name=\"VTODO\"/>", "<c:comp/>")
        } else {
            props
        }
    }

    fn vevent_only(&self, id: &str) -> bool {
        flag_get(&self.root, &format!("vevent_only:{id}")).is_some()
    }

    fn hang_seconds(&self) -> f64 {
        flag_get(&self.root, "hang_seconds")
            .and_then(|v| v.parse().ok())
            .unwrap_or(10.0)
    }

    fn handle(&mut self, request: &Request) -> Reply {
        let root = self.root.clone();
        if request.headers.get("authorization").map(String::as_str) != Some(BASIC_ALICE) {
            return Reply::Response {
                status: 401,
                headers: vec![("WWW-Authenticate", "Basic realm=\"fake\"".to_string())],
                body: Vec::new(),
            };
        }
        log_call(&root, &request.method);
        let mut requests = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(root.join("requests.log"))
            .unwrap();
        // In one write: requests come in parallel.
        requests
            .write_all(format!("{} {}\n", request.method, request.path).as_bytes())
            .unwrap();
        if flag_get(&root, "read_only").is_some()
            && !matches!(request.method.as_str(), "PROPFIND" | "GET" | "REPORT")
        {
            return reply(403, "");
        }
        if flag_get(&root, "redirect").is_some() {
            return Reply::Response {
                status: 302,
                headers: vec![("Location", "http://127.0.0.1:1/".to_string())],
                body: Vec::new(),
            };
        }
        let mut answer = self.route(request);
        if flag_get(&root, "oversize").is_some()
            && let Reply::Response { body, .. } = &mut answer
            && body.len() < OVERSIZE
        {
            body.resize(OVERSIZE, b' ');
        }
        answer
    }

    fn route(&mut self, request: &Request) -> Reply {
        let path = request.path.split('?').next().unwrap_or("");
        let parts: Vec<&str> = path.split('/').filter(|p| !p.is_empty()).collect();
        let depth = request
            .headers
            .get("depth")
            .map(String::as_str)
            .unwrap_or("0");
        let method = request.method.as_str();
        match parts.as_slice() {
            ["dav", "alice"] if method == "PROPFIND" => {
                if depth == "1" {
                    self.home_listing()
                } else {
                    multistatus(&format!(
                        "<d:response><d:href>{HOME}</d:href>{}</d:response>",
                        propstat(
                            "200 OK",
                            &format!(
                                "<d:current-user-principal><d:href>{PRINCIPAL}</d:href>\
                                 </d:current-user-principal>{}",
                                // A second answer, as an ambiguous server might give.
                                if flag_get(&self.root, "two_principals").is_some() {
                                    "<d:current-user-principal><d:href>/dav/principals/bob/\
                                     </d:href></d:current-user-principal>"
                                } else {
                                    ""
                                }
                            )
                        )
                    ))
                }
            }
            ["dav", "principals", "alice"] if method == "PROPFIND" => multistatus(&format!(
                "<d:response><d:href>{PRINCIPAL}</d:href>{}</d:response>",
                propstat(
                    "200 OK",
                    &format!(
                        "<c:calendar-home-set><d:href>{}</d:href></c:calendar-home-set>",
                        escape(&flag_get(&self.root, "foreign_home").unwrap_or(HOME.to_string()))
                    )
                )
            )),
            ["dav", "alice", id] => self.collection(request, id, depth),
            ["dav", "alice", id, name] if method == "GET" => self.resource(request, id, name),
            ["dav", "alice", id, name] if method == "PUT" => self.put(request, id, name),
            ["dav", "alice", id, name] if method == "DELETE" => self.delete(request, id, name),
            _ => reply(404, ""),
        }
    }

    fn home_listing(&self) -> Reply {
        let state = read_state(&self.root);
        let home_rows = match flag_get(&self.root, "home_rows").as_deref() {
            Some("0") => 0,
            Some("2") => 2,
            _ => 1,
        };
        let mut rows = format!(
            "<d:response><d:href>{HOME}</d:href>{}</d:response>",
            propstat(
                "200 OK",
                if flag_get(&self.root, "home_is_calendar").is_some() {
                    "<d:resourcetype><d:collection/><c:calendar/></d:resourcetype>"
                } else {
                    "<d:resourcetype><d:collection/></d:resourcetype>"
                }
            )
        );
        rows = rows.repeat(home_rows);
        for (id, c) in state["collections"].as_object().into_iter().flatten() {
            rows.push_str(&format!(
                "<d:response><d:href>{HOME}{id}/</d:href>{}</d:response>",
                propstat(
                    if flag_get(&self.root, "home_row_failed").is_some() {
                        "403 Forbidden"
                    } else {
                        "200 OK"
                    },
                    &self.tampered(
                        id,
                        collection_props(c, self.vevent_only(id), self.lower_case())
                    )
                )
            ));
        }
        // A calendar the listing places on another origin, as a hostile or broken server
        // might: the flag holds that origin, such as `http://other.example.test`.
        if let Some(origin) = flag_get(&self.root, "foreign_list_origin") {
            rows.push_str(&format!(
                "<d:response><d:href>{}/dav/alice/elsewhere/</d:href>{}</d:response>",
                escape(&origin),
                propstat(
                    "200 OK",
                    &collection_props(
                        &json!({"name": "Elsewhere", "color": "#112233"}),
                        false,
                        false
                    )
                )
            ));
        }
        multistatus(&rows)
    }

    fn resources(&self, collection: &Value) -> Vec<Resource> {
        collection["resources"]
            .as_object()
            .into_iter()
            .flatten()
            .map(|(name, r)| Resource {
                name: name.clone(),
                etag: r["etag"].as_str().unwrap_or("\"v\"").to_string(),
                body: r["body"].as_str().unwrap_or("").to_string(),
            })
            .collect()
    }

    fn inventory_fault(&self) -> Option<String> {
        flag_get(&self.root, "inventory_fault")
            .or_else(|| flag_get(&self.root, "mutate_before_delete").map(|_| "extra".to_string()))
    }

    /// The etag a listing or GET reports for a resource under the current fault.
    fn etag_for(&self, fault: &Option<String>, etag: &str, inventories: u32) -> String {
        match fault.as_deref() {
            Some("etag-changed") => format!("{}-new\"", etag.trim_end_matches('"')),
            Some("weak") => format!("W/{etag}"),
            Some("changed") if inventories > 1 => "\"changed\"".to_string(),
            _ => etag.to_string(),
        }
    }

    fn collection(&mut self, request: &Request, id: &str, depth: &str) -> Reply {
        let root = self.root.clone();
        let mut state = read_state(&root);
        let exists = state["collections"].get(id).is_some();
        if request.method == "PROPFIND"
            && depth == "0"
            && flag_take(&root, "fail_propfind_once").is_some()
        {
            return reply(500, "");
        }
        if request.method == "PROPFIND"
            && depth == "0"
            && let Some(seconds) = flag_take(&root, "delay_propfind_once")
        {
            self.sleep(seconds.parse().unwrap_or(1.0));
        }
        match request.method.as_str() {
            "MKCALENDAR" => {
                if exists {
                    return reply(405, "");
                }
                let name = xml_text(&request.body, "displayname");
                let color = xml_text(&request.body, "calendar-color");
                state["collections"][id] = json!({"name": name, "color": color, "resources": {}});
                write_state(&root, &state);
                if flag_take(&root, "hang_after_create_once").is_some() {
                    self.sleep(self.hang_seconds());
                }
                reply(201, "")
            }
            _ if !exists => reply(404, ""),
            "DELETE" => {
                let refused = flag_take(&root, "delete_status_once")
                    .and_then(|value| value.parse::<u16>().ok());
                if flag_take(&root, "fail_delete_once").is_some() {
                    return Reply::Drop;
                }
                if flag_take(&root, "partial_delete_once").is_some() {
                    if let Some(resources) = state["collections"][id]["resources"].as_object_mut()
                        && let Some(first) = resources.keys().next().cloned()
                    {
                        resources.remove(&first);
                    }
                    write_state(&root, &state);
                    return refused.map_or(Reply::Drop, |status| reply(status, ""));
                }
                if let Some(status) = refused {
                    return reply(status, "");
                }
                state["collections"].as_object_mut().unwrap().remove(id);
                write_state(&root, &state);
                if flag_take(&root, "hang_after_delete_once").is_some() {
                    self.sleep(self.hang_seconds());
                }
                reply(204, "")
            }
            "PROPPATCH" => {
                if let Some(seconds) = flag_get(&root, "slow_write") {
                    self.sleep(seconds.parse().unwrap_or(1.0));
                }
                // `fail_after_writes`: the number of PROPPATCHes accepted before answering 403.
                let accepted = state["accepted_writes"].as_u64().unwrap_or(0);
                let limit =
                    flag_get(&root, "fail_after_writes").and_then(|v| v.parse::<u64>().ok());
                let fail = flag_get(&root, "fail_status").is_some()
                    || limit.is_some_and(|limit| accepted >= limit);
                if limit.is_some() && !fail {
                    state["accepted_writes"] = Value::from(accepted + 1);
                }
                let ignore = flag_get(&root, "ignore_write").is_some();
                let mut echoed = String::new();
                for (local, field, tag) in [
                    ("displayname", "name", "d:displayname"),
                    ("calendar-color", "color", "a:calendar-color"),
                    ("calendar-order", "order", "a:calendar-order"),
                ] {
                    if let Some(value) = xml_text(&request.body, local) {
                        echoed.push_str(&format!("<{tag}/>"));
                        if !ignore && !fail {
                            state["collections"][id][field] = Value::String(value);
                        }
                    }
                }
                write_state(&root, &state);
                let status = if fail { "403 Forbidden" } else { "200 OK" };
                multistatus(&format!(
                    "<d:response><d:href>{HOME}{id}/</d:href>{}</d:response>",
                    propstat(status, &echoed)
                ))
            }
            "REPORT" if request.body.contains("calendar-multiget") => {
                let mut rows = String::new();
                for resource in self.resources(&state["collections"][id]) {
                    let href = format!("{HOME}{id}/{}", resource.name);
                    if !request
                        .body
                        .contains(&format!("<href>{}</href>", escape(&href)))
                    {
                        continue;
                    }
                    let data = escape(&resource.body).replace('\r', "&#13;");
                    rows.push_str(&format!(
                        "<d:response><d:href>{}</d:href>{}</d:response>",
                        escape(&href),
                        propstat("200 OK", &format!("<d:getetag>{}</d:getetag><c:calendar-data>{data}</c:calendar-data>", escape(&resource.etag))),
                    ));
                }
                multistatus(&rows)
            }
            "PROPFIND" if depth == "1" => self.inventory(&state, id),
            "PROPFIND" => {
                let named = request.body.contains("displayname");
                if named {
                    self.inventories.lock().unwrap().remove(id);
                }
                let fault = self.inventory_fault();
                let mut collection = state["collections"][id].clone();
                if fault.as_deref() == Some("props-changed") {
                    collection["name"] = Value::String("Renamed".to_string());
                }
                let mut ok = propstat(
                    "200 OK",
                    &self.tampered(
                        id,
                        collection_props(&collection, self.vevent_only(id), self.lower_case()),
                    ),
                );
                if !request.body.contains("allprop") {
                    let mut absent = String::new();
                    if collection["name"].is_null() {
                        absent.push_str("<d:displayname/>");
                    }
                    if collection["color"].is_null() {
                        absent.push_str("<a:calendar-color/>");
                    }
                    // `omit_order`: an absent order is left out of the reply altogether, not
                    // reported as a 404.
                    if order_text(&collection["order"]).is_none()
                        && flag_get(&root, "omit_order").is_none()
                    {
                        absent.push_str("<a:calendar-order/>");
                    }
                    if !absent.is_empty() {
                        ok.push_str(&propstat("404 Not Found", &absent));
                    }
                }
                if fault.as_deref() == Some("properties") {
                    ok = ok.replace("200 OK", "403 Forbidden");
                }
                multistatus(&format!(
                    "<d:response><d:href>{HOME}{id}/</d:href>{ok}</d:response>"
                ))
            }
            _ => reply(405, ""),
        }
    }

    fn inventory(&mut self, state: &Value, id: &str) -> Reply {
        let count = {
            let mut all = self.inventories.lock().unwrap();
            let n = all.entry(id.to_string()).or_insert(0);
            *n += 1;
            *n
        };
        let fault = self.inventory_fault();
        let collection = &state["collections"][id];
        let mut resources = self.resources(collection);
        match fault.as_deref() {
            Some("extra") => resources.push(Resource {
                name: "added.ics".into(),
                etag: "\"added\"".into(),
                body: "added synthetic resource".into(),
            }),
            Some("partial") if !resources.is_empty() => {
                resources.remove(0);
            }
            _ => {}
        }
        let failed = fault.as_deref() == Some("failed");
        let status = if failed { "403 Forbidden" } else { "200 OK" };
        let base = format!("{HOME}{id}/");
        let mut rows = String::new();
        let mut collection_row = format!(
            "<d:response><d:href>{base}</d:href>{}",
            propstat(status, "<d:resourcetype><d:collection/></d:resourcetype>")
        );
        if fault.as_deref() == Some("collection-etag-absent") {
            collection_row.push_str(&propstat("404 Not Found", "<d:getetag/>"));
        }
        collection_row.push_str("</d:response>");
        rows.push_str(&collection_row);
        for r in &resources {
            let href = match fault.as_deref() {
                Some("foreign") => format!("https://elsewhere.example.org/{}", r.name),
                Some("nested") => format!("{base}nested/{}", r.name),
                _ => format!("{base}{}", r.name),
            };
            let mut props = "<d:resourcetype/>".to_string();
            if fault.as_deref() != Some("missing") {
                props.push_str(&format!(
                    "<d:getetag>{}</d:getetag>",
                    escape(&self.etag_for(&fault, &r.etag, count))
                ));
            }
            let row = format!(
                "<d:response><d:href>{}</d:href>{}</d:response>",
                escape(&href),
                propstat(status, &props)
            );
            rows.push_str(&row);
            if fault.as_deref() == Some("duplicate") {
                rows.push_str(&row);
            }
        }
        multistatus(&rows)
    }

    /// An import upload must be create-only. Tests of normal sync can opt into conditional updates.
    fn put(&mut self, request: &Request, id: &str, name: &str) -> Reply {
        let root = self.root.clone();
        let create = request.headers.get("if-none-match").map(String::as_str) == Some("*");
        let update = request
            .headers
            .get("if-match")
            .filter(|_| flag_get(&root, "sync_updates").is_some());
        if !create && update.is_none() {
            return reply(403, "");
        }
        let writing = Arc::clone(&self.writing);
        let guard = writing.lock().unwrap();
        let mut state = read_state(&root);
        if state["collections"].get(id).is_none() {
            return reply(404, "");
        }
        let limit = flag_get(&root, "hang_puts_after").and_then(|v| v.parse::<usize>().ok());
        if limit.is_some_and(|limit| self.resources(&state["collections"][id]).len() >= limit) {
            drop(guard);
            self.sleep(self.hang_seconds());
            return Reply::Drop;
        }
        let resource = state["collections"][id]["resources"].get(name);
        if (create && resource.is_some())
            || update.is_some_and(|etag| resource.and_then(|r| r["etag"].as_str()) != Some(etag))
        {
            return reply(412, "");
        }
        let mut body = request.body.clone();
        if flag_get(&root, "normalize_put").is_some() {
            body = body
                .split_inclusive('\n')
                .map(|line| {
                    if line.starts_with("PRODID:") {
                        let end = &line[line.trim_end_matches(['\r', '\n']).len()..];
                        format!("PRODID:-//testdav//EN{end}")
                    } else {
                        line.to_string()
                    }
                })
                .collect();
        }
        use std::hash::{DefaultHasher, Hash, Hasher};
        let mut hash = DefaultHasher::new();
        body.hash(&mut hash);
        let etag = format!("\"put-{:x}\"", hash.finish());
        state["collections"][id]["resources"][name] = json!({"etag": etag, "body": body});
        write_state(&root, &state);
        if flag_take(&root, "fail_put_once").is_some() {
            return reply(500, "");
        }
        Reply::Response {
            status: if create { 201 } else { 204 },
            headers: vec![("ETag", etag)],
            body: Vec::new(),
        }
    }

    fn delete(&mut self, request: &Request, id: &str, name: &str) -> Reply {
        let root = self.root.clone();
        if flag_get(&root, "sync_updates").is_none() {
            return reply(403, "");
        }
        let _guard = self.writing.lock().unwrap();
        let mut state = read_state(&root);
        let Some(resource) = state["collections"][id]["resources"].get(name) else {
            return reply(404, "");
        };
        let etag = resource["etag"].as_str();
        if request.headers.get("if-match").map(String::as_str) != etag {
            return reply(412, "");
        }
        let all = state["collections"][id]["resources"].as_object_mut();
        all.expect("it has a resource").remove(name);
        write_state(&root, &state);
        reply(204, "")
    }

    fn resource(&mut self, request: &Request, id: &str, name: &str) -> Reply {
        let state = read_state(&self.root);
        let Some(collection) = state["collections"].get(id) else {
            return reply(404, "");
        };
        let fault = self.inventory_fault();
        let mut resources = self.resources(collection);
        if fault.as_deref() == Some("extra") {
            resources.push(Resource {
                name: "added.ics".into(),
                etag: "\"added\"".into(),
                body: "added synthetic resource".into(),
            });
        }
        let Some(position) = resources.iter().position(|r| r.name == name) else {
            return reply(404, "");
        };
        let found = &resources[position];
        let inventories = self
            .inventories
            .lock()
            .unwrap()
            .get(id)
            .copied()
            .unwrap_or(0);
        let current = self.etag_for(&fault, &found.etag, inventories);
        if let Some(wanted) = request.headers.get("if-match")
            && *wanted != current
        {
            return reply(412, "");
        }
        let mut body = found.body.clone().into_bytes();
        if fault.as_deref() == Some("bytes-changed") && position == 0 {
            body.push(b'!');
        }
        let reported = if fault.as_deref() == Some("get-stale") {
            "\"changed\"".to_string()
        } else {
            current
        };
        Reply::Response {
            status: 200,
            headers: vec![("ETag", reported)],
            body,
        }
    }
}

// ---------------------------------------------------------------------------------------
// HTTP and XML helpers
// ---------------------------------------------------------------------------------------

fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        201 => "Created",
        204 => "No Content",
        207 => "Multi-Status",
        302 => "Found",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        412 => "Precondition Failed",
        500 => "Internal Server Error",
        501 => "Not Implemented",
        _ => "Status",
    }
}

fn read_request(stream: &mut TcpStream) -> Option<Request> {
    let mut data = Vec::new();
    let mut chunk = [0u8; 4096];
    let head_end = loop {
        if let Some(at) = data.windows(4).position(|w| w == b"\r\n\r\n") {
            break at;
        }
        let n = stream.read(&mut chunk).ok()?;
        if n == 0 {
            return None;
        }
        data.extend_from_slice(&chunk[..n]);
    };
    let head = String::from_utf8_lossy(&data[..head_end]).into_owned();
    let mut lines = head.split("\r\n");
    let mut first = lines.next()?.split(' ');
    let method = first.next()?.to_string();
    let path = first.next()?.to_string();
    let headers: HashMap<String, String> = lines
        .filter_map(|l| l.split_once(':'))
        .map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim().to_string()))
        .collect();
    let length: usize = headers
        .get("content-length")
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    let body_start = head_end + 4;
    while data.len() < body_start + length {
        let n = stream.read(&mut chunk).ok()?;
        if n == 0 {
            return None;
        }
        data.extend_from_slice(&chunk[..n]);
    }
    let body = String::from_utf8_lossy(&data[body_start..body_start + length]).into_owned();
    Some(Request {
        method,
        path,
        headers,
        body,
    })
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn unescape(text: &str) -> String {
    text.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

/// The text of the first element whose local name is `local`, whatever its prefix.
/// `Some("")` for an empty element; `None` when it does not occur.
fn xml_text(xml: &str, local: &str) -> Option<String> {
    let mut from = 0;
    while let Some(open) = xml[from..].find('<').map(|i| i + from) {
        let tag_end = xml[open..].find('>').map(|i| i + open)?;
        let tag = &xml[open + 1..tag_end];
        let name = tag
            .split(|c: char| c.is_whitespace() || c == '/')
            .next()
            .unwrap_or("");
        if !name.starts_with('/') && name.rsplit(':').next() == Some(local) {
            if tag.ends_with('/') {
                return Some(String::new());
            }
            let end = xml[tag_end + 1..].find('<').map(|i| i + tag_end + 1)?;
            return Some(unescape(&xml[tag_end + 1..end]));
        }
        from = tag_end + 1;
    }
    None
}

fn propstat(status: &str, props: &str) -> String {
    format!(
        "<d:propstat><d:prop>{props}</d:prop><d:status>HTTP/1.1 {status}</d:status></d:propstat>"
    )
}

fn multistatus(rows: &str) -> Reply {
    reply(
        207,
        format!(
            "<?xml version=\"1.0\" encoding=\"utf-8\"?><d:multistatus xmlns:d=\"DAV:\" \
             xmlns:c=\"urn:ietf:params:xml:ns:caldav\" \
             xmlns:a=\"http://apple.com/ns/ical/\">{rows}</d:multistatus>"
        ),
    )
}

/// The properties a collection has; absent ones are left out, never emitted empty.
fn collection_props(collection: &Value, vevent_only: bool, lower: bool) -> String {
    let mut props = String::new();
    if let Some(name) = collection["name"].as_str() {
        props.push_str(&format!("<d:displayname>{}</d:displayname>", escape(name)));
    }
    if let Some(color) = collection["color"].as_str() {
        props.push_str(&format!(
            "<a:calendar-color>{}</a:calendar-color>",
            escape(color)
        ));
    }
    if let Some(order) = order_text(&collection["order"]) {
        props.push_str(&format!(
            "<a:calendar-order>{}</a:calendar-order>",
            escape(&order)
        ));
    }
    let comp = match (vevent_only, lower) {
        (true, _) => "VEVENT",
        (false, true) => "vtodo",
        (false, false) => "VTODO",
    };
    props.push_str(&format!(
        "<d:resourcetype><d:collection/><c:calendar/></d:resourcetype>\
         <c:supported-calendar-component-set><c:comp name=\"{comp}\"/>\
         </c:supported-calendar-component-set>"
    ));
    props
}

#[cfg(test)]
mod port_tests {
    use super::*;

    /// A process spawned by another test holds a copy of the listener until it execs, which
    /// keeps the port open after the server closed its own.
    #[test]
    fn go_away_waits_for_every_copy_of_the_listener() {
        let root = tempfile::tempdir().unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let copy = listener.try_clone().unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = Server {
            root: root.path().to_path_buf(),
            stop: Arc::default(),
            inventories: Arc::default(),
            writing: Arc::default(),
            port,
        };
        let running = server.clone();
        let accepting = thread::spawn(move || running.run(listener));
        let holder = thread::spawn(move || {
            thread::sleep(Duration::from_millis(200));
            drop(copy);
        });
        server.go_away();
        let after = TcpStream::connect(("127.0.0.1", port)).map_err(|e| e.kind());
        holder.join().unwrap();
        accepting.join().unwrap();
        assert_eq!(after.err(), Some(std::io::ErrorKind::ConnectionRefused));
    }

    /// A client of a stopped server must not reach another test's server on the same port.
    #[test]
    fn a_stopped_servers_port_is_not_used_again() {
        let root = tempfile::tempdir().unwrap();
        let ports: std::collections::BTreeSet<u16> =
            (0..200).map(|_| FakeDav::start(root.path()).port).collect();
        assert_eq!(ports.len(), 200);
    }
}
