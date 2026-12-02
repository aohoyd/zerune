//! Preserves desktop browser logins across the launcher rename.

use std::path::{Path, PathBuf};

pub(crate) fn profile_dir_for(root: &Path, exe: &Path) -> PathBuf {
    let profile = |path: &Path| browser_pane::profile::profile_dir_for(root, path);
    let current = profile(exe);
    let launcher = if cfg!(windows) { "zerune.exe" } else { "zerune" };
    if exe.file_name() != Some(launcher.as_ref()) {
        return current;
    }
    // Browser logins predate the rename. Keep using the previous profile when it exists.
    let previous_name = if cfg!(windows) {
        "opencode-desktop.exe"
    } else if exe.ends_with("usr/bin/zerune") {
        "opencode-rune"
    } else {
        "opencode-desktop"
    };
    let previous = profile(&exe.with_file_name(previous_name));
    if previous.is_dir() {
        return previous;
    }
    #[cfg(target_os = "macos")]
    if exe.ends_with("Contents/MacOS/zerune")
        && let Some(bundle) = exe.ancestors().nth(3)
        && let Some(suffix) = bundle
            .file_name()
            .and_then(|name| name.to_str())
            .and_then(|name| name.strip_prefix("Zerune"))
    {
        let old_bundle = bundle.with_file_name(format!("OpenCode (Rune){suffix}"));
        let previous = profile(&old_bundle.join("Contents/MacOS/opencode-desktop"));
        if previous.is_dir() {
            return previous;
        }
    }
    current
}
