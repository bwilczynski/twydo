//! One vdir's backups over time: which store, when, what is written, warned about and removed.
//! What is remembered between runs is in `<state>/backup/state.json`.
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use chrono::{DateTime, Duration, Utc};
use chrono_tz::Tz;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::capture::check_mounted;
use super::drops::{Contents, sudden_drop};
use super::retention::{Health, plan};
use super::store::{Draft, Manifest, Reason, Store, sha256};
use crate::store::fsio::{create_dirs_durable, write_atomic};

const EVERY: Duration = Duration::hours(1);
const FIRST_RETRY: Duration = Duration::minutes(5);

/// A backup in short.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[schemars(rename = "BackupSummary")]
pub struct Brief {
    pub id: String,
    pub created: DateTime<Utc>,
    pub tasks: u32,
}

impl Brief {
    pub fn of(m: &Manifest) -> Brief {
        Brief {
            id: m.id.clone(),
            created: m.created,
            tasks: m.tasks(),
        }
    }
}

/// Backups have failed since `since`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Failure {
    pub since: DateTime<Utc>,
    pub message: String,
    pub tries: u32,
    pub retry: DateTime<Utc>,
}

/// Something the user should look at: much was suddenly gone in backup `id`, or a version
/// started without its `upgrade` backup. It stays until the user dismisses it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[schemars(rename = "BackupWarning")]
pub struct Warning {
    pub id: String,
    pub at: DateTime<Utc>,
    pub text: String,
    /// The backup from before, kept while the warning stands.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub protects: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Record {
    /// The stores this vdir writes to, with their ids.
    pub stores: BTreeMap<PathBuf, String>,
    /// The one used without a configured folder.
    pub default: Option<PathBuf>,
    /// The last check that went well, whether it wrote a backup or found nothing new.
    pub checked: Option<DateTime<Utc>>,
    pub failure: Option<Failure>,
    /// The configured folder it was in; `None` for the default one.
    pub failed_in: Option<PathBuf>,
    /// The Twydo versions that made their `upgrade` backup.
    pub upgraded: BTreeSet<String>,
    /// The id of the store that the numbers below are about.
    pub store: Option<String>,
    /// The highest sequence taken note of, by store id.
    pub seen: BTreeMap<String, u64>,
    pub last: Option<Brief>,
    /// The newest one with tasks and nothing in doubt.
    pub complete: Option<Brief>,
    pub count: usize,
    pub bytes: u64,
    /// Backups found damaged and still there.
    pub damaged: BTreeSet<String>,
    pub warnings: Vec<Warning>,
    /// Why the last captured state is incomplete.
    pub incomplete: Vec<super::store::Affected>,
    /// Abandoned operations nobody has looked at.
    pub unclear: Vec<String>,
}

impl Record {
    /// What is known about one store says nothing about another.
    fn about(&mut self, store: Option<String>) {
        if self.store != store {
            self.store = store;
            self.checked = None;
            (self.last, self.complete) = (None, None);
            (self.count, self.bytes) = (0, 0);
            self.damaged.clear();
        }
    }
}

#[derive(Debug)]
pub enum Outcome {
    Made(Box<Manifest>),
    Unchanged,
}

pub struct Keeper {
    vdir: PathBuf,
    state: PathBuf,
    state_dir: PathBuf,
    tz: Tz,
    record: Mutex<Record>,
    closed: AtomicBool,
    /// Backups that could not be read, and that a save has waited for once.
    waited: Mutex<BTreeSet<String>>,
}

/// A time that a clock set back made far too late counts as reached.
fn reached(t: DateTime<Utc>, now: DateTime<Utc>) -> bool {
    now >= t || t - now > EVERY
}

fn refuse(m: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, m.into())
}

/// `p` with its existing part resolved.
pub(super) fn resolve(p: &Path) -> io::Result<PathBuf> {
    let p = std::path::absolute(p)?;
    let mut rest = Vec::new();
    let mut have = p.as_path();
    loop {
        match fs::canonicalize(have) {
            Ok(real) => return Ok(rest.iter().rev().fold(real, |a, r| a.join(r))),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                let name = have.file_name().ok_or(e)?;
                rest.push(name.to_os_string());
                have = have.parent().ok_or_else(|| refuse("no such folder"))?;
            }
            Err(e) => return Err(e),
        }
    }
}

impl Keeper {
    /// For `vdir` with the state directory `state` (`<state_dir>/vdirs/<vdir id>`).
    pub fn open(vdir: &Path, state: &Path, state_dir: &Path, tz: Tz) -> io::Result<Keeper> {
        let path = state.join("backup/state.json");
        let record = match fs::read(&path) {
            Ok(b) => serde_json::from_slice(&b).map_err(|e| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("{} cannot be read: {e}", path.display()),
                )
            })?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => Record::default(),
            Err(e) => return Err(e),
        };
        Ok(Keeper {
            vdir: vdir.to_path_buf(),
            state: state.to_path_buf(),
            state_dir: state_dir.to_path_buf(),
            tz,
            record: Mutex::new(record),
            closed: AtomicBool::new(false),
            waited: Mutex::default(),
        })
    }

    pub fn record(&self) -> Record {
        self.record.lock().unwrap().clone()
    }

    /// Changes the record. It holds here even when it cannot be written: what is known must
    /// show, and backups go on.
    fn update<T>(&self, f: impl FnOnce(&mut Record) -> T) -> io::Result<T> {
        let mut g = self.record.lock().unwrap();
        if self.closed.load(Ordering::SeqCst) {
            return Err(io::Error::other("the daemon has stopped"));
        }
        let out = f(&mut g);
        create_dirs_durable(&self.state.join("backup"))?;
        let text = serde_json::to_vec_pretty(&*g).map_err(io::Error::other)?;
        write_atomic(&self.state.join("backup/state.json"), &text)?;
        Ok(out)
    }

    /// Writes no more to the state directory: another program may own it from now on.
    pub fn close(&self) {
        let _g = self.record.lock().unwrap();
        self.closed.store(true, Ordering::SeqCst);
    }

    pub fn set_unclear(&self, ids: Vec<String>) -> io::Result<()> {
        if self.record.lock().unwrap().unclear == ids {
            return Ok(());
        }
        self.update(|r| r.unclear = ids)
    }

    fn base(&self) -> PathBuf {
        let id = self.state.file_name().unwrap_or_default();
        self.state_dir.join("backups").join(id)
    }

    /// Where backups go; `None` for the default store before the first one.
    pub fn store_dir(&self, configured: Option<&Path>) -> Option<PathBuf> {
        match configured {
            Some(d) => Some(d.to_path_buf()),
            None => self.record.lock().unwrap().default.clone(),
        }
    }

    /// Stores for this vdir in the default place that it does not write to.
    pub fn other_stores(&self, configured: Option<&Path>) -> Vec<PathBuf> {
        let base = self.base();
        let own = self.store_dir(configured);
        let name = base
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let mut out: Vec<PathBuf> = fs::read_dir(self.state_dir.join("backups"))
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                let n = p.file_name().unwrap_or_default().to_string_lossy();
                (n == name.as_str() || n.starts_with(&format!("{name}-")))
                    && own.as_ref() != Some(p)
                    && Store::open_read_only(p).is_ok()
            })
            .collect();
        out.sort();
        out
    }

    /// The store to read, if there is one: only the one that is written to.
    pub fn store_to_read(&self, configured: Option<&Path>) -> io::Result<Option<Store>> {
        if configured.is_none() && self.record().default.is_none() {
            return Ok(None);
        }
        self.store(configured).map(Some)
    }

    /// The store to write to. Only the default one is ever made here.
    pub fn store(&self, configured: Option<&Path>) -> io::Result<Store> {
        let record = self.record();
        let (dir, id) = match configured {
            Some(dir) => {
                let id = record.stores.get(dir).ok_or_else(|| {
                    io::Error::new(
                        io::ErrorKind::NotFound,
                        format!(
                            "backup folder {} is not set up; run tdo backup init",
                            dir.display()
                        ),
                    )
                })?;
                (dir.to_path_buf(), id.clone())
            }
            None => match &record.default {
                Some(dir) => (
                    dir.clone(),
                    record.stores.get(dir).cloned().unwrap_or_default(),
                ),
                None => return self.make_default(),
            },
        };
        self.check_place(&dir)?;
        Store::open(&dir, &id)
    }

    fn make_default(&self) -> io::Result<Store> {
        let base = self.base();
        let empty = |d: &Path| match fs::read_dir(d) {
            Ok(mut entries) => Ok(entries.next().is_none()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(true),
            Err(e) => Err(e),
        };
        let dir = if empty(&base)? {
            base
        } else {
            let mut name = base.into_os_string();
            name.push(format!(
                "-{}",
                &uuid::Uuid::new_v4().simple().to_string()[..8]
            ));
            PathBuf::from(name)
        };
        self.check_place(&dir)?;
        let store = Store::create(&dir)?;
        self.update(|r| {
            r.stores.insert(dir.clone(), store.id().to_string());
            r.default = Some(dir);
        })?;
        Ok(store)
    }

    /// A store must be apart from live data and from other stores.
    fn check_place(&self, dir: &Path) -> io::Result<()> {
        let dir = resolve(dir)?;
        let vdir = resolve(&self.vdir)?;
        let states = resolve(&self.state_dir.join("vdirs"))?;
        if dir.starts_with(&vdir) || vdir.starts_with(&dir) || dir.starts_with(&states) {
            return Err(refuse(format!(
                "{} overlaps the folder of your tasks or Twydo's state; choose another one",
                dir.display()
            )));
        }
        let inside = dir
            .ancestors()
            .skip(1)
            .any(|a| a.join("store.json").symlink_metadata().is_ok());
        if inside {
            return Err(refuse(format!(
                "{} is inside another backup folder",
                dir.display()
            )));
        }
        Ok(())
    }

    /// Sets up the store in the configured folder, or starts the default one again.
    pub fn init(&self, configured: Option<&Path>) -> io::Result<PathBuf> {
        if self.store_dir(configured).is_some()
            && let Ok(s) = self.store(configured)
        {
            return Err(refuse(format!("{} is already set up", s.path().display())));
        }
        let store = match configured {
            Some(dir) => {
                self.check_place(dir)?;
                Store::check_free(dir)?;
                // Noted first: cut off in between, the folder is known or still free.
                let id = Store::new_id();
                self.update(|r| r.stores.insert(dir.to_path_buf(), id.clone()))?;
                Store::create_as(dir, &id)?
            }
            None => self.make_default()?,
        };
        Ok(store.path().to_path_buf())
    }

    /// The record as it stands for the store in use: what is known about another one says
    /// nothing about this one.
    pub fn current(&self, configured: Option<&Path>) -> Record {
        let mut r = self.record();
        let dir = configured.map(Path::to_path_buf).or(r.default.clone());
        let id = dir.and_then(|d| r.stores.get(&d).cloned());
        r.about(id);
        if r.failed_in.as_deref() != configured {
            r.failure = None;
        }
        r
    }

    /// Whether a draft that could not be written may be tried again.
    pub fn may_retry(&self, configured: Option<&Path>, now: DateTime<Utc>) -> bool {
        self.current(configured)
            .failure
            .is_none_or(|f| reached(f.retry, now))
    }

    /// Version `version` has started, and what the version before left was not backed up.
    pub fn missed_upgrade(&self, version: &str, why: &str, now: DateTime<Utc>) -> io::Result<()> {
        self.update(|r| {
            if !r.upgraded.insert(version.to_string()) {
                return; // It was made after all.
            }
            r.warnings.push(Warning {
                id: upgrade_warning(version),
                at: now,
                text: format!("version {version} started without a backup from before: {why}"),
                protects: None,
            });
        })
    }

    /// Whether an automatic check is due.
    pub fn due(&self, configured: Option<&Path>, now: DateTime<Utc>) -> bool {
        let r = self.current(configured);
        match (&r.failure, r.checked) {
            (Some(f), _) => reached(f.retry, now),
            (None, Some(at)) => reached(at + EVERY, now),
            (None, None) => true,
        }
    }

    /// When the next automatic check is due; `None` for at once.
    pub fn next_check(&self, configured: Option<&Path>) -> Option<DateTime<Utc>> {
        let r = self.current(configured);
        match &r.failure {
            Some(f) => Some(f.retry),
            None => r.checked.map(|c| c + EVERY),
        }
    }

    pub fn upgrade_wanted(&self, version: &str) -> bool {
        !self.record.lock().unwrap().upgraded.contains(version)
    }

    /// Records that a backup failed; the next try waits longer each time, up to an hour.
    pub fn failed(
        &self,
        configured: Option<&Path>,
        message: &str,
        now: DateTime<Utc>,
    ) -> io::Result<()> {
        self.update(|r| {
            if r.failed_in.as_deref() != configured {
                r.failure = None;
                r.failed_in = configured.map(Path::to_path_buf);
            }
            let (since, tries) = r.failure.as_ref().map_or((now, 0), |f| (f.since, f.tries));
            let wait = (FIRST_RETRY * 2i32.pow(tries.min(4))).min(EVERY);
            r.failure = Some(Failure {
                since,
                message: message.to_string(),
                tries: tries + 1,
                retry: now + wait,
            });
        })
    }

    /// The user has seen the warning of backup `id`.
    pub fn dismiss(&self, id: &str) -> io::Result<()> {
        let found = self.update(|r| {
            let n = r.warnings.len();
            r.warnings.retain(|w| w.id != id);
            r.warnings.len() < n
        })?;
        if found {
            Ok(())
        } else {
            Err(refuse(format!("backup {id} has no warning")))
        }
    }

    /// Notes what a check of backup `id` in `store` found.
    pub fn checked(&self, store: &Store, id: &str, found: Health) -> io::Result<()> {
        let ok = match found {
            Health::Good => true,
            Health::Damaged => false,
            Health::Unsure => return Ok(()),
        };
        let known = self.record();
        if known.store.as_deref() == Some(store.id()) && known.damaged.contains(id) != ok {
            return Ok(());
        }
        self.update(|r| {
            r.about(Some(store.id().to_string()));
            if ok {
                r.damaged.remove(id);
            } else {
                r.damaged.insert(id.to_string());
            }
        })
    }

    /// Writes `draft`, unless it is an automatic one that brings nothing new, then removes
    /// what no rule keeps. `now` is for the ages of old backups; a check counts from when the
    /// draft was read.
    pub fn save(
        &self,
        configured: Option<&Path>,
        mut draft: Draft,
        now: DateTime<Utc>,
    ) -> io::Result<Outcome> {
        self.save_held(configured, &mut draft, now)
    }

    /// [`Keeper::save`] for a draft the caller keeps when it fails.
    pub fn save_held(
        &self,
        configured: Option<&Path>,
        draft: &mut Draft,
        now: DateTime<Utc>,
    ) -> io::Result<Outcome> {
        let store = self.store(configured)?;
        self.replay(&store)?;
        let mut damaged = BTreeSet::new();
        let mut unreadable = BTreeSet::new();
        let mut listed: Vec<Manifest> = Vec::new();
        // What could not be read just now, and may be newer than what the draft is compared with.
        let mut unsure: BTreeMap<String, io::Error> = BTreeMap::new();
        for l in store.list()? {
            match l.manifest {
                Ok(m) => listed.push(m),
                Err(e) => {
                    unreadable.insert(l.id.clone());
                    match Health::of_error(&e) {
                        Health::Damaged => {
                            damaged.insert(l.id);
                        }
                        _ => {
                            unsure.insert(l.id, e);
                        }
                    }
                }
            }
        }
        if let Some(newest) = listed.first() {
            check_mounted(draft, newest.lists.len()).map_err(unusable)?;
        }
        // The newest one that verifies is what the new state is compared with.
        let mut before = None;
        for m in &listed {
            match store.read(&m.id) {
                Ok(v) => {
                    before = Some(v);
                    break;
                }
                Err(e) if Health::of_error(&e) == Health::Damaged => {
                    damaged.insert(m.id.clone());
                }
                Err(e) => {
                    unsure.insert(m.id.clone(), e);
                }
            }
        }
        // The next try may read it, and a loss since then must not go unnoticed. Only one try
        // waits for it: a bad spot on the disk must not stop backups for good.
        {
            let mut waited = self.waited.lock().unwrap();
            let before = std::mem::replace(&mut *waited, unsure.keys().cloned().collect());
            if let Some((_, e)) = unsure.into_iter().find(|(id, _)| !before.contains(id)) {
                return Err(e);
            }
        }
        // One whose manifest cannot be read may be the newest.
        let last = self.record().last;
        let lost = last.is_some_and(|l| unreadable.contains(&l.id));
        let is_newest = |id: &str| !lost && listed.first().is_some_and(|m| m.id == id);
        if draft.reason == Reason::Auto
            && let Some(b) = &before
            && is_newest(&b.manifest.id)
            && same(draft, &b.manifest)
        {
            self.finish(&store, None, None, damaged, draft)?;
            return Ok(Outcome::Unchanged);
        }
        draft.drop = None;
        let mut protects = None;
        if let Some(b) = &before {
            let was = Contents::of(b.manifest.lists.keys().cloned(), &b.files, self.tz);
            let is = Contents::of(draft.lists.keys().cloned(), &draft.files, self.tz);
            draft.drop = sudden_drop(&was, &is);
            if draft.drop.is_some() {
                protects = last_complete(&store, &listed, Some(&b.manifest.id));
            }
        }
        draft.after = self.record().seen.get(store.id()).copied().unwrap_or(0);
        let made = store.publish(draft).map_err(|e| match e.kind() {
            // The draft itself, such as its size: another try would end the same way.
            io::ErrorKind::InvalidInput => unusable(e),
            _ => e,
        })?;
        let warning = drop_warning(&made, protects);
        // The backup itself is good, whatever goes wrong now.
        if let Err(e) = self.finish(&store, Some(&made), warning, damaged, draft) {
            let e = format!("backups are made, but not noted down: {e}");
            eprintln!("tdo daemon: {e}");
            let _ = self.failed(configured, &e, now);
        }
        if let Err(e) = self.prune(&store, now, draft.keeps.as_deref()) {
            eprintln!("tdo daemon: cannot remove old backups: {e}");
        }
        Ok(Outcome::Made(Box::new(made)))
    }

    /// Takes note of backups that were published while the record of it was not written: a
    /// crash in between must not lose a warning, nor what it protects.
    pub fn replay(&self, store: &Store) -> io::Result<()> {
        let seen = self.record().seen.get(store.id()).copied().unwrap_or(0);
        let listed: Vec<Manifest> = store
            .list()?
            .into_iter()
            .filter_map(|l| l.manifest.ok())
            .collect();
        if listed.first().is_none_or(|m| m.sequence <= seen) {
            return Ok(());
        }
        let mut warnings = Vec::new();
        for (i, m) in listed.iter().enumerate().rev() {
            if m.sequence > seen && m.drop.is_some() {
                let protects = last_complete(store, &listed[i + 1..], None);
                warnings.extend(drop_warning(m, protects).map(|w| (m.sequence, w)));
            }
        }
        self.update(|r| {
            r.about(Some(store.id().to_string()));
            // Meanwhile a backup being made may have noted them.
            let seen = r.seen.get(store.id()).copied().unwrap_or(0);
            if listed[0].sequence <= seen {
                return;
            }
            for m in listed.iter().filter(|m| m.sequence > seen) {
                note_upgrade(r, m);
            }
            let news = warnings.into_iter().filter(|(n, _)| *n > seen);
            r.warnings.extend(news.map(|(_, w)| w));
            r.last = Some(Brief::of(&listed[0]));
            r.seen.insert(store.id().to_string(), listed[0].sequence);
        })
    }

    fn finish(
        &self,
        store: &Store,
        made: Option<&Manifest>,
        warning: Option<Warning>,
        damaged: BTreeSet<String>,
        draft: &Draft,
    ) -> io::Result<()> {
        self.update(|r| {
            r.about(Some(store.id().to_string()));
            r.checked = Some(draft.created);
            r.failure = None;
            r.incomplete = draft.incomplete.clone();
            // A check of the store may have noted it already, and the user dismissed its warning.
            let seen = r.seen.get(store.id()).copied().unwrap_or(0);
            if let Some(m) = made.filter(|m| m.sequence > seen) {
                r.last = Some(Brief::of(m));
                r.seen.insert(store.id().to_string(), m.sequence);
                note_upgrade(r, m);
                r.warnings.extend(warning);
            }
            r.damaged.extend(damaged);
        })?;
        self.summarize(store)
    }

    /// Brings the numbers in line with what is in the store now.
    pub fn summarize(&self, store: &Store) -> io::Result<()> {
        // Everything is read before the record is taken: a slow disk must not hold it.
        let all = store.list()?;
        let known = self.record();
        let there: BTreeSet<&str> = all.iter().map(|l| l.id.as_str()).collect();
        let ok: Vec<&Manifest> = all
            .iter()
            .filter_map(|l| l.manifest.as_ref().ok())
            .collect();
        let bytes = ok.iter().flat_map(|m| m.files.values()).map(|f| f.size);
        let mut next = known.clone();
        next.store = Some(store.id().to_string());
        next.count = all.len();
        next.bytes = bytes.sum();
        next.last = ok.first().map(|m| Brief::of(m));
        next.damaged.retain(|id| there.contains(id.as_str()));
        next.complete = ok
            .iter()
            .find(|m| whole(m) && !next.damaged.contains(&m.id))
            .map(|m| Brief::of(m));
        if next == known {
            return Ok(());
        }
        self.update(|r| {
            r.about(next.store);
            r.count = next.count;
            r.bytes = next.bytes;
            r.last = next.last;
            r.complete = next.complete;
            r.damaged.retain(|id| there.contains(id.as_str()));
        })
    }

    fn prune(&self, store: &Store, now: DateTime<Utc>, keep: Option<&str>) -> io::Result<()> {
        let all: Vec<Manifest> = store
            .list()?
            .into_iter()
            .filter_map(|l| l.manifest.ok())
            .collect();
        let pins = self
            .record()
            .warnings
            .into_iter()
            .filter_map(|w| w.protects)
            .chain(keep.map(str::to_string))
            .collect();
        let p = plan(&all, now, self.tz, &pins, &mut |id| {
            Health::of(&store.read(id))
        });
        for id in &p.damaged {
            self.checked(store, id, Health::Damaged)?;
        }
        for id in &p.remove {
            store.remove(id)?;
        }
        if !p.remove.is_empty() {
            eprintln!("tdo daemon: removed {} old backups", p.remove.len());
        }
        self.summarize(store)
    }
}

fn whole(m: &Manifest) -> bool {
    m.incomplete.is_empty() && m.tasks() > 0
}

/// The newest of `listed` that is complete and not known to be damaged; `good` reads well.
fn last_complete(store: &Store, listed: &[Manifest], good: Option<&str>) -> Option<String> {
    listed
        .iter()
        .filter(|m| whole(m))
        .find(|m| good == Some(&m.id) || Health::of(&store.read(&m.id)) != Health::Damaged)
        .map(|m| m.id.clone())
}

fn drop_warning(m: &Manifest, protects: Option<String>) -> Option<Warning> {
    Some(Warning {
        id: m.id.clone(),
        at: m.created,
        text: format!("many tasks are suddenly gone: {}", m.drop.as_ref()?),
        protects,
    })
}

fn upgrade_warning(version: &str) -> String {
    format!("upgrade-{version}")
}

fn note_upgrade(r: &mut Record, m: &Manifest) {
    if m.reason == Reason::Upgrade {
        r.upgraded.insert(m.version.clone());
        let id = upgrade_warning(&m.version);
        r.warnings.retain(|w| w.id != id);
    }
}

/// The draft can never become a backup, however often it is tried.
#[derive(Debug)]
struct Unusable(String);

impl std::fmt::Display for Unusable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Unusable {}

fn unusable(e: io::Error) -> io::Error {
    io::Error::other(Unusable(e.to_string()))
}

/// Whether [`Keeper::save_held`] failed because of the draft, not of where it should go.
pub fn is_unusable(e: &io::Error) -> bool {
    e.get_ref().is_some_and(|i| i.is::<Unusable>())
}

/// Whether the backup already holds exactly this.
fn same(d: &Draft, m: &Manifest) -> bool {
    d.lists == m.lists
        && d.incomplete == m.incomplete
        && d.files.len() == m.files.len()
        && d.files.iter().all(|(n, b)| {
            m.files
                .get(n)
                .is_some_and(|f| f.size == b.len() as u64 && f.sha256 == sha256(b))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_loss_that_a_check_noted_first_is_not_reported_again() {
        let tmp = tempfile::tempdir().unwrap();
        let state = tmp.path().join("state/vdirs/x");
        let vdir = tmp.path().join("vdir");
        fs::create_dir_all(&vdir).unwrap();
        let k = Keeper::open(&vdir, &state, &tmp.path().join("state"), Tz::UTC).unwrap();
        let store = k.store(None).unwrap();
        let mut draft = Draft::new(Reason::Auto, DateTime::UNIX_EPOCH);
        draft.drop = Some("15 of 20 tasks".into());
        let made = store.publish(&draft).unwrap();
        // A check of the store comes between the backup and the note about it.
        k.replay(&store).unwrap();
        k.dismiss(&made.id).unwrap();
        let warning = drop_warning(&made, None);
        assert!(warning.is_some());
        k.finish(&store, Some(&made), warning, BTreeSet::new(), &draft)
            .unwrap();
        assert_eq!(k.record().warnings, []);
        assert_eq!(k.record().last, Some(Brief::of(&made)));
    }
}
