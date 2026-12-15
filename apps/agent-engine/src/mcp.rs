use crate::store::Store;
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::path::Path;
use std::time::{Duration, Instant};
use tokio::io::{AsyncBufReadExt, BufReader};
use uuid::Uuid;

pub fn catalog() -> Value {
    serde_json::from_str(include_str!("../tools.json")).expect("built-in delegation tool catalog")
}

async fn command(store: &mut Store, mut args: Value) -> Result<Value> {
    let client = Uuid::new_v4().to_string();
    args["id"] = json!(&client);
    store.enqueue(&client, &args.to_string())?;
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        if let Some(reply) = store.replies(&client)?.first() {
            let v: Value = serde_json::from_str(reply)?;
            if let Some(e) = v["error"].as_str() {
                bail!("{e}");
            }
            return Ok(v["result"].clone());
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
async fn send(
    store: &mut Store,
    session: &str,
    text: &str,
    model: &Value,
    origin: &str,
    plan: bool,
) -> Result<Value> {
    let message = format!("msg_{}", Uuid::new_v4().simple());
    command(
        store,
        json!({"op":"send","session":session,"message":message,"model":model,"plan":plan,
        "text":format!("[Message from Rune chat {origin}]\n{text}")}),
    )
    .await?;
    Ok(json!({"session":session,"message":message}))
}

async fn create(db: &Path, store: &mut Store, origin: &str, args: &Value, plan: bool) -> Result<Value> {
    let harness = field(args, "harness")?;
    let prompt = field(args, "prompt")?;
    ensure!(
        crate::driver::driver(harness)?.installed(),
        "{harness} CLI is unavailable"
    );
    ensure!(
        store.parent(origin)?.is_none(),
        "delegation is limited to one level"
    );
    let (_, dir, _) = store.session(origin)?;
    let session = format!("ses_{}", Uuid::new_v4().simple());
    // The MCP binary and the session manager can span an app upgrade. Make a requested
    // checkout with this executable; an older manager can start a chat in any supplied cwd.
    let branch = args.get("branch").map(|_| field(args, "branch")).transpose()?;
    let name = args.get("workspaceName")
        .map(|v| v.as_str().context("workspaceName must be a string"))
        .transpose()?;
    let named = branch.is_some() || name.is_some();
    let worktree = args.get("worktree")
        .map(|v| v.as_bool().context("worktree must be a boolean"))
        .transpose()?.unwrap_or(named);
    ensure!(worktree || !named, "branch and workspaceName require a worktree");
    let prepared = if worktree {
        let data = db.parent().context("missing sidecar data directory")?.canonicalize()?;
        Some(crate::worktrees::create_for_chat(
            store, &data, &format!("session/{session}"), Path::new(&dir), branch, name,
        )?)
    } else {
        None
    };
    let checkout = prepared.as_ref().and_then(|v| v["directory"].as_str()).unwrap_or(&dir);
    let created = command(
        store,
        json!({"op":"create","session":session,"cwd":checkout,"parent":origin,"harness":harness}),
    )
    .await?;
    let cwd = &created["cwd"];
    let mut result = send(store, &session, prompt, &args["model"], origin, plan)
        .await
        .with_context(|| format!("child {session} created in {} but its prompt failed", cwd))?;
    result["cwd"] = json!(cwd);
    if let Some(branch) = prepared.as_ref().and_then(|v| v.get("branch")) {
        result["branch"] = branch.clone();
    }
    Ok(result)
}

async fn wait(store: &Store, session: &str, message: &str, secs: u64) -> Result<Value> {
    let deadline = Instant::now() + Duration::from_secs(secs.clamp(1, 3600));
    let mut cursor = 0;
    let mut text = String::new();
    let mut awaiting = None;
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
                Some("awaitingInput" | "planGate") => awaiting = Some(e.clone()),
                // An async question can resolve while a separate RPC is waiting.
                Some("inputResolved") if awaiting.as_ref().is_some_and(|a| a["request"] == e["request"]) => awaiting = None,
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
        if let Some(input) = awaiting {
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

pub async fn call(db: &Path, origin: &str, name: &str, args: &Value, plan: bool) -> Result<Value> {
    let mut store = Store::open(db)?;
    match name {
        "add_review_comment" | "open_diff" => {
            let payload = if name == "open_diff" { json!({"reveal":args}) } else {
                ensure!(args.get("reveal").is_none(), "Unsupported finding argument");
                args.clone()
            };
            let id = store.request_finding(origin, &payload)?;
            let deadline = Instant::now() + Duration::from_secs(if name == "open_diff" { 5 } else { 60 });
            let result = async {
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
            .await;
            store.forget_finding(&id)?;
            result
        }
        "review_plan" => {
            let call = store.request_review(origin, field(args, "path")?)?;
            let result = async {
                loop {
                    if let Some(answer) = store.review_answer(&call)? {
                        return Ok(serde_json::from_str(&answer)?);
                    }
                    tokio::time::sleep(Duration::from_millis(200)).await;
                }
            }.await;
            store.forget_review(&call)?;
            result
        }
        "create_chat" => create(db, &mut store, origin, args, plan).await,
        "create_chats" => {
            let chats = args["chats"].as_array().context("missing chats")?;
            let mut result = Vec::new();
            for chat in chats {
                result.push(
                    create(db, &mut store, origin, chat, plan)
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
                    send(
                        &mut store,
                        session,
                        field(args, "text")?,
                        &Value::Null,
                        origin,
                        plan,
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

pub async fn serve(db: &Path, origin: &str, plan: bool) -> Result<()> {
    let mut lines = BufReader::new(tokio::io::stdin()).lines();
    while let Some(line) = lines.next_line().await? {
        let req: Value = serde_json::from_str(&line)?;
        let Some(id) = req.get("id") else {
            continue;
        };
        let result = match req["method"].as_str() {
            Some("initialize") => {
                json!({"protocolVersion":"2024-11-05","capabilities":{"tools":{}},"serverInfo":{"name":"rune","version":"1"}})
            }
            Some("ping") => json!({}),
            Some("tools/list") => json!({"tools":catalog()}),
            Some("tools/call") => {
                let p = &req["params"];
                let result = call(
                    db,
                    origin,
                    p["name"].as_str().unwrap_or(""),
                    &p["arguments"],
                    plan,
                )
                .await;
                let error = result.is_err();
                let text = result
                    .map(|v| v.to_string())
                    .unwrap_or_else(|e| format!("{e:#}"));
                json!({"isError":error,"content":[{"type":"text","text":text}]})
            }
            _ => {
                println!(
                    "{}",
                    json!({"jsonrpc":"2.0","id":id,"error":{"code":-32601,"message":"Unknown method"}})
                );
                continue;
            }
        };
        println!("{}", json!({"jsonrpc":"2.0","id":id,"result":result}));
    }
    Ok(())
}
