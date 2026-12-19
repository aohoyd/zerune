//! An offline local-agent conversation through the same event adapter as journal replay.
use crate::App;
use crate::stories::{Trigger, replay, sid};
use rune::Play;
use serde_json::json;

const MESSAGE: &str = "story_activity";
pub(super) const VARIANTS: &[(&str, usize)] = &[
    ("Answered", 0), ("Async", 1), ("After completion", 2),
    ("Follow-up", 3), ("Legacy follow-up", 4),
];

fn open(s: &mut App, _: &mut Play<App>) {
    s.finish_stream();
    let session = sid(s);
    let output = (1..=16).map(|i| format!("Loaded module {i}")).collect::<Vec<_>>().join("\n");
    let events = [
        json!({"type":"user","text":"Check the workspace build."}),
        json!({"type":"reasoningDelta","text":"**Inspecting workspace modules**"}),
        json!({"type":"toolCall","id":"story_modules","call":{"kind":"exec","command":"kiln modules"}}),
        json!({"type":"toolResult","id":"story_modules","output":output,"exitCode":0}),
        json!({"type":"reasoningDelta","text":"**Checking the build**"}),
        json!({"type":"toolCall","id":"story_build","call":{"kind":"exec","command":"kiln build"}}),
        json!({"type":"toolResult","id":"story_build","output":"Missing build profile","exitCode":1,"isError":true}),
    ];
    let now = *s.now_ms;
    for (i, event) in events.iter().enumerate() {
        super::timeline::apply(s, &session, MESSAGE, event, now + i as i64);
    }
    let variant = *s.fixture_run.variant;
    let request = if variant == 0 { "story_profile" } else { "codex-async-story" };
    let kind = if variant == 0 { "awaitingInput" } else { "asyncQuestion" };
    let question = "Which profile should I use?";
    super::timeline::apply(s, &session, MESSAGE, &json!({"type":kind,"request":request,"questions":[
        {"id":"q0","header":"Build profile","question":question,"options":["Debug","Release"],"allowCustom":true}
    ]}), now + 7);
    let event = match variant {
        1 => json!({"type":"textDelta","text":"I’ll inspect the available profiles while you choose."}),
        2..=4 => json!({"type":"done","status":"completed"}),
        _ => json!({"type":"inputResolved","request":request,"questions":[{"question":question}],"answers":[["Release"]]}),
    };
    super::timeline::apply(s, &session, MESSAGE, &event, now + 8);
    if matches!(variant, 3 | 4) {
        let mut reply = json!({"type":"user","text":format!("Q: {question}\nA: Release")});
        if variant == 3 {
            reply["metadata"] = json!({"questionReply":true});
        }
        super::timeline::apply(s, &session, request, &reply, now + 9);
        super::timeline::apply(s, &session, MESSAGE, &json!({
            "type":"inputResolved","request":request,"questions":[{"question":question}],"answers":[["Release"]]
        }), now + 10);
        super::timeline::apply(s, &session, request, &json!({"type":"textDelta","text":"The Release build succeeded."}), now + 11);
        super::timeline::apply(s, &session, request, &event, now + 12);
    }
}

fn finish(s: &mut App, _: &mut Play<App>) {
    let session = sid(s);
    super::timeline::apply(s, &session, MESSAGE, &json!({"type":"done","status":"completed"}), *s.now_ms);
}

pub(super) const KEYS: &[Trigger] = &[
    replay(open),
    Trigger { key: 'f', label: "Finish the turn", run: finish },
];

/// Replay the local journal shape through the same adapter as the live bridge.
/// packages/desktop/crates/session-view/src/turns/mod.rs groups the script by its
/// first inner call when flattened and by the parent when shown as Execute.
fn code_mode(s: &mut App) {
    crate::scenes::open_scene(s);
    s.finish_stream();
    let session = sid(s);
    super::fixture_journal(&session);
    if let Some(t) = s.transcripts.get_mut(&session) {
        t.messages.clear();
    }
    let now = *s.now_ms;
    for event in [
        json!({"type":"user","text":"Check the release profile and turn on LTO."}),
        json!({"type":"toolCall","id":"profile","call":{"kind":"unknown","name":"execute",
            "input":{"code":"await tools.read({path: 'Cargo.toml'});\nawait tools.grep({pattern: 'lto'});\nawait tools.edit({path: 'Cargo.toml', oldString: 'false', newString: 'true'});"}}}),
        json!({"type":"toolProgress","id":"profile","metadata":{"toolCalls":[
            {"tool":"read","status":"running","input":{"path":"Cargo.toml"}}
        ]}}),
        json!({"type":"toolResult","id":"profile","isError":false,"output":"Updated release profile","metadata":{
            "toolCalls":[
                {"tool":"read","status":"completed","input":{"path":"Cargo.toml"}},
                {"tool":"grep","status":"completed","input":{"pattern":"lto"},"metadata":{"matches":1}},
                {"tool":"edit","status":"completed","input":{"path":"Cargo.toml"}}
            ],
            "files":[{"file":"Cargo.toml","status":"modified","additions":1,"deletions":1,
                "patch":"@@ -2 +2 @@\n-lto = false\n+lto = true"}]
        }}),
        json!({"type":"textDelta","text":"Enabled LTO for release builds."}),
        json!({"type":"done","status":"completed"}),
    ] {
        super::timeline::apply(s, &session, "profile_update", &event, now);
    }
    s.timeline_fx.expanded.extend(["c-profile:call:0".into(), "c-profile".into()]);
}

rune_register::register!(crate::scenes::SCENE_LIST: crate::scenes::Scene = [
    ("local-agent-code-mode", code_mode),
]);
