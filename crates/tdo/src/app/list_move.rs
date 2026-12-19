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

    fn shift(&mut self, delta: isize) {
        let at = self.order.iter().position(|l| *l == self.id).unwrap_or(0);
        let to = (at as isize + delta).clamp(0, self.order.len() as isize - 1) as usize;
        let id = self.order.remove(at);
        self.order.insert(to, id);
    }

    fn jump(&mut self, top: bool) {
        let at = self.order.iter().position(|l| *l == self.id).unwrap_or(0);
        let id = self.order.remove(at);
        if top {
            self.order.insert(0, id);
        } else {
            self.order.push(id);
        }
    }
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
        let pending = self.pending.take();
        if k.code == KeyCode::Char('c') && k.modifiers.contains(KeyModifiers::CONTROL) {
            return Outcome::Quit;
        }
        let mv = self.list_move.as_mut().expect("list move");
        if mv.busy {
            return Outcome::Continue;
        }
        match k.code {
            KeyCode::Char('j' | 'J') | KeyCode::Down => mv.shift(1),
            KeyCode::Char('k' | 'K') | KeyCode::Up => mv.shift(-1),
            KeyCode::Char('G') => mv.jump(false),
            KeyCode::Char('g') if pending == Some('g') => mv.jump(true),
            KeyCode::Char('g') => self.pending = Some('g'),
            KeyCode::Esc => {
                self.cancel_list_move();
                return Outcome::Continue;
            }
            KeyCode::Enter if mv.unmoved() => {
                self.cancel_list_move();
                return Outcome::Continue;
            }
            KeyCode::Enter => {
                mv.busy = true;
                return Outcome::ManageList(ListAction::Reorder {
                    ids: mv.order.clone(),
                    moved: mv.id.clone(),
                    expected: mv.expected.clone(),
                });
            }
            _ => {}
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
