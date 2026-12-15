#![forbid(unsafe_code)]
//! Tools-only MCP server. A modern request is self-contained, even on a transport
//! which has already received a legacy handshake. No connection grants tool access.

use serde_json::{Value, json};
use std::sync::{Arc, Mutex};

pub const MODERN: &str = "2026-07-28";
pub const LEGACY: &str = "2025-11-25";
const VERSIONS: &[&str] = &[MODERN, LEGACY, "2025-06-18", "2025-03-26", "2024-11-05"];
const VERSION: &str = "io.modelcontextprotocol/protocolVersion";
const CAPS: &str = "io.modelcontextprotocol/clientCapabilities";
const SUB: &str = "io.modelcontextprotocol/subscriptionId";
const MAX_CALLS: usize = 32;
const MAX_STREAMS: usize = 8;

pub struct Server<'a> {
    pub name: &'a str,
    pub version: &'a str,
    pub instructions: Option<&'a str>,
    pub catalog: Catalog,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Catalog {
    Static,
    Dynamic,
}

#[derive(Default)]
enum Handshake {
    #[default]
    Absent,
    ModernOnly,
    Legacy(Catalog),
}

#[derive(Default)]
pub struct State {
    handshake: Handshake,
    subscriptions: Vec<Subscription>,
    calls: Vec<Arc<CallToken>>,
}

struct Subscription {
    id: Value,
    tools_list_changed: bool,
}

impl Subscription {
    fn new(id: &Value, notifications: &Value) -> Option<Self> {
        let filter = notifications.as_object()?;
        for key in [
            "toolsListChanged",
            "promptsListChanged",
            "resourcesListChanged",
        ] {
            if let Some(value) = filter.get(key) {
                value.as_bool()?;
            }
        }
        if let Some(uris) = filter.get("resourceSubscriptions") {
            for uri in uris.as_array()? {
                uri.as_str()?;
            }
        }
        Some(Self {
            id: id.clone(),
            tools_list_changed: notifications["toolsListChanged"] == true,
        })
    }
}

struct CallToken {
    id: Value,
    cancellation: Mutex<Cancellation>,
}

enum Cancellation {
    Active,
    Watching(Box<dyn FnOnce() + Send>),
    Cancelled,
}

enum CancelEvent {
    Watch(Box<dyn FnOnce() + Send>),
    Cancel,
}

impl Cancellation {
    fn step(&mut self, event: CancelEvent) -> Option<Box<dyn FnOnce() + Send>> {
        match event {
            CancelEvent::Watch(notify) if matches!(self, Self::Cancelled) => Some(notify),
            CancelEvent::Watch(notify) if matches!(self, Self::Active) => {
                *self = Self::Watching(notify);
                None
            }
            CancelEvent::Watch(_) => None,
            CancelEvent::Cancel => match std::mem::replace(self, Self::Cancelled) {
                Self::Watching(notify) => Some(notify),
                _ => None,
            },
        }
    }
}

impl CallToken {
    fn is_cancelled(&self) -> bool {
        let state = self.cancellation.lock().unwrap_or_else(|e| e.into_inner());
        matches!(*state, Cancellation::Cancelled)
    }

    fn active(&self, id: &Value) -> bool {
        self.id == *id && !self.is_cancelled()
    }

    fn transition(&self, event: CancelEvent) {
        let effect = {
            let mut state = self.cancellation.lock().unwrap_or_else(|e| e.into_inner());
            state.step(event)
        };
        if let Some(notify) = effect {
            notify();
        }
    }
}

impl Drop for State {
    fn drop(&mut self) {
        for token in &self.calls {
            token.transition(CancelEvent::Cancel);
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Era {
    Legacy,
    Modern,
}

pub struct Request {
    token: Arc<CallToken>,
    pub era: Era,
}

impl Request {
    pub fn id(&self) -> &Value {
        &self.token.id
    }

    pub fn is_cancelled(&self) -> bool {
        self.token.is_cancelled()
    }

    /// Register a single non-blocking cancellation callback. Run it immediately
    /// if cancellation raced registration, including a transport disconnect.
    pub fn on_cancel(&self, notify: impl FnOnce() + Send + 'static) {
        self.token.transition(CancelEvent::Watch(Box::new(notify)));
    }

    pub fn complete(self, mut result: Value) -> Value {
        if self.era == Era::Modern {
            result["resultType"] = json!("complete");
        }
        let mut frame = json!({"jsonrpc":"2.0","id":self.id()});
        frame["result"] = result;
        frame
    }

    /// Discovery and tools/list require explicit caching hints in 2026-07-28.
    /// A catalog may change with local policy and must never cross clients.
    pub fn catalog(self, mut result: Value) -> Value {
        if self.era == Era::Modern {
            result["ttlMs"] = json!(0);
            result["cacheScope"] = json!("private");
        }
        self.complete(result)
    }

    pub fn invalid(self, message: &str) -> Value {
        error(self.id(), -32602, message)
    }
}

pub enum Event {
    Frame(Value),
    Finished(Request, Value),
    Invalid(Request, String),
    Retired(Request),
    CatalogChanged { legacy_ready: bool },
}

pub enum Effect {
    None,
    Initialized,
    Reply(Value),
    Discovered(Value),
    Negotiated(Value, Catalog),
    Notifications(Vec<Value>),
    Cancel,
    List(Request),
    Call(Request, Box<Value>),
}

pub fn error(id: &Value, code: i32, message: &str) -> Value {
    json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":message}})
}

pub fn validate(schema: &Value, args: &Value) -> Result<(), String> {
    // No HTTP/file resolvers. Tool schemas are local and untrusted refs stay local.
    let validator =
        jsonschema::validator_for(schema).map_err(|e| format!("Invalid tool schema: {e}"))?;
    validator
        .validate(args)
        .map_err(|e| format!("Invalid arguments: {e}"))
}

pub fn tool_error(message: &str) -> Value {
    json!({"isError":true,"content":[{"type":"text","text":message}]})
}

impl State {
    pub fn modern_only() -> Self {
        Self {
            handshake: Handshake::ModernOnly,
            subscriptions: Vec::new(),
            calls: Vec::new(),
        }
    }

    fn versions(&self) -> &'static [&'static str] {
        match self.handshake {
            Handshake::ModernOnly => &[MODERN],
            _ => VERSIONS,
        }
    }

    pub fn step(&mut self, server: &Server<'_>, event: Event) -> Effect {
        match event {
            Event::Frame(frame) => self.receive(server, frame),
            Event::Retired(req) => {
                self.remove(&req);
                Effect::None
            }
            Event::Finished(req, _) | Event::Invalid(req, _) if !self.remove(&req) => Effect::None,
            Event::Finished(req, result) => Effect::Reply(req.complete(result)),
            Event::Invalid(req, reason) => Effect::Reply(req.invalid(&reason)),
            Event::CatalogChanged { legacy_ready } => {
                let mut messages = Vec::new();
                if legacy_ready && matches!(self.handshake, Handshake::Legacy(Catalog::Dynamic)) {
                    messages
                        .push(json!({"jsonrpc":"2.0","method":"notifications/tools/list_changed"}));
                }
                for sub in &self.subscriptions {
                    if sub.tools_list_changed {
                        messages.push(
                            json!({"jsonrpc":"2.0","method":"notifications/tools/list_changed",
                            "params":{"_meta":{(SUB):sub.id}}}),
                        );
                    }
                }
                Effect::Notifications(messages)
            }
        }
    }

    // Pointer identity keeps a late completion from answering a reused JSON-RPC ID.
    fn remove(&mut self, req: &Request) -> bool {
        let Some(i) = self
            .calls
            .iter()
            .position(|call| Arc::ptr_eq(call, &req.token))
        else {
            return false;
        };
        self.calls.swap_remove(i);
        !req.is_cancelled()
    }

    fn receive(&mut self, server: &Server<'_>, mut frame: Value) -> Effect {
        let id = &frame["id"];
        let Some(method) = frame["method"]
            .as_str()
            .filter(|_| frame["jsonrpc"] == "2.0")
        else {
            return Effect::Reply(error(&Value::Null, -32600, "Invalid Request"));
        };
        let params = &frame["params"];
        if frame.get("id").is_none() {
            return match method {
                "notifications/initialized" if matches!(self.handshake, Handshake::Legacy(_)) => {
                    Effect::Initialized
                }
                "notifications/cancelled" => {
                    let target = &params["requestId"];
                    self.subscriptions.retain(|sub| &sub.id != target);
                    let Some(call) = self.calls.iter().find(|call| call.active(target)) else {
                        return Effect::None;
                    };
                    // Release the wire ID immediately, but count the work until its owner retires it.
                    call.transition(CancelEvent::Cancel);
                    Effect::Cancel
                }
                _ => Effect::None,
            };
        }
        if !(id.as_str().is_some_and(|s| s.len() <= 4096) || id.is_i64() || id.is_u64()) {
            return Effect::Reply(error(&Value::Null, -32600, "Invalid request ID"));
        }
        if self.calls.iter().any(|call| call.active(id))
            || self.subscriptions.iter().any(|sub| &sub.id == id)
        {
            return Effect::Reply(error(id, -32600, "Request ID already in use"));
        }
        if frame.get("params").is_some_and(|p| !p.is_object())
            || params.get("_meta").is_some_and(|v| !v.is_object())
        {
            return Effect::Reply(error(id, -32602, "Expected object parameters and metadata"));
        }
        let meta = &params["_meta"];
        let era = if meta.get(VERSION).is_some()
            || meta.get(CAPS).is_some()
            || matches!(method, "server/discover" | "subscriptions/listen")
        {
            let Some(version) = meta[VERSION].as_str().filter(|_| meta[CAPS].is_object()) else {
                return Effect::Reply(error(
                    id,
                    -32602,
                    "Missing protocolVersion or clientCapabilities in _meta",
                ));
            };
            if version != MODERN {
                let mut reply = error(id, -32022, "Unsupported protocol version");
                reply["error"]["data"] = json!({"supported":self.versions(),"requested":version});
                return Effect::Reply(reply);
            }
            Era::Modern
        } else if method == "initialize" || matches!(self.handshake, Handshake::Legacy(_)) {
            Era::Legacy
        } else {
            return Effect::Reply(error(
                id,
                -32602,
                "Expected per-request MCP metadata or legacy initialize",
            ));
        };
        let req = Request {
            token: Arc::new(CallToken {
                id: id.clone(),
                cancellation: Mutex::new(Cancellation::Active),
            }),
            era,
        };
        match method {
            "initialize" if era == Era::Legacy => {
                if matches!(self.handshake, Handshake::ModernOnly) {
                    return Effect::Reply(error(id, -32601, "This server requires MCP 2026-07-28"));
                }
                let Some(version) = params["protocolVersion"].as_str() else {
                    return Effect::Reply(req.invalid("Missing protocolVersion"));
                };
                // Clients predating the first published revision cannot receive catalog updates.
                let catalog = if version < "2024-11-05" {
                    Catalog::Static
                } else {
                    server.catalog
                };
                self.handshake = Handshake::Legacy(catalog);
                let selected = if VERSIONS[1..].contains(&version) {
                    version
                } else {
                    LEGACY
                };
                let mut result = server.info(Era::Legacy, catalog);
                result["protocolVersion"] = json!(selected);
                Effect::Negotiated(req.complete(result), catalog)
            }
            "server/discover" => {
                let mut result = server.info(Era::Modern, server.catalog);
                result["supportedVersions"] = json!(self.versions());
                Effect::Discovered(req.catalog(result))
            }
            "ping" => Effect::Reply(req.complete(json!({}))),
            "tools/list" => Effect::List(req),
            "tools/call" => {
                if params["name"].as_str().is_none_or(str::is_empty)
                    || params
                        .get("arguments")
                        .is_some_and(|args| !args.is_object())
                {
                    return Effect::Reply(req.invalid("Expected tool name and object arguments"));
                }
                if self.calls.len() >= MAX_CALLS {
                    return Effect::Reply(req.complete(tool_error("Too many active tool calls")));
                }
                self.calls.push(req.token.clone());
                let mut params = frame["params"].take();
                if params.get("arguments").is_none() {
                    params["arguments"] = json!({});
                }
                Effect::Call(req, Box::new(params))
            }
            "subscriptions/listen" if server.catalog == Catalog::Dynamic => {
                let Some(sub) = Subscription::new(id, &params["notifications"]) else {
                    return Effect::Reply(req.invalid("Invalid notifications filter"));
                };
                if self.subscriptions.len() >= MAX_STREAMS {
                    return Effect::Reply(req.invalid("Too many active subscriptions"));
                }
                let accepted = if sub.tools_list_changed {
                    json!({"toolsListChanged":true})
                } else {
                    json!({})
                };
                self.subscriptions.push(sub);
                Effect::Reply(
                    json!({"jsonrpc":"2.0","method":"notifications/subscriptions/acknowledged",
                    "params":{"_meta":{(SUB):id},"notifications":accepted}}),
                )
            }
            _ => Effect::Reply(error(id, -32601, "Method not found")),
        }
    }
}

impl Server<'_> {
    fn info(&self, era: Era, catalog: Catalog) -> Value {
        let identity = json!({"name":self.name,"version":self.version});
        let mut info = json!({"capabilities":{"tools":{}}});
        match era {
            Era::Legacy => info["serverInfo"] = identity,
            Era::Modern => info["_meta"]["io.modelcontextprotocol/serverInfo"] = identity,
        }
        if catalog == Catalog::Dynamic {
            info["capabilities"]["tools"]["listChanged"] = json!(true);
        }
        if let Some(text) = self.instructions {
            info["instructions"] = json!(text);
        }
        info
    }
}
