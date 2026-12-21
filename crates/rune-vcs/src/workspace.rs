//! Linked Jujutsu workspaces. Keep the Git worktree in sync only for a colocated source.
use anyhow::{Context, Result, ensure};
use futures::executor::block_on;
use jj_lib::{
    backend::{CommitId, Signature},
    config::{ConfigSource, StackedConfig},
    default_backend_factories::default_working_copy_factory,
    git::{self, GitSubprocessOptions},
    object_id::ObjectId,
    ref_name::{RefName, WorkspaceNameBuf},
    repo::Repo,
    rewrite::merge_commit_trees,
    workspace::Workspace,
};
use std::path::{Path, PathBuf};

pub struct Source {
    workspace: Workspace,
    common: PathBuf,
    colocated: bool,
}

enum Checkout {
    Standalone,
    Colocated,
    Locked,
    GitRegistration,
    Absent,
}

impl Source {
    pub fn discover(cwd: &Path) -> Result<Option<Self>> {
        let cwd = cwd.canonicalize()?;
        for root in cwd.ancestors() {
            let git = root.join(".git").try_exists()?;
            if root.join(".jj").is_dir() {
                let workspace = crate::jj::load(root)?;
                let common = git::get_git_repo(workspace.repo_loader().store())?
                    .common_dir()
                    .canonicalize()?;
                if git {
                    ensure!(
                        gix::open(root)?.common_dir().canonicalize()? == common,
                        "Git and jj use different repositories"
                    );
                }
                return Ok(Some(Self {
                    workspace,
                    common,
                    colocated: git,
                }));
            }
            if git {
                break;
            }
        }
        Ok(None)
    }

    pub fn common(&self) -> &Path {
        &self.common
    }

    fn view(&self) -> Result<jj_lib::view::View> {
        let loader = self.workspace.repo_loader();
        block_on(async {
            let heads = loader.op_heads_store().get_op_heads().await?;
            let id = match heads.as_slice() {
                [head] => head,
                _ => self.workspace.working_copy().operation_id(),
            };
            Ok(loader.load_operation(id).await?.view().await?)
        })
    }

    pub fn bookmarks(&self, search: &str) -> Result<Vec<String>> {
        let search = search.to_lowercase();
        Ok(self
            .view()?
            .local_bookmarks()
            .filter(|(name, target)| {
                target.as_normal().is_some() && name.as_str().to_lowercase().contains(&search)
            })
            .take(50)
            .map(|(name, _)| name.as_str().to_owned())
            .collect())
    }

    pub fn directories(&self) -> Result<Vec<PathBuf>> {
        let mut paths = if self.colocated {
            crate::worktree::Repository::open(self.workspace.workspace_root())?.directories()?
        } else {
            Vec::new()
        };
        let loader = self.workspace.repo_loader();
        for name in self.view()?.wc_commit_ids().keys() {
            if name != self.workspace.workspace_name()
                && let Some(path) = loader.workspace_store().get_workspace_path(name)?
                && path.is_dir()
                && !paths.contains(&path)
            {
                paths.push(path);
            }
        }
        Ok(paths)
    }

    /// Journal concrete parents so a retry can't follow a moving bookmark or working copy.
    pub fn resolve(&self, base: Option<&str>, workspace_name: &str) -> Result<String> {
        ensure!(!workspace_name.is_empty(), "Missing jj workspace name");
        block_on(async {
            let repo = self.workspace.load_at_head().await?;
            let view = repo.view();
            let name = WorkspaceNameBuf::from(workspace_name);
            ensure!(
                view.get_wc_commit_id(&name).is_none(),
                "jj workspace {} already exists",
                name.as_str()
            );
            let parents = match base {
                Some(base) => vec![
                    view.get_local_bookmark(RefName::new(base))
                        .as_normal()
                        .with_context(|| format!("Missing or conflicted jj bookmark {base}"))?
                        .clone(),
                ],
                None => {
                    let id = view
                        .get_wc_commit_id(self.workspace.workspace_name())
                        .context("Missing jj working copy")?;
                    repo.store()
                        .get_commit_async(id)
                        .await?
                        .parent_ids()
                        .to_vec()
                }
            };
            Ok(format!(
                "jj:{}:{workspace_name}",
                parents
                    .iter()
                    .map(ObjectId::hex)
                    .collect::<Vec<_>>()
                    .join(",")
            ))
        })
    }

    pub fn create(&self, path: &Path, revision: &str) -> Result<()> {
        let source = &self.workspace;
        let (parents_hex, workspace_name) = journal(path, revision)?;
        let name = WorkspaceNameBuf::from(workspace_name);
        ensure!(
            path.parent()
                .context("missing workspace parent")?
                .canonicalize()?
                .join(path.file_name().context("missing workspace folder")?)
                == path,
            "Workspace destination changed"
        );
        block_on(async {
            let repo = source.load_at_head().await?;
            ensure!(
                repo.view().get_wc_commit_id(&name).is_none(),
                "jj workspace {} already exists",
                name.as_str()
            );
            let mut parents = Vec::new();
            for hex in parents_hex.split(',') {
                let id = CommitId::try_from_hex(hex).context("Invalid jj parent")?;
                parents.push(repo.store().get_commit_async(&id).await?);
            }
            let tree = merge_commit_trees(repo.as_ref(), &parents).await?;
            let patterns = source.working_copy().sparse_patterns()?.to_vec();
            let signature = signature(source)?;
            std::fs::create_dir(path)?;
            if self.colocated {
                git::create_worktree(
                    repo.store(),
                    GitSubprocessOptions::from_settings(source.settings())?,
                    path,
                )?;
            }
            let (mut ws, repo) = Workspace::init_workspace_with_existing_repo(
                path,
                source.repo_path(),
                &repo,
                &*default_working_copy_factory(),
                name.clone(),
                Some(source.workspace_name()),
            )
            .await?;
            if self.colocated {
                use std::io::Write;
                std::fs::File::create_new(path.join(".jj/.gitignore"))?.write_all(b"*\n")?;
            }
            let mut locked = ws.start_working_copy_mutation().await?;
            locked.locked_wc().set_sparse_patterns(patterns).await?;
            let mut tx = repo.start_transaction();
            tx.set_workspace_name(source.workspace_name());
            let ids = parents.iter().map(|p| p.id().clone()).collect();
            let commit = tx
                .repo_mut()
                .new_commit(ids, tree)
                .set_author(signature.clone())
                .set_committer(signature)
                .write()
                .await?;
            tx.repo_mut().edit(name.clone(), &commit).await?;
            tx.repo_mut().rebase_descendants().await?;
            if self.colocated {
                git::reset_head(tx.repo_mut(), &name, path, (None, &commit)).await?;
            }
            let repo = tx
                .commit(format!(
                    "create working copy in workspace {}",
                    name.as_str()
                ))
                .await?;
            let stats = locked.locked_wc().check_out(&commit).await?;
            ensure!(
                stats.skipped_files == 0,
                "Incomplete jj workspace at {}",
                path.display()
            );
            locked.finish(repo.operation().id().clone()).await?;
            Ok(())
        })
    }

    /// Called only after explicit discard confirmation for an owned workspace.
    pub fn forget(&self, path: &Path, revision: &str) -> Result<()> {
        let name = WorkspaceNameBuf::from(name(path, revision)?);
        ensure!(
            name != self.workspace.workspace_name(),
            "Cannot remove the source workspace"
        );
        // Keep both jj ownership records until the checkout is gone. A retry can
        // then finish either registration step without touching another checkout.
        match self.checkout(path, revision)? {
            Checkout::Standalone => std::fs::remove_dir_all(path)?,
            Checkout::Colocated => {
                crate::worktree::Repository::open(self.workspace.workspace_root())?
                    .remove(path, true)?
            }
            Checkout::Locked => anyhow::bail!("Git worktree is locked"),
            Checkout::GitRegistration => {
                let git = crate::worktree::Repository::open(self.workspace.workspace_root())?;
                ensure!(!present(path)?, "Workspace was replaced");
                git.remove(path, true)?;
            }
            Checkout::Absent => {}
        }
        ensure!(!present(path)?, "Workspace directory still exists");
        block_on(async {
            let repo = self.workspace.load_at_head().await?;
            let store = repo.loader().workspace_store();
            let registered = store.get_workspace_path(&name)?;
            if repo.view().get_wc_commit_id(&name).is_some() {
                ensure!(
                    registered.as_deref() == Some(path),
                    "jj workspace registration changed"
                );
                let mut tx = repo.start_transaction();
                tx.repo_mut().remove_workspace(&name).await?;
                tx.repo_mut().rebase_descendants().await?;
                tx.commit(format!("forget workspace {}", name.as_str()))
                    .await?;
            }
            if let Some(owner) = store.get_workspace_path(&name)? {
                ensure!(owner == path, "jj workspace registration changed");
                store.forget(&[&name])?;
            }
            Ok(())
        })
    }

    pub fn inspect(&self, path: &Path, revision: &str) -> Result<bool> {
        Ok(matches!(self.checkout(path, revision)?, Checkout::Locked))
    }

    pub fn verify(&self, path: &Path, revision: &str) -> Result<()> {
        ensure!(present(path)?, "Missing jj workspace");
        self.checkout(path, revision)?;
        Ok(())
    }

    fn checkout(&self, path: &Path, revision: &str) -> Result<Checkout> {
        let name = WorkspaceNameBuf::from(name(path, revision)?);
        let owner = self
            .workspace
            .repo_loader()
            .workspace_store()
            .get_workspace_path(&name)?;
        if !present(path)? {
            ensure!(
                owner.as_deref().is_none_or(|p| p == path),
                "jj workspace registration changed"
            );
            if self.colocated && owner.is_some() {
                let git = crate::worktree::Repository::open(self.workspace.workspace_root())?;
                if git.directories()?.iter().any(|dir| dir == path) {
                    return Ok(if git.locked(path)? {
                        Checkout::Locked
                    } else {
                        Checkout::GitRegistration
                    });
                }
            }
            return Ok(Checkout::Absent);
        }
        ensure!(
            path.symlink_metadata()?.is_dir()
                && path.canonicalize()? == path
                && path.join(".jj").symlink_metadata()?.is_dir(),
            "Workspace was replaced"
        );
        let target = crate::jj::load(path)?;
        ensure!(
            target.workspace_name() == &name
                && target.repo_path() == self.workspace.repo_path()
                && owner.as_deref() == Some(path)
                && block_on(target.load_at_head())?
                    .view()
                    .get_wc_commit_id(&name)
                    .is_some(),
            "jj workspace registration changed"
        );
        if self.colocated {
            let git = crate::worktree::Repository::open(self.workspace.workspace_root())?;
            Ok(if git.locked(path)? {
                Checkout::Locked
            } else {
                Checkout::Colocated
            })
        } else {
            ensure!(
                !present(&path.join(".git"))?,
                "Workspace colocation changed"
            );
            Ok(Checkout::Standalone)
        }
    }
}

fn present(path: &Path) -> Result<bool> {
    match path.symlink_metadata() {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.into()),
    }
}

pub fn name<'a>(path: &'a Path, revision: &'a str) -> Result<&'a str> {
    Ok(journal(path, revision)?.1)
}

/// Older journal entries stored only the parents and used the folder as the name.
fn journal<'a>(path: &'a Path, revision: &'a str) -> Result<(&'a str, &'a str)> {
    let data = revision
        .strip_prefix("jj:")
        .context("Expected jj workspace")?;
    if let Some(fields) = data.split_once(':') {
        return Ok(fields);
    }
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .context("Invalid workspace name")?;
    Ok((data, name))
}

// Read only identity values. Never let a checkout choose a Git or signing executable.
fn signature(source: &Workspace) -> Result<Signature> {
    let mut config = StackedConfig::with_defaults();
    let home = std::env::home_dir();
    let user = std::env::var_os("JJ_CONFIG")
        .map(PathBuf::from)
        .or_else(|| {
            let home = home.as_ref()?;
            let legacy = home.join(".jjconfig.toml");
            if legacy.is_file() {
                return Some(legacy);
            }
            let base = std::env::var_os(if cfg!(windows) {
                "APPDATA"
            } else {
                "XDG_CONFIG_HOME"
            })
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".config"));
            Some(base.join("jj/config.toml"))
        });
    if let Some(path) = user {
        if path.is_dir() {
            config.load_dir(ConfigSource::User, path)?;
        } else if path.is_file() {
            config.load_file(ConfigSource::User, path)?;
        }
    }
    let repo = source.repo_path().join("config.toml");
    if repo.is_file() {
        config.load_file(ConfigSource::Repo, repo)?;
    }
    let mut signature = source.settings().signature();
    signature.name = std::env::var("JJ_USER").or_else(|_| config.get("user.name"))?;
    signature.email = std::env::var("JJ_EMAIL").or_else(|_| config.get("user.email"))?;
    Ok(signature)
}
