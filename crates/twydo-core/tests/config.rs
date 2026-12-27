use std::path::{Path, PathBuf};

use chrono::{NaiveTime, Weekday};
use twydo_core::config::{
    Config, SortField, StorageFormat, SyncConfig, expand_tilde, state_dir_from,
};

/// A `[sync]` table with the three required keys plus `extra`.
fn sync_toml(extra: &str) -> String {
    format!("vdir = \"/x\"\n[sync]\n{CONN}{extra}")
}

const CONN: &str =
    "url = \"https://dav.example.test/a/\"\nusername = \"alice\"\npassword_command = [\"true\"]\n";

fn parse(s: &str) -> Result<Config, twydo_core::config::ConfigError> {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("config.toml");
    std::fs::write(&p, s).unwrap();
    Config::load(&p)
}

#[test]
fn config_defaults_and_unknown_key() {
    let c = parse("vdir = \"/x\"").unwrap();
    assert_eq!(c.vdir, PathBuf::from("/x"));
    assert_eq!(c.timezone, None);
    assert_eq!(c.week_start, Weekday::Mon);
    assert_eq!(c.morning_time, NaiveTime::from_hms_opt(9, 0, 0).unwrap());
    assert_eq!(c.default_list, None);
    assert!(c.lists.is_empty() && c.groups.is_empty());
    let p = c.list_prefs("anything");
    assert!(p.show_in_all && p.show_in_today && p.show_in_done);
    assert!(!p.archived && !p.hidden);
    assert_eq!(p.sort.field, SortField::Due);
    assert!(!p.sort.descending);

    let e = parse("vdri = \"/x\"").unwrap_err().to_string();
    assert!(e.contains("vdri"), "{e}");
}

#[test]
fn config_full_example() {
    let c = parse(
        r#"
vdir = "/x"
timezone = "America/New_York"
week_start = "Sunday"
morning_time = "07:30"
default_list = "inbox"

[lists.bills]
hidden = true
show_in_today = false
sort = { field = "title", descending = true }

[[groups]]
name = "Home"
lists = ["inbox", "personal"]
"#,
    )
    .unwrap();
    assert_eq!(c.week_start, Weekday::Sun);
    assert_eq!(c.morning_time, NaiveTime::from_hms_opt(7, 30, 0).unwrap());
    assert_eq!(c.tz(), chrono_tz::America::New_York);
    let b = c.list_prefs("bills");
    assert!(b.hidden && !b.show_in_today && b.show_in_all);
    assert_eq!(b.sort.field, SortField::Title);
    assert!(b.sort.descending);
    assert_eq!(c.groups[0].lists, ["inbox", "personal"]);
}

#[test]
fn config_rejects_bad_values() {
    assert!(parse("vdir = \"/x\"\nweek_start = \"funday\"").is_err());
    assert!(parse("vdir = \"/x\"\nmorning_time = \"25:00\"").is_err());
    assert!(parse("vdir = \"/x\"\ntimezone = \"Mars/Base\"").is_err());
    assert!(parse("vdir = \"/x\"\n[lists.a]\nsort = { field = \"x\" }").is_err());
    assert!(parse("").is_err());
}

#[test]
fn config_path_honours_xdg() {
    let home = Path::new("/home/u");
    assert_eq!(
        Config::path_from(Some(Path::new("/tmp/c")), home),
        PathBuf::from("/tmp/c/twydo/config.toml")
    );
    assert_eq!(
        Config::path_from(None, home),
        PathBuf::from("/home/u/.config/twydo/config.toml")
    );
    assert_eq!(
        Config::path_from(Some(Path::new("")), home),
        PathBuf::from("/home/u/.config/twydo/config.toml")
    );
}

#[test]
fn config_expands_tilde() {
    let home = Path::new("/home/u");
    assert_eq!(
        expand_tilde(Path::new("~/v/t"), home),
        PathBuf::from("/home/u/v/t")
    );
    assert_eq!(expand_tilde(Path::new("~"), home), PathBuf::from("/home/u"));
    assert_eq!(
        expand_tilde(Path::new("/abs/~/x"), home),
        PathBuf::from("/abs/~/x")
    );
    assert_eq!(
        expand_tilde(Path::new("~bob/x"), home),
        PathBuf::from("~bob/x")
    );
}

#[test]
fn state_dir_from_xdg_and_home() {
    let h = Path::new("/h");
    assert_eq!(
        state_dir_from(Some(Path::new("/x")), h),
        PathBuf::from("/x/twydo")
    );
    let d = PathBuf::from("/h/.local/state/twydo");
    assert_eq!(state_dir_from(None, h), d);
    assert_eq!(state_dir_from(Some(Path::new("")), h), d);
    let mut c = Config::with_vdir("/v".into());
    c.state_dir = Some("/s".into());
    assert_eq!(c.state_dir(), PathBuf::from("/s"));
}

#[test]
fn sync_absent_means_off() {
    let c = parse("vdir = \"/x\"").unwrap();
    assert_eq!(c.sync, None);
}

#[test]
fn sync_defaults() {
    let c = parse(&sync_toml("")).unwrap();
    assert_eq!(
        c.sync,
        Some(SyncConfig {
            url: "https://dav.example.test/a/".into(),
            username: "alice".into(),
            password_command: vec!["true".into()],
            ca_file: None,
            command: "vdirsyncer".into(),
            metasync: true,
            batch_size: 5,
            max_wait_secs: 60,
            timeout_secs: 300,
            max_backoff_secs: 1800,
            retention_days: 30,
        })
    );
}

#[test]
fn sync_unknown_key_is_error() {
    let e = parse(&sync_toml("bogus_key = 1\n"))
        .unwrap_err()
        .to_string();
    assert!(e.contains("bogus_key"), "{e}");
}

#[test]
fn work_days_default_and_custom() {
    use Weekday::*;
    let c = parse("vdir = \"/x\"").unwrap();
    assert_eq!(c.work_days, vec![Mon, Tue, Wed, Thu, Fri]);
    let c = parse("vdir = \"/x\"\nwork_days = [\"sun\", \"Monday\", \"tue\"]").unwrap();
    assert_eq!(c.work_days, vec![Sun, Mon, Tue]);
    assert!(parse("vdir = \"/x\"\nwork_days = []").is_err());
    assert!(parse("vdir = \"/x\"\nwork_days = [\"funday\"]").is_err());
}

#[test]
fn sync_defaults_batch_and_wait() {
    let s = parse(&sync_toml("")).unwrap().sync.unwrap();
    assert_eq!((s.batch_size, s.max_wait_secs), (5, 60));
}

#[test]
fn zero_batch_size_is_refused() {
    let e = parse(&sync_toml("batch_size = 0\n")).unwrap_err();
    assert!(e.to_string().contains("batch_size"), "{e}");
}

#[test]
fn zero_max_wait_is_refused() {
    let e = parse(&sync_toml("max_wait_secs = 0\n")).unwrap_err();
    assert!(e.to_string().contains("max_wait_secs"), "{e}");
}

#[test]
fn the_daemon_table_defaults_to_warning_and_reads_the_switch() {
    assert!(parse("vdir = \"/x\"").unwrap().daemon.unit_warning);
    let c = parse("vdir = \"/x\"\n[daemon]\nunit_warning = false\n").unwrap();
    assert!(!c.daemon.unit_warning);
    let e = parse("vdir = \"/x\"\n[daemon]\nfoo = 1\n")
        .unwrap_err()
        .to_string();
    assert!(e.contains("foo"), "{e}");
}

#[test]
fn sync_ca_file_expands_tilde() {
    let home = std::env::var_os("HOME").filter(|h| !h.is_empty());
    let Some(home) = home else {
        eprintln!("skipping: HOME not set");
        return;
    };
    let c = parse(&sync_toml("ca_file = \"~/ca.pem\"\n")).unwrap();
    assert_eq!(
        c.sync.unwrap().ca_file,
        Some(Path::new(&home).join("ca.pem"))
    );
    let c = parse(&sync_toml("ca_file = \"/abs/ca.pem\"\n")).unwrap();
    assert_eq!(c.sync.unwrap().ca_file, Some(PathBuf::from("/abs/ca.pem")));
}

#[test]
fn sync_connection_keys_parse() {
    let c = parse(
        "vdir = \"/x\"\n[sync]\nurl = \"https://dav.example.test/a/\"\nusername = \"alice\"\npassword_command = [\"pass\", \"show\", \"x\"]\n",
    )
    .unwrap();
    let s = c.sync.unwrap();
    assert_eq!(s.url, "https://dav.example.test/a/");
    assert_eq!(s.username, "alice");
    assert_eq!(s.password_command, ["pass", "show", "x"]);
    assert_eq!(s.ca_file, None);
}

#[test]
fn removed_sync_keys_are_named_errors() {
    for (key, value) in [
        ("pair", "\"twydo\""),
        ("local_storage", "\"twydo_local\""),
        ("vdirsyncer_config", "\"/x/vdirsyncer\""),
        ("after_edit", "true"),
    ] {
        let e = parse(&sync_toml(&format!("{key} = {value}\n"))).unwrap_err();
        assert!(
            matches!(e, twydo_core::config::ConfigError::Invalid { .. }),
            "{e:?}"
        );
        let text = e.to_string();
        let want = format!(
            "[sync] {key} is no longer supported: Twydo generates the vdirsyncer config; run `tdo config init`"
        );
        assert!(text.ends_with(&want), "{text}");
    }
}

#[test]
fn a_leftover_list_python_fails_with_the_init_hint() {
    let e = parse(&sync_toml("list_python = \"python3\"\n")).unwrap_err();
    assert!(
        matches!(e, twydo_core::config::ConfigError::Invalid { .. }),
        "{e:?}"
    );
    let text = e.to_string();
    assert!(
        text.ends_with(
            "[sync] list_python is no longer supported: the list helper is gone and nothing replaces it; run `tdo config init`"
        ),
        "{text}"
    );
}

#[test]
fn missing_connection_keys_are_named_errors() {
    let msg = |toml: &str| parse(toml).unwrap_err().to_string();
    let required = |key: &str| format!("[sync] {key} is required; run `tdo config init`");
    assert!(msg("vdir = \"/x\"\n[sync]\n").ends_with(&required("url")));
    assert!(
        msg("vdir = \"/x\"\n[sync]\nurl = \"https://dav.example.test/a/\"\n")
            .ends_with(&required("username"))
    );
    assert!(
        msg("vdir = \"/x\"\n[sync]\nurl = \"https://dav.example.test/a/\"\nusername = \"alice\"\npassword_command = []\n")
            .ends_with(&required("password_command"))
    );
    for blank in ["[\"\"]", "[\" \", \"x\"]"] {
        let toml = format!(
            "vdir = \"/x\"\n[sync]\nurl = \"https://dav.example.test/a/\"\nusername = \"alice\"\npassword_command = {blank}\n"
        );
        assert!(
            msg(&toml).ends_with(&required("password_command")),
            "{blank}"
        );
    }
}

#[test]
fn no_sync_table_means_sync_off() {
    assert_eq!(parse("vdir = \"/x\"\n").unwrap().sync, None);
}

#[test]
fn warnings_are_empty() {
    assert!(parse(&sync_toml("")).unwrap().warnings().is_empty());
}

#[test]
fn notifications_default() {
    let n = parse("vdir = \"/x\"").unwrap().notifications;
    assert!(n.enabled);
    assert_eq!(n.catch_up_hours, 24);
    assert_eq!(n.command, None);
}

#[test]
fn notifications_table_parses() {
    let c = parse(
        "vdir = \"/x\"\n[notifications]\nenabled = false\ncatch_up_hours = 6\ncommand = [\"x\", \"--y\"]\n",
    )
    .unwrap();
    assert!(!c.notifications.enabled);
    assert_eq!(c.notifications.catch_up_hours, 6);
    assert_eq!(
        c.notifications.command,
        Some(vec!["x".to_string(), "--y".to_string()])
    );
}

#[test]
fn notifications_rejects_bad_values() {
    for (body, key) in [
        ("catch_up_hours = 0\n", "catch_up_hours"),
        ("command = []\n", "command"),
        ("foo = 1\n", "foo"),
    ] {
        let e = parse(&format!("vdir = \"/x\"\n[notifications]\n{body}"))
            .unwrap_err()
            .to_string();
        assert!(e.contains(key), "{e}");
    }
}

#[test]
fn notifications_not_serialized() {
    let c = parse("vdir = \"/x\"\n[notifications]\nenabled = false\n").unwrap();
    let v = serde_json::to_value(&c).unwrap();
    assert!(v.get("notifications").is_none());
}

#[test]
fn storage_format_defaults_to_legacy_and_reads_new() {
    assert_eq!(
        parse("vdir = \"/x\"").unwrap().storage.format,
        StorageFormat::Legacy
    );
    let c = parse("vdir = \"/x\"\n[storage]\nformat = \"new\"").unwrap();
    assert_eq!(c.storage.format, StorageFormat::New);
}

#[test]
fn storage_format_rejects_unknown_values_and_keys() {
    let e = parse("vdir = \"/x\"\n[storage]\nformat = \"2do\"").unwrap_err();
    assert!(e.to_string().contains("2do"), "{e}");
    assert!(parse("vdir = \"/x\"\n[storage]\nother = 1").is_err());
}

#[test]
fn a_bad_filter_is_left_out_with_a_warning_and_the_rest_load() {
    let good = "[[filters]]\nname = \" Good \"\nquery = \"is:open\"\n";
    for (bad, why) in [
        ("name = \"X\"", "query is missing"),
        ("query = \"x\"", "name is missing"),
        ("name = false\nquery = \"x\"", "name must be a string"),
        ("name = \"X\"\nquery = 7", "query must be a string"),
        ("name = \"  \"\nquery = \"x\"", "must not be empty"),
        ("name = \"a\\nb\"\nquery = \"x\"", "one line"),
        ("name = \"GOOD\"\nquery = \"x\"", "is taken"),
        ("name = \"X\"\nquery = \"x\"\ncolor = 1", "unknown key"),
    ] {
        let c = parse(&format!("vdir = \"/x\"\n{good}[[filters]]\n{bad}\n")).unwrap();
        let names: Vec<_> = c.filters.list.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names, ["Good"]);
        let [warning] = &c.warnings()[..] else {
            panic!("{:?}", c.warnings())
        };
        assert!(
            warning.contains("filter 2") && warning.contains(why),
            "{warning}"
        );
    }
    let c = parse("vdir = \"/x\"\nfilters = 3\n").unwrap();
    assert!(c.filters.list.is_empty() && c.warnings().len() == 1);
}

#[test]
fn filters_keep_file_order_and_any_query() {
    let c = parse(
        "vdir = \"/x\"\n[[filters]]\nname = \"B\"\nquery = \"\"\n[[filters]]\nname = \"A\"\nquery = \"due<\"\n",
    )
    .unwrap();
    let got: Vec<_> = c
        .filters
        .list
        .iter()
        .map(|f| (f.name.as_str(), f.query.as_str()))
        .collect();
    assert_eq!(got, [("B", ""), ("A", "due<")]);
    assert!(c.warnings().is_empty());
    assert!(serde_json::to_value(&c).unwrap().get("filters").is_none());
}

#[test]
fn the_backup_table_is_optional_checked_and_never_sent() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    let load = |tail: &str| {
        std::fs::write(&path, format!("vdir = \"/synthetic/vdir\"\n{tail}")).unwrap();
        Config::load(&path)
    };
    let plain = load("").unwrap();
    assert!(plain.backup.enabled && plain.backup.dir.is_none());
    let set = load("[backup]\nenabled = false\ndir = \"/synthetic/disk\"\n").unwrap();
    assert!(!set.backup.enabled);
    assert_eq!(
        set.backup.dir.as_deref(),
        Some(std::path::Path::new("/synthetic/disk"))
    );
    assert!(serde_json::to_value(&set).unwrap().get("backup").is_none());
    let e = load("[backup]\ndir = \"disk\"\n").unwrap_err();
    assert!(e.to_string().contains("absolute"), "{e}");
    assert!(load("[backup]\nkeep = 3\n").is_err());
}
