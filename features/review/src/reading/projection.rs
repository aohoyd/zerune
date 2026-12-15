//! Turn verified excerpts into context lines in Rune Kit hunks. Never alter the canonical
//! patch used for Git counts, fingerprints or attachment revalidation.
use super::Excerpt;
use opencode_code_view::DiffDocState;
use rune_kit::diff::{FileDiff, Hunk, Side, parse};
use std::collections::{BTreeMap, HashMap};

pub(super) fn document(
    source: &DiffDocState,
    order: Vec<String>,
    ranges: Vec<Excerpt>,
    filtered: bool,
) -> DiffDocState {
    let mut doc = DiffDocState::default();
    let mut groups = HashMap::<_, Vec<Excerpt>>::new();
    for range in ranges {
        groups.entry(range.path.clone()).or_default().push(range);
    }
    if !filtered && groups.is_empty() && order.iter().map(String::as_str).eq(source.files().iter().map(FileDiff::path))
    {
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
                project(&mut file, notes, filtered);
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
    doc
}

fn project(file: &mut FileDiff, notes: Vec<Excerpt>, filtered: bool) {
    let mut extra = BTreeMap::new();
    for note in &notes {
        let (Some((side, _, _)), Some((first, text))) = (note.anchor, &note.window) else { continue };
        for (i, line) in text.split('\n').enumerate() {
            let Some(number) = first.checked_add(i as u32) else { break };
            if let Some((old, new)) = unchanged(&file.hunks, side, number) {
                extra.entry((old, new)).or_insert(line);
            }
        }
    }
    if filtered {
        // Preserve the omitted hunks' physical bounds. Rune Kit computes unchanged
        // gaps from those bounds, so Show all cannot reintroduce a filtered change.
        for h in &mut file.hunks {
            if !notes
                .iter()
                .filter_map(|n| n.anchor)
                .any(|(side, a, b)| h.lines.iter().any(|l| l.number(side).is_some_and(|x| (a..=b).contains(&x))))
            {
                h.lines = Vec::new();
                h.section.clear();
            }
        }
    }
    // Hunk and Line are non-exhaustive. Feed the verified context through Rune's
    // normal patch parser so split and unified rows share its numbering and pairing.
    if extra.is_empty() {
        return;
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
    for part in parse(&patch) {
        file.hunks.extend(part.hunks);
    }
    file.hunks.sort_by_key(|h| (h.first(Side::New), h.first(Side::Old)));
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
