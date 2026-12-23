//! A transcript finding is identified by its owning message and source offset. The review
//! store's insert-if-absent operation also preserves later edits across windows and retries.
use super::{Change, InputPlacement, LINE_COMMENTS, local, review, scope};
use crate::plugin_host::{
    cx::{self, Dep, Request},
    services::with_app,
    vm::Vmx,
};
use opencode_plugin_runtime::js::{
    HostCtx, JsError, JsResult, Val, arg_decode, arg_i64, arg_str, json_to_val,
};
use sha1::{Digest, Sha1};
use std::rc::Rc;

fn prefix(reference: &str, message: &str) -> String {
    format!(
        "message-finding-{:x}:",
        Sha1::digest(serde_json::json!([reference, message]).to_string())
    )
}

pub(super) fn install(ctx: &mut HostCtx<'_>, vmx: &Rc<Vmx>, obj: Val) -> JsResult<()> {
    scope::method(ctx, vmx, obj, "ReviewPromotions", |ctx, args| {
        let sid = arg_str(ctx, args, 0)?;
        let message = arg_str(ctx, args, 1)?;
        with_app("Comments.ReviewPromotions", |app| {
            cx::read(Dep::Comments(sid.clone()));
            let Some(owner) =
                local::owner(app, &sid).filter(|_| app.active_session_id() == Some(&sid))
            else {
                return Ok(json_to_val(ctx, &serde_json::json!({})));
            };
            let prefix = prefix(&local::reference(&owner), &message);
            let mut rows = serde_json::Map::new();
            for id in app
                .kernel
                .slots
                .get(&LINE_COMMENTS)
                .reviews
                .ids_starting_with(&prefix)
            {
                rows.insert(
                    id[prefix.len()..].to_owned(),
                    serde_json::Value::String(id.to_owned()),
                );
            }
            Ok(json_to_val(ctx, &serde_json::Value::Object(rows)))
        })
    });
    let plugin = vmx.half.id.clone();
    scope::async_method(ctx, vmx, obj, "ReviewPromoteAsync", move |ctx, args, done| {
        let sid = arg_str(ctx, args, 0)?;
        let reference = arg_str(ctx, args, 1)?;
        let message = arg_str(ctx, args, 2)?;
        let offset = arg_i64(args, 3)?;
        let body = arg_str(ctx, args, 4)?;
        let input: InputPlacement = arg_decode(ctx, args, 5, "ReviewPlacementInput")?;
        with_app("Comments.ReviewPromoteAsync", |app| {
            if app.active_session_id() != Some(&sid)
                || message.is_empty()
                || offset < 0
                || body.trim().is_empty()
            {
                return Err(JsError::runtime("The originating message is unavailable"));
            }
            if !app.persists()
                || !crate::line_comments::saved::loaded(app.kernel.slots.get(&LINE_COMMENTS))
            {
                return Err(JsError::runtime("Review storage is not ready"));
            }
            let source = crate::popup::context::message_role_and_text(app, &sid, &message);
            let Some(("assistant", source)) = source else {
                return Err(JsError::runtime(
                    "The originating assistant message is unavailable",
                ));
            };
            // Menu offsets index JavaScript strings (UTF-16), including for non-BMP characters.
            if !source
                .encode_utf16()
                .skip(offset as usize)
                .take(body.encode_utf16().count())
                .eq(body.encode_utf16())
            {
                return Err(JsError::runtime(
                    "The finding has changed in the originating message",
                ));
            }
            let author = review::Author::Agent {
                label: app
                    .session(&sid)
                    .map(|s| s.agent.as_str())
                    .filter(|s| !s.is_empty())
                    .unwrap_or("Agent")
                    .into(),
                severity: review::Severity::Info,
            };
            let comment = local::make(
                app,
                format!("{}{offset}", prefix(&reference, &message)),
                &sid,
                super::Target::Reference(&reference),
                body,
                author,
                input,
            )
            .map_err(JsError::runtime)?;
            cx::ask(
                &plugin,
                Request::ReviewChange(Box::new(Change::InsertAndConfirm(comment, done))),
            );
            Ok(())
        })
    })?;
    Ok(())
}
