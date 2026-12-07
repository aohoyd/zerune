//! Watch local checkouts independently of which server or harness has focus.
use super::{connection, Link, LinkEffect, LinkEvent};
use crate::{App, Source};
use crate::session::inbox::branches::requests::{SubscriptionInputs, WATCHES};

pub(super) static LINK: opencode_kernel::Slot<std::cell::RefCell<Link>> = opencode_kernel::Slot::new();
use rune::Tx;
use std::{collections::HashSet, path::Path, time::Duration};

pub(crate) fn local_tab(s: &App, server: &opencode_kit::servers::ServerKey) -> bool {
    let Source::Live {server: active, ..} = &*s.source else { return false };
    if server == crate::servers::runtime::active(s) {
        return active.is_local();
    }
    let Some(own) = crate::servers::runtime::own_server().filter(|s| s.is_local()) else { return false };
    server.is_sidecar() || opencode_servers::ServerConn::http_server(server.as_str())
        .is_some_and(|conn| conn.local(Some(&own.base)))
}

pub(super) fn poll(s: &mut App, now: f64, tx: &mut Tx) -> bool {
    if !matches!(&*s.source, Source::Live { .. }) || s.fixture_run.stage.is_some() {
        return false;
    }
    let panel = s.nav_surface() == crate::tabs::actions::NavSurface::ProjectPanel
        && s.shows_sidebar() && (*s.sidebar_open || s.peek_state().shown())
        && local_tab(s, crate::servers::runtime::active(s));
    let inputs = SubscriptionInputs {
        tabs: (rune::Tracked::id(&s.tabs), rune::Tracked::version(&s.tabs)),
        sessions: (rune::Tracked::id(&s.sessions), rune::Tracked::version(&s.sessions)),
        source: (rune::Tracked::id(&s.source), rune::Tracked::version(&s.source)),
        server: crate::servers::runtime::active(s).clone(),
        sidecar: crate::servers::runtime::sidecar_stamp(),
        panel,
    };
    let mut watches = s.kernel.slots.get(&WATCHES).borrow_mut();
    let (revision, subscriptions) = watches.subscribe(inputs, || {
        let mut dirs = HashSet::new();
        for tab in s.tabs.iter().filter(|t| !t.is_draft() && local_tab(s, &t.server)) {
            let dir = if tab.server == *crate::servers::runtime::active(s) {
                s.session(&tab.id).map(|i| i.directory.as_str()).unwrap_or(&tab.directory)
            } else {
                &tab.directory
            };
            if Path::new(dir).is_absolute() { dirs.insert(dir.to_owned()); }
        }
        dirs
    });
    let mut cell = s.kernel.slots.get(&LINK).borrow_mut();
    let link = &mut *cell;
    if subscriptions.is_empty() {
        *link = Link::Initial;
        return false;
    }
    match link.poll(now) {
        LinkEffect::Probe => match connection::watch((*s.waker).clone()) {
            Ok(c) => link.step(LinkEvent::Connected(c)),
            Err(_) => {
                link.step(LinkEvent::Retry(now + 5.0));
                tx.wake_after(Duration::from_secs(5));
            }
        },
        LinkEffect::Wait(at) => tx.wake_after(Duration::from_secs_f64(at - now)),
        LinkEffect::None => {}
    }
    let Link::Online(c) = link else { return false };
    c.watch_checkouts(revision, subscriptions);
    let mut changed = false;
    for msg in c.events.try_iter().take(512) {
        if msg["disconnected"] == true {
            watches.disconnected();
            link.step(LinkEvent::Retry(now + 1.0));
            tx.wake_after(Duration::from_secs(1));
            s.kernel.slots.touch(&WATCHES);
            return true;
        }
        changed |= watches.received(&msg["checkoutSnapshot"]);
        tx.wake_after(Duration::ZERO);
    }
    changed |= watches.poll(s.waker.as_ref());
    drop(watches);
    if changed { s.kernel.slots.touch(&WATCHES); }
    changed
}
