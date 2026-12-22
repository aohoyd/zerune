use super::{App, Data, El, Pal, Route, SlotName, el, find_slots, map, render_ordered};
use crate::panels::{PanelTabDesc, PanelViewCtx, SessionPane};
use crate::plugin_host::{dormant, services::store::{request_changes_visible, request_detail_open}};

const HEADER_HEIGHT: f32 = 100.0;

pub(crate) fn draft_owner(app: &App) -> Option<&str> {
    let Route::Draft(id) = rune::Tracked::untracked(&app.route) else { return None };
    crate::plugin_host::services::comments::reviews::handoff::has(app, id).then_some(id)
}

pub(crate) fn keep_awake<'a>(app: &'a App, id: &str, tabs: impl FnOnce(&'a str) -> Vec<(&'a str, &'a str)>) -> bool {
    if app.settings_open() { return false; }
    if needs_plugin(app, id) { return true; }
    if id != "change-request" { return false; }
    let Route::Session { id: session, .. } = rune::Tracked::untracked(&app.route) else { return false };
    let more = app.layout.narrow.more.drawn_view().and_then(crate::panels::tabs::split_panel_key);
    let narrow = app.narrow().then(|| crate::panels::tabs::split_panel_key(app.narrow_view())).flatten();
    more.into_iter().chain(narrow).chain(tabs(session))
        .any(|(owner, _)| panel_needs_plugin(app, owner, session, id))
}

fn needs_plugin(app: &App, id: &str) -> bool {
    match rune::Tracked::untracked(&app.route) {
        Route::PullRequests { .. } => id == "review" && request_detail_open(app),
        Route::Draft(_) => matches!(id, "review" | "change-request") && draft_owner(app).is_some(),
        _ => false,
    }
}

pub(crate) fn panel_needs_plugin(app: &App, owner: &str, session: &str, id: &str) -> bool {
    owner == "review" && id == "change-request"
        && (crate::plugin_host::services::comments::reviews::handoff::has(app, session)
            || branch_request(app, session))
}

// packages/desktop/plugins/review/init.js opens Changes directly from a session.
// That route has no request-page bookmark. The checkout watcher supplies its target.
fn branch_request(app: &App, session: &str) -> bool {
    let Some(review) = app.kernel.slots.try_untracked(&crate::review::REVIEW) else { return false };
    if !review.sessions.get(session).is_some_and(|sr| sr.mode == crate::review::ChangeMode::Branch) {
        return false;
    }
    match rune::Tracked::untracked(&app.source) {
        crate::Source::Fixture => return app.fixture_run.fixture["vcs"]["branch"]["request"].is_object(),
        crate::Source::Live { server, .. } if server.is_local() => {}
        _ => return false,
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        use crate::session::inbox::branches::requests::WATCHES;
        let Some(info) = app.session_untracked(session) else { return false };
        let Some(cell) = app.kernel.slots.try_untracked(&WATCHES) else { return false };
        let watches = cell.borrow();
        watches.request(&info.directory).is_some_and(|r| r.target.is_some())
    }
    #[cfg(target_arch = "wasm32")]
    false
}

pub(crate) fn draft_stamp(app: &App) -> Option<(u64, u64)> {
    draft_owner(app)?;
    Some((rune::Tracked::version(&app.route), crate::plugin_host::surfaces_version(app)))
}

pub(crate) fn waiting_for_provider(app: &App, ctx: &PanelViewCtx) -> bool {
    if ctx.plugin != "review" || !ctx.visible || app.active_session_id() != Some(ctx.session_id) {
        return false;
    }
    let handoff = crate::plugin_host::services::comments::reviews::handoff::has(app, ctx.session_id);
    if !handoff && !branch_request(app, ctx.session_id) { return false; }
    let plugins = rune::Tracked::untracked(&app.plugins);
    if !plugins.plugin_available("change-request") || plugins.running().any(|(_, pl)| pl.manifest.id == "change-request") {
        return false;
    }
    dormant::want_now(app, "change-request");
    // The local Git comparison can stay on screen while the reader starts.
    handoff
}

// Keep packages/desktop/plugins/review/init.js's regular Changes panel above
// the unsent composer. A draft has no routed session or session side region.
pub(crate) fn draft_review(app: &App, p: &Pal, size: (f32, f32)) -> Option<El> {
    let sid = draft_owner(app)?;
    let plugins = rune::Tracked::untracked(&app.plugins);
    for id in ["change-request", "review"] {
        if !plugins.plugin_available(id) { return None; }
        if !plugins.running().any(|(_, pl)| pl.manifest.id == id) {
            dormant::want_now(app, id);
            return Some(el().grow(1.0));
        }
    }
    let provider = app.find_panel("review")?;
    let panel = provider.render(app, p, &PanelViewCtx {
        plugin: provider.plugin,
        session_id: sid,
        directory: app.draft_dir(),
        project_id: "",
        pane: SessionPane::Side,
        pane_size: (size.0, (size.1 - 280.0).max(0.0)),
        env_scale: opencode_ui::scroller::device_scale(),
        tab: &PanelTabDesc::new("changes", "Review"),
        visible: true,
        focused: false,
        mobile: false,
    });
    Some(rune::col().w_full().min_h(0.0).grow(1.0).clip_soft(0.0).child(panel))
}

pub fn pull_requests_page(app: &App, p: &Pal, width: f32, height: f32) -> El {
    let Route::PullRequests { server, directory } = &*app.route else { return el() };
    let plugins = rune::Tracked::untracked(&app.plugins);
    let mounted = request_changes_visible(app);
    let review = if !plugins.plugin_available("review") {
        "disabled"
    } else if mounted && !plugins.running().any(|(_, pl)| pl.manifest.id == "review") {
        dormant::want_now(app, "review");
        "starting"
    } else {
        "available"
    };
    let visit = rune::Tracked::version(&app.route);
    let stamp = |cell: rune::TrackedToken| {
        cell.record();
        (cell.id(), cell.version())
    };
    let hash = super::hash_of(&(server, directory, visit, width.to_bits(), height.to_bits(), review, mounted,
        stamp(rune::Tracked::token(&app.projects)), stamp(rune::Tracked::token(&app.project_state.used))));
    let slots = find_slots(app, SlotName::PullRequestsMain.as_str());
    let body = render_ordered(app, p, slots, |id| format!("slot:pull-requests.main:{id}"), hash, || {
        let mut inventory = app.used_projects();
        inventory.extend(app.other_projects());
        let mut projects: Vec<_> = inventory.iter().filter(|p| p.id != "global").map(|project| map([
            ("name", Data::String(project.name.clone())),
            ("directory", Data::String(project.directory.clone())),
        ])).collect();
        if !directory.is_empty() && !inventory.iter().any(|p| p.directory == *directory) {
            let label = std::path::Path::new(directory).file_name().and_then(|v| v.to_str()).unwrap_or(directory);
            projects.push(map([
                ("name", Data::String(label.to_owned())),
                ("directory", Data::String(directory.clone())),
            ]));
        }
        map([
            ("server", Data::String(server.as_str().to_owned())),
            ("directory", Data::String(directory.clone())),
            ("projects", Data::List(projects)),
            ("focusToken", Data::Integer(visit as i64)),
            ("width", Data::Number(width.into())),
            ("height", Data::Number(height.into())),
            ("headerHeight", Data::Number(HEADER_HEIGHT.into())),
            ("review", Data::String(review.to_owned())),
        ])
    });
    if body.is_empty() {
        return rune::text("Enable the Pull and merge requests plugin to open this page.").color(p.muted);
    }
    let page = rune::col().key("pull-requests-page").w_full().h_full().children(body);
    if !mounted || review != "available" {
        return page;
    }
    // Reuse packages/desktop/plugins/review/init.js's Changes panel and its native
    // sidebar sizing. The page has a display owner but no routed chat or pane.
    let Some(provider) = app.find_panel("review") else { return page };
    let panel = provider.render(app, p, &PanelViewCtx {
        plugin: provider.plugin,
        session_id: "board",
        directory,
        project_id: "",
        pane: SessionPane::Side,
        pane_size: (width, (height - HEADER_HEIGHT).max(0.0)),
        env_scale: opencode_ui::scroller::device_scale(),
        tab: &PanelTabDesc::new("changes", "Review"),
        visible: true,
        focused: true,
        mobile: false,
    });
    page.child(rune::col().w_full().min_h(0.0).grow(1.0).clip_soft(0.0).child(panel))
}
