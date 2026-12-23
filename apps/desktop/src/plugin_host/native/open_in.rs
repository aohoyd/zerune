//! `ui.openInButton`: the app's Open in split button (`split-button-v2`, Desktop's
//! `OpenInAppButton`), from `crate::open_in`: the remembered app's mark opens the path in it, the
//! chevron lists the installed apps and Copy path. Nothing where opening isn't possible.

use rune::El;
use rune_psychoscript::NodeArgs;

#[cfg(not(target_arch = "wasm32"))]
use super::p;
#[cfg(not(target_arch = "wasm32"))]
use crate::plugin_host::icons::intern;

// These nested view.Memo keys track the file and layout, but the selected
// application is native state that the plugin cannot include in its key.
#[cfg(not(target_arch = "wasm32"))]
fn refresh(tx: &mut rune::Tx) {
    crate::plugin_host::bump_scope(crate::plugin_host::SurfaceScope::Panels);
    tx.invalidate_memos_by_prefix("js:review:review-toolbar-slot");
    tx.invalidate_memos_by_prefix("js:file:files-sidebar-header-slot");
    tx.invalidate_memos_by_prefix("js:file:files-shut-toolbar-slot");
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn pick_toolbar(app: &mut crate::App, rel: &str, id: &str, tx: &mut rune::Tx) {
    let changed = id.strip_prefix("app:").is_some_and(|id| {
        id != app.kernel.slots.untracked(&crate::open_in::OPEN_IN).current()
    });
    crate::open_in::pick(app, rel, id, false, tx);
    // A missing file can change the choice without starting a launch.
    if changed && !app.kernel.slots.untracked(&crate::open_in::OPEN_IN).busy() {
        refresh(tx);
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn poll(app: &mut crate::App, _: f64, tx: &mut rune::Tx) -> bool {
    let changed = crate::open_in::poll(app);
    if changed && !app.kernel.slots.untracked(&crate::open_in::OPEN_IN).busy() {
        refresh(tx);
    }
    changed
}

#[cfg(target_arch = "wasm32")]
pub fn view(_a: &mut NodeArgs) -> Result<El, String> {
    Ok(rune::el())
}

#[cfg(not(target_arch = "wasm32"))]
pub fn view(a: &mut NodeArgs) -> Result<El, String> {
    let key = intern(a.string("key").unwrap_or("open-in"));
    let path = a.string("path").unwrap_or_default().to_owned();
    crate::plugin_host::cx::with_app(|app| {
        crate::open_in::button(app, &p(a), key, &path).unwrap_or_else(rune::el)
    })
    .ok_or_else(|| "ui.openInButton draws only in a render".into())
}
