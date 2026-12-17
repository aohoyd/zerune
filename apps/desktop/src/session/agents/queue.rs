//! External-harness queue above the composer. As in packages/app/src/session/composer/
//! queue-panel.tsx, a stopped queue resumes from the Send action on its first row.
use crate::App;
use opencode_kernel::Slot;
use opencode_ui::{palette::Pal, style::dock_w};
use rune::{El, Icon, col, icon, row, text};
use rune_theme_opencode::icons as ic;
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::HashMap;

#[derive(Deserialize)]
pub(crate) struct Prompt {
    session: String,
    message: String,
    text: String,
    parked: bool,
}

pub(crate) static QUEUES: Slot<HashMap<String, Vec<Prompt>>> = Slot::new();

pub(super) fn receive(s: &mut App, update: &Value) -> bool {
    let Some(snapshot) = update.get("promptQueue") else {
        return false;
    };
    let Ok(items) = Vec::<Prompt>::deserialize(snapshot) else {
        return true;
    };
    let mut queues = HashMap::<_, Vec<_>>::new();
    for mut prompt in items {
        // Match packages/desktop/features/inbox/src/queue/view/mod.rs::row_label.
        prompt.text = opencode_feature_inbox::queue::view::collapse_ws(&prompt.text);
        queues
            .entry(prompt.session.clone())
            .or_default()
            .push(prompt);
    }
    *s.kernel.slots.get_mut(&QUEUES) = queues;
    true
}

pub(crate) fn panel(s: &App, p: &Pal, session: &str) -> Option<El> {
    let prompts = s.kernel.slots.get(&QUEUES).get(session)?;
    let mut list = col()
        .w_full()
        .role("list")
        .label_static(opencode_i18n::t!("rune.queue.label"));
    for (index, prompt) in prompts.iter().enumerate() {
        let mut item = row()
            .key(prompt.message.clone())
            .w_full()
            .h(32.0)
            .center_y()
            .gap(6.0)
            .child(
                text(prompt.text.clone())
                    .grow(1.0)
                    .min_w(0.0)
                    .truncate_fade()
                    .color(p.muted),
            );
        // Match the per-prompt actions in packages/app/src/session/composer/queue-panel.tsx.
        let action = |op: &'static str, label: &'static str, glyph: &'static Icon| {
            let (session, message) = (session.to_owned(), prompt.message.clone());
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
        item = item.child(action(
            "removeQueued",
            opencode_i18n::t!("session.queue.remove"),
            &ic::XMARK_SMALL,
        ));
        list = list.child(item);
    }
    if prompts.len() > 4 {
        list = col()
            .key("queue-scroll")
            .w_full()
            .h(148.0)
            .scroll(rune::ScrollSpec {
                stick_bottom: false,
            })
            .child(list);
    }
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
            .child(list),
    )
}
