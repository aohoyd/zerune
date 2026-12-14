//! An offline local-agent conversation through the same event adapter as journal replay.
use crate::App;
use crate::stories::{Trigger, replay, sid};
use rune::Play;
use serde_json::json;

const MESSAGE: &str = "story_activity";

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
        json!({"type":"awaitingInput","request":"story_profile","questions":[
            {"id":"profile","header":"Build profile","question":"Which profile should I use?","options":["Debug","Release"],"allowCustom":true}
        ]}),
        json!({"type":"inputResolved","request":"story_profile","questions":[
            {"question":"Which profile should I use?"}
        ],"answers":[["Release"]]}),
    ];
    let now = *s.now_ms;
    for (i, event) in events.iter().enumerate() {
        super::timeline::apply(s, &session, MESSAGE, event, now + i as i64);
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
