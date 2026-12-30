//! The sync manifest (`<state>/sync/manifest.json`): per collection, the vdir files
//! (`<coll>/<file>.ics`) as of the last run in which that collection counted. It is the
//! evidence the runner needs before it forces an emptied list on its own: only when the
//! journal removed every one of those files did Twydo empty the list.
//!
//! A list emptied on the server is never synced cleanly again until it is applied, so its
//! record could never be rebuilt once lost: the manifest marks it `held` and keeps it
//! through failed and killed runs until a run syncs the list again.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};

use super::status::CollState;
use crate::config::StorageFormat;
use crate::store::fsio::write_atomic;
use crate::store::journal::{Entry, RESTORE};

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Manifest {
    /// Collection id → its files, sorted.
    pub lists: BTreeMap<String, Vec<String>>,
    /// Lists emptied on the server whose record is kept until a run syncs them again.
    pub held: BTreeSet<String>,
    /// Lists found emptied on the server by a run that saw no list well there, which looks
    /// like a server that lost its data. A list that syncs well beside them later does not make
    /// that a clean-up, so none of them is forced automatically until a run syncs it again.
    pub all_emptied: BTreeSet<String>,
    /// For lists whose last run was not clean: the files of the last clean one, and those
    /// seen since. The server may still have each of them. It only says what must come back
    /// with a list that vanished here (task backups design, section 9), never what may be
    /// deleted.
    pub known: BTreeMap<String, Vec<String>>,
    /// The same lists with the files of the last clean run only. A list that is well and still
    /// has one of them is a sign that the server did not lose its data (see
    /// [`Manifest::had_before`]).
    pub last_clean: BTreeMap<String, Vec<String>>,
    /// The storage format the evidence was recorded under (absent on disk means legacy).
    /// Evidence from the other format authorizes no automatic force-delete.
    pub storage: StorageFormat,
}

/// The file format: `{"lists": {...}, "held": [...]}`, or the plain map of `lists` that
/// earlier versions wrote (nothing held).
#[derive(serde::Serialize, serde::Deserialize)]
#[serde(untagged)]
enum OnDisk {
    Current {
        lists: BTreeMap<String, Vec<String>>,
        #[serde(default)]
        held: BTreeSet<String>,
        /// Absent in files of 0.11.0 and earlier.
        #[serde(default)]
        all_emptied: Option<BTreeSet<String>>,
        #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
        known: BTreeMap<String, Vec<String>>,
        #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
        last_clean: BTreeMap<String, Vec<String>>,
        #[serde(default, skip_serializing_if = "StorageFormat::is_legacy")]
        storage: StorageFormat,
    },
    Plain(BTreeMap<String, Vec<String>>),
}

impl Manifest {
    /// `<state>/sync/manifest.json`.
    pub fn path(state: &Path) -> PathBuf {
        state.join("sync").join("manifest.json")
    }

    /// Reads `<state>/sync/manifest.json`; a missing file is an empty manifest.
    pub fn load(state: &Path) -> io::Result<Manifest> {
        let path = Manifest::path(state);
        match fs::read(&path) {
            Ok(bytes) => match serde_json::from_slice(&bytes) {
                Ok(OnDisk::Current {
                    lists,
                    held,
                    all_emptied,
                    known,
                    last_clean,
                    storage,
                }) => Ok(Manifest {
                    lists,
                    // An earlier version did not say why. Several at once may be a server that
                    // lost its data.
                    all_emptied: all_emptied.unwrap_or_else(|| match held.len() {
                        0 | 1 => BTreeSet::new(),
                        _ => held.clone(),
                    }),
                    held,
                    known,
                    last_clean,
                    storage,
                }),
                Ok(OnDisk::Plain(lists)) => Ok(Manifest {
                    lists,
                    held: BTreeSet::new(),
                    all_emptied: BTreeSet::new(),
                    known: BTreeMap::new(),
                    last_clean: BTreeMap::new(),
                    storage: StorageFormat::Legacy,
                }),
                Err(e) => Err(io::Error::new(io::ErrorKind::InvalidData, e)),
            },
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Manifest::default()),
            Err(e) => Err(e),
        }
    }

    /// Writes `<state>/sync/manifest.json` atomically as pretty JSON.
    pub fn save(&self, state: &Path) -> io::Result<()> {
        fs::create_dir_all(state.join("sync"))?;
        let on_disk = OnDisk::Current {
            lists: self.lists.clone(),
            held: self.held.clone(),
            all_emptied: Some(self.all_emptied.clone()),
            known: self.known.clone(),
            last_clean: self.last_clean.clone(),
            storage: self.storage,
        };
        let mut json = serde_json::to_string_pretty(&on_disk).map_err(io::Error::other)?;
        json.push('\n');
        write_atomic(&Manifest::path(state), json.as_bytes())
    }

    /// Replaces the entry of each of `colls` with a fresh listing of its directory in
    /// `vdir` (a missing directory lists nothing). Names that are not a plain directory
    /// name are skipped.
    pub fn refresh<'a>(
        &mut self,
        vdir: &Path,
        colls: impl IntoIterator<Item = &'a str>,
    ) -> io::Result<()> {
        for coll in colls {
            if !plain_name(coll) {
                continue;
            }
            self.lists.insert(coll.to_string(), listing(vdir, coll)?);
        }
        Ok(())
    }

    /// Only the held records: what a run keeps on disk while vdirsyncer runs, so that a run
    /// that never reaches its update loses every record but those. The others are still
    /// `known`.
    pub fn held_only(&self) -> Manifest {
        let mut known = self.known.clone();
        let mut last_clean = self.last_clean.clone();
        for (c, f) in &self.lists {
            known.entry(c.clone()).or_insert_with(|| f.clone());
            last_clean.insert(c.clone(), f.clone());
        }
        Manifest {
            known,
            last_clean,
            lists: self
                .lists
                .iter()
                .filter(|(c, _)| self.held.contains(*c))
                .map(|(c, f)| (c.clone(), f.clone()))
                .collect(),
            held: self.held.clone(),
            all_emptied: self.all_emptied.clone(),
            storage: self.storage,
        }
    }

    /// Brings the manifest up to date after a run that reached vdirsyncer, from the run's
    /// collection `states`.
    ///
    /// A record is held while its list stays emptied on the server: from a run that reports
    /// it `EmptiedRemote` until a run reports it `Ok` or `Conflict`, through errors, failed
    /// and killed runs. vdirsyncer transfers nothing in an emptied list, and whatever a run
    /// that got further downloads into it is a file the record lacks, which holds the list.
    ///
    /// The mark `all_emptied` ends the same way, but only after a run whose reach is known.
    ///
    /// Otherwise, when the run's reach is unknown (`uncertain`: it timed out, was killed,
    /// printed errors of its own or failed without a word), every entry is dropped except those
    /// of `EmptiedLocal` collections. When it is known, `Ok` and `Conflict` collections are re-listed and
    /// `Error` ones dropped: a failed run may have downloaded tasks the old listing lacks.
    /// `EmptiedLocal` and `EmptiedRemote` keep their entry: vdirsyncer stops on an emptied
    /// collection before it transfers anything in it.
    pub fn update(
        &mut self,
        vdir: &Path,
        states: &BTreeMap<String, CollState>,
        uncertain: bool,
    ) -> io::Result<()> {
        self.remember(vdir, states, uncertain)?;
        // A run cut short may name a list it did not finish.
        if !uncertain {
            self.all_emptied
                .retain(|c| !matches!(states.get(c), Some(CollState::Ok | CollState::Conflict)));
        }
        self.held = self
            .lists
            .keys()
            .filter(|c| match states.get(*c) {
                Some(CollState::EmptiedRemote) => true,
                Some(CollState::Ok | CollState::Conflict) => false,
                _ => self.held.contains(*c),
            })
            .cloned()
            .collect();
        if uncertain {
            let held = &self.held;
            self.lists
                .retain(|c, _| held.contains(c) || states.get(c) == Some(&CollState::EmptiedLocal));
            return Ok(());
        }
        for (c, s) in states {
            if matches!(s, CollState::Error { .. }) && !self.held.contains(c) {
                self.lists.remove(c);
            }
        }
        self.refresh(
            vdir,
            states
                .iter()
                .filter(|(_, s)| matches!(s, CollState::Ok | CollState::Conflict))
                .map(|(c, _)| c.as_str()),
        )
    }

    /// Keeps in `known` and `last_clean` the lists that this run did not sync cleanly.
    fn remember(
        &mut self,
        vdir: &Path,
        states: &BTreeMap<String, CollState>,
        uncertain: bool,
    ) -> io::Result<()> {
        let mut known = std::mem::take(&mut self.known);
        for (c, files) in &self.lists {
            known.entry(c.clone()).or_insert_with(|| files.clone());
            self.last_clean.insert(c.clone(), files.clone());
        }
        for (c, files) in known {
            let clean = matches!(states.get(&c), Some(CollState::Ok | CollState::Conflict));
            if clean && !uncertain {
                self.last_clean.remove(&c);
                continue;
            }
            // What the run brought before it failed.
            let mut all: BTreeSet<String> = files.into_iter().collect();
            if plain_name(&c) {
                all.extend(listing(vdir, &c)?);
            }
            self.known.insert(c, all.into_iter().collect());
        }
        Ok(())
    }

    /// Whether a file that `coll` had after its last clean run is still in `vdir`.
    pub fn had_before(&self, vdir: &Path, coll: &str) -> bool {
        let files = self.lists.get(coll).or(self.last_clean.get(coll));
        files.is_some_and(|files| files.iter().any(|f| vdir.join(f).is_file()))
    }

    /// The files of `coll` that the server may still have and Twydo did not remove (see
    /// [`Manifest::emptied_by`] for `pending`); `None` when that is not known.
    pub fn expected(&self, coll: &str, pending: &[Entry]) -> Option<BTreeSet<String>> {
        let files = self.known.get(coll).or(self.lists.get(coll))?;
        let there = files.iter().filter(|f| !removed_by(f, pending));
        Some(there.cloned().collect())
    }

    /// Whether `pending` (in commit order, as [`crate::store::journal::Journal::pending`]
    /// returns it) accounts for `coll` being empty: the manifest lists at least one file
    /// for it, and the last pending write to each of them removed it. No entry for the
    /// collection means no evidence.
    pub fn emptied_by(&self, coll: &str, pending: &[Entry]) -> bool {
        let Some(files) = self.lists.get(coll) else {
            return false;
        };
        !files.is_empty() && files.iter().all(|f| removed_by(f, pending))
    }

    /// Whether every `.ics` file now in `vdir/coll` (plain files, not dot-files: the
    /// listing [`Manifest::refresh`] makes) is one the manifest lists for it. `None` when
    /// the manifest has no entry for `coll`. A file the manifest lacks is a task that was
    /// never synced: emptying the list on the server would lose it.
    pub fn covers_local(&self, vdir: &Path, coll: &str) -> io::Result<Option<bool>> {
        let Some(files) = self.lists.get(coll) else {
            return Ok(None);
        };
        if !plain_name(coll) {
            return Ok(Some(false));
        }
        match fs::read_dir(vdir.join(coll)) {
            Ok(dir) => {
                for d in dir {
                    let d = d?;
                    let Some(name) = d.file_name().to_str().map(str::to_string) else {
                        continue;
                    };
                    if name.starts_with('.') || !name.ends_with(".ics") {
                        continue;
                    }
                    if d.file_type()?.is_file() && !files.contains(&format!("{coll}/{name}")) {
                        return Ok(Some(false));
                    }
                }
                Ok(Some(true))
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Some(true)),
            Err(e) => Err(e),
        }
    }
}

/// Whether the last pending write to `file` removed it. A restore that was undone counts for
/// nothing, neither of the two: the file is gone for the reason it was gone before.
fn removed_by(file: &str, pending: &[Entry]) -> bool {
    let mut undone: BTreeSet<&str> = BTreeSet::new();
    for e in pending.iter().rev() {
        let Some(w) = e.writes.iter().rfind(|w| w.path == file) else {
            continue;
        };
        if undone.contains(e.id.as_str()) {
            continue;
        }
        match &e.inverse_of {
            Some(restore) if e.kind == RESTORE && w.after.is_none() => {
                undone.insert(restore);
            }
            _ => return w.after.is_none(),
        }
    }
    false
}

/// The task files of list `coll` as `<coll>/<file>`, sorted; none without its directory.
fn listing(vdir: &Path, coll: &str) -> io::Result<Vec<String>> {
    let dir = match fs::read_dir(vdir.join(coll)) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        r => r?,
    };
    let mut files = Vec::new();
    for d in dir {
        let d = d?;
        let Some(name) = d.file_name().to_str().map(str::to_string) else {
            continue;
        };
        if name.starts_with('.') || !name.ends_with(".ics") {
            continue;
        }
        if d.file_type()?.is_file() {
            files.push(format!("{coll}/{name}"));
        }
    }
    files.sort();
    Ok(files)
}

fn plain_name(s: &str) -> bool {
    let mut c = Path::new(s).components();
    matches!((c.next(), c.next()), (Some(Component::Normal(_)), None))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::journal::{Stage, Write};
    use chrono::{TimeZone, Utc};

    fn entry(id: &str, writes: &[(&str, Option<&str>)]) -> Entry {
        Entry {
            bulk: None,
            cut: false,
            notices: Vec::new(),
            format: 1,
            id: id.into(),
            created: Utc.with_ymd_and_hms(2026, 11, 1, 10, 0, 0).unwrap(),
            kind: "delete".into(),
            uids: vec![],
            stage: Stage::Applied,
            inverse_of: None,
            from_queue: None,
            request: None,
            synced: None,
            holds: Vec::new(),
            family: None,
            families: Vec::new(),
            writes: writes
                .iter()
                .map(|(p, a)| Write {
                    path: (*p).into(),
                    before: Some("x".into()),
                    after: a.map(str::to_string),
                })
                .collect(),
            storage: Default::default(),
        }
    }

    fn manifest(files: &[&str]) -> Manifest {
        let mut m = Manifest::default();
        m.lists
            .insert("c1".into(), files.iter().map(|f| f.to_string()).collect());
        m
    }

    #[test]
    fn every_file_removed_by_the_journal_counts() {
        let m = manifest(&["c1/a.ics", "c1/b.ics"]);
        let p = [
            entry("1", &[("c1/a.ics", None)]),
            entry("2", &[("c1/b.ics", None), ("c2/x.ics", Some("y"))]),
        ];
        assert!(m.emptied_by("c1", &p));
    }

    #[test]
    fn a_file_not_in_the_journal_does_not_count() {
        let m = manifest(&["c1/a.ics", "c1/b.ics", "c1/c.ics"]);
        let p = [entry("1", &[("c1/a.ics", None)])];
        assert!(!m.emptied_by("c1", &p));
    }

    #[test]
    fn a_file_written_again_after_its_removal_does_not_count() {
        let m = manifest(&["c1/a.ics"]);
        let p = [
            entry("1", &[("c1/a.ics", None)]),
            entry("2", &[("c1/a.ics", Some("back"))]),
        ];
        assert!(!m.emptied_by("c1", &p));
    }

    #[test]
    fn no_or_empty_entry_is_no_evidence() {
        let p = [entry("1", &[("c1/a.ics", None)])];
        assert!(!Manifest::default().emptied_by("c1", &p));
        assert!(!manifest(&[]).emptied_by("c1", &p));
    }

    #[test]
    fn update_drops_failed_collections_and_keeps_emptied_ones() {
        let dir = tempfile::tempdir().unwrap();
        let vdir = dir.path().join("vdir");
        fs::create_dir_all(vdir.join("ok")).unwrap();
        fs::write(vdir.join("ok/n.ics"), "x").unwrap();
        let mut m = Manifest::default();
        for c in ["ok", "err", "el", "er", "other"] {
            m.lists.insert(c.into(), vec![format!("{c}/a.ics")]);
        }
        let states: BTreeMap<String, CollState> = [
            ("ok", CollState::Ok),
            (
                "err",
                CollState::Error {
                    message: "x".into(),
                },
            ),
            ("el", CollState::EmptiedLocal),
            ("er", CollState::EmptiedRemote),
        ]
        .into_iter()
        .map(|(c, s)| (c.to_string(), s))
        .collect();
        let mut clean = m.clone();
        clean.update(&vdir, &states, false).unwrap();
        assert_eq!(
            clean.lists.keys().collect::<Vec<_>>(),
            ["el", "er", "ok", "other"]
        );
        assert_eq!(clean.lists["ok"], vec!["ok/n.ics".to_string()]);
        assert_eq!(clean.lists["el"], vec!["el/a.ics".to_string()]);
        m.update(&vdir, &states, true).unwrap();
        assert_eq!(m.lists.keys().collect::<Vec<_>>(), ["el", "er"]);
    }

    fn states(list: &[(&str, CollState)]) -> BTreeMap<String, CollState> {
        list.iter()
            .map(|(c, s)| (c.to_string(), s.clone()))
            .collect()
    }

    /// Issue #159: a list emptied on the server keeps its record through every run that
    /// does not sync it again, or it could never be applied automatically.
    #[test]
    fn record_of_a_list_emptied_on_the_server_is_held_until_it_syncs() {
        let dir = tempfile::tempdir().unwrap();
        let vdir = dir.path().join("vdir");
        fs::create_dir_all(vdir.join("er")).unwrap();
        fs::write(vdir.join("er/new.ics"), "x").unwrap();
        let mut m = Manifest::default();
        m.lists.insert("er".into(), vec!["er/a.ics".into()]);
        m.lists.insert("ok".into(), vec!["ok/a.ics".into()]);
        let record = vec!["er/a.ics".to_string()];
        let error = CollState::Error {
            message: "x".into(),
        };

        m.update(&vdir, &states(&[("er", CollState::EmptiedRemote)]), false)
            .unwrap();
        assert_eq!(m.held, BTreeSet::from(["er".to_string()]));
        // Uncertain runs: one that reported it emptied, one that never reached it.
        m.update(&vdir, &states(&[("er", CollState::EmptiedRemote)]), true)
            .unwrap();
        m.update(&vdir, &states(&[]), true).unwrap();
        // An error in it, in a run that is otherwise clean, and in an uncertain one.
        m.update(&vdir, &states(&[("er", error.clone())]), false)
            .unwrap();
        m.update(&vdir, &states(&[("er", error)]), true).unwrap();
        assert_eq!(m.lists.keys().collect::<Vec<_>>(), ["er"]);
        assert_eq!(m.lists["er"], record);
        assert_eq!(m.held, BTreeSet::from(["er".to_string()]));

        m.update(&vdir, &states(&[("er", CollState::Ok)]), false)
            .unwrap();
        assert_eq!(m.lists["er"], vec!["er/new.ics".to_string()]);
        assert!(m.held.is_empty());
    }

    #[test]
    fn emptied_on_the_server_without_a_record_holds_nothing() {
        let mut m = Manifest::default();
        m.update(
            Path::new("/nonexistent"),
            &states(&[("er", CollState::EmptiedRemote)]),
            false,
        )
        .unwrap();
        assert_eq!(m, Manifest::default());
    }

    #[test]
    fn held_only_keeps_held_records() {
        let mut m = manifest(&["c1/a.ics"]);
        m.lists.insert("c2".into(), vec!["c2/a.ics".into()]);
        m.held.insert("c2".into());
        let held = m.held_only();
        assert_eq!(held.lists.keys().collect::<Vec<_>>(), ["c2"]);
        assert_eq!(held.held, m.held);
    }

    #[test]
    fn several_lists_held_by_an_earlier_version_count_as_emptied_all_at_once() {
        let d = tempfile::tempdir().unwrap();
        fs::create_dir_all(d.path().join("sync")).unwrap();
        let load = |text: &str| {
            fs::write(Manifest::path(d.path()), text).unwrap();
            Manifest::load(d.path()).unwrap().all_emptied
        };
        let both = r#"{"lists": {"c1": [], "c2": []}, "held": ["c1", "c2"]"#;
        assert_eq!(load(&format!("{both}}}")).len(), 2);
        assert!(load(r#"{"lists": {"c1": []}, "held": ["c1"]}"#).is_empty());
        // This version says so itself.
        assert!(load(&format!("{both}, \"all_emptied\": []}}")).is_empty());
    }

    #[test]
    fn held_round_trips_and_the_plain_format_still_loads() {
        let dir = tempfile::tempdir().unwrap();
        let mut m = manifest(&["c1/a.ics"]);
        m.held.insert("c1".into());
        m.save(dir.path()).unwrap();
        assert_eq!(Manifest::load(dir.path()).unwrap(), m);
        fs::write(
            Manifest::path(dir.path()),
            r#"{"c1": ["c1/a.ics"], "lists": []}"#,
        )
        .unwrap();
        let plain = Manifest::load(dir.path()).unwrap();
        assert_eq!(plain.lists["c1"], vec!["c1/a.ics".to_string()]);
        assert_eq!(plain.lists["lists"], Vec::<String>::new());
        assert!(plain.held.is_empty());
    }

    #[test]
    fn refresh_lists_ics_files_and_round_trips() {
        let dir = tempfile::tempdir().unwrap();
        let vdir = dir.path().join("vdir");
        fs::create_dir_all(vdir.join("c1")).unwrap();
        fs::write(vdir.join("c1/b.ics"), "x").unwrap();
        fs::write(vdir.join("c1/a.ics"), "x").unwrap();
        fs::write(vdir.join("c1/.a.ics.tmp"), "x").unwrap();
        fs::write(vdir.join("c1/displayname"), "x").unwrap();
        let mut m = Manifest::default();
        m.lists.insert("old".into(), vec!["old/z.ics".into()]);
        m.refresh(&vdir, ["c1", "gone", "../x"]).unwrap();
        assert_eq!(
            m.lists["c1"],
            vec!["c1/a.ics".to_string(), "c1/b.ics".to_string()]
        );
        assert_eq!(m.lists["gone"], Vec::<String>::new());
        assert!(!m.lists.contains_key("../x"));
        assert_eq!(m.lists["old"], vec!["old/z.ics".to_string()]);
        let state = dir.path().join("state");
        m.save(&state).unwrap();
        assert_eq!(Manifest::load(&state).unwrap(), m);
        assert_eq!(
            Manifest::load(&dir.path().join("none")).unwrap(),
            Manifest::default()
        );
    }

    #[test]
    fn covers_local_compares_the_directory_with_the_listing() {
        let dir = tempfile::tempdir().unwrap();
        let vdir = dir.path();
        fs::create_dir_all(vdir.join("c1")).unwrap();
        let m = manifest(&["c1/a.ics", "c1/b.ics"]);
        assert_eq!(m.covers_local(vdir, "c2").unwrap(), None);
        fs::write(vdir.join("c1/a.ics"), "x").unwrap();
        assert_eq!(m.covers_local(vdir, "c1").unwrap(), Some(true));
        fs::write(vdir.join("c1/.new.ics.tmp"), "x").unwrap();
        fs::write(vdir.join("c1/.new.ics"), "x").unwrap();
        assert_eq!(m.covers_local(vdir, "c1").unwrap(), Some(true));
        fs::write(vdir.join("c1/new.ics"), "x").unwrap();
        assert_eq!(m.covers_local(vdir, "c1").unwrap(), Some(false));
    }
}
