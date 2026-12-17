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
        // The fetch/push markers in remote -v are localized.
        .env("LC_ALL", "C")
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
    pub gitlab: bool,
    pub number: u64,
    pub title: &'a str,
    pub url: &'a str,
    pub source: &'a str,
    pub repository: &'a str,
    pub head: &'a str,
    pub base: &'a str,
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
        "--format=%(refname)%09%(HEAD)%09%(symref)%09%(upstream:remotename)%09%(push:remotename)%09%(objectname)%09%(upstream)",
        "refs/heads",
        "refs/remotes",
    ])?;
    let mut refs = Vec::new();
    let mut branch = None;
    let mut remote = None;
    let mut push_remote = None;
    let mut tips = BTreeMap::new();
    let mut defaults = BTreeMap::new();
    for (i, row) in listing.lines().enumerate() {
        if i >= 8192 {
            return Err("Too many branches to list (limit 8192).".into());
        }
        let mut fields = row.split('\t');
        let (Some(name), Some(head), Some(target), Some(upstream), Some(push), Some(tip), Some(tracking)) =
            (fields.next(), fields.next(), fields.next(), fields.next(), fields.next(), fields.next(), fields.next())
        else {
            return Err("Invalid branch listing".into());
        };
        if head == "*" {
            branch = Some(name);
            remote = Some(upstream).filter(|s| !s.is_empty());
            push_remote = Some(push).filter(|s| !s.is_empty());
        }
        if target.is_empty() {
            refs.push(name);
            if request.is_some() {
                tips.insert(name, (tip, tracking));
            }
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
    // Keep remote URLs (which can include credentials) out of plugin data.
    let need_urls = request.is_some() || target_repo.is_some();
    let listing = match git(if need_urls { &["remote", "-v"] } else { &["remote"] }) {
        Ok(listing) => listing,
        Err(error) if target_repo.is_some() => return Err(error),
        Err(_) => String::new(),
    };
    let mut remotes = BTreeMap::new();
    let source_remote = push_remote.or(remote).unwrap_or("origin");
    for row in listing.lines() {
        let (name, slug) = if need_urls {
            let Some((name, value)) = row.split_once('\t') else { continue };
            // Partial clones append the filter, e.g. "(fetch) [blob:none]".
            let Some((url, suffix)) = value.rsplit_once(" (fetch)") else { continue };
            if !suffix.is_empty() && !(suffix.starts_with(" [") && suffix.ends_with(']')) {
                continue;
            }
            (name, remote_slug(url))
        } else {
            (row, None)
        };
        if remotes.len() >= 8192 {
            return Err("Too many remotes to list (limit 8192).".into());
        }
        remotes.insert(name, slug);
    }
    let mut target_remote = target_repo.and_then(|repo| {
        remotes.iter().find_map(|(&name, slug)| same_repo(slug.as_deref()?, repo).then_some(name))
    });
    let mut default_ref = default_ref.map(str::to_owned);
    let request = request.and_then(|r| {
        // The source branch or its push repository can change while the watcher is running.
        let mut sources = listing.lines().filter_map(|row| {
            let (name, value) = row.split_once('\t')?;
            if name != source_remote { return None; }
            value.strip_suffix(" (push)")
        });
        if branch?.strip_prefix("refs/heads/")? != r.head
            || !same_repo(&remote_slug(sources.next()?)?, r.source) || sources.next().is_some()
        {
            return None;
        }
        let mut matches = remotes.iter().filter_map(|(&name, slug)| {
            if !same_repo(slug.as_deref()?, r.repository) { return None; }
            let tracking = format!("refs/remotes/{name}/{}", r.base);
            let &(tip, _) = tips.get(tracking.as_str())?;
            Some((name, tracking, tip))
        });
        let (name, tracking, tip) = matches.next()?;
        if matches.next().is_some() { return None; }
        let mut matched = vec![tracking];
        let local = format!("refs/heads/{}", r.base);
        // A local alias requires the same tip and destination, even for a fork.
        let same = same_repo(r.source, r.repository);
        if let Some(&(local_tip, upstream)) = tips.get(local.as_str())
            && local_tip == tip
            && (upstream == matched[0] || (upstream.is_empty() && same))
        {
            matched.push(local);
        }
        if target_repo.is_none() {
            target_remote = Some(name);
            default_ref = if same { matched.last() } else { matched.first() }.cloned();
        }
        Some(json!({
            "forge": if r.gitlab { "gitlab" } else { "github" },
            "number": r.number, "title": r.title, "url": r.url,
            "source": r.source, "target": r.repository, "headBranch": r.head,
            "baseBranch": r.base, "refs": matched,
        }))
    });
    Ok(
        json!({"root": root, "prefix": prefix, "repository":common, "branch":branch, "detached":detached,
        "remote":remote, "remotes":remotes.keys().collect::<Vec<_>>(), "refs":refs,
        "defaultRef":default_ref, "targetRemote":target_remote, "request":request}),
    )
}

fn same_repo(actual: &str, expected: &str) -> bool {
    actual == expected || (expected.starts_with("github.com/") && actual.eq_ignore_ascii_case(expected))
}

fn remote_slug(url: &str) -> Option<String> {
    let (authority, path) = if let Some((scheme, rest)) = url.split_once("://") {
        let (authority, path) = rest.split_once('/')?;
        let host = authority.rsplit('@').next()?;
        match scheme {
            "ssh" | "git" => (host.split_once(':').map_or(host, |(host, _)| host), path),
            "http" | "https" => (host, path),
            _ => return None,
        }
    } else {
        url.split_once(':')?
    };
    let host = authority.rsplit('@').next()?.to_ascii_lowercase();
    let path = path.trim_matches('/');
    Some(format!(
        "{host}/{}",
        path.strip_suffix(".git").unwrap_or(path)
    ))
}
