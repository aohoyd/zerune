use std::ops::{Deref, DerefMut};

use crate::process::{Child as ProcessChild, Command};

pub fn configure(command: &mut Command) {
    #[cfg(unix)]
    command.process_group(0);
    for key in INHERITED_SESSION_MARKERS {
        command.env_remove(key);
    }
    command.env("CLAUDE_CODE_ENTRYPOINT", "zeron");
}

const INHERITED_SESSION_MARKERS: [&str; 11] = [
    "CLAUDECODE",
    "CLAUDE_CODE_SESSION_ID",
    "CLAUDE_CODE_CHILD_SESSION",
    "CLAUDE_CODE_SESSION_ATTENDED",
    "CLAUDE_CODE_MESSAGING_SOCKET",
    "CLAUDE_CODE_MESSAGING_TOKEN",
    "CLAUDE_CODE_EXECPATH",
    "CLAUDE_CODE_SSE_PORT",
    "CLAUDE_PID",
    "CLAUDE_EFFORT",
    "CLAUDE_AGENT_SDK_VERSION",
];

pub struct Child {
    inner: ProcessChild,
    #[cfg(unix)]
    group: Option<i32>,
    pid: Option<u32>,
}

impl Child {
    pub fn new(inner: ProcessChild) -> Self {
        Self {
            #[cfg(unix)]
            group: Some(-(inner.id().expect("newly spawned child") as i32)),
            pid: inner.id(),
            inner,
        }
    }

    pub async fn shutdown(&mut self, grace: std::time::Duration) {
        self.shutdown_with(Vec::new(), grace).await;
    }

    pub(crate) async fn shutdown_with(
        &mut self,
        #[cfg_attr(not(unix), allow(unused_mut))] mut earlier: Vec<crate::process::Tracked>,
        grace: std::time::Duration,
    ) {
        #[cfg(unix)]
        let tree = {
            if let (Some(_), Some(pid)) = (self.group, self.inner.id()) {
                for found in crate::process::descendants(pid).await {
                    if !earlier.contains(&found) {
                        earlier.push(found);
                    }
                }
            }
            earlier
        };
        #[cfg(not(unix))]
        let _ = earlier;
        #[cfg(unix)]
        if let Some(group) = self.group.take() {
            crate::send_signal(&group, crate::Signal::Term);
            let deadline = tokio::time::Instant::now() + grace;
            loop {
                let _ = self.inner.try_wait();
                if unsafe { libc::kill(group, 0) } != 0 {
                    break;
                }
                if tokio::time::Instant::now() >= deadline {
                    crate::send_signal(&group, crate::Signal::Kill);
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        }
        crate::shutdown_child(&mut self.inner, grace).await;
        #[cfg(unix)]
        crate::process::terminate_tree(&tree, grace).await;
    }

    pub(crate) fn request_group_shutdown(&self) {
        #[cfg(unix)]
        if let Some(group) = self.group {
            crate::send_signal(&group, crate::Signal::Term);
        }
    }

    pub(crate) fn terminate_group(&mut self) {
        #[cfg(unix)]
        if let Some(group) = self.group.take() {
            crate::send_signal(&group, crate::Signal::Kill);
        }
    }
}

impl Deref for Child {
    type Target = ProcessChild;
    fn deref(&self) -> &Self::Target {
        &self.inner
    }
}

impl DerefMut for Child {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.inner
    }
}

impl Drop for Child {
    fn drop(&mut self) {
        self.terminate_group();
        if let Some(pid) = self.pid {
            crate::process::registry::forget(pid);
        }
    }
}
