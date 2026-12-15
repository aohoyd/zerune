use super::{Dep, cx, opt_str_val, with_app};
fn read_meta<R>(sid: &str, what: &str, f: impl FnOnce(&App) -> JsResult<R>) -> JsResult<R> {
    cx::read(Dep::DiffMeta(sid.to_owned()));
    with_app(what, f)
}

use crate::{
    App,
    review::{self, ReviewHost},
};
use opencode_plugin_runtime::js::{HostCtx, JsResult, Val, arg_opt_str, method};

pub(super) fn install(ctx: &mut HostCtx<'_>, obj: Val, sid: &str) -> JsResult<()> {
    let checkout_owner = sid.to_owned();
    opencode_plugin_runtime::js::async_method(ctx, obj, "CheckoutAsync", move |ctx, args, done| {
        use opencode_plugin_runtime::js::{arg_opt_bool, json_to_data};
        let with_refs = arg_opt_bool(args, 0)?.unwrap_or(false);
        let target = arg_opt_str(ctx, args, 1)?;
        if let Some(info) = with_app("DiffDocument.CheckoutAsync", |app| Ok(fixture(app, &checkout_owner)))? {
            done.complete(json_to_data(&info));
            return Ok(());
        }
        let directory = with_app("DiffDocument.CheckoutAsync", |app| {
            Ok(app
                .local_branch_review(&checkout_owner)
                .then(|| app.session_directory(&checkout_owner))
                .flatten()
                .map(str::to_owned))
        })?;
        let Some(directory) = directory else {
            done.complete(json_to_data(&serde_json::Value::Null));
            return Ok(());
        };
        #[cfg(not(target_arch = "wasm32"))]
        {
            let request = with_app("DiffDocument.CheckoutAsync", |app| {
                use crate::session::inbox::branches::requests::WATCHES;
                Ok(if with_refs && target.is_none() {
                    app.kernel.slots.get(&WATCHES).borrow().request(&directory).and_then(|r| r.target.clone())
                } else {
                    None
                })
            })?;
            let Some(slot) = DiscoverySlot::acquire() else {
                done.reject("Checkout discovery is busy. Retry when the current read finishes.");
                return Ok(());
            };
            std::thread::Builder::new()
                .name("review-checkout".into())
                .spawn(move || {
                    let _slot = slot;
                    if !done.is_live() {
                        return;
                    }
                    let request = request.as_deref().map(|r| review::branch::RequestBase {
                        repository: &r.repository, head: &r.head, base: &r.base, same_repository: r.same_repository,
                    });
                    match review::branch::discover_with_request(std::path::Path::new(&directory), with_refs, target.as_deref(), request) {
                        Ok(info) => done.complete(json_to_data(&info)),
                        Err(why) => done.reject(why),
                    }
                })
                .map_err(|e| opencode_plugin_runtime::js::JsError::runtime(e.to_string()))?;
        }
        #[cfg(target_arch = "wasm32")]
        {
            let _ = (directory, with_refs, target);
            done.complete(json_to_data(&serde_json::Value::Null));
        }
        Ok(())
    })?;
    let owner = sid.to_owned();
    method(ctx, obj, "BranchRefsRevision", move |_, _| {
        read_meta(&owner, "DiffDocument.BranchRefsRevision", |app| {
            Ok(Val::num(app.review().sessions.get(&owner).map_or(0, |sr| sr.git.branch_refs_revision) as f64))
        })
    });
    let owner = sid.to_owned();
    method(ctx, obj, "HasBranchBases", move |_, _| {
        read_meta(&owner, "DiffDocument.HasBranchBases", |app| {
            Ok(Val::bool(app.local_branch_review(&owner) || fixture(app, &owner).is_some()))
        })
    });
    let owner = sid.to_owned();
    method(ctx, obj, "BranchBase", move |ctx, _| {
        let base = read_meta(&owner, "DiffDocument.BranchBase", |app| {
            Ok(app.review().sessions.get(&owner).and_then(|sr| sr.git.branch_base.clone()))
        })?;
        Ok(opt_str_val(ctx, base.as_deref()))
    });
    let owner = sid.to_owned();
    method(ctx, obj, "SetBranchBase", move |ctx, args| {
        let base = arg_opt_str(ctx, args, 0)?;
        if base
            .as_ref()
            .is_some_and(|r| r.len() > 4096 || !(r.starts_with("refs/heads/") || r.starts_with("refs/remotes/")))
        {
            return Err(opencode_plugin_runtime::js::JsError::runtime("Choose a local or remote-tracking ref."));
        }
        with_app("DiffDocument.SetBranchBase", |app| {
            let sid = owner.clone();
            app.later(Box::new(move |app: &mut App, _: &mut rune::Tx| {
                if let Some(info) = fixture(app, &sid) {
                    if base
                        .as_ref()
                        .is_some_and(|r| info["refs"].as_array().is_some_and(|refs| refs.iter().any(|v| v == r)))
                    {
                        super::with_review_mut(app, &sid, |sr| {
                            sr.git.branch_base = base;
                            sr.stamp += 1;
                        });
                    }
                    return;
                }
                review::branch::select(app, &sid, base)
            }));
            Ok(())
        })?;
        Ok(Val::UNDEFINED)
    });
    Ok(())
}

#[cfg(not(target_arch = "wasm32"))]
use std::sync::atomic::{AtomicUsize, Ordering};
#[cfg(not(target_arch = "wasm32"))]
static DISCOVERIES: AtomicUsize = AtomicUsize::new(0);

/// Reserve before spawning, so a ref-event burst across windows cannot grow the worker count.
#[cfg(not(target_arch = "wasm32"))]
struct DiscoverySlot;
#[cfg(not(target_arch = "wasm32"))]
impl DiscoverySlot {
    fn acquire() -> Option<Self> {
        DISCOVERIES.try_update(Ordering::Relaxed, Ordering::Relaxed, |n| (n < 2).then_some(n + 1)).ok().map(|_| Self)
    }
}
#[cfg(not(target_arch = "wasm32"))]
impl Drop for DiscoverySlot {
    fn drop(&mut self) {
        DISCOVERIES.fetch_sub(1, Ordering::Relaxed);
    }
}

/// Offline scenes expose only the two branch names present in the fixture. They never
/// run Git against a fixture's directory.
fn fixture(app: &App, sid: &str) -> Option<serde_json::Value> {
    if !matches!(*app.source, crate::Source::Fixture) {
        return None;
    }
    let folder = app.session_directory(sid)?;
    let branches = &app.fixture_run.fixture["vcs"]["branch"];
    let current = format!("refs/heads/{}", branches["current"].as_str()?);
    let default = format!("refs/heads/{}", branches["default"].as_str()?);
    Some(serde_json::json!({"root":folder, "prefix":"", "repository":folder, "branch":current,
        "defaultRef":default, "refs":[current, default]}))
}
