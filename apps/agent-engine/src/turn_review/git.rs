//! Only rev-parse and ls-files see the checkout. All writes and comparisons
//! run inside a separate repository without user configuration or attributes.
use crate::CancellationToken;
use anyhow::{Context, Result, ensure};
use std::fs;
use std::io::{PipeWriter, Read, Write, pipe};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::Instant;
use tempfile::TempDir;
use tokio::sync::{Semaphore, SemaphorePermit};

// Limit temporary data retained between boundary captures, even when many
// chats remain open at approval prompts.
static SCRATCH: Semaphore = Semaphore::const_new(4);

pub(crate) struct Git {
    dir: TempDir,
    alternate: PathBuf,
    _slot: SemaphorePermit<'static>,
}

fn command(cwd: &Path) -> Command {
    let mut cmd = Command::new("git");
    for (name, _) in std::env::vars_os() {
        if name
            .to_string_lossy()
            .to_ascii_uppercase()
            .starts_with("GIT_")
        {
            cmd.env_remove(name);
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    cmd.current_dir(cwd)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_NO_LAZY_FETCH", "1")
        .env("GIT_ALLOW_PROTOCOL", "")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_NO_REPLACE_OBJECTS", "1")
        .args([
            "--no-pager",
            "-c",
            "core.fsmonitor=false",
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "core.untrackedCache=false",
            "-c",
            "gc.auto=0",
            "-c",
            "maintenance.auto=false",
        ]);
    cmd
}

fn execute(
    mut cmd: Command,
    input: impl FnOnce(PipeWriter) -> Result<()> + Send,
    limit: usize,
    deadline: Instant,
    cancel: &CancellationToken,
) -> Result<Option<Vec<u8>>> {
    ensure!(
        Instant::now() < deadline && !cancel.is_cancelled(),
        "capture stopped"
    );
    // Keep fast-import's streaming writer and the bounded reader on blocking
    // threads. Drop the parent's copies of the child pipe ends immediately.
    let (read, stdin) = pipe()?;
    let (stdout, write) = pipe()?;
    cmd.stdin(read).stdout(write).stderr(Stdio::null());
    let mut child = tokio::process::Command::from(cmd)
        .kill_on_drop(true)
        .spawn()?;
    thread::scope(|scope| {
        let writer = scope.spawn(move || input(stdin));
        let reader = scope.spawn(move || -> Result<Vec<u8>> {
            let mut out = Vec::new();
            stdout.take(limit as u64 + 1).read_to_end(&mut out)?;
            ensure!(out.len() <= limit, "Git output exceeds capture limit");
            Ok(out)
        });
        // Capture and comparison run in spawn_blocking on the engine runtime.
        let status = tokio::runtime::Handle::current().block_on(async {
            let result = tokio::select! {
                status = child.wait() => status.map_err(anyhow::Error::from),
                _ = cancel.cancelled() => Err(anyhow::anyhow!("Git capture cancelled")),
                _ = tokio::time::sleep_until(deadline.into()) => Err(anyhow::anyhow!("Git timed out")),
            };
            if result.is_err() {
                let _ = child.start_kill();
                let _ = child.wait().await;
            }
            result
        })?;
        writer.join().ok().context("Git input failed")??;
        let output = reader.join().ok().context("Git output failed")??;
        Ok(status.success().then_some(output))
    })
}

pub(super) fn discover(cwd: &Path, deadline: Instant) -> Result<Option<String>> {
    let mut cmd = command(cwd);
    cmd.args([
        "rev-parse",
        "--path-format=absolute",
        "--show-toplevel",
        "--absolute-git-dir",
        "--git-common-dir",
        "--git-path",
        "objects",
        "--git-path",
        "index",
        "--show-object-format",
    ]);
    execute(
        cmd,
        |_| Ok(()),
        64 * 1024,
        deadline,
        &CancellationToken::new(),
    )?
    .map(String::from_utf8)
    .transpose()
    .context("unsupported Git repository path")
}

impl Git {
    pub(super) fn new(dir: TempDir, objects: &Path, format: &str) -> Result<Self> {
        let slot = SCRATCH.try_acquire()?;
        let alternate = objects.canonicalize()?;
        ensure!(
            !alternate
                .as_os_str()
                .as_encoded_bytes()
                .contains(&if cfg!(windows) { b';' } else { b':' }),
            "unsupported Git alternate path"
        );
        let config = match format {
            "sha1" => "[core]\n bare = true\n",
            "sha256" => {
                "[core]\n bare = true\n repositoryformatversion = 1\n[extensions]\n objectFormat = sha256\n"
            }
            _ => anyhow::bail!("unsupported Git object format"),
        };
        let root = dir.path();
        fs::create_dir(root.join("objects"))?;
        fs::create_dir(root.join("refs"))?;
        fs::write(root.join("HEAD"), "ref: refs/heads/main\n")?;
        fs::write(root.join("config"), config)?;
        Ok(Self {
            dir,
            alternate,
            _slot: slot,
        })
    }

    pub(super) fn index(&self) -> PathBuf {
        self.dir.path().join("index")
    }

    pub(super) fn check_size(&self, mut remaining: u64) -> Result<()> {
        let mut stack = vec![self.dir.path().to_owned()];
        while let Some(path) = stack.pop() {
            for entry in path.read_dir()? {
                let entry = entry?;
                let kind = entry.file_type()?;
                if kind.is_dir() {
                    stack.push(entry.path());
                } else {
                    ensure!(kind.is_file(), "invalid scratch object");
                    remaining = remaining
                        .checked_sub(entry.metadata()?.len())
                        .context("temporary capture too large")?;
                }
            }
        }
        Ok(())
    }

    pub(super) fn checkout(
        &self,
        worktree: &super::capture::Worktree,
        args: &[&str],
        input: &[u8],
        limit: usize,
        deadline: Instant,
        cancel: &CancellationToken,
    ) -> Result<Vec<u8>> {
        let mut cmd = command(&worktree.root);
        cmd.env("GIT_DIR", &worktree.git_dir)
            .env("GIT_WORK_TREE", &worktree.root)
            .env("GIT_INDEX_FILE", self.index())
            .args(args);
        execute(
            cmd,
            |mut pipe| Ok(pipe.write_all(input)?),
            limit,
            deadline,
            cancel,
        )?
        .context("cannot inventory checkout")
    }

    // Let Git perform its own racy-index check. The scratch config has no
    // external filters, and reading submodule status would enter other repos.
    pub(super) fn changed(
        &self,
        root: &Path,
        limit: usize,
        deadline: Instant,
        cancel: &CancellationToken,
    ) -> Result<Vec<u8>> {
        let mut cmd = self.private();
        cmd.current_dir(root)
            .env("GIT_WORK_TREE", root)
            .env("GIT_INDEX_FILE", self.index())
            .args([
                "-c",
                "core.bare=false",
                "diff-files",
                "--name-only",
                "-z",
                "--no-ext-diff",
                "--no-textconv",
                "--ignore-submodules=all",
            ]);
        execute(cmd, |_| Ok(()), limit, deadline, cancel)?
            .context("cannot compare worktree to private index")
    }

    fn private(&self) -> Command {
        let root = self.dir.path();
        let mut cmd = command(root);
        cmd.env("GIT_DIR", root)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env(
                "GIT_CONFIG_GLOBAL",
                if cfg!(windows) { "NUL" } else { "/dev/null" },
            )
            .env("GIT_ATTR_NOSYSTEM", "1")
            .env("GIT_INDEX_FILE", root.join("empty-index"))
            .env("GIT_OBJECT_DIRECTORY", root.join("objects"))
            .env("GIT_ALTERNATE_OBJECT_DIRECTORIES", &self.alternate)
            .args([
                "-c",
                "core.compression=1",
                "-c",
                "core.attributesFile=/dev/null",
            ]);
        cmd
    }

    pub(super) fn import(
        &self,
        input: impl FnOnce(PipeWriter) -> Result<()> + Send,
        deadline: Instant,
        cancel: &CancellationToken,
    ) -> Result<()> {
        let mut cmd = self.private();
        cmd.args(["fast-import", "--quiet", "--done"]);
        execute(cmd, input, 1024, deadline, cancel)?.context("cannot capture worktree")?;
        Ok(())
    }

    pub(crate) fn run(
        &self,
        args: &[&str],
        stdin: &[u8],
        limit: usize,
        deadline: Instant,
    ) -> Result<Vec<u8>> {
        let mut cmd = self.private();
        cmd.args(args);
        execute(
            cmd,
            |mut pipe| Ok(pipe.write_all(stdin)?),
            limit,
            deadline,
            &CancellationToken::new(),
        )?
        .context("Git comparison failed")
    }
}
