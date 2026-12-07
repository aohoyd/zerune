use crate::{DisplayIdentity, ReviewSource};
use anyhow::{Context, Result};
use gix::{bstr::ByteSlice, remote::Direction};

pub(crate) fn identity(repo: &gix::Repository) -> Result<(DisplayIdentity, Option<ReviewSource>)> {
    let head = repo.head()?;
    let revision = head.id().map(|id| id.to_string());
    let Some(name) = head.referent_name() else {
        return Ok((
            DisplayIdentity::Detached {
                commit: revision.context("detached HEAD has no commit")?,
            },
            None,
        ));
    };
    let branch = name.shorten().to_str()?.to_owned();
    let push_remote = repo.branch_remote_name(name.shorten(), Direction::Push);
    let upstream = repo.branch_remote_name(name.shorten(), Direction::Fetch);
    let remote = push_remote
        .as_ref()
        .or(upstream.as_ref())
        .map(|r| r.as_bstr().to_str())
        .transpose()?
        .unwrap_or("origin");
    let push_ref = repo
        .branch_remote_ref_name(name, Direction::Push)
        .and_then(Result::ok);
    let remote_ref = push_ref.or_else(|| {
        (push_remote == upstream)
            .then(|| repo.branch_remote_ref_name(name, Direction::Fetch)?.ok())
            .flatten()
    });
    let head_branch = remote_ref
        .as_ref()
        .map(|n| n.shorten().to_str())
        .transpose()?
        .unwrap_or(&branch);
    let review = review_source(repo, remote, head_branch, revision);
    Ok((DisplayIdentity::Branch { name: branch }, review))
}

pub(crate) fn review_source(
    repo: &gix::Repository,
    remote: &str,
    branch: &str,
    revision: Option<String>,
) -> Option<ReviewSource> {
    let remote = repo.find_remote(remote).ok()?;
    let url = remote.url(Direction::Push)?;
    let mut host = url.host()?.to_ascii_lowercase();
    use gix::url::Scheme;
    match url.scheme {
        Scheme::Http | Scheme::Https => {
            if let Some(port) = url.port {
                host = format!("{host}:{port}");
            }
        }
        Scheme::Ssh | Scheme::Git => {}
        _ => return None,
    }
    let repository = url
        .path
        .to_str()
        .ok()?
        .trim_matches('/')
        .trim_end_matches(".git");
    if !repository.contains('/')
        || repository.split('/').any(|p| {
            p.is_empty()
                || p == "."
                || p == ".."
                || !p
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
        })
    {
        return None;
    }
    Some(ReviewSource {
        host,
        repository: repository.into(),
        branch: branch.into(),
        revision,
    })
}
