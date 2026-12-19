//! packages/app/src/session/fork.ts keeps the history strictly above the chosen prompt.
use super::Store;
use anyhow::Result;
use rusqlite::params;
use serde_json::{Value, json};

impl Store {
    pub fn fork(
        &mut self,
        source: &str,
        destination: &str,
        before: Option<&str>,
        title: &str,
    ) -> Result<Value> {
        let staged = self.boundary(source)?;
        let before = before.or(staged.as_deref());
        let tx = self.0.transaction()?;
        let created: String = tx.query_row(
            "SELECT body FROM events JOIN live_sessions ON session=id WHERE session=? AND parent IS NULL
             AND harness!='opencode-host' AND json_extract(body,'$.type')='created' LIMIT 1",
            [source], |r| r.get(0),
        )?;
        let mut info: Value = serde_json::from_str(&created)?;
        let end = before.map(|id| super::rewind::prompt_seq(&tx, source, id)).transpose()?;
        tx.execute(
            "INSERT INTO sessions(id,harness,cwd) SELECT ?,harness,cwd FROM sessions WHERE id=?",
            params![destination, source],
        )?;
        info["forked"] = json!(true);
        tx.execute(
            "INSERT INTO events(session,message,body) VALUES(?,'',?)",
            params![destination, info.to_string()],
        )?;
        // Never replay source runtime handles, approval requests, or child ownership.
        tx.execute("INSERT INTO events(session,message,body,at)
            SELECT ?1,?1 || '_' || message,json_remove(body,'$.projectedSession'),at FROM events WHERE session=?2 AND (?3 IS NULL OR seq<?3)
            AND json_extract(body,'$.type') IN ('user','textDelta','reasoningDelta','toolCall','toolResult','done','error')
            ORDER BY seq", params![destination,source,end])?;
        // A fork can reuse native history, but only its own new turns have worktree captures.
        super::codex::copy_turns(&tx, source, destination, end)?;
        tx.execute(
            "INSERT INTO events(session,message,body) VALUES(?,'',?)",
            params![
                destination,
                json!({"type":"titleChanged","source":"fork","title":title}).to_string()
            ],
        )?;
        tx.commit()?;
        info["session"] = json!(destination);
        info["title"] = json!(title);
        Ok(info)
    }

    pub(super) fn needs_seed(&self, session: &str) -> Result<bool> {
        Ok(self.0.query_row(
            "SELECT EXISTS(SELECT 1 FROM events WHERE session=? AND (json_extract(body,'$.forked')=1 OR json_extract(body,'$.committed') IS NOT NULL))",
            [session], |r| r.get(0),
        )?)
    }

    /// Seed a fresh thread only when native history is unavailable.
    pub fn fork_prompt(&self, session: &str, boundary: Option<&str>, prompt: String) -> Result<String> {
        if boundary.is_none() && !self.needs_seed(session)? {
            return Ok(prompt);
        }
        // A fallback rewind (packages/app/src/session/revert.ts) or fork needs a fresh
        // thread. Budget only its seed, after the current prompt and attachments.
        // Bytes conservatively bound Codex's 1,048,576-character turn/start limit.
        const HEADER: &str = "Previous conversation:";
        const CURRENT: &str = "\n\nCurrent user message:\n";
        const OMITTED: &str = "\n[Earlier history omitted]";
        const ASSISTANT: &str = "\nAssistant: ";
        let mut remaining = 1_048_576usize
            .saturating_sub(prompt.len() + HEADER.len() + CURRENT.len() + OMITTED.len())
            .min(128 * 1024);
        if remaining == 0 {
            return Ok(prompt);
        }

        // Keep display-only nested arguments and patches out of the model's seed.
        // The forked journal retains the complete tool result for timeline replay.
        let mut query = self.0.prepare(
            "SELECT json_extract(body,'$.type'), coalesce(json_extract(body,'$.text'),json_remove(body,'$.metadata'))
             FROM events WHERE session=?1 AND (?2 IS NULL OR seq<(
                 SELECT seq FROM events WHERE session=?1 AND message=?2 AND json_extract(body,'$.type')='user'
             )) AND json_extract(body,'$.type') IN ('user','textDelta','toolCall','toolResult')
             ORDER BY seq DESC",
        )?;
        let mut rows = query.query(params![session, boundary])?;
        let mut parts: Vec<(&str, String)> = Vec::new();
        let mut history = String::from(HEADER);
        while let Some(row) = rows.next()? {
            let kind = row.get_ref(0)?.as_str()?;
            let text = row.get_ref(1)?.as_str()?;
            if text.is_empty() {
                continue;
            }
            // A single large tool payload must not crowd out the conversation.
            let (label, text) = match kind {
                "user" => ("\nUser: ", text),
                "textDelta" => (ASSISTANT, text),
                _ if text.len() > 8192 => ("\nTool event: ", "[large payload omitted]"),
                _ => ("\nTool event: ", text),
            };
            // Adjacent streamed deltas share one label when read forwards.
            let next_delta = parts
                .last_mut()
                .filter(|p| label == ASSISTANT && p.0 == ASSISTANT);
            let label_cost = if next_delta.is_some() { 0 } else { label.len() };
            let available = remaining.saturating_sub(label_cost);
            let start = text.ceil_char_boundary(text.len().saturating_sub(available));
            if start < text.len() {
                if let Some(next) = next_delta {
                    next.0 = "";
                }
                parts.push((label, text[start..].to_owned()));
            }
            if start > 0 {
                history.push_str(OMITTED);
                break;
            }
            remaining -= label_cost + text.len();
        }
        if parts.is_empty() {
            return Ok(prompt);
        }
        for (label, text) in parts.into_iter().rev() {
            history.push_str(label);
            history.push_str(&text);
        }
        history.push_str(CURRENT);
        history.push_str(&prompt);
        Ok(history)
    }
}
