//! OpenCode (Rune) Windows install registration, legacy Rune adoption, and `opencode://`
//! hand-back layered over `rune_update::win_install`.

use std::path::{Path, PathBuf};
use std::time::Duration;

use rune_update::handoff::windows::PublishFailure;
pub use rune_update::tx::InstallLock;
use rune_update::tx::windows as tx_win;
use rune_update::win_install as ru;
use windows_registry::CURRENT_USER;

use crate::product::LEGACY_RUNE_ID;
use crate::{DEV_ID, DLL, EXE, LOCAL_ID, OPENCODE_SCHEME, Product, STABLE_ID};

mod electron;
mod location;

pub use location::InstallLocation;
pub use ru::folders::{documents, downloads, local_app_data, protected_folders, roaming_app_data};
use ru::scheme::same_path;
pub use ru::{
    Identity, LEGACY_READY_GRACE, RECEIPT, ReadyOwner, ReadySweepContext, StageReceipt,
    clear_stage_receipt, close_running, file_sha256, is_superseded_version, parse_ready_owner,
    process_gone, raw_command_line, read_stage_receipt, remove_dir, running_under,
    should_retire_legacy_staged, should_retire_ready, stage_receipt_path, strip_prefix_ci,
    write_stage_receipt,
};
pub use tx_win::is_dir_hold_error;

fn default_receipt_spec() -> ru::ProductSpec {
    Product::from_build(
        option_env!("OPENCODE_RUNE_WINDOW_TITLE"),
        option_env!("OPENCODE_RUNE_BUNDLE_ID"),
        option_env!("OPENCODE_RUNE_BUILD_CHANNEL"),
        option_env!("OPENCODE_RUNE_URL_SCHEME"),
        "",
    )
    .to_spec()
}

pub fn bundle_version(dir: &Path) -> Option<String> {
    ru::bundle_version(dir, EXE, Some(DLL))
}

/// Acquires the exclusive sibling install lock (`.{root_name}.install.lock`) shared with
/// `rune-update` so standalone setup swaps cannot race with an in-app update supervisor.
pub fn acquire_install_lock(root: &Path, blocking: bool) -> Result<InstallLock, String> {
    InstallLock::acquire(root, blocking).map_err(|e| e.to_string())
}

/// Replaces the contents of `root` in place from `staged` (evacuating the prior bundle to `old`)
/// when an external directory handle prevents renaming `root` itself.
///
/// Retries brief sharing/lock holds while `root` remains intact or cleanly rolled back, and runs
/// Win32 holder diagnostics once on final failure. Returns `Err((diagnostic, restored))` where
/// `restored` is `false` only when rollback could not restore `root` (meaning `old` must be kept).
pub fn replace_root_dir(
    root: &Path,
    staged: &Path,
    old: &Path,
    exe_name: &str,
    companion_dll: Option<&str>,
) -> Result<(), (String, bool)> {
    const RETRY_TRIES: usize = 20;
    let mut attempt = 0;
    loop {
        match tx_win::publish_inplace(root, staged, old, Some(exe_name), companion_dll) {
            Ok(()) => return Ok(()),
            Err((err, status)) => {
                let restored = !matches!(status, PublishFailure::Unrestored);
                attempt += 1;
                if restored && attempt < RETRY_TRIES && tx_win::is_dir_hold_error(&err.io) {
                    std::thread::sleep(Duration::from_millis(250));
                    continue;
                }
                let diag = tx_win::format_publish_error(
                    err.phase,
                    &err.path,
                    root,
                    exe_name,
                    companion_dll,
                    &err.io,
                );
                return Err((diag, restored));
            }
        }
    }
}

pub fn write_receipt(root: &Path) -> Result<(), String> {
    ru::write_receipt(&default_receipt_spec(), root)
}

pub fn has_receipt(root: &Path) -> bool {
    ru::has_receipt(&default_receipt_spec(), root)
}

pub fn installed_by_setup(root: &Path) -> bool {
    ru::installed_by_setup(&default_receipt_spec(), root)
}

pub fn default_root(p: &Product) -> Option<PathBuf> {
    ru::default_root(&p.to_spec())
}

pub fn other_installs(p: &Product) -> Vec<String> {
    let Ok(key) = CURRENT_USER.open(ru::UNINSTALL_KEY) else {
        return Vec::new();
    };
    let Ok(names) = key.keys() else {
        return Vec::new();
    };
    names
        .filter(|name| name != p.id() && in_opencode_family(name))
        .collect()
}

pub(super) fn in_opencode_family(name: &str) -> bool {
    name == STABLE_ID
        || name
            .strip_prefix("ai.opencode.desktop.")
            .is_some_and(|rest| !rest.is_empty())
        || name
            .strip_prefix(LEGACY_RUNE_ID)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))
}

pub(super) fn entry_at(root: &Path) -> bool {
    let Ok(key) = CURRENT_USER.open(ru::UNINSTALL_KEY) else {
        return false;
    };
    let Ok(names) = key.keys() else {
        return false;
    };
    names.filter(|name| in_opencode_family(name)).any(|name| {
        key.open(&name)
            .and_then(|entry| entry.get_string("InstallLocation"))
            .is_ok_and(|location| same_path(Path::new(&location), root))
    })
}

pub fn installed_root(p: &Product) -> Option<PathBuf> {
    ru::registry::entry_root(p.id())
}

pub fn registered_product_for_root(p: &Product, root: &Path) -> Option<Product> {
    if installed_root(p)
        .as_deref()
        .is_some_and(|r| same_path(r, root))
    {
        return Some(p.clone());
    }
    if p.id() == DEV_ID
        && ru::registry::entry_root(LEGACY_RUNE_ID)
            .as_deref()
            .is_some_and(|r| same_path(r, root))
    {
        return Some(legacy_rune_product(p.version()));
    }
    None
}

fn legacy_rune_product(version: &str) -> Product {
    Product::from_build(
        Some("OpenCode (Rune)"),
        Some(LEGACY_RUNE_ID),
        Some("dev"),
        Some("opencode-rune"),
        version,
    )
}

fn hand_back_legacy_scheme(p: &Product) -> Option<String> {
    if p.scheme().eq_ignore_ascii_case(OPENCODE_SCHEME) {
        return None;
    }
    hand_back_opencode()
}

pub fn register(p: &Product, root: &Path, desktop_shortcut: bool) -> Result<Vec<String>, String> {
    let spec = p.to_spec();
    ru::register(&spec, root, desktop_shortcut)?;
    let done: Vec<String> = hand_back_legacy_scheme(p).into_iter().collect();
    if !done.is_empty() {
        ru::folders::associations_changed();
    }
    let clsid = p.toast_activator();
    let workdir = folders::profile().unwrap_or_else(|| root.to_path_buf());
    let start = folders::programs().ok_or("no Start menu folder")?.join(link_name(p));
    shortcut::create(&start, &exe, p.id(), Some(clsid.as_str()), p.name(), &workdir)?;
    if desktop_shortcut {
        let desktop = folders::desktop().ok_or("no Desktop folder")?.join(link_name(p));
        shortcut::create(&desktop, &exe, p.id(), Some(clsid.as_str()), p.name(), &workdir)?;
    }
    migrate_shortcuts(p, root)?;
    registry::write_entry(p, root, size_kb(root))?;
    registry::write_scheme(p.scheme(), p.name(), &exe)?;
    registry::write_identity(p, root)?;
    let done = hand_back_legacy_scheme(p).into_iter().collect();
    folders::associations_changed();
    Ok(done)
}

enum RefreshOwner {
    RegisteredHere,
    AdoptLegacyRune,
    CoexistWithLegacyRune,
    Unregistered,
}

fn classify_refresh_owner(p: &Product, root: &Path) -> RefreshOwner {
    let dev_root = installed_root(p);
    if dev_root.as_deref().is_some_and(|r| same_path(r, root)) {
        return RefreshOwner::RegisteredHere;
    }
    migrate_shortcuts(p, root)?;
    registry::write_scheme(p.scheme(), p.name(), &root.join(EXE))?;
    registry::write_entry(p, root, size_kb(root))?;
    registry::write_identity(p, root)?;
    let exe = root.join(EXE);
    if exe.is_file()
        && let Some(dir) = ru::folders::taskbar_pins()
        && let Ok(entries) = std::fs::read_dir(&dir)
    {
        let clsid = p.toast_activator();
        let workdir = ru::folders::profile().unwrap_or_else(|| root.to_path_buf());
        for entry in entries.flatten() {
            let path = entry.path();
            if path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("lnk"))
                && ru::shortcut::target_of(&path).is_some_and(|t| same_path(&t, &exe))
                && let Err(e) = ru::shortcut::create(
                    &path,
                    &exe,
                    p.id(),
                    Some(clsid.as_str()),
                    p.name(),
                    &workdir,
                )
            {
                done.push(format!("legacy migration warning: {e}"));
            }
        }
    }
    let done: Vec<String> = hand_back_legacy_scheme(p).into_iter().collect();
    if !done.is_empty() || refreshed_links {
        folders::associations_changed();
    }
    Ok(done)
}

/// Where a running copy stands: the registered install (`root` is its folder), which the setup
/// named for toasts, or another copy (a zip, a build folder, a harness run). It only reads: a
/// launch writes no registration, so a copy's toasts show under whatever the setup (or, for a
/// proof, its script) registered for its id. Call it off the UI thread, after the first frame.
pub fn settle_identity(p: &Product, root: &Path) -> Identity {
    if installed_root(p).is_some_and(|r| same_path(&r, root)) {
        return Identity::Installed;
    }
    Identity::Copy
}

/// The registered install's URL scheme, put back when it went missing or now starts another
/// program, as OpenCode Desktop registers its scheme at every launch
/// (`app.setAsDefaultProtocolClient`) besides its installer. Only the install the uninstall entry
/// names writes it, under its own name and outside a scratch `RUNE_DIRS_ROOT` run: another copy
/// (a zip, a build folder, a harness run, the exe renamed) never touches the user's registration
/// (`scheme::may_write_scheme`). Returns what it changed, for the log. Call it off the UI thread.
pub fn repair_scheme(p: &Product, root: &Path) -> Option<String> {
    let exe = root.join(EXE);
    let running = std::env::current_exe().ok();
    let dirs_root = std::env::var_os("RUNE_DIRS_ROOT");
    let entry_root = installed_root(p);
    let command = registry::scheme_command(p.scheme());
    let write = SchemeWrite {
        exe_name: running.as_deref().and_then(Path::file_name),
        dirs_root: dirs_root.as_deref(),
        entry_root: entry_root.as_deref(),
        root,
        exe_present: exe.is_file(),
        command: command.as_deref(),
    };
    if !may_write_scheme(&write) {
        return None;
    }
    registry::write_scheme(p.scheme(), p.name(), &exe).ok()?;
    folders::associations_changed();
    Some(format!("pointed {}:// at {}", p.scheme(), exe.display()))
}

/// What `settle_identity` found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Identity {
    /// The registered install: its scheme and toast identity are the setup's.
    Installed,
    /// Another copy.
    Copy,
}

/// Takes away everything `register` wrote outside `root`: the shortcuts (and a taskbar pin to the
/// app), the uninstall entry, the app's scheme while it still points into `root`, `opencode://`
/// when an earlier build had taken it, and the notification identity and toasts. Returns what it
/// changed, for the log.
pub fn unregister(p: &Product, root: &Path) -> Vec<String> {
    let mut done = Vec::new();
    let exe = root.join(EXE);
    let links = [folders::programs(), folders::desktop(), folders::taskbar_pins()];
    for link in links.into_iter().flatten().flat_map(|dir| [dir.join(link_name(p)), dir.join(format!("{}.lnk", p.legacy_name()))]) {
        let ours = shortcut::target_of(&link).is_some_and(|t| same_path(&t, &exe) || same_path(&t, &root.join(crate::LEGACY_EXE)));
        if ours && std::fs::remove_file(&link).is_ok() {
            done.push(format!("removed {}", link.display()));
        }
    }
    done.extend(registry::remove_entry(p));
    done.extend(registry::remove_scheme_if_ours(p.scheme(), root));
    done.extend(hand_back_legacy_scheme(p));
    done.extend(registry::remove_identity(p));
    if clear_notifications(p) {
        done.push(format!("cleared {}'s notifications from the notification center", p.id()));
    }
    folders::associations_changed();
    done
}

fn refresh_registered(p: &Product, root: &Path) -> Result<Vec<String>, String> {
    let refreshed = ru::refresh(&p.to_spec(), root)?;
    let done: Vec<String> = if refreshed {
        hand_back_legacy_scheme(p).into_iter().collect()
    } else {
        Vec::new()
    };
    if !done.is_empty() {
        ru::folders::associations_changed();
    }
    Ok(done)
}

pub fn refresh(p: &Product, root: &Path) -> Result<Vec<String>, String> {
    match classify_refresh_owner(p, root) {
        RefreshOwner::RegisteredHere => refresh_registered(p, root),
        RefreshOwner::AdoptLegacyRune => {
            let exe = root.join(EXE);
            let legacy = legacy_rune_product(p.version());
            let had_desktop_link = ru::folders::desktop()
                .map(|dir| dir.join(link_name(&legacy)))
                .is_some_and(|link| {
                    ru::shortcut::target_of(&link).is_some_and(|t| same_path(&t, &exe))
                });
            let mut done = register(p, root, had_desktop_link)?;
            done.extend(retire_legacy_rune(p, root));
            Ok(done)
        }
        RefreshOwner::CoexistWithLegacyRune => {
            refresh_registered(&legacy_rune_product(p.version()), root)
        }
        RefreshOwner::Unregistered => Ok(Vec::new()),
    }
}

pub fn settle_identity(p: &Product, root: &Path) -> Identity {
    ru::settle_identity(&p.to_spec(), root)
}

pub fn repair_scheme(p: &Product, root: &Path) -> Option<String> {
    ru::repair_scheme(&p.to_spec(), root)
}

pub fn unregister(p: &Product, root: &Path) -> Vec<String> {
    let mut done = ru::unregister(&p.to_spec(), root);
    let scheme_path = format!(r"Software\Classes\{}", p.scheme());
    if p.scheme().eq_ignore_ascii_case(OPENCODE_SCHEME)
        && done.iter().any(|line| line.contains(&scheme_path))
    {
        done.extend(restore_opencode_if_missing());
    }
    done.extend(hand_back_legacy_scheme(p));
    ru::folders::associations_changed();
    done
}

pub(super) fn link_name(p: &Product) -> String {
    if p.id() == LOCAL_ID {
        format!("{} (Local).lnk", p.name())
    } else {
        format!("{}.lnk", p.name())
    }
}

fn live_registered_exe(id: &str) -> Option<PathBuf> {
    ru::registry::entry_root(id)
        .filter(|root| root.is_absolute())
        .map(|root| root.join(EXE))
        .filter(|exe| exe.is_file())
}

fn write_opencode_fallback() -> Option<(PathBuf, bool)> {
    let path = format!(r"Software\Classes\{OPENCODE_SCHEME}");
    if let Some(exe) = live_registered_exe(STABLE_ID) {
        let ok =
            ru::registry::write_scheme(OPENCODE_SCHEME, crate::default_name(Some("stable")), &exe)
                .is_ok();
        return Some((exe, ok));
    }
    if let Some(exe) = live_registered_exe(DEV_ID) {
        let ok =
            ru::registry::write_scheme(OPENCODE_SCHEME, crate::default_name(Some("dev")), &exe)
                .is_ok();
        return Some((exe, ok));
    }
    let official = opencode_desktop()?;
    let key = CURRENT_USER.create(&path).ok()?;
    let ok = key.set_string("", format!("URL:{OPENCODE_SCHEME}")).is_ok()
        && key.set_string("URL Protocol", "").is_ok()
        && key
            .create(r"shell\open\command")
            .and_then(|k| k.set_string("", format!("\"{}\" \"%1\"", official.display())))
            .is_ok();
    Some((official, ok))
}

fn restore_opencode_if_missing() -> Option<String> {
    if ru::registry::scheme_command(OPENCODE_SCHEME).is_some() {
        return None;
    }
    let path = format!(r"Software\Classes\{OPENCODE_SCHEME}");
    let (target, written) = write_opencode_fallback()?;
    Some(if written {
        format!("handed HKCU\\{path} back to {}", target.display())
    } else {
        format!("couldn't point HKCU\\{path} at {}", target.display())
    })
}

fn hand_back_opencode() -> Option<String> {
    let path = format!(r"Software\Classes\{OPENCODE_SCHEME}");
    let command = CURRENT_USER
        .open(format!(r"{path}\shell\open\command"))
        .ok()?
        .get_string("")
        .ok()?;
    let program = PathBuf::from(
        command
            .trim_start()
            .trim_start_matches('"')
            .split('"')
            .next()
            .unwrap_or_default()
            .trim(),
    );
    let ours = program
        .file_name()
        .is_some_and(|n| n.to_string_lossy().eq_ignore_ascii_case(EXE));
    let stable_exe = live_registered_exe(STABLE_ID);
    let dev_exe = live_registered_exe(DEV_ID);
    if program.is_file() {
        if !ours {
            return None;
        }
        if stable_exe
            .as_deref()
            .is_some_and(|exe| same_path(&program, exe))
            || dev_exe
                .as_deref()
                .is_some_and(|exe| same_path(&program, exe))
        {
            return None;
        }
    }
    CURRENT_USER.remove_tree(&path).ok()?;
    let Some((target, written)) = write_opencode_fallback() else {
        return Some(format!(
            "removed HKCU\\{path} (it started {})",
            program.display()
        ));
    };
    Some(if written {
        format!(
            "handed HKCU\\{path} back to {} (it started {})",
            target.display(),
            program.display()
        )
    } else {
        format!(
            "removed HKCU\\{path}; couldn't point it at {}",
            target.display()
        )
    })
}

/// Recreate only links that still point to this installation's legacy launcher.
fn migrate_shortcuts(p: &Product, root: &Path) -> Result<(), String> {
    let old_name = format!("{}.lnk", p.legacy_name());
    let old_exe = root.join(crate::LEGACY_EXE);
    let workdir = folders::profile().unwrap_or_else(|| root.to_owned());
    for dir in [folders::programs(), folders::desktop()].into_iter().flatten() {
        let old = dir.join(&old_name);
        if shortcut::target_of(&old).is_some_and(|target| same_path(&target, &old_exe)) {
            let new = dir.join(link_name(p));
            shortcut::create(&new, &root.join(EXE), p.id(), p.name(), &workdir)?;
            if old != new {
                std::fs::remove_file(&old).map_err(|e| format!("{}: {e}", old.display()))?;
            }
        }
    }
    Ok(())
}

fn link_name(p: &Product) -> String {
    format!("{}.lnk", p.name())
}

/// What the install takes on disk, for Apps & features.
fn size_kb(root: &Path) -> u32 {
    fn walk(dir: &Path) -> u64 {
        std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| match e.file_type() {
                Ok(ft) if ft.is_symlink() => 0,
                Ok(ft) if ft.is_dir() => walk(&e.path()),
                Ok(_) => e.metadata().map_or(0, |m| m.len()),
                Err(_) => 0,
            })
            .sum()
    }
    u32::try_from(walk(root) / 1024).unwrap_or(u32::MAX)
}
