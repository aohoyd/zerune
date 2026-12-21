//! SQLite remains the source of truth across managers, bridges and MCP writers.
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Notify;
use tokio::time::{Instant, sleep_until};

pub(crate) struct Changes {
    _watcher: Option<Registration>,
    signal: Arc<Notify>,
    state: State,
    recovery: Duration,
}

enum State {
    Ready,
    Idle(Instant),
    Coalescing(Instant),
}

enum Event {
    Write,
    Deadline,
    More,
    Drained,
}

impl State {
    fn step(&mut self, event: Event, now: Instant, recovery: Duration) {
        *self = match event {
            Event::Deadline | Event::More => Self::Ready,
            Event::Drained => Self::Idle(now + recovery),
            // Several WAL writes can precede one commit. Keep a fixed deadline
            // even while tokens stream in, and retain it across select! cancellation.
            Event::Write => Self::Coalescing(now + Duration::from_millis(12)),
        };
    }
}

impl Changes {
    pub fn new(path: &Path) -> Self {
        let signal = Arc::new(Notify::new());
        let watcher = install(path, signal.clone());
        // Also catches manager exits, expired findings and missed notifications.
        let recovery = if watcher.is_some() {
            Duration::from_secs(1)
        } else {
            Duration::from_millis(250)
        };
        Self {
            _watcher: watcher,
            signal,
            state: State::Ready,
            recovery,
        }
    }

    pub fn more(&mut self) {
        self.state.step(Event::More, Instant::now(), self.recovery);
    }

    pub async fn wait(&mut self) {
        loop {
            let event = match self.state {
                State::Ready => {
                    self.state
                        .step(Event::Drained, Instant::now(), self.recovery);
                    return;
                }
                State::Idle(at) => tokio::select! {
                    _ = self.signal.notified() => Event::Write,
                    _ = sleep_until(at) => Event::Deadline,
                },
                State::Coalescing(at) => {
                    sleep_until(at).await;
                    Event::Deadline
                }
            };
            self.state.step(event, Instant::now(), self.recovery);
        }
    }
}

#[cfg(target_os = "macos")]
type Registration = std::io::PipeWriter;
#[cfg(not(target_os = "macos"))]
type Registration = notify::RecommendedWatcher;

// FSEvents can defer notifications until the writer closes its file. The
// manager holds the SQLite connection (and its WAL) open for its lifetime.
#[cfg(target_os = "macos")]
fn install(path: &Path, wake: Arc<Notify>) -> Option<Registration> {
    use kqueue::{EventFilter, FilterFlag, Watcher};
    use rustix::fs::{Mode, OFlags, open};
    use std::os::fd::AsRawFd;
    let mut wal = path.canonicalize().ok()?.into_os_string();
    wal.push("-wal");
    let file: std::fs::File = open(
        wal,
        OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::NONBLOCK,
        Mode::empty(),
    )
    .ok()?
    .into();
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    let mut watcher = Watcher::new().ok()?;
    watcher
        .add_file(&file, EventFilter::EVFILT_VNODE, FilterFlag::NOTE_WRITE)
        .ok()?;
    // Dropping the registration closes the pipe and releases the blocking wait.
    let (stop, handle) = std::io::pipe().ok()?;
    watcher
        .add_fd(
            stop.as_raw_fd(),
            EventFilter::EVFILT_READ,
            FilterFlag::empty(),
        )
        .ok()?;
    watcher.watch().ok()?;
    std::thread::Builder::new()
        .name("journal-watch".into())
        .spawn(move || {
            for event in watcher.iter() {
                if let kqueue::EventData::Error(error) = event.data {
                    if error.kind() == std::io::ErrorKind::Interrupted {
                        continue;
                    }
                    break;
                }
                if event.ident == kqueue::Ident::Fd(stop.as_raw_fd()) {
                    break;
                }
                if event.ident == kqueue::Ident::Fd(file.as_raw_fd()) {
                    wake.notify_one();
                }
            }
        })
        .ok()?;
    Some(handle)
}

#[cfg(not(target_os = "macos"))]
fn install(path: &Path, wake: Arc<Notify>) -> Option<Registration> {
    use notify::{EventKind, RecursiveMode, Watcher};
    let path = path.canonicalize().ok()?;
    let name = path.file_name()?.to_owned();
    let mut wal = name.clone();
    wal.push("-wal");
    let mut watcher = notify::recommended_watcher(move |result: notify::Result<notify::Event>| {
        let relevant = match result {
            Ok(event) if !event.need_rescan() => {
                !matches!(event.kind, EventKind::Access(_))
                    && event
                        .paths
                        .iter()
                        .filter_map(|p| p.file_name())
                        .any(|n| n == wal || n == name)
            }
            _ => true,
        };
        if relevant {
            wake.notify_one();
        }
    })
    .ok()?;
    watcher
        .watch(path.parent()?, RecursiveMode::NonRecursive)
        .ok()?;
    Some(watcher)
}
