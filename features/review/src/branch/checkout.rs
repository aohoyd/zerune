//! Local checkout inputs shared by the picker and native branch comparison.
//! Resolving a file location needs only the filesystem; listing refs is opt-in.
use super::git::{command, line};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::io::{Read, Seek};
use std::path::Path;
use std::time::{Duration, Instant};

/// Use anonymous file handles so a helper inheriting stdout cannot keep a pipe reader blocked
/// after the Git process exits. Only bounded UTF-8 output is brought into the host heap.
fn read_git(root: &Path, args: &[&str], overall_deadline: Instant) -> Result<String, String> {
    const LIMIT: u64 = 8 * 1024 * 1024;
    let now = Instant::now();
    if now >= overall_deadline {
        return Err("Checkout discovery timed out".into());
    }
    let deadline = overall_deadline.min(now + Duration::from_secs(5));
    let io = |error: std::io::Error| error.to_string();
    let mut output = tempfile::tempfile().map_err(io)?;
    let mut errors = tempfile::tempfile().map_err(io)?;
    let mut child = command(root, None, args)
        .stdout(output.try_clone().map_err(io)?)
        .stderr(errors.try_clone().map_err(io)?)
        .spawn()
        .map_err(io)?;
    let mut sleep = Duration::from_millis(1);
    let status = loop {
        let state = (|| {
            if output.metadata()?.len() > LIMIT || errors.metadata()?.len() > LIMIT {
                return Err(std::io::Error::other(
                    "Checkout discovery output exceeds 8 MiB",
                ));
            }
            if Instant::now() >= deadline {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::TimedOut,
                    "Checkout discovery timed out",
                ));
            }
            child.try_wait()
        })();
        match state {
            Ok(Some(status)) => break status,
            Ok(None) => {
                std::thread::sleep(sleep.min(deadline.saturating_duration_since(Instant::now())));
                sleep = (sleep * 2).min(Duration::from_millis(25));
            }
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(error.to_string());
            }
        }
    };
    if !status.success() {
        errors.rewind().map_err(io)?;
        let mut bytes = Vec::new();
        errors.take(4096).read_to_end(&mut bytes).map_err(io)?;
        return Err(format!(
            "Git {}: {}",
            args[0],
            String::from_utf8_lossy(&bytes).trim()
        ));
    }
    output.rewind().map_err(io)?;
    let mut bytes = Vec::new();
    output.take(LIMIT + 1).read_to_end(&mut bytes).map_err(io)?;
    if bytes.len() as u64 > LIMIT {
        return Err("Checkout discovery output exceeds 8 MiB".into());
    }
    line(bytes)
}

pub fn discover(
    directory: &Path,
    with_refs: bool,
    target_repo: Option<&str>,
) -> Result<Value, String> {
    discover_with_request(directory, with_refs, target_repo, None)
}

pub struct RequestBase<'a> {
    pub repository: &'a str,
    pub head: &'a str,
    pub base: &'a str,
    pub same_repository: bool,
}

pub fn discover_with_request(
    directory: &Path,
    with_refs: bool,
    target_repo: Option<&str>,
    request: Option<RequestBase<'_>>,
) -> Result<Value, String> {
    let deadline = Instant::now() + Duration::from_secs(10);
    let directory = directory.canonicalize().map_err(|e| e.to_string())?;
    let root =
        super::checkout_root(&directory).ok_or("The session is outside a Git working tree.")?;
    let relative = directory.strip_prefix(&root).map_err(|e| e.to_string())?;
    let mut prefix = relative
        .to_str()
        .ok_or("Non-UTF-8 checkout path")?
        .replace(std::path::MAIN_SEPARATOR, "/");
    if !prefix.is_empty() {
        prefix.push('/');
    }
    if !with_refs {
        return Ok(json!({"root": root, "prefix": prefix}));
    }
    let git = |args: &[&str]| read_git(&root, args, deadline);
    let common = git(&["rev-parse", "--path-format=absolute", "--git-common-dir"])?;
    let listing = git(&[
        "for-each-ref",
        "--count=8193",
        "--format=%(refname)%09%(HEAD)%09%(symref)%09%(upstream:remotename)",
        "refs/heads",
        "refs/remotes",
    ])?;
    let mut refs = Vec::new();
    let mut branch = None;
    let mut remote = None;
    let mut defaults = BTreeMap::new();
    for (i, row) in listing.lines().enumerate() {
        if i >= 8192 {
            return Err("Too many branches to list (limit 8192).".into());
        }
        let mut fields = row.split('\t');
        let (Some(name), Some(head), Some(target), Some(upstream)) =
            (fields.next(), fields.next(), fields.next(), fields.next())
        else {
            return Err("Invalid branch listing".into());
        };
        if head == "*" {
            branch = Some(name);
            remote = Some(upstream).filter(|s| !s.is_empty());
        }
        if target.is_empty() {
            refs.push(name);
        } else if let Some(key) = name
            .strip_prefix("refs/remotes/")
            .and_then(|s| s.strip_suffix("/HEAD"))
        {
            defaults.insert(key, target);
        }
    }
    let detached = if branch.is_none() {
        let id = git(&["rev-parse", "--revs-only", "HEAD"])?;
        (!id.is_empty()).then_some(id)
    } else {
        None
    };
    let default_ref = remote
        .and_then(|key| defaults.get(key))
        .or_else(|| defaults.get("origin"))
        .or_else(|| {
            if defaults.len() == 1 {
                defaults.values().next()
            } else {
                None
            }
        })
        .copied()
        .filter(|name| {
            refs.contains(name)
                && branch.and_then(|b| b.strip_prefix("refs/heads/"))
                    != name
                        .strip_prefix("refs/remotes/")
                        .and_then(|n| n.split_once('/'))
                        .map(|(_, b)| b)
        });
    // The branch can change between the sidebar lookup and this Git read.
    let request = request.filter(|r| {
        target_repo.is_none() && branch.and_then(|b| b.strip_prefix("refs/heads/")) == Some(r.head)
    });
    let target_remote = match target_repo.or_else(|| request.as_ref().map(|r| r.repository)) {
        Some(repo) => git(&["remote", "-v"])?.lines().find_map(|r| {
            let (name, value) = r.split_once('\t')?;
            let url = value.strip_suffix(" (fetch)")?;
            (remote_slug(url).as_deref() == Some(repo)).then(|| name.to_owned())
        }),
        None => None,
    };
    let mut default_ref = default_ref.map(str::to_owned);
    if let (Some(request), Some(remote)) = (request, target_remote.as_deref()) {
        let tracking = format!("refs/remotes/{remote}/{}", request.base);
        let local = format!("refs/heads/{}", request.base);
        let tracked = refs.contains(&tracking.as_str());
        // Prefer the short local name only when it represents the target tip.
        // A stale local branch must not override its remote-tracking ref.
        if request.same_repository && refs.contains(&local.as_str())
            && (!tracked || git(&["rev-parse", &local, &tracking]).is_ok_and(|tips| {
                tips.split_once('\n').is_some_and(|(a, b)| a == b)
            }))
        {
            default_ref = Some(local);
        } else if tracked {
            default_ref = Some(tracking);
        }
    }
    Ok(
        json!({"root": root, "prefix": prefix, "repository":common, "branch":branch, "detached":detached,
        "remote":remote, "refs":refs, "defaultRef":default_ref, "targetRemote":target_remote}),
    )
}

fn remote_slug(url: &str) -> Option<String> {
    let (authority, path) = if let Some((_, rest)) = url.split_once("://") {
        rest.split_once('/')?
    } else {
        url.split_once(':')?
    };
    let host = authority.rsplit('@').next()?;
    let path = path.trim_end_matches('/');
    Some(format!(
        "{host}/{}",
        path.strip_suffix(".git").unwrap_or(path)
    ))
}
