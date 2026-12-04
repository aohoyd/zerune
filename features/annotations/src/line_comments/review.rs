//! Comments owned by a pinned PR or MR. File drafts have a separate lifecycle and storage key.

pub mod context;

use std::collections::BTreeMap;
pub mod sync;

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ReviewKey {
    pub server: String,
    pub session: String,
    pub url: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Snapshot {
    pub review: ReviewKey,
    pub base: String,
    pub head: String,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    Info,
    Warning,
    Critical,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Author {
    User,
    Agent { label: String, severity: Severity },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Side {
    Old,
    New,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "lowercase",
    rename_all_fields = "camelCase"
)]
pub enum Placement {
    General,
    Inline {
        old_path: String,
        new_path: String,
        side: Side,
        start_line: u32,
        end_line: u32,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Visibility {
    Visible,
    Pinned,
    Sent,
    PinnedSent,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Event {
    Pin,
    Unpin,
    Send,
}

impl Visibility {
    fn step(self, event: Event) -> Self {
        match (self, event) {
            (Self::Visible, Event::Pin) => Self::Pinned,
            (Self::PinnedSent, Event::Unpin) => Self::Sent,
            (Self::Pinned, Event::Unpin) => Self::Visible,
            (Self::Visible, Event::Send) => Self::Sent,
            (Self::Sent, Event::Pin) | (Self::Pinned, Event::Send) => Self::PinnedSent,
            _ => self,
        }
    }
}

pub mod publication;
pub use publication::Publication;

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Comment {
    pub id: String,
    pub snapshot: Snapshot,
    pub author: Author,
    pub placement: Placement,
    pub body: String,
    pub visibility: Visibility,
    pub publication: Publication,
    pub created_at: i64,
}

#[derive(Default)]
pub struct Store {
    pub generation: u64,
    comments: BTreeMap<String, Comment>,
    pub(super) pending: Vec<sync::Change>,
}

impl Store {
    pub fn insert_record(&mut self, comment: Comment) {
        let id = comment.id.clone();
        self.change(id, sync::Edit::Insert(Box::new(comment)));
    }

    pub fn get(&self, id: &str) -> Option<&Comment> {
        self.comments.get(id)
    }

    pub fn for_review(&self, review: &ReviewKey) -> Vec<&Comment> {
        let mut comments: Vec<_> = self
            .comments
            .values()
            .filter(|c| &c.snapshot.review == review)
            .collect();
        comments.sort_by_key(|c| (c.created_at, &c.id));
        comments
    }

    pub fn edit(&mut self, id: &str, body: String) -> bool {
        self.change(id.to_owned(), sync::Edit::Body(body))
    }

    pub fn step(&mut self, id: &str, event: Event) -> bool {
        let edit = match event {
            Event::Pin => sync::Edit::Pin,
            Event::Unpin => sync::Edit::Unpin,
            Event::Send => {
                let Some(comment) = self.get(id) else { return false };
                sync::Edit::Sent(comment.body.clone())
            }
        };
        self.change(id.to_owned(), edit)
    }

    pub fn remove(&mut self, id: &str) -> bool {
        self.change(id.to_owned(), sync::Edit::Remove)
    }

    pub(super) fn restore(&mut self, comment: Comment) {
        if !self.pending.iter().any(|change| change.id == comment.id) {
            self.generation = self.generation.wrapping_add(1);
            self.comments.entry(comment.id.clone()).or_insert(comment);
        }
    }
}
