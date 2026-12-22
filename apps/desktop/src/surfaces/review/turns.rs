//! A historical comparison has no branch base and no fallback to working
//! files. Keep it separate from packages/desktop/apps/desktop/src/surfaces/review/mod.rs.
use crate::{
    App,
    plugin_host::native::diff::turns as viewer,
    session::agents::turn_review::{self as journal, Outcome, Scope, Summary},
};
use opencode_kernel::Slot;
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::Arc;

pub(crate) static SELECTION: Slot<State> = Slot::new();
const DOCUMENT_BYTES: usize = 16 << 20;
const FILE_BYTES: usize = 9 << 20;
const PAGE: usize = 64;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum View {
    Single(usize),
    Continuous,
}

pub(crate) struct Pin {
    pub scope: Scope,
    pub handle: u64,
    pub summary: Summary,
    pub generation: i64,
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct File {
    pub file: Box<str>,
    pub old_path: Option<Box<str>>,
    pub status: Box<str>,
    pub old_mode: u32,
    pub new_mode: u32,
    pub additions: u32,
    pub deletions: u32,
    pub omission: Option<Box<str>>,
    #[serde(skip)]
    pub patch: Option<Arc<str>>,
    #[serde(skip)]
    pub viewed: bool,
}

pub(crate) struct Document {
    pub files: Box<[File]>,
    pub view: View,
    pub preview: Preview,
    bytes: usize,
}

pub(crate) struct Mounted {
    pub id: u64,
    pub view: View,
    pub notices: Box<[viewer::Notice]>,
}

pub(crate) enum Preview {
    Idle(Option<Mounted>),
    Preparing(u64, Arc<()>, Option<Mounted>),
    Mounted(Mounted),
    Failed,
}

impl Preview {
    pub fn visible(&self) -> Option<&Mounted> {
        match self {
            Self::Idle(old) | Self::Preparing(_, _, old) => old.as_ref(),
            Self::Mounted(current) => Some(current),
            Self::Failed => None,
        }
    }

    fn take_visible(&mut self) -> Option<Mounted> {
        match std::mem::replace(self, Self::Idle(None)) {
            Self::Idle(old) | Self::Preparing(_, _, old) => old,
            Self::Mounted(current) => Some(current),
            Self::Failed => None,
        }
    }
}

pub(crate) struct Pending {
    request: u64,
    file: usize,
    text: String,
}

#[derive(Default)]
pub(crate) enum State {
    #[default]
    Git,
    Opening(Box<Pin>, View),
    Reading(Box<Pin>, Box<Document>, Pending),
    Ready(Box<Pin>, Box<Document>),
    Empty(Box<Pin>),
    Unavailable(Box<Pin>),
    Expired(Box<Pin>),
}

impl State {
    pub(crate) fn pin(&self) -> Option<&Pin> {
        match self {
            Self::Git => None,
            Self::Opening(pin, _)
            | Self::Reading(pin, ..)
            | Self::Ready(pin, _)
            | Self::Empty(pin)
            | Self::Unavailable(pin)
            | Self::Expired(pin) => Some(pin),
        }
    }

    pub fn document(&self) -> Option<&Document> {
        match self {
            Self::Reading(_, doc, _) | Self::Ready(_, doc) => Some(doc),
            _ => None,
        }
    }

    fn request(&self) -> Option<u64> {
        match self {
            Self::Opening(pin, _) => Some(pin.handle),
            Self::Reading(_, _, pending) => Some(pending.request),
            _ => None,
        }
    }
}

enum Event {
    Select(Box<Pin>, View),
    Show(View),
    Reply(Value),
    Prepare(u64),
    Swap(u64, Vec<bool>),
    Mounted(u64, Option<Box<[viewer::Notice]>>),
    Close,
}

#[derive(Default)]
struct Effects {
    release: Option<(u64, u64)>,
    unmount: Option<u64>,
    command: Option<Value>,
}

impl Document {
    fn open(value: Value, view: View, total: u32) -> Option<Self> {
        let files = serde_json::from_value::<Box<[File]>>(value).ok()?;
        if files.len() != total as usize || files.len() > 4096 || files.is_empty() {
            return None;
        }
        Some(Self {
            files,
            view,
            preview: Preview::Idle(None),
            bytes: 0,
        })
    }

    fn append(&mut self, mut pending: Pending, mut response: Value) -> Option<Pending> {
        let chunks = response.get_mut("chunks")?.as_array_mut()?;
        if chunks.is_empty() || chunks.len() > PAGE {
            return None;
        }
        for chunk in chunks {
            if chunk["file"].as_u64()? != pending.file as u64 {
                return None;
            }
            let file = self.files.get_mut(pending.file)?;
            let done = chunk["done"].as_bool()?;
            if file.omission.is_none() {
                if file.patch.is_some() || chunk["offset"].as_u64()? != pending.text.len() as u64 {
                    return None;
                }
                let Value::String(text) = chunk["text"].take() else {
                    return None;
                };
                if text.is_empty()
                    || pending.text.len() + text.len() > FILE_BYTES
                    || self.bytes + text.len() > DOCUMENT_BYTES
                {
                    return None;
                }
                self.bytes += text.len();
                if pending.text.is_empty() {
                    pending.text = text;
                } else {
                    pending.text.push_str(&text);
                }
                if done {
                    file.patch = Some(std::mem::take(&mut pending.text).into());
                }
            } else if !done {
                return None;
            }
            if done {
                pending.file += 1;
            }
        }
        Some(pending)
    }
}

fn read(pin: Box<Pin>, doc: Box<Document>, mut pending: Pending, fx: &mut Effects) -> State {
    let end = match doc.view {
        View::Single(index) if index >= doc.files.len() => return State::Unavailable(pin),
        View::Single(index) => index + 1,
        View::Continuous => doc.files.len(),
    };
    let ready = |f: &File| f.omission.is_some() || f.patch.is_some();
    while pending.file < end && ready(&doc.files[pending.file]) {
        pending.file += 1;
    }
    if pending.file >= end {
        return State::Ready(pin, doc);
    }
    let count = doc.files[pending.file..end]
        .iter()
        .take(PAGE)
        .take_while(|f| f.patch.is_none())
        .count();
    pending.request = journal::identity();
    fx.command = Some(
        json!({"op":"readTurnReview","session":pin.scope.session,"seq":pin.summary.seq,
        "generation":pin.generation,"handle":pin.handle,"file":pending.file,
        "offset":pending.text.len(),"count":count,"id":{"turnDocument":pending.request}}),
    );
    State::Reading(pin, doc, pending)
}

fn begin(pin: Box<Pin>, mut doc: Box<Document>, view: View, fx: &mut Effects) -> State {
    doc.view = view;
    // Keep the entire panel mounted across file reads and parsing, as in
    // packages/desktop/plugins/review/panel.js. Clicking back cancels the swap.
    let old = doc.preview.take_visible();
    if let Some(current) = old {
        if current.view == view {
            doc.preview = Preview::Mounted(current);
            return State::Ready(pin, doc);
        }
        doc.preview = Preview::Idle(Some(current));
    }
    let file = match view {
        View::Single(i) => i,
        View::Continuous => 0,
    };
    read(
        pin,
        doc,
        Pending {
            request: 0,
            file,
            text: String::new(),
        },
        fx,
    )
}

fn mounted(state: &State) -> Option<u64> {
    Some(state.document()?.preview.visible()?.id)
}

fn step(state: &mut State, event: Event) -> Effects {
    let mut fx = Effects::default();
    let previous = state.pin().map(|pin| (pin.scope.owner, pin.handle));
    let preview = mounted(state);
    *state = match (std::mem::take(state), event) {
        (_, Event::Close) => State::Git,
        (_, Event::Select(pin, view)) => match pin.summary.outcome {
            Outcome::Empty => State::Empty(pin),
            Outcome::Unavailable => State::Unavailable(pin),
            Outcome::Expired => State::Expired(pin),
            Outcome::Changed { .. } => {
                fx.command = Some(
                    json!({"op":"openTurnReview","session":pin.scope.session,"seq":pin.summary.seq,
                    "generation":pin.generation,"handle":pin.handle,"id":{"turnDocument":pin.handle}}),
                );
                State::Opening(pin, view)
            }
        },
        (State::Opening(pin, _), Event::Show(view)) => State::Opening(pin, view),
        (State::Opening(pin, view), Event::Reply(mut reply)) => {
            let Outcome::Changed { files, .. } = pin.summary.outcome else {
                unreachable!()
            };
            if reply["status"] == "expired" {
                State::Expired(pin)
            } else if let Some(doc) = Document::open(reply["files"].take(), view, files) {
                begin(pin, Box::new(doc), view, &mut fx)
            } else {
                State::Unavailable(pin)
            }
        }
        (State::Reading(pin, mut doc, pending), Event::Reply(reply)) => {
            match doc.append(pending, reply) {
                Some(next) => read(pin, doc, next, &mut fx),
                None => State::Unavailable(pin),
            }
        }
        (State::Ready(pin, doc), Event::Show(view)) => begin(pin, doc, view, &mut fx),
        (State::Ready(pin, mut doc), Event::Prepare(id)) => {
            let old = doc.preview.take_visible();
            doc.preview = Preview::Preparing(id, Arc::new(()), old);
            State::Ready(pin, doc)
        }
        (State::Ready(pin, mut doc), Event::Swap(id, viewed)) => {
            if let Preview::Preparing(expected, _, old) = &mut doc.preview
                && *expected == id
            {
                for (file, mark) in doc.files.iter_mut().zip(viewed) {
                    file.viewed = mark;
                }
                *old = None;
            }
            State::Ready(pin, doc)
        }
        (State::Ready(pin, mut doc), Event::Mounted(id, notices)) if matches!(doc.preview, Preview::Preparing(expected, ..) if expected == id) =>
        {
            doc.preview = notices.map_or(Preview::Failed, |notices| {
                Preview::Mounted(Mounted {
                    id,
                    view: doc.view,
                    notices,
                })
            });
            State::Ready(pin, doc)
        }
        (State::Reading(pin, mut doc, pending), Event::Show(view)) => {
            doc.bytes -= pending.text.len();
            begin(pin, doc, view, &mut fx)
        }
        (old, _) => old,
    };
    fx.unmount = preview.filter(|id| Some(*id) != mounted(state));
    if previous.is_some()
        && (previous != state.pin().map(|pin| (pin.scope.owner, pin.handle))
            || matches!(state, State::Unavailable(_) | State::Expired(_)))
    {
        fx.release = previous;
    }
    fx
}

fn apply(s: &mut App, event: Event) {
    let state = s.kernel.slots.get_mut(&SELECTION);
    let fx = step(state, event);
    let owner = state.pin().map(|pin| pin.scope.owner);
    if let Some(id) = fx.unmount {
        viewer::release(s, id);
    }
    if let Some((owner, handle)) = fx.release {
        journal::send(
            s,
            owner,
            json!({"op":"releaseTurnReview","handle":handle,"id":{"turnRelease":handle}}),
        );
    }
    if let (Some(owner), Some(cmd)) = (owner, fx.command)
        && !journal::send(s, owner, cmd)
    {
        apply(s, Event::Reply(Value::Null));
    }
}

pub(crate) fn prepare(s: &mut App, handle: u64, vm: u64) {
    let State::Ready(pin, doc) = s.kernel.slots.untracked(&SELECTION) else {
        return;
    };
    if pin.handle != handle || !viewer::needs_prepare(s, &doc.preview) {
        return;
    }
    let id = viewer::next_id();
    apply(s, Event::Prepare(id));
    let State::Ready(_, doc) = s.kernel.slots.untracked(&SELECTION) else {
        return;
    };
    if let Preview::Preparing(_, alive, _) = &doc.preview {
        viewer::build(
            s,
            id,
            vm,
            doc.files.clone(),
            doc.view,
            Arc::downgrade(alive),
        );
    }
}

// Release the outgoing preview immediately before admission so the two
// documents never compete for the plugin's retained byte budget.
pub(crate) fn swap(s: &mut App, id: u64) {
    if let Some(old) = mounted(s.kernel.slots.untracked(&SELECTION)) {
        apply(s, Event::Swap(id, viewer::viewed(s, old)));
    }
}

pub(crate) fn finish(s: &mut App, id: u64, notices: Option<Box<[viewer::Notice]>>) {
    apply(s, Event::Mounted(id, notices));
}

// packages/desktop/plugins/review/init.js opens the routed session's Review tab.
// Both the answer and the source picker pin before the next visibility poll.
pub(crate) fn open(s: &mut App, sid: &str, seq: i64, tx: &mut rune::Tx) {
    let Some(scope) = journal::scope(s, sid) else {
        return;
    };
    let Some(catalog) = journal::catalog(s, sid) else {
        return;
    };
    let Some(summary) = catalog.turns.iter().find(|row| row.seq == seq) else {
        return;
    };
    if !selection(s, sid)
        .and_then(State::pin)
        .is_some_and(|pin| pin.summary.seq == seq)
    {
        let pin = Pin {
            scope: scope.clone(),
            summary: summary.clone(),
            handle: journal::identity(),
            generation: catalog.generation,
        };
        apply(s, Event::Select(Box::new(pin), View::Single(0)));
    }
    if !s.builtin_review_visible() {
        if s.narrow() {
            s.select_narrow_view(sid, super::REVIEW_KEY, tx);
        } else {
            super::ReviewHost::show_review_tab(s, sid, false, tx);
        }
    }
    tx.instant();
}

pub(crate) fn show(s: &mut App, sid: &str, view: View) {
    let Some(state) = selection(s, sid) else {
        return;
    };
    let changed = match state {
        State::Opening(_, old) => *old != view,
        State::Reading(_, doc, _) | State::Ready(_, doc) => doc.view != view,
        _ => false,
    };
    if changed {
        apply(s, Event::Show(view));
    }
}

pub(crate) fn selection<'a>(s: &'a App, sid: &str) -> Option<&'a State> {
    let state = s.kernel.slots.get(&SELECTION);
    let pin = state.pin()?;
    (journal::scope(s, sid)? == &pin.scope).then_some(state)
}

pub(crate) fn version(s: &App) -> u64 {
    s.kernel.slots.version(&SELECTION)
}

pub(crate) fn close(s: &mut App) {
    if !matches!(s.kernel.slots.untracked(&SELECTION), State::Git) {
        apply(s, Event::Close);
    }
}

pub(crate) fn poll(s: &mut App) -> bool {
    if !matches!(s.kernel.slots.untracked(&SELECTION), State::Git) && !s.builtin_review_visible() {
        close(s);
        return true;
    }
    false
}

pub(crate) fn receive(s: &mut App, update: &mut Value) -> bool {
    if update["id"]["turnRelease"].is_number() {
        return true;
    }
    let state = s.kernel.slots.untracked(&SELECTION);
    if let Some(handle) = update["turnReviewReleased"].as_u64() {
        if state.pin().is_some_and(|pin| pin.handle == handle) {
            close(s);
        }
        return true;
    }
    let Some(request) = update["id"]["turnDocument"].as_u64() else {
        return false;
    };
    if state.request() == Some(request)
        && state
            .pin()
            .is_some_and(|pin| journal::scope(s, &pin.scope.session) == Some(&pin.scope))
    {
        apply(s, Event::Reply(update["result"].take()));
    }
    true
}

#[cfg(feature = "perf-monitor")]
pub(crate) fn retained_bytes(s: &App) -> usize {
    let Some(state) = s.kernel.slots.try_untracked(&SELECTION) else {
        return 0;
    };
    let Some(pin) = state.pin() else { return 0 };
    let mut bytes = size_of::<Pin>() + pin.scope.session.len() + pin.summary.retained_bytes();
    if let State::Reading(_, doc, _) | State::Ready(_, doc) = state {
        bytes += size_of::<Document>() + size_of_val(doc.files.as_ref()) + doc.bytes;
        if let Some(current) = doc.preview.visible() {
            bytes += size_of_val(current.notices.as_ref());
        }
        for file in &doc.files {
            bytes += file.file.len()
                + file.status.len()
                + file.old_path.as_deref().map_or(0, str::len)
                + file.omission.as_deref().map_or(0, str::len);
        }
    }
    if let State::Reading(_, _, pending) = state {
        bytes += pending.text.capacity() - pending.text.len();
    }
    bytes
}
