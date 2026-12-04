//! Repository-scoped lookups for the Zeron-style Projects sidebar badge.
use opencode_plugin_runtime::process::{self, Encoding, Event, Spec};
use serde_json::Value;
use std::{sync::mpsc, time::Duration};
use url::{Position, Url};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Identity {
    host: String,
    repo: String,
    branch: String,
    head: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Status {
    Open,
    Draft,
    Merged,
    Closed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Request {
    pub number: u64,
    pub gitlab: bool,
    pub title: String,
    pub url: String,
    pub status: Status,
}

fn command(dir: &str, program: &str, args: &[&str]) -> Result<String, ()> {
    let mut env = vec![
        ("GH_PROMPT_DISABLED".into(), "1".into()),
        ("GIT_TERMINAL_PROMPT".into(), "0".into()),
    ];
    if program == "glab" {
        // Use the stored login for the selected host, as in Zeron's source_control/ext.rs.
        for key in [
            "GITLAB_TOKEN",
            "GITLAB_ACCESS_TOKEN",
            "OAUTH_TOKEN",
            "CI_JOB_TOKEN",
            "GLAB_ENABLE_CI_AUTOLOGIN",
            "GITLAB_HOST",
            "GITLAB_URI",
            "GITLAB_URL",
            "GITLAB_API_HOST",
        ] {
            env.push((key.into(), String::new()));
        }
    }
    let spec = Spec {
        program: program.into(),
        args: args.iter().map(|arg| (*arg).into()).collect(),
        env,
        cwd: if program == "git" {
            dir.into()
        } else {
            std::env::temp_dir().to_string_lossy().into_owned()
        },
        stdin: Vec::new(),
        keep_stdin: false,
        timeout: Some(Duration::from_secs(20)),
        encoding: Some(Encoding::Utf8),
        stderr_file: false,
        detached: false,
        capture_output: true,
    };
    let (send, receive) = mpsc::channel();
    let control = process::launch(spec, move |event| {
        let _ = send.send(event);
    });
    let mut output = String::new();
    for event in receive {
        match event {
            Event::Output { stream: 1, text } => {
                if output.len() + text.len() > 8 * 1024 * 1024 {
                    control.kill();
                    return Err(());
                }
                output.push_str(&text);
            }
            Event::Exit { code: Some(0), .. } => return Ok(output),
            // GraphQL returns structured schema errors even when the CLI exits unsuccessfully.
            Event::Exit { .. } if args.first() == Some(&"api") && args.contains(&"graphql") => {
                return Ok(output);
            }
            Event::Exit { .. } => return Err(()),
            _ => {}
        }
    }
    Err(())
}

pub(super) fn identify(dir: &str) -> (Option<String>, Option<Identity>) {
    let branch = super::read_local_git_branch(std::path::Path::new(dir));
    let identity = branch.as_deref().and_then(|branch| forge_identity(dir, branch));
    (branch, identity)
}

fn forge_identity(dir: &str, branch: &str) -> Option<Identity> {
    let upstream = command(
        dir,
        "git",
        &[
            "for-each-ref",
            "--format=%(push:remotename)%09%(push:remoteref)%09%(upstream:remotename)%09%(upstream:remoteref)",
            &format!("refs/heads/{branch}"),
        ],
    )
    .ok()?;
    let fields: Vec<_> = upstream
        .trim_end_matches(['\r', '\n'])
        .split('\t')
        .collect();
    let [push, push_ref, upstream, upstream_ref] = *fields.as_slice() else {
        return None;
    };
    let remote = if !push.is_empty() {
        push
    } else if !upstream.is_empty() {
        upstream
    } else {
        "origin"
    };
    let head_ref = if !push_ref.is_empty() {
        push_ref
    } else if remote == upstream {
        upstream_ref
    } else {
        ""
    };
    let head = head_ref
        .strip_prefix("refs/heads/")
        .unwrap_or(branch)
        .to_owned();
    let raw = command(dir, "git", &["remote", "get-url", "--push", "--", remote]).ok()?;
    let raw = raw.trim();
    let url = if raw.contains("://") {
        Url::parse(raw).ok()?
    } else {
        let (host, path) = raw.split_once(':')?;
        Url::parse(&format!("ssh://{host}/{path}")).ok()?
    };
    let host = match url.scheme() {
        "http" | "https" => url[Position::BeforeHost..Position::AfterPort].to_ascii_lowercase(),
        "ssh" | "git" => url.host_str()?.to_ascii_lowercase(),
        _ => return None,
    };
    let repo = url
        .path()
        .trim_matches('/')
        .trim_end_matches(".git")
        .to_owned();
    if !repo.contains('/')
        || repo.split('/').any(|part| {
            part.is_empty()
                || !part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
        })
    {
        return None;
    }
    if !matches!(host.as_str(), "github.com" | "gitlab.com")
        && command(
            dir,
            "glab",
            &["config", "get", "user", "--global", "--host", &host],
        )
        .ok()?
        .trim()
        .is_empty()
    {
        return None;
    }
    Some(Identity {
        host,
        repo,
        branch: branch.to_owned(),
        head,
    })
}

fn api(dir: &str, cli: &str, host: &str, path: &str) -> Result<Value, ()> {
    let output = command(dir, cli, &["api", "--hostname", host, path])?;
    serde_json::from_str(&output).map_err(|_| ())
}

fn encode(s: &str) -> String {
    url::form_urlencoded::byte_serialize(s.as_bytes())
        .collect::<String>()
        .replace('+', "%20")
}

#[derive(Default)]
pub(super) struct Search {
    cursor: Cursor,
    best: Option<Value>,
}

#[derive(Default)]
enum Cursor {
    #[default]
    Start,
    GitLabPage(String),
    HistoryMetadata,
    RestPage {
        source: u64,
        paths: Vec<String>,
        page: u64,
        previous: Option<u64>,
    },
}

pub(super) enum Page {
    More,
    Done(Option<Request>),
}

fn is_open(v: &Value) -> bool {
    matches!(v["state"].as_str(), Some("opened" | "open" | "OPEN"))
}

fn rank(v: &Value) -> (bool, Option<&str>) {
    (is_open(v), v["updated_at"].as_str())
}

fn consider(best: &mut Option<Value>, v: &Value) {
    if best.as_ref().is_none_or(|old| rank(v) > rank(old)) {
        *best = Some(v.clone());
    }
}

fn history_cursor(dir: &str, id: &Identity) -> Result<Cursor, ()> {
    let (source, paths) = if id.host == "github.com" {
        let repo = api(dir, "gh", &id.host, &format!("repos/{}", id.repo))?;
        let owner = repo["owner"]["login"].as_str().ok_or(())?;
        let head = encode(&format!("{owner}:{}", id.head));
        let mut paths = Vec::new();
        for base in [
            Some(id.repo.as_str()),
            repo["parent"]["full_name"].as_str(),
            repo["source"]["full_name"].as_str(),
        ]
        .into_iter()
        .flatten()
        {
            let path = format!(
                "repos/{base}/pulls?head={head}&state=all&sort=updated&direction=desc&per_page=100"
            );
            if !paths.contains(&path) {
                paths.push(path);
            }
        }
        (repo["id"].as_u64().ok_or(())?, paths)
    } else {
        let project = api(
            dir,
            "glab",
            &id.host,
            &format!("projects/{}", encode(&id.repo)),
        )?;
        let path = format!(
            "merge_requests?scope=all&source_branch={}&order_by=updated_at&sort=desc&per_page=100",
            encode(&id.head)
        );
        (project["id"].as_u64().ok_or(())?, vec![path])
    };
    Ok(Cursor::RestPage {
        source,
        paths,
        page: 1,
        previous: None,
    })
}

const GITHUB: &str = r#"query($owner:String!,$repo:String!,$head:String!){
  repository(owner:$owner,name:$repo){ref(qualifiedName:$head){
    open:associatedPullRequests(first:1,states:[OPEN],orderBy:{field:UPDATED_AT,direction:DESC}){
      nodes{number title html_url:url state draft:isDraft}
    }
    historical:associatedPullRequests(first:1,states:[MERGED,CLOSED],orderBy:{field:UPDATED_AT,direction:DESC}){
      nodes{number title html_url:url state draft:isDraft}
    }
  }}
}"#;

const GITLAB: &str = r#"query($repo:ID!,$head:String!,$after:String){
  project(fullPath:$repo){sourcedMergeRequests(sourceBranches:[$head],first:100,after:$after){
    nodes{iid title web_url:webUrl state draft updated_at:updatedAt}
    pageInfo{hasNextPage endCursor}
  }}
}"#;

fn graphql(
    dir: &str,
    cli: &str,
    host: &str,
    query: &str,
    variables: &[String],
) -> Result<Value, ()> {
    let query = format!("query={query}");
    let mut args = vec!["api", "--hostname", host, "graphql", "-f", &query];
    for field in variables {
        args.extend(["-f", field.as_str()]);
    }
    let output = command(dir, cli, &args)?;
    serde_json::from_str(&output).map_err(|_| ())
}

impl Search {
    // Each call performs one forge request. The watcher yields its worker slot between pages.
    pub(super) fn page(&mut self, dir: &str, id: &Identity) -> Result<Page, ()> {
        let gitlab = id.host != "github.com";
        match &mut self.cursor {
            Cursor::HistoryMetadata => {
                self.cursor = history_cursor(dir, id)?;
                return Ok(Page::More);
            }
            Cursor::RestPage {
                source,
                paths,
                page,
                previous,
            } => {
                let cli = if gitlab { "glab" } else { "gh" };
                let path = paths.last().ok_or(())?;
                let data = api(dir, cli, &id.host, &format!("{path}&page={page}"))?;
                let rows = data.as_array().ok_or(())?;
                let last = rows.last().and_then(|row| row["id"].as_u64());
                if rows.len() == 100 && (last.is_none() || *previous == last) {
                    return Err(());
                }
                let mut finished = rows.len() < 100;
                for v in rows {
                    let matched = if gitlab {
                        v["source_project_id"].as_u64() == Some(*source)
                            && v["source_branch"] == id.head
                    } else {
                        v["head"]["repo"]["id"].as_u64() == Some(*source)
                            && v["head"]["ref"] == id.head
                    };
                    if matched {
                        consider(&mut self.best, v);
                        if is_open(v) {
                            finished = true;
                            break;
                        }
                    }
                }
                if !finished {
                    *previous = last;
                    *page += 1;
                    return Ok(Page::More);
                }
                if paths.len() > 1 {
                    paths.pop();
                    *previous = None;
                    *page = 1;
                    return Ok(Page::More);
                }
            }
            Cursor::Start if !gitlab => {
                let (owner, repo) = id.repo.split_once('/').ok_or(())?;
                let vars = [
                    format!("owner={owner}"),
                    format!("repo={repo}"),
                    format!("head=refs/heads/{}", id.head),
                ];
                let response = graphql(dir, "gh", &id.host, GITHUB, &vars)?;
                if response["errors"].is_array() {
                    return Err(());
                }
                let reference = response["data"]["repository"].get("ref").ok_or(())?;
                if reference.is_null() {
                    self.cursor = Cursor::HistoryMetadata;
                    return Ok(Page::More);
                }
                for field in ["open", "historical"] {
                    if let Some(first) = reference[field]["nodes"].as_array().ok_or(())?.first() {
                        self.best = Some(first.clone());
                        break;
                    }
                }
            }
            cursor @ (Cursor::Start | Cursor::GitLabPage(_)) => {
                let mut vars = vec![format!("repo={}", id.repo), format!("head={}", id.head)];
                if let Cursor::GitLabPage(after) = cursor {
                    vars.push(format!("after={after}"));
                }
                let response = graphql(dir, "glab", &id.host, GITLAB, &vars)?;
                if let Some(errors) = response["errors"].as_array() {
                    if errors.iter().any(|e| {
                        e["extensions"]["code"] == "undefinedField"
                            && e["extensions"]["fieldName"] == "sourcedMergeRequests"
                    }) {
                        *cursor = Cursor::HistoryMetadata;
                        return Ok(Page::More);
                    }
                    return Err(());
                }
                let requests = &response["data"]["project"]["sourcedMergeRequests"];
                for v in requests["nodes"].as_array().ok_or(())? {
                    consider(&mut self.best, v);
                }
                let page = &requests["pageInfo"];
                if page["hasNextPage"].as_bool().ok_or(())? {
                    let next = page["endCursor"].as_str().ok_or(())?;
                    if matches!(cursor, Cursor::GitLabPage(old) if old == next) {
                        return Err(());
                    }
                    *cursor = Cursor::GitLabPage(next.into());
                    return Ok(Page::More);
                }
            }
        }
        self.best
            .as_ref()
            .map(|v| decode(v, gitlab, id))
            .transpose()
            .map(Page::Done)
    }
}

fn decode(v: &Value, gitlab: bool, id: &Identity) -> Result<Request, ()> {
    let status = match v["state"].as_str() {
        Some("open" | "opened" | "OPEN") if v["draft"] == true => Status::Draft,
        Some("open" | "opened" | "OPEN") => Status::Open,
        Some("merged" | "MERGED") => Status::Merged,
        Some("closed") if v["merged_at"].is_string() => Status::Merged,
        Some("closed" | "CLOSED") => Status::Closed,
        _ => return Err(()),
    };
    let url = v[if gitlab { "web_url" } else { "html_url" }]
        .as_str()
        .ok_or(())?;
    let link = Url::parse(url).map_err(|_| ())?;
    if link.scheme() != "https" || link[Position::BeforeHost..Position::AfterPort] != id.host {
        return Err(());
    }
    Ok(Request {
        gitlab,
        status,
        url: url.into(),
        title: v["title"].as_str().ok_or(())?.into(),
        number: {
            let number = &v[if gitlab { "iid" } else { "number" }];
            number
                .as_u64()
                .or_else(|| number.as_str()?.parse().ok())
                .ok_or(())?
        },
    })
}
