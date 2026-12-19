//! Blocking work for the capture workers. Baseline owns both the private Git
//! directory and its lifetime. Dropping it abandons a turn without publishing.
use super::git::{self, Git};
use anyhow::{Context, Result, ensure};
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{self, BufWriter, Read, Seek, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use tokio::sync::Semaphore;
use crate::CancellationToken;

const TIMEOUT: Duration = Duration::from_secs(3);
const MAX_PATHS: usize = 32_768;
const MAX_INVENTORY: usize = 8 << 20;
const MAX_INDEX: u64 = 8 << 20;
pub(crate) const MAX_FILE: usize = 2 << 20;
const MAX_SIDE: usize = 96 << 20;
const MAX_TEMP: u64 = 256 << 20;
static WORKERS: Semaphore = Semaphore::const_new(2);

/// Include contention and filesystem calls in the boundary deadline. A timed-out
/// blocking task keeps its permit until the subprocess and its I/O threads exit.
async fn worker<T: Send + 'static>(
    deadline: Instant,
    work: impl FnOnce() -> Result<T> + Send + 'static,
) -> Result<T> {
    tokio::time::timeout_at(deadline.into(), async move {
        let permit = WORKERS.acquire().await?;
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            work()
        })
        .await?
    })
    .await?
}

pub(crate) struct Worktree {
    pub root: PathBuf,
    pub project: String,
    pub(super) git_dir: PathBuf,
    objects: PathBuf,
    format: String,
    deadline: Instant,
}

pub(crate) struct Baseline {
    checkout: Worktree,
    git: Git,
    before: Tree,
}

pub(crate) struct Tree {
    pub id: String,
    pub oversized: HashSet<Vec<u8>>,
}

pub(crate) struct Comparison {
    pub git: Git,
    pub before: Tree,
    pub after: Tree,
}

struct Entry<'a> {
    path: &'a [u8],
    executable: bool,
    blob: Option<(&'a [u8], u64)>,
}

fn entries<'a>(
    git: &Git,
    worktree: &Worktree,
    tracked: &'a [u8],
    others: &'a [u8],
    changed: &[u8],
    deadline: Instant,
    cancel: &CancellationToken,
) -> Result<Vec<Entry<'a>>> {
    let records = |data: &'a [u8]| data.split(|b| *b == 0).filter(|e| !e.is_empty());
    ensure!(
        records(tracked).count() + records(others).count() <= MAX_PATHS,
        "too many worktree paths"
    );
    let dirty = changed
        .split(|b| *b == 0)
        .filter(|e| !e.is_empty())
        .take(MAX_PATHS + 1)
        .collect::<HashSet<_>>();
    ensure!(dirty.len() <= MAX_PATHS, "too many changes");
    let mut files = Vec::new();
    let mut ids = Vec::new();
    let mut paths = Vec::new();
    for record in records(tracked) {
        let tab = record
            .iter()
            .position(|b| *b == b'\t')
            .context("invalid index entry")?;
        let path = &record[tab + 1..];
        let header = &record[..tab];
        ensure!(header.ends_with(b" 0"), "unmerged Git index");
        if header.get(2..8) == Some(b"160000") {
            continue;
        }
        // Lowercase tags (assume-unchanged) and S (sparse paths) can hide
        // real changes from diff-files. Read those directly if present.
        let blob = if header.starts_with(b"H 100") && !dirty.contains(path) {
            let oid = header
                .split(|b| *b == b' ')
                .nth(2)
                .context("missing blob")?;
            ids.extend_from_slice(oid);
            ids.push(b'\n');
            paths.extend_from_slice(path);
            paths.push(0);
            Some((oid, 0))
        } else {
            None
        };
        files.push(Entry {
            path,
            executable: header.get(2..8) == Some(b"100755"),
            blob,
        });
    }
    if !ids.is_empty() {
        // A custom filter or working-tree encoding can transform a blob
        // without changing its size. Only ask Git for attribute names.
        let attrs = git.checkout(
            worktree,
            &[
                "check-attr",
                "--stdin",
                "-z",
                "filter",
                "working-tree-encoding",
            ],
            &paths,
            3 * MAX_INVENTORY,
            deadline,
            cancel,
        )?;
        let mut attrs = attrs.split(|b| *b == 0);
        let sizes = git.run(
            &["cat-file", "--batch-check=%(objectsize)", "--buffer"],
            &ids,
            MAX_PATHS * 64,
            deadline,
        )?;
        let mut lines = std::str::from_utf8(&sizes)?.lines();
        for entry in &mut files {
            if let Some((_, size)) = &mut entry.blob {
                let line = lines.next().context("missing blob size")?;
                let mut raw = false;
                for _ in 0..2 {
                    ensure!(
                        attrs.next() == Some(entry.path),
                        "invalid Git attribute path"
                    );
                    let value = attrs.nth(1).context("missing Git attribute")?;
                    raw |= !matches!(value, b"unspecified" | b"unset");
                }
                if !raw && let Ok(value) = line.parse() {
                    *size = value;
                } else {
                    entry.blob = None;
                }
            }
        }
    }
    files.extend(
        records(others)
            .filter(|path| !path.ends_with(b"/"))
            .map(|path| Entry {
                path,
                executable: false,
                blob: None,
            }),
    );
    Ok(files)
}

fn scratch(db: &Path) -> PathBuf {
    db.with_added_extension("turn-capture")
}

/// Called once, with the daemon lock held. No active worker can own these directories.
pub(crate) fn cleanup(db: &Path) -> Result<()> {
    let path = scratch(db);
    if path.try_exists()? {
        ensure!(
            path.symlink_metadata()?.is_dir(),
            "invalid capture directory"
        );
        for entry in path.read_dir()? {
            let entry = entry?;
            if entry.file_type()?.is_dir()
                && entry.file_name().to_string_lossy().starts_with("capture-")
            {
                fs::remove_dir_all(entry.path())?;
            }
        }
    }
    Ok(())
}

impl Worktree {
    pub(crate) async fn discover(cwd: PathBuf) -> Result<Option<Self>> {
        let deadline = Instant::now() + TIMEOUT;
        worker(deadline, move || Self::resolve(&cwd, deadline)).await
    }

    fn resolve(cwd: &Path, deadline: Instant) -> Result<Option<Self>> {
        let Some(info) = git::discover(cwd, deadline)? else {
            // rev-parse also fails on a broken or inaccessible checkout.
            for parent in cwd.ancestors() {
                ensure!(!parent.join(".git").try_exists()?, "Git discovery failed");
            }
            return Ok(None);
        };
        let fields = info.lines().collect::<Vec<_>>();
        let [root, git_dir, common, objects, index, format] = fields.as_slice() else {
            anyhow::bail!("unsupported Git directory layout");
        };
        let root = Path::new(root).canonicalize()?;
        let project = Path::new(common)
            .canonicalize()?
            .into_os_string()
            .into_string()
            .ok()
            .context("unsupported project directory")?;
        let git_dir = Path::new(git_dir).canonicalize()?;
        let index = Path::new(index);
        ensure!(
            index
                .parent()
                .context("missing Git directory")?
                .canonicalize()?
                == git_dir
                && index.file_name().is_some_and(|s| s == "index"),
            "unsupported Git index"
        );
        ensure!(
            cwd.canonicalize()?.starts_with(&root),
            "checkout outside worktree"
        );
        Ok(Some(Self {
            root,
            project,
            git_dir,
            objects: PathBuf::from(objects),
            format: (*format).into(),
            deadline,
        }))
    }

    pub(crate) async fn start(self, db: PathBuf, cancel: CancellationToken) -> Result<Baseline> {
        worker(self.deadline, move || self.baseline(&db, &cancel)).await
    }

    fn baseline(self, db: &Path, cancel: &CancellationToken) -> Result<Baseline> {
        let deadline = self.deadline;
        ensure!(Instant::now() < deadline, "capture timed out");
        let path = scratch(&db.canonicalize()?);
        ensure!(
            !path.starts_with(&self.root),
            "capture directory must be outside checkout"
        );
        fs::create_dir_all(&path)?;
        ensure!(
            path.symlink_metadata()?.is_dir() && !path.canonicalize()?.starts_with(&self.root),
            "capture directory must be outside checkout"
        );
        let mut builder = tempfile::Builder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            builder.permissions(fs::Permissions::from_mode(0o700));
        }
        let dir = builder.prefix("capture-").tempdir_in(path)?;
        let git = Git::new(dir, &self.objects, &self.format)?;
        let before = self.capture(&git, "before", deadline, cancel)?;
        Ok(Baseline {
            checkout: self,
            git,
            before,
        })
    }

    fn capture(
        &self,
        git: &Git,
        name: &str,
        deadline: Instant,
        cancel: &CancellationToken,
    ) -> Result<Tree> {
        // Never allow Git's index extensions to update the real staging area.
        let index = git.index();
        match open(&self.git_dir, b"index") {
            Ok(Some(file)) => {
                let mut out = File::create(&index)?;
                let modified = file.metadata()?.modified()?;
                let len = io::copy(&mut file.take(MAX_INDEX + 1), &mut out)?;
                ensure!(len <= MAX_INDEX, "Git index too large");
                out.set_modified(modified)?;
            }
            Ok(None) => anyhow::bail!("unsupported Git index"),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                if index.try_exists()? {
                    fs::remove_file(&index)?;
                }
            }
            Err(e) => return Err(e.into()),
        }
        let changed = git.changed(&self.root, MAX_INVENTORY, deadline, cancel)?;
        let tracked = git.checkout(
            self,
            &["ls-files", "-z", "--stage", "-v"],
            &[],
            MAX_INVENTORY,
            deadline,
            cancel,
        )?;
        let others = git.checkout(
            self,
            &["ls-files", "-z", "--others", "--exclude-standard"],
            &[],
            MAX_INVENTORY - tracked.len(),
            deadline,
            cancel,
        )?;
        let mut oversized = HashSet::new();
        let files = entries(git, self, &tracked, &others, &changed, deadline, cancel)?;
        git.import(
            |pipe| {
                let mut out = BufWriter::new(pipe);
                // Raw inline data bypasses clean filters, text conversion and external diff drivers.
                writeln!(
                    out,
                    "commit refs/heads/{name}\ncommitter Capture <local@invalid> 1 +0000\ndata 0\n"
                )?;
                let mut data = Vec::new();
                let mut remaining = MAX_SIDE;
                for Entry {
                    path,
                    executable: mode,
                    blob,
                } in files
                {
                    ensure!(
                        Instant::now() < deadline && !cancel.is_cancelled(),
                        "capture interrupted or limit reached"
                    );
                    ensure!(
                        path.split(|b| *b == b'/').all(|c| !c.is_empty()
                            && c != b"."
                            && c != b".."
                            && !c.eq_ignore_ascii_case(b".git")),
                        "unsafe Git path"
                    );
                    let mut file = match open(&self.root, path) {
                        Ok(Some(file)) => file,
                        Ok(None) => continue,
                        Err(e)
                            if matches!(
                                e.kind(),
                                io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
                            ) =>
                        {
                            continue;
                        }
                        Err(e) => return Err(e.into()),
                    };
                    let meta = file.metadata()?;
                    if !meta.is_file() {
                        continue;
                    }
                    let mode = if executable(&meta, mode) {
                        "100755"
                    } else {
                        "100644"
                    };
                    write!(out, "M {mode} ")?;
                    // A clean checkout can have different bytes from the blob
                    // (CRLF or smudged content). Reuse only matching sizes.
                    let reuse =
                        blob.filter(|(_, size)| *size == meta.len() && *size <= MAX_FILE as u64);
                    data.clear();
                    if let Some((oid, _)) = reuse {
                        out.write_all(oid)?;
                    } else if meta.len() > MAX_FILE as u64 {
                        oversized.insert(path.to_vec());
                        fingerprint(&mut file, &meta, &mut data)?;
                    } else {
                        file.take(MAX_FILE as u64 + 1).read_to_end(&mut data)?;
                        ensure!(
                            data.len() as u64 == meta.len(),
                            "file changed during capture"
                        );
                    }
                    remaining = remaining
                        .checked_sub(data.len())
                        .context("worktree exceeds capture limit")?;
                    if reuse.is_none() {
                        out.write_all(b"inline")?;
                    }
                    out.write_all(b" \"")?;
                    for &byte in path {
                        match byte {
                            b'\n' => out.write_all(b"\\n")?,
                            b'\r' => out.write_all(b"\\r")?,
                            b'"' | b'\\' => out.write_all(&[b'\\', byte])?,
                            _ => out.write_all(&[byte])?,
                        }
                    }
                    out.write_all(b"\"\n")?;
                    if reuse.is_none() {
                        writeln!(out, "data {}", data.len())?;
                        out.write_all(&data)?;
                        out.write_all(b"\n")?;
                    }
                }
                out.write_all(b"\ndone\n")?;
                out.flush()?;
                Ok(())
            },
            deadline,
            cancel,
        )?;
        git.check_size(MAX_TEMP)?;
        let tree = git.run(
            &[
                "rev-parse",
                "--verify",
                &format!("refs/heads/{name}^{{tree}}"),
            ],
            &[],
            128,
            deadline,
        )?;
        let id = String::from_utf8(tree)?.trim_end().to_owned();
        Ok(Tree { id, oversized })
    }
}

impl Baseline {
    pub(crate) async fn finish(self, cancel: CancellationToken) -> Result<Comparison> {
        let deadline = Instant::now() + TIMEOUT;
        worker(deadline, move || {
            let after = self
                .checkout
                .capture(&self.git, "after", deadline, &cancel)?;
            Ok(Comparison {
                git: self.git,
                before: self.before,
                after,
            })
        })
        .await
    }
}

// Use a binary marker on either side of the size threshold. Never import a
// truncated body as text or turn a file that grew too large into a deletion.
fn fingerprint(file: &mut File, meta: &fs::Metadata, data: &mut Vec<u8>) -> Result<()> {
    let mut hash = Sha256::new();
    hash.update(meta.len().to_le_bytes());
    hash.update(
        meta.modified()?
            .duration_since(std::time::UNIX_EPOCH)?
            .as_nanos()
            .to_le_bytes(),
    );
    let mut block = [0; 4096];
    file.read_exact(&mut block)?;
    hash.update(block);
    file.seek(io::SeekFrom::End(-(block.len() as i64)))?;
    file.read_exact(&mut block)?;
    hash.update(block);
    data.push(0);
    data.extend_from_slice(&hash.finalize());
    Ok(())
}

#[cfg(unix)]
fn executable(meta: &fs::Metadata, _: bool) -> bool {
    use std::os::unix::fs::PermissionsExt;
    meta.permissions().mode() & 0o100 != 0
}

#[cfg(windows)]
fn executable(_: &fs::Metadata, indexed: bool) -> bool {
    indexed
}

#[cfg(unix)]
fn open(root: &Path, path: &[u8]) -> io::Result<Option<File>> {
    use rustix::fs::{Mode, OFlags, open, openat};
    use std::os::unix::ffi::OsStrExt;
    let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK;
    let mut dir = open(root, flags | OFlags::DIRECTORY, Mode::empty())?;
    let mut components = path.split(|b| *b == b'/').peekable();
    while let Some(component) = components.next() {
        let flags = if components.peek().is_some() {
            flags | OFlags::DIRECTORY
        } else {
            flags
        };
        match openat(
            &dir,
            std::ffi::OsStr::from_bytes(component),
            flags,
            Mode::empty(),
        ) {
            Ok(next) => dir = next,
            Err(rustix::io::Errno::LOOP) => return Ok(None),
            Err(error) => return Err(error.into()),
        }
    }
    Ok(Some(dir.into()))
}

#[cfg(windows)]
fn open(root: &Path, path: &[u8]) -> io::Result<Option<File>> {
    use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
    let text = std::str::from_utf8(path).map_err(io::Error::other)?;
    if text.contains([':', '\\']) {
        return Err(io::Error::other("unsafe Git path"));
    }
    let mut path = root.to_path_buf();
    let mut pins = Vec::new();
    for component in std::iter::once("").chain(text.split('/')) {
        path.push(component);
        let file = File::options()
            .read(true)
            .share_mode(3)
            .custom_flags(0x02200000)
            .open(&path)?;
        if file.metadata()?.file_attributes() & 0x400 != 0 {
            return Ok(None);
        }
        pins.push(file);
    }
    Ok(pins.pop())
}
