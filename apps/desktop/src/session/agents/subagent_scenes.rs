use crate::App;
use crate::stories::sid;
use serde_json::json;

fn subagent(s: &mut App) {
    crate::scenes::open_scene(s);
    s.finish_stream();
    let session = sid(s);
    let now = *s.now_ms;
    for event in [
        json!({"type":"user","text":"Review the build configuration."}),
        json!({"type":"toolCall","id":"review","call":{"kind":"unknown","name":"Agent: Review build profiles","input":{"subagent_type":"explore","model":"openai/gpt-5","reasoningEffort":"high"}}}),
        json!({"type":"subagent","parentToolUseId":"review","projectedSession":"ses_profileReviewChild","event":{"type":"userMessage","text":"Check the release profile."}}),
        json!({"type":"subagent","parentToolUseId":"review","projectedSession":"ses_profileReviewChild","event":{"type":"textDelta","text":"The release profile enables LTO."}}),
        json!({"type":"subagent","parentToolUseId":"review","projectedSession":"ses_profileReviewChild","event":{"type":"done","status":"completed"}}),
        json!({"type":"toolResult","id":"review","isError":false}),
        json!({"type":"done","status":"completed"}),
    ] {
        super::timeline::apply(s, &session, "profile_review", &event, now);
    }
}

fn steered_subagent(s: &mut App) {
    subagent(s);
    let session = sid(s);
    let now = *s.now_ms;
    for event in [
        json!({"type":"steered"}),
        json!({"type":"textDelta","text":"Checking the debug profile next."}),
    ] {
        let nested = json!({"type":"subagent","parentToolUseId":"review","projectedSession":"ses_profileReviewChild","event":event});
        super::timeline::apply(s, &session, "profile_review", &nested, now);
    }
}

fn interrupted_subagent(s: &mut App) {
    steered_subagent(s);
    let session = sid(s);
    let stopped = json!({"type":"subagent","parentToolUseId":"review","projectedSession":"ses_profileReviewChild","event":{"type":"done","status":"interrupted"}});
    super::timeline::apply(s, &session, "profile_review", &stopped, *s.now_ms);
}

fn closed_before_activity(s: &mut App) {
    crate::scenes::open_scene(s);
    s.finish_stream();
    let session = sid(s);
    let now = *s.now_ms;
    for event in [
        json!({"type":"user","text":"Review both profiles."}),
        json!({"type":"toolCall","id":"debug","call":{"kind":"unknown","name":"Agent: Review debug profile"}}),
        json!({"type":"toolCall","id":"release","call":{"kind":"unknown","name":"Agent: Review release profile"}}),
        json!({"type":"toolResult","id":"release","isError":false}),
        json!({"type":"childrenClosed"}),
    ] {
        super::timeline::apply(s, &session, "profile_review", &event, now);
    }
}

/// Successful spawn acknowledgements arrive before the first child output.
fn quiet_subagent(s: &mut App) {
    crate::scenes::open_scene(s);
    s.finish_stream();
    let parent = sid(s);
    let now = *s.now_ms;
    for (call, child, title) in [
        ("timed", "ses_sceneTimedChild", "Timed agent"),
        ("quick", "ses_sceneQuickChild", "Quick agent"),
    ] {
        for event in [
            json!({"type":"toolCall","id":call,"projectedSession":child,"call":{"kind":"unknown","name":format!("Agent: {title}"),"input":{}}}),
            json!({"type":"toolResult","id":call,"isError":false}),
        ] {
            super::timeline::apply(s, &parent, "quiet_spawn", &event, now);
        }
    }
    let done = json!({"type":"subagent","parentToolUseId":"quick","projectedSession":"ses_sceneQuickChild","event":{"type":"done","status":"completed"}});
    super::timeline::apply(s, &parent, "quiet_spawn", &done, now);
    crate::subagents::shells::set_open(s, true);
}

/// A delegated OpenCode chat whose background launch returned before its agents closed.
fn project_subchat(s: &mut App) {
    crate::scenes::open_scene(s);
    crate::scenes::side_tabs(s);
    s.settings.new_navigation.mode = crate::settings::new_navigation::NavMode::Projects;
    let parent = sid(s);
    let from = s.session(&parent).cloned().unwrap_or_default();
    let chat = "ses_sceneBackgroundChat";
    super::fixture_journal(chat);
    s.sessions.push(opencode_kit::model::SessionInfo {
        id: chat.into(), title: "Review build profiles".into(), parent: opencode_kit::model::intern_parent(&parent),
        project: from.project, directory: from.directory, ..Default::default()
    });
    let child = "ses_sceneBackgroundReview";
    for event in [
        json!({"type":"user","text":"Review the build profiles."}),
        json!({"type":"sessionStarted","harness":"opencode","model":"opencode-go/grok-4.7"}),
        json!({"type":"toolCall","id":"review","projectedSession":child,"call":{"kind":"unknown","name":"Agent: Review profiles"}}),
        json!({"type":"toolResult","id":"review","output":"The subagent is working in the background (sessionID: example)."}),
        json!({"type":"subagent","parentToolUseId":"review","projectedSession":child,"event":{"type":"done","status":"completed","result":null}}),
        json!({"type":"childrenClosed"}),
    ] {
        super::timeline::apply(s, chat, "profiles", &event, *s.now_ms);
    }
    *s.route = crate::Route::here(chat.into());
}

/// The server exposes both a native root and the reviewers launched through ACP.
fn native_subchat(s: &mut App) {
    project_subchat(s);
    let chat = "ses_sceneBackgroundChat";
    let native = "ses_sceneNativeRoot";
    let reviewer = "ses_sceneNativeReviewer";
    for event in [
        json!({"type":"sessionStarted","harness":"opencode","sessionId":native}),
        json!({"type":"toolCall","id":"review","projectedSession":"ses_sceneBackgroundReview"}),
        json!({"type":"toolResult","id":"review","output":format!("The subagent is working in the background (sessionID: {reviewer}).")}),
    ] { super::native_sessions::observe(s, chat, &event); }
    let from = s.session(chat).cloned().unwrap();
    s.sessions.push(opencode_kit::model::SessionInfo { id: native.into(), title: "Native copy".into(),
        parent: Default::default(), ..from.clone() });
    s.sessions.push(opencode_kit::model::SessionInfo { id: reviewer.into(), title: "Server reviewer".into(),
        parent: opencode_kit::model::intern_parent(&native), idle: opencode_kit::model::OptTimestamp::some(*s.now_ms), outcome: opencode_kit::model::SessionOutcome::Succeeded, ..from });
}

rune_register::register!(crate::scenes::SCENE_LIST: crate::scenes::Scene = [
    ("project-native-subchat", native_subchat),
    ("project-background-subchat", project_subchat),
    ("local-agent-quiet-subagent", quiet_subagent),
    ("local-agent-subagent", subagent),
    ("local-agent-subagent-closed-before-activity", closed_before_activity),
    ("local-agent-subagent-steered", steered_subagent),
    ("local-agent-subagent-interrupted", interrupted_subagent),
]);
