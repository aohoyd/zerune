//! Turn verified excerpts into context lines in Rune Kit hunks. Never alter the canonical
//! patch used for Git counts, fingerprints or attachment revalidation.
use super::{Excerpt, Filter, folds::{Fold, Patch}};
use opencode_code_view::DiffDocState;
use rune_kit::diff::{FileDiff, Hunk, LineRef, Side, SplitRow, parse};
use std::collections::{BTreeMap, HashMap};

pub(super) fn document(
    source: &DiffDocState,
    order: Vec<String>,
    ranges: Vec<Excerpt>,
    filtered: bool,
    expanded: bool,
) -> (DiffDocState, Filter) {
    let mut folds = Vec::new();
    let mut doc = DiffDocState::default();
    let mut groups = HashMap::<_, Vec<Excerpt>>::new();
    for range in ranges {
        groups.entry(range.path.clone()).or_default().push(range);
    }
    // A card inside an existing hunk changes the layout, not the patch. Copying
    // every file for that card can push both documents over the suspension limit.
    let shared = !filtered && order.iter().map(String::as_str).eq(source.files().iter().map(FileDiff::path))
        && groups.iter().all(|(path, notes)| {
            source.file_index(path).is_some_and(|i| {
                let file = &source.files()[i];
                notes.iter().all(|note| {
                    let (Some((side, _, _)), Some((first, text))) = (note.anchor, &note.window) else { return true };
                    let last = u64::from(*first) + text.split('\n').count() as u64;
                    file.hunks.iter().any(|h| h.first(side) <= *first && h.end_u64(side) >= last)
                })
            })
        });
    if shared {
        doc.set_shared_files(source.shared_files());
    } else {
        let mut by_path: HashMap<_, _> = source.files().iter().enumerate().map(|(i, f)| (f.path(), i)).collect();
        let mut files = Vec::new();
        for path in order {
            let notes = groups.remove(&path).unwrap_or_default();
            if filtered && notes.is_empty() {
                continue;
            }
            let mut file = match by_path.remove(path.as_str()) {
                Some(index) => source.files()[index].clone(),
                None if !notes.is_empty() => FileDiff::from_texts(path, "", "").into_patch_only(),
                None => continue,
            };
            if !notes.is_empty() {
                let mut extra = context(&file, &notes).into_iter().peekable();
                if filtered && !expanded {
                    let mut patches = Vec::new();
                    let windows = [Side::Old, Side::New].map(|side| comment_windows(&notes, side));
                    for (source, hunk) in std::mem::take(&mut file.hunks).into_iter().enumerate() {
                        while let Some(h) = extra.next_if(|h| position(h) < position(&hunk)) {
                            file.hunks.push(h);
                        }
                        excerpts(hunk, &windows, &mut file.hunks, source, &mut patches);
                    }
                    file.hunks.extend(extra);
                    Fold::group(files.len(), &mut file.hunks, patches, &mut folds);
                } else if extra.peek().is_some() {
                    file.hunks.extend(extra);
                    file.hunks.sort_by_key(position);
                }
            }
            files.push(file);
        }
        doc.set_files(files);
    }
    doc.show_only(None);
    // Reuse attached source text across reading modes. Attachment is subject to the
    // renderer’s existing full-text budget and syntax reclamation.
    let attached: HashMap<_, _> = source
        .files()
        .iter()
        .enumerate()
        .filter_map(|(i, f)| Some((f.path(), source.state.attached_text(i)?)))
        .collect();
    if !attached.is_empty() {
        for i in 0..doc.files().len() {
            if let Some(text) = attached.get(doc.files()[i].path()) {
                doc.attach_review_text(i, (*text).clone());
            }
        }
    }
    let filter = if filtered { Filter::Comments(folds.into_boxed_slice()) } else { Filter::All };
    (doc, filter)
}

fn position(h: &Hunk) -> (u32, u32) {
    (h.first(Side::New), h.first(Side::Old))
}

fn contains(hunk: &Hunk, at: LineRef) -> bool {
    hunk.first(at.side) <= at.line && u64::from(at.line) < hunk.end_u64(at.side)
}

impl crate::SessionReview {
    /// Expanded context and comment windows outside the patch have no source hunk.
    pub fn source_hunk(&self, path: &str, at: LineRef) -> Option<(usize, usize)> {
        let source = self.diffs.files().iter().position(|f| f.path() == path)?;
        let file = &self.diffs.files()[source];
        let index = file.hunks.partition_point(|h| h.end_u64(at.side) <= u64::from(at.line));
        let hunk = file.hunks.get(index)?;
        (!hunk.lines.is_empty() && contains(hunk, at)).then_some((source, index))
    }

    /// Find the first mounted fragment, skipping empty placeholders in comments-only mode.
    pub fn projected_hunk(&self, file: usize, source_file: usize, index: usize) -> Option<(usize, LineRef)> {
        let original = self.diffs.files().get(source_file)?;
        let source = original.hunks.get(index)?;
        let doc = self.display();
        let displayed = doc.files().get(file)?;
        if original.path() != displayed.path() || doc.collapsed(file)
            || doc.only().is_some_and(|only| only != file)
        {
            return None;
        }
        let start = displayed.hunks.partition_point(|h| position(h) < position(source));
        // A leading fold can park every empty slot at the first visible line.
        // Never walk those slots again for each earlier hidden source hunk.
        let end = (source.end_u64(Side::New), source.end_u64(Side::Old));
        let line = displayed.hunks[start..].iter()
            .take_while(|h| (h.first_u64(Side::New), h.first_u64(Side::Old)) < end)
            .find_map(|h| h.lines.first())?;
        let at = line.new.map(|n| LineRef::new(Side::New, n))
            .or_else(|| line.old.map(|n| LineRef::new(Side::Old, n)))?;
        if !contains(source, at) { return None; }
        Some((doc.row_of_line(file, at.side, at.line)?, at))
    }
}

fn context(file: &FileDiff, notes: &[Excerpt]) -> Vec<Hunk> {
    let mut extra = BTreeMap::new();
    for note in notes {
        let (Some((side, _, _)), Some((first, text))) = (note.anchor, &note.window) else { continue };
        for (i, line) in text.split('\n').enumerate() {
            let Some(number) = first.checked_add(i as u32) else { break };
            if let Some((old, new)) = unchanged(&file.hunks, side, number) {
                extra.entry((old, new)).or_insert(line);
            }
        }
    }
    // Hunk and Line are non-exhaustive. Feed the verified context through Rune's
    // normal patch parser so split and unified rows share its numbering and pairing.
    if extra.is_empty() {
        return Vec::new();
    }
    use std::fmt::Write as _;
    let mut patch = String::from("--- a/context\n+++ b/context\n");
    let mut lines = extra.into_iter().peekable();
    while let Some(((old, new), text)) = lines.next() {
        let mut block = vec![text];
        while let Some(&((a, b), text)) = lines.peek() {
            if a - old != block.len() as u32 || b.checked_sub(new) != Some(block.len() as u32) {
                break;
            }
            block.push(text);
            lines.next();
        }
        let count = block.len();
        let _ = writeln!(patch, "@@ -{old},{count} +{new},{count} @@");
        for text in block {
            let _ = writeln!(patch, " {text}");
        }
    }
    parse(&patch).into_iter().flat_map(|part| part.hunks).collect()
}

fn unchanged(hunks: &[Hunk], side: Side, number: u32) -> Option<(u32, u32)> {
    let mut offset = 0i64;
    for h in hunks {
        if number < h.first(side) {
            break;
        }
        let count = if side == Side::Old { h.old_count } else { h.new_count };
        if number < h.first(side).saturating_add(count) {
            return None;
        }
        offset += i64::from(h.new_count) - i64::from(h.old_count);
    }
    let n = i64::from(number);
    let (a, b) = if side == Side::Old { (n, n + offset) } else { (n - offset, n) };
    (a > 0 && b > 0).then_some((u32::try_from(a).ok()?, u32::try_from(b).ok()?))
}

// Use the same physical lines as context::window, including when a window crosses
// a hunk boundary. Patch-only anchors have no source window to measure.
fn comment_windows(notes: &[Excerpt], side: Side) -> Vec<(u32, u32)> {
    let mut spans = Vec::new();
    for note in notes {
        let Some((at, start, end)) = note.anchor else {
            continue;
        };
        if at != side {
            continue;
        }
        let span = match &note.window {
            Some((first, text)) => (
                *first,
                first.saturating_add(text.matches('\n').count() as u32),
            ),
            None => (start.saturating_sub(3), end.saturating_add(3)),
        };
        spans.push(span);
    }
    spans.sort_unstable();
    // Prefix maxima let a single lookup cover nested and overlapping windows.
    let mut last = 0;
    for (_, end) in &mut spans {
        last = last.max(*end);
        *end = last;
    }
    spans
}

// Rune indexes lines by offset from the hunk start on each side. Split at every
// visible boundary and keep empty spans for omitted changes so expansion cannot
// mistake them for unchanged source. Keep replacement pairs together in split view.
fn excerpts(
    mut hunk: Hunk,
    windows: &[Vec<(u32, u32)>; 2],
    out: &mut Vec<Hunk>,
    source: usize,
    patches: &mut Vec<Patch>,
) {
    let contains = |side: Side, number: u32| {
        let spans = &windows[side as usize];
        let i = spans.partition_point(|&(start, _)| start <= number);
        i > 0 && spans[i - 1].1 >= number
    };
    let lines = std::mem::take(&mut hunk.lines);
    hunk.section.clear();
    let empty = hunk.clone();
    hunk.lines = lines;
    let mut rows = hunk.split_rows().map(|row| {
        let (left, right) = match row {
            SplitRow::Line(i) => (i, i),
            SplitRow::Pair { del, add } => (del, add),
        };
        let visible = hunk.lines[left].old.is_some_and(|n| contains(Side::Old, n))
            || hunk.lines[right].new.is_some_and(|n| contains(Side::New, n));
        (visible, row)
    }).peekable();
    let mut cursor = [hunk.first(Side::Old), hunk.first(Side::New)];
    let mut start = 0;
    while let Some(&(visible, _)) = rows.peek() {
        let run = std::iter::from_fn(|| rows.next_if(|r| r.0 == visible).map(|r| r.1));
        let mut count = 0;
        let mut pairs = 0;
        let run = run.inspect(|row| {
            count += 1;
            pairs += usize::from(matches!(row, SplitRow::Pair { .. }));
        });
        out.push(section(&hunk, &empty, &mut cursor, run, visible));
        if !visible {
            patches.push(Patch { source, start, count, pairs });
        }
        start += count;
    }
}

pub(super) fn section(
    hunk: &Hunk,
    empty: &Hunk,
    cursor: &mut [u32; 2],
    rows: impl IntoIterator<Item = SplitRow>,
    visible: bool,
) -> Hunk {
    let mut part = empty.clone();
    part.old_count = 0;
    part.new_count = 0;
    let mut indices = Vec::new();
    for row in rows {
        let (i, pair) = match row {
            SplitRow::Line(i) => (i, None),
            SplitRow::Pair { del, add } => (del, Some(add)),
        };
        part.old_count += u32::from(hunk.lines[i].old.is_some());
        part.new_count += u32::from(hunk.lines[pair.unwrap_or(i)].new.is_some());
        if visible {
            indices.push(i);
            indices.extend(pair);
        }
    }
    part.old_start = cursor[0].saturating_sub(u32::from(part.old_count == 0));
    part.new_start = cursor[1].saturating_sub(u32::from(part.new_count == 0));
    cursor[0] = cursor[0].saturating_add(part.old_count);
    cursor[1] = cursor[1].saturating_add(part.new_count);
    indices.sort_unstable();
    part.lines = indices.iter().map(|&i| {
        let mut line = hunk.lines[i].clone();
        line.pair = line.pair.and_then(|p| indices.binary_search(&p).ok());
        line
    }).collect();
    part
}
