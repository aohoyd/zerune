use std::io::Write as _;
use std::path::Path;

use crate::{HarnessError, process::Command, scratch::ScratchDir};

const CONFIG_FILE_SENTINEL: &str = "const CONFIG_FILE = null;";

fn write_private_file(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        opts.mode(0o600);
    }
    let mut file = opts.open(path)?;
    file.write_all(bytes)?;
    file.flush()
}

fn write_attachment(
    scratch: &ScratchDir,
    index: usize,
    config: &zerune_proto::McpServer,
) -> Result<std::path::PathBuf, HarnessError> {
    let suffix = if index == 0 {
        String::new()
    } else {
        format!("-{index}")
    };
    let config_path = scratch.path().join(format!("zeron-mcp{suffix}.json"));
    let config_json = serde_json::to_vec(config).expect("serializable MCP config");
    write_private_file(&config_path, &config_json)?;

    let config_path_literal = serde_json::to_string(&config_path.to_string_lossy())
        .expect("serializable config path");
    let template = include_str!("mcp.mjs");
    debug_assert!(template.contains(CONFIG_FILE_SENTINEL));
    let source = template.replacen(
        CONFIG_FILE_SENTINEL,
        &format!("const CONFIG_FILE = {config_path_literal};"),
        1,
    );
    let extension = scratch.path().join(format!("zeron-mcp{suffix}.mjs"));
    write_private_file(&extension, source.as_bytes())?;
    Ok(extension)
}

pub(super) fn configure_all(
    cmd: &mut Command,
    mcp: Option<&zerune_proto::McpServer>,
    extras: &[zerune_proto::McpServer],
) -> Result<Option<ScratchDir>, HarnessError> {
    let mut servers = mcp.into_iter().chain(extras).peekable();
    if servers.peek().is_none() {
        return Ok(None);
    }
    let scratch = ScratchDir::new("pi-mcp")?;
    for (index, config) in servers.enumerate() {
        let extension = write_attachment(&scratch, index, config)?;
        cmd.arg("--extension").arg(extension);
    }
    Ok(Some(scratch))
}
