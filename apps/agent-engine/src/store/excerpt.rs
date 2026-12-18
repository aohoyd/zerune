//! Read only visible conversation text for an explicitly selected chat. Projected children
//! share their parent's journal, so restrict them to their own tool-call events.
use anyhow::Result;
use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use serde_json::{Value, json};
use std::path::Path;

pub(super) fn read(path: &Path, id: &str, limit: usize) -> Result<Value> {
    let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let owner = db.query_row(
        "SELECT id,NULL FROM live_sessions WHERE id=?1 AND harness!='opencode-host'
         UNION ALL SELECT p.journal,p.call FROM projected_sessions p JOIN live_sessions s ON s.id=p.journal WHERE p.id=?1",
        [id], |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?)),
    ).optional()?.ok_or_else(|| anyhow::anyhow!("Referenced chat {id} is unavailable"))?;
    let mut query = db.prepare(
        "WITH visible AS (
            SELECT seq, CASE WHEN ?2 IS NULL THEN body ELSE json_extract(body,'$.event') END AS item
            FROM events WHERE session=?1 AND (?2 IS NULL OR (json_extract(body,'$.type')='subagent' AND json_extract(body,'$.parentToolUseId')=?2))
         ) SELECT json_extract(item,'$.type'), substr(json_extract(item,'$.text'), -?3)
           FROM visible WHERE json_extract(item,'$.type') IN ('user','userMessage','textDelta')
           AND json_type(item,'$.text')='text' ORDER BY seq DESC LIMIT 256"
    )?;
    messages(query.query(params![owner.0, owner.1, limit])?, limit)
}

/// Read newest-first text rows and reassemble streamed assistant chunks in display order.
pub(super) fn messages(mut rows: rusqlite::Rows<'_>, limit: usize) -> Result<Value> {
    let mut budget = limit;
    let mut parts = Vec::new();
    while let Some(row) = rows.next()? {
        let kind: String = row.get(0)?;
        let text = row.get_ref(1)?.as_str()?;
        let start = text
            .char_indices()
            .rev()
            .nth(budget - 1)
            .map_or(0, |(at, _)| at);
        let text = &text[start..];
        budget -= text.chars().count();
        parts.push((kind, text.to_owned()));
        if budget == 0 {
            break;
        }
    }
    let mut messages: Vec<Value> = Vec::new();
    for (kind, text) in parts.into_iter().rev() {
        let role = if kind == "textDelta" {
            "assistant"
        } else {
            "user"
        };
        if role == "assistant"
            && let Some(last) = messages.last_mut().filter(|v| v["role"] == role)
        {
            if let Value::String(body) = &mut last["text"] {
                body.push_str(&text);
            }
        } else {
            messages.push(json!({"role":role,"text":text}));
        }
    }
    Ok(json!(messages))
}

pub(crate) fn command(path: &Path, ids: &[String], limit: usize) -> Result<Value> {
    let limit = limit.clamp(1, (24000 / ids.len().max(1)).clamp(1, 6000));
    let mut excerpts = serde_json::Map::new();
    for id in ids {
        excerpts.insert(id.clone(), read(path, id, limit)?);
    }
    Ok(excerpts.into())
}
