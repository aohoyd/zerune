#[cfg(not(windows))]
pub use std::process::Stdio;
#[cfg(not(windows))]
pub use tokio::process::{Child, ChildStdin, ChildStdout, Command};
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) mod cmd_shim;

pub fn npm_shim_target(shim: &std::path::Path) -> Option<std::path::PathBuf> {
    use std::io::Read as _;
    let is_shim = shim
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("cmd") || ext.eq_ignore_ascii_case("bat"));
    if !is_shim {
        return None;
    }
    let file = std::fs::File::open(shim).ok()?;
    if file.metadata().ok()?.len() > cmd_shim::MAX_SHIM_BYTES {
        return None;
    }
    let mut contents = String::new();
    file.take(cmd_shim::MAX_SHIM_BYTES)
        .read_to_string(&mut contents)
        .ok()?;
    let relative = match cmd_shim::parse(&contents)? {
        cmd_shim::ShimTarget::Exe(relative) => relative,
        cmd_shim::ShimTarget::Node { script, .. } => script,
    };
    let mut target = shim.parent()?.to_path_buf();
    target.extend(relative.split(['\\', '/']).filter(|part| !part.is_empty()));
    Some(target)
}
#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::{Child, ChildStdin, ChildStdout, Command, Stdio};

#[cfg(windows)]
const SPAWN_RETRY_DELAYS: [std::time::Duration; 3] = [
    std::time::Duration::from_millis(100),
    std::time::Duration::from_millis(300),
    std::time::Duration::from_millis(1000),
];

#[cfg(windows)]
fn sleep_off_runtime(delay: std::time::Duration) {
    match tokio::runtime::Handle::try_current() {
        Ok(handle) if handle.runtime_flavor() == tokio::runtime::RuntimeFlavor::MultiThread => {
            tokio::task::block_in_place(|| std::thread::sleep(delay));
        }
        _ => std::thread::sleep(delay),
    }
}

#[cfg(windows)]
fn spawn_retryable(error: &std::io::Error, image_age: Option<std::time::Duration>) -> bool {
    match error.raw_os_error() {
        Some(32 | 33) => true,
        Some(5) => image_age.is_some_and(|age| age < std::time::Duration::from_secs(60)),
        _ => false,
    }
}

pub(crate) fn ignores_stdin_eof(child: &mut Child) {
    #[cfg(windows)]
    child.ignore_stdin_eof();
    #[cfg(not(windows))]
    let _ = child;
}

#[cfg(unix)]
pub(crate) fn signal_target(child: &Child) -> Option<i32> {
    let pid = child.id()? as i32;
    Some(if unsafe { libc::getpgid(pid) } == pid {
        -pid
    } else {
        pid
    })
}
#[cfg(windows)]
pub(crate) fn signal_target(child: &Child) -> Option<std::sync::Arc<crate::windows_process::Job>> {
    Some(child.job.clone())
}

pub(crate) fn warm_in_background(pid: Option<u32>) {
    #[cfg(target_os = "macos")]
    if let Some(pid) = pid {
        set_background(pid, true);
    }
    #[cfg(not(target_os = "macos"))]
    let _ = pid;
}

pub(crate) fn warm_taken(pid: Option<u32>) {
    #[cfg(target_os = "macos")]
    if let Some(pid) = pid {
        set_background(pid, false);
        tokio::spawn(async move {
            for each in descendants(pid).await {
                if let Ok(pid) = u32::try_from(each.pid) {
                    set_background(pid, false);
                }
            }
        });
    }
    #[cfg(not(target_os = "macos"))]
    let _ = pid;
}

#[cfg(target_os = "macos")]
fn set_background(pid: u32, on: bool) {
    let value = if on { libc::PRIO_DARWIN_BG } else { 0 };
    let done = unsafe { libc::setpriority(libc::PRIO_DARWIN_PROCESS, pid, value) };
    if done != 0 {
        tracing::debug!(
            target: "first_word",
            pid,
            on,
            error = %std::io::Error::last_os_error(),
            "warm start priority not changed"
        );
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(not(unix), allow(dead_code))]
pub(crate) struct Tracked {
    pub(crate) pid: i32,
    start: Option<u64>,
}

#[cfg(unix)]
impl Tracked {
    #[allow(dead_code)]
    pub(crate) fn now(pid: i32) -> Self {
        Self {
            pid,
            start: proc_table::start_time(pid),
        }
    }
}

#[cfg(unix)]
pub(crate) async fn descendants(root: u32) -> Vec<Tracked> {
    let mut table = tokio::task::spawn_blocking(proc_table::read)
        .await
        .unwrap_or_default();
    if table.is_empty() {
        table = ps_table().await;
    }
    tree_of(root as i32, &table)
        .into_iter()
        .map(|pid| Tracked {
            pid,
            start: table
                .iter()
                .find(|entry| entry.pid == pid)
                .and_then(|entry| entry.start),
        })
        .collect()
}

#[cfg(unix)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ProcEntry {
    pid: i32,
    ppid: i32,
    pgid: i32,
    start: Option<u64>,
}

#[cfg(unix)]
fn tree_of(root: i32, table: &[ProcEntry]) -> Vec<i32> {
    let mut found = Vec::new();
    let mut frontier = vec![root];
    while let Some(parent) = frontier.pop() {
        for entry in table {
            if entry.ppid == parent && entry.pid > 1 && !found.contains(&entry.pid) {
                found.push(entry.pid);
                frontier.push(entry.pid);
            }
        }
    }
    found
}

#[cfg(unix)]
async fn ps_table() -> Vec<ProcEntry> {
    let Ok(out) = tokio::process::Command::new("ps")
        .args(["-A", "-o", "pid=,ppid=,pgid="])
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .await
    else {
        tracing::warn!("no process table (/proc or ps): agent descendants cannot be traced");
        return Vec::new();
    };
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|line| {
            let mut cols = line.split_whitespace().map(str::parse::<i32>);
            let (pid, ppid) = (cols.next()?.ok()?, cols.next()?.ok()?);
            let pgid = cols.next().and_then(Result::ok).unwrap_or(0);
            Some(ProcEntry {
                pid,
                ppid,
                pgid,
                start: proc_table::start_time(pid),
            })
        })
        .collect()
}

#[cfg(unix)]
mod proc_table {
    use super::ProcEntry;

    #[cfg(target_os = "linux")]
    pub(super) fn read() -> Vec<ProcEntry> {
        let Ok(dir) = std::fs::read_dir("/proc") else {
            return Vec::new();
        };
        dir.flatten()
            .filter_map(|entry| entry.file_name().to_str()?.parse::<i32>().ok())
            .filter_map(|pid| {
                let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
                let (ppid, pgid, start) = parse_stat(&stat)?;
                Some(ProcEntry {
                    pid,
                    ppid,
                    pgid,
                    start: Some(start),
                })
            })
            .collect()
    }

    #[cfg(target_os = "linux")]
    pub(super) fn start_time(pid: i32) -> Option<u64> {
        let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
        parse_stat(&stat).map(|(_, _, start)| start)
    }

    #[cfg(target_os = "macos")]
    pub(super) fn read() -> Vec<ProcEntry> {
        let count = unsafe { libc::proc_listallpids(std::ptr::null_mut(), 0) };
        if count <= 0 {
            return Vec::new();
        }
        let mut pids = vec![0 as libc::pid_t; count as usize + 64];
        let bytes = (pids.len() * std::mem::size_of::<libc::pid_t>()) as libc::c_int;
        let filled = unsafe { libc::proc_listallpids(pids.as_mut_ptr().cast(), bytes) };
        if filled <= 0 {
            return Vec::new();
        }
        pids.truncate((filled as usize).min(pids.len()));
        pids.into_iter()
            .filter_map(|pid| {
                let info = bsd_info(pid)?;
                Some(ProcEntry {
                    pid,
                    ppid: info.pbi_ppid as i32,
                    pgid: info.pbi_pgid as i32,
                    start: Some(start_of(&info)),
                })
            })
            .collect()
    }

    #[cfg(target_os = "macos")]
    pub(super) fn start_time(pid: i32) -> Option<u64> {
        bsd_info(pid).map(|info| start_of(&info))
    }

    #[cfg(target_os = "macos")]
    fn bsd_info(pid: i32) -> Option<libc::proc_bsdinfo> {
        unsafe {
            let mut info: libc::proc_bsdinfo = std::mem::zeroed();
            let size = std::mem::size_of::<libc::proc_bsdinfo>() as libc::c_int;
            let written = libc::proc_pidinfo(
                pid,
                libc::PROC_PIDTBSDINFO,
                0,
                (&mut info as *mut libc::proc_bsdinfo).cast(),
                size,
            );
            (written == size).then_some(info)
        }
    }

    #[cfg(target_os = "macos")]
    fn start_of(info: &libc::proc_bsdinfo) -> u64 {
        info.pbi_start_tvsec * 1_000_000 + info.pbi_start_tvusec
    }

    #[cfg(target_os = "linux")]
    pub(super) fn ppid(pid: i32) -> Option<i32> {
        let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
        parse_stat(&stat).map(|(ppid, _, _)| ppid)
    }

    #[cfg(target_os = "macos")]
    pub(super) fn ppid(pid: i32) -> Option<i32> {
        bsd_info(pid).map(|info| info.pbi_ppid as i32)
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    pub(super) fn ppid(_pid: i32) -> Option<i32> {
        None
    }

    #[cfg(target_os = "linux")]
    pub(super) fn exe(pid: i32) -> Option<std::path::PathBuf> {
        let link = std::fs::read_link(format!("/proc/{pid}/exe")).ok()?;
        let text = link.to_str()?;
        Some(text.strip_suffix(" (deleted)").unwrap_or(text).into())
    }

    #[cfg(target_os = "macos")]
    pub(super) fn exe(pid: i32) -> Option<std::path::PathBuf> {
        use std::os::unix::ffi::OsStrExt as _;
        let mut buf = vec![0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
        let len = unsafe { libc::proc_pidpath(pid, buf.as_mut_ptr().cast(), buf.len() as u32) };
        if len <= 0 {
            return None;
        }
        buf.truncate(len as usize);
        Some(std::ffi::OsStr::from_bytes(&buf).into())
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    pub(super) fn exe(_pid: i32) -> Option<std::path::PathBuf> {
        None
    }

    #[cfg(target_os = "linux")]
    pub(super) fn zombie(pid: i32) -> bool {
        std::fs::read_to_string(format!("/proc/{pid}/stat"))
            .ok()
            .and_then(|stat| {
                let rest = &stat[stat.rfind(')')? + 1..];
                rest.split_whitespace().next().map(|state| state == "Z")
            })
            .unwrap_or(false)
    }

    #[cfg(target_os = "linux")]
    pub(super) fn argv(pid: i32) -> Option<Vec<String>> {
        let raw = std::fs::read(format!("/proc/{pid}/cmdline")).ok()?;
        Some(
            raw.split(|byte| *byte == 0)
                .filter(|arg| !arg.is_empty())
                .map(|arg| String::from_utf8_lossy(arg).into_owned())
                .collect(),
        )
    }

    #[cfg(target_os = "linux")]
    pub(super) fn name(pid: i32) -> Option<String> {
        let comm = std::fs::read_to_string(format!("/proc/{pid}/comm")).ok()?;
        let comm = comm.trim_end_matches('\n');
        (!comm.is_empty()).then(|| comm.to_owned())
    }

    #[cfg(target_os = "macos")]
    pub(super) fn name(pid: i32) -> Option<String> {
        let info = bsd_info(pid)?;
        let field = |raw: &[libc::c_char]| {
            let bytes: Vec<u8> = raw
                .iter()
                .take_while(|byte| **byte != 0)
                .map(|byte| *byte as u8)
                .collect();
            (!bytes.is_empty()).then(|| String::from_utf8_lossy(&bytes).into_owned())
        };
        field(&info.pbi_name).or_else(|| field(&info.pbi_comm))
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    pub(super) fn name(_pid: i32) -> Option<String> {
        None
    }

    #[cfg(target_os = "macos")]
    pub(super) fn zombie(pid: i32) -> bool {
        bsd_info(pid).is_some_and(|info| info.pbi_status == 5)
    }

    #[cfg(target_os = "macos")]
    pub(super) fn argv(pid: i32) -> Option<Vec<String>> {
        let mut mib = [libc::CTL_KERN, libc::KERN_PROCARGS2, pid];
        let mut size: libc::size_t = 0;
        let asked = unsafe {
            libc::sysctl(
                mib.as_mut_ptr(),
                3,
                std::ptr::null_mut(),
                &mut size,
                std::ptr::null_mut(),
                0,
            )
        };
        if asked != 0 || size < 4 {
            return None;
        }
        let mut buf = vec![0u8; size];
        let read = unsafe {
            libc::sysctl(
                mib.as_mut_ptr(),
                3,
                buf.as_mut_ptr().cast(),
                &mut size,
                std::ptr::null_mut(),
                0,
            )
        };
        if read != 0 || size < 4 {
            return None;
        }
        buf.truncate(size);
        let argc = i32::from_ne_bytes(buf[..4].try_into().ok()?).max(0) as usize;
        let mut rest = &buf[4..];
        let path_end = rest.iter().position(|byte| *byte == 0)?;
        rest = &rest[path_end..];
        let start = rest.iter().position(|byte| *byte != 0)?;
        rest = &rest[start..];
        Some(
            rest.split(|byte| *byte == 0)
                .take(argc)
                .map(|arg| String::from_utf8_lossy(arg).into_owned())
                .collect(),
        )
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    pub(super) fn zombie(_pid: i32) -> bool {
        false
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    pub(super) fn argv(_pid: i32) -> Option<Vec<String>> {
        None
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    pub(super) fn read() -> Vec<ProcEntry> {
        Vec::new()
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    pub(super) fn start_time(_pid: i32) -> Option<u64> {
        None
    }

    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    pub(super) fn parse_stat(stat: &str) -> Option<(i32, i32, u64)> {
        let rest = &stat[stat.rfind(')')? + 1..];
        let fields: Vec<&str> = rest.split_whitespace().collect();
        Some((
            fields.get(1)?.parse().ok()?,
            fields.get(2)?.parse().ok()?,
            fields.get(19)?.parse().ok()?,
        ))
    }
}

pub type KnownServer = (String, Vec<String>);

pub fn unexpected_descendants(root: u32, known: &[KnownServer]) -> Vec<String> {
    #[cfg(unix)]
    {
        let launchers: Vec<(&KnownServer, KnownServer)> = known
            .iter()
            .filter_map(|server| Some((server, shell_exec_target(&server.0, &server.1)?)))
            .collect();
        let table = proc_table::read();
        if table.is_empty() {
            return vec!["(the process table can't be read)".to_owned()];
        }
        let root = root as i32;
        let group = table
            .iter()
            .any(|entry| entry.pid == root && entry.pgid == root)
            .then_some(root);
        let tree = group.map(|_| tree_of(root, &table)).unwrap_or_default();
        let mut shells: Vec<Vec<usize>> = Vec::new();
        let mut candidates: Vec<(i32, Option<u64>, Vec<String>)> = Vec::new();
        for entry in table.iter().filter(|entry| {
            entry.pid > 1
                && entry.pid != root
                && (entry.ppid == root
                    || (group == Some(entry.pgid) && !tree.contains(&entry.pid)))
        }) {
            if proc_table::zombie(entry.pid) {
                continue;
            }
            let argv = proc_table::argv(entry.pid).unwrap_or_default();
            if known
                .iter()
                .any(|(command, args)| started_as(&argv, command, args))
            {
                shells.push(
                    launchers
                        .iter()
                        .enumerate()
                        .filter(|(_, ((command, args), _))| started_as(&argv, command, args))
                        .map(|(slot, _)| slot)
                        .collect(),
                );
                continue;
            }
            candidates.push((entry.pid, entry.start, argv));
        }
        let options: Vec<Vec<usize>> = shells
            .into_iter()
            .chain(candidates.iter().map(|(_, _, argv)| {
                launchers
                    .iter()
                    .enumerate()
                    .filter(|(_, (_, (program, args)))| exec_matches(argv, program, args))
                    .map(|(slot, _)| slot)
                    .collect()
            }))
            .collect();
        let reserved = options.len() - candidates.len();
        let mut owner: Vec<Option<usize>> = vec![None; launchers.len()];
        for vertex in 0..options.len() {
            assign(
                vertex,
                &options,
                &mut owner,
                &mut vec![false; launchers.len()],
            );
        }
        let mut matched = vec![false; candidates.len()];
        for vertex in owner.iter().flatten() {
            if let Some(candidate) = vertex.checked_sub(reserved) {
                matched[candidate] = true;
            }
        }
        let mut found = Vec::new();
        for ((pid, start, argv), matched) in candidates.into_iter().zip(matched) {
            if matched {
                if still_same(pid, start) && !proc_table::zombie(pid) {
                    continue;
                }
                found.push(format!(
                    "{pid} (an MCP server that exited during the check)"
                ));
                continue;
            }
            let name = proc_table::name(pid)
                .or_else(|| {
                    let program = std::path::Path::new(argv.first()?).file_name()?;
                    Some(program.to_string_lossy().into_owned())
                })
                .unwrap_or_else(|| "?".to_owned());
            found.push(format!("{pid} {name}"));
        }
        found
    }
    #[cfg(not(unix))]
    {
        let _ = (root, known);
        Vec::new()
    }
}

#[cfg_attr(not(unix), allow(dead_code))]
fn assign(
    candidate: usize,
    options: &[Vec<usize>],
    owner: &mut [Option<usize>],
    seen: &mut [bool],
) -> bool {
    for &slot in &options[candidate] {
        if std::mem::replace(&mut seen[slot], true) {
            continue;
        }
        if owner[slot].is_none_or(|other| assign(other, options, owner, seen)) {
            owner[slot] = Some(candidate);
            return true;
        }
    }
    false
}

#[cfg_attr(not(unix), allow(dead_code))]
fn exec_matches(argv: &[String], program: &str, args: &[String]) -> bool {
    let name = |path: &str| {
        std::path::Path::new(path)
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default()
    };
    let is_program =
        |arg: &String| arg == program || (!program.contains('/') && name(arg) == program);
    let interpreter = argv.first().is_some_and(|first| is_interpreter(first));
    let at = if argv.first().is_some_and(is_program) {
        0
    } else if interpreter
        && argv.get(1).is_some_and(|script| {
            !script.starts_with('-') && script.contains('/') && is_program(script)
        })
    {
        1
    } else {
        return false;
    };
    argv[at + 1..].starts_with(args)
}

#[cfg_attr(not(unix), allow(dead_code))]
fn shell_exec_target(command: &str, args: &[String]) -> Option<KnownServer> {
    const SHELLS: [&str; 8] = ["sh", "bash", "zsh", "dash", "ksh", "mksh", "ash", "fish"];
    let shell = std::path::Path::new(command).file_name()?.to_str()?;
    if !SHELLS.contains(&shell) {
        return None;
    }
    let script = command_string(shell, args)?;
    let commands = shell_commands(&join_continuations(script), matches!(shell, "bash" | "zsh"))?;
    let only = commands.len() == 1;
    let mut commands = commands.into_iter();
    let last = commands.next_back()?;
    for earlier in commands {
        let (exec, rest) = leading_words(&earlier);
        if rest < earlier.len() && (exec || (rest > 0 && earlier[rest].starts_with('-'))) {
            return None;
        }
    }
    let (exec, rest) = leading_words(&last);
    let mut words = last.into_iter().skip(rest);
    let dynamic = |word: &String| word.contains('$') || word.contains('`');
    let program = words.next()?;
    let relative = program.contains('/') && !program.starts_with('/');
    if !(exec || only) || relative || program.starts_with('-') || dynamic(&program) {
        return None;
    }
    let mut args = Vec::new();
    for word in words {
        if dynamic(&word) {
            if args.is_empty() {
                return None;
            }
            break;
        }
        args.push(word);
    }
    if is_interpreter(&program) && args.first().is_none_or(|script| !script.starts_with('/')) {
        return None;
    }
    Some((program, args))
}

#[cfg_attr(not(unix), allow(dead_code))]
fn leading_words(words: &[String]) -> (bool, usize) {
    let mut exec = false;
    for (at, word) in words.iter().enumerate() {
        let assignment = word.split_once('=').is_some_and(|(name, _)| {
            !name.is_empty()
                && !name.starts_with(|c: char| c.is_ascii_digit())
                && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        });
        if !(assignment || matches!(word.as_str(), "exec" | "command" | "env" | "nohup")) {
            return (exec, at);
        }
        exec |= word == "exec";
    }
    (exec, words.len())
}

#[cfg_attr(not(unix), allow(dead_code))]
fn is_interpreter(program: &str) -> bool {
    const INTERPRETERS: [&str; 11] = [
        "node", "nodejs", "bun", "python", "python3", "ruby", "perl", "sh", "bash", "zsh", "dash",
    ];
    let name = std::path::Path::new(program)
        .file_name()
        .map(|name| name.to_string_lossy())
        .unwrap_or_default();
    INTERPRETERS.contains(&name.as_ref()) || name.starts_with("python3.")
}

#[cfg_attr(not(unix), allow(dead_code))]
fn command_string<'a>(shell: &str, args: &'a [String]) -> Option<&'a String> {
    let mut command_string = false;
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        let operands = match (shell, arg.as_str()) {
            (_, "--" | "-") => return rest.next().filter(|_| command_string),
            (
                "bash",
                "--login" | "--noprofile" | "--norc" | "--posix" | "--restricted" | "--verbose"
                | "--noediting",
            ) => 0,
            ("bash", "--rcfile" | "--init-file") => 1,
            ("zsh", "--emulate") => 1,
            ("fish", "--login" | "--interactive" | "--no-config" | "--private") => 0,
            ("fish", "-C" | "--init-command") => 1,
            (_, _) => match arg.strip_prefix('-').or_else(|| arg.strip_prefix('+')) {
                Some(flags)
                    if !flags.is_empty() && flags.chars().all(|c| c.is_ascii_alphabetic()) =>
                {
                    command_string |= arg.starts_with('-') && flags.contains('c');
                    flags.chars().filter(|c| matches!(c, 'o' | 'O')).count()
                }
                Some(_) => return None,
                None => return command_string.then_some(arg),
            },
        };
        for _ in 0..operands {
            rest.next()?;
        }
    }
    None
}

#[cfg_attr(not(unix), allow(dead_code))]
fn join_continuations(script: &str) -> String {
    let mut out = String::with_capacity(script.len());
    let (mut single, mut double) = (false, false);
    let mut chars = script.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\'' if !double => single = !single,
            '"' if !single => double = !double,
            '\\' if !single => {
                if chars.next_if_eq(&'\n').is_none() {
                    out.push(c);
                    out.extend(chars.next());
                }
                continue;
            }
            '#' if !single
                && !double
                && out.ends_with(|c: char| c.is_whitespace() || ";&|(".contains(c))
                || out.is_empty() =>
            {
                out.push(c);
                while let Some(c) = chars.next_if(|c| *c != '\n') {
                    out.push(c);
                }
                continue;
            }
            _ => {}
        }
        out.push(c);
    }
    out
}

#[cfg_attr(not(unix), allow(dead_code))]
#[derive(Default)]
struct ShellLexer {
    commands: Vec<Vec<String>>,
    words: Vec<String>,
    word: String,
    started: bool,
    quoted: bool,
    redirected: bool,
}

#[cfg_attr(not(unix), allow(dead_code))]
impl ShellLexer {
    fn end_word(&mut self) -> Option<()> {
        if std::mem::take(&mut self.started) {
            let word = std::mem::take(&mut self.word);
            if !std::mem::take(&mut self.redirected) {
                const COMPOUND: [&str; 19] = [
                    "{", "}", "!", "if", "then", "else", "elif", "fi", "while", "until", "do",
                    "done", "for", "case", "esac", "function", "select", "[[", "coproc",
                ];
                if self.words.is_empty() && !self.quoted && COMPOUND.contains(&word.as_str()) {
                    return None;
                }
                self.words.push(word);
            }
        }
        self.quoted = false;
        Some(())
    }

    fn end_command(&mut self) -> Option<()> {
        self.end_word()?;
        if self.redirected {
            return None;
        }
        if !self.words.is_empty() {
            self.commands.push(std::mem::take(&mut self.words));
        }
        Some(())
    }

    fn redirect(
        &mut self,
        first: char,
        chars: &mut std::iter::Peekable<std::str::Chars<'_>>,
    ) -> Option<()> {
        if self.started && !self.quoted && self.word.chars().all(|c| c.is_ascii_digit()) {
            self.word.clear();
            self.started = false;
        } else {
            self.end_word()?;
        }
        let mut operator = String::from(first);
        while let Some(c) = chars.next_if(|c| matches!(c, '<' | '>' | '&' | '|')) {
            operator.push(c);
        }
        if operator.contains("<<") || self.redirected {
            return None;
        }
        self.redirected = true;
        Some(())
    }

    fn substitution(&mut self, chars: &mut std::iter::Peekable<std::str::Chars<'_>>) -> Option<()> {
        chars.next_if_eq(&'(')?;
        self.word.push_str("$(");
        loop {
            match chars.next()? {
                ')' => break,
                '\'' | '"' | '`' | '(' | '$' | '\\' | '\n' => return None,
                c => self.word.push(c),
            }
        }
        self.word.push(')');
        Some(())
    }
}

#[cfg_attr(not(unix), allow(dead_code))]
fn shell_commands(script: &str, combined_redirects: bool) -> Option<Vec<Vec<String>>> {
    let mut lexer = ShellLexer::default();
    let mut chars = script.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            ' ' | '\t' => lexer.end_word()?,
            '#' if !lexer.started => while chars.next_if(|c| *c != '\n').is_some() {},
            '\n' | ';' => lexer.end_command()?,
            '&' if chars.next_if_eq(&'&').is_some() => lexer.end_command()?,
            '<' | '>' => lexer.redirect(c, &mut chars)?,
            '&' if combined_redirects && chars.peek() == Some(&'>') => {
                lexer.redirect(c, &mut chars)?
            }
            '&' | '|' | '(' | ')' | '`' => return None,
            '\'' => {
                lexer.started = true;
                lexer.quoted = true;
                loop {
                    match chars.next()? {
                        '\'' => break,
                        c => lexer.word.push(c),
                    }
                }
            }
            '"' => {
                lexer.started = true;
                lexer.quoted = true;
                loop {
                    match chars.next()? {
                        '"' => break,
                        '`' => return None,
                        '$' if chars.peek() == Some(&'{') => return None,
                        '$' if chars.peek() == Some(&'(') => lexer.substitution(&mut chars)?,
                        '\\' => match chars.next()? {
                            c @ ('$' | '`' | '"' | '\\') => lexer.word.push(c),
                            c => {
                                lexer.word.push('\\');
                                lexer.word.push(c);
                            }
                        },
                        c => lexer.word.push(c),
                    }
                }
            }
            '\\' => match chars.next()? {
                '\n' => return None,
                c => {
                    lexer.started = true;
                    lexer.quoted = true;
                    lexer.word.push(c);
                }
            },
            '$' if chars.peek() == Some(&'{') => return None,
            '$' if chars.peek() == Some(&'(') => {
                lexer.started = true;
                lexer.substitution(&mut chars)?;
            }
            c => {
                lexer.started = true;
                lexer.word.push(c);
            }
        }
    }
    lexer.end_command()?;
    Some(lexer.commands)
}

#[cfg_attr(not(unix), allow(dead_code))]
fn started_as(argv: &[String], command: &str, args: &[String]) -> bool {
    let name = |path: &str| {
        std::path::Path::new(path)
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default()
    };
    let wanted = name(command);
    (0..argv.len().min(3)).any(|i| {
        (argv[i] == command || (!wanted.is_empty() && name(&argv[i]) == wanted))
            && argv[i + 1..].starts_with(args)
    })
}

#[cfg(unix)]
fn still_same(pid: i32, recorded: Option<u64>) -> bool {
    match recorded {
        Some(start) => proc_table::start_time(pid) == Some(start),
        None => (unsafe { libc::kill(pid, 0) }) == 0,
    }
}

#[cfg(unix)]
pub(crate) async fn terminate_tree(tracked: &[Tracked], grace: std::time::Duration) {
    let recorded: Vec<(i32, Option<u64>)> = tracked
        .iter()
        .map(|process| (process.pid, process.start))
        .collect();
    let targets: Vec<(i32, Option<u64>)> = recorded
        .iter()
        .filter(|&&(pid, start)| still_same(pid, start))
        .map(|&(pid, start)| {
            if unsafe { libc::getpgid(pid) } == pid {
                (-pid, start)
            } else {
                (pid, start)
            }
        })
        .collect();
    let alive = |target: i32| unsafe { libc::kill(target, 0) } == 0;
    let current = |&(target, start): &(i32, Option<u64>)| {
        if target < 0 {
            alive(target)
        } else {
            still_same(target, start)
        }
    };
    for target in &targets {
        if current(target) {
            crate::send_signal(&target.0, crate::Signal::Term);
        }
    }
    let deadline = tokio::time::Instant::now() + grace;
    while targets.iter().any(current) && tokio::time::Instant::now() < deadline {
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    for target in &targets {
        if current(target) {
            crate::send_signal(&target.0, crate::Signal::Kill);
        }
    }
}







pub mod owned;
pub mod registry;
pub use registry::spawn as spawn_agent;
