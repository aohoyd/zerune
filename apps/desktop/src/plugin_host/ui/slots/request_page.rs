use super::{App, Data, El, Pal, Route, SlotName, el, find_slots, map, render_ordered};

pub fn pull_requests_page(app: &App, p: &Pal, width: f32, height: f32) -> El {
    let Route::PullRequests { server, directory } = &*app.route else { return el() };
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
    let props = map([
        ("server", Data::String(server.as_str().to_owned())),
        ("directory", Data::String(directory.clone())),
        ("projects", Data::List(projects)),
        ("focusToken", Data::Integer(rune::Tracked::version(&app.route) as i64)),
        ("width", Data::Number(width.into())),
        ("height", Data::Number(height.into())),
    ]);
    let slots = find_slots(app, SlotName::PullRequestsMain.as_str());
    let (review, board): (Vec<_>, Vec<_>) = slots.into_iter().partition(|(i, (spec, _))| {
        app.plugins.list[*i].manifest.id == "review" && spec.id == "request-detail"
    });
    let narrow = width < 768.0;
    let detail_width = if narrow { width } else { width * 0.65 };
    let mut detail_props = props.clone();
    if let Data::Map(m) = &mut detail_props {
        m.insert("width".into(), Data::Number(detail_width.into()));
    }
    let draw = |slots, props| render_ordered(app, p, slots, |s| format!("slot:pull-requests.main:{}", s.id), props, None);
    let previous_width = app.plugins.panel_width.replace(detail_width);
    let detail = draw(review, detail_props);
    app.plugins.panel_width.set(previous_width);
    let body = draw(board, props);
    if body.is_empty() {
        return rune::text("Enable the Pull and merge requests plugin to open this page.").color(p.muted);
    }
    let board_width = if detail.is_empty() { width } else { width - detail_width };
    rune::row().key("pull-requests-page").w_full().h_full()
        .child(rune::col().w(board_width).min_w(0.0).h_full().clip_soft(0.0).children(body))
        .children((!detail.is_empty()).then(|| rune::col().grow(1.0).min_w(0.0).h_full().children(detail)))
}
