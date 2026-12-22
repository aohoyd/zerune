//! A filtered review, published comparison or chat turn can list paths outside
//! the mounted diff. Build the tree from its inventory, never from preview rows.
use std::hash::{DefaultHasher, Hash, Hasher};
use rune_kit::TreeModel;
use super::super::custom_diff::{CUSTOM_DIFFS, flush_pending};
use super::*;
use crate::files::split::{FileTreeArgs, TreePickAttach};
use crate::review::SessionReview;

enum Owner {
    Session(String),
    Custom { plugin: String, id: u64 },
}

impl Owner {
    fn review<'a>(&self, app: &'a App) -> Option<&'a SessionReview> {
        match self {
            Self::Session(sid) => session_review(app, sid),
            Self::Custom { plugin, id } => app.kernel.slots.get(&CUSTOM_DIFFS).entries.get(id)
                .filter(|e| e.plugin == *plugin).map(|e| e.review.as_ref()),
        }
    }

    fn update(&self, app: &mut App, update: impl FnOnce(&mut SessionReview)) {
        match self {
            Self::Session(sid) => with_review_mut(app, sid, update),
            Self::Custom { plugin, id } => {
                flush_pending(app);
                if let Some(e) = app.kernel.slots.get_mut(&CUSTOM_DIFFS).entries.get_mut(id).filter(|e| e.plugin == *plugin) {
                    update(&mut e.review);
                }
            }
        }
    }

    fn expand(&self, app: &mut App, scope: u64, path: &str, open: bool, tx: &mut Tx) {
        self.update(app, |sr| {
            sr.git.set_sidebar_dir(scope, path, open);
            sr.stamp += 1;
        });
        tx.instant();
    }

    fn highlight(&self, app: &mut App, path: Option<String>) {
        self.update(app, |sr| {
            sr.highlighted_filter_path = path;
            sr.stamp += 1;
        });
    }
}

struct Entry {
    name: Box<str>,
    dir: bool,
}

// Rune FileTree drops a file when a sibling directory has the same name.
// Keep file IDs intact and retain the trailing slash on directory IDs.
fn inventory_tree(paths: &[String]) -> TreeModel<Entry> {
    let mut sole_folder = HashMap::new();
    for path in paths {
        let mut child = None;
        for (end, _) in path.rmatch_indices('/') {
            let dir = &path[..=end];
            let only = sole_folder.entry(dir).or_insert(child);
            if *only != child { *only = None; }
            child = Some(dir);
        }
    }
    let mut tree = TreeModel::new();
    for path in paths {
        let mut parent = None;
        let mut start = 0;
        for (end, _) in path.match_indices('/') {
            let dir = &path[..=end];
            // Merge single-folder chains into the next visible label.
            if sole_folder[dir].is_some() { continue; }
            if !tree.contains(dir) {
                tree.insert_branch(parent, dir, Entry { name: path[start..end].into(), dir: true });
            }
            parent = Some(dir);
            start = end + 1;
        }
        tree.insert(parent, path, Entry { name: path[start..].into(), dir: false });
    }
    tree.sort_by(|a, b| b.dir.cmp(&a.dir).then_with(|| rune::text::compare_names(&a.name, &b.name)));
    tree
}

struct Projection {
    tree: TreeModel<Entry>,
    scope: u64,
    stamp: DefaultHasher,
}

impl Projection {
    fn new(sr: Option<&SessionReview>, paths: &[String], version: Option<u64>, query: &str) -> Self {
        let mut stamp = DefaultHasher::new();
        match version {
            Some(version) => version.hash(&mut stamp),
            None => paths.hash(&mut stamp),
        }
        query.hash(&mut stamp);
        let scope = stamp.finish();
        let mut tree = inventory_tree(paths);
        tree.expand_all();
        if let Some(sr) = sr {
            let closed = sr.git.closed_sidebar_dirs(scope);
            for path in closed { tree.set_expanded(path, false); }
            closed.hash(&mut stamp);
        }
        Self { tree, scope, stamp }
    }

    fn files(&self) -> impl Iterator<Item = &str> {
        (0..self.tree.visible_len()).filter_map(|i| {
            let (node, row) = self.tree.row(i)?;
            (!node.dir).then_some(row.id)
        })
    }

    fn highlight(&self, current: Option<&str>, key: rune::Key) -> Option<String> {
        let index = current.and_then(|p| self.files().position(|file| file == p)).unwrap_or(0);
        let mut files = self.files();
        let path = files.nth(if key == rune::Key::Up { index.saturating_sub(1) } else { index })?;
        Some(if key == rune::Key::Down { files.next().unwrap_or(path) } else { path }.to_owned())
    }
}

// The filter and tree share their owner and path restriction. Re-read folds at
// key time because the panel can memoize the field independently of the tree.
pub(crate) struct ReviewFilter {
    owner: Owner,
    allowed: Option<Vec<String>>,
}

impl ReviewFilter {
    pub(crate) fn from_field(a: &NodeArgs, plugin: &str) -> Option<Rc<Self>> {
        if plugin != "review" || cx::rendering().as_deref() != Some(plugin) { return None; }
        let tree = a.data("reviewTree")?;
        let owner = match tree.get("kind").as_str()? {
            "diff" => Owner::Session(tree.get("sessionId").as_str()?.to_owned()),
            "custom-diff" => {
                let id = tree.get("customDiffId").as_i64().or_else(|| tree.get("customDiffId").as_f64().map(|f| f as i64))?;
                Owner::Custom { plugin: plugin.to_owned(), id: u64::try_from(id).ok()? }
            }
            _ => return None,
        };
        Some(Rc::new(Self { owner, allowed: allowed(a) }))
    }

    pub(crate) fn target(&self, app: &App, query: &str, key: rune::Key) -> Option<String> {
        if query.is_empty() { return None; }
        let sr = self.owner.review(app)?;
        let (paths, version) = filtered_paths(Some(sr), self.allowed.as_deref(), query);
        Projection::new(Some(sr), &paths, version, query).highlight(sr.highlighted_filter_path.as_deref(), key)
    }

    pub(crate) fn highlight(&self, app: &mut App, path: Option<String>, tx: &mut Tx) {
        if let Some(path) = &path { tx.scroll_into_view(format!("rf:{path}")); }
        self.owner.highlight(app, path);
    }
}

struct Inventory {
    owner: Owner,
    kinds: Rc<HashMap<String, String>>,
    comments: HashMap<String, String>,
    selected: Option<String>,
    highlighted: Option<String>,
    pick: Option<TreePickAttach>,
}

pub(super) fn view(app: &App, p: &Pal, a: &mut NodeArgs, id: u64, owner: &str, paths: Vec<String>, query: &str,
    selected: Option<String>, kinds: Rc<HashMap<String, String>>) -> El {
    let pick = a.press_later("onSelect").map(|press| {
        Rc::new(move |r: El, path: String| press.attach(r, vec![("path", Data::String(path))])) as TreePickAttach
    });
    let paths = if query.is_empty() { paths } else { filter_review_files(paths, query) };
    Inventory {
        owner: Owner::Custom { plugin: owner.to_owned(), id },
        kinds, comments: string_map(a.data("commentCounts")), selected, highlighted: None, pick,
    }.render(app, p, &paths, None, query)
}

fn filtered_paths(sr: Option<&SessionReview>, allowed: Option<&[String]>, query: &str) -> (Rc<[String]>, Option<u64>) {
    if let Some(paths) = allowed {
        return (filter_review_files(paths, query).into(), None);
    }
    let Some(sr) = sr else { return Default::default() };
    let (paths, version) = sr.filtered_paths_cached(query);
    (paths, Some(version))
}

pub(super) fn session(app: &App, p: &Pal, args: FileTreeArgs) -> El {
    let sr = session_review(app, &args.sid);
    let (paths, version) = match args.allowed {
        Some(paths) if args.filter.is_empty() => (paths.into(), None),
        allowed => filtered_paths(sr, allowed.as_deref(), &args.filter),
    };
    Inventory {
        owner: Owner::Session(args.sid),
        kinds: args.kinds, comments: args.comments, selected: args.selected, highlighted: args.highlighted, pick: args.pick,
    }.render(app, p, &paths, version, &args.filter)
}

impl Inventory {
    fn render(mut self, app: &App, p: &Pal, paths: &[String], version: Option<u64>, query: &str) -> El {
        if paths.is_empty() {
            return col().key("review-filter-empty").w_full().grow(1.).px(10.).pt(8.)
                .child(text(opencode_i18n::t!("rune.files.noMatches")).font(UI_SMALL).color(p.muted));
        }
        let sr = self.owner.review(app);
        let projection = Projection::new(sr, paths, version, query);
        let filtered = !query.is_empty();
        if filtered {
            let current = self.highlighted.as_deref().or_else(|| sr?.highlighted_filter_path.as_deref());
            self.highlighted = projection.highlight(current, rune::Key::Enter);
        }
        let Projection { tree, scope, mut stamp } = projection;
        self.selected.hash(&mut stamp);
        self.highlighted.hash(&mut stamp);
        for path in paths {
            self.comments.get(path).hash(&mut stamp);
            self.kinds.get(path).hash(&mut stamp);
        }
        let (key, sid) = match &self.owner {
            Owner::Session(sid) => ("review-filter-scroll", sid.clone()),
            Owner::Custom { id, .. } => ("request-tree", id.to_string()),
        };
        let pal = *p;
        let count = tree.visible_len();
        let tree = Rc::new(tree);
        let keys = tree.clone();
        let owner = Rc::new(self.owner);
        let list = col().key("review-inventory").w_full().px(8.).pb(8.)
            .growth(GrowthSpec::default()).role("tree").focus_group()
            .label_static(opencode_i18n::t!("settings.timeline.row.turnDiffs.title"))
            .on_key({
                let tree = tree.clone();
                let owner = owner.clone();
                let sid = sid.clone();
                move |s: &mut App, ev: &rune::KeyEvent, tx: &mut Tx| {
                    if ev.mods == rune::Mods::default() && matches!(ev.key, rune::Key::PageUp | rune::Key::PageDown) {
                        crate::files::view::page_tree(tx, key, &sid, if ev.key == rune::Key::PageDown { 1 } else { -1 });
                        return true;
                    }
                    navigate(s, &owner, scope, &tree, ev, tx)
                }
            })
            .virtual_rows_key_with(count, ROW_H,
                move |_: &App, i, emit| {
                    if let Some(path) = keys.visible_id(i) {
                        opencode_ui::virtual_key::emit_prefixed_key("rf:", path, emit);
                    }
                },
                move |_: &App, i| {
                    let Some((node, tr)) = tree.row(i) else { return el().h(ROW_H) };
                    let path = tr.id.strip_suffix('/').unwrap_or(tr.id);
                    let row = if node.dir {
                        let open = tree.is_expanded(tr.id);
                        let owner = owner.clone();
                        let dir = tr.id.to_owned();
                        discussions::folder(&pal, &node.name, path, tr.depth, open, false)
                            .on_press(move |s: &mut App, tx: &mut Tx| owner.expand(s, scope, &dir, !open, tx))
                    } else {
                        let on = self.highlighted.as_deref().or(self.selected.as_deref()) == Some(path);
                        let row = discussions::file(&pal, &node.name, path, tr.depth, on, self.comments.get(path), self.kinds.get(path));
                        let row = picked(row, &self.pick, path);
                        if filtered && self.pick.is_some() {
                            let owner = owner.clone();
                            let file = path.to_owned();
                            row.chain_on_press(move |s: &mut App, tx: &mut Tx| {
                                owner.highlight(s, Some(file.clone()));
                                tx.instant();
                            })
                        } else { row }
                    }.position_in_set(i + 1, count);
                    match owner.as_ref() {
                        Owner::Session(_) => crate::open_in::context(row, path.to_owned()),
                        Owner::Custom { .. } => row,
                    }
                }).virtual_rows_version(stamp.finish());
        crate::files::view::review_scroll::<App>(p, key, &sid, list)
    }
}

fn navigate(app: &mut App, owner: &Owner, scope: u64, tree: &TreeModel<Entry>, ev: &rune::KeyEvent, tx: &mut Tx) -> bool {
    if ev.mods != rune::Mods::default() { return false; }
    let Some(path) = tx.focused().and_then(|k| k.strip_prefix("rf:")) else { return false };
    let Some(node) = tree.get(path) else { return false };
    let open = node.dir && tree.is_expanded(path);
    match ev.key {
        rune::Key::Right if node.dir && !open => owner.expand(app, scope, &path.to_owned(), true, tx),
        rune::Key::Left if open => owner.expand(app, scope, &path.to_owned(), false, tx),
        rune::Key::Right if open => {
            let Some(child) = tree.children(Some(path)).next() else { return false };
            tx.focus(format!("rf:{child}"), true);
        }
        rune::Key::Left => {
            let Some(parent) = tree.parent(path) else { return false };
            tx.focus(format!("rf:{parent}"), true);
        }
        _ => return false,
    }
    true
}

pub(super) fn allowed(a: &NodeArgs) -> Option<Vec<String>> {
    a.data("allowed").and_then(|data| match data {
        Data::List(paths) => Some(paths.into_iter().filter_map(|p| match p { Data::String(path) => Some(path), _ => None }).collect()),
        Data::Map(paths) if paths.is_empty() => Some(Vec::new()),
        _ => None,
    })
}
