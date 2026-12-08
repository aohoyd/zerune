//! Upgrade a local journal before boot packets, tabs, or the ownership index read persisted IDs.
use std::path::{Path, PathBuf};
use std::process::Command;

pub(crate) fn pending() -> Option<PathBuf> {
    if !crate::attended() || crate::arg("--fixture").is_some() || crate::demo::requested() {
        return None;
    }
    let db = super::connection::database()?;
    (db.is_file() && !db.with_added_extension("ids-v1").is_file()).then_some(db)
}

pub(crate) fn run(db: &Path) -> Result<(), String> {
    let exe = super::connection::executable().ok_or("missing agent engine")?;
    let desktop = std::env::current_exe().map_err(|e| e.to_string())?;
    let result = Command::new(exe)
        .arg("migrate-session-ids")
        .arg(db)
        .arg(desktop)
        .output()
        .map_err(|e| e.to_string())?;
    if result.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&result.stderr).into_owned())
    }
}

/// Separate process because the storage journal and lease live for the lifetime of their
/// process. A clean open reconciles crash-kept drafts before the engine renames document keys.
pub(crate) fn recover_drafts() -> bool {
    if std::env::args_os().nth(1).as_deref()
        != Some(std::ffi::OsStr::new("--recover-session-drafts"))
    {
        return false;
    }
    let Some(db) = std::env::args_os().nth(2) else {
        std::process::exit(1);
    };
    let (storage, report) = opencode_storage::Storage::open(
        opencode_storage::StorageConfig::native(PathBuf::from(db), crate::wall_ms),
    );
    let closed = storage.close();
    if let Some(error) = report.error {
        eprintln!("Draft recovery failed: {error}");
        std::process::exit(1);
    }
    if report.damaged.is_some() || closed.timed_out {
        eprintln!("Draft recovery could not confirm a durable close");
        std::process::exit(1);
    }
    true
}

pub(crate) fn finish(upgrade: Option<PathBuf>) -> bool {
    if let Some(db) = upgrade {
        while let Err(error) = run(&db) {
            eprintln!("Could not migrate local agent sessions: {error}");
            if crate::headless() || rune::MessageDialog::error("Could not upgrade local agent sessions")
                .detail(error).ok_cancel("Retry", "Quit").show() != Some(0) { return false; }
        }
        crate::storage::start();
    }
    super::load_ownership();
    true
}
