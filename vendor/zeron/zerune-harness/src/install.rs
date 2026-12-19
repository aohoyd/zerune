use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, Mutex, OnceLock, PoisonError},
    time::Duration,
};

use tokio::io::{AsyncRead, AsyncReadExt};
use zerune_proto::HarnessId;

use crate::{
    CancellationToken, Harness, HarnessError, StderrTail,
    process::{Command, Stdio},
};

const DEADLINE: Duration = Duration::from_secs(15 * 60);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Platform {
    Unix,
    Mac,
    Windows,
}
impl Platform {
    fn current() -> Self {
        if cfg!(windows) {
            Self::Windows
        } else if cfg!(target_os = "macos") {
            Self::Mac
        } else {
            Self::Unix
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Method {
    Archive,
    Shell(&'static str, &'static str),
    Npm(&'static str, bool),
    PowerShell(&'static str),
    Brew,
}

fn methods(id: HarnessId, platform: Platform) -> Vec<Method> {
    use HarnessId::*;
    use Method::*;
    let windows = platform == Platform::Windows;
    match id {
        Mock | Registry(_) | Unrecognized(_) => vec![],
        Fx if windows => vec![],
        Fx => vec![Shell("curl -fsSL https://fx.sh/setup.sh | bash", "bash")],
        Antigravity => vec![Archive],
        Muse if windows => vec![PowerShell("irm https://dev.meta.ai/install.ps1 | iex")],
        Muse => vec![Shell("curl -fsSL https://dev.meta.ai/install.sh | bash", "bash")],
        ClaudeCode if windows => vec![PowerShell("irm https://claude.ai/install.ps1 | iex")],
        ClaudeCode => vec![Shell(
            "curl -fsSL https://claude.ai/install.sh | bash",
            "bash",
        )],
        Codex if windows => vec![
            PowerShell("irm https://chatgpt.com/codex/install.ps1 | iex"),
            Npm("@openai/codex", false),
        ],
        Codex => vec![
            Shell("curl -fsSL https://chatgpt.com/codex/install.sh | sh", "sh"),
            Npm("@openai/codex", false),
        ],
        Cursor if windows => vec![PowerShell(
            "irm 'https://cursor.com/install?win32=true' | iex",
        )],
        Cursor => vec![Shell("curl https://cursor.com/install -fsS | bash", "bash")],
        Opencode if windows => vec![Npm("@opencode/cli", false)],
        Opencode => vec![
            Shell("curl -fsSL https://opencode.ai/install | bash", "bash"),
            Npm("@opencode/cli", false),
        ],
        Pi if windows => vec![Npm("@earendil-works/pi-coding-agent", true)],
        Pi => vec![
            Shell("curl -fsSL https://pi.dev/install.sh | sh", "sh"),
            Npm("@earendil-works/pi-coding-agent", true),
        ],
        Omp if windows => vec![PowerShell("irm https://omp.sh/install.ps1 | iex")],
        Omp => vec![Shell("curl -fsSL https://omp.sh/install | sh", "sh")],
        Grok if windows => vec![Npm("@xai-official/grok", false)],
        Grok => vec![
            Shell("curl -fsSL https://x.ai/cli/install.sh | bash", "bash"),
            Npm("@xai-official/grok", false),
        ],
        Hermes if windows => vec![PowerShell(
            "irm https://hermes-agent.nousresearch.com/install.ps1 | iex",
        )],
        Hermes => vec![Shell(
            "curl -fsSL https://hermes-agent.nousresearch.com/install.sh | bash",
            "bash",
        )],
        Devin if windows => vec![PowerShell(
            "irm https://static.devin.ai/cli/setup.ps1 | iex",
        )],
        Devin if platform == Platform::Mac => vec![
            Brew,
            Shell("curl -fsSL https://cli.devin.ai/install.sh | bash", "bash"),
        ],
        Devin => vec![Shell(
            "curl -fsSL https://cli.devin.ai/install.sh | bash",
            "bash",
        )],
    }
}

fn resolve(name: &str) -> Option<PathBuf> {
    if name == "npm" {
        crate::adapter_install::find_npm()
    } else {
        crate::executable::find_on_paths(name, vec![])
    }
}

fn available(
    method: Method,
    platform: Platform,
    has: &impl Fn(&str) -> bool,
    archive: bool,
) -> bool {
    match method {
        Method::Archive => archive,
        Method::Shell(_, shell) => has("sh") && has("curl") && has(shell),
        Method::Npm(..) => has("npm") && (platform == Platform::Windows || has("sh")),
        Method::PowerShell(_) => has("powershell"),
        Method::Brew => has("brew") && has("sh"),
    }
}

fn selected(id: HarnessId) -> Option<Method> {
    let platform = Platform::current();
    methods(id, platform).into_iter().find(|method| {
        available(
            *method,
            platform,
            &|name| resolve(name).is_some(),
            crate::acp::can_install(id),
        )
    })
}

pub fn can_install(id: HarnessId) -> bool {
    selected(id).is_some()
}

pub fn manual_command(id: HarnessId) -> Option<&'static str> {
    use HarnessId::*;
    Some(match id {
        ClaudeCode => "curl -fsSL https://claude.ai/install.sh | bash",
        Codex => "npm install -g @openai/codex",
        Cursor => "curl https://cursor.com/install -fsS | bash",
        Opencode => "npm install -g @opencode/cli",
        Pi => "npm install -g --ignore-scripts @earendil-works/pi-coding-agent",
        Omp => "curl -fsSL https://omp.sh/install | sh",
        Grok => "npm install -g @xai-official/grok",
        Hermes => "curl -fsSL https://hermes-agent.nousresearch.com/install.sh | bash",
        Devin => "curl -fsSL https://cli.devin.ai/install.sh | bash",
        Muse => "curl -fsSL https://dev.meta.ai/install.sh | bash",
        Fx => "curl -fsSL https://fx.sh/setup.sh | bash",
        Antigravity | Mock | Registry(_) | Unrecognized(_) => return None,
    })
}

fn cli_and_dir(id: HarnessId) -> (&'static str, &'static str) {
    use HarnessId::*;
    match id {
        ClaudeCode => ("claude", "~/.local/bin"),
        Codex => ("codex", "~/.local/bin or the npm global bin"),
        Cursor => ("cursor-agent", "~/.local/bin or ~/.cursor/bin"),
        Opencode => ("opencode", "~/.opencode/bin or the npm global bin"),
        Pi => ("pi", "the npm global bin"),
        Omp => ("omp", "~/.local/bin or ~/.bun/bin"),
        Grok => ("grok", "~/.grok/bin or the npm global bin"),
        Hermes => ("hermes", "~/.local/bin or ~/.hermes/bin"),
        Devin => ("devin", "~/.local/bin"),
        Antigravity => ("antigravity", "~/.zeron/adapters"),
        Muse => ("muse", "~/.local/bin"),
        Mock => ("mock", "PATH"),
        Unrecognized(unknown) => (unknown.slug(), "PATH"),
        Fx => ("fx", "~/.local/bin"),
        Registry(agent) => (agent.registry_id(), "~/.zeron/agents"),
    }
}

pub fn installed(id: HarnessId) -> bool {
    use HarnessId::*;
    match id {
        ClaudeCode => crate::ClaudeHarness::new().installed(),
        Codex => crate::CodexHarness::new().installed(),
        Cursor => crate::CursorHarness::new().installed(),
        Opencode => crate::OpencodeHarness::new().installed(),
        Pi => crate::PiHarness::new().installed(),
        Omp => crate::OmpHarness::new().installed(),
        Grok => crate::AcpHarness::grok().installed(),
        Hermes => crate::AcpHarness::hermes().installed(),
        Devin => crate::AcpHarness::devin().installed(),
        Antigravity => crate::AcpHarness::antigravity().installed(),
        Muse => crate::MuseHarness::new().installed(),
        Mock | Unrecognized(_) => false,
        Fx => crate::AcpHarness::fx().installed(),
        Registry(agent) => crate::acp_registry::installed(agent),
    }
}

fn invalidate_versions(id: HarnessId) {
    let (cli, _) = cli_and_dir(id);
    match id {
        HarnessId::Cursor => crate::executable::invalidate_versions(&[cli, "agent"]),
        HarnessId::Antigravity => {
            crate::executable::invalidate_versions(&[cli, "agy_acp_server"]);
        }
        _ => crate::executable::invalidate_versions(&[cli]),
    }
}

fn post_install(id: HarnessId) -> Result<(), HarnessError> {
    if installed(id) {
        return Ok(());
    }
    let (cli, dir) = cli_and_dir(id);
    Err(HarnessError::Install(format!(
        "installer finished but `{cli}` was not found on PATH; open a new terminal or add {dir} to PATH"
    )))
}

fn hide_stand_ins(command: &mut Command, cli: &str) {
    let std = command.as_std_mut();
    let path = std
        .get_envs()
        .find(|(key, _)| *key == "PATH")
        .and_then(|(_, value)| value.map(std::ffi::OsStr::to_os_string))
        .or_else(|| std::env::var_os("PATH"));
    let Some(path) = path else { return };
    let dirs: Vec<PathBuf> = std::env::split_paths(&path).collect();
    let kept: Vec<&PathBuf> = dirs
        .iter()
        .filter(|dir| !crate::executable::is_lazy_installer(&dir.join(cli)))
        .collect();
    if kept.len() == dirs.len() {
        return;
    }
    if let Ok(joined) = std::env::join_paths(kept) {
        std.env("PATH", joined);
    }
}

fn configure(command: &mut Command) {
    crate::acp::child::configure(command);
    for (key, _) in std::env::vars_os() {
        if key.to_string_lossy().starts_with("ZERON_") {
            command.env_remove(key);
        }
    }
    let mut paths: Vec<_> = crate::preferred_node_dir()
        .map(std::path::Path::to_path_buf)
        .into_iter()
        .collect();
    paths.extend(
        std::env::var_os("PATH")
            .map(|p| std::env::split_paths(&p).collect::<Vec<_>>())
            .unwrap_or_default(),
    );
    if let Some(path) = crate::shell_env::user_path() {
        paths.extend(std::env::split_paths(&path));
    }
    if let Some(npm) =
        crate::adapter_install::find_npm().and_then(|p| p.parent().map(PathBuf::from))
    {
        paths.push(npm);
    }
    if let Ok(path) = std::env::join_paths(paths) {
        command.env("PATH", path);
    }
    command
        .env("CI", "1")
        .env("NONINTERACTIVE", "1")
        .env("TERM", "dumb")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
}

fn command(method: Method) -> Result<Command, HarnessError> {
    let missing = || HarnessError::Install("installer prerequisite is no longer available".into());
    let mut command = match method {
        Method::PowerShell(script) => {
            let mut cmd = Command::new(resolve("powershell").ok_or_else(missing)?);
            cmd.args([
                "-NoProfile",
                "-NonInteractive",
                "-ExecutionPolicy",
                "Bypass",
                "-Command",
                script,
            ]);
            cmd
        }
        Method::Npm(package, ignore_scripts) if cfg!(windows) => {
            let mut cmd = Command::new(resolve("npm").ok_or_else(missing)?);
            cmd.args(["install", "-g"]);
            if ignore_scripts {
                cmd.arg("--ignore-scripts");
            }
            cmd.arg(package);
            cmd
        }
        Method::Shell(script, _) => shell_command(script)?,
        Method::Npm(package, ignore_scripts) => shell_command(&format!(
            "npm install -g {}{package}",
            if ignore_scripts {
                "--ignore-scripts "
            } else {
                ""
            }
        ))?,
        Method::Brew => shell_command("brew install --cask devin-cli")?,
        Method::Archive => unreachable!("archives have a separate executor"),
    };
    configure(&mut command);
    Ok(command)
}

fn shell_command(script: &str) -> Result<Command, HarnessError> {
    let mut cmd =
        Command::new(resolve("sh").ok_or_else(|| HarnessError::Install("sh not found".into()))?);
    cmd.args(["-c", script]);
    Ok(cmd)
}

fn install_lock(id: HarnessId) -> Arc<tokio::sync::Mutex<()>> {
    static LOCKS: OnceLock<Mutex<HashMap<HarnessId, Arc<tokio::sync::Mutex<()>>>>> = OnceLock::new();
    LOCKS
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .entry(id)
        .or_default()
        .clone()
}

pub async fn install_harness(id: HarnessId, cancel: CancellationToken) -> Result<(), HarnessError> {
    let lock = install_lock(id);
    let waited = lock.try_lock().is_err();
    let _held = tokio::select! {
        biased;
        _ = cancel.cancelled() => return Err(HarnessError::Install("installation cancelled".into())),
        held = lock.lock() => held,
    };
    if waited && installed(id) {
        return Ok(());
    }
    let method = selected(id).ok_or_else(|| {
        HarnessError::Install(
            "No supported installer or required tools available on this device".into(),
        )
    })?;
    let result = if method == Method::Archive {
        tokio::select! {
            biased;
            _ = cancel.cancelled() => Err(HarnessError::Install("installation cancelled".into())),
            result = tokio::time::timeout(DEADLINE, crate::acp::install_harness(id)) => result.unwrap_or_else(|_| Err(HarnessError::Install("installation timed out after 15 minutes".into()))),
        }
    } else {
        let mut command = command(method)?;
        hide_stand_ins(&mut command, cli_and_dir(id).0);
        run(command, cancel, DEADLINE).await
    };
    invalidate_versions(id);
    result?;
    post_install(id)
}



async fn capture(mut pipe: impl AsyncRead + Unpin, tail: StderrTail) {
    let mut chunk = [0; 1024];
    let mut line = Vec::new();
    loop {
        match pipe.read(&mut chunk).await {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                for byte in &chunk[..n] {
                    if *byte == b'\n' || *byte == b'\r' {
                        tail.push(&crate::redact_secrets(&String::from_utf8_lossy(&line)));
                        line.clear();
                    } else if line.len() < 4096 {
                        line.push(*byte);
                    }
                }
            }
        }
    }
    tail.push(&crate::redact_secrets(&String::from_utf8_lossy(&line)));
}

async fn run(
    mut command: Command,
    cancel: CancellationToken,
    deadline: Duration,
) -> Result<(), HarnessError> {
    if cancel.is_cancelled() {
        return Err(HarnessError::Install("installation cancelled".into()));
    }
    let mut child = crate::acp::child::Child::new(
        command
            .spawn()
            .map_err(|e| HarnessError::Install(e.to_string()))?,
    );
    let tail = StderrTail::default();
    let stdout = capture(child.stdout.take().expect("piped stdout"), tail.clone());
    let stderr = capture(child.stderr.take().expect("piped stderr"), tail.clone());
    let result = tokio::select! {
        biased;
        _ = cancel.cancelled() => Err("installation cancelled".to_string()),
        _ = tokio::time::sleep(deadline) => Err("installation timed out after 15 minutes".to_string()),
        result = async { let (status, (), ()) = tokio::join!(child.wait(), stdout, stderr); status } =>
            result.map_err(|e| e.to_string()).and_then(|status| if status.success() { Ok(()) } else { Err(format!("installer exited with {status}")) }),
    };
    child.shutdown(Duration::from_millis(100)).await;
    result.map_err(|reason| {
        HarnessError::Install(format!(
            "{reason}{}",
            tail.snapshot()
                .map(|s| format!("\n{s}"))
                .unwrap_or_default()
        ))
    })
}
