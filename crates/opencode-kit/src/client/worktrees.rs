//! Without a local provider, requests with only a base branch or no branch use the server API.
//! Named requests require a local provider that implements [`LocalWorktrees::create_named`].
//! The default implementation returns an unsupported-operation error.
use super::{Server, encode_component, message_id};
use std::time::Duration;
use crate::{model, wire_error::WireError};
use std::sync::OnceLock;

/// Old outbox rows and remote starts store just the base branch string.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(untagged)]
pub enum Branch {
    Base(String),
    Local(Box<LocalBranch>),
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum LocalBranch {
    Checkout(String),
    Create { base: Option<String>, name: String },
}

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
    fn create_named(
        &self,
        _server: &Server,
        _operation: &str,
        _project: &str,
        _from: &str,
        _target: &LocalBranch,
    ) -> Result<String, WireError> {
        Err(unsupported())
    }
    /// A local provider can offer its own checkout bases instead of server branches.
    fn bases(&self, _root: &str, _search: &str) -> Option<Result<Vec<String>, WireError>> {
        None
    }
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

fn unsupported() -> WireError {
    WireError::new(
        "LOCAL",
        "worktree",
        crate::wire_error::WireKind::Other(
            "Named branches require a local worktree provider".into(),
        ),
    )
}

impl Server {
    /// `worktree.create`: a new worktree of `project` from the checkout `from`, on `branch` or
    /// the checkout's current one; returns its directory. The server runs the project's setup
    /// script before it answers (often a dependency install), so this waits up to ten minutes.
    pub async fn create_worktree(&self, project: &str, from: &str, branch: Option<&str>) -> Result<String, WireError> {
        self.create_worktree_for(&message_id(), project, from, branch).await
    }

    /// Replays one logical worktree creation after a transport interruption.
    pub async fn create_worktree_for(&self, operation: &str, project: &str, from: &str, branch: Option<&str>) -> Result<String, WireError> {
        if let Some(local) = self.local_worktrees() {
            return local.create(self, operation, project, from, branch);
        }
        let mut body = serde_json::json!({ "projectID": project, "from": from });
        if let Some(b) = branch {
            body["branch"] = b.into();
        }
        let v = self.write_within("POST", "/api/worktree", Some(body), Duration::from_secs(600)).await?;
        v.get("data").unwrap_or(&v)["directory"].as_str().map(str::to_owned).ok_or_else(|| WireError::new("POST", "/api/worktree", crate::wire_error::WireKind::Shape("no directory in the reply".into())))
    }


    pub async fn create_for_branch(
        &self,
        operation: &str,
        project: &str,
        from: &str,
        branch: Option<&Branch>,
    ) -> Result<String, WireError> {
        match branch {
            Some(Branch::Local(target)) => self
                .local_worktrees()
                .ok_or_else(unsupported)?
                .create_named(self, operation, project, from, target),
            Some(Branch::Base(base)) => {
                self.create_worktree_for(operation, project, from, Some(base)).await
            }
            None => self.create_worktree_for(operation, project, from, None).await,
        }
    }

    pub fn local_worktrees(&self) -> Option<&'static dyn LocalWorktrees> {
        LOCAL.get().copied().filter(|_| self.is_local())
    }

    pub async fn worktree_inventory(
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
        let remote = || async {
            if refresh {
                self.write(
                    "POST",
                    "/api/worktree/refresh",
                    Some(serde_json::json!({ "projectID": project })),
                ).await?;
            }
            let v = self.get(&format!(
                "/api/worktree?projectID={}",
                encode_component(project)
            )).await?;
            Ok(Inventory {
                directories: model::parse_worktrees(&v, root),
                managed: model::parse_managed_worktrees(&v, root),
            })
        };
        let Some(local) = local else { return remote().await };
        match (local, remote().await) {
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
