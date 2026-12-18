//! Detached patch inventories use the same folder ordering and row chrome as session Review.
//! The inventory document outlives individual file previews and owns folder expansion.
use super::{App, Data, El, GrowthSpec, HashMap, NodeArgs, Pal, Rc, ROW_H, Tx, chrome, col, el, filter_review_files, letter, picked, tree_icons};
use super::super::custom_diff::{CUSTOM_DIFFS, flush_pending};
use rune_kit::FileTree;

pub(super) fn view(app: &App, p: &Pal, a: &mut NodeArgs, id: u64, owner: &str, paths: Vec<Data>, query: &str,
    selected: Option<String>, kinds: Rc<HashMap<String, String>>) -> El {
    let paths: Vec<String> = paths.into_iter().filter_map(|p| match p { Data::String(path) => Some(path), _ => None }).collect();
    let mut tree = FileTree::new().compact_folders(false).build(paths.iter().map(|p| (p.as_str(), ())));
    tree.expand_all();
    if let Some(entry) = app.kernel.slots.get(&CUSTOM_DIFFS).entries.get(&id).filter(|e| e.plugin == owner) {
        for dir in &entry.collapsed { tree.set_expanded(dir, false); }
    }
    let flat = if query.is_empty() { None } else { Some(filter_review_files(&paths, query)) };
    let count = flat.as_ref().map_or_else(|| tree.visible_len(), Vec::len);
    let pick = a.press_later("onSelect").map(|press| {
        Rc::new(move |r: El, path: String| press.attach(r, vec![("path", Data::String(path))])) as crate::files::split::TreePickAttach
    });
    let comments = super::string_map(a.data("commentCounts"));
    let pal = *p;
    use std::hash::{Hash, Hasher};
    let mut stamp = std::collections::hash_map::DefaultHasher::new();
    super::super::custom_diff::version_owned(app, owner, id).hash(&mut stamp);
    selected.hash(&mut stamp);
    for path in &paths { comments.get(path).hash(&mut stamp); }
    query.hash(&mut stamp);
    let owner = owner.to_owned();
    let list = col().key(format!("request-tree-{id}")).w_full().px(8.0).pb(8.0).growth(GrowthSpec::default()).role("tree").focus_group()
        .virtual_rows(count, ROW_H, move |_, i| std::borrow::Cow::Owned(format!("request-{id}-{i}")), move |_: &App, i| {
            let (path, name, depth, expanded) = if let Some(paths) = &flat {
                let Some(path) = paths.get(i) else { return el() };
                (path.as_str(), path.as_str(), 0, None)
            } else {
                let Some((node, row)) = tree.row(i) else { return el() };
                (row.id, node.name.as_str(), row.depth, node.dir.then(|| tree.is_expanded(row.id)))
            };
            let row = chrome::tree_row_in(&pal, name, depth, expanded, expanded.is_none().then(|| tree_icons::file(path)),
                selected.as_deref() == Some(path), chrome::PIERRE).position_in_set(i + 1, count);
            if let Some(open) = expanded {
                let owner = owner.clone();
                let path = path.to_owned();
                return row.on_press(move |s: &mut App, tx: &mut Tx| {
                    flush_pending(s);
                    if let Some(e) = s.kernel.slots.get_mut(&CUSTOM_DIFFS).entries.get_mut(&id).filter(|e| e.plugin == owner) {
                        if open { e.collapsed.insert(path.clone()); } else { e.collapsed.remove(&path); }
                        e.review.stamp += 1;
                    }
                    tx.instant();
                });
            }
            picked(row.children(super::discussions::badge(&pal, comments.get(path))).children(kinds.get(path).and_then(|k| letter(&pal, k))), &pick, path)
        }).virtual_rows_version(stamp.finish());
    crate::files::view::tree_scroll::<App>(p, "request-tree", &id.to_string(), list)
}

pub(super) fn allowed(a: &NodeArgs) -> Option<Vec<String>> {
    a.data("allowed").and_then(|data| match data {
        Data::List(paths) => Some(paths.iter().filter_map(|p| p.as_str().map(str::to_owned)).collect()),
        Data::Map(paths) if paths.is_empty() => Some(Vec::new()),
        _ => None,
    })
}
