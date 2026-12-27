//! Move mode: reorder the lists of one sidebar heading, then save the order in one job.
use super::*;
use twydo_core::lists::{ListResult, ListState};
use twydo_core::views::heading_lists;

/// A list being moved within its sidebar heading.
pub struct ListMove {
    /// The list being moved.
    pub id: String,
    /// The heading's lists as they were when the mode started, in display order.
    pub expected: Vec<ListState>,
    /// The heading's list ids in their current (moved) order.
    pub order: Vec<String>,
    /// The order has been sent and its result has not arrived.
    pub busy: bool,
}

impl ListMove {
    fn original(&self) -> impl Iterator<Item = &str> {
        self.expected.iter().map(|s| s.id.as_str())
    }

    fn unmoved(&self) -> bool {
        self.original().eq(self.order.iter().map(String::as_str))
    }
}

/// What a key does in move mode, for a list as for a filter.
pub(super) enum MoveKey {
    /// The order may have changed.
    Moved,
    Cancel,
    Save,
}

/// Apply `k` to `order`, in which `id` is being moved. `pending` holds a first `g`.
pub(super) fn move_key(
    order: &mut Vec<String>,
    id: &str,
    k: KeyEvent,
    pending: &mut Option<char>,
) -> MoveKey {
    let before = pending.take();
    let at = order.iter().position(|l| l == id).unwrap_or(0);
    let last = order.len().saturating_sub(1);
    let to = match k.code {
        KeyCode::Char('j' | 'J') | KeyCode::Down => (at + 1).min(last),
        KeyCode::Char('k' | 'K') | KeyCode::Up => at.saturating_sub(1),
        KeyCode::Char('G') => last,
        KeyCode::Char('g') if before == Some('g') => 0,
        KeyCode::Char('g') => {
            *pending = Some('g');
            at
        }
        KeyCode::Esc => return MoveKey::Cancel,
        KeyCode::Enter => return MoveKey::Save,
        _ => at,
    };
    if to != at {
        let moved = order.remove(at);
        order.insert(to, moved);
    }
    MoveKey::Moved
}

impl App {
    /// The sidebar with the move overlay applied: only while the heading still holds exactly
    /// the lists being moved, as one run. Otherwise (a reload removed, hid or regrouped one
    /// while the save was in flight) the actual sidebar shows.
    pub(super) fn with_move_overlay(&self, entries: Vec<SidebarEntry>) -> Vec<SidebarEntry> {
        let Some(mv) = &self.list_move else {
            return entries;
        };
        let Some(run) = heading_lists(&self.snapshot, &mv.id) else {
            return entries;
        };
        let same = run.len() == mv.order.len() && run.iter().all(|id| mv.order.contains(id));
        if same {
            arranged(entries, &mv.order)
        } else {
            entries
        }
    }
}

/// `entries` with the heading's run of lists replaced by the order being moved.
fn arranged(entries: Vec<SidebarEntry>, order: &[String]) -> Vec<SidebarEntry> {
    let mut next = order.iter();
    entries
        .into_iter()
        .map(|e| match e {
            SidebarEntry::Item(View::List(id)) if order.contains(&id) => {
                SidebarEntry::Item(View::List(next.next().cloned().unwrap_or(id)))
            }
            other => other,
        })
        .collect()
}

impl App {
    /// `m` in the sidebar: start moving the list under the cursor.
    pub(super) fn start_list_move(&mut self) {
        let id = match self.sidebar_items().get(self.sidebar_cursor) {
            Some(View::List(id)) => Some(id.clone()),
            _ => None,
        };
        let run = id
            .as_deref()
            .and_then(|id| heading_lists(&self.snapshot, id));
        let (Some(id), Some(run)) = (id, run) else {
            self.message = Some("only lists under a heading can be moved".into());
            return;
        };
        let Some(expected) = run
            .iter()
            .map(|l| self.list_state(l))
            .collect::<Option<Vec<_>>>()
        else {
            self.message = Some("List is no longer available".into());
            return;
        };
        self.message = None;
        self.list_move = Some(ListMove {
            id,
            expected,
            order: run,
            busy: false,
        });
    }

    pub(super) fn list_move_key(&mut self, k: KeyEvent) -> Outcome {
        if k.code == KeyCode::Char('c') && k.modifiers.contains(KeyModifiers::CONTROL) {
            return Outcome::Quit;
        }
        let mv = self.list_move.as_mut().expect("list move");
        if mv.busy {
            return Outcome::Continue;
        }
        match move_key(&mut mv.order, &mv.id, k, &mut self.pending) {
            MoveKey::Moved => {}
            MoveKey::Save if !mv.unmoved() => {
                mv.busy = true;
                return Outcome::ManageList(ListAction::Reorder {
                    ids: mv.order.clone(),
                    moved: mv.id.clone(),
                    expected: mv.expected.clone(),
                });
            }
            MoveKey::Cancel | MoveKey::Save => {
                self.cancel_list_move();
                return Outcome::Continue;
            }
        }
        self.follow_moved_list();
        Outcome::Continue
    }

    /// Leave move mode without saving, keeping the cursor on the list that was moved.
    pub(super) fn cancel_list_move(&mut self) {
        let Some(mv) = self.list_move.take() else {
            return;
        };
        let id = View::List(mv.id);
        let items = self.sidebar_items();
        match items.iter().position(|v| *v == id) {
            Some(at) => self.sidebar_cursor = at,
            None => self.sidebar_cursor = self.sidebar_cursor.min(items.len().saturating_sub(1)),
        }
    }

    /// Put the sidebar cursor on the list being moved.
    pub(super) fn follow_moved_list(&mut self) {
        let Some(mv) = &self.list_move else { return };
        let id = View::List(mv.id.clone());
        if let Some(at) = self.sidebar_items().iter().position(|v| *v == id) {
            self.sidebar_cursor = at;
        }
    }

    /// After a reload: an idle move whose heading changed meanwhile is cancelled; a move
    /// waiting for its save keeps waiting.
    pub(super) fn recheck_list_move(&mut self) {
        let Some(mv) = &self.list_move else { return };
        if mv.busy {
            return;
        }
        let same = heading_lists(&self.snapshot, &mv.id)
            .is_some_and(|run| mv.original().eq(run.iter().map(String::as_str)))
            && mv
                .expected
                .iter()
                .all(|s| self.list_state(&s.id).as_ref() == Some(s));
        if !same {
            self.cancel_list_move();
            self.message = Some("lists changed; move cancelled".into());
        }
    }

    /// The result of the save that `moved` started.
    pub(super) fn list_move_finished(&mut self, moved: &str, result: Result<ListResult, String>) {
        self.list_move = None;
        match result {
            // The link fetched a fresh snapshot before this arrived: the sidebar already shows
            // what the daemon holds, whatever the outcome, so the job's states are not applied.
            Ok(ListResult::Reordered { .. }) => {
                self.message = Some("List order saved".into());
            }
            Ok(_) => self.message = Some("List request finished".into()),
            Err(error) => self.message = Some(error),
        }
        let id = View::List(moved.into());
        if let Some(at) = self.sidebar_items().iter().position(|v| *v == id) {
            self.sidebar_cursor = at;
        }
    }
}
