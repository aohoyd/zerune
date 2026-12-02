//! Shortcut compatibility for installs that still have links to the pre-rename launcher.

use std::path::Path;

use crate::{EXE, LEGACY_EXE, Product};

use super::{link_name, same_path};
use rune_update::win_install::{folders, shortcut};

/// Returns false when the shortcut name belongs to something outside this installation.
pub(super) fn write_if_available(link: &Path, p: &Product, root: &Path, workdir: &Path) -> Result<bool, String> {
    let exe = root.join(EXE);
    match std::fs::symlink_metadata(link) {
        Ok(meta) if meta.is_file() && shortcut::target_of(link)
            .is_some_and(|target| same_path(&target, &exe) || same_path(&target, &root.join(LEGACY_EXE))) => {}
        Ok(_) => return Ok(false),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(format!("{}: {e}", link.display())),
    }
    shortcut::create(link, &exe, p.id(), Some(&p.toast_activator()), p.name(), workdir)?;
    Ok(true)
}

/// Recreate only links that still point to this installation's legacy launcher.
pub(super) fn migrate(p: &Product, root: &Path) -> Result<(), String> {
    let old_name = format!("{}.lnk", p.legacy_name());
    let old_exe = root.join(LEGACY_EXE);
    let workdir = folders::profile().unwrap_or_else(|| root.to_owned());
    for dir in [folders::programs(), folders::desktop()].into_iter().flatten() {
        let old = dir.join(&old_name);
        if shortcut::target_of(&old).is_some_and(|target| same_path(&target, &old_exe)) {
            let new = dir.join(link_name(p));
            if write_if_available(&new, p, root, &workdir)? && !same_path(&old, &new) {
                std::fs::remove_file(&old).map_err(|e| format!("{}: {e}", old.display()))?;
            }
        }
    }
    Ok(())
}

pub(super) fn remove(p: &Product, root: &Path, done: &mut Vec<String>) {
    let exe = root.join(EXE);
    let old_exe = root.join(LEGACY_EXE);
    let current_name = link_name(p);
    let old_name = format!("{}.lnk", p.legacy_name());
    let folders = [folders::programs(), folders::desktop(), folders::taskbar_pins()];
    for dir in folders.into_iter().flatten() {
        for name in [&current_name, &old_name] {
            let link = dir.join(name);
            let ours = shortcut::target_of(&link)
                .is_some_and(|target| same_path(&target, &exe) || same_path(&target, &old_exe));
            if ours && std::fs::remove_file(&link).is_ok() {
                done.push(format!("removed {}", link.display()));
            }
        }
    }
}
