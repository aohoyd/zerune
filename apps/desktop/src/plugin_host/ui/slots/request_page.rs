use super::{App, Data, El, Pal, Route, SlotName, el, find_slots, map, render_ordered};

pub fn pull_requests_page(app: &App, p: &Pal, width: f32, height: f32) -> El {
    let Route::PullRequests { server, directory } = &*app.route else { return el() };
    if app.narrow() && app.resolve_side_region().is_some_and(|r| r.active.as_deref() == Some("review:changes")) {
        use crate::narrow::NarrowHost;
        return app.render_narrow_panel(p, "board", "review:changes", Some("Review"), (width, height));
    }
    let visit = rune::Tracked::version(&app.route);
    let stamp = |cell: rune::TrackedToken| {
        cell.record();
        (cell.id(), cell.version())
    };
    let hash = super::hash_of(&(server, directory, visit, width.to_bits(), height.to_bits(),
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
        ])
    });
    if body.is_empty() {
        return rune::text("Enable the Pull and merge requests plugin to open this page.").color(p.muted);
    }
    rune::col().key("pull-requests-page").w_full().h_full().children(body)
}
