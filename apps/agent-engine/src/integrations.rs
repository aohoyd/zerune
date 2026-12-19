//! Process-scoped MCP defaults. Never change a provider's global protocol flags.
mod registration;
mod status;

use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::io::Write;
use std::path::{Path, PathBuf};
use zerune_harness::process::Command;

const MODE: &str = "ZERUNE_MANAGED_MCP";
const CLIENTS: [&str; 2] = ["codex", "claude-code"];

fn mode(base: &Path) -> &'static str {
    match std::fs::read_to_string(base.join("mode")).as_deref() {
        Ok("legacy") => "legacy",
        Ok("strict") => "strict",
        _ => "auto",
    }
}

fn base(db: &Path) -> PathBuf {
    db.with_added_extension("integrations")
}

pub fn configure(
    req: &mut zerune_proto::RunRequest,
    db: &Path,
    session: &str,
    id: &str,
) -> Result<()> {
    let mut args = vec![
        "mcp".into(),
        db.to_string_lossy().into_owned(),
        session.to_owned(),
    ];
    if req.plan {
        args.push("--plan".into());
    }
    if CLIENTS.contains(&id) {
        let preference = mode(&base(db));
        args.extend(["--managed".into(), id.into(), preference.into()]);
        // Included in runtime equality so a changed preference takes effect on relaunch.
        req.env.insert(MODE.into(), preference.into());
    }
    req.mcp = Some(zerune_proto::McpServer {
        name: "rune".into(),
        command: std::env::current_exe()?.to_string_lossy().into_owned(),
        args,
        env: Default::default(),
        http: None,
    });
    Ok(())
}

pub fn provider(cmd: &mut Command) {
    let Some(preference) = std::env::var_os(MODE) else {
        return;
    };
    cmd.env_remove(MODE);
    let modern = preference != "legacy";
    match std::env::args_os()
        .nth(1)
        .as_deref()
        .and_then(|v| v.to_str())
    {
        Some("app-server") => {
            // Config overrides allow older Codex builds to ignore an unknown flag.
            for feature in ["mcp_2026_07_28", "mcp_tool_list_changed"] {
                cmd.arg("-c").arg(format!("features.{feature}={modern}"));
            }
        }
        Some("--print") => {
            cmd.env("MCP_SDK_GENERATION", if modern { "v2" } else { "v1" });
            cmd.env(
                "MCP_PROTOCOL_NEGOTIATION",
                if modern { "auto" } else { "legacy" },
            );
        }
        _ => {}
    }
}

pub enum Launch {
    Standalone,
    Managed(PathBuf, String, String),
    External(PathBuf, String),
}

impl Launch {
    pub fn managed(db: &Path) -> Self {
        let mut args = std::env::args().skip(4).skip_while(|s| s == "--plan");
        match (args.next(), args.next(), args.next()) {
            (Some(flag), Some(client), Some(pref))
                if flag == "--managed" && CLIENTS.contains(&client.as_str()) =>
            {
                Self::Managed(base(db), client, pref)
            }
            _ => Self::Standalone,
        }
    }
    pub fn strict(&self) -> bool {
        matches!(self, Self::Managed(_, _, pref) if pref == "strict")
    }
    pub fn reporter(self) -> Option<status::Reporter> {
        let (base, label) = match self {
            Self::Managed(base, client, _) => (base, client),
            Self::External(base, client) => (base, format!("external-{client}")),
            Self::Standalone => return None,
        };
        status::Reporter::open(&base, label).ok()
    }
}

fn private_dir(path: &Path) -> Result<()> {
    let mut dir = std::fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut dir, 0o700);
    dir.recursive(true).create(path)?;
    Ok(())
}

pub async fn external() -> Result<()> {
    let mut args = std::env::args_os().skip(2);
    let base = PathBuf::from(args.next().context("missing integration directory")?);
    let client = args
        .next()
        .and_then(|s| s.into_string().ok())
        .context("missing client")?;
    ensure!(
        base.is_absolute() && (CLIENTS.contains(&client.as_str()) || client == "other"),
        "invalid integration"
    );
    let cwd = std::env::current_dir()?.canonicalize()?;
    let data = base.join("external").join(&client);
    private_dir(&data)?;
    crate::mcp::workspace(
        &data.join("sessions.sqlite"),
        &cwd,
        false,
        Launch::External(base, client),
    )
    .await
}

fn apply(base: &Path, request: &Value) -> Result<()> {
    let op = request["op"].as_str().context("missing operation")?;
    match op {
        "auto" | "legacy" | "strict" => {
            let mut file = tempfile::NamedTempFile::new_in(base)?;
            file.write_all(op.as_bytes())?;
            file.persist(base.join("mode"))?;
        }
        "add" | "remove" => registration::change(
            base,
            request["client"].as_str().context("missing client")?,
            op,
        )?,
        "refresh" => {}
        _ => anyhow::bail!("unknown operation"),
    }
    Ok(())
}

pub async fn settings() -> Result<()> {
    use notify::{EventKind, RecursiveMode, Watcher};
    use tokio::io::{AsyncBufReadExt, BufReader};
    let db = PathBuf::from(
        std::env::args_os()
            .nth(2)
            .context("missing database path")?,
    );
    let base = base(&db);
    private_dir(&base)?;
    let directory = base.join("live");
    private_dir(&directory)?;
    let (tx, mut rx) = tokio::sync::mpsc::channel(1);
    let watcher = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
        if let Ok(e) = event
            && !matches!(e.kind, EventKind::Access(_))
        {
            let _ = tx.try_send(());
        }
    })
    .and_then(|mut watcher| {
        watcher.watch(&directory, RecursiveMode::NonRecursive)?;
        Ok(watcher)
    });
    let mut lines = BufReader::new(tokio::io::stdin()).lines();
    let mut snapshot = registration::snapshot(&base)?;
    snapshot["watching"] = json!(watcher.is_ok());
    snapshot["mode"] = json!(mode(&base));
    snapshot["live"] = status::read(&directory)?;
    println!("{snapshot}");
    std::io::stdout().flush()?;
    loop {
        tokio::select! {
            line = lines.next_line() => {
                let Some(line) = line? else { return Ok(()) };
                let result = apply(&base, &serde_json::from_str(&line)?);
                snapshot = registration::snapshot(&base)?;
                snapshot["watching"] = json!(watcher.is_ok());
                snapshot["mode"] = json!(mode(&base));
                snapshot["live"] = status::read(&directory)?;
                snapshot["error"] = json!(result.err().map(|e| e.to_string()));
                println!("{snapshot}");
            }
            Some(()) = rx.recv() => {
                let live = status::read(&directory)?;
                if live != snapshot["live"] {
                    snapshot["live"] = live;
                    println!("{}", json!({"live":snapshot["live"]}));
                }
            }
        }
        std::io::stdout().flush()?;
    }
}
