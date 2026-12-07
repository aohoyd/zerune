use notify::RecursiveMode;
use rune_vcs::Inspection;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

#[derive(Clone, Default, PartialEq)]
pub(super) struct Paths {
    exact: BTreeSet<PathBuf>,
    trees: BTreeSet<PathBuf>,
    // Include existence in the install key so a newly created refs directory gains a watch.
    watches: BTreeMap<PathBuf, bool>,
}

impl Paths {
    pub fn new(root: &Path, inspection: Option<&Inspection>) -> Self {
        let mut result = Self::default();
        for path in [root.to_owned(), root.join(".git"), root.join(".jj")] {
            result.exact.insert(path);
        }
        if let Some(i) = inspection {
            for dir in [&i.git_dir, &i.common_dir] {
                for file in [
                    "HEAD",
                    "packed-refs",
                    "config",
                    "config.worktree",
                    "commondir",
                    "gitdir",
                ] {
                    result.exact.insert(dir.join(file));
                }
                for tree in ["refs", "reftable"] {
                    result.trees.insert(dir.join(tree));
                }
            }
            if let Some(repo) = &i.jj_repo {
                result.trees.insert(repo.join("op_heads"));
                result.trees.insert(root.join(".jj/working_copy"));
            }
        }
        for path in result.exact.iter().chain(result.trees.iter()) {
            if let Some(dir) = path
                .parent()
                .and_then(|p| p.ancestors().find(|p| p.is_dir()))
            {
                result.watches.entry(dir.to_owned()).or_insert(false);
            }
        }
        for tree in result.trees.iter().filter(|p| p.is_dir()) {
            result.watches.insert(tree.clone(), true);
        }
        result
    }

    pub fn registrations(&self) -> impl Iterator<Item = (PathBuf, RecursiveMode)> + '_ {
        self.watches
            .iter()
            .filter(|(p, _)| {
                !p.ancestors()
                    .skip(1)
                    .any(|p| self.watches.get(p) == Some(&true))
            })
            .map(|(p, recursive)| {
                (
                    p.clone(),
                    if *recursive {
                        RecursiveMode::Recursive
                    } else {
                        RecursiveMode::NonRecursive
                    },
                )
            })
    }

    pub fn relevant(&self, path: &Path) -> bool {
        self.exact.iter().any(|p| p == path || p.starts_with(path))
            || self
                .trees
                .iter()
                .any(|p| path.starts_with(p) || p.starts_with(path))
    }
}
