//! TOML configuration (`~/.config/twydo/config.toml`).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::str::FromStr;

use chrono::{NaiveTime, Weekday};
use chrono_tz::Tz;
use schemars::JsonSchema;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::filters::Filters;

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("cannot read {}: {source}", path.display())]
    Read {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("{}: {source}", path.display())]
    Parse {
        path: PathBuf,
        source: toml::de::Error,
    },
    #[error("{}: {message}", path.display())]
    Invalid { path: PathBuf, message: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum SortField {
    Due,
    Start,
    Creation,
    Title,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, default)]
pub struct Sort {
    pub field: SortField,
    pub descending: bool,
}

impl Default for Sort {
    fn default() -> Self {
        Sort {
            field: SortField::Due,
            descending: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, default)]
pub struct ListPrefs {
    pub archived: bool,
    pub hidden: bool,
    pub show_in_all: bool,
    pub show_in_today: bool,
    pub show_in_done: bool,
    pub sort: Sort,
}

impl Default for ListPrefs {
    fn default() -> Self {
        ListPrefs {
            archived: false,
            hidden: false,
            show_in_all: true,
            show_in_today: true,
            show_in_done: true,
            sort: Sort::default(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Group {
    pub name: String,
    #[serde(default)]
    pub lists: Vec<String>,
}

/// Which on-disk task format a vdir uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum StorageFormat {
    #[default]
    Legacy,
    New,
}

impl StorageFormat {
    /// For `skip_serializing_if`: a legacy tag is never written, so legacy records keep their
    /// bytes.
    pub fn is_legacy(&self) -> bool {
        *self == StorageFormat::Legacy
    }

    /// The name used in `[storage] format` and in messages.
    pub fn name(self) -> &'static str {
        match self {
            StorageFormat::Legacy => "legacy",
            StorageFormat::New => "new",
        }
    }
}

/// `[storage]` table.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, default)]
pub struct Storage {
    pub format: StorageFormat,
}

/// `[backup]` table.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, default)]
pub struct BackupPrefs {
    /// Whether backups are made automatically.
    pub enabled: bool,
    /// The backup folder; set up by `tdo backup init`. Absent: under the state directory.
    pub dir: Option<PathBuf>,
}

impl Default for BackupPrefs {
    fn default() -> Self {
        BackupPrefs {
            enabled: true,
            dir: None,
        }
    }
}

/// `[sync]` table. Absent means sync is off.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, default)]
pub struct SyncConfig {
    /// CalDAV server URL.
    pub url: String,
    /// CalDAV username.
    pub username: String,
    /// Command (argv) whose output (trailing newlines removed) is the CalDAV password; run by vdirsyncer.
    pub password_command: Vec<String>,
    /// PEM file with the CA that signed the server certificate.
    pub ca_file: Option<PathBuf>,
    /// vdirsyncer executable.
    pub command: String,
    pub metasync: bool,
    /// Unsynced edits that make a sync due.
    pub batch_size: u32,
    /// Seconds after the oldest unsynced edit at which a sync is due.
    pub max_wait_secs: u64,
    pub timeout_secs: u64,
    pub max_backoff_secs: u64,
    pub retention_days: u32,
}

impl Default for SyncConfig {
    fn default() -> Self {
        SyncConfig {
            url: String::new(),
            username: String::new(),
            password_command: Vec::new(),
            ca_file: None,
            command: "vdirsyncer".into(),
            metasync: true,
            batch_size: 5,
            max_wait_secs: 60,
            timeout_secs: 300,
            max_backoff_secs: 1800,
            retention_days: 30,
        }
    }
}

/// `[daemon]` table: preferences about the daemon that clients act on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, default)]
pub struct DaemonPrefs {
    /// Warn in the TUI while no service unit is installed.
    pub unit_warning: bool,
}

impl Default for DaemonPrefs {
    fn default() -> Self {
        DaemonPrefs { unit_warning: true }
    }
}

/// `[notifications]` table: desktop reminders raised by the daemon.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, default)]
pub struct Notifications {
    /// Raise reminders at all.
    pub enabled: bool,
    /// How far back a reminder that was missed (daemon down, machine asleep) still fires.
    pub catch_up_hours: u32,
    /// Command to run instead of the desktop notification; must not be empty when set.
    pub command: Option<Vec<String>>,
}

impl Default for Notifications {
    fn default() -> Self {
        Notifications {
            enabled: true,
            catch_up_hours: 24,
            command: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub vdir: PathBuf,
    #[serde(default, deserialize_with = "de_timezone")]
    pub timezone: Option<String>,
    #[serde(default = "default_week_start", deserialize_with = "de_weekday")]
    #[schemars(with = "String")]
    pub week_start: Weekday,
    #[serde(default = "default_work_days", deserialize_with = "de_weekdays")]
    #[schemars(with = "Vec<String>")]
    pub work_days: Vec<Weekday>,
    #[serde(
        default = "default_morning",
        deserialize_with = "de_time",
        serialize_with = "ser_time"
    )]
    #[schemars(with = "String")]
    pub morning_time: NaiveTime,
    #[serde(default)]
    pub default_list: Option<String>,
    #[serde(default)]
    pub lists: BTreeMap<String, ListPrefs>,
    #[serde(default)]
    pub groups: Vec<Group>,
    /// Never on the wire here: an older client rejects the key. It travels as
    /// `WireSnapshot.filters`.
    #[serde(default, skip_serializing)]
    pub filters: Filters,
    #[serde(default)]
    pub state_dir: Option<PathBuf>,
    #[serde(default)]
    pub sync: Option<SyncConfig>,
    /// Never on the wire: a client one release older rejects keys it does not know. It
    /// travels as `WireSnapshot.unit_warning`.
    #[serde(default, skip_serializing)]
    pub daemon: DaemonPrefs,
    /// Never on the wire, for the same reason as `daemon`. The daemon reads it from its live
    /// configuration.
    #[serde(default, skip_serializing)]
    pub notifications: Notifications,
    /// Never on the wire until clients understand it.
    #[serde(default, skip_serializing)]
    pub storage: Storage,
    /// Never on the wire, for the same reason as `daemon`. The daemon reads it from its live
    /// configuration.
    #[serde(default, skip_serializing)]
    pub backup: BackupPrefs,
}

fn default_week_start() -> Weekday {
    Weekday::Mon
}

fn default_work_days() -> Vec<Weekday> {
    vec![
        Weekday::Mon,
        Weekday::Tue,
        Weekday::Wed,
        Weekday::Thu,
        Weekday::Fri,
    ]
}

fn default_morning() -> NaiveTime {
    NaiveTime::from_hms_opt(9, 0, 0).expect("valid time")
}

fn de_weekday<'de, D: Deserializer<'de>>(d: D) -> Result<Weekday, D::Error> {
    let s = String::deserialize(d)?;
    Weekday::from_str(s.trim())
        .map_err(|_| serde::de::Error::custom(format!("invalid week_start {s:?} (use mon..sun)")))
}

fn de_weekdays<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<Weekday>, D::Error> {
    let names = Vec::<String>::deserialize(d)?;
    let days = names
        .iter()
        .map(|s| {
            Weekday::from_str(s.trim()).map_err(|_| {
                serde::de::Error::custom(format!("invalid work_days entry {s:?} (use mon..sun)"))
            })
        })
        .collect::<Result<Vec<_>, _>>()?;
    if days.is_empty() {
        return Err(serde::de::Error::custom("work_days must not be empty"));
    }
    Ok(days)
}

fn de_time<'de, D: Deserializer<'de>>(d: D) -> Result<NaiveTime, D::Error> {
    let s = String::deserialize(d)?;
    NaiveTime::parse_from_str(s.trim(), "%H:%M")
        .map_err(|_| serde::de::Error::custom(format!("invalid time {s:?} (use HH:MM)")))
}

/// `HH:MM`, the form [`de_time`] reads.
fn ser_time<S: Serializer>(t: &NaiveTime, s: S) -> Result<S::Ok, S::Error> {
    s.serialize_str(&t.format("%H:%M").to_string())
}

fn de_timezone<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    let Some(s) = Option::<String>::deserialize(d)? else {
        return Ok(None);
    };
    Tz::from_str(&s).map_err(|_| serde::de::Error::custom(format!("unknown timezone {s:?}")))?;
    Ok(Some(s))
}

impl Config {
    /// `$XDG_CONFIG_HOME/twydo/config.toml`, else `$HOME/.config/twydo/config.toml`.
    pub fn path() -> PathBuf {
        let xdg = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from);
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_default();
        Self::path_from(xdg.as_deref(), &home)
    }

    /// Pure form of [`Config::path`]. An empty `xdg` counts as unset.
    pub fn path_from(xdg: Option<&Path>, home: &Path) -> PathBuf {
        let base = match xdg {
            Some(x) if !x.as_os_str().is_empty() => x.to_path_buf(),
            _ => home.join(".config"),
        };
        base.join("twydo").join("config.toml")
    }

    /// Configured `state_dir`, else `$XDG_STATE_HOME/twydo`, else `~/.local/state/twydo`.
    pub fn state_dir(&self) -> PathBuf {
        if let Some(d) = &self.state_dir {
            return d.clone();
        }
        let xdg = std::env::var_os("XDG_STATE_HOME").map(PathBuf::from);
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_default();
        state_dir_from(xdg.as_deref(), &home)
    }

    /// Defaults with the given vdir (system timezone, no list prefs).
    pub fn with_vdir(vdir: PathBuf) -> Config {
        Config {
            vdir,
            timezone: None,
            week_start: default_week_start(),
            work_days: default_work_days(),
            morning_time: default_morning(),
            default_list: None,
            lists: BTreeMap::new(),
            groups: Vec::new(),
            filters: Filters::default(),
            state_dir: None,
            sync: None,
            daemon: DaemonPrefs::default(),
            notifications: Notifications::default(),
            storage: Storage {
                format: StorageFormat::New,
            },
            backup: BackupPrefs::default(),
        }
    }

    pub fn load(path: &Path) -> Result<Config, ConfigError> {
        Self::read(path, false)
    }

    /// The stopped source may still carry the retired write policy.
    pub fn load_old(path: &Path) -> Result<Config, ConfigError> {
        Self::read(path, true)
    }

    fn read(path: &Path, old: bool) -> Result<Config, ConfigError> {
        let text = std::fs::read_to_string(path).map_err(|source| ConfigError::Read {
            path: path.to_path_buf(),
            source,
        })?;
        Self::parse(path, &text, old)
    }

    /// The configuration `text` holds, by the rules of [`Config::load`]; `path` is only named
    /// in errors.
    pub fn from_text(path: &Path, text: &str) -> Result<Config, ConfigError> {
        Self::parse(path, text, false)
    }

    fn parse(path: &Path, text: &str, old: bool) -> Result<Config, ConfigError> {
        check_removed_sync_keys(path, text)?;
        let mut table: toml::Table = toml::from_str(text).map_err(|source| ConfigError::Parse {
            path: path.to_path_buf(),
            source,
        })?;
        if old {
            table.remove("writes");
        } else if table.contains_key("writes") {
            return Err(ConfigError::Invalid {
                path: path.to_path_buf(),
                message: "[writes] was removed. Use tdo import with a separate new configuration"
                    .into(),
            });
        }
        let mut cfg: Config = table.try_into().map_err(|source| ConfigError::Parse {
            path: path.to_path_buf(),
            source,
        })?;
        if let Some(home) = std::env::var_os("HOME").filter(|h| !h.is_empty()) {
            cfg.vdir = expand_tilde(&cfg.vdir, Path::new(&home));
            cfg.state_dir = cfg.state_dir.map(|d| expand_tilde(&d, Path::new(&home)));
            cfg.backup.dir = cfg.backup.dir.map(|d| expand_tilde(&d, Path::new(&home)));
            if let Some(sync) = &mut cfg.sync {
                sync.ca_file = sync
                    .ca_file
                    .take()
                    .map(|p| expand_tilde(&p, Path::new(&home)));
            }
        }
        if let Some(dir) = cfg.backup.dir.as_ref().filter(|d| !d.is_absolute()) {
            return Err(ConfigError::Invalid {
                path: path.to_path_buf(),
                message: format!("[backup] dir must be an absolute path: {}", dir.display()),
            });
        }
        if let Some(sync) = &cfg.sync {
            let missing = |key: &str| ConfigError::Invalid {
                path: path.to_path_buf(),
                message: format!("[sync] {key} is required; run `tdo config init`"),
            };
            if sync.url.trim().is_empty() {
                return Err(missing("url"));
            }
            if sync.username.trim().is_empty() {
                return Err(missing("username"));
            }
            if sync
                .password_command
                .first()
                .is_none_or(|w| w.trim().is_empty())
            {
                return Err(missing("password_command"));
            }
            for (key, zero) in [
                ("batch_size", sync.batch_size == 0),
                ("max_wait_secs", sync.max_wait_secs == 0),
            ] {
                if zero {
                    return Err(ConfigError::Invalid {
                        path: path.to_path_buf(),
                        message: format!("[sync] {key} must be at least 1"),
                    });
                }
            }
        }
        if cfg.notifications.catch_up_hours == 0 {
            return Err(ConfigError::Invalid {
                path: path.to_path_buf(),
                message: "[notifications] catch_up_hours must be at least 1".to_string(),
            });
        }
        if cfg
            .notifications
            .command
            .as_ref()
            .is_some_and(|c| c.is_empty())
        {
            return Err(ConfigError::Invalid {
                path: path.to_path_buf(),
                message: "[notifications] command must not be empty".to_string(),
            });
        }
        Ok(cfg)
    }

    /// Non-fatal notes about the loaded configuration, for the user to see: the filters left
    /// out.
    pub fn warnings(&self) -> Vec<String> {
        self.filters.left_out.clone()
    }

    /// Configured zone, else the system zone, else UTC.
    pub fn tz(&self) -> Tz {
        self.timezone
            .as_deref()
            .and_then(|s| Tz::from_str(s).ok())
            .or_else(|| {
                iana_time_zone::get_timezone()
                    .ok()
                    .and_then(|s| Tz::from_str(&s).ok())
            })
            .unwrap_or(Tz::UTC)
    }

    /// Prefs for a list; lists without an entry get the defaults.
    pub fn list_prefs(&self, id: &str) -> ListPrefs {
        self.lists.get(id).cloned().unwrap_or_default()
    }
}

/// Keys Twydo no longer reads, each with why it is gone.
const REMOVED_SYNC_KEYS: [(&str, &str); 5] = [
    ("pair", VDIRSYNCER_REASON),
    ("local_storage", VDIRSYNCER_REASON),
    ("vdirsyncer_config", VDIRSYNCER_REASON),
    ("after_edit", VDIRSYNCER_REASON),
    (
        "list_python",
        "the list helper is gone and nothing replaces it",
    ),
];
const VDIRSYNCER_REASON: &str = "Twydo generates the vdirsyncer config";

/// Checked on the raw table so this message wins over serde's "unknown field".
fn check_removed_sync_keys(path: &Path, text: &str) -> Result<(), ConfigError> {
    let Ok(table) = text.parse::<toml::Table>() else {
        return Ok(());
    };
    let Some(sync) = table.get("sync").and_then(|v| v.as_table()) else {
        return Ok(());
    };
    for (key, reason) in REMOVED_SYNC_KEYS {
        if sync.contains_key(key) {
            return Err(ConfigError::Invalid {
                path: path.to_path_buf(),
                message: format!(
                    "[sync] {key} is no longer supported: {reason}; run `tdo config init`"
                ),
            });
        }
    }
    Ok(())
}

/// Pure form of the default state dir. An empty `xdg_state` counts as unset.
pub fn state_dir_from(xdg_state: Option<&Path>, home: &Path) -> PathBuf {
    let base = match xdg_state {
        Some(x) if !x.as_os_str().is_empty() => x.to_path_buf(),
        _ => home.join(".local").join("state"),
    };
    base.join("twydo")
}

/// Expand a leading `~` or `~/` against `home`. Other paths (including `~user`) are unchanged.
pub fn expand_tilde(path: &Path, home: &Path) -> PathBuf {
    if path == Path::new("~") {
        home.to_path_buf()
    } else if let Ok(rest) = path.strip_prefix("~") {
        home.join(rest)
    } else {
        path.to_path_buf()
    }
}
