//! Repository-scoped lookups for the Zeron-style Projects sidebar badge.
use opencode_plugin_runtime::process::{self, Encoding, Event, Spec};
use serde_json::Value;
use std::{sync::mpsc, time::Duration};
use url::{Position, Url};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Identity {
    host: String,
    repo: String,
    head: String,
    revision: Option<String>,
}

pub(super) use super::change_request::{Request, Status};

fn command(program: &str, args: &[&str]) -> Result<String, ()> {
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
        cwd: std::env::temp_dir().to_string_lossy().into_owned(),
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
        drop(send.send(event));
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

impl Identity {
    pub(super) fn heap_bytes(&self) -> usize {
        self.host.capacity() + self.repo.capacity() + self.head.capacity()
            + self.revision.as_ref().map_or(0, String::capacity)
    }

    pub(super) fn from_snapshot(source: &Value) -> Option<Self> {
        Some(Self {
            host: source["host"].as_str()?.into(),
            repo: source["repository"].as_str()?.into(),
            head: source["branch"].as_str()?.into(),
            revision: source["revision"].as_str().map(str::to_owned),
        })
    }

    fn supported(&self) -> bool {
        matches!(self.host.as_str(), "github.com" | "gitlab.com")
            || command("glab", &["config", "get", "user", "--global", "--host", &self.host])
                .is_ok_and(|user| !user.trim().is_empty())
    }
}

fn api(cli: &str, host: &str, path: &str) -> Result<Value, ()> {
    let output = command(cli, &["api", "--hostname", host, path])?;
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

fn history_cursor(id: &Identity) -> Result<Cursor, ()> {
    let (source, paths) = if id.host == "github.com" {
        let repo = api("gh", &id.host, &format!("repos/{}", id.repo))?;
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
      nodes{number title html_url:url state draft:isDraft baseRefName headRefName headRepository{nameWithOwner}}
    }
    historical:associatedPullRequests(first:1,states:[MERGED,CLOSED],orderBy:{field:UPDATED_AT,direction:DESC}){
      nodes{number title html_url:url state draft:isDraft}
    }
  }}
}"#;

const GITLAB: &str = r#"query($repo:ID!,$head:String!,$after:String){
  project(fullPath:$repo){sourcedMergeRequests(sourceBranches:[$head],first:100,after:$after){
    nodes{iid title web_url:webUrl state draft updated_at:updatedAt target_branch:targetBranch sourceBranch sourceProject{fullPath}}
    pageInfo{hasNextPage endCursor}
  }}
}"#;

fn graphql(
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
    let output = command(cli, &args)?;
    serde_json::from_str(&output).map_err(|_| ())
}

impl Search {
    // Each call performs one forge request. The watcher yields its worker slot between pages.
    pub(super) fn page(&mut self, id: &Identity) -> Result<Page, ()> {
        let gitlab = id.host != "github.com";
        if matches!(self.cursor, Cursor::Start) && !id.supported() { return Ok(Page::Done(None)); }
        match &mut self.cursor {
            Cursor::HistoryMetadata => {
                self.cursor = history_cursor(id)?;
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
                let data = api(cli, &id.host, &format!("{path}&page={page}"))?;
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
                let response = graphql("gh", &id.host, GITHUB, &vars)?;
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
                        if field == "open" && (first["headRefName"] != id.head
                            || !first["headRepository"]["nameWithOwner"].as_str().is_some_and(|p| p.eq_ignore_ascii_case(&id.repo)))
                        {
                            // A commit can also be associated with a PR from a different fork.
                            self.cursor = Cursor::HistoryMetadata;
                            return Ok(Page::More);
                        }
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
                let response = graphql("glab", &id.host, GITLAB, &vars)?;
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
                    if is_open(v) && (v["sourceBranch"] != id.head || v["sourceProject"]["fullPath"] != id.repo) {
                        continue;
                    }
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
        target: if matches!(status, Status::Open | Status::Draft) {
            review_target(v, gitlab, id, &link).map(std::sync::Arc::new)
        } else {
            None
        },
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

fn review_target(v: &Value, gitlab: bool, id: &Identity, link: &Url) -> Option<super::change_request::Target> {
    // Both the GraphQL and REST responses link to the destination project.
    let (path, _) = link.path().strip_prefix('/')?.rsplit_once(if gitlab { "/-/merge_requests/" } else { "/pull/" })?;
    let base = if gitlab {
        v["target_branch"].as_str()?
    } else {
        v["baseRefName"].as_str().or_else(|| v["base"]["ref"].as_str())?
    };
    Some(super::change_request::Target {
        source: format!("{}/{}", id.host, id.repo),
        repository: format!("{}/{path}", id.host),
        head: id.head.clone(),
        base: base.to_owned(),
    })
}
