use crate::App;
use opencode_kit::client_mcp::{McpCall, McpResult, McpTool};
use serde_json::{Value, json};
use std::io::Write;
use std::process::{Command, Stdio};

pub fn tools() -> Vec<McpTool> {
    let tools: Vec<Value> =
        serde_json::from_str(include_str!("../../../../agent-engine/tools.json"))
            .expect("built-in tool catalog");
    tools
        .into_iter()
        // OpenCode gets this tool directly from the review plugin. Local harnesses use the journal.
        .filter(|t| !matches!(t["name"].as_str(), Some("add_review_comment" | "open_diff")))
        .map(|t| {
            McpTool::new(
                t["name"].as_str().unwrap_or_default(),
                t["description"].as_str().unwrap_or_default(),
                t["inputSchema"].clone(),
            )
        })
        .collect()
}

pub fn dispatch(s: &mut App, call: McpCall) -> Option<McpCall> {
    if !matches!(
        call.name.as_str(),
        "list_models"
            | "review_plan"
            | "create_chat"
            | "create_chats"
            | "read_chat"
            | "send_message"
            | "wait_for_turn"
    ) {
        return Some(call);
    }
    if !super::local(s) {
        call.respond(McpResult::error(
            "This tool requires a writable local desktop session.",
        ));
        return None;
    }
    let Some(parent) = call.session_id.as_ref().and_then(|id| s.session(id)) else {
        call.respond(McpResult::error("The originating session is unavailable."));
        return None;
    };
    if !matches!(call.name.as_str(), "review_plan" | "list_models") && parent.parent.is_some() {
        call.respond(McpResult::error("Delegation is limited to one level."));
        return None;
    }
    let request = json!({"session":parent.id,"cwd":parent.directory,"plan":parent.agent=="plan","name":call.name,"arguments":call.arguments});
    if call.name != "list_models"
        && let Err(e) = super::ensure_connection(s)
    {
        call.respond(McpResult::error(e));
        return None;
    }
    let (Some(exe), Some(db)) = (
        super::connection::executable(),
        super::connection::database(),
    ) else {
        call.respond(McpResult::error("Local agent engine unavailable"));
        return None;
    };
    std::thread::spawn(move || {
        if call.is_cancelled() {
            return;
        }
        let result = (|| -> std::io::Result<_> {
            let mut process = Command::new(exe)
                .arg("opencode-tool")
                .arg(db)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()?;
            let mut input = process.stdin.take().expect("piped helper input");
            let written = writeln!(input, "{request}");
            if written.is_ok() {
                call.on_cancel(move || drop(input));
            } else {
                drop(input);
            }
            let output = process.wait_with_output()?;
            written?;
            Ok(output)
        })();
        if call.is_cancelled() {
            return;
        }
        call.respond(match result {
            Ok(out) if out.status.success() => {
                McpResult::text(String::from_utf8_lossy(&out.stdout).trim())
            }
            Ok(out) => McpResult::error(String::from_utf8_lossy(&out.stderr).trim()),
            Err(error) => McpResult::error(error.to_string()),
        });
    });
    None
}
