//! Composer access policies for OpenCode's session permissions (packages/core/src/permission.ts).
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::client::{Prompt, Server};
use crate::model::{Delivery, SessionInfo};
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

fn rule(action: &str, effect: &str) -> Value {
    json!({"action":action,"resource":"*","effect":effect})
}

// Delimit Rune's rules so changing mode preserves other writers' rules, including browser grants.
const START: &str = "rune.composer.access";
const END: &str = "rune.composer.end";

fn block(rules: &[Value]) -> Option<(usize, usize, Access)> {
    let start = rules
        .iter()
        .position(|r| r["action"] == START && r["effect"] == "deny")?;
    let mode = Access::parse(rules[start]["resource"].as_str()?)?;
    let end = rules
        .iter()
        .skip(start + 1)
        .position(|r| r["action"] == END && r["resource"] == "*" && r["effect"] == "deny")?
        + start
        + 1;
    Some((start, end, mode))
}

pub fn current(rules: &Value) -> Option<Access> {
    let rules = rules.as_array()?;
    let (start, end, mode) = block(rules)?;
    if end == start + 2 && rules[start + 1] == rule("*", "deny") {
        return None;
    }
    rules[end + 1..]
        .iter()
        .all(|r| *r == rule("browser", "allow"))
        .then_some(mode)
}

fn error(path: &str, msg: &str) -> WireError {
    WireError::new("PATCH", path, WireKind::AccessPolicy(msg.into()))
}

const INSPECTION: &[&str] = &[
    "read",
    "list",
    "grep",
    "glob",
    "lsp",
    "question",
    "todoread",
    "todowrite",
];

fn extend_policy(out: &mut Vec<Value>, mode: Access, plan: bool, configured: &Value) {
    let action = configured["action"].as_str().unwrap_or("");
    let effect = configured["effect"].as_str().unwrap_or("deny");
    if effect == "deny" || (plan && effect == "ask") {
        out.push(configured.clone());
        return;
    }
    let mut scoped = configured.clone();
    if mode == Access::FullAccess {
        scoped["effect"] = "allow".into();
        out.push(scoped);
        return;
    }
    let allowed = |action: &str| {
        INSPECTION.contains(&action) || mode == Access::AutoAcceptEdits && action == "edit"
    };
    // Keep an explicit ask on sensitive inspection paths. A broad allow is narrowed
    // to the named safe actions below (unknown tools have to ask).
    scoped["effect"] = if allowed(action) && (effect == "allow" || action == "edit") {
        "allow"
    } else {
        "ask"
    }
    .into();
    out.push(scoped);
    if action == "*" && effect == "allow" {
        for &safe in INSPECTION
            .iter()
            .chain(std::iter::once(&"edit"))
            .filter(|a| allowed(a))
        {
            let mut exception = configured.clone();
            exception["action"] = safe.into();
            out.push(exception);
        }
    }
}

// A saved grant is a pattern as well. An exact or universal configured rule settles
// the whole grant; a narrower ask can intersect it and must be treated conservatively.
fn may_settle_ask(grant: &Value, rules: &[Value]) -> bool {
    let action = grant["action"].as_str().unwrap_or("*");
    let resource = grant["resource"].as_str().unwrap_or("*");
    for rule in rules.iter().rev() {
        let a = rule["action"].as_str().unwrap_or("");
        let r = rule["resource"].as_str().unwrap_or("");
        if a == START || a == END {
            continue;
        }
        let covers_action = a == "*" || a == action;
        let covers_resource = r == "*" || r.eq_ignore_ascii_case(resource);
        if covers_action && covers_resource {
            return rule["effect"] == "ask";
        }
        let overlaps_action =
            covers_action || a.contains(['*', '?']) || action.contains(['*', '?']);
        let overlaps_resource =
            covers_resource || r.contains(['*', '?']) || resource.contains(['*', '?']);
        if overlaps_action && overlaps_resource && rule["effect"] == "ask" {
            return true;
        }
    }
    true
}

impl Server {
    pub(crate) fn apply_prompt_agent(
        &self,
        session: &str,
        prompt: &Prompt,
    ) -> Result<(), WireError> {
        // Queued prompts still verify that the requested policy already holds.
        let applied = self
            .apply_access(session, prompt)
            .map_err(WireError::access_policy)?;
        if !applied
            && prompt.delivery != Some(Delivery::Queue)
            && let Some(agent) = &prompt.agent
        {
            self.switch_agent(session, agent)?;
        }
        Ok(())
    }

    pub(crate) fn create_with_policy(
        &self,
        mut body: Value,
        directory: &str,
        agent: Option<&str>,
        access: Option<Access>,
    ) -> Result<SessionInfo, WireError> {
        let Some(mode) = access else {
            return self.create(body);
        };
        let rules = self
            .access_rules(mode, agent.unwrap_or("build"), directory, &Value::Null)
            .map_err(WireError::access_policy)?;
        body["permissions"] = rules.clone();
        let info = self.create(body)?;
        if info.permissions != rules {
            return Err(WireError::new(
                "POST",
                "/api/session",
                WireKind::AccessPolicy("Server did not confirm the requested permissions".into()),
            ));
        }
        Ok(info)
    }

    pub(crate) fn verify_first_prompt_access(
        &self,
        session: &str,
        prompt: &Prompt,
    ) -> Result<(), WireError> {
        if prompt.access.is_some() {
            self.apply_access(session, prompt)
                .map_err(WireError::access_policy)?;
        }
        Ok(())
    }

    fn access_rules(
        &self,
        mode: Access,
        agent: &str,
        dir: &str,
        previous: &Value,
    ) -> Result<Value, WireError> {
        let path = crate::integration::with_location_query(
            &format!("/api/agent/{}", crate::client::encode_component(agent)),
            Some(dir),
        );
        let reply = self.get(&path)?;
        let info = reply.get("data").unwrap_or(&reply);
        let policy = info["permissions"]
            .as_array()
            .ok_or_else(|| error(&path, "Server does not expose agent permissions"))?;
        if mode == Access::Auto {
            return Err(error(
                &path,
                "OpenCode does not provide an automatic reviewer",
            ));
        }
        let mut original = previous.as_array().cloned().unwrap_or_default();
        if let Some((start, end, _)) = block(&original) {
            original.drain(start..=end);
        }
        let mut rules = original.clone();
        rules.push(json!({"action":START,"resource":mode.id(),"effect":"deny"}));
        let plan = agent == "plan";
        // Apply the mode to the resolved rules in their original order. In particular,
        // Plan can deny all edits and then allow a narrowly scoped plan file.
        let fallback = if plan { "ask" } else { "allow" };
        extend_policy(&mut rules, mode, plan, &rule("*", fallback));
        for configured in policy {
            extend_policy(&mut rules, mode, plan, configured);
        }
        // Session-owned denials survive a mode change. An original grant must never
        // override a denial in the newly selected agent (particularly Plan).
        rules.extend(original.iter().filter(|r| r["effect"] == "deny").cloned());
        rules.push(rule(END, "deny"));
        if mode != Access::FullAccess || plan {
            // Saved approvals settle otherwise unanswered asks (packages/core/src/permission.ts).
            let project = self.resolve_location(dir)?.project_id;
            let path = format!(
                "/api/permission/saved?projectID={}",
                crate::client::encode_component(&project)
            );
            let saved = self.get(&path)?;
            let grants = saved
                .get("data")
                .unwrap_or(&saved)
                .as_array()
                .ok_or_else(|| error(&path, "Could not verify this project's saved approvals"))?;
            if let Some(grant) = grants.iter().find(|g| may_settle_ask(g, &rules)) {
                let action = grant["action"].as_str().unwrap_or("tool");
                return Err(error(
                    &path,
                    &format!(
                        "A saved {action} approval conflicts with the selected access mode. Review it in permission settings."
                    ),
                ));
            }
        }
        Ok(Value::Array(rules))
    }

    fn apply_access(&self, session: &str, prompt: &Prompt) -> Result<bool, WireError> {
        if prompt.access.is_none() && prompt.agent.is_none() {
            return Ok(false);
        }
        let path = format!("/api/session/{session}");
        let reply = self.get(&path)?;
        let info = reply.get("data").unwrap_or(&reply);
        let Some(mode) = prompt.access.or_else(|| current(&info["permissions"])) else {
            return Ok(false);
        };
        let agent = prompt
            .agent
            .as_deref()
            .or(info["agent"].as_str())
            .ok_or_else(|| error(&path, "Missing session agent"))?;
        let dir = info["location"]["directory"].as_str().unwrap_or_default();
        let rules = self.access_rules(mode, agent, dir, &info["permissions"])?;
        let switching = info["agent"] != agent;
        if !switching && rules == info["permissions"] {
            return Ok(true);
        }
        let time = &info["time"];
        let busy = time["busy"].as_i64() > time["idle"].as_i64();
        if prompt.delivery == Some(Delivery::Queue) || busy {
            return Err(error(
                &path,
                "Wait for the current turn to finish before changing access or agent",
            ));
        }
        // OpenCode switches the agent and its session overrides in separate calls. While
        // changing between different policies, neither agent may inherit the other's grants.
        if switching {
            if rules != info["permissions"] {
                let mut guard = rules.as_array().cloned().unwrap_or_default();
                if let Some((start, end, _)) = block(&guard) {
                    guard.splice(start + 1..end, [rule("*", "deny")]);
                }
                self.confirm_rules(&path, &Value::Array(guard))?;
            }
            self.switch_agent(session, agent)?;
            let reply = self.get(&path)?;
            if reply.get("data").unwrap_or(&reply)["agent"] != agent {
                return Err(error(&path, "Server did not confirm the requested agent"));
            }
        }
        self.confirm_rules(&path, &rules)?;
        Ok(true)
    }

    fn confirm_rules(&self, path: &str, rules: &Value) -> Result<(), WireError> {
        self.write("PATCH", path, Some(json!({"permissions":rules})))?;
        let reply = self.get(path)?;
        if &reply.get("data").unwrap_or(&reply)["permissions"] != rules {
            return Err(error(
                path,
                "Server did not confirm the requested permissions",
            ));
        }
        Ok(())
    }
}
