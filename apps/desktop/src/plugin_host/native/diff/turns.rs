//! The bundled Review window holds a handle, never patch text or a checkout path to read.
//! packages/desktop/plugins/review/panel.js keeps its ordinary session document for Git.
use super::super::custom_diff::{self, CUSTOM_DIFFS};
use super::{Dep, Vmx, cx, defer_review_action, with_app};
use crate::{
    App,
    review::turns::{self, Document, File, Pin, Preview, State, View},
    session::agents::turn_review::{self as journal, Action, Outcome, Summary},
};
use opencode_plugin_runtime::js::{
    HostCtx, Val, arg_opt_bool, arg_opt_str, arg_str, data_to_val, json_to_data, method,
};
use rune_kit::diff::{FileDiff, FileStatus, parse_folded};
use serde_json::{Value, json};
use std::rc::Rc;
use std::sync::Weak;

pub(crate) struct Notice {
    file: usize,
    reason: &'static str,
}

pub(in crate::plugin_host::native) fn notices(id: u64) -> Option<custom_diff::request::Notices> {
    cx::with_app(|s| {
        let (_, doc) = pinned(s, id)?;
        let notes = &doc.preview.visible()?.notices;
        Some(custom_diff::request::Notices::historical(notes.iter().map(
            |note| {
                let text = match note.reason {
                    "oversized" => opencode_i18n::t!("rune.review.turn.oversized"),
                    "binary" => opencode_i18n::t!("rune.review.turn.binary"),
                    "limit" => opencode_i18n::t!("rune.review.turn.limit"),
                    _ => opencode_i18n::t!("rune.review.turn.unavailable"),
                };
                (doc.files[note.file].file.to_string(), text.to_string())
            },
        )))
    })
    .flatten()
}

pub(crate) fn version(s: &App) -> (u64, u64) {
    (journal::version(s), turns::version(s))
}

// Tab titles can be requested before the panel mounts. Read just the pinned
// summary, which remains valid after its journal payload expires.
pub(crate) fn count(s: &App, sid: &str) -> Option<u32> {
    let pin = turns::selection(s, sid)?.pin()?;
    Some(match pin.summary.outcome {
        Outcome::Changed { files, .. } => files,
        _ => 0,
    })
}

pub(super) fn install_count(ctx: &mut HostCtx<'_>, obj: Val) {
    method(
        ctx,
        obj,
        super::binding::KEY_TURN_REVIEW_COUNT.as_str(),
        |ctx, args| {
            let sid = arg_str(ctx, args, 0)?;
            let files = with_app("Diff.TurnReviewCount", |s| Ok(count(s, &sid)))?;
            cx::read(Dep::TurnReviewCount(sid));
            Ok(files.map_or(Val::NULL, |n| Val::num(n.into())))
        },
    );
}

pub(crate) fn next_id() -> u64 {
    custom_diff::next_id()
}

pub(crate) fn release(s: &mut App, id: u64) {
    custom_diff::close_doc(s, "review", id);
}

pub(crate) fn viewed(s: &App, id: u64) -> Vec<bool> {
    let Some(entry) = s.kernel.slots.untracked(&CUSTOM_DIFFS).entries.get(&id) else {
        return Vec::new();
    };
    entry
        .review
        .diffs
        .files()
        .iter()
        .map(|f| entry.review.file_viewed(f.path()))
        .collect()
}

pub(crate) fn pinned(s: &App, id: u64) -> Option<(&Pin, &Document)> {
    let state = turns::selection(s, s.active_session_id()?)?;
    let doc = state.document()?;
    (doc.preview.visible()?.id == id).then_some((state.pin()?, doc))
}

// packages/desktop/crates/opencode-code-view/src/diff/view.rs reports completed
// line selections and gutter presses. Only pinned documents quote them directly.
pub(in crate::plugin_host::native) fn attach(
    s: &mut App,
    id: u64,
    path: &str,
    range: crate::code_view::notes::LineRange,
    tx: &mut rune::Tx,
) -> bool {
    let Some((pin, doc)) = pinned(s, id) else {
        return false;
    };
    let Some(current) = doc.preview.visible() else {
        return true;
    };
    let Some(i) = doc.files.iter().position(|f| f.file.as_ref() == path) else {
        return true;
    };
    if matches!(current.view, View::Single(active) if active != i)
        || current.notices.iter().any(|note| note.file == i)
    {
        return true;
    }
    use crate::session::composer::review_attachment::turn;
    let quote = turn::capture(pin, &doc.files[i], range);
    turn::attach(s, quote, tx);
    true
}

pub(in crate::plugin_host::native) fn totals(s: &App, id: u64) -> Option<(usize, usize, usize)> {
    let (pin, _) = pinned(s, id)?;
    let Outcome::Changed {
        files,
        additions,
        deletions,
    } = pin.summary.outcome
    else {
        return None;
    };
    Some((files as usize, additions as usize, deletions as usize))
}

fn token(s: &App, sid: &str) -> Option<String> {
    let owner = journal::scope(s, sid)?.owner;
    let catalog = journal::catalog(s, sid)?;
    let handle = turns::selection(s, sid)
        .and_then(State::pin)
        .map_or(0, |p| p.handle);
    Some(format!(
        "{owner}/{}/{}/{handle}",
        catalog.project, catalog.generation
    ))
}

fn row(summary: &Summary) -> Value {
    let (status, files, added, removed) = match summary.outcome {
        Outcome::Changed {
            files,
            additions,
            deletions,
        } => ("changed", files, additions, deletions),
        Outcome::Empty => ("empty", 0, 0, 0),
        Outcome::Expired => ("expired", 0, 0, 0),
        Outcome::Unavailable => ("unavailable", 0, 0, 0),
    };
    json!({"key":summary.seq.to_string(), "preview":summary.preview, "overlap":summary.overlap,
        "status":status, "files":files, "added":added, "removed":removed})
}

pub(crate) fn needs_prepare(s: &App, preview: &Preview) -> bool {
    match preview {
        Preview::Idle(_) => true,
        Preview::Mounted(current) => !custom_diff::is_owned_impl(s, "review", current.id),
        Preview::Preparing(..) | Preview::Failed => false,
    }
}

fn info(s: &App, sid: &str, list: bool, vm: u64) -> Option<Value> {
    let catalog = journal::catalog(s, sid)?;
    let mut result = json!({"token":token(s, sid)?, "enabled":catalog.enabled,
        "captureEnabled":journal::capture_enabled(s)});
    if list {
        result["turns"] = Value::Array(catalog.turns.iter().map(row).collect());
    }
    let Some(state) = turns::selection(s, sid) else {
        return Some(result);
    };
    let pin = state.pin()?;
    result["selected"] = pin.summary.seq.to_string().into();
    result["preview"] = pin.summary.preview.as_ref().into();
    result["overlap"] = pin.summary.overlap.into();
    let status = match state {
        State::Git => return None,
        State::Opening(..) | State::Reading(..) => "loading",
        State::Empty(_) => "empty",
        State::Unavailable(_) => "unavailable",
        State::Expired(_) => "expired",
        State::Ready(_, doc) if needs_prepare(s, &doc.preview) => {
            let handle = pin.handle;
            s.later(Box::new(move |s, _| turns::prepare(s, handle, vm)));
            "loading"
        }
        State::Ready(_, doc) => match doc.preview {
            Preview::Failed => "unavailable",
            Preview::Mounted(_) => "ready",
            _ => "loading",
        },
    };
    result["status"] = status.into();
    if let Some(current) = state.document().and_then(|doc| doc.preview.visible())
        && custom_diff::is_owned_impl(s, "review", current.id)
    {
        result["continuous"] = (current.view == View::Continuous).into();
        result["document"] = current.id.into();
    }
    Some(result)
}

pub(super) fn install(ctx: &mut HostCtx<'_>, obj: Val, sid: &str, vmx: &Rc<Vmx>) {
    let id = sid.to_owned();
    let vm = vmx.clone();
    method(ctx, obj, "TurnReview", move |ctx, args| {
        let list = arg_opt_bool(args, 0)?.unwrap_or_default();
        cx::read(Dep::TurnReview);
        with_app("DiffDocument.TurnReview", |s| {
            let Some(info) = info(s, &id, list, vm.vm.get()) else {
                return Ok(Val::NULL);
            };
            Ok(data_to_val(ctx, &json_to_data(&info)))
        })
    });
    let id = sid.to_owned();
    method(ctx, obj, "TurnReviewAction", move |ctx, args| {
        let expected = arg_str(ctx, args, 0)?;
        let action = arg_str(ctx, args, 1)?;
        let value = arg_opt_str(ctx, args, 2)?;
        let id = id.clone();
        defer_review_action("DiffDocument.TurnReviewAction", move |s, tx| {
            if token(s, &id).as_deref() != Some(&expected) {
                return;
            }
            match action.as_str() {
                "git" => turns::close(s),
                "enable" if journal::capture_enabled(s) => journal::configure(s, &id, Action::Enable),
                "disable" if journal::capture_enabled(s) => journal::configure(s, &id, Action::Disable),
                "clear" => journal::configure(s, &id, Action::Clear),
                "select" => {
                    if let Some(seq) = value.and_then(|seq| seq.parse().ok()) {
                        turns::open(s, &id, seq, tx);
                    }
                }
                "continuous" => turns::show(s, &id, View::Continuous),
                "single" => {
                    if let Some(doc) = turns::selection(s, &id).and_then(State::document)
                        && let Some(i) = doc
                            .files
                            .iter()
                            .position(|f| Some(f.file.as_ref()) == value.as_deref())
                    {
                        turns::show(s, &id, View::Single(i));
                    }
                }
                _ => return,
            }
            tx.instant();
        })?;
        Ok(Val::UNDEFINED)
    });
    let sid = sid.to_owned();
    let vmx = vmx.clone();
    method(ctx, obj, "TurnReviewDocument", move |ctx, args| {
        let expected = arg_str(ctx, args, 0)?;
        let Some(id) = with_app("DiffDocument.TurnReviewDocument", |s| {
            if token(s, &sid).as_deref() != Some(&expected) {
                return Ok(None);
            }
            Ok(turns::selection(s, &sid)
                .and_then(State::document)
                .and_then(|doc| doc.preview.visible())
                .map(|current| current.id))
        })?
        else {
            return Ok(Val::NULL);
        };
        custom_diff::turn_document(ctx, &vmx, id)
    });
}

fn metadata(file: &File) -> FileDiff {
    let mut diff = FileDiff::from_texts(file.file.to_string(), "", "").into_patch_only();
    diff.old_path = file.old_path.as_deref().map(str::to_owned);
    diff.status = match file.status.as_ref() {
        "added" => FileStatus::Added,
        "deleted" => {
            diff.new_path = None;
            FileStatus::Deleted
        }
        "renamed" => FileStatus::Renamed,
        _ => FileStatus::Modified,
    };
    diff.old_mode = (file.old_mode != 0).then(|| file.old_mode.to_string());
    diff.new_mode = (file.new_mode != 0).then(|| file.new_mode.to_string());
    diff
}

fn parse(file: &File, remaining: &mut usize) -> Result<FileDiff, &'static str> {
    if let Some(reason) = file.omission.as_deref() {
        return Err(match reason {
            "oversized" => "oversized",
            "binary" => "binary",
            _ => "unavailable",
        });
    }
    let patch = file.patch.as_deref().ok_or("unavailable")?;
    // Bound Rune's temporary per-line vectors before parsing dense text. A
    // missing body must never fall back to a live checkout read.
    if patch.lines().take(100_001).count() > 100_000 {
        return Err("oversized");
    }
    let mut parts = parse_folded(patch, 3);
    let mut diff = parts.pop().ok_or("unavailable")?;
    if !parts.is_empty()
        || diff.additions() != file.additions as usize
        || diff.deletions() != file.deletions as usize
    {
        return Err("unavailable");
    }
    let bytes = diff.source_bytes()
        + diff
            .hunks
            .iter()
            .map(|h| {
                size_of_val(h)
                    + h.lines.capacity() * size_of::<rune_kit::diff::Line>()
                    + h.lines.iter().map(|l| l.text.capacity()).sum::<usize>()
            })
            .sum::<usize>();
    *remaining = remaining.checked_sub(bytes).ok_or("limit")?;
    // The engine's NUL-delimited paths are authoritative for quoted Git names.
    let meta = metadata(file);
    diff.old_path = meta.old_path;
    diff.new_path = meta.new_path;
    diff.status = meta.status;
    diff.old_mode = meta.old_mode;
    diff.new_mode = meta.new_mode;
    Ok(diff)
}

struct Parsed {
    diffs: Vec<FileDiff>,
    notices: Box<[Notice]>,
    bytes: usize,
}

fn parsed(files: &[File], view: View, alive: &Weak<()>) -> Option<Parsed> {
    // The same plugin can hold the canonical and projected document.
    const LIMIT: usize = 7 << 20;
    let mut remaining = LIMIT;
    let mut notices = Vec::new();
    let mut diffs = Vec::with_capacity(files.len());
    for (i, file) in files.iter().enumerate() {
        if alive.strong_count() == 0 {
            return None;
        }
        if matches!(view, View::Single(idx) if i != idx) {
            diffs.push(metadata(file));
            continue;
        }
        let diff = parse(file, &mut remaining).unwrap_or_else(|reason| {
            notices.push(Notice { file: i, reason });
            metadata(file)
        });
        diffs.push(diff);
    }
    Some(Parsed {
        diffs,
        notices: notices.into_boxed_slice(),
        bytes: 2 * (LIMIT - remaining),
    })
}

pub(crate) fn build(
    s: &mut App,
    id: u64,
    vm: u64,
    files: Box<[File]>,
    view: View,
    alive: Weak<()>,
) {
    let deliver = s.deliverer();
    if rune::task::spawn("turn-review", move || {
        let Some(parsed) = parsed(&files, view, &alive) else {
            return;
        };
        deliver(Box::new(move |app, tx| {
            if alive.strong_count() == 0 {
                return;
            }
            let result = mount(app, id, vm, parsed);
            turns::finish(app, id, result);
            tx.instant();
        }));
    })
    .is_err()
    {
        turns::finish(s, id, None);
    }
}

fn mount(s: &mut App, id: u64, vm: u64, parsed: Parsed) -> Option<Box<[Notice]>> {
    let State::Ready(pin, doc) = turns::selection(s, s.active_session_id()?)? else {
        return None;
    };
    if !matches!(doc.preview, Preview::Preparing(key, ..) if key == id)
        || journal::catalog(s, &pin.scope.session)?.generation != pin.generation
        || !s.plugins.is_builtin_plugin("review")
    {
        return None;
    }
    let view = doc.view;
    let previous = doc.preview.visible().map(|preview| preview.id);
    custom_diff::create_impl(s, "review".into(), vm, id, parsed.diffs, parsed.bytes).ok()?;
    // Only the same pinned document retains a preview during preparation.
    if let Some(previous) = previous {
        let store = s.kernel.slots.get_mut(&CUSTOM_DIFFS);
        if let Some(old) = store.entries.get_mut(&previous)
            && let Some(next) = store.pending.get_mut().iter_mut().find(|e| e.id == id)
        {
            next.review.git.take_sidebar_from(&mut old.review.git);
            next.review.highlighted_filter_path = old.review.highlighted_filter_path.take();
        }
    }
    turns::swap(s, id);
    custom_diff::flush_pending_impl(s);
    let State::Ready(_, doc) = s.kernel.slots.untracked(&turns::SELECTION) else {
        return None;
    };
    let marks = doc
        .files
        .iter()
        .filter(|f| f.viewed)
        .map(|f| f.file.to_string())
        .collect::<Vec<_>>();
    let entry = s.kernel.slots.get_mut(&CUSTOM_DIFFS).entries.get_mut(&id)?;
    if let View::Single(index) = view {
        entry.review.active_path = Some(entry.review.diffs.files()[index].path().to_owned());
        entry.review.diffs.show_only(Some(index));
    }
    for path in marks {
        entry.review.toggle_viewed(&path);
    }
    Some(parsed.notices)
}
