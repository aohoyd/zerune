//! Only rev-parse and ls-files see the checkout. All writes and comparisons
//! run inside a separate repository without user configuration or attributes.
use anyhow::{Context, Result, ensure};
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{ChildStdin, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};
use tempfile::TempDir;
use tokio::sync::{Semaphore, SemaphorePermit};
use crate::CancellationToken;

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
    cmd: &mut Command,
    input: impl FnOnce(ChildStdin) -> Result<()> + Send,
    limit: usize,
    deadline: Instant,
    cancel: &CancellationToken,
) -> Result<Option<Vec<u8>>> {
    ensure!(
        Instant::now() < deadline && !cancel.is_cancelled(),
        "capture stopped"
    );
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let stdin = child.stdin.take().context("missing Git stdin")?;
    let stdout = child.stdout.take().context("missing Git stdout")?;
    thread::scope(|scope| {
        let writer = scope.spawn(move || input(stdin));
        let reader = scope.spawn(move || -> Result<Vec<u8>> {
            let mut out = Vec::new();
            stdout.take(limit as u64 + 1).read_to_end(&mut out)?;
            ensure!(out.len() <= limit, "Git output exceeds capture limit");
            Ok(out)
        });
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) if Instant::now() < deadline && !cancel.is_cancelled() => {
                    thread::sleep(Duration::from_millis(3));
                }
                other => {
                    let _ = child.kill();
                    let _ = child.wait();
                    other?;
                    anyhow::bail!("Git timed out or capture cancelled");
                }
            }
        };
        writer.join().ok().context("Git input failed")??;
        let output = reader.join().ok().context("Git output failed")??;
        Ok(status.success().then_some(output))
    })
}

pub(super) fn discover(cwd: &Path, deadline: Instant) -> Result<Option<String>> {
    let cmd = &mut command(cwd);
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
        execute(
            command(&worktree.root)
                .env("GIT_DIR", &worktree.git_dir)
                .env("GIT_WORK_TREE", &worktree.root)
                .env("GIT_INDEX_FILE", self.index())
                .args(args),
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
        execute(
            self.private()
                .current_dir(root)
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
                ]),
            |_| Ok(()),
            limit,
            deadline,
            cancel,
        )?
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
        input: impl FnOnce(ChildStdin) -> Result<()> + Send,
        deadline: Instant,
        cancel: &CancellationToken,
    ) -> Result<()> {
        execute(
            self.private().args(["fast-import", "--quiet", "--done"]),
            input,
            1024,
            deadline,
            cancel,
        )?
        .context("cannot capture worktree")?;
        Ok(())
    }

    pub(crate) fn run(
        &self,
        args: &[&str],
        stdin: &[u8],
        limit: usize,
        deadline: Instant,
    ) -> Result<Vec<u8>> {
        execute(
            self.private().args(args),
            |mut pipe| Ok(pipe.write_all(stdin)?),
            limit,
            deadline,
            &CancellationToken::new(),
        )?
        .context("Git comparison failed")
    }
}
