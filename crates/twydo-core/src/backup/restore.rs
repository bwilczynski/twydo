//! Putting missing tasks back (task backups design, section 8). [`plan`] is pure: it says what
//! each task is and what would be written, and its digest names everything it relied on, so
//! that a second plan made under the vdir lock proves that nothing changed since the preview.
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::io;
use std::path::Path;

use chrono::{DateTime, Duration, Utc};
use chrono_tz::Tz;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::capture::{EVERYTHING, read_vdir};
use super::compare::{FieldChange, Side, fields, list_id, may_have_moved, parent};
use super::overview::resolve;
use super::store::{Store, Verified, sha256};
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
}

/// The backup to restore from.
pub struct Source {
    pub backup: Verified,
    /// Task files that do not match their hash, `<collection>/<file>`.
    pub damaged: Vec<String>,
}

impl Source {
    /// Reads backup `name` (or `latest`). A damaged file is left out; a damaged manifest is an
    /// error.
    pub fn read(store: &Store, name: &str) -> io::Result<Source> {
        let mut damaged = Vec::new();
        let backup = store.read_with(&resolve(store, name)?, &mut |file, _| {
            if let Some(rel) = file.strip_prefix("data/").filter(|f| f.ends_with(".ics")) {
                damaged.push(rel.to_string());
            }
            Ok(())
        })?;
        Ok(Source { backup, damaged })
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
    Missing,
    /// From a newer daemon.
    #[serde(other)]
    #[schemars(skip)]
    Unknown,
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

/// Whether the task was completed, reopened or advanced between the two versions.
fn moved_on(a: &Task, b: &Task) -> bool {
    (a.status == Status::Open) != (b.status == Status::Open) || a.occurrence != b.occurrence
}

struct Planner<'a> {
    sel: &'a Selection,
    src: &'a Source,
    now: &'a Now,
    before: Side,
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

    /// The one task of the backup with this UID.
    fn task(&self, uid: &str) -> &Task {
        self.old().find(|t| t.uid == uid).expect("in the backup")
    }

    fn classify(&mut self) {
        let moved = may_have_moved(&self.before.report, &self.after);
        let (in_old, in_now) = (files_with(&self.before.report), files_with(&self.after));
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
            states.insert(t.uid.clone(), s);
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
        let Some(n) = current.get(t.uid.as_str()) else {
            let taken = self.after.sources.contains_key(&t.path);
            return if taken && !self.readable(path) {
                State::Unidentified
            } else if moved.contains(&t.uid) {
                State::MaybeMoved
            } else {
                State::Missing
            };
        };
        if n.path != t.path {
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
        let named = self.sel.tasks.iter().any(|t| t == uid);
        match state {
            State::Missing => true,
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

    /// What nobody has decided yet about a task, in the backup or now.
    fn open_question(&self, t: &Task) -> Option<String> {
        let path = rel(t);
        let whole_list = format!("{}/{EVERYTHING}", t.collection);
        let mut doubts = self.src.backup.manifest.incomplete.iter();
        if let Some(a) =
            doubts.find(|a| a.path == path || a.path == EVERYTHING || a.path == whole_list)
        {
            return Some(format!("in doubt in the backup: {}", a.why));
        }
        let mut conflicts = self.now.conflicts.iter();
        conflicts
            .any(|(p, u)| *p == path || *u == t.uid)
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
        if let Some(why) = self.open_question(t) {
            return Some(why);
        }
        if in_old.get(&t.uid) > Some(&1) {
            return Some("its id is in the backup more than once".into());
        }
        if in_now.get(&t.uid) > Some(&1) {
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
        if !self.now.lists.contains_key(list) {
            return Some("its list no longer exists here".into());
        }
        let new = matches!(found, State::Missing | State::MaybeMoved);
        if !new && !self.takes(&t.uid, found) {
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
        if let Some(p) = self.parents.get(&t.uid)
            && !self.src.damaged.is_empty()
            && !self.old().any(|o| o.uid == *p)
            && !self.after.tasks.iter().any(|o| o.uid == *p)
        {
            return Some("its parent is not readable in the backup".into());
        }
        match self.now.held.get(list) {
            Some(Held::OnServer) => Some(
                "its list was emptied on the server and the tasks still here may be the only \
                 copy; see docs/sync.md, Emptied lists"
                    .into(),
            ),
            _ => None,
        }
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
        if kinds + usize::from(sel.all) != 1 {
            return Err("choose tasks, one list or everything".into());
        }
        let list = match &sel.list {
            Some(l) => Some(list_id(&self.before.names, l)?),
            None => None,
        };
        for uid in &sel.tasks {
            if !self.states.contains_key(uid) {
                return Err(format!("no readable task {uid} in this backup"));
            }
        }
        let named: BTreeSet<String> = match &list {
            Some(l) => self
                .old()
                .filter(|t| t.collection == *l)
                .map(|t| t.uid.clone())
                .collect(),
            None if sel.all => self.states.keys().cloned().collect(),
            None => sel.tasks.iter().cloned().collect(),
        };
        let state = |uid: &str| self.states.get(uid).map(|(s, _)| *s);
        let takes = |uid: &str| state(uid).is_some_and(|s| self.takes(uid, s));
        // Nothing readable is there now. What is there is replaced only in the selection.
        let lost = |uid: &str| {
            takes(uid)
                && match state(uid) {
                    Some(State::Missing | State::MaybeMoved) => true,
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
        for u in write.iter() {
            let head = self.head(u);
            let bad = |v: &str| {
                matches!(self.states.get(v), Some((State::Blocked, _)))
                    && !self.after.tasks.iter().any(|t| t.uid == v)
            };
            let relatives: Vec<&Task> = self.old().filter(|t| self.head(&t.uid) == head).collect();
            let open = |t: &&Task| Some(format!("\"{}\": {}", t.summary, self.open_question(t)?));
            let why = relatives.iter().find_map(open);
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
            }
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

    fn source(&self, uid: &str) -> &'a [u8] {
        let name = format!("data/{}", rel(self.task(uid)));
        &self.src.backup.files[&name]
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
            let broken: Vec<(&Task, &str)> = result
                .tasks
                .iter()
                .filter_map(|t| Some((t, t.blocked.as_deref()?)))
                .filter(|(t, why)| {
                    if write.contains(&t.uid) {
                        self.task(&t.uid).blocked.as_deref() != Some(why)
                    } else {
                        !was.contains(&t.uid)
                    }
                })
                .collect();
            if broken.is_empty() {
                return;
            }
            let mut out: BTreeMap<String, String> = BTreeMap::new();
            for (t, why) in broken {
                let link = result.sources.get(&t.path).and_then(|s| parent(s));
                for u in write.iter() {
                    let head = self.head(u);
                    let near = [Some(&t.uid), link.as_ref()].into_iter().flatten();
                    if near.into_iter().any(|x| x == u || x == head) {
                        out.insert(
                            u.clone(),
                            format!("\"{}\" would be read-only: {why}", t.summary),
                        );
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
    let parents = before
        .report
        .tasks
        .iter()
        .filter_map(|t| {
            let p = parent(before.report.sources.get(&t.path)?)?;
            Some((t.uid.clone(), p))
        })
        .collect();
    let mut p = Planner {
        sel,
        src,
        now: current,
        before,
        after: super::drops::load(&current.files, tz),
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

    let items: Vec<Item> = p
        .old()
        .filter(|t| named.contains(&t.uid) || picked.contains(&t.uid))
        .map(|t| {
            let (state, why) = p.states[&t.uid].clone();
            let restore = write.contains(&t.uid);
            let now = p.after.tasks.iter().find(|n| restore && n.uid == t.uid);
            Item {
                state,
                uid: t.uid.clone(),
                title: t.summary.clone(),
                list: p.before.list_name(&t.collection),
                path: rel(t),
                restore,
                added: !named.contains(&t.uid),
                why,
                fields: now.map_or_else(Vec::new, |n| {
                    fields(n, &p.after.sources[&n.path], t, p.source(&t.uid), tz)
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
    let copied = |t: &&&Task| {
        t.rrule.is_some()
            && p.after
                .tasks
                .iter()
                .any(|c| c.copy_of.as_ref() == Some(&t.uid) && !p.states.contains_key(&c.uid))
    };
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
    let list = match &sel.list {
        Some(l) => Some(list_id(&p.before.names, l)?),
        None => None,
    };
    let unreadable = p.before.report.errors.iter().map(|(path, _)| path);
    let unreadable: Vec<String> = unreadable
        .filter(|f| p.before.report.sources.get(*f) != p.after.sources.get(*f))
        .map(|f| f.to_string_lossy().into_owned())
        .filter(|f| {
            let of_list = |l: &String| f.starts_with(&format!("{l}/"));
            sel.all || list.as_ref().is_some_and(of_list)
        })
        .collect();
    let hash = |s: &str| sha256(s.as_bytes());
    let relied = serde_json::json!({
        "backup": src.backup.manifest,
        "selection": sel,
        "items": items,
        "writes": writes
            .iter()
            .map(|w| (&w.path, w.before.as_deref().map(hash), w.after.as_deref().map(hash)))
            .collect::<Vec<_>>(),
        "holds": holds.iter().map(|(n, s)| (n, hash(s))).collect::<Vec<_>>(),
        "conflicts": current.conflicts,
        "repeats": repeats,
    });
    Ok(Plan {
        preview: Preview {
            backup: src.backup.manifest.id.clone(),
            created: src.backup.manifest.created,
            digest: hash(&relied.to_string()),
            reminders: written.iter().copied().filter(rings).count(),
            repeats,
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
