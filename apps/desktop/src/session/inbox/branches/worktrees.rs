use super::{Branch, GitHead, branch_key, read_local_git_head};
use crate::{
    App,
    new_worktree::{NewWorktreeHost, WorktreeCheck},
};
use std::path::Path;

impl super::Branches {
    pub(crate) fn update_checkout_head(&mut self, server: &opencode_kit::servers::ServerKey, dir: &str, branch: Option<String>, detached: bool, local: bool) {
        if !local || dir.is_empty() || self.is_jj(server, dir)
            || matches!(self.entry_ref(server, dir), Some(Branch::Ok(_)))
        {
            self.updated_vcs(server, dir, branch, detached);
            return;
        }
        let key = branch_key(server, dir);
        // A server event can precede the first draft or race a worker already reading this path.
        if !matches!(self.entry_ref(server, dir), Some(Branch::LocalReading
            | Branch::LocalRefreshing(_) | Branch::Loading { .. } | Branch::CheckingJj(_)))
            && !self.local_observed.iter().any(|(queued, _)| queued == &key)
        {
            self.local_observed.push((key.clone(), dir.to_owned()));
        }
        self.set_entry(key.0, key.1, Branch::CheckingJj(GitHead::from_vcs(branch, detached)));
        self.version = self.version.wrapping_add(1);
    }
}

impl App {
    // packages/desktop/features/workspace-tools/src/new_worktree/mod.rs falls back to the
    // draft folder for non-Git projects. An unresolved local jj root isn't a plain folder.
    pub(crate) fn wait_for_worktree_checkout(&mut self) -> bool {
        let Some(id) = self.draft_id() else { return false };
        if !self.new_worktree().has_draft(id)
            || !self.live_server_ref().is_some_and(|s| s.local_worktrees().is_some())
        {
            return false;
        }
        let source = crate::new_worktree::source_dir(self);
        let server = crate::servers::runtime::active(self);
        if source.is_empty() || matches!(self.sidebar_inbox.branches.entry_ref(server, source),
            Some(Branch::Ok(_) | Branch::LocalRefreshing(_)))
        {
            return false;
        }
        self.enqueue_branch_dir(source.to_owned());
        crate::status_toast::say(self, "Checking the project folder", "Send again once the checkout is ready.");
        true
    }

    pub(crate) fn verify_worktree_branch(&self, check: WorktreeCheck) {
        let server = crate::servers::runtime::active(self).clone();
        self.job_async(move |_| async move {
            // A removed linked worktree may still be a folder inside a different checkout.
            let head = read_local_git_head(std::iter::once(Path::new(check.directory())));
            Box::new(move |s: &mut App, tx: &mut rune::Tx| {
                if crate::servers::runtime::active(s) != &server {
                    return;
                }
                let branch = match &head {
                    GitHead::Branch(branch) => Some(branch.as_str()),
                    _ => None,
                };
                check.finish(s, branch, tx);
            }) as crate::jobs::Apply
        });
    }

    pub(crate) fn observe_worktree_branches(&mut self, project: &str, directories: &[String]) {
        if !self.local_names() || !self.live_server_ref().is_some_and(|s| s.is_local()) {
            return;
        }
        let Some(root) = self.project(project) else {
            return;
        };
        let server = crate::servers::runtime::active(self).clone();
        // The inventory may arrive after the draft tab lost focus.
        if !rune::Tracked::untracked(&self.tabs).iter().any(|tab| {
            tab.server == server
                && tab.is_draft()
                && self.new_worktree().has_local_draft(&tab.id)
                && (self
                    .project_at(&tab.directory)
                    .is_some_and(|p| p.id == project)
                    || directories
                        .iter()
                        .any(|dir| opencode_kit::path::same(dir, &tab.directory)))
        }) {
            return;
        }
        let root = root.directory.clone();
        let branches = &mut self.sidebar_inbox.branches;
        for dir in std::iter::once(&root).chain(directories) {
            let key = branch_key(&server, dir);
            let Some(slot) = branches.by_dir.get_mut(&key.0).and_then(|m| m.get_mut(key.1.as_ref())) else {
                branches.observe(&server, [dir.clone()]);
                continue;
            };
            *slot = match slot {
                Branch::Ok(old) => Branch::LocalRefreshing(old.clone()),
                Branch::Failed => Branch::Observed,
                _ => continue,
            };
            branches.local_observed.push((key, dir.clone()));
        }
    }
}

impl super::Branches {
    pub(crate) fn is_jj(&self, server: &opencode_kit::servers::ServerKey, dir: &str) -> bool {
        matches!(self.entry_ref(server, dir), Some(Branch::Ok(GitHead::Jj) | Branch::LocalRefreshing(GitHead::Jj)))
    }
}

// Resolve local worktree drafts on the worker without waiting for the server to boot a
// location. The same probe as passive rows checks jj before a colocated Git HEAD.
pub(super) async fn checkout_head(server: &opencode_kit::client::Server, dir: &str) -> Result<GitHead, ()> {
    if server.local_worktrees().is_some() {
        return Ok(read_local_git_head(Path::new(dir).ancestors()));
    }
    let path = format!("/api/vcs?location%5Bdirectory%5D={}", crate::switcher::encode(dir));
    let (branch, detached) = server.get_json_within_with(
        &path, opencode_kit::project::VCS_TIMEOUT, opencode_kit::project::parse_vcs_bytes,
    ).await.map_err(|_| ())?;
    Ok(match GitHead::from_vcs(branch, detached) {
        // Cold servers may answer before the VCS plugin registers.
        GitHead::None if server.is_local() => read_local_git_head(Path::new(dir).ancestors()),
        head => head,
    })
}
