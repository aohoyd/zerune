//! Read only the client-owned user scope. The native CLI owns all writes.
//! Never launch health checks for arbitrary third-party servers while inspecting settings.
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const NAME: &str = "rune";

fn config(client: &str) -> Result<(PathBuf, &'static str)> {
    let home = std::env::home_dir().context("Home directory unavailable")?;
    let custom = |key| {
        std::env::var_os(key)
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
    };
    let (path, key) = match client {
        "codex" => (
            custom("CODEX_HOME")
                .unwrap_or_else(|| home.join(".codex"))
                .join("config.toml"),
            "mcp_servers",
        ),
        "claude-code" => (
            custom("CLAUDE_CONFIG_DIR")
                .unwrap_or(home)
                .join(".claude.json"),
            "mcpServers",
        ),
        _ => bail!("Unknown MCP client"),
    };
    ensure!(path.is_absolute(), "Relative configuration directory");
    Ok((path, key))
}

fn entry(base: &Path, client: &str) -> Result<Value> {
    Ok(json!({"command":std::env::current_exe()?, "args":["mcp-external",base,client]}))
}

#[derive(PartialEq)]
enum Registration {
    Absent,
    Owned,
    Conflict,
}

fn inspect(base: &Path, client: &str) -> Result<Registration> {
    let (file, key) = config(client)?;
    let mut options = File::options();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(
            (rustix::fs::OFlags::NOFOLLOW | rustix::fs::OFlags::NONBLOCK).bits() as i32,
        );
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.custom_flags(0x00200000);
    }
    let source = match options.open(file) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Registration::Absent),
        Err(e) => return Err(e.into()),
        Ok(raw) => raw,
    };
    ensure!(source.metadata()?.is_file(), "Invalid configuration file");
    let mut raw = String::new();
    const LIMIT: u64 = 16 * 1024 * 1024;
    ensure!(
        source.take(LIMIT + 1).read_to_string(&mut raw)? as u64 <= LIMIT,
        "Configuration too large"
    );
    let config: Value = if client == "codex" {
        toml::from_str(&raw)?
    } else {
        serde_json::from_str(&raw)?
    };
    ensure!(
        config.is_object() && config.get(key).is_none_or(Value::is_object),
        "Unknown configuration format"
    );
    let Some(server) = config[key].get(NAME) else {
        return Ok(Registration::Absent);
    };
    let expected = entry(base, client)?;
    let ours = server["command"] == expected["command"]
        && server["args"] == expected["args"]
        && server.as_object().is_some_and(|obj| {
            obj.iter().all(|(k, v)| match k.as_str() {
                "command" | "args" => true,
                "type" => v == "stdio",
                "env" => v.as_object().is_some_and(|env| env.is_empty()),
                _ => false,
            })
        });
    Ok(if ours {
        Registration::Owned
    } else {
        Registration::Conflict
    })
}

pub fn snapshot(base: &Path) -> Result<Value> {
    let mut out = json!({"config":{"mcpServers":{(NAME):entry(base, "other")?}}});
    for client in super::CLIENTS {
        let status = match inspect(base, client) {
            Err(_) => "unreadable",
            Ok(Registration::Conflict) => "conflict",
            Ok(_) if crate::driver::driver(client)?.executable_path().is_none() => "missing",
            Ok(Registration::Owned) => "registered",
            Ok(Registration::Absent) => "available",
        };
        out[client] = json!(status);
    }
    Ok(out)
}

pub fn change(base: &Path, client: &str, action: &str) -> Result<()> {
    ensure!(super::CLIENTS.contains(&client), "Unknown client");
    let lock = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(base.join("registration.lock"))?;
    lock.try_lock()
        .context("Another window is changing MCP settings")?;
    let bin = crate::driver::driver(client)?
        .executable_path()
        .context("Client unavailable")?;
    let mut cmd = Command::new(bin);
    let add = action == "add";
    let before = inspect(base, client)
        .map_err(|_| anyhow::anyhow!("Could not read the client configuration"))?;
    ensure!(
        matches!(
            (before, add),
            (Registration::Absent, true) | (Registration::Owned, false)
        ),
        "The rune entry changed outside Zerune. Refresh and check your configuration."
    );
    cmd.args(["mcp", action]);
    if client == "claude-code" {
        cmd.args(["--scope", "user"]);
    }
    cmd.arg(NAME);
    if add {
        cmd.arg("--")
            .arg(std::env::current_exe()?)
            .arg("mcp-external")
            .arg(base)
            .arg(client);
    }
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut cmd, 0x08000000);
    let mut child = cmd
        .current_dir(base)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        if let Some(status) = child.try_wait()? {
            ensure!(
                status.success(),
                "The client rejected the MCP change. Check its configuration."
            );
            break;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            bail!("The client timed out. Refresh to check registration.");
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let after = inspect(base, client)
        .map_err(|_| anyhow::anyhow!("Could not verify client configuration"))?;
    ensure!(
        matches!(
            (after, add),
            (Registration::Owned, true) | (Registration::Absent, false)
        ),
        "The client did not save the expected MCP entry."
    );
    Ok(())
}
