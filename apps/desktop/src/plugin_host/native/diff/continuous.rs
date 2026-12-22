//! Route the local Continuous reading mode through the same virtual viewport at either width.
//! The default wide preview and narrow accordion follow packages/gui-plugins/src/review/panel.tsx.
use std::hash::{DefaultHasher, Hash, Hasher};

use crate::{
    App,
    review::{Excerpt, REVIEW, Reading, SessionReview},
};
use rune_kit::diff::Side;
use rune_psychoscript::{Data, NodeArgs, Prop};
use serde::Deserialize;
use super::gaps::Owner;

pub(in crate::plugin_host::native) fn mount(
    view: rune::El, sr: Option<&SessionReview>, owner: Owner<&str>,
) -> rune::El {
    let Some(sr) = sr else { return view };
    let view = sr.mark_review_view(view);
    let owner = owner.owned();
    view.on_mount(move |app: &mut App, tx: &mut rune::Tx| {
        let sr = match &owner {
            Owner::Session(sid) => app.kernel.slots.untracked(&REVIEW).sessions.get(&**sid),
            Owner::Custom(id) => app.kernel.slots.untracked(&super::super::custom_diff::CUSTOM_DIFFS)
                .entries.get(id).map(|e| e.review.as_ref()),
        };
        if let Some(sr) = sr {
            let key = match &owner {
                Owner::Session(sid) => format!("review-diff-{sid}"),
                Owner::Custom(id) => format!("custom-diff-{id}"),
            };
            sr.resume_review_view(&key, tx);
        }
        if let Owner::Session(sid) = &owner
            && app.active_session_id() == Some(&**sid)
        {
            crate::review::advance_file_text(app);
        }
        tx.live_only();
    })
}

#[derive(Deserialize, Hash)]
#[serde(rename_all = "camelCase")]
struct Range {
    path: String,
    side: Option<crate::line_comments::review::Side>,
    start_line: Option<u32>,
    end_line: Option<u32>,
    first_line: Option<u32>,
    total_lines: Option<u32>,
    text: Option<String>,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    pending: bool,
}

impl Range {
    fn bytes(&self) -> usize {
        self.path.len() + self.text.as_ref().map_or(0, String::len)
    }

    fn excerpt(self, app: &App, sid: Option<&str>) -> Excerpt {
        let side = match self.side {
            Some(crate::line_comments::review::Side::Old) => Side::Old,
            _ => Side::New,
        };
        let anchor = self.start_line.zip(self.end_line).filter(|(a, b)| *a > 0 && a <= b).map(|(a, b)| (side, a, b));
        let input = self.text.zip(self.first_line.zip(self.total_lines));
        let window = match (input, anchor) {
            (Some((text, (first, total))), _) if first > 0 && first <= total => Some((first, text)),
            (_, Some((s, a, b))) if self.draft => {
                match sid.map(|id| crate::review::context::display_anchor(app, id, &self.path, s, a, b, None, 3, None)) {
                    Some(crate::review::context::Status::Ready(w)) => Some((w.first, w.text.clone())),
                    _ => None,
                }
            }
            _ => None,
        };
        Excerpt { path: self.path, window, anchor }
    }
}

// Published comparisons supply their own context and never read a local session.
pub(in crate::plugin_host::native) fn reading(
    app: &App, a: &NodeArgs, sr: &SessionReview, owner: Owner<&str>, stamp: u64,
) -> Result<Option<Reading>, String> {
    let sid = match owner { Owner::Session(sid) => Some(sid), Owner::Custom(_) => None };
    let event = if a.flag("continuous") {
        let filtered = a.flag("commentsOnly");
        let expanded = a.flag("expand");
        let only = a.string("file").map(str::to_owned);
        let mut ranges: Vec<Range> = a
            .data("reviewRanges")
            .filter(|data| !matches!(data,Data::Map(fields) if fields.is_empty()))
            .map(|v| v.decode())
            .transpose()
            .map_err(|e| format!("Invalid review ranges: {e}"))?
            .unwrap_or_default();
        let mut order: Vec<String> = a
            .data("reviewOrder")
            .filter(|data| !matches!(data,Data::Map(fields) if fields.is_empty()))
            .map(|v| v.decode())
            .transpose()
            .map_err(|e| format!("Invalid review order: {e}"))?
            .unwrap_or_default();
        const MAX_PATH_BYTES: usize = 2 * 1024 * 1024;
        const MAX_RANGES: usize = 4096;
        const MAX_RANGE_BYTES: usize = 8 * 1024 * 1024;
        if order.len() > 8192 || ranges.len() > MAX_RANGES
            || order.iter().map(String::len).sum::<usize>() > MAX_PATH_BYTES
            || ranges.iter().map(Range::bytes).sum::<usize>() > MAX_RANGE_BYTES
        {
            let Some(file) = only.as_ref().filter(|f| f.len() <= MAX_PATH_BYTES && order.contains(f)) else {
                return Err("Review exceeds the continuous document budget".into());
            };
            // Single file can still show the active file. Annotations without
            // room for source windows remain readable under the file header.
            order = vec![file.clone()];
            let mut remaining = MAX_RANGE_BYTES;
            ranges.retain(|r| {
                if r.path != *file || r.bytes() > remaining { return false; }
                remaining -= r.bytes();
                true
            });
            ranges.truncate(MAX_RANGES);
        }
        let mut h = DefaultHasher::new();
        (sr.document_generation(), sr.diffs.files_ptr(), filtered, expanded, &order, &ranges)
            .hash(&mut h);
        let ranges: Vec<_> = ranges.into_iter().map(|r| r.excerpt(app, sid)).collect();
        for r in &ranges {
            r.window.hash(&mut h);
        }
        let key = h.finish();
        let doc = sr.display();
        let unchanged = sr.git.matches(key) && doc.mode() == sr.diffs.mode() && doc.wrap() == sr.diffs.wrap()
            && doc.only() == only.as_deref().and_then(|path| doc.file_index(path));
        let drafts = sid.and_then(|id| app.kernel.slots.get(&crate::line_comments::LINE_COMMENTS).session(&app.comment_server_for_session(id), id));
        let mut layout = DefaultHasher::new();
        stamp.hash(&mut layout);
        if let Some(session) = drafts {
            for c in session.list() {
                (&c.id, &c.file, c.selection, &c.comment).hash(&mut layout);
            }
        }
        let stamp = layout.finish();
        if unchanged && sr.git.annotation_stamp() == Some(stamp) {
            return Ok(None);
        }
        let scope = match owner {
            Owner::Session(sid) => format!("review-diff-{sid}"),
            Owner::Custom(id) => format!("custom-diff-{id}"),
        };
        let anchor = sr.reading_position(scope).and_then(|mut position| {
            // A stable annotation layout keeps the card at the same offset inside
            // its virtual row. Restore that row even before its children mount.
            if sr.git.annotation_stamp() == Some(stamp) {
                return Some(position);
            }
            if let Some(Prop::Data(Data::List(notes))) = a.get("annotations") {
                for note in notes {
                    if note.get("path").as_str() == Some(position.path())
                        && let Some(id) = note.get("id").as_str()
                        && position.keep_card(id)
                    {
                        return Some(position);
                    }
                }
            }
            if let Some(session) = drafts {
                for c in session.list() {
                    if c.file == position.path() && position.keep_card(&c.id) {
                        return Some(position);
                    }
                }
            }
            (!unchanged).then_some(position)
        });
        if unchanged {
            return Ok(Some(Reading::Annotations { key, stamp, anchor }));
        }
        Reading::Continuous { key, stamp, filtered, expanded, order, ranges, only, anchor }
    } else {
        if !sr.git.continuous() {
            return Ok(None);
        }
        Reading::Single
    };
    Ok(Some(event))
}

// packages/desktop/plugins/review/panel.js sends file clicks through Focus without
// a line. Scroll the displayed document, which can include comment-only files.
pub(super) fn focus(sr: &mut SessionReview, path: &str, tx: &mut rune::Tx) -> bool {
    sr.git.continuous() && sr.navigate(path, None, tx)
}

pub(super) fn sync(app: &App, a: &NodeArgs, sid: &str, stamp: u64) -> Result<(), String> {
    let Some(sr) = app.kernel.slots.get(&REVIEW).sessions.get(sid) else { return Ok(()) };
    let event = reading(app, a, sr, Owner::Session(sid), stamp)?;
    if event.is_none() && !sr.has_restore_offset() { return Ok(()) }
    let id = sid.to_owned();
    let generation = sr.document_generation();
    app.later(Box::new(move |s, tx| {
        super::with_review_mut(s, &id, |sr| {
            if sr.document_generation() == generation {
                if let Some(event) = event {
                    sr.set_reading(event, tx);
                }
                if let Some(y) = sr.take_restore_offset() {
                    tx.scroll_to_instant(format!("review-diff-{id}/scroll-scroll-area/scroll"), 0., y);
                }
            }
        });
        crate::review::advance_file_text(s);
    }));
    Ok(())
}

pub(in crate::plugin_host::native) fn visible(app: &mut App, sid: &str, file: usize) {
    let Some(sr) = app.kernel.slots.untracked(&REVIEW).sessions.get(sid) else { return };
    if !sr.git.continuous() {
        return;
    }
    let Some(path) = sr.display().files().get(file).map(|f| f.path()) else { return };
    if sr.active_path.as_deref() == Some(path) {
        return;
    }
    let path = path.to_owned();
    super::with_review_mut(app, sid, |sr| {
        sr.tree.select(&path);
        sr.active_path = Some(path);
    });
}
