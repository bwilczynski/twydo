mod common;

use common::{Fixture, TestDaemon, empty, err_data, kind};
use twydo_daemon::protocol::events::{Cause, Event, EventEnvelope};
use twydo_daemon::protocol::methods::{DaemonInfo, HelloParams, HelloResult, Instance, OpState};
use twydo_daemon::protocol::rpc::{ErrorKind, LineError, MAX_LINE, RpcError, read_line};
use twydo_daemon::protocol::views::SettingsGetResult;

#[test]
fn refusal_carries_a_stable_kind() {
    let e = RpcError::refused(
        ErrorKind::Stale,
        "\"X\" changed on disk; reload and try again",
    );
    let v = serde_json::to_value(&e).unwrap();
    assert_eq!(v["code"], -32000);
    assert_eq!(v["data"]["kind"], "stale");
}

#[test]
fn events_serialize_as_in_the_spec() {
    let e = EventEnvelope {
        seq: 120,
        event: Event::DataChanged {
            revision: 43,
            cause: Cause::Sync,
            uids: vec!["a".into()],
        },
    };
    assert_eq!(
        serde_json::to_value(&e).unwrap(),
        serde_json::json!({"seq":120,"type":"data.changed","revision":43,"cause":"sync","uids":["a"]})
    );
    let back: EventEnvelope = serde_json::from_value(serde_json::to_value(&e).unwrap()).unwrap();
    assert_eq!(back, e);
}

#[test]
fn op_state_is_tagged_by_state() {
    let s = OpState::Applied { op_id: "o1".into() };
    assert_eq!(
        serde_json::to_value(&s).unwrap(),
        serde_json::json!({"state":"applied","op_id":"o1"})
    );
    let p: OpState = serde_json::from_str(r#"{"state":"pending"}"#).unwrap();
    assert_eq!(p, OpState::Pending);
}

#[test]
fn instance_is_hashable() {
    let a = Instance {
        config: "/c".into(),
        vdir: None,
    };
    let set: std::collections::HashSet<_> = [a.clone(), a].into();
    assert_eq!(set.len(), 1);
}

#[test]
fn read_line_refuses_an_oversized_line_without_buffering_it() {
    let big = vec![b'x'; MAX_LINE + 1];
    let mut r = std::io::BufReader::new(std::io::Cursor::new(big));
    assert!(matches!(read_line(&mut r), Err(LineError::TooLong)));
}

#[test]
fn read_line_splits_pipelined_messages() {
    let mut r = std::io::BufReader::new(&b"{\"a\":1}\n{\"b\":2}\n"[..]);
    assert_eq!(read_line(&mut r).unwrap().as_deref(), Some("{\"a\":1}"));
    assert_eq!(read_line(&mut r).unwrap().as_deref(), Some("{\"b\":2}"));
    assert_eq!(read_line(&mut r).unwrap(), None);
}

#[test]
fn read_line_strips_cr_and_returns_a_final_unterminated_line() {
    let mut r = std::io::BufReader::new(&b"a\r\nb"[..]);
    assert_eq!(read_line(&mut r).unwrap().as_deref(), Some("a"));
    assert_eq!(read_line(&mut r).unwrap().as_deref(), Some("b"));
    assert_eq!(read_line(&mut r).unwrap(), None);
}

#[test]
fn read_line_rejects_invalid_utf8() {
    let mut r = std::io::BufReader::new(&b"\xff\xfe\n"[..]);
    assert!(matches!(read_line(&mut r), Err(LineError::InvalidUtf8)));
}

#[test]
fn the_daemon_refuses_an_older_generation_and_speaks_its_own() {
    let fx = Fixture::new(&[("inbox", "a", "Alpha", None)]);
    let td = TestDaemon::start(&fx);
    let params = HelloParams {
        protocol: 7,
        ..td.hello_params()
    };
    let err = td
        .raw()
        .call::<_, HelloResult>("hello", params)
        .unwrap_err();
    assert_eq!(kind(&err), ErrorKind::Protocol);
    assert_eq!(err_data(&err).protocol, Some(8));
    let hello: HelloResult = td.raw().call("hello", td.hello_params()).unwrap();
    assert_eq!(hello.protocol, 8);
    let c = td.client();
    let info: DaemonInfo = c.call("daemon.info", empty()).unwrap();
    assert_eq!(info.protocol, 8);
    let settings: SettingsGetResult = c.call("settings.get", empty()).unwrap();
    assert_eq!(settings.protocol, 8);
}
