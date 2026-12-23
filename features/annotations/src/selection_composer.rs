//! A settled selection remains owned by its surface until the first interaction.
//! Unlike attached cards in packages/desktop/features/annotations/src/quote/editor.rs,
//! attaching on reveal would silently include unsubmitted text in the next prompt.
//! Send and retry follow packages/app/src/composer/quote-comment-machine.ts.

use std::sync::Arc;

use opencode_kit::model::{FileComment, PromptComment, Quote};
use opencode_kit::servers::ServerKey;
use opencode_ui::compact_comment::selection as row;
use rune::machine::Attempt;
use rune::{TextEdit, TextMark, Tx};
use rune_kit::diff::Side;

use crate::line_comments::cards;
use crate::quote::comment::{Anchor, Field};
use crate::{LineCommentsHost, QuoteHost, Range, Surface, quote};

mod editor;
mod review;
pub use review::{Submit, save_review};
pub use editor::{escape, poll, view};
pub use editor::{outside, placement};
pub(crate) use review::review_line;

#[derive(Clone, PartialEq, Eq)]
pub struct Owner {
    pub server: ServerKey,
    pub session: String,
}

#[derive(Clone)]
pub enum ReviewContext {
    File(String),
    FollowUp(String),
}

pub enum Source {
    Review(ReviewContext),
    Watched(quote::Origin),
    Terminal { workspace: String, tab: String },
    File { path: String, surface: Surface, range: Range, lines: Option<Box<str>> },
}

/// File selections retain default delivery even when a blank comment becomes a quote.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Quote,
    File,
}

impl Source {
    pub fn is_review(&self) -> bool {
        matches!(self, Self::Review(_) | Self::File { surface: Surface::Review, .. })
    }

    pub fn kind(&self) -> Kind {
        match self {
            Self::Watched(_) | Self::Terminal { .. } => Kind::Quote,
            Self::File { .. } | Self::Review(_) => Kind::File,
        }
    }
}

pub struct Capture {
    pub owner: Owner,
    pub source: Source,
    pub text: String,
    pub marks: Vec<TextMark>,
    pub anchor: Option<Anchor>,
}

pub struct Draft {
    id: Attempt,
    pub capture: Capture,
    pub edit: TextEdit,
    pub field: Field,
    edge: std::cell::Cell<row::Side>,
}

// Unlike packages/desktop/features/annotations/src/line_comments/cards.rs,
// a partial selection must never read the whole lines back from a newer file.
const FILE_ID: &str = "lc-selection-";

pub fn is_file_selection(id: &str) -> bool {
    id.starts_with(FILE_ID)
}

pub fn file_excerpt(file: &FileComment) -> Option<&str> {
    file.id.as_deref().filter(|id| is_file_selection(id))?;
    file.preview.as_deref()
}

fn file_id() -> String {
    format!("{FILE_ID}{}", opencode_kit::client::message_id())
}

fn file_source(path: &str, range: Range) -> serde_json::Value {
    let clean = path.replace(['\n', '\r'], " ");
    let sign = |side| match side {
        Some(Side::Old) => "-",
        Some(Side::New) => "+",
        None => "",
    };
    let (a, b) = range.ordered();
    let lines = if range.crosses_sides() {
        range.label()
    } else if a == b {
        format!("{}{a}", sign(range.side))
    } else {
        format!("{}{a}-{b}", sign(range.side))
    };
    let label = format!("{}:{lines}", opencode_kit::path::basename(&clean));
    opencode_kit::quote::source(&label, "file", &format!("{clean}:{lines}"))
}

impl Draft {
    pub fn prompt(&self) -> PromptComment {
        let body = self.edit.text.trim();
        let source = match &self.capture.source {
            Source::Review(ReviewContext::File(path)) => {
                return FileComment {
                    path: path.clone(), origin: Some(Surface::Review.origin()), comment: body.into(),
                    ..Default::default()
                }.into();
            }
            Source::Review(ReviewContext::FollowUp(_)) | Source::Watched(quote::Origin::Timeline) => None,
            Source::Watched(quote::Origin::MarkdownFile { path, .. }) => Some(quote::file_source(path)),
            Source::Terminal { .. } => Some(opencode_kit::quote::source(
                opencode_i18n::t!("plugin.terminal.quote.label"), "terminal", "the terminal",
            )),
            Source::File { path, range, surface, .. } if !body.is_empty() => {
                let (lines, side, end_side) = cards::ordered_selection(*range);
                return FileComment {
                    path: path.clone(), lines: Some(lines), side, end_side,
                    origin: Some(surface.origin()), id: Some(file_id()),
                    preview: Some(self.capture.text.clone()), comment: body.to_owned(),
                }.into();
            }
            Source::File { path, range, .. } => Some(file_source(path, *range)),
        };
        Quote {
            text: self.capture.text.clone(),
            comment: (!body.is_empty()).then(|| body.to_owned()),
            source,
        }.into()
    }

    /// Only Add creates an editable draft row. A direct send never creates or publishes a review.
    pub fn attach(self, host: &mut dyn LineCommentsHost, tx: &mut Tx) {
        let body = self.edit.text.trim();
        if !body.is_empty() && let Source::File { path, range, surface, lines } = self.capture.source {
            let owner = self.capture.owner;
            let id = file_id();
            // Like packages/desktop/features/annotations/src/line_comments/cards.rs,
            // keep one ID for the saved comment and its composer attachment. The
            // attachment must still quote only the text the user selected.
            if surface != Surface::Files && let Some(lines) = lines {
                let spot = crate::line_comments::Spot {
                    server: owner.server.clone(), session: owner.session.clone(), surface, path: path.clone(),
                };
                if host.spot_on_active_server(&spot) && host.active_session_id() == Some(&owner.session)
                    && host.save_selected_comment(&spot, &id, range, body, &self.capture.text, &lines)
                {
                    let key = cards::attach_comment(
                        host, &spot, id, range, body.into(), cards::Attachment::Selection(self.capture.text), tx,
                    );
                    host.stash_review_card(&owner.session, key);
                    return;
                }
            }
            cards::store_and_attach_comment(
                host, &owner.server, &owner.session, id, path, range, body.to_owned(),
                Some(self.capture.text), Some(surface.origin()), tx,
            );
        } else {
            host.quotes_mut().push_from(self.prompt(), self.capture.marks);
        }
    }
}

#[derive(Default)]
pub enum State {
    #[default]
    Idle,
    Editing(Box<Draft>),
    Sending { draft: Box<Draft>, attempt: Attempt, receipt: Receipt },
    Failed { draft: Box<Draft>, reason: Failure },
}

pub enum Receipt {
    Dispatching,
    Waiting(Wait),
}

pub enum Wait {
    Local(String),
    Outbox(Arc<OutboxWait>),
}

pub struct OutboxWait {
    pub owner: Owner,
    pub attempt: Attempt,
    pub prompt: String,
    pub window: String,
}

#[derive(Clone, Copy)]
pub enum Failure {
    Unavailable,
    Rejected,
}

#[derive(Clone, Copy)]
pub enum Action {
    Edit,
    Add,
    Send(Attempt),
}

pub enum Event<'a> {
    Activate { capture: Box<Capture>, truncated: bool, action: Action },
    Act(Action),
    Edited,
    /// Outside press, or Escape after the compact field has dismissed its mention list.
    Dismiss,
    /// Only the explicit discard control may drop a nonempty or failed draft.
    Discard,
    Dispatched { attempt: Attempt, wait: Wait },
    Settled { owner: &'a Owner, attempt: Attempt, result: Result<(), Failure> },
}

pub enum Effect {
    None,
    Full,
    TooLong,
    NoExcerpt,
    Focus,
    Add(Box<Draft>),
    Send(Attempt),
    Closed,
    Redraw,
}

/// Only occupied states are retained. The bound applies on admission, never by
/// evicting user text or a pending receipt when another session opens.
#[derive(Default)]
pub struct Drafts(Vec<State>);

impl Drafts {
    pub fn states(&self) -> &[State] {
        &self.0
    }

    fn index(&self, server: &ServerKey, session: &str) -> Option<usize> {
        self.0.iter().position(|state| state.visible(server, session).is_some())
    }

    fn remove(&mut self, index: usize) {
        self.0.swap_remove(index);
        if self.0.capacity() > 8 && self.0.len() * 4 <= self.0.capacity() {
            self.0.shrink_to(4);
        }
    }

    pub(crate) fn estimated_bytes(&self) -> usize {
        self.0.capacity() * size_of::<State>() + self.0.iter().map(State::estimated_bytes).sum::<usize>()
    }
}

fn index(host: &dyn QuoteHost) -> Option<usize> {
    host.quotes().composer.index(host.selection_server()?, host.quote_session()?)
}

fn current(host: &dyn QuoteHost) -> Option<&State> {
    host.quotes().composer.0.get(index(host)?)
}

pub fn visible(host: &dyn QuoteHost) -> Option<&Draft> {
    current(host)?.draft()
}

pub fn can_escape(host: &dyn QuoteHost) -> bool {
    match current(host) {
        Some(State::Editing(d)) if d.edit.text.is_empty() => true,
        Some(State::Editing(d) | State::Failed { draft: d, .. }) if d.capture.source.is_review() => true,
        Some(State::Editing(d) | State::Failed { draft: d, .. }) => {
            matches!(d.field.mention, quote::comment::Mention::Loading { .. } | quote::comment::Mention::Open { .. })
        }
        _ => false,
    }
}

pub fn can_offer(host: &dyn QuoteHost) -> bool {
    let (Some(server), Some(session)) = (host.selection_server(), host.quote_session()) else { return false };
    host.quotes().composer.index(server, session).is_none()
}

pub fn forget(quotes: &mut quote::Quotes, matches: &dyn Fn(&Owner) -> bool) {
    for i in (0..quotes.composer.0.len()).rev() {
        if let Some(draft) = quotes.composer.0[i].draft() && matches(&draft.capture.owner) {
            if matches!(draft.field.mention, quote::comment::Mention::Loading { .. }) {
                quotes.selection_fetch.cancel();
            }
            quotes.composer.remove(i);
        }
    }
}

/// Surface input goes to the displayed owner. A completion can arrive on
/// another server's checkout while its editor is parked.
#[must_use]
pub fn route(host: &mut dyn QuoteHost, event: Event<'_>) -> Effect {
    let drafts = &host.quotes().composer;
    let target = match &event {
        Event::Activate { capture, .. } => {
            if drafts.index(&capture.owner.server, &capture.owner.session).is_some() {
                return Effect::None;
            }
            let mut state = State::Idle;
            let q = host.quotes_mut();
            let effect = step(&mut q.comment_seq, &mut state, event);
            if !matches!(state, State::Idle) {
                if q.composer.0.len() >= 32 || q.composer.estimated_bytes() + state.estimated_bytes() > 4 * 1024 * 1024 {
                    return Effect::Full;
                }
                q.composer.0.push(state);
            }
            return effect;
        }
        Event::Settled { owner, .. } => drafts.index(&owner.server, &owner.session),
        Event::Dispatched { attempt, .. } => drafts.0.iter().position(|s| {
            matches!(s, State::Sending { attempt: id, receipt: Receipt::Dispatching, .. } if attempt == id)
        }),
        _ => index(host),
    };
    let Some(i) = target else { return Effect::None };
    let q = host.quotes_mut();
    let drafts = &mut q.composer;
    let effect = step(&mut q.comment_seq, &mut drafts.0[i], event);
    if matches!(drafts.0[i], State::Idle) {
        drafts.remove(i);
    }
    effect
}

fn action(host: &mut dyn QuoteHost, input: row::Action) -> Option<Action> {
    Some(match input {
        row::Action::Edit => Action::Edit,
        row::Action::Add => Action::Add,
        // A fresh offer has no draft yet. Resolve both clicks and keyboard submits
        // before allocating a send attempt or choosing Queue / Steer.
        row::Action::Send if visible(host).is_none_or(|d| d.edit.text.trim().is_empty()) => Action::Add,
        row::Action::Send => Action::Send(host.quotes_mut().comment_seq.next()),
        row::Action::Discard => return None,
    })
}

pub fn activate_watched(host: &mut dyn QuoteHost, input: row::Action, tx: &mut Tx) -> bool {
    if !can_offer(host) { return false; }
    let Some(action) = action(host, input) else { return false };
    let Some(server) = host.selection_server() else { return false };
    let Some(event) = host.quotes().activate_selection(server.clone(), action) else { return false };
    if !host.selection_event(event, tx) { return false; }
    quote::dismiss(host, tx);
    true
}

pub fn activate(host: &mut dyn QuoteHost, capture: Capture, truncated: bool, input: row::Action, tx: &mut Tx) -> bool {
    let Some(action) = action(host, input) else { return false };
    host.selection_event(Event::Activate { capture: Box::new(capture), truncated, action }, tx)
}

pub fn act(host: &mut dyn QuoteHost, input: row::Action, tx: &mut Tx) -> bool {
    if !matches!(input, row::Action::Edit)
        && visible(host).is_some_and(|d| matches!(d.field.mention, quote::comment::Mention::Loading { .. }))
    {
        editor::cancel_search(host);
    }
    let event = action(host, input).map_or(Event::Discard, Event::Act);
    host.selection_event(event, tx)
}

pub fn dismiss(host: &mut dyn QuoteHost, tx: &mut Tx) -> bool {
    host.selection_event(Event::Dismiss, tx)
}

impl State {
    pub fn draft(&self) -> Option<&Draft> {
        match self {
            Self::Idle => None,
            Self::Editing(draft) | Self::Sending { draft, .. } | Self::Failed { draft, .. } => Some(draft),
        }
    }

    pub fn visible(&self, server: &ServerKey, session: &str) -> Option<&Draft> {
        self.draft().filter(|d| d.capture.owner.server == *server && d.capture.owner.session == session)
    }

    pub fn local_receipt(&self, prompt: &str) -> Option<(&Owner, Attempt)> {
        match self {
            Self::Sending { draft, attempt, receipt: Receipt::Waiting(Wait::Local(id)) } if prompt == id => {
                Some((&draft.capture.owner, *attempt))
            }
            _ => None,
        }
    }

    fn estimated_bytes(&self) -> usize {
        let Some(draft) = self.draft() else { return 0 };
        let capture = &draft.capture;
        let source = match &capture.source {
            Source::Review(ReviewContext::File(path) | ReviewContext::FollowUp(path)) => path.capacity(),
            Source::Watched(quote::Origin::Timeline) => 0,
            Source::Watched(quote::Origin::MarkdownFile { path, scroll_key }) => path.capacity() + scroll_key.capacity(),
            Source::Terminal { workspace, tab } => workspace.capacity() + tab.capacity(),
            Source::File { path, lines, .. } => path.capacity() + lines.as_deref().map_or(0, str::len),
        };
        let prompt = match self {
            Self::Sending { receipt: Receipt::Waiting(Wait::Local(id)), .. } => id.capacity(),
            Self::Sending { receipt: Receipt::Waiting(Wait::Outbox(w)), .. } => {
                size_of::<OutboxWait>() + w.owner.session.capacity() + w.owner.server.as_str().len()
                    + w.prompt.capacity() + w.window.capacity()
            }
            _ => 0,
        };
        size_of::<Draft>() + capture.owner.server.as_str().len() + capture.owner.session.capacity()
            + capture.text.capacity() + draft.edit.text.capacity() + source + prompt
            + quote::marks_b(&capture.marks) + capture.anchor.as_ref().map_or(0, quote::anchor_b)
            + quote::mention_b(&draft.field.mention)
    }
}

/// Surface input is routed through `visible`. Receipts settle for their original
/// owner even if the user has since switched to a different server or session.
#[must_use]
fn step(seq: &mut rune::machine::Seq, state: &mut State, event: Event<'_>) -> Effect {
    use State::*;
    let event = match event {
        Event::Activate { capture, truncated, action } if matches!(state, Idle) => {
            if truncated || quote::exceeds_max_len(&capture.text) {
                return Effect::TooLong;
            }
            if capture.text.trim().is_empty() {
                if !capture.source.is_review() { return Effect::None; }
                if !matches!(action, Action::Edit) { return Effect::NoExcerpt; }
            }
            *state = Editing(Box::new(Draft {
                id: seq.next(),
                capture: *capture,
                edit: TextEdit::default(),
                field: Field::default(),
                edge: std::cell::Cell::new(row::Side::Below),
            }));
            Event::Act(action)
        }
        other => other,
    };
    let (next, effect) = match (std::mem::take(state), event) {
        (mut current @ (Editing(_) | Failed { .. }), Event::Act(Action::Edit)) => {
            if let Editing(draft) | Failed { draft, .. } = &mut current {
                draft.edit.focused = true;
            }
            (current, Effect::Focus)
        }
        (current @ (Editing(_) | Failed { .. }), Event::Act(Action::Add | Action::Send(_)))
            if current.draft().is_some_and(|d| d.capture.source.is_review() && d.capture.text.trim().is_empty()) =>
        {
            (current, Effect::NoExcerpt)
        }
        (Editing(draft) | Failed { draft, .. }, Event::Act(Action::Add)) => (Idle, Effect::Add(draft)),
        (Editing(draft) | Failed { draft, .. }, Event::Act(Action::Send(attempt))) => {
            (Sending { draft, attempt, receipt: Receipt::Dispatching }, Effect::Send(attempt))
        }
        (Failed { draft, .. }, Event::Edited) => (Editing(draft), Effect::Redraw),
        (Editing(draft), Event::Dismiss) if draft.edit.text.is_empty() => (Idle, Effect::Closed),
        (Editing(_) | Failed { .. }, Event::Discard) => (Idle, Effect::Closed),
        (Sending { draft, attempt, receipt: Receipt::Dispatching }, Event::Dispatched { attempt: id, wait })
            if attempt == id =>
        {
            (Sending { draft, attempt, receipt: Receipt::Waiting(wait) }, Effect::None)
        }
        (Sending { draft, attempt, .. }, Event::Settled { owner, attempt: id, result })
            if attempt == id && owner == &draft.capture.owner =>
        {
            match result {
                Ok(()) => (Idle, Effect::Closed),
                Err(reason) => (Failed { draft, reason }, Effect::Redraw),
            }
        }
        (unchanged, _) => (unchanged, Effect::None),
    };
    *state = next;
    effect
}
