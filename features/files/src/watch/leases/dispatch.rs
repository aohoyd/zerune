//! Share the server's watch across windows. During a write, keep only the latest
//! pending operation for this address and run it after the current response.
use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};

use opencode_kit::client::Server;
use opencode_search::query::percent_encode;
use serde_json::json;

use super::{Address, Registration};
use std::sync::Weak;

pub(super) enum Event { Acquire, Renew, Release, Answered }

enum Method { Post(Vec<Weak<Registration>>), Delete }

#[derive(Default)]
enum Flight {
    #[default]
    Ready,
    Sending,
    Queued(Server, Method),
}

#[derive(Default)]
struct Lease {
    windows: usize,
    flight: Flight,
}

impl Lease {
    fn step(&mut self, server: &Server, event: Event, notice: Option<Weak<Registration>>) -> Option<(Server, Method)> {
        let mut method = match event {
            Event::Acquire => {
                self.windows += 1;
                if self.windows > 1 && notice.is_none() { return None; }
                Method::Post(notice.into_iter().collect())
            }
            Event::Renew => Method::Post(notice.into_iter().collect()),
            Event::Release => {
                self.windows -= 1;
                if self.windows > 0 { return None; }
                Method::Delete
            }
            Event::Answered => {
                return match std::mem::take(&mut self.flight) {
                    Flight::Queued(next, method) => {
                        self.flight = Flight::Sending;
                        Some((next, method))
                    }
                    _ => None,
                };
            }
        };
        match self.flight {
            Flight::Ready => {
                self.flight = Flight::Sending;
                Some((server.clone(), method))
            }
            _ => {
                if let (Flight::Queued(_, Method::Post(previous)), Method::Post(next)) = (&mut self.flight, &mut method) {
                    previous.retain(|p| p.strong_count() > 0 && !next.iter().any(|n| n.ptr_eq(p)));
                    next.append(previous);
                }
                self.flight = Flight::Queued(server.clone(), method);
                None
            }
        }
    }
}

static LEASES: LazyLock<Mutex<HashMap<Address, Lease>>> = LazyLock::new(Default::default);

fn advance(key: &Address, server: &Server, event: Event, notice: Option<Weak<Registration>>) -> Option<(Server, Method)> {
    let mut leases = LEASES.lock().unwrap_or_else(|e| e.into_inner());
    let lease = leases.entry(key.clone()).or_default();
    let next = lease.step(server, event, notice);
    if lease.windows == 0 && matches!(lease.flight, Flight::Ready) { leases.remove(key); }
    next
}

pub(super) fn send(server: &Server, key: Address, event: Event, notice: Option<Weak<Registration>>) {
    let Some(mut request) = advance(&key, server, event, notice) else { return };
    let worker_key = key.clone();
    if opencode_kit::async_task::spawn_async("file-watch", async move {
        let key = worker_key;
        let url = format!("/api/experimental/fs/watch?location%5Bdirectory%5D={}", percent_encode(&key.directory));
        loop {
            let method = match &request.1 { Method::Post(_) => "POST", Method::Delete => "DELETE" };
            if request.0.write(method, &url, Some(json!({ "path": key.path }))).await.is_ok()
                && let Method::Post(notices) = request.1
            {
                for notice in notices.into_iter().filter_map(|n| n.upgrade()) { notice.confirm(); }
            }
            let Some(next) = advance(&key, &request.0, Event::Answered, None) else { break };
            request = next;
        }
    }).is_err() {
        let mut leases = LEASES.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(lease) = leases.get_mut(&key) {
            lease.flight = Flight::Ready;
            if lease.windows == 0 { leases.remove(&key); }
        }
    }
}
