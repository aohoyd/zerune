//! Durable review comments for hosted snapshots and local session reviews.

pub mod context;
mod close;
pub(super) use close::adopt;
pub use close::{Close, close, resolve_draft};
pub mod location;
mod memory;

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
pub struct LocalOwner {
    pub server: String,
    pub session: String,
    pub repository: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Snapshot {
    Hosted { review: ReviewKey, base: String, head: String },
    Local { local: LocalOwner },
}

impl Snapshot {
    pub fn belongs_to(&self, server: &str, session: &str) -> bool {
        match self {
            Self::Hosted { review, .. } => review.server == server && review.session == session,
            Self::Local { local } => local.server == server && local.session == session,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Resolution {
    #[default]
    Open,
    Resolved,
}

impl Resolution {
    fn is_open(&self) -> bool { *self == Self::Open }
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
    Reply { thread_id: Box<str> },
    File { path: String },
    Line {
        path: String,
        side: Side,
        start_line: u32,
        end_line: u32,
        excerpt: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        quote: Option<Box<str>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        source_version: Option<String>,
    },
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_id: Option<Box<str>>,
    /// Local display order only. Resolving or removing either card leaves the other intact.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after_id: Option<Box<str>>,
    pub snapshot: Snapshot,
    pub author: Author,
    pub placement: Placement,
    pub body: String,
    pub visibility: Visibility,
    pub publication: Publication,
    #[serde(default, skip_serializing_if = "Resolution::is_open")]
    pub resolution: Resolution,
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

    pub fn ids_starting_with<'a>(&'a self, prefix: &'a str) -> impl Iterator<Item = &'a str> {
        self.comments.range(prefix.to_owned()..).map(|(id, _)| id.as_str()).take_while(move |id| id.starts_with(prefix))
    }

    pub fn get(&self, id: &str) -> Option<&Comment> {
        self.comments.get(id)
    }

    pub fn for_review(&self, review: &ReviewKey) -> Vec<&Comment> {
        let mut comments: Vec<_> = self
            .comments
            .values()
            .filter(|c| matches!(&c.snapshot, Snapshot::Hosted { review: owner, .. } if owner == review))
            .collect();
        comments.sort_by_key(|c| (c.created_at, &c.id));
        comments
    }

    pub fn local(&self, owner: &LocalOwner, id: Option<&str>) -> Vec<&Comment> {
        if let Some(id) = id {
            return self.get(id).filter(|c| matches!(&c.snapshot, Snapshot::Local { local } if local == owner))
                .into_iter().collect();
        }
        let mut comments: Vec<_> = self.comments.values()
            .filter(|c| c.resolution == Resolution::Open)
            .filter(|c| matches!(&c.snapshot, Snapshot::Local { local } if local == owner))
            .collect();
        comments.sort_by_key(|c| (c.created_at, &c.id));
        if comments.iter().any(|c| c.after_id.is_some()) {
            // Insert each newer follow-up directly after its chosen card. Only
            // earlier rows can be predecessors, so restored data cannot cycle.
            let mut indices = std::collections::HashMap::with_capacity(comments.len());
            let mut next = vec![None; comments.len()];
            let mut tail = 0;
            for (i, c) in comments.iter().enumerate() {
                if i > 0 {
                    let at = c.after_id.as_deref().and_then(|id| indices.get(id)).copied().unwrap_or(tail);
                    next[i] = next[at].replace(i);
                    if tail == at { tail = i; }
                }
                indices.insert(c.id.as_str(), i);
            }
            return std::iter::successors(Some(0), |&i| next[i]).map(|i| comments[i]).collect();
        }
        comments
    }

    pub fn resolve(&mut self, id: &str) -> bool {
        self.change(id.to_owned(), sync::Edit::Resolve)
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
