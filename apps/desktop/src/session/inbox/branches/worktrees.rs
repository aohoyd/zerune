use super::{Branch, GitHead, branch_key, read_local_git_head};
use crate::{
    App,
    new_worktree::{NewWorktreeHost, WorktreeCheck},
};
use std::path::Path;

impl App {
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
