//! What the restore tests share: synthetic tasks, a backup of them and what a plan says.
#![allow(dead_code)]

use std::collections::BTreeMap;
use std::fs;

use chrono::{DateTime, TimeZone, Utc};
use twydo_core::backup::capture::capture;
use twydo_core::backup::restore::{Now, Plan, Selection, Source, State, commit, plan};
use twydo_core::backup::store::{Reason, Store};
use twydo_core::store::{Ctx, WriteError, Writer};

use super::own::OwnEnv;

pub fn now() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 12, 27, 6, 0, 0).unwrap()
}

/// `CREATED` differs between tasks: it is what recognises a moved one.
pub fn ics(uid: &str, title: &str, extra: &str) -> String {
    let n: u32 = uid.bytes().map(u32::from).sum::<u32>() % 60;
    format!(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Twydo//Test//EN\r\nBEGIN:VTODO\r\nUID:{uid}\r\n\
         DTSTAMP:20261201T080000Z\r\nCREATED:20261201T0800{n:02}Z\r\nSUMMARY:{title}\r\n{extra}END:VTODO\r\nEND:VCALENDAR\r\n"
    )
}

pub const CHILD: &str = "RELATED-TO:p\r\n";

pub fn env() -> OwnEnv {
    OwnEnv::from_files(&[
        ("home", "a", &ics("a", "Alpha", "")),
        (
            "home",
            "b",
            &ics("b", "Beta", "DUE;VALUE=DATE:20261230\r\n"),
        ),
        ("home", "p", &ics("p", "Parent", "")),
        ("home", "s1", &ics("s1", "First step", CHILD)),
        ("home", "s2", &ics("s2", "Second step", CHILD)),
        ("work", "w", &ics("w", "Work", "")),
    ])
}

pub fn writer(env: &OwnEnv) -> Writer {
    Writer::open(&env.cfg).unwrap()
}

/// Makes a backup of `env` as it is; its content as the planner takes it.
pub fn backup(env: &OwnEnv) -> Source {
    let w = writer(env);
    let draft = capture(&w.lock_waiting().unwrap(), Reason::Manual, now()).unwrap();
    let dir = env.vdir.with_file_name("store");
    let store = Store::open_read_only(&dir)
        .or_else(|_| Store::create(&dir))
        .unwrap();
    let m = store.publish(&draft).unwrap();
    Source::read(&store, &m.id).unwrap()
}

pub fn rm(env: &OwnEnv, names: &[&str]) {
    for n in names {
        fs::remove_file(env.vdir.join(format!("{n}.ics"))).unwrap();
    }
}

pub fn all() -> Selection {
    Selection {
        all: true,
        ..Selection::default()
    }
}

pub fn tasks(uids: &[&str]) -> Selection {
    Selection {
        tasks: uids.iter().map(|u| u.to_string()).collect(),
        ..Selection::default()
    }
}

pub fn planned(env: &OwnEnv, src: &Source, sel: &Selection) -> Plan {
    let current = Now::read(&env.vdir, &env.state).unwrap();
    plan(src, &current, sel, now(), env.cfg.tz()).unwrap()
}

pub fn restored(p: &Plan) -> Vec<&str> {
    p.preview
        .items
        .iter()
        .filter(|i| i.restore)
        .map(|i| i.uid.as_str())
        .collect()
}

pub fn state(p: &Plan, uid: &str) -> (State, String) {
    let i = p.preview.items.iter().find(|i| i.uid == uid).unwrap();
    (i.state, i.why.clone().unwrap_or_default())
}

pub fn run(env: &OwnEnv, p: &Plan) -> Result<String, WriteError> {
    let w = writer(env);
    let ctx = Ctx {
        now: now(),
        request: None,
        config: &env.cfg,
    };
    let locked = w.lock_waiting().unwrap();
    commit(&locked, p, &ctx)
}

pub fn files(env: &OwnEnv) -> BTreeMap<String, Vec<u8>> {
    Now::read(&env.vdir, &env.state).unwrap().files
}

pub fn sync_state(env: &OwnEnv, list: &str, state: &str, files: &[&str]) {
    fs::create_dir_all(env.state.join("sync")).unwrap();
    let files: Vec<String> = files.iter().map(|f| format!("{list}/{f}.ics")).collect();
    let status = serde_json::json!({
        "last_attempt": null, "last_success": null, "failures": 0, "next_attempt": null,
        "last_error": null, "collections": { list: { "state": state } }, "metasync_error": null,
    });
    fs::write(env.state.join("sync/status.json"), status.to_string()).unwrap();
    let manifest = serde_json::json!({ "lists": { list: files }, "held": [], "storage": "new" });
    fs::write(env.state.join("sync/manifest.json"), manifest.to_string()).unwrap();
}

pub const TWO_DUES: &str = "DUE;VALUE=DATE:20261230\r\nDUE;VALUE=DATE:20261231\r\n";
pub const DONE: &str = "STATUS:COMPLETED\r\nCOMPLETED:20261226T080000Z\r\n";

pub fn put(env: &OwnEnv, name: &str, text: impl AsRef<[u8]>) {
    fs::write(env.vdir.join(format!("{name}.ics")), text).unwrap();
}

pub fn changed(sel: Selection) -> Selection {
    Selection {
        changed: true,
        ..sel
    }
}

pub fn replacing(sel: Selection) -> Selection {
    Selection {
        replace_damaged: true,
        ..sel
    }
}

pub fn undo(env: &OwnEnv, id: &str) {
    let ctx = Ctx {
        now: now(),
        request: None,
        config: &env.cfg,
    };
    let w = writer(env);
    w.lock_waiting().unwrap().revert(id, &ctx).unwrap();
}
