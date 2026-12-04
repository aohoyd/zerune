//! Plan notes appear alongside composer attachments (packages/app/src/composer/submit.ts).
//! Their immutable proposal owns both the inline annotation and the composer card.
use super::{Action, Event, Phase, REVIEWS, Review, Session, dispatch, key, shown};
use crate::{App, prompt_history::Entry};
use opencode_i18n::t;
use opencode_ui::palette::Pal;
use rune::{El, Tx, el, icon};

fn active(app: &App) -> Option<(Session, &Review)> {
    let owner = key(app, app.active_session_id()?);
    let review = app.kernel.slots.get(&REVIEWS).sessions.get(&owner)?;
    Some((owner, review))
}

fn reviewing(app: &App) -> bool {
    !app.kernel.slots.get(&crate::add_menu::ADD_MENU).shell()
        && !crate::dictation::is_active(app)
        && app.queue_editing().is_none()
}

pub(crate) fn send_ready(app: &App) -> Option<bool> {
    let (owner, review) = active(app)?;
    reviewing(app).then(|| {
        matches!(review.phase, Phase::Reading | Phase::Failed(_))
            && !app
                .kernel
                .slots
                .get(&crate::queue::QUEUE_OPS)
                .get(&owner.1)
                .is_some_and(|q| q.undoing())
    })
}

pub(crate) fn hint(app: &App) -> Option<&'static str> {
    let (_, review) = active(app)?;
    if !reviewing(app) {
        return None;
    }
    Some(match &review.phase {
        Phase::Sending => t!("rune.composer.planReview.sending"),
        Phase::Editing { .. } => t!("rune.composer.planReview.editing"),
        _ if !review.notes.is_empty() => t!("rune.composer.planReview.feedback"),
        _ => t!("rune.composer.planReview.implement"),
    })
}

pub(crate) fn submit_composer(app: &mut App, tx: &mut Tx) -> bool {
    let Some((owner, review)) = active(app) else {
        return false;
    };
    if !reviewing(app) {
        return false;
    }
    if !matches!(review.phase, Phase::Reading | Phase::Failed(_)) {
        return true;
    }
    let proposal = review.id.clone();
    // The local-agent gate takes one text answer. Never silently omit a draft attachment.
    if app.composer.pills().next().is_some()
        || app.composer_ext.attach.any()
        || !app.composer_ext.attach.context.is_empty()
        || !app.composer_ext.attach.uploads.is_empty()
        || app.kernel.slots.get(&crate::quote::QUOTE).any()
    {
        crate::status_toast::say(
            app,
            t!("rune.composer.planReview.attachments.title"),
            t!("rune.composer.planReview.attachments.description"),
        );
        return true;
    }
    dispatch(
        app,
        &owner,
        &proposal,
        Event::Submit(Entry::of(&app.composer)),
        tx,
    );
    true
}

pub(super) fn clear_delivered(app: &mut App, owner: &Session, draft: &Entry) {
    if draft.text.is_empty() {
        return;
    }
    if shown(app, owner) {
        if Entry::of(&app.composer) == *draft {
            app.composer.clear();
            crate::plugin_host::services::composer_state::on_composer_edit(app);
        }
    } else {
        if !super::can_update_parked(app, owner) {
            return;
        }
        let restore = app.kernel.slots.get(&crate::restore::RESTORE);
        let mut parked = restore.parked.get(&owner.1).cloned().unwrap_or_default();
        if restore.drafts.get(&owner.1) == Some(&draft.text) && parked.pills == draft.pills {
            parked.pills.clear();
            parked.caret = None;
            app.park_draft(owner.1.clone(), String::new(), parked);
        }
    }
}

pub(crate) fn cards(app: &App, p: &Pal) -> Vec<El> {
    let Some((owner, review)) = active(app) else {
        return vec![];
    };
    review
        .notes
        .iter()
        .map(|(&line, body)| {
            let label = t!("rune.composer.planReview.line", line = line + 1);
            let card = session_view::composer::attachments::context_card(
                p,
                body,
                icon(rune_theme_opencode::file_icons::file("plan.md"), 12.0),
                label.clone(),
            )
            .help(body.clone());
            let mut chip = el()
                .key(format!("plan-note-{}-{line}", review.id))
                .hover_group()
                .child(card);
            if matches!(review.phase, Phase::Reading | Phase::Failed(_)) {
                let owner = owner.clone();
                let proposal = review.id.clone();
                chip = chip.child(session_view::composer::attachments::remove_button(
                    p,
                    &label,
                    160.0,
                    move |app: &mut App| {
                        if let Some(review) = app
                            .kernel
                            .slots
                            .get_mut(&REVIEWS)
                            .sessions
                            .get_mut(&owner)
                            .filter(|r| r.id == proposal)
                        {
                            review.step(Event::Act(Action::Remove(line)));
                        }
                    },
                ));
            }
            chip
        })
        .collect()
}
