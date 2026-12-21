//! Linked Git worktree operations for plain Git and colocated jj checkouts.
use anyhow::{Context, Result, ensure};
use gix::{progress::Discard, worktree::stack::state::attributes::Source};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

pub struct Repository(gix::Repository);

pub enum Branch<'a> {
    New(&'a str),
    Existing(&'a str),
    Legacy(&'a str),
}

impl Repository {
    pub fn open(cwd: &Path) -> Result<Self> {
        let cwd = cwd.canonicalize()?;
        for dir in cwd.ancestors() {
            if dir.join(".git").try_exists()? {
                if dir.join(".jj").is_dir() {
                    ensure!(
                        crate::inspect(dir)?.is_some(),
                        "unsupported non-colocated jj checkout"
                    );
                }
                let options = gix::open::Options::default()
                    .filter_config_section(|_| false)
                    .config_overrides([
                        "status.showUntrackedFiles=all",
                        "gitoxide.committer.nameFallback=Rune",
                        "gitoxide.committer.emailFallback=rune@localhost",
                    ]);
                return Ok(Self(gix::open_opts(dir, options)?));
            }
            ensure!(
                !dir.join(".jj").is_dir(),
                "unsupported non-colocated jj checkout"
            );
        }
        anyhow::bail!("no Git checkout at {}", cwd.display())
    }

    pub fn common_dir(&self) -> Result<PathBuf> {
        Ok(self.0.common_dir().canonicalize()?)
    }

    pub fn git_dir(&self) -> Result<PathBuf> {
        Ok(self.0.git_dir().canonicalize()?)
    }

    pub fn resolve(&self, base: Option<&str>) -> Result<String> {
        let id = self.0.rev_parse_single(base.unwrap_or("HEAD"))?;
        Ok(id.object()?.peel_to_commit()?.id.to_string())
    }

    pub fn directories(&self) -> Result<Vec<PathBuf>> {
        self.0
            .worktrees()?
            .into_iter()
            .map(|w| {
                let path = w.base()?;
                Ok(canonical_parent(&path).unwrap_or(path))
            })
            .collect()
    }

    pub fn local_tip(&self, branch: &str) -> Result<Option<String>> {
        ensure!(
            !branch.is_empty() && !branch.starts_with('-') && branch != "HEAD",
            "Invalid Git branch name"
        );
        let reference = format!("refs/heads/{branch}");
        let Some(found) = self.0.try_find_reference(reference.as_str())? else {
            return Ok(None);
        };
        ensure!(
            found.name().as_bstr() == reference.as_bytes(),
            "Expected an exact local branch"
        );
        Ok(Some(
            found
                .try_id()
                .context("Expected a direct local branch")?
                .to_string(),
        ))
    }

    /// Find a unique checkout by its attached local ref, never by folder name
    /// or commit (multiple branches and detached worktrees can share a tip).
    pub fn branch_checkout(&self, branch: &str) -> Result<Option<(PathBuf, bool)>> {
        let tip = self.local_tip(branch)?
            .with_context(|| format!("Local branch {branch} is unavailable"))?;
        let reference = format!("refs/heads/{branch}");
        let mut found = None;
        for candidate in self.0.worktrees_including_main()? {
            let candidate = candidate?;
            if candidate.is_bare() || candidate.head_name()?.is_none_or(|name|
                name.as_bstr() != reference.as_bytes())
            {
                continue;
            }
            ensure!(found.is_none(), "Branch {branch} has multiple checkouts. Select one manually.");
            let path = candidate.workdir().context("missing checkout path")?;
            let directory = canonical_parent(path)?;
            ensure!(directory.symlink_metadata()?.is_dir(), "Checkout for {branch} was replaced");
            let private = candidate.git_dir().canonicalize()?;
            if private != self.common_dir()? {
                self.verify(&directory)?;
            }
            // Reopen from the checkout so a stale registration cannot redirect a chat.
            let actual = Self::open(&directory)?;
            ensure!(
                actual.0.git_dir().canonicalize()? == private
                    && actual.common_dir()? == self.common_dir()?
                    && actual.0.workdir().context("missing checkout")?.canonicalize()? == directory,
                "Checkout for {branch} no longer matches its registration"
            );
            let dirty = working_changes(&actual.0)?;
            ensure!(
                actual.0.head_name()?.is_some_and(|name| name.as_bstr() == reference.as_bytes())
                    && actual.0.head_id()?.detach() == gix::ObjectId::from_hex(tip.as_bytes())?,
                "Branch {branch} changed during checkout inspection"
            );
            found = Some((directory, dirty));
        }
        Ok(found)
    }

    pub fn create(&self, directory: &Path, branch: &str, commit: &str, resume: bool) -> Result<()> {
        self.checkout(directory, Branch::Legacy(branch), commit, resume)
    }

    pub fn checkout(
        &self,
        directory: &Path,
        target: Branch<'_>,
        commit: &str,
        resume: bool,
    ) -> Result<()> {
        let branch = match target {
            Branch::New(name) | Branch::Existing(name) | Branch::Legacy(name) => name,
        };
        let reference = format!("refs/heads/{branch}");
        let id = gix::ObjectId::from_hex(commit.as_bytes())?;
        let tree = self.0.find_commit(id)?.tree_id()?.detach();
        let index = self.0.index_from_tree(&tree)?;
        check_attributes(&self.0, &index, Source::IdMapping)?;
        if resume && self.directories()?.iter().any(|dir| dir == directory) {
            ensure!(
                self.pristine(directory, branch, commit)?,
                "interrupted checkout contains changes at {}",
                directory.display()
            );
            return Ok(());
        }
        ensure!(
            canonical_parent(directory)? == directory,
            "worktree destination parent changed"
        );
        match directory.symlink_metadata() {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
            Ok(_) => anyhow::bail!("reserved worktree destination already exists"),
        }
        let created = if matches!(target, Branch::Existing(_)) {
            let found = self.0.find_reference(reference.as_str())?;
            ensure!(
                found.name().as_bstr() == reference.as_bytes()
                    && found.try_id().is_some_and(|tip| tip.detach() == id),
                "Branch {branch} changed before checkout"
            );
            found
        } else if resume && let Some(existing) = self.0.try_find_reference(reference.as_str())? {
            // Only legacy, operation-generated refs can be identified without a registration.
            ensure!(
                matches!(target, Branch::Legacy(_)),
                "Branch {branch} already exists after interrupted checkout. Inspect it before selecting it as the source."
            );
            ensure!(
                existing
                    .try_id()
                    .is_some_and(|actual| actual.detach() == id),
                "reserved branch moved"
            );
            existing
        } else {
            self.0.reference(
                reference.as_str(),
                id,
                gix::refs::transaction::PreviousValue::MustNotExist,
                "Rune: create worktree",
            )?
        };
        let head = gix::worktree::add::Head::Attached(created.name().to_owned());
        match self
            .0
            .add_worktree(directory, head, Discard, &AtomicBool::new(false))
        {
            Ok((_, outcome)) => ensure!(
                outcome.errors.is_empty()
                    && outcome.collisions.is_empty()
                    && outcome.delayed_paths_unprocessed.is_empty()
                    && outcome.delayed_paths_unknown.is_empty(),
                "incomplete checkout retained at {}",
                directory.display()
            ),
            Err(error) => {
                if !matches!(target, Branch::Existing(_))
                    && !resume
                    && !self.directories()?.iter().any(|dir| dir == directory)
                {
                    created.delete()?;
                }
                return Err(error.into());
            }
        }
        Ok(())
    }

    fn target(&self, directory: &Path) -> Result<gix::worktree::remove::Target<'_>> {
        ensure!(
            directory.is_absolute(),
            "expected an absolute worktree path"
        );
        let target = self.0.prepare_remove_worktree(directory)?;
        ensure!(
            canonical_parent(target.base())? == directory
                && canonical_parent(directory)? == directory,
            "worktree registration does not match the requested directory"
        );
        let registered = target.repository()?;
        let private = registered.git_dir().canonicalize()?;
        let common = self.common_dir()?;
        let registration_file = private.join("gitdir");
        ensure!(
            private.parent() == Some(common.join("worktrees").as_path())
                && registration_file.symlink_metadata()?.is_file(),
            "invalid linked worktree registration"
        );
        let back = gix::discover::path::from_plain_file_relative_to_file(&registration_file)
            .context("missing linked worktree back-pointer")??;
        ensure!(
            back.file_name() == Some(std::ffi::OsStr::new(".git"))
                && canonical_parent(
                    back.parent()
                        .context("missing worktree registration parent")?
                )? == directory,
            "linked worktree back-pointer changed"
        );
        match directory.symlink_metadata() {
            Ok(meta) => {
                ensure!(
                    meta.is_dir() && directory.canonicalize()? == directory,
                    "worktree directory was replaced or redirected"
                );
                ensure!(
                    directory
                        .join(".git")
                        .symlink_metadata()
                        .context("missing linked worktree Git file")?
                        .is_file(),
                    "linked worktree Git file is missing or was replaced"
                );
                // Opening the private admin directory alone doesn't establish that the checkout
                // still links back to it. Independently open its on-disk .git and compare both ends.
                let actual = gix::open(directory)?;
                ensure!(
                    actual.common_dir().canonicalize()? == common
                        && actual.git_dir().canonicalize()? == private
                        && actual
                            .workdir()
                            .context("missing linked worktree")?
                            .canonicalize()?
                            == directory,
                    "directory does not own its registered linked worktree"
                );
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        Ok(target)
    }

    pub fn verify(&self, directory: &Path) -> Result<()> {
        ensure!(directory.is_dir(), "worktree directory is missing");
        self.target(directory)?;
        Ok(())
    }

    pub(crate) fn locked(&self, directory: &Path) -> Result<bool> {
        let checkout = self.target(directory)?.repository()?;
        Ok(checkout.worktree().context("missing linked worktree")?.is_locked())
    }

    pub fn pristine(&self, directory: &Path, branch: &str, commit: &str) -> Result<bool> {
        ensure!(directory.is_dir(), "worktree directory is missing");
        let checkout = self.target(directory)?.repository()?;
        let index = checkout.index()?;
        check_attributes(&checkout, &index, Source::WorktreeThenIdMapping)?;
        if has_unchecked_entries(&index)
            || checkout
                .head_name()?
                .is_none_or(|name| name.as_bstr() != format!("refs/heads/{branch}").as_bytes())
            || checkout.head_id()?.detach() != gix::ObjectId::from_hex(commit.as_bytes())?
            || !checkout.git_dir().join("index").is_file()
        {
            return Ok(false);
        }
        let mut files = checkout
            .status(Discard)?
            .untracked_files(gix::status::UntrackedFiles::Files)
            .dirwalk_options(|o| o.emit_ignored(Some(gix::dir::walk::EmissionMode::Matching)))
            .into_iter(Vec::new())?;
        Ok(files.next().transpose()?.is_none())
    }

    pub fn inspect(&self, directory: &Path, base: Option<&str>) -> Result<(bool, bool)> {
        let checkout = self.target(directory)?.repository()?;
        let worktree = checkout.worktree().context("missing linked worktree")?;
        let locked = worktree.is_locked();
        if working_changes(&checkout)? {
            return Ok((true, locked));
        }
        let head = checkout.head_id()?.detach();
        let reference = match base {
            Some(commit) => gix::ObjectId::from_hex(commit.as_bytes())?,
            None => self.0.main_repo()?.head_id()?.detach(),
        };
        // Include committed changes specific to the worktree in the delete preflight.
        let main = self.0.main_repo()?.head_id()?.detach();
        let unique = head != reference
            && self
                .0
                .merge_base(main, head)?
                .is_none_or(|id| id.detach() != head);
        Ok((unique, locked))
    }

    pub fn remove(&self, directory: &Path, force: bool) -> Result<()> {
        use gix::worktree::remove::Force;
        Ok(self.target(directory)?.remove(
            if force {
                Force::DiscardChanges
            } else {
                Force::Never
            },
            Discard,
        )?)
    }
}

// Unlike deletion preflight, selecting a checkout does not treat local commits
// as unsaved edits. Ignored build output is also safe to leave in place.
fn working_changes(checkout: &gix::Repository) -> Result<bool> {
    let index = checkout.index()?;
    if has_unchecked_entries(&index) {
        return Ok(true);
    }
    check_attributes(checkout, &index, Source::WorktreeThenIdMapping)?;
    Ok(checkout
        .status(Discard)?
        .untracked_files(gix::status::UntrackedFiles::Files)
        .into_iter(Vec::new())?
        .next()
        .transpose()?
        .is_some())
}

// Git status skips these tracked paths, so an empty result cannot establish cleanliness.
fn has_unchecked_entries(index: &gix::index::State) -> bool {
    use gix::index::entry::Flags;
    index.entries().iter().any(|entry| {
        entry
            .flags
            .intersects(Flags::ASSUME_VALID | Flags::SKIP_WORKTREE)
    })
}

// Resolve aliases and relative registrations while keeping the final component unfollowed.
fn canonical_parent(path: &Path) -> Result<PathBuf> {
    Ok(path
        .parent()
        .context("missing worktree parent")?
        .canonicalize()?
        .join(path.file_name().context("missing worktree name")?))
}

// External clean/smudge/process drivers cannot run in the native-only backend. Read the
// normal attributes (including info and global rules) before applying our restricted config.
fn check_attributes(
    repo: &gix::Repository,
    index: &gix::index::State,
    source: Source,
) -> Result<()> {
    let attributes_repo = gix::open(repo.git_dir())?;
    let mut attrs = attributes_repo.attributes_only(index, source)?;
    let mut outcome = attrs.selected_attribute_matches(["filter"]);
    for entry in index.entries() {
        let path = entry.path(index);
        if attrs
            .at_entry(path, Some(entry.mode))?
            .matching_attributes(&mut outcome)
            && let Some(matched) = outcome.iter_selected().next()
            && let gix::attrs::StateRef::Value(driver) = matched.assignment.state
        {
            anyhow::bail!(
                "{} requires external Git filter {} which native checkout does not support",
                path,
                driver.as_bstr()
            );
        }
    }
    Ok(())
}
