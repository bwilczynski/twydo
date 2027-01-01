//! TUI application state and vim-style keys. No terminal here: the renderer reads the public
//! fields and the terminal loop feeds `handle_key` / `tick`.

mod backups;
mod command;
mod draft;
mod drawn;
mod filters;
mod find;
mod follow;
mod help;
mod hint;
mod layout;
mod list_move;
mod lists;
mod lookup;
mod marks;
mod modifiers;
mod newrow;
mod panels;
mod recovery;
mod search;
mod structure;
mod sync_activity;
mod sync_state;
pub use backups::{
    BackupAnswer, BackupAsk, BackupPanel, ChangeRow, Changes, RestoreCall, RestoreEnd,
    RestorePreview, replaces,
};
pub(crate) use command::command_help;
pub use draft::{Draft, Unread};
pub use drawn::{Drawn, WriteTarget};
pub(crate) use follow::FOLLOW;
pub use follow::{Follow, Written};
pub(crate) use hint::Offer;
pub use lookup::{DaemonLookup, FileLookup, Lookup};
pub use recovery::{Confirmation, RecoveryPanel};
pub use sync_activity::SyncActivity;
pub use sync_state::{ClientSync, missing_lists};

pub use filters::{FilterMove, FilterResults, Found, NotSaved};
pub use list_move::ListMove;
pub use lists::{DeletedLists, ListAction, ListCompletion, server_values};
pub use newrow::NewRow;
pub use search::QueryState;
pub use twydo_core::views::{SidebarEntry, default_list, inbox_list, sidebar};

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::PathBuf;

use chrono::DateTime;
use chrono_tz::Tz;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};

use crate::form::{EditForm, Field, FormAction, NO_CHANGES, Spot, one_line};
use crate::lineedit::{self, Caret, Edit};
use crate::write::Request;
use twydo_core::dateinput::{DueShift, shift_due};
use twydo_core::details::series_text;
use twydo_core::edit::{Change, Op};
use twydo_core::form::Form;
use twydo_core::model::{Status, Task};
use twydo_core::own::{DueSave, due_save, movable_rule};
use twydo_core::sync::resolve::Keep;
use twydo_core::views::{DateGroup, Expansion, Layout, NEXT_7_DAYS, Row, Snapshot, View};
use twydo_daemon::protocol::admin::ConflictView;
use twydo_daemon::protocol::methods::BasedOn;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pane {
    Sidebar,
    Tasks,
    Details,
}

impl Pane {
    /// The name shown in the status line.
    pub fn name(self) -> &'static str {
        match self {
            Pane::Sidebar => "Sidebar",
            Pane::Tasks => "Tasks",
            Pane::Details => "Details",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Normal,
    Search,
    /// The `/` prompt of the sidebar, which narrows its entries.
    Find,
    Command,
    /// The query line of the Search view.
    Query,
    /// The edit form is open.
    Insert,
}

/// The line that says why a task of the new format cannot be edited.
pub fn read_only(reason: &str) -> String {
    format!("Read-only: {reason}")
}

/// The views behind the number keys 1-4 on the new format, which has no Scheduled.
const NUMBERED_VIEWS: [View; 4] = [View::Today, NEXT_7_DAYS, View::All, View::Done];

/// The views behind the number keys, in order, on storage format `f`.
pub fn numbered_views() -> &'static [View] {
    &NUMBERED_VIEWS
}

/// The help line of the number keys: the keys and the views they open, from the same table.
pub fn numbered_help(snap: &Snapshot) -> (String, String) {
    let views = numbered_views();
    let names: Vec<String> = views
        .iter()
        .map(|v| twydo_core::views::view_name(snap, v))
        .collect();
    (
        format!("0-{}", views.len()),
        format!("Inbox {}", names.join(" ")),
    )
}

// `Write` carries a whole `Request`; one outcome is returned per key.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Continue,
    Quit,
    /// Run `tdo sync`, with `--force-delete <list>` when given, or `--discover`.
    Sync {
        force_delete: Option<String>,
        discover: bool,
    },
    /// Switch automatic sync on (`true`) or off.
    SyncSwitch(bool),
    /// Keep one version of conflict `id`.
    Resolve {
        id: String,
        keep: Keep,
    },
    /// Write to the task store; the loop reports back with [`App::write_finished`].
    Write(Request),
    /// Edit these notes in `$EDITOR`; the loop reports back with [`App::notes_edited`].
    EditNotes(String),
    ForgetList(twydo_daemon::protocol::lists::ForgetPreview),
    ManageList(ListAction),
    /// Change the saved filters; the loop reports back with [`App::filter_finished`].
    ManageFilter(twydo_core::filters::Change),
    /// Restore from a backup or take that back; the loop reports with [`App::restore_ended`].
    Restore(RestoreCall),
}

/// The action performed after choosing a list. Retirement still requires confirmation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ListPickerAction {
    Move(String),
    /// The marked tasks, in the order they take under a parent.
    MoveMarked(Vec<String>),
    SetList,
    Recover(String),
    Forget,
    Manage,
}

impl ListPickerAction {
    fn moves(&self) -> bool {
        matches!(self, Self::Move(_) | Self::MoveMarked(_))
    }
}

/// A destination always carries its collection separately from its parent UID.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PickerTarget {
    List(String),
    Parent { collection: String, uid: String },
}
impl PickerTarget {
    pub fn collection(&self) -> &str {
        match self {
            Self::List(id) => id,
            Self::Parent { collection, .. } => collection,
        }
    }
    pub fn label(&self, snap: &Snapshot) -> String {
        match self {
            Self::List(id) => snap
                .collections
                .iter()
                .find(|c| &c.id == id)
                .and_then(|c| c.display_name.clone())
                .unwrap_or_else(|| id.clone()),
            Self::Parent { uid, .. } => format!(
                "  ↳ {}",
                snap.find(uid)
                    .map(|i| snap.tasks[i].summary.as_str())
                    .unwrap_or(uid)
            ),
        }
    }
}

/// What a successful write that moved one occurrence says.
#[derive(Debug, Clone, PartialEq, Eq)]
enum OnceNote {
    /// A quick key moved task `uid`: name the series date, if one is stored now.
    Stays(String),
    /// The card's save could not move the series, for this reason.
    SeriesCannot(String),
}

/// Destination chooser shared by movement, editing, recovery and retirement.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListPicker {
    pub action: ListPickerAction,
    pub targets: Vec<PickerTarget>,
    /// The snapshot the targets were read from: a move is refused once the app has moved
    /// on, since a reload can change what a row means.
    pub based_on: BasedOn,
    pub cursor: usize,
    pub query: String,
    /// The cursor in `query`.
    pub query_caret: Caret,
    pub filtering: bool,
    /// Said above the targets: why no parents are among them.
    pub note: Option<String>,
}
impl ListPicker {
    pub fn visible_targets<'a>(&'a self, snap: &Snapshot) -> Vec<&'a PickerTarget> {
        let q = self.query.to_lowercase();
        self.targets
            .iter()
            .filter(|t| t.label(snap).to_lowercase().contains(&q))
            .collect()
    }
}

pub struct App {
    /// Where the panels read list and backup state: the daemon, or the files in tests.
    pub lookup: Box<dyn Lookup>,
    pub list_form: Option<crate::listform::ListForm>,
    /// The card of a saved filter; open while `mode` is Insert.
    pub filter_form: Option<crate::filterform::FilterForm>,
    pub deleted_lists: Option<DeletedLists>,
    /// The `:backups` panel.
    pub backups: Option<BackupPanel>,
    asks: backups::Asks,
    marks: marks::Marks,
    /// The Tags card of the marked tasks; open while `mode` is Insert.
    pub tag_card: Option<crate::tagcard::TagCard>,
    /// The restore, or undo of one, that has not ended; it outlives the panel.
    restoring: Option<RestoreCall>,
    /// When the backup it restores from was made.
    restored_from: Option<String>,
    /// A list being moved within its sidebar heading (`m` in the sidebar).
    pub list_move: Option<ListMove>,
    /// A filter being moved (`m` on it in the sidebar).
    pub filter_move: Option<FilterMove>,
    pub recovery: Option<RecoveryPanel>,
    pub confirmation: Option<Confirmation>,
    pub snapshot: Snapshot,
    pub view: View,
    pub focus: Pane,
    pub cursor: usize,
    pub sidebar_cursor: usize,
    pub expansion: Expansion,
    /// The query of the Search view and its results.
    pub query: QueryState,
    /// What the saved filters found.
    pub filters: FilterResults,
    /// The layouts chosen with `:view`, for as long as the app runs.
    layouts: HashMap<View, Layout>,
    pub mode: Mode,
    /// The entry selected among the matches in Find mode.
    found: Option<View>,
    /// `Enter` in Find mode opened nothing, because its match was no longer the one on screen.
    find_changed: bool,
    /// The text being typed in Search, Find or Command mode.
    pub input: String,
    /// The cursor in `input`.
    pub input_caret: Caret,
    /// The active search filter (live while typing, kept after Enter).
    pub search: Option<String>,
    /// The task and row selected when the `/` prompt opened.
    filter_origin: (Option<TaskFile>, usize),
    pub message: Option<String>,
    /// A success note that clears itself, with the time the loop first saw it. Only clears
    /// `message` while it still holds that text.
    transient: Option<(String, Option<DateTime<Tz>>)>,
    pub show_help: bool,
    /// Lines Help is scrolled down; the renderer keeps it within what there is to scroll.
    pub(crate) help_scroll: Cell<u16>,
    /// The first `g` of Help's `gg`. Not `pending`, which a reload clears.
    help_g: bool,
    /// The furthest Help can scroll and the lines it has room for; the renderer sets both on
    /// each draw.
    pub(crate) help_max: Cell<u16>,
    pub(crate) help_room: Cell<u16>,
    /// The `:errors` overlay listing unreadable files.
    pub show_errors: bool,
    /// How the backups stand, also without `[sync]`.
    pub backup: Option<twydo_daemon::protocol::backup::BackupBrief>,
    pub errors_scroll: u16,
    /// Sync state for the status line and conflict markers; `None` without `[sync]`.
    pub sync: Option<ClientSync>,
    pub sync_activity: SyncActivity,
    /// The `:conflicts` overlay.
    pub show_conflicts: bool,
    pub conflict_cursor: usize,
    /// The `m` list picker, open until its write finishes or Esc.
    pub picker: Option<ListPicker>,
    /// The edit card; open while `mode` is Insert.
    pub form: Option<EditForm>,
    /// The snapshot the form opened on: its save is checked against these bytes, so a sync
    /// that lands meanwhile makes the save stale instead of being overwritten.
    form_base: Option<Snapshot>,
    /// The daemon epoch and revision `form_base` was built from.
    form_based_on: BasedOn,
    /// The daemon epoch and revision of `snapshot`, set by the loop on each
    /// `Update::Snapshot`; revision 0 before the first one.
    pub snapshot_based_on: BasedOn,
    /// The new row (`o`, `O`, `a`); open while `mode` is Insert.
    pub new_row: Option<NewRow>,
    /// The write a key asked for, until its answer.
    sent: Option<follow::Sent>,
    /// The write whose row has not shown it yet.
    awaited: Option<follow::Awaited>,
    /// What the message says of a task that a write took out of the view.
    pub follow: Option<Follow>,
    /// What a waiting `g` was pressed on.
    g_target: follow::Target,
    /// The message at that moment.
    g_said: Option<String>,
    /// Where `gf` was pressed, the last one at the end.
    places: Vec<follow::Place>,
    /// The UID of a clone whose row has not arrived yet: the cursor goes there with it.
    cloning: Option<String>,
    /// Where the cursor was before it went to a clone that is still queued.
    clone_origin: Option<newrow::CloneOrigin>,
    pub now: DateTime<Tz>,
    /// Half-page rows for Ctrl-d / Ctrl-u.
    pub page: usize,
    pending: Option<char>,
    /// The last question asked in `message`: a pending `x`, `X` or `D` counts only while it is there.
    question: Option<String>,
    /// The message text that reports a failed reload (alone or after a write's result); a
    /// successful reload clears the message while it still shows this.
    reload_error: Option<String>,
    details_visible: bool,
    /// The terminal's width and height; unbounded until [`App::resize`] says.
    pub(crate) size: (u16, u16),
    /// Lines the Details pane is scrolled down, for the task `details_uid`.
    details_scroll: u16,
    details_uid: Option<String>,
    /// The furthest the Details pane can scroll; the renderer sets it on each draw.
    pub(crate) details_max: Cell<u16>,
    /// The last frame had no room for a task row; the renderer sets it on each draw.
    pub(crate) rows_hidden: Cell<bool>,
    /// The last frame had no room for a sidebar row.
    pub(crate) sidebar_hidden: Cell<bool>,
    /// The tasks being completed or cancelled, until a reload shows it: then the cursor goes on
    /// with the next open task instead of following the UID into Done or to the next occurrence.
    closing: Vec<Closing>,
    /// Where the cursor was before it went on, until a key comes.
    went_on: Option<WentOn>,
    /// Said once the write in flight succeeds.
    once_note: Option<OnceNote>,
    /// By UID, the row as it was when a write of it was queued, until it shows anything else.
    own_queued: HashMap<String, drawn::Queued>,
    /// The last frame of the conflicts panel had no room for the selected conflict.
    pub(crate) conflict_hidden: Cell<bool>,
    /// The same for the selected list of the preserved lists panel.
    pub(crate) backup_hidden: Cell<bool>,
    /// What the last frame offered to complete with `Tab`.
    pub(crate) offer: RefCell<Option<Offer>>,
}

/// A task's UID and file.
type TaskFile = (String, PathBuf);

/// The `based_on` of an app that has not seen a snapshot.
fn no_snapshot() -> BasedOn {
    BasedOn {
        epoch: String::new(),
        revision: 0,
    }
}

/// Each text of what the card could not save, then `message`: a short card cuts its end.
fn with_not_saved(message: String, not_saved: &[String]) -> String {
    let parts = not_saved.iter().chain([&message]);
    parts.map(String::as_str).collect::<Vec<_>>().join("; ")
}

/// Terminal width at which the Details pane becomes visible.
pub(crate) const DETAILS_MIN_TERMINAL: u16 = 110;

const RELOAD_FAILED: &str = "reload failed: ";
/// The ends of the question a parent's `x` asks about its one or more open items.
const CHOOSE_X: [&str; 2] = [
    ": x complete it · X cancel it",
    ": x complete them · X cancel them",
];
/// The end of the question a parent's `X` asks before cancelling its open items.
const CONFIRM_CANCEL: &str = "? press X again";
/// The end of the question a parent's `d` asks before deleting its open subtasks.
const CONFIRM_D: &str = "? d to confirm";
/// The message a sync that went well leaves.
pub const SYNC_DONE: &str = "sync done";
/// How long a success message stays.
const MESSAGE_SECS: i64 = 5;

/// Whether the `/` filter `needle`, in lowercase, keeps `t`.
fn holds(t: &Task, needle: &str) -> bool {
    let has = |text: &str| text.to_lowercase().contains(needle);
    has(&t.summary) || t.description.as_deref().is_some_and(has)
}

/// An occurrence of a task that keys complete or cancel.
#[derive(Debug)]
struct Closing {
    uid: String,
    /// The stamp of the occurrence; none before the task first advanced.
    occurrence: Option<String>,
    /// The writes that close it, without the refused ones.
    writes: Vec<ClosingWrite>,
}

#[derive(Debug, PartialEq)]
enum ClosingWrite {
    /// Not answered yet; at most one is.
    Sent,
    Made,
    /// Waits as the item with this id, which can still be refused.
    Queued(String),
}

impl Closing {
    /// Whether `t` is the task with this occurrence still open.
    fn is_open(&self, t: &Task) -> bool {
        t.uid == self.uid && t.status == Status::Open && t.occurrence == self.occurrence
    }
}

/// A closed task that the cursor left for the next one.
#[derive(Debug)]
struct WentOn {
    closing: Closing,
    from: TaskFile,
}

/// Whether the pending key `c` stands for a question in the message.
fn asks(c: char) -> bool {
    matches!(c, 'x' | 'X' | 'D')
}

/// Whether `k` answers the question the pending key `asked` stands for.
fn answers(asked: char, k: KeyCode) -> bool {
    match asked {
        'x' => matches!(k, KeyCode::Char('x' | 'X')),
        'X' => k == KeyCode::Char('X'),
        'D' => k == KeyCode::Char('d'),
        _ => false,
    }
}

impl App {
    pub fn new(snapshot: Snapshot, now: DateTime<Tz>) -> App {
        let mut app = App {
            lookup: Box::new(FileLookup(snapshot.config.clone())),
            list_form: None,
            filter_form: None,
            deleted_lists: None,
            backups: None,
            asks: Default::default(),
            marks: Default::default(),
            tag_card: None,
            restoring: None,
            restored_from: None,
            list_move: None,
            filter_move: None,
            recovery: None,
            confirmation: None,
            snapshot,
            view: View::Today,
            focus: Pane::Tasks,
            cursor: 0,
            sidebar_cursor: 0,
            expansion: Expansion::default(),
            query: QueryState::default(),
            filters: FilterResults::default(),
            layouts: HashMap::new(),
            mode: Mode::Normal,
            found: None,
            find_changed: false,
            input: String::new(),
            input_caret: Caret::End,
            search: None,
            filter_origin: (None, 0),
            message: None,
            transient: None,
            show_help: false,
            help_scroll: Cell::new(0),
            help_g: false,
            help_max: Cell::new(0),
            help_room: Cell::new(0),
            show_errors: false,
            backup: None,
            errors_scroll: 0,
            sync: None,
            sync_activity: SyncActivity::default(),
            show_conflicts: false,
            conflict_cursor: 0,
            picker: None,
            form: None,
            form_base: None,
            form_based_on: no_snapshot(),
            snapshot_based_on: no_snapshot(),
            new_row: None,
            sent: None,
            awaited: None,
            follow: None,
            g_target: follow::Target::None,
            g_said: None,
            places: Vec::new(),
            cloning: None,
            clone_origin: None,
            now,
            page: 10,
            pending: None,
            question: None,
            reload_error: None,
            details_visible: true,
            size: (u16::MAX, u16::MAX),
            details_scroll: 0,
            details_uid: None,
            closing: Vec::new(),
            went_on: None,
            once_note: None,
            own_queued: HashMap::new(),
            conflict_hidden: Cell::new(false),
            backup_hidden: Cell::new(false),
            offer: RefCell::new(None),
            details_max: Cell::new(0),
            rows_hidden: Cell::new(false),
            sidebar_hidden: Cell::new(false),
        };
        app.run_filters();
        // The Inbox may come before Today in the sidebar.
        app.sync_sidebar();
        app
    }

    /// Whether the Details pane is drawn; set by [`App::resize`], which must run before drawing.
    pub fn details_visible(&self) -> bool {
        self.details_visible
    }

    /// Keep keyboard focus on a visible pane and paging in step with terminal size.
    pub fn resize(&mut self, width: u16, height: u16) {
        self.size = (width, height);
        self.details_visible = width >= DETAILS_MIN_TERMINAL;
        self.page = (height.saturating_sub(3) / 2).max(1) as usize;
        if !self.details_visible && self.focus == Pane::Details {
            self.focus = Pane::Tasks;
            self.line_on_arrival(Pane::Details);
        }
    }

    /// The sidebar in display order: the focus lists (the visible [`inbox_list`], then the four
    /// main views), then the other visible lists (each configured group under its heading in
    /// config order; the rest under "Lists"). Lists within a heading follow their synced
    /// order, those without one after, by display name. The renderer draws exactly this, so
    /// navigation follows what is shown. While a list is being moved, its heading shows the
    /// order being moved, as long as the heading still holds exactly those lists. Search, which
    /// only the TUI has, follows Done, and the saved filters follow Search.
    pub fn sidebar_entries(&self) -> Vec<SidebarEntry> {
        let lists = self.with_move_overlay(sidebar(&self.snapshot));
        self.with_filters(search::with_search_entry(lists))
    }

    /// The selectable sidebar entries, in display order; `sidebar_cursor` indexes this.
    pub fn sidebar_items(&self) -> Vec<View> {
        self.sidebar_entries()
            .into_iter()
            .filter_map(|e| match e {
                SidebarEntry::Item(v) => Some(v),
                SidebarEntry::Heading(_) => None,
            })
            .collect()
    }

    /// The current view's rows in group order, search filter applied. Headers are not rows.
    pub fn visible_rows(&self) -> Vec<Row> {
        let groups = self.visible_groups().into_iter();
        groups.flat_map(|(_, rows)| rows).collect()
    }

    /// The current view's groups with the rows the `/` filter keeps. The filter looks beneath
    /// every parent, open or not; a kept row's depth is still the one the view gives it.
    pub fn visible_groups(&self) -> Vec<(DateGroup, Vec<Row>)> {
        let Some(filter) = self.active_filter() else {
            return self.view_result().groups;
        };
        let needle = filter.to_lowercase();
        let mut groups = self.view_with(&Expansion::all(&self.snapshot)).groups;
        for (_, rows) in &mut groups {
            rows.retain(|r| holds(&self.snapshot.tasks[r.task], &needle));
        }
        groups.retain(|(_, rows)| !rows.is_empty());
        groups
    }

    /// The text of the `/` filter over the open view, when it has any.
    pub fn active_filter(&self) -> Option<&str> {
        self.search.as_deref().filter(|q| !q.is_empty())
    }

    /// The row the cursor is on, drawn or not. The rows of a wrong query have none.
    fn cursor_row(&self) -> Option<Row> {
        if self.query_wrong() {
            return None;
        }
        self.visible_rows().get(self.cursor).copied()
    }

    /// The row under the cursor, to act on: none when the last frame showed no row.
    fn selected_row(&self) -> Option<Row> {
        self.cursor_row().filter(|_| !self.rows_hidden.get())
    }

    /// Task index of the row under the cursor.
    pub fn selected(&self) -> Option<usize> {
        self.selected_row().map(|r| r.task)
    }

    /// Follows the cursor over reloads, so it does not depend on what was drawn.
    fn selected_uid(&self) -> Option<String> {
        self.cursor_row()
            .map(|r| self.snapshot.tasks[r.task].uid.clone())
    }

    /// The selected task's UID and file: files that share a UID are told apart by the file.
    fn selected_file(&self) -> Option<TaskFile> {
        self.cursor_row().map(|r| {
            let t = &self.snapshot.tasks[r.task];
            (t.uid.clone(), t.path.clone())
        })
    }

    /// The open tasks on screen other than `uid`, nearest first: those below the cursor, then
    /// those above it.
    fn open_rows_around(&self, uid: &str) -> Vec<TaskFile> {
        let rows = self.visible_rows();
        let (above, below) = rows.split_at(self.cursor.min(rows.len()));
        let around = below.iter().chain(above.iter().rev());
        around
            .map(|r| &self.snapshot.tasks[r.task])
            .filter(|t| t.status == Status::Open && t.uid != uid)
            .map(|t| (t.uid.clone(), t.path.clone()))
            .collect()
    }

    /// Whether `t`, which has the UID of `file`, is its task: in that file, or in another one when
    /// that is gone.
    fn is_file(&self, t: &Task, (uid, path): &TaskFile) -> bool {
        let mut tasks = self.snapshot.tasks.iter();
        t.path == *path || !tasks.any(|t| t.uid == *uid && t.path == *path)
    }

    /// Once every write that closed the task the cursor went on from was refused: back to it, as
    /// soon as its occurrence is open again.
    fn return_from_refused_closing(&mut self) {
        let refused = |w: &mut WentOn| {
            let mut tasks = self.snapshot.tasks.iter();
            w.closing.writes.is_empty() && tasks.any(|t| w.closing.is_open(t))
        };
        let Some(WentOn { closing, from }) = self.went_on.take_if(refused) else {
            return;
        };
        let rows = self.visible_rows();
        if rows
            .iter()
            .any(|r| closing.is_open(&self.snapshot.tasks[r.task]))
        {
            self.restore_file(Some(from));
        }
    }

    /// The writes that `refused` holds for close nothing.
    fn closings_refused(&mut self, refused: impl Fn(&ClosingWrite) -> bool) {
        for c in self.all_closings() {
            c.writes.retain(|w| !refused(w));
        }
        self.closing.retain(|c| !c.writes.is_empty());
        self.return_from_refused_closing();
    }

    fn all_closings(&mut self) -> impl Iterator<Item = &mut Closing> {
        let went_on = self.went_on.as_mut().map(|w| &mut w.closing);
        self.closing.iter_mut().chain(went_on)
    }

    /// Put the cursor back on the task of `file`, or on its UID when the file is gone. A file
    /// that is only out of sight hands over to no other one.
    fn restore_file(&mut self, file: Option<TaskFile>) {
        let at = file.as_ref().and_then(|(uid, path)| {
            self.visible_rows().iter().position(|r| {
                let t = &self.snapshot.tasks[r.task];
                t.uid == *uid && t.path == *path
            })
        });
        match at {
            Some(at) => self.cursor = at,
            None => {
                let kept = file.as_ref().is_some_and(|(uid, path)| {
                    let mut tasks = self.snapshot.tasks.iter();
                    tasks.any(|t| t.uid == *uid && t.path == *path)
                });
                self.restore(file.filter(|_| !kept).map(|(uid, _)| uid));
            }
        }
    }

    /// Whether task `i` is in the open view without a row, beneath a collapsed parent.
    fn is_collapsed_away(&self, i: usize) -> bool {
        let shown = |rows: Vec<Row>| rows.iter().any(|r| r.task == i);
        let all = || {
            let groups = self.view_with(&Expansion::all(&self.snapshot)).groups;
            groups.into_iter().flat_map(|(_, rows)| rows).collect()
        };
        self.active_filter().is_none() && !shown(self.visible_rows()) && shown(all())
    }

    /// [`App::restore_file`], or select the parent that hides the task when it is collapsed.
    fn restore_or_parent(&mut self, file: Option<TaskFile>) {
        let task = file.as_ref().and_then(|(uid, path)| {
            let mut tasks = self.snapshot.tasks.iter();
            tasks.position(|t| t.uid == *uid && t.path == *path)
        });
        self.restore_file(file);
        let Some(i) = task.filter(|&i| self.is_collapsed_away(i)) else {
            return;
        };
        let rows = self.visible_rows();
        let mut above =
            std::iter::successors(self.snapshot.parent(i), |&p| self.snapshot.parent(p));
        if let Some(at) = above.find_map(|p| rows.iter().position(|r| r.task == p)) {
            self.cursor = at;
        }
    }

    /// Put the cursor back on `uid` if it is still visible, else clamp it.
    fn restore(&mut self, uid: Option<String>) {
        let rows = self.visible_rows();
        if let Some(uid) = uid
            && let Some(p) = rows
                .iter()
                .position(|r| self.snapshot.tasks[r.task].uid == uid)
        {
            self.cursor = p;
        }
        self.cursor = self.cursor.min(rows.len().saturating_sub(1));
    }

    /// Clear a success message [`MESSAGE_SECS`] seconds after the loop first saw it. Other
    /// messages (errors, blocked reasons) stay until Esc or the next message.
    pub fn expire_message(&mut self, now: DateTime<Tz>) {
        self.time_follow(now);
        // A first `d` covers the message: its time starts once it can be read.
        let covered = self.delete_waiting().is_some();
        let Some((text, seen)) = &mut self.transient else {
            return;
        };
        if self.message.as_ref() != Some(text) {
            self.transient = None;
            return;
        }
        match seen {
            _ if covered => *seen = None,
            None => *seen = Some(now),
            Some(t) if (now - *t).num_seconds() >= MESSAGE_SECS => {
                self.said_long_enough();
                self.message = None;
                self.transient = None;
            }
            Some(_) => {}
        }
    }

    /// Store `now`; keep the selection on the same task as the view rebuilds around it.
    /// A pending `d`, `g` or `x` is dropped when the selected task leaves the view.
    pub fn tick(&mut self, now: DateTime<Tz>) {
        let file = self.selected_file();
        let day = self.today();
        self.now = now;
        if self.today() != day {
            self.run_query();
            self.run_filters();
        }
        self.restore_file(file.clone());
        if self.selected_file() != file {
            self.drop_pending_on_row();
        }
    }

    /// Whether the message is a question about the selected task, which the next key answers.
    pub(crate) fn asking(&self) -> bool {
        self.pending.is_some_and(asks) && self.message.is_some() && self.message == self.question
    }

    /// Ask `text` on the status line; the next key answers it as `key`. A message that takes its
    /// place takes the pending key too.
    pub(crate) fn ask(&mut self, key: char, text: String) {
        self.pending = Some(key);
        self.question = Some(text.clone());
        self.message = Some(text);
    }

    /// Forget the pending key; the question it stands for goes with it.
    fn drop_pending(&mut self) {
        if self.asking() {
            self.message = None;
        }
        self.pending = None;
    }

    /// [`App::drop_pending`] after the row under it changed. A first `g` stays: it is no key on
    /// a task, and `gf` checks what it was pressed on.
    fn drop_pending_on_row(&mut self) {
        if self.pending != Some('g') {
            self.drop_pending();
        }
    }

    /// Swap in a freshly loaded snapshot, keeping the cursor on the same UID if it survives.
    pub fn reload(&mut self, s: Snapshot) {
        // What it was offered from is gone.
        self.offer.replace(None);
        let newly_archived = match &self.view {
            View::List(id) => {
                !self.snapshot.config.list_prefs(id).archived && s.config.list_prefs(id).archived
            }
            _ => false,
        };
        if matches!(self.confirmation, Some(Confirmation::Reparent { .. })) {
            self.confirmation = None;
            self.picker = None;
            self.message =
                Some("relocation cancelled after reload; choose the destination again".into());
        }
        // The selected task and the parents above it, those that are closed: reopening one can put
        // the task beneath a collapsed parent.
        let selected = self.cursor_row().map(|r| r.task);
        let were_closed: Vec<String> =
            std::iter::successors(selected, |&i| self.snapshot.parent(i))
                .map(|i| &self.snapshot.tasks[i])
                .filter(|t| t.status != Status::Open)
                .map(|t| t.uid.clone())
                .collect();
        let file = self.selected_file();
        let (seen, waiting) = std::mem::take(&mut self.closing)
            .into_iter()
            .partition(|c| !s.tasks.iter().any(|t| c.is_open(t)));
        self.closing = waiting;
        let seen: Vec<Closing> = seen;
        let on = |c: &Closing| file.as_ref().is_some_and(|(uid, _)| *uid == c.uid);
        let closed = seen.into_iter().find(on);
        let next_open = closed.as_ref().map(|c| self.open_rows_around(&c.uid));
        if let (Some(closing), Some(from)) = (closed, file.clone()) {
            self.went_on = Some(WentOn { closing, from });
        }
        let file = file.filter(|_| next_open.is_none());
        let uid = file.as_ref().map(|(u, _)| u.clone());
        let side = self.sidebar_items().get(self.sidebar_cursor).cloned();
        self.snapshot = s;
        // The results are indexes into the snapshot: before anything reads a row.
        self.run_query();
        self.run_filters();
        self.follow_queued();
        self.backups_follow();
        // The row under a pending `d`, `g` or `x` may have changed: the second key starts afresh.
        self.drop_pending_on_row();
        if self
            .reload_error
            .take()
            .is_some_and(|e| self.message.as_ref() == Some(&e))
        {
            self.message = None;
        }
        if let View::List(id) = &self.view
            && (newly_archived || !self.snapshot.collections.iter().any(|c| &c.id == id))
        {
            self.view = View::Today;
            self.marks.clear();
        }
        self.follow_filter_layouts();
        self.leave_lost_filter();
        self.recheck_filter_card();
        // The sidebar cursor follows the open view. A view missing from the sidebar keeps the
        // cursor on the entry it was on, so the next move steps from where it is drawn.
        let items = self.sidebar_items();
        self.sidebar_cursor = [Some(self.view.clone()), side]
            .into_iter()
            .flatten()
            .find_map(|v| items.iter().position(|x| *x == v))
            .unwrap_or(0)
            .min(items.len().saturating_sub(1));
        self.recheck_list_move();
        self.recheck_filter_move();
        self.follow_moved_list();
        self.recheck_found();
        // A child with a row of its own, because its parent was closed or closed too long ago to
        // show, can be beneath that parent once the family is reopened. Reveal its ancestors before
        // restoring the cursor to it. A `/` filter shows it without that.
        let is_open = |uid: &String| {
            let now = self.snapshot.find(uid);
            now.is_some_and(|i| self.snapshot.tasks[i].status == Status::Open)
        };
        if were_closed.iter().any(is_open)
            && self.active_filter().is_none()
            && self.layout() == Layout::Tree
            && let Some(i) = uid.as_deref().and_then(|u| self.snapshot.find(u))
            && self.snapshot.tasks[i].status == Status::Open
            && self.is_collapsed_away(i)
        {
            let mut parent = self.snapshot.parent(i);
            while let Some(p) = parent {
                let uid = self.snapshot.tasks[p].uid.clone();
                self.expansion_mut().open(&uid);
                parent = self.snapshot.parent(p);
            }
        }
        self.restore_file(file);
        self.follow_lost(uid);
        // After closing work, go on with the next open task of the order before, else the one
        // ahead of it.
        let goes_on = next_open.is_some();
        let next = next_open.and_then(|files| {
            let rows = self.visible_rows();
            let row_of = |file: &TaskFile| {
                rows.iter().position(|r| {
                    let t = &self.snapshot.tasks[r.task];
                    t.status == Status::Open && t.uid == file.0 && self.is_file(t, file)
                })
            };
            files.iter().find_map(row_of)
        });
        if let Some(next) = next {
            self.cursor = next;
        } else if goes_on
            && self
                .cursor_row()
                .is_some_and(|r| self.snapshot.tasks[r.task].status != Status::Open)
            && let Some(row) = self
                .visible_rows()
                .iter()
                .rposition(|r| self.snapshot.tasks[r.task].status == Status::Open)
        {
            self.cursor = row;
        }
        self.return_from_refused_closing();
        self.drop_question_from_before_a_restart();
        self.return_from_refused_clone();
        if let Some(uid) = self.cloning.take() {
            self.follow_clone(uid);
        }
        self.settle_awaited();
        self.recheck_follow();
    }

    /// Show `text` as a note that clears itself like a success message.
    /// The daemon restarted: its revisions start again, so an open move picker's revision no
    /// longer tells whether its rows still mean what they meant. Close it; then announce.
    pub fn daemon_restarted(&mut self) {
        self.own_queued.clear();
        if self.picker.as_ref().is_some_and(|p| p.action.moves()) {
            self.picker = None;
            self.notice("daemon restarted; press m again");
        } else {
            self.notice("daemon restarted");
        }
    }

    pub fn notice(&mut self, text: impl Into<String>) {
        let text = text.into();
        self.transient = Some((text.clone(), None));
        self.message = Some(text);
    }

    /// Report a failed reload; the message stays until a reload succeeds or Esc.
    pub fn reload_failed(&mut self, e: impl std::fmt::Display) {
        let text = format!("{RELOAD_FAILED}{e}");
        self.reload_error = Some(text.clone());
        self.message = Some(text);
    }

    /// Store a freshly read sync summary and keep the overlay cursor in range.
    pub fn set_sync(&mut self, s: Option<ClientSync>) {
        self.offer.replace(None);
        self.sync = s;
        let n = self.conflicts().len();
        self.conflict_cursor = self.conflict_cursor.min(n.saturating_sub(1));
    }

    /// A background sync ended: show its first stderr line, or `sync done`.
    ///
    /// The loop reloads before reporting. If that reload failed, its error stays visible next
    /// to the sync's message (which may be a `--force-delete` instruction), and neither clears
    /// itself. The combined text is not the recorded reload error, so a later reload that works
    /// does not clear the sync's message either.
    pub fn sync_finished(&mut self, message: String) {
        let reload_error = self
            .reload_error
            .clone()
            .filter(|e| self.message.as_ref() == Some(e));
        let text = match reload_error {
            Some(e) if message == SYNC_DONE => e,
            Some(e) => format!("{message} · {e}"),
            None => message,
        };
        self.transient = (text == SYNC_DONE).then(|| (text.clone(), None));
        self.message = Some(text);
    }

    /// The unresolved conflicts, as of the last summary.
    pub fn conflicts(&self) -> &[ConflictView] {
        self.sync.as_ref().map_or(&[], |s| &s.conflicts)
    }

    /// The unresolved conflict on the task `uid`, if any.
    pub fn conflict_for(&self, uid: &str) -> Option<&ConflictView> {
        self.conflicts().iter().find(|c| c.uid == uid)
    }

    fn sync_sidebar(&mut self) {
        let items = self.sidebar_items();
        self.sidebar_cursor = items
            .iter()
            .position(|v| *v == self.view)
            .unwrap_or(0)
            .min(items.len().saturating_sub(1));
    }

    /// Open `view` and put the sidebar cursor on it. Reopening the view already open keeps its
    /// task cursor and search, whichever key asked for it.
    fn open(&mut self, view: View) {
        self.show(view);
        self.sync_sidebar();
    }

    /// Switch to `view` without touching the sidebar cursor; a new view starts at the top with
    /// no search.
    fn show(&mut self, view: View) {
        // The line goes with its view, however the view was left.
        if self.mode == Mode::Query && view != View::Search {
            self.mode = Mode::Normal;
        }
        if view != self.view {
            self.view = view;
            self.cursor = 0;
            self.search = None;
            self.marks.clear();
            self.filters.expansion = Expansion::default();
        }
    }

    /// Move the cursor of the focused list: the sidebar's, or the task rows'. In the sidebar the
    /// view under the cursor opens at once, keeping focus there. A move that does not shift the
    /// cursor (at either end) opens nothing, so a view missing from the sidebar stays open.
    fn move_cursor(&mut self, delta: isize) {
        let step = |at: usize, len: usize| {
            let max = len.saturating_sub(1) as isize;
            (at as isize).saturating_add(delta).clamp(0, max) as usize
        };
        if self.focus != Pane::Sidebar {
            self.cursor = step(self.cursor, self.visible_rows().len());
            return;
        }
        let items = self.sidebar_items();
        let to = step(self.sidebar_cursor, items.len());
        if to != self.sidebar_cursor {
            self.sidebar_cursor = to;
            self.show(items[to].clone());
        }
    }

    /// [`App::key_drawn`] for a key pressed on the screen as it is now.
    pub fn key_at(&mut self, k: KeyEvent, now: DateTime<Tz>) -> Outcome {
        let drawn = self.drawn();
        self.key_drawn(k, now, &drawn)
    }

    /// Lines to scroll the Details pane down: 0 once another task is selected.
    pub fn details_offset(&self) -> u16 {
        if self.details_uid.is_some() && self.details_uid == self.selected_uid() {
            self.details_scroll.min(self.details_max.get())
        } else {
            0
        }
    }

    fn scroll_details(&mut self, delta: i32) {
        let to =
            (i32::from(self.details_offset()) + delta).clamp(0, i32::from(self.details_max.get()));
        self.details_scroll = to as u16;
        self.details_uid = self.selected_uid();
    }

    pub fn handle_key(&mut self, k: KeyEvent) -> Outcome {
        let y = k.code == KeyCode::Char('y');
        let k = self.without_unbound(k);
        // With Alt it answers nothing, but it was the same key held down (`App::y_came`).
        if y && k.code == KeyCode::Null {
            self.y_came();
        }
        let before = self.selected_uid();
        let from = self.focus;
        let out = self.dispatch_key(k);
        self.line_on_arrival(from);
        if let Outcome::Write(req) = &out {
            self.note_sent(req);
        }
        if self.selected_uid() != before {
            self.details_scroll = 0;
            self.details_uid = None;
            // The user chose another task than the one that went.
            self.marks.lost.clear();
        }
        out
    }

    fn dispatch_key(&mut self, k: KeyEvent) -> Outcome {
        self.stop_following();
        if self.key_on_follow(k) {
            return Outcome::Continue;
        }
        if self.confirmation.is_some() {
            return self.confirmation_key(k);
        }
        if self.picker.is_some() {
            return self.picker_key(k);
        }
        if self.list_form.is_some() {
            return self.list_key(k);
        }
        if self.filter_form.is_some() {
            return self.filter_form_key(k);
        }
        if self.form.is_some() {
            return self.form_key(k);
        }
        if self.tag_card.is_some() {
            return self.tag_card_key(k);
        }
        if self.new_row.is_some() {
            return self.row_key(k);
        }
        if self.recovery.is_some() && self.mode == Mode::Normal {
            return self.recovery_key(k);
        }
        if self.deleted_lists.is_some() && self.mode == Mode::Normal {
            return self.deleted_lists_key(k);
        }
        if self.backups.is_some() && self.mode == Mode::Normal {
            return self.backups_key(k);
        }
        match self.mode {
            Mode::Normal => self.normal_key(k),
            Mode::Search => {
                self.search_key(k);
                Outcome::Continue
            }
            Mode::Find => self.find_key(k),
            Mode::Command => self.command_key(k),
            Mode::Query => self.query_key(k),
            Mode::Insert => Outcome::Continue,
        }
    }

    fn normal_key(&mut self, k: KeyEvent) -> Outcome {
        if self.show_help {
            return self.help_key(k);
        }
        if self.list_move.is_some() {
            return self.list_move_key(k);
        }
        if self.filter_move.is_some() {
            return self.filter_move_key(k);
        }
        // `:conflicts` is drawn over `:errors`.
        if self.show_conflicts {
            return self.conflicts_key(k);
        }
        if self.show_errors {
            return self.errors_key(k);
        }
        // A question that another message replaced, or that has no room, cannot be answered.
        let asking = self.asking();
        let seen = asking && crate::ui::question_visible(self);
        // `Esc` then drops the first `d` and leaves the message and the filter as they are.
        let delete_waited = self.delete_waiting().is_some();
        let k = Self::arrow_as_letter(k);
        let pending = self.pending.take().filter(|p| seen || !asks(*p));
        if asking && !pending.is_some_and(|p| answers(p, k.code)) {
            self.message = None;
        }
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        let half = self.page.max(1) as isize;
        match (k.code, ctrl) {
            (KeyCode::Char('c'), true) => return Outcome::Quit,
            (KeyCode::Char('d'), true) if self.focus == Pane::Details => {
                self.scroll_details(half as i32)
            }
            (KeyCode::Char('u'), true) if self.focus == Pane::Details => {
                self.scroll_details(-half as i32)
            }
            (KeyCode::Char('d'), true) => self.move_cursor(half),
            (KeyCode::Char('u'), true) => self.move_cursor(-half),
            (KeyCode::Char('r'), true) => {
                return Outcome::Write(Request::Redo);
            }
            (KeyCode::Char('o'), true) => self.go_back(),
            (KeyCode::Char('a'), true) if self.focus == Pane::Tasks => self.mark_all(),
            (KeyCode::Char('s'), true) if self.view == View::Search => {
                self.save_search();
            }
            (_, true) => {}
            // The first `q` after a question or a waiting `d` only drops that.
            (KeyCode::Char('q'), _) if asking || delete_waited => {}
            (KeyCode::Char('q'), _) => return Outcome::Quit,
            (KeyCode::Esc, _) if delete_waited => {}
            (KeyCode::Esc, _) => {
                self.message = None;
                // The marks go first, the filter with the next one.
                if !self.clear_marks() {
                    self.clear_filter();
                }
            }
            (KeyCode::Tab, _) => {
                self.focus = match self.focus {
                    Pane::Sidebar => Pane::Tasks,
                    Pane::Tasks if self.details_visible => Pane::Details,
                    Pane::Tasks => Pane::Sidebar,
                    Pane::Details => Pane::Sidebar,
                }
            }
            (KeyCode::BackTab, _) => {
                self.focus = match self.focus {
                    Pane::Sidebar if self.details_visible => Pane::Details,
                    Pane::Sidebar => Pane::Tasks,
                    Pane::Tasks => Pane::Sidebar,
                    Pane::Details => Pane::Tasks,
                }
            }
            (KeyCode::Enter, _) => match self.focus {
                Pane::Sidebar => self.open_sidebar(),
                _ => self.enter_on_task(),
            },
            (KeyCode::Char(c), _) => return self.normal_char(c, pending),
            _ => {}
        }
        Outcome::Continue
    }

    fn open_sidebar(&mut self) {
        if let Some(v) = self.sidebar_items().get(self.sidebar_cursor).cloned() {
            let to_line = v == View::Search
                && (self.query.text.trim().is_empty() || self.query.error.is_some());
            self.open(v);
            self.focus = Pane::Tasks;
            if to_line {
                self.enter_query_line();
            }
        }
    }

    fn enter_on_task(&mut self) {
        let Some(i) = self.selected() else { return };
        if self.snapshot.children(i).is_empty() {
            match self.has_marks() {
                true => self.refuse_for_marked(),
                false => self.open_form(Field::Title),
            }
            return;
        }
        let places = self.child_places(i);
        if places.nested == 0 {
            let why = match (places.separate, places.left_out) {
                (_, 0) => "its tasks are shown on their own rows in this view",
                (0, _) => "this view leaves out its subtasks",
                _ => "some of its subtasks have their own rows; this view leaves out the rest",
            };
            self.message = Some(why.into());
            return;
        }
        if self.active_filter().is_some() {
            self.message = Some("the / filter shows matching subtasks; Esc clears it".into());
            return;
        }
        // Borrowed beside the snapshot, so not through `expansion_mut`.
        let expansion = match self.view {
            View::Search => &mut self.query.expansion,
            View::Filter(_) => &mut self.filters.expansion,
            _ => &mut self.expansion,
        };
        let uid = self.snapshot.tasks[i].uid.clone();
        expansion.toggle(&uid);
        if !matches!(self.view, View::Search | View::Filter(_)) {
            self.keep_toggled(&uid);
        }
    }

    fn normal_char(&mut self, c: char, pending: Option<char>) -> Outcome {
        if self.focus == Pane::Sidebar && c == 'l' {
            self.open_sidebar();
            return Outcome::Continue;
        }
        if self.focus == Pane::Sidebar
            && let Some(outcome) = self.sidebar_list_key(c, pending)
        {
            return outcome;
        }
        if self.refused_for_marked(c) {
            return Outcome::Continue;
        }
        // A new row could not be seen, nor the task it would go beside.
        if self.rows_hidden.get() && matches!(c, 'o' | 'O' | 'a') {
            return Outcome::Continue;
        }
        if matches!(c, '>' | '<') {
            if pending == Some(c) {
                return self.structure_key(c == '>');
            }
            self.pending = Some(c);
            return Outcome::Continue;
        }
        if let Some(op) = self.task_write(c, pending) {
            let req = Request::Apply(op);
            self.note_completion(&req);
            return Outcome::Write(req);
        }
        // Details is a page, not a list: movement keys scroll it.
        if self.focus == Pane::Details {
            let delta = match c {
                'j' => Some(1),
                'k' => Some(-1),
                'G' => Some(i32::from(u16::MAX)),
                'g' if pending == Some('g') => Some(-i32::from(u16::MAX)),
                _ => None,
            };
            if let Some(d) = delta {
                self.scroll_details(d);
                return Outcome::Continue;
            }
        }
        match c {
            ' ' if self.focus == Pane::Tasks => self.toggle_mark(),
            'j' => self.move_cursor(1),
            'k' => self.move_cursor(-1),
            'g' if pending == Some('g') => self.move_cursor(isize::MIN),
            'g' => self.pending = Some('g'),
            'G' => self.move_cursor(isize::MAX),
            'h' => {
                self.focus = match self.focus {
                    Pane::Details => Pane::Tasks,
                    _ => Pane::Sidebar,
                }
            }
            'l' => {
                self.focus = match self.focus {
                    Pane::Sidebar => Pane::Tasks,
                    _ if self.details_visible => Pane::Details,
                    _ => Pane::Tasks,
                }
            }
            '0' => match inbox_list(&self.snapshot) {
                Some(id) => self.open(View::List(id)),
                None => self.message = Some("no Inbox list".into()),
            },
            '1'..='5' => {
                if let Some(v) = numbered_views().get(c as usize - '1' as usize) {
                    self.open(v.clone());
                }
            }
            '/' if self.focus == Pane::Sidebar => self.open_find(),
            '/' => self.open_filter_prompt(),
            'f' => self.open_search(),
            ':' => self.open_prompt(Mode::Command),
            '?' => self.open_help(),
            'd' if pending != Some('d') => {
                self.pending = Some('d');
                // With nothing to delete there is nothing to wait for, and no line says so.
                if self.delete_waiting().is_none() {
                    self.pending = None;
                }
            }
            'u' => return Outcome::Write(Request::Undo),
            'o' | 'O' if self.focus != Pane::Sidebar && !self.query_wrong() => {
                self.open_new_row(c == 'o')
            }
            'a' if self.focus != Pane::Sidebar => self.add_items(),
            'i' => self.open_form(Field::Title),
            'J' | 'K' => return self.reorder_item(c == 'J'),
            'r' => self.open_form(Field::Repeat),
            'A' => self.open_form(Field::Alert),
            'D' => self.open_form(Field::Due),
            'S' => self.open_form(Field::Start),
            'e' => return self.edit_notes(),
            'F' => {
                self.open_form(Field::Title);
                if let Some(form) = self.form.as_mut() {
                    form.open_fields();
                }
            }
            '#' if self.focus != Pane::Sidebar && self.has_marks() => self.open_tag_card(),
            '#' => {
                self.open_form(Field::Title);
                if let Some(form) = self.form.as_mut() {
                    form.set_spot(Spot::Tags);
                }
            }
            'm' => self.open_picker(),
            _ => {}
        }
        Outcome::Continue
    }

    /// The task that `J` (`down`) or `K` moves the nested `row` past: its next visible sibling
    /// in the same section of `groups`, the visible ones. The closed copies of a repeating
    /// sibling have no place in the order.
    fn move_past(&self, groups: &[(DateGroup, Vec<Row>)], row: Row, down: bool) -> Option<usize> {
        let parent = self.snapshot.parent(row.task).filter(|_| row.depth > 0)?;
        let holds_row = |rows: &[Row]| rows.iter().any(|r| r.task == row.task);
        let (_, rows) = groups.iter().find(|(_, rows)| holds_row(rows))?;
        let siblings: Vec<usize> = rows
            .iter()
            .filter(|r| r.depth > 0 && self.snapshot.parent(r.task) == Some(parent))
            .map(|r| r.task)
            .filter(|&t| t == row.task || self.snapshot.tasks[t].copy_of.is_none())
            .collect();
        let at = siblings.iter().position(|&t| t == row.task)?;
        let next = if down { at + 1 } else { at.checked_sub(1)? };
        siblings.get(next).copied()
    }

    fn reorder_item(&mut self, down: bool) -> Outcome {
        let context = "J/K reorder nested items in the Tasks pane";
        if self.focus != Pane::Tasks {
            self.message = Some(context.into());
            return Outcome::Continue;
        }
        let Some(row) = self.selected_row() else {
            return Outcome::Continue;
        };
        if row.depth == 0 || self.snapshot.parent(row.task).is_none() {
            self.message = Some(context.into());
            return Outcome::Continue;
        }
        let Some(neighbor) = self.move_past(&self.visible_groups(), row, down) else {
            self.message = Some(
                if down {
                    "already the last visible item"
                } else {
                    "already the first visible item"
                }
                .into(),
            );
            return Outcome::Continue;
        };
        Outcome::Write(Request::Apply(Op::Reorder {
            uid: self.snapshot.tasks[row.task].uid.clone(),
            anchor: self.snapshot.tasks[neighbor].uid.clone(),
            placement: if down {
                twydo_core::edit::Placement::After
            } else {
                twydo_core::edit::Placement::Before
            },
        }))
    }

    /// The write a key makes on the selected task: none outside the task panes, on an empty
    /// view, or for other keys.
    fn task_write(&mut self, c: char, pending: Option<char>) -> Option<Op> {
        if self.focus == Pane::Sidebar {
            return None;
        }
        let idx = self.selected()?;
        let task = &self.snapshot.tasks[idx];
        let uid = task.uid.clone();
        // On the new format a read-only row takes no completion: say why, write nothing.
        if matches!(c, 'x' | 'X')
            && let Some(reason) = &task.blocked
        {
            self.message = Some(format!("\"{}\" is read-only: {reason}", task.summary));
            return None;
        }
        // A parent's open subtasks go with it: the daemon's count, asked before the write.
        if c == 'd'
            && pending == Some('d')
            && let Some(f) = self.snapshot.family(idx)
            && f.open_subtasks > 0
        {
            let open = f.open_subtasks;
            let text = format!(
                "delete \"{}\" and its {open} open subtask{}{CONFIRM_D}",
                task.summary,
                if open == 1 { "" } else { "s" }
            );
            self.ask('D', text);
            return None;
        }
        let shift = match c {
            'X' if task.status == Status::Completed => {
                self.message = Some(format!(
                    "\"{}\" is done; reopen it before you cancel it",
                    task.summary
                ));
                return None;
            }
            'x' | 'X' if task.status != Status::Open => return Some(Op::Reopen { uid }),
            'X' if pending == Some('x') => return Some(Op::CompleteCancelRest { uid }),
            'x' | 'X' => {
                // The new format counts the subtasks the files name (never the display's);
                // the legacy format its open items.
                let (open, word) = match self.snapshot.family(idx) {
                    Some(f) => (f.open_subtasks as usize, "subtask"),
                    None => (self.snapshot.open_items(idx), "item"),
                };
                let asked = if c == 'X' { 'X' } else { 'x' };
                if open > 0 && pending != Some(asked) {
                    let title = &task.summary;
                    let s = if open == 1 { "" } else { "s" };
                    let text = if asked == 'X' {
                        format!("cancel \"{title}\" and its {open} open {word}{s}{CONFIRM_CANCEL}")
                    } else {
                        let answers = CHOOSE_X[usize::from(open > 1)];
                        format!("complete \"{title}\"? {open} open {word}{s}{answers}")
                    };
                    self.ask(asked, text);
                    return None;
                }
                return Some(if asked == 'X' {
                    Op::Cancel { uid }
                } else {
                    Op::Complete { uid }
                });
            }
            'd' if matches!(pending, Some('d' | 'D')) => return Some(Op::Delete { uid }),
            'c' => return Some(Op::Clone { uid }),
            't' => DueShift::Today,
            'T' => DueShift::Tomorrow,
            ']' => DueShift::Days(1),
            '[' => DueShift::Days(-1),
            '}' => DueShift::Days(7),
            '{' => DueShift::Days(-7),
            _ => return None,
        };
        let due = shift_due(
            task.due.as_ref(),
            self.snapshot.tz(),
            self.now.date_naive(),
            shift,
        );
        // On a repeating task a key moves this occurrence only, where it can.
        let change = if movable_rule(task).is_some() {
            self.once_note = Some(OnceNote::Stays(uid.clone()));
            Change::DueOnce(due)
        } else {
            Change::Due(Some(due))
        };
        Some(Op::Edit {
            uid,
            changes: vec![change],
        })
    }

    /// The card for task `idx` of the current snapshot.
    fn card_for(&self, idx: usize) -> EditForm {
        let s = &self.snapshot;
        let is_subtask = s.parent(idx).is_some();
        let parent_repeats = s.parent(idx).is_some_and(|p| s.tasks[p].rrule.is_some());
        let form =
            Form::open(&s.tasks[idx], is_subtask, s.tz()).with_file(s.rev(idx), parent_repeats);
        let mut card = EditForm::from_form(form);
        card.error = s.tasks[idx].blocked.as_deref().map(read_only);
        card
    }

    /// Open the edit card on the selected task with `focus`.
    fn open_form(&mut self, focus: Field) {
        if self.focus == Pane::Sidebar {
            return;
        }
        let Some(i) = self.selected() else { return };
        let mut form = self.card_for(i);
        if !form.fields().contains(&focus) {
            self.message = Some(match focus {
                Field::Alert => "alert: checklist items have no alerts".into(),
                _ => "repeat: checklist items have no dates or repeats".into(),
            });
            return;
        }
        form.set_focus(focus);
        self.form = Some(form);
        self.hold_form_base();
        self.mode = Mode::Insert;
    }

    /// Open the card on Notes and the editor over it: the text comes back to the card, to be
    /// saved there. On a read-only task the card only says why, so nothing is typed in vain.
    fn edit_notes(&mut self) -> Outcome {
        self.open_form(Field::Notes);
        let Some(form) = self.form.as_ref() else {
            return Outcome::Continue;
        };
        let read_only = self
            .selected()
            .is_some_and(|i| self.snapshot.tasks[i].blocked.is_some());
        if read_only {
            return Outcome::Continue;
        }
        Outcome::EditNotes(form.notes.clone())
    }

    /// Remember the current snapshot (and its revision) as the one the open card is built on.
    pub(crate) fn hold_form_base(&mut self) {
        self.form_base = Some(self.snapshot.clone());
        self.form_based_on = self.snapshot_based_on.clone();
    }

    fn close_form(&mut self) {
        self.form = None;
        self.form_base = None;
        self.mode = Mode::Normal;
    }

    /// The snapshot an [`Outcome::Write`] applies against: the one the open card was built
    /// from when it edits a task, else the current one. A new task (row or card) writes no
    /// file that exists, so nothing can go stale under it; it is checked against the tasks as
    /// they are now, so a parent deleted or closed meanwhile refuses the item.
    pub fn write_snapshot(&self) -> &Snapshot {
        match (&self.form, &self.form_base) {
            (Some(f), Some(base)) if f.uid.is_some() => base,
            _ => &self.snapshot,
        }
    }

    /// The daemon epoch and revision [`App::write_snapshot`] was built from: what a write
    /// is `based_on`.
    pub fn write_based_on(&self) -> BasedOn {
        match (&self.form, &self.form_base) {
            (Some(f), Some(_)) if f.uid.is_some() => self.form_based_on.clone(),
            _ => self.snapshot_based_on.clone(),
        }
    }

    /// A due question asked before the daemon restarted cannot be answered: drop it and
    /// move the card, with its typing, to the new daemon's snapshot.
    fn drop_question_from_before_a_restart(&mut self) {
        if self.form_based_on.epoch == self.snapshot_based_on.epoch {
            return;
        }
        let Some(form) = self.form.as_mut() else {
            return;
        };
        if form.due_question.take().is_some() {
            let gone = form
                .uid
                .as_deref()
                .is_some_and(|uid| self.snapshot.find(uid).is_none());
            self.refresh_form(if gone {
                "the task no longer exists".into()
            } else {
                "daemon restarted; save again".into()
            });
        }
    }

    /// After a refused save: if the task changed on disk since the form opened, rebuild the
    /// form from the current version with the user's typing on top (see [`EditForm::rebase`]),
    /// so the next save writes only what was typed; what could not be carried is named in the
    /// error, and a typed field the saved version changed too is named before it (see
    /// [`EditForm::shown_error`]), since saving replaces it.
    /// When the task is gone the form closes and the error becomes the message, after the
    /// typed tags and custom fields, which would otherwise go unseen or be cut off.
    fn refresh_form(&mut self, error: String) {
        let (Some(form), Some(base)) = (&self.form, &self.form_base) else {
            return;
        };
        // A new task has nothing on disk to change under it.
        let Some(uid) = form.uid.clone() else {
            self.form.as_mut().expect("form is open").error = Some(error);
            return;
        };
        let old = base.find(&uid);
        let Some(now_idx) = self.snapshot.find(&uid) else {
            let mut typed = form.tags.typed();
            typed.extend(form.custom.typed());
            typed.extend(form.not_saved.iter().cloned());
            let message = match typed.is_empty() {
                true => error,
                false => format!("not saved: {}; {error}", typed.join(", ")),
            };
            self.close_form();
            self.message = Some(message);
            return;
        };
        let task = &self.snapshot.tasks[now_idx];
        // By revision: a client's snapshot holds no file bytes to compare.
        let changed = old.is_none_or(|i| {
            base.tasks[i].path != task.path || base.rev(i) != self.snapshot.rev(now_idx)
        });
        let mut form = if changed {
            // The saved version, with what the user typed on top: nothing typed is lost, and
            // `Esc` still asks before discarding it.
            let (mut f, rebased) = form.rebase(self.card_for(now_idx));
            f.keep_focus(form);
            let mut msg = format!("{error}; the form now shows the saved version");
            if f.is_dirty() {
                msg.push_str(" with your changes");
            }
            let dropped: Vec<&str> = rebased.dropped.iter().map(|f| f.name()).collect();
            if !dropped.is_empty() {
                let dropped = dropped.join(", ");
                msg.push_str(&format!("; your {dropped} could not be kept"));
            }
            f.error = Some(with_not_saved(msg, &f.not_saved));
            self.hold_form_base();
            f
        } else {
            let mut f = form.clone();
            f.error = Some(with_not_saved(error, &f.not_saved));
            // The daemon keeps only so many revisions, and none across a restart: an old one
            // would have every later save refused.
            self.hold_form_base();
            f
        };
        std::mem::swap(self.form.as_mut().expect("form is open"), &mut form);
    }

    fn form_key(&mut self, k: KeyEvent) -> Outcome {
        let today = self.now.date_naive();
        let work_days = self.snapshot.config.work_days.clone();
        if k.code == KeyCode::Tab && k.modifiers.is_empty() && self.complete_card() {
            return Outcome::Continue;
        }
        let Some(form) = self.form.as_mut() else {
            return Outcome::Continue;
        };
        match form.key(k) {
            FormAction::None => {}
            FormAction::EditNotes => return Outcome::EditNotes(form.notes.clone()),
            FormAction::PickList => {
                let current = form.list.clone();
                self.open_list_picker(None, &current);
            }
            FormAction::Cancel => self.close_form(),
            FormAction::Save => match form.save(today, &work_days) {
                Err(e) if e == NO_CHANGES => self.close_unwritten(),
                Err(e) => form.error = Some(e),
                Ok(op) => {
                    form.error = None;
                    return self.save_form(op);
                }
            },
            action @ (FormAction::OnlyThisOne | FormAction::AndFuture) => {
                if let Some((once, series)) = form.due_question.take() {
                    let op = if action == FormAction::OnlyThisOne {
                        once
                    } else {
                        series
                    };
                    return Outcome::Write(Request::Apply(op));
                }
            }
        }
        Outcome::Continue
    }

    /// Close a card with nothing to write, saying what it could not save, if anything.
    fn close_unwritten(&mut self) {
        let not_saved = self.form.as_ref().map(|f| f.not_saved.join("; "));
        self.close_form();
        self.message = not_saved
            .filter(|t| !t.is_empty())
            .or_else(|| Some(NO_CHANGES.into()));
    }

    /// Write the card's `op`, or first ask which occurrences its new due is for. Decided on
    /// the snapshot the card is written against, never a newer one.
    fn save_form(&mut self, op: Op) -> Outcome {
        let op = match due_save(self.write_snapshot(), op) {
            DueSave::Nothing => {
                self.close_unwritten();
                return Outcome::Continue;
            }
            DueSave::Write(op) => op,
            DueSave::Ask { once, series } => {
                if let Some(form) = self.form.as_mut() {
                    form.due_question = Some((once, series));
                }
                return Outcome::Continue;
            }
            DueSave::OnceOnly { op, why } => {
                self.once_note = Some(OnceNote::SeriesCannot(why));
                op
            }
        };
        Outcome::Write(Request::Apply(op))
    }

    /// What `note` says, if there is anything to say.
    fn once_text(&self, note: OnceNote) -> Option<String> {
        match note {
            OnceNote::SeriesCannot(why) => {
                Some(format!("only this one; the series can't move: {why}"))
            }
            OnceNote::Stays(uid) => {
                let i = self.snapshot.find(&uid)?;
                let series = series_text(&self.snapshot.tasks[i], self.snapshot.tz())?;
                Some(format!("only this one; series stays on {series}"))
            }
        }
    }

    /// `message` of a successful write with `note` said in place of the plain `saved`; what
    /// else the daemon said stays on the line.
    fn with_once_note(&self, note: OnceNote, message: String) -> String {
        let Some(note) = self.once_text(note) else {
            return message;
        };
        match message.strip_prefix("saved") {
            Some(rest) if rest.is_empty() || rest.starts_with(" · ") => format!("{note}{rest}"),
            _ => format!("{note} · {message}"),
        }
    }

    /// Help, `:errors` or `:conflicts` is drawn over the task list.
    fn overlay_open(&self) -> bool {
        self.show_help
            || self.show_errors
            || self.show_conflicts
            || self.recovery.is_some()
            || self.confirmation.is_some()
            || self.list_form.is_some()
            || self.filter_form.is_some()
            || self.tag_card.is_some()
            || self.deleted_lists.is_some()
            || self.backups.is_some()
    }

    fn open_picker(&mut self) {
        if self.focus == Pane::Sidebar {
            return;
        }
        if self.has_marks() {
            return self.open_marked_picker();
        }
        let Some(i) = self.selected() else { return };
        let task = &self.snapshot.tasks[i];
        // A read-only task cannot move anywhere: say why rather than offer refused targets.
        if let Some(reason) = &task.blocked {
            self.message = Some(format!("\"{}\" is read-only: {reason}", task.summary));
            return;
        }
        let (uid, current) = (task.uid.clone(), task.collection.clone());
        self.open_list_picker(Some(uid), &current);
    }

    /// The tasks of `list` that can take subtasks and pass `offered`, by title.
    fn parent_targets(&self, list: &str, offered: impl Fn(usize) -> bool) -> Vec<PickerTarget> {
        let mut parents: Vec<_> = self
            .snapshot
            .tasks
            .iter()
            .enumerate()
            .filter(|&(j, t)| {
                t.collection == list && offered(j) && self.eligible_structure_parent(j)
            })
            .map(|(_, t)| t)
            .collect();
        parents.sort_by(|a, b| {
            a.summary
                .to_lowercase()
                .cmp(&b.summary.to_lowercase())
                .then_with(|| a.uid.cmp(&b.uid))
        });
        let target = |t: &Task| PickerTarget::Parent {
            collection: list.to_string(),
            uid: t.uid.clone(),
        };
        parents.into_iter().map(target).collect()
    }

    /// The picker over every sidebar list but `current` (`current` too for a subtask, to move
    /// it to the top level). For a task that can become a subtask, the eligible parents in its
    /// own list come first: a subtask always lives in its parent's list.
    fn open_list_picker(&mut self, uid: Option<String>, current: &str) {
        let mut targets = Vec::new();
        let selected = uid.as_deref().and_then(|u| self.snapshot.find(u));
        if let Some(i) = selected.filter(|&i| self.can_take_parent(i)) {
            let parent = self.snapshot.parent(i);
            targets.extend(self.parent_targets(current, |j| j != i && Some(j) != parent));
        }
        for view in self.sidebar_items() {
            let View::List(id) = view else { continue };
            if id != current || selected.is_some_and(|i| self.snapshot.parent(i).is_some()) {
                targets.push(PickerTarget::List(id.clone()));
            }
        }
        if targets.is_empty() {
            self.message = Some("no other list to move to".into());
            return;
        }
        self.picker = Some(ListPicker {
            action: uid.map_or(ListPickerAction::SetList, ListPickerAction::Move),
            targets,
            based_on: self.snapshot_based_on.clone(),
            cursor: 0,
            query: String::new(),
            query_caret: Default::default(),
            filtering: false,
            note: None,
        });
    }

    fn picker_key(&mut self, k: KeyEvent) -> Outcome {
        let Some(p) = self.picker.as_mut() else {
            return Outcome::Continue;
        };
        let visible = p.visible_targets(&self.snapshot);
        let last = visible.len().saturating_sub(1);
        match k.code {
            KeyCode::Esc => self.picker = None,
            KeyCode::Down => p.cursor = (p.cursor + 1).min(last),
            KeyCode::Up => p.cursor = p.cursor.saturating_sub(1),
            KeyCode::Char('j') if !p.filtering && k.modifiers.is_empty() => {
                p.cursor = (p.cursor + 1).min(last)
            }
            KeyCode::Char('k') if !p.filtering && k.modifiers.is_empty() => {
                p.cursor = p.cursor.saturating_sub(1)
            }
            KeyCode::Char('/') if !p.filtering && k.modifiers.is_empty() => p.filtering = true,
            KeyCode::Enter => {
                // A reload since the picker opened can complete an offered parent (which the
                // core accepts) or give the task subtasks, widening the move: choose again.
                if p.action.moves() && p.based_on != self.snapshot_based_on {
                    self.picker = None;
                    self.message = Some("the tasks changed while choosing; press m again".into());
                    return Outcome::Continue;
                }
                let Some(target) = visible.get(p.cursor).cloned().cloned() else {
                    return Outcome::Continue;
                };
                let action = p.action.clone();
                if !action.moves() {
                    self.picker = None;
                }
                match action {
                    ListPickerAction::Move(uid) => match target {
                        PickerTarget::Parent {
                            collection,
                            uid: parent,
                        } => return self.request_reparent(uid, collection, Some(parent)),
                        PickerTarget::List(to) => {
                            // A subtask's own list moves it to the top level there; any
                            // other list is a move, which takes the subtask out alone.
                            if self.snapshot.find(&uid).is_some_and(|i| {
                                let t = &self.snapshot.tasks[i];
                                t.parent.is_some() && t.collection == to
                            }) {
                                return self.request_reparent(uid, to, None);
                            }
                            return Outcome::Write(Request::Apply(Op::Move { uid, to }));
                        }
                    },
                    ListPickerAction::MoveMarked(uids) => return Self::move_marked(uids, target),
                    ListPickerAction::SetList => {
                        if let Some(form) = self.form.as_mut() {
                            form.set_list(target.collection().into());
                        }
                    }
                    ListPickerAction::Recover(id) => {
                        self.confirm_recovery(&id, target.collection())
                    }
                    ListPickerAction::Forget => self.forget_command(target.collection()),
                    ListPickerAction::Manage => self.open_list_card(Some(target.collection())),
                }
            }
            _ => {
                if lineedit::edit(&mut p.query, &mut p.query_caret, k) == Edit::Changed {
                    p.filtering = true;
                    p.cursor = 0;
                }
            }
        }
        Outcome::Continue
    }

    /// Open the `/` or `:` prompt, empty, with the cursor at its end.
    pub(super) fn open_prompt(&mut self, mode: Mode) {
        self.mode = mode;
        self.input.clear();
        self.input_caret = Caret::End;
    }

    /// Close the `/` or `:` prompt, back to Normal, empty.
    fn close_prompt(&mut self) {
        self.open_prompt(Mode::Normal);
    }

    /// Pasted text (bracketed paste), flattened to one line and inserted at the cursor of the
    /// text field that has the keys. It never runs as keys, so a pasted newline cannot save,
    /// run a command, complete or delete anything.
    pub fn paste(&mut self, text: &str) -> Outcome {
        // The same order as keys go in (`dispatch_key`): the picker sits over the card.
        if self.confirmation.is_some() {
        } else if let Some(p) = self.picker.as_mut() {
            lineedit::insert(&mut p.query, &mut p.query_caret, &one_line(text));
            p.filtering = true;
            p.cursor = 0;
        } else if let Some(form) = self.list_form.as_mut() {
            form.paste(text);
        } else if let Some(form) = self.filter_form.as_mut() {
            form.paste(text);
        } else if let Some(form) = self.form.as_mut() {
            form.paste(text);
        } else if let Some(card) = self.tag_card.as_mut() {
            card.paste(text);
        } else if self.new_row.is_some() {
            self.row_paste(text);
        } else if self.mode == Mode::Query {
            self.query_paste(text);
        } else if matches!(self.mode, Mode::Search | Mode::Find | Mode::Command) {
            let before = self.input.len();
            lineedit::insert(&mut self.input, &mut self.input_caret, &one_line(text));
            if self.mode == Mode::Find && self.input.len() != before {
                self.find_edited();
            }
            if self.mode == Mode::Search {
                self.filter_typed();
            }
        }
        Outcome::Continue
    }

    /// The editor from [`Outcome::EditNotes`] closed: take its text, or keep the notes and
    /// say why not.
    pub fn notes_edited(&mut self, result: Result<String, String>) {
        let Some(form) = self.form.as_mut() else {
            return;
        };
        match result {
            Ok(notes) => {
                form.set_notes(notes);
                form.error = None;
            }
            Err(e) => form.error = Some(format!("notes: {e}")),
        }
    }

    /// Remember a task to go on from once it shows as completed or cancelled.
    fn note_completion(&mut self, req: &Request) {
        let uid = match req {
            Request::Apply(
                Op::Complete { uid } | Op::CompleteCancelRest { uid } | Op::Cancel { uid },
            ) => Some(uid.clone()),
            _ => None,
        };
        // One write is in flight at a time, so an earlier one is no longer.
        self.closing_answered(None);
        let Some(uid) = uid else { return };
        let Some(i) = self.snapshot.find(&uid) else {
            return;
        };
        let task = &self.snapshot.tasks[i];
        if let Some(c) = self.closing.iter_mut().find(|c| c.is_open(task)) {
            c.writes.push(ClosingWrite::Sent);
        } else {
            self.closing.push(Closing {
                uid,
                occurrence: task.occurrence.clone(),
                writes: vec![ClosingWrite::Sent],
            });
        }
    }

    /// The write just made was refused. Call it before the reload that follows, so that
    /// reload keeps the cursor on the selected task, which nothing has changed.
    pub fn write_refused(&mut self) {
        self.closings_refused(|w| *w == ClosingWrite::Sent);
    }

    /// The write in flight was made, or waits as the item `queued`.
    fn closing_answered(&mut self, queued: Option<&String>) {
        for w in self.all_closings().flat_map(|c| &mut c.writes) {
            if *w == ClosingWrite::Sent {
                *w = queued.map_or(ClosingWrite::Made, |id| ClosingWrite::Queued(id.clone()));
            }
        }
    }

    /// A write requested by [`Outcome::Write`] ended: show its result.
    /// The answer names no task: see [`App::write_answered`].
    pub fn write_finished(&mut self, result: Result<String, String>) {
        self.write_answered(result, Written::default());
    }

    /// [`App::write_finished`] with what else the answer said.
    pub fn write_answered(&mut self, result: Result<String, String>, written: Written) {
        self.closing_answered(written.queued.as_ref());
        self.picker = None;
        self.tasks_moved(&written.moved);
        let sent = self.sent.take();
        let once = self.once_note.take();
        // A refused edit keeps the form and its typing (over the saved version if the task
        // changed meanwhile), with the reason in it; a refused row keeps its text too.
        if let Err(e) = &result {
            if self.form.is_some() {
                self.refresh_form(e.clone());
                return;
            }
            if self.row_refused(e) {
                return;
            }
            if self.tag_card.is_some() {
                self.tag_card_says(e.clone());
                return;
            }
        }
        if self.tag_card.is_some() {
            self.close_tag_card();
        }
        // What the card could not save is said again, before the result.
        let not_saved = self.form.as_ref().map(|f| f.not_saved.join("; "));
        let not_saved = not_saved.filter(|t| !t.is_empty());
        if self.form.is_some() {
            self.close_form();
        }
        // Inside a parent, the saved row opens the next one (the `Enter` chain).
        match self.new_row.as_mut() {
            Some(row) if result.is_ok() && row.target.parent.is_some() => {
                row.title.clear();
                row.caret = crate::lineedit::Caret::End;
                row.error = None;
            }
            _ => self.close_row(),
        }
        let ok = result.is_ok();
        // The loop reloads before reporting: a failed reload must stay visible, so it
        // follows the result and the message does not clear itself.
        let reload_error = self
            .reload_error
            .take()
            .filter(|e| self.message.as_ref() == Some(e));
        let clears = result.is_ok() && reload_error.is_none() && not_saved.is_none();
        let mut text = match result {
            Ok(m) => match once.clone() {
                Some(note) => self.with_once_note(note, m),
                None => m,
            },
            Err(m) => m,
        };
        if let Some(t) = not_saved {
            text = format!("{t}; {text}");
        }
        if let Some(e) = reload_error {
            text = format!("{text} · {e}");
            self.reload_error = Some(text.clone());
        }
        self.transient = clears.then(|| (text.clone(), None));
        self.message = Some(text);
        if ok && let Some(sent) = sent {
            self.await_row(sent, written, once, clears);
        }
    }

    /// `/` on the tasks: a new filter in place of the applied one.
    fn open_filter_prompt(&mut self) {
        self.clear_filter();
        self.filter_origin = (self.selected_file(), self.cursor);
        self.open_prompt(Mode::Search);
    }

    /// Drop the filter and keep the selected match, or select its parent when that hides it
    /// again; without a match, go back to where the prompt was opened.
    fn clear_filter(&mut self) {
        let file = self.selected_file();
        let filtered = self.active_filter().is_some();
        self.search = None;
        if file.is_none() && filtered {
            self.restore_filter_origin();
        } else {
            self.restore_or_parent(file);
        }
    }

    /// Select the task that was selected when the prompt opened, or else its row.
    fn restore_filter_origin(&mut self) {
        let (file, row) = self.filter_origin.clone();
        self.cursor = row;
        self.restore_or_parent(file);
    }

    /// The prompt's text changed: its first match is selected, or without text the task from
    /// before.
    fn filter_typed(&mut self) {
        self.search = Some(self.input.clone());
        if self.input.is_empty() {
            self.restore_filter_origin();
        } else {
            self.cursor = 0;
        }
    }

    fn search_key(&mut self, k: KeyEvent) {
        match k.code {
            KeyCode::Esc => {
                self.close_filter();
                self.search = None;
                self.restore_filter_origin();
            }
            KeyCode::Enter => self.close_filter(),
            _ => {
                if lineedit::edit(&mut self.input, &mut self.input_caret, k) == Edit::Changed {
                    self.filter_typed();
                }
            }
        }
    }

    /// Close the `/` prompt. Over a query that turned wrong meanwhile the keys go to its line.
    fn close_filter(&mut self) {
        self.close_prompt();
        if self.query_wrong() {
            self.enter_query_line();
        }
    }

    fn command_key(&mut self, k: KeyEvent) -> Outcome {
        match k.code {
            KeyCode::Esc => self.close_prompt(),
            KeyCode::Backspace if self.input.is_empty() => self.close_prompt(),
            KeyCode::Enter => {
                let line = std::mem::take(&mut self.input);
                self.close_prompt();
                return self.run_command(line.trim());
            }
            KeyCode::Tab if k.modifiers.is_empty() => self.complete_command(),
            _ => {
                lineedit::edit(&mut self.input, &mut self.input_caret, k);
            }
        }
        Outcome::Continue
    }
}
