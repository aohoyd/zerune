//! Sidecar-owned worktrees. Persistent operation IDs make transport retries replayable.
use crate::store::{
    Store,
    worktrees::{Entry, Event, Phase},
};
use anyhow::{Context, Result, bail, ensure};
use rune_vcs::worktree::{Branch, Repository};
use serde::Deserialize;
use serde_json::{Value, json};
use std::fs::{File, OpenOptions};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

#[derive(Deserialize, serde::Serialize)]
enum Target {
    Checkout(String),
    Create { base: Option<String>, name: String },
}

impl Target {
    fn name(&self) -> &str {
        match self {
            Self::Checkout(name) | Self::Create { name, .. } => name,
        }
    }

    fn commit(&self, repo: &Repository) -> Result<String> {
        let tip = repo.local_tip(self.name())?;
        match self {
            Self::Checkout(name) => {
                tip.with_context(|| format!("Local branch {name} is unavailable"))
            }
            Self::Create { base, name } => {
                ensure!(
                    tip.is_none(),
                    "Branch {name} already exists. Select it as the source or enter a new name."
                );
                match base {
                    Some(base) => repo
                        .local_tip(base)?
                        .with_context(|| format!("Local branch {base} is unavailable")),
                    None => repo.resolve(None),
                }
            }
        }
    }

    fn folder_stem(&self) -> String {
        let branch = self.name();
        let mut name = branch
            .strip_prefix("rune/")
            .unwrap_or(branch)
            .replace(['/', '\\', ':', '<', '>', '"', '|', '?', '*'], "-");
        // Leave room for a collision suffix without shortening the actual Git ref.
        name.truncate(name.floor_char_boundary(160));
        let name = name.trim_matches('.');
        if name.is_empty() {
            return "worktree".into();
        }
        #[cfg(windows)]
        {
            let device = name
                .split('.')
                .next()
                .unwrap_or_default()
                .to_ascii_uppercase();
            if matches!(
                device.as_str(),
                "AUX" | "CON" | "PRN" | "NUL" | "CONIN$" | "CONOUT$"
            ) || ["COM", "LPT"].into_iter().any(|prefix| {
                device
                    .strip_prefix(prefix)
                    .is_some_and(|n| n.chars().count() == 1 && "0123456789¹²³".contains(n))
            }) {
                return format!("_{name}");
            }
        }
        name.to_owned()
    }
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "camelCase")]
enum Request {
    CreateNamedWorktree {
        operation: String,
        cwd: PathBuf,
        target: Target,
        startup: Option<String>,
    },
    CreateWorktree {
        operation: String,
        cwd: PathBuf,
        base: Option<String>,
        startup: Option<String>,
    },
    ListWorktrees {
        cwd: PathBuf,
    },
    RefreshWorktrees {
        cwd: PathBuf,
    },
    OwnsWorktree {
        directory: PathBuf,
    },
    InspectWorktree {
        cwd: PathBuf,
        directory: PathBuf,
    },
    RemoveWorktree {
        cwd: PathBuf,
        directory: PathBuf,
        #[serde(default)]
        force: bool,
    },
}

pub(crate) fn run(db: &Path) -> Result<()> {
    let request: Request = serde_json::from_reader(std::io::stdin().lock())?;
    let result = execute(db, request);
    println!(
        "{}",
        match result {
            Ok(result) => json!({"result":result}),
            Err(error) => json!({"error":format!("{error:#}")}),
        }
    );
    Ok(())
}

fn execute(db: &Path, request: Request) -> Result<Value> {
    let data = db.parent().context("missing sidecar data directory")?;
    std::fs::create_dir_all(data)?;
    let canonical_data = data.canonicalize()?;
    let data = canonical_data.as_path();
    let store = Store::open(db)?;
    match request {
        Request::CreateNamedWorktree {
            operation,
            cwd,
            target,
            startup,
        } => create_for(
            &store,
            data,
            &operation,
            &cwd,
            None,
            Some(&target),
            startup.as_deref(),
        ),
        Request::CreateWorktree {
            operation,
            cwd,
            base,
            startup,
        } => create(
            &store,
            data,
            &operation,
            &cwd,
            base.as_deref(),
            startup.as_deref(),
        ),
        Request::ListWorktrees { cwd } | Request::RefreshWorktrees { cwd } => {
            let repo = Repository::open(&cwd)?;
            let common = repo.common_dir()?;
            let directories = repo.directories()?;
            let mut managed = vec![];
            for dir in &directories {
                if store.worktree_owner(&common, dir)?.is_some() || legacy(&store, data, dir)? {
                    managed.push(dir);
                }
            }
            Ok(json!({"directories":directories,"managed":managed}))
        }
        Request::OwnsWorktree { directory } => {
            ensure!(
                directory.is_absolute(),
                "expected absolute worktree directory"
            );
            // The original owner keeps responsibility when the final path is replaced by a symlink.
            if store.known_worktree_path(&directory)? || legacy(&store, data, &directory)? {
                return Ok(json!(true));
            }
            let alias = directory
                .parent()
                .and_then(|parent| parent.canonicalize().ok())
                .zip(directory.file_name())
                .map(|(parent, name)| parent.join(name));
            match alias {
                Some(path) => Ok(json!(
                    store.known_worktree_path(&path)? || legacy(&store, data, &path)?
                )),
                None => Ok(json!(false)),
            }
        }
        Request::InspectWorktree { cwd, directory } => {
            let repo = Repository::open(&cwd)?;
            let owner = store.worktree_owner(&repo.common_dir()?, &directory)?;
            let (dirty, locked) =
                repo.inspect(&directory, owner.as_ref().map(|(_, base)| base.as_str()))?;
            Ok(json!({"dirty":dirty,"locked":locked}))
        }
        Request::RemoveWorktree {
            cwd,
            directory,
            force,
        } => {
            let repo = Repository::open(&cwd)?;
            let common = repo.common_dir()?;
            if store.was_removed(&common, &directory)? {
                return Ok(Value::Null);
            }
            let owner = store.worktree_owner(&common, &directory)?;
            ensure!(
                owner.is_some() || legacy(&store, data, &directory)?,
                "worktree is not managed by the Rune sidecar"
            );
            let _guard = lock(
                data,
                owner
                    .as_ref()
                    .map(|(op, _)| op.as_str())
                    .unwrap_or(directory.to_str().context("invalid worktree directory")?),
            )?;
            if store.was_removed(&common, &directory)? {
                return Ok(Value::Null);
            }
            if directory.try_exists()? || repo.directories()?.contains(&directory) {
                if !force {
                    let (dirty, locked) =
                        repo.inspect(&directory, owner.as_ref().map(|(_, base)| base.as_str()))?;
                    ensure!(!dirty && !locked, "worktree has changes or is locked");
                }
                repo.remove(&directory, force)?;
            }
            if let Some((op, _)) = owner {
                store.removed_worktree(&op)?;
            } else {
                // Older sidecars stored only the session cwd. Persist its tombstone on removal.
                let key = directory
                    .file_name()
                    .and_then(|s| s.to_str())
                    .context("invalid legacy worktree")?
                    .to_owned();
                let op = format!("legacy/{key}");
                let entry = Entry {
                    key,
                    directory,
                    commit: String::new(),
                    phase: Phase::Removed,
                    startup: None,
                };
                ensure!(
                    store.reserve_worktree(&op, &common, &cwd, None, None, &entry)?,
                    "worktree path already reserved"
                );
            }
            Ok(Value::Null)
        }
    }
}

fn legacy(store: &Store, data: &Path, dir: &Path) -> Result<bool> {
    let Some(name) = dir.file_name().and_then(|s| s.to_str()) else {
        return Ok(false);
    };
    Ok(dir.parent() == Some(data.join("worktrees").as_path())
        && name.len() == 32
        && name.bytes().all(|b| b.is_ascii_hexdigit())
        && store.session_used_directory(dir)?)
}

fn lock(data: &Path, operation: &str) -> Result<File> {
    lock_in(&data.join("worktree-locks"), operation)
}

fn lock_in(dir: &Path, operation: &str) -> Result<File> {
    use sha2::{Digest, Sha256};
    std::fs::create_dir_all(dir)?;
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(dir.join(format!("{:x}", Sha256::digest(operation.as_bytes()))))?;
    file.lock()?;
    Ok(file)
}

pub(crate) fn create(
    store: &Store,
    data: &Path,
    operation: &str,
    cwd: &Path,
    base: Option<&str>,
    startup: Option<&str>,
) -> Result<Value> {
    create_for(store, data, operation, cwd, base, None, startup)
}

/// Follow the composer's branch selection. Like packages/core/src/worktree.ts,
/// generate a name only when the caller leaves the workspace unnamed.
pub(crate) fn create_for_chat(
    store: &Store,
    data: &Path,
    operation: &str,
    cwd: &Path,
    branch: Option<&str>,
    workspace_name: Option<&str>,
) -> Result<Value> {
    let target = match workspace_name.or(branch) {
        Some(name) if Some(name) == branch => Target::Checkout(name.into()),
        Some("") | None => {
            let repo = Repository::open(cwd)?;
            let mut names = worktree_name::suggestions();
            let name = loop {
                let name = names.next().context("No generated branch names left. Supply workspaceName.")?;
                if repo.local_tip(&name)?.is_none() {
                    break name;
                }
            };
            Target::Create { base: branch.map(str::to_owned), name }
        }
        Some(name) => Target::Create { base: branch.map(str::to_owned), name: name.into() },
    };
    create_for(store, data, operation, cwd, None, Some(&target), None)
}

fn create_for(
    store: &Store,
    data: &Path,
    operation: &str,
    cwd: &Path,
    base: Option<&str>,
    target: Option<&Target>,
    startup: Option<&str>,
) -> Result<Value> {
    let selection = target.map(serde_json::to_string).transpose()?;
    ensure!(!operation.is_empty(), "missing worktree request ID");
    let _guard = lock(data, operation)?;
    let cwd = cwd.canonicalize()?;
    let repo = Repository::open(&cwd)?;
    let common = repo.common_dir()?;
    // gix checks branch occupancy before it writes the linked worktree registration.
    let branch_guard = target
        .map(|t| {
            lock_in(
                &data.join("branch-locks"),
                &serde_json::to_string(&(&common, t.name()))?,
            )
        })
        .transpose()?;
    let mut entry = match store.worktree(operation, &common, &cwd, base, selection.as_deref())? {
        Some(entry) => entry,
        None => {
            let key = uuid::Uuid::new_v4().simple().to_string();
            let parent = data.join("worktrees");
            std::fs::create_dir_all(&parent)?;
            ensure!(
                parent.symlink_metadata()?.is_dir(),
                "invalid worktree parent"
            );
            let parent = parent.canonicalize()?;
            let (stem, commit) = match target {
                Some(t) => (t.folder_stem(), t.commit(&repo)?),
                None => (key.clone(), repo.resolve(base)?),
            };
            let mut entry = Entry {
                directory: parent.join(&stem),
                key,
                commit,
                phase: Phase::Allocated,
                startup: startup
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned),
            };
            loop {
                match entry.directory.symlink_metadata() {
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                        if store.reserve_worktree(
                            operation,
                            &common,
                            &cwd,
                            base,
                            selection.as_deref(),
                            &entry,
                        )? {
                            break;
                        }
                    }
                    Err(e) => return Err(e.into()),
                    Ok(_) => {}
                }
                entry.directory = parent.join(format!("{stem}-{}", uuid::Uuid::new_v4().simple()));
            }
            entry
        }
    };
    let branch = target.map_or_else(|| format!("rune/{}", entry.key), |t| t.name().to_owned());
    let response = json!({"directory":entry.directory,"branch":branch});
    match &entry.phase {
        Phase::Ready => {
            repo.verify(&entry.directory)?;
            return Ok(response);
        }
        Phase::Removed => bail!("worktree already removed"),
        Phase::Failed(error) => bail!("{error}"),
        Phase::RunningSetup => bail!(
            "project setup was interrupted; inspect {}",
            entry.directory.display()
        ),
        Phase::CheckedOut => {
            ensure!(
                repo.pristine(&entry.directory, &branch, &entry.commit)?,
                "interrupted checkout changed before setup at {}",
                entry.directory.display()
            );
        }
        Phase::CheckingOut | Phase::Allocated => {}
    }
    if !matches!(entry.phase, Phase::CheckedOut) {
        let resume = matches!(entry.phase, Phase::CheckingOut);
        if !resume {
            store.advance_worktree(operation, &mut entry, Event::BeginCheckout)?;
        }
        let checkout = match target {
            Some(Target::Checkout(_)) => Branch::Existing(&branch),
            Some(Target::Create { .. }) => Branch::New(&branch),
            None => Branch::Legacy(&branch),
        };
        if let Err(e) = repo.checkout(&entry.directory, checkout, &entry.commit, resume) {
            store.advance_worktree(operation, &mut entry, Event::Fail(format!("{e:#}")))?;
            return Err(e);
        }
        store.advance_worktree(operation, &mut entry, Event::Created)?;
    }
    drop(branch_guard);
    if let Some(command) = entry.startup.clone() {
        store.advance_worktree(operation, &mut entry, Event::BeginSetup)?;
        if let Err(e) = setup(&command, &cwd, &entry.directory) {
            // Removing a named checkout would strand its branch and prevent reuse on retry.
            let removed = target.is_none()
                && matches!(
                    repo.pristine(&entry.directory, &branch, &entry.commit),
                    Ok(true)
                )
                && repo.remove(&entry.directory, false).is_ok();
            let error = if removed {
                format!("{e:#}")
            } else if target.is_some() {
                format!(
                    "{e:#}. Inspect {branch} at {} and choose this existing worktree to continue.",
                    entry.directory.display()
                )
            } else {
                format!("{e:#}; checkout retained at {}", entry.directory.display())
            };
            store.advance_worktree(operation, &mut entry, Event::Fail(error.clone()))?;
            bail!("{error}");
        }
    }
    repo.verify(&entry.directory)?;
    store.advance_worktree(operation, &mut entry, Event::Finish)?;
    Ok(response)
}

fn setup(command: &str, source: &Path, destination: &Path) -> Result<()> {
    // Official packages/core/src/worktree.ts runs the saved project command in the new checkout.
    #[cfg(windows)]
    let mut shell = {
        let mut c = Command::new("cmd.exe");
        use std::os::windows::process::CommandExt;
        c.args(["/D", "/S", "/C"]).raw_arg(command);
        c
    };
    #[cfg(not(windows))]
    let mut shell = {
        let mut c = Command::new("bash");
        use std::os::unix::process::CommandExt;
        c.arg("-lc").arg(command).process_group(0);
        c
    };
    let mut child = shell
        .current_dir(destination)
        .env("OPENCODE_WORKTREE_BASE", source)
        .env("OPENCODE_WORKTREE_PATH", destination)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        // A service left running by setup must release the one-shot engine's IPC pipes.
        .stderr(Stdio::null())
        .spawn()
        .context("launch project setup")?;
    let deadline = Instant::now() + Duration::from_secs(600);
    loop {
        if let Some(status) = child.try_wait()? {
            ensure!(status.success(), "project setup exited with {status}");
            return Ok(());
        }
        if Instant::now() >= deadline {
            #[cfg(unix)]
            let _ = rustix::process::kill_process_group(
                rustix::process::Pid::from_child(&child),
                rustix::process::Signal::KILL,
            );
            #[cfg(windows)]
            let _ = Command::new("taskkill.exe")
                .args(["/F", "/T", "/PID", &child.id().to_string()])
                .stdout(Stdio::null())
                .status();
            let _ = child.kill();
            let _ = child.wait();
            bail!("project setup timed out");
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}
