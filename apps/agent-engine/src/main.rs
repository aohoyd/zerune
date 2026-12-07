#![forbid(unsafe_code)]

mod bridge;
mod checkout_watch;
mod codex_images;
mod driver;
mod plan_wire;
mod mcp;
mod service;
mod store;
mod usage;
mod worktrees;

use anyhow::{Result, bail};
use serde_json::json;
use zeron_harness::{ClaudeHarness, CodexHarness, Harness};

#[tokio::main]
async fn main() -> Result<()> {
    match std::env::args().nth(1).as_deref() {
        Some("app-server" | "--print") => plan_wire::run().await,
        Some("worktree") => {
            let db = std::env::args_os().nth(2).ok_or_else(|| anyhow::anyhow!("missing database path"))?;
            worktrees::run(std::path::Path::new(&db))
        }
        Some("watch-checkouts") => checkout_watch::serve().await,
        Some("serve" | "daemon") => {
            let arg = &std::env::args_os()
                .nth(2)
                .ok_or_else(|| anyhow::anyhow!("missing database path"))?;
            let path = std::path::Path::new(arg);
            if std::env::args().nth(1).as_deref() == Some("daemon") {
                service::serve(path).await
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
            use std::io::Read;
            let mut input = String::new();
            std::io::stdin().read_to_string(&mut input)?;
            let request: serde_json::Value = serde_json::from_str(&input)?;
            let db = std::env::args_os()
                .nth(2)
                .ok_or_else(|| anyhow::anyhow!("missing database path"))?;
            let db = std::path::Path::new(&db);
            bridge::ensure_running(db).await?;
            let origin = request["session"]
                .as_str()
                .ok_or_else(|| anyhow::anyhow!("missing session"))?;
            store::Store::open(db)?.register_opencode(
                origin,
                request["cwd"]
                    .as_str()
                    .ok_or_else(|| anyhow::anyhow!("missing working directory"))?,
            )?;
            let result = mcp::call(
                db,
                origin,
                request["name"].as_str().unwrap_or_default(),
                &request["arguments"],
                request["plan"] == true,
            )
            .await?;
            println!("{result}");
            Ok(())
        }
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
            )
            .await
        }
        Some("lookup") => {
            let mut args = std::env::args_os().skip(2);
            let path = args.next().ok_or_else(|| anyhow::anyhow!("missing database path"))?;
            let journal = args.next().and_then(|s| s.into_string().ok()).ok_or_else(|| anyhow::anyhow!("missing session"))?;
            let call = args.next().and_then(|s| s.into_string().ok());
            let rows = store::Store::lookup(std::path::Path::new(&path), &journal, call.as_deref())?;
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
        _ => bail!("expected catalog, serve, daemon, mcp, opencode-tool, or shutdown"),
    }
}
