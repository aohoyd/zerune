use crate::{DisplayIdentity, Inspection, ReviewSource, git, inspection};
use anyhow::{Context, Result};
use jj_lib::{
    backend::CommitId,
    config::StackedConfig,
    default_backend_factories::{default_backend_factories, default_working_copy_factories},
    object_id::ObjectId,
    ref_name::RefName,
    settings::UserSettings,
    view::View,
    workspace::{DefaultWorkspaceLoaderFactory, WorkspaceLoaderFactory},
};
use std::{collections::BTreeSet, path::Path};

pub(super) fn load(root: &Path) -> Result<jj_lib::workspace::Workspace> {
    let settings = UserSettings::from_config_and_home_dir(StackedConfig::with_defaults(), None)?;
    let loader = DefaultWorkspaceLoaderFactory.create(root)?;
    let workspace = loader.load(
        &settings,
        &default_backend_factories(),
        &default_working_copy_factories(),
    )?;
    Ok(workspace)
}

pub(super) fn inspect(root: &Path, git: &gix::Repository) -> Result<Option<Inspection>> {
    let workspace = load(root)?;
    let loader = workspace.repo_loader();
    let backing = jj_lib::git::get_git_repo(loader.store())?;
    if backing.common_dir().canonicalize()? != git.common_dir().canonicalize()? {
        return Ok(None);
    }
    futures::executor::block_on(async {
        // load_at_head() reconciles divergent operations by writing a merge operation.
        // Inspect one immutable view; during divergence use the workspace's recorded operation.
        let heads = loader.op_heads_store().get_op_heads().await?;
        let op = match heads.as_slice() {
            [head] => head,
            _ => workspace.working_copy().operation_id(),
        };
        let view = loader.load_operation(op).await?.view().await?;
        let id = view
            .get_wc_commit_id(workspace.workspace_name())
            .context("jj workspace has no working-copy commit")?;
        let commit = loader.store().get_commit_async(id).await?;
        let mut names = view.local_bookmarks_for_commit(id);
        let first = names.next();
        let unique =
            first.filter(|(_, target)| target.as_normal() == Some(id) && names.next().is_none());
        let bookmark = match first {
            Some(_) => unique.map(|(name, _)| name.as_str().to_owned()),
            None => nearest_ancestor_bookmark(loader.store(), &view, commit.parent_ids()).await,
        };
        let display = match bookmark {
            Some(name) => DisplayIdentity::Bookmark { name },
            None => DisplayIdentity::Change {
                id: commit.change_id().reverse_hex(),
            },
        };
        let mut review = unique.and_then(|(name, _)| published(git, &view, id, Some(name)));
        let mut observe_files = false;
        if review.is_none()
            && (first.is_none() || unique.is_some())
            && let [parent] = commit.parent_ids()
        {
            let parent_commit = loader.store().get_commit_async(parent).await?;
            if commit.tree_ids() == parent_commit.tree_ids()
                && let Some(source) = published(git, &view, parent, None)
            {
                observe_files = true;
                if clean_at_parent(git, parent) {
                    review = Some(source);
                }
            }
        }
        let mut result = inspection(root, git, display, review)?;
        result.jj_repo = Some(workspace.repo_path().to_owned());
        result.observe_files = observe_files;
        Ok(Some(result))
    })
}

// Rune's checkout label follows the tabLabel hook in packages/app/src/shell/titlebar/tab-strip.tsx.
async fn nearest_ancestor_bookmark(
    store: &std::sync::Arc<jj_lib::store::Store>,
    view: &View,
    parents: &[CommitId],
) -> Option<String> {
    const MAX_DISTANCE: usize = 5;
    let mut level: BTreeSet<_> = parents.iter().cloned().collect();
    let mut visited = level.clone();
    for distance in 1..=MAX_DISTANCE {
        {
            let mut names = view
                .local_bookmarks()
                .filter(|(_, target)| target.present_adds().any(|id| level.contains(id)));
            if let Some((name, target)) = names.next() {
                return (target.as_normal().is_some() && names.next().is_none())
                    .then(|| name.as_str().to_owned());
            }
        }
        if distance == MAX_DISTANCE {
            break;
        }
        let mut next = BTreeSet::new();
        for id in &level {
            let commit = store.get_commit_async(id).await.ok()?;
            for parent in commit.parent_ids() {
                if visited.insert(parent.clone()) {
                    next.insert(parent.clone());
                }
            }
        }
        if next.is_empty() {
            break;
        }
        level = next;
    }
    None
}

fn published(
    repo: &gix::Repository,
    view: &View,
    id: &CommitId,
    name: Option<&RefName>,
) -> Option<ReviewSource> {
    let mut candidates = view.all_remote_bookmarks().filter(|(symbol, remote)| {
        symbol.remote.as_str() != "git"
            && remote.target.as_normal() == Some(id)
            && name.is_none_or(|name| symbol.name == name)
    });
    let (symbol, _) = candidates.next()?;
    if candidates.next().is_some() {
        return None;
    }
    git::review_source(
        repo,
        symbol.remote.as_str(),
        symbol.name.as_str(),
        Some(id.hex()),
    )
}

fn clean_at_parent(repo: &gix::Repository, parent: &CommitId) -> bool {
    use gix::status::{Item, UntrackedFiles};
    // An ambiguous comparison must not attach the parent's review. Configured clean filters
    // can start arbitrary executables, and sparse/incomplete checkouts can hide changes.
    let Some(dir) = repo.workdir() else {
        return false;
    };
    let options = gix::open::Options::default()
        .filter_config_section(|_| false)
        .config_overrides(["status.showUntrackedFiles=all"]);
    let Ok(repo) = gix::open_opts(dir, options) else {
        return false;
    };
    if repo.config_snapshot().boolean("core.sparseCheckout") == Some(true)
        || repo
            .head_id()
            .ok()
            .is_none_or(|id| id.as_bytes() != parent.as_bytes())
    {
        return false;
    }
    use gix::index::entry::{Flags, Mode};
    let Ok(index) = repo.index() else {
        return false;
    };
    if index.entries().iter().any(|entry| {
        entry
            .flags
            .intersects(Flags::ASSUME_VALID | Flags::SKIP_WORKTREE)
            || matches!(entry.mode, Mode::DIR | Mode::COMMIT)
    }) {
        return false;
    }
    let Ok(status) = repo.status(gix::progress::Discard) else {
        return false;
    };
    let Ok(iter) = status
        .untracked_files(UntrackedFiles::Files)
        .into_iter(Vec::new())
    else {
        return false;
    };
    for item in iter {
        match item {
            Ok(Item::IndexWorktree(entry)) if entry.rela_path().starts_with(b".jj/") => {}
            _ => return false,
        }
    }
    true
}
