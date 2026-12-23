//! macOS session shortcut. Keep the project and file together as in
//! packages/desktop/features/open-in/src/lib.rs. LaunchServices treats a
//! line suffix as part of the filename, so use the selected bundle's CLI.
use super::{APPS, Launcher, Mac, OpenApp, OpenInHost, can_open, icons, open_current};
use std::path::PathBuf;
use std::process::{Command, Stdio};

pub struct ReviewFile {
    pub(super) app: &'static OpenApp,
    pub(super) root: String,
    pub(super) path: String,
    bundle: Option<PathBuf>,
    cli: &'static str,
    line: Option<u32>,
}

pub fn open_session(host: &mut dyn OpenInHost, review: Option<(String, Option<u32>)>) {
    if !can_open(host) || host.open_in().busy() {
        return;
    }
    let current = host.open_in().current();
    let Some((relative, line)) = review else {
        return open_current(host, "", false, false);
    };
    let cli = match current {
        "zed" | "zed-preview" => "Contents/MacOS/cli",
        "winc" => "Contents/MacOS/winc",
        "vscode" => "Contents/Resources/app/bin/code",
        _ => return open_current(host, "", false, false),
    };
    let Some(app) = APPS.iter().find(|a| a.id == current) else {
        return;
    };
    let Some(root) = host.active_session_physical_directory() else {
        return;
    };
    let file = ReviewFile {
        app,
        cli,
        bundle: host.open_in().bundle_paths.get(app.id).cloned(),
        path: format!("{}/{relative}", root.trim_end_matches('/')),
        root,
        line,
    };
    host.open_in_mut()
        .start_launch(move |launcher| launcher.open_review(file));
}

impl ReviewFile {
    pub(super) fn open(self) -> Result<(), String> {
        let Self {
            app,
            root,
            path,
            bundle,
            cli,
            line,
        } = self;
        // A deletion or a remote comparison can have no local file. Never let
        // the CLI create a missing file or follow a link outside the workspace.
        let Some(file) = browser_policy::verify_local_path(&path)
            .ok()
            .filter(|file| !file.is_dir && super::verified_root(Some(&root), &file.path).is_some())
        else {
            return Mac.open(&root, None, Some(app.open_with));
        };
        let recorded = match line {
            Some(n) => harness_log::record(
                "openIn",
                &[
                    ("path", &file.path),
                    ("root", &root),
                    ("app", app.open_with),
                    ("line", &n.to_string()),
                ],
            ),
            None => super::record_open(&file.path, Some(&root), app.open_with),
        };
        if recorded || rune::is_headless() {
            return Ok(());
        }

        // A remembered choice is usable before background detection finishes.
        let bundle = bundle
            .or_else(|| {
                icons::detect_macos(&[app.open_with])
                    .bundle_paths
                    .remove(app.id)
            })
            .ok_or_else(|| format!("{} isn't installed", super::label_of(app.id)))?;
        let mut command = Command::new(bundle.join(cli));
        command.arg(root);
        if let Some(line) = line {
            if app.id == "vscode" {
                command.arg("--goto");
            }
            command.arg(format!("{}:{line}", file.path));
        } else {
            command.arg(file.path);
        }
        command
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        if app.id != "winc" {
            let name = super::label_of(app.id);
            let status = command
                .status()
                .map_err(|e| format!("{name} launcher failed ({e})"))?;
            if !status.success() {
                return Err(format!("{name} launcher failed ({status})"));
            }
            return Ok(());
        }
        // Winc can become the editor process itself on a cold launch.
        let mut child = command.spawn().map_err(|e| e.to_string())?;
        drop(
            std::thread::Builder::new()
                .name("open-in-reap".into())
                .spawn(move || {
                    drop(child.wait());
                }),
        );
        Ok(())
    }
}
