use anyhow::{Result, ensure};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::HashMap;

pub(super) struct Part {
    pub category: &'static str,
    pub text: String,
    pub title: String,
    role: &'static str,
}

impl Part {
    // Re-resolve by content so compaction between opening Raw and clicking an item
    // cannot cause a different message to appear at a stale numeric index.
    fn key(&self) -> String {
        let hash = Sha256::digest(self.text.as_bytes());
        format!(
            "{:032x}",
            u128::from_be_bytes(hash[..16].try_into().unwrap())
        )
    }

    pub fn summary(&self, tokenizer: &tiktoken::CoreBpe) -> Value {
        json!({"key":self.key(), "category":self.category, "title":self.title, "role":self.role,
            "chars":self.text.chars().count(), "tokens":tokenizer.count(&self.text)})
    }
}

#[derive(Default)]
pub(super) struct History {
    pub parts: Vec<Part>,
    calls: HashMap<String, (&'static str, String)>,
    bytes: usize,
}

impl History {
    pub fn preview(&self, key: &str) -> Value {
        let Some(p) = self.parts.iter().find(|p| p.key() == key) else {
            return Value::Null;
        };
        let end = p.text.floor_char_boundary(120_000);
        json!({"text": &p.text[..end], "truncated": end < p.text.len()})
    }

    fn add(
        &mut self,
        category: &'static str,
        role: &'static str,
        label: &str,
        text: &str,
    ) -> Result<()> {
        if text.is_empty() && category != "media" {
            return Ok(());
        }
        self.bytes += text.len();
        ensure!(self.bytes <= 8 * 1024 * 1024 && self.parts.len() < 4096);
        let title = label.chars().take(80).collect();
        self.parts.push(Part {
            category,
            title,
            role,
            text: text.into(),
        });
        Ok(())
    }

    pub fn base(&mut self, meta: &Value) -> Result<()> {
        let base = &meta["base_instructions"];
        if let Some(text) = base["text"].as_str().or_else(|| base.as_str()) {
            self.add("baseline", "system", "Codex", text)?;
        }
        Ok(())
    }

    pub fn compact(&mut self, p: &Value) -> Result<()> {
        self.parts.retain(|p| p.role == "system");
        self.bytes = self.parts.iter().map(|p| p.text.len()).sum();
        self.calls.clear();
        if let Some(replacement) = p["replacement_history"].as_array() {
            for item in replacement {
                self.item(item)?;
            }
        } else if let Some(text) = p["message"].as_str() {
            self.add("compaction", "assistant", "Codex", text)?;
        }
        Ok(())
    }

    pub fn item(&mut self, p: &Value) -> Result<()> {
        let kind = p["type"].as_str().unwrap_or_default();
        let id = p["call_id"].as_str().unwrap_or_default();
        match kind {
            "message" | "agent_message" => {
                let role = match p["role"].as_str() {
                    Some("developer" | "system") => "developer",
                    Some("assistant") => "assistant",
                    _ => "user",
                };
                for block in p["content"].as_array().into_iter().flatten() {
                    if block["type"] == "input_image" {
                        self.add("media", role, "Image", "")?;
                    } else if let Some(text) = block["text"].as_str() {
                        // Some Codex versions persist the same base prompt in both
                        // session_meta and the first developer message.
                        if role == "developer"
                            && self
                                .parts
                                .first()
                                .is_some_and(|p| p.role == "system" && p.text == text)
                        {
                            continue;
                        }
                        let cat = if kind == "agent_message" {
                            "agents"
                        } else {
                            category(role, text.trim_start())
                        };
                        let label = text.trim().lines().next().unwrap_or(role);
                        self.add(cat, role, label, text)?;
                    }
                }
            }
            "additional_tools" if p["tools"].is_array() => {
                self.add("cm_catalog", "tools", "Codex", &p["tools"].to_string())?;
            }
            "function_call" | "custom_tool_call" => {
                let name = p["name"].as_str().unwrap_or(kind);
                let input = p["arguments"]
                    .as_str()
                    .or_else(|| p["input"].as_str())
                    .unwrap_or_default();
                let cat = tool(name, input);
                let title: String = name.chars().take(64).collect();
                ensure!(id.len() <= 512 && self.calls.len() < 4096);
                self.calls.insert(id.to_owned(), (cat, title.clone()));
                self.add(cat, "assistant", &title, input)?;
            }
            "function_call_output" | "custom_tool_call_output" => {
                let (cat, label) = self
                    .calls
                    .remove(id)
                    .unwrap_or_else(|| ("codemode", kind.into()));
                let output = &p["output"];
                if let Some(text) = output.as_str() {
                    self.add(cat, "tool", &label, text)?;
                }
                for block in output.as_array().into_iter().flatten() {
                    if let Some(text) = block["text"].as_str() {
                        self.add(cat, "tool", &label, text)?;
                    } else if block["type"] == "input_image" {
                        self.add("media", "tool", &label, "")?;
                    }
                }
            }
            "reasoning" => {
                // Only user-visible summaries, never encrypted_content.
                for part in p["summary"].as_array().into_iter().flatten() {
                    if let Some(text) = part["text"].as_str() {
                        self.add("reasoning", "assistant", "Codex", text)?;
                    }
                }
            }
            _ => {}
        }
        Ok(())
    }
}

fn category(role: &str, text: &str) -> &'static str {
    if role == "assistant" {
        return "chat";
    }
    if text.starts_with("# AGENTS.md instructions for ") || text.starts_with("<user_instructions>")
    {
        "agents_local"
    } else if text.starts_with("<skill>") || text.starts_with("<skills_instructions>") {
        "skills"
    } else if text.starts_with("<environment_context>") || text.starts_with("<turn_aborted>") {
        "notices"
    } else if text.starts_with("<mcp_instructions>") {
        "mcp"
    } else if text.starts_with("<subagent_notification>") {
        "agents"
    } else if text.starts_with("Another language model started to solve this problem") {
        "compaction"
    } else if role == "developer" {
        "baseline"
    } else {
        "chat"
    }
}

fn tool(name: &str, input: &str) -> &'static str {
    match name {
        "exec_command" | "shell" | "shell_command" | "write_stdin" => "shell",
        "read_file" | "apply_patch" | "view_image" | "list_dir" => "files",
        "spawn_agent" | "send_message" | "wait_agent" | "close_agent" | "resume_agent" => "agents",
        _ if input.contains("tools.exec_command(") => "shell",
        _ if input.contains("tools.apply_patch(") || input.contains("tools.view_image(") => "files",
        _ => "codemode",
    }
}
