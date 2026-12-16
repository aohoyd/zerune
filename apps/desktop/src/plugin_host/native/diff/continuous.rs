//! Route the local Continuous reading mode through the same virtual viewport at either width.
//! The default wide preview and narrow accordion follow packages/gui-plugins/src/review/panel.tsx.
use std::hash::{DefaultHasher, Hash, Hasher};

use crate::{
    App,
    review::{Excerpt, REVIEW, Reading},
};
use rune_kit::diff::Side;
use rune_psychoscript::{Data, NodeArgs};
use serde::Deserialize;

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

    fn excerpt(self, app: &App, sid: &str) -> Excerpt {
        let side = match self.side {
            Some(crate::line_comments::review::Side::Old) => Side::Old,
            _ => Side::New,
        };
        let anchor = self.start_line.zip(self.end_line).filter(|(a, b)| *a > 0 && a <= b).map(|(a, b)| (side, a, b));
        let input = self.text.zip(self.first_line.zip(self.total_lines));
        let window = match (input, anchor) {
            (Some((text, (first, total))), _) if first > 0 && first <= total => Some((first, text)),
            (_, Some((s, a, b))) if self.draft => {
                match crate::review::context::read_anchor(app, sid, &self.path, s, a, b, None, 3, None) {
                    crate::review::context::Status::Ready(w) => Some((w.first, w.text.clone())),
                    _ => None,
                }
            }
            _ => None,
        };
        Excerpt { path: self.path, window, anchor }
    }
}

pub(super) fn sync(app: &App, a: &NodeArgs, sid: &str) -> Result<(), String> {
    let Some(sr) = app.kernel.slots.get(&REVIEW).sessions.get(sid) else { return Ok(()) };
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
        if sr.git.matches(key) && doc.mode() == sr.diffs.mode() && doc.wrap() == sr.diffs.wrap()
            && doc.only() == only.as_deref().and_then(|path| doc.file_index(path)) {
            return Ok(());
        }
        Reading::Continuous { key, filtered, expanded, order, ranges, only }
    } else {
        if !sr.git.continuous() {
            return Ok(());
        }
        Reading::Single
    };
    let id = sid.to_owned();
    let generation = sr.document_generation();
    app.later(Box::new(move |s, tx| {
        super::with_review_mut(s, &id, |sr| {
            if sr.document_generation() == generation {
                sr.set_reading(event, tx);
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
