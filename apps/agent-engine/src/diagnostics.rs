//! Keep the latest failure of each kind next to the journal. Never persist raw
//! stderr or error chains, which can include prompts, credentials or paths.
use serde_json::{Value, json};
use std::path::Path;
use std::process::ExitStatus;

fn record(db: &Path, suffix: &str, pid: u32, detail: Value) -> anyhow::Result<()> {
    let path = db.with_added_extension(suffix);
    let mut file = tempfile::NamedTempFile::new_in(path.parent().unwrap_or(Path::new(".")))?;
    let event = json!({"at":chrono::Utc::now().to_rfc3339(),"pid":pid,"detail":detail});
    serde_json::to_writer(&mut file, &event)?;
    file.persist(path)?;
    Ok(())
}

pub fn failure(db: &Path, operation: &'static str, error: &anyhow::Error) {
    let detail = if let Some(err) = error.downcast_ref::<rusqlite::Error>() {
        json!({"sqlite":err.sqlite_error().map(|e| e.extended_code)})
    } else if let Some(err) = error.downcast_ref::<std::io::Error>() {
        json!({"io":err.kind().to_string(),"os":err.raw_os_error()})
    } else if let Some(err) = error.downcast_ref::<serde_json::Error>() {
        json!({"json":format!("{:?}",err.classify())})
    } else {
        json!({"kind":"internal"})
    };
    let suffix = match operation {
        "daemon" => "manager-error.json",
        // A failed cleanup should not overwrite the error that triggered it.
        "park queue" | "record failure" => "cleanup-error.json",
        _ => "turn-error.json",
    };
    let _ = record(
        db,
        suffix,
        std::process::id(),
        json!({"operation":operation,"cause":detail}),
    );
}

pub fn exited(db: &Path, pid: u32, status: ExitStatus) {
    if !status.success() {
        let _ = record(
            db,
            "manager-exit.json",
            pid,
            json!({"status":status.to_string()}),
        );
    }
}
