//! Optional native filesystem provider. Embedders without a provider use the server API.
use super::{Server, encode_component};
use crate::{model, wire_error::WireError};
use std::sync::OnceLock;

#[derive(Default)]
pub struct Inventory {
    pub directories: Vec<String>,
    pub managed: Vec<String>,
}

pub trait LocalWorktrees: Sync {
    fn create(
        &self,
        server: &Server,
        operation: &str,
        project: &str,
        from: &str,
        branch: Option<&str>,
    ) -> Result<String, WireError>;
    fn list(&self, root: &str, refresh: bool) -> Result<Inventory, WireError>;
    /// Returns None for a worktree managed by the server.
    fn inspect(&self, root: &str, directory: &str) -> Option<Result<bool, WireError>>;
    fn remove(
        &self,
        server: &Server,
        project: &str,
        directory: &str,
        force: bool,
    ) -> Option<Result<(), WireError>>;
}

static LOCAL: OnceLock<&'static dyn LocalWorktrees> = OnceLock::new();

pub fn install(provider: &'static dyn LocalWorktrees) {
    LOCAL.get_or_init(|| provider);
}

impl Server {
    pub fn local_worktrees(&self) -> Option<&'static dyn LocalWorktrees> {
        LOCAL.get().copied().filter(|_| self.is_local())
    }

    pub fn worktree_inventory(
        &self,
        project: &str,
        root: &str,
        refresh: bool,
    ) -> Result<Inventory, WireError> {
        let local = self
            .local_worktrees()
            .map(|provider| provider.list(root, refresh));
        // Older checkouts may use a server strategy. Its refresh is also responsible for
        // detecting externally removed legacy entries.
        let remote = || {
            if refresh {
                self.write(
                    "POST",
                    "/api/worktree/refresh",
                    Some(serde_json::json!({ "projectID": project })),
                )?;
            }
            let v = self.get(&format!(
                "/api/worktree?projectID={}",
                encode_component(project)
            ))?;
            Ok(Inventory {
                directories: model::parse_worktrees(&v, root),
                managed: model::parse_managed_worktrees(&v, root),
            })
        };
        let Some(local) = local else { return remote() };
        match (local, remote()) {
            (Ok(mut inventory), Ok(server)) => {
                for (out, paths) in [
                    (&mut inventory.directories, server.directories),
                    (&mut inventory.managed, server.managed),
                ] {
                    for path in paths {
                        if !out.iter().any(|d| crate::path::same(d, &path)) {
                            out.push(path);
                        }
                    }
                }
                Ok(inventory)
            }
            (Ok(inventory), Err(_)) | (Err(_), Ok(inventory)) => Ok(inventory),
            (Err(error), Err(_)) => Err(error),
        }
    }
}
