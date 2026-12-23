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
        review.editable()
            && !crate::queue::QueueHost::queue_ops(app)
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
        Phase::Editing(_) => t!("rune.composer.planReview.editing"),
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
    if !review.editable() {
        return true;
    }
    let proposal = review.id.clone();
    // The local-agent gate takes one text answer. Never silently omit a draft attachment.
    if app.composer.pills().next().is_some()
        || app.composer_ext.attach.any()
        || !app.composer_ext.attach.context.is_empty()
        || app.composer_ext.attach.has_pending_uploads_for(&owner.0, Some(&owner.1))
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
        let key = opencode_kit::servers::TabKey::session(owner.0.clone(), &owner.1).composer_key();
        let restore = app.kernel.slots.get(&crate::restore::RESTORE);
        let mut parked = restore.parked.get(&key).cloned().unwrap_or_default();
        if restore.draft_text_owned(&key).as_ref() == Some(&draft.text) && parked.pills == draft.pills {
            parked.pills.clear();
            parked.caret = None;
            app.park_draft(key, String::new(), parked);
        }
    }
}

pub(crate) fn cards(app: &App, p: &Pal) -> Vec<El> {
    let Some((owner, review)) = active(app) else {
        return vec![];
    };
    let target = (review.editable() && !review.notes.is_empty())
        .then(|| super::view::Target::new(owner, &review.id));
    review
        .notes
        .iter()
        .map(|(&note, body)| {
            let label = if note.range.first == note.range.last {
                t!("rune.composer.planReview.line", line = note.range.first + 1)
            } else {
                t!("rune.composer.planReview.lines", lines = note.range.label())
            };
            let card = session_view::composer::attachments::context_card(
                p,
                body,
                icon(rune_theme_opencode::file_icons::file("plan.md"), 12.0),
                label.clone(),
            )
            .help(body.clone());
            let mut chip = el()
                .key(format!("plan-note-{}-{}", review.id, note.key()))
                .hover_group()
                .child(card);
            if let Some(target) = &target {
                let owner = target.owner.clone();
                let proposal = target.proposal.clone();
                let target = target.clone();
                chip = chip.on_press(move |app: &mut App, tx: &mut Tx| {
                    if !shown(app, &target.owner) {
                        return;
                    }
                    if app.narrow() {
                        app.select_narrow_view(&target.owner.1, super::TAB, tx);
                    } else {
                        app.open_side_tab_for_session(
                            &target.owner.1,
                            super::TAB,
                            None,
                            false,
                            false,
                        );
                    }
                    target.act(app, Action::Navigate(super::Selection::Comment(note)), tx);
                });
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
                            .get_mut(&*owner)
                            .filter(|r| r.id == proposal.as_ref())
                        {
                            review.step(Event::Act(Action::Remove(note)));
                        }
                    },
                ));
            }
            chip
        })
        .collect()
}
