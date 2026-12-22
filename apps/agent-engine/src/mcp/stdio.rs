//! One local MCP endpoint per trusted launcher. The transport never accepts a
//! database path, workspace, plan mode or parent identity from JSON-RPC.
use crate::{bridge, integrations::Launch, store::Store};
use anyhow::{Context, Result, ensure};
use futures::future::LocalBoxFuture;
use rune_mcp_protocol::{self as wire, Catalog, Effect, Era, Event, Request, Server, State};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::task::Poll;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, BufReader};

pub async fn standalone() -> Result<()> {
    let mut args = std::env::args_os().skip(2);
    let db = PathBuf::from(
        args.next()
            .context("expected mcp-standalone <database> <workspace> [--plan]")?,
    );
    if db == Path::new("--help") {
        println!(
            "zerune-engine mcp-standalone <database> <workspace> [--plan]\n\
            Serve delegation tools over stdio. Clients using the same database and workspace share child chats.\n\
            Use a separate database per trust boundary. The session manager stays active after disconnect.\n\
            Stop a dedicated manager with zerune-engine shutdown <database>."
        );
        return Ok(());
    }
    let db = std::path::absolute(db)?;
    let root = PathBuf::from(args.next().context("missing workspace directory")?).canonicalize()?;
    ensure!(root.is_dir(), "expected a workspace directory");
    let plan = match args.next() {
        None => false,
        Some(arg) if arg == "--plan" => true,
        _ => anyhow::bail!("expected --plan"),
    };
    ensure!(args.next().is_none(), "unexpected arguments");
    workspace(&db, &root, plan, Launch::Standalone).await
}

pub async fn workspace(db: &Path, root: &Path, plan: bool, launch: Launch) -> Result<()> {
    let cwd = root.to_str().context("invalid workspace path")?;
    // Use the journal's external-parent namespace. This row never owns a desktop
    // session, and restarts in the same workspace can still reach their children.
    let origin = format!("mcp_{:x}", Sha256::digest(cwd.as_bytes()));
    run(db, &origin, plan, Host::Workspace(cwd), launch).await
}

pub async fn serve(db: &Path, origin: &str, plan: bool, launch: Launch) -> Result<()> {
    run(db, origin, plan, Host::Session, launch).await
}

#[derive(Clone, Copy)]
enum Host<'a> {
    Session,
    Workspace(&'a str),
}

struct Pending<'a> {
    request: Request,
    name: &'a str,
    bytes: usize,
    future: LocalBoxFuture<'a, Result<Value>>,
}

const INPUT_BUDGET: usize = 16 * 1024 * 1024;
const OBJECT_BYTES: usize = 1024;
const ENTRY_BYTES: usize = 192;

// Bound expansion before serde allocates the tree. The frame covers string data,
// '[' covers the initial Vec allocation, and commas cover growth and spare capacity.
fn fits_frame(line: &[u8]) -> bool {
    enum Scan {
        Outside,
        String,
        Escape,
    }
    let mut scan = Scan::Outside;
    let mut bytes = line.len();
    for &byte in line {
        match (&scan, byte) {
            (Scan::Escape, _) | (Scan::Outside, b'"') => scan = Scan::String,
            (Scan::String, b'\\') => scan = Scan::Escape,
            (Scan::String, b'"') => scan = Scan::Outside,
            (Scan::Outside, b'{') => bytes += OBJECT_BYTES,
            (Scan::Outside, b':') => bytes += ENTRY_BYTES,
            (Scan::Outside, b'[') => bytes += 4 * size_of::<Value>(),
            (Scan::Outside, b',') => bytes += 2 * size_of::<Value>(),
            _ => continue,
        }
        if bytes > INPUT_BUDGET {
            return false;
        }
    }
    true
}

// Wire size misses spare array capacity and the map node allocated even for a
// single key. Charge small objects conservatively as well as counting strings.
fn input_bytes(value: &Value) -> usize {
    match value {
        Value::String(s) => s.capacity(),
        Value::Array(items) => {
            items.capacity() * size_of::<Value>() + items.iter().map(input_bytes).sum::<usize>()
        }
        Value::Object(map) => {
            OBJECT_BYTES
                + map
                    .iter()
                    .map(|(key, v)| ENTRY_BYTES + key.capacity() + input_bytes(v))
                    .sum::<usize>()
        }
        _ => 0,
    }
}

async fn completed(calls: &mut Vec<Pending<'_>>) -> Event {
    std::future::poll_fn(|cx| {
        for (i, pending) in calls.iter_mut().enumerate() {
            if let Poll::Ready(result) = pending.future.as_mut().poll(cx) {
                let request = calls.swap_remove(i).request;
                let reply = match result {
                    Ok(value) => {
                        let mut result = json!({"isError":false,"content":[{"type":"text","text":value.to_string()}]});
                        if request.era == Era::Modern {
                            result["structuredContent"] = value;
                        }
                        result
                    }
                    Err(e) => wire::tool_error(&format!("{e:#}")),
                };
                return Poll::Ready(Event::Finished(request, reply));
            }
        }
        Poll::Pending
    }).await
}

fn write(frame: &Value) -> Result<()> {
    let mut out = std::io::stdout().lock();
    serde_json::to_writer(&mut out, frame)?;
    writeln!(out)?;
    out.flush()?;
    Ok(())
}

async fn run(db: &Path, origin: &str, plan: bool, host: Host<'_>, launch: Launch) -> Result<()> {
    let server = Server {
        name: "rune",
        version: "1",
        instructions: None,
        catalog: Catalog::Static,
    };
    let mut tools = super::catalog();
    if matches!(host, Host::Workspace(_)) || Store::open(db)?.workspace_child(origin)? {
        tools
            .as_array_mut()
            .context("invalid tool catalog")?
            .retain(|tool| {
                matches!(
                    tool["name"].as_str(),
                    Some(
                        "list_models"
                            | "create_chat"
                            | "create_chats"
                            | "send_message"
                            | "read_chat"
                            | "wait_for_turn"
                    )
                )
            });
    }
    let mut state = if launch.strict() {
        State::modern_only()
    } else {
        State::default()
    };
    let mut reporter = launch.reporter();
    let mut calls = Vec::new();
    let mut input = BufReader::new(tokio::io::stdin());
    let mut line = Vec::new();
    const MAX_LINE: usize = 8 * 1024 * 1024;
    loop {
        // read_until preserves partial bytes when another call completes mid-frame.
        let mut reader = (&mut input).take((MAX_LINE + 1 - line.len()) as u64);
        let event = tokio::select! {
            biased;
            done = completed(&mut calls), if !calls.is_empty() => done,
            read = reader.read_until(b'\n', &mut line) => {
                if read? == 0 { break; }
                ensure!(line.len() <= MAX_LINE, "MCP input exceeded 8 MiB");
                let parsed = fits_frame(&line).then(|| serde_json::from_slice(&line));
                line.clear();
                if line.capacity() > 256 * 1024 { line.shrink_to(8192); }
                match parsed {
                    Some(Ok(value)) => Event::Frame(value),
                    Some(Err(_)) => {
                        write(&wire::error(&Value::Null,-32700,"Parse error"))?;
                        continue;
                    }
                    None => {
                        write(&wire::error(&Value::Null,-32600,"MCP input is too complex"))?;
                        continue;
                    }
                }
            }
        };
        let effect = state.step(&server, event);
        if let Some(report) = &mut reporter {
            report.observe(&effect);
        }
        match effect {
            Effect::None | Effect::Initialized => {}
            Effect::Reply(frame) | Effect::Discovered(frame) | Effect::Negotiated(frame, _) => {
                write(&frame)?
            }
            Effect::Notifications(frames) => {
                for frame in frames {
                    write(&frame)?;
                }
            }
            Effect::Cancel => {
                if let Some(i) = calls.iter().position(|call| call.request.is_cancelled()) {
                    let Pending {
                        request, future, ..
                    } = calls.swap_remove(i);
                    drop(future);
                    state.step(&server, Event::Retired(request));
                }
            }
            Effect::List(req) => write(&req.catalog(json!({"tools":tools})))?,
            Effect::Call(request, mut params) => {
                let name = params["name"].as_str().context("missing tool name")?;
                let tool = tools
                    .as_array()
                    .and_then(|list| list.iter().find(|t| t["name"] == name));
                let Some(tool) = tool else {
                    if let Effect::Reply(frame) = state.step(
                        &server,
                        Event::Invalid(request, format!("Unknown tool: {name}")),
                    ) {
                        write(&frame)?;
                    }
                    continue;
                };
                let name = tool["name"].as_str().context("missing catalog name")?;
                let args = params["arguments"].take();
                drop(params);
                let bytes = input_bytes(&args) + input_bytes(request.id());
                let validation = if name == "review_plan" && calls.iter().any(|c| c.name == name) {
                    Err("A plan review is already active. Finish or cancel it first.".into())
                } else if bytes + calls.iter().map(|c| c.bytes).sum::<usize>() > INPUT_BUDGET {
                    Err(
                        "Too much pending input. Reduce the arguments or wait for other calls."
                            .into(),
                    )
                } else {
                    wire::validate(&tool["inputSchema"], &args)
                };
                if let Err(message) = validation {
                    if let Effect::Reply(frame) = state.step(
                        &server,
                        Event::Finished(request, wire::tool_error(&message)),
                    ) {
                        write(&frame)?;
                    }
                    continue;
                }
                let future = Box::pin(async move {
                    if name == "list_models" {
                        return super::models::list(&args).await;
                    }
                    if let Host::Workspace(cwd) = host {
                        Store::open(db)?.register_external(origin, cwd)?;
                        bridge::ensure_running(db).await?;
                    }
                    super::call(db, origin, name, &args, plan).await
                });
                calls.push(Pending {
                    request,
                    name,
                    bytes,
                    future,
                });
            }
        }
    }
    Ok(())
}
