//! External-harness queue above the composer. As in packages/app/src/session/composer/
//! queue-panel.tsx, a stopped queue resumes from the Send action on its first row.
use crate::App;
use opencode_feature_inbox::queue::view::{Preview, Row, collapse_ws};
use opencode_kernel::Slot;
use opencode_kit::model::PromptComment;
use opencode_ui::{palette::Pal, style::dock_w};
use rune::{El, Icon, col, icon, row};
use rune_theme_opencode::icons as ic;
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::rc::Rc;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WirePrompt<'a> {
    session: String,
    message: String,
    text: &'a str,
    parked: bool,
    #[serde(default)]
    attachments_only: bool,
    #[serde(default)]
    quotes: usize,
    #[serde(default)]
    file_comments: usize,
    #[serde(default)]
    files: usize,
}

pub(crate) struct Prompt {
    row: Row,
    parked: bool,
}

pub(crate) static QUEUES: Slot<HashMap<String, Rc<[Prompt]>>> = Slot::new();
const ROW_HEIGHT: f32 = 32.0;
const MAX_HEIGHT: f32 = 148.0;

// Keep the acknowledgement with the session showing the queue, like
// packages/desktop/apps/desktop/src/session/events/react.rs.
#[derive(Default)]
pub(super) enum Notice {
    #[default]
    Hidden,
    Visible { session: Box<str>, toast: u64 },
}

pub(super) static NOTICE: Slot<Notice> = Slot::new();

enum Event {
    Shown(Box<str>, u64),
    Closed,
    Left,
}

fn step(state: &mut Notice, event: Event) -> Option<u64> {
    match event {
        Event::Shown(session, toast) => *state = Notice::Visible { session, toast },
        Event::Closed => *state = Notice::Hidden,
        Event::Left => {
            if let Notice::Visible { toast, .. } = std::mem::take(state) {
                return Some(toast);
            }
        }
    }
    None
}

fn showing(s: &App, session: &str) -> bool {
    matches!(rune::Tracked::untracked(&s.route), crate::Route::Session { server, id }
        if server.is_sidecar() && id == session)
}

pub(super) fn acknowledge(s: &mut App, session: &str) {
    use crate::status_toast::{DURATION, Entry, show};
    if !showing(s, session) { return; }
    let toast = show(s, Entry::new("Prompt queued", None, false), Some(DURATION));
    step(s.kernel.slots.get_mut(&NOTICE), Event::Shown(session.into(), toast));
}

pub(crate) fn toast_closed(s: &mut App, id: u64) {
    if matches!(s.kernel.slots.untracked(&NOTICE), Notice::Visible { toast, .. } if *toast == id) {
        step(s.kernel.slots.get_mut(&NOTICE), Event::Closed);
    }
}

pub(super) fn poll_notice(s: &mut App, _: f64, _: &mut rune::Tx) -> bool {
    let Notice::Visible { session, .. } = s.kernel.slots.untracked(&NOTICE) else { return false };
    if showing(s, session) { return false; }
    let Some(id) = step(s.kernel.slots.get_mut(&NOTICE), Event::Left) else { return false };
    crate::status_toast::dismiss_id(s, id);
    true
}

// Scenes reuse session IDs, so only this window's queue can claim a fixture.
pub(crate) fn owns_panel(s: &App, id: &str) -> bool {
    if matches!(*s.source, crate::Source::Fixture) {
        s.kernel.slots.untracked(&QUEUES).contains_key(id)
    } else {
        super::owns(s, id)
    }
}

// Match the per-session rows in packages/desktop/features/inbox/src/queue/edit.rs.
// Switching chats can change the panel without changing the engine's queue snapshot.
pub(crate) fn panel_stamp<'a>(s: &App, session: Option<&'a str>) -> Option<(&'a str, u64)> {
    let id = session?;
    (s.kernel.slots.untracked(&QUEUES).contains_key(id) && owns_panel(s, id))
        .then(|| (id, s.kernel.slots.version(&QUEUES)))
}

pub(super) fn receive(s: &mut App, update: &Value) -> bool {
    let Some(snapshot) = update.get("promptQueue") else {
        return false;
    };
    let Some(items) = snapshot.as_array() else { return true };
    let mut queues = HashMap::<_, Vec<_>>::new();
    for item in items {
        let Ok(wire) = WirePrompt::deserialize(item) else { return true };
        let preview = item.get("preview").and_then(PromptComment::parse)
            .and_then(|comment| Preview::from_comment(&comment));
        // The text field remains a usable fallback for older engines and clients.
        let row = Row {
            id: wire.message,
            text: if preview.is_some() || wire.attachments_only { String::new() } else { collapse_ws(wire.text) },
            quotes: wire.quotes.saturating_sub(usize::from(matches!(preview, Some(Preview::Quote { .. } | Preview::Note { .. })))),
            file_comments: wire.file_comments.saturating_sub(usize::from(matches!(preview, Some(Preview::File { .. })))),
            files: wire.files,
            comments: wire.quotes.saturating_add(wire.file_comments),
            pending: false,
            preview,
        };
        queues.entry(wire.session).or_default().push(Prompt { row, parked: wire.parked });
    }
    *s.kernel.slots.get_mut(&QUEUES) = queues.into_iter().map(|(session, rows)| (session, rows.into())).collect();
    true
}

// Keep the journal-owned route and the parked queue actions visible offline.
rune_register::register!(crate::scenes::SCENE_LIST: crate::scenes::Scene = [
    ("local-agent-queue", |s| {
        crate::scenes::open_settled(s);
        let sid = crate::stories::sid(s);
        receive(s, &json!({"promptQueue":[
            {"session":sid, "message":"quote", "text":"Quote", "parked":true, "quotes":2,
             "preview":{"type":"quote","text":"Keep the last selected branch when the project reopens.","comment":"Include worktrees."}},
            {"session":sid, "message":"file", "text":"File", "parked":true, "fileComments":1,
             "preview":{"type":"file","path":"src/tabs.rs","selection":{"startLine":8,"endLine":14},"comment":"Preserve focus here."}},
            {"session":sid, "message":"note", "text":"Note", "parked":true, "quotes":1,
             "preview":{"type":"note","origin":"browser","subject":"","label":"Project settings","comment":"Check the default."}},
            {"session":sid, "message":"plain", "text":"Summarize the changes", "parked":true},
            {"session":sid, "message":"files", "text":"notes.md", "parked":true, "files":2, "attachmentsOnly":true},
            {"session":sid, "message":"end", "text":"List remaining follow-ups", "parked":true}
        ]}));
    }),
]);

pub(crate) fn panel(s: &App, p: &Pal, session: &str) -> Option<El> {
    let prompts = s.kernel.slots.get(&QUEUES).get(session)?;
    let width = rune::memo::layout_with("agent-queue", |r| r[2].floor())
        .filter(|&w| w > 0.0).unwrap_or_else(dock_w);
    let mut list = col().key("agent-queue-list").w_full();
    let height = ROW_HEIGHT * prompts.len() as f32;
    if height > MAX_HEIGHT {
        // As in packages/desktop/features/inbox/src/queue/view/mod.rs, keep a
        // stable message key as earlier prompts leave the scrolled queue.
        let (keys, rows) = (Rc::clone(prompts), Rc::clone(prompts));
        let (session, pal) = (session.to_owned(), *p);
        list = list.growth(rune::GrowthSpec::default()).virtual_rows_key_with(
            rows.len(), ROW_HEIGHT,
            move |_: &App, i, emit| emit(&keys[i].row.id),
            move |_: &App, i| prompt_row(&rows[i], &pal, &session, i, width),
        ).whole_rows();
    } else {
        for (i, prompt) in prompts.iter().enumerate() {
            list = list.child(prompt_row(prompt, p, session, i, width));
        }
    }
    let viewport = col().key("queue-scroll").w_full().h(height.min(MAX_HEIGHT))
        .scroll(rune::ScrollSpec { stick_bottom: false });
    Some(
        col()
            .key("agent-queue")
            .w_full()
            .max_w(dock_w())
            .px(12.0)
            .py(6.0)
            .radius(10.0)
            .fill(p.bg_base)
            .box_shadow(Pal::ring_in(p.border))
            .role("list")
            .label_static(opencode_i18n::t!("rune.queue.label"))
            .child(viewport.child(list)),
    )
}

fn prompt_row(prompt: &Prompt, p: &Pal, session: &str, index: usize, width: f32) -> El {
    let actions = if prompt.parked && index != 0 { 1.0 } else { 2.0 };
    let mut item = row()
        .key(prompt.row.id.as_str())
        .role("listitem")
        .w_full()
        .h(ROW_HEIGHT)
        .center_y()
        .gap(6.0)
        .child(prompt.row.summary(p, width - 24.0 - actions * (24.0 + 6.0)));
    // Match the per-prompt actions in packages/app/src/session/composer/queue-panel.tsx.
    let action = |op: &'static str, label: &'static str, glyph: &'static Icon| {
        let (session, message) = (session.to_owned(), prompt.row.id.clone());
        row()
            .key(op)
            .role("button")
            .label(label)
            .help(label)
            .help_above()
            .size(24.0, 24.0)
            .center()
            .radius(4.0)
            .hover(p.hover)
            .press(p.pressed)
            .on_press(move |s: &mut App| {
                let cmd = json!({"op":op,"id":op,"session":session,"message":message});
                if let Err(error) = super::command(s, cmd) {
                    crate::status_toast::fail(s, label, error);
                }
            })
            .child(icon(glyph, 16.0).color(p.icon_muted))
    };
    if prompt.parked {
        if index == 0 {
            item = item.child(action(
                "resumeQueue",
                opencode_i18n::t!("session.queue.send"),
                &ic::ARROW_UP,
            ));
        }
    } else {
        item = item.child(action(
            "steerQueued",
            opencode_i18n::t!("session.queue.steer"),
            &ic::ARROW_UP,
        ));
    }
    item.child(action("removeQueued", opencode_i18n::t!("session.queue.remove"), &ic::XMARK_SMALL))
}
