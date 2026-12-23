//! Viewed belongs to the session comparison. Only marked files need fingerprints on refresh.
use crate::SessionReview;
use rune_kit::diff::FileDiff;
use std::collections::{VecDeque, hash_map::DefaultHasher};
use std::hash::{Hash, Hasher};

const ENTRY_LIMIT: usize = 1024;
const PATH_BYTE_LIMIT: usize = 256 * 1024;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Evidence {
    Patch(u64),
    Excerpt(u64),
}

#[derive(Default)]
pub(crate) struct Viewed {
    // In insertion order so an exceptionally large review evicts the oldest mark first.
    marks: VecDeque<(String, Evidence)>,
    path_bytes: usize,
}

impl Viewed {
    pub(crate) fn bytes(&self) -> usize {
        self.path_bytes + self.marks.capacity() * std::mem::size_of::<(String, Evidence)>()
    }

    fn prune(&mut self, keep: impl Fn(&str, Evidence) -> bool) {
        self.marks.retain(|(path, evidence)| keep(path, *evidence));
        self.path_bytes = self.marks.iter().map(|(p, _)| p.capacity()).sum();
        if self.marks.capacity() > self.marks.len().saturating_mul(2) + 32 {
            self.marks.shrink_to(self.marks.len() + 8);
        }
    }
}

fn patch(file: &FileDiff) -> u64 {
    let mut hash = DefaultHasher::new();
    (file.status, &file.old_path, &file.new_path, &file.old_mode, &file.new_mode, file.similarity, file.binary)
        .hash(&mut hash);
    for hunk in &file.hunks {
        (hunk.old_start, hunk.old_count, hunk.new_start, hunk.new_count, &hunk.section).hash(&mut hash);
        for line in &hunk.lines {
            (line.kind, &line.text, line.no_newline).hash(&mut hash);
        }
    }
    hash.finish()
}

impl SessionReview {
    pub fn viewed_paths(&self) -> impl Iterator<Item = &str> {
        self.git.viewed.marks.iter().map(|(path, _)| path.as_str())
    }

    pub fn file_viewed(&self, path: &str) -> bool {
        self.git.viewed.marks.iter().any(|(p, _)| p == path)
    }

    pub fn toggle_viewed(&mut self, path: &str) {
        if self.file_viewed(path) {
            self.git.viewed.prune(|p, _| p != path);
        } else {
            let evidence = if let Some(i) = self.diffs.file_index(path) {
                Evidence::Patch(patch(&self.diffs.files()[i]))
            } else if let Some(hash) =
                self.display().files().iter().find(|f| f.path() == path && !f.hunks.is_empty()).map(patch)
            {
                Evidence::Excerpt(hash)
            } else {
                return;
            };
            if path.len() > PATH_BYTE_LIMIT {
                return;
            }
            while self.git.viewed.marks.len() >= ENTRY_LIMIT
                || self.git.viewed.path_bytes + path.len() > PATH_BYTE_LIMIT
            {
                if let Some((old, _)) = self.git.viewed.marks.pop_front() {
                    self.git.viewed.path_bytes -= old.capacity();
                }
            }
            let key = path.to_owned();
            self.git.viewed.path_bytes += key.capacity();
            self.git.viewed.marks.push_back((key, evidence));
        }
        self.stamp += 1;
    }

    pub(crate) fn revalidate_patches(&mut self) {
        let doc = &self.diffs;
        self.git.viewed.prune(|path, mark| match mark {
            Evidence::Patch(hash) => doc.file_index(path).is_some_and(|i| patch(&doc.files()[i]) == hash),
            Evidence::Excerpt(_) => doc.file_index(path).is_none(),
        });
    }

    pub fn revalidate_excerpts(&mut self) {
        let doc = self.git.reading.doc(&self.diffs);
        self.git.viewed.prune(|path, mark| match mark {
            Evidence::Patch(_) => true,
            Evidence::Excerpt(hash) => {
                doc.files().iter().find(|f| f.path() == path).is_none_or(|f| f.hunks.is_empty() || patch(f) == hash)
            }
        });
    }
}
