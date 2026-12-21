//! A manual fold may hide the open descendant until navigation changes.
use super::super::{
    model::{SubagentAction, SubagentView},
    subagents,
};
use crate::{App, Route};
use opencode_kernel::Slot;

#[derive(Default)]
enum State {
    #[default]
    Following,
    Folded {
        route: Route,
        parent: Box<str>,
    },
}

enum Event<'a> {
    Navigate(&'a Route),
    Toggle(&'a Route, &'a str, SubagentView),
}

fn step(state: &mut State, event: Event<'_>) -> bool {
    match event {
        Event::Navigate(route) if matches!(state,State::Folded{route:old,..} if old!=route) => {
            *state = State::Following;
            true
        }
        Event::Navigate(_) => false,
        Event::Toggle(route, parent, next) => {
            *state = if next.folded() {
                State::Folded {
                    route: route.clone(),
                    parent: parent.into(),
                }
            } else {
                State::Following
            };
            true
        }
    }
}
static DISCLOSURE: Slot<State> = Slot::new();

pub(in super::super) fn route_changed(s: &mut App) -> bool {
    if let Some(State::Folded { route, .. }) = s.kernel.slots.try_untracked(&DISCLOSURE)
        && route != rune::Tracked::untracked(&s.route)
    {
        return step(s.kernel.slots.get_or_default(&DISCLOSURE), Event::Navigate(&s.route));
    }
    false
}

pub(super) fn folded_parent<'a>(s: &'a App, id: &str) -> Option<&'a str> {
    if let Some(State::Folded { route, parent }) = s.kernel.slots.try_untracked(&DISCLOSURE)
        && route == rune::Tracked::untracked(&s.route)
        && matches!(route,Route::Session{id:current,..} if current==id)
    {
        return Some(parent);
    }
    None
}

pub(in super::super) fn toggle(s: &mut App, key: &str, view: SubagentView) {
    let next = view.step(SubagentAction::ToggleBranch);
    if s.settings.new_navigation.projects()
        && let Some((server, parent)) = key.split_once('\0')
        && let Route::Session { server: owner, id } = &*s.route
        && owner.as_str() == server
        && s.ancestors(id).skip(1).any(|p| p == parent)
    {
        step(
            s.kernel.slots.get_or_default(&DISCLOSURE),
            Event::Toggle(&s.route, parent, next),
        );
    }
    subagents::set(s, key, next);
    #[cfg(not(target_arch = "wasm32"))]
    if next == SubagentView::All
        && let Some((server, parent)) = key.split_once('\0')
        && server == crate::servers::runtime::active(s).as_str()
    {
        crate::session::agents::request_children(s, parent);
    }
}
