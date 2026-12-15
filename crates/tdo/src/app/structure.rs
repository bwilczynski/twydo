//! Thin structure routing; the writer's gate remains the admission authority.
use super::*;
impl App {
    pub(super) fn eligible_structure_parent(&self, i: usize) -> bool {
        self.snapshot.family(i).is_some_and(|f| f.addable)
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
        let plain = t.blocked.is_none();
        if t.status != Status::Open || !plain || !self.snapshot.children(i).is_empty() {
            self.message = Some("indent/outdent needs one open plain leaf".into());
            return Outcome::Continue;
        }
        let (uid, collection) = (t.uid.clone(), t.collection.clone());
        let parent = if indent {
            let rows = self.visible_rows();
            let Some(p) = rows[..self.cursor].iter().rev().find(|r| {
                self.snapshot.tasks[r.task].collection == collection
                    && self.eligible_structure_parent(r.task)
            }) else {
                self.message = Some("no eligible parent above this task in this list view".into());
                return Outcome::Continue;
            };
            Some(self.snapshot.tasks[p.task].uid.clone())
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
