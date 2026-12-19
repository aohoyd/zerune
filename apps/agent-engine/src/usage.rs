//! Read only the active CLI login, following Zeron's engine/agent_accounts.rs.
use std::{env, path::PathBuf};

use serde_json::{Value, json};
use zerune_proto::{HarnessId, plan_usage};

fn directory(variable: &str, default: &str) -> Option<PathBuf> {
    env::var_os(variable)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::home_dir().map(|dir| dir.join(default)))
}

fn json_file(path: PathBuf) -> Option<Value> {
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}

fn claude_login() -> Option<Value> {
    let dir = directory("CLAUDE_CONFIG_DIR", ".claude")?;
    #[cfg(target_os = "macos")]
    {
        use sha2::{Digest, Sha256};
        let mut service = String::from("Claude Code-credentials");
        if env::var_os("CLAUDE_CONFIG_DIR").is_some_and(|v| !v.is_empty()) {
            let hash = format!("{:x}", Sha256::digest(dir.to_string_lossy().as_bytes()));
            service.push('-');
            service.push_str(&hash[..8]);
        }
        let output = std::process::Command::new("/usr/bin/security")
            .args([
                "find-generic-password",
                "-s",
                &service,
                "-a",
                &env::var("USER").ok()?,
                "-w",
            ])
            .output()
            .ok()?;
        if output.status.success() {
            return serde_json::from_slice(&output.stdout).ok();
        }
        if output.status.code() != Some(44) {
            return None;
        }
    }
    json_file(dir.join(".credentials.json"))
}

#[derive(PartialEq)]
struct Login {
    harness: HarnessId,
    token: String,
    account: Option<String>,
}

fn login(id: &str) -> Option<Login> {
    let (harness, token, account) = match id {
        "codex" => {
            let data = json_file(directory("CODEX_HOME", ".codex")?.join("auth.json"))?;
            (
                HarnessId::Codex,
                data.pointer("/tokens/access_token")?.as_str()?.to_owned(),
                data.pointer("/tokens/account_id")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
            )
        }
        "claude-code" => {
            let data = claude_login()?;
            (
                HarnessId::ClaudeCode,
                data.pointer("/claudeAiOauth/accessToken")?
                    .as_str()?
                    .to_owned(),
                None,
            )
        }
        _ => return None,
    };
    Some(Login {
        harness,
        token,
        account,
    })
}

struct Response {
    status: u16,
    retry_after: Option<String>,
    body: Vec<u8>,
}

impl Login {
    fn endpoint(&self) -> &'static str {
        match self.harness {
            HarnessId::Codex => "https://chatgpt.com/backend-api/wham/usage",
            HarnessId::ClaudeCode => "https://api.anthropic.com/api/oauth/usage",
            _ => unreachable!(),
        }
    }

    fn headers(&self) -> Vec<(&'static str, String)> {
        let mut headers = vec![("Authorization", format!("Bearer {}", self.token))];
        if let Some(account) = &self.account {
            headers.push(("chatgpt-account-id", account.clone()));
        }
        if self.harness == HarnessId::ClaudeCode {
            headers.push(("anthropic-beta", "oauth-2025-04-20".into()));
            headers.push(("Content-Type", "application/json".into()));
        }
        headers
    }
}

// Use the system HTTPS transport on macOS. Login headers travel on stdin and
// never appear in the child process arguments. Ignore user curl configuration.
#[cfg(target_os = "macos")]
async fn request(active: &Login) -> Option<Response> {
    use std::{
        io::Write,
        process::{Command, Stdio},
    };
    let mut input = Vec::new();
    for (name, value) in active.headers() {
        if value.contains(['\r', '\n']) {
            return None;
        }
        writeln!(&mut input, "{name}: {value}").ok()?;
    }
    let mut child = Command::new("/usr/bin/curl")
        .args([
            "-q",
            "--silent",
            "--max-time",
            "20",
            "--header",
            "@-",
            "--write-out",
            "\n%{http_code}\n%header{retry-after}",
            active.endpoint(),
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .ok()?;
    child.stdin.take()?.write_all(&input).ok()?;
    let out = child.wait_with_output().ok()?;
    if !out.status.success() {
        return None;
    }
    let text = std::str::from_utf8(&out.stdout).ok()?;
    let (text, retry) = text.rsplit_once('\n')?;
    let (body, status) = text.rsplit_once('\n')?;
    Some(Response {
        status: status.parse().ok()?,
        retry_after: Some(retry.trim().into()),
        body: body.as_bytes().to_vec(),
    })
}

#[cfg(not(target_os = "macos"))]
async fn request(active: &Login) -> Option<Response> {
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(20))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .ok()?;
    let mut request = client.get(active.endpoint());
    for (name, value) in active.headers() {
        request = request.header(name, value);
    }
    let reply = request.send().await.ok()?;
    Some(Response {
        status: reply.status().as_u16(),
        retry_after: reply
            .headers()
            .get("retry-after")
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned),
        body: reply.bytes().await.ok()?.to_vec(),
    })
}

pub async fn read(id: &str, blocked_login: Option<&str>) -> Option<Value> {
    use sha2::{Digest, Sha256};
    let active = login(id)?;
    // A changed login may probe immediately even while the previous login is backing off.
    let fingerprint = format!("{:x}", Sha256::digest(active.token.as_bytes()));
    if blocked_login == Some(&fingerprint) {
        return Some(json!({"stillBlocked":true}));
    }
    let reply = request(&active).await?;
    if !(200..300).contains(&reply.status) {
        let delay = reply.retry_after.as_deref().and_then(|s| {
            s.parse::<u64>().ok().or_else(|| {
                let date = chrono::DateTime::parse_from_rfc2822(s).ok()?;
                Some((date.timestamp() - chrono::Utc::now().timestamp()).max(0) as u64)
            })
        });
        return Some(
            json!({"login":fingerprint,"status":reply.status,"retryAfter":delay.unwrap_or(60)}),
        );
    }
    let body: Value = serde_json::from_slice(&reply.body).ok()?;
    if let (Some(expected), Some(actual)) = (&active.account, body["account_id"].as_str())
        && expected != actual
    {
        return None;
    }
    if login(id).as_ref() != Some(&active) {
        return None;
    }
    let (windows, _) = plan_usage::from_reply(active.harness, &body)?;
    // Zeron groups all short Codex windows under "Session". Preserve their
    // reported duration for the header, including accounts with only one window.
    let mut spans = ["primary_window", "secondary_window"]
        .into_iter()
        .filter_map(|key| {
            let w = &body["rate_limit"][key];
            w["used_percent"]
                .as_f64()
                .map(|_| w["limit_window_seconds"].as_u64())
        });
    let windows: Vec<_> = windows
        .into_iter()
        .map(|w| {
            let span = spans.next().flatten();
            let label = match (active.harness, w.label.as_str(), span) {
                (HarnessId::ClaudeCode, "Session", _) => "5h".into(),
                (HarnessId::Codex, "Session", Some(seconds))
                    if seconds > 0 && seconds % 3600 == 0 =>
                {
                    format!("{}h", seconds / 3600)
                }
                (HarnessId::Codex, "Session", Some(seconds)) if seconds >= 60 => {
                    format!("{}m", seconds / 60)
                }
                _ => w.label,
            };
            json!({"label": label, "used": w.used_fraction.clamp(0., 1.) * 100.})
        })
        .collect();
    Some(json!({"windows":windows}))
}
