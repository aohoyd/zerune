//! Review owns saved comments independently of the prompt attachments.
use super::{LineCommentsHost, Source, State, Surface, current, file_id};
use rune::Cx;

pub enum Submit {
    Attach,
    Saved,
    Unavailable,
}

fn saved(success: bool) -> Submit {
    if success {
        Submit::Saved
    } else {
        Submit::Unavailable
    }
}

// A Review comment belongs to the local review until explicitly collected.
// Save before closing so a stale selection or unavailable store keeps the draft.
pub fn save_review(host: &mut dyn LineCommentsHost) -> Submit {
    use crate::line_comments::Spot;
    let Some(State::Editing(d) | State::Failed { draft: d, .. }) = current(host) else {
        return Submit::Attach;
    };
    let body = d.edit.text.trim();
    if body.is_empty() {
        return Submit::Attach;
    }
    if let Source::Review(context) = &d.capture.source {
        let sid = d.capture.owner.session.clone();
        let body = body.to_owned();
        let context = context.clone();
        return saved(
            host.active_session_id() == Some(&sid)
                && host.save_review_context(&sid, context, &body),
        );
    }
    let Source::File {
        path,
        range,
        surface: Surface::Review,
        lines,
    } = &d.capture.source
    else {
        return Submit::Attach;
    };
    let spot = Spot {
        server: d.capture.owner.server.clone(),
        session: d.capture.owner.session.clone(),
        surface: Surface::Review,
        path: path.clone(),
    };
    let range = *range;
    let body = body.to_owned();
    if !host.spot_on_active_server(&spot)
        || host.active_session_id() != Some(&spot.session)
        || host.selection_lines(&spot, range) != *lines
    {
        return Submit::Unavailable;
    }
    if !d.capture.marks.is_empty()
        && let Some(lines) = lines
    {
        let text = d.capture.text.clone();
        let lines = lines.clone();
        return saved(host.save_selected_comment(&spot, &file_id(), range, &body, &text, &lines));
    }
    let id = format!("lc-{}", opencode_kit::client::message_id());
    saved(host.save_line_comment(&spot, &id, range, &body))
}

/// A line selection has no native text boxes. Read the painted cursor after
/// scrolling and sticky layout, excluding any cards stacked below the code.
pub(crate) fn review_line<H>(
    cx: &Cx<H>,
    viewer: &str,
    row: &str,
    range: crate::Range,
) -> Option<[f32; 4]> {
    let [x, y, w, h] = cx.window_layout_in(viewer, row)?;
    if let Some([left, top, _, height]) = cx.window_layout_in(viewer, "review-cursor")
        && top >= y
        && top < y + h
    {
        return Some([left, top, 0., height]);
    }
    let side = match range.anchor_side() {
        rune_kit::diff::Side::Old => "old",
        rune_kit::diff::Side::New => "new",
    };
    let cell = cx
        .window_layout_in(row, side)
        .or_else(|| cx.window_layout_in(row, "gutter"));
    Some(
        cell.filter(|r| r[0] >= x && r[0] < x + w && r[1] == y)
            .unwrap_or([x, y, w, h.min(opencode_code_view::LINE_H)]),
    )
}
