#![forbid(unsafe_code)]

//! Native checkout identity for Rune's local sessions.

mod git;
mod jj;

use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum DisplayIdentity {
    Branch { name: String },
    Detached { commit: String },
    Bookmark { name: String },
    Change { id: String },
}

impl DisplayIdentity {
    pub fn label(&self) -> &str {
        match self {
            Self::Branch { name } | Self::Bookmark { name } => name,
            Self::Detached { commit } => &commit[..commit.len().min(12)],
            Self::Change { id } => &id[..id.len().min(12)],
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ReviewSource {
    pub host: String,
    pub repository: String,
    pub branch: String,
    pub revision: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Checkout {
    pub root: PathBuf,
    pub display: DisplayIdentity,
    pub review: Option<ReviewSource>,
}

#[derive(Clone, Debug)]
pub struct Inspection {
    pub checkout: Checkout,
    pub git_dir: PathBuf,
    pub common_dir: PathBuf,
    pub jj_repo: Option<PathBuf>,
    /// An empty jj change may inherit its parent's review source. File edits can change this.
    pub observe_files: bool,
}

/// Inspect the closest checkout, stopping at an unsupported non-colocated jj workspace.
pub fn inspect(directory: &Path) -> Result<Option<Inspection>> {
    let path = directory.canonicalize()?;
    for root in path.ancestors() {
        let has_jj = root.join(".jj").is_dir();
        if !root.join(".git").try_exists()? {
            if has_jj {
                return Ok(None);
            }
            continue;
        }
        let repo = gix::open(root)?;
        if has_jj {
            return jj::inspect(root, &repo);
        }
        let (display, review) = git::identity(&repo)?;
        return Ok(Some(inspection(root, &repo, display, review)?));
    }
    Ok(None)
}

fn inspection(
    root: &Path,
    repo: &gix::Repository,
    display: DisplayIdentity,
    review: Option<ReviewSource>,
) -> Result<Inspection> {
    Ok(Inspection {
        checkout: Checkout {
            root: root.into(),
            display,
            review,
        },
        git_dir: repo.git_dir().canonicalize()?,
        common_dir: repo.common_dir().canonicalize()?,
        jj_repo: None,
        observe_files: false,
    })
}
pub mod worktree;
pub mod workspace;
