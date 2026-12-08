//! Branch request badges from Zeron’s ui/ds/badge.luau and ui/assets/icons/ui.
use super::*;

use opencode_ui::request_badge::{DRAFT, OPEN, background};

const MERGED: Icon = Icon {
    name: "project-git-merge",
    view: 24.0,
    body: r#"<g fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"><path d="M6 8.5v7M6 8.5c0 4.5 3.5 7.75 9.75 9.25"/><circle cx="6" cy="6.25" r="2.25"/><circle cx="6" cy="17.75" r="2.25"/><circle cx="18" cy="17.75" r="2.25"/></g>"#,
};
const CLOSED: Icon = Icon {
    name: "project-pull-request-closed",
    view: 24.0,
    body: r#"<g fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"><path d="M6 8.5v7M18 15.5v-3.25M16 4.25l4 4M20 4.25l-4 4"/><circle cx="6" cy="6.25" r="2.25"/><circle cx="6" cy="17.75" r="2.25"/><circle cx="18" cy="17.75" r="2.25"/></g>"#,
};

// Zeron plugins-builtin/github/badge.luau; the surrounding session tab follows
// packages/app/src/shell/titlebar/recent-sessions.tsx.
pub(super) fn request_badge(s: &App, p: &Pal, info: &SessionInfo) -> Option<El> {
    let request = match &*s.source {
        crate::Source::Fixture => s
            .kernel
            .slots
            .try_get(&SCENE_REQUESTS)?
            .get(info.directory.as_str())?
            .clone(),
        #[cfg(not(target_arch = "wasm32"))]
        crate::Source::Live { server, .. } if server.is_local() => s.kernel.slots
            .get(&crate::session::inbox::branches::requests::WATCHES)
            .borrow()
            .request(&info.directory)?
            .clone(),
        _ => return None,
    };
    Some(view(p, request))
}

pub(crate) fn view(p: &Pal, request: crate::session::inbox::branches::change_request::Request) -> El {
    let (label_key, glyph, ink) = match request.status {
        Status::Open => (opencode_i18n::key!("rune.sidebar.changeRequest.open"), &OPEN, p.success),
        Status::Draft => (opencode_i18n::key!("rune.sidebar.changeRequest.draft"), &DRAFT, p.muted),
        Status::Merged => (opencode_i18n::key!("rune.sidebar.changeRequest.merged"), &MERGED, p.accent),
        Status::Closed => (opencode_i18n::key!("rune.sidebar.changeRequest.closed"), &CLOSED, p.danger),
    };
    let (forge, prefix) = if request.gitlab {
        ("GitLab MR", "!")
    } else {
        ("GitHub PR", "#")
    };
    let number = format!("{prefix}{}", request.number);
    let label = opencode_i18n::I18N.format(label_key, &[("forge", &forge), ("number", &number), ("title", &request.title)]);
    row()
        .key("change-request")
        .role("link")
        .focusable(true)
        .focus_inset(p)
        .label(&label)
        .help(label)
        .center_y()
        .gap(2.0)
        .px(4.0)
        .radius(4.0)
        .fill(background(ink))
        .hover(ink.alpha(0.22))
        .child(icon(glyph, 11.0).color(ink))
        .child(
            text(number)
                .font(TextStyle::new(11.0, 490.0).lh(15.0))
                .color(ink),
        )
        .on_press(move |_: &mut App, tx: &mut rune::Tx| {
            crate::open_in::open_external(tx, &request.url);
        })
}
