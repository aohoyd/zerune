//! Visible checkout watches. Each lookup owns its reply channel, so dropping a watch
//! also discards late results after navigation or a branch change.
use super::forge::{self, Identity, Page, Request, Search};
use opencode_servers::home::same_directory_key;
use std::collections::HashMap;
use std::sync::{Arc, mpsc};
use std::time::Duration;

#[derive(Default)]
pub(crate) struct Watches {
    visible: HashMap<String, String>,
    entries: HashMap<String, Watch>,
    // Outlive hidden or invalidated watches until their worker actually exits.
    workers: HashMap<String, Arc<()>>,
}

#[derive(Default)]
struct Watch {
    known: Option<(Identity, Option<Request>)>,
    phase: Phase,
}

#[derive(Default)]
enum Phase {
    #[default]
    Due,
    Loading {
        replies: mpsc::Receiver<Event>,
        delay: f64,
    },
    Waiting {
        until: f64,
        delay: f64,
        resume: Option<(Identity, Search)>,
    },
}

enum Event {
    Start(mpsc::Receiver<Event>),
    Identified { branch: Option<String>, id: Option<Identity> },
    Finished(Result<Option<Request>, ()>),
    Resume {
        id: Identity,
        search: Search,
        result: Result<(), ()>,
    },
    CheckoutChanged,
}

impl Watch {
    fn step(&mut self, event: Event, now: f64) -> bool {
        match (&self.phase, event) {
            (Phase::Due | Phase::Waiting { .. }, Event::Start(replies)) => {
                let delay = match self.phase {
                    Phase::Waiting { delay, .. } => delay,
                    _ => 30.0,
                };
                self.phase = Phase::Loading { replies, delay };
                false
            }
            (Phase::Loading { .. }, Event::Identified { id, .. }) => {
                if self.known.as_ref().map(|(key, _)| key) == id.as_ref() {
                    return false;
                }
                self.known = id.map(|key| (key, None));
                true
            }
            (Phase::Loading { .. }, Event::CheckoutChanged) => {
                self.phase = Phase::Due;
                self.known = None;
                true
            }
            (Phase::Loading { delay, .. }, Event::Resume { id, search, result }) => {
                let retry = if result.is_err() {
                    (delay * 2.0).min(900.0)
                } else {
                    30.0
                };
                self.phase = Phase::Waiting {
                    until: now + if result.is_ok() { 0.05 } else { retry },
                    delay: retry,
                    resume: Some((id, search)),
                };
                false
            }
            (Phase::Loading { delay, .. }, Event::Finished(result)) => {
                let next = if result.is_ok() {
                    30.0
                } else {
                    (delay * 2.0).min(900.0)
                };
                self.phase = Phase::Waiting {
                    until: now + next,
                    delay: next,
                    resume: None,
                };
                if let (Ok(request), Some((_, previous))) = (result, &mut self.known) {
                    if *previous != request {
                        *previous = request;
                        return true;
                    }
                }
                false
            }
            _ => false,
        }
    }
}

impl Watches {
    pub(crate) fn begin_view(&mut self) {
        self.visible.clear();
    }

    pub(crate) fn badge(&mut self, dir: &str, wake: Option<&rune::Waker>) -> Option<&Request> {
        if !std::path::Path::new(dir).is_absolute() {
            return None;
        }
        let key = same_directory_key(dir);
        let watch = self.entries.get(&key);
        if let std::collections::hash_map::Entry::Vacant(slot) = self.visible.entry(key) {
            slot.insert(dir.into());
            if watch.is_none() && let Some(wake) = wake {
                wake();
            }
        }
        let (_, value) = watch?.known.as_ref()?;
        value.as_ref()
    }

    pub(super) fn invalidate(&mut self, dir: &str) {
        self.entries.remove(&same_directory_key(dir));
    }

    pub(super) fn poll(&mut self, now: f64, wake: Option<&rune::Waker>, tx: &mut rune::Tx, branches: &mut Vec<(String, Option<String>)>) -> bool {
        let dirs = &self.visible;
        self.entries.retain(|dir, _| dirs.contains_key(dir));
        self.workers.retain(|_, token| Arc::strong_count(token) > 1);
        let mut changed = false;
        let mut next_due: Option<f64> = None;
        let mut ready = Vec::new();
        for (key, dir) in dirs {
            let watch = self.entries.entry(key.clone()).or_default();
            while let Phase::Loading { replies, .. } = &watch.phase {
                let event = match replies.try_recv() {
                    Ok(event) => event,
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => Event::Finished(Err(())),
                };
                if let Event::Identified { branch, .. } = &event {
                    branches.push((dir.clone(), branch.clone()));
                }
                changed |= watch.step(event, now);
            }
            let due = match watch.phase {
                Phase::Loading { .. } => continue,
                Phase::Waiting { until, .. } if until > now => {
                    next_due = Some(next_due.unwrap_or(until).min(until));
                    continue;
                }
                Phase::Waiting { until, .. } => until,
                Phase::Due => f64::NEG_INFINITY,
            };
            if self.workers.len() < 4 && !self.workers.contains_key(key) {
                ready.push((due, key, dir));
            }
        }
        ready.sort_by(|a, b| a.0.total_cmp(&b.0));
        for (_, key, dir) in ready.into_iter().take(4 - self.workers.len()) {
            let watch = self
                .entries
                .get_mut(key)
                .expect("visible checkout was observed");
            let resume = match &mut watch.phase {
                Phase::Waiting { resume, .. } => resume.take(),
                _ => None,
            };
            let (send, replies) = mpsc::channel();
            watch.step(Event::Start(replies), now);
            let dir = dir.clone();
            let wake = wake.cloned();
            let token = Arc::new(());
            let worker = Arc::clone(&token);
            if rune::task::spawn("project-request", move || {
                let (branch, id) = forge::identify(&dir);
                if send.send(Event::Identified { branch, id: id.clone() }).is_ok() {
                    if let Some(w) = &wake {
                        w();
                    }
                    let reply = match id {
                        None => Event::Finished(Ok(None)),
                        Some(id) => {
                            let mut search = resume
                                .filter(|(prior, _)| prior == &id)
                                .map(|(_, search)| search)
                                .unwrap_or_default();
                            let page = search.page(&dir, &id);
                            if forge::identify(&dir).1.as_ref() != Some(&id) {
                                Event::CheckoutChanged
                            } else {
                                match page {
                                    Ok(Page::Done(request)) => Event::Finished(Ok(request)),
                                    Ok(Page::More) => Event::Resume {
                                        id,
                                        search,
                                        result: Ok(()),
                                    },
                                    Err(()) => Event::Resume {
                                        id,
                                        search,
                                        result: Err(()),
                                    },
                                }
                            }
                        }
                    };
                    let _ = send.send(reply);
                }
                drop(worker);
                if let Some(w) = wake {
                    w();
                }
            })
            .is_ok()
            {
                self.workers.insert(key.clone(), token);
            } else {
                changed |= watch.step(Event::Finished(Err(())), now);
                tx.wake_after(Duration::from_secs(30));
            }
        }
        if let Some(due) = next_due {
            tx.wake_after(Duration::from_secs_f64(due - now));
        }
        changed
    }
}
