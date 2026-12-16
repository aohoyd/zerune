//! An expanded hunk uses the same checkout and comparison that requested its file text.
use crate::{ChangeMode, ReviewHost};
use opencode_kit::client::Server;

pub(crate) struct Reply {
    pub sid: String,
    pub path: String,
    server: String,
    directory: String,
    generation: u64,
    projection: usize,
    pub content: Option<String>,
}

impl Reply {
    pub fn applies(&self, host: &dyn ReviewHost) -> bool {
        host.live_server().is_some_and(|s| s.base == self.server)
            && host.session_directory(&self.sid) == Some(self.directory.as_str())
            && host
                .review()
                .sessions
                .get(&self.sid)
                .is_some_and(|sr| sr.generation == self.generation && sr.display().files_ptr() == self.projection)
    }
}

pub(crate) fn request(host: &mut dyn ReviewHost, server: Server, sid: &str, path: String) {
    let Some(sr) = host.review().sessions.get(sid) else {
        return;
    };
    let generation = sr.generation;
    let projection = sr.display().files_ptr();
    let historical = sr.mode == ChangeMode::Turn;
    let local = sr.mode == ChangeMode::Branch && host.local_branch_review(sid);
    let Some(directory) = host.session_directory(sid).map(str::to_owned) else {
        return;
    };
    let sid = sid.to_owned();
    host.review_mut().file_fetch.request(path, move |path| {
        let content = if historical {
            None
        } else if local {
            local_text(&directory, &path)
        } else {
            crate::data::fetch_live_file_text(&server, &directory, &path)
        };
        Reply { sid, path, server: server.base, directory, generation, projection, content }
    });
}

pub(crate) fn local_text(directory: &str, path: &str) -> Option<String> {
    use std::{
        fs,
        io::Read,
        path::{Component, Path},
    };
    const TEXT_BYTES: usize = 2 * 1024 * 1024;
    let root = crate::branch::checkout_root(Path::new(directory))?;
    let relative = Path::new(path);
    if relative.components().any(|c| !matches!(c, Component::Normal(_))) {
        return None;
    }
    let file = root.join(relative);
    let parent = file.parent()?.canonicalize().ok()?;
    if !parent.starts_with(&root) {
        return None;
    }
    let meta = fs::symlink_metadata(&file).ok()?;
    if meta.is_symlink() {
        return fs::read_link(file).ok()?.to_str().map(str::to_owned);
    }
    if !meta.is_file() || meta.len() > TEXT_BYTES as u64 {
        return None;
    }
    let mut bytes = Vec::new();
    fs::File::open(file).ok()?.take((TEXT_BYTES + 1) as u64).read_to_end(&mut bytes).ok()?;
    if bytes.len() > TEXT_BYTES || bytes.contains(&0) {
        return None;
    }
    String::from_utf8(bytes).ok()
}

/// Continue a visible Show-all request through the existing single worker slot.
pub fn advance(host: &mut dyn ReviewHost) {
    if host.review().file_fetch.is_pending() {
        return;
    }
    let Some(sid) = host.active_session_id() else { return };
    let Some(sr) = host.review().sessions.get(sid) else { return };
    let Some(file) = sr.git.next_text() else { return };
    if host.live_server().is_none() || !host.review_surface_visible() {
        return;
    }
    let sid = sid.to_owned();
    if let Some(sr) = host.review_mut().sessions.get_mut(&sid) {
        sr.git.advance(file);
    }
    crate::request_file_text(host, file);
}

pub(crate) fn poll(host: &mut dyn ReviewHost, tx: &mut rune::Tx) -> bool {
    let mut changed = false;
    if let Some(reply) = host.review().file_fetch.take() {
        if host.review().file_fetch_session.as_deref() == Some(&reply.sid) {
            host.review_mut().file_fetch_session = None;
        }
        if reply.applies(host) {
            let Reply { sid: session_id, path, content, .. } = reply;
            let review = host.review_mut();
            let updated = review.sessions.get_mut(&session_id).is_some_and(|sr| {
                tx.instant();
                // The ranges waiting on this file's text open as asked, or fold again without it.
                match content {
                    Some(text) => {
                        sr.display_mut().attach_file_text(&path, &text);
                    }
                    None => sr.display_mut().text_failed(&path),
                }
                sr.finish_reveal(&path);
                sr.stamp += 1;
                true
            });
            if updated {
                host.on_review_changed(&session_id);
                changed = true;
            }
        }
        advance(host);
    }
    changed
}
