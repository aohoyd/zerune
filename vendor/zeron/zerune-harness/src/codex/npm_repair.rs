use std::path::{Path, PathBuf};

use crate::process::{Command, Stdio};

const MISSING: &str = "Missing optional dependency";
const PACKAGE: &str = "@openai/codex";
const PROBE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Repair {
    NotNeeded,
    Repaired { version: String },
}

pub async fn repair() -> Result<Repair, String> {
    let Some(codex) = super::resolve_codex_executable() else {
        return Ok(Repair::NotNeeded);
    };
    let Some(npm) = crate::adapter_install::find_npm() else {
        return Ok(Repair::NotNeeded);
    };
    let sudo = (std::env::consts::OS != "windows")
        .then(|| crate::executable::find_on_paths("sudo", Vec::new()))
        .flatten();
    let sudo = match sudo {
        Some(sudo) if succeeds(&sudo, &["-n", "true"]).await => Some(sudo),
        _ => None,
    };
    repair_with(&codex, &npm, sudo.as_deref()).await
}

pub(crate) async fn repair_with(
    codex: &Path,
    npm: &Path,
    sudo: Option<&Path>,
) -> Result<Repair, String> {
    match probe(codex).await {
        Probe::Starts | Probe::Fails(_) => return Ok(Repair::NotNeeded),
        Probe::MissingBinary => {}
    }
    let version = installed_version(codex).unwrap_or_else(|| "latest".into());
    let spec = format!("{PACKAGE}@{version}");
    let prefix = global_prefix(codex).map(|prefix| prefix.to_string_lossy().into_owned());
    let mut args = vec!["install", "-g"];
    if let Some(prefix) = &prefix {
        args.extend(["--prefix", prefix.as_str()]);
    }
    args.extend([
        "--include=optional",
        "--no-audit",
        "--no-fund",
        spec.as_str(),
    ]);
    let (program, lead) = npm_launch(npm);
    let args: Vec<OsArg> = args
        .iter()
        .map(|arg| OsArg::Str((*arg).to_string()))
        .collect();
    let mut output = run_args(&program, &lead, &args).await?;
    if !output.status.success()
        && let Some(sudo) = sudo
        && permission_denied(&output)
    {
        let mut with_npm = vec![OsArg::Path(program.clone())];
        with_npm.extend(lead.iter().cloned());
        with_npm.extend(args.iter().cloned());
        output = run_args(sudo, &[OsArg::Str("-n".into())], &with_npm).await?;
    }
    if !output.status.success() {
        return Err(format!(
            "reinstalling {spec} failed: {}",
            tail(&String::from_utf8_lossy(&output.stderr))
        ));
    }
    match probe(codex).await {
        Probe::Starts => Ok(Repair::Repaired { version }),
        Probe::MissingBinary => Err(format!("{spec} still has no native binary")),
        Probe::Fails(error) => Err(format!("Codex still can't start: {error}")),
    }
}

enum Probe {
    Starts,
    MissingBinary,
    Fails(String),
}

async fn probe(codex: &Path) -> Probe {
    let output = tokio::time::timeout(PROBE_TIMEOUT, command(codex).arg("--version").output())
        .await
        .unwrap_or_else(|_| Err(std::io::Error::other("`codex --version` timed out")));
    match output {
        Ok(out) if out.status.success() => Probe::Starts,
        Ok(out) => {
            let stderr = String::from_utf8_lossy(&out.stderr);
            if stderr.contains(MISSING) {
                Probe::MissingBinary
            } else {
                Probe::Fails(tail(&stderr))
            }
        }
        Err(err) => Probe::Fails(err.to_string()),
    }
}

fn installed_version(codex: &Path) -> Option<String> {
    let linked = std::fs::canonicalize(codex)
        .ok()
        .and_then(|script| Some(script.parent()?.parent()?.join("package.json")));
    let beside = codex.parent().map(|dir| {
        dir.join("node_modules")
            .join("@openai")
            .join("codex")
            .join("package.json")
    });
    linked
        .into_iter()
        .chain(beside)
        .find_map(|manifest| package_version(&manifest))
}

fn package_version(manifest: &Path) -> Option<String> {
    let value: serde_json::Value = serde_json::from_slice(&std::fs::read(manifest).ok()?).ok()?;
    if value["name"] != PACKAGE {
        return None;
    }
    let version = value["version"].as_str()?;
    version
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '+'))
        .then(|| version.to_string())
}

fn global_prefix(codex: &Path) -> Option<PathBuf> {
    let script = super::plain_executable(std::fs::canonicalize(codex).ok()?);
    if let Some(node_modules) = script
        .ancestors()
        .find(|dir| dir.file_name().is_some_and(|name| name == "node_modules"))
    {
        let parent = node_modules.parent()?;
        return Some(match parent.file_name() {
            Some(name) if name == "lib" && !cfg!(windows) => parent.parent()?.to_path_buf(),
            _ => parent.to_path_buf(),
        });
    }
    let dir = script.parent()?;
    dir.join("node_modules")
        .join("@openai")
        .join("codex")
        .is_dir()
        .then(|| dir.to_path_buf())
}

fn permission_denied(output: &std::process::Output) -> bool {
    let stderr = String::from_utf8_lossy(&output.stderr);
    stderr.contains("EACCES") || stderr.contains("EPERM") || stderr.contains("permission denied")
}

#[derive(Clone)]
enum OsArg {
    Str(String),
    Path(PathBuf),
}

fn npm_launch(npm: &Path) -> (PathBuf, Vec<OsArg>) {
    let script = npm
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("js"));
    if !script {
        return (npm.to_path_buf(), Vec::new());
    }
    let node_name = if cfg!(windows) { "node.exe" } else { "node" };
    let node = npm
        .ancestors()
        .nth(4)
        .map(|root| root.join(node_name))
        .filter(|node| node.is_file())
        .or_else(|| crate::executable::find_on_paths("node", Vec::new()))
        .unwrap_or_else(|| PathBuf::from(node_name));
    (node, vec![OsArg::Path(npm.to_path_buf())])
}

async fn run_args(
    program: &Path,
    lead: &[OsArg],
    args: &[OsArg],
) -> Result<std::process::Output, String> {
    let mut cmd = command(program);
    for arg in lead.iter().chain(args) {
        match arg {
            OsArg::Str(s) => cmd.arg(s),
            OsArg::Path(p) => cmd.arg(p),
        };
    }
    tokio::time::timeout(std::time::Duration::from_secs(300), cmd.output())
        .await
        .map_err(|_| format!("{} timed out", program.display()))?
        .map_err(|err| format!("{}: {err}", program.display()))
}

async fn succeeds(program: &Path, args: &[&str]) -> bool {
    tokio::time::timeout(PROBE_TIMEOUT, command(program).args(args).output())
        .await
        .is_ok_and(|out| out.is_ok_and(|out| out.status.success()))
}

fn command(program: &Path) -> Command {
    let mut cmd = Command::new(program);
    cmd.stdin(Stdio::null()).kill_on_drop(true);
    cmd
}

fn tail(text: &str) -> String {
    let text = text.trim();
    let start = text.char_indices().rev().nth(399).map_or(0, |(i, _)| i);
    text[start..].to_string()
}
