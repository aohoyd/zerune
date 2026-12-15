//! A private index makes nonignored untracked files visible in the same patch as tracked
//! edits. Git's real staging area stays intact even if the comparison fails halfway through.
use serde_json::{Value, json};
use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};

const OUTPUT_LIMIT: usize = 8 * 1024 * 1024;

pub(super) fn command(cwd: &Path, index: Option<&Path>, args: &[&str]) -> Command {
    let mut cmd = Command::new("git");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    for key in [
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_COMMON_DIR",
        "GIT_INDEX_FILE",
        "GIT_EXTERNAL_DIFF",
    ] {
        cmd.env_remove(key);
    }
    cmd.current_dir(cwd)
        .args([
            "--no-optional-locks",
            "--literal-pathspecs",
            "-c",
            "core.fsmonitor=false",
            "-c",
            if cfg!(windows) {
                "core.hooksPath=NUL"
            } else {
                "core.hooksPath=/dev/null"
            },
            "-c",
            "core.splitIndex=false",
            "-c",
            "core.quotePath=false",
        ])
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(index) = index {
        cmd.env("GIT_INDEX_FILE", index);
    }
    cmd
}

pub(super) fn run(cwd: &Path, index: Option<&Path>, args: &[&str]) -> Result<Vec<u8>, String> {
    run_limited(cwd, index, args, OUTPUT_LIMIT)
}

pub(crate) fn run_limited(cwd: &Path, index: Option<&Path>, args: &[&str], limit: usize) -> Result<Vec<u8>, String> {
    let mut child = command(cwd, index, args)
        .spawn()
        .map_err(|e| format!("Could not start Git: {e}"))?;
    std::thread::scope(|scope| {
        let mut errors = child.stderr.take().unwrap();
        let stderr = scope.spawn(move || {
            let mut prefix = Vec::new();
            let _ = (&mut errors).take(4096).read_to_end(&mut prefix);
            let _ = std::io::copy(&mut errors, &mut std::io::sink());
            prefix
        });
        let mut bytes = Vec::new();
        let read = child
            .stdout
            .take()
            .unwrap()
            .take((limit + 1) as u64)
            .read_to_end(&mut bytes);
        if read.is_err() || bytes.len() > limit {
            let _ = child.kill();
            let _ = child.wait();
            return Err(
                "The branch diff exceeds the review read budget or could not be read.".into(),
            );
        }
        let status = child.wait().map_err(|e| e.to_string())?;
        if !status.success() {
            let why = stderr.join().unwrap_or_default();
            return Err(format!(
                "Git {}: {}",
                args[0],
                String::from_utf8_lossy(&why).trim()
            ));
        }
        Ok(bytes)
    })
}

pub(super) fn line(bytes: Vec<u8>) -> Result<String, String> {
    String::from_utf8(bytes)
        .map(|s| s.trim_end_matches(['\n', '\r']).to_owned())
        .map_err(|e| e.to_string())
}

pub(super) fn rows(directory: &str, base: &str) -> Result<(Value, String), String> {
    if base != "HEAD" && !(base.starts_with("refs/heads/") || base.starts_with("refs/remotes/")) {
        return Err("Choose a local or remote-tracking branch.".into());
    }
    let root = super::checkout_root(Path::new(directory))
        .ok_or("The session is outside a Git working tree.")?;
    let cwd = root.as_path();
    if base != "HEAD" { run(cwd, None, &["check-ref-format", base])?; }
    // Verify the exact ref exists. A deleted ref or unrelated history leaves the picker usable.
    let tip = if base == "HEAD" { "HEAD".to_owned() } else { line(run(cwd, None, &["show-ref", "--verify", "--hash", base])?)? };
    let ancestor = line(
        run(cwd, None, &["merge-base", "HEAD", &tip])
            .map_err(|_| format!("No common ancestor with {base}."))?,
    )?;
    let extra = run(
        cwd,
        None,
        &[
            "ls-files",
            "--others",
            "--exclude-standard",
            "-z",
            "--",
            ".",
        ],
    )?;
    // Git can read its own index directly unless untracked files need intent-to-add entries.
    // Copy bytes explicitly: APFS clonefile can emit a rename notification on the source
    // index, causing a branch review reading an index to schedule its own next refresh.
    let temp = if extra.is_empty() {
        None
    } else {
        let real_index = line(run(
            cwd,
            None,
            &["rev-parse", "--path-format=absolute", "--git-path", "index"],
        )?)?;
        let temp = tempfile::tempdir().map_err(|e| e.to_string())?;
        let index = temp.path().join("index");
        match std::fs::File::open(real_index) {
            Ok(source) => {
                // Git compares entry mtimes to the index file's mtime to detect racy-clean
                // same-size edits. A fresh timestamp can silently hide those working changes.
                let modified = source
                    .metadata()
                    .and_then(|m| m.modified())
                    .map_err(|e| e.to_string())?;
                let mut reader = std::io::BufReader::new(source);
                let mut dest = std::fs::File::create(&index).map_err(|e| e.to_string())?;
                std::io::copy(&mut reader, &mut dest).map_err(|e| e.to_string())?;
                dest.set_modified(modified).map_err(|e| e.to_string())?;
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                run(cwd, Some(&index), &["read-tree", "--empty"])?;
            }
            Err(e) => return Err(e.to_string()),
        }
        let names = temp.path().join("paths");
        std::fs::write(&names, extra).map_err(|e| e.to_string())?;
        let pathspec = format!(
            "--pathspec-from-file={}",
            names.to_str().ok_or("Non-UTF-8 temp directory")?
        );
        run(
            cwd,
            Some(&index),
            &[
                "add",
                "--intent-to-add",
                "--force",
                "--pathspec-file-nul",
                &pathspec,
            ],
        )?;
        Some((temp, index))
    };
    let raw = run(
        cwd,
        temp.as_ref().map(|(_, index)| index.as_path()),
        &[
            "diff",
            "--no-ext-diff",
            "--no-textconv",
            "--no-color",
            "--no-renames",
            "--src-prefix=a/",
            "--dst-prefix=b/",
            "--relative",
            "--raw",
            "-z",
            "--patch",
            "--unified=3",
            &ancestor,
            "--",
            ".",
        ],
    )?;
    Ok((parse_rows(&raw)?, ancestor))
}

fn parse_rows(raw: &[u8]) -> Result<Value, String> {
    if raw.is_empty() {
        return Ok(Value::Array(Vec::new()));
    }
    let split = raw
        .windows(2)
        .position(|w| w == [0, 0])
        .ok_or("Incomplete Git diff listing")?;
    let mut fields = raw[..split].split(|b| *b == 0);
    let text = String::from_utf8_lossy(&raw[split + 2..]);
    let mut patches = text.split("\ndiff --git ");
    let mut rows = Vec::new();
    while let Some(header) = fields.next() {
        let path = fields.next().ok_or("Missing Git diff path")?;
        let path = std::str::from_utf8(path).map_err(|_| "Cannot display a non-UTF-8 file name")?;
        let patch = patches.next().ok_or("Missing Git file patch")?;
        let status = match header.last() {
            Some(b'A') => "added",
            Some(b'D') => "deleted",
            _ => "modified",
        };
        // Raw NUL-separated paths are authoritative, including paths Git quotes in patch headers.
        let hunk = patch.find("\n@@ ").map_or("", |n| &patch[n + 1..]);
        rows.push(json!({"file":path,"status":status,"patch":hunk}));
        if rows.len() > 8192 {
            return Err("The branch comparison exceeds 8192 files.".into());
        }
    }
    Ok(Value::Array(rows))
}
