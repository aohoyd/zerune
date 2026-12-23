//! Navigation belongs to one comparison, independently of Rune's text selection.
//! The displayed projection can drop or reorder files and split one source hunk.
use crate::SessionReview;
use opencode_code_view::DiffDocState;
use rune_kit::diff::{Hunk, LineKind, LineRef, Side};
use sha2::{Digest, Sha256};
use std::cell::Cell;

const MAX_IDENTITY_BYTES: usize = 64 * 1024;
const MATCH_BUDGET: usize = 8 * 1024 * 1024;

#[derive(Default)]
pub(super) struct Selection {
    state: State,
    version: u64,
    pub(super) cursor_side: Side,
}

#[derive(Default)]
enum State {
    #[default]
    Idle,
    Selected(Box<Target>),
    Revealing {
        target: Box<Target>,
        request: u64,
    },
}

struct Target {
    path: Box<str>,
    kind: Kind,
}

#[derive(Clone, Copy, PartialEq)]
struct Projection {
    range: (Side, u32, u32),
    source: Option<(usize, usize)>,
}

#[derive(PartialEq)]
enum Kind {
    File,
    Extending,
    Comment(Box<str>, Cell<Option<Projection>>),
    Hunk {
        file: usize,
        index: usize,
        count: usize,
        digest: [u8; 32],
    },
}

enum Event<'a> {
    Pick(&'a str, Kind),
    Reveal(u64),
    Completed(u64),
    Reproject,
    Refresh(&'a DiffDocState),
    Removed(&'a str),
    Clear,
}

#[derive(PartialEq)]
enum Effect {
    None,
    Invalidate,
    Reveal,
}

impl State {
    fn target(&self) -> Option<&Target> {
        match self {
            Self::Idle => None,
            Self::Selected(target) | Self::Revealing { target, .. } => Some(target),
        }
    }
}

fn step(state: &mut State, event: Event<'_>) -> Effect {
    match event {
        Event::Pick(path, kind) => {
            if matches!(state, State::Selected(t) if t.path.as_ref() == path && match (&t.kind, &kind) {
                (Kind::Comment(a, _), Kind::Comment(b, _)) => a == b,
                _ => t.kind == kind,
            }) {
                return Effect::None;
            }
            *state = State::Selected(Box::new(Target {
                path: path.into(),
                kind,
            }));
        }
        Event::Reveal(request) => {
            if let State::Selected(target) | State::Revealing { target, .. } = std::mem::take(state)
            {
                *state = State::Revealing { target, request };
                return Effect::Invalidate;
            }
            return Effect::None;
        }
        Event::Completed(request) => {
            if !matches!(state, State::Revealing { request: current, .. } if *current == request) {
                return Effect::None;
            }
            if let State::Revealing { target, .. } = std::mem::take(state) {
                *state = State::Selected(target);
            }
            return Effect::Reveal;
        }
        Event::Reproject => {
            // Visibility is derived from mounted rows. A hidden target can return
            // when the reviewer expands a file or changes the filter.
            if state.target().is_none() {
                return Effect::None;
            }
        }
        Event::Refresh(doc) => {
            let (State::Selected(mut target) | State::Revealing { mut target, .. }) =
                std::mem::take(state)
            else {
                return Effect::None;
            };
            if target.refresh(doc) {
                *state = State::Selected(target);
            }
        }
        Event::Removed(id) => {
            if !matches!(state.target().map(|t| &t.kind), Some(Kind::Comment(pick, _)) if pick.as_ref() == id)
            {
                return Effect::None;
            }
            *state = State::Idle;
        }
        Event::Clear => {
            if matches!(state, State::Idle) {
                return Effect::None;
            }
            *state = State::Idle;
        }
    }
    Effect::Invalidate
}

impl Selection {
    fn apply(&mut self, event: Event<'_>) -> Effect {
        let effect = step(&mut self.state, event);
        if effect == Effect::Invalidate {
            self.version = self.version.wrapping_add(1);
        }
        effect
    }

    pub(super) fn clear(&mut self) {
        self.apply(Event::Clear);
    }

    pub(super) fn reproject(&mut self) {
        self.apply(Event::Reproject);
    }

    pub(super) fn bytes(&self) -> usize {
        self.state.target().map_or(0, |target| {
            size_of::<Target>()
                + target.path.len()
                + match &target.kind {
                    Kind::Comment(id, _) => id.len(),
                    _ => 0,
                }
        })
    }
}

// As in desktop's diff/companion.rs (Attach hunk), include every line of the
// original patch, including context and newline flags. Ignore moved coordinates.
fn fingerprint(hunk: &Hunk, budget: &mut usize) -> Option<[u8; 32]> {
    let mut hash = Sha256::new();
    for line in &hunk.lines {
        *budget = budget.checked_sub(line.text.len() + 1)?;
        let prefix = match line.kind {
            LineKind::Added => b'+',
            LineKind::Removed => b'-',
            LineKind::Context => b' ',
        };
        hash.update([prefix, u8::from(line.no_newline)]);
        hash.update(line.text.len().to_le_bytes());
        hash.update(line.text.as_bytes());
    }
    Some(hash.finalize().into())
}

impl Target {
    fn refresh(&mut self, doc: &DiffDocState) -> bool {
        // A comment can belong to a file outside the patch. Only an authoritative
        // removal from its owner can retire it, never a partial set of excerpts.
        if let Kind::Comment(_, range) = &self.kind {
            range.set(None);
            return true;
        }
        let Some(source) = doc
            .files()
            .iter()
            .position(|f| f.path() == self.path.as_ref())
        else {
            return false;
        };
        let Kind::Hunk {
            file,
            index,
            count,
            digest,
        } = &mut self.kind
        else {
            return true;
        };
        let Some(i) = unique_match(&doc.files()[source].hunks, *count, digest) else {
            return false;
        };
        *file = source;
        *index = i;
        true
    }
}

fn unique_match(hunks: &[Hunk], count: usize, digest: &[u8; 32]) -> Option<usize> {
    let mut budget = MATCH_BUDGET;
    let mut found = None;
    for (i, hunk) in hunks.iter().enumerate() {
        if hunk.lines.len() == count
            && fingerprint(hunk, &mut budget)? == *digest
            && found.replace(i).is_some()
        {
            return None;
        }
    }
    found
}

impl SessionReview {
    // Rune's set_cursor also overwrites its private cursor_side. Keep the
    // user's choice independent of fallback lines that have only one side.
    pub fn preferred_cursor_side(&self) -> Side {
        self.git.selection.cursor_side
    }

    pub fn choose_cursor_side(&mut self) {
        if let Some(cursor) = self.display().cursor() {
            self.git.selection.cursor_side = cursor.at.side;
        }
    }

    pub(crate) fn refresh_target(&mut self) {
        self.git.selection.apply(Event::Refresh(&self.diffs));
    }

    pub fn target_version(&self) -> u64 {
        self.git.selection.version
    }

    pub fn selected_path(&self) -> Option<&str> {
        Some(&self.git.selection.state.target()?.path)
    }

    pub fn selected_comment(&self) -> Option<&str> {
        match &self.git.selection.state.target()?.kind {
            Kind::Comment(id, _) => Some(id),
            _ => None,
        }
    }

    /// Derived once per mounted annotation set. A key event can outlive the
    /// card's virtual row, so keep its projection with the selected ID only.
    pub fn project_comment(&self, range: Option<(Side, u32, u32)>) {
        if let Some(Target {
            path,
            kind: Kind::Comment(_, projection),
        }) = self.git.selection.state.target()
        {
            projection.set(range.map(|range| Projection {
                range,
                source: self.source_hunk(path, LineRef::new(range.0, range.2)),
            }));
        }
    }

    pub fn selected_range(&self) -> Option<(Side, u32, u32)> {
        match &self.git.selection.state.target()?.kind {
            Kind::Comment(_, range) => Some(range.get()?.range),
            _ => None,
        }
    }

    pub fn selected_source_hunk(&self) -> Option<(usize, usize)> {
        match &self.git.selection.state.target()?.kind {
            Kind::Hunk { file, index, .. } => Some((*file, *index)),
            Kind::Comment(_, projection) => projection.get()?.source,
            _ => None,
        }
    }

    /// File index refers only to the owner's immutable patch group, never its replacement.
    pub fn hunk_bookmark(&self) -> Option<(usize, usize, [u8; 32])> {
        match self.git.selection.state.target()?.kind {
            Kind::Hunk {
                file,
                count,
                digest,
                ..
            } => Some((file, count, digest)),
            _ => None,
        }
    }

    pub fn restore_hunk(&mut self, path: &str, count: usize, digest: [u8; 32]) {
        if self.target_version() == 0
            && path.len() <= MAX_IDENTITY_BYTES
            && count != 0
            && let Some(file) = self.diffs.files().iter().position(|f| f.path() == path)
            && let Some(index) = unique_match(&self.diffs.files()[file].hunks, count, &digest)
        {
            self.git.selection.apply(Event::Pick(
                path,
                Kind::Hunk {
                    file,
                    index,
                    count,
                    digest,
                },
            ));
        }
    }

    pub fn extending_range(&self) -> bool {
        matches!(self.git.selection.state.target().map(|t| &t.kind), Some(Kind::Extending))
            && self.display().selection().is_some()
    }

    pub fn start_range(&mut self, path: &str) {
        self.git.selection.apply(Event::Pick(path, Kind::Extending));
    }

    pub fn pick_file(&mut self, path: &str) {
        if path.len() <= MAX_IDENTITY_BYTES {
            self.git.selection.apply(Event::Pick(path, Kind::File));
        } else {
            self.clear_target();
        }
    }

    pub fn pick_comment(&mut self, path: &str, id: &str) {
        if !id.is_empty() && path.len().saturating_add(id.len()) <= MAX_IDENTITY_BYTES {
            self.git
                .selection
                .apply(Event::Pick(path, Kind::Comment(id.into(), Cell::new(None))));
        } else {
            self.clear_target();
        }
    }

    pub fn pick_hunk(&mut self, file: usize, index: usize) {
        let mut budget = MATCH_BUDGET;
        if let Some(source) = self.diffs.files().get(file)
            && source.path().len() <= MAX_IDENTITY_BYTES
            && let Some(hunk) = source.hunks.get(index).filter(|h| !h.lines.is_empty())
            && let Some(digest) = fingerprint(hunk, &mut budget)
        {
            let kind = Kind::Hunk {
                file,
                index,
                count: hunk.lines.len(),
                digest,
            };
            self.git.selection.apply(Event::Pick(source.path(), kind));
        } else {
            self.clear_target();
        }
    }

    pub fn remove_comment(&mut self, id: &str) {
        self.git.selection.apply(Event::Removed(id));
    }

    pub fn clear_target(&mut self) {
        self.git.selection.clear();
    }

    /// The caller owns request identity and performs the scroll only if accepted.
    pub fn begin_target_reveal(&mut self, request: u64) {
        self.git.selection.apply(Event::Reveal(request));
    }

    pub fn target_reveal(&self) -> Option<u64> {
        match self.git.selection.state {
            State::Revealing { request, .. } => Some(request),
            _ => None,
        }
    }

    pub fn complete_target_reveal(&mut self, request: u64) -> bool {
        self.git.selection.apply(Event::Completed(request)) == Effect::Reveal
    }
}
