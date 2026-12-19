use serde::Deserialize;
use serde_json::{Value, json};

use super::{Protocol, Server};
use crate::HarnessError;

pub const CREDENTIALS_ENV: &str = "ZERON_OPENCODE_CREDENTIALS";

pub const LABEL: &str = "Zeron Cloud";

#[derive(Debug, Clone, PartialEq, Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Handoff {
    #[serde(rename = "integrationID")]
    pub integration_id: String,
    pub value: Value,
}

pub fn parse(raw: &str) -> Result<Vec<Handoff>, HarnessError> {
    serde_json::from_str(raw).map_err(|e| {
        HarnessError::Protocol(format!("Cloud's OpenCode sign-ins are malformed: {e}"))
    })
}

pub(super) async fn install(server: &Server, logins: &[Handoff]) -> Result<(), HarnessError> {
    match server.protocol().await {
        Protocol::V2 => install_v2(server, logins).await,
        Protocol::V1 => write_v1_auth(&v1_auth_file(), logins),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Entry {
    id: String,
    #[serde(rename = "integrationID")]
    integration_id: String,
    #[serde(default)]
    label: String,
    #[serde(default)]
    value: Value,
}

async fn install_v2(server: &Server, logins: &[Handoff]) -> Result<(), HarnessError> {
    let listed = super::unwrap_data(server.get_json("/api/credential", None).await?);
    let entries: Vec<Entry> = serde_json::from_value(listed).map_err(|e| {
        HarnessError::Protocol(format!("opencode GET /api/credential: unexpected reply: {e}"))
    })?;
    for entry in entries.iter().filter(|e| e.label == LABEL) {
        if !logins.iter().any(|l| l.integration_id == entry.integration_id) {
            delete(server, &entry.id).await?;
        }
    }
    for login in logins {
        let mine: Vec<&Entry> = entries
            .iter()
            .filter(|e| e.integration_id == login.integration_id)
            .collect();
        if mine.iter().any(|e| e.label != LABEL) {
            continue;
        }
        let ours: Vec<&&Entry> = mine.iter().filter(|e| e.label == LABEL).collect();
        if ours.len() == 1 && same_token(&ours[0].value, &login.value) {
            continue;
        }
        let value = with_method(server, login).await?;
        for entry in ours {
            delete(server, &entry.id).await?;
        }
        let body = json!({
            "integrationID": login.integration_id,
            "label": LABEL,
            "value": value,
            "activate": true,
        });
        server
            .post_json("/api/credential", None, &body)
            .await
            .map_err(|e| {
                HarnessError::Protocol(format!(
                    "OpenCode refused Cloud's {} sign-in: {e}",
                    login.integration_id
                ))
            })?;
    }
    Ok(())
}

fn same_token(installed: &Value, wanted: &Value) -> bool {
    installed["type"] == wanted["type"]
        && installed["access"] == wanted["access"]
        && installed["key"] == wanted["key"]
        && installed["expires"] == wanted["expires"]
}

async fn with_method(server: &Server, login: &Handoff) -> Result<Value, HarnessError> {
    let mut value = login.value.clone();
    if value["type"] != "oauth" || value.get("methodID").is_some_and(Value::is_string) {
        return Ok(value);
    }
    let path = format!(
        "/api/integration/{}",
        super::percent_encode_path(&login.integration_id)
    );
    let info = super::unwrap_data(server.get_json(&path, None).await?);
    let method = oauth_method(&info).ok_or_else(|| {
        HarnessError::Protocol(format!(
            "OpenCode offers no sign-in for {}, so Cloud's can't be used",
            login.integration_id
        ))
    })?;
    value["methodID"] = json!(method);
    Ok(value)
}

pub(super) fn oauth_method(info: &Value) -> Option<String> {
    info["methods"]
        .as_array()?
        .iter()
        .find(|m| m["type"] == "oauth")
        .and_then(|m| m["id"].as_str())
        .map(str::to_owned)
}

async fn delete(server: &Server, id: &str) -> Result<(), HarnessError> {
    let path = format!("/api/credential/{}", super::percent_encode_path(id));
    let response = server
        .request(reqwest::Method::DELETE, &path)
        .timeout(super::CALL_TIMEOUT)
        .send()
        .await
        .map_err(|e| HarnessError::Protocol(format!("opencode DELETE {path}: {e}")))?;
    let status = response.status();
    if status.is_success() || status == reqwest::StatusCode::NOT_FOUND {
        return Ok(());
    }
    let body = response.text().await.unwrap_or_default();
    Err(HarnessError::Protocol(format!(
        "opencode DELETE {path}: {status} {}",
        super::truncate_body(&body)
    )))
}

fn v1_auth_file() -> std::path::PathBuf {
    std::env::var_os("XDG_DATA_HOME")
        .filter(|v| !v.is_empty())
        .map(std::path::PathBuf::from)
        .or_else(|| crate::executable::home_dir().map(|h| h.join(".local").join("share")))
        .unwrap_or_default()
        .join("opencode")
        .join("auth.json")
}

pub(super) fn write_v1_auth(file: &std::path::Path, logins: &[Handoff]) -> Result<(), HarnessError> {
    let mut map = match std::fs::read(file) {
        Ok(bytes) => match serde_json::from_slice::<Value>(&bytes) {
            Ok(Value::Object(map)) => map,
            _ => return Ok(()),
        },
        Err(_) => serde_json::Map::new(),
    };
    let mut changed = false;
    for login in logins {
        let value = &login.value;
        let mut entry = json!({
            "type": value["type"],
            "refresh": value["refresh"],
            "access": value["access"],
            "expires": value["expires"],
        });
        if value["type"] == "key" {
            entry = json!({ "type": "api", "key": value["key"] });
        } else if let Some(account) = value["metadata"]["accountID"].as_str() {
            entry["accountId"] = json!(account);
        }
        let own = map.get(&login.integration_id).is_some_and(|e| {
            e["refresh"].as_str().is_some_and(|r| !r.is_empty()) && e["refresh"] != value["refresh"]
        });
        if own || map.get(&login.integration_id) == Some(&entry) {
            continue;
        }
        map.insert(login.integration_id.clone(), entry);
        changed = true;
    }
    if !changed {
        return Ok(());
    }
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let bytes = serde_json::to_vec_pretty(&Value::Object(map))
        .map_err(|e| HarnessError::Protocol(e.to_string()))?;
    let tmp = file.with_extension("json.zeron-tmp");
    {
        let mut options = std::fs::OpenOptions::new();
        options.create(true).truncate(true).write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        use std::io::Write as _;
        let mut out = options.open(&tmp)?;
        out.write_all(&bytes)?;
        out.sync_all()?;
    }
    std::fs::rename(&tmp, file)?;
    Ok(())
}
