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

rune_register::register!(crate::scenes::SCENE_LIST: crate::scenes::Scene = [
    ("local-agent-subagent", subagent),
    ("local-agent-subagent-closed-before-activity", closed_before_activity),
    ("local-agent-subagent-steered", steered_subagent),
    ("local-agent-subagent-interrupted", interrupted_subagent),
]);
