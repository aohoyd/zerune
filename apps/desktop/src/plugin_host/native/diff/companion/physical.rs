//! An unchanged selection is addressed by comparison side and verified source text.
//! The existing patch descriptor remains the wire format for selections inside hunks.
use super::{Descriptor, SelectionTarget, instance, local, selected_base, session};
use crate::{
    App,
    review::context::{self, Status},
};
use rune_kit::diff::Side;
use serde::{Deserialize, Serialize};

const MAX_LINES: u32 = 512;
const MAX_BYTES: usize = 16 * 1024;
pub(crate) const READING: &str =
    "Verifying the selected source. Try again when Review finishes loading.";

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SourceRange {
    read_revision: u64,
    text: String,
}

pub(super) fn describe(
    app: &App,
    sid: &str,
    path: &str,
    side: Side,
    start: u32,
    end: u32,
) -> Option<Descriptor> {
    if start == 0 || end.checked_sub(start)? >= MAX_LINES {
        return None;
    }
    let sr = session(app, sid)?;
    let i = sr.display().file_index(path)?;
    let mut text = String::new();
    for n in start..=end {
        let line = sr.display().side_line(i, side, n)?;
        if text.len() + line.len() + 1 > MAX_BYTES {
            return None;
        }
        if n > start {
            text.push('\n')
        }
        text.push_str(line);
    }
    let at = Some((start, end));
    Some(Descriptor {
        owner: local::reference(&local::owner(app, sid)?),
        source: sr.mode.name().into(),
        base: selected_base(sr),
        revision: sr.git.comparison_revision.clone(),
        generation: sr.document_generation(),
        instance: instance().into(),
        path: path.into(),
        target: SelectionTarget::Physical {
            physical: SourceRange {
                read_revision: sr.load.loaded_revision()?.1,
                text,
            },
        },
        old: if side == Side::Old { at } else { None },
        new: if side == Side::New { at } else { None },
    })
}

pub(super) fn resolve(
    app: &App,
    sid: &str,
    d: &Descriptor,
    source: &SourceRange,
) -> Result<(Side, u32, u32), String> {
    let stale = "The source selection has changed or is ambiguous. Reselect it in Review.";
    let sr = session(app, sid).ok_or(stale)?;
    if local::owner(app, sid).is_none_or(|o| local::reference(&o) != d.owner)
        || sr.mode.name() != d.source
        || selected_base(sr) != d.base
        || sr.git.comparison_revision != d.revision
    {
        return Err(stale.into());
    }
    let (side, (start, end)) = match (d.old, d.new) {
        (Some(range), None) => (Side::Old, range),
        (None, Some(range)) => (Side::New, range),
        _ => return Err(stale.into()),
    };
    if start == 0
        || end < start
        || end - start >= MAX_LINES
        || source.text.len() > MAX_BYTES
        || source.text.split('\n').count() != (end - start + 1) as usize
    {
        return Err(stale.into());
    }
    let same = d.instance == instance()
        && sr.document_generation() == d.generation
        && sr
            .load
            .loaded_revision()
            .is_some_and(|(_, r)| r == source.read_revision);
    if same
        && let Some(i) = sr.display().file_index(&d.path)
        && (start..=end)
            .zip(source.text.split('\n'))
            .all(|(line, text)| sr.display().side_line(i, side, line) == Some(text))
    {
        return Ok((side, start, end));
    }
    match context::read(
        app,
        sid,
        &d.path,
        side,
        start,
        end,
        if same { None } else { Some(&source.text) },
        0,
    ) {
        Status::Ready(w) if w.text == source.text => Ok((side, w.start, w.end)),
        Status::Pending => Err(READING.into()),
        _ => Err(stale.into()),
    }
}

pub(super) fn capture(
    app: &App,
    sid: &str,
    d: &Descriptor,
    source: &SourceRange,
) -> Result<String, String> {
    let (side, a, b) = resolve(app, sid, d, source)?;
    let sr = session(app, sid).ok_or("Comparison unavailable")?;
    let at = Some((a, b));
    let current = Descriptor {
        generation: sr.document_generation(),
        instance: instance().into(),
        old: if side == Side::Old { at } else { None },
        new: if side == Side::New { at } else { None },
        target: SelectionTarget::Physical {
            physical: SourceRange {
                read_revision: sr.load.loaded_revision().ok_or("Comparison unavailable")?.1,
                text: source.text.clone(),
            },
        },
        ..d.clone()
    };
    let reference = serde_json::to_string(&current).map_err(|e| e.to_string())?;
    let result = format!(
        "Review selection {} ({})\nComparison reference: {}\nUnchanged {} lines {a}–{b}\n{}",
        current.label(),
        current.source,
        reference,
        if side == Side::Old { "old" } else { "new" },
        source.text
    );
    if result.len() > 64 * 1024 {
        return Err("Selection exceeds the review capture budget.".into());
    }
    Ok(result)
}
