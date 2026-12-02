//! Native harness access modes and cleanup of legacy OpenCode session overrides.
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::client::Server;
use crate::wire_error::{WireError, WireKind};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Access {
    #[default]
    Supervised,
    AutoAcceptEdits,
    Auto,
    FullAccess,
}

impl Access {
    pub const ALL: [Self; 4] = [
        Self::Supervised,
        Self::AutoAcceptEdits,
        Self::Auto,
        Self::FullAccess,
    ];
    pub fn id(self) -> &'static str {
        match self {
            Self::Supervised => "supervised",
            Self::AutoAcceptEdits => "auto-accept-edits",
            Self::Auto => "auto",
            Self::FullAccess => "full-access",
        }
    }

    pub fn parse(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|mode| mode.id() == id)
    }
}

// Earlier Zerune builds stored this delimited block after the original session rules.
// OpenCode copies it to child sessions. Remove only our block before resuming the chat.
const START: &str = "rune.composer.access";
const END: &str = "rune.composer.end";

fn starts(rule: &Value) -> bool {
    rule["action"] == START
        && rule["effect"] == "deny"
        && rule["resource"].as_str().and_then(Access::parse).is_some()
}

fn ends(rule: &Value) -> bool {
    rule["action"] == END && rule["resource"] == "*" && rule["effect"] == "deny"
}

pub fn has_legacy_rules(permissions: &Value) -> bool {
    permissions
        .as_array()
        .is_some_and(|rules| rules.iter().any(|rule| starts(rule) || ends(rule)))
}

impl Server {
    pub(crate) async fn clear_legacy_access(&self, session: &str) -> Result<(), WireError> {
        let path = format!("/api/session/{session}");
        let reply = self.get(&path).await.map_err(WireError::access_policy)?;
        let info = reply.get("data").unwrap_or(&reply);
        let fail = |msg: &str| WireError::new("PATCH", &path, WireKind::AccessPolicy(msg.into()));
        if info["id"] != session {
            return Err(fail("Could not verify this chat’s server permissions."));
        }
        if !has_legacy_rules(&info["permissions"]) {
            return Ok(());
        }
        if info["time"]["busy"].as_i64() > info["time"]["idle"].as_i64() {
            return Err(fail(
                "Wait for the current turn to finish before restoring this chat’s server permissions.",
            ));
        }
        let mut rules = info["permissions"].as_array().cloned().unwrap_or_default();
        let mut markers = rules
            .iter()
            .enumerate()
            .filter(|(_, r)| starts(r) || ends(r));
        match (markers.next(), markers.next(), markers.next()) {
            (Some((start, a)), Some((end, b)), None) if starts(a) && ends(b) => {
                rules.drain(start..=end);
            }
            _ => {
                return Err(fail(
                    "The legacy access rules are incomplete. Review this chat’s server permissions.",
                ));
            }
        }
        self.write("PATCH", &path, Some(json!({"permissions":rules})))
            .await.map_err(WireError::access_policy)?;
        let reply = self.get(&path).await.map_err(WireError::access_policy)?;
        let info = reply.get("data").unwrap_or(&reply);
        let saved = &info["permissions"];
        if info["id"] == session
            && (saved.as_array() == Some(&rules) || saved.is_null() && rules.is_empty())
        {
            return Ok(());
        }
        Err(fail(
            "Server did not confirm restoration of this chat’s permissions.",
        ))
    }
}
