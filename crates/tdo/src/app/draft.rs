//! The task that the open new row or new task's card would write, and why the open view would
//! not show it. It goes through the code that writes and reads a task, and through the rules of
//! the view, so that it is what a save gives.

use twydo_core::edit::{Op, own};
use twydo_core::model::Task;
use twydo_core::search::{Hits, parse};
use twydo_core::views::{Expansion, LeftOut, View, build_search_in, build_view_in, left_out};

use super::{App, holds};
use crate::form::{EditForm, Field};
use crate::ui::{cut_text, flatten, list_name, view_name};

/// The longest a list or a typed filter is quoted in a reason, in cells.
const QUOTED: usize = 16;

/// Something on the card that a save would refuse as it stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unread {
    Builtin(Field),
    Tags,
}

/// A task not saved yet.
#[derive(Debug, Clone, PartialEq)]
pub struct Draft {
    /// As a save would write it, without what is in `unread`. The title may be empty.
    pub task: Task,
    /// What cannot be read, with the text to show in its place.
    pub unread: Vec<(Unread, String)>,
    /// Why the open view would not show it; `None` also while something is unread.
    pub hidden: Option<String>,
}

impl App {
    /// The draft of the open new row, or of the card for a new task.
    pub fn draft(&self) -> Option<Draft> {
        let row = self.new_row.as_ref();
        let form = match row.map(|r| r.to_form(self.snapshot.tz())) {
            Some(form) => form,
            None => self.form.as_ref().filter(|f| f.uid.is_none())?.clone(),
        };
        let (mut task, unread) = self.draft_task(&form)?;
        task.summary = form.title.trim().to_string();
        let hidden = if unread.is_empty() {
            self.hidden_reason(&task)
        } else {
            None
        };
        Some(Draft {
            task,
            unread,
            hidden,
        })
    }

    /// The task `form` would write, and what had to be left out for it to be readable.
    fn draft_task(&self, form: &EditForm) -> Option<(Task, Vec<(Unread, String)>)> {
        // A blank title is refused by a save, but is where every draft starts.
        let mut whole = form.clone();
        if whole.title.trim().is_empty() {
            whole.title = "x".into();
        }
        if let Ok(task) = self.read_draft(&whole) {
            return Some((task, Vec::new()));
        }
        // Add back one at a time what can be wrong, dates before the repeat that needs one.
        let mut form = whole.clone();
        for f in [Field::Due, Field::Start, Field::Repeat] {
            if let Some(text) = form.text_mut(f) {
                text.clear();
            }
        }
        form.tags.text.clear();
        let mut unread: Vec<(Unread, String)> = Vec::new();
        for what in [
            Unread::Builtin(Field::Due),
            Unread::Builtin(Field::Start),
            Unread::Builtin(Field::Repeat),
            Unread::Tags,
        ] {
            let mut with = form.clone();
            match what {
                Unread::Tags => with.tags.text.clone_from(&whole.tags.text),
                Unread::Builtin(f) => {
                    if let (Some(to), Some(from)) = (with.text_mut(f), whole.text_mut(f)) {
                        to.clone_from(from);
                    }
                }
            }
            match self.read_draft(&with) {
                Ok(_) => form = with,
                Err(refused) => {
                    let text = match refused {
                        None => "can't be read yet".into(),
                        // A repeat that lacks only the date that cannot be read stays as typed.
                        Some(_) if what == Unread::Builtin(Field::Repeat) && !unread.is_empty() => {
                            whole.repeat.trim().to_string()
                        }
                        Some(why) => why,
                    };
                    unread.push((what, text));
                }
            }
        }
        Some((self.read_draft(&form).ok()?, unread))
    }

    /// The task `form` would write. The error says why when each field can be read and only
    /// the write would be refused.
    fn read_draft(&self, form: &EditForm) -> Result<Task, Option<String>> {
        let work_days = &self.snapshot.config.work_days;
        match form.save(self.now.date_naive(), work_days) {
            Ok(Op::Create(task) | Op::CreateAt { task, .. }) => {
                own::draft(&task, self.now.to_utc(), self.snapshot.tz())
                    .map_err(|e| Some(e.to_string()))
            }
            _ => Err(None),
        }
    }

    /// Why the open view would not show `task` once it is saved; `None` when it would.
    fn hidden_reason(&self, task: &Task) -> Option<String> {
        let (snap, idx) = self.snapshot.with_draft(task.clone());
        let query = match self.view {
            View::Search if self.query.error.is_some() => Some(&self.query.good),
            View::Search => Some(&self.query.text),
            View::Filter(_) => self.open_filter().map(|f| &f.query),
            _ => None,
        };
        // The names in a query are those of all the tasks.
        let hits = query
            .and_then(|q| parse(q, &self.snapshot, self.today()).ok().flatten())
            .map_or_else(Hits::default, |q| q.hits(&snap));
        // As `App::visible_groups` does.
        let all = self.active_filter().map(|_| Expansion::all(&snap));
        let expansion = all.as_ref().unwrap_or(self.expansion());
        let layout = self.layout();
        let result = match self.view {
            View::Search | View::Filter(_) => {
                build_search_in(layout, &snap, &hits, self.now, expansion)
            }
            _ => build_view_in(layout, &snap, &self.view, self.now, expansion),
        };
        let mut rows = result.groups.iter().flat_map(|(_, rows)| rows);
        let in_view = rows.any(|r| r.task == idx);
        let kept = self
            .active_filter()
            .is_none_or(|f| holds(task, &f.to_lowercase()));
        if in_view && kept {
            return None;
        }
        let name = || view_name(&self.snapshot, &self.view);
        let why = left_out(&snap, idx, &self.view, &hits, self.now).filter(|_| !in_view);
        Some(match why {
            Some(LeftOut::ByList) => {
                let list = list_name(&self.snapshot, &task.collection);
                format!(
                    "{} leaves out {}",
                    name(),
                    cut_text(&flatten(&list), QUOTED)
                )
            }
            Some(LeftOut::NotYet) => format!("{} needs a due or start date by today", name()),
            Some(LeftOut::NoDue) => format!("{} needs a due date", name()),
            Some(LeftOut::DueLater) => format!("due after {}", name()),
            Some(LeftOut::Open) => format!("{} shows only closed tasks", name()),
            Some(LeftOut::OtherList) => "not in the open list".into(),
            Some(LeftOut::NoHit) if self.open_found().is_some_and(|f| f.error.is_some()) => {
                "this filter has an error".into()
            }
            Some(LeftOut::NoHit) if self.view == View::Search => {
                let empty = query.is_none_or(|q| q.trim().is_empty());
                let why = if empty {
                    "the search is empty"
                } else {
                    "does not match the search"
                };
                why.into()
            }
            Some(LeftOut::NoHit) => "does not match this filter".into(),
            None if !kept => {
                let filter = self.active_filter().unwrap_or_default();
                format!("does not match /{}", cut_text(&flatten(filter), QUOTED))
            }
            None if snap
                .parent(idx)
                .is_some_and(|p| !expansion.is_open(&snap.tasks[p].uid)) =>
            {
                "its parent is collapsed".into()
            }
            None => "not shown in this view".into(),
        })
    }
}
