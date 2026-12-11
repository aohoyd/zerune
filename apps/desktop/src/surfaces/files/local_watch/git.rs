//! Linked worktrees keep HEAD and the index outside the directory watched for source edits.
use notify::{RecursiveMode, Watcher};
use std::path::{Path, PathBuf};

pub(super) struct Metadata {
    pub worktree: PathBuf,
    private: PathBuf,
    common: PathBuf,
}

impl Metadata {
    pub fn discover(root: &Path) -> Option<Self> {
        let worktree = checkout_root(root)?;
        let marker = worktree.join(".git");
        let private = if marker.is_dir() {
            marker.canonicalize().ok()?
        } else {
            let text = std::fs::read_to_string(&marker).ok()?;
            marker
                .parent()?
                .join(text.strip_prefix("gitdir: ")?.trim_end())
                .canonicalize()
                .ok()?
        };
        let common = std::fs::read_to_string(private.join("commondir"))
            .ok()
            .and_then(|p| private.join(p.trim_end()).canonicalize().ok())
            .unwrap_or_else(|| private.clone());
        Some(Self {
            worktree,
            private,
            common,
        })
    }

    pub fn register(&self, watch: &mut impl Watcher, root: &Path) -> notify::Result<()> {
        if root != self.worktree {
            watch.watch(&self.worktree, RecursiveMode::Recursive)?;
        }
        let root = &self.worktree;
        // The existing recursive source watch already covers the primary checkout's .git.
        if !self.private.starts_with(root) {
            watch.watch(&self.private, RecursiveMode::NonRecursive)?;
        }
        if !self.common.starts_with(root) {
            if self.private != self.common {
                watch.watch(&self.common, RecursiveMode::NonRecursive)?;
            }
            for tree in ["refs", "reftable"] {
                let dir = self.common.join(tree);
                if dir.is_dir() {
                    watch.watch(&dir, RecursiveMode::Recursive)?;
                }
            }
        }
        Ok(())
    }

    pub fn is_index(&self, path: &Path) -> bool {
        path.strip_prefix(&self.private).is_ok_and(|rel| rel == Path::new("index"))
    }

    pub fn includes(&self, path: &Path) -> bool {
        if path.extension().is_some_and(|ext| ext == "lock") {
            return false;
        }
        path.strip_prefix(&self.private)
            .is_ok_and(|rel| rel == Path::new("index") || rel == Path::new("HEAD"))
            || path.strip_prefix(&self.common).is_ok_and(|rel| {
                rel == Path::new("packed-refs")
                    || rel == Path::new("config")
                    || rel.starts_with("refs")
                    || rel.starts_with("reftable")
            })
    }
}

/// Git links and normal repositories both expose a .git marker at the worktree root.
pub fn checkout_root(directory: &std::path::Path) -> Option<std::path::PathBuf> {
    let directory = directory.canonicalize().ok()?;
    directory
        .ancestors()
        .find(|p| p.join(".git").exists())
        .map(std::path::Path::to_owned)
}
