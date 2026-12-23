//! Local equivalent of packages/app/src/composer/request.ts (file context, comments and paths).
//! Stage bytes and read selections on the connection's
//! writer thread. The session journal keeps path cards and comments alongside the user event.
use sha2::{Digest, Sha256};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};

use opencode_kit::client::{PathAttachment, Server};
use opencode_kit::model::{Attachment, CommentOrigin, FileComment, PromptComment};
use opencode_runtime::ContextFile;
use serde_json::{Value, json};

use crate::{App, Source};

#[derive(Clone, Default)]
pub(super) struct Draft {
    pub message: String,
    pub entry: crate::prompt_history::Entry,
    files: Vec<Attachment>,
    paths: Vec<PathAttachment>,
    selections: Vec<ContextFile>,
    comments: Vec<PromptComment>,
}

impl Draft {
    pub fn capture(s: &App, only: Option<u64>) -> Self {
        let q = s.kernel.slots.get(&crate::quote::QUOTE);
        if let Some(key) = only {
            return Self {
                comments: q
                    .items
                    .iter()
                    .filter(|item| item.key == key)
                    .map(|item| item.comment.clone())
                    .collect(),
                ..Self::default()
            };
        }
        let a = &s.composer_ext.attach;
        Self {
            entry: crate::prompt_history::Entry::of(&s.composer),
            files: a.files.clone(),
            paths: a.paths.clone(),
            selections: a.context.clone(),
            comments: q.quotes(),
            ..Self::default()
        }
    }

    pub fn has_extras(&self) -> bool {
        !(self.files.is_empty()
            && self.paths.is_empty()
            && self.selections.is_empty()
            && self.comments.is_empty())
    }

    pub fn failed(&self, session: &str) {
        if self.files.is_empty() {
            return;
        }
        if let Some(db) = super::connection::database()
            && let Some(data) = db.parent()
        {
            let path = stage_dir(data, session, &self.message);
            std::thread::spawn(move || {
                if let Err(e) = std::fs::remove_dir_all(path)
                    && e.kind() != std::io::ErrorKind::NotFound
                {
                    eprintln!("Rune could not remove staged attachments: {e}");
                }
            });
        }
    }

    // Keep edits made while checkout was running, including when this tab was parked.
    fn append_follow_up(&mut self, s: &App, scope: &str) {
        let next = if s.composer_holds(scope) {
            crate::prompt_history::Entry::of(&s.composer)
        } else {
            let r = s.kernel.slots.get(&crate::restore::RESTORE);
            crate::prompt_history::Entry {
                text: r.draft_text_owned(scope).unwrap_or_default(),
                pills: r.parked.get(scope).map(|p| p.pills.clone()).unwrap_or_default(),
            }
        };
        if !self.entry.text.is_empty() && !next.text.is_empty() {
            self.entry.text.push_str("\n\n");
        }
        let offset = self.entry.text.len();
        self.entry.text.push_str(&next.text);
        self.entry.pills.extend(next.pills.into_iter().map(|(r, id)| (r.start + offset..r.end + offset, id)));
    }

    fn with_parked(self, mut parked: crate::restore::Parked) -> (String, crate::restore::Parked) {
        parked.pills = self.entry.pills;
        parked.caret = Some(self.entry.text.len());
        parked.files.splice(..0, self.files.into_iter().map(crate::restore::ParkedFile::loaded));
        parked.paths.splice(..0, self.paths);
        parked.context.splice(..0, self.selections);
        parked.quotes.splice(..0, self.comments);
        (self.entry.text, parked)
    }

    pub fn workspace_snapshot(mut self, s: &App, scope: &str) -> (String, crate::restore::Parked) {
        self.append_follow_up(s, scope);
        self.with_parked(s.draft_parked(scope).unwrap_or_default())
    }

    pub fn restore_workspace(mut self, s: &mut App, scope: &str) {
        self.append_follow_up(s, scope);
        if s.composer_holds(scope) {
            self.entry.put(&mut s.composer, self.entry.text.len());
            let a = &mut s.composer_ext.attach;
            a.files.splice(..0, self.files);
            a.paths.splice(..0, self.paths);
            a.context.splice(..0, self.selections);
            for comment in self.comments {
                s.kernel.slots.get_mut(&crate::quote::QUOTE).push(comment);
            }
            crate::plugin_host::services::composer_state::on_composer_edit(s);
        } else {
            let parked = s.kernel.slots.get(&crate::restore::RESTORE).parked.get(scope).cloned().unwrap_or_default();
            let (text, parked) = self.with_parked(parked);
            s.park_draft(scope.to_owned(), text, parked);
        }
    }

    pub fn acknowledge(&self, s: &mut App, scope: &str) {
        let server = crate::servers::runtime::active(s).scope();
        crate::line_comments::accept_review_comments(
            &mut s.kernel.slots.get_mut(&crate::line_comments::LINE_COMMENTS),
            server.as_str(), scope, &self.comments,
        );
    }

    pub fn accepted(&self, s: &mut App, scope: &str) {
        self.acknowledge(s, scope);
        let key = if super::managed(scope) {
            opencode_kit::servers::TabKey::session(opencode_kit::servers::ServerKey::sidecar(), scope).composer_key()
        } else {
            scope.to_owned()
        };
        let active = s.composer_holds(&key);
        if active {
            if !self.entry.text.is_empty()
                && crate::prompt_history::Entry::of(&s.composer) == self.entry
            {
                s.composer.clear();
            }
            let a = &mut s.composer_ext.attach;
            a.files.retain(|v| !self.files.contains(v));
            a.paths.retain(|v| !self.paths.contains(v));
            a.context.retain(|v| !self.selections.contains(v));
            let comments = &s.kernel.slots.get(&crate::quote::QUOTE).items;
            let ids: Vec<_> = comments
                .iter()
                .filter(|item| self.comments.contains(&item.comment))
                .filter_map(|item| item.comment.file()?.id.clone())
                .collect();
            for id in ids {
                s.remove_line_comment(scope, &id);
            }
            s.kernel
                .slots
                .get_mut(&crate::quote::QUOTE)
                .items
                .retain(|item| !self.comments.contains(&item.comment));
            crate::plugin_host::services::composer_state::on_composer_edit(s);
        } else {
            let r = s.kernel.slots.get(&crate::restore::RESTORE);
            let mut parked = r.parked.get(&key).cloned().unwrap_or_default();
            let mut text = r.draft_text_owned(&key).unwrap_or_default();
            if text == self.entry.text && parked.pills == self.entry.pills {
                text.clear();
                parked.pills.clear();
                parked.caret = None;
            }
            parked.files.retain(|v| !matches!(v, crate::restore::ParkedFile::Loaded { attachment, .. } if self.files.contains(attachment)));
            parked.paths.retain(|v| !self.paths.contains(v));
            parked.context.retain(|v| !self.selections.contains(v));
            let ids: Vec<_> = parked
                .quotes
                .iter()
                .filter(|v| self.comments.contains(v))
                .filter_map(|c| c.file()?.id.clone())
                .collect();
            parked.quotes.retain(|v| !self.comments.contains(v));
            s.park_draft(key, text, parked);
            for id in ids {
                s.remove_line_comment(scope, &id);
            }
        }
    }
}

pub(super) struct Payload {
    draft: Draft,
    directory: String,
    server: Option<Server>,
    mentions: Vec<PathAttachment>,
    chat_context: Option<String>,
    comment_sources: Vec<Option<(String, Option<String>)>>,
    review: Option<String>,
}

impl Payload {
    pub fn new(s: &mut App, mut draft: Draft) -> Option<Self> {
        if !crate::session::composer::review_attachment::freeze(s, &mut draft.comments) { return None; }
        let directory = s.composer_directory();
        let server = match &*s.source {
            Source::Live { server, .. } => Some(server.clone()),
            _ => None,
        };
        let mentions = draft
            .entry
            .pills
            .iter()
            .filter_map(|(_, id)| {
                let (kind, path) = id.split_once(':')?;
                if !matches!(kind, "file" | "reference") {
                    return None;
                }
                Some(PathAttachment {
                    mentions: Vec::new(),
                    name: opencode_kit::path::basename(path).into(),
                    path: opencode_kit::path::absolute(&directory, path),
                    mime: if kind == "reference" {
                        "application/x-directory"
                    } else {
                        crate::attachments::native_mime(Path::new(path)).unwrap_or("text/plain")
                    }
                    .into(),
                })
            })
            .collect();
        let comment_sources = draft
            .comments
            .iter()
            .map(|comment| {
                let f = comment.file()?;
                let path = crate::line_comments::local::delivery_path(s, &directory, f);
                Some((path, selected_source(s, f)))
            })
            .collect();
        let include_draft = !crate::quote::selection::dispatching(s);
        let review = include_draft.then(|| crate::plugin_host::services::comments::reviews::prompt(s, &draft.entry.text)).flatten();
        Some(Self {
            draft,
            directory,
            server,
            mentions,
            chat_context: include_draft.then(|| super::references::ready(s).map(str::to_owned)).flatten(),
            review,
            comment_sources,
        })
    }

    pub fn prepare(self, cmd: &mut Value, data: &Path) -> Result<(), String> {
        if let Some(server) = self.server.as_ref().filter(|srv| srv.is_local()) {
            super::worktrees::add_project_setup(server, cmd)?;
        }
        if !self.draft.has_extras() && self.mentions.is_empty() && self.review.is_none() && self.chat_context.is_none() {
            return Ok(());
        }
        let mut paths = self.draft.paths;
        paths.extend(self.mentions);
        let mut context: Vec<_> = self.review.into_iter().collect();
        let mut chat_refs = Vec::new();
        if let Some(excerpt) = self.chat_context {
            context.push(excerpt);
            chat_refs = super::references::selected(&self.draft.entry).iter().map(|r| r.metadata()).collect();
            // The journal and transcript retain the actual target ID even if the chat is renamed.
            let mut text = self.draft.entry.text.clone();
            for (range, key) in self.draft.entry.pills.iter().rev() {
                if let Some(id) = key.strip_prefix("session:").filter(|id| crate::mentions::wire::session_id_ok(id)) {
                    text.replace_range(range.clone(), &format!("@session:{id}"));
                }
            }
            cmd["text"] = text.into();
        }
        let mut images = Vec::new();
        for r in &mut paths {
            r.path = opencode_kit::path::absolute(&self.directory, &r.path);
            std::fs::metadata(&r.path).map_err(|e| format!("Cannot attach {}: {e}", r.path))?;
        }
        let staged = stage_dir(
            data,
            cmd["session"]
                .as_str()
                .ok_or("Missing attachment session")?,
            cmd["message"]
                .as_str()
                .ok_or("Missing attachment message")?,
        );
        for (i, f) in self.draft.files.into_iter().enumerate() {
            let bytes = match f.media.as_deref() {
                Some(hash) => opencode_kit::async_task::block_on_fast(self
                    .server
                    .as_ref()
                    .ok_or("Attachment server unavailable")?
                    .media(hash))
                    .map_err(|e| format!("Cannot load {}: {e}", f.name))?
                    .into(),
                None => f.bytes,
            };
            let dir = staged.join(i.to_string());
            let name = Path::new(&f.name)
                .file_name()
                .unwrap_or_else(|| std::ffi::OsStr::new("attachment"));
            let path = dir.join(name);
            std::fs::create_dir_all(&dir)
                .and_then(|_| std::fs::write(&path, bytes.as_ref()))
                .map_err(|e| format!("Cannot stage {}: {e}", f.name))?;
            paths.push(PathAttachment {
                mentions: Vec::new(),
                name: f.name,
                mime: f.mime,
                path: path.to_string_lossy().into_owned(),
            });
        }
        for r in &paths {
            context.push(format!("Attached file: `{}`", r.path));
            if r.mime.starts_with("image/") {
                images.push(r.path.clone());
            }
        }
        for f in self.draft.selections {
            let path = opencode_kit::path::absolute(&self.directory, &f.path);
            let excerpt = selection(&path, f.start, f.end)
                .map_err(|e| format!("Cannot attach {}:{}-{}: {e}", f.path, f.start, f.end))?;
            context.push(format!(
                "Selected lines {}-{} of `{path}`:\n{excerpt}",
                f.start, f.end
            ));
            paths.push(PathAttachment {
                mentions: Vec::new(),
                name: format!("{}:{}-{}", f.path, f.start, f.end),
                path,
                mime: "text/plain".into(),
            });
        }
        for (c, source) in self.draft.comments.iter().zip(self.comment_sources) {
            context.push(c.prompt_text());
            if let (Some(f), Some((path, source))) = (c.file(), source) {
                let excerpt = source
                    .or_else(|| {
                        let (a, b) = f.lines?;
                        selection(&path, a, b).ok().filter(|lines| {
                            f.preview
                                .as_ref()
                                .is_none_or(|preview| lines.starts_with(preview))
                        })
                    })
                    .or_else(|| f.preview.clone());
                context.push(match excerpt {
                    Some(lines) => format!("Source: `{path}{}`\n{lines}", f.lines_label()),
                    None => format!("Source: `{path}{}`", f.lines_label()),
                });
            }
        }
        let comments: Vec<_> = self
            .draft
            .comments
            .iter()
            .map(PromptComment::json)
            .collect();
        cmd["extras"] = json!({"context":context.join("\n\n"), "images":images,
            "metadata":{"attachments":paths,"comments":comments,"sessionReferences":chat_refs}});
        Ok(())
    }
}

/// Review comments can be on deleted lines: read the actual diff side shown to the user.
fn selected_source(s: &App, comment: &FileComment) -> Option<String> {
    if let Some(text) = crate::line_comments::local::source(s, comment) {
        return Some(text.to_owned());
    }
    let sid = s.active_session_id()?;
    let (a, b) = comment.lines?;
    let range = a.min(b).max(1)..=a.max(b);
    let lines: Vec<&str> = match comment.origin? {
        CommentOrigin::File => {
            let docs = &s
                .kernel
                .slots
                .get(&crate::files::FILES)
                .sessions
                .get(sid)?
                .docs;
            let file = docs.get(&comment.path)?;
            range.map(|n| file.line(n)).collect::<Option<_>>()?
        }
        CommentOrigin::Review => {
            let state = s
                .kernel
                .slots
                .get(&crate::review::REVIEW)
                .sessions
                .get(sid)?;
            let side = s
                .kernel
                .slots
                .get(&crate::line_comments::LINE_COMMENTS)
                .session(&s.comment_server_for_session(sid), sid)?
                .list()
                .iter()
                .find(|c| Some(c.id.as_str()) == comment.id.as_deref())?
                .selection
                .anchor_side();
            let diff = state.narrow.diff(&comment.path).unwrap_or(&state.diffs);
            let f = diff.file_index(&comment.path)?;
            range
                .map(|n| diff.side_line(f, side, n))
                .collect::<Option<_>>()?
        }
    };
    let text = lines.join("\n");
    comment
        .preview
        .as_ref()
        .is_none_or(|preview| text.starts_with(preview))
        .then_some(text)
}

// Session and message IDs are opaque and can originate outside the desktop process.
fn stage_dir(data: &Path, session: &str, message: &str) -> PathBuf {
    data.join("attachments")
        .join(format!("{:x}", Sha256::digest(session.as_bytes())))
        .join(format!("{:x}", Sha256::digest(message.as_bytes())))
}

fn selection(path: &str, a: u32, b: u32) -> std::io::Result<String> {
    let first = a.min(b).max(1);
    let count = (a.max(b).max(1) - first + 1) as usize;
    let lines = BufReader::new(std::fs::File::open(path)?)
        .lines()
        .skip((first - 1) as usize)
        .take(count)
        .collect::<Result<Vec<_>, _>>()?;
    if lines.len() < count {
        return Err(std::io::Error::other("selection exceeds the file length"));
    }
    Ok(lines.join("\n"))
}

pub fn restore_history(message: &str, event: &Value) {
    let metadata = &event["metadata"];
    if let Some(paths) = opencode_kit::mention::path_attachments(metadata) {
        opencode_kit::mention::set_user_path_attachments(message, paths);
    }
    if let Some(raw) = metadata["comments"].as_array() {
        opencode_kit::model::set_user_comments(
            message,
            raw.iter().filter_map(PromptComment::parse).collect(),
        );
    }
}
