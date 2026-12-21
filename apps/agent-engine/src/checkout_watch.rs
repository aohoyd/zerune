//! Transient checkout subscriptions belong to a desktop bridge connection.
//! They disappear with its stdin and never enter the durable agent journal.
mod paths;

use crate::checkout_watch::paths::Paths;
use notify::{EventKind, Watcher};
use rune_vcs::Checkout;
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};
use tokio::sync::{Notify, watch};

type Desired = BTreeMap<String, u64>;

#[derive(Clone, PartialEq)]
enum Snapshot {
    Reading,
    Ready(Option<Checkout>),
}

struct Subscription {
    root: PathBuf,
    generation: u64,
    snapshots: watch::Receiver<Snapshot>,
}

struct Root {
    snapshots: watch::Receiver<Snapshot>,
    stop: Arc<AtomicBool>,
    wake: mpsc::SyncSender<()>,
}

impl Drop for Root {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        let _ = self.wake.try_send(());
    }
}

#[derive(Default)]
pub(super) struct Subscriptions {
    desired: Desired,
    roots: HashMap<PathBuf, Root>,
    subscriptions: BTreeMap<String, Subscription>,
    next_discovery: Option<Instant>,
    changed: Arc<Notify>,
}

impl Subscriptions {
    pub async fn changed(&self) {
        self.changed.notified().await;
    }

    pub fn replace(&mut self, value: &Value) -> anyhow::Result<()> {
        let desired = serde_json::from_value(value.clone())?;
        if self.desired != desired {
            self.desired = desired;
            self.discover();
            self.changed.notify_one();
        }
        Ok(())
    }

    fn discover(&mut self) {
        self.subscriptions
            .retain(|dir, _| self.desired.contains_key(dir));
        for (dir, &generation) in &self.desired {
            let path = Path::new(dir);
            let root = path
                .canonicalize()
                .map(|resolved| {
                    resolved
                        .ancestors()
                        .find(|p| p.join(".git").exists() || p.join(".jj").exists())
                        .unwrap_or(&resolved)
                        .to_owned()
                })
                .unwrap_or_else(|_| path.to_owned());
            if self
                .subscriptions
                .get(dir)
                .is_some_and(|s| s.root == root && s.generation == generation)
            {
                continue;
            }
            let mut snapshots = self
                .roots
                .entry(root.clone())
                .or_insert_with(|| start(&root, self.changed.clone()))
                .snapshots
                .clone();
            snapshots.mark_changed();
            self.subscriptions.insert(
                dir.clone(),
                Subscription {
                    root,
                    generation,
                    snapshots,
                },
            );
        }
        self.roots
            .retain(|root, _| self.subscriptions.values().any(|s| &s.root == root));
        self.next_discovery =
            (!self.desired.is_empty()).then(|| Instant::now() + Duration::from_secs(30));
    }

    pub fn publish(&mut self, out: &mut impl Write) -> io::Result<bool> {
        if self.desired.is_empty() {
            return Ok(false);
        }
        if self.next_discovery.is_some_and(|at| Instant::now() >= at) {
            self.discover();
        }
        let mut wrote = false;
        for (dir, subscription) in &mut self.subscriptions {
            if subscription.snapshots.has_changed().unwrap_or(false)
                && let Snapshot::Ready(checkout) = &*subscription.snapshots.borrow_and_update()
            {
                writeln!(
                    out,
                    "{}",
                    json!({"checkoutSnapshot":{
                        "directory":dir, "generation":subscription.generation, "checkout":checkout
                    }})
                )?;
                wrote = true;
            }
        }
        Ok(wrote)
    }
}

fn start(root: &Path, changed: Arc<Notify>) -> Root {
    let (wake, events) = mpsc::sync_channel(1);
    let (publication, snapshots) = watch::channel(Snapshot::Reading);
    let stop = Arc::new(AtomicBool::new(false));
    let root = root.to_owned();
    let done = stop.clone();
    let signal = wake.clone();
    std::thread::spawn(move || {
        let mut installed = None;
        let rescan = Arc::new(AtomicBool::new(false));
        let mut rearm_at = Instant::now();
        while !done.load(Ordering::Acquire) {
            let started = Instant::now();
            let mut inspection = rune_vcs::inspect(&root).ok().flatten();
            let paths = Paths::new(&root, inspection.as_ref());
            if rescan.swap(false, Ordering::AcqRel)
                || started >= rearm_at
                || installed.as_ref().is_none_or(|(old, _)| old != &paths)
            {
                rearm_at = started + Duration::from_secs(90);
                installed =
                    install(&paths, &signal, rescan.clone()).map(|watcher| (paths, watcher));
                // A switch can race discovery and watch installation. Publish the reread.
                inspection = rune_vcs::inspect(&root).ok().flatten();
                if installed
                    .as_ref()
                    .is_some_and(|(paths, _)| paths != &Paths::new(&root, inspection.as_ref()))
                {
                    let _ = signal.try_send(());
                }
            }
            let check_files = inspection.as_ref().is_some_and(|i| i.observe_files);
            let snapshot = Snapshot::Ready(inspection.map(|i| i.checkout));
            if publication.send_if_modified(|old| {
                if old == &snapshot {
                    return false;
                }
                *old = snapshot;
                true
            }) {
                changed.notify_one();
            }
            let retry = if installed.is_none() {
                Duration::from_secs(3)
            } else {
                let until_rearm = rearm_at.saturating_duration_since(Instant::now());
                if check_files {
                    // jj's parent-bookmark fallback depends on actual working-copy cleanliness.
                    // Recheck at a bounded duty cycle, without watching build or VCS object trees.
                    let interval = (started.elapsed() * 20)
                        .clamp(Duration::from_secs(5), Duration::from_secs(90));
                    interval.min(until_rearm)
                } else {
                    until_rearm
                }
            };
            match events.recv_timeout(retry) {
                Ok(()) if !done.load(Ordering::Acquire) => {
                    // A fixed delay bounds reread latency even with a continuous event stream.
                    std::thread::sleep(Duration::from_millis(75));
                    let _ = events.try_recv();
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                _ => break,
            }
        }
    });
    Root {
        snapshots,
        stop,
        wake,
    }
}

fn install(
    paths: &Paths,
    signal: &mpsc::SyncSender<()>,
    rescan: Arc<AtomicBool>,
) -> Option<notify::RecommendedWatcher> {
    let filter = paths.clone();
    let signal = signal.clone();
    let mut watcher = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
        let relevant = match event {
            Ok(event) if !event.need_rescan() => {
                !matches!(event.kind, EventKind::Access(_))
                    && event.paths.iter().any(|path| filter.relevant(path))
            }
            _ => {
                rescan.store(true, Ordering::Release);
                true
            }
        };
        if relevant {
            let _ = signal.try_send(());
        }
    })
    .ok()?;
    for (path, mode) in paths.registrations() {
        watcher.watch(&path, mode).ok()?;
    }
    Some(watcher)
}

/// Local checkout subscriptions can outlive a change of active OpenCode server.
pub async fn serve() -> anyhow::Result<()> {
    use tokio::io::{AsyncBufReadExt, BufReader};
    let mut subscriptions = Subscriptions::default();
    let mut lines = BufReader::new(tokio::io::stdin()).lines();
    let changed = subscriptions.changed.clone();
    loop {
        let deadline = subscriptions.next_discovery;
        tokio::select! {
            line = lines.next_line() => {
                let Some(line) = line? else { return Ok(()) };
                let cmd: Value = serde_json::from_str(&line)?;
                anyhow::ensure!(cmd["op"] == "watchCheckouts", "expected checkout subscriptions");
                subscriptions.replace(&cmd["directories"])?;
                continue;
            }
            _ = changed.notified() => {}
            _ = async {
                if let Some(at) = deadline {
                    tokio::time::sleep_until(at.into()).await;
                }
            }, if deadline.is_some() => {}
        }
        let mut out = io::stdout().lock();
        if subscriptions.publish(&mut out)? {
            out.flush()?;
        }
    }
}
