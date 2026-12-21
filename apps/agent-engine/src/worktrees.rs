//! Sidecar-owned worktrees. Persistent operation IDs make transport retries replayable.
mod jj;
use rune_vcs::workspace::Source;
use crate::store::{
    Store,
    worktrees::{Entry, Event, Phase},
};
use anyhow::{Context, Result, bail, ensure};
use cap_std::fs::Dir;
use rune_vcs::worktree::{Branch, Repository};
use serde::Deserialize;
use serde_json::{Value, json};
use std::fs::{File, OpenOptions};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};
use zerune_harness::CancellationToken;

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
    CreateJjWorkspace {
        operation: String,
        cwd: PathBuf,
        base: Option<String>,
        target: Option<Target>,
    },
    JjSource { directory: PathBuf },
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
    Bookmarks { cwd: PathBuf, search: String },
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
        Request::JjSource { directory } => Ok(json!(store.jj_source(&directory)?)),
        Request::CreateJjWorkspace { operation, cwd, base, target } => create_for(
            &store, data, &operation, &cwd, Selection::SyntheticJj { base: base.as_deref(), target }, None,
        ),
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
            Selection::Composer(target),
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
        Request::Bookmarks { cwd, search } => {
            let source = Source::discover(&cwd)?.context("Missing jj workspace")?;
            Ok(json!(source.bookmarks(&search)?))
        }
        Request::ListWorktrees { cwd } | Request::RefreshWorktrees { cwd } => {
            let (common, directories) = if let Some(source) = Source::discover(&cwd)? {
                (source.common().to_owned(), source.directories()?)
            } else {
                let repo = Repository::open(&cwd)?;
                (repo.common_dir()?, repo.directories()?)
            };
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
            if let Some(source) = Source::discover(&cwd)?
                && let Some((_, rev)) = store.worktree_owner(source.common(), &directory)?
                && rev.starts_with("jj:")
            {
                let locked = source.inspect(&directory, &rev)?;
                // Git status cannot account for jj changes. Require confirmation.
                return Ok(json!({"dirty":true,"locked":locked}));
            }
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
            let source = Source::discover(&cwd)?;
            let common = match &source {
                Some(source) => source.common().to_owned(),
                None => Repository::open(&cwd)?.common_dir()?,
            };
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
                None,
            )?;
            if store.was_removed(&common, &directory)? {
                return Ok(Value::Null);
            }
            if let Some((op, rev)) = &owner && rev.starts_with("jj:") {
                ensure!(force, "Confirm removal of this jj workspace");
                let _guard = repository_lock(&common, None)?;
                source.context("Missing jj source workspace")?.forget(&directory, rev)?;
                store.removed_worktree(op)?;
                return Ok(Value::Null);
            }
            let repo = Repository::open(&cwd)?;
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
        && store.legacy_session_used_directory(dir)?)
}

// As in packages/core/src/worktree.ts, choose a destination only for a new
// checkout. Retries keep the journaled path, including older app-data paths.
fn worktree_root(common: &Path) -> Result<PathBuf> {
    let mut root = std::env::home_dir().context("Home directory unavailable")?;
    ensure!(root.is_absolute(), "Expected an absolute home directory");
    let mut builder = std::fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    for component in [".zerune", "worktrees"] {
        root.push(component);
        match builder.create(&root) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                ensure!(
                    root.symlink_metadata()?.is_dir(),
                    "Invalid directory: {}",
                    root.display()
                );
            }
            Err(e) => return Err(e).with_context(|| format!("Create {}", root.display())),
        }
    }
    let root = root.canonicalize()?;
    // The common Git directory is shared by the main checkout and all linked
    // worktrees. A request from a linked checkout must stay in the same project.
    let project = if common.ends_with(".jj/repo/store/git") {
        common.ancestors().nth(4).context("Missing jj root")?
    } else if common.ends_with(".git") {
        common.parent().context("Missing repository root")?
    } else {
        common
    };
    let mut name = project
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    name.truncate(name.floor_char_boundary(120));
    let name = name.trim_end_matches(['.', ' ']);
    let name = if name.is_empty() { "project" } else { name };

    // Never adopt an unrelated directory, including an older flat checkout.
    // Keep ownership on disk so separate sidecar databases agree on the folder.
    use sha2::{Digest, Sha256};
    let id = format!("{:x}", Sha256::digest(common.as_os_str().as_encoded_bytes()));
    let marker = format!(".zerune-repo-{id}");
    let qualified = root.join(format!("{name}-{}", &id[..10]));
    for path in [root.join(name), qualified] {
        match builder.create(&path) {
            Ok(()) => {
                File::create_new(path.join(&marker))?;
                return Ok(path);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                if path.symlink_metadata()?.is_dir()
                    && path
                        .join(&marker)
                        .symlink_metadata()
                        .is_ok_and(|m| m.is_file())
                {
                    return Ok(path);
                }
            }
            Err(e) => return Err(e).with_context(|| format!("Create {}", path.display())),
        }
    }
    bail!(
        "No available worktree folder for {name} in {}",
        root.display()
    )
}

fn check_cancelled(cancel: Option<&CancellationToken>) -> Result<()> {
    ensure!(!cancel.is_some_and(CancellationToken::is_cancelled), "checkout cancelled");
    Ok(())
}

fn acquire(file: File, cancel: Option<&CancellationToken>) -> Result<File> {
    if cancel.is_none() {
        file.lock()?;
        return Ok(file);
    }
    // A cancelled helper must be able to exit while another process owns the lock.
    loop {
        check_cancelled(cancel)?;
        match file.try_lock() {
            Ok(()) => break,
            Err(std::fs::TryLockError::WouldBlock) => std::thread::sleep(Duration::from_millis(25)),
            Err(std::fs::TryLockError::Error(e)) => return Err(e.into()),
        }
    }
    check_cancelled(cancel)?;
    Ok(file)
}

fn lock(data: &Path, operation: &str, cancel: Option<&CancellationToken>) -> Result<File> {
    use sha2::{Digest, Sha256};
    let dir = data.join("worktree-locks");
    std::fs::create_dir_all(&dir)?;
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(dir.join(format!("{:x}", Sha256::digest(operation.as_bytes()))))?;
    acquire(file, cancel)
}

// All launchers see the same Git admin directory, even with separate journals.
// Serialize gix's occupancy check and registration, never the setup command.
fn repository_lock(common: &Path, cancel: Option<&CancellationToken>) -> Result<File> {
    #[cfg(unix)]
    let file: File = {
        use rustix::fs::{Mode, OFlags, open};
        open(
            common,
            OFlags::RDONLY | OFlags::CLOEXEC | OFlags::DIRECTORY | OFlags::NOFOLLOW,
            Mode::empty(),
        )?.into()
    };
    #[cfg(windows)]
    let file = {
        use std::os::windows::fs::OpenOptionsExt;
        let file = File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .custom_flags(0x00200000)
            .open(common.join("zerune-worktrees.lock"))?;
        ensure!(file.metadata()?.is_file(), "Invalid repository lock");
        file
    };
    acquire(file, cancel)
}

// Bound readiness metadata to a linked registration. Git removes the marker
// with the registration, so a new checkout of the same branch starts clean.
const PENDING: &str = "zerune-incomplete";

fn registration(common: &Path, checkout: &Path) -> Result<Option<Dir>> {
    let private = Repository::open(checkout)?.git_dir()?;
    if private == common {
        return Ok(None);
    }
    ensure!(
        private.parent() == Some(common.join("worktrees").as_path()),
        "Unexpected Git registration"
    );
    let root = Dir::open_ambient_dir(common, cap_std::ambient_authority())?;
    let entries = root.open_dir("worktrees")?;
    let name = private.file_name().context("Invalid Git registration")?;
    Ok(Some(entries.open_dir(name)?))
}

fn mark_pending(common: &Path, checkout: &Path) -> Result<Dir> {
    let admin = registration(common, checkout)?.context("Expected linked worktree")?;
    match admin.create_dir(PENDING) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists
            && admin.symlink_metadata(PENDING)?.is_dir() => {}
        Err(e) => return Err(e.into()),
    }
    Ok(admin)
}

pub(crate) fn create(
    store: &Store,
    data: &Path,
    operation: &str,
    cwd: &Path,
    base: Option<&str>,
    startup: Option<&str>,
) -> Result<Value> {
    create_for(store, data, operation, cwd, Selection::Generated(base), startup)
}

enum Selection<'a> {
    Generated(Option<&'a str>),
    Composer(Target),
    SyntheticJj { base: Option<&'a str>, target: Option<Target> },
    Chat(Target, CancellationToken),
}

/// A chat selects the branch itself. Creating a different ref requires an explicit
/// new name. As in packages/core/src/worktree.ts, anonymous isolation generates one.
pub(crate) async fn create_for_chat(
    db: &Path,
    operation: String,
    cwd: &Path,
    branch: Option<&str>,
    new_branch: Option<&str>,
) -> Result<Value> {
    static WORKERS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);
    let permit = WORKERS.acquire().await?;
    let cancel = CancellationToken::new();
    let _stop = cancel.clone().drop_guard();
    let db = db.to_owned();
    let cwd = cwd.to_owned();
    let target = match (branch, new_branch) {
        (Some(name), None) => Some(Target::Checkout(name.into())),
        (base, Some(name)) => Some(Target::Create { base: base.map(str::to_owned), name: name.into() }),
        (None, None) => None,
    };
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        check_cancelled(Some(&cancel))?;
        let data = db.parent().context("missing sidecar data directory")?.canonicalize()?;
        let store = Store::open(&db)?;
        let target = match target {
            Some(target) => target,
            None => {
                let repo = Repository::open(&cwd)?;
                let mut names = worktree_name::suggestions();
                let name = loop {
                    check_cancelled(Some(&cancel))?;
                    let name = names.next().context("No generated branch names left. Supply newBranch.")?;
                    if repo.local_tip(&name)?.is_none() {
                        break name;
                    }
                };
                Target::Create { base: None, name }
            }
        };
        create_for(&store, &data, &operation, &cwd, Selection::Chat(target, cancel), None)
    }).await?
}

fn reserve_destination(
    parent: &Path,
    stem: &str,
    cancel: Option<&CancellationToken>,
    entry: &mut Entry,
    reserve: &mut dyn FnMut(&Entry) -> Result<bool>,
) -> Result<()> {
    entry.directory = parent.join(stem);
    loop {
        check_cancelled(cancel)?;
        match entry.directory.symlink_metadata() {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                if reserve(entry)? {
                    return Ok(());
                }
            }
            Err(e) => return Err(e.into()),
            Ok(_) => {}
        }
        entry.directory = parent.join(format!("{stem}-{}", uuid::Uuid::new_v4().simple()));
    }
}

fn create_for(
    store: &Store,
    data: &Path,
    operation: &str,
    root: &Path,
    request: Selection<'_>,
    startup: Option<&str>,
) -> Result<Value> {
    let (base, target, cancel) = match &request {
        Selection::Generated(base) | Selection::SyntheticJj { base, target: None } => (*base, None, None),
        Selection::Composer(target) | Selection::SyntheticJj { target: Some(target), .. } => (None, Some(target), None),
        Selection::Chat(target, cancel) => (None, Some(target), Some(cancel)),
    };
    ensure!(!operation.is_empty(), "missing worktree request ID");
    check_cancelled(cancel)?;
    let _guard = lock(data, operation, cancel)?;
    let cwd = root.canonicalize()?;
    if !matches!(request, Selection::Chat(..)) {
        let revision = store.worktree_revision(operation)?;
        if revision.as_deref().is_none_or(|rev| rev.starts_with("jj:")) {
            if matches!(request, Selection::SyntheticJj { .. }) {
                ensure!(root.is_absolute() && cwd.join(".jj").is_dir(), "Expected a jj workspace root");
                let source = Source::discover(&cwd)?.context("Missing jj workspace")?;
                // A synthetic project ID hashes the original spelling, including any path alias.
                return jj::create(store, operation, root, base, target, None, source);
            }
            if let Some(source) = Source::discover(&cwd)? {
                return jj::create(store, operation, &cwd, base, target, startup, source);
            }
            ensure!(revision.is_none(), "Missing original jj workspace");
        }
    }
    let selection = target.map(serde_json::to_string).transpose()?;
    let repo = Repository::open(&cwd)?;
    let common = repo.common_dir()?;
    let branch_guard = repository_lock(&common, cancel)?;
    let mut entry = match store.worktree(operation, &common, &cwd, base, selection.as_deref())? {
        Some(entry) => {
            ensure!(!entry.commit.starts_with("jj:"), "Original checkout was jj");
            entry
        }
        None => {
            // Resolve under the repository lock before reserving a directory. Borrowing
            // never writes an ownership row or runs setup on someone else's checkout.
            if let Selection::Chat(Target::Checkout(branch), _) = &request
                && let Some((directory, dirty)) = repo.branch_checkout(branch)?
            {
                store.ensure_reusable(&common, &directory)?;
                if let Some(admin) = registration(&common, &directory)? {
                    ensure!(
                        matches!(admin.symlink_metadata(PENDING), Err(e) if e.kind() == std::io::ErrorKind::NotFound),
                        "Worktree is not ready for reuse. Check project setup at {}", directory.display()
                    );
                }
                return Ok(json!({
                    "directory":directory, "branch":branch, "worktreeAction":"reused", "dirty":dirty
                }));
            }
            check_cancelled(cancel)?;
            let key = uuid::Uuid::new_v4().simple().to_string();
            let parent = worktree_root(&common)?;
            let (stem, commit) = match target {
                Some(t) => (t.folder_stem(), t.commit(&repo)?),
                None => (key.clone(), repo.resolve(base)?),
            };
            let mut entry = Entry {
                directory: PathBuf::new(),
                key,
                commit,
                phase: Phase::Allocated,
                startup: startup
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned),
            };
            reserve_destination(&parent, &stem, cancel, &mut entry, &mut |entry| {
                store.reserve_worktree(operation, &common, &cwd, base, selection.as_deref(), entry)
            })?;
            entry
        }
    };
    let branch = target.map_or_else(|| format!("rune/{}", entry.key), |t| t.name().to_owned());
    let mut response = json!({"directory":entry.directory,"branch":branch});
    if matches!(request, Selection::Chat(..)) {
        response["worktreeAction"] = json!("created");
        response["dirty"] = json!(false);
    }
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
        let vacant = !entry.directory.try_exists()?;
        // Once checkout starts, finish recording its ownership and readiness.
        if let Err(error) = check_cancelled(cancel) {
            if !resume {
                store.release_reservation(operation, &entry)?;
            }
            return Err(error);
        }
        if let Err(e) = repo.checkout(&entry.directory, checkout, &entry.commit, resume) {
            if vacant && repo.verify(&entry.directory).is_ok() {
                mark_pending(&common, &entry.directory)?;
            }
            store.advance_worktree(operation, &mut entry, Event::Fail(format!("{e:#}")))?;
            return Err(e);
        }
    }
    repo.verify(&entry.directory)?;
    let admin = mark_pending(&common, &entry.directory)?;
    if matches!(entry.phase, Phase::CheckingOut) {
        store.advance_worktree(operation, &mut entry, Event::Created)?;
    }
    if let Some(command) = entry.startup.clone() {
        store.advance_worktree(operation, &mut entry, Event::BeginSetup)?;
        drop(branch_guard);
        if let Err(e) = setup(&command, &cwd, &entry.directory) {
            drop(admin);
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
        repo.verify(&entry.directory)?;
    }
    admin.remove_dir(PENDING)?;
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
