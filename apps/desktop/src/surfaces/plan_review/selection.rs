//! Positions belong to one immutable proposal. Keep source coordinates even
//! when the Markdown renderer wraps a line or strips its markup.
use super::{Action, Event, Phase, REVIEWS, Review, Session, TAB, dispatch, key};
use crate::{
    App,
    keymap::Bind::{self, *},
    panels::SIDE,
};
use rune::{Key, KeyEvent, Tx};

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Range {
    // Sort by the line where the card is mounted.
    pub last: usize,
    pub first: usize,
}

impl Range {
    pub fn new(a: usize, b: usize) -> Self {
        Self {
            first: a.min(b),
            last: a.max(b),
        }
    }

    pub fn label(self) -> String {
        if self.first == self.last {
            (self.first + 1).to_string()
        } else {
            format!("{}–{}", self.first + 1, self.last + 1)
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Note {
    pub range: Range,
    pub index: usize,
}

impl Note {
    pub fn key(self) -> String {
        format!(
            "plan-comment-{}-{}-{}",
            self.range.first, self.range.last, self.index
        )
    }

    pub fn on(line: usize) -> std::ops::RangeInclusive<Self> {
        Self {
            range: Range::new(0, line),
            index: 0,
        }..=Self {
            range: Range::new(line, line),
            index: usize::MAX,
        }
    }
}

#[derive(Clone, Copy, Default)]
pub(super) enum Selection {
    #[default]
    None,
    Cursor(usize),
    Visual {
        anchor: usize,
        cursor: usize,
    },
    Comment(Note),
}

// As in packages/desktop/apps/desktop/src/plugin_host/native/diff/keyboard.rs,
// copying an excerpt leaves the navigation target intact.
#[derive(Clone, Copy)]
pub(super) enum TextSelection {
    None,
    Selected { range: Range, backward: bool },
}

impl TextSelection {
    pub fn range(self) -> Option<Range> {
        match self {
            Self::Selected { range, .. } => Some(range),
            Self::None => None,
        }
    }

    pub fn endpoint(self) -> Option<usize> {
        match self {
            Self::Selected { range, backward } => {
                Some(if backward { range.first } else { range.last })
            }
            Self::None => None,
        }
    }
}

impl Selection {
    pub fn cursor(self) -> Option<usize> {
        match self {
            Self::None => None,
            Self::Cursor(n) | Self::Visual { cursor: n, .. } => Some(n),
            Self::Comment(note) => Some(note.range.last),
        }
    }

    pub fn reference(self) -> Option<Range> {
        match self {
            Self::Visual { anchor, cursor } => Some(Range::new(anchor, cursor)),
            Self::Comment(note) => Some(note.range),
            _ => None,
        }
    }

    pub fn selected(self, note: Note) -> bool {
        matches!(self, Self::Comment(id) if id == note)
    }
}

impl Review {
    pub fn cursor(&self) -> Option<usize> {
        match &self.phase {
            Phase::Editing(draft) => Some(draft.line()),
            _ => self.selection.cursor().or_else(|| self.text.endpoint()),
        }
    }

    pub fn reference(&self) -> Option<Range> {
        match &self.phase {
            Phase::Editing(draft) => Some(draft.note.range),
            _ => self.selection.reference().or_else(|| self.text.range()),
        }
    }

    pub fn comment_range(&self, line: usize) -> Range {
        let contains = |r: &Range| (r.first..=r.last).contains(&line);
        if let Some(range) = self.text.range().filter(contains) {
            return range;
        }
        if let Selection::Visual { anchor, cursor } = self.selection {
            let range = Range::new(anchor, cursor);
            if contains(&range) {
                return range;
            }
        }
        Range::new(line, line)
    }

    pub fn next_note(&self, range: Range) -> Note {
        let start = Note { range, index: 0 };
        let end = Note {
            range,
            index: usize::MAX,
        };
        self.notes
            .range(start..=end)
            .next_back()
            .map_or(start, |(id, _)| Note {
                range,
                index: id.index + 1,
            })
    }

    fn movement(&self, bind: Bind) -> Selection {
        let last = self.lines.len() as usize - 1;
        let current = self.selection.cursor();
        let cursor = match bind {
            ReviewFirst => 0,
            ReviewLast => last,
            ReviewVisual => {
                let cursor = current.unwrap_or(0);
                return match self.selection {
                    Selection::Visual { .. } => Selection::Cursor(cursor),
                    _ => Selection::Visual {
                        anchor: cursor,
                        cursor,
                    },
                };
            }
            ReviewNext | ReviewPrevious if !matches!(self.selection, Selection::Visual { .. }) => {
                // In a plan there are no diff hunks. Visit each line and
                // its comments in reading order, including stacked notes.
                let forward = bind == ReviewNext;
                let here = current.unwrap_or(0);
                if current.is_some() {
                    let mut notes = self.notes.range(Note::on(here));
                    if forward {
                        if let Some((&id, _)) = notes.find(
                            |&(&id, _)| !matches!(self.selection, Selection::Comment(n) if n >= id),
                        ) {
                            return Selection::Comment(id);
                        }
                    } else if let Selection::Comment(n) = self.selection {
                        return notes
                            .rfind(|&(&id, _)| id < n)
                            .map_or(Selection::Cursor(here), |(&id, _)| Selection::Comment(id));
                    }
                }
                if forward && current == Some(last) {
                    return self.selection;
                }
                let line = if forward {
                    current.map_or(0, |n| n + 1)
                } else {
                    here.saturating_sub(1)
                };
                if !forward
                    && here > 0
                    && let Some((&id, _)) = self.notes.range(Note::on(line)).next_back()
                {
                    return Selection::Comment(id);
                }
                line
            }
            ReviewUp | ReviewPrevious => current.unwrap_or(0).saturating_sub(1),
            _ => current.map_or(0, |line| (line + 1).min(last)),
        };
        match self.selection {
            Selection::Visual { anchor, .. } => Selection::Visual { anchor, cursor },
            _ => Selection::Cursor(cursor),
        }
    }

    fn action(&self, bind: Bind) -> Option<Action> {
        let line = self.selection.cursor().unwrap_or(0);
        match bind {
            ReviewClear if self.text.range().is_some() => Some(Action::Select(self.selection)),
            ReviewClear if matches!(self.selection, Selection::None) => None,
            ReviewClear => Some(Action::Select(Selection::None)),
            ReviewComment => {
                let line = self.text.endpoint().unwrap_or(line);
                Some(Action::Add(self.comment_range(line), line))
            }
            ReviewCommentContext => Some(match self.selection {
                Selection::Comment(n) => Action::FollowUp(n),
                _ => Action::Add(Range::new(0, self.lines.len() as usize - 1), line),
            }),
            ReviewEdit | ReviewMenu => match self.selection {
                Selection::Comment(n) => Some(if bind == ReviewEdit {
                    Action::Edit(n)
                } else {
                    Action::Menu(n)
                }),
                _ => None,
            },
            _ => Some(Action::Navigate(self.movement(bind))),
        }
    }
}

fn keyboard_target(app: &App) -> Option<(Session, &Review)> {
    let reviews = &app.kernel.slots.untracked(&REVIEWS).sessions;
    if reviews.is_empty() || app.composer.focused || app.settings_open() || app.find_focused() {
        return None;
    }
    if app.narrow() {
        if app.narrow_view() != TAB {
            return None;
        }
    } else {
        let side = app.kernel.slots.untracked(&SIDE);
        let pane = side.active_pane_focus;
        if !side.focus.is_focused()
            || app.pane_shown_tab(pane).as_deref() != Some(TAB)
            || app
                .shown_new_tab(app.panel_session_id()?, pane, Some(TAB))
                .is_some()
        {
            return None;
        }
    }
    // packages/desktop/features/panels/src/state/resolve.rs uses the parent
    // for the strip and the displayed session for the panel's contents.
    let owner = key(app, app.active_session_id()?);
    let review = reviews.get(&owner)?;
    Some((owner, review))
}

pub(crate) fn keys_active(app: &App) -> bool {
    keyboard_target(app).is_some()
}

pub(crate) fn handle_key(app: &mut App, ev: &KeyEvent, tx: &mut Tx) -> bool {
    if tx.text_focused() {
        return false;
    }
    let Some((owner, review)) = keyboard_target(app) else {
        return false;
    };
    if !review.editable() || review.lines.is_empty() || crate::keys::covers_input(app) {
        return false;
    }
    let bind = if review.text.range().is_some()
        && ev.key == Key::Enter
        && ev.mods == rune::Mods::default()
    {
        ReviewComment
    } else if let Some(bind) = [
        ReviewPrevious,
        ReviewNext,
        ReviewUp,
        ReviewDown,
        ReviewFirst,
        ReviewLast,
        ReviewVisual,
        ReviewClear,
        ReviewComment,
        ReviewCommentContext,
        ReviewEdit,
        ReviewMenu,
    ]
    .into_iter()
    .find(|bind| bind.matches_tx(ev, tx))
    {
        bind
    } else {
        return false;
    };
    if tx.key_repeat() && !matches!(bind, ReviewPrevious | ReviewNext | ReviewUp | ReviewDown) {
        return true;
    }
    let Some(action) = review.action(bind) else {
        return false;
    };
    let id = review.id.clone();
    dispatch(app, &owner, &id, Event::Act(action), tx);
    true
}
