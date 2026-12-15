//! Shared MCP JSON-RPC 2.0 frame dispatch and payload formatting for native and web transports.

use std::sync::Arc;

use rune_core::Waker;
use rune_mcp_protocol::{self as wire, Effect, Event, State};
use serde_json::{Value, json};

use super::{
    CallSink, ClientMcpOptions, Conn, McpCall, McpTool, Outbound, Outbox, Phase,
    SESSION_ID_META_KEY, Shared, lock, mark_ready,
};
use crate::client::Server;

/// Result of sending one JSON-RPC response frame over the active transport.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SendOutcome {
    /// Written and flushed to the transport.
    Flushed,
    /// Buffered on a non-blocking transport (`WouldBlock`); readiness waits for flush.
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    Queued,
    /// Transport failed.
    Failed,
}

/// Explicit lifecycle signal returned by [`handle_frame`] to its transport loop.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum FrameAction {
    Continue,
    /// Discovery or legacy initialization succeeded. Reset reconnect backoff.
    Initialized,
    /// `tools/list` reply was queued (`WouldBlock`); call `mark_ready` once flushed.
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    ToolsQueued(u64),
    /// `tools/list` reply flushed and `mark_ready` has already run.
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    ToolsFlushed,
    /// App dropped the `CallSink` receiver.
    ReceiverDropped,
}

fn profile(options: &ClientMcpOptions) -> wire::Server<'_> {
    wire::Server {
        name: &options.name,
        version: &options.version,
        instructions: options.instructions.as_deref(),
        catalog: wire::Catalog::Dynamic,
    }
}

pub(super) fn outbound_message(out: Outbound, state: &mut State, options: &ClientMcpOptions) -> impl Iterator<Item = Value> {
    let event = match out {
        Outbound::Reply { id, .. } if id.is_cancelled() => Event::Retired(id),
        Outbound::Reply { id, result } => Event::Finished(id, result.to_json()),
        Outbound::ToolsChanged(phase) => Event::CatalogChanged { legacy_ready: phase == Phase::Ready },
    };
    let (one, many) = match state.step(&profile(options), event) {
        Effect::Reply(frame) => (Some(frame), Vec::new()),
        Effect::Notifications(frames) => (None, frames),
        _ => (None, Vec::new()),
    };
    one.into_iter().chain(many)
}

/// One JSON-RPC frame from the server: answers go out through `send`, a `tools/call` goes to the
/// app, and lifecycle transitions are returned explicitly as [`FrameAction`].
#[allow(clippy::too_many_arguments)]
pub(super) fn handle_frame(
    server: &Server,
    send: &mut dyn FnMut(&Value) -> SendOutcome,
    raw: &str,
    options: &ClientMcpOptions,
    calls: &CallSink,
    waker: &Waker,
    shared: &Shared,
    out: &Outbox,
    state: &mut State,
) -> FrameAction {
    let Ok(msg) = crate::json::from_str::<Value>(raw) else {
        send(&wire::error(&Value::Null, -32700, "Parse error"));
        return FrameAction::Continue;
    };
    let profile = profile(options);
    match state.step(&profile, Event::Frame(msg)) {
        Effect::Initialized => return FrameAction::Initialized,
        Effect::Discovered(frame) => {
            if send(&frame) != SendOutcome::Failed { return FrameAction::Initialized; }
        }
        Effect::Negotiated(frame, selected) => {
            let mut st = lock(&shared.state);
            if let Conn::Open { catalog, .. } = &mut st.conn { *catalog = selected; }
            drop(st);
            send(&frame);
        }
        Effect::Reply(frame) => { send(&frame); }
        Effect::List(req) => {
            let (listed_gen, tools) = {
                let st = lock(&shared.state);
                (st.tools_gen, Arc::clone(&st.tools))
            };
            let tools_json: Vec<Value> = tools.iter().map(tool_descriptor_json).collect();
            match send(&req.catalog(json!({ "tools": tools_json }))) {
                SendOutcome::Flushed => {
                    mark_ready(shared, listed_gen, waker);
                    return FrameAction::ToolsFlushed;
                }
                SendOutcome::Queued => return FrameAction::ToolsQueued(listed_gen),
                SendOutcome::Failed => {}
            }
        }
        Effect::Call(id, mut params) => {
            let name = params["name"].as_str().unwrap_or_default();
            let tools = Arc::clone(&lock(&shared.state).tools);
            let Some(tool) = tools.iter().find(|t| t.name == name) else {
                if let Effect::Reply(reply) = state.step(&profile, Event::Invalid(id, format!("Unknown tool: {name}"))) {
                    send(&reply);
                }
                return FrameAction::Continue;
            };
            if id.era == wire::Era::Modern
                && let Err(reason) = wire::validate(&tool.input_schema, &params["arguments"])
            {
                if let Effect::Reply(reply) = state.step(&profile, Event::Finished(id, wire::tool_error(&reason))) {
                    send(&reply);
                }
                return FrameAction::Continue;
            }
            let call = McpCall {
                directory: options.directory.clone(),
                name: name.to_owned(),
                session_id: params["_meta"][SESSION_ID_META_KEY].as_str().map(str::to_owned),
                arguments: params["arguments"].take(),
                reply: Some((id, out.clone())),
            };
            if !calls.send(server, call) {
                return FrameAction::ReceiverDropped;
            }
            // On wasm32, `rune_core::task::serve` drains channels only when pumped (there is no
            // blocking OS thread on `rx.recv()`), so pump explicitly on incoming `tools/call`
            // even when `waker` is a no-op for status transitions.
            #[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
            rune_core::task::pump();
            waker();
        }
        Effect::None | Effect::Cancel | Effect::Notifications(_) => {}
    }
    FrameAction::Continue
}

fn tool_descriptor_json(tool: &McpTool) -> Value {
    let mut schema = match &tool.input_schema {
        Value::Object(map) => map.clone(),
        _ => serde_json::Map::new(),
    };
    schema.entry("type".to_owned()).or_insert_with(|| Value::String("object".into()));
    json!({
        "name": tool.name,
        "description": tool.description,
        "inputSchema": Value::Object(schema),
    })
}
