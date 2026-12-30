//! Thin structure routing; the writer's gate remains the admission authority.
use super::*;
impl App {
    /// Whether task `i` may take a subtask from `>>` or the `m` picker: open, top-level,
    /// writable and not a completed copy (`addable`). Completed tasks still shown in a list
    /// view are never parents.
    pub(super) fn eligible_structure_parent(&self, i: usize) -> bool {
        self.snapshot.tasks[i].status == Status::Open
            && self.snapshot.parent(i).is_none()
            && self.snapshot.family(i).is_some_and(|f| f.addable)
    }
    /// Whether task `i` may become a subtask, by `>>` or the `m` picker: open, writable, not a
    /// completed copy, and without subtasks of its own (a parent cannot become a subtask).
    pub(super) fn can_take_parent(&self, i: usize) -> bool {
        let t = &self.snapshot.tasks[i];
        t.status == Status::Open
            && t.blocked.is_none()
            && t.copy_of.is_none()
            && self.snapshot.children(i).is_empty()
    }
    /// The parent `>>` puts the selected one of `rows`, the visible ones, under: the nearest
    /// eligible one above it.
    pub(super) fn indent_parent(&self, rows: &[Row]) -> Option<usize> {
        let list = &self.snapshot.tasks[rows.get(self.cursor)?.task].collection;
        let above = rows[..self.cursor].iter().rev().map(|r| r.task);
        above
            .filter(|&t| self.snapshot.tasks[t].collection == *list)
            .find(|&t| self.eligible_structure_parent(t))
    }
    pub(super) fn structure_key(&mut self, indent: bool) -> Outcome {
        if self.focus != Pane::Tasks || !matches!(self.view, View::List(_)) {
            self.message = Some(">>/<< require the Tasks pane in a list view".into());
            return Outcome::Continue;
        }
        let Some(i) = self.selected() else {
            return Outcome::Continue;
        };
        let t = &self.snapshot.tasks[i];
        if !self.can_take_parent(i) {
            self.message = Some("indent/outdent needs one open plain leaf".into());
            return Outcome::Continue;
        }
        let (uid, collection) = (t.uid.clone(), t.collection.clone());
        let parent = if indent {
            let Some(p) = self.indent_parent(&self.visible_rows()) else {
                self.message = Some("no eligible parent above this task in this list view".into());
                return Outcome::Continue;
            };
            Some(self.snapshot.tasks[p].uid.clone())
        } else {
            if self.snapshot.parent(i).is_none() {
                self.message = Some("this task has no parent to outdent from".into());
                return Outcome::Continue;
            }
            None
        };
        if parent.as_deref() == t.parent.as_deref() {
            self.message = Some("already in this parent; use J/K to reorder".into());
            return Outcome::Continue;
        }
        self.request_reparent(uid, collection, parent)
    }
    pub(super) fn request_reparent(
        &mut self,
        uid: String,
        collection: String,
        parent: Option<String>,
    ) -> Outcome {
        let op = Op::Reparent {
            uid: uid.clone(),
            collection,
            parent: parent.clone(),
        };
        Outcome::Write(Request::Apply(op))
    }
}
