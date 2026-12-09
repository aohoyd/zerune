use super::{App, El, Pal, slot::TAB_LABEL_FONT, row, text};
use super::super::sidebar::project_panel::badge;

fn checkout(s: &App, t: &crate::tabs::Tab, dir: &str) -> Option<(String, Option<crate::session::inbox::branches::change_request::Request>)> {
    #[cfg(not(target_arch = "wasm32"))]
    if !t.is_draft() && crate::session::agents::checkout_tabs::local_tab(s, &t.server) {
        let path = if &t.server == crate::servers::runtime::active(s) && std::path::Path::new(dir).is_absolute() {
            std::borrow::Cow::Borrowed(dir)
        } else {
            crate::session::agents::startup_candidates::tab_directory(s, t)?
        };
        let watches = s.kernel.slots.get(&crate::session::inbox::branches::requests::WATCHES).borrow();
        return Some((watches.label(&path)?.to_owned(), watches.request(&path).cloned()));
    }
    let _ = (s, t, dir);
    None
}

/// Inline checkout for navigation layouts that build their own tab rows.
pub(crate) fn checkout_row(s: &App, p: &Pal, t: &crate::tabs::Tab, dir: &str) -> Option<El> {
    let (label, request) = checkout(s, t, dir)?;
    Some(row().key("tab-checkout").shrink().min_w(0.0).center_y().gap(3.0)
        .child(text(label.clone()).key("tab-label-text").help(label).font(TAB_LABEL_FONT)
            .color(p.faint).shrink().min_w(0.0).max_w(100.0).truncate())
        .children(request.map(|r| badge::view(p, r))))
}

pub(crate) fn checkout_help(s: &App, t: &crate::tabs::Tab, dir: &str, title: &str) -> Option<String> {
    let (branch, review) = checkout(s, t, dir)?;
    Some(checkout_title(title, &branch, review.as_ref()))
}

fn checkout_title(title: &str, branch: &str, review: Option<&crate::session::inbox::branches::change_request::Request>) -> String {
    match review {
        Some(r) => format!("{title} · {branch} · {}{} · {:?} · {}", if r.gitlab { "!" } else { "#" }, r.number, r.status, r.title),
        None => format!("{title} · {branch}"),
    }
}

pub(super) fn label(s: &App, p: &Pal, t: &crate::tabs::Tab, dir: &str, title: &str, label: Option<String>) -> (Option<String>, Option<String>, Option<El>) {
    // packages/app/src/shell/titlebar/tab-strip.tsx supplies an optional tabLabel.
    // Rune adds live checkout metadata to session tabs on the native filesystem.
    let checkout = checkout(s, t, dir);
    let branch = checkout.as_ref().map(|(branch, _)| branch.as_str());
    let tip = checkout.as_ref().map(|(b, r)| checkout_title(title, b, r.as_ref()));
    let label = match (branch, label) {
        (Some(branch), Some(group)) => Some(format!("{branch} · {group}")),
        (Some(branch), None) => Some(branch.into()),
        (None, label) => label,
    };
    let request = checkout.and_then(|(_, r)| r).map(|r| badge::view(p, r));
    (label, tip, request)
}
