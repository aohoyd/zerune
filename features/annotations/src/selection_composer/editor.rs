//! Reuse the compact input and key handling from
//! packages/desktop/features/annotations/src/quote/editor.rs. The editor outlives
//! both the native selection and the virtual row where the selection began.

use std::rc::Rc;

use opencode_ui::compact_comment::{
    Config, FieldEffect, FieldEvent, FieldKey, Mention, field_step, key_of, mention_rows, token,
};
use opencode_ui::palette::Pal;
use rune::{Cx, El, TextEdit, Tx};

use super::{Draft, Event, QuoteHost, State, act, current, dismiss, index, quote, row, visible};
use quote::comment::Bounds;
use quote::editor::{dispatch_path_search, insert_mention, prepare_path_search};

fn edit(host: &mut dyn QuoteHost) -> &mut TextEdit {
    let index = index(host);
    let q = host.quotes_mut();
    match index.map(|i| &mut q.composer.0[i]) {
        Some(State::Editing(d) | State::Failed { draft: d, .. }) => &mut d.edit,
        _ => &mut q.spare,
    }
}

fn change(host: &mut dyn QuoteHost, tx: &mut Tx) {
    host.selection_event(Event::Edited, tx);
    let Some(draft) = visible(host) else { return };
    let token = token(&draft.edit);
    field(host, FieldEvent::Synced { token, now: tx.clock() }, tx);
}

fn field(host: &mut dyn QuoteHost, event: FieldEvent, tx: &mut Tx) -> bool {
    let Some(i) = index(host) else { return false };
    let q = host.quotes_mut();
    let (State::Editing(d) | State::Failed { draft: d, .. }) = &mut q.composer.0[i] else { return false };
    let loading = matches!(d.field.mention, Mention::Loading { .. });
    let (effects, handled) = field_step(&mut q.comment_seq, &mut d.field, event);
    if loading && !matches!(d.field.mention, Mention::Loading { .. }) {
        q.selection_fetch.cancel();
    }
    for effect in effects {
        match effect {
            FieldEffect::Search { attempt, query, due } => {
                let paths = prepare_path_search(host, &query);
                let fetch = &mut host.quotes_mut().selection_fetch;
                if let Some(items) = dispatch_path_search(paths, fetch, attempt, query, due, tx) {
                    field(host, FieldEvent::Loaded { attempt, items }, tx);
                }
            }
            FieldEffect::Insert { path, token } => {
                insert_mention(edit(host), &path, &token);
                host.selection_event(Event::Edited, tx);
            }
            FieldEffect::Submit { alternate } => {
                if alternate && visible(host).is_some_and(|d| d.capture.source.is_review() && d.edit.text.trim().is_empty()) {
                    continue;
                }
                act(host, if alternate { row::Action::Send } else { row::Action::Add }, tx);
            }
            FieldEffect::Cancel if visible(host).is_some_and(|d| d.capture.source.is_review()) => {
                act(host, row::Action::Discard, tx);
            }
            FieldEffect::Cancel => { dismiss(host, tx); }
        }
    }
    handled
}

fn key(host: &mut dyn QuoteHost, key: FieldKey, tx: &mut Tx) -> bool {
    if key == FieldKey::Other { return false; }
    let Some(draft) = visible(host) else { return false };
    let config = Config {
        alternate: Some(false),
        submitting: matches!(current(host), Some(State::Sending { .. })),
        allow_empty: true,
        blank: draft.edit.text.trim().is_empty(),
    };
    tx.instant();
    field(host, FieldEvent::Key { key, config }, tx)
}

pub fn escape(host: &mut dyn QuoteHost, tx: &mut Tx) {
    key(host, FieldKey::Escape, tx);
}

pub fn poll(host: &mut dyn QuoteHost, tx: &mut Tx) -> bool {
    let q = host.quotes();
    let shown = index(host);
    // A keyboard tab switch has no outside press. Only the displayed editor
    // may use the shared search channel, even when both tabs have drafts.
    for (i, state) in q.composer.0.iter().enumerate() {
        if Some(i) == shown { continue; }
        let Some(draft) = state.draft() else { continue };
        let empty = matches!(state, State::Editing(_)) && draft.edit.text.is_empty();
        let loading = matches!(draft.field.mention, Mention::Loading { .. });
        if !empty && !loading { continue; }
        if loading { cancel_at(host, i); }
        let q = host.quotes_mut();
        if empty && matches!(super::step(&mut q.comment_seq, &mut q.composer.0[i], Event::Dismiss), super::Effect::Closed) {
            q.composer.remove(i);
        }
        return true;
    }
    let Some(State::Editing(draft) | State::Failed { draft, .. }) = shown.map(|i| &q.composer.0[i]) else { return false };
    let Mention::Loading { due, .. } = &draft.field.mention else { return false };
    let attempt = draft.field.attempt;
    let event = match q.selection_fetch.take() {
        Some((id, items)) if id == attempt => {
            items.map_or(FieldEvent::Failed { attempt }, |items| FieldEvent::Loaded { attempt, items })
        }
        _ if tx.clock() >= *due => FieldEvent::Failed { attempt },
        _ => return false,
    };
    field(host, event, tx);
    true
}

pub(super) fn cancel_search(host: &mut dyn QuoteHost) {
    if let Some(i) = index(host) { cancel_at(host, i); }
}

fn cancel_at(host: &mut dyn QuoteHost, i: usize) {
    let q = host.quotes_mut();
    q.selection_fetch.cancel();
    if let State::Editing(d) | State::Failed { draft: d, .. } = &mut q.composer.0[i] {
        let event = FieldEvent::Failed { attempt: d.field.attempt };
        let _cancelled = field_step(&mut q.comment_seq, &mut d.field, event);
    }
}

pub fn outside(size: Option<[f32; 2]>, at: rune::PointerEvent) -> bool {
    size.is_some_and(|[w, h]| at.x < 0.0 || at.y < 0.0 || at.x > w || at.y > h)
}

/// Pane and selected lines share an origin. Subtract the zoomed shell's
/// offset after clamping. For a local origin, add it back to the result.
pub fn placement<H>(
    cx: &Cx<H>, pane: [f32; 4], rects: &[[f32; 4]], preferred: row::Side, active: Option<row::Side>,
) -> Option<row::Layout> {
    let side = if cx.hover_none() { row::Side::Bottom } else { preferred };
    let height = cx.layout_size(row::KEY).map(|[_, h]| h);
    let mut layout = row::place(pane, rects, side, height, active)?;
    if let Some([ox, oy]) = cx.layout_with("zoomed", |r| [r[0], r[1]]) {
        layout.left -= ox;
        layout.top -= oy;
    }
    Some(layout)
}

fn position<H>(host: &dyn QuoteHost, d: &Draft, cx: &Cx<H>) -> Option<row::Layout> {
    let capture = &d.capture;
    let anchor = capture.anchor.as_ref().filter(|_| host.selection_anchor_visible(&capture.source));
    let pane = anchor.and_then(|a| match &a.bounds {
        Bounds::Timeline(session) => quote::timeline_view(cx, session),
        Bounds::Element(key) => cx.window_layout(key),
    });
    if let (Some(pane), Some(a)) = (pane, anchor)
        && capture.source.is_review() && a.rects.is_empty()
        && let Bounds::Element(viewer) = &a.bounds
    {
        let rect = match &capture.source {
            super::Source::File { range, .. } => super::review_line(cx, viewer, &a.path, *range),
            super::Source::Review(super::ReviewContext::File(_)) => {
                // A virtual header row can include all the file's comments.
                cx.window_layout_in(viewer, &a.path).map(|[x, y, w, h]| {
                    [x, y, w, h.min(opencode_code_view::HEADER_H)]
                })
            }
            super::Source::Review(super::ReviewContext::FollowUp(_)) => cx.window_layout_in(viewer, &a.path),
            _ => None,
        };
        if let Some([_, y, ..]) = rect {
            d.edge.set(if y < pane[1] + pane[3] / 2. { row::Side::Above } else { row::Side::Below });
        }
        return placement(cx, pane, rect.as_slice(), row::Side::Below, Some(d.edge.get()));
    }
    let origin = pane.and_then(|_| {
        let a = anchor?;
        // Code and diff rows reuse their line keys in each viewer.
        match (&capture.source, &a.bounds) {
            (super::Source::File { .. }, Bounds::Element(viewer)) => cx.window_layout_in(viewer, &a.path),
            _ => cx.window_layout(&a.path),
        }
    });
    let pane = pane.or_else(|| quote::timeline_view(cx, &capture.owner.session))
        .or_else(|| cx.window_layout("zoomed"))?;
    let preferred = if anchor.is_some_and(|a| a.short || a.backward) { row::Side::Above } else { row::Side::Below };
    let (Some(a), Some([x, y, ..])) = (anchor, origin) else {
        return placement(cx, pane, &[], preferred, Some(d.edge.get()));
    };
    let local = [pane[0] - x, pane[1] - y, pane[2], pane[3]];
    // Remember the nearer edge before virtualization unmounts the source.
    if let (Some(first), Some(last)) = (a.rects.first(), a.rects.last()) {
        let up = first[1] + last[1] + last[3] < local[1] * 2.0 + local[3];
        d.edge.set(if up { row::Side::Above } else { row::Side::Below });
    }
    let mut layout = placement(cx, local, &a.rects, preferred, Some(d.edge.get()))?;
    layout.left += x;
    layout.top += y;
    Some(layout)
}

pub fn view<H: QuoteHost + 'static>(host: &H, p: &Pal, cx: &mut Cx<H>) -> Option<El> {
    let state = current(host)?;
    let phase = match state {
        State::Idle => return None,
        State::Editing(d) => row::Phase::Editing(&d.edit),
        State::Failed { draft, .. } => row::Phase::Failed(&draft.edit),
        State::Sending { draft, .. } => row::Phase::Sending(&draft.edit),
    };
    let draft = state.draft()?;
    // The same element key can be rebound in the next tab before a callback runs.
    let id = draft.id;
    let owns = move |s: &H| visible(s).is_some_and(|d| d.id == id);
    let layout = position(host, draft, cx)?;
    let cfg = row::Row {
        phase,
        delivery: host.selection_delivery(draft.capture.source.kind()),
        spellcheck: host.spellcheck(),
        source: &draft.capture.text,
    };
    let mentions = if matches!(state, State::Sending { .. }) {
        None
    } else {
        mention_rows::<H>(p, &draft.field.mention, Rc::new(move |s, event, tx| { if owns(s) { field(s, event, tx); } }))
    };
    let submit = Rc::new(move |s: &mut H, input, tx: &mut Tx| { if owns(s) { act(s, input, tx); } });
    let wire = |el: El, listed: bool| {
        el.on_edit(move |s: &mut H| if owns(s) { edit(s) } else { &mut s.quotes_mut().spare })
            .on_input_change(move |s: &mut H, tx: &mut Tx| { if owns(s) { change(s, tx); } })
            .on_input_key(move |s: &mut H, ev, tx| {
                if !owns(s) { return false; }
                let input = key_of(ev, tx);
                // packages/ui/src/data-display/line-comment/machine.ts assumes listed results are visible.
                if !listed && input != FieldKey::Other && visible(s).is_some_and(|d| !d.field.mention.items().is_empty()) {
                    field(s, FieldEvent::Synced { token: None, now: tx.clock() }, tx);
                }
                key(s, input, tx)
            })
    };
    let size = cx.layout_size(row::KEY);
    Some(row::selection_row(p, layout, cfg, submit, wire, mentions, draft.capture.source.is_review())
        .on_any_press(move |s: &mut H, _, at, tx| {
            if outside(size, at) && owns(s) { dismiss(s, tx); }
        }))
}
