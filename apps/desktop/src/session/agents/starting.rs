//! Local equivalent of packages/desktop/crates/opencode-runtime/src/machines/new_session.rs.
//! A workspace start owns its first prompt while the composer holds the next draft.
use super::{STATE, attachments::Draft};
use crate::{App, Route};
use opencode_i18n::t;
use rune::{El, Tracked, row, text};
use session_view::style::{UI, activity_ring};

pub(super) struct Submission {
    pub draft: Draft,
    state: State,
}

enum State {
    Sending,
    Creating,
    Starting,
}

pub(super) enum Event {
    WorkspaceReady,
    Accepted,
    Failed,
}

enum Effect {
    None,
    Consume,
    Acknowledge,
    Restore,
}

impl Submission {
    pub fn begin(s: &mut App, draft: Draft, worktree: bool) -> Self {
        let state = if worktree {
            // Inline files can arrive and be sent before the next draft persistence tick.
            if !s.composer_ext.attach.files.is_empty() && s.persists() {
                crate::restore::poll_draft_files(s);
            }
            s.kernel.slots.untracked(&crate::restore::RESTORE).note_parked_drafts_changed();
            s.composer.clear();
            let a = &mut s.composer_ext.attach;
            a.files.clear();
            a.paths.clear();
            a.context.clear();
            let _ = s.kernel.slots.get_mut(&crate::quote::QUOTE).take();
            crate::plugin_host::services::composer_state::on_composer_edit(s);
            State::Creating
        } else {
            State::Sending
        };
        Self { draft, state }
    }

    fn step(&mut self, event: Event) -> Effect {
        match (&self.state, event) {
            (State::Creating, Event::WorkspaceReady) => {
                self.state = State::Starting;
                Effect::None
            }
            (_, Event::WorkspaceReady) | (State::Sending, Event::Failed) => Effect::None,
            (State::Sending, Event::Accepted) => Effect::Consume,
            (_, Event::Accepted) => Effect::Acknowledge,
            (_, Event::Failed) => Effect::Restore,
        }
    }

    pub fn ready(&mut self) {
        self.step(Event::WorkspaceReady);
    }

    pub fn finish(mut self, s: &mut App, scope: &str, event: Event) {
        let effect = self.step(event);
        if matches!(effect, Effect::Acknowledge | Effect::Restore) {
            s.kernel.slots.untracked(&crate::restore::RESTORE).note_parked_drafts_changed();
        }
        match effect {
            Effect::None => return,
            Effect::Consume => self.draft.accepted(s, scope),
            Effect::Acknowledge => self.draft.acknowledge(s, scope),
            Effect::Restore => return self.draft.restore_workspace(s, scope),
        }
        // Match packages/desktop/apps/desktop/src/session/composer/prompt_history.rs.
        // By the time the engine accepts, the composer may hold a different draft.
        if !self.draft.entry.text.is_empty() {
            crate::model_prefs::ensure_prompt_history(s);
            s.kernel.slots.get_mut(&crate::prompt_history::PROMPTS).add(self.draft.entry, false);
        }
    }
}

pub(crate) fn draft_keys(s: &App) -> Vec<(&str, &str)> {
    let Some(state) = s.kernel.slots.try_untracked(&STATE) else { return Vec::new() };
    state.submitting.iter()
        .filter(|(_, pending)| !matches!(pending.state, State::Sending))
        .map(|(key, pending)| (key.as_str(), pending.draft.message.as_str()))
        .collect()
}

fn workspace<'a>(s: &'a App, id: &str) -> Option<&'a Submission> {
    let pending = s.kernel.slots.try_untracked(&STATE)?.submitting.get(id)?;
    (!matches!(pending.state, State::Sending)).then_some(pending)
}

impl App {
    // Like the pending row in packages/desktop/crates/opencode-runtime/src/machines/new_session.rs,
    // the draft still owns its first prompt while the composer holds a follow-up.
    pub(crate) fn pending_draft_text(&self, id: &str) -> Option<&str> {
        Some(&workspace(self, id)?.draft.entry.text)
    }
}

pub(crate) fn snapshot(s: &App, id: &str) -> Option<(String, crate::restore::Parked)> {
    Some(workspace(s, id)?.draft.clone().workspace_snapshot(s, id))
}

fn current(s: &App) -> Option<&Submission> {
    let Route::Draft(id) = Tracked::untracked(&s.route) else {
        return None;
    };
    workspace(s, id)
}

// Two drafts can be creating worktrees at once. The message owns the preview
// even when both rows have the same localized status.
pub(crate) fn progress_stamp(s: &App) -> Option<(&'static str, &str)> {
    let pending = current(s)?;
    let title = match pending.state {
        State::Creating => t!("session.new.worktree.creating"),
        State::Starting => t!("session.new.starting"),
        State::Sending => return None,
    };
    Some((title, &pending.draft.message))
}

pub(crate) fn status(s: &App) -> Option<&'static str> {
    progress_stamp(s).map(|(title, _)| title)
}

pub(crate) fn progress(s: &App, p: &crate::palette::Pal) -> Option<El> {
    let title = status(s)?;
    let prompt = current(s)?
        .draft
        .entry
        .text
        .lines()
        .next()
        .unwrap_or_default();
    Some(
        row()
            .key("location")
            .w_full()
            .min_h(36.0)
            .px(8.0)
            .center_y()
            .gap(8.0)
            .role("status")
            .busy(true)
            .label_static(title)
            .child(activity_ring(p))
            .child(text(title).font(UI).color(p.text))
            .child(
                text(prompt.chars().take(140).collect::<String>())
                    .font(UI)
                    .color(p.muted)
                    .shrink()
                    .min_w(0.0)
                    .truncate_fade(),
            ),
    )
}
