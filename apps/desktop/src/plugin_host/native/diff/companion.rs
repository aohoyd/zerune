//! Compact references into the displayed patch. Pointer motion never copies source text.
//! The complete snapshot is frozen by the draft owner only at send/queue time.
use crate::{
    App, code_view::notes::LineRange, plugin_host::services::comments::reviews::local,
    review::SessionReview,
};
use rune_kit::diff::{FileDiff, Line, LineKind, Side};
use serde::{Deserialize, Serialize};
use sha1::{Digest, Sha1};

mod physical;
pub(crate) mod reveal;
pub(crate) use physical::READING;
pub(crate) static SELECTION: opencode_kernel::Slot<Selection> = opencode_kernel::Slot::new();
#[derive(Default)]
pub(crate) struct Selection {
    pub version: u64,
    current: Option<Descriptor>,
}
fn notify(app: &mut App, selection: Option<Descriptor>) {
    let store = app.kernel.slots.get_mut(&SELECTION);
    if store.current != selection {
        store.current = selection;
        store.version = store.version.wrapping_add(1);
    }
}
pub(in crate::plugin_host::native) fn clear(app: &mut App) {
    notify(app, None)
}
pub(crate) fn current<'a>(app: &'a App, sid: &str) -> Option<&'a Descriptor> {
    let d = app.kernel.slots.get(&SELECTION).current.as_ref()?;
    (app.active_session_id() == Some(sid)
        && local::owner(app, sid).is_some_and(|o| local::reference(&o) == d.owner)
        && session(app, sid).is_some_and(|sr| {
            sr.mode.name() == d.source
                && selected_base(sr) == d.base
                && sr.git.comparison_revision == d.revision
        }))
    .then_some(d)
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Descriptor {
    owner: String,
    source: String,
    base: Option<String>,
    revision: Option<String>,
    generation: u64,
    #[serde(default)]
    instance: String,
    pub path: String,
    #[serde(flatten)]
    target: SelectionTarget,
    old: Option<(u32, u32)>,
    new: Option<(u32, u32)>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
enum SelectionTarget {
    Physical { physical: physical::SourceRange },
    Patch(PatchRange),
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PatchRange {
    hunk: usize,
    first: usize,
    last: usize,
    fingerprint: String,
    window_hash: String,
    whole_hunk: bool,
}

impl Descriptor {
    pub fn label(&self) -> String {
        match self.new.or(self.old) {
            Some((a, b)) if a == b => format!("{}:{a}", self.path),
            Some((a, b)) => format!("{}:{a}–{b}", self.path),
            None => self.path.clone(),
        }
    }
}

fn session<'a>(app: &'a App, sid: &str) -> Option<&'a SessionReview> {
    app.kernel
        .slots
        .get(&crate::review::REVIEW)
        .sessions
        .get(sid)
}

// A rolling prefilter makes moved-range lookup linear. SHA-1 verifies candidate windows.
const MULT: u64 = 16777619;
fn line_tag(line: &Line) -> u64 {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut h = DefaultHasher::new();
    (line.kind, &line.text, line.no_newline).hash(&mut h);
    h.finish()
}
fn rolling(lines: &[Line]) -> u64 {
    lines.iter().fold(0u64, |acc, line| {
        acc.wrapping_mul(MULT).wrapping_add(line_tag(line))
    })
}
fn instance() -> &'static str {
    static INSTANCE: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    INSTANCE.get_or_init(opencode_kit::client::message_id)
}
fn fingerprint(lines: &[Line]) -> String {
    let mut hash = Sha1::new();
    for l in lines {
        hash.update([prefix(l) as u8, u8::from(l.no_newline)]);
        hash.update(l.text.len().to_le_bytes());
        hash.update(l.text.as_bytes());
    }
    format!("{:x}", hash.finalize())
}
pub(super) fn prefix(line: &Line) -> char {
    match line.kind {
        LineKind::Added => '+',
        LineKind::Removed => '-',
        LineKind::Context => ' ',
    }
}
pub(super) fn bounds(lines: &[Line], side: Side) -> Option<(u32, u32)> {
    let mut numbers = lines.iter().filter_map(|l| l.number(side));
    let first = numbers.next()?;
    Some((first, numbers.next_back().unwrap_or(first)))
}
fn describe(
    app: &App,
    sid: &str,
    path: &str,
    index: usize,
    first: usize,
    last: usize,
) -> Option<Descriptor> {
    let sr = session(app, sid)?;
    let f = &sr.diffs.files()[sr.diffs.file_index(path)?];
    let lines = f.hunks.get(index)?.lines.get(first..=last)?;
    let owner = local::reference(&local::owner(app, sid)?);
    Some(Descriptor {
        owner,
        source: sr.mode.name().into(),
        base: selected_base(sr),
        revision: sr.git.comparison_revision.clone(),
        generation: sr.document_generation(),
        instance: instance().to_owned(),
        path: path.into(),
        target: SelectionTarget::Patch(PatchRange {
            hunk: index,
            first,
            last,
            fingerprint: fingerprint(lines),
            window_hash: rolling(lines).to_string(),
            whole_hunk: first == 0 && last + 1 == f.hunks[index].lines.len(),
        }),
        old: bounds(lines, Side::Old),
        new: bounds(lines, Side::New),
    })
}
fn selected_base(sr: &SessionReview) -> Option<String> {
    (sr.mode == crate::review::ChangeMode::Branch)
        .then(|| sr.git.branch_base.clone())
        .flatten()
}
/// Same-side coordinates currently selected in the document (the legacy Comments reader).
pub(crate) fn selected_lines<'a>(
    app: &'a App,
    sid: &str,
    path: &str,
) -> Option<(&'a SessionReview, &'a FileDiff, Side, u32, u32)> {
    let sr = session(app, sid).filter(|_| app.active_session_id() == Some(sid))?;
    let range = sr
        .display()
        .selection()
        .filter(|r| r.start.side == r.end.side)?;
    let file = sr.display().files().get(range.file)
        .filter(|f| f.path() == path)?;
    Some((
        sr,
        file,
        range.start.side,
        range.start.line.min(range.end.line),
        range.start.line.max(range.end.line),
    ))
}

fn hunk_selection(app: &App, sid: &str, path: &str, index: usize) -> Option<Descriptor> {
    let sr = session(app, sid)?;
    let h = sr
        .diffs
        .files()
        .get(sr.diffs.file_index(path)?)?
        .hunks
        .get(index)?;
    describe(app, sid, path, index, 0, h.lines.len().checked_sub(1)?)
}
pub(super) fn range_selection(
    app: &App,
    sid: &str,
    path: &str,
    r: LineRange,
) -> Option<Descriptor> {
    let sr = session(app, sid)?;
    let f = sr.diffs.files().iter().find(|f| f.path() == path);
    let a = r.side.unwrap_or(Side::New);
    let b = r.end_side.unwrap_or(a);
    for (index, h) in f.into_iter().flat_map(|f| &f.hunks).enumerate() {
        if let (Some(first), Some(last)) = (
            h.lines.iter().position(|l| l.number(a) == Some(r.start)),
            h.lines.iter().position(|l| l.number(b) == Some(r.end)),
        ) {
            return describe(app, sid, path, index, first.min(last), first.max(last));
        }
    }
    if a != b {
        return None;
    }
    physical::describe(app, sid, path, a, r.start.min(r.end), r.start.max(r.end))
}
pub(in crate::plugin_host::native) fn gesture(
    app: &mut App,
    sid: &str,
    path: &str,
    r: LineRange,
) {
    if app.active_session_id() == Some(sid) {
        notify(app, range_selection(app, sid, path, r));
    }
}

pub(super) fn attach_range(app: &mut App, sid: &str, path: &str, r: LineRange, tx: &mut rune::Tx) {
    attach(app, sid, range_selection(app, sid, path, r), tx);
}

fn attach(app: &mut App, sid: &str, selection: Option<Descriptor>, tx: &mut rune::Tx) {
    if let Some(d) = selection {
        notify(app, Some(d.clone()));
        crate::session::composer::review_attachment::selected(app, sid, Some(d), tx);
    }
}
pub(in crate::plugin_host::native) fn attach_hunk(
    app: &mut App,
    sid: &str,
    path: &str,
    index: usize,
    tx: &mut rune::Tx,
) {
    if app.active_session_id() != Some(sid) {
        return;
    }
    let d = hunk_selection(app, sid, path, index);
    attach(app, sid, d, tx);
}

struct Resolved<'a> {
    hunk: usize,
    first: usize,
    lines: &'a [Line],
    generation: u64,
}

fn resolve<'a>(app: &'a App, sid: &str, d: &Descriptor) -> Result<Resolved<'a>, String> {
    let stale = || {
        "The selected change has moved or changed. Reselect it or remove the attachment."
            .to_string()
    };
    let sr = session(app, sid).ok_or_else(stale)?;
    if local::owner(app, sid).is_none_or(|o| local::reference(&o) != d.owner)
        || d.source != sr.mode.name()
        || d.base != selected_base(sr)
        || d.revision != sr.git.comparison_revision
    {
        return Err(stale());
    }
    let SelectionTarget::Patch(patch) = &d.target else {
        return Err(stale());
    };
    let f = sr
        .diffs
        .file_index(&d.path)
        .and_then(|i| sr.diffs.files().get(i))
        .ok_or_else(stale)?;
    if d.instance == instance() && d.generation == sr.document_generation() {
        let h = f.hunks.get(patch.hunk).ok_or_else(stale)?;
        let lines = h.lines.get(patch.first..=patch.last).ok_or_else(stale)?;
        return (fingerprint(lines) == patch.fingerprint)
            .then_some(Resolved {
                hunk: patch.hunk,
                first: patch.first,
                lines,
                generation: sr.document_generation(),
            })
            .ok_or_else(stale);
    }
    let count = patch
        .last
        .checked_sub(patch.first)
        .and_then(|n| n.checked_add(1))
        .ok_or_else(stale)?;
    let wanted = patch.window_hash.parse::<u64>().map_err(|_| stale())?;
    let shift = MULT.wrapping_pow(u32::try_from(count - 1).map_err(|_| stale())?);
    let mut bytes = 0usize;
    let mut verified = 0usize;
    let mut found = None;
    for (index, h) in f.hunks.iter().enumerate() {
        if h.lines.len() < count || (patch.whole_hunk && h.lines.len() != count) {
            continue;
        }
        bytes = bytes.saturating_add(h.lines.iter().map(|l| l.text.len() + 1).sum::<usize>());
        if bytes > 8 * 1024 * 1024 {
            return Err(stale());
        }
        let mut hash = rolling(&h.lines[..count]);
        for at in 0..=h.lines.len() - count {
            let window = &h.lines[at..at + count];
            if hash == wanted {
                verified += 1;
                if verified > 8 {
                    return Err(stale());
                }
                if fingerprint(window) == patch.fingerprint {
                    if found.is_some() {
                        return Err(stale());
                    }
                    found = Some(Resolved {
                        hunk: index,
                        first: at,
                        lines: window,
                        generation: sr.document_generation(),
                    });
                }
            }
            if let Some(next) = h.lines.get(at + count) {
                hash = hash
                    .wrapping_sub(line_tag(&h.lines[at]).wrapping_mul(shift))
                    .wrapping_mul(MULT)
                    .wrapping_add(line_tag(next));
            }
        }
    }
    found.ok_or_else(stale)
}

pub(crate) fn capture(app: &App, sid: &str, d: &Descriptor) -> Result<String, String> {
    use std::fmt::Write as _;
    let patch = match &d.target {
        SelectionTarget::Physical { physical } => return physical::capture(app, sid, d, physical),
        SelectionTarget::Patch(patch) => patch,
    };
    let resolved = resolve(app, sid, d)?;
    let lines = resolved.lines;
    let current = Descriptor {
        generation: resolved.generation,
        instance: instance().to_owned(),
        target: SelectionTarget::Patch(PatchRange {
            hunk: resolved.hunk,
            first: resolved.first,
            last: resolved.first + lines.len() - 1,
            ..patch.clone()
        }),
        old: bounds(lines, Side::Old),
        new: bounds(lines, Side::New),
        ..d.clone()
    };
    let d = &current;
    let mut out = format!(
        "Review selection {} ({})\nComparison reference: {}\n",
        d.label(),
        d.source,
        serde_json::to_string(d).map_err(|e| e.to_string())?
    );
    let (a, b) = bounds(lines, Side::Old).unwrap_or_default();
    let (c, e) = bounds(lines, Side::New).unwrap_or_default();
    writeln!(
        out,
        "@@ -{},{} +{},{} @@",
        a,
        if a == 0 { 0 } else { b - a + 1 },
        c,
        if c == 0 { 0 } else { e - c + 1 }
    )
    .unwrap();
    for (i, l) in lines.iter().enumerate() {
        if i >= 512 || out.len() + l.text.len() + 32 > 64 * 1024 {
            out.push_str("[selection truncated]\n");
            break;
        }
        out.push(prefix(l));
        out.push_str(&l.text);
        out.push('\n');
    }
    Ok(out)
}

pub(crate) fn selection_version(app: &App) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::hash::DefaultHasher::new();
    let sid = app.active_session_id();
    let comparison = sid.and_then(|id| app.kernel.slots.get(&crate::review::REVIEW).sessions.get(id))
        .map(|sr| (sr.mode, sr.git.branch_base.as_deref(), sr.git.comparison_revision.as_deref()));
    (crate::servers::runtime::active(app), sid, comparison,
        app.kernel.slots.get(&SELECTION).version).hash(&mut h);
    h.finish()
}
