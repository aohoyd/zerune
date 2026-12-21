mod turn_review;
use std::io::{self, BufRead, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;

use anyhow::{Context, Result};
use tokio::sync::mpsc;

use crate::store::Store;

pub fn running(path: &Path) -> Result<bool> {
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(path.with_added_extension("lock"))?;
    // The manager owns an exclusive lock. Concurrent readiness probes can share a lock
    // so one bridge never mistakes another bridge's probe for a running manager.
    match lock.try_lock_shared() {
        Ok(()) => Ok(false),
        Err(std::fs::TryLockError::WouldBlock) => Ok(true),
        Err(std::fs::TryLockError::Error(e)) => Err(e.into()),
    }
}

pub async fn ensure_running(path: &Path) -> Result<()> {
    if !running(path)? {
        let mut daemon = Command::new(std::env::current_exe()?);
        #[cfg(unix)]
        std::os::unix::process::CommandExt::process_group(&mut daemon, 0);
        #[cfg(windows)]
        std::os::windows::process::CommandExt::creation_flags(&mut daemon, 0x08000000 | 0x00000200);
        let mut child = daemon
            .arg("daemon")
            .arg(path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        let db = path.to_owned();
        std::thread::spawn(move || {
            if let Ok(status) = child.wait() {
                crate::diagnostics::exited(&db, child.id(), status);
            }
        });
        let mut ready = false;
        for _ in 0..100 {
            if running(path)? {
                ready = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
        anyhow::ensure!(ready, "could not start the local session manager");
    }
    Ok(())
}

pub async fn connect(path: &Path, mut cursor: i64, snapshot: bool) -> Result<()> {
    ensure_running(path).await?;
    let mut store = Store::open(path)?;
    let mut changes = crate::journal_watch::Changes::new(path);
    let client = uuid::Uuid::new_v4().to_string();
    if snapshot {
        // A newly started manager takes its lock before it records interrupted
        // turns. Wait for its command loop before choosing the replay boundary.
        store.enqueue(&client, r#"{"id":"ready","op":"list"}"#)?;
        while store.replies(&client)?.is_empty() {
            anyhow::ensure!(running(path)?, "session manager stopped during startup");
            changes.wait().await;
        }
        let ends = store.replay_ends(cursor)?;
        let sidebar = if cursor == 0 {
            store.sidebar_rows(ends.values().copied().max().unwrap_or_default(), None)?
        } else {
            Vec::new()
        };
        let mut out = io::stdout().lock();
        writeln!(out, "{}", serde_json::json!({"replayEnds": ends, "sidebarRows": sidebar, "ownership": store.ownership()?}))?;
        out.flush()?;
    }
    let mut checkouts = crate::checkout_watch::Subscriptions::default();
    let mut turns = turn_review::Reviews::start(path)?;
    let mut outstanding = 0usize;
    let mut previous_findings = Vec::new();
    let mut previous_reviews = None;
    let mut previous_queue = None;
    // Tokio waits for in-flight blocking stdin reads at shutdown. A desktop keeps the
    // pipe open until it sees EOF on stdout, including when a manager has just exited.
    let (input, mut lines) = mpsc::channel(16);
    std::thread::spawn(move || {
        for line in io::stdin().lock().lines() {
            if input.blocking_send(line).is_err() { break; }
        }
    });
    changes.more(); // Publish the initial snapshot and drain the existing journal.
    loop {
        tokio::select! {
            line=lines.recv() => {
                let Some(line)=line.transpose()? else {break};
                let mut cmd:serde_json::Value=serde_json::from_str(&line)?;
                if turns.submit(&mut cmd)? { continue; }
                if cmd["op"] == "sidebarChildren" {
                    // Send the snapshot in stream order, without advancing the replay cursor.
                    let reply = match cmd["parent"].as_str().context("missing sidebar parent")
                        .and_then(|parent| store.sidebar_rows(cursor, Some(parent)))
                    {
                        Ok(rows) => serde_json::json!({"sidebarChildren": rows}),
                        Err(error) => serde_json::json!({"error": error.to_string()}),
                    };
                    let mut out = io::stdout().lock();
                    writeln!(out, "{reply}")?;
                    out.flush()?;
                    continue;
                }
                if cmd["op"]=="watchCheckouts" {
                    checkouts.replace(&cmd["directories"])?;
                    continue;
                }
                if cmd["op"]=="answerReviewFinding" {
                    store.answer_finding(cmd["call"].as_str().context("missing finding id")?,&cmd["answer"])?;
                    continue;
                }
                store.enqueue(&client,&line)?;
                outstanding+=1;
            }
            Some(reply)=turns.replies.recv() => {
                let mut out=io::stdout().lock();
                reply.publish(&store,&mut out)?;
                out.flush()?;
            }
            _=checkouts.changed() => {
                let mut out=io::stdout().lock();
                if checkouts.publish(&mut out)? { out.flush()?; }
            }
            _=changes.wait() => {
                let mut out=io::stdout().lock();
                turns.publish(&store,&mut out)?;
                checkouts.publish(&mut out)?;
                if outstanding>0{
                    for reply in store.replies(&client)? {writeln!(out,"{reply}")?;outstanding=outstanding.saturating_sub(1);}
                }
                let mut updates = store.updates(cursor)?;
                if updates.len() == crate::store::UPDATE_PAGE { changes.more(); }
                crate::codex_model::recover(updates.iter_mut().map(|(_, row)| row));
                for (seq,event) in updates {
                    writeln!(out,"{event}")?;
                    cursor=seq;
                }
                if let Some(queue) = store.changed_queue(&mut previous_queue)? {
                    writeln!(out,"{}",serde_json::json!({"promptQueue":queue}))?;
                }
                let findings = store.pending_findings()?;
                if previous_findings != findings {
                    writeln!(out,"{}",serde_json::json!({"reviewFindings":&findings}))?;
                    previous_findings = findings;
                }
                let revisions = store.review_revisions()?;
                if previous_reviews.as_ref() != Some(&revisions) {
                    let reviews = store.pending_reviews()?;
                    writeln!(out,"{}", serde_json::json!({"savedReviews":reviews}))?;
                    previous_reviews = Some(revisions);
                }
                out.flush()?;
                if !running(path).context("checking the session manager")? {break;}
            }
        }
    }
    Ok(())
}
