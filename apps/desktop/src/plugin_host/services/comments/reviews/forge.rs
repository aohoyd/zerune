//! Project immutable forge excerpts through the same side-specific reader as local findings.
use super::{App, Context, Dep, InputPlacement, LINE_COMMENTS, Vmx, cx, local, review, with_app};
use opencode_plugin_runtime::js::{
    HostCtx, JsError, JsResult, Val, arg_decode, arg_opt_bool, arg_str, async_method, json_to_val,
    method,
};
use serde_json::{Value, json};
use sha1::{Digest, Sha1};
use std::rc::Rc;

fn project(app: &App, sid: &str, input: InputPlacement, context: bool) -> Value {
    let InputPlacement::Inline {
        path,
        side,
        start_line,
        end_line,
        excerpt: Some(excerpt),
        source_version,
        ..
    } = input
    else {
        return json!({"context":{"status":"unavailable","reason":"Original source unavailable"}});
    };
    let end_line = end_line.unwrap_or(start_line);
    if !local::valid_path(&path)
        || start_line == 0
        || end_line < start_line
        || end_line - start_line >= local::MAX_LINES
        || excerpt.len() > local::MAX_EXCERPT
        || excerpt.contains('\0')
    {
        return json!({"context":{"status":"unavailable","reason":"Invalid forge source range"}});
    }
    let placement = review::Placement::Line {
        quote: None,
        path,
        side,
        start_line,
        end_line,
        excerpt,
        source_version,
    };
    let mut row = json!({});
    local::project(app, sid, &placement, &mut row, context);
    // A rename alone does not verify a location. Keep unplaced discussions in the list.
    if let Some(fields) = row.as_object_mut() {
        fields.remove("displayPath");
    }
    row
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Origin {
    reference: String,
    source_id: String,
    thread_id: Option<Box<str>>,
    branch_base: String,
    revision: u64,
}

pub(super) fn can_submit(app: &App, sid: &str, origin: &Origin, comment: &review::Comment) -> bool {
    current(app, sid, origin)
        && comment.source_id.as_deref() == Some(&origin.source_id)
        && comment.placement.thread_id() == origin.thread_id.as_deref()
}

pub(super) fn current(app: &App, sid: &str, origin: &Origin) -> bool {
    app.active_session_id() == Some(sid)
        && !matches!(*app.source, crate::Source::Fixture)
        && super::binding::unbound(&super::key(app, sid))
        && local::owner(app, sid).is_some_and(|o| local::reference(&o) == origin.reference)
        && app
            .kernel
            .slots
            .get(&crate::review::REVIEW)
            .sessions
            .get(sid)
            .is_some_and(|sr| {
                sr.mode == crate::review::ChangeMode::Branch
                    && sr.git.branch_base.as_ref() == Some(&origin.branch_base)
                    && sr.git.branch_refs_revision == origin.revision
            })
}

fn prepare(
    app: &App,
    sid: &str,
    origin: &Origin,
    context: Context,
    input: InputPlacement,
    body: String,
) -> Result<review::Comment, &'static str> {
    let store = app.kernel.slots.get(&LINE_COMMENTS);
    if !current(app, sid, origin) || !app.persists() || !crate::line_comments::saved::loaded(store)
    {
        return Err("The review changed or storage is unavailable");
    }
    if body.trim().is_empty()
        || body.len() > 64 * 1024
        || !context.url.starts_with("https://")
        || context.head.is_empty()
        || context.base.is_empty()
    {
        return Err("Invalid review preview or revisions");
    }
    let source = &origin.source_id;
    let reply = source.starts_with("forge-reply-");
    if reply != origin.thread_id.is_some() {
        return Err("Missing or unexpected discussion target");
    }
    let original = store.reviews.get(source);
    let author = match original {
        Some(c)
            if c.resolution == review::Resolution::Open
                && matches!(&c.snapshot, review::Snapshot::Local { local } if local::reference(local) == origin.reference) =>
        {
            c.author.clone()
        }
        None if (reply || source.starts_with("forge-new-")) && source.len() <= 128 => {
            review::Author::User
        }
        None if store
            .session(&app.comment_server_for_session(sid), sid)
            .is_some_and(|s| s.list().iter().any(|c| &c.id == source)) =>
        {
            review::Author::User
        }
        _ => return Err("The original review comment is unavailable"),
    };
    let placement = if let Some(thread_id) = &origin.thread_id {
        if !matches!(input, InputPlacement::General)
            || thread_id.is_empty()
            || thread_id.len() > 128
            || !thread_id.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Err("Invalid discussion target");
        }
        review::Placement::Reply {
            thread_id: thread_id.clone(),
        }
    } else {
        match input {
            InputPlacement::General => review::Placement::General,
            InputPlacement::Inline {
                path,
                other_path,
                side,
                start_line,
                end_line: Some(end),
                ..
            } if matches!(original.map(|c| &c.placement),
                Some(review::Placement::Line { path: p, side: s, start_line: a, end_line: b, .. })
                    if p == &path && s == &side && end.checked_sub(start_line) == b.checked_sub(*a)) =>
            {
                context
                    .anchor(&path, other_path.as_deref(), side, start_line, end)
                    .ok_or("The line range is outside the request diff")?
            }
            _ => return Err("The original review location is unavailable"),
        }
    };
    // Keep the marker stable even if the request advances after a lost response.
    let identity = json!([origin.reference, context.url, source]);
    Ok(review::Comment {
        id: format!("forge-{:x}", Sha1::digest(identity.to_string())),
        source_id: Some(source.as_str().into()),
        snapshot: context.snapshot(super::server(app), sid.into()),
        author,
        body,
        placement,
        visibility: review::Visibility::Visible,
        publication: review::Publication::Local,
        resolution: review::Resolution::Open,
        created_at: *app.now_ms,
    })
}

pub(super) fn install(ctx: &mut HostCtx<'_>, vmx: &Rc<Vmx>, obj: Val) -> JsResult<()> {
    method(ctx, obj, "ReviewForgeProject", |ctx, args| {
        let sid = arg_str(ctx, args, 0)?;
        let anchors: Vec<InputPlacement> = arg_decode(ctx, args, 1, "ReviewPlacementInput[]")?;
        let context = arg_opt_bool(args, 2)?.unwrap_or(false);
        with_app("Comments.ReviewForgeProject", |app| {
            cx::read(Dep::Routed);
            cx::read(Dep::Diff(sid.clone()));
            if app.active_session_id() != Some(&sid)
                || local::owner(app, &sid).is_none()
                || app
                    .kernel
                    .slots
                    .get(&crate::review::REVIEW)
                    .sessions
                    .get(&sid)
                    .is_none_or(|sr| sr.mode != crate::review::ChangeMode::Branch)
            {
                return Ok(json_to_val(ctx, &json!([])));
            }
            let mut rows: Vec<_> = anchors
                .into_iter()
                .map(|anchor| project(app, &sid, anchor, context))
                .collect();
            if context {
                local::display_rows(app, &sid, &mut rows);
            }
            Ok(json_to_val(ctx, &Value::Array(rows)))
        })
    });
    let provider = vmx.half.id.clone();
    async_method(
        ctx,
        obj,
        "ReviewForgePrepareAsync",
        move |ctx, args, done| {
            if provider.as_ref() != "change-request" {
                return Err(JsError::runtime(
                    "Only the change-request provider can prepare a post",
                ));
            }
            let sid = arg_str(ctx, args, 0)?;
            let origin = arg_decode(ctx, args, 1, "ReviewForgeOrigin")?;
            let context = arg_decode(ctx, args, 2, "ReviewSnapshotSpec")?;
            let placement = arg_decode(ctx, args, 3, "ReviewPlacementInput")?;
            let body = arg_str(ctx, args, 4)?;
            with_app("Comments.ReviewForgePrepareAsync", |app| {
                let comment = prepare(app, &sid, &origin, context, placement, body)
                    .map_err(JsError::runtime)?;
                let id = comment.id.clone();
                let lease = super::publication::claim(&id)
                    .map_err(|e| JsError::runtime(e.to_string()))?
                    .ok_or_else(|| JsError::runtime("This post is already in progress"))?;
                app.later(Box::new(move |app: &mut App, _: &mut rune::Tx| {
                    if !current(app, &sid, &origin) {
                        done.reject("The review changed");
                        return;
                    }
                    // A failed save can leave the preview in memory. Confirm it again
                    // without resetting publication or assigning its marker to another post.
                    let reviews = &mut app.kernel.slots.get_mut(&LINE_COMMENTS).reviews;
                    if let Some(saved) = reviews.get(&id) {
                        if saved.snapshot != comment.snapshot
                            || saved.source_id != comment.source_id
                            || saved.author != comment.author
                            || saved.body != comment.body
                            || saved.placement != comment.placement
                        {
                            done.reject("This post already exists. Refresh and retry it.");
                            return;
                        }
                    } else {
                        reviews.insert_record(comment);
                    }
                    let key = id.clone();
                    super::confirm_saved(
                        app,
                        &key,
                        Box::new(move |result| {
                            drop(lease);
                            match result {
                                Ok(()) => done.complete(id),
                                Err(error) => {
                                    done.reject(format!("Could not save this post: {error}"))
                                }
                            }
                        }),
                    );
                }));
                Ok(())
            })
        },
    )
}
