#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ShimTarget {
    Exe(String),
    Node { script: String, args: Vec<String> },
}

#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) const MAX_SHIM_BYTES: u64 = 16 * 1024;

const STRUCTURE: &[&str] = &[
    "",
    "echo off",
    "goto start",
    ":start",
    ":find_dp0",
    "set dp0=%~dp0",
    "exit /b",
    "exit /b %errorlevel%",
    "setlocal",
    "endlocal",
    "call :find_dp0",
    ")",
    ") else (",
    "set pathext=%pathext:;.js;=;%",
    "if exist \"%dp0%\\node.exe\" (",
    "if exist \"%~dp0\\node.exe\" (",
    "set \"_prog=%dp0%\\node.exe\"",
    "set \"_prog=node\"",
];

const LAUNCH_PREFIX: &str = "endlocal & goto #_undefined_# 2>nul || title %comspec% & ";

const DIR_PREFIXES: [&str; 2] = ["%dp0%\\", "%~dp0\\"];

const NODE_PROGRAMS: [&str; 4] = [
    "\"%_prog%\"",
    "\"%dp0%\\node.exe\"",
    "\"%~dp0\\node.exe\"",
    "node",
];

pub(crate) fn parse(contents: &str) -> Option<ShimTarget> {
    let mut target: Option<ShimTarget> = None;
    for line in contents.lines() {
        let line = line.trim();
        let line = line.strip_prefix('@').unwrap_or(line).trim_start();
        let lower = line.to_ascii_lowercase();
        if STRUCTURE.contains(&lower.as_str()) {
            continue;
        }
        let launch = parse_launch(line)?;
        if target.as_ref().is_some_and(|seen| *seen != launch) {
            return None;
        }
        target = Some(launch);
    }
    target
}

fn parse_launch(line: &str) -> Option<ShimTarget> {
    let lower = line.to_ascii_lowercase();
    let start = if lower.starts_with(LAUNCH_PREFIX) {
        LAUNCH_PREFIX.len()
    } else {
        0
    };
    let rest = line[start..].trim_end().strip_suffix("%*")?.trim_end();
    let inner = rest.strip_suffix('"')?;
    let open = inner.rfind('"')?;
    let quoted = &inner[open + 1..];
    let relative = DIR_PREFIXES.iter().find_map(|prefix| {
        quoted
            .get(..prefix.len())
            .filter(|head| head.eq_ignore_ascii_case(prefix))
            .map(|_| &quoted[prefix.len()..])
    })?;
    if relative.is_empty() || !safe(relative) {
        return None;
    }
    let head = rest[..open].trim();
    if head.is_empty() {
        let extension = relative.rsplit_once('.')?.1;
        return (extension.eq_ignore_ascii_case("exe") || extension.eq_ignore_ascii_case("com"))
            .then(|| ShimTarget::Exe(relative.to_owned()));
    }
    let program = NODE_PROGRAMS.iter().find(|program| {
        head.get(..program.len())
            .is_some_and(|candidate| candidate.eq_ignore_ascii_case(program))
            && head[program.len()..]
                .chars()
                .next()
                .is_none_or(char::is_whitespace)
    })?;
    let args: Vec<String> = head[program.len()..]
        .split_whitespace()
        .map(str::to_owned)
        .collect();
    args.iter().all(|arg| safe(arg)).then(|| ShimTarget::Node {
        script: relative.to_owned(),
        args,
    })
}

fn safe(text: &str) -> bool {
    !text.chars().any(|c| {
        matches!(c, '%' | '"' | '!' | '^' | '&' | '|' | '<' | '>' | '(' | ')') || c.is_control()
    })
}
