use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

const LOCK_NAME: &str = ".oauth_refresh.lock";
const LIVE_WINDOW: Duration = Duration::from_secs(20);
const TOUCH_EVERY: Duration = Duration::from_secs(2);
const POLL: Duration = Duration::from_millis(150);
pub const SETTLE_MAX: Duration = Duration::from_secs(40);

pub fn config_dir() -> PathBuf {
    config_dir_with(
        std::env::var_os("CLAUDE_SECURESTORAGE_CONFIG_DIR"),
        std::env::var_os("CLAUDE_CONFIG_DIR"),
    )
}

pub(crate) fn config_dir_for(env: &std::collections::BTreeMap<String, String>) -> PathBuf {
    let var = |name: &str| {
        env.get(name)
            .map(OsString::from)
            .or_else(|| std::env::var_os(name))
    };
    config_dir_with(
        var("CLAUDE_SECURESTORAGE_CONFIG_DIR"),
        var("CLAUDE_CONFIG_DIR"),
    )
}

pub(crate) fn config_dir_with(
    secure_storage: Option<OsString>,
    config: Option<OsString>,
) -> PathBuf {
    let default = || crate::executable::home_or_current_dir().join(".claude");
    match secure_storage {
        Some(dir) if !dir.is_empty() => PathBuf::from(dir),
        Some(_) => default(),
        None => config
            .filter(|dir| !dir.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(default),
    }
}

pub fn lock_paths(config_dir: &Path) -> [PathBuf; 2] {
    let real = std::fs::canonicalize(config_dir).unwrap_or_else(|_| config_dir.to_path_buf());
    let mut legacy = real.into_os_string();
    legacy.push(".lock");
    [config_dir.join(LOCK_NAME), PathBuf::from(legacy)]
}

fn lock_age(path: &Path) -> Option<Duration> {
    let modified = std::fs::metadata(path).ok()?.modified().ok()?;
    Some(
        SystemTime::now()
            .duration_since(modified)
            .unwrap_or_default(),
    )
}

pub fn refresh_in_flight(config_dir: &Path) -> bool {
    lock_paths(config_dir)
        .iter()
        .any(|path| lock_age(path).is_some_and(|age| age < LIVE_WINDOW))
}

pub async fn settle(config_dir: &Path, max: Duration) -> bool {
    let deadline = tokio::time::Instant::now() + max;
    let mut waited = false;
    while refresh_in_flight(config_dir) {
        if tokio::time::Instant::now() >= deadline {
            tracing::warn!(
                target: "zerune_harness::claude",
                dir = %config_dir.display(),
                "Claude login refresh still in flight; proceeding"
            );
            return false;
        }
        if !waited {
            waited = true;
            tracing::info!(
                target: "zerune_harness::claude",
                dir = %config_dir.display(),
                "waiting for an in-flight Claude login refresh to be saved"
            );
        }
        tokio::time::sleep(POLL).await;
    }
    true
}

pub struct RefreshLock {
    held: Vec<PathBuf>,
    touch: Option<tokio::task::JoinHandle<()>>,
}

impl RefreshLock {
    pub async fn acquire(config_dir: &Path, timeout: Duration) -> std::io::Result<Self> {
        std::fs::create_dir_all(config_dir)?;
        let paths = lock_paths(config_dir);
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            let mut lock = Self {
                held: Vec::new(),
                touch: None,
            };
            let mut busy = false;
            for path in &paths {
                match try_take(path)? {
                    true => lock.held.push(path.clone()),
                    false => {
                        busy = true;
                        break;
                    }
                }
            }
            if !busy {
                let held = lock.held.clone();
                lock.touch = Some(tokio::spawn(async move {
                    loop {
                        tokio::time::sleep(TOUCH_EVERY).await;
                        let times = std::fs::FileTimes::new().set_modified(SystemTime::now());
                        for path in &held {
                            let _ = std::fs::set_times(path, times);
                        }
                    }
                }));
                return Ok(lock);
            }
            drop(lock);
            if tokio::time::Instant::now() >= deadline {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::WouldBlock,
                    "Claude Code is refreshing its login",
                ));
            }
            tokio::time::sleep(POLL).await;
        }
    }
}

fn try_take(path: &Path) -> std::io::Result<bool> {
    match std::fs::create_dir(path) {
        Ok(()) => Ok(true),
        Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {
            match lock_age(path) {
                Some(age) if age < LIVE_WINDOW => Ok(false),
                _ => {
                    let _ = std::fs::remove_dir_all(path);
                    match std::fs::create_dir(path) {
                        Ok(()) => Ok(true),
                        Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => Ok(false),
                        Err(err) => Err(err),
                    }
                }
            }
        }
        Err(err) => Err(err),
    }
}

impl Drop for RefreshLock {
    fn drop(&mut self) {
        if let Some(touch) = self.touch.take() {
            touch.abort();
        }
        for path in self.held.drain(..).rev() {
            let _ = std::fs::remove_dir(&path);
        }
    }
}
