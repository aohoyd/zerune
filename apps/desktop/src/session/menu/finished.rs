//! Finished child sessions in the parent's overflow menu (packages/app/src/session/session-identity-header.tsx).
use std::collections::HashSet;

use opencode_i18n::t;
use opencode_kernel::{AppOverlays, KernelBuilder, OverlayRegistration, Slot};
use opencode_kit::{model::SessionInfo, servers::ServerKey};
use opencode_ui::focus::FocusExt;
use rune::{Cx, El, Key, KeyEvent, Tx, col, icon, row, text};
use rune_theme_opencode::icons as ic;
use session_view::{
    palette::Pal,
    style::{UI, UI_MED},
};

use crate::{
    App, Route,
    servers::runtime,
    subagents::{self, SubagentsHost},
    widgets,
};

const OVERLAY: &str = "dialog.finished_work";
static PICKER: Slot<Picker> = Slot::new();

#[derive(Default)]
enum Picker {
    #[default]
    Closed,
    Open {
        server: ServerKey,
        parent: String,
    },
}

enum Event {
    Open { server: ServerKey, parent: String },
    Close,
}

impl Picker {
    fn step(&mut self, event: Event) {
        *self = match event {
            Event::Open { server, parent } => Self::Open { server, parent },
            Event::Close => Self::Closed,
        };
    }
}

fn candidates<'a>(s: &'a App, parent: &'a str) -> impl Iterator<Item = &'a SessionInfo> {
    s.sessions.iter().filter(move |info| {
        s.activity_parent(&info.id) == Some(parent) && s.visible_child(&info.id)
            && info.archived().is_none()
            && (info.idle.is_some() || info.outcome_str().is_some())
    })
}

fn finished<'a>(s: &'a App, parent: &'a str) -> impl Iterator<Item = &'a SessionInfo> {
    let active: HashSet<_> = subagents::active_children(s, parent)
        .into_iter()
        .map(|r| r.session)
        .collect();
    candidates(s, parent).filter(move |c| !active.contains(c.id.as_str()))
}

pub(crate) fn available(s: &App, parent: &str) -> bool {
    candidates(s, parent).next().is_some() && finished(s, parent).next().is_some()
}

fn is_current(s: &App, owner: &ServerKey, parent: &str) -> bool {
    matches!(&*s.route, Route::Session { id, server } if id == parent && server == owner && runtime::active(s) == owner)
}

pub(super) fn open(s: &mut App, server: &ServerKey, parent: &str, tx: &mut Tx) {
    if !is_current(s, server, parent) {
        return;
    }
    let Some(first) = sorted_children(s, parent)
        .first()
        .map(|child| format!("finished-work-child-{}", child.id))
    else {
        return;
    };
    s.kernel.slots.get_mut(&PICKER).step(Event::Open {
        server: server.clone(),
        parent: parent.into(),
    });
    s.on_overlay_opened(OVERLAY, Some("header-more".into()));
    tx.instant();
    tx.focus(first, tx.focus_visible());
}

fn close(s: &mut App, tx: &mut Tx) {
    s.kernel.slots.get_mut(&PICKER).step(Event::Close);
    s.on_overlay_closed(OVERLAY);
    tx.instant();
}

fn key(s: &mut App, ev: &KeyEvent, tx: &mut Tx) -> bool {
    if !matches!(s.kernel.slots.get(&PICKER), Picker::Open { .. }) {
        return false;
    }
    if ev.key == Key::Escape {
        close(s, tx);
        return true;
    }
    false
}

fn sorted_children<'a>(s: &'a App, parent: &'a str) -> Vec<&'a SessionInfo> {
    let mut children: Vec<_> = finished(s, parent).collect();
    children.sort_unstable_by(|a, b| {
        b.idle
            .unwrap_or(b.updated)
            .cmp(&a.idle.unwrap_or(a.updated))
            .then_with(|| a.id.cmp(&b.id))
    });
    children
}

fn rows(s: &App, p: &Pal, parent: &str) -> El {
    let children = sorted_children(s, parent);
    let mut rows = col()
        .w_full()
        .role("list")
        .focus_group()
        .label_static(t!("rune.session.finishedWork"));
    if children.is_empty() {
        return rows.child(
            text(t!("rune.session.noFinishedWork"))
                .font(UI)
                .color(p.muted)
                .padding(8.0),
        );
    }
    for child in children {
        let editable = s.editable_child(&child.id);
        let kind = if editable {
            t!("rune.activity.chat")
        } else {
            t!("rune.activity.subagent")
        };
        let (mark, label, tone) = match child.outcome_str() {
            Some("failed") => (&ic::CIRCLE_X, t!("session.child.status.failed"), p.danger),
            Some("interrupted") => (
                &ic::CIRCLE_BAN_SIGN,
                t!("session.child.status.interrupted"),
                p.warning,
            ),
            _ => (
                &ic::CIRCLE_CHECK,
                t!("session.child.status.succeeded"),
                p.icon_muted,
            ),
        };
        let title = crate::view::title_of(child);
        let id = child.id.clone();
        let server = runtime::active(s).clone();
        let parent = parent.to_owned();
        let item = row()
            .key(format!("finished-work-child-{id}"))
            .role("button")
            .focusable(true)
            .focus_default(p)
            .label(format!("{title}, {kind}, {label}"))
            .w_full()
            .min_h(if s.narrow() { 44.0 } else { 32.0 })
            .radius(5.0)
            .center_y()
            .px(8.0)
            .gap(8.0)
            .hover(p.hover)
            .child(icon(subagents::child_icon(editable), 16.0).color(p.icon_muted))
            .child(
                text(title)
                    .font(UI)
                    .color(p.text)
                    .grow(1.0)
                    .shrink()
                    .min_w(0.0)
                    .truncate_fade(),
            )
            .child(icon(mark, 14.0).color(tone).help(label))
            .on_press(move |s: &mut App, tx: &mut rune::Tx| {
                if !is_current(s, &server, &parent) {
                    return;
                }
                let Some(child) = finished(s, &parent).find(|c| c.id == id) else {
                    return;
                };
                let (title, agent) = (child.title.clone(), child.agent.clone());
                if matches!(s.kernel.slots.get(&PICKER), Picker::Open { .. }) {
                    close(s, tx);
                }
                if s.narrow() {
                    s.more_drawer(crate::narrow::MoreEvent::Close, tx);
                }
                s.open_child(&parent, &id, &title, &agent, tx);
            });
        rows = rows.child(item);
    }
    rows
}

pub(crate) fn body(s: &App, p: &Pal, parent: &str) -> El {
    let scroll = session_view::scroller::scroller("finished-work-scroll").build::<App>(
        p,
        col().w_full().min_h(0.0).shrink(),
        rows(s, p, parent),
    );
    col()
        .key("finished-work-picker")
        .w_full()
        .min_h(0.0)
        .shrink()
        .gap(8.0)
        .child(
            text(t!("rune.session.finishedWork"))
                .font(UI_MED)
                .color(p.text)
                .role("heading"),
        )
        .child(scroll)
}

fn view(s: &App, cx: &mut Cx<App>) -> Vec<El> {
    let Picker::Open { parent, .. } = s.kernel.slots.get(&PICKER) else {
        return vec![];
    };
    let p = &crate::palette::pal(s.dark(cx));
    let card = widgets::dialog_card(p, widgets::DialogKind::List)
        .padding(12.0)
        .label_static(t!("rune.session.finishedWork"))
        .modal_tx(true, close)
        .child(body(s, p, parent));
    widgets::sized_modal(
        "finished-work",
        p,
        widgets::DialogSize::Normal,
        widgets::Fit::Content,
        widgets::dialog_window(cx, *s.zoom),
        card,
    )
}

pub(super) fn register(builder: &mut KernelBuilder<App>) {
    builder.register_slot(&PICKER);
    builder.register_overlay(OverlayRegistration::<App>::dialog(
        OVERLAY,
        crate::overlays::layer::ACTION_DIALOG,
        view,
        Some(key),
        Some(close),
    ));
    builder.schedule(crate::tick::stage::DERIVE_TIMELINE, "finished_work.route", |s, _, tx| {
        let Picker::Open { server, parent } = s.kernel.slots.untracked(&PICKER) else { return false };
        if is_current(s, server, parent) { return false; }
        close(s, tx);
        true
    });
}
