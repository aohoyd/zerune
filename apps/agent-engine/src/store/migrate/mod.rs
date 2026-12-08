//! One-time conversion of the sidecar's legacy session namespace. The mapping and journal
//! commit together. Filesystem and desktop updates are idempotent and precede map retirement.
mod desktop;
mod rewrite;
use super::{Connection, Store};
use anyhow::{Context, Result, ensure};
use rusqlite::{OptionalExtension, Transaction, params};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashSet};
use std::path::Path;

type Mapping = BTreeMap<String, String>;

#[derive(Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
enum Phase {
    Files,
    Desktop,
    Done,
}

enum Event {
    FilesMoved,
    DesktopCommitted,
}
impl Phase {
    fn step(self, event: Event) -> Result<Self> {
        match (self, event) {
            (Self::Files, Event::FilesMoved) => Ok(Self::Desktop),
            (Self::Desktop, Event::DesktopCommitted) => Ok(Self::Done),
            _ => anyhow::bail!("unexpected session upgrade transition"),
        }
    }

    fn store(self, db: &Connection) -> Result<()> {
        db.execute(
            "INSERT OR REPLACE INTO session_upgrade_phase VALUES(1,?)",
            [serde_json::to_string(&self)?],
        )?;
        Ok(())
    }
}

fn rows(db: &Connection, sql: &str) -> Result<Vec<String>> {
    Ok(db
        .prepare(sql)?
        .query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?)
}

fn fresh(used: &mut HashSet<String>) -> String {
    loop {
        let id = format!("ses_{}", uuid::Uuid::new_v4().simple());
        if used.insert(id.clone()) {
            return id;
        }
    }
}

const LEGACY_SESSIONS: &str = "SELECT id FROM sessions WHERE harness!='opencode-host' AND id GLOB 'ses_rune_*'
         UNION SELECT substr(operation,9) FROM worktrees WHERE operation GLOB 'session/ses_rune_*'
         UNION SELECT json_extract(body,'$.session') FROM calls WHERE reply IS NULL
           AND json_extract(body,'$.op') IN ('start','create') AND json_extract(body,'$.session') GLOB 'ses_rune_*'";

fn allocate(tx: &Transaction<'_>, desktop: &Path) -> Result<Mapping> {
    let mut used: HashSet<_> = rows(
        tx,
        "SELECT id FROM sessions UNION SELECT id FROM projected_sessions",
    )?
    .into_iter()
    .collect();
    desktop::reserve_ids(desktop, &mut used)?;
    let mut map = Mapping::new();
    for old in rows(
        tx,
        &format!("{LEGACY_SESSIONS} ORDER BY 1"),
    )? {
        let inner = old.strip_prefix("ses_rune_").unwrap();
        let id = if inner
            .strip_prefix("ses_")
            .is_some_and(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric()))
            && used.insert(inner.into())
        {
            inner.to_owned()
        } else {
            fresh(&mut used)
        };
        map.insert(old, id);
    }
    let mut query = tx.prepare("SELECT DISTINCT session,json_extract(body,'$.parentToolUseId') FROM events WHERE json_extract(body,'$.type')='subagent' AND json_type(body,'$.parentToolUseId')='text'")?;
    let children = query
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for (parent, call) in children {
        let old = format!("ses_rune_child_{}_{parent}_{call}", parent.len());
        let known: Option<String> = tx
            .query_row(
                "SELECT id FROM projected_sessions WHERE journal=? AND call=?",
                params![parent, call],
                |r| r.get(0),
            )
            .optional()?;
        let id = match known {
            Some(id) => id,
            None => {
                let id = fresh(&mut used);
                tx.execute(
                    "INSERT INTO projected_sessions(id,journal,call) VALUES(?,?,?)",
                    params![id, parent, call],
                )?;
                id
            }
        };
        tx.execute("UPDATE events SET body=json_set(body,'$.projectedSession',?3) WHERE session=?1 AND json_extract(body,'$.type')='subagent' AND json_extract(body,'$.parentToolUseId')=?2", params![parent,call,id])?;
        map.insert(old, id);
    }
    Ok(map)
}

fn journal(db: &mut Connection, data: &Path, desktop: &Path) -> Result<()> {
    let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    tx.execute_batch("PRAGMA defer_foreign_keys=ON;
        CREATE TABLE IF NOT EXISTS session_upgrade(old TEXT PRIMARY KEY, new TEXT NOT NULL, attachments INTEGER NOT NULL);
        CREATE TABLE IF NOT EXISTS session_upgrade_phase(id INTEGER PRIMARY KEY CHECK(id=1), phase TEXT NOT NULL);")?;
    let started: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM session_upgrade_phase)",
        [],
        |r| r.get(0),
    )?;
    if started {
        return Ok(());
    }
    let map = allocate(&tx, desktop)?;
    for (old, new) in &map {
        let src = data.join("attachments").join(digest(old));
        let dst = data.join("attachments").join(digest(new));
        ensure!(
            !dst.try_exists()?,
            "attachment destination already exists for {new}"
        );
        tx.execute(
            "INSERT INTO session_upgrade VALUES(?,?,?)",
            params![old, new, src.try_exists()?],
        )?;
    }
    for (table, field) in [
        ("sessions", "id"),
        ("sessions", "parent"),
        ("projected_sessions", "journal"),
        ("events", "session"),
        ("parked_queues", "session"),
        ("queued_prompts", "session"),
        ("review_findings", "session"),
        ("plan_reviews", "session"),
    ] {
        tx.execute_batch(&format!("UPDATE {table} SET {field}=(SELECT new FROM session_upgrade WHERE old={field}) WHERE {field} IN (SELECT old FROM session_upgrade)"))?;
    }
    tx.execute_batch("UPDATE worktrees SET operation='session/'||(SELECT new FROM session_upgrade WHERE old=substr(operation,9)) WHERE substr(operation,1,8)='session/' AND substr(operation,9) IN (SELECT old FROM session_upgrade)")?;
    let attachments = data.join("attachments");
    let paths = map
        .iter()
        .map(|(old, new)| (digest(old), digest(new)))
        .collect();
    for (table, field) in [
        ("events", "body"),
        ("calls", "body"),
        ("calls", "reply"),
        ("queued_prompts", "body"),
    ] {
        let mut query = tx.prepare(&format!("SELECT rowid,{field} FROM {table} WHERE {field} LIKE '%ses_rune_%' OR {field} LIKE '%attachments%'"))?;
        let mut cursor = query.query([])?;
        while let Some(row) = cursor.next()? {
            let (id, raw): (i64, String) = (row.get(0)?, row.get(1)?);
            let mut value: Value = serde_json::from_str(&raw)?;
            if rewrite::wire(&mut value, &map, &paths, &attachments) {
                tx.execute(
                    &format!("UPDATE {table} SET {field}=? WHERE rowid=?"),
                    params![value.to_string(), id],
                )?;
            }
        }
    }
    ensure!(
        !tx.prepare("PRAGMA foreign_key_check")?.exists([])?,
        "session migration foreign-key check failed"
    );
    Phase::Files.store(&tx)?;
    tx.commit()?;
    Ok(())
}

pub(super) fn digest(value: &str) -> String {
    format!("{:x}", Sha256::digest(value.as_bytes()))
}

fn attachments(dir: &Path, db: &Connection) -> Result<()> {
    let mut query = db.prepare("SELECT old,new FROM session_upgrade WHERE attachments=1")?;
    let items = query.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
    for pair in items {
        let (old, new) = pair?;
        let src = dir.join(digest(&old));
        let dst = dir.join(digest(&new));
        match (src.try_exists()?, dst.try_exists()?) {
            (true, false) if src.is_dir() => std::fs::rename(&src, &dst)?,
            (false, true) if dst.is_dir() => {}
            _ => anyhow::bail!("cannot confirm attachment move for {old}"),
        }
    }
    Ok(())
}

/// A fresh standalone engine creates ordinary IDs immediately. An older journal must pass
/// through desktop startup before the daemon can consume queued work using obsolete IDs.
pub fn before_daemon(store: &Store, path: &Path) -> Result<()> {
    let stamp = path.with_added_extension("ids-v1");
    if stamp.try_exists()? {
        return Ok(());
    }
    let pending: bool = store.0.query_row(
        &format!("SELECT EXISTS({LEGACY_SESSIONS}) OR EXISTS(SELECT 1 FROM sqlite_schema WHERE name='session_upgrade_phase')"),
        [],
        |r| r.get(0),
    )?;
    ensure!(
        !pending,
        "open Rune to finish upgrading the local session journal"
    );
    std::fs::write(stamp, b"1")?;
    Ok(())
}

fn acquire_manager(path: &Path) -> Result<std::fs::File> {
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(path.with_added_extension("lock"))?;
    match lock.try_lock() {
        Ok(()) => return Ok(lock),
        Err(std::fs::TryLockError::Error(e)) => return Err(e.into()),
        Err(std::fs::TryLockError::WouldBlock) => {}
    }
    // Older sidecars can outlive a closed desktop. Serialize the idle check and shutdown
    // request with the manager's journal writes. Leave live work to its original manager.
    let mut db = Connection::open(path)?;
    db.busy_timeout(std::time::Duration::from_secs(5))?;
    let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let busy: bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM events e WHERE json_extract(e.body,'$.type')='user'
        AND NOT EXISTS(SELECT 1 FROM events d WHERE d.session=e.session AND d.message=e.message AND json_extract(d.body,'$.type')='done'))
        OR EXISTS(SELECT 1 FROM queued_prompts WHERE session NOT IN (SELECT session FROM parked_queues))
        OR EXISTS(SELECT 1 FROM calls WHERE reply IS NULL)",[], |r|r.get(0))?;
    ensure!(
        !busy,
        "the previous session manager still has active work; let it finish before opening this profile"
    );
    tx.execute(
        "INSERT INTO calls(client,body) VALUES('session-id-upgrade',?)",
        [r#"{"op":"shutdown","id":"upgrade"}"#],
    )?;
    tx.commit()?;
    for _ in 0..100 {
        match lock.try_lock() {
            Ok(()) => return Ok(lock),
            Err(std::fs::TryLockError::Error(e)) => return Err(e.into()),
            Err(std::fs::TryLockError::WouldBlock) => {
                std::thread::sleep(std::time::Duration::from_millis(50))
            }
        }
    }
    anyhow::bail!("previous session manager did not release its journal")
}

pub fn run(path: &Path, recover: Option<&Path>) -> Result<()> {
    let data = path.parent().context("missing engine directory")?;
    let profile = data.parent().context("missing profile directory")?;
    let desktop = profile.join("opencode.sqlite");
    let _manager = acquire_manager(path)?;
    let mut store = Store::open(path)?;
    journal(&mut store.0, data, &desktop)?;
    let saved: String = store.0.query_row(
        "SELECT phase FROM session_upgrade_phase WHERE id=1",
        [],
        |r| r.get(0),
    )?;
    let map: Mapping = store
        .0
        .prepare("SELECT old,new FROM session_upgrade")?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let mut phase: Phase = serde_json::from_str(&saved)?;
    if phase == Phase::Files {
        attachments(&data.join("attachments"), &store.0)?;
        phase = phase.step(Event::FilesMoved)?;
        phase.store(&store.0)?;
    }
    if phase == Phase::Desktop {
        if desktop.try_exists()? && !map.is_empty() {
            if let Some(exe) = recover {
                ensure!(
                    std::process::Command::new(exe)
                        .arg("--recover-session-drafts")
                        .arg(&desktop)
                        .status()?
                        .success(),
                    "could not settle desktop drafts"
                );
            } else {
                ensure!(
                    !desktop::has_draft_journal(&desktop)?,
                    "desktop executable required to settle the draft journal"
                );
            }
            desktop::rewrite(&desktop, &map)?;
        }
        let tx = store.0.transaction()?;
        tx.execute("DELETE FROM session_upgrade", [])?;
        phase.step(Event::DesktopCommitted)?.store(&tx)?;
        tx.commit()?;
    }
    std::fs::write(path.with_added_extension("ids-v1"), b"1")?;
    Ok(())
}
