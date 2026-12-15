//! Local findings belong to a session's repository across branch/base changes. Original
//! coordinates are durable. Only the displayed projection follows the selected comparison.
use super::{InputPlacement, LINE_COMMENTS, review, server, with_app};
use crate::{
    App,
    plugin_host::cx::{self, Dep},
};
use opencode_plugin_runtime::js::{HostCtx, Val, arg_str, json_to_val, method};
use rune_kit::diff::{FileDiff, Side};
use serde_json::{Value, json};
use sha1::{Digest, Sha1};

pub(crate) const PREFIX: &str = "local-review:";
const MAX_EXCERPT: usize = 16 * 1024;
const MAX_LINES: u32 = 128;

pub(crate) fn owner(app: &App, sid: &str) -> Option<review::LocalOwner> {
    let info = app.session(sid)?;
    #[cfg(not(target_arch = "wasm32"))]
    if crate::servers::runtime::session_server_key(app, sid)?
        != *crate::servers::runtime::active(app)
    {
        return None;
    }
    owner_for(app, info)
}

fn owner_for(app: &App, info: &opencode_kit::model::SessionInfo) -> Option<review::LocalOwner> {
    let repository = if info.project.is_empty() || info.project.as_str() == "global" {
        info.directory.as_str()
    } else {
        info.project.as_str()
    };
    if repository.is_empty() {
        return None;
    }
    Some(review::LocalOwner {
        server: server(app),
        session: info.id.as_str().into(),
        repository: repository.into(),
    })
}

pub(crate) fn reference(owner: &review::LocalOwner) -> String {
    format!(
        "{PREFIX}{:x}",
        Sha1::digest(json!(owner).to_string().as_bytes())
    )
}

pub(crate) fn valid_path(path: &str) -> bool {
    !path.is_empty()
        && path.len() <= 4096
        && !path.contains(['\\', ':', '\0'])
        && path
            .split('/')
            .all(|segment| !matches!(segment, "" | "." | ".."))
}

fn side(value: review::Side) -> Side {
    match value {
        review::Side::Old => Side::Old,
        review::Side::New => Side::New,
    }
}

fn file<'a>(app: &'a App, sid: &str, path: &str, side: Side) -> Option<&'a FileDiff> {
    let doc = &app
        .kernel
        .slots
        .get(&crate::review::REVIEW)
        .sessions
        .get(sid)?
        .diffs;
    let mut files = doc.files().iter().filter(|f| {
        let name = match side {
            Side::Old => &f.old_path,
            Side::New => &f.new_path,
        };
        name.as_deref() == Some(path)
    });
    let result = files.next()?;
    files.next().is_none().then_some(result)
}

fn capture(file: &FileDiff, side: Side, start: u32, end: u32) -> Option<String> {
    for hunk in &file.hunks {
        let mut lines = hunk
            .lines
            .iter()
            .filter_map(|line| Some((line.number(side)?, line.text.as_str())))
            .filter(|(n, _)| (start..=end).contains(n));
        let mut excerpt = String::new();
        for n in start..=end {
            let Some((number, text)) = lines.next() else {
                break;
            };
            if n != number || excerpt.len() + text.len() + 1 > MAX_EXCERPT {
                break;
            }
            if n > start {
                excerpt.push('\n');
            }
            excerpt.push_str(text);
            if n == end {
                return Some(excerpt);
            }
        }
    }
    None
}

pub(super) fn make(
    app: &App,
    id: String,
    sid: &str,
    target: super::Target<'_>,
    body: String,
    author: review::Author,
    input: InputPlacement,
) -> Result<review::Comment, &'static str> {
    let local = match target {
        super::Target::Reference(token) => owner(app, sid).filter(|o| reference(o) == token),
        super::Target::Local => owner(app, sid),
        #[cfg(not(target_arch = "wasm32"))]
        super::Target::Journal(info) => {
            if info.id != sid || !crate::servers::runtime::active(app).is_sidecar() {
                return Err("Invalid review session");
            }
            owner_for(app, info)
        }
    }.ok_or("Review belongs to another session or repository")?;
    if body.len() > 64 * 1024 {
        return Err("Review comment exceeds 64 KiB");
    }
    let placement = match input {
        InputPlacement::General => review::Placement::General,
        InputPlacement::File { path } if valid_path(&path) => review::Placement::File { path },
        InputPlacement::Inline {
            path,
            side: placement_side,
            start_line,
            end_line,
            excerpt,
            source_version,
            ..
        } if valid_path(&path) => {
            let end_line = end_line.unwrap_or(start_line);
            if start_line == 0 || end_line < start_line || end_line - start_line >= MAX_LINES {
                return Err("Review line range must contain 1 to 128 consecutive lines");
            }
            let excerpt = match excerpt {
                Some(text) if text.len() <= MAX_EXCERPT => text.replace("\r\n", "\n"),
                Some(_) => return Err("Review excerpt exceeds 16 KiB"),
                None => file(app, sid, &path, side(placement_side))
                    .and_then(|f| capture(f, side(placement_side), start_line, end_line))
                    .unwrap_or_default(),
            };
            if !excerpt.is_empty()
                && excerpt.split('\n').count() != (end_line - start_line + 1) as usize
            {
                return Err("Excerpt must contain exactly the selected source lines");
            }
            review::Placement::Line {
                source_version: source_version.filter(|v| v.strip_prefix("sha256:").is_some_and(|hex|
                    hex.len() == 64 && hex.bytes().all(|b| b.is_ascii_hexdigit())))
                    .or_else(|| crate::review::context::anchor_version(app, sid, &path, side(placement_side))),
                path,
                side: placement_side,
                start_line,
                end_line,
                excerpt,
            }
        }
        _ => return Err("Expected a repository-relative review path"),
    };
    Ok(review::Comment {
        id,
        snapshot: review::Snapshot::Local { local },
        created_at: *app.now_ms,
        author,
        body,
        placement,
        visibility: review::Visibility::Visible,
        publication: review::Publication::Local,
        resolution: review::Resolution::Open,
    })
}

// The official preview takes annotations on a side of one file
// (packages/gui-plugins/src/review/panel.tsx). Ambiguous excerpts stay in the file group.
fn projection(app: &App, sid: &str, placement: &review::Placement) -> Option<Value> {
    let review::Placement::Line {
        path,
        side: original,
        start_line,
        excerpt,
        ..
    } = placement
    else {
        return None;
    };
    if excerpt.trim().is_empty() {
        return None;
    }
    let side = side(*original);
    let file = file(app, sid, path, side)?;
    let needle: Vec<_> = excerpt.split('\n').collect();
    let mut found = None;
    for hunk in &file.hunks {
        for (index, line) in hunk.lines.iter().enumerate() {
            let Some(start) = line.number(side) else {
                continue;
            };
            if line.text != needle[0] {
                continue;
            }
            let actual = hunk.lines[index..]
                .iter()
                .filter_map(|l| Some((l.number(side)?, l.text.as_str())));
            if !actual.take(needle.len()).eq(needle
                .iter()
                .enumerate()
                .map(|(i, s)| (start.saturating_add(i as u32), *s)))
            {
                continue;
            }
            if found.replace(start).is_some() {
                return None;
            }
        }
    }
    let start = found?;
    if start != *start_line {
        // A patch may show a copy of the original lines while the original still lives in
        // a folded gap. Only relocate when the complete side confirms a single occurrence.
        let doc = app
            .kernel
            .slots
            .get(&crate::review::REVIEW)
            .sessions
            .get(sid)?;
        let text = file.text(side).or_else(|| {
            (side == Side::New)
                .then(|| doc.working_text(file.path()))
                .flatten()
        })?;
        let mut lines = text.lines();
        let mut matched = None;
        let mut number = 0u32;
        while let Some(first) = lines.next() {
            number = number.saturating_add(1);
            if first == needle[0]
                && lines
                    .clone()
                    .take(needle.len() - 1)
                    .eq(needle[1..].iter().copied())
            {
                if matched.replace(number).is_some() {
                    return None;
                }
            }
        }
        if matched != Some(start) {
            return None;
        }
    }
    Some(
        json!({"path": file.path(), "side": original, "startLine":start, "endLine":start.saturating_add(needle.len() as u32 - 1)}),
    )
}

/// Preserve the original placement and hunk-only projection for existing consumers.
fn comparison_context(app: &App, sid: &str, p: &review::Placement) -> (Value, Value) {
    use crate::review::context::{Status, read_anchor};
    let review::Placement::Line {path, side: original, start_line, end_line, excerpt, source_version} = p else {
        return (Value::Null, Value::Null);
    };
    if excerpt.trim().is_empty() {
        return (json!({"status":"unavailable","reason":"No saved excerpt to verify this location"}), Value::Null);
    }
    let side = side(*original);
    let status = read_anchor(app, sid, path, side, *start_line, *end_line, Some(excerpt), 3, source_version.as_deref());
    match status {
        Status::Pending => (json!({"status":"loading"}), Value::Null),
        Status::Unavailable(reason) => (json!({"status":"unavailable","reason":reason}), Value::Null),
        Status::NoSource(reason) => {
            if let Some(saved) = source_version
                && crate::review::context::anchor_version(app, sid, path, side).as_ref() != Some(saved)
            {
                return (json!({"status":"unavailable","reason":reason}), Value::Null);
            }
            // Patch-only history can still provide the saved lines at the original coordinates.
            let fallback = file(app, sid, path, side).and_then(|f| {
                let idx = f.hunks.partition_point(|h| h.first(side) <= *start_line);
                let h = f.hunks.get(idx.checked_sub(1)?)?;
                let actual = h.lines.iter().filter_map(|line| Some((line.number(side)?, line.text.as_str())))
                    .filter(|(n,_)| (*start_line..=*end_line).contains(n));
                actual.eq((*start_line..=*end_line).zip(excerpt.split('\n'))).then(||
                    json!({"path":f.path(),"side":original,"startLine":start_line,"endLine":end_line}))
            });
            (json!({"status":"unavailable","reason":reason}), fallback.unwrap_or(Value::Null))
        }
        Status::Ready(w) => {
            let display = file(app, sid, path, side).map_or(path.as_str(), FileDiff::path);
            (json!({"status":"ready","path":display,"side":original,"startLine":w.start,
                "endLine":w.end,"firstLine":w.first,"totalLines":w.total,"text":w.text}),
             json!({"path":display,"side":original,"startLine":w.start,"endLine":w.end}))
        }
    }
}

pub(super) fn install(ctx: &mut HostCtx<'_>, obj: Val) {
    method(ctx, obj, "ReviewLocalContext", |ctx, args| {
        let sid = arg_str(ctx, args, 0)?;
        with_app("Comments.ReviewLocalContext", |app| {
            cx::read(Dep::Routed);
            let Some(owner) = owner(app, &sid).filter(|_| app.active_session_id() == Some(&sid))
            else {
                return Ok(Val::NULL);
            };
            Ok(json_to_val(
                ctx,
                &json!({"repository":owner.repository,"reference":reference(&owner)}),
            ))
        })
    });
    method(ctx, obj, "ReviewLocalSelection", |ctx, args| {
        let sid = arg_str(ctx, args, 0)?;
        let path = arg_str(ctx, args, 1)?;
        with_app("Comments.ReviewLocalSelection", |app| {
            let Some((sr,f,side,start,end))=crate::plugin_host::native::diff::companion::selected_lines(app,&sid,&path) else {return Ok(Val::NULL)};
            let doc=sr.display();
            if end - start >= MAX_LINES { return Err(opencode_plugin_runtime::js::JsError::runtime("Select up to 128 lines")); }
            let source_path = if side == Side::Old { &f.old_path } else { &f.new_path };
            let Some(source_path) = source_path else { return Ok(Val::NULL) };
            let excerpt = capture(f, side, start, end).or_else(|| {
                let index = doc.file_index(&path)?;
                let mut text = String::new();
                for n in start..=end {
                    let line = doc.side_line(index, side, n)?;
                    if text.len() + line.len() + 1 > MAX_EXCERPT { return None }
                    if n > start { text.push('\n') }
                    text.push_str(line);
                }
                Some(text)
            });
            Ok(json_to_val(ctx, &json!({"kind":"inline","path":source_path,"side":if side == Side::Old {"old"} else {"new"},
                "startLine":start,"endLine":end,"excerpt":excerpt})))
        })
    });
    method(ctx, obj, "ReviewLocalList", |ctx, args| {
        let sid = arg_str(ctx, args, 0)?;
        let id = opencode_plugin_runtime::js::arg_opt_str(ctx, args, 1)?;
        let context = opencode_plugin_runtime::js::arg_opt_bool(args, 2)?.unwrap_or(false);
        with_app("Comments.ReviewLocalList", |app| {
            cx::read(Dep::Comments(sid.clone()));
            cx::read(Dep::Diff(sid.clone()));
            let Some(owner) = owner(app, &sid).filter(|_| app.active_session_id() == Some(&sid))
            else {
                return Ok(json_to_val(ctx, &json!([])));
            };
            let rows = app
                .kernel
                .slots
                .get(&LINE_COMMENTS)
                .reviews
                .local(&owner, id.as_deref())
                .into_iter()
                .map(|comment| {
                    let mut value = json!(comment);
                    value["resolution"] = json!(comment.resolution);
                    if context {
                        let (window, projected) = comparison_context(app, &sid, &comment.placement);
                        value["context"] = window;
                        value["projected"] = projected;
                    } else {
                        value["projected"] = projection(app, &sid, &comment.placement).unwrap_or(Value::Null);
                    }
                    value
                })
                .collect::<Vec<_>>();
            Ok(json_to_val(ctx, &Value::Array(rows)))
        })
    });
}
