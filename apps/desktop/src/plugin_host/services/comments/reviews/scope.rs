//! Match packages/desktop/apps/desktop/src/plugin_host/services/comments.rs.
//! The VM can outlive a server switch, so check origin on each invocation.
use super::{Completer, Dep, DirectArgs, HostCtx, JsError, JsResult, Val, Vmx, cx, with_app};
use crate::plugin_host::services::origin_matches_app;
use opencode_plugin_runtime::js;

pub(in super::super) fn require_server(origin: Option<&str>, api: &str) -> JsResult<()> {
    cx::read(Dep::Server);
    if origin.is_none() {
        return Ok(());
    }
    // Per-server Settings can change the checkout while the chat stays routed to another peer.
    cx::read(Dep::Routed);
    cx::read(Dep::Route);
    with_app(api, |app| {
        if origin_matches_app(origin, app)
            && super::super::same_server_context(app, crate::servers::runtime::active(app))
        {
            return Ok(());
        }
        Err(JsError::runtime(format!("{api}: remote plugin cannot access another server")))
    })
}

pub(super) fn method(
    ctx: &mut HostCtx<'_>, vmx: &Vmx, obj: Val, name: &'static str,
    call: impl Fn(&mut HostCtx<'_>, DirectArgs<'_>) -> JsResult<Val> + 'static,
) {
    let server = vmx.half.server.clone();
    js::method(ctx, obj, name, move |ctx, args| {
        require_server(server.as_deref(), name)?;
        call(ctx, args)
    });
}

pub(super) fn async_method(
    ctx: &mut HostCtx<'_>, vmx: &Vmx, obj: Val, name: &'static str,
    call: impl Fn(&mut HostCtx<'_>, DirectArgs<'_>, Completer) -> JsResult<()> + 'static,
) -> JsResult<()> {
    let server = vmx.half.server.clone();
    js::async_method(ctx, obj, name, move |ctx, args, done| {
        require_server(server.as_deref(), name)?;
        call(ctx, args, done)
    })
}
