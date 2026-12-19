use std::ffi::{OsStr, OsString};
#[cfg(unix)]
use std::sync::OnceLock;

#[cfg_attr(not(unix), allow(dead_code))]
const CAPTURED_VARS: [&str; 9] = [
    "SSL_CERT_FILE",
    "SSL_CERT_DIR",
    "NODE_EXTRA_CA_CERTS",
    "REQUESTS_CA_BUNDLE",
    "SSH_AUTH_SOCK",
    "LANG",
    "LC_ALL",
    "LC_CTYPE",
    "__MISE_DIFF",
];

const LOCALE_VARS: [&str; 3] = ["LANG", "LC_ALL", "LC_CTYPE"];

#[derive(Debug, Default)]
#[cfg_attr(not(unix), allow(dead_code))]
struct Snapshot {
    path: Option<OsString>,
    vars: Vec<(OsString, OsString)>,
}

#[cfg(unix)]
enum CaptureOutcome {
    Full(Snapshot),
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    Fallback(Snapshot),
    Failed,
}

#[cfg(unix)]
struct CaptureState {
    failures: usize,
    retry_at: Option<std::time::Instant>,
    in_flight: bool,
}

#[cfg(unix)]
static CACHE: OnceLock<Snapshot> = OnceLock::new();

#[cfg(unix)]
static FALLBACK_CACHE: OnceLock<Snapshot> = OnceLock::new();

#[cfg(unix)]
static CAPTURE_RETRY: std::sync::Mutex<CaptureState> = std::sync::Mutex::new(CaptureState {
    failures: 0,
    retry_at: None,
    in_flight: false,
});

#[cfg(unix)]
static CAPTURE_DONE: std::sync::Condvar = std::sync::Condvar::new();

#[cfg(unix)]
const INITIAL_IN_FLIGHT_WAIT: std::time::Duration = std::time::Duration::from_secs(2);

#[cfg(unix)]
const FAILED_CAPTURE_COOLDOWN: std::time::Duration = std::time::Duration::from_secs(15);

#[cfg(unix)]
const MAX_FAILED_CAPTURES: usize = 3;

#[cfg(unix)]
fn disabled_by_env() -> bool {
    std::env::var_os("ZERON_NO_LOGIN_SHELL").is_some_and(|v| !v.is_empty())
}

#[cfg(unix)]
fn record_failed_capture(state: &mut CaptureState, cooldown: std::time::Duration) {
    state.failures = state.failures.saturating_add(1);
    state.retry_at = Some(std::time::Instant::now() + cooldown);
}

#[cfg(unix)]
fn allow_explicit_retry_with(
    cache: &'static OnceLock<Snapshot>,
    retry: &std::sync::Mutex<CaptureState>,
    max_failures: usize,
) {
    if cache.get().is_some() {
        return;
    }
    let mut state = retry
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if state.failures >= max_failures
        && state
            .retry_at
            .is_none_or(|until| std::time::Instant::now() >= until)
    {
        state.failures = max_failures.saturating_sub(1);
    }
}

#[cfg(unix)]
struct InFlightGuard<'a> {
    retry: &'a std::sync::Mutex<CaptureState>,
    done: &'a std::sync::Condvar,
    active: bool,
}

#[cfg(unix)]
impl Drop for InFlightGuard<'_> {
    fn drop(&mut self) {
        if self.active {
            let mut state = self
                .retry
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            state.in_flight = false;
            self.done.notify_all();
        }
    }
}

#[cfg(unix)]
fn snapshot_with(
    cache: &'static OnceLock<Snapshot>,
    fallback: &'static OnceLock<Snapshot>,
    retry: &std::sync::Mutex<CaptureState>,
    done: &std::sync::Condvar,
    cooldown: std::time::Duration,
    max_failures: usize,
    capture: impl FnOnce() -> CaptureOutcome,
) -> Option<&'static Snapshot> {
    if let Some(snapshot) = cache.get() {
        return Some(snapshot);
    }
    {
        let mut state = retry
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(snapshot) = cache.get() {
            return Some(snapshot);
        }
        if state.in_flight {
            if fallback.get().is_some() || state.failures > 0 {
                return fallback.get();
            }
            let deadline = std::time::Instant::now() + INITIAL_IN_FLIGHT_WAIT;
            while state.in_flight && cache.get().is_none() {
                let remaining = deadline.saturating_duration_since(std::time::Instant::now());
                if remaining.is_zero() {
                    break;
                }
                let (next, _) = done
                    .wait_timeout(state, remaining)
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                state = next;
            }
            return cache.get().or_else(|| fallback.get());
        }
        if state.failures >= max_failures {
            return fallback.get();
        }
        if state
            .retry_at
            .is_some_and(|until| std::time::Instant::now() < until)
        {
            return fallback.get();
        }
        state.in_flight = true;
    }
    let mut guard = InFlightGuard {
        retry,
        done,
        active: true,
    };
    let outcome = capture();
    let mut state = retry
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    state.in_flight = false;
    guard.active = false;
    let out = match outcome {
        CaptureOutcome::Full(snapshot) => {
            let _ = cache.set(snapshot);
            state.failures = 0;
            state.retry_at = None;
            cache.get()
        }
        CaptureOutcome::Fallback(snapshot) => {
            let _ = fallback.set(snapshot);
            record_failed_capture(&mut state, cooldown);
            fallback.get()
        }
        CaptureOutcome::Failed => {
            record_failed_capture(&mut state, cooldown);
            fallback.get()
        }
    };
    done.notify_all();
    out
}

#[cfg(unix)]
fn probe_inconclusive_with(
    cache: &'static OnceLock<Snapshot>,
    retry: &std::sync::Mutex<CaptureState>,
    max_failures: usize,
) -> bool {
    retry_after_ms_with(cache, retry, max_failures).is_some()
}

#[cfg(unix)]
fn retry_after_ms_with(
    cache: &'static OnceLock<Snapshot>,
    retry: &std::sync::Mutex<CaptureState>,
    max_failures: usize,
) -> Option<u64> {
    if cache.get().is_some() {
        return None;
    }
    let state = retry
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if state.in_flight {
        return Some(2_000);
    }
    if state.failures > 0 && state.failures < max_failures {
        let wait_ms = state
            .retry_at
            .map(|until| until.saturating_duration_since(std::time::Instant::now()).as_millis() as u64)
            .unwrap_or(0);
        return Some(wait_ms.saturating_add(250).max(500));
    }
    None
}

#[cfg(unix)]
fn snapshot() -> Option<&'static Snapshot> {
    if disabled_by_env() {
        return None;
    }
    snapshot_with(
        &CACHE,
        &FALLBACK_CACHE,
        &CAPTURE_RETRY,
        &CAPTURE_DONE,
        FAILED_CAPTURE_COOLDOWN,
        MAX_FAILED_CAPTURES,
        unix::capture,
    )
}

#[cfg(not(unix))]
fn snapshot() -> Option<&'static Snapshot> {
    None
}

pub fn has_snapshot() -> bool {
    #[cfg(unix)]
    {
        CACHE.get().is_some()
    }
    #[cfg(not(unix))]
    {
        false
    }
}

pub fn allow_explicit_retry() {
    #[cfg(unix)]
    if !disabled_by_env() {
        allow_explicit_retry_with(&CACHE, &CAPTURE_RETRY, MAX_FAILED_CAPTURES);
    }
}

pub fn probe_inconclusive() -> bool {
    #[cfg(unix)]
    {
        if disabled_by_env() {
            return false;
        }
        probe_inconclusive_with(&CACHE, &CAPTURE_RETRY, MAX_FAILED_CAPTURES)
    }
    #[cfg(not(unix))]
    {
        false
    }
}

pub fn retry_after_ms() -> Option<u64> {
    #[cfg(unix)]
    {
        if disabled_by_env() {
            return None;
        }
        retry_after_ms_with(&CACHE, &CAPTURE_RETRY, MAX_FAILED_CAPTURES)
    }
    #[cfg(not(unix))]
    {
        None
    }
}

pub fn login_shell_path() -> Option<&'static OsStr> {
    snapshot()?.path.as_deref()
}

pub(crate) fn user_path() -> Option<OsString> {
    #[cfg(windows)]
    {
        crate::windows_process::registry_path()
    }
    #[cfg(not(windows))]
    {
        login_shell_path().map(OsString::from)
    }
}

pub(crate) fn child_env_defaults() -> Vec<(OsString, OsString)> {
    let captured = snapshot().map(|s| s.vars.as_slice()).unwrap_or_default();
    defaults_for(
        captured,
        |key| std::env::var_os(key).is_some_and(|v| !v.is_empty()),
        cfg!(target_os = "macos"),
    )
}

fn defaults_for(
    captured: &[(OsString, OsString)],
    present: impl Fn(&OsStr) -> bool,
    macos: bool,
) -> Vec<(OsString, OsString)> {
    let mut defaults: Vec<(OsString, OsString)> = captured
        .iter()
        .filter(|(key, value)| !value.is_empty() && !present(key))
        .cloned()
        .collect();
    let has_locale =
        |key: &str| present(OsStr::new(key)) || defaults.iter().any(|(k, _)| k.as_os_str() == key);
    if macos && !LOCALE_VARS.iter().any(|key| has_locale(key)) {
        defaults.push(("LC_CTYPE".into(), "en_US.UTF-8".into()));
    }
    defaults
}

pub fn prewarm() {
    #[cfg(unix)]
    {
        let _ = std::thread::Builder::new()
            .name("zeron-shell-env".into())
            .spawn(|| {
                let _ = login_shell_path();
            });
    }
}

#[cfg(target_os = "macos")]
pub(crate) fn set_fd_nonblocking(fd: std::os::fd::RawFd) -> bool {
    unix::set_nonblocking(fd)
}

#[cfg(unix)]
mod unix {
    use super::{CAPTURED_VARS, CaptureOutcome, Snapshot};
    use std::ffi::OsString;
    use std::io::Read;
    use std::os::fd::AsRawFd;
    use std::os::unix::ffi::{OsStrExt, OsStringExt};
    use std::os::unix::process::CommandExt;
    use std::path::{Path, PathBuf};
    use std::process::Stdio;
    use std::time::{Duration, Instant};

    const BEGIN_MARKER: &str = "__ZERON_SHELL_ENV_BEGIN__";
    const END_MARKER: &str = "__ZERON_SHELL_ENV_END__";
    const MAX_OUTPUT: usize = 2 * 1024 * 1024;
    const ATTEMPT_TIMEOUT: Duration = Duration::from_secs(5);
    const TOTAL_BUDGET: Duration = Duration::from_secs(10);
    const EXIT_FLUSH_GRACE: Duration = Duration::from_millis(250);

    pub(super) fn capture() -> CaptureOutcome {
        if std::env::var_os("ZERON_NO_LOGIN_SHELL").is_some_and(|v| !v.is_empty()) {
            return CaptureOutcome::Failed;
        }
        let deadline = Instant::now() + TOTAL_BUDGET;
        let mut earlier_shell_timed_out = false;
        for shell in user_shells() {
            if Instant::now() >= deadline {
                break;
            }
            let (outcome, timed_out) = snapshot_shell(&shell, ATTEMPT_TIMEOUT, deadline);
            match outcome {
                CaptureOutcome::Full(snapshot) => {
                    return if earlier_shell_timed_out {
                        CaptureOutcome::Fallback(snapshot)
                    } else {
                        CaptureOutcome::Full(snapshot)
                    };
                }
                CaptureOutcome::Fallback(snapshot) => {
                    return CaptureOutcome::Fallback(snapshot);
                }
                CaptureOutcome::Failed => {
                    earlier_shell_timed_out |= timed_out;
                }
            }
            tracing::debug!(shell = %shell.display(), "login shell produced no environment");
        }
        #[cfg(target_os = "macos")]
        if let Some(path) = launchctl_path() {
            return CaptureOutcome::Fallback(Snapshot {
                path: Some(path),
                vars: Vec::new(),
            });
        }
        CaptureOutcome::Failed
    }

    fn user_shells() -> Vec<PathBuf> {
        let mut candidates: Vec<PathBuf> = Vec::new();
        if let Some(s) = std::env::var_os("SHELL").filter(|s| !s.is_empty()) {
            candidates.push(PathBuf::from(s));
        }
        if let Some(p) = passwd_shell() {
            candidates.push(p);
        }
        candidates.push(PathBuf::from("/bin/zsh"));
        candidates.push(PathBuf::from("/bin/bash"));
        candidates.push(PathBuf::from("/bin/sh"));
        let mut seen = std::collections::HashSet::new();
        candidates
            .into_iter()
            .filter(|p| {
                let name = p.file_name().map(|n| n.to_string_lossy().to_string());
                let blocked = matches!(name.as_deref(), Some("nologin" | "false") | None);
                !blocked && is_executable(p) && seen.insert(p.clone())
            })
            .collect()
    }

    fn passwd_shell() -> Option<PathBuf> {
        unsafe {
            let pw = libc::getpwuid(libc::getuid());
            if pw.is_null() || (*pw).pw_shell.is_null() {
                return None;
            }
            let shell = std::ffi::CStr::from_ptr((*pw).pw_shell);
            (!shell.to_bytes().is_empty())
                .then(|| PathBuf::from(std::ffi::OsStr::from_bytes(shell.to_bytes())))
        }
    }

    fn is_executable(p: &Path) -> bool {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    }

    fn shell_name(shell: &Path) -> String {
        shell
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default()
    }

    fn attempt_flag_sets(shell: &Path) -> Vec<Vec<&'static str>> {
        match shell_name(shell).as_str() {
            "csh" | "tcsh" => vec![vec!["-c"]],
            "fish" => vec![vec!["-l", "-c"], vec!["-c"]],
            _ => vec![vec!["-l", "-i", "-c"], vec!["-l", "-c"]],
        }
    }

    fn script(shell: &Path) -> String {
        if shell_name(shell) == "nu" {
            format!("print '{BEGIN_MARKER}'; ^env; print '{END_MARKER}'")
        } else {
            format!("echo {BEGIN_MARKER}; env; echo {END_MARKER}")
        }
    }

    fn snapshot_shell(shell: &Path, timeout: Duration, deadline: Instant) -> (CaptureOutcome, bool) {
        let script = script(shell);
        let mut preferred_timed_out = false;
        let mut any_timed_out = false;
        for (idx, flags) in attempt_flag_sets(shell).into_iter().enumerate() {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                break;
            }
            let (output, timed_out) = run_and_capture(shell, &flags, &script, timeout.min(remaining));
            any_timed_out |= timed_out;
            if let Some(snapshot) = parse_snapshot(&output) {
                let outcome = if idx > 0 && preferred_timed_out {
                    CaptureOutcome::Fallback(snapshot)
                } else {
                    CaptureOutcome::Full(snapshot)
                };
                return (outcome, any_timed_out);
            }
            if idx == 0 && timed_out {
                preferred_timed_out = true;
            }
        }
        (CaptureOutcome::Failed, any_timed_out)
    }





    pub(super) fn set_nonblocking(fd: std::os::fd::RawFd) -> bool {
        let flags = loop {
            let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
            if flags >= 0 {
                break flags;
            }
            if std::io::Error::last_os_error().kind() != std::io::ErrorKind::Interrupted {
                return false;
            }
        };
        loop {
            if unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } >= 0 {
                return true;
            }
            if std::io::Error::last_os_error().kind() != std::io::ErrorKind::Interrupted {
                return false;
            }
        }
    }

    fn run_and_capture(shell: &Path, flags: &[&str], script: &str, timeout: Duration) -> (Vec<u8>, bool) {
        let mut cmd = std::process::Command::new(shell);
        cmd.args(flags)
            .arg(script)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .env("ZERON_RESOLVING_ENVIRONMENT", "1")
            .env("TERM", "dumb");
        unsafe {
            cmd.pre_exec(|| {
                libc::setsid();
                Ok(())
            });
        }
        let Ok(mut child) = cmd.spawn() else {
            return (Vec::new(), false);
        };
        let kill = |child: &mut std::process::Child| {
            unsafe { libc::kill(-(child.id() as i32), libc::SIGKILL) };
            let _ = child.kill();
            let _ = child.wait();
        };
        let Some(pipe) = child.stdout.take() else {
            kill(&mut child);
            return (Vec::new(), false);
        };
        if !set_nonblocking(pipe.as_raw_fd()) {
            drop(pipe);
            kill(&mut child);
            return (Vec::new(), false);
        }
        let mut stdout = Some(pipe);
        let mut buf = Vec::<u8>::new();
        let deadline = Instant::now() + timeout;
        let mut exited_at: Option<Instant> = None;
        let mut timed_out = false;
        let mut scanned = 0usize;
        let mut eof = false;
        let mut chunk = [0u8; 8192];
        loop {
            if !eof && let Some(ref mut pipe) = stdout {
                let mut pfd = libc::pollfd {
                    fd: pipe.as_raw_fd(),
                    events: libc::POLLIN,
                    revents: 0,
                };
                let ready = unsafe { libc::poll(&mut pfd, 1, 20) };
                if ready > 0 {
                    loop {
                        if buf.len() >= MAX_OUTPUT {
                            eof = true;
                            break;
                        }
                        match pipe.read(&mut chunk) {
                            Ok(0) => {
                                eof = true;
                                break;
                            }
                            Ok(n) => {
                                let keep = n.min(MAX_OUTPUT - buf.len());
                                buf.extend_from_slice(&chunk[..keep]);
                            }
                            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
                            Err(_) => {
                                eof = true;
                                break;
                            }
                        }
                    }
                } else if ready < 0 {
                    let err = std::io::Error::last_os_error();
                    if err.kind() != std::io::ErrorKind::Interrupted {
                        eof = true;
                    }
                }
                if eof {
                    stdout = None;
                }
            } else {
                let wait = deadline
                    .saturating_duration_since(Instant::now())
                    .min(Duration::from_millis(20));
                if !wait.is_zero() {
                    std::thread::sleep(wait);
                }
            }
            let from = scanned.saturating_sub(END_MARKER.len());
            if find_subslice(&buf[from..], END_MARKER.as_bytes()).is_some() {
                break;
            }
            scanned = buf.len();
            match exited_at {
                Some(_) if eof => break,
                Some(at) if at.elapsed() >= EXIT_FLUSH_GRACE => break,
                Some(_) => {}
                None => match child.try_wait() {
                    Ok(Some(_)) => {
                        exited_at = Some(Instant::now());
                        if eof {
                            break;
                        }
                    }
                    Ok(None) if Instant::now() >= deadline => {
                        timed_out = true;
                        break;
                    }
                    Ok(None) => {}
                    Err(_) => break,
                },
            }
        }
        drop(stdout);
        if exited_at.is_none() {
            if timed_out {
                kill(&mut child);
            } else {
                let _ = child.kill();
                let _ = child.wait();
            }
        }
        (buf, timed_out)
    }

    #[cfg(target_os = "macos")]
    fn launchctl_path() -> Option<OsString> {
        let mut child = std::process::Command::new("/bin/launchctl")
            .args(["getenv", "PATH"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        let deadline = Instant::now() + Duration::from_secs(2);
        while child.try_wait().ok()?.is_none() {
            if Instant::now() >= deadline {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let mut out = Vec::new();
        child.stdout.take()?.read_to_end(&mut out).ok()?;
        let trimmed = out.trim_ascii();
        (!trimmed.is_empty()).then(|| OsString::from_vec(trimmed.to_vec()))
    }

    fn parse_snapshot(output: &[u8]) -> Option<Snapshot> {
        let begin = rfind_subslice(output, BEGIN_MARKER.as_bytes())?;
        let after = &output[begin + BEGIN_MARKER.len()..];
        let end = find_subslice(after, END_MARKER.as_bytes())?;
        let mut snapshot = Snapshot::default();
        for line in after[..end].split(|b| *b == b'\n') {
            let line = line.strip_suffix(b"\r").unwrap_or(line);
            let Some(eq) = line.iter().position(|b| *b == b'=') else {
                continue;
            };
            let (key, value) = (&line[..eq], &line[eq + 1..]);
            if value.is_empty() {
                continue;
            }
            if key == b"PATH" {
                snapshot
                    .path
                    .get_or_insert_with(|| OsString::from_vec(value.to_vec()));
            } else if CAPTURED_VARS.iter().any(|name| name.as_bytes() == key)
                && !snapshot.vars.iter().any(|(k, _)| k.as_bytes() == key)
            {
                snapshot.vars.push((
                    OsString::from_vec(key.to_vec()),
                    OsString::from_vec(value.to_vec()),
                ));
            }
        }
        snapshot.path.is_some().then_some(snapshot)
    }

    fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
        haystack
            .windows(needle.len())
            .position(|window| window == needle)
    }

    fn rfind_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
        haystack
            .windows(needle.len())
            .rposition(|window| window == needle)
    }


}
