//! A board and its Review consumer exchange request state within one window.
use super::{Kind, Rc, Vmx, with_app};

const PROVIDER: &str = "change-request";
const CONTRACT: &str = "change-request.review";
const CHANGES: &str = "change-request.changes";
const DETAIL: &str = "change-request.detail";
const DRAFTS: &str = "change-request.drafts";

/// The request page publishes this mount only for the Changes section.
pub(crate) fn request_changes_visible(app: &crate::App) -> bool {
    super::contract_generation(app, &window_owner(CHANGES, &app.window.id)) != 0
}

/// Keep the same Review document and scroll position across detail tabs.
pub(crate) fn request_detail_open(app: &crate::App) -> bool {
    super::contract_generation(app, &window_owner(DETAIL, &app.window.id)) != 0
}

/// Returning from Changes remounts the list in this transaction. Queue the
/// saved offset against that new viewport, after its rows have been measured.
pub(crate) fn restore_request_scroll(plugin: &str, key: &str, offset: f64, tx: &mut rune::Tx) {
    if plugin == PROVIDER && key == "board-list" {
        tx.scroll_to_instant("board-list", 0.0, offset as f32);
    }
    if plugin == "review" && let Some(id) = key.strip_prefix("custom-diff-").and_then(|id| id.parse::<u64>().ok()) {
        tx.scroll_to_instant(format!("custom-diff-{id}/scroll-scroll-area/scroll"), 0.0, offset as f32);
    }
}

fn window_owner(plugin: &str, window: &str) -> String {
    format!("{plugin}@window:{window}")
}

pub(super) fn owner_for(vmx: &Vmx) -> super::JsResult<Rc<str>> {
    if vmx.half.kind == Kind::Window && &*vmx.half.id == PROVIDER {
        return with_app("Contracts", |app| Ok(Rc::from(window_owner(PROVIDER, &app.window.id))));
    }
    Ok(vmx.half.id.clone())
}

pub(super) fn consumer_key(vmx: &Vmx, id: String) -> super::JsResult<String> {
    if (id == DRAFTS || id.starts_with("change-request.drafts@")) && !vmx.half.is_builtin("review") {
        return Err(super::JsError::runtime("Only Review can display private request drafts"));
    }
    key(id)
}

pub(super) fn key(id: String) -> super::JsResult<String> {
    if matches!(id.as_str(), CONTRACT | CHANGES | DETAIL | DRAFTS) {
        return with_app("Contracts", |app| Ok(window_owner(&id, &app.window.id)));
    }
    Ok(id)
}

pub fn withdraw_window(app: &crate::App, plugin: &str, keep: Option<u64>) {
    if plugin == PROVIDER {
        super::withdraw_owner(&window_owner(plugin, &app.window.id), Kind::Window, super::window_scope(app), keep);
    } else {
        super::withdraw_owner(plugin, Kind::Window, super::window_scope(app), keep);
    }
}

pub fn withdraw_window_vm(app: &crate::App, plugin: &str, vm: u64) {
    if plugin == PROVIDER {
        super::withdraw_vm(&window_owner(plugin, &app.window.id), Kind::Window, vm);
    } else {
        super::withdraw_vm(plugin, Kind::Window, vm);
    }
}
