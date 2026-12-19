mod common;

#[cfg(unix)]
use common::lists::{count, offline};
use std::fs;
use twydo_core::config::{Config, SyncConfig};
use twydo_core::lists::{ListRequest, ListService};
#[cfg(unix)]
use twydo_testdav::flag;

/// The embedded matrix with the user's best-effort acceptance removed.
fn setup() -> (tempfile::TempDir, Config) {
    let d = tempfile::tempdir().unwrap();
    let mut cfg = Config::with_vdir(d.path().join("vdir"));
    cfg.state_dir = Some(d.path().join("state"));
    cfg.sync = Some(SyncConfig::default());
    fs::create_dir_all(cfg.vdir.join("synthetic")).unwrap();
    fs::write(cfg.vdir.join("synthetic/displayname"), "Before").unwrap();
    fs::write(cfg.vdir.join("synthetic/color"), "#3289D2").unwrap();
    (d, cfg)
}

#[test]
fn invalid_or_blank_list_input_never_starts_a_remote_operation() {
    let (_d, cfg) = setup();
    let mut service = ListService::open(&cfg, None).unwrap();
    for (id, name) in [("../other", "Name"), ("safe", "  "), ("safe", "bad\nname")] {
        let message = service
            .execute(ListRequest::Create {
                id: id.into(),
                name: name.into(),
                color: (50, 137, 210),
            })
            .unwrap_err()
            .to_string();
        assert!(
            !message.contains("not verified"),
            "input must be checked before capability: {message}"
        );
    }
    assert!(!cfg.state_dir().exists());
}

#[cfg(unix)]
fn create() -> ListRequest {
    ListRequest::Create {
        id: "new-id".into(),
        name: "Synthetic list".into(),
        color: (50, 137, 210),
    }
}

#[cfg(unix)]
#[test]
fn actual_service_creates_edits_and_confirms_local_discovery() {
    let (_d, _server, cfg) = offline();
    let mut service = ListService::open(&cfg, None).unwrap();
    service.execute(create()).unwrap();
    assert_eq!(service.state("new-id").unwrap().name, "Synthetic list");
    fs::write(cfg.vdir.join("new-id/held.ics"), "held task bytes").unwrap();
    let expected = service.state("new-id").unwrap();
    service
        .execute(ListRequest::Edit {
            id: "new-id".into(),
            name: "Renamed".into(),
            color: expected.color,
            expected,
        })
        .unwrap();
    assert_eq!(service.state("new-id").unwrap().name, "Renamed");
    assert_eq!(
        fs::read_to_string(cfg.vdir.join("new-id/held.ics")).unwrap(),
        "held task bytes"
    );
    let state = twydo_core::store::bind_vdir_state(&cfg.state_dir(), &cfg.vdir).unwrap();
    assert!(!state.join("lists/active").exists());
}

#[cfg(unix)]
#[test]
fn embedded_matrix_renames_and_recolors_in_verified_mode() {
    let (d, _server, cfg) = offline();

    let mut service = ListService::open(&cfg, None).unwrap();
    service.execute(create()).unwrap();
    fs::write(cfg.vdir.join("new-id/held.ics"), "held task bytes").unwrap();
    let expected = service.state("new-id").unwrap();
    service
        .execute(ListRequest::Edit {
            id: "new-id".into(),
            name: "Renamed".into(),
            color: Some((1, 2, 3)),
            expected,
        })
        .unwrap();
    let state = service.state("new-id").unwrap();
    assert_eq!(state.name, "Renamed");
    assert_eq!(state.color, Some((1, 2, 3)));
    assert_eq!(
        fs::read_to_string(cfg.vdir.join("new-id/held.ics")).unwrap(),
        "held task bytes"
    );
    assert_eq!(count(d.path(), "PROPPATCH"), 1);
}

#[cfg(unix)]
#[test]
fn failed_local_discovery_reconciles_without_recreating_a_remote_list() {
    let (d, _server, cfg) = offline();
    flag(d.path(), "fail_refresh_once");
    let mut service = ListService::open(&cfg, None).unwrap();
    assert!(service.execute(create()).is_err());
    let state = twydo_core::store::bind_vdir_state(&cfg.state_dir(), &cfg.vdir).unwrap();
    let id = fs::read_to_string(state.join("lists/active")).unwrap();
    service.reconcile(id.trim()).unwrap();
    assert!(!state.join("lists/active").exists());
    assert_eq!(count(d.path(), "MKCALENDAR"), 1);
}

#[cfg(unix)]
#[test]
fn failed_edit_can_adopt_server_values_without_reissuing_the_edit() {
    let (d, _server, cfg) = offline();
    let mut service = ListService::open(&cfg, None).unwrap();
    service.execute(create()).unwrap();
    flag(d.path(), "ignore_write");
    let expected = service.state("new-id").unwrap();
    assert!(
        service
            .execute(ListRequest::Edit {
                id: "new-id".into(),
                name: "Unapplied rename".into(),
                color: expected.color,
                expected
            })
            .is_err()
    );
    let state = twydo_core::store::bind_vdir_state(&cfg.state_dir(), &cfg.vdir).unwrap();
    let id = fs::read_to_string(state.join("lists/active")).unwrap();
    assert!(service.reconcile(id.trim()).is_err());
    service.keep_server(id.trim()).unwrap();
    assert_eq!(service.state("new-id").unwrap().name, "Synthetic list");
    assert_eq!(count(d.path(), "PROPPATCH"), 1);
    assert!(!state.join("lists/active").exists());
}

#[cfg(unix)]
#[test]
fn timeout_after_remote_creation_is_reconciled_without_another_create() {
    let (d, _server, mut cfg) = offline();
    cfg.sync.as_mut().unwrap().timeout_secs = 1;
    flag(d.path(), "hang_after_create_once");
    let mut service = ListService::open(&cfg, None).unwrap();
    assert!(service.execute(create()).is_err());
    // The timed-out operation let go of both locks.
    let held = common::lists::locks(&cfg);
    assert!(!held.run_held && !held.vdir_exclusive_refused && held.shared_allowed);
    let state = twydo_core::store::bind_vdir_state(&cfg.state_dir(), &cfg.vdir).unwrap();
    let id = fs::read_to_string(state.join("lists/active")).unwrap();
    let record = twydo_core::lists::operation::read(&state, id.trim()).unwrap();
    assert_eq!(record.phase, twydo_core::lists::operation::Phase::Uncertain);
    service.reconcile(id.trim()).unwrap();
    assert_eq!(count(d.path(), "MKCALENDAR"), 1);
    assert!(!state.join("lists/active").exists());
}

#[cfg(unix)]
#[test]
fn interrupted_metadata_temps_reconcile_without_recreating_the_collection() {
    use twydo_core::lists::operation::{self, Phase};
    for (key, partial) in [
        ("displayname", ""),
        ("displayname", "Synt"),
        ("color", "#3289D2"),
    ] {
        let (d, _server, cfg) = offline();
        flag(d.path(), "fail_refresh_once");
        let mut service = ListService::open(&cfg, None).unwrap();
        assert!(service.execute(create()).is_err());
        let state = twydo_core::store::bind_vdir_state(&cfg.state_dir(), &cfg.vdir).unwrap();
        let mut record = operation::active(&cfg).unwrap().unwrap();
        record.phase = Phase::RemoteConfirmed;
        operation::save(&state, &record).unwrap();
        let dir = cfg.vdir.join("new-id");
        fs::remove_file(dir.join(key)).unwrap();
        if key == "displayname" {
            // displayname is written first; color does not exist at this crash point.
            fs::remove_file(dir.join("color")).unwrap();
        }
        // A similar filename alone is insufficient; invalid scratch bytes must
        // still be refused by the engine before it reads the remote target.
        let temp = dir.join(format!(".{key}.tdo-tmp"));
        fs::write(&temp, "unrelated bytes").unwrap();
        let server_before = fs::read(d.path().join("server.json")).unwrap();
        assert!(service.reconcile(&record.id).is_err());
        assert_eq!(
            fs::read(d.path().join("server.json")).unwrap(),
            server_before
        );
        assert_eq!(fs::read_to_string(&temp).unwrap(), "unrelated bytes");
        fs::write(dir.join(format!(".{key}.tdo-tmp")), partial).unwrap();
        service.reconcile(&record.id).unwrap();
        assert!(operation::active(&cfg).unwrap().is_none());
        assert_eq!(service.state("new-id").unwrap().name, "Synthetic list");
        assert_eq!(service.state("new-id").unwrap().color, Some((50, 137, 210)));
        assert!(!dir.join(format!(".{key}.tdo-tmp")).exists());
        assert_eq!(count(d.path(), "MKCALENDAR"), 1);
    }
}

#[cfg(unix)]
#[test]
fn reconciliation_refuses_changed_connection_before_reading_the_old_target() {
    let (d, _server, cfg) = offline();
    flag(d.path(), "fail_refresh_once");
    let mut service = ListService::open(&cfg, None).unwrap();
    assert!(service.execute(create()).is_err());
    let before = fs::read(d.path().join("server.json")).unwrap();
    let calls = twydo_testdav::calls(d.path());
    let mut changed = cfg.clone();
    changed
        .sync
        .as_mut()
        .unwrap()
        .url
        .push_str("another-account/");
    let mut service = ListService::open(&changed, None).unwrap();
    let state = twydo_core::store::bind_vdir_state(&cfg.state_dir(), &cfg.vdir).unwrap();
    let id = fs::read_to_string(state.join("lists/active")).unwrap();
    assert!(service.reconcile(id.trim()).is_err());
    assert_eq!(fs::read(d.path().join("server.json")).unwrap(), before);
    assert_eq!(twydo_testdav::calls(d.path()), calls);
    assert!(state.join("lists/active").exists());
}

#[cfg(unix)]
#[test]
fn changed_saved_state_binding_refuses_create_preview_and_reconciliation() {
    for action in ["create", "preview", "reconcile"] {
        let (d, _server, cfg) = offline();
        ListService::open(&cfg, None)
            .unwrap()
            .execute(create())
            .unwrap();
        let operation = if action == "reconcile" {
            let mut request = twydo_core::lists::call::RemoteRequest::new(&cfg, "edit").unwrap();
            request.collection = Some("new-id".into());
            request.name = Some("After".into());
            request.expected = Some(serde_json::json!({"name":"Synthetic list","color":"#379417"}));
            Some(
                twydo_core::lists::operation::prepare(&cfg, request, chrono::Utc::now())
                    .unwrap()
                    .id,
            )
        } else {
            None
        };
        let path = d.path().join("config.toml");
        fs::write(&path,format!("vdir = {:?}\nstate_dir = {:?}\n[storage]\nformat = \"new\"\n[sync]\nurl = \"https://dav.example.test/alice/\"\nusername = \"alice\"\npassword_command = [\"true\"]\n",cfg.vdir.to_str().unwrap(),d.path().join("other-state").to_str().unwrap())).unwrap();
        let before = fs::read(d.path().join("server.json")).unwrap();
        let mut service = ListService::open(&cfg, Some(&path)).unwrap();
        let message = match action {
            "create" => service
                .execute(ListRequest::Create {
                    id: "second-id".into(),
                    name: "Second".into(),
                    color: (1, 2, 3),
                })
                .unwrap_err()
                .to_string(),
            "preview" => service.preview_delete("new-id").unwrap_err().to_string(),
            _ => service
                .reconcile(operation.as_deref().unwrap())
                .unwrap_err()
                .to_string(),
        };
        assert!(
            message.contains("configuration changed"),
            "{action}: {message}"
        );
        assert_eq!(fs::read(d.path().join("server.json")).unwrap(), before);
        assert!(!d.path().join("other-state").exists());
        if action == "reconcile" {
            assert!(
                twydo_core::lists::operation::active(&cfg)
                    .unwrap()
                    .is_some()
            );
        }
    }
}

#[cfg(unix)]
#[test]
fn explicit_collection_save_respects_but_does_not_depend_on_automatic_sync_switch() {
    let (_d, _server, cfg) = offline();
    twydo_core::sync::switch::set(&cfg, true).unwrap();
    ListService::open(&cfg, None)
        .unwrap()
        .execute(create())
        .unwrap();
    assert!(twydo_core::sync::switch::is_off(&cfg).unwrap());
    let state = twydo_core::store::bind_vdir_state(&cfg.state_dir(), &cfg.vdir).unwrap();
    assert!(!state.join("sync/requested").exists());
    assert!(
        twydo_core::store::journal::Journal::open(&state)
            .unwrap()
            .pending()
            .unwrap()
            .is_empty()
    );
}

#[test]
fn missing_pair_never_prepares_a_remote_change() {
    let (_d, mut cfg) = setup();
    cfg.sync = None;
    let mut service = ListService::open(&cfg, None).unwrap();
    let message = service
        .execute(ListRequest::Create {
            id: "new".into(),
            name: "New".into(),
            color: (1, 2, 3),
        })
        .unwrap_err()
        .to_string();
    assert!(message.contains("pair"));
    assert!(!cfg.state_dir().exists());
}

#[cfg(unix)]
mod reorder {
    use super::*;
    use twydo_core::lists::{ListResult, ListState};
    use twydo_testdav::{add_collection, collections, flag_value, set_order};

    const COLOR: &str = "#3289D2";

    fn ids(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    /// A list present on the server and locally, with an optional order on both.
    fn seed(root: &std::path::Path, cfg: &Config, id: &str, order: Option<i64>) {
        add_collection(root, id, &format!("List {id}"), COLOR);
        let dir = cfg.vdir.join(id);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("displayname"), format!("List {id}")).unwrap();
        fs::write(dir.join("color"), COLOR).unwrap();
        if let Some(order) = order {
            set_order(root, id, &order.to_string());
            fs::write(dir.join("order"), order.to_string()).unwrap();
        }
    }

    fn states(service: &ListService, ids: &[&str]) -> Vec<ListState> {
        ids.iter().map(|id| service.state(id).unwrap()).collect()
    }

    /// Lists a, b, c at 1024/2048/3072 plus three that must never be touched.
    fn numbered() -> (tempfile::TempDir, twydo_testdav::FakeDav, Config) {
        let (d, server, mut cfg) = offline();
        // The three extra lists sit outside the heading of a, b and c: two are hidden or
        // archived, one is in a group of its own.
        let pref = |hidden, archived| twydo_core::config::ListPrefs {
            hidden,
            archived,
            ..Default::default()
        };
        cfg.lists.insert("hidden".into(), pref(true, false));
        cfg.lists.insert("archived".into(), pref(false, true));
        cfg.groups = vec![twydo_core::config::Group {
            name: "Other".into(),
            lists: vec!["other".into()],
        }];
        for (id, order) in [("a", 1024), ("b", 2048), ("c", 3072)] {
            seed(d.path(), &cfg, id, Some(order));
        }
        for (id, order) in [("hidden", 10), ("archived", 20), ("other", 30)] {
            seed(d.path(), &cfg, id, Some(order));
        }
        (d, server, cfg)
    }

    fn untouched(root: &std::path::Path, cfg: &Config) {
        let server = collections(root);
        for (id, order) in [("hidden", 10), ("archived", 20), ("other", 30)] {
            assert_eq!(server[id].2.as_deref(), Some(order.to_string().as_str()));
            assert_eq!(
                fs::read_to_string(cfg.vdir.join(id).join("order")).unwrap(),
                order.to_string()
            );
        }
    }

    #[test]
    fn reorder_writes_only_planned_lists() {
        let (d, _server, cfg) = numbered();
        let mut service = ListService::open(&cfg, None).unwrap();
        let expected = states(&service, &["a", "b", "c"]);
        let result = service
            .reorder(
                ids(&["a", "b", "c"]),
                ids(&["a", "c", "b"]),
                "c".into(),
                expected,
            )
            .unwrap();
        let ListResult::Reordered { written, states } = result else {
            panic!("not reordered");
        };
        assert_eq!(written, 1);
        assert_eq!(
            states.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(),
            ["a", "c", "b"]
        );
        assert_eq!(count(d.path(), "PROPPATCH"), 1);
        let server = collections(d.path());
        assert_eq!(server["c"].2.as_deref(), Some("1536"));
        assert_eq!(server["a"].2.as_deref(), Some("1024"));
        assert_eq!(server["b"].2.as_deref(), Some("2048"));
        assert_eq!(server["c"].0.as_deref(), Some("List c"));
        assert_eq!(server["c"].1.as_deref(), Some(COLOR));
        assert_eq!(service.state("c").unwrap().order, Some(1536));
        untouched(d.path(), &cfg);
    }

    #[test]
    fn first_reorder_numbers_every_list() {
        let (d, _server, cfg) = offline();
        for id in ["a", "b", "c"] {
            seed(d.path(), &cfg, id, None);
        }
        let mut service = ListService::open(&cfg, None).unwrap();
        let expected = states(&service, &["a", "b", "c"]);
        let ListResult::Reordered { written, states } = service
            .reorder(
                ids(&["a", "b", "c"]),
                ids(&["c", "a", "b"]),
                "c".into(),
                expected,
            )
            .unwrap()
        else {
            panic!("not reordered");
        };
        assert_eq!(written, 3);
        assert_eq!(
            states.iter().map(|s| s.order).collect::<Vec<_>>(),
            [Some(1024), Some(2048), Some(3072)]
        );
        assert_eq!(count(d.path(), "PROPPATCH"), 3);
    }

    fn refused(service: &mut ListService, expected: Vec<ListState>) -> String {
        service
            .reorder(
                ids(&["a", "b", "c"]),
                ids(&["a", "c", "b"]),
                "c".into(),
                expected,
            )
            .unwrap_err()
            .to_string()
    }

    #[test]
    fn reorder_refuses_a_changed_list_before_writing() {
        let (d, _server, cfg) = numbered();
        let mut service = ListService::open(&cfg, None).unwrap();
        let mut expected = states(&service, &["a", "b", "c"]);
        expected[1].name = "Stale".into();
        assert_eq!(
            refused(&mut service, expected),
            "list changed; reload and try again"
        );
        assert_eq!(count(d.path(), "PROPPATCH"), 0);
    }

    #[test]
    fn reorder_refuses_an_order_change_it_did_not_see() {
        let (d, _server, cfg) = numbered();
        let mut service = ListService::open(&cfg, None).unwrap();
        let mut expected = states(&service, &["a", "b", "c"]);
        expected[0].order = Some(5);
        assert_eq!(
            refused(&mut service, expected),
            "list changed; reload and try again"
        );
        assert_eq!(count(d.path(), "PROPPATCH"), 0);
    }

    #[test]
    fn reorder_refuses_mismatched_ids_or_multi_moves() {
        let (d, _server, cfg) = numbered();
        let mut service = ListService::open(&cfg, None).unwrap();
        let all = states(&service, &["a", "b", "c"]);
        let current = ids(&["a", "b", "c"]);
        let mut missing = all.clone();
        missing.pop();
        let mut duplicate = all.clone();
        duplicate[2] = duplicate[1].clone();
        let cases = [
            (current.clone(), ids(&["a", "c", "b"]), "c", missing),
            (current.clone(), ids(&["a", "c", "b"]), "c", duplicate),
            (current.clone(), ids(&["a", "c", "b"]), "zzz", all.clone()),
            (current.clone(), ids(&["c", "b", "a"]), "c", all.clone()),
            (current.clone(), ids(&["a", "c"]), "c", all.clone()),
        ];
        for (current, new, moved, expected) in cases {
            assert!(
                service
                    .reorder(current, new.clone(), moved.into(), expected)
                    .is_err(),
                "{new:?} {moved}"
            );
        }
        assert_eq!(count(d.path(), "PROPPATCH"), 0);
    }

    #[test]
    fn partial_reorder_reports_progress() {
        let (d, _server, cfg) = offline();
        for id in ["a", "b", "c"] {
            seed(d.path(), &cfg, id, None);
        }
        flag_value(d.path(), "fail_after_writes", "1");
        let mut service = ListService::open(&cfg, None).unwrap();
        let expected = states(&service, &["a", "b", "c"]);
        let message = service
            .reorder(
                ids(&["a", "b", "c"]),
                ids(&["c", "a", "b"]),
                "c".into(),
                expected,
            )
            .unwrap_err()
            .to_string();
        assert!(
            message.starts_with("saved 1 of 3 list positions:"),
            "{message}"
        );
        let server = collections(d.path());
        assert_eq!(server["c"].2.as_deref(), Some("1024"));
        assert_eq!(server["a"].2, None);
        assert_eq!(
            fs::read_to_string(cfg.vdir.join("c/order")).unwrap(),
            "1024"
        );
        assert!(!cfg.vdir.join("a/order").exists());
        assert!(!cfg.vdir.join("b/order").exists());
        // Only two operations were started: the third list was never attempted.
        assert_eq!(count(d.path(), "PROPPATCH"), 2);
    }

    #[test]
    fn unchanged_reorder_writes_nothing() {
        let (d, _server, cfg) = numbered();
        let records = || {
            let state = twydo_core::store::bind_vdir_state(&cfg.state_dir(), &cfg.vdir);
            state
                .ok()
                .and_then(|s| fs::read_dir(s.join("lists/operations")).ok())
                .map(|dir| dir.count())
                .unwrap_or(0)
        };
        let before = (records(), twydo_testdav::calls(d.path()));
        let mut service = ListService::open(&cfg, None).unwrap();
        let expected = states(&service, &["a", "b", "c"]);
        let result = service
            .reorder(
                ids(&["a", "b", "c"]),
                ids(&["a", "b", "c"]),
                "b".into(),
                expected,
            )
            .unwrap();
        assert!(matches!(result, ListResult::Reordered { written: 0, .. }));
        assert_eq!(count(d.path(), "PROPPATCH"), 0);
        let state = twydo_core::store::bind_vdir_state(&cfg.state_dir(), &cfg.vdir);
        assert!(state.is_err() || !state.unwrap().join("lists/active").exists());
        // No operation record was made, and the server saw nothing.
        assert_eq!((records(), twydo_testdav::calls(d.path())), before);
    }

    #[test]
    fn a_list_deleted_since_the_client_looked_is_a_stale_refusal() {
        let (d, _server, cfg) = numbered();
        let mut service = ListService::open(&cfg, None).unwrap();
        let expected = states(&service, &["a", "b", "c"]);
        fs::remove_dir_all(cfg.vdir.join("b")).unwrap();
        assert_eq!(
            refused(&mut service, expected),
            "list changed; reload and try again"
        );
        assert_eq!(count(d.path(), "PROPPATCH"), 0);
    }

    /// A configuration file for `cfg`'s binding, with `extra` after it. Tests that want a
    /// different `[sync]` pass their own table in `extra` and `sync = false`.
    fn write_config(d: &std::path::Path, cfg: &Config, extra: &str) -> std::path::PathBuf {
        let path = d.join("config.toml");
        let sync = cfg.sync.as_ref().unwrap();
        let table = if extra.contains("[sync]") {
            String::new()
        } else {
            format!(
                "[sync]\nurl = {:?}\nusername = {:?}\npassword_command = {:?}\ncommand = {:?}\n\
                 timeout_secs = {}\n",
                sync.url, sync.username, sync.password_command, sync.command, sync.timeout_secs
            )
        };
        fs::write(
            &path,
            format!(
                "vdir = {:?}\nstate_dir = {:?}\n[storage]\nformat = \"new\"\n{table}{extra}",
                cfg.vdir,
                cfg.state_dir()
            ),
        )
        .unwrap();
        path
    }

    #[test]
    fn the_heading_is_read_fresh_from_disk() {
        let (d, _server, cfg) = numbered();
        let path = write_config(d.path(), &cfg, "");
        let service = ListService::open(&cfg, Some(&path)).unwrap();
        let heading = |id: &str| service.current_heading(id).unwrap();
        let all = heading("a").unwrap();
        assert!(
            ["a", "b", "c"]
                .iter()
                .all(|id| all.contains(&id.to_string()))
        );
        // The configuration changes after the service was opened: a member is hidden.
        write_config(d.path(), &cfg, "[lists.b]\nhidden = true\n");
        let hidden = heading("a").unwrap();
        assert!(!hidden.contains(&"b".to_string()), "{hidden:?}");
        assert_eq!(heading("b"), None);
        // A group moves one list out of the "Lists" heading.
        write_config(
            d.path(),
            &cfg,
            "[[groups]]\nname = \"G\"\nlists = [\"c\"]\n",
        );
        assert_eq!(heading("c").unwrap(), ["c"]);
        assert!(!heading("a").unwrap().contains(&"c".to_string()));
        // A list directory that appeared on disk is a member at once.
        write_config(d.path(), &cfg, "");
        fs::create_dir_all(cfg.vdir.join("fresh")).unwrap();
        assert!(heading("a").unwrap().contains(&"fresh".to_string()));
    }

    #[test]
    fn a_changed_binding_refuses_the_save_before_any_write() {
        let (d, _server, cfg) = offline();
        for id in ["a", "b", "c"] {
            seed(d.path(), &cfg, id, None);
        }
        let sync = "[sync]\nurl = \"https://other.example.test/\"\nusername = \"bob\"\n\
                    password_command = [\"true\"]\n";
        let path = write_config(d.path(), &cfg, sync);
        let mut service = ListService::open(&cfg, Some(&path)).unwrap();
        let expected = states(&service, &["a", "b", "c"]);
        let message = refused(&mut service, expected);
        assert!(
            message.starts_with("list configuration changed"),
            "{message}"
        );
        assert_eq!(count(d.path(), "PROPPATCH"), 0);
    }

    fn status_of(cfg: &Config, id: &str) -> serde_json::Value {
        let state = twydo_core::store::bind_vdir_state(&cfg.state_dir(), &cfg.vdir).unwrap();
        let path = state
            .join("vdirsyncer/status/twydo")
            .join(format!("{id}.metadata"));
        serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
    }

    fn rename(service: &mut ListService, id: &str, name: &str) {
        let expected = service.state(id).unwrap();
        service
            .execute(ListRequest::Edit {
                id: id.into(),
                name: name.into(),
                color: expected.color,
                expected,
            })
            .unwrap();
    }

    #[test]
    fn a_reorder_sets_the_metadata_baseline() {
        let (_d, _server, cfg) = numbered();
        let mut service = ListService::open(&cfg, None).unwrap();
        let expected = states(&service, &["a", "b", "c"]);
        service
            .reorder(
                ids(&["a", "b", "c"]),
                ids(&["a", "c", "b"]),
                "c".into(),
                expected,
            )
            .unwrap();
        let status = status_of(&cfg, "c");
        assert_eq!(status["order"], "1536");
        assert_eq!(status["displayname"], "List c");
        assert_eq!(status["color"], COLOR);
        // The lists the plan did not write got no baseline from this save.
        let state = twydo_core::store::bind_vdir_state(&cfg.state_dir(), &cfg.vdir).unwrap();
        assert!(!state.join("vdirsyncer/status/twydo/a.metadata").exists());
    }

    #[test]
    fn the_server_text_of_an_order_survives_a_rename() {
        for (text, kept) in [("0042", Some(42)), ("invalid", None)] {
            let (d, _server, cfg) = offline();
            seed(d.path(), &cfg, "a", None);
            set_order(d.path(), "a", text);
            fs::write(cfg.vdir.join("a/order"), text).unwrap();
            let mut service = ListService::open(&cfg, None).unwrap();
            rename(&mut service, "a", "Renamed");
            assert_eq!(
                fs::read_to_string(cfg.vdir.join("a/order")).unwrap(),
                text,
                "local file"
            );
            assert_eq!(status_of(&cfg, "a")["order"], text, "baseline");
            assert_eq!(collections(d.path())["a"].2.as_deref(), Some(text));
            assert_eq!(service.state("a").unwrap().order, kept);
        }
    }

    #[test]
    fn a_missing_order_on_the_server_leaves_no_baseline_key() {
        let (d, _server, cfg) = offline();
        seed(d.path(), &cfg, "a", None);
        fs::write(cfg.vdir.join("a/order"), "55").unwrap();
        let mut service = ListService::open(&cfg, None).unwrap();
        rename(&mut service, "a", "Renamed");
        // The server holds no order, so the confirmed state has none.
        assert!(!cfg.vdir.join("a/order").exists());
        assert!(status_of(&cfg, "a").get("order").is_none());
    }

    #[test]
    fn an_omitted_order_property_refuses_without_writing() {
        let (d, _server, cfg) = offline();
        for id in ["a", "b", "c"] {
            seed(d.path(), &cfg, id, None);
        }
        // A server that leaves the requested property out of its reply, rather than
        // answering 404 for it, has not said the list has no order.
        flag(d.path(), "omit_order");
        let mut service = ListService::open(&cfg, None).unwrap();
        let expected = states(&service, &["a", "b", "c"]);
        let message = refused(&mut service, expected);
        assert!(message.starts_with("saved 0 of"), "{message}");
        assert_eq!(count(d.path(), "PROPPATCH"), 0);
    }

    #[test]
    fn hiding_a_member_between_writes_stops_the_save() {
        let (d, _server, cfg) = offline();
        for id in ["a", "b", "c"] {
            seed(d.path(), &cfg, id, None);
        }
        let path = write_config(d.path(), &cfg, "");
        let mut service = ListService::open(&cfg, Some(&path)).unwrap();
        let expected = states(&service, &["a", "b", "c"]);
        // The first write is held by the server for a second; the member is hidden meanwhile.
        flag_value(d.path(), "slow_write", "1");
        let (root, hidden_cfg) = (d.path().to_path_buf(), cfg.clone());
        let hider = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(300));
            write_config(&root, &hidden_cfg, "[lists.b]\nhidden = true\n");
        });
        let message = service
            .reorder(
                ids(&["a", "b", "c"]),
                ids(&["c", "a", "b"]),
                "c".into(),
                expected,
            )
            .unwrap_err()
            .to_string();
        hider.join().unwrap();
        assert_eq!(
            message,
            "saved 1 of 3 list positions: list changed; reload and try again"
        );
        assert_eq!(count(d.path(), "PROPPATCH"), 1);
        assert_eq!(collections(d.path())["a"].2, None);
        assert_eq!(collections(d.path())["b"].2, None);
    }

    #[test]
    fn rename_and_archive_ignore_order() {
        let (d, _server, cfg) = numbered();
        let config_path = d.path().join("config.toml");
        fs::write(
            &config_path,
            format!("vdir = {:?}\nstate_dir = {:?}\n", cfg.vdir, cfg.state_dir()),
        )
        .unwrap();
        let mut service = ListService::open(&cfg, None).unwrap();
        let expected = states(&service, &["a", "b", "c"]);
        service
            .reorder(
                ids(&["a", "b", "c"]),
                ids(&["a", "c", "b"]),
                "c".into(),
                expected.clone(),
            )
            .unwrap();
        // The client's expected state predates the reorder or comes from an old client.
        for order in [None, Some(7)] {
            let mut old = service.state("c").unwrap();
            old.order = order;
            let name = format!("Renamed {order:?}");
            service
                .execute(ListRequest::Edit {
                    id: "c".into(),
                    name: name.clone(),
                    color: old.color,
                    expected: old,
                })
                .unwrap();
            assert_eq!(service.state("c").unwrap().name, name);
        }
        let mut archiving = ListService::open(&cfg, Some(&config_path)).unwrap();
        let mut old = archiving.state("c").unwrap();
        old.order = None;
        let state = archiving.set_archived("c", true, &old).unwrap();
        assert!(state.archived);
    }
}
