//! The `:backups` panel (backups in the TUI design): the backups, what changed since one, and
//! what a restore would do. It never waits for the daemon: what it asks is taken by the loop
//! ([`App::backup_asks`]) and answered later ([`App::backup_answer`]).

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant};

use twydo_core::backup::compare::{Diff, Kind, TaskDiff};
use twydo_core::backup::overview::Entry;
use twydo_core::backup::restore::{Item, Preview, Selection, State};

use super::*;
use crate::backups::{KINDS, change, count, when};
use crate::ui::backups::Laid;
use crate::ui::flatten;

/// How many questions may wait for an answer at once: each holds a thread and a call.
const MOST_OPEN: usize = 4;
const TOO_MANY: &str = "earlier questions are still open; try again shortly";
/// How long the question of a preview stands before `y` counts: what was typed ahead was not an
/// answer to it.
const READ_FIRST: Duration = Duration::from_millis(500);
/// How long no `y` may have come before the one that counts. Many terminals send a held key as
/// presses, and the first repeat can take most of a second.
const QUIET: Duration = Duration::from_secs(1);

/// A question to the daemon.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BackupAsk {
    List,
    Diff { id: String },
    Preview { id: String, selection: Selection },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BackupAnswer {
    List(Vec<Entry>),
    Diff(Diff),
    Preview(Box<Preview>),
}

/// What the user confirmed: the restore of a preview, or taking one back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RestoreCall {
    Restore {
        id: String,
        selection: Selection,
        digest: String,
    },
    Undo {
        op_id: String,
    },
}

/// How a [`RestoreCall`] went.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RestoreEnd {
    Restored {
        op_id: String,
        tasks: usize,
    },
    /// The undo waits behind a sync; another end follows.
    UndoQueued,
    Undone,
    Failed(String),
    /// An undo that failed after it may have begun.
    Unclear(String),
    /// The daemon never said.
    Unknown,
}

/// The questions that are not answered yet. They outlive the panel.
#[derive(Default)]
pub(super) struct Asks {
    last: u64,
    open: Vec<(u64, BackupAsk)>,
    /// Not taken by the loop yet.
    fresh: Vec<(u64, BackupAsk)>,
}

/// The heading of a list in the changes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListRow {
    /// The collection.
    pub id: String,
    /// Its name, with the id where another list has that name too, and how much changed.
    pub text: String,
    missing: bool,
}

/// A line of the changes the cursor can stand on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChangeRow {
    List(ListRow),
    /// Index in `Diff::tasks`.
    Task(usize),
}

pub struct Changes {
    pub diff: Diff,
    pub rows: Vec<ChangeRow>,
    /// What differs in each task of `diff`, a line each.
    pub details: Vec<Vec<String>>,
    /// The tasks of `diff` with the title of another one in the same list.
    namesakes: BTreeSet<usize>,
    pub cursor: usize,
}

/// What the list of a task is called by: the first part of its path.
fn collection(t: &TaskDiff) -> &str {
    t.path.split_once('/').map_or("", |(c, _)| c)
}

fn details(t: &TaskDiff) -> Vec<String> {
    let width = t.fields.iter().map(|f| f.name.chars().count()).max();
    let fields = t.fields.iter().map(|f| {
        let name = crate::ui::pad(&flatten(&f.name), width.unwrap_or(0));
        format!("{name}  {}", change(f))
    });
    let locked = t.read_only.iter();
    let locked = locked.map(|why| format!("now read-only: {}", flatten(why)));
    fields.chain(locked).collect()
}

impl Changes {
    fn new(diff: Diff) -> Changes {
        let mut names: BTreeMap<&str, &str> = BTreeMap::new();
        for t in &diff.tasks {
            // As in the backup, unless the list is only there now.
            let name = names.entry(collection(t)).or_insert(&t.list);
            if t.kind != Kind::Added {
                *name = &t.list;
            }
        }
        let mut shared: BTreeMap<&str, usize> = BTreeMap::new();
        for name in names.values() {
            *shared.entry(name).or_default() += 1;
        }
        let mut lists: BTreeMap<(String, &str), Vec<usize>> = BTreeMap::new();
        for (i, t) in diff.tasks.iter().enumerate() {
            let id = collection(t);
            let key = (names[id].to_lowercase(), id);
            lists.entry(key).or_default().push(i);
        }
        let mut details: Vec<Vec<String>> = diff.tasks.iter().map(details).collect();
        let mut alike: BTreeMap<(&str, &str), Vec<usize>> = BTreeMap::new();
        for (i, t) in diff.tasks.iter().enumerate() {
            alike.entry((collection(t), &t.title)).or_default().push(i);
        }
        let namesakes: Vec<usize> = alike
            .into_values()
            .filter(|n| n.len() > 1)
            .flatten()
            .collect();
        for i in &namesakes {
            details[*i].insert(0, format!("file  {}", flatten(&diff.tasks[*i].path)));
        }
        let mut rows = Vec::new();
        for ((_, id), tasks) in lists {
            let of = |k: Kind| tasks.iter().filter(|i| diff.tasks[**i].kind == k).count();
            let counts: Vec<String> = KINDS
                .iter()
                .map(|(k, word)| (of(*k), word))
                .filter(|(n, _)| *n > 0)
                .map(|(n, word)| format!("{n} {word}"))
                .collect();
            let name = flatten(names[id]);
            let name = match shared[names[id]] > 1 {
                true => format!("{name} ({id})"),
                false => name.to_string(),
            };
            rows.push(ChangeRow::List(ListRow {
                id: id.to_string(),
                text: format!("{name}: {}", counts.join(", ")),
                missing: of(Kind::Missing) > 0,
            }));
            rows.extend(tasks.into_iter().map(ChangeRow::Task));
        }
        Changes {
            details,
            namesakes: namesakes.into_iter().collect(),
            diff,
            rows,
            cursor: 0,
        }
    }

    /// Whether the row under the cursor is a task another one is called like.
    fn on_namesake(&self) -> bool {
        matches!(self.rows.get(self.cursor), Some(ChangeRow::Task(i)) if self.namesakes.contains(i))
    }

    /// What a row stands for, to find it again in newer changes.
    fn key(&self, row: usize) -> Option<RowKey> {
        Some(match self.rows.get(row)? {
            ChangeRow::List(l) => RowKey {
                path: l.id.clone(),
                kind: None,
                locked: false,
            },
            ChangeRow::Task(i) => {
                let t = &self.diff.tasks[*i];
                RowKey {
                    path: t.path.clone(),
                    kind: Some(t.kind),
                    locked: t.read_only.is_some(),
                }
            }
        })
    }

    /// Puts the cursor on the row `old` had it on, else near it.
    fn follow(&mut self, old: &Changes) {
        let path = old.key(old.cursor).map(|k| (k.path, k.kind.is_some()));
        let same =
            (0..self.rows.len()).find(|i| self.key(*i).map(|k| (k.path, k.kind.is_some())) == path);
        self.cursor = same.unwrap_or(old.cursor.min(self.rows.len().saturating_sub(1)));
    }

    /// What `r` on the row restores, or why it cannot. Never more than the row says: a task
    /// that came back meanwhile is not replaced because it was missing here.
    fn selection(&self) -> Result<Selection, String> {
        let mut sel = Selection::default();
        match self.rows.get(self.cursor) {
            None => return Err("nothing changed since this backup".into()),
            Some(ChangeRow::List(l)) => {
                if !l.missing {
                    return Err(
                        "nothing is missing from this list; r on a task restores only that".into(),
                    );
                }
                sel.list = Some(l.id.clone());
            }
            Some(ChangeRow::Task(i)) => {
                let t = &self.diff.tasks[*i];
                if t.kind == Kind::Added {
                    return Err("this task is not in the backup".into());
                }
                if t.uid.is_empty() {
                    return Err("this task has no id; tdo backup extract gives you its file".into());
                }
                sel.replace_damaged = t.kind == Kind::Unreadable || t.read_only.is_some();
                sel.changed = t.kind == Kind::Changed && !sel.replace_damaged;
                sel.tasks = vec![t.uid.clone()];
            }
        }
        Ok(sel)
    }
}

#[derive(Debug, Clone, PartialEq)]
struct RowKey {
    path: String,
    kind: Option<Kind>,
    locked: bool,
}

pub struct RestorePreview {
    pub selection: Selection,
    /// The task chosen has a namesake in its list among the changes.
    pub(crate) namesake: bool,
    /// `None` until the answer comes.
    pub preview: Option<Preview>,
    pub scroll: usize,
    /// Set by the renderer: how far it can scroll, whether its end was on the screen, and since
    /// when the question stands there without a break.
    pub(crate) max: Cell<usize>,
    pub(crate) end_seen: Cell<bool>,
    pub(crate) asked: Cell<Option<Instant>>,
    /// The lines as the renderer has laid them out.
    pub(crate) laid: RefCell<Option<Laid>>,
}

impl RestorePreview {
    pub fn writes(&self) -> usize {
        self.items(|_| true).count()
    }

    /// The tasks to be written that `f` accepts.
    pub fn items(&self, f: impl Fn(&Item) -> bool) -> impl Iterator<Item = &Item> {
        let all = self.preview.iter().flat_map(|p| &p.items);
        all.filter(move |i| i.restore && f(i))
    }
}

/// Whether restoring `i` replaces something that is there now.
pub fn replaces(i: &Item) -> bool {
    !matches!(i.state, State::Missing | State::MaybeMoved)
}

pub struct BackupPanel {
    /// `None` until the first answer.
    pub backups: Option<Vec<Entry>>,
    pub cursor: usize,
    /// The backup whose changes are shown; the changes are `None` until they are read.
    pub opened: Option<(Entry, Option<Changes>)>,
    pub preview: Option<RestorePreview>,
    /// The question whose answer is wanted.
    pub reading: Option<u64>,
    /// That question was asked before: its answer may be old, so it is asked again after it.
    again: bool,
    /// The tasks changed after the changes shown were asked for.
    stale: bool,
    /// What came of the last key or restore.
    pub notice: Option<String>,
    /// The restore `u` takes back, offered beside the notice.
    pub undo: Option<String>,
    /// The last frame had no room for a row.
    pub(crate) hidden: Cell<bool>,
    /// The last frame showed the whole notice, and what `u` does.
    pub(crate) told: Cell<bool>,
    /// The end of a restore as the status line would tell it, for when the panel moves on
    /// before a frame showed the notice.
    result: Option<String>,
    /// When the last `y` came, whether it counted or not.
    last_y: Option<Instant>,
}

/// What of the panel a key acts on, as drawn.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct PanelSeen {
    step: usize,
    backup: Option<String>,
    row: Option<RowKey>,
    digest: Option<String>,
    undo: Option<String>,
}

impl App {
    pub(super) fn open_backups(&mut self) {
        self.recovery = None;
        self.show_help = false;
        self.show_errors = false;
        self.show_conflicts = false;
        self.message = None;
        self.backups = Some(BackupPanel {
            backups: None,
            cursor: 0,
            opened: None,
            preview: None,
            reading: None,
            again: false,
            stale: false,
            notice: None,
            undo: None,
            hidden: Cell::new(false),
            told: Cell::new(false),
            result: None,
            last_y: None,
        });
        self.read_list();
    }

    /// Whether a restore, or an undo of one, has not ended yet.
    pub fn restoring(&self) -> Option<&RestoreCall> {
        self.restoring.as_ref()
    }

    /// What the loop is to ask the daemon.
    pub fn backup_asks(&mut self) -> Vec<(u64, BackupAsk)> {
        std::mem::take(&mut self.asks.fresh)
    }

    /// Asks, or waits for the same question's answer; false when too many are open.
    fn ask_backups(&mut self, ask: BackupAsk) -> bool {
        let Some(panel) = &mut self.backups else {
            return false;
        };
        (panel.reading, panel.again) = (None, false);
        if let Some((n, _)) = self.asks.open.iter().find(|(_, a)| *a == ask) {
            (panel.reading, panel.again) = (Some(*n), true);
            return true;
        }
        if self.asks.open.len() >= MOST_OPEN {
            return false;
        }
        self.asks.last += 1;
        let n = self.asks.last;
        self.asks.open.push((n, ask.clone()));
        self.asks.fresh.push((n, ask));
        panel.reading = Some(n);
        true
    }

    fn read_list(&mut self) {
        if !self.ask_backups(BackupAsk::List) {
            self.backup_read_failed(TOO_MANY.into());
        }
    }

    fn read_changes(&mut self) {
        let Some(panel) = &mut self.backups else {
            return;
        };
        if let Some((e, _)) = &panel.opened {
            panel.stale = false;
            let id = e.id.clone();
            if !self.ask_backups(BackupAsk::Diff { id }) {
                self.backup_read_failed(TOO_MANY.into());
            }
        }
    }

    /// The tasks changed: the changes shown are read again, at the latest when they show again.
    pub(super) fn backups_follow(&mut self) {
        let Some(panel) = &mut self.backups else {
            return;
        };
        if panel.opened.is_none() {
            return;
        }
        if panel.preview.is_some() || panel.reading.is_some() {
            panel.stale = true;
        } else {
            self.read_changes();
        }
    }

    pub fn backup_answer(&mut self, n: u64, answer: Result<BackupAnswer, String>) {
        let at = self.asks.open.iter().position(|(o, _)| *o == n);
        let asked = at.map(|i| self.asks.open.remove(i).1);
        let Some(panel) = self.backups.as_mut().filter(|p| p.reading == Some(n)) else {
            return;
        };
        if panel.again
            && let Some(ask) = asked
        {
            self.ask_backups(ask);
            return;
        }
        panel.reading = None;
        match answer {
            Ok(BackupAnswer::List(l)) => {
                let same = panel
                    .selected()
                    .and_then(|e| l.iter().position(|n| n.id == e.id));
                panel.cursor = same.unwrap_or(panel.cursor.min(l.len().saturating_sub(1)));
                panel.backups = Some(l);
            }
            Ok(BackupAnswer::Diff(d)) => {
                let mut new = Changes::new(d);
                if let Some((_, changes)) = &mut panel.opened {
                    if let Some(old) = changes {
                        new.follow(old);
                    }
                    *changes = Some(new);
                }
            }
            Ok(BackupAnswer::Preview(p)) => {
                if let Some(step) = &mut panel.preview {
                    step.preview = Some(*p);
                }
            }
            Err(e) => self.backup_read_failed(e),
        }
        if self.backups.as_ref().is_some_and(|p| p.stale) {
            self.backups_follow();
        }
    }

    fn backup_read_failed(&mut self, e: String) {
        let Some(panel) = &mut self.backups else {
            return;
        };
        if panel.preview.take().is_some() {
            panel.notice = Some(e);
        } else if let Some((_, changes)) = &panel.opened {
            if changes.is_some() {
                // The rows and the result of a restore stay; only the reading failed.
                self.message = Some(format!("the changes shown may be old: {e}"));
                return;
            }
            // A damaged task file: the others can still be restored.
            let e = match e == TOO_MANY {
                true => e,
                false => {
                    format!("{e} · if only some of its files are damaged, R restores the others")
                }
            };
            panel.opened = None;
            self.panel_error(e);
        } else if panel.backups.is_some() {
            self.message = Some(format!("the backups shown may be old: {e}"));
        } else {
            self.panel_error(format!("{e} · Enter tries again"));
        }
    }

    /// Shows `e` in the panel, or on the status line while the panel tells how a restore ended
    /// and what `u` does about it.
    fn panel_error(&mut self, e: String) {
        match &mut self.backups {
            Some(p) if p.result.is_none() => p.notice = Some(e),
            _ => self.message = Some(e),
        }
    }

    pub(super) fn panel_seen(&self) -> Option<PanelSeen> {
        let p = self.backups.as_ref()?;
        let changes = p.opened.as_ref().and_then(|(_, c)| c.as_ref());
        let shown = p.preview.as_ref();
        Some(PanelSeen {
            step: usize::from(p.opened.is_some()) + 2 * usize::from(shown.is_some()),
            backup: match &p.opened {
                Some((e, _)) => Some(e.id.clone()),
                None => p.selected().map(|e| e.id.clone()),
            },
            row: changes.and_then(|c| c.key(c.cursor)),
            digest: shown.and_then(|s| Some(s.preview.as_ref()?.digest.clone())),
            undo: p.undo.clone().filter(|_| p.told.get()),
        })
    }

    pub(super) fn backups_key(&mut self, k: KeyEvent) -> Outcome {
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        let half = (self.page.max(1) as isize).max(5);
        let far = isize::MAX;
        let twice = self.pending.take() == Some('g');
        match (k.code, ctrl) {
            (KeyCode::Char('c'), true) => return Outcome::Quit,
            (KeyCode::Char('d'), true) => self.move_in_backups(half),
            (KeyCode::Char('u'), true) => self.move_in_backups(-half),
            (_, true) => {}
            (KeyCode::Char('j') | KeyCode::Down, _) => self.move_in_backups(1),
            (KeyCode::Char('k') | KeyCode::Up, _) => self.move_in_backups(-1),
            (KeyCode::Char('G'), _) => self.move_in_backups(far),
            (KeyCode::Char('g'), _) if twice => self.move_in_backups(-far),
            (KeyCode::Char('g'), _) => self.pending = Some('g'),
            (KeyCode::Char('q'), _) => return Outcome::Quit,
            (KeyCode::Char(':'), _) => self.open_prompt(Mode::Command),
            (KeyCode::Esc, _) => self.backups_back(),
            (KeyCode::Char('n'), _) if self.backups.as_ref().is_some_and(|p| p.asks()) => {
                self.backups_back();
            }
            (KeyCode::Char('y'), _) => {
                let quiet = self.y_came();
                if quiet && k.kind == KeyEventKind::Press {
                    return self.confirm();
                }
            }
            (KeyCode::Enter, _) => self.open_changes(),
            (KeyCode::Char('r'), _) => self.preview_restore(false),
            (KeyCode::Char('R'), _) => self.preview_restore(true),
            (KeyCode::Char('u'), _) => return self.undo_restore(),
            _ => {}
        }
        Outcome::Continue
    }

    fn move_in_backups(&mut self, by: isize) {
        let Some(p) = &mut self.backups else { return };
        let to = |at: usize, n: usize| at.saturating_add_signed(by).min(n.saturating_sub(1));
        if let Some(s) = &mut p.preview {
            let max = s.max.get();
            s.scroll = to(s.scroll.min(max), max + 1);
        } else if let Some((_, changes)) = &mut p.opened {
            if let Some(c) = changes {
                c.cursor = to(c.cursor, c.rows.len());
            }
        } else if let Some(l) = &p.backups {
            p.cursor = to(p.cursor, l.len());
        }
    }

    /// Notes a `y`, also one that is dropped; whether none came shortly before it.
    pub(super) fn y_came(&mut self) -> bool {
        let Some(p) = &mut self.backups else {
            return false;
        };
        let last = p.last_y.replace(Instant::now());
        last.is_none_or(|t| t.elapsed() >= QUIET)
    }

    /// Clears the notice for something else. The end of a restore no frame has shown yet goes
    /// to the status line.
    fn clear_notice(&mut self) {
        let Some(p) = &mut self.backups else { return };
        (p.notice, p.undo) = (None, None);
        if let Some(text) = p.result.take()
            && !p.told.get()
        {
            self.message = Some(text);
        }
        p.told.set(false);
    }

    pub(super) fn close_backups(&mut self) {
        self.clear_notice();
        self.backups = None;
    }

    fn backups_back(&mut self) {
        let Some(p) = &mut self.backups else { return };
        p.reading = None;
        if p.preview.take().is_some() {
            if p.stale {
                self.read_changes();
            }
        } else if p.opened.take().is_some() {
            p.stale = false;
            self.clear_notice();
            // Also what a restore has added.
            self.read_list();
        } else {
            self.close_backups();
        }
    }

    fn open_changes(&mut self) {
        let Some(p) = &mut self.backups else { return };
        if p.preview.is_some() || p.opened.is_some() || p.hidden.get() {
            return;
        }
        let Some(e) = p.selected().cloned() else {
            if p.backups.is_none() && p.reading.is_none() {
                p.notice = None;
                self.read_list();
            }
            return;
        };
        self.clear_notice();
        let Some(p) = &mut self.backups else { return };
        if let Some(why) = &e.error {
            p.notice = Some(format!("this backup is damaged: {why}"));
            return;
        }
        p.opened = Some((e, None));
        self.read_changes();
    }

    fn preview_restore(&mut self, all: bool) {
        let busy = self.restoring.is_some();
        let Some(p) = &mut self.backups else { return };
        if p.preview.is_some() || p.hidden.get() {
            return;
        }
        let changes = p.opened.as_ref().and_then(|(_, c)| c.as_ref());
        let namesake = !all && changes.is_some_and(Changes::on_namesake);
        let (id, selection) = match &p.opened {
            Some((e, Some(c))) => {
                let everything = Selection {
                    all: true,
                    ..Selection::default()
                };
                let sel = if all { Ok(everything) } else { c.selection() };
                (e.id.clone(), sel)
            }
            None if all => {
                let Some(e) = p.selected() else { return };
                let sel = Selection {
                    all: true,
                    ..Selection::default()
                };
                (
                    e.id.clone(),
                    e.error
                        .is_none()
                        .then_some(sel)
                        .ok_or_else(|| "this backup is damaged".into()),
                )
            }
            _ => return,
        };
        if busy {
            p.notice = Some("a restore is still running".into());
            return;
        }
        self.clear_notice();
        let Some(p) = &mut self.backups else { return };
        match selection {
            Err(why) => p.notice = Some(why),
            Ok(selection) => {
                p.preview = Some(RestorePreview {
                    selection: selection.clone(),
                    namesake,
                    preview: None,
                    scroll: 0,
                    max: Cell::new(0),
                    end_seen: Cell::new(false),
                    asked: Cell::new(None),
                    laid: RefCell::new(None),
                });
                if !self.ask_backups(BackupAsk::Preview { id, selection }) {
                    self.backup_read_failed(TOO_MANY.into());
                }
            }
        }
    }

    fn confirm(&mut self) -> Outcome {
        let Some(p) = self.backups.as_mut().filter(|p| p.asks()) else {
            return Outcome::Continue;
        };
        let since = p.preview.as_ref().and_then(|s| s.asked.get());
        if since.is_none_or(|t| t.elapsed() < READ_FIRST) || self.restoring.is_some() {
            return Outcome::Continue;
        }
        let Some(step) = p.preview.take() else {
            return Outcome::Continue;
        };
        let Some(preview) = step.preview else {
            return Outcome::Continue;
        };
        p.reading = None;
        self.clear_notice();
        let call = RestoreCall::Restore {
            id: preview.backup,
            selection: step.selection,
            digest: preview.digest,
        };
        self.restored_from = Some(when(preview.created, self.now.to_utc(), self.snapshot.tz()));
        self.restoring = Some(call.clone());
        if self.backups.as_ref().is_some_and(|p| p.stale) {
            self.backups_follow();
        }
        Outcome::Restore(call)
    }

    fn undo_restore(&mut self) -> Outcome {
        let Some(p) = &mut self.backups else {
            return Outcome::Continue;
        };
        // Only what the last frame offered.
        if p.preview.is_some() || self.restoring.is_some() || !p.told.get() {
            return Outcome::Continue;
        }
        let Some(op_id) = p.undo.take() else {
            return Outcome::Continue;
        };
        self.clear_notice();
        let call = RestoreCall::Undo { op_id };
        self.restoring = Some(call.clone());
        Outcome::Restore(call)
    }

    /// What became of the restore or undo in hand.
    pub fn restore_ended(&mut self, end: RestoreEnd) {
        if end == RestoreEnd::UndoQueued {
            if let Some(p) = &mut self.backups {
                p.notice = Some("the undo waits for the sync".into());
            }
            return;
        }
        let Some(call) = self.restoring.take() else {
            return;
        };
        let from = self.restored_from.take().unwrap_or_default();
        let mut op = None;
        let text = match (end, &call) {
            (RestoreEnd::Restored { op_id, tasks }, _) => {
                op = Some(op_id);
                format!("restored {} from {from}", count(tasks, "task"))
            }
            (RestoreEnd::Undone, _) => "the restore is undone".into(),
            (RestoreEnd::Failed(why), RestoreCall::Restore { .. }) => why,
            (RestoreEnd::Failed(why), RestoreCall::Undo { .. }) => {
                format!("the restore was not undone: {why}")
            }
            (RestoreEnd::Unclear(why), RestoreCall::Undo { op_id }) => {
                format!("the undo may not be complete: {why}; see tdo op journal ({op_id})")
            }
            (_, RestoreCall::Restore { .. }) => {
                "it is not known whether the tasks were restored; look at the changes".into()
            }
            (_, RestoreCall::Undo { op_id }) => {
                format!(
                    "it is not known whether the restore was undone; see tdo op journal ({op_id})"
                )
            }
        };
        // Something may be edited before it is read there, so not `u`.
        let line = match &op {
            Some(op) => format!("{text}; to take it back: tdo op undo {op}"),
            None => text.clone(),
        };
        let Some(p) = &mut self.backups else {
            self.message = Some(line);
            return;
        };
        (p.notice, p.undo, p.result) = (Some(text), op, Some(line));
        p.told.set(false);
        if p.opened.is_some() {
            self.backups_follow();
        } else if p.preview.is_none() {
            // There is a new one, made before the restore.
            self.read_list();
        }
    }
}

impl BackupPanel {
    pub fn selected(&self) -> Option<&Entry> {
        self.backups.as_ref()?.get(self.cursor)
    }

    /// Whether the last frame asked to confirm a restore.
    pub fn asks(&self) -> bool {
        self.preview
            .as_ref()
            .is_some_and(|s| s.asked.get().is_some())
    }
}
