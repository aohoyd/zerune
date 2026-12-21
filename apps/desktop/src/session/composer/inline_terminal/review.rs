//! Keep the terminal source from packages/gui-plugins/src/terminal/panel.tsx. Zerune
//! also accepts complete command batches in a draft before a session exists.

use std::{cell::Cell, rc::Rc};

use opencode_i18n::t;
use opencode_kernel::{KernelBuilder, Slot};
use opencode_kit::{model::Quote, quote::source};
use opencode_ui::{
    palette::{Pal, kit},
    style::{CODE, UI_MED, UI_SMALL},
};
use rune::{El, TextEdit, Tx, col, icon, row, spacer, text};
use rune_theme_opencode::icons;
use terminal::{CaptureBatch, CapturedCommand};

use crate::{
    App,
    quote::{MAX_LEN, Pending, QUOTE},
    status_toast,
};

const LIMIT: usize = 16;
static REVIEW: Slot<Review> = Slot::new();

pub(super) fn register(b: &mut KernelBuilder<App>) {
    b.register_slot(&REVIEW);
}

pub(crate) fn regular_chip(item: &Pending) -> bool {
    !is_result(&item.comment)
}

pub(crate) fn is_result(comment: &opencode_kit::model::PromptComment) -> bool {
    comment.quote()
        .and_then(|q| q.source.as_ref())
        .is_some_and(|s| s["inlineTerminal"].is_string())
}

fn count(app: &App) -> usize {
    app.kernel
        .slots
        .get(&QUOTE)
        .items
        .iter()
        .filter(|q| !regular_chip(q))
        .count()
}

pub(super) fn has_capacity(app: &App) -> bool {
    count(app) < LIMIT
}

pub(crate) fn review_ready(app: &App) -> bool {
    count(app) <= LIMIT
}

fn result(text: String, exit: Option<i32>) -> Quote {
    let mut origin = source(
        t!("plugin.terminal.quote.label"),
        "terminal",
        "the user's terminal",
    );
    // Durable identity for retries, including repeated commands with identical output.
    origin["inlineTerminal"] = opencode_kit::client::message_id().into();
    if let Some(code) = exit {
        origin["exit"] = code.into();
        origin["subject"] = format!("the user's terminal (exit {code})").into();
    }
    origin["shortened"] = text.contains("[… output omitted …]").into();
    Quote {
        text,
        comment: None,
        source: Some(origin),
    }
}

fn command(item: CapturedCommand) -> Quote {
    let mut body = String::with_capacity(item.command.len() + item.output.len() + 3);
    body.push_str("$ ");
    body.push_str(&item.command);
    if !item.output.is_empty() {
        body.push('\n');
        body.push_str(&item.output);
    }
    let mut q = result(body, item.exit);
    let meta = q.source.as_mut().unwrap();
    meta["lines"] = item.output.lines().count().into();
    q
}

pub(super) fn accept(app: &mut App, batch: CaptureBatch, tx: &mut Tx) {
    let n = batch.results.len() + usize::from(batch.transcript.is_some());
    if n == 0 {
        return;
    }
    // A batch can cross the draft limit. Keep the whole batch visible for pruning,
    // disable send and refuse another launch until there is capacity again.
    let overflow = count(app) + n > LIMIT;
    let quotes = app.kernel.slots.get_mut(&QUOTE);
    for item in batch.results {
        quotes.push(command(item));
    }
    if let Some(transcript) = batch.transcript {
        let q = result(transcript.into_string(), None);
        let key = quotes.push(q);
        dispatch(app, key, Event::Toggle, tx);
    }
    if overflow {
        status_toast::say(
            app,
            t!("plugin.terminal.quote.label"),
            t!("rune.inlineTerminal.limit"),
        );
    }
    tx.follow_edge();
}

#[derive(Default)]
struct Review {
    open: Vec<(u64, State)>,
    quote_version: Cell<u64>,
    spare: TextEdit,
}

enum State {
    Preview(Rc<str>),
    Editing(Box<TextEdit>, Rc<str>),
}

enum Event {
    Toggle,
    Changed,
    Remove,
}

enum Effect {
    Redraw,
    Replace(String),
    Remove,
    TooLong,
}

impl Review {
    fn step(&mut self, key: u64, quote: &Quote, event: Event) -> Effect {
        let index = self.open.iter().position(|(id, _)| *id == key);
        match event {
            Event::Toggle | Event::Remove => {
                if let Some(i) = index {
                    self.open.swap_remove(i);
                } else if matches!(event, Event::Toggle) {
                    let preview = quote.prompt_text().into();
                    let state = if quote
                        .source
                        .as_ref()
                        .is_some_and(|s| s["lines"].is_number())
                    {
                        State::Preview(preview)
                    } else {
                        State::Editing(Box::new(TextEdit::new(&quote.text)), preview)
                    };
                    self.open.push((key, state));
                }
                if matches!(event, Event::Remove) {
                    Effect::Remove
                } else {
                    Effect::Redraw
                }
            }
            Event::Changed => {
                if let Some(i) = index
                    && let State::Editing(edit, preview) = &mut self.open[i].1
                {
                    if edit.text.chars().nth(MAX_LEN).is_some() {
                        **edit = TextEdit::new(&quote.text);
                        return Effect::TooLong;
                    }
                    let next = Quote {
                        text: edit.text.clone(),
                        source: quote.source.clone(),
                        comment: None,
                    };
                    *preview = next.prompt_text().into();
                    return Effect::Replace(next.text);
                }
                Effect::Redraw
            }
        }
    }

    fn edit(&mut self, key: u64) -> &mut TextEdit {
        if let Some((_, State::Editing(edit, _))) = self.open.iter_mut().find(|(k, _)| *k == key) {
            return edit;
        }
        &mut self.spare
    }
}

fn dispatch(app: &mut App, key: u64, event: Event, tx: &mut Tx) {
    let mut review = std::mem::take(app.kernel.slots.get_mut(&REVIEW));
    let Some(q) = app
        .kernel
        .slots
        .get(&QUOTE)
        .items
        .iter()
        .find(|q| q.key == key && !regular_chip(q))
        .and_then(Pending::quote)
    else {
        *app.kernel.slots.get_mut(&REVIEW) = review;
        return;
    };
    let effect = review.step(key, q, event);
    *app.kernel.slots.get_mut(&REVIEW) = review;
    match effect {
        Effect::Redraw => app.kernel.slots.touch(&QUOTE),
        Effect::Replace(value) => app.kernel.slots.get_mut(&QUOTE).replace_text(key, value),
        Effect::Remove => app.kernel.slots.get_mut(&QUOTE).remove(key),
        Effect::TooLong => status_toast::say(
            app,
            t!("plugin.terminal.quote.label"),
            t!("rune.inlineTerminal.tooLong"),
        ),
    }
    tx.instant();
}

pub(super) fn prune(app: &mut App) {
    let review = app.kernel.slots.untracked(&REVIEW);
    let version = app.kernel.slots.version(&QUOTE);
    if review.open.is_empty() || review.quote_version.replace(version) == version {
        return;
    }
    let items = &app.kernel.slots.untracked(&QUOTE).items;
    let keep = |(key, _): &(u64, State)| items.iter().any(|q| q.key == *key);
    if !review.open.iter().all(keep) {
        let mut open = std::mem::take(&mut app.kernel.slots.get_mut(&REVIEW).open);
        let items = &app.kernel.slots.untracked(&QUOTE).items;
        open.retain(|(key, _)| items.iter().any(|q| q.key == *key));
        app.kernel.slots.get_mut(&REVIEW).open = open;
    }
}

#[cfg(feature = "perf-monitor")]
pub(super) fn estimated_bytes(app: &App) -> usize {
    let Some(review) = app.kernel.slots.try_untracked(&REVIEW) else {
        return 0;
    };
    review.open.capacity() * size_of::<(u64, State)>()
        + review.spare.text.capacity()
        + review
            .open
            .iter()
            .map(|(_, state)| match state {
                State::Preview(text) => text.len(),
                State::Editing(edit, text) => {
                    size_of::<TextEdit>() + edit.text.capacity() + text.len()
                }
            })
            .sum::<usize>()
}

pub(crate) fn before_editor(app: &App, p: &Pal, voice: Option<El>) -> Option<El> {
    let n = count(app);
    if n == 0 || app.kernel.slots.get(&crate::add_menu::ADD_MENU).shell() {
        return voice;
    }
    let header = row()
        .w_full()
        .px(6.)
        .h(28.)
        .gap(6.)
        .center_y()
        .child(
            icon(&opencode_feature_terminal_surface::grid::TERMINAL_ICON, 15.).color(p.icon_muted),
        )
        .child(
            text(t!("plugin.terminal.quote.label"))
                .font(UI_MED)
                .color(p.text),
        )
        .child(spacer())
        .child(
            text(t!("rune.inlineTerminal.capacity", count = n))
                .font(UI_SMALL)
                .color(if n > LIMIT { p.danger } else { p.muted }),
        );
    let review = app.kernel.slots.get(&REVIEW);
    let items = &app.kernel.slots.get(&QUOTE).items;
    let rows =
        col()
            .w_full()
            .gap(2.)
            .children(items.iter().filter(|item| !regular_chip(item)).map(|item| {
                let state = review
                    .open
                    .iter()
                    .find(|(key, _)| *key == item.key)
                    .map(|(_, state)| state);
                card(item.key, item.quote().unwrap(), state, p)
            }));
    let list = session_view::scroller::scroller("inline-terminal-results").build::<App>(
        p,
        col().w_full().max_h(220.),
        rows,
    );
    Some(
        col()
            .w_full()
            .px(10.)
            .pt(6.)
            .child(header)
            .children((n > LIMIT).then(|| {
                text(t!("rune.inlineTerminal.limit"))
                    .font(UI_SMALL)
                    .color(p.danger)
                    .wrap()
            }))
            .child(list)
            .children(voice),
    )
}

fn card(key: u64, quote: &Quote, state: Option<&State>, p: &Pal) -> El {
    let meta = quote.source.as_ref().unwrap();
    let lines = meta["lines"].as_u64();
    let title = if lines.is_some() {
        quote
            .text
            .strip_prefix("$ ")
            .unwrap_or(&quote.text)
            .lines()
            .next()
            .unwrap_or_default()
    } else {
        t!("rune.inlineTerminal.transcript")
    };
    let arrow = if state.is_some() {
        &icons::CHEVRON_DOWN
    } else {
        &icons::CHEVRON_RIGHT
    };
    let toggle = row()
        .key(format!("inline-toggle-{key}"))
        .role("button")
        .grow(1.)
        .min_w(0.)
        .min_h(28.)
        .center_y()
        .gap(6.)
        .px(4.)
        .radius(5.)
        .hover(p.hover)
        .press(p.pressed)
        .child(icon(arrow, 14.).color(p.icon_muted))
        .child(if lines.is_some() {
            text(title.to_owned())
                .font(CODE)
                .color(p.text)
                .grow(1.)
                .shrink()
                .min_w(0.)
                .truncate_fade()
        } else {
            text(title.to_owned())
                .font(UI_SMALL)
                .color(p.danger)
                .grow(1.)
                .shrink()
                .min_w(0.)
                .wrap()
        })
        .children((meta["shortened"] == true).then(|| {
            text(t!("rune.inlineTerminal.truncated"))
                .font(UI_SMALL)
                .color(p.danger)
        }))
        .children(lines.map(|n| {
            let count = if n == 1 {
                t!("rune.inlineTerminal.line").to_owned()
            } else {
                t!("rune.inlineTerminal.lines", count = n)
            };
            text(count).font(UI_SMALL).color(p.muted)
        }))
        .children(meta["exit"].as_i64().map(|code| {
            text(t!("rune.inlineTerminal.exit", code = code))
                .font(UI_SMALL)
                .color(if code == 0 { p.muted } else { p.danger })
        }))
        .on_press(move |app: &mut App, tx: &mut Tx| dispatch(app, key, Event::Toggle, tx));
    let remove = row()
        .key(format!("inline-remove-{key}"))
        .role("button")
        .label_static(t!("ui.promptInput.removeAttachment"))
        .w(26.)
        .h(26.)
        .center()
        .radius(5.)
        .hover(p.hover)
        .press(p.pressed)
        .child(icon(&icons::XMARK_SMALL, 15.).color(p.icon_muted))
        .on_press(move |app: &mut App, tx: &mut Tx| dispatch(app, key, Event::Remove, tx));
    let mut card = col()
        .key(format!("inline-result-{key}"))
        .w_full()
        .child(row().w_full().center_y().child(toggle).child(remove));
    if let Some(state) = state {
        let preview = match state {
            State::Preview(value) => value,
            State::Editing(field, value) => {
                card = card.child(
                    rune_kit::TextArea::new(field)
                        .label(t!("rune.inlineTerminal.transcriptLabel"))
                        .width(None)
                        .auto_grow(2, 5)
                        .return_inserts_newline(true)
                        .spellcheck(false)
                        .selection_style(p.field_selection)
                        .on_edit(move |app: &mut App| app.kernel.slots.get_mut(&REVIEW).edit(key))
                        .on_change(move |app: &mut App, tx: &mut Tx| {
                            dispatch(app, key, Event::Changed, tx)
                        })
                        .build(&kit(p))
                        .key(format!("inline-edit-{key}")),
                );
                value
            }
        };
        card = card.child(
            col()
                .w_full()
                .px(8.)
                .py(6.)
                .fill(p.layer2)
                .radius(5.)
                .child(
                    text(Rc::clone(preview))
                        .font(CODE)
                        .color(p.text)
                        .wrap_anywhere()
                        .w_full(),
                ),
        );
    }
    card
}
