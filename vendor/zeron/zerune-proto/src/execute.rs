//! The subset of packages/core/src/codemode/tool.ts needed by the timeline.
//! Never forward the whole provider response, binary attachments or nested output.
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExecuteMetadata {
    tool_calls: Vec<Call>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    files: Vec<Change>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    error: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Call {
    tool: String,
    status: Status,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    input: Option<Map<String, Value>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    metadata: Option<Map<String, Value>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Status {
    Running,
    Completed,
    Error,
    Interrupted,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Change {
    file: String,
    status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    additions: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    deletions: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    patch: Option<String>,
}

impl ExecuteMetadata {
    const LIMIT: usize = 512 * 1024;

    /// A snapshot replaces the entire previous list. Never truncate the call count
    /// into a different display mode or interpret JSON-looking console text.
    pub fn read(value: &Value) -> Option<Box<Self>> {
        let mut budget = Self::LIMIT;
        Self::read_with_budget(value, &mut budget)
    }

    pub fn read_with_budget(value: &Value, remaining: &mut usize) -> Option<Box<Self>> {
        let calls = value.get("toolCalls")?.as_array()?;
        if calls.len() > 4096 || value["files"].as_array().is_some_and(|f| f.len() > 50) {
            return None;
        }
        let limit = (*remaining).min(Self::LIMIT);
        let mut budget = Budget(limit.checked_sub(128)?);
        for key in ["toolCalls", "files"] {
            serde_json::to_writer(&mut budget, &value[key]).ok()?;
        }
        let data = Self::deserialize(value).ok()?;
        if data.tool_calls.iter().any(|call| call.tool.is_empty()) {
            return None;
        }
        *remaining -= limit - budget.0;
        Some(Box::new(data))
    }

    pub fn from_result(result: &Value) -> Option<Box<Self>> {
        for container in [result, &result["structuredContent"], &result["_meta"]] {
            if let Some(data) = Self::read(&container["metadata"]).or_else(|| Self::read(container))
            {
                return Some(data);
            }
        }
        None
    }
}

// Stop counting before cloning an oversized JSON tree into the journal.
struct Budget(usize);

impl std::io::Write for Budget {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0 = self
            .0
            .checked_sub(bytes.len())
            .ok_or(std::io::ErrorKind::FileTooLarge)?;
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
