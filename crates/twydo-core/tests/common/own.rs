//! A temporary new-format vdir for the write tests: a copy of a synthetic fixture, a
//! configuration bound to the new storage format and the per-session [`Store`].
#![allow(dead_code)]

use std::fs;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use twydo_core::compat::Matrix;
use twydo_core::config::{Config, StorageFormat};
use twydo_core::model::Task;
use twydo_core::store::journal::{Entry, Journal, Stage, new_op_id};
use twydo_core::views::Snapshot;

use super::store::Store;

pub struct OwnEnv {
    _tmp: tempfile::TempDir,
    pub vdir: PathBuf,
    pub state: PathBuf,
    pub cfg: Config,
}

fn copy_dir(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for e in fs::read_dir(from).unwrap() {
        let p = e.unwrap().path();
        let dest = to.join(p.file_name().unwrap());
        if p.is_dir() {
            copy_dir(&p, &dest);
        } else {
            fs::copy(&p, dest).unwrap();
        }
    }
}

impl OwnEnv {
    /// The shared synthetic vdir, `tests/data/own/vdir`.
    pub fn new() -> OwnEnv {
        OwnEnv::from_fixture("vdir")
    }

    /// A copy of `tests/data/own/<fixture>`.
    pub fn from_fixture(fixture: &str) -> OwnEnv {
        let src = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/data/own")
            .join(fixture);
        let tmp = tempfile::tempdir().unwrap();
        let vdir = tmp.path().join("vdir");
        copy_dir(&src, &vdir);
        OwnEnv::at(tmp, vdir)
    }

    /// A vdir written from `(list, file stem, whole resource text)`.
    pub fn from_files(files: &[(&str, &str, &str)]) -> OwnEnv {
        let tmp = tempfile::tempdir().unwrap();
        let vdir = tmp.path().join("vdir");
        for (list, stem, text) in files {
            let d = vdir.join(list);
            fs::create_dir_all(&d).unwrap();
            fs::write(d.join(format!("{stem}.ics")), text).unwrap();
        }
        OwnEnv::at(tmp, vdir)
    }

    fn at(tmp: tempfile::TempDir, vdir: PathBuf) -> OwnEnv {
        let state = tmp.path().join("state");
        let mut cfg = Config::with_vdir(vdir.clone());
        cfg.storage.format = StorageFormat::New;
        cfg.timezone = Some("Europe/Warsaw".to_string());
        cfg.state_dir = Some(state.clone());
        let state = twydo_core::store::vdir_state_dir(&state, &vdir).unwrap_or(state);
        OwnEnv {
            _tmp: tmp,
            vdir,
            state,
            cfg,
        }
    }

    /// The vdir as it is now, read in the new format.
    pub fn snap(&self) -> Snapshot {
        let report =
            twydo_core::vdir::load_as(&self.vdir, StorageFormat::New, self.cfg.tz()).unwrap();
        assert!(report.errors.is_empty(), "{:?}", report.errors);
        Snapshot::new(report, self.cfg.clone())
    }

    /// A store (writer and history) on this vdir, after recovery.
    pub fn store(&self) -> Store {
        Store::open_with(&self.cfg, Matrix::embedded().clone())
            .unwrap()
            .0
    }

    /// The text of the resource at vdir-relative `rel`.
    pub fn file(&self, rel: &str) -> String {
        fs::read_to_string(self.vdir.join(rel)).unwrap()
    }

    /// Whether the resource at `rel` exists.
    pub fn exists(&self, rel: &str) -> bool {
        self.vdir.join(rel).exists()
    }

    /// A crash in the middle of applying `entry`: it is prepared in the journal under a new id
    /// and only its first `applied` writes reach the vdir. Returns the id.
    pub fn crash_during(&self, entry: &Entry, applied: usize, now: DateTime<Utc>) -> String {
        let mut e = entry.clone();
        e.id = new_op_id(now);
        e.stage = Stage::Prepared;
        Journal::open(&self.state).unwrap().prepare(&e).unwrap();
        for w in e.writes.iter().take(applied) {
            let path = self.vdir.join(&w.path);
            match &w.after {
                Some(text) => fs::write(path, text).unwrap(),
                None => fs::remove_file(path).unwrap(),
            }
        }
        e.id
    }

    /// The task with `uid` in the current snapshot.
    pub fn task(&self, uid: &str) -> Task {
        let s = self.snap();
        s.tasks[s.find(uid).unwrap_or_else(|| panic!("no task {uid}"))].clone()
    }

    /// The vdir-relative paths of every resource, sorted.
    pub fn files(&self) -> Vec<String> {
        let mut out = Vec::new();
        for list in fs::read_dir(&self.vdir).unwrap() {
            let list = list.unwrap().path();
            for f in fs::read_dir(&list).unwrap() {
                let f = f.unwrap().path();
                if f.extension().is_some_and(|x| x == "ics") {
                    out.push(format!(
                        "{}/{}",
                        list.file_name().unwrap().to_string_lossy(),
                        f.file_name().unwrap().to_string_lossy()
                    ));
                }
            }
        }
        out.sort();
        out
    }
}
