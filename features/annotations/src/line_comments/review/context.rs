//! A request's immutable line coordinates and the session or draft that selected it.
use super::{Placement, ReviewKey, Side, Snapshot};
use serde::{Deserialize, Serialize};


#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct File {
    pub old_path: String,
    pub new_path: String,
    /// [old start, old count, new start, new count] for each unified hunk.
    pub hunks: Vec<[u32; 4]>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Context {
    pub url: String,
    pub base: String,
    pub head: String,
    pub files: Vec<File>,
}

impl Context {
    pub fn reference(&self) -> String {
        format!("{}@{}..{}", self.url, self.base, self.head)
    }

    pub fn snapshot(&self, server: String, session: String) -> Snapshot {
        Snapshot::Hosted {
            review: ReviewKey {
                server,
                session,
                url: self.url.clone(),
            },
            base: self.base.clone(),
            head: self.head.clone(),
        }
    }

    pub fn anchor(&self, path: &str, other_path: Option<&str>, side: Side, start: u32, end: u32) -> Option<Placement> {
        if start == 0 || end < start {
            return None;
        }
        let i = if side == Side::Old { 0 } else { 2 };
        let mut matches = self.files.iter().filter(|file| {
            let (on_side, opposite) = match side {
                Side::Old => (&file.old_path, &file.new_path),
                Side::New => (&file.new_path, &file.old_path),
            };
            on_side == path && other_path.is_none_or(|p| p == opposite)
                && file.hunks.iter().any(|h| start >= h[i] && end.checked_sub(h[i]).is_some_and(|offset| offset < h[i + 1]))
        });
        let file = matches.next()?;
        if matches.next().is_some() { return None; }
        Some(Placement::Inline {
            old_path: file.old_path.clone(), new_path: file.new_path.clone(), side,
            start_line: start, end_line: end,
        })
    }
}
