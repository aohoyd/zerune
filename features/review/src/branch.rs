//! An explicit base for the live local branch diff. The official default-base provider is
//! packages/gui-plugins/src/review/model.ts. A remote checkout remains owned by its server.
use crate::{
    ChangeMode, ReviewHost,
    data::{FetchedDiffs, ReviewFetchSpec},
};
use opencode_kit::client::Server;

#[cfg(not(target_arch = "wasm32"))]
mod checkout;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) mod git;
#[cfg(not(target_arch = "wasm32"))]
pub use checkout::{RequestBase, discover, discover_with_request};

/// Git links and normal repositories both expose a .git marker at the worktree root.
pub fn checkout_root(directory: &std::path::Path) -> Option<std::path::PathBuf> {
    let directory = directory.canonicalize().ok()?;
    directory.ancestors().find(|p| p.join(".git").exists()).map(std::path::Path::to_owned)
}

impl crate::SessionReview {
    pub fn document_generation(&self) -> u64 {
        self.generation
    }

    pub(crate) fn install_comparison_revision(&mut self, revision: Option<String>) -> bool {
        if self.git.comparison_revision == revision {
            return false;
        }
        self.git.comparison_revision = revision;
        self.clear_target();
        self.git.viewed = Default::default();
        self.generation = self.generation.wrapping_add(1);
        self.stamp += 1;
        true
    }
}

pub fn supported(server: &Server) -> bool {
    cfg!(not(target_arch = "wasm32")) && server.is_local()
}

pub fn refs_changed(host: &mut dyn ReviewHost, sid: &str) {
    if let Some(sr) = host.review_mut().sessions.get_mut(sid) {
        sr.git.branch_refs_revision = sr.git.branch_refs_revision.wrapping_add(1);
        sr.stamp += 1;
        host.on_review_changed(sid);
    }
}

pub fn select(host: &mut dyn ReviewHost, sid: &str, base: Option<String>) {
    if !host.local_branch_review(sid) {
        return;
    }
    let review = host.review_mut();
    let sr = review.sessions.entry(sid.to_owned()).or_default();
    if sr.git.branch_base == base {
        return;
    }
    sr.git.branch_base = base;
    if sr.mode == ChangeMode::Branch {
        sr.discard_document();
        review.clear_asked_for(sid);
        host.on_review_changed(sid);
        crate::refresh(host, sid);
    }
}

use crate::data::{ChangeList, ReviewFetchScope};

/// A local branch read must never populate the shared directory cache for another base.
#[derive(PartialEq, Eq)]
pub(crate) enum Target {
    Server,
    Checkout(Option<String>),
}

pub(crate) fn selected(host: &dyn ReviewHost, sid: &str, mode: ChangeMode) -> Target {
    if mode == ChangeMode::Branch && host.local_branch_review(sid) {
        Target::Checkout(host.review().sessions.get(sid).and_then(|sr| sr.git.branch_base.clone()))
    } else {
        Target::Server
    }
}

pub(crate) struct Reply {
    pub fetched: FetchedDiffs,
    pub target: Target,
    pub ancestor: Option<String>,
}

pub(crate) async fn fetch(server: &Server, spec: ReviewFetchSpec, scope: ReviewFetchScope, target: Target) -> Reply {
    let mut ancestor = None;
    let fetched = match &target {
        Target::Server => match scope {
            ReviewFetchScope::SummaryOnly => crate::data::fetch_live_summary_only(server, spec).await,
            ReviewFetchScope::Full => crate::data::fetch_live_diff_only(server, spec).await,
        },
        Target::Checkout(base) => {
            use opencode_kit::wire_error::{WireError, WireKind};
            #[cfg(not(target_arch = "wasm32"))]
            let rows = git::rows(&spec.directory, base.as_deref().unwrap_or("HEAD"));
            #[cfg(target_arch = "wasm32")]
            let rows: Result<(serde_json::Value, String), String> = Err(format!("Local branch unavailable: {base:?}"));
            let changes = rows
                .map(|(files, revision)| {
                    ancestor = Some(revision);
                    ChangeList::read(files)
                })
                .map_err(|why| WireError::new("READ", &spec.directory, WireKind::Other(why)));
            crate::data::prepare_review_reply(server, spec, scope, changes)
        }
    };
    Reply { fetched, target, ancestor }
}

impl Reply {
    /// A base change can race the last fetch. Never clear a newer request for this session.
    pub(crate) fn current(self, host: &mut dyn ReviewHost) -> Option<Self> {
        let fetched = &self.fetched;
        if self.target == selected(host, &fetched.session_id, fetched.mode) {
            return Some(self);
        }
        let review = host.review_mut();
        if review.asked.as_ref().is_some_and(|(sid, mode, rev, _)| {
            *sid == fetched.session_id && *mode == fetched.mode && *rev == fetched.revision
        }) {
            review.asked = None;
            review.refresh.step(crate::RefreshEvent::Immediate);
        }
        if let Ok(prepared) = self.fetched.changes {
            opencode_code_view::prepared::drop_off_ui(prepared);
        }
        None
    }
}
