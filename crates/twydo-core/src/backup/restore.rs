//! Putting missing tasks back (task backups design, section 8). [`plan`] is pure: it says what
//! each task is and what would be written, and its digest names everything it relied on, so
//! that a second plan made under the vdir lock proves that nothing changed since the preview.
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::io;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Duration, Utc};
use chrono_tz::Tz;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::capture::{EVERYTHING, read_vdir};
use super::compare::{FieldChange, Side, fields, list_id, may_have_moved, parent};
use super::copy::{copy_uid, rewrite};
use super::overview::resolve;
use super::store::{Store, Verified, is_damage, sha256};
use crate::config::StorageFormat;
use crate::conflicts::{ConflictState, ConflictStore};
use crate::model::{Status, Task};
use crate::store::journal::{
    Entry, FORMAT, FamilyGuard, Journal, RESTORE, Stage, Write, new_op_id,
};
use crate::store::queue::Prepared;
use crate::store::{Ctx, Locked, WriteError};
use crate::sync::manifest::Manifest as SyncManifest;
use crate::sync::status::{CollState, SyncStatus};
use crate::vdir::LoadReport;

/// What to restore: exactly one of the three.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[schemars(rename = "RestoreSelection")]
pub struct Selection {
    /// UIDs.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tasks: Vec<String>,
    /// A collection id or a unique list name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub list: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub all: bool,
    /// Also put back the old version of tasks that changed. Those completed, reopened or
    /// repeated since only when named in `tasks`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub changed: bool,
    /// With `changed`: also those completed, reopened or repeated since, without naming them.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub rewind: bool,
    /// Also replace files that cannot be read now, and tasks that can no longer be edited.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub replace_damaged: bool,
    /// A list that exists now, by id or unique name: the tasks are copied there under new UIDs
    /// (design, section 8.5). Not with `all`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<String>,
}

/// The backup to restore from.
pub struct Source {
    pub backup: Verified,
    /// Task files that do not match their hash, `<collection>/<file>`.
    pub damaged: Vec<String>,
    /// The name of a list is damaged: a name may now stand for the wrong one.
    pub names_damaged: bool,
    /// The backup folder, when the user named one.
    pub store: Option<Folder>,
}

/// A backup folder named by the user.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[schemars(rename = "RestoreFolder")]
pub struct Folder {
    /// Without links.
    pub path: PathBuf,
    /// Whether it is the one Twydo writes its backups to.
    pub own: bool,
}

impl Source {
    /// Reads backup `name` (or `latest`). A file that is lost or altered is left out. Any other
    /// trouble is an error, as is a damaged manifest: the disk may be going away.
    pub fn read(store: &Store, name: &str) -> io::Result<Source> {
        let mut damaged = Vec::new();
        let mut names_damaged = false;
        let backup = store.read_with(&resolve(store, name)?, &mut |file, e| {
            if !is_damage(&e) {
                return Err(e);
            }
            names_damaged |= file.ends_with("/displayname");
            if let Some(rel) = file.strip_prefix("data/").filter(|f| f.ends_with(".ics")) {
                damaged.push(rel.to_string());
            }
            Ok(())
        })?;
        Ok(Source {
            backup,
            damaged,
            names_damaged,
            store: None,
        })
    }
}

/// Why nothing may be written to a list.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Held {
    /// The server lost it and the files here are still there.
    OnServer,
    /// Its files vanished here, not through Twydo. What the server may still have, if that is
    /// known.
    Here(Option<BTreeSet<String>>),
}

/// The tasks as they are now.
pub struct Now {
    /// Task files per collection.
    pub lists: BTreeMap<String, u32>,
    /// Under a backup's names.
    pub files: BTreeMap<String, Vec<u8>>,
    /// Path and UID of each unresolved conflict.
    conflicts: Vec<(String, String)>,
    held: BTreeMap<String, Held>,
}

impl Now {
    /// Call under the vdir lock, after recovery.
    pub fn read(vdir: &Path, state: &Path) -> io::Result<Now> {
        let (lists, files) = read_vdir(vdir)?;
        let conflicts = match ConflictStore::existing(state)? {
            Some(s) => s
                .list()?
                .into_iter()
                .filter(|c| matches!(c.state, ConflictState::Open | ConflictState::Chosen))
                .map(|c| (c.path, c.uid))
                .collect(),
            None => Vec::new(),
        };
        let status = SyncStatus::load(state)?;
        // An unreadable record is no record, as for a sync.
        let known = SyncManifest::load(state).unwrap_or_default();
        let pending = match Journal::existing(state) {
            Some(j) => j.pending()?,
            None => Vec::new(),
        };
        let mut held = BTreeMap::new();
        for (list, tasks) in &lists {
            let seen = status.collections.get(list);
            // Held also while later syncs fail.
            if seen == Some(&CollState::EmptiedRemote)
                || known.held.contains(list)
                || known.all_emptied.contains(list)
            {
                held.insert(list.clone(), Held::OnServer);
            } else if *tasks == 0 {
                match known.expected(list, &pending) {
                    Some(files) if files.is_empty() => {}
                    // Never synced: the server has nothing to lose.
                    None if seen.is_none() => {}
                    files => {
                        held.insert(list.clone(), Held::Here(files));
                    }
                }
            }
        }
        Ok(Now {
            lists,
            files,
            conflicts,
            held,
        })
    }
}

/// What a task of the backup is now (design, section 8.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[schemars(transform = crate::schema::open_enum)]
#[schemars(rename = "RestoreState")]
pub enum State {
    Blocked,
    Same,
    Unidentified,
    ReadOnly,
    MovedOn,
    Changed,
    Elsewhere,
    MaybeMoved,
    /// With `to`: the task itself still exists and nobody asked for a copy of it.
    StillHere,
    Missing,
    /// From a newer daemon.
    #[serde(other)]
    #[schemars(skip)]
    Unknown,
}

/// The list that copies go to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[schemars(rename = "RestoreDestination")]
pub struct Destination {
    pub id: String,
    pub name: String,
}

/// What a task becomes in another list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[schemars(rename = "RestoreCopy")]
pub struct Copy {
    pub uid: String,
    /// `<collection>/<file>`.
    pub path: String,
    /// The task itself, when it still exists.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub original: Option<Original>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[schemars(rename = "RestoreOriginal")]
pub struct Original {
    /// The name of the list it is in now.
    pub list: String,
    /// It is not as it was in the backup: the copy is an older version.
    pub changed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[schemars(rename = "RestoreItem")]
pub struct Item {
    pub state: State,
    pub uid: String,
    pub title: String,
    /// The list's name.
    pub list: String,
    /// `<collection>/<file>`.
    pub path: String,
    pub restore: bool,
    /// Not in the selection, but in the family of a task that is.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub added: bool,
    /// Why it is blocked, or what is wrong with it now.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
    /// What a restore changes in a task that is there now: `before` is the task as it is,
    /// `after` as it was in the backup. The digest covers it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fields: Vec<FieldChange>,
    /// With `to`: the copy. `uid`, `list` and `path` are those of the task in the backup.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub copy: Option<Copy>,
}

/// The parts of a request that older daemons ignore, word for word.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[schemars(rename = "RestoreAsked")]
pub struct Asked {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[schemars(rename = "RestorePreview")]
pub struct Preview {
    pub backup: String,
    pub created: DateTime<Utc>,
    /// Stands for everything the plan relied on.
    pub digest: String,
    pub items: Vec<Item>,
    /// Files of the backup that are damaged: which task and family they were is unknown.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub damaged: Vec<String>,
    /// Chosen files that no reader understood when they were backed up, and that differ now.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unreadable: Vec<String>,
    /// How many of the tasks can remind again of a time that has passed.
    pub reminders: usize,
    /// Repeating tasks with completed copies made since the backup.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub repeats: Vec<String>,
    /// With `to`: repeating tasks that are there already and have completed copies made since
    /// the backup, of which only older completed copies are restored.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub histories: Vec<String>,
    /// The list the tasks are copied to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<Destination>,
    /// The backup folder that was named.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub store: Option<Folder>,
    /// What the client asked for. A daemon that does not repeat `to` or `from` ignored them, and
    /// this preview is about something else.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asked: Option<Asked>,
}

pub struct Plan {
    pub preview: Preview,
    pub writes: Vec<Write>,
    holds: Vec<(String, String)>,
    families: Vec<FamilyGuard>,
    uids: Vec<String>,
}

impl Plan {
    /// The journal entry that carries it out.
    pub fn entry(&self, id: String, now: DateTime<Utc>) -> Entry {
        Entry {
            bulk: None,
            cut: false,
            notices: Vec::new(),
            format: FORMAT,
            id,
            created: now,
            kind: RESTORE.into(),
            uids: self.uids.clone(),
            stage: Stage::Prepared,
            inverse_of: None,
            from_queue: None,
            request: None,
            synced: None,
            writes: self.writes.clone(),
            holds: self.holds.clone(),
            family: None,
            families: self.families.clone(),
            storage: StorageFormat::New,
        }
    }
}

/// Writes the plan as one operation; its id. Every file must still be as it was planned.
pub fn commit(locked: &Locked<'_>, plan: &Plan, ctx: &Ctx<'_>) -> Result<String, WriteError> {
    let prepared = Prepared {
        entry: plan.entry(new_op_id(ctx.now), ctx.now),
        holds: plan.holds.clone(),
        family: None,
        families: plan.families.clone(),
        notices: Vec::new(),
        standings: Vec::new(),
    };
    locked.commit(prepared, ctx)
}

fn rel(t: &Task) -> String {
    t.path.to_string_lossy().into_owned()
}

/// The UIDs of all tasks in a file; the reader takes only one.
fn uids(source: &[u8]) -> BTreeSet<String> {
    let Ok(cal) = crate::ical::parse(source) else {
        return BTreeSet::new();
    };
    uids_of(&cal).map(str::to_string).collect()
}

fn uids_of(cal: &crate::ical::Calendar) -> impl Iterator<Item = &str> {
    let todos = cal.root.children_named("VTODO");
    todos
        .flat_map(|t| t.props_named("UID"))
        .map(|p| p.value.trim())
}

/// Whether a file names a task other than `uid`, as far as a damaged one can tell.
fn another(source: &[u8], uid: &str) -> bool {
    if let Ok(cal) = crate::ical::parse(source) {
        let mut uids = uids_of(&cal);
        return uids.any(|u| !u.is_empty() && u != uid);
    }
    // Whole lines, as far as they go: a long one is folded.
    let text = String::from_utf8_lossy(source).replace("\r\n", "\n");
    let text = text.replace("\n ", "").replace("\n\t", "");
    let mut alarm = false;
    // A last line without its end may be cut off.
    let whole = text.ends_with(['\n', '\r']);
    let mut lines = text.lines().peekable();
    while let Some(line) = lines.next() {
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };
        let name = name.split(';').next().unwrap_or_default();
        let value = value.trim();
        match name.to_ascii_uppercase().as_str() {
            "BEGIN" | "END" if value.eq_ignore_ascii_case("VALARM") => {
                alarm = name.eq_ignore_ascii_case("BEGIN");
            }
            "UID" if !alarm && value != uid => {
                let cut = !whole && lines.peek().is_none() && uid.starts_with(value);
                if !cut && !value.is_empty() {
                    return true;
                }
            }
            _ => {}
        }
    }
    false
}

/// In how many files each UID is, also beside another one.
fn files_with(r: &LoadReport) -> HashMap<String, usize> {
    let mut out = HashMap::new();
    for u in r.sources.values().flat_map(|s| uids(s)) {
        *out.entry(u).or_insert(0) += 1;
    }
    out
}

/// The UIDs that stand for no single file: in several, or beside another one.
fn shared(r: &LoadReport) -> HashSet<String> {
    let several = files_with(r).into_iter().filter(|(_, n)| *n > 1);
    let mut out: HashSet<String> = several.map(|(u, _)| u).collect();
    let files = r.sources.values().map(|s| uids(s));
    out.extend(files.filter(|u| u.len() > 1).flatten());
    out
}

/// Whether the task was completed, cancelled, reopened or advanced between the two versions.
fn moved_on(a: &Task, b: &Task) -> bool {
    a.status != b.status || a.occurrence != b.occurrence
}

struct Planner<'a> {
    sel: &'a Selection,
    src: &'a Source,
    now: &'a Now,
    to: Option<Destination>,
    /// The tasks of the backup as they would be written.
    before: Side,
    /// With `to`: the same tasks as the backup has them, in the same order.
    backup: Option<Side>,
    /// With `to`: the task of the backup, by the UID of its copy.
    origins: HashMap<String, Task>,
    /// With `to`: the same by the path of the copy, which is never shared.
    places: HashMap<PathBuf, Task>,
    /// The current UIDs in more than one file, or in a file with another one.
    shared: HashSet<String>,
    /// The UIDs the selection names, as they would be written.
    asked: BTreeSet<String>,
    /// With `to`: relatives because of which a family is not restored.
    kept: BTreeSet<String>,
    after: LoadReport,
    /// The backup's raw parent links: the loader drops a link to a task that is not there.
    parents: HashMap<String, String>,
    states: BTreeMap<String, (State, Option<String>)>,
}

impl<'a> Planner<'a> {
    fn old(&self) -> impl Iterator<Item = &Task> {
        self.before
            .report
            .tasks
            .iter()
            .filter(|t| !t.uid.is_empty())
    }

    fn backup(&self) -> &Side {
        self.backup.as_ref().unwrap_or(&self.before)
    }

    /// The list of the backup that `name` stands for.
    fn list(&self, name: &str) -> Result<String, String> {
        let names = &self.backup().names;
        if self.src.names_damaged && !names.contains_key(name) {
            let ids: Vec<&str> = names.keys().map(String::as_str).collect();
            return Err(format!(
                "the name of a list is damaged in this backup; use an id: {}",
                ids.join(", ")
            ));
        }
        list_id(names, name)
    }

    /// The task as the backup has it.
    fn origin<'b>(&'b self, t: &'b Task) -> &'b Task {
        self.places.get(&t.path).unwrap_or(t)
    }

    /// With `to`: the task itself, not its copy, as it is now.
    fn survivor(&self, uid: &str) -> Option<&Task> {
        let old = &self.origins.get(uid)?.uid;
        self.after.tasks.iter().find(|t| t.uid == *old)
    }

    /// The one task of the backup with this UID.
    fn task(&self, uid: &str) -> &Task {
        self.old().find(|t| t.uid == uid).expect("in the backup")
    }

    fn classify(&mut self) {
        // Copies made by an earlier restore are not moved tasks.
        let copies = self.origins.keys().cloned().collect();
        let moved = may_have_moved(&self.backup().report, &self.after, &copies);
        let (in_old, in_now) = (files_with(&self.backup().report), files_with(&self.after));
        let mut current: HashMap<&str, &Task> = HashMap::new();
        for t in &self.after.tasks {
            current.entry(&t.uid).or_insert(t);
        }
        let mut states = BTreeMap::new();
        for t in self.old() {
            let path = rel(t);
            let found = self.state(t, &path, &current, &moved);
            let reason = self.reason(&path, found, &current, t);
            let blocked = self.why_blocked(t, found, &in_old, &in_now);
            let s = match blocked {
                Some(why) => (State::Blocked, Some(why)),
                None => (found, reason),
            };
            // Of two with one UID, the blocked one speaks for both.
            if !matches!(states.get(&t.uid), Some((State::Blocked, _))) {
                states.insert(t.uid.clone(), s);
            }
        }
        self.states = states;
    }

    fn state(
        &self,
        t: &Task,
        path: &str,
        current: &HashMap<&str, &Task>,
        moved: &HashSet<String>,
    ) -> State {
        let damaged = || self.after.sources.contains_key(&t.path) && !self.readable(path);
        let Some(n) = current.get(t.uid.as_str()) else {
            return if damaged() {
                State::Unidentified
            } else if self.survivor(&t.uid).is_some() {
                State::StillHere
            } else if moved.contains(&self.origin(t).uid) {
                State::MaybeMoved
            } else {
                State::Missing
            };
        };
        if n.path != t.path && self.to.is_some() && damaged() {
            State::Unidentified
        } else if n.path != t.path {
            State::Elsewhere
        } else if self.after.sources.get(&n.path) == self.before.report.sources.get(&t.path) {
            State::Same
        } else if n.blocked.is_some() && t.blocked.is_none() {
            State::ReadOnly
        } else if moved_on(t, n) {
            State::MovedOn
        } else {
            State::Changed
        }
    }

    /// What is wrong with a damaged task now.
    fn reason(
        &self,
        path: &str,
        found: State,
        current: &HashMap<&str, &Task>,
        t: &Task,
    ) -> Option<String> {
        match found {
            State::ReadOnly => current.get(t.uid.as_str())?.blocked.clone(),
            State::Unidentified => {
                let mut errors = self.after.errors.iter();
                let error = errors.find(|(p, _)| p == Path::new(path));
                Some(error.map_or("it has no UID".into(), |(_, e)| e.to_string()))
            }
            _ => None,
        }
    }

    /// Whether the selection asks to write a task it names or covers.
    fn takes(&self, uid: &str, state: State) -> bool {
        let named = self.asked.contains(uid);
        match state {
            State::Missing => true,
            // The files of a list the server lost may be the last ones, so asking for the list
            // is enough.
            State::StillHere => {
                let list = self.survivor(uid).map(|t| &t.collection);
                let held = list.and_then(|l| self.now.held.get(l)) == Some(&Held::OnServer);
                named || self.sel.list.is_some() && held
            }
            State::MaybeMoved => named,
            State::Changed => self.sel.changed,
            State::MovedOn => self.sel.changed && (named || self.sel.rewind),
            State::ReadOnly | State::Unidentified => self.sel.replace_damaged,
            _ => false,
        }
    }

    fn readable(&self, path: &str) -> bool {
        self.after
            .tasks
            .iter()
            .any(|n| !n.uid.is_empty() && n.path == Path::new(path))
    }

    /// What nobody has decided yet about a task, in the backup or now, also about its copy.
    fn open_question(&self, t: &Task) -> Option<String> {
        let old = self.origin(t);
        let (path, copy) = (rel(old), rel(t));
        let whole_list = format!("{}/{EVERYTHING}", old.collection);
        let mut doubts = self.src.backup.manifest.incomplete.iter();
        if let Some(a) =
            doubts.find(|a| a.path == path || a.path == EVERYTHING || a.path == whole_list)
        {
            return Some(format!("in doubt in the backup: {}", a.why));
        }
        let mut conflicts = self.now.conflicts.iter();
        conflicts
            .any(|(p, u)| *p == path || *u == old.uid || *p == copy || *u == t.uid)
            .then(|| "it has an unresolved conflict".into())
    }

    /// An unresolved conflict about a current member of the family of `head`, which the backup
    /// may not know.
    fn open_now(&self, head: &str) -> Option<String> {
        let open = |t: &&Task| {
            let mut conflicts = self.now.conflicts.iter();
            conflicts.any(|(p, u)| *p == rel(t) || *u == t.uid)
        };
        let member = |t: &&Task| {
            let link = || self.after.sources.get(&t.path).and_then(|s| parent(s));
            t.uid == head || link().as_deref() == Some(head)
        };
        let t = self.after.tasks.iter().filter(open).find(member)?;
        Some(format!("\"{}\": it has an unresolved conflict", t.summary))
    }

    fn why_blocked(
        &self,
        t: &Task,
        found: State,
        in_old: &HashMap<String, usize>,
        in_now: &HashMap<String, usize>,
    ) -> Option<String> {
        // Nothing to do, so nothing to refuse.
        if found == State::Same {
            return None;
        }
        let list = &t.collection;
        let old = self.origin(t);
        if let Some(why) = self.open_question(t) {
            return Some(why);
        }
        if in_old.get(&old.uid) > Some(&1) {
            return Some("its id is in the backup more than once".into());
        }
        if in_now.get(&old.uid).max(in_now.get(&t.uid)) > Some(&1) {
            return Some("its id is in your tasks more than once".into());
        }
        let Some(source) = self.before.report.sources.get(&t.path) else {
            return Some("its file is not in the backup".into());
        };
        if uids(source).len() > 1 {
            return Some("its file in the backup holds more than one task".into());
        }
        if std::str::from_utf8(source).is_err() {
            return Some("its file in the backup is not text; use tdo backup extract".into());
        }
        if self.to.is_some() && old.collection == *list {
            return Some("it was in that list in the backup; restore it without --to".into());
        }
        if !self.now.lists.contains_key(list) {
            return Some("its list no longer exists here".into());
        }
        let taken = self.takes(&t.uid, found);
        let new = matches!(found, State::Missing | State::MaybeMoved)
            || found == State::StillHere && taken;
        if !new && !taken {
            return None;
        }
        if let Some(there) = self.after.sources.get(&t.path) {
            if new || another(there, &t.uid) {
                return Some("another task has its file name now".into());
            }
            if t.blocked.is_some() {
                return Some("it was read-only in the backup too, so it replaces nothing".into());
            }
            if std::str::from_utf8(there).is_err() {
                return Some(
                    "its file is not text now, so an undo could not bring that back; use tdo \
                     backup extract"
                        .into(),
                );
            }
        }
        if (new || found == State::Unidentified) && in_now.contains_key(&t.uid) {
            return Some("its id is in another file now, beside another task".into());
        }
        // The reader sees only the first task of a file, so a survivor may be hidden.
        if self.to.is_some() && self.shared.contains(&old.uid) {
            return Some("its id is in one file now, beside another task".into());
        }
        if let Some(p) = self.parents.get(&t.uid)
            && !self.src.damaged.is_empty()
            && !self.old().any(|o| o.uid == *p)
            && !self.after.tasks.iter().any(|o| o.uid == *p)
        {
            return Some("its parent is not readable in the backup".into());
        }
        match self.now.held.get(list) {
            Some(Held::Here(_)) if self.to.is_some() => Some(
                "the files of the list it would go to vanished here; with new tasks in it, the \
                 next sync would delete the others on the server"
                    .into(),
            ),
            Some(Held::OnServer) => Some(
                "its list was emptied on the server and the tasks still here may be the only \
                 copy; see docs/sync.md, Emptied lists"
                    .into(),
            ),
            _ => None,
        }
    }

    /// With `to`: why a subtask cannot be under its parent in the new list, and the parent. Its
    /// own fault, if it has one, would hide that from the check of the result.
    fn no_parent(&self, uid: &str, write: &BTreeSet<String>) -> Option<(String, String)> {
        let to = self.to.as_ref()?;
        let p = self.parents.get(uid)?;
        if write.contains(p) {
            return None;
        }
        let why = if self.shared.contains(p) {
            "its parent is in the new list more than once, or in one file with another task".into()
        } else if let Some(there) = self.after.tasks.iter().find(|t| t.uid == *p) {
            let link = parent(&self.after.sources[&there.path]);
            if there.collection != to.id {
                format!(
                    "the copy of its parent \"{}\" is in another list",
                    there.summary
                )
            } else if link.is_some() && link.as_ref() != self.parents.get(p) {
                format!("its parent \"{}\" is a subtask there", there.summary)
            } else {
                return None;
            }
        } else if let Some(there) = self.parent_now(uid) {
            format!(
                "its parent \"{}\" is still in your tasks; name both with --task, or restore \
                 without --to if the old list is still here",
                there.summary
            )
        } else if self.states.get(p).is_some_and(|s| s.0 == State::MaybeMoved) {
            let title = &self.task(p).summary;
            format!("its parent \"{title}\" may have moved; name both with --task")
        } else {
            return None;
        };
        Some((why, p.clone()))
    }

    /// The parent a task had in the backup, not its copy, as it is now.
    fn parent_now(&self, uid: &str) -> Option<&Task> {
        let old = self.origins.get(uid)?;
        let link = parent(self.backup().report.sources.get(&old.path)?)?;
        self.after.tasks.iter().find(|t| t.uid == link)
    }

    /// The families of the backup: the parent's UID, or the task's own.
    fn head<'b>(&'b self, uid: &'b str) -> &'b str {
        self.parents.get(uid).map_or(uid, String::as_str)
    }

    /// The selected tasks to write, and the missing relatives that come with them.
    fn chosen(&self) -> Result<(BTreeSet<String>, BTreeSet<String>), String> {
        let sel = self.sel;
        if sel.rewind && !sel.changed {
            return Err("rewind needs changed".into());
        }
        let kinds = usize::from(!sel.tasks.is_empty()) + usize::from(sel.list.is_some());
        if sel.all && sel.to.is_some() {
            return Err("choose --list or --task with --to".into());
        }
        if kinds + usize::from(sel.all) != 1 {
            return Err("choose tasks, one list or everything".into());
        }
        let list = match &sel.list {
            Some(l) => Some(self.list(l)?),
            None => None,
        };
        for uid in &sel.tasks {
            if !self
                .states
                .contains_key(&written_uid(uid, self.to.as_ref()))
            {
                return Err(format!("no readable task {uid} in this backup"));
            }
        }
        let named: BTreeSet<String> = match &list {
            Some(l) => self
                .old()
                .filter(|t| self.origin(t).collection == *l)
                .map(|t| t.uid.clone())
                .collect(),
            None if sel.all => self.states.keys().cloned().collect(),
            None => self.asked.clone(),
        };
        let state = |uid: &str| self.states.get(uid).map(|(s, _)| *s);
        let takes = |uid: &str| state(uid).is_some_and(|s| self.takes(uid, s));
        // Nothing readable is where it would be written. What is there is replaced only in the selection.
        let lost = |uid: &str| {
            takes(uid)
                && match state(uid) {
                    Some(State::Missing | State::MaybeMoved | State::StillHere) => true,
                    Some(State::Unidentified) => named.contains(uid),
                    _ => false,
                }
        };
        let gone = |uid: &str| lost(uid) || state(uid) == Some(State::Blocked);
        let mut write: BTreeSet<String> = named.iter().filter(|u| takes(u)).cloned().collect();
        // A parent that is gone comes back with every subtask that is.
        let heads: BTreeSet<String> = write
            .iter()
            .map(|u| self.head(u).to_string())
            .filter(|h| gone(h))
            .collect();
        for t in self.old() {
            if heads.contains(self.head(&t.uid)) && lost(&t.uid) {
                write.insert(t.uid.clone());
            }
        }
        Ok((named, write))
    }

    /// Takes out what `chosen` picked but may not be written: whole families.
    fn refuse(&mut self, write: &mut BTreeSet<String>) {
        // A family stays out with a member nobody has decided about, or one that is gone and
        // blocked.
        let mut out: BTreeMap<String, String> = BTreeMap::new();
        let mut kept = BTreeSet::new();
        for u in write.iter() {
            let head = self.head(u);
            let bad = |v: &str| {
                matches!(self.states.get(v), Some((State::Blocked, _)))
                    && !self.after.tasks.iter().any(|t| t.uid == v)
            };
            let relatives: Vec<&Task> = self.old().filter(|t| self.head(&t.uid) == head).collect();
            let open = |t: &&Task| Some(format!("\"{}\": {}", t.summary, self.open_question(t)?));
            let why = relatives.iter().find_map(open);
            let doubtful = relatives.iter().filter(|t| open(t).is_some());
            kept.extend(doubtful.map(|t| t.uid.clone()));
            // A replaced one also leaves the family it is in now.
            let now = self.after.sources.get(&self.task(u).path);
            let left = now.and_then(|s| parent(s));
            let open_now = || {
                let left = || self.open_now(left.as_ref()?);
                self.open_now(head).or_else(left)
            };
            if let Some(why) = why.or_else(open_now) {
                out.insert(u.clone(), why);
                continue;
            }
            if let Some((why, parent)) = self.no_parent(u, write) {
                out.insert(u.clone(), why);
                kept.insert(parent);
                continue;
            }
            // Beside a parent that is there, a lost subtask concerns only itself.
            let whole = write.contains(head) || bad(head);
            // An old version goes back with the others of its family or not at all. One that was
            // read-only then stays as it is in any case.
            let blocked = |t: &&Task| {
                t.blocked.is_none() && matches!(self.states.get(&t.uid), Some((State::Blocked, _)))
            };
            let there = |t: &&Task| self.after.sources.contains_key(&t.path);
            let replaces = relatives.iter().any(|t| write.contains(&t.uid) && there(t));
            if whole && relatives.iter().any(|t| bad(&t.uid))
                || replaces && relatives.iter().any(blocked)
            {
                out.insert(u.clone(), "a task of its family cannot be restored".into());
                let blocked = relatives.iter().filter(|t| bad(&t.uid) || blocked(t));
                kept.extend(blocked.map(|t| t.uid.clone()));
            }
        }
        if self.to.is_some() {
            self.kept.extend(kept);
        }
        for (u, why) in out {
            write.remove(&u);
            self.states.insert(u, (State::Blocked, Some(why)));
        }
        // The files a list lost here come back all together, or the next sync takes its new
        // content for a wish to delete the others on the server.
        for (list, held) in &self.now.held {
            let Held::Here(known) = held else { continue };
            let back: BTreeSet<String> = write
                .iter()
                .filter(|u| self.task(u).collection == *list)
                .map(|u| rel(self.task(u)))
                .collect();
            if back.is_empty() {
                continue;
            }
            let left = known.as_ref().map(|k| k.difference(&back).count());
            if left == Some(0) {
                continue;
            }
            let why = match left {
                Some(n) => format!(
                    "the files of its list vanished here; with only some of them back, the next \
                     sync would delete {n} more of its tasks on the server"
                ),
                None => "the files of its list vanished here, and what the server still has is \
                         not known; run tdo sync first, or use tdo backup extract"
                    .into(),
            };
            let of: Vec<String> = write
                .iter()
                .filter(|u| self.task(u).collection == *list)
                .cloned()
                .collect();
            for u in of {
                write.remove(&u);
                self.states.insert(u, (State::Blocked, Some(why.clone())));
            }
        }
    }

    /// What is written for a task.
    fn source(&self, uid: &str) -> &[u8] {
        &self.before.report.sources[&self.task(uid).path]
    }

    /// Lays the files over the current ones and takes out every family that would break a task.
    fn check_result(&mut self, write: &mut BTreeSet<String>, tz: Tz) {
        let was: BTreeSet<&str> = self
            .after
            .tasks
            .iter()
            .filter(|t| t.blocked.is_some())
            .map(|t| t.uid.as_str())
            .collect();
        let was: BTreeSet<String> = was.into_iter().map(str::to_string).collect();
        while !write.is_empty() {
            let mut files = self.now.files.clone();
            for u in write.iter() {
                files.insert(
                    format!("data/{}", rel(self.task(u))),
                    self.source(u).to_vec(),
                );
            }
            let result = super::drops::load(&files, tz);
            // Read-only for the same reason as in the backup is how it was.
            let fault = |t: &Task| {
                let old = write.contains(&t.uid).then(|| self.task(&t.uid));
                match (&t.blocked, old.map(|o| &o.blocked)) {
                    (Some(why), Some(old)) if old.as_ref() != Some(why) => {
                        Some(format!("would be read-only: {why}"))
                    }
                    (Some(why), None) if !was.contains(&t.uid) => {
                        Some(format!("would be read-only: {why}"))
                    }
                    (None, Some(Some(old))) if self.to.is_some() => {
                        Some(format!("was read-only and would not be so any more: {old}"))
                    }
                    _ => None,
                }
            };
            let broken: Vec<(&Task, String)> = result
                .tasks
                .iter()
                .filter_map(|t| Some((t, fault(t)?)))
                .collect();
            if broken.is_empty() {
                return;
            }
            let mut out: BTreeMap<String, String> = BTreeMap::new();
            for (t, why) in broken {
                // One that would no longer be read-only does no harm to its parent.
                let link = t.blocked.as_ref().and_then(|_| {
                    let source = result.sources.get(&t.path)?;
                    parent(source)
                });
                for u in write.iter() {
                    let head = self.head(u);
                    let near = [Some(&t.uid), link.as_ref()].into_iter().flatten();
                    if near.into_iter().any(|x| x == u || x == head) {
                        out.insert(u.clone(), format!("\"{}\" {why}", t.summary));
                    }
                }
            }
            // Not to be placed: rather nothing than a broken task.
            if out.is_empty() {
                let why = "the result would have a read-only task";
                out = write.iter().map(|u| (u.clone(), why.into())).collect();
            }
            for (u, why) in out {
                write.remove(&u);
                self.states.insert(u, (State::Blocked, Some(why)));
            }
        }
    }

    /// The current members of the families written to, which must stay as they are, and a guard
    /// against new ones.
    fn guards(&self, write: &BTreeSet<String>) -> (Vec<(String, String)>, Vec<FamilyGuard>) {
        let mut holds = BTreeMap::new();
        let mut families = Vec::new();
        // Files that cannot be read now belong to no family anyone knows.
        let unreadable = self.after.errors.iter().map(|(p, _)| p);
        let mut loaded: BTreeSet<String> = unreadable
            .map(|p| p.to_string_lossy().into_owned())
            .collect();
        let written: BTreeSet<String> = write.iter().map(|u| rel(self.task(u))).collect();
        loaded.extend(written.iter().cloned());
        let heads: BTreeSet<&str> = write.iter().map(|u| self.head(u)).collect();
        let mut members: BTreeMap<&str, Vec<&Task>> = BTreeMap::new();
        for t in &self.after.tasks {
            let link = self.after.sources.get(&t.path).and_then(|s| parent(s));
            for h in [Some(t.uid.as_str()), link.as_deref()]
                .into_iter()
                .flatten()
            {
                if let Some(h) = heads.get(h) {
                    members.entry(h).or_default().push(t);
                }
            }
        }
        for tasks in members.values() {
            for t in tasks.iter().filter(|t| !written.contains(&rel(t))) {
                let text = String::from_utf8_lossy(&self.after.sources[&t.path]);
                holds.insert(rel(t), text.into_owned());
            }
        }
        // An undo puts a replaced subtask back under the parent it has now.
        for u in write {
            let now = self.after.sources.get(&self.task(u).path);
            let link = now.and_then(|s| parent(s));
            let mut tasks = self.after.tasks.iter();
            if let Some(p) = tasks.find(|t| Some(&t.uid) == link.as_ref())
                && !written.contains(&rel(p))
            {
                let text = String::from_utf8_lossy(&self.after.sources[&p.path]);
                holds.insert(rel(p), text.into_owned());
            }
        }
        loaded.extend(holds.keys().cloned());
        // One guard per list for all its parents.
        let mut per_list: BTreeMap<&str, BTreeSet<String>> = BTreeMap::new();
        for u in write {
            per_list
                .entry(self.task(u).collection.as_str())
                .or_default()
                .insert(self.head(u).to_string());
        }
        for (list, mut parents) in per_list {
            families.push(FamilyGuard {
                collection: list.to_string(),
                parent_uid: parents.pop_first().expect("a written member"),
                loaded: loaded.clone(),
                parent_aliases: parents,
            });
        }
        (holds.into_iter().collect(), families)
    }
}

/// The UID a task of the backup is written under.
fn written_uid(old: &str, to: Option<&Destination>) -> String {
    match to {
        Some(d) => copy_uid(old, &d.id),
        None => old.to_string(),
    }
}

/// The tasks of a backup as list `to` would get them, in the same order. A file that cannot be
/// rewritten stays as it is; its task is blocked, but keeps its place in the family. The tasks
/// they were made from come by the path of the copy.
fn mapped(backup: &Side, to: &Destination) -> (Side, HashMap<PathBuf, Task>) {
    let from = &backup.report;
    let mut report = LoadReport {
        errors: from.errors.clone(),
        format: from.format,
        tz: from.tz,
        ..LoadReport::default()
    };
    let mut places: HashMap<PathBuf, Task> = HashMap::new();
    for t in from.tasks.iter().filter(|t| !t.uid.is_empty()) {
        let uid = copy_uid(&t.uid, &to.id);
        let mut path = Path::new(&to.id).join(format!("{uid}.ics"));
        // A UID that is there twice is blocked, but each of its files is shown.
        for n in 2.. {
            if !places.contains_key(&path) {
                break;
            }
            path = Path::new(&to.id).join(format!("{uid}-{n}.ics"));
        }
        if let Some(source) = from.sources.get(&t.path) {
            let copy = rewrite(source, &to.id).unwrap_or_else(|| source.clone());
            report.sources.insert(path.clone(), copy);
        }
        report.tasks.push(Task {
            uid,
            collection: to.id.clone(),
            path: path.clone(),
            parent: t.parent.as_ref().map(|p| copy_uid(p, &to.id)),
            copy_of: t.copy_of.as_ref().map(|c| copy_uid(c, &to.id)),
            ..t.clone()
        });
        places.insert(path, t.clone());
    }
    let names = backup.names.clone();
    (Side { report, names }, places)
}

/// The list `name` stands for now.
fn destination(current: &Now, name: &str) -> Result<Destination, String> {
    let names = names(current);
    let id = list_id(&names, name).map_err(|e| format!("cannot restore to it: {e}"))?;
    let name = names[&id].clone();
    Ok(Destination { id, name })
}

/// The names of the lists that exist now.
fn names(current: &Now) -> BTreeMap<String, String> {
    let shown = |id: &String| {
        let file = current.files.get(&format!("data/{id}/displayname"));
        let text = file.map(|b| String::from_utf8_lossy(b).trim().to_string());
        text.filter(|t| !t.is_empty()).unwrap_or_else(|| id.clone())
    };
    let lists = current.lists.keys();
    lists.map(|id| (id.clone(), shown(id))).collect()
}

/// Says what a restore of `sel` would do. Nothing is read or written.
pub fn plan(
    src: &Source,
    current: &Now,
    sel: &Selection,
    now: DateTime<Utc>,
    tz: Tz,
) -> Result<Plan, String> {
    if src.backup.manifest.storage != StorageFormat::New {
        return Err("this backup has another storage format".into());
    }
    let mut before = Side::new(&src.backup.files, tz);
    for id in src.backup.manifest.lists.keys() {
        before.names.entry(id.clone()).or_insert_with(|| id.clone());
    }
    let to = match &sel.to {
        Some(name) => Some(destination(current, name)?),
        None => None,
    };
    let (mut backup, mut places) = (None, HashMap::new());
    if let Some(to) = &to {
        let (copies, old) = mapped(&before, to);
        backup = Some(std::mem::replace(&mut before, copies));
        places = old;
    }
    let origins = places.values();
    let origins = origins.map(|t| (written_uid(&t.uid, to.as_ref()), t.clone()));
    let origins = origins.collect();
    let after = super::drops::load(&current.files, tz);
    // From the files as the backup has them, also those that cannot be rewritten.
    let raw = backup.as_ref().unwrap_or(&before);
    let link = |t: &Task| {
        let p = parent(raw.report.sources.get(&t.path)?)?;
        Some((
            written_uid(&t.uid, to.as_ref()),
            written_uid(&p, to.as_ref()),
        ))
    };
    // Tasks of two lists are no family, and only one of them goes to the new list.
    let lists: HashMap<&str, &str> = raw
        .report
        .tasks
        .iter()
        .map(|t| (t.uid.as_str(), t.collection.as_str()))
        .collect();
    let across = |t: &&Task| {
        let p = raw.report.sources.get(&t.path).and_then(|s| parent(s));
        let list = p.and_then(|p| lists.get(p.as_str()).copied());
        to.is_some() && list.is_some_and(|l| l != t.collection)
    };
    let families = raw.report.tasks.iter().filter(|t| !across(t));
    let parents = families.filter_map(link).collect();
    let mut p = Planner {
        sel,
        src,
        now: current,
        asked: sel
            .tasks
            .iter()
            .map(|u| written_uid(u, to.as_ref()))
            .collect(),
        to,
        before,
        backup,
        origins,
        places,
        shared: shared(&after),
        kept: BTreeSet::new(),
        after,
        parents,
        states: BTreeMap::new(),
    };
    p.classify();
    let (named, mut write) = p.chosen()?;
    let picked = write.clone();
    // What one takes out, the other may have relied on.
    loop {
        let before = write.len();
        p.refuse(&mut write);
        p.check_result(&mut write, tz);
        if write.len() == before {
            break;
        }
    }
    let (holds, families) = p.guards(&write);

    let lists = names(current);
    let list = match &sel.list {
        Some(l) => Some(p.list(l)?),
        None => None,
    };
    // Another list may have a task with the same UID.
    let of_list = |t: &Task| {
        let old = &p.origin(t).collection;
        list.as_ref().is_none_or(|l| l == old)
    };
    let chosen = |t: &Task| named.contains(&t.uid) && of_list(t);
    let shown: Vec<&Task> = p
        .old()
        .filter(|t| {
            let kept = p.kept.contains(&t.uid) && of_list(t);
            chosen(t) || picked.contains(&t.uid) || kept
        })
        .collect();
    let items: Vec<Item> = shown
        .iter()
        .map(|t| {
            let old = p.origin(t);
            let (state, why) = p.states[&t.uid].clone();
            let restore = write.contains(&t.uid);
            let now = p.after.tasks.iter().find(|n| restore && n.uid == t.uid);
            Item {
                state,
                uid: old.uid.clone(),
                title: t.summary.clone(),
                list: p.before.list_name(&old.collection),
                path: rel(old),
                restore,
                added: !chosen(t),
                why,
                fields: now.map_or_else(Vec::new, |n| {
                    fields(n, &p.after.sources[&n.path], t, p.source(&t.uid), tz)
                }),
                copy: p.to.as_ref().map(|_| Copy {
                    uid: t.uid.clone(),
                    path: format!("{}/{}.ics", t.collection, t.uid),
                    original: p.survivor(&t.uid).map(|n| Original {
                        list: lists.get(&n.collection).unwrap_or(&n.collection).clone(),
                        changed: p.after.sources.get(&n.path)
                            != p.backup().report.sources.get(&old.path),
                    }),
                }),
            }
        })
        .collect();
    let day = Duration::hours(24);
    let rings = |t: &&Task| {
        t.status == Status::Open
            && crate::remind::timed(t, tz)
                .iter()
                .any(|x| x.at <= now && x.at > now - day)
    };
    let written: Vec<&Task> = write.iter().map(|u| p.task(u)).collect();
    // Completed copies made since of the series with this UID, also of the task it was copied
    // from.
    let since = |series: &str| {
        let old = p.origins.get(series).map(|t| t.uid.as_str());
        let known =
            |uid: &String| p.states.contains_key(uid) || p.origins.values().any(|t| t.uid == *uid);
        p.after.tasks.iter().any(|c| {
            let of = c.copy_of.as_deref();
            of.is_some() && (of == Some(series) || of == old) && !known(&c.uid)
        })
    };
    let copied = |t: &&&Task| t.rrule.is_some() && since(&t.uid);
    let writes: Vec<Write> = write
        .iter()
        .map(|u| Write {
            path: rel(p.task(u)),
            before: p.after.sources.get(&p.task(u).path).map(|now| {
                let text = std::str::from_utf8(now).expect("checked");
                text.to_string()
            }),
            after: Some(String::from_utf8(p.source(u).to_vec()).expect("checked")),
        })
        .collect();
    let copies = written.iter().filter(copied);
    let repeats: Vec<String> = copies.map(|t| t.summary.clone()).collect();
    let histories: BTreeSet<String> = written
        .iter()
        .filter_map(|t| t.copy_of.as_ref())
        .filter(|series| p.to.is_some() && !write.contains(*series) && since(series))
        .filter_map(|series| {
            let there = p.after.tasks.iter().find(|n| n.uid == *series);
            Some(there.or_else(|| p.survivor(series))?.summary.clone())
        })
        .collect();
    let histories: Vec<String> = histories.into_iter().collect();
    let unreadable = p.backup().report.errors.iter().map(|(path, _)| path);
    let unreadable: Vec<String> = unreadable
        .filter(|f| p.backup().report.sources.get(*f) != p.after.sources.get(*f))
        .map(|f| f.to_string_lossy().into_owned())
        .filter(|f| {
            let of_list = |l: &String| f.starts_with(&format!("{l}/"));
            sel.all || list.as_ref().is_some_and(of_list)
        })
        .collect();
    let hash = |s: &str| sha256(s.as_bytes());
    // The tasks that were not taken for lost, or are copied beside their newer version. They may
    // change later without stopping an undo, so they are not held.
    let survivors: Vec<(String, String)> = shown
        .iter()
        .filter_map(|t| p.survivor(&t.uid))
        .map(|n| (rel(n), sha256(&p.after.sources[&n.path])))
        .collect();
    let places = shown.iter().flat_map(|t| {
        let now = p.survivor(&t.uid).map(|n| &n.collection);
        [Some(&t.collection), Some(&p.origin(t).collection), now]
    });
    let held: BTreeMap<&String, String> = places
        .flatten()
        .filter_map(|l| Some((l, format!("{:?}", current.held.get(l)?))))
        .collect();
    let relied = serde_json::json!({
        "backup": (&src.backup.manifest, &src.backup.manifest_sha256),
        "selection": sel,
        "items": items,
        "writes": writes
            .iter()
            .map(|w| (&w.path, w.before.as_deref().map(hash), w.after.as_deref().map(hash)))
            .collect::<Vec<_>>(),
        "holds": holds.iter().map(|(n, s)| (n, hash(s))).collect::<Vec<_>>(),
        "conflicts": current.conflicts,
        "repeats": repeats,
        "histories": histories,
        "to": p.to,
        "store": src.store,
        "survivors": survivors,
        "held": held,
        "damaged": src.damaged,
        "unreadable": unreadable,
    });
    Ok(Plan {
        preview: Preview {
            backup: src.backup.manifest.id.clone(),
            created: src.backup.manifest.created,
            digest: hash(&relied.to_string()),
            reminders: written.iter().copied().filter(rings).count(),
            repeats,
            histories,
            to: p.to.clone(),
            store: src.store.clone(),
            asked: None,
            damaged: src.damaged.clone(),
            unreadable,
            items,
        },
        uids: write.iter().cloned().collect(),
        writes,
        holds,
        families,
    })
}
