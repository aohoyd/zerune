//! Dedicated composer PTYs never join the terminal strip. The server may announce
//! creation over SSE before the HTTP reply gives this window the id.

use std::sync::{Arc, Mutex};

use opencode_kit::async_task::{sleep_async, spawn_async};
use opencode_kit::client::Server;
use opencode_kit::persistent_pty::{PersistentPtyInfo, TerminalCreate, attachment_id};
use rune::Waker;
use terminal::{TerminalConfig, TerminalSession};

mod launch;
use launch::inline_launch;

const PREFIX: &str = "Zerune inline · ";

// A program can replace its initial title with OSC 0. Keep just the live ids,
// scoped to the endpoint, until the corresponding lease is released.
type Identity = Arc<(String, String)>;
static OWNED: Mutex<Vec<Identity>> = Mutex::new(Vec::new());

pub(crate) fn reserved(server: &Server, info: &PersistentPtyInfo) -> bool {
    let owned = OWNED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if owned
        .iter()
        .any(|key| key.0 == server.base && key.1 == info.id)
    {
        return true;
    }
    drop(owned);
    [Some(info.title.as_str()), info.user_title.as_deref()]
        .into_iter()
        .flatten()
        .any(|title| {
            title
                .strip_prefix(PREFIX)
                .is_some_and(|s| s.starts_with("rune-"))
        })
}

/// A late reply dropped on an abandoned launch must close on its original server.
struct Remote {
    server: Server,
    key: Identity,
}

struct Reservation(Identity);

impl Drop for Reservation {
    fn drop(&mut self) {
        let mut owned = OWNED
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        owned.retain(|key| !Arc::ptr_eq(key, &self.0));
    }
}

impl Drop for Remote {
    fn drop(&mut self) {
        let server = self.server.clone();
        let lease = Reservation(self.key.clone());
        spawn_async("inline-terminal-close", async move {
            for delay in [0, 250, 1_000] {
                sleep_async(std::time::Duration::from_millis(delay)).await;
                match server.terminal_remove(&lease.0.1).await {
                    Err(error)
                        if error.transient()
                            || matches!(error.status(), Some(408 | 425 | 429 | 500..=599)) => {}
                    _ => break,
                }
            }
        })
        .ok();
    }
}

pub struct Attached {
    pub input: crate::TabSession,
    pub shell: Box<str>,
    held: std::cell::RefCell<crate::input::HeldKeys>,
    _remote: Option<Box<Remote>>,
}

impl Attached {
    // As in packages/desktop/features/terminal-surface/src/side_ops.rs, only
    // the PTY that received the press may forward a Kitty key release.
    pub fn key(&self, ev: &rune::KeyEvent, ctx: crate::input::DispatchCtx, tx: &mut rune::Tx) -> crate::input::KeyOutcome {
        crate::input::dispatch_with_keys((&self.input, Some(&self.held)), None, ev, ctx, tx)
    }

    pub fn key_up(&self, ev: &rune::KeyEvent, option_meta: bool, tx: &mut rune::Tx) -> bool {
        let Some(key) = crate::input::take_session_release(
            &self.input, &self.held, ev, option_meta, tx.key_platform(), tx,
        ) else { return false };
        self.input.send_key(key);
        tx.live_only();
        true
    }

    pub fn clear_held_keys(&self) {
        self.held.borrow_mut().clear();
    }

    pub fn session(&self) -> &TerminalSession {
        let crate::TabSession::Attached(session) = &self.input else {
            unreachable!("inline terminals never detach")
        };
        session
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub fn local(
    cwd: &str,
    shell: Option<&str>,
    config: TerminalConfig,
    waker: Waker,
) -> Result<Attached, String> {
    #[cfg(windows)]
    let program = shell.unwrap_or("powershell.exe");
    #[cfg(not(windows))]
    let program = shell
        .filter(|s| std::path::Path::new(s).is_absolute())
        .unwrap_or("/bin/sh");
    let (program, args) = inline_launch(program);
    let session = TerminalSession::spawn_local(&program, &args, cwd.as_ref(), config, waker)?;
    Ok(Attached {
        input: crate::TabSession::attached(session),
        held: Default::default(),
        shell: program.into(),
        _remote: None,
    })
}

// The regular tab launcher looks for Windows drive paths. Inline shells
// can also run on Unix hosts, even if the client is running on Windows.
fn first_shell(bytes: &[u8]) -> Result<Option<String>, String> {
    let value: serde_json::Value =
        opencode_kit::json::from_slice(bytes).map_err(|e| e.to_string())?;
    let shells = value.get("data").unwrap_or(&value);
    Ok(shells.as_array().and_then(|list| {
        list.iter().find_map(|shell| {
            let path = shell["path"].as_str()?;
            (path.starts_with('/') || path.as_bytes().get(1) == Some(&b':'))
                .then(|| path.to_owned())
        })
    }))
}

// packages/core/src/shell/select.ts selects the configured server shell. Never
// substitute the desktop's SHELL when a workspace is on another machine.
pub async fn remote(
    server: Server,
    sid: &str,
    cwd: &str,
    config: TerminalConfig,
    waker: Waker,
) -> Result<Attached, String> {
    let program = match super::configured_shell(&server).await {
        Some(program) => Some(program),
        None => server
            .get_json_with("/api/config/shell", first_shell)
            .await
            .ok()
            .flatten(),
    };
    let mut create = TerminalCreate::new(format!("{PREFIX}{}", attachment_id()))
        .cwd(Some(cwd.to_owned()))
        .size(Some((config.cols, config.rows)));
    if let Some(program) = program {
        let (program, args) = inline_launch(&program);
        create = create.command(Some(program), args);
    }
    let info = server
        .terminal_create(sid, &create)
        .await
        .map_err(|e| e.to_string())?;
    let key = Arc::new((server.base.clone(), info.id.clone()));
    OWNED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .push(key.clone());
    let remote = Box::new(Remote {
        server: server.clone(),
        key,
    });
    if info.session_id != sid || info.cwd != cwd {
        return Err("The terminal service returned a different workspace.".into());
    }
    let session = TerminalSession::spawn_captured_pty(server, info.id, config, waker)?;
    Ok(Attached {
        input: crate::TabSession::attached(session),
        held: Default::default(),
        shell: info.command.into(),
        _remote: Some(remote),
    })
}
