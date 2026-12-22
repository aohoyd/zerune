//! Sibling windows share one storage cache. Write the action against its latest row,
//! so pinning in one window preserves a concurrent edit or deletion in another.
use super::{Comment, Event, Store, publication};
use std::collections::BTreeMap;

#[derive(Clone)]
pub(super) enum Edit {
    Insert(Box<Comment>),
    Body(String),
    Pin,
    Unpin,
    Sent(String),
    Remove,
    Resolve,
    Publish(publication::Event),
}

pub enum Update {
    /// This window applied the same actions to its current view and the shared cache.
    Current(u64),
    /// Another window changed the cache since this window adopted it.
    Reload {
        revision: u64,
        rows: BTreeMap<String, Comment>,
    },
}

pub struct Change {
    pub id: String,
    edit: Edit,
}

impl Edit {
    fn apply(self, row: &mut Option<Comment>) -> bool {
        match (self, row.as_mut()) {
            (Self::Insert(comment), None) => *row = Some(*comment),
            (Self::Body(body), Some(c)) if c.body != body => c.body = body,
            (Self::Resolve, Some(c)) if matches!(c.snapshot, super::Snapshot::Local { .. })
                && c.resolution == super::Resolution::Open => c.resolution = super::Resolution::Resolved,
            (Self::Remove, Some(_)) => *row = None,
            (Self::Publish(event), Some(c)) => {
                let Some(next) = c.publication.next(event) else {
                    return false;
                };
                c.publication = next;
            }
            (event, Some(c)) => {
                let event = match event {
                    Self::Pin => Event::Pin,
                    Self::Unpin => Event::Unpin,
                    Self::Sent(body) if c.body == body => Event::Send,
                    _ => return false,
                };
                let next = c.visibility.step(event);
                if c.visibility == next {
                    return false;
                }
                c.visibility = next;
            }
            _ => return false,
        }
        true
    }
}

impl Change {
    pub(super) fn heap_bytes(&self) -> usize {
        use publication::Event as Publish;
        self.id.capacity() + match &self.edit {
            Edit::Insert(comment) => comment.estimated_bytes(),
            Edit::Body(text) | Edit::Sent(text)
            | Edit::Publish(Publish::Preview(text) | Publish::Confirm(text) | Publish::Submit { body: text, .. }) => text.capacity(),
            Edit::Pin | Edit::Unpin | Edit::Remove | Edit::Resolve | Edit::Publish(Publish::Uncertain | Publish::Rejected) => 0,
        }
    }

    pub fn apply(self, row: &mut Option<Comment>) -> bool {
        self.edit.apply(row)
    }
}

impl Store {
    pub(super) fn change(&mut self, id: String, edit: Edit) -> bool {
        let mut row = self.comments.remove(&id);
        let existed = row.is_some();
        let changed = edit.clone().apply(&mut row);
        if let Some(comment) = row {
            self.comments.insert(id.clone(), comment);
        }
        if changed {
            self.pending.push(Change { id, edit });
            self.generation = self.generation.wrapping_add(1);
        }
        existed || changed
    }

    pub(in crate::line_comments) fn take_changes(&mut self) -> Vec<Change> {
        std::mem::take(&mut self.pending)
    }

    pub(super) fn adopt(&mut self, rows: BTreeMap<String, Comment>) -> Option<BTreeMap<String, Comment>> {
        if self.comments == rows {
            return None;
        }
        self.generation = self.generation.wrapping_add(1);
        Some(std::mem::replace(&mut self.comments, rows))
    }
}
