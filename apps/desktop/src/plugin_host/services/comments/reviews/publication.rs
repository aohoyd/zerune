//! The change-request provider completes a post against its original comment, including after a tab switch.
use super::{
    Change, LINE_COMMENTS, Request, Vmx, cx, json_to_val, review, scope, server, with_app,
};
use opencode_plugin_runtime::js::{
    HostCtx, JsError, JsResult, Val, arg_decode, arg_opt_str, arg_str, arg_val,
};
use review::publication::{Event, Publication};
use sha1::{Digest, Sha1};
use std::{cell::RefCell, collections::HashMap, fs::File, rc::Rc};

mod batch;
mod saved;
pub(super) use saved::prepare;

struct Claim {
    _lease: File,
    state: Publication,
    target: review::ReviewKey,
}

type Claims = Rc<RefCell<HashMap<String, Claim>>>;

// Keep the descriptor open through reconciliation and the provider response. An
// OS lock covers other Rune processes and disappears when its VM or process exits.
pub(super) fn claim(id: &str) -> std::io::Result<Option<File>> {
    let dir = crate::dirs::data()
        .ok_or_else(|| std::io::Error::other("Review storage is unavailable"))?
        .join("review-publications");
    std::fs::create_dir_all(&dir)?;
    let file = File::options()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(dir.join(format!("{:x}.lock", Sha1::digest(id.as_bytes()))))?;
    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(std::fs::TryLockError::WouldBlock) => Ok(None),
        Err(std::fs::TryLockError::Error(e)) => Err(e),
    }
}

pub(super) fn build(ctx: &mut HostCtx<'_>, vmx: &Rc<Vmx>, obj: Val) -> JsResult<()> {
    let owner = vmx.half.id.clone();
    let provider = vmx.half.is_builtin("change-request");
    let claimed = Claims::default();
    saved::install(ctx, obj, claimed.clone())?;
    batch::install(
        ctx,
        obj,
        provider,
        claimed.clone(),
    )?;
    scope::method(ctx, vmx, obj, "ReviewPublication", move |ctx, args| {
        let id = arg_str(ctx, args, 0)?;
        let op = arg_str(ctx, args, 1)?;
        let value = arg_opt_str(ctx, args, 2)?;
        let inline = arg_val(args, 3).as_bool();
        if !provider {
            return Err(JsError::runtime(
                "Only the change-request provider publishes review comments",
            ));
        }
        with_app("Comments:ReviewPublication", |app| {
            if op == "release" {
                claimed.borrow_mut().remove(&id);
                return Ok(Val::NULL);
            }
            let Some(comment) = app.kernel.slots.get(&LINE_COMMENTS).reviews.get(&id) else {
                return Ok(Val::NULL);
            };
            let review::Snapshot::Hosted { review: target, .. } = &comment.snapshot else {
                return Ok(Val::NULL);
            };
            if matches!(op.as_str(), "submit" | "validate")
                && (matches!(*app.source, crate::Source::Fixture)
                    || app.active_session_id() != Some(&target.session)
                    || target.server != server(app)
                    || (comment.source_id.is_some()
                        && (value.as_deref() != Some(comment.body.as_str())
                            || inline
                                != Some(!matches!(comment.placement, review::Placement::General))
                            || !super::forge::can_submit(
                                app,
                                &target.session,
                                &arg_decode(ctx, args, 4, "ReviewForgeOrigin")?,
                                comment,
                            ))))
            {
                return Ok(Val::NULL);
            }
            if op == "claim" {
                if claimed.borrow().contains_key(&id)
                    || claimed.borrow().len() >= 128
                    || matches!(*app.source, crate::Source::Fixture)
                    || app.active_session_id() != Some(&target.session)
                    || target.server != server(app)
                {
                    return Ok(Val::NULL);
                }
                let Some(lease) = claim(&id).map_err(|e| JsError::runtime(e.to_string()))? else {
                    return Ok(Val::NULL);
                };
                claimed.borrow_mut().insert(
                    id.clone(),
                    Claim {
                        _lease: lease,
                        state: comment.publication.clone(),
                        target: target.clone(),
                    },
                );
                let mut record = serde_json::json!(comment);
                if let review::Placement::Inline { new_path, .. } = &comment.placement {
                    // GitLab's Discussions API identifies multiline positions by SHA1(file path).
                    record["pathHash"] = format!("{:x}", Sha1::digest(new_path.as_bytes())).into();
                }
                return Ok(json_to_val(ctx, &record));
            }
            let mut claimed = claimed.borrow_mut();
            let Some(Claim {
                state,
                target: original,
                ..
            }) = claimed.get_mut(&id)
            else {
                return Ok(Val::NULL);
            };
            if original != target {
                return Ok(Val::NULL);
            }
            let event = match (op.as_str(), value) {
                ("validate", Some(_))
                    if matches!(state, Publication::Local | Publication::Preview { .. }) =>
                {
                    return Ok(ctx.new_object(0));
                }
                ("preview", Some(body)) => Event::Preview(body),
                ("submit", Some(body)) => Event::Submit {
                    body,
                    inline: inline.unwrap_or(false),
                },
                ("uncertain", _) => Event::Uncertain,
                ("rejected", _) => Event::Rejected,
                ("posted", Some(url))
                    if url
                        .strip_prefix(&target.url)
                        .is_some_and(|s| s.starts_with('#')) =>
                {
                    Event::Confirm(url)
                }
                _ => return Ok(Val::NULL),
            };
            // Validate against the claim's latest accepted transition, including earlier
            // calls in this VM turn that the host has yet to drain in FIFO order.
            let Some(next) = state.next(event.clone()) else {
                return Ok(Val::NULL);
            };
            *state = next;
            cx::ask(
                &owner,
                Request::ReviewChange(Box::new(Change::Publish { id, event })),
            );
            Ok(ctx.new_object(0))
        })
    });
    Ok(())
}
