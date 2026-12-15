//! Shared request for the plugin host and the local agent bridge.
use super::{Descriptor, resolve, session};
use crate::{App, plugin_host::services::with_app};
use opencode_plugin_runtime::js::{HostCtx, JsResult, Val, arg_decode, async_method, json_to_data};
use rune_kit::diff::{LineRange, LineRef, Side};
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Target {
    path: String,
    line: Option<u32>,
    start_line: Option<u32>,
    end_line: Option<u32>,
    side: Option<String>,
    comparison: Option<Descriptor>,
}

/// A cold, revision-aware read can outlive the invoking plugin frame. Settle both the
/// sidecar and plugin requests after the worker finishes, rechecking ownership on delivery.
pub(crate) fn request(
    app: &mut App,
    sid: String,
    target: Target,
    tx: &mut rune::Tx,
    done: impl FnOnce(&mut App, Value) + Send + 'static,
) {
    poll(app, sid, target, tx, rune::time::Instant::now(), Box::new(done));
}

type Completion = Box<dyn FnOnce(&mut App, Value) + Send>;

fn poll(app: &mut App, sid: String, target: Target, tx: &mut rune::Tx, started: rune::time::Instant, done: Completion) {
    if app.active_session_id() == Some(&sid)
        && let Some(d) = target.comparison.as_ref()
        && let super::SelectionTarget::Physical { physical } = &d.target
        && super::physical::resolve(app, &sid, d, physical).is_err_and(|e| e == super::physical::READING)
        && started.elapsed() < std::time::Duration::from_secs(3)
    {
        app.later(Box::new(move |app, tx| poll(app, sid, target, tx, started, done)));
        return;
    }
    let result = apply(app, &sid, target, tx);
    done(app, result);
}

fn apply(app: &mut App, sid: &str, target: Target, tx: &mut rune::Tx) -> Value {
    let unavailable = |reason: &str| json!({"status":"unavailable","reason":reason});
    if app.active_session_id() != Some(sid) {
        return unavailable("The originating session is not visible");
    }
    let Some(sr) = session(app, sid) else {
        return unavailable("Review document unavailable");
    };
    let side = match target.side.as_deref() {
        None if target.line.is_none() && target.comparison.as_ref().is_some_and(|d| d.new.is_none()) => Side::Old,
        None | Some("new") => Side::New,
        Some("old") => Side::Old,
        _ => return unavailable("Unknown diff side"),
    };
    let mut start = target.start_line.or(target.line);
    let mut end = target.end_line.or(start);
    if end < start || start == Some(0) || (start.is_none() && end.is_some()) {
        return unavailable("Invalid line range");
    }
    if let Some(d) = target.comparison {
        if d.path != target.path {
            return unavailable("Comparison reference belongs to a different file");
        }
        let original = if side == Side::Old { d.old } else { d.new };
        let resolved = match &d.target {
            super::SelectionTarget::Patch(_) => match resolve(app, sid, &d) {
                Ok(matched) => super::bounds(matched.lines, side),
                Err(e) => return json!({"status":"stale","reason":e}),
            },
            super::SelectionTarget::Physical { physical } => match super::physical::resolve(app, sid, &d, physical) {
                Ok((s, a, b)) if s == side => Some((a, b)),
                Ok(_) => None,
                Err(e) if e == super::physical::READING => return unavailable(&e),
                Err(e) => return json!({"status":"stale","reason":e}),
            },
        };
        let (Some((a, b)), Some((c, e))) = (original, resolved) else {
            return unavailable("Requested side is absent");
        };
        let (first, last) = (start.unwrap_or(a), end.unwrap_or(b));
        if first < a || last > b || last < first || last - a > e - c {
            return unavailable("Range outside the captured selection");
        }
        start = Some(c + (first - a));
        end = Some(c + (last - a));
    }
    let valid = |doc: &crate::code_view::DiffDocState| {
        let Some(i) = doc.file_index(&target.path) else { return false };
        let (Some(a), Some(b)) = (start, end) else { return true };
        b - a < 512 && (a..=b).all(|n| doc.side_line(i, side, n).is_some())
    };
    let clear_filter = sr.hidden_destination(&target.path, start.map(|n| LineRef::new(side, n)))
        || sr.hidden_destination(&target.path, end.map(|n| LineRef::new(side, n)));
    if !valid(if clear_filter { &sr.diffs } else { sr.display() }) {
        return unavailable("Range outside the displayed comparison");
    }
    // The local and hosted panes share one tab. Ask its owner to show this document
    // and release a previously focused off-diff thread before reporting success.
    if !crate::review::ReviewHost::reveal_local_review(app, sid, &target.path, clear_filter) {
        return unavailable("Local review panel unavailable");
    }
    crate::review::ReviewHost::show_review_tab(app, sid, false, tx);
    let sr = app.kernel.slots.get_mut(&crate::review::REVIEW).sessions.get_mut(sid).unwrap();
    if clear_filter {
        sr.git.release();
    }
    sr.navigate(&target.path, start.map(|n| LineRef::new(side, n)), tx);
    if let Some(file) = sr.display().file_index(&target.path) {
        sr.display_mut().state.set_selection(start.zip(end).map(|(a, b)| LineRange {
            file,
            start: LineRef::new(side, a),
            end: LineRef::new(side, b),
        }));
    }
    tx.instant();
    json!({"status":"exact","path":target.path,"side":if side==Side::Old{"old"}else{"new"},"startLine":start,"endLine":end})
}
pub(crate) fn install(ctx: &mut HostCtx<'_>, obj: Val, sid: &str) -> JsResult<()> {
    let id = sid.to_owned();
    opencode_plugin_runtime::js::method(ctx, obj, "Selection", move |ctx, _| {
        with_app("DiffDocument.Selection", |app| {
            Ok(opencode_plugin_runtime::js::json_to_val(ctx, &json!(super::current(app, &id))))
        })
    });
    let id = sid.to_owned();
    opencode_plugin_runtime::js::method(ctx, obj, "CaptureSelection", move |ctx, args| {
        let d: Descriptor = arg_decode(ctx, args, 0, "selection descriptor")?;
        with_app("DiffDocument.CaptureSelection", |app| {
            super::capture(app, &id, &d)
                .map(|s| ctx.new_str(&s))
                .map_err(|why| opencode_plugin_runtime::js::JsError::runtime(&why))
        })
    });
    let sid = sid.to_owned();
    async_method(ctx, obj, "RevealAsync", move |ctx, args, done| {
        let target: Target = arg_decode(ctx, args, 0, "review reveal target")?;
        let sid = sid.clone();
        with_app("DiffDocument.RevealAsync", |app| {
            app.later(Box::new(move |app, tx| {
                request(app, sid, target, tx, move |_, reply| done.complete(json_to_data(&reply)));
            }));
            Ok(())
        })
    })
}
