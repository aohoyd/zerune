//! Resolve a line selection against one complete side of a source document.

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Location {
    Pending,
    Matched { start: u32, end: u32 },
    Unplaced(&'static str),
}

/// Coordinates are inclusive and one-based. A trailing newline in the excerpt
/// represents a selected final blank line, unlike a file's final terminator.
pub fn locate(text: &str, start: u32, end: u32, excerpt: &str, original: bool) -> Location {
    if start == 0 || end < start || excerpt.split('\n').count() != (end - start + 1) as usize {
        return Location::Unplaced("Invalid source range");
    }
    let saved = excerpt.split('\n').map(|s| s.strip_suffix('\r').unwrap_or(s));
    let length = (end - start + 1) as usize;
    if original && text.lines().skip(start as usize - 1).take(length).eq(saved.clone()) {
        return Location::Matched { start, end };
    }
    if excerpt.trim().is_empty() {
        return Location::Unplaced("No saved source excerpt");
    }
    let mut found = None;
    let mut lines = text.lines().enumerate();
    let mut tail = saved;
    let first = tail.next().unwrap_or_default();
    while let Some((index, line)) = lines.next() {
        if line == first && lines.clone().take(length - 1).map(|(_, l)| l).eq(tail.clone()) {
            if found.is_some() {
                return Location::Unplaced("Source excerpt occurs more than once");
            }
            found = Some(index as u32 + 1);
        }
    }
    match found {
        Some(at) => Location::Matched { start: at, end: at + (end - start) },
        None => Location::Unplaced("Source excerpt has changed"),
    }
}
