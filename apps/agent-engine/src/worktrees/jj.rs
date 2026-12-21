//! The composer name identifies a workspace. Bookmarks stay with their original changes.
use super::*;
use rune_vcs::workspace::Source;

pub(super) fn create(
    store: &Store,
    operation: &str,
    cwd: &Path,
    base: Option<&str>,
    target: Option<&Target>,
    startup: Option<&str>,
    source: Source,
) -> Result<Value> {
    let selection = target.map(serde_json::to_string).transpose()?;
    let common = source.common();
    let guard = repository_lock(common, None)?;
    let mut entry = match store.worktree(operation, common, cwd, base, selection.as_deref())? {
        Some(entry) => entry,
        None => {
            let key = uuid::Uuid::new_v4().simple().to_string();
            let (name, stem, parent) = match target {
                Some(t @ Target::Create { base, .. }) => {
                    (t.name(), t.folder_stem(), base.as_deref())
                }
                Some(Target::Checkout(bookmark)) => {
                    (key.as_str(), key.clone(), Some(bookmark.as_str()))
                }
                None => (key.as_str(), key.clone(), base),
            };
            let commit = source.resolve(parent, name)?;
            let mut entry = Entry {
                key,
                directory: PathBuf::new(),
                commit,
                phase: Phase::Allocated,
                startup: startup
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned),
            };
            reserve_destination(
                &worktree_root(common)?,
                &stem,
                None,
                &mut entry,
                &mut |entry| {
                    store.reserve_worktree(
                        operation,
                        common,
                        cwd,
                        base,
                        selection.as_deref(),
                        entry,
                    )
                },
            )?;
            entry
        }
    };
    ensure!(entry.commit.starts_with("jj:"), "Original checkout was Git");
    let name = rune_vcs::workspace::name(&entry.directory, &entry.commit)?;
    let result = json!({"directory":entry.directory,"branch":name});
    match &entry.phase {
        Phase::Ready => {
            source.verify(&entry.directory, &entry.commit)?;
            return Ok(result);
        }
        Phase::Failed(error) => bail!("{error}"),
        Phase::Removed => bail!("Workspace already removed"),
        Phase::Allocated => store.advance_worktree(operation, &mut entry, Event::BeginCheckout)?,
        Phase::CheckingOut if !entry.directory.try_exists()? => {}
        _ => bail!(
            "Workspace creation was interrupted. Inspect {}",
            entry.directory.display()
        ),
    }
    let prepare = (|| -> Result<()> {
        source.create(&entry.directory, &entry.commit)?;
        source.verify(&entry.directory, &entry.commit)?;
        store.advance_worktree(operation, &mut entry, Event::Created)?;
        drop(guard);
        if let Some(command) = entry.startup.clone() {
            store.advance_worktree(operation, &mut entry, Event::BeginSetup)?;
            setup(&command, cwd, &entry.directory)?;
            source.verify(&entry.directory, &entry.commit)?;
        }
        Ok(())
    })();
    if let Err(error) = prepare {
        let message = format!("{error:#}. Check {}", entry.directory.display());
        store.advance_worktree(operation, &mut entry, Event::Fail(message.clone()))?;
        bail!("{message}");
    }
    store.advance_worktree(operation, &mut entry, Event::Finish)?;
    Ok(result)
}
