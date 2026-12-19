use chrono::{DateTime, Utc};

pub const SCRATCH_ROOT: &str = "~/.zeron/scratch";

pub fn scratch_cwd(chat_id: &str, created_at: DateTime<Utc>) -> String {
    let id: Vec<char> = chat_id
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_lowercase())
        .collect();
    let id: String = id[id.len().saturating_sub(8)..].iter().collect();
    let date = created_at.format("%Y-%m-%d");
    if id.is_empty() {
        format!("{SCRATCH_ROOT}/{date}")
    } else {
        format!("{SCRATCH_ROOT}/{date}-{id}")
    }
}

pub fn is_home_cwd(cwd: &str) -> bool {
    matches!(cwd.trim(), "" | "~" | "~/")
}

pub fn is_scratch_cwd(cwd: &str) -> bool {
    cwd.trim()
        .strip_prefix(SCRATCH_ROOT)
        .and_then(|rest| rest.strip_prefix('/'))
        .is_some_and(|name| !name.is_empty() && !name.contains(['/', '\\']))
}

pub fn is_projectless_cwd(cwd: Option<&str>) -> bool {
    cwd.is_none_or(|cwd| is_home_cwd(cwd) || is_scratch_cwd(cwd))
}
