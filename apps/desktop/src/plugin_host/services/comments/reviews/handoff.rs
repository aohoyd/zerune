//! Return navigation belongs to this window. Only the snapshot follows the
//! session into shared review storage, other windows and the agent's prompt.
use super::{App, JsError, JsResult, Route, binding, key, with_app};
use crate::servers::runtime::active;
use opencode_kernel::Slot;
use opencode_kit::servers::ServerKey;
use std::collections::VecDeque;

struct Bookmark {
    server: ServerKey,
    session: Box<str>,
    reference: Box<str>,
    data: Box<str>,
}

#[derive(Default)]
pub(crate) struct Bookmarks(VecDeque<Bookmark>);
pub(crate) static BOOKMARKS: Slot<Bookmarks> = Slot::new();

impl Bookmarks {
    fn find(&self, server: &ServerKey, sid: &str) -> Option<&Bookmark> {
        self.0
            .iter()
            .find(|m| &m.server == server && &*m.session == sid)
    }

    fn bytes(&self) -> usize {
        self.0
            .iter()
            .map(|m| m.reference.len() + m.session.len() + m.data.len())
            .sum()
    }

    #[cfg(feature = "perf-monitor")]
    pub(crate) fn estimated_bytes(&self) -> usize {
        self.bytes() + self.0.capacity() * size_of::<Bookmark>()
    }
}

pub(crate) fn validate(plugin: &str, data: Option<String>) -> JsResult<Option<Box<str>>> {
    let Some(data) = data else { return Ok(None) };
    with_app("Layout.NewDraft", |app| {
        if plugin != "change-request"
            || !app.plugins.is_builtin_plugin(plugin)
            || !matches!(&*app.route, Route::PullRequests { server, .. } if server == active(app))
            || data.len() > 256 * 1024
            || serde_json::from_str::<serde_json::Value>(&data)
                .ok()
                .and_then(|v| v["visit"].as_u64())
                != Some(rune::Tracked::version(&app.route))
        {
            return Err(JsError::runtime(
                "The request page changed or its bookmark is too large",
            ));
        }
        Ok(Some(data.into_boxed_str()))
    })
}

pub(crate) fn remember(app: &mut App, sid: &str, reference: String, data: Box<str>) {
    let server = active(app).clone();
    let marks = app.kernel.slots.get_mut(&BOOKMARKS);
    marks.0.retain(|m| m.server != server || &*m.session != sid);
    marks.0.push_back(Bookmark {
        server,
        session: sid.into(),
        reference: reference.into(),
        data,
    });
    while marks.0.len() > 32 || marks.bytes() > 1024 * 1024 {
        marks.0.pop_front();
    }
}

pub(crate) fn promote(app: &mut App, from: &str, to: &str) {
    if !has(app, from) {
        return;
    }
    let server = active(app).clone();
    let marks = app.kernel.slots.get_mut(&BOOKMARKS);
    for m in &mut marks.0 {
        if m.server == server && &*m.session == from {
            m.session = to.into();
        }
    }
}

pub(crate) fn has(app: &App, sid: &str) -> bool {
    app.kernel
        .slots
        .try_untracked(&BOOKMARKS)
        .is_some_and(|s| s.find(active(app), sid).is_some())
}

pub(crate) fn read(provider: bool, sid: Option<String>) -> JsResult<Option<String>> {
    if !provider {
        return Err(JsError::runtime(
            "Only the request page can read its bookmarks",
        ));
    }
    with_app("Comments.ReviewBookmark", |app| {
        if let Some(sid) = sid {
            if !matches!(&*app.route, Route::Draft(id) | Route::Session {id, ..} if *id == sid) {
                return Ok(None);
            }
            let Some(mark) = app
                .kernel
                .slots
                .untracked(&BOOKMARKS)
                .find(active(app), &sid)
            else {
                return Ok(None);
            };
            return Ok(binding::get(&key(app, &sid))
                .filter(|c| c.reference() == *mark.reference)
                .map(|_| mark.data.to_string()));
        }
        if !matches!(&*app.route, Route::PullRequests { .. }) {
            return Ok(None);
        }
        Ok(Some(
            crate::plugin_host::native::custom_diff::request::position(app),
        ))
    })
}
