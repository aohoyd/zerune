#![forbid(unsafe_code)]

mod bridge;
mod checkout_watch;
#[path = "codex/context.rs"]
mod codex_context;
#[path = "codex/history.rs"]
mod codex_history;
#[path = "codex/images.rs"]
mod codex_images;
#[path = "codex/model.rs"]
mod codex_model;
#[path = "codex/questions.rs"]
mod codex_questions;
mod diagnostics;
mod driver;
mod integrations;
mod journal_watch;
mod plan_wire;
mod mcp;
mod service;
mod store;
mod turn_review;
mod usage;
mod titles;
mod worktrees;

use anyhow::{Context, Result, bail};
use serde_json::json;
use zerune_harness::{CancellationToken, ClaudeHarness, CodexHarness, Harness};

#[tokio::main]
async fn main() -> Result<()> {
    match std::env::args().nth(1).as_deref() {
        Some("--zeron-notices") => {
            print!(
                "{}\n{}",
                include_str!("../../../vendor/zeron/LICENSE"),
                include_str!("../../../vendor/zeron/NOTICE.md"),
            );
            Ok(())
        }
        Some("app-server" | "--print") => plan_wire::run().await,
        Some("worktree") => {
            let db = std::env::args_os().nth(2).ok_or_else(|| anyhow::anyhow!("missing database path"))?;
            worktrees::run(std::path::Path::new(&db))
        }
        Some("watch-checkouts") => checkout_watch::serve().await,
        Some("checkout-snapshot") => {
            let directory = std::env::args_os().nth(2)
                .ok_or_else(|| anyhow::anyhow!("missing checkout directory"))?;
            let checkout = rune_vcs::inspect(std::path::Path::new(&directory))?
                .map(|inspection| inspection.checkout);
            println!("{}", serde_json::to_string(&checkout)?);
            Ok(())
        }
        Some("serve" | "daemon") => {
            let arg = &std::env::args_os()
                .nth(2)
                .ok_or_else(|| anyhow::anyhow!("missing database path"))?;
            let path = std::path::Path::new(arg);
            if std::env::args().nth(1).as_deref() == Some("daemon") {
                service::serve(path).await.inspect_err(|e| diagnostics::failure(path, "daemon", e))
            } else {
                bridge::connect(
                    path,
                    std::env::args()
                        .nth(3)
                        .map(|v| v.parse())
                        .transpose()?
                        .unwrap_or_default(),
                    std::env::args().nth(4).as_deref() == Some("snapshot"),
                )
                .await
            }
        }
        Some("opencode-tool") => {
            use std::io::{Read, Write};
            let mut input = String::new();
            std::io::stdin().read_line(&mut input)?;
            anyhow::ensure!(input.ends_with('\n'), "incomplete tool request");
            let request: serde_json::Value = serde_json::from_str(&input)?;
            let db = std::env::args_os()
                .nth(2)
                .ok_or_else(|| anyhow::anyhow!("missing database path"))?;
            let db = std::path::Path::new(&db);
            // Tokio waits for blocking stdin reads at shutdown. The desktop keeps
            // this pipe open until cancellation or the helper exits.
            let (closed, cancelled) = tokio::sync::oneshot::channel();
            std::thread::spawn(move || {
                let _ = std::io::stdin().read(&mut [0]);
                let _ = closed.send(());
            });
            tokio::select! {
                biased;
                _ = cancelled => return Ok(()),
                result = mcp::desktop(db, &request) => writeln!(std::io::stdout().lock(), "{}", result?)?,
            }
            Ok(())
        }
        Some("mcp-settings") => integrations::settings().await,
        Some("mcp-external") => integrations::external().await,
        Some("mcp-standalone") => mcp::standalone().await,
        Some("mcp") => {
            let db = std::env::args_os()
                .nth(2)
                .ok_or_else(|| anyhow::anyhow!("missing database path"))?;
            let origin = std::env::args()
                .nth(3)
                .ok_or_else(|| anyhow::anyhow!("missing originating session"))?;
            mcp::serve(
                std::path::Path::new(&db),
                &origin,
                std::env::args().nth(4).as_deref() == Some("--plan"),
                integrations::Launch::managed(std::path::Path::new(&db)),
            )
            .await
        }
        Some("migrate-session-ids") => {
            let path = std::env::args_os().nth(2).context("missing journal path")?;
            let recover = std::env::args_os().nth(3).map(std::path::PathBuf::from);
            store::migrate::run(std::path::Path::new(&path), recover.as_deref())
        }
        Some("codex-context") => codex_context::run(),
        Some("ownership") => {
            let path = std::env::args_os().nth(2).context("missing database path")?;
            println!("{}", store::Store::cold_ownership(std::path::Path::new(&path))?);
            Ok(())
        }
        Some("chat-excerpts") => {
            let path = std::env::args_os().nth(2).context("missing database path")?;
            let limit = std::env::args().nth(3).context("missing excerpt size")?.parse()?;
            let ids = std::env::args().skip(4).collect::<Vec<_>>();
            println!("{}", store::excerpt::command(std::path::Path::new(&path), &ids, limit)?);
            Ok(())
        }
        Some("lookup") => {
            let mut args = std::env::args_os().skip(2);
            let path = args.next().ok_or_else(|| anyhow::anyhow!("missing database path"))?;
            let journal = args.next().and_then(|s| s.into_string().ok()).ok_or_else(|| anyhow::anyhow!("missing session"))?;
            let rows = store::Store::lookup(std::path::Path::new(&path), &journal)?;
            println!("{}", json!(rows));
            Ok(())
        }
        Some("shutdown") => {
            let db = std::env::args_os()
                .nth(2)
                .ok_or_else(|| anyhow::anyhow!("missing database path"))?;
            let path = std::path::Path::new(&db);
            if bridge::running(path)? {
                store::Store::open(path)?
                    .enqueue("shutdown", r#"{"id":"quit","op":"shutdown"}"#)?;
            }
            Ok(())
        }
        Some("usage") => {
            let harness = std::env::args().nth(2).unwrap_or_default();
            println!("{}", usage::read(&harness, std::env::args().nth(3).as_deref()).await.unwrap_or_default());
            Ok(())
        }
        Some("models") => {
            let id = std::env::args()
                .nth(2)
                .ok_or_else(|| anyhow::anyhow!("missing harness"))?;
            println!("{}", driver::catalog(&id).await?);
            Ok(())
        }
        Some("catalog") => {
            let drivers: [Box<dyn Harness>; 2] = [
                Box::new(CodexHarness::new()),
                Box::new(ClaudeHarness::new()),
            ];
            let catalog: Vec<_> = drivers
                .iter()
                .map(|driver| {
                    json!({
                        "id": driver.id(),
                        "name": driver.display_name(),
                        "installed": driver.installed(),
                        "access": driver.access_modes(),
                        "plan": driver.supports_plan(),
                        "reasoning": driver.reasoning_levels(),
                        "steering": driver.steering_mode(),
                    })
                })
                .collect();
            println!("{}", serde_json::to_string(&catalog)?);
            Ok(())
        }
        _ => bail!("expected catalog, serve, daemon, mcp, mcp-standalone, opencode-tool, or shutdown"),
    }
}
