//! Local findings belong to a session's repository across branch/base changes. Original
//! coordinates are durable. Only the displayed projection follows the selected comparison.
use super::{InputPlacement, LINE_COMMENTS, Vmx, review, scope, server, with_app};
use crate::{
    App,
    plugin_host::cx::{self, Dep},
};
use opencode_plugin_runtime::js::{HostCtx, Val, arg_str, json_to_val};
use rune_kit::diff::{DiffMode, FileDiff, Side, SplitRow};
use serde_json::{Value, json};
use sha1::{Digest, Sha1};
use std::collections::HashMap;

pub(crate) mod capture;

pub(crate) const PREFIX: &str = "local-review:";
pub(crate) const MAX_EXCERPT: usize = 16 * 1024;
pub(crate) const MAX_LINES: u32 = 128;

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

pub(crate) fn display_path<'a>(
    app: &'a App, sid: &str, path: &'a str, original: review::Side,
) -> &'a str {
    file(app, sid, path, side(original))
        .or_else(|| file(app, sid, path, Side::Old)
            .filter(|f| f.status == rune_kit::diff::FileStatus::Renamed))
        .map_or(path, FileDiff::path)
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

pub(crate) fn make(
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
                Some(text) if text.len() > MAX_EXCERPT => return Err("Review excerpt exceeds 16 KiB"),
                Some(text) if text.contains('\0') => return Err("Expected a text review excerpt"),
                Some(text) => text.replace("\r\n", "\n"),
                None => String::new(),
            };
            if !excerpt.is_empty()
                && excerpt.split('\n').count() != (end_line - start_line + 1) as usize
            {
                return Err("Excerpt must contain exactly the selected source lines");
            }
            review::Placement::Line {
                quote: None,
                source_version: source_version.filter(|v| v.strip_prefix("sha256:").is_some_and(|hex|
                    hex.len() == 64 && hex.bytes().all(|b| b.is_ascii_hexdigit())))
                    .or_else(|| (!excerpt.is_empty()).then(||
                        crate::review::context::anchor_version(app, sid, &path, side(placement_side))).flatten()),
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
        source_id: None,
        after_id: None,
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

// Keep the preview on the displayed file (packages/desktop/plugins/review/panel.js),
// even when its historical side used the name saved in the comment.
pub(super) fn project(app: &App, sid: &str, placement: &review::Placement, value: &mut Value, context: bool) {
    use crate::review::context::{Status, read_anchor};
    if let review::Placement::File { path } = placement {
        let display = display_path(app, sid, path, review::Side::New);
        if display != path {
            value["displayPath"] = json!(display);
        }
        return;
    }
    let review::Placement::Line {
        path, side: original, start_line, end_line, excerpt, source_version, ..
    } = placement else { return };
    let side = side(*original);
    let display = display_path(app, sid, path, *original);
    let source = if side == Side::New { display } else { path };
    if display != path {
        value["displayPath"] = json!(display);
    }
    let status = if excerpt.is_empty() && source_version.is_none() {
        Status::Unavailable("No saved excerpt to verify this location")
    } else {
        let read = if context && cx::rendering().as_deref() == Some("review") {
            crate::review::context::display_anchor
        } else { read_anchor };
        read(app, sid, source, side, *start_line, *end_line, Some(excerpt), 3, source_version.as_deref())
    };
    let range = |start: u32, end: u32| {
        json!({"path":display, "side":original, "startLine":start, "endLine":end})
    };
    let window = match status {
        Status::Pending => json!({"status":"loading"}),
        Status::Unavailable(reason) => json!({"status":"unavailable","reason":reason}),
        Status::NoSource(reason) => {
            // Patch-only history verifies coordinates only on the same immutable revision.
            if let Some(saved) = source_version.as_ref().filter(|v| v.starts_with("git:"))
                && side == Side::Old
                && crate::review::context::anchor_version(app, sid, path, side).as_ref() == Some(saved)
                && file(app, sid, path, side).and_then(|f| capture(f, side, *start_line, *end_line)).as_ref() == Some(excerpt)
            {
                value["projected"] = range(*start_line, *end_line);
            }
            json!({"status":"unavailable","reason":reason})
        }
        Status::Ready(w) => {
            if !context {
                if file(app, sid, source, side).and_then(|f| capture(f, side, w.start, w.end)).as_ref() == Some(excerpt) {
                    value["projected"] = range(w.start, w.end);
                }
                return;
            }
            value["projected"] = range(w.start, w.end);
            json!({"status":"ready","path":display,"side":original,"startLine":w.start,
                "endLine":w.end,"firstLine":w.first,"totalLines":w.total,"text":w.text})
        }
    };
    if context {
        value["context"] = window;
    }
}

// Collapsing a file removes its viewport rows. Count the projected code rows
// instead, scanning each requested file once and indexing only comment anchors.
pub(super) fn display_rows(app: &App, sid: &str, records: &mut [Value]) {
    let Some(sr) = app.kernel.slots.get(&crate::review::REVIEW).sessions.get(sid)
        .filter(|sr| sr.git.filtered()) else { return };
    let doc = sr.display();
    let mut files = HashMap::<usize, HashMap<(Side, u32), Vec<usize>>>::new();
    for (i, record) in records.iter().enumerate() {
        let (path, side, end) = if let Some(p) = record.get("projected") {
            (&p["path"], &p["side"], &p["endLine"])
        } else {
            (&record["file"], &record["side"], &record["stopLine"])
        };
        let Some(file) = path.as_str().and_then(|p| doc.file_index(p)) else { continue };
        let Some(end) = end.as_u64() else { continue };
        let side = if side == "old" { Side::Old } else { Side::New };
        files.entry(file).or_default().entry((side, end as u32)).or_default().push(i);
    }
    for (file, mut anchors) in files {
        let mut row = 0;
        let mut mark = |old: Option<u32>, new: Option<u32>| {
            for (side, line) in [(Side::Old, old), (Side::New, new)] {
                if let Some(ids) = line.and_then(|n| anchors.remove(&(side, n))) {
                    for i in ids {
                        records[i]["displayRow"] = json!(row);
                    }
                }
            }
            row += 1;
        };
        for hunk in &doc.files()[file].hunks {
            if doc.mode() == DiffMode::Unified {
                for line in &hunk.lines {
                    mark(line.old, line.new);
                }
            } else {
                for split in hunk.split_rows() {
                    let (left, right) = match split {
                        SplitRow::Line(i) => (i, i),
                        SplitRow::Pair { del, add } => (del, add),
                    };
                    mark(hunk.lines[left].old, hunk.lines[right].new);
                }
            }
        }
    }
}

pub(super) fn install(ctx: &mut HostCtx<'_>, vmx: &Vmx, obj: Val) {
    scope::method(ctx, vmx, obj, "ReviewLocalContext", |ctx, args| {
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
    scope::method(ctx, vmx, obj, "ReviewLocalSelection", |ctx, args| {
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
    // Keep diff dependencies out of Comments.List for consumers outside Review.
    scope::method(ctx, vmx, obj, "ReviewLocalDrafts", |ctx, args| {
        let sid = arg_str(ctx, args, 0)?;
        let id = opencode_plugin_runtime::js::arg_opt_str(ctx, args, 1)?;
        with_app("Comments.ReviewLocalDrafts", |app| {
            cx::read(Dep::Routed);
            if app.active_session_id() != Some(&sid) {
                return Ok(json_to_val(ctx, &json!([])));
            }
            cx::read(Dep::Comments(sid.clone()));
            let Some(session) = app.kernel.slots.get(&LINE_COMMENTS).session(&app.comment_server_for_session(&sid), &sid) else {
                return Ok(json_to_val(ctx, &json!([])));
            };
            cx::read(Dep::Diff(sid.clone()));
            let review = app.kernel.slots.get(&crate::review::REVIEW).sessions.get(&sid);
            let doc = review.map(|sr| sr.display());
            let mut rows = session.list().iter()
                .filter(|c| id.as_ref().is_none_or(|id| id == &c.id))
                .map(|c| {
                    let side = c.selection.anchor_side();
                    let end = c.selection.anchor_line();
                    let start = if c.selection.crosses_sides() { end } else { c.selection.ordered().0 };
                    let file = doc.and_then(|doc| doc.file_index(&c.file));
                    json!({
                        "id": c.id, "file": c.file, "comment": c.comment,
                        "side": if side == Side::Old { "old" } else { "new" },
                        "startLine": start, "stopLine": end, "inDocument": file.is_some(),
                    })
                })
                .collect::<Vec<_>>();
            display_rows(app, &sid, &mut rows);
            Ok(json_to_val(ctx, &Value::Array(rows)))
        })
    });
    scope::method(ctx, vmx, obj, "ReviewLocalList", |ctx, args| {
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
            let mut rows = app
                .kernel
                .slots
                .get(&LINE_COMMENTS)
                .reviews
                .local(&owner, id.as_deref())
                .into_iter()
                .map(|comment| {
                    let mut value = json!(comment);
                    value["resolution"] = json!(comment.resolution);
                    project(app, &sid, &comment.placement, &mut value, context);
                    value
                })
                .collect::<Vec<_>>();
            if context {
                display_rows(app, &sid, &mut rows);
            }
            Ok(json_to_val(ctx, &Value::Array(rows)))
        })
    });
}
