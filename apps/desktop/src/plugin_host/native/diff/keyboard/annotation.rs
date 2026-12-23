//! Keep an explicit selection separate from the surrounding Review context.
use super::{
    LineRange, Owner, SessionReview, Side, comment_anchor, companion, current, diff_range,
};
use crate::{
    App,
    line_comments::local,
    quote::{
        QuoteHost,
        comment::{Anchor, Bounds},
    },
};
use opencode_feature_annotations::selection_composer::{
    self as composer, Capture, ReviewContext, Source,
};
use opencode_ui::compact_comment::selection::Action;
use rune::Tx;

type Target = (String, LineRange, Option<usize>);

fn hunk(sr: &SessionReview, (source, hunk): (usize, usize)) -> Option<Target> {
    let doc = sr.display();
    let f = sr.diffs.files().get(source)?;
    let file = doc.file_index(f.path())?;
    sr.projected_hunk(file, source, hunk)?;
    let lines = &f.hunks.get(hunk)?.lines;
    // A provider comment has one anchor side. Use the complete hunk on
    // that side, falling back to the deletion side for removed files.
    let bounds = |side| {
        let (start, end) = companion::bounds(lines, side)?;
        Some(LineRange {
            start,
            end,
            side: Some(side),
            end_side: None,
        })
    };
    let r = bounds(sr.preferred_cursor_side())
        .or_else(|| bounds(Side::New))
        .or_else(|| bounds(Side::Old))?;
    Some((f.path().to_owned(), r, Some(hunk)))
}

pub(super) fn context_hunk(sr: &SessionReview) -> Option<Target> {
    let path = current(sr)?;
    let source = sr.selected_source_hunk().or_else(|| {
        let doc = sr.display();
        let c = doc.cursor()?;
        if doc.files().get(c.file)?.path() != path {
            return None;
        }
        sr.source_hunk(path, c.at)
    })?;
    hunk(sr, source)
}

pub(super) fn target(sr: &SessionReview, attach: bool) -> Option<Target> {
    let doc = sr.display();
    if attach
        && sr.selected_comment().is_none()
        && let Some(source) = sr.selected_source_hunk()
    {
        return hunk(sr, source);
    }
    if attach && let Some((side, start, end)) = sr.selected_range() {
        return Some((
            sr.selected_path()?.into(),
            LineRange {
                start,
                end,
                side: Some(side),
                end_side: None,
            },
            None,
        ));
    }
    let (file, range) = if sr.selected_comment().is_some() {
        let c = comment_anchor(sr)?;
        (c.file, LineRange::line(c.at.line, Some(c.at.side)))
    } else if let Some(r) = doc.selection() {
        (r.file, diff_range(r))
    } else {
        let cursor = doc.cursor()?;
        (
            cursor.file,
            LineRange::line(cursor.at.line, Some(cursor.at.side)),
        )
    };
    if doc.only().is_some_and(|f| f != file)
        || doc.collapsed(file)
        || sr
            .selected_path()
            .is_some_and(|p| doc.files().get(file).is_none_or(|f| f.path() != p))
    {
        return None;
    }
    Some((doc.files().get(file)?.path().into(), range, None))
}

pub(super) fn file(app: &mut App, sid: &str, owner: Owner<&str>, tx: &mut Tx) {
    let Owner::Session(_) = owner else { return };
    let Some(sr) = super::super::session_review(app, sid) else {
        return;
    };
    let Some(path) = current(sr) else { return };
    open_file(app, sid, path.to_owned(), tx);
}

pub(super) fn open_file(app: &mut App, sid: &str, path: String, tx: &mut Tx) {
    if !crate::plugin_host::services::comments::reviews::local::valid_path(&path) {
        return;
    }
    let Some(sr) = super::super::session_review(app, sid) else {
        return;
    };
    let doc = sr.display();
    let (viewer, key) = match doc
        .file_index(&path)
        .filter(|&f| doc.only().is_none_or(|only| only == f))
    {
        Some(file) => (format!("review-diff-{sid}"), format!("df{file}")),
        None => ("review-body".to_owned(), format!("rt:{path}")),
    };
    open(
        app,
        sid,
        ReviewContext::File(path.clone()),
        path,
        viewer,
        key,
        tx,
    );
}

pub(super) fn follow_up(app: &mut App, sid: &str, owner: Owner<&str>, tx: &mut Tx) {
    if let Owner::Session(_) = owner
        && let Some(id) =
            super::super::session_review(app, sid).and_then(|sr| sr.selected_comment())
        && let Some((body, key)) = local::follow_up_target(app, sid, id)
    {
        let target = ReviewContext::FollowUp(id.to_owned());
        let text = body.to_owned();
        open(
            app,
            sid,
            target,
            text,
            format!("review-diff-{sid}"),
            key,
            tx,
        );
        return;
    }
    // Hosted discussions have their own permissions and reply workflow.
    super::send(app, sid, owner, super::ReviewReply, None, tx);
}

fn open(
    app: &mut App,
    sid: &str,
    context: ReviewContext,
    text: String,
    viewer: String,
    key: String,
    tx: &mut Tx,
) {
    if composer::visible(app).is_some() {
        opencode_feature_annotations::line_comments::selection::edit_review(app, sid, tx);
        return;
    }
    let Some(server) = app.selection_server().cloned() else {
        return;
    };
    let capture = Capture {
        owner: composer::Owner {
            server,
            session: sid.into(),
        },
        source: Source::Review(context),
        text,
        marks: Vec::new(),
        anchor: Some(Anchor {
            bounds: Bounds::Element(viewer),
            path: key,
            rects: Vec::new(),
            short: false,
            backward: false,
        }),
    };
    super::clear_offer(app, sid, tx);
    composer::activate(app, capture, false, Action::Edit, tx);
}
