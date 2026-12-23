//! Provider and forge artwork shared by Projects and the tab strip.
use super::*;
use opencode_kit::servers::{ServerKey, TabKey};
use std::collections::HashMap;
pub(crate) mod badge;

/// Match RestoreRoute::draft_key. The bare ID used by the upstream sidebar
/// (packages/desktop/apps/desktop/src/shell/view/sidebar/pins.rs) can refer
/// to text that this server's composer never loads.
pub(super) fn with_composer_key(server: &ServerKey, id: &str, read: impl FnOnce(&str) -> bool) -> bool {
    // Reuse the local prefix so drawing the sidebar doesn't allocate per row.
    if server.is_sidecar() {
        static PREFIX: std::sync::LazyLock<String> =
            std::sync::LazyLock::new(|| TabKey::session(ServerKey::sidecar(), "").composer_key());
        return opencode_ui::virtual_key::with_prefixed_key(&PREFIX, id, read);
    }
    read(&TabKey::session(server.clone(), id).composer_key())
}

/// Native model metadata uses harness IDs for picker routing. Keep the provider
/// mark stable when SessionStarted fills in the model after the row first appears.
pub(crate) fn vendor<'a>(s: &App, info: &'a SessionInfo) -> Option<(&'a str, String)> {
    let model = info.model.as_deref().filter(|m| !m.provider.is_empty());
    #[cfg(not(target_arch = "wasm32"))]
    match info.agent.as_str() {
        "codex" if crate::session::agents::managed(&info.id) => return Some(("openai", "OpenAI · Codex".into())),
        "claude-code" if crate::session::agents::managed(&info.id) => return Some(("anthropic", "Anthropic · Claude Code".into())),
        "opencode" if model.is_none() && crate::session::agents::managed(&info.id) => return Some(("opencode", "OpenCode".into())),
        _ => {}
    }
    let model = model?;
    let provider = model.provider.as_str();
    Some((provider, s.composer_ext.pickers.provider_label(model).unwrap_or_else(|| provider.to_owned())))
}

// The Projects scene shows both forge badges without contacting either forge.
use crate::session::inbox::branches::change_request::{Request, Status};
static SCENE_REQUESTS: opencode_kernel::Slot<HashMap<String, Request>> = opencode_kernel::Slot::new();

#[cfg(not(target_arch = "wasm32"))]
rune_register::register!(crate::scenes::SCENE_LIST: crate::scenes::Scene = [
    ("sidebar-project-panel", |s| {
        crate::scenes::open_scene(s);
        crate::scenes::side_tabs(s);
        s.settings.new_navigation.mode = crate::settings::new_navigation::NavMode::Projects;
        if let crate::Route::Session { id, server } = &*s.route
            && let Some(info) = s.session(id)
            && let Some(branch) = s.fixture_run.fixture["vcs"]["branch"]["current"].as_str()
        {
            let directory = info.directory.clone();
            s.sidebar_inbox.branches.updated_vcs(server, &directory, Some(branch.to_owned()), false);
        }
        let mut requests = HashMap::new();
        for info in s.sessions.iter().filter(|info| info.parent.is_none()) {
            if requests.contains_key(info.directory.as_str()) { continue; }
            let gitlab = !requests.is_empty();
            requests.insert(info.directory.clone(), Request {
                gitlab, number: if gitlab { 42 } else { 123 }, target: None,
                status: if gitlab { Status::Merged } else { Status::Open },
                title: info.title.to_string(),
                url: if gitlab { "https://gitlab.example.com/team/project/-/merge_requests/42" }
                    else { "https://github.com/example/project/pull/123" }.into(),
            });
            if requests.len() == 2 { break; }
        }
        *s.kernel.slots.get_or_default(&SCENE_REQUESTS) = requests;
        let server = crate::servers::runtime::active(s).clone();
        for session in s.sessions.iter().filter(|i| i.parent.is_none()).take(2) {
            s.kernel.slots.get_mut(&crate::tabs::pins::PINS).doc.pin(crate::tabs::pins::PinRef::new(server.clone(), &*session.id));
        }
    }),
]);
