//! One compare-and-save row per session request. Account IDs belong to individual
//! intents so switching CLI accounts cannot bypass a pending or delivered source.
use super::{
    Claims, HostCtx, JsError, JsResult, Val, arg_opt_str, arg_str, review, server, with_app,
};
use opencode_plugin_runtime::js::async_method;

pub(super) fn install(
    ctx: &mut HostCtx<'_>,
    obj: Val,
    provider: bool,
    claims: Claims,
) -> JsResult<()> {
    async_method(ctx, obj, "ReviewBatchAsync", move |ctx, args, done| {
        if !provider {
            return Err(JsError::runtime(
                "Only the request provider can access review submissions",
            ));
        }
        let session = arg_str(ctx, args, 0)?;
        let url = arg_str(ctx, args, 1)?;
        let id = arg_opt_str(ctx, args, 2)?;
        let expected = arg_opt_str(ctx, args, 3)?;
        let value = arg_opt_str(ctx, args, 4)?;
        if !url.starts_with("https://")
            || url.len() > 4096
            || expected.is_some() != value.is_some()
            || value
                .as_ref()
                .is_some_and(|s| !s.starts_with('{') || s.len() > 1024 * 1024)
        {
            return Err(JsError::runtime("Invalid or oversized review submission"));
        }
        // A provider response may arrive after the owner has stopped being routed.
        // Never reconstruct its server from the newly active window.
        let owner = if let Some(id) = id {
            claims
                .borrow()
                .get(&id)
                .filter(|c| c.target.session == session && c.target.url == url)
                .map(|c| c.target.clone())
                .ok_or_else(|| JsError::runtime("Missing review publication claim"))?
        } else {
            with_app("Comments.ReviewBatchAsync", |app| {
                if value.is_some()
                    || !app.persists()
                    || matches!(*app.source, crate::Source::Fixture)
                    || app.active_session_id() != Some(&session)
                {
                    return Err(JsError::runtime("Review submission storage is unavailable"));
                }
                Ok(review::ReviewKey {
                    server: server(app),
                    session,
                    url,
                })
            })?
        };
        access(owner, expected.zip(value), done);
        Ok(())
    })
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn key(owner: &review::ReviewKey) -> String {
    use sha2::{Digest, Sha256};

    format!(
        "session-review:{:x}",
        Sha256::digest(serde_json::json!(owner).to_string())
    )
}

fn access(
    owner: review::ReviewKey,
    replacement: Option<(String, String)>,
    done: opencode_plugin_runtime::js::Completer,
) {
    #[cfg(not(target_arch = "wasm32"))]
    {
        use opencode_storage::StateClaim;
        let key = key(&owner);
        crate::storage::with_storage(move |storage| {
            storage.plugins().private_value(
                "change-request",
                &key,
                replacement,
                Box::new(move |result| match result {
                    StateClaim::Claimed => done.complete("saved".to_owned()),
                    StateClaim::Rejected(row) => {
                        done.complete(row.as_deref().unwrap_or("").to_owned())
                    }
                    StateClaim::Unavailable => {
                        done.reject("Review submission storage is unavailable")
                    }
                }),
            );
        });
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = (owner, replacement);
        done.reject("Review submissions require desktop storage");
    }
}
