use super::{Connection, Mapping, Result, rewrite};
use rusqlite::{OpenFlags, params};
use serde_json::Value;
use std::collections::HashSet;
use std::path::Path;

fn table(db: &Connection, name: &str) -> Result<bool> {
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name=? AND type='table')",
        [name],
        |r| r.get(0),
    )?)
}

pub fn has_draft_journal(path: &Path) -> Result<bool> {
    let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    table(&db, "journal_meta")
}

pub fn reserve_ids(path: &Path, used: &mut HashSet<String>) -> Result<()> {
    if !path.try_exists()? {
        return Ok(());
    }
    let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    for (name, column) in [
        ("session_preview", "session"),
        ("search_meta", "session_id"),
        ("outbox", "session"),
    ] {
        if table(&db, name)? {
            for id in super::rows(&db, &format!("SELECT DISTINCT {column} FROM {name}"))? {
                used.insert(id);
            }
        }
    }
    // A server session may only survive as a saved tab or an offline draft. Reserve its
    // normal ID too. The inner segment of a legacy ID follows an underscore and is free.
    for (name, columns) in [
        ("state", &["name", "key", "value"][..]),
        ("document", &["key", "value"][..]),
        ("cache", &["key"][..]),
        ("draft_rev", &["key"][..]),
    ] {
        if !table(&db, name)? {
            continue;
        }
        for col in columns {
            let mut query = db.prepare(&format!(
                "SELECT {col} FROM {name} WHERE instr({col},'ses_')>0"
            ))?;
            let mut cursor = query.query([])?;
            while let Some(row) = cursor.next()? {
                let text = row.get_ref(0)?.as_str()?;
                for (offset, _) in text.match_indices("ses_") {
                    let is_id_byte = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
                    if offset > 0 && is_id_byte(text.as_bytes()[offset - 1]) {
                        continue;
                    }
                    let tail = &text[offset + 4..];
                    let n = tail.bytes().take_while(u8::is_ascii_alphanumeric).count();
                    if n != 0 && tail.as_bytes().get(n) != Some(&b'_') {
                        used.insert(text[offset..offset + 4 + n].into());
                    }
                }
            }
        }
    }
    Ok(())
}

pub fn rewrite(path: &Path, map: &Mapping) -> Result<()> {
    let mut db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    // Collect keys first; changing a WITHOUT ROWID primary key under a scanning cursor
    // can otherwise revisit a migrated row.
    for (name, columns, fields) in [
        ("state", &["name", "key"][..], &["value"][..]),
        ("document", &["key"][..], &["value"][..]),
        ("draft_rev", &["key"][..], &[][..]),
        ("cache", &["key"][..], &[][..]),
        (
            "outbox",
            &["server", "id"][..],
            &["operation_json", "draft_json", "prompt_json", "legacy_json"][..],
        ),
    ] {
        if !table(&tx, name)? {
            continue;
        }
        let selected = columns
            .iter()
            .chain(fields.iter())
            .copied()
            .collect::<Vec<_>>()
            .join(",");
        let conditions = columns
            .iter()
            .chain(fields.iter())
            .map(|k| format!("instr({k},'ses_rune_')>0"))
            .collect::<Vec<_>>()
            .join(" OR ");
        let mut query = tx.prepare(&format!("SELECT {selected} FROM {name} WHERE {conditions}"))?;
        let items = query
            .query_map([], |r| {
                (0..columns.len() + fields.len())
                    .map(|i| r.get::<_, Option<String>>(i))
                    .collect::<rusqlite::Result<Vec<_>>>()
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for original in items {
            let mut updated = original.clone();
            for cell in updated[..columns.len()].iter_mut().flatten() {
                *cell = rewrite::key(cell, map);
            }
            for cell in updated[columns.len()..].iter_mut().flatten() {
                let Ok(mut json) = serde_json::from_str::<Value>(cell) else {
                    continue;
                };
                // A plain-string draft or prompt history is user-authored text.
                if name == "document" && json.is_string() {
                    continue;
                }
                let field = if name == "state" {
                    original[1].as_deref().unwrap_or_default()
                } else {
                    ""
                };
                if rewrite::desktop_value(&mut json, field, map) {
                    *cell = json.to_string();
                }
            }
            if updated != original {
                let assignments = selected
                    .split(',')
                    .map(|k| format!("{k}=?"))
                    .collect::<Vec<_>>()
                    .join(",");
                let filter = columns
                    .iter()
                    .map(|k| format!("{k}=?"))
                    .collect::<Vec<_>>()
                    .join(" AND ");
                tx.execute(
                    &format!("UPDATE {name} SET {assignments} WHERE {filter}"),
                    rusqlite::params_from_iter(updated.iter().chain(&original[..columns.len()])),
                )?;
            }
        }
    }
    for (name, column) in [
        ("session_preview", "session"),
        ("search_meta", "session_id"),
        ("search_meta", "parent_id"),
        ("outbox", "session"),
    ] {
        if table(&tx, name)? {
            for (old, new) in map {
                tx.execute(
                    &format!("UPDATE {name} SET {column}=? WHERE {column}=?"),
                    params![new, old],
                )?;
            }
        }
    }
    if table(&tx, "boot")? {
        // The next open rebuilds its first-frame packet from the migrated SQLite rows.
        tx.execute("DELETE FROM boot WHERE id=1", [])?;
    }
    tx.commit()?;
    Ok(())
}
