//! Watch local checkouts independently of which server or harness has focus.
use super::{connection, Link, LinkEffect, LinkEvent};
use crate::{App, Source};
use crate::session::inbox::branches::requests::{SubscriptionInputs, WATCHES, retained_dirs};

pub(super) static LINK: opencode_kernel::Slot<std::cell::RefCell<Link>> = opencode_kernel::Slot::new();
use rune::Tx;
use std::{path::Path, time::Duration};

const RETRY: rune::WakeKey = rune::WakeKey::new(u64::from_be_bytes(*b"ag-watch"));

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
    let activity = s.kernel.slots.get(&super::watch_activity::ACTIVITY).borrow();
    let inbox = s.sidebar_inbox.state_tracked();
    let inputs = SubscriptionInputs {
        tabs: (rune::Tracked::id(&s.tabs), rune::Tracked::version(&s.tabs)),
        sessions: (rune::Tracked::id(&s.sessions), rune::Tracked::version(&s.sessions)),
        source: (rune::Tracked::id(&s.source), rune::Tracked::version(&s.source)),
        server: crate::servers::runtime::active(s).clone(),
        sidecar: crate::servers::runtime::sidecar_stamp(),
        activity: activity.revision(),
        inbox: (rune::Tracked::id(inbox), rune::Tracked::version(inbox)),
    };
    let mut watches = s.kernel.slots.get(&WATCHES).borrow_mut();
    let active = s.active_session_id().and_then(|id| s.session_untracked(id));
    let target = active.and_then(|info| watches.request(&info.directory)?.target.clone());
    let (revision, subscriptions) = watches.subscribe(inputs, || {
        activity.sessions().map(|(_, _, dir)| dir).filter(|dir| Path::new(dir).is_absolute())
            .map(str::to_owned).collect()
    }, || retained_dirs(s));
    let mut cell = s.kernel.slots.get(&LINK).borrow_mut();
    let link = &mut *cell;
    if subscriptions.is_empty() {
        if matches!(link, Link::RetryAt(_)) { tx.cancel_wake(RETRY); }
        link.step(LinkEvent::Idle);
    } else {
        match link.poll(now) {
            LinkEffect::Probe => match connection::watch((*s.waker).clone()) {
                Ok(c) => link.step(LinkEvent::Connected(c)),
                Err(_) => {
                    link.step(LinkEvent::Retry(now + 5.0));
                    tx.wake_at_key(RETRY, now + 5.0);
                }
            },
            LinkEffect::Wait(at) => tx.wake_at_key(RETRY, at),
            LinkEffect::None => {}
        }
        if let Link::Online(c) = link {
            c.watch_checkouts(revision, subscriptions);
        }
    }

    let mut changed = false;
    if let Link::Online(c) = link {
        const BATCH: usize = 512;
        for (index, msg) in c.events.try_iter().take(BATCH).enumerate() {
            if msg["disconnected"] == true {
                watches.disconnected();
                link.step(LinkEvent::Retry(now + 1.0));
                tx.wake_at_key(RETRY, now + 1.0);
                changed = true;
                break;
            }
            changed |= watches.received(&msg["checkoutSnapshot"]);
            if index + 1 == BATCH { tx.wake_after(Duration::ZERO); }
        }
    }
    changed |= watches.poll(s);
    let update = active.filter(|info| {
        // A new publication can change the request number or title without changing its base.
        let current = watches.request(&info.directory).and_then(|r| r.target.as_ref());
        current.map(std::sync::Arc::as_ptr) != target.as_ref().map(std::sync::Arc::as_ptr)
    }).map(|info| info.id.to_string());
    drop(watches);
    drop(cell);
    drop(activity);
    // Forge discovery can finish after the branch picker has already opened.
    if let Some(sid) = update {
        crate::review::branch::refs_changed(s, &sid);
    }
    if changed { s.kernel.slots.touch(&WATCHES); }
    changed
}
