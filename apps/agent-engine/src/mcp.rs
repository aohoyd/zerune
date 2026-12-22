use crate::store::Store;
use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;
use serde_json::{Value, json};
use std::path::Path;
use std::time::{Duration, Instant};
use uuid::Uuid;
use zerune_proto::AccessMode;

mod models;
mod stdio;
pub use stdio::{serve, standalone, workspace};

pub fn catalog() -> Value {
    serde_json::from_str(include_str!("../tools.json")).expect("built-in delegation tool catalog")
}

async fn command(store: &mut Store, mut args: Value) -> Result<Value> {
    let client = Uuid::new_v4().to_string();
    args["id"] = json!(&client);
    let key = store.enqueue(&client, &args.to_string())?;
    let _pending = PendingRequest::Command(store, key);
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        if let Some(reply) = store.command_reply(key)? {
            let mut v: Value = serde_json::from_str(&reply)?;
            if let Some(e) = v["error"].as_str() {
                bail!("{e}");
            }
            return Ok(v["result"].take());
        }
        ensure!(
            Instant::now() < deadline,
            "session manager did not acknowledge request {client}"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

fn field<'a>(v: &'a Value, key: &str) -> Result<&'a str> {
    v[key]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .with_context(|| format!("missing {key}"))
}

// A provider can change access without restarting its MCP process. Snapshot the
// accepted turn once per tool call, never taking permissions from tool arguments.
struct Parent<'a> {
    origin: &'a str,
    cwd: String,
    plan: bool,
    access: AccessMode,
}

impl<'a> Parent<'a> {
    fn resolve(store: &Store, origin: &'a str, plan: bool) -> Result<Self> {
        let (harness, cwd, _) = store.session(origin)?;
        let access = if harness == "opencode-host" {
            // External and standalone hosts have no Rune access selection.
            AccessMode::Supervised
        } else {
            let options = store.latest_options(origin)?;
            Option::<AccessMode>::deserialize(&options["access"])?.unwrap_or(AccessMode::Supervised)
        };
        Ok(Self { origin, cwd, plan, access })
    }

    fn child_access(&self, modes: &[AccessMode]) -> Result<AccessMode> {
        // Only Auto has a strictly more restrictive fallback in Zeron.
        if self.access == AccessMode::Auto {
            return self.access.honored_by(modes).context("no safe fallback for Auto");
        }
        ensure!(modes.contains(&self.access), "unsupported approval mode");
        Ok(self.access)
    }
}

async fn send(
    store: &mut Store,
    session: &str,
    text: &str,
    model: &Value,
    parent: &Parent<'_>,
    access: AccessMode,
) -> Result<Value> {
    let message = format!("msg_{}", Uuid::new_v4().simple());
    command(
        store,
        json!({"op":"send","session":session,"message":message,"model":model,"plan":parent.plan,
        "access":access,"text":format!("[Message from Rune chat {}]\n{text}", parent.origin)}),
    )
    .await?;
    Ok(json!({"session":session,"message":message}))
}

async fn create(db: &Path, store: &mut Store, parent: &Parent<'_>, args: &Value) -> Result<Value> {
    // The desktop's direct delegation path bypasses stdio schema validation.
    // Never let an unknown checkout argument turn into an anonymous branch.
    for key in args.as_object().context("expected chat arguments")?.keys() {
        ensure!(matches!(key.as_str(), "harness" | "prompt" | "model" | "branch" | "newBranch" | "worktree" | "allowDirty"),
            "Unknown chat argument {key}. Use branch for an existing branch or newBranch to create one.");
    }
    let origin = parent.origin;
    let harness = field(args, "harness")?;
    let prompt = field(args, "prompt")?;
    let driver = crate::driver::driver(harness)?;
    ensure!(driver.installed(), "{harness} CLI is unavailable");
    let access = parent.child_access(driver.access_modes())?;
    ensure!(
        store.parent(origin)?.is_none(),
        "delegation is limited to one level"
    );
    let dir = &parent.cwd;
    let session = format!("ses_{}", Uuid::new_v4().simple());
    // The MCP binary and the session manager can span an app upgrade. Make a requested
    // checkout with this executable; an older manager can start a chat in any supplied cwd.
    let branch = args.get("branch").map(|_| field(args, "branch")).transpose()?;
    let new_branch = args.get("newBranch").map(|_| field(args, "newBranch")).transpose()?;
    let allow_dirty = args.get("allowDirty")
        .map(|v| v.as_bool().context("allowDirty must be a boolean"))
        .transpose()?.unwrap_or(false);
    ensure!(!allow_dirty || (branch.is_some() && new_branch.is_none()),
        "allowDirty only applies to an existing branch");
    let named = branch.is_some() || new_branch.is_some();
    let worktree = args.get("worktree")
        .map(|v| v.as_bool().context("worktree must be a boolean"))
        .transpose()?.unwrap_or(named);
    ensure!(worktree || !named, "branch and newBranch require a worktree");
    let prepared = if worktree {
        Some(crate::worktrees::create_for_chat(
            db, format!("session/{session}"), Path::new(dir), branch, new_branch,
        ).await?)
    } else {
        None
    };
    let checkout = prepared.as_ref().and_then(|v| v["directory"].as_str()).unwrap_or(dir);
    if let Some(tree) = &prepared {
        ensure!(allow_dirty || tree["dirty"] != true,
            "Branch {} at {checkout} has uncommitted changes. No chat started. Ask before retrying with allowDirty: true. Keep the same branch.",
            tree["branch"]);
    }
    let created = command(
        store,
        json!({"op":"create","session":session,"cwd":checkout,"parent":origin,"harness":harness}),
    )
    .await?;
    let cwd = &created["cwd"];
    let mut result = send(store, &session, prompt, &args["model"], parent, access)
        .await
        .with_context(|| format!("child {session} created in {} but its prompt failed", cwd))?;
    result["cwd"] = json!(cwd);
    if let Some(mut tree) = prepared {
        for key in ["branch", "worktreeAction", "dirty"] {
            result[key] = tree[key].take();
        }
    } else {
        result["worktreeAction"] = json!("shared");
    }
    Ok(result)
}

async fn wait(store: &Store, session: &str, message: &str, secs: u64) -> Result<Value> {
    let deadline = Instant::now() + Duration::from_secs(secs.clamp(1, 3600));
    let mut cursor = 0;
    let mut text = String::new();
    let mut awaiting = Vec::new();
    loop {
        let rows = store.events(session, cursor)?;
        for row in &rows {
            cursor = row["seq"].as_i64().context("missing event cursor")?;
            if row["message"] != message {
                continue;
            }
            let e = &row["event"];
            match e["type"].as_str() {
                Some("textDelta") => text.push_str(e["text"].as_str().unwrap_or_default()),
                Some("awaitingInput" | "planGate") => {
                    ensure!(awaiting.len() < crate::service::MAX_PENDING_INPUTS, "too many pending requests");
                    awaiting.push(e.clone());
                }
                // Sibling approvals may resolve out of order across journal pages.
                Some("inputResolved") => awaiting.retain(|a| a["request"] != e["request"]),
                Some("done") => {
                    return Ok(
                        json!({"status":e["status"],"error":e["error"],"reply":e["result"].as_str().unwrap_or(&text)}),
                    );
                }
                _ => {}
            }
        }
        if rows.len() == 512 {
            continue;
        }
        if let Some(input) = awaiting.first() {
            return Ok(json!({"status":"awaitingInput","input":input}));
        }
        if store.waiting_on_saved_plan(session, message)? {
            return Ok(json!({"status":"awaitingInput","input":{"type":"savedPlanReview"}}));
        }
        if Instant::now() >= deadline {
            return Ok(json!({"status":"timedOut"}));
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

pub async fn desktop(db: &Path, request: &Value) -> Result<Value> {
    let name = field(request, "name")?;
    if name == "list_models" {
        return models::list(&request["arguments"]).await;
    }
    crate::bridge::ensure_running(db).await?;
    let origin = field(request, "session")?;
    Store::open(db)?.register_external(origin, field(request, "cwd")?)?;
    call(db, origin, name, &request["arguments"], request["plan"] == true).await
}

async fn call(db: &Path, origin: &str, name: &str, args: &Value, plan: bool) -> Result<Value> {
    let mut store = Store::open(db)?;
    match name {
        "add_review_comment" | "open_diff" => {
            let payload = if name == "open_diff" { json!({"reveal":args}) } else {
                ensure!(args.get("reveal").is_none(), "Unsupported finding argument");
                args.clone()
            };
            let id = store.request_finding(origin, &payload)?;
            let _pending = PendingRequest::Finding(&store, &id);
            let deadline = Instant::now() + Duration::from_secs(if name == "open_diff" { 5 } else { 60 });
            loop {
                if let Some(reply) = store.finding_answer(&id)? {
                    if let Some(error) = reply["error"].as_str() {
                        bail!("{error}");
                    }
                    return Ok(reply);
                }
                if Instant::now() >= deadline {
                    if name == "open_diff" {
                        return Ok(json!({"status":"unavailable","reason":"No visible review window acknowledged the request"}));
                    }
                    bail!("The owning review window did not acknowledge the finding");
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        }
        "review_plan" => {
            let call = store.request_review(origin, field(args, "path")?)?;
            let _pending = PendingRequest::Plan(&store, &call);
            loop {
                if let Some(answer) = store.review_answer(&call)? {
                    return Ok(serde_json::from_str(&answer)?);
                }
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
        }
        "create_chat" => {
            let parent = Parent::resolve(&store, origin, plan)?;
            create(db, &mut store, &parent, args).await
        }
        "create_chats" => {
            let chats = args["chats"].as_array().context("missing chats")?;
            let parent = Parent::resolve(&store, origin, plan)?;
            let mut result = Vec::new();
            for chat in chats {
                result.push(
                    create(db, &mut store, &parent, chat)
                        .await
                        .unwrap_or_else(|e| json!({"error":e.to_string()})),
                );
            }
            Ok(json!(result))
        }
        "send_message" | "read_chat" | "wait_for_turn" => {
            let session = field(args, "session")?;
            ensure!(
                store.parent(session)?.as_deref() == Some(origin),
                "chat is not a child of this session"
            );
            match name {
                "send_message" => {
                    let parent = Parent::resolve(&store, origin, plan)?;
                    let driver = crate::driver::driver(&store.session(session)?.0)?;
                    let access = parent.child_access(driver.access_modes())?;
                    // Keep the child's selection. A null model lets its CLI resolve the default.
                    let options = store.latest_options(session)?;
                    send(
                        &mut store,
                        session,
                        field(args, "text")?,
                        &options["model"],
                        &parent,
                        access,
                    )
                    .await
                }
                "read_chat" => Ok(json!(
                    store.events(session, args["after"].as_i64().unwrap_or(0))?
                )),
                _ => {
                    wait(
                        &store,
                        session,
                        field(args, "message")?,
                        args["timeoutSeconds"].as_u64().unwrap_or(120),
                    )
                    .await
                }
            }
        }
        _ => bail!("unknown delegation tool"),
    }
}

// On cancellation withdraw queued commands and desktop prompts. A manager that
// already picked up a command can still finish it, but its reply cannot leak.
enum PendingRequest<'a> {
    Command(&'a Store, i64),
    Plan(&'a Store, &'a str),
    Finding(&'a Store, &'a str),
}

impl Drop for PendingRequest<'_> {
    fn drop(&mut self) {
        let result = match self {
            Self::Command(store, key) => store.forget_command(*key),
            Self::Plan(store, id) => store.forget_review(id),
            Self::Finding(store, id) => store.forget_finding(id),
        };
        if let Err(error) = result {
            eprintln!("Could not retire MCP request: {error}");
        }
    }
}
