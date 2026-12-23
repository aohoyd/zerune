//! Published comparisons have a document owner, independent of the routed chat.
//! The Review plugin supplies navigation across document groups and pinned source text.
use super::{AppliedProps, CUSTOM_DIFFS, MAX_RETAINED_BYTES_PER_PLUGIN, flush_pending};
use crate::review::{Reading, SessionReview};
use crate::{App, Route};
use opencode_plugin_runtime::js::{Data, HostCtx, JsResult, Val, arg_decode, arg_str, data_to_val, map, method};
use rune::{Key, KeyEvent, Tx};
use rune_psychoscript::NodeArgs;

use super::super::super::services::with_app;
use super::super::diff::continuous;
use super::retention::{self, Event};

#[derive(serde::Deserialize, Hash)]
struct Notice {
    path: String,
    text: String,
    incomplete: bool,
}

#[derive(Hash)]
pub(in crate::plugin_host::native) struct Notices(Box<[Notice]>);

impl Notices {
    #[cfg(not(target_arch = "wasm32"))]
    pub(in crate::plugin_host::native) fn historical(rows: impl Iterator<Item = (String, String)>) -> Self {
        Self(rows.map(|(path, text)| Notice { path, text, incomplete: true }).collect())
    }

    pub(super) fn read(a: &NodeArgs) -> Result<Self, String> {
        let notes: Vec<Notice> = a.data("reviewNotices").map(|v| v.decode()).transpose()
            .map_err(|e| format!("Invalid review notices: {e}"))?.unwrap_or_default();
        if notes.len() > 64 || notes.iter().map(|n| n.path.len() + n.text.len()).sum::<usize>() > 8 * 1024 * 1024 {
            return Err("File notes exceed the published patch group budget".into());
        }
        Ok(Self(notes.into_boxed_slice()))
    }

    pub(super) fn incomplete(&self, app: &App, id: u64, file: usize) -> bool {
        if self.0.is_empty() { return false; }
        let entries = &app.kernel.slots.get(&CUSTOM_DIFFS).entries;
        let Some(f) = entries.get(&id).and_then(|e| e.review.display().files().get(file)) else { return false };
        self.0.iter().any(|n| n.incomplete && n.path == f.path())
    }

    // packages/desktop/plugins/review/panel.js delegates empty files to the
    // viewer. A missing published hunk would otherwise read as “No changes”.
    pub(super) fn note(&self, path: &str, pal: &opencode_ui::palette::Pal) -> Option<rune::El> {
        let note = self.0.iter().find(|n| n.path == path)?;
        Some(rune::col().w_full().px(12.).py(8.).role("note").label(note.text.clone())
            .child(rune::text(note.text.clone()).font(crate::view::UI_SMALL).color(pal.muted).wrap_anywhere()))
    }
}

pub(super) fn retained_patch_bytes(plugin: &str, parsed_bytes: usize) -> usize {
    // Comments-only can retain a separate projected patch alongside the canonical one.
    if plugin == "review" { parsed_bytes.saturating_mul(2) } else { parsed_bytes }
}

pub(super) fn path(a: &NodeArgs) -> Option<String> {
    a.string("reviewPath").map(str::to_owned)
}

pub(super) fn reading(app: &App, a: &mut NodeArgs, plugin: &str, id: u64, stamp: u64) -> Result<Option<Reading>, String> {
    if plugin != "review" { return Ok(None); }
    super::with_owned_entry(app, plugin, id, |e| {
        if let Some(owner) = a.string("reviewOwner") {
            e.navigation.borrow_mut().step(Event::Bind(owner.to_owned(), a.press_later("onAnnotation")));
        }
        continuous::reading(app, a, &e.review, super::super::diff::gaps::Owner::Custom(id), stamp)
    }).unwrap_or(Ok(None))
}

pub(super) fn take_reveal(
    sr: &mut SessionReview, previous: Option<&AppliedProps>, wanted: &AppliedProps, review: bool,
) -> bool {
    if previous.is_some_and(|prev| prev.2 == wanted.2 && prev.3 == wanted.3) { return false; }
    let Some((_, token)) = wanted.3.filter(|_| review) else { return true };
    // A request can open directly at a source line without a thread. Later
    // renders must still belong to the exact pick that requested this line.
    (previous.is_none() && sr.selected_path().is_none())
        || (sr.selected_path() == wanted.2.as_deref() && sr.target_reveal() == Some(token))
}

pub(super) fn sync_continuous(
    sr: &mut SessionReview, reading: Option<Reading>, wanted: &AppliedProps, accepted: bool, tx: &mut Tx,
) -> bool {
    let reveal = wanted.2.as_deref().filter(|_| accepted);
    if let Some(mut event) = reading {
        if reveal.is_some() && let Reading::Annotations { anchor, .. } = &mut event {
            *anchor = None;
        }
        sr.set_reading(event, tx);
    }
    if !sr.git.continuous() { return false; }
    let mode = sr.diffs.mode();
    sr.display_mut().set_mode(mode);
    if let Some(path) = reveal {
        sr.navigate(path, wanted.3.map(|(at, _)| at), tx);
    }
    true
}

pub(super) fn bind(ctx: &mut HostCtx<'_>, obj: Val, id: u64) -> JsResult<()> {
    continuous::bind(ctx, obj, super::super::diff::gaps::Owner::Custom(id));
    let mark = with_app("DiffDocument.EvictedReview", |app| {
        Ok(super::with_owned_entry(app, "review", id, |e| e.bookmark.clone()).flatten())
    })?;
    let saved = mark.clone();
    method(ctx, obj, "ReviewHunk", move |ctx, _| {
        with_app("DiffDocument.ReviewHunk", |app| {
            let hunk = super::with_owned_entry(app, "review", id, |e| e.review.hunk_bookmark())
                .unwrap_or_else(|| saved.as_ref()?.get()?.hunk);
            let Some((file, count, digest)) = hunk else { return Ok(Val::NULL) };
            Ok(data_to_val(ctx, &map([
                ("file", Data::Integer(file as i64)),
                ("count", Data::Integer(count as i64)),
                ("digest", Data::List(digest.into_iter().map(|b| Data::Integer(b.into())).collect())),
            ])))
        })
    });
    method(ctx, obj, "RestoreReviewHunk", move |ctx, args| {
        let path = arg_str(ctx, args, 0)?;
        let count = arg_decode(ctx, args, 1, "line count")?;
        let digest = arg_decode(ctx, args, 2, "hunk fingerprint")?;
        with_app("DiffDocument.RestoreReviewHunk", |app| {
            app.later(Box::new(move |s, tx| {
                flush_pending(s);
                if let Some(e) = s.kernel.slots.get_mut(&CUSTOM_DIFFS).entries.get_mut(&id)
                    && e.plugin == "review"
                {
                    e.review.restore_hunk(&path, count, digest);
                    tx.instant();
                }
            }));
            Ok(Val::UNDEFINED)
        })
    });
    method(ctx, obj, "EvictedReview", move |ctx, _| {
        let Some(at) = mark.as_ref().and_then(|m| m.get()) else { return Ok(Val::NULL) };
        let viewed = (0..u64::BITS).filter(|i| at.viewed & (1 << i) != 0)
            .map(|i| Data::Integer(i.into())).collect();
        Ok(data_to_val(ctx, &map([
            ("file", at.file.map_or(Data::Nil, |i| Data::Integer(i as i64))),
            ("offset", at.offset.map_or(Data::Nil, |y| Data::Number(y.into()))),
            ("viewed", Data::List(viewed)),
        ])))
    });
    method(ctx, obj, "SuspendReview", move |_, _| {
        with_app("DiffDocument.SuspendReview", |app| {
            let offset = super::with_owned_entry(app, "review", id, |entry| {
                if entry.navigation.borrow_mut().step(Event::Hide(rune::time::Instant::now())) {
                    app.later(Box::new(|s, _| retention::trim_suspended(s)));
                }
                entry.review.display().scroll_offset()
            }).flatten();
            Ok(offset.map_or(Val::NULL, |y| Val::num(y.into())))
        })
    });
    method(ctx, obj, "Viewed", move |ctx, _| {
        let paths = with_app("DiffDocument.Viewed", |app| {
            Ok(super::with_owned_entry(app, "review", id, |e| {
                e.review.diffs.files().iter().filter(|f| e.review.file_viewed(f.path()))
                    .map(|f| Data::String(f.path().to_owned())).collect()
            }).unwrap_or_default())
        })?;
        Ok(data_to_val(ctx, &Data::List(paths)))
    });
    method(ctx, obj, "RestoreViewed", move |ctx, args| {
        let path = arg_str(ctx, args, 0)?;
        with_app("DiffDocument.RestoreViewed", |app| {
            app.later(Box::new(move |s, _| {
                flush_pending(s);
                if let Some(e) = s.kernel.slots.get_mut(&CUSTOM_DIFFS).entries.get_mut(&id)
                    && !e.review.file_viewed(&path)
                {
                    e.review.toggle_viewed(&path);
                }
            }));
            Ok(Val::UNDEFINED)
        })
    });
    method(ctx, obj, "AttachReviewText", move |ctx, args| {
        let path = arg_str(ctx, args, 0)?;
        let text = arg_str(ctx, args, 1)?;
        with_app("DiffDocument.AttachReviewText", |app| {
            let entries = &app.kernel.slots.untracked(&CUSTOM_DIFFS).entries;
            let used: usize = entries.values().filter(|e| e.plugin == "review").map(|e| e.approx_bytes).sum();
            let Some(entry) = entries.get(&id) else { return Ok(Val::bool(false)) };
            let doc = &entry.review.diffs;
            if text.len() > 1024 * 1024 || used.saturating_add(text.len()) > MAX_RETAINED_BYTES_PER_PLUGIN
                || doc.full_text_bytes().saturating_add(text.len()) > crate::code_view::diff::ACTIVE_FULL_TEXT_BYTES
                || doc.file_index(&path).is_none() {
                return Ok(Val::bool(false));
            }
            app.later(Box::new(move |s, tx| {
                let entries = &s.kernel.slots.untracked(&CUSTOM_DIFFS).entries;
                let Some(e) = entries.get(&id) else { return };
                let used: usize = entries.values().filter(|e| e.plugin == "review").map(|e| e.approx_bytes).sum();
                if used.saturating_add(text.len()) > MAX_RETAINED_BYTES_PER_PLUGIN
                    || e.review.diffs.full_text_bytes().saturating_add(text.len()) > crate::code_view::diff::ACTIVE_FULL_TEXT_BYTES
                {
                    return;
                }
                let Some(e) = s.kernel.slots.get_mut(&CUSTOM_DIFFS).entries.get_mut(&id) else { return };
                let sr = &mut e.review;
                let Some(file) = sr.diffs.file_index(&path) else { return };
                if sr.diffs.state.attached_text(file).is_none() {
                    e.approx_bytes += text.len();
                    let text = std::sync::Arc::<str>::from(text);
                    sr.diffs.attach_review_text(file, text.clone());
                    if sr.git.continuous() && let Some(i) = sr.display().file_index(&path) {
                        sr.display_mut().attach_review_text(i, text);
                    }
                    sr.finish_reveal(&path);
                    sr.stamp += 1;
                    if e.navigation.borrow().suspended().is_some() {
                        retention::trim_suspended(s);
                    } else {
                        tx.instant();
                    }
                }
            }));
            Ok(Val::bool(true))
        })
    });
    Ok(())
}

fn send(app: &mut App, id: u64, action: &str, path: String, tx: &mut Tx) {
    let Some(e) = app.kernel.slots.untracked(&CUSTOM_DIFFS).entries.get(&id) else { return };
    let Some(press) = e.navigation.borrow().press() else { return };
    press.run(app, tx, vec![("action", Data::String(action.into())), ("path", Data::String(path))]);
}

pub(in crate::plugin_host::native) fn gap(app: &mut App, id: u64, file: usize, gap: crate::review::Gap, all: bool, tx: &mut Tx) {
    let Some(e) = app.kernel.slots.get_mut(&CUSTOM_DIFFS).entries.get_mut(&id) else { return };
    let sr = &mut e.review;
    let Some(f) = sr.display().files().get(file) else { return };
    let path = f.path().to_owned();
    if sr.expand_gap(file, gap, all || tx.mods().shift) {
        send(app, id, "context", path, tx);
    }
    tx.instant();
}

/// Bare arrows follow packages/session-ui/src/v2/components/session-review-v2.tsx.
/// The plugin knows the full sorted inventory even when this group contains only part of it.
pub(in crate::plugin_host::native) fn key(app: &mut App, ev: &KeyEvent, tx: &mut Tx) -> Option<bool> {
    let board = matches!(&*app.route, Route::PullRequests { .. });
    let owner = if board {
        if !crate::plugin_host::services::store::request_changes_visible(app) { return None }
        "board"
    } else {
        if !app.is_review_active() { return None }
        app.active_session_id()?
    };
    let entries = &app.kernel.slots.untracked(&CUSTOM_DIFFS).entries;
    let e = entries.values().find(|e| e.navigation.borrow().owner() == Some(owner))?;
    if crate::plugin_host::field_focused(app) || (!board && app.composer.focused)
        || app.kernel.slots.get(&crate::find::FIND).input.focused
        || tx.focused().is_some_and(|k| k.starts_with("request-")) {
        return Some(false);
    }
    let id = e.id;
    if ev.mods == rune::Mods::default() && matches!(ev.key, Key::Left | Key::Right)
        && e.navigation.borrow().press().is_some() {
        let forward = (ev.key == Key::Right) ^ (opencode_i18n::direction() == opencode_i18n::Direction::Rtl);
        send(app, id, if forward { "next" } else { "previous" }, String::new(), tx);
        tx.instant();
        return Some(true);
    }
    if !board && !super::super::diff::selection::focused(app) { return Some(false) }
    if let Key::Text(t) = &ev.key && matches!(t.as_str(), "[" | "]") && ev.mods == rune::Mods::default()
        && !e.review.git.continuous() && e.navigation.borrow().press().is_some() {
        send(app, id, if t == "]" { "next" } else { "previous" }, String::new(), tx);
        return Some(true);
    }
    use crate::code_view::{DesktopKeys, KeyMatch};
    if DesktopKeys.is_copy_selection(ev, tx) {
        let selection = e.review.display().state.selected_text();
        return Some(selection.is_some_and(|text| { tx.copy(text); true }));
    }
    if ev.mods != rune::Mods::default() { return Some(false) }
    let entry = app.kernel.slots.get_mut(&CUSTOM_DIFFS).entries.get_mut(&id)?;
    if let Some(result) = super::super::diff::selection::key(
        &mut entry.review, super::super::diff::gaps::Owner::Custom(id), ev, tx,
    ) { return Some(result); }
    let handled = entry.review.display_mut().state.key(ev, tx);
    if handled { tx.instant(); }
    Some(handled)
}

pub(crate) fn position(app: &App) -> String {
    use serde_json::json;
    let entries = &app.kernel.slots.untracked(&CUSTOM_DIFFS).entries;
    let Some(e) = entries.values().find(|e| e.plugin == "review" &&
        e.navigation.borrow().owner() == Some("board")) else {
        return "{}".into();
    };
    let doc = e.review.display();
    let selection = doc.selection().filter(|r| r.start.side == r.end.side).and_then(|r| {
        let path = doc.files().get(r.file)?.path();
        let range = crate::code_view::notes::diff_range(r);
        let side = if range.anchor_side() == rune_kit::diff::Side::Old { "old" } else { "new" };
        let (first, last) = range.ordered();
        Some(json!({"path": path, "side": side, "first": first, "last": last}))
    });
    json!({"path":e.review.active_path,"offset":doc.scroll_offset(),"selection":selection}).to_string()
}
