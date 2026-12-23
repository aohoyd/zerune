//! PR/MR comments are owned by the session and checked against its selected diff snapshot.
use opencode_plugin_runtime::js::{Completer, DirectArgs, HostCtx, JsError, JsResult, Val, arg_str, arg_opt_str, arg_opt_decode, arg_decode, json_to_val};
use rune::Tx;
use serde_json::json;
use std::rc::Rc;

use super::{ServerKey, active_target_ref, same_server_context, super::with_app};
use crate::line_comments::{
    LINE_COMMENTS,
    review::{
        self,
        context::Context,
    },
};
use crate::plugin_host::{
    cx::{self, Dep, Request},
    vm::Vmx,
};
use crate::{App, Route};

pub(crate) mod local;
pub(super) mod scope;
mod forge;
pub(super) mod drafts;
mod publication;
mod promotions;
mod binding;
pub(crate) mod handoff;

pub enum Change {
    Publish { id: String, event: review::publication::Event },
    Select {
        key: String,
        context: Option<Context>,
    },
    Insert(review::Comment),
    InsertAndConfirm(review::Comment, Completer),
    Action {
        id: String,
        action: Action,
    },
    Draft {
        server: ServerKey,
        sid: String,
        id: String,
        action: DraftAction,
    },
}

pub enum DraftAction {
    Resolve,
    Attach,
    Collect,
}

pub enum Action {
    Resolve,
    Pin,
    Unpin,
    Edit(String),
    Remove,
    Attach,
    Collect,
    Send,
}

fn server(app: &App) -> String {
    crate::servers::runtime::active(app)
        .scope()
        .as_str()
        .to_owned()
}

fn key(app: &App, sid: &str) -> String {
    binding::key(&server(app), sid)
}

pub fn select(app: &mut App, sid: &str, context: Context) {
    binding::set(&key(app, sid), Some(context));
}

pub fn forget_draft(server: &str, draft: &str) {
    binding::set(&binding::key(server, draft), None);
}

pub fn promote(app: &mut App, from: &str, to: &str) {
    handoff::promote(app, from, to);
    binding::move_to(key(app, from), key(app, to));
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn has_binding(app: &App, sid: &str) -> bool {
    binding::exists(&key(app, sid))
}

pub(crate) fn waiting_selection(app: &App) -> Option<std::sync::Weak<()>> {
    if !app.persists() || crate::line_comments::saved::loaded(app.kernel.slots.get(&LINE_COMMENTS)) {
        return None;
    }
    let sid = match &*app.route {
        Route::Session { id, .. } | Route::Draft(id) => id,
        _ => return None,
    };
    let key = key(app, sid);
    binding::pending(&key).then(|| binding::wait_for(key))
}

pub fn prompt(app: &App, message: &str) -> Option<String> {
    let sid = match &*app.route {
        Route::Session { id, .. } | Route::Draft(id) => id,
        _ => return None,
    };
    // A turn explicitly reviewing the working copy carries its own local reference.
    if message.contains(local::PREFIX) && local::owner(app, sid).is_some_and(|owner| message.contains(&local::reference(&owner))) {
        return None;
    }
    let ctx = binding::get(&key(app, sid))?;
    Some(format!(
        "Review snapshot: {}\nFor review findings, call add_review_comment with this review reference. Use info for observations, warning for concrete issues, and critical for severe issues. Anchor each finding inline to the most relevant line in the reviewed diff, including findings that span multiple files. Supply the repository-relative path, old or new side, and line number from that side. Use general placement only when no diff line illustrates the finding.",
        ctx.reference()
    ))
}

pub fn apply(app: &mut App, change: Change, tx: &mut Tx) {
    match change {
        Change::Publish { id, event } => app.kernel.slots.get_mut(&LINE_COMMENTS).reviews.publish(&id, event),
        Change::Select { key, context } => binding::set(&key, context),
        Change::Insert(c) => {
            crate::line_comments::local::attach(app, &c);
            local::capture::insert(app, c, local::capture::Caller::Plugin, None);
        }
        Change::InsertAndConfirm(c, done) => {
            crate::line_comments::local::attach(app, &c);
            let id = c.id.clone();
            local::capture::insert(app, c, local::capture::Caller::Plugin, Some(Box::new(move |result| match result {
                Ok(()) => done.complete(id),
                Err(error) => done.reject(format!("Could not save review comment: {error}")),
            })));
        }
        Change::Draft { server, sid, id, action } => {
            if !same_server_context(app, &server) || app.active_session_id() != Some(&sid) {
                return;
            }
            match action {
                DraftAction::Resolve => review::resolve_draft(app, &server, &sid, &id, tx),
                DraftAction::Attach => crate::line_comments::reattach_draft(app, &sid, &id, tx),
                DraftAction::Collect => {
                    opencode_feature_annotations::line_comments::collect_draft(app, &sid, &id, tx);
                }
            }
        }
        Change::Action { id, action } => {
            let store = &mut app.kernel.slots.get_mut(&LINE_COMMENTS).reviews;
            match action {
                Action::Resolve => review::close(app, &id, review::Close::Resolve),
                Action::Pin => {
                    store.step(&id, review::Event::Pin);
                }
                Action::Unpin => {
                    store.step(&id, review::Event::Unpin);
                }
                Action::Edit(body) => {
                    if let Some(review::Snapshot::Local { local }) = store.get(&id).map(|c| &c.snapshot) {
                        let sid = local.session.clone();
                        crate::line_comments::local::edit(app, &sid, &id, &body, false);
                    } else {
                        store.edit(&id, body);
                    }
                }
                Action::Remove => review::close(app, &id, review::Close::Remove),
                Action::Collect => crate::line_comments::local::attach_to_draft(app, &id, false, tx),
                Action::Attach => crate::line_comments::local::attach_existing(app, &id, tx),
                Action::Send => {
                    if !app.send_review_comment(&id, tx) {
                        crate::status_toast::fail(
                            app,
                            opencode_i18n::t!("rune.review.sendFailed"),
                            opencode_i18n::t!("rune.review.sendRetry"),
                        );
                    }
                }
            }
        }
    }
    tx.instant();
}

#[derive(serde::Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "lowercase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub(crate) enum InputPlacement {
    General,
    File { path: String },
    Inline {
        excerpt: Option<String>,
        source_version: Option<String>,
        path: String,
        other_path: Option<String>,
        side: review::Side,
        start_line: u32,
        end_line: Option<u32>,
    },
}

pub(crate) enum Target<'a> {
    Reference(&'a str),
    Local,
    #[cfg(not(target_arch = "wasm32"))]
    Journal(&'a opencode_kit::model::SessionInfo),
}

pub(crate) fn make_comment(
    app: &App,
    id: String,
    sid: &str,
    target: Target<'_>,
    body: String,
    author: review::Author,
    placement: InputPlacement,
) -> Result<review::Comment, &'static str> {
    if body.trim().is_empty() {
        return Err("Review comment body is empty");
    }
    // Like packages/desktop/apps/desktop/src/plugin_host/services/comments.rs, keep
    // comments session-scoped. A tool's origin stays fixed even when the user changes tabs.
    let Target::Reference(reference) = target else {
        if !binding::unbound(&key(app, sid)) {
            return Err("Cannot confirm a local review. Hosted snapshots require the supplied review reference.");
        }
        return local::make(app, id, sid, target, body, author, placement);
    };
    if reference.starts_with(local::PREFIX) {
        return local::make(app, id, sid, target, body, author, placement);
    }
    let ctx = binding::get(&key(app, sid))
        .filter(|c| c.reference() == reference)
        .ok_or("Review snapshot is stale. Open the request and start a fresh review.")?;
    let placement = match placement {
        InputPlacement::General => review::Placement::General,
        InputPlacement::File { .. } => return Err("File placement requires a local session review"),
        InputPlacement::Inline {
            path,
            other_path,
            source_version: _,
            excerpt: _,
            side,
            start_line,
            end_line,
        } => ctx
            .anchor(&path, other_path.as_deref(), side, start_line, end_line.unwrap_or(start_line))
            .ok_or("Path and line range must identify a single file and hunk on the selected diff side")?,
    };
    Ok(review::Comment {
        id,
        source_id: None,
        after_id: None,
        created_at: *app.now_ms,
        body,
        author,
        placement,
        visibility: review::Visibility::Visible,
        publication: review::Publication::Local,
        resolution: review::Resolution::Open,
        snapshot: ctx.snapshot(server(app), sid.into()),
    })
}

/// FIFO storage operations put the insert on disk before either harness receives its ID.
pub(crate) fn confirm_saved(app: &mut App, id: &str, done: opencode_storage::Done) {
    use crate::line_comments::saved::{NAMESPACE, REVIEW_PREFIX};
    crate::line_comments::poll_saved(app);
    let key = format!("{REVIEW_PREFIX}{id}");
    crate::storage::with_storage(move |storage| storage.state().confirm_present(NAMESPACE, &key, done));
}

fn read_comment(ctx: &HostCtx<'_>, args: DirectArgs<'_>, reference: Option<String>) -> JsResult<review::Comment> {
    let sid = arg_str(ctx, args, 0)?;
    let body = arg_str(ctx, args, 2)?;
    let input = arg_decode(ctx, args, 3, "ReviewPlacementInput")?;
    let level = arg_opt_str(ctx, args, 4)?;
    let invalid = JsError::runtime;
    #[cfg(not(target_arch = "wasm32"))]
    let tool = crate::plugin_host::commands::current_tool_scope(ctx).0;
    #[cfg(target_arch = "wasm32")]
    let tool: Option<Option<String>> = None;
    with_app("Comments:ReviewAdd", |app| {
        let author = match tool {
            Some(Some(caller)) if caller == sid => {
                let severity = match level.as_deref() {
                    Some("info") => review::Severity::Info,
                    Some("warning") => review::Severity::Warning,
                    Some("critical") => review::Severity::Critical,
                    _ => return Err(invalid("Expected info, warning or critical")),
                };
                let label = app
                    .session(&sid)
                    .map(|s| s.agent.as_str())
                    .filter(|s| !s.is_empty())
                    .unwrap_or("Agent")
                    .to_owned();
                review::Author::Agent { severity, label }
            }
            None if reference.is_some() && app.active_session_id() == Some(&sid) && level.is_none() => {
                review::Author::User
            }
            _ => return Err(invalid("Review belongs to another session")),
        };
        let mut bytes = [0u8; 16];
        getrandom::fill(&mut bytes).map_err(|_| invalid("Could not allocate a review comment ID"))?;
        bytes[6] = (bytes[6] & 0x0f) | 0x40;
        bytes[8] = (bytes[8] & 0x3f) | 0x80;
        let hex = format!("{:032x}", u128::from_be_bytes(bytes));
        let id = format!("{}-{}-{}-{}-{}", &hex[..8], &hex[8..12], &hex[12..16], &hex[16..20], &hex[20..]);
        let target = reference.as_deref().map_or(Target::Local, Target::Reference);
        make_comment(app, id, &sid, target, body, author, input).map_err(invalid)
    })
}

pub fn build(ctx: &mut HostCtx<'_>, vmx: &Rc<Vmx>, obj: Val) -> JsResult<()> {
    publication::build(ctx, vmx, obj)?;
    local::install(ctx, vmx, obj);
    forge::install(ctx, vmx, obj)?;
    promotions::install(ctx, vmx, obj)?;
    let plugin = vmx.half.id.clone();
    scope::method(
        ctx,
        vmx,
        obj,
        "ReviewSelect",
        move |ctx, args| {
            let sid = arg_str(ctx, args, 0)?;
            let context = arg_opt_decode(ctx, args, 1, "ReviewSnapshotSpec")?;
            with_app("Comments:ReviewSelect", |app| {
                if app.active_session_id() != Some(&sid) {
                    return Ok(Val::UNDEFINED);
                }
                cx::ask(
                    &plugin,
                    Request::ReviewChange(Box::new(Change::Select {
                        key: key(app, &sid),
                        context,
                    })),
                );
                Ok(Val::UNDEFINED)
            })
        },
    );
    scope::method(ctx, vmx, obj, "ReviewContext", |ctx, args| {
        let sid = arg_str(ctx, args, 0)?;
        with_app("Comments:ReviewContext", |app| {
            cx::read(Dep::Comments(sid.clone()));
            let Some(c) = binding::get(&key(app, &sid))
            else {
                return Ok(Val::NULL);
            };
            Ok(json_to_val(
                ctx,
                &json!({"url":c.url,"head":c.head,"base":c.base,"reference":c.reference()}),
            ))
        })
    });
    scope::method(ctx, vmx, obj, "ReviewList", |ctx, args| {
        let sid = arg_str(ctx, args, 0)?;
        let url = arg_str(ctx, args, 1)?;
        with_app("Comments:ReviewList", |app| {
            cx::read(Dep::Comments(sid.clone()));
            let owner = review::ReviewKey {
                server: server(app),
                session: sid,
                url,
            };
            Ok(json_to_val(
                ctx,
                &json!(
                    app.kernel
                        .slots
                        .get(&LINE_COMMENTS)
                        .reviews
                        .for_review(&owner)
                ),
            ))
        })
    });
    let plugin = vmx.half.id.clone();
    scope::method(ctx, vmx, obj, "ReviewAdd", move |ctx, args| {
        let c = read_comment(ctx, args, Some(arg_str(ctx, args, 1)?))?;
        let id = ctx.new_str(&c.id);
        cx::ask(&plugin, Request::ReviewChange(Box::new(Change::Insert(c))));
        Ok(id)
    });
    let plugin = vmx.half.id.clone();
    scope::async_method(ctx, vmx, obj, "ReviewAddAsync", move |ctx, args, done| {
        with_app("Comments.ReviewAddAsync", |app| {
            if !app.persists() || !crate::line_comments::saved::loaded(app.kernel.slots.get(&LINE_COMMENTS)) {
                return Err(JsError::runtime("Review storage is not ready"));
            }
            Ok(())
        })?;
        let reference = if args.get(1).is_undefined() { None } else { Some(arg_str(ctx, args, 1)?) };
        let c = read_comment(ctx, args, reference)?;
        cx::ask(&plugin, Request::ReviewChange(Box::new(Change::InsertAndConfirm(c, done))));
        Ok(())
    })?;
    let plugin = vmx.half.id.clone();
    scope::method(
        ctx,
        vmx,
        obj,
        "ReviewAction",
        move |ctx, args| {
            let id = arg_str(ctx, args, 0)?;
            let action = arg_str(ctx, args, 1)?;
            let text = arg_opt_str(ctx, args, 2)?;
            with_app("Comments:ReviewAction", |app| {
                let store = app.kernel.slots.get(&LINE_COMMENTS);
                let Some(c) = store.reviews.get(&id) else {
                    let action = match action.as_str() {
                        "resolve" => DraftAction::Resolve,
                        "attach" => DraftAction::Attach,
                        "collect" => DraftAction::Collect,
                        _ => return Ok(Val::bool(false)),
                    };
                    let Some((server, sid)) = active_target_ref(app) else {
                        return Ok(Val::bool(false));
                    };
                    if !store.session(server, sid).is_some_and(|s| s.list().iter().any(|c| c.id == id)) {
                        return Ok(Val::bool(false));
                    }
                    cx::ask(&plugin, Request::ReviewChange(Box::new(Change::Draft {
                        server: server.clone(),
                        sid: sid.into(),
                        id,
                        action,
                    })));
                    return Ok(Val::bool(true));
                };
                if c.source_id.is_some() || !app.active_session_id().is_some_and(|sid| {
                    c.snapshot.belongs_to(&server(app), sid) && match &c.snapshot {
                        review::Snapshot::Local { local: owner } => local::owner(app, sid).as_ref() == Some(owner),
                        review::Snapshot::Hosted { .. } => true,
                    }
                })
                {
                    return Ok(Val::bool(false));
                }
                let action = match action.as_str() {
                    "resolve" if matches!(c.snapshot, review::Snapshot::Local { .. }) => Action::Resolve,
                    "pin" => Action::Pin,
                    "unpin" => Action::Unpin,
                    "remove" => Action::Remove,
                    "collect" if c.resolution == review::Resolution::Open => Action::Collect,
                    "attach" if c.resolution == review::Resolution::Open => Action::Attach,
                    "send" => Action::Send,
                    "edit" => match text.filter(|t| !t.trim().is_empty()) {
                        Some(t) => Action::Edit(t),
                        None => return Ok(Val::bool(false)),
                    },
                    _ => return Ok(Val::bool(false)),
                };
                cx::ask(
                    &plugin,
                    Request::ReviewChange(Box::new(Change::Action { id, action })),
                );
                Ok(Val::bool(true))
            })
        },
    );
    Ok(())
}
