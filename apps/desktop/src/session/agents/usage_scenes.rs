//! Offline context header scenes for the two local harnesses.
use super::{Harness, fixture_journal, timeline, usage};
use crate::App;
use serde_json::json;

fn open(app: &mut App, harness: Harness, tokens: u64, window: u64, used: f64) {
    crate::scenes::open_scene(app);
    app.finish_stream();
    let sid = crate::stories::sid(app);
    fixture_journal(&sid);
    if let Some(info) = app.sessions.iter_mut().find(|info| info.id == sid) {
        info.agent = opencode_kit::model::intern_agent_opt(harness.id());
    }
    let report = json!({"type": "contextUsage", "tokens": tokens, "window": window});
    timeline::apply(app, &sid, "context", &report, *app.now_ms);
    usage::load_fixture(app, &json!({(harness.id()): [{"label": "Week", "used": used}]}));
}

fn codex(app: &mut App) {
    open(app, Harness::Codex, 48_000, 192_000, 42.);
}

fn claude(app: &mut App) {
    open(app, Harness::Claude, 120_000, 200_000, 85.);
}

rune_register::register!(crate::scenes::SCENE_LIST: crate::scenes::Scene = [
    ("local-agent-codex-usage", codex),
    ("local-agent-claude-usage", claude),
]);
