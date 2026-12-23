//! packages/desktop/features/annotations/src/line_comments/host.rs asks for annotations
//! as rows mount. Locate durable notes once per source revision, before building rows.
use super::card::{self as chrome, forge::Controls, label};
use super::{
    LINE_COMMENTS, LineCommentsHost, Range, Spot, Surface, host, local, machine, review, view,
};
use crate::{
    App,
    code_view::notes::{Handoff, LineNotes},
    plugin_host::services::comments::reviews::local as store,
    review::{REVIEW, ReviewHost, context},
    view::UI_SMALL,
};
use opencode_kernel::Slot;
use opencode_kit::{model::CommentOrigin, path};
use opencode_ui::palette::Pal;
use rune::{El, Tx, text};
use rune_kit::diff::Side;
use rune_theme_opencode::icons;
use std::{
    cell::{OnceCell, RefCell},
    hash::{DefaultHasher, Hash, Hasher},
    rc::{Rc, Weak},
};

struct Anchor {
    id: Box<str>,
    range: Option<Range>,
}

struct File {
    key: u64,
    rows: OnceCell<Box<[Anchor]>>,
}

impl File {
    fn rows(&self) -> &[Anchor] {
        self.rows.get().map_or(&[], Box::as_ref)
    }
}

mod worker;

// Reuse the projections of live viewers across panel rebuilds. Only a job in
// progress and its handoff to the viewer retain rows outside those viewers.
#[derive(Default)]
pub(crate) struct Cache {
    files: RefCell<[Weak<File>; 4]>,
    lanes: [worker::Lane; 2],
    revision: u64,
}
pub(crate) static FILES: Slot<Cache> = Slot::new();

pub(super) fn register(builder: &mut opencode_kernel::KernelBuilder<App>) {
    builder.register_slot(&FILES);
    builder.add_setup("comments.files", |app, wake| {
        for lane in &app.kernel.slots.get(&FILES).lanes {
            lane.set_waker(wake.clone());
        }
    });
    builder.schedule(
        crate::tick::stage::INGEST_SESSION_PRE,
        "comments.files",
        |app, _, tx| worker::poll(app, tx),
    );
}

#[cfg(feature = "perf-monitor")]
fn bytes(rows: &[Anchor]) -> usize {
    size_of_val(rows) + rows.iter().map(|r| r.id.len()).sum::<usize>()
}

impl Cache {
    fn get(&self, key: u64) -> Option<Rc<File>> {
        self.files
            .borrow()
            .iter()
            .filter_map(Weak::upgrade)
            .find(|f| f.key == key)
    }

    fn keep(&self, file: &Rc<File>) {
        let mut entries = self.files.borrow_mut();
        entries.rotate_right(1);
        entries[0] = Rc::downgrade(file);
    }

    #[cfg(feature = "perf-monitor")]
    pub(crate) fn bytes(&self) -> usize {
        self.files
            .borrow()
            .iter()
            .filter_map(Weak::upgrade)
            .map(|file| size_of::<File>() + bytes(file.rows()))
            .sum::<usize>()
            + self.lanes.iter().map(worker::Lane::bytes).sum::<usize>()
    }
}

fn source_stamp(app: &App, sid: &str) -> (u64, Option<u64>) {
    let generation = app.kernel.slots.get(&LINE_COMMENTS).reviews.generation;
    let diff = app.kernel.slots.untracked(&REVIEW).sessions.get(sid);
    (generation, diff.map(|sr| sr.document_generation()))
}

pub(crate) fn stamp(app: &App, sid: &str) -> impl Hash {
    (
        source_stamp(app, sid),
        app.kernel.slots.get(&FILES).revision,
    )
}

fn display<'a>(app: &'a App, sid: &str, c: &'a review::Comment) -> Option<&'a str> {
    let (path, side) = match &c.placement {
        review::Placement::Line { path, side, .. } => (path, *side),
        review::Placement::File { path } => (path, review::Side::New),
        _ => return None,
    };
    Some(store::display_path(app, sid, path, side))
}

struct Document<'a> {
    owner: review::LocalOwner,
    relative: String,
    key: u64,
    doc: &'a crate::code_view::CodeDocState,
}

fn document<'a>(app: &'a App, sid: &str, path: &str) -> Option<Document<'a>> {
    let owner = store::owner(app, sid)?;
    let relative = local::repository_path(app, sid, path)?;
    let ws = app
        .kernel
        .slots
        .get(&crate::files::FILES)
        .sessions
        .get(sid)?;
    let doc = ws.docs.get(path)?;
    if doc.content().is_loading() {
        return None;
    }
    let mut hash = DefaultHasher::new();
    (
        &owner.server,
        &owner.repository,
        sid,
        &relative,
        doc.keys_rev,
        source_stamp(app, sid),
    )
        .hash(&mut hash);
    Some(Document {
        owner,
        relative,
        key: hash.finish(),
        doc,
    })
}

fn locate(placement: &review::Placement, text: &str, version: Option<&str>) -> Option<Range> {
    match review::location::in_file(placement, text, version) {
        review::location::Location::Matched { start, end } => Some(Range {
            start,
            end,
            side: None,
            end_side: None,
        }),
        _ => None,
    }
}

fn project(app: &App, sid: &str, path: &str) -> Option<Rc<File>> {
    let Document {
        owner,
        relative,
        key,
        doc,
    } = document(app, sid, path)?;
    let cache = app.kernel.slots.untracked(&FILES);
    if let Some(file) = cache.get(key) {
        return Some(file);
    }
    let mut comments = app.line_comments().reviews.local(&owner, None);
    comments.retain(|c| display(app, sid, c) == Some(&relative));
    let scans = comments
        .iter()
        .filter(|c| {
            matches!(
                c.placement,
                review::Placement::Line {
                    side: review::Side::New,
                    ..
                }
            )
        })
        .count();
    let mut rows: Box<[_]> = comments
        .iter()
        .map(|c| Anchor {
            id: c.id.as_str().into(),
            range: None,
        })
        .collect();
    let file = Rc::new(File {
        key,
        rows: OnceCell::new(),
    });
    // Keep an ordinary small file immediate. A second range on that file
    // counts as another full scan, even if it eventually matches the same line.
    if doc.text().len().saturating_mul(scans) > 32 * 1024 {
        let lane = cache.lanes.iter().find(|lane| lane.available(sid, path))?;
        let request = worker::Request {
            target: Rc::downgrade(&file),
            sid: sid.into(),
            path: path.into(),
            rows,
        };
        lane.start(app, request, doc.shared_text());
        cache.keep(&file);
        return Some(file);
    }
    if scans != 0 {
        let version = context::selected_source_version(doc.text());
        for (row, c) in rows.iter_mut().zip(comments) {
            row.range = locate(&c.placement, doc.text(), version.as_deref());
        }
    }
    drop(file.rows.set(rows));
    cache.keep(&file);
    Some(file)
}

pub(super) fn open_review(app: &mut App, sid: &str, path: &str, tx: &mut Tx) {
    app.open_review_for_session(sid, None, None, Some(path), None, tx);
    app.reveal_local_review(sid, path, false);
}

pub(super) fn card_path(
    app: &App,
    sid: &str,
    id: &str,
    origin: Option<CommentOrigin>,
) -> Option<String> {
    let c = local::owned(app, sid, id)?;
    let display = display(app, sid, c)?;
    if origin == Some(CommentOrigin::Review) {
        return Some(display.into());
    }
    let absolute = path::absolute(&app.session_project_root(sid)?, display);
    Some(path::strip_dir(&absolute, &app.session(sid)?.directory)?.replace('\\', "/"))
}

pub(super) fn range(app: &App, spot: &Spot, id: &str) -> Option<Range> {
    let sid = &spot.session;
    if spot.surface == Surface::Files {
        let key = document(app, sid, &spot.path)?.key;
        return app
            .kernel
            .slots
            .untracked(&FILES)
            .get(key)?
            .rows()
            .iter()
            .find(|r| &*r.id == id)?
            .range;
    }
    let c = local::owned(app, sid, id)?;
    if c.resolution != review::Resolution::Open {
        return None;
    }
    let review::Placement::Line {
        path,
        side,
        start_line,
        end_line,
        excerpt,
        source_version,
        ..
    } = &c.placement
    else {
        return None;
    };
    let display = store::display_path(app, sid, path, *side);
    if display != spot.path {
        return None;
    }
    let (side, source) = match side {
        review::Side::New => (Side::New, display),
        review::Side::Old => (Side::Old, path.as_str()),
    };
    let context::Status::Ready(w) = context::read_anchor(
        app,
        sid,
        source,
        side,
        *start_line,
        *end_line,
        Some(excerpt),
        3,
        source_version.as_deref(),
    ) else {
        return None;
    };
    let sr = app.review().sessions.get(sid)?;
    let doc = if spot.surface == Surface::Narrow {
        sr.narrow.diff(display)?
    } else {
        sr.display()
    };
    let index = doc.file_index(display)?;
    doc.row_of_line(index, side, w.end)?;
    Some(Range {
        start: w.start,
        end: w.end,
        side: Some(side),
        end_side: None,
    })
}

struct Notes {
    drafts: Rc<dyn LineNotes<App>>,
    sid: String,
    file: Rc<File>,
}

pub(crate) fn notes(app: &App, sid: &str, path: Option<&str>) -> Rc<dyn LineNotes<App>> {
    let drafts = host::Notes::new(app.comment_server_for_session(sid), sid, Surface::Files);
    let Some(file) = path.and_then(|path| project(app, sid, path)) else {
        return drafts;
    };
    Rc::new(Notes {
        drafts,
        sid: sid.into(),
        file,
    })
}

fn original(placement: &review::Placement) -> String {
    match placement {
        review::Placement::Line {
            path,
            side,
            start_line,
            end_line,
            excerpt,
            ..
        } => {
            let side = match side {
                review::Side::Old => label("comments.old", "Old side"),
                review::Side::New => label("comments.new", "New side"),
            };
            let mut result = format!("{path}:{start_line}");
            if start_line != end_line {
                result.push_str(&format!("–{end_line}"));
            }
            result.push_str(" · ");
            result.push_str(side);
            if !excerpt.is_empty() {
                result.push('\n');
                result.push_str(excerpt);
            }
            result
        }
        review::Placement::File { path } => path.clone(),
        _ => String::new(),
    }
}

pub(crate) trait ReviewControls: Controls {
    fn local_card(&self, app: &App, p: &Pal, path: &str, id: &str, card: El, editable: bool) -> El;
}

pub(crate) fn review_drafts(
    app: &App,
    p: &Pal,
    drafts: &host::Notes,
    path: &str,
    side: Side,
    line: u32,
    controls: &dyn ReviewControls,
) -> Vec<El> {
    let spot = Spot {
        server: drafts.server.clone(),
        session: drafts.session.clone(),
        surface: drafts.surface,
        path: path.into(),
    };
    view::annotations_custom(app, p, &spot, side, line, &|c| {
        let menu = chrome::button(p, format!("review-menu-{}", c.id),
            opencode_i18n::t!("common.moreOptions"), &icons::OUTLINE_DOTS);
        let discuss = controls.bind(attach_label(p, &c.id), &c.id, "attach");
        let menu = controls.bind(menu, &c.id, "menu");
        let bubble = match controls.control(&c.id) {
            Some(post) => post.card(p, &c.id, controls, None, discuss, menu),
            None => chrome::local(p, format!("line-comment-{}", c.id), chrome::tools().child(discuss).child(menu)),
        };
        let bubble = bubble.role("button").label(format!("{} · {}", chrome::you(), c.comment))
            .child(chrome::body(p, c.comment.clone()));
        let bubble = controls.local_card(app, p, path, &c.id, bubble, true);
        // annotations_with binds EditOpened on its shell. Intercept the same
        // gesture while a confirmation is open so it cannot survive the editor.
        if let Some(cancel) = controls.interrupt() {
            let spot = spot.clone();
            let edit = machine::Event::EditOpened { id: c.id.clone(), range: c.selection, text: c.comment.clone() };
            rune::col().w_full().child(bubble.on_press(move |app: &mut App, tx: &mut Tx| {
                cancel(app, tx);
                app.line_comment(&spot, edit.clone(), tx);
            }))
        } else {
            bubble
        }
    })
}

pub(crate) fn review_card(
    app: &App,
    p: &Pal,
    sid: &str,
    path: &str,
    id: &str,
    range: Option<Range>,
    open: &dyn ReviewControls,
) -> Option<El> {
    let c = app.line_comments().reviews.get(id)?;
    if c.author != review::Author::User
        || (open.control(id).is_none() && app.narrow() && !app.review().sessions.get(sid)?.git.continuous())
    {
        return None;
    }
    let spot = Spot {
        server: app.comment_server_for_session(sid),
        session: sid.into(),
        surface: Surface::Review,
        path: path.into(),
    };
    card(app, p, spot, id, range, Some(open))
}

pub(crate) fn attach_button(p: &Pal, id: &str) -> El {
    let id = id.to_owned();
    attach_label(p, &id)
        .on_press(move |app: &mut App, tx: &mut Tx| local::attach_existing(app, &id, tx))
}

pub(crate) fn attach_label(p: &Pal, id: &str) -> El {
    let title = opencode_i18n::t!("rune.review.attachToChat");
    chrome::button(p, format!("attach-review-thread-{id}"), title, &opencode_ui::ask_ai::STARS)
}

fn card(
    app: &App,
    p: &Pal,
    spot: Spot,
    id: &str,
    range: Option<Range>,
    open: Option<&dyn ReviewControls>,
) -> Option<El> {
    let c = local::owned(app, &spot.session, id)?;
    if c.resolution != review::Resolution::Open {
        return None;
    }
    if let Some(editor) = view::saved_editor(app, p, &spot, id) {
        return Some(editor);
    }
    let sid = spot.session.clone();
    let resolve = label("comments.resolve", "Resolve");
    let resolve_id = id.to_owned();
    let cancel = open.and_then(Controls::interrupt);
    let button = chrome::button(p, format!("resolve-review-thread-{id}"), resolve, &icons::XMARK_SMALL)
        .on_press(move |app: &mut App, tx: &mut Tx| {
            if let Some(cancel) = &cancel { cancel(app, tx); }
            if local::owned(app, &sid, &resolve_id).is_some() {
                review::close(app, &resolve_id, review::Close::Resolve);
                tx.instant();
            }
        });
    let menu = open.map(|controls| {
        let title = label("comments.actions", "Comment actions");
        let trigger = chrome::button(p, format!("review-menu-{id}"), title, &icons::OUTLINE_DOTS);
        controls.bind(trigger, id, "menu")
    });
    let discuss = match open {
        Some(controls) if controls.interrupt().is_some() => controls.bind(attach_label(p, id), id, "attach"),
        _ => attach_button(p, id),
    };
    if let review::Author::Agent {
        label: author,
        severity,
    } = &c.author
    {
        let level = match severity {
            review::Severity::Critical => "critical",
            review::Severity::Warning => "warning",
            review::Severity::Info => "info",
        };
        let location = range.is_none().then(|| {
            text(original(&c.placement)).font(UI_SMALL).color(p.muted).wrap_anywhere()
        });
        let tools = chrome::tools().child(button).child(discuss).children(menu);
        return Some(chrome::finding(p, id, author, Some(level), location, c.body.clone(), tools));
    }
    let mut bubble = match (open, open.and_then(|o| o.control(id)), menu) {
        (Some(controls), Some(post), Some(menu)) => post.card(p, id, controls, Some(button), discuss, menu),
        (_, _, menu) => chrome::local(p, format!("line-comment-{id}"),
            chrome::tools().child(button).child(discuss).children(menu)),
    };
    if range.is_none() {
        let source = original(&c.placement);
        if !source.is_empty() {
            let location = text(source).font(view::V2_TEXT).color(p.muted).wrap_anywhere();
            bubble = bubble.child(match open {
                Some(open) => open.bind(
                    location.key(format!("review-source-{id}")).role("button").focusable(true).hover(p.hover),
                    id, "source",
                ),
                None => location,
            });
        }
    }
    let body = chrome::body(p, c.body.clone());
    bubble = bubble.child(match open {
        Some(controls) if range.is_none() && controls.control(id).is_some() => controls.bind(
            body.key(format!("review-edit-{id}")).role("button").focusable(true).label(label("comments.edit", "Edit")),
            id, "edit"),
        _ => body,
    });
    if let Some(controls) = open {
        bubble = controls.local_card(app, p, &spot.path, id, bubble, range.is_some());
    }
    if let Some(range) = range {
        let cancel = open.and_then(Controls::interrupt);
        let id = id.to_owned();
        bubble = bubble.role("button").label(format!("{} · {}", chrome::you(), c.body)).on_press(move |app: &mut App, tx: &mut Tx| {
            if let Some(cancel) = &cancel { cancel(app, tx); }
            let Some(c) = local::owned(app, &spot.session, &id) else {
                return;
            };
            if c.resolution != review::Resolution::Open {
                return;
            }
            let event = machine::Event::EditOpened {
                id: id.clone(),
                range,
                text: c.body.clone(),
            };
            app.line_comment(&spot, event, tx);
        });
    }
    Some(bubble)
}

impl Notes {
    fn rows(&self, app: &App, p: &Pal, path: &str, line: Option<u32>) -> Vec<El> {
        self.file
            .rows()
            .iter()
            .filter(|row| row.range.map(Range::anchor_line) == line)
            .filter_map(|row| {
                card(
                    app,
                    p,
                    Spot {
                        server: app.comment_server_for_session(&self.sid),
                        session: self.sid.clone(),
                        surface: Surface::Files,
                        path: path.into(),
                    },
                    &row.id,
                    row.range,
                    None,
                )
            })
            .collect()
    }
}

impl LineNotes<App> for Notes {
    fn file_annotations(&self, app: &App, p: &Pal, path: &str) -> Vec<El> {
        self.rows(app, p, path, None)
    }
    fn version(&self, app: &App, path: &str) -> u64 {
        self.drafts.version(app, path) ^ self.file.key ^ u64::from(self.file.rows.get().is_some())
    }
    fn commented(&self, app: &App, path: &str, side: Side, line: u32) -> bool {
        self.drafts.commented(app, path, side, line)
            || self
                .file
                .rows()
                .iter()
                .any(|r| r.range.is_some_and(|r| r.contains(line, None)))
    }
    fn annotations(&self, app: &App, p: &Pal, path: &str, side: Side, line: u32) -> Vec<El> {
        let mut rows = self.rows(app, p, path, Some(line));
        rows.extend(self.drafts.annotations(app, p, path, side, line));
        rows
    }
    fn pose_quiet(&self, app: &App, path: &str) -> bool {
        self.file.rows.get().is_some_and(|rows| rows.is_empty())
            && self.drafts.pose_quiet(app, path)
    }
    fn text_selection(
        &self,
        app: &mut App,
        viewer: &str,
        dragging: bool,
        selected: Option<(&str, Range, bool)>,
        tx: &mut Tx,
    ) {
        self.drafts
            .text_selection(app, viewer, dragging, selected, tx)
    }
    fn selection_changed(
        &self, app: &mut App, viewer: &str, change: &rune::SelectionChange,
        selected: Option<(&str, Range, bool)>, tx: &mut Tx,
    ) {
        self.drafts.selection_changed(app, viewer, change, selected, tx)
    }
    fn handoff(&self, app: &mut App, path: &str, h: Handoff, tx: &mut Tx) {
        self.drafts.handoff(app, path, h, tx)
    }
    fn comment_line(&self, app: &mut App, path: &str, side: Option<Side>, line: u32, tx: &mut Tx) {
        self.drafts.comment_line(app, path, side, line, tx)
    }
}
