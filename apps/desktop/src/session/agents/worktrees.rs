//! Native worktree operations for desktop-owned local files. Keep the shared client usable
//! by remote sessions and other embedders without a sidecar.
use super::connection;
use opencode_kit::client::{
    Server,
    worktrees::{Inventory, LocalBranch, LocalWorktrees},
};
use opencode_kit::wire_error::{WireError, WireKind};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

struct Provider;
pub(crate) fn install() {
    opencode_kit::client::worktrees::install(&Provider);
}

fn failure(message: impl std::fmt::Display) -> WireError {
    WireError::new("LOCAL", "worktree", WireKind::Other(message.to_string()))
}

fn request<T: DeserializeOwned>(payload: Value) -> Result<T, WireError> {
    let exe =
        connection::executable().ok_or_else(|| failure("The Rune agent engine is unavailable."))?;
    let db =
        connection::database().ok_or_else(|| failure("Rune's data directory is unavailable."))?;
    let mut command = Command::new(exe);
    command
        .arg("worktree")
        .arg(db)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000);
    }
    let mut child = command.spawn().map_err(failure)?;
    let mut stdin = child
        .stdin
        .take()
        .ok_or_else(|| failure("Missing agent engine input"))?;
    let write = serde_json::to_writer(&mut stdin, &payload)
        .map_err(failure)
        .and_then(|_| stdin.flush().map_err(failure));
    drop(stdin);
    let output = child.wait_with_output().map_err(failure)?;
    if !output.status.success() {
        return Err(failure(format!(
            "Agent engine {}: {}",
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    write?;
    let mut reply: Value = serde_json::from_slice(&output.stdout).map_err(failure)?;
    if let Some(error) = reply["error"].as_str() {
        return Err(failure(error));
    }
    let result = reply
        .get_mut("result")
        .ok_or_else(|| failure("Missing worktree result"))?
        .take();
    serde_json::from_value(result).map_err(failure)
}

#[derive(Deserialize)]
struct Project {
    id: String,
    canonical: Option<String>,
    worktree: Option<String>,
    commands: Option<Value>,
}

impl Project {
    fn root(&self) -> Result<&str, WireError> {
        self.canonical
            .as_deref()
            .or(self.worktree.as_deref())
            .filter(|root| Path::new(root).is_absolute())
            .ok_or_else(|| failure("Missing project checkout"))
    }
}

// Read the project and its setup command from the same server handling the session.
// The shared project metadata cache is keyed only by project ID across server connections.
fn find_project(server: &Server, project: &str) -> Result<Option<Project>, WireError> {
    let reply = opencode_kit::async_task::block_on_fast(server.get("/api/project"))?;
    let rows = reply
        .get("data")
        .unwrap_or(&reply)
        .as_array()
        .ok_or_else(|| failure("Missing project inventory"))?;
    rows.iter()
        .find(|row| row["id"].as_str() == Some(project))
        .map(|row| serde_json::from_value(row.clone()).map_err(failure))
        .transpose()
}

fn project(server: &Server, id: &str) -> Result<Project, WireError> {
    find_project(server, id)?.ok_or_else(|| failure("Project is unavailable"))
}

fn synthetic_jj(id: &str, root: &str) -> bool {
    id.starts_with("local_")
        && id == crate::projects::synthetic_project_id(root)
        && Path::new(root).is_absolute()
        && Path::new(root).join(".jj").is_dir()
}

fn removal_root(server: &Server, id: &str, directory: &str) -> Result<String, WireError> {
    if id.starts_with("local_") {
        let source: Option<String> = request(json!({"op":"jjSource","directory":directory}))?;
        if let Some(root) = source.filter(|root| synthetic_jj(id, root)) {
            return Ok(root);
        }
    }
    Ok(project(server, id)?.root()?.to_owned())
}

/// Local harnesses can start from an unregistered folder or an offline service.
pub(super) fn add_project_setup(server: &Server, command: &mut Value) -> Result<(), String> {
    if command["op"] != "start" || command["worktree"] != true {
        return Ok(());
    }
    let Some(id) = command["projectID"].as_str() else {
        return Ok(());
    };
    if command["cwd"].as_str().is_some_and(|root| synthetic_jj(id, root)) {
        return Ok(());
    }
    let project = match find_project(server, id) {
        Ok(Some(project)) => project,
        Ok(None)
        | Err(WireError {
            kind: WireKind::Unreachable(_),
            ..
        }) => return Ok(()),
        Err(error) => return Err(error.to_string()),
    };
    let Some(script) = project
        .commands
        .as_ref()
        .and_then(|c| c["start"].as_str())
        .filter(|s| !s.trim().is_empty())
    else {
        return Ok(());
    };
    let cwd = Path::new(command["cwd"].as_str().ok_or("Missing checkout")?)
        .canonicalize()
        .map_err(|e| e.to_string())?;
    if Path::new(project.root()?)
        .canonicalize()
        .map_err(|e| e.to_string())?
        != cwd
    {
        return Err("Worktree setup project differs from the selected checkout".into());
    }
    command["startup"] = json!(script);
    Ok(())
}

/// The installed sidecar creates the checkout even when an older session manager is still
/// finishing turns. That manager only receives an ordinary start in the resolved directory.
pub(super) fn prepare_start(command: &mut Value) -> Result<(), String> {
    let source = command["cwd"].as_str().ok_or("Missing source checkout")?;
    let session = command["session"].as_str().ok_or("Missing session ID")?;
    let op = if command["projectID"].as_str().is_some_and(|id| synthetic_jj(id, source)) {
        "createJjWorkspace"
    } else if command["target"].is_null() {
        "createWorktree"
    } else {
        "createNamedWorktree"
    };
    let result: Created = request(
        json!({"op":op,"target":command["target"],"cwd":source,
        "operation":format!("session/{session}"),"base":command["base"],"startup":command["startup"]}),
    )?;
    if let Some(fields) = command.as_object_mut() {
        fields.remove("startup");
        fields.remove("target");
    }
    command["cwd"] = json!(result.directory);
    command["worktree"] = json!(false);
    command["id"]["worktreeProject"] = command["projectID"].clone();
    Ok(())
}

#[derive(Deserialize)]
struct Created {
    directory: String,
}

#[derive(Deserialize)]
struct Listed {
    directories: Vec<String>,
    managed: Vec<String>,
}
fn list(root: &str, refresh: bool) -> Result<Listed, WireError> {
    request(json!({"op": if refresh {"refreshWorktrees"} else {"listWorktrees"}, "cwd":root}))
}

fn create_checkout(
    server: &Server,
    operation: &str,
    project_id: &str,
    from: &str,
    branch: Option<&str>,
    target: Option<&LocalBranch>,
) -> Result<String, WireError> {
    // A standalone jj folder can belong to the server's global project. Never borrow
    // a setup command from that project or fall back to Git if the jj root disappears.
    if synthetic_jj(project_id, from) {
        let reply: Created = request(json!({"op":"createJjWorkspace", "operation":operation,
            "cwd":from, "base":branch, "target":target}))?;
        return Ok(reply.directory);
    }
    let project = project(server, project_id)?;
    let root = project.root()?;
    // packages/core/src/worktree.ts checks that the source checkout belongs to the project.
    let source = Path::new(from).canonicalize().map_err(failure)?;
    if source != Path::new(root).canonicalize().map_err(failure)? {
        let entries = list(root, false)?;
        if !entries
            .directories
            .iter()
            .any(|d| Path::new(d).canonicalize().ok().as_ref() == Some(&source))
        {
            return Err(failure(format!(
                "Checkout does not belong to project {}",
                project.id
            )));
        }
    }
    let startup = project.commands.as_ref().and_then(|c| c["start"].as_str());
    let reply: Created = request(
        json!({"op":if target.is_some() {"createNamedWorktree"} else {"createWorktree"},"target":target,"cwd":source,"operation":operation,"base":branch,"startup":startup}),
    )?;
    Ok(reply.directory)
}

impl LocalWorktrees for Provider {
    fn create(
        &self,
        server: &Server,
        operation: &str,
        project: &str,
        from: &str,
        branch: Option<&str>,
    ) -> Result<String, WireError> {
        create_checkout(server, operation, project, from, branch, None)
    }

    fn create_named(
        &self,
        server: &Server,
        operation: &str,
        project: &str,
        from: &str,
        target: &LocalBranch,
    ) -> Result<String, WireError> {
        create_checkout(server, operation, project, from, None, Some(target))
    }

    fn bases(&self, root: &str, search: &str) -> Option<Result<Vec<String>, WireError>> {
        crate::session::inbox::branches::local_jj(root).then(|| {
            request(json!({"op":"bookmarks", "cwd":root, "search":search}))
        })
    }

    fn list(&self, root: &str, refresh: bool) -> Result<Inventory, WireError> {
        let Listed {
            directories,
            managed,
        } = list(root, refresh)?;
        Ok(Inventory {
            directories,
            managed,
        })
    }

    fn inspect(&self, root: &str, directory: &str) -> Option<Result<bool, WireError>> {
        #[derive(Deserialize)]
        struct Inspection {
            dirty: bool,
            locked: bool,
        }
        match owns(directory) {
            Ok(false) => return None,
            Err(error) => return Some(Err(error)),
            Ok(true) => {}
        }
        Some(
            request::<Inspection>(
                json!({"op":"inspectWorktree", "cwd":root,"directory":directory}),
            )
            .map(|r| r.dirty || r.locked),
        )
    }

    fn remove(
        &self,
        server: &Server,
        project_id: &str,
        directory: &str,
        force: bool,
    ) -> Option<Result<(), WireError>> {
        // Keep legacy server-managed checkouts on their original strategy. The sidecar also
        // checks its persisted ownership and the Git registration before it touches the path.
        match owns(directory) {
            Ok(false) => return None,
            Err(error) => return Some(Err(error)),
            Ok(true) => {}
        }
        Some(removal_root(server, project_id, directory).and_then(|root| {
            request(
                json!({"op":"removeWorktree","cwd":root,"directory":directory,"force":force}),
            )
        }))
    }
}

fn owns(directory: &str) -> Result<bool, WireError> {
    request(json!({"op":"ownsWorktree","directory":directory}))
}
