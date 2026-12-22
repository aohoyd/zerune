//! The hosted comment is the durable per-source receipt once its journal entry is retired.
use super::{Claims, HostCtx, JsError, JsResult, Val, arg_str, review};
use crate::App;
use opencode_plugin_runtime::js::{Completer, async_method};

#[cfg(not(target_arch = "wasm32"))]
use {
    super::{LINE_COMMENTS, Publication, batch, claim, with_app},
    crate::line_comments::saved::{NAMESPACE, REVIEW_PREFIX},
    opencode_storage::StateClaim,
};

pub(super) fn install(ctx: &mut HostCtx<'_>, obj: Val, claims: Claims) -> JsResult<()> {
    async_method(
        ctx,
        obj,
        "ReviewPublicationSavedAsync",
        move |ctx, args, done| {
            let id = arg_str(ctx, args, 0)?;
            let claims = claims.borrow();
            let Some(claim) = claims.get(&id) else {
                return Err(JsError::runtime("Missing review publication claim"));
            };
            #[cfg(not(target_arch = "wasm32"))]
            with_app("Comments.ReviewPublicationSavedAsync", |app| {
                let comment = app.kernel.slots.get(&LINE_COMMENTS).reviews.get(&id);
                let comment = comment.filter(|c| {
                    c.publication == claim.state &&
                    matches!(&c.snapshot, review::Snapshot::Hosted {review, ..} if review == &claim.target)
                }).cloned();
                rune_psychoscript::spawn_blocking(move || {
                    // A declined CAS flushes earlier writes and returns the committed row,
                    // even if this window's projection predates another sender's receipt.
                    let key = format!("{REVIEW_PREFIX}{id}");
                    match crate::storage::try_claim(NAMESPACE, &key, String::new(), |_| false) {
                        StateClaim::Rejected(Some(raw)) => {
                            done.complete(comment.is_some_and(|c| {
                                serde_json::from_str::<review::Comment>(&raw)
                                    .is_ok_and(|saved| saved == c)
                            }))
                        }
                        StateClaim::Rejected(None) => done.complete(false),
                        _ => done.reject("Could not verify the saved review publication"),
                    }
                });
                Ok(())
            })?;
            #[cfg(target_arch = "wasm32")]
            {
                let _ = claim;
                done.reject("Review submissions require desktop storage");
            }
            Ok(())
        },
    )
}

#[cfg(not(target_arch = "wasm32"))]
fn available(raw: Option<&str>, comment: &review::Comment) -> bool {
    #[derive(serde::Deserialize)]
    struct Journal {
        version: u8,
        items: Vec<Delivery>,
    }
    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Delivery {
        id: String,
        source_id: String,
    }
    raw.is_none_or(|raw| {
        serde_json::from_str::<Journal>(raw).is_ok_and(|journal| {
            journal.version == 1
                && journal.items.iter().all(|row| {
                    row.id != comment.id
                        && Some(row.source_id.as_str()) != comment.source_id.as_deref()
                })
        })
    })
}

#[cfg(not(target_arch = "wasm32"))]
fn save_preview(comment: review::Comment) -> StateClaim {
    let key = format!("{REVIEW_PREFIX}{}", comment.id);
    let value = serde_json::json!(comment).to_string();
    crate::storage::try_claim(NAMESPACE, &key, value, move |old| {
        let Some(raw) = old else { return true };
        let Ok(prior) = serde_json::from_str::<review::Comment>(raw) else {
            return false;
        };
        let (
            review::Snapshot::Hosted { review: a, .. },
            review::Snapshot::Hosted { review: b, .. },
        ) = (&prior.snapshot, &comment.snapshot)
        else {
            return false;
        };
        a == b
            && prior.id == comment.id
            && prior.author == comment.author
            && prior.source_id == comment.source_id
            && matches!(
                prior.publication,
                Publication::Local | Publication::Preview { .. }
            )
    })
}

pub(in super::super) fn prepare(
    app: &App,
    comment: review::Comment,
    origin: super::super::forge::Origin,
    done: Completer,
) -> JsResult<()> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        let review::Snapshot::Hosted { review, .. } = &comment.snapshot else {
            return Err(JsError::runtime("Missing review destination"));
        };
        let lease = claim(&comment.id)
            .map_err(|e| JsError::runtime(e.to_string()))?
            .ok_or_else(|| JsError::runtime("This post is already in progress"))?;
        let key = batch::key(review);
        let sid = review.session.clone();
        let deliver = app.deliverer();
        crate::storage::with_storage(move |storage| {
            let read = Box::new(move |result| {
                rune_psychoscript::spawn_blocking(move || {
                    // A staged batch can still have a Local native record. Check both
                    // stores while holding the same marker lock through the commit.
                    if !matches!(result, StateClaim::Rejected(raw) if available(raw.as_deref(), &comment))
                    {
                        done.reject("Check delivery before preparing this comment again");
                        return;
                    }
                    let saved = save_preview(comment.clone());
                    deliver(Box::new(move |app, _| {
                        crate::line_comments::poll_saved(app);
                        let adopted = app.kernel.slots.get(&LINE_COMMENTS).reviews.get(&comment.id);
                        drop(lease);
                        if !matches!(saved, StateClaim::Claimed) || adopted != Some(&comment) {
                            done.reject("Could not save this review preview");
                        } else if !super::super::forge::current(app, &sid, &origin) {
                            done.reject("The review changed");
                        } else {
                            done.complete(comment.id);
                        }
                    }));
                });
            });
            storage
                .plugins()
                .private_value("change-request", &key, None, read);
        });
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = (app, comment, origin);
        done.reject("Review submissions require desktop storage");
    }
    Ok(())
}
