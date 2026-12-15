use super::Store;
use anyhow::{Context, Result, ensure};
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::path::PathBuf;

#[derive(Debug, Serialize, Deserialize)]
pub(crate) enum Phase {
    Allocated,
    CheckingOut,
    CheckedOut,
    RunningSetup,
    Ready,
    Failed(String),
    Removed,
}

pub(crate) enum Event {
    BeginCheckout,
    Created,
    BeginSetup,
    Finish,
    Fail(String),
}

impl Phase {
    fn step(&self, event: Event) -> Result<Self> {
        Ok(match (self, event) {
            (Self::Allocated, Event::BeginCheckout) => Self::CheckingOut,
            (Self::CheckingOut, Event::Created) => Self::CheckedOut,
            (Self::CheckedOut, Event::BeginSetup) => Self::RunningSetup,
            (Self::CheckedOut | Self::RunningSetup, Event::Finish) => Self::Ready,
            (_, Event::Fail(message)) => Self::Failed(message),
            _ => anyhow::bail!("unexpected worktree transition"),
        })
    }
}

pub(crate) struct Entry {
    pub key: String,
    pub directory: PathBuf,
    pub commit: String,
    pub phase: Phase,
    pub startup: Option<String>,
}

pub(super) fn upgrade(db: &rusqlite::Connection) -> Result<()> {
    if !db.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('worktrees') WHERE name='target')",
        [],
        |r| r.get::<_, bool>(0),
    )? {
        db.execute_batch("ALTER TABLE worktrees ADD COLUMN target TEXT")?;
    }
    Ok(())
}

impl Store {
    pub(crate) fn worktree(
        &self,
        operation: &str,
        repo: &Path,
        source: &Path,
        base: Option<&str>,
        target: Option<&str>,
    ) -> Result<Option<Entry>> {
        let row = self.0.query_row(
            "SELECT repo,source,base,key,directory,commit_id,phase,startup,target FROM worktrees WHERE operation=?",
            [operation], |r| Ok((r.get::<_,String>(0)?, r.get::<_,String>(1)?, r.get::<_,Option<String>>(2)?,
                r.get(3)?, r.get::<_,String>(4)?, r.get(5)?, r.get::<_,String>(6)?,r.get(7)?,r.get::<_,Option<String>>(8)?))).optional()?;
        row.map(
            |(owner, cwd, revision, key, directory, commit, state, startup, selection)| {
                ensure!(
                    Path::new(&owner) == repo
                        && Path::new(&cwd) == source
                        && revision.as_deref() == base
                        && selection.as_deref() == target,
                    "worktree request ID already belongs to a different request"
                );
                Ok(Entry {
                    key,
                    directory: directory.into(),
                    commit,
                    phase: serde_json::from_str(&state)?,
                    startup,
                })
            },
        )
        .transpose()
    }

    /// False if a different operation already reserved this path, including a tombstone.
    pub(crate) fn reserve_worktree(
        &self,
        operation: &str,
        repo: &Path,
        source: &Path,
        base: Option<&str>,
        target: Option<&str>,
        entry: &Entry,
    ) -> Result<bool> {
        Ok(self.0.execute("INSERT INTO worktrees(operation,repo,source,base,key,directory,commit_id,phase,startup,target) VALUES(?,?,?,?,?,?,?,?,?,?) ON CONFLICT(directory) DO NOTHING",
            params![operation, unicode(repo)?, unicode(source)?, base, entry.key, unicode(&entry.directory)?, entry.commit, serde_json::to_string(&entry.phase)?,entry.startup,target])? == 1)
    }

    pub(crate) fn advance_worktree(
        &self,
        operation: &str,
        entry: &mut Entry,
        event: Event,
    ) -> Result<()> {
        let previous = serde_json::to_string(&entry.phase)?;
        let next = entry.phase.step(event)?;
        let pending_setup = match next {
            Phase::Allocated | Phase::CheckingOut | Phase::CheckedOut => entry.startup.as_deref(),
            _ => None,
        };
        ensure!(
            self.0.execute(
                "UPDATE worktrees SET phase=?, startup=? WHERE operation=? AND phase=?",
                params![
                    serde_json::to_string(&next)?,
                    pending_setup,
                    operation,
                    previous
                ]
            )? == 1,
            "worktree operation changed"
        );
        entry.phase = next;
        Ok(())
    }

    pub(crate) fn worktree_owner(
        &self,
        repo: &Path,
        dir: &Path,
    ) -> Result<Option<(String, String)>> {
        Ok(self.0.query_row("SELECT operation,commit_id FROM worktrees WHERE repo=? AND directory=? AND phase!=?",
            params![unicode(repo)?, unicode(dir)?, serde_json::to_string(&Phase::Removed)?],
            |r| Ok((r.get(0)?,r.get(1)?))).optional()?)
    }

    pub(crate) fn removed_worktree(&self, operation: &str) -> Result<()> {
        self.0.execute(
            "UPDATE worktrees SET phase=?,startup=NULL WHERE operation=?",
            params![serde_json::to_string(&Phase::Removed)?, operation],
        )?;
        Ok(())
    }

    pub(crate) fn was_removed(&self, repo: &Path, dir: &Path) -> Result<bool> {
        Ok(self.0.query_row(
            "SELECT EXISTS(SELECT 1 FROM worktrees WHERE repo=? AND directory=? AND phase=?)",
            params![
                unicode(repo)?,
                unicode(dir)?,
                serde_json::to_string(&Phase::Removed)?
            ],
            |r| r.get(0),
        )?)
    }

    pub(crate) fn known_worktree_path(&self, dir: &Path) -> Result<bool> {
        Ok(self.0.query_row(
            "SELECT EXISTS(SELECT 1 FROM worktrees WHERE directory=?)",
            [unicode(dir)?],
            |r| r.get(0),
        )?)
    }

    pub(crate) fn session_used_directory(&self, dir: &Path) -> Result<bool> {
        Ok(self.0.query_row(
            "SELECT EXISTS(SELECT 1 FROM sessions WHERE cwd=?1 AND harness IN ('codex','claude-code')) AND NOT EXISTS(SELECT 1 FROM worktrees WHERE directory=?1)",
            [unicode(dir)?],
            |r| r.get(0),
        )?)
    }
}

fn unicode(path: &Path) -> Result<&str> {
    path.to_str().context("worktree paths must be Unicode")
}
