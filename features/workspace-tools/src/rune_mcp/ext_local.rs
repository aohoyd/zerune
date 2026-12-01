//! Desktop-provided tools that may only run against a local sidecar.
use super::{RuneMcpHub, Server, lock};
use opencode_kit::client_mcp::McpTool;
use std::sync::OnceLock;

static LOCAL_TOOLS: OnceLock<Vec<McpTool>> = OnceLock::new();

pub fn configure(tools: Vec<McpTool>) {
    LOCAL_TOOLS.set(tools).ok();
}

/// Only the local sidecar receives the unfiltered catalog.
pub(super) fn with_local_tools(mut catalog: Vec<McpTool>) -> Vec<McpTool> {
    if let Some(local) = LOCAL_TOOLS.get() {
        catalog.extend_from_slice(local);
    }
    catalog
}

pub(super) fn refusal(hub: &RuneMcpHub, server: &Server, name: &str) -> Option<&'static str> {
    if !LOCAL_TOOLS.get()?.iter().any(|tool| tool.name == name) {
        return None;
    }
    let endpoint = server.endpoint_key();
    let remote = !server.is_local()
        || lock(&hub.inner).windows.iter().any(|((_, ep), window)| {
            *ep == endpoint && !window.runtime.is_sidecar()
        });
    remote.then_some("Local coding agents require the desktop's local server.")
}
