use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Platform {
    Unix,
    Windows,
}

impl Platform {
    pub(crate) fn current() -> Self {
        if cfg!(windows) {
            Self::Windows
        } else {
            Self::Unix
        }
    }
}

pub(crate) fn home_dir() -> Option<PathBuf> {
    home_dir_with(&|key| std::env::var_os(key), Platform::current())
}

pub(crate) fn home_or_current_dir() -> PathBuf {
    home_or_current_dir_with(
        &|key| std::env::var_os(key),
        &std::env::current_dir,
        Platform::current(),
    )
}

fn home_or_current_dir_with(
    env: &impl Fn(&str) -> Option<OsString>,
    current_dir: &impl Fn() -> std::io::Result<PathBuf>,
    platform: Platform,
) -> PathBuf {
    home_dir_with(env, platform)
        .or_else(|| current_dir().ok())
        .unwrap_or_else(|| PathBuf::from("."))
}

pub(crate) fn validate_native_override(path: &Path) -> Result<PathBuf, crate::HarnessError> {
    validate_native_override_with(path, Platform::current())
}

fn validate_native_override_with(
    path: &Path,
    platform: Platform,
) -> Result<PathBuf, crate::HarnessError> {
    if platform == Platform::Windows
        && !path
            .extension()
            .and_then(OsStr::to_str)
            .is_some_and(|extension| {
                LAUNCHABLE_WINDOWS_EXTENSIONS
                    .iter()
                    .any(|candidate| extension.eq_ignore_ascii_case(candidate))
            })
    {
        return Err(crate::HarnessError::NotInstalled(format!(
            "{} is not a launchable Windows executable (use .exe, .cmd, .bat, or .com)",
            path.display()
        )));
    }
    if !path.is_file() {
        return Err(crate::HarnessError::NotInstalled(format!(
            "{} does not exist",
            path.display()
        )));
    }
    Ok(path.to_path_buf())
}

pub(crate) fn find_on_paths(exe: &str, extra: Vec<PathBuf>) -> Option<PathBuf> {
    let mut candidates = Vec::new();
    find_on_paths_matching_with(
        exe,
        extra,
        &|key| std::env::var_os(key),
        crate::shell_env::user_path(),
        Platform::current(),
        |path| {
            if runnable(path) {
                candidates.push(path.to_path_buf());
            }
            false
        },
    );
    newest_candidate(candidates)
}

pub(crate) fn binary_hint(path: &Path) -> String {
    format!(
        "{} (version {})",
        path.display(),
        binary_version(path)
            .map(|v| v.to_string())
            .unwrap_or_else(|| "unknown".into())
    )
}

pub(crate) fn spawn_error(
    error: std::io::Error,
    cwd: Option<&Path>,
    binary: impl FnOnce() -> String,
) -> crate::HarnessError {
    if let Some(cwd) = cwd
        && matches!(cwd.try_exists(), Ok(false))
    {
        return crate::HarnessError::Io(std::io::Error::new(
            std::io::ErrorKind::NotADirectory,
            format!("working directory {} does not exist", cwd.display()),
        ));
    }
    if error.kind() == std::io::ErrorKind::NotFound {
        crate::HarnessError::NotInstalled(binary())
    } else {
        crate::HarnessError::Io(error)
    }
}

fn runnable(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        path.metadata()
            .is_ok_and(|m| m.permissions().mode() & 0o111 != 0)
            && !is_lazy_installer(path)
    }
    #[cfg(not(unix))]
    {
        path.is_file()
    }
}

pub(crate) fn is_lazy_installer(path: &Path) -> bool {
    use std::io::Read;
    let mut head = [0_u8; 256];
    let Ok(mut file) = std::fs::File::open(path) else {
        return false;
    };
    let read = file.read(&mut head).unwrap_or(0);
    let head = &head[..read];
    if !head.starts_with(b"#!") {
        return false;
    }
    let text = String::from_utf8_lossy(head);
    text.contains("# ascii-harness-shim") || text.contains("# ascii-lazy-harness")
}

fn newest_candidate(candidates: Vec<PathBuf>) -> Option<PathBuf> {
    let mut seen = std::collections::HashSet::new();
    let candidates: Vec<_> = candidates
        .into_iter()
        .filter(|p| seen.insert(p.canonicalize().unwrap_or_else(|_| p.clone())))
        .collect();
    let mut best = candidates.first()?.clone();
    if candidates.len() > 1 {
        let mut version = binary_version(&best);
        for path in candidates.iter().skip(1) {
            let next = binary_version(path);
            if next.as_ref().is_some_and(|next| {
                version
                    .as_ref()
                    .is_none_or(|current| next.cmp_precedence(current).is_gt())
            }) {
                best = path.clone();
                version = next;
            }
        }
    }
    Some(best)
}

type VersionKey = (PathBuf, Option<std::time::SystemTime>, u64);

struct VersionEntry {
    version: Option<semver::Version>,
    aliases: std::collections::HashSet<String>,
    expires: Option<std::time::Instant>,
}

#[derive(Default)]
struct VersionCache {
    entries: std::collections::HashMap<VersionKey, VersionEntry>,
    probing: std::collections::HashMap<VersionKey, std::sync::Arc<std::sync::Mutex<()>>>,
    invalidated: std::collections::HashMap<String, u64>,
}

impl VersionCache {
    fn invalidation_stamp<'a>(&self, names: impl IntoIterator<Item = &'a String>) -> u64 {
        names
            .into_iter()
            .map(|name| self.invalidated.get(name).copied().unwrap_or(0))
            .sum()
    }
}

static VERSION_CACHE: std::sync::OnceLock<std::sync::Mutex<VersionCache>> =
    std::sync::OnceLock::new();

const VERSION_PROBE_TIMEOUT: std::time::Duration = if cfg!(windows) {
    std::time::Duration::from_secs(10)
} else {
    std::time::Duration::from_secs(5)
};

const INCONCLUSIVE_VERSION_TTL: std::time::Duration = std::time::Duration::from_secs(30);
const VERSION_FAILURE_TTL: std::time::Duration = std::time::Duration::from_secs(60);

enum Probe {
    Answered(Option<semver::Version>),
    Inconclusive,
}

fn version_cache() -> std::sync::MutexGuard<'static, VersionCache> {
    VERSION_CACHE
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

pub(crate) fn invalidate_versions(names: &[&str]) {
    if VERSION_CACHE.get().is_some() {
        let mut cache = version_cache();
        for name in names {
            *cache.invalidated.entry((*name).to_owned()).or_default() += 1;
        }
        cache
            .entries
            .retain(|_, entry| !names.iter().any(|name| entry.aliases.contains(*name)));
    }
}

pub fn binary_version(path: &Path) -> Option<semver::Version> {
    binary_version_with(path, VERSION_PROBE_TIMEOUT)
}

fn binary_version_with(path: &Path, timeout: std::time::Duration) -> Option<semver::Version> {
    let canonical = path.canonicalize().ok()?;
    let metadata = canonical.metadata().ok()?;
    let key = (canonical, metadata.modified().ok(), metadata.len());
    let alias = path
        .file_stem()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    let cached = |cache: &mut VersionCache| {
        let entry = cache.entries.get_mut(&key)?;
        if entry
            .expires
            .is_some_and(|at| std::time::Instant::now() >= at)
        {
            return None;
        }
        entry.aliases.insert(alias.clone());
        Some(entry.version.clone())
    };
    let slot = {
        let mut cache = version_cache();
        if let Some(version) = cached(&mut cache) {
            return version;
        }
        cache.probing.entry(key.clone()).or_default().clone()
    };
    let _probing = slot.lock().unwrap_or_else(|e| e.into_inner());
    let (names, stamp) = {
        let mut cache = version_cache();
        if let Some(version) = cached(&mut cache) {
            return version;
        }
        let mut names: Vec<String> = vec![alias.clone()];
        if let Some(entry) = cache.entries.get(&key) {
            names.extend(entry.aliases.iter().cloned());
        }
        let stamp = cache.invalidation_stamp(&names);
        (names, stamp)
    };
    let (version, expires) = match probe_version(path, timeout) {
        Probe::Answered(Some(version)) => (Some(version), None),
        Probe::Answered(None) => (None, Some(std::time::Instant::now() + VERSION_FAILURE_TTL)),
        Probe::Inconclusive => (
            None,
            Some(std::time::Instant::now() + INCONCLUSIVE_VERSION_TTL),
        ),
    };
    let mut cache = version_cache();
    if cache.invalidation_stamp(&names) != stamp {
        if cache
            .probing
            .get(&key)
            .is_some_and(|current| std::sync::Arc::ptr_eq(current, &slot))
        {
            cache.probing.remove(&key);
        }
        return version;
    }
    let mut aliases: std::collections::HashSet<String> = [alias].into_iter().collect();
    if let Some(previous) = cache.entries.get(&key) {
        aliases.extend(previous.aliases.iter().cloned());
    }
    cache.entries.retain(|(p, _, _), _| p != &key.0);
    cache.entries.insert(
        key.clone(),
        VersionEntry {
            version: version.clone(),
            aliases,
            expires,
        },
    );
    if cache
        .probing
        .get(&key)
        .is_some_and(|current| std::sync::Arc::ptr_eq(current, &slot))
    {
        cache.probing.remove(&key);
    }
    version
}

fn probe_version(path: &Path, timeout: std::time::Duration) -> Probe {
    #[cfg(not(windows))]
    let probe = || -> Probe {
        use std::io::Read;
        use std::process::{Command, Stdio};
        let mut command = Command::new(path);
        command
            .arg("--version")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            command.process_group(0);
        }
        let Ok(mut child) = command.spawn() else {
            return Probe::Inconclusive;
        };
        fn reader(pipe: impl Read + Send + 'static) -> std::thread::JoinHandle<Vec<u8>> {
            std::thread::spawn(move || {
                let mut bytes = Vec::new();
                let _ = pipe.take(65536).read_to_end(&mut bytes);
                bytes
            })
        }
        let (Some(stdout), Some(stderr)) = (child.stdout.take(), child.stderr.take()) else {
            let _ = child.kill();
            let _ = child.wait();
            return Probe::Inconclusive;
        };
        let readers = [reader(stdout), reader(stderr)];
        let start = std::time::Instant::now();
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break Some(status),
                Ok(None) if start.elapsed() < timeout => {
                    std::thread::sleep(std::time::Duration::from_millis(10))
                }
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                    break None;
                }
            }
        };
        #[cfg(unix)]
        unsafe {
            libc::kill(-(child.id() as i32), libc::SIGKILL);
        }
        let Some(status) = status else {
            return Probe::Inconclusive;
        };
        if !status.success() {
            return Probe::Answered(None);
        }
        let mut bytes = Vec::new();
        for reader in readers {
            while !reader.is_finished() && start.elapsed() < timeout {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            if !reader.is_finished() {
                return Probe::Inconclusive;
            }
            bytes.extend(reader.join().unwrap_or_default());
            bytes.push(b' ');
        }
        Probe::Answered(parse_version(&bytes))
    };
    #[cfg(windows)]
    let probe = || -> Probe {
        let path = path.to_path_buf();
        std::thread::spawn(move || {
            let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            else {
                return Probe::Inconclusive;
            };
            runtime.block_on(async {
                let mut command = crate::process::Command::new(&path);
                command
                    .arg("--version")
                    .stdin(crate::process::Stdio::null())
                    .stdout(crate::process::Stdio::piped())
                    .stderr(crate::process::Stdio::piped())
                    .kill_on_drop(true);
                let output = match tokio::time::timeout(timeout, command.output()).await {
                    Ok(Ok(output)) => output,
                    Ok(Err(error)) if error.kind() == std::io::ErrorKind::NotFound => {
                        return Probe::Answered(None);
                    }
                    _ => return Probe::Inconclusive,
                };
                if !output.status.success() {
                    return Probe::Answered(None);
                }
                Probe::Answered(
                    parse_version(&output.stdout).or_else(|| parse_version(&output.stderr)),
                )
            })
        })
        .join()
        .unwrap_or(Probe::Inconclusive)
    };
    probe()
}

pub(crate) fn parse_version(bytes: &[u8]) -> Option<semver::Version> {
    String::from_utf8_lossy(bytes)
        .split_whitespace()
        .find_map(|word| {
            let word = word.trim_matches(|c: char| matches!(c, '(' | ')' | ','));
            let word = word.strip_prefix("omp/").unwrap_or(word);
            semver::Version::parse(word.trim_start_matches('v')).ok()
        })
}

fn home_dir_with(env: &impl Fn(&str) -> Option<OsString>, platform: Platform) -> Option<PathBuf> {
    if platform == Platform::Windows {
        return env_path(env, "USERPROFILE").or_else(|| {
            env_path(env, "HOME").filter(|home| is_windows_absolute(home) && home.is_dir())
        });
    }
    env_path(env, "HOME")
}

fn is_windows_absolute(path: &Path) -> bool {
    let text = path.to_string_lossy();
    let bytes = text.as_bytes();
    let drive = bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'\\' | b'/');
    drive || text.starts_with(r"\\")
}

pub fn node_manager_bins() -> Vec<PathBuf> {
    node_version_manager_bins_with(&|key| std::env::var_os(key), Platform::current())
        .into_iter()
        .filter(|dir| dir.is_dir())
        .collect()
}

fn node_version_manager_bins_with(
    env: &impl Fn(&str) -> Option<OsString>,
    platform: Platform,
) -> Vec<PathBuf> {
    let home = home_dir_with(env, platform);
    let mut dirs = Vec::new();

    if platform == Platform::Windows {
        if let Some(active) = env_path(env, "FNM_MULTISHELL_PATH") {
            dirs.push(active);
        }
    }

    let mut fnm_roots: Vec<PathBuf> = env("FNM_DIR")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .into_iter()
        .collect();
    if platform == Platform::Windows {
        if let Some(roaming) = env_path(env, "APPDATA").or_else(|| {
            env_path(env, "USERPROFILE").map(|profile| profile.join("AppData").join("Roaming"))
        }) {
            fnm_roots.push(roaming.join("fnm"));
        }
    }
    if let Some(home) = &home {
        fnm_roots.push(home.join(".local").join("share").join("fnm"));
        fnm_roots.push(home.join("Library").join("Application Support").join("fnm"));
        fnm_roots.push(home.join(".fnm"));
    }
    for root in fnm_roots {
        let default = root.join("aliases").join("default");
        dirs.push(if platform == Platform::Windows {
            default
        } else {
            default.join("bin")
        });
    }

    if platform == Platform::Windows {
        if let Some(dir) = env_path(env, "NVM_SYMLINK") {
            dirs.push(dir);
        }
        if let Some(root) = env_path(env, "VOLTA_HOME").or_else(|| {
            env_path(env, "LOCALAPPDATA")
                .or_else(|| {
                    env_path(env, "USERPROFILE")
                        .map(|profile| profile.join("AppData").join("Local"))
                })
                .map(|local| local.join("Volta"))
        }) {
            dirs.push(root.join("bin"));
        }
        if let Some(dir) = env_path(env, "PNPM_HOME") {
            dirs.push(dir);
        }
        let local = env_path(env, "LOCALAPPDATA").or_else(|| {
            env_path(env, "USERPROFILE").map(|profile| profile.join("AppData").join("Local"))
        });
        if let Some(npm) = env_path(env, "APPDATA").or_else(|| {
            env_path(env, "USERPROFILE").map(|profile| profile.join("AppData").join("Roaming"))
        }) {
            dirs.push(npm.join("npm"));
        }
        if let Some(local) = &local {
            dirs.push(local.join("pnpm"));
            dirs.push(local.join("Programs").join("nodejs"));
        }
        if let Some(home) = &home {
            dirs.push(home.join("scoop").join("shims"));
            dirs.push(home.join(".local").join("bin"));
            dirs.push(home.join(".bun").join("bin"));
        }
    } else if let Some(home) = &home {
        dirs.push(home.join(".volta").join("bin"));
        dirs.push(home.join(".bun").join("bin"));
        dirs.push(home.join("Library").join("pnpm"));
        dirs.push(home.join(".local").join("share").join("pnpm"));

        let nvm = home.join(".nvm").join("versions").join("node");
        if let Ok(entries) = std::fs::read_dir(&nvm) {
            let mut versions: Vec<PathBuf> = entries
                .flatten()
                .map(|entry| entry.path().join("bin"))
                .collect();
            versions.sort();
            versions.reverse();
            dirs.append(&mut versions);
        }
    }
    dirs
}

#[cfg(windows)]
pub(crate) fn node_manager_dirs() -> Vec<PathBuf> {
    node_version_manager_bins_with(&|key| std::env::var_os(key), Platform::current())
        .into_iter()
        .filter(|dir| dir.is_dir())
        .collect()
}

#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn expand_windows_vars(value: &str, lookup: &impl Fn(&str) -> Option<String>) -> String {
    let mut out = String::with_capacity(value.len());
    let mut rest = value;
    while let Some(start) = rest.find('%') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        match after.find('%') {
            Some(end) if end > 0 => {
                let name = &after[..end];
                match lookup(name) {
                    Some(expanded) => out.push_str(&expanded),
                    None => {
                        out.push('%');
                        out.push_str(name);
                        out.push('%');
                    }
                }
                rest = &after[end + 1..];
            }
            _ => {
                out.push('%');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

fn env_path(env: &impl Fn(&str) -> Option<OsString>, key: &str) -> Option<PathBuf> {
    env(key)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

const LAUNCHABLE_WINDOWS_EXTENSIONS: [&str; 4] = ["com", "exe", "bat", "cmd"];

fn candidate_names(
    exe: &str,
    env: &impl Fn(&str) -> Option<OsString>,
    platform: Platform,
) -> Vec<OsString> {
    if platform != Platform::Windows || Path::new(exe).extension().is_some() {
        return vec![OsString::from(exe)];
    }
    let configured = env("PATHEXT")
        .filter(|value| !value.is_empty())
        .map(|value| {
            value
                .to_string_lossy()
                .split(';')
                .filter(|extension| !extension.is_empty())
                .map(str::to_owned)
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let launchable = |extension: &str| {
        LAUNCHABLE_WINDOWS_EXTENSIONS.iter().any(|candidate| {
            extension
                .trim_start_matches('.')
                .eq_ignore_ascii_case(candidate)
        })
    };
    let ordered = if configured.is_empty() {
        LAUNCHABLE_WINDOWS_EXTENSIONS
            .iter()
            .map(|extension| format!(".{extension}"))
            .collect::<Vec<_>>()
    } else {
        configured.into_iter().filter(|e| launchable(e)).collect()
    };
    ordered
        .into_iter()
        .map(|extension| {
            let mut name = OsString::from(exe);
            if !extension.starts_with('.') {
                name.push(".");
            }
            name.push(&extension);
            name
        })
        .collect()
}

fn extra_variants(path: PathBuf, names: &[OsString], platform: Platform) -> Vec<PathBuf> {
    if platform != Platform::Windows || path.extension().is_some() {
        return vec![path];
    }
    names.iter().map(|name| path.with_file_name(name)).collect()
}

fn is_runnable_candidate(path: &Path, platform: Platform) -> bool {
    if platform == Platform::Windows
        && !path
            .extension()
            .and_then(OsStr::to_str)
            .is_some_and(|extension| {
                LAUNCHABLE_WINDOWS_EXTENSIONS
                    .iter()
                    .any(|candidate| extension.eq_ignore_ascii_case(candidate))
            })
    {
        return false;
    }
    path.is_file()
}

const SYSTEM_PATH_DIRS: &[&str] = &[
    "/usr/local/sbin",
    "/usr/local/bin",
    "/usr/sbin",
    "/usr/bin",
    "/sbin",
    "/bin",
    "/snap/bin",
    "/usr/games",
    "/usr/local/games",
    "/System/Cryptexes/App/usr/bin",
    "/Library/Apple/usr/bin",
];

pub(crate) fn is_bare_system_path(path: Option<&OsStr>) -> bool {
    path.is_none_or(|path| {
        std::env::split_paths(path).all(|dir| {
            dir.as_os_str().is_empty()
                || SYSTEM_PATH_DIRS
                    .iter()
                    .any(|system| dir == Path::new(system))
                || dir.starts_with("/var/run/com.apple.security.cryptexd")
        })
    })
}

pub(crate) fn find_on_paths_with(
    exe: &str,
    extra: Vec<PathBuf>,
    env: &impl Fn(&str) -> Option<OsString>,
    login_shell_path: Option<OsString>,
    platform: Platform,
) -> Option<PathBuf> {
    find_on_paths_matching_with(exe, extra, env, login_shell_path, platform, |_| true)
}

pub(crate) fn find_on_paths_matching_with(
    exe: &str,
    extra: Vec<PathBuf>,
    env: &impl Fn(&str) -> Option<OsString>,
    login_shell_path: Option<OsString>,
    platform: Platform,
    mut predicate: impl FnMut(&Path) -> bool,
) -> Option<PathBuf> {
    let names = candidate_names(exe, env, platform);
    let variants =
        |dir: PathBuf| -> Vec<PathBuf> { names.iter().map(|name| dir.join(name)).collect() };
    let from_path = |path: OsString| {
        std::env::split_paths(&path)
            .filter(|dir| !dir.as_os_str().is_empty())
            .flat_map(variants)
            .collect::<Vec<_>>()
    };
    let own_path = env("PATH");
    let login_first = platform == Platform::Unix && is_bare_system_path(own_path.as_deref());
    let own = own_path.map(from_path).unwrap_or_default();
    let shell = login_shell_path.map(from_path).unwrap_or_default();
    let mut candidates = if login_first {
        [shell, own].concat()
    } else {
        [own, shell].concat()
    };
    candidates.extend(
        extra
            .into_iter()
            .flat_map(|path| extra_variants(path, &names, platform)),
    );
    candidates.extend(
        node_version_manager_bins_with(env, platform)
            .into_iter()
            .flat_map(variants),
    );

    candidates
        .into_iter()
        .find(|path| is_runnable_candidate(path, platform) && predicate(path))
}
