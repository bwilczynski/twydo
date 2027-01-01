//! Views over a loaded vdir: membership, date groups, sorting and sidebar counts (spec §7, §8).
//!
//! Everything here is a pure function of a [`Snapshot`] and the caller's `now`; nothing writes.
//! Calendar arithmetic uses `now`'s timezone: `today` is `now.date_naive()` and days are
//! calendar days, so DST changes never shift a group.

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use chrono::{DateTime, Days, NaiveDate};
use chrono_tz::Tz;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::config::{Config, ListPrefs, Sort, SortField, StorageFormat};
use crate::ical::value::{IcalDateTime, Resolved};
use crate::model::own::parent_links;
use crate::model::{Status, Task};
use crate::search::{Due, Hits, TaskTest};
use crate::vdir::{Collection, LoadReport};

const BROKEN_PARENT: &str = "broken parent link";

/// What a family needs a client to know about a task, read from the files' own parent links
/// (new format only). Computed by the daemon; a client rebuilt from the wire carries it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct FamilyFacts {
    /// Direct subtasks that completing the task would complete.
    pub open_subtasks: u32,
    /// Whether a subtask can be added under the task.
    pub addable: bool,
}

/// Loaded tasks plus the parent/child structure derived from `RELATED-TO`.
#[derive(Debug, Clone)]
pub struct Snapshot {
    pub tasks: Vec<Task>,
    pub collections: Vec<Collection>,
    pub config: Config,
    /// Files the load could not read or parse, with the reason.
    pub errors: Vec<(PathBuf, String)>,
    parents: Vec<Option<usize>>,
    children: Vec<Vec<usize>>,
    sources: HashMap<PathBuf, Vec<u8>>,
    parent_links: HashMap<PathBuf, Vec<String>>,
    /// UIDs of tasks with a queued edit laid over them.
    pending: HashSet<String>,
    /// UIDs a queued completion touches, including a series the overlay advanced to its next
    /// occurrence (still open, so not recognisable by status).
    completing: HashSet<String>,
    /// uid -> [`rev_of`] the file's bytes.
    revs: HashMap<String, String>,
    /// uid -> index of the first task with it.
    by_uid: HashMap<String, usize>,
    /// Parent links read from the original bytes; built on first use, reset by `set_source`.
    links: OnceLock<ParentIndex>,
    /// Family facts a daemon computed, by task index; a client has no file bytes to read.
    family: Option<Vec<Option<FamilyFacts>>>,
}

/// What one task's file says about its parent links.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Source {
    /// No bytes were loaded for the task's path.
    Absent,
    /// The bytes do not parse, or hold no master `VTODO`.
    Unparseable,
    /// The master's parent links (the reader's predicate), trimmed, in file order.
    Links(Vec<String>),
}

/// Parent links of every task, read once from the snapshot's original bytes.
#[derive(Debug, Clone)]
pub(crate) struct ParentIndex {
    /// By task index.
    pub(crate) sources: Vec<Source>,
    /// Parent UID -> tasks linking to it, in task order, each listed once.
    pub(crate) by_parent: HashMap<String, Vec<usize>>,
    /// Tasks whose membership cannot be read from `sources` alone: no bytes, bytes that do
    /// not parse, or a task classified `unreadable`. In task order.
    pub(crate) unsure: Vec<usize>,
}

impl ParentIndex {
    fn build(snap: &Snapshot) -> ParentIndex {
        let mut sources = Vec::with_capacity(snap.tasks.len());
        let mut by_parent: HashMap<String, Vec<usize>> = HashMap::new();
        let mut unsure = Vec::new();
        for (j, t) in snap.tasks.iter().enumerate() {
            let source = if let Some(links) = snap.parent_links.get(&t.path) {
                Source::Links(links.clone())
            } else if let Some(bytes) = snap.source(&t.path) {
                crate::ical::parse(bytes)
                    .ok()
                    .and_then(|cal| crate::model::own::master_todo(&cal).map(parent_links))
                    .map_or(Source::Unparseable, Source::Links)
            } else {
                Source::Absent
            };
            if let Source::Links(l) = &source {
                for p in l {
                    let v = by_parent.entry(p.clone()).or_default();
                    if v.last() != Some(&j) {
                        v.push(j);
                    }
                }
            }
            if !matches!(source, Source::Links(_)) || t.blocked.as_deref() == Some("unreadable") {
                unsure.push(j);
            }
            sources.push(source);
        }
        ParentIndex {
            sources,
            by_parent,
            unsure,
        }
    }
}

/// A task file's revision: the first 16 lowercase hex digits of the SHA-256 of its bytes.
pub fn rev_of(bytes: &[u8]) -> String {
    Sha256::digest(bytes)[..8]
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

impl Snapshot {
    /// Resolve parent links once. A link to a missing UID, and every link on a cycle, is cut
    /// and the task gets the warning `"broken parent link"`.
    pub fn new(report: LoadReport, config: Config) -> Snapshot {
        let mut tasks = report.tasks;
        let mut by_uid: HashMap<String, usize> = HashMap::new();
        for (i, t) in tasks.iter().enumerate() {
            by_uid.entry(t.uid.clone()).or_insert(i);
        }

        let mut parents: Vec<Option<usize>> = Vec::with_capacity(tasks.len());
        let mut broken = vec![false; tasks.len()];
        for (i, t) in tasks.iter().enumerate() {
            let p = t.parent.as_deref().map(|uid| by_uid.get(uid).copied());
            match p {
                Some(None) => {
                    broken[i] = true;
                    parents.push(None);
                }
                Some(Some(p)) => parents.push(Some(p)),
                None => parents.push(None),
            }
        }
        cut_cycles(&mut parents, &mut broken);

        let mut children = vec![Vec::new(); tasks.len()];
        for (i, p) in parents.iter().enumerate() {
            if let Some(p) = p {
                children[*p].push(i);
            }
        }

        for (i, t) in tasks.iter_mut().enumerate() {
            if broken[i] && !t.warnings.iter().any(|w| w == BROKEN_PARENT) {
                t.warnings.push(BROKEN_PARENT.to_string());
            }
        }

        let revs = tasks
            .iter()
            .filter_map(|t| {
                report
                    .sources
                    .get(&t.path)
                    .map(|b| (t.uid.clone(), rev_of(b)))
            })
            .collect();
        Snapshot {
            tasks,
            collections: report.collections,
            config,
            errors: report.errors,
            parents,
            children,
            sources: report.sources,
            parent_links: report.parent_links,
            pending: HashSet::new(),
            completing: HashSet::new(),
            revs,
            by_uid,
            links: OnceLock::new(),
            family: None,
        }
    }

    /// A snapshot with no tasks and no lists: what a client shows before the daemon has sent
    /// one.
    pub fn empty(config: Config) -> Snapshot {
        Snapshot::new(LoadReport::default(), config)
    }

    /// Replaces the per-task revisions (uid -> rev), e.g. with those a daemon sent.
    pub fn with_revs(mut self, revs: HashMap<String, String>) -> Snapshot {
        self.revs = revs;
        self
    }

    /// Uses these family facts (by task index) instead of reading them from file bytes.
    pub fn with_family(mut self, family: Vec<Option<FamilyFacts>>) -> Snapshot {
        self.family = Some(family);
        self
    }

    /// Family facts derived from stored parent links or supplied by the daemon.
    pub fn family(&self, idx: usize) -> Option<FamilyFacts> {
        if let Some(f) = &self.family {
            return f.get(idx).copied().flatten();
        }
        // Without the files' bytes there is nothing to derive them from: a client that was sent
        // no facts has none, rather than guessing a childless, closed family.
        (self.storage_format() == StorageFormat::New
            && self.source(&self.tasks[idx].path).is_some())
        .then(|| crate::own::family_facts(self, idx))
    }

    /// The storage format of the vdir this snapshot describes: the daemon's bound format, or
    /// the one a client received on the wire.
    pub fn storage_format(&self) -> StorageFormat {
        self.config.storage.format
    }

    /// The revision of task `idx`'s file, when known.
    pub fn rev(&self, idx: usize) -> Option<&str> {
        self.revs.get(&self.tasks[idx].uid).map(String::as_str)
    }

    /// Every UID marked pending, those of deleted tasks too.
    pub fn pending_uids(&self) -> &HashSet<String> {
        &self.pending
    }

    /// Marks the tasks with these UIDs as having a queued, not yet applied, edit.
    pub fn with_pending(mut self, uids: HashSet<String>) -> Snapshot {
        self.pending = uids;
        self
    }

    /// Marks the UIDs a queued completion touches.
    pub fn with_completing(mut self, uids: HashSet<String>) -> Snapshot {
        self.completing = uids;
        self
    }

    /// Whether a queued completion touches `uid`.
    pub fn is_completing(&self, uid: &str) -> bool {
        self.completing.contains(uid)
    }

    /// Whether task `idx` shows a queued edit that is not on disk yet.
    pub fn is_pending(&self, idx: usize) -> bool {
        self.pending.contains(&self.tasks[idx].uid)
    }

    /// Indices of the tasks whose parent is `idx`, in load order.
    pub fn children(&self, idx: usize) -> &[usize] {
        &self.children[idx]
    }

    pub fn parent(&self, idx: usize) -> Option<usize> {
        self.parents[idx]
    }

    /// How many children of `idx` are neither completed nor cancelled.
    pub fn open_items(&self, idx: usize) -> usize {
        self.children[idx]
            .iter()
            .filter(|&&c| self.tasks[c].status == Status::Open)
            .count()
    }

    /// The bytes of the file at `path` as loaded (a task's `path`).
    pub fn source(&self, path: &Path) -> Option<&[u8]> {
        self.sources.get(path).map(Vec::as_slice)
    }

    /// Every loaded file's bytes, by path.
    pub(crate) fn sources(&self) -> &HashMap<PathBuf, Vec<u8>> {
        &self.sources
    }

    #[cfg(test)]
    pub(crate) fn set_source(&mut self, path: &Path, bytes: Vec<u8>) {
        self.sources.insert(path.to_path_buf(), bytes);
        self.parent_links.remove(path);
        self.links = OnceLock::new();
    }

    /// The parent links of every task, read from the original bytes on first use.
    pub(crate) fn links(&self) -> &ParentIndex {
        self.links.get_or_init(|| ParentIndex::build(self))
    }

    /// Index of the first task with `uid`.
    pub fn find(&self, uid: &str) -> Option<usize> {
        self.by_uid.get(uid).copied()
    }

    /// The configured timezone (see [`Config::tz`]).
    pub fn tz(&self) -> Tz {
        self.config.tz()
    }

    pub fn prefs(&self, idx: usize) -> ListPrefs {
        self.config.list_prefs(&self.tasks[idx].collection)
    }

    /// The lists with `task`, one not written yet, and those of its family that decide where a
    /// view shows it: the tasks above it and the other children of its parent. Returns the
    /// index of `task` too.
    pub fn with_draft(&self, task: Task) -> (Snapshot, usize) {
        let mut tasks = Vec::new();
        let parent = task.parent.as_deref().and_then(|p| self.find(p));
        if let Some(p) = parent {
            let above = std::iter::successors(Some(p), |&i| self.parent(i));
            tasks.extend(above.map(|i| self.tasks[i].clone()));
            tasks.extend(self.children(p).iter().map(|&i| self.tasks[i].clone()));
        }
        let idx = tasks.len();
        tasks.push(task);
        let report = LoadReport {
            collections: self.collections.clone(),
            tasks,
            ..LoadReport::default()
        };
        (Snapshot::new(report, self.config.clone()), idx)
    }
}

/// Cut the parent link of every task that lies on a cycle, marking it broken.
fn cut_cycles(parents: &mut [Option<usize>], broken: &mut [bool]) {
    // 0 = unvisited, 1 = on the current walk, 2 = finished.
    let mut state = vec![0u8; parents.len()];
    for start in 0..parents.len() {
        let mut walk = Vec::new();
        let mut cur = Some(start);
        while let Some(i) = cur {
            match state[i] {
                2 => break,
                1 => {
                    let from = walk.iter().position(|&w| w == i).expect("on walk");
                    for &c in &walk[from..] {
                        parents[c] = None;
                        broken[c] = true;
                    }
                    break;
                }
                _ => {
                    state[i] = 1;
                    walk.push(i);
                    cur = parents[i];
                }
            }
        }
        for i in walk {
            state[i] = 2;
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum View {
    Today,
    All,
    Done,
    /// The filter `is:open due:<Nd` over the lists of All: overdue tasks are included.
    NextDays(u32),
    /// One collection, by id.
    List(String),
    /// The results of a query. Its tasks come from [`Hits`], so only [`build_search`] and
    /// [`search_child_places`] show any; the sidebar of this module never lists it.
    Search,
    /// The results of a saved filter, by its name: the tasks and the layout of [`View::Search`]
    /// for its query. The sidebar of this module never lists it either.
    Filter(String),
}

/// The Next N Days view the sidebar shows.
pub const NEXT_7_DAYS: View = View::NextDays(7);

/// Which of a view's tasks have a row of their own. Each view has one built in; a client may show
/// it in the other, with the same tasks, counts and groups.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Layout {
    /// A task whose parent is in the view too goes beneath that parent.
    Tree,
    /// Every task has one.
    Flat,
}

impl Layout {
    pub fn name(self) -> &'static str {
        match self {
            Layout::Tree => "tree",
            Layout::Flat => "flat",
        }
    }

    pub fn other(self) -> Layout {
        match self {
            Layout::Tree => Layout::Flat,
            Layout::Flat => Layout::Tree,
        }
    }
}

impl View {
    /// The layout the view has unless a client asks for the other.
    pub fn built_in_layout(&self) -> Layout {
        match self {
            View::All | View::List(_) => Layout::Tree,
            View::Today | View::Done | View::NextDays(_) | View::Search | View::Filter(_) => {
                Layout::Flat
            }
        }
    }
}

/// Section headers, in display order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum DateGroup {
    Overdue,
    InProgress,
    LaterToday,
    Today,
    Tomorrow,
    DayAfterTomorrow,
    Next7Days,
    Next2Weeks,
    Next30Days,
    Future,
    NoDueDate,
    CompletedOn(NaiveDate),
    /// A view sorted by title or creation: one list without a date header.
    Ungrouped,
    /// Completed work at the bottom of All and ordinary lists.
    Done,
}

/// The section header text for a date group; `None` for an ungrouped view.
pub fn group_label(g: DateGroup, today: NaiveDate) -> Option<String> {
    Some(match g {
        DateGroup::Overdue => "OVERDUE".to_string(),
        DateGroup::InProgress => "IN PROGRESS".into(),
        DateGroup::LaterToday => "LATER TODAY".into(),
        DateGroup::Today => "TODAY".into(),
        DateGroup::Tomorrow => "TOMORROW".into(),
        DateGroup::DayAfterTomorrow => "DAY AFTER TOMORROW".into(),
        DateGroup::Next7Days => "NEXT 7 DAYS".into(),
        DateGroup::Next2Weeks => "NEXT 2 WEEKS".into(),
        DateGroup::Next30Days => "NEXT 30 DAYS".into(),
        DateGroup::Future => "FUTURE".into(),
        DateGroup::Done => "DONE".into(),
        DateGroup::NoDueDate => "NO DUE DATE".into(),
        DateGroup::CompletedOn(d) if d == today => "TODAY".into(),
        DateGroup::CompletedOn(d) if d.succ_opt() == Some(today) => "YESTERDAY".into(),
        DateGroup::CompletedOn(d) => d.format("%a %-d %b").to_string(),
        DateGroup::Ungrouped => return None,
    })
}

/// The Inbox: the config's `default_list` when that list exists, else the list named Inbox.
/// `None` when neither exists; it never falls back to an arbitrary list.
pub fn inbox_list(snap: &Snapshot) -> Option<String> {
    inbox_in(&snap.collections, &snap.config)
}

/// [`inbox_list`] over bare collections and a configuration.
pub fn inbox_in(lists: &[Collection], config: &Config) -> Option<String> {
    let configured = config
        .default_list
        .as_ref()
        .filter(|id| lists.iter().any(|c| &c.id == *id));
    configured.cloned().or_else(|| {
        lists
            .iter()
            .find(|c| {
                c.display_name
                    .as_deref()
                    .unwrap_or(&c.id)
                    .eq_ignore_ascii_case("inbox")
            })
            .map(|c| c.id.clone())
    })
}

/// One sidebar line: a group heading, or a selectable view.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SidebarEntry {
    Heading(String),
    Item(View),
}

/// The sidebar in display order: the focus lists (the visible [`inbox_list`], then Today,
/// Next 7 Days, All and Done), then the other visible lists (each configured group under its
/// heading, in order; the rest under "Lists"). Within a heading, lists with a synced order
/// come first, by it, then the rest and ties by display name, then id. The renderer draws
/// exactly this, so navigation follows what is shown; a sidebar move mode in a client may
/// overlay a pending order on it.
pub fn sidebar(snap: &Snapshot) -> Vec<SidebarEntry> {
    sidebar_in(&snap.collections, &snap.config)
}

/// [`sidebar`] over bare collections and a configuration: it reads no task.
pub fn sidebar_in(collections: &[Collection], config: &Config) -> Vec<SidebarEntry> {
    let find = |id: &str| collections.iter().find(|c| c.id == id);
    let shown = |id: &str| {
        let p = config.list_prefs(id);
        !p.archived && !p.hidden && find(id).is_some()
    };
    let name = |c: &Collection| c.display_name.clone().unwrap_or_else(|| c.id.clone());
    let by_order = |mut lists: Vec<&Collection>| -> Vec<String> {
        lists.sort_by_cached_key(|c| {
            (
                c.order.is_none(),
                c.order,
                name(c).to_lowercase(),
                c.id.clone(),
            )
        });
        lists.into_iter().map(|c| c.id.clone()).collect()
    };
    let inbox = inbox_in(collections, config).filter(|id| shown(id));
    let mut out: Vec<SidebarEntry> = inbox
        .iter()
        .map(|id| View::List(id.clone()))
        .chain([View::Today, NEXT_7_DAYS, View::All, View::Done])
        .map(SidebarEntry::Item)
        .collect();

    let mut placed: Vec<String> = inbox.iter().cloned().collect();
    for g in &config.groups {
        let mut lists: Vec<&Collection> = Vec::new();
        for l in &g.lists {
            if shown(l) && !placed.contains(l) && !lists.iter().any(|c| &c.id == l) {
                lists.extend(find(l));
            }
        }
        if lists.is_empty() {
            continue;
        }
        out.push(SidebarEntry::Heading(g.name.clone()));
        for id in by_order(lists) {
            placed.push(id.clone());
            out.push(SidebarEntry::Item(View::List(id)));
        }
    }
    let rest: Vec<&Collection> = collections
        .iter()
        .filter(|c| shown(&c.id) && !placed.contains(&c.id))
        .collect();
    if !rest.is_empty() {
        out.push(SidebarEntry::Heading("Lists".into()));
        out.extend(
            by_order(rest)
                .into_iter()
                .map(|id| SidebarEntry::Item(View::List(id))),
        );
    }
    out
}

/// Every list id: those of the [`sidebar`] in its order, then the hidden and archived ones.
pub fn lists_in_order(snap: &Snapshot) -> Vec<String> {
    let entries = sidebar(snap).into_iter();
    let mut out: Vec<String> = entries
        .filter_map(|e| match e {
            SidebarEntry::Item(View::List(id)) => Some(id),
            _ => None,
        })
        .collect();
    let lists = snap.collections.iter();
    let mut rest: Vec<_> = lists.filter(|c| !out.contains(&c.id)).collect();
    rest.sort_by_cached_key(|c| {
        let name = list_name(snap, &c.id).to_lowercase();
        (c.order.is_none(), c.order, name, c.id.clone())
    });
    out.extend(rest.into_iter().map(|c| c.id.clone()));
    out
}

/// The visible list ids of the heading (a group or "Lists") that shows `id`, in display
/// order. `None` for the Inbox at the top, a hidden or archived list, or an unknown id.
pub fn heading_lists(snap: &Snapshot, id: &str) -> Option<Vec<String>> {
    heading_lists_in(&snap.collections, &snap.config, id)
}

/// [`heading_lists`] over bare collections and a configuration.
pub fn heading_lists_in(
    collections: &[Collection],
    config: &Config,
    id: &str,
) -> Option<Vec<String>> {
    let mut run: Vec<String> = Vec::new();
    let mut under_heading = false;
    for entry in sidebar_in(collections, config) {
        match entry {
            SidebarEntry::Heading(_) => {
                if run.iter().any(|l| l == id) {
                    break;
                }
                run.clear();
                under_heading = true;
            }
            SidebarEntry::Item(View::List(l)) if under_heading => run.push(l),
            SidebarEntry::Item(_) => {}
        }
    }
    run.iter().any(|l| l == id).then_some(run)
}

/// The sidebar / status name of a view.
pub fn view_name(snap: &Snapshot, view: &View) -> String {
    match view {
        View::Today => "Today".into(),
        View::All => "All".into(),
        View::Done => "Done".into(),
        View::NextDays(1) => "Next 1 Day".into(),
        View::NextDays(n) => format!("Next {n} Days"),
        View::List(id) => list_name(snap, id),
        View::Search => "Search".into(),
        View::Filter(name) => name.clone(),
    }
}

/// A list's display name, or its id when it has none.
pub fn list_name(snap: &Snapshot, id: &str) -> String {
    snap.collections
        .iter()
        .find(|c| c.id == id)
        .and_then(|c| c.display_name.clone())
        .unwrap_or_else(|| id.to_string())
}

/// The list new tasks go to outside a list: the [`inbox_list`], else the first list. Empty
/// when there is no list.
pub fn default_list(snap: &Snapshot) -> String {
    inbox_list(snap)
        .or_else(|| snap.collections.first().map(|c| c.id.clone()))
        .unwrap_or_default()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Row {
    /// Index into [`Snapshot::tasks`].
    pub task: usize,
    pub depth: u8,
    /// The task's parent, for rows shown away from it (or nested under it).
    pub parent_hint: Option<usize>,
}

/// Sidebar count, shown as `due_or_overdue|total`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Counts {
    pub due_or_overdue: usize,
    pub total: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ViewResult {
    pub groups: Vec<(DateGroup, Vec<Row>)>,
    pub counts: Counts,
    /// The view's own tasks, open or closed, that no row shows: they are beneath collapsed
    /// parents.
    pub hidden: usize,
}

// ---------- time ----------

/// A date-only value, or an instant in `now`'s zone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum When {
    Date(NaiveDate),
    At(DateTime<Tz>),
}

impl When {
    fn of(v: &IcalDateTime, tz: Tz) -> When {
        match v.resolve(tz).0 {
            Resolved::Date(d) => When::Date(d),
            Resolved::Instant(t) => When::At(t.with_timezone(&tz)),
        }
    }

    fn date(self) -> NaiveDate {
        match self {
            When::Date(d) => d,
            When::At(t) => t.date_naive(),
        }
    }

    /// Before `now`: a date before today, or an instant before now.
    fn is_past(self, now: DateTime<Tz>) -> bool {
        match self {
            When::Date(d) => d < now.date_naive(),
            When::At(t) => t < now,
        }
    }

    /// Reached: a date on or before today, or an instant at or before now.
    fn is_reached(self, now: DateTime<Tz>) -> bool {
        match self {
            When::Date(d) => d <= now.date_naive(),
            When::At(t) => t <= now,
        }
    }

    /// Sort key: day, then timed before date-only, then instant.
    fn key(self) -> (NaiveDate, bool, Option<DateTime<Tz>>) {
        match self {
            When::Date(d) => (d, true, None),
            When::At(t) => (t.date_naive(), false, Some(t)),
        }
    }
}

/// The calendar day of `v` in `tz`, as the views count it.
pub(crate) fn local_day(v: &IcalDateTime, tz: Tz) -> NaiveDate {
    When::of(v, tz).date()
}

struct Clock {
    now: DateTime<Tz>,
    tz: Tz,
    today: NaiveDate,
}

impl Clock {
    fn new(now: DateTime<Tz>) -> Clock {
        Clock {
            now,
            tz: now.timezone(),
            today: now.date_naive(),
        }
    }

    fn when(&self, v: Option<&IcalDateTime>) -> Option<When> {
        v.map(|v| When::of(v, self.tz))
    }

    fn overdue(&self, t: &Task) -> bool {
        self.when(t.due.as_ref())
            .is_some_and(|w| w.is_past(self.now))
    }

    fn started(&self, t: &Task) -> bool {
        self.when(t.start.as_ref())
            .is_some_and(|w| w.is_reached(self.now))
    }

    fn due_today(&self, t: &Task) -> bool {
        self.when(t.due.as_ref())
            .is_some_and(|w| w.date() == self.today)
    }

    fn due_or_overdue(&self, t: &Task) -> bool {
        self.due_today(t) || self.overdue(t)
    }

    /// The last 30 local calendar days, including today. An unknown date is not recent.
    fn recently_closed(&self, t: &Task) -> bool {
        t.status != Status::Open
            && self
                .when(t.closed_at())
                .is_some_and(|w| (0..30).contains(&(self.today - w.date()).num_days()))
    }
}

// ---------- membership ----------

/// The lists a built-in view looks in.
#[derive(Clone, Copy)]
enum Scope<'a> {
    /// Visible, and shown in Today.
    Today,
    /// Visible, and shown in All.
    All,
    /// Shown in Done, also when archived.
    Done,
    One(&'a str),
}

impl Scope<'_> {
    fn holds(self, s: &Snapshot, idx: usize) -> bool {
        if let Scope::One(id) = self {
            return s.tasks[idx].collection == id;
        }
        let p = s.prefs(idx);
        let visible = !p.archived && !p.hidden;
        match self {
            Scope::Today => visible && p.show_in_today,
            Scope::All => visible && p.show_in_all,
            Scope::Done => !p.hidden && p.show_in_done,
            Scope::One(_) => unreachable!("answered above"),
        }
    }
}

/// What a built-in view asks of a task in one of its lists.
#[derive(Clone, Copy)]
enum Ask {
    /// Open, and due by the end of today or started.
    Actionable,
    /// Open, with a due day before this one.
    DueBefore(NaiveDate),
    Closed,
    OpenOrRecentlyClosed,
}

/// A built-in view as a predefined filter. Each task is tested on its own, subtasks too.
struct Criteria<'a> {
    scope: Scope<'a>,
    ask: Ask,
}

impl<'a> Criteria<'a> {
    /// `None` for the views whose tasks come from a query.
    fn of(v: &'a View, c: &Clock) -> Option<Criteria<'a>> {
        let (scope, ask) = match v {
            View::Today => (Scope::Today, Ask::Actionable),
            View::NextDays(n) => {
                let end = c.today.checked_add_days(Days::new(u64::from(*n)));
                let end = end.unwrap_or(NaiveDate::MAX);
                (Scope::All, Ask::DueBefore(end))
            }
            View::Done => (Scope::Done, Ask::Closed),
            View::All => (Scope::All, Ask::OpenOrRecentlyClosed),
            View::List(id) => (Scope::One(id), Ask::OpenOrRecentlyClosed),
            View::Search | View::Filter(_) => return None,
        };
        Some(Criteria { scope, ask })
    }

    fn holds(&self, s: &Snapshot, idx: usize, c: &Clock) -> bool {
        let t = &s.tasks[idx];
        let open = TaskTest::Status(Status::Open).holds(t, c.tz);
        let asked = match self.ask {
            Ask::Actionable => open && (c.due_or_overdue(t) || c.started(t)),
            Ask::DueBefore(day) => open && TaskTest::Due(Due::Before(day)).holds(t, c.tz),
            Ask::Closed => !open,
            Ask::OpenOrRecentlyClosed => open || c.recently_closed(t),
        };
        asked && self.scope.holds(s, idx)
    }
}

/// Which tasks belong to the built-in view `v` on their own merits, by index. None do for a
/// view whose tasks come from a query.
fn matches(s: &Snapshot, v: &View, c: &Clock) -> Vec<bool> {
    let criteria = Criteria::of(v, c);
    (0..s.tasks.len())
        .map(|i| criteria.as_ref().is_some_and(|f| f.holds(s, i, c)))
        .collect()
}

/// The tasks of the built-in view `v`, whatever is expanded.
pub(crate) fn members(s: &Snapshot, v: &View, now: DateTime<Tz>) -> Vec<usize> {
    let found = matches(s, v, &Clock::new(now));
    (0..found.len()).filter(|&i| found[i]).collect()
}

/// Why a view does not count an open task among its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LeftOut {
    /// The list is archived, hidden or switched off for this view.
    ByList,
    /// Today: neither due nor started by now.
    NotYet,
    /// Next N Days, without a due date.
    NoDue,
    /// Next N Days: due after them.
    DueLater,
    /// Done has closed tasks only.
    Open,
    /// A list view of another list.
    OtherList,
    /// Not among the results of a query.
    NoHit,
}

/// Why the open task `idx` does not belong to view `v` on its own merits; `None` when it does.
/// `hits` are the results that a search or a filter shows.
pub fn left_out(
    s: &Snapshot,
    idx: usize,
    v: &View,
    hits: &Hits,
    now: DateTime<Tz>,
) -> Option<LeftOut> {
    if matches!(v, View::Search | View::Filter(_)) {
        return (!hits.contains(idx)).then_some(LeftOut::NoHit);
    }
    let c = Clock::new(now);
    if Criteria::of(v, &c).is_some_and(|f| f.holds(s, idx, &c)) {
        return None;
    }
    let p = s.prefs(idx);
    let visible = !p.archived && !p.hidden;
    Some(match v {
        View::Done => LeftOut::Open,
        View::List(_) => LeftOut::OtherList,
        View::Today if visible && p.show_in_today => LeftOut::NotYet,
        View::NextDays(_) if visible && p.show_in_all => match s.tasks[idx].due {
            None => LeftOut::NoDue,
            Some(_) => LeftOut::DueLater,
        },
        _ => LeftOut::ByList,
    })
}

/// The counts of `found`: the open tasks, with those due or overdue; in Done the closed ones.
fn count(s: &Snapshot, found: &[bool], c: &Clock, done: bool) -> Counts {
    let mut out = Counts::default();
    for (t, _) in s.tasks.iter().zip(found).filter(|(_, f)| **f) {
        if done {
            out.total += 1;
        } else if t.status == Status::Open {
            out.total += 1;
            out.due_or_overdue += usize::from(c.due_or_overdue(t));
        }
    }
    out
}

/// Sidebar counts include matching subtasks regardless of expansion. Done reports its total.
pub fn counts(s: &Snapshot, v: &View, now: DateTime<Tz>) -> Counts {
    let c = Clock::new(now);
    count(s, &matches(s, v, &c), &c, *v == View::Done)
}

// ---------- groups ----------

fn bucket(days: i64) -> DateGroup {
    match days {
        0 => DateGroup::Today,
        1 => DateGroup::Tomorrow,
        2 => DateGroup::DayAfterTomorrow,
        3..=6 => DateGroup::Next7Days,
        7..=13 => DateGroup::Next2Weeks,
        14..=29 => DateGroup::Next30Days,
        _ => DateGroup::Future,
    }
}

fn group_by(s: &Snapshot, idx: usize, c: &Clock, in_today: bool, field: SortField) -> DateGroup {
    let t = &s.tasks[idx];
    if c.overdue(t) {
        return DateGroup::Overdue;
    }
    if in_today {
        match c.when(t.due.as_ref()) {
            Some(When::At(due)) if due.date_naive() == c.today && due >= c.now => {
                return DateGroup::LaterToday;
            }
            Some(w) if w.date() == c.today => return DateGroup::Today,
            _ => {}
        }
        if c.started(t) {
            return DateGroup::InProgress;
        }
    }
    let anchor = match field {
        SortField::Start => t.start.as_ref(),
        _ => t.due.as_ref(),
    };
    match c.when(anchor) {
        None => DateGroup::NoDueDate,
        Some(w) => match (w.date() - c.today).num_days() {
            // Only a start date can be in the past without the task being overdue.
            d if d < 0 => DateGroup::InProgress,
            d => bucket(d),
        },
    }
}

/// The due-date group of task `idx`. `in_today` enables the Today-only groups
/// (In Progress for started tasks, Later Today for timed tasks still ahead today).
pub fn date_group(s: &Snapshot, idx: usize, now: DateTime<Tz>, in_today: bool) -> DateGroup {
    group_by(s, idx, &Clock::new(now), in_today, SortField::Due)
}

// ---------- sorting ----------

#[derive(Clone, Copy)]
enum Key {
    Field(SortField),
    /// Completion time, newest first (Done).
    Completed,
}

fn date_cmp(a: Option<When>, b: Option<When>, descending: bool) -> Ordering {
    match (a, b) {
        (Some(a), Some(b)) => {
            let o = a.key().cmp(&b.key());
            if descending { o.reverse() } else { o }
        }
        // Missing values sort last either way.
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => Ordering::Equal,
    }
}

fn compare(s: &Snapshot, c: &Clock, key: Key, descending: bool, a: usize, b: usize) -> Ordering {
    let (ta, tb) = (&s.tasks[a], &s.tasks[b]);
    let primary = match key {
        Key::Field(SortField::Due) => {
            date_cmp(c.when(ta.due.as_ref()), c.when(tb.due.as_ref()), descending)
        }
        Key::Field(SortField::Start) => date_cmp(
            c.when(ta.start.as_ref()),
            c.when(tb.start.as_ref()),
            descending,
        ),
        Key::Field(SortField::Creation) => date_cmp(
            c.when(ta.created.as_ref()),
            c.when(tb.created.as_ref()),
            descending,
        ),
        Key::Field(SortField::Title) => {
            let o = ta.summary.to_lowercase().cmp(&tb.summary.to_lowercase());
            if descending { o.reverse() } else { o }
        }
        Key::Completed => date_cmp(c.when(ta.closed_at()), c.when(tb.closed_at()), !descending),
    };
    primary
        .then_with(|| ta.summary.to_lowercase().cmp(&tb.summary.to_lowercase()))
        .then_with(|| ta.summary.cmp(&tb.summary))
        .then_with(|| ta.uid.cmp(&tb.uid))
}

/// Nested items retain their sequence independently of the containing list's sort.
/// For equal ranks, creation time orders older items first.
/// `tz` resolves floating creation timestamps consistently with the current view.
pub fn compare_items(s: &Snapshot, tz: Tz, a: usize, b: usize) -> Ordering {
    let (a, b) = (&s.tasks[a], &s.tasks[b]);
    a.order
        .unwrap_or(0)
        .cmp(&b.order.unwrap_or(0))
        .then_with(|| {
            date_cmp(
                a.created.as_ref().map(|v| When::of(v, tz)),
                b.created.as_ref().map(|v| When::of(v, tz)),
                false,
            )
        })
        .then_with(|| a.uid.cmp(&b.uid))
}

// ---------- layout ----------

/// The date groups of a view.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GroupBy {
    /// By due date, or as the sort of a list says, with closed tasks under Done.
    Due,
    /// Due today or overdue, and work in progress.
    Today,
    /// By the day a task was closed.
    Closed,
}

/// How a view places its tasks.
#[derive(Debug, Clone, Copy)]
struct Presentation {
    layout: Layout,
    group_by: GroupBy,
    /// The order of the open tasks: by due date, but for a list with its own.
    sort: Sort,
    /// Whether an expanded parent also shows its open and recently closed subtasks that are not
    /// among the view's tasks. This belongs to the view, whatever its layout.
    adds: bool,
}

impl Presentation {
    fn of(s: &Snapshot, v: &View, layout: Layout) -> Presentation {
        let (group_by, sort, adds) = match v {
            View::All => (GroupBy::Due, Sort::default(), false),
            View::List(id) => (GroupBy::Due, s.config.list_prefs(id).sort, false),
            View::Today => (GroupBy::Today, Sort::default(), true),
            View::Done => (GroupBy::Closed, Sort::default(), true),
            View::NextDays(_) | View::Search | View::Filter(_) => {
                (GroupBy::Due, Sort::default(), true)
            }
        };
        Presentation {
            layout,
            group_by,
            sort,
            adds,
        }
    }
}

/// Which parents show the subtasks beneath them, by UID. The ordinary views share one, so
/// expanding a parent in one view does the same in the others. Parents start collapsed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Expansion {
    pub expanded: HashSet<String>,
}

impl FromIterator<String> for Expansion {
    /// Expanded parents, by UID.
    fn from_iter<I: IntoIterator<Item = String>>(uids: I) -> Self {
        Expansion {
            expanded: uids.into_iter().collect(),
        }
    }
}

impl Expansion {
    /// Every parent of `s` open.
    pub fn all(s: &Snapshot) -> Self {
        (0..s.tasks.len())
            .filter(|&i| !s.children(i).is_empty())
            .map(|i| s.tasks[i].uid.clone())
            .collect()
    }

    /// Whether the parent with this UID shows its subtasks.
    pub fn is_open(&self, uid: &str) -> bool {
        self.expanded.contains(uid)
    }

    /// Expand the parent with this UID if it is collapsed, else collapse it.
    pub fn toggle(&mut self, uid: &str) {
        if !self.expanded.remove(uid) {
            self.open(uid);
        }
    }

    pub fn open(&mut self, uid: &str) {
        self.expanded.insert(uid.to_string());
    }
}

fn group_of(s: &Snapshot, presentation: Presentation, c: &Clock, idx: usize) -> DateGroup {
    let t = &s.tasks[idx];
    if t.status != Status::Open {
        return match presentation.group_by {
            GroupBy::Closed => c
                .when(t.closed_at())
                .map_or(DateGroup::Ungrouped, |w| DateGroup::CompletedOn(w.date())),
            _ => DateGroup::Done,
        };
    }
    let in_today = presentation.group_by == GroupBy::Today;
    match presentation.sort.field {
        SortField::Title | SortField::Creation => DateGroup::Ungrouped,
        field => group_by(s, idx, c, in_today, field),
    }
}

/// Group display order: enum order, except Done lists the newest completion day first.
fn group_order(a: &DateGroup, b: &DateGroup) -> Ordering {
    match (a, b) {
        (DateGroup::CompletedOn(x), DateGroup::CompletedOn(y)) => y.cmp(x),
        _ => a.cmp(b),
    }
}

/// One view's placement rules over a snapshot.
struct Placing<'a> {
    s: &'a Snapshot,
    presentation: Presentation,
    c: Clock,
    /// The view's own tasks, by index.
    matches: Vec<bool>,
}

impl<'a> Placing<'a> {
    fn new(s: &'a Snapshot, v: &View, layout: Layout, now: DateTime<Tz>) -> Self {
        let c = Clock::new(now);
        Placing {
            s,
            presentation: Presentation::of(s, v, layout),
            matches: matches(s, v, &c),
            c,
        }
    }

    /// The results of a query: the hits are the tasks, wherever they are and whatever their
    /// status. No visibility setting of a list applies.
    fn of_hits(s: &'a Snapshot, hits: &Hits, layout: Layout, now: DateTime<Tz>) -> Self {
        Placing {
            s,
            presentation: Presentation::of(s, &View::Search, layout),
            c: Clock::new(now),
            matches: (0..s.tasks.len()).map(|i| hits.contains(i)).collect(),
        }
    }

    /// Whether task `i` is a row of its own. A flat layout lists every match so. Tree roots include
    /// children whose parent is absent and open children of a closed parent, which would else be
    /// under Done; date buckets do not split families.
    fn is_root(&self, i: usize) -> bool {
        self.matches[i]
            && match self.presentation.layout {
                Layout::Flat => true,
                Layout::Tree => self
                    .s
                    .parent(i)
                    .is_none_or(|p| !self.matches[p] || self.is_closed(p) && !self.is_closed(i)),
            }
    }

    fn is_closed(&self, idx: usize) -> bool {
        self.s.tasks[idx].status != Status::Open
    }

    /// Whether subtask `k` appears beneath its parent when that is expanded: it is no row of its
    /// own, and it is among the view's tasks or one the view adds.
    fn nests(&self, k: usize) -> bool {
        let added = || !self.is_closed(k) || self.c.recently_closed(&self.s.tasks[k]);
        !self.is_root(k) && (self.matches[k] || self.presentation.adds && added())
    }

    /// The children shown beneath `parent` when it is expanded, in item order.
    fn nested(&self, parent: usize) -> Vec<usize> {
        let s = self.s;
        let children = s.children(parent).iter().copied();
        let mut kids: Vec<usize> = children.filter(|&k| self.nests(k)).collect();
        kids.sort_by(|&a, &b| compare_items(s, self.c.tz, a, b));
        kids
    }

    fn places(&self, parent: usize) -> ChildPlaces {
        let mut out = ChildPlaces::default();
        for &k in self.s.children(parent) {
            if self.is_root(k) {
                out.separate += 1;
            } else if self.nests(k) {
                out.nested += 1;
            } else {
                out.left_out += 1;
            }
        }
        out
    }

    /// Open tasks in the view's order, then closed ones, newest first.
    fn order(&self, a: usize, b: usize) -> Ordering {
        let (s, c) = (self.s, &self.c);
        let closed = self.is_closed(a);
        closed.cmp(&self.is_closed(b)).then_with(|| {
            if closed {
                compare(s, c, Key::Completed, false, a, b)
            } else {
                let sort = self.presentation.sort;
                compare(s, c, Key::Field(sort.field), sort.descending, a, b)
            }
        })
    }

    /// The view's rows under their date groups, in display order.
    fn groups(&self, expansion: &Expansion) -> Vec<(DateGroup, Vec<Row>)> {
        let (s, c) = (self.s, &self.c);
        let mut top: Vec<usize> = (0..s.tasks.len()).filter(|&i| self.is_root(i)).collect();
        top.sort_by(|&a, &b| self.order(a, b));

        let mut groups: Vec<(DateGroup, Vec<Row>)> = Vec::new();
        for idx in top {
            let g = group_of(s, self.presentation, c, idx);
            let rows = match groups.iter_mut().find(|(k, _)| *k == g) {
                Some((_, rows)) => rows,
                None => {
                    groups.push((g, Vec::new()));
                    &mut groups.last_mut().expect("just pushed").1
                }
            };
            self.push_family(expansion, idx, 0, rows);
        }
        groups.sort_by(|a, b| {
            // Closed tasks without a date go last; a list without date groups goes before its Done.
            if self.presentation.group_by != GroupBy::Closed {
                match (a.0, b.0) {
                    (DateGroup::Ungrouped, DateGroup::Ungrouped) => return Ordering::Equal,
                    (DateGroup::Ungrouped, _) => return Ordering::Less,
                    (_, DateGroup::Ungrouped) => return Ordering::Greater,
                    _ => {}
                }
            }
            group_order(&a.0, &b.0)
        });
        groups
    }

    fn result(&self, expansion: &Expansion, done: bool) -> ViewResult {
        let groups = self.groups(expansion);
        let rows = groups.iter().flat_map(|(_, rows)| rows);
        let shown = rows.filter(|r| self.matches[r.task]).count();
        ViewResult {
            groups,
            counts: count(self.s, &self.matches, &self.c, done),
            hidden: self.matches.iter().filter(|m| **m).count() - shown,
        }
    }

    /// Append `idx` and, when it is open, its nested descendants.
    fn push_family(&self, expansion: &Expansion, idx: usize, depth: u8, out: &mut Vec<Row>) {
        out.push(Row {
            task: idx,
            depth,
            parent_hint: self.s.parent(idx),
        });
        if !expansion.is_open(&self.s.tasks[idx].uid) {
            return;
        }
        for k in self.nested(idx) {
            self.push_family(expansion, k, depth.saturating_add(1), out);
        }
    }
}

/// Where a view has the subtasks of one parent.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ChildPlaces {
    /// Beneath the parent, when it is expanded.
    pub nested: usize,
    /// On rows of their own.
    pub separate: usize,
    /// Nowhere.
    pub left_out: usize,
}

/// Where the built-in view `v`, shown in `layout`, has the subtasks of parent `idx`.
pub fn child_places(
    s: &Snapshot,
    v: &View,
    layout: Layout,
    now: DateTime<Tz>,
    idx: usize,
) -> ChildPlaces {
    Placing::new(s, v, layout, now).places(idx)
}

/// Rows of view `v` in its built-in layout under date-group headers, plus its counts. `expansion`
/// says which parents show their children. The result is deterministic.
pub fn build_view(s: &Snapshot, v: &View, now: DateTime<Tz>, expansion: &Expansion) -> ViewResult {
    build_view_in(v.built_in_layout(), s, v, now, expansion)
}

/// [`build_view`] in `layout`.
pub fn build_view_in(
    layout: Layout,
    s: &Snapshot,
    v: &View,
    now: DateTime<Tz>,
    expansion: &Expansion,
) -> ViewResult {
    Placing::new(s, v, layout, now).result(expansion, *v == View::Done)
}

/// The Search view over `hits`, which must come from `s`, in its built-in layout. The caller gives
/// Search an expansion of its own, so that a parent starts collapsed. The counts are of the open
/// hits.
pub fn build_search(
    s: &Snapshot,
    hits: &Hits,
    now: DateTime<Tz>,
    expansion: &Expansion,
) -> ViewResult {
    build_search_in(View::Search.built_in_layout(), s, hits, now, expansion)
}

/// [`build_search`] in `layout`.
pub fn build_search_in(
    layout: Layout,
    s: &Snapshot,
    hits: &Hits,
    now: DateTime<Tz>,
    expansion: &Expansion,
) -> ViewResult {
    Placing::of_hits(s, hits, layout, now).result(expansion, false)
}

/// The counts of the open tasks among `hits`, which must come from `s`.
pub fn hit_counts(s: &Snapshot, hits: &Hits, now: DateTime<Tz>) -> Counts {
    let found: Vec<bool> = (0..s.tasks.len()).map(|i| hits.contains(i)).collect();
    count(s, &found, &Clock::new(now), false)
}

/// [`child_places`] for the Search view over `hits`.
pub fn search_child_places(
    s: &Snapshot,
    hits: &Hits,
    layout: Layout,
    now: DateTime<Tz>,
    idx: usize,
) -> ChildPlaces {
    Placing::of_hits(s, hits, layout, now).places(idx)
}
