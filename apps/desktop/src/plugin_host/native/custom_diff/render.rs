//! Renders a custom diff document inside `ui.diffView`.

use rune::{El, Tx, col};
use rune_kit::diff::{DiffMode, Side, LineRef};
use rune_psychoscript::NodeArgs;

use super::super::p;
use super::super::super::cx::{self, Dep};
use super::{AppliedProps, CUSTOM_DIFFS, flush_pending_impl, request};
use crate::App;
use crate::code_view::{DiffViewer, ExpandMode};

pub fn view(app: &App, a: &mut NodeArgs, id: u64, plugin: Option<&str>) -> Result<El, String> {
    let Some(plugin) = plugin else {
        return Err("ui.diffView: custom diff requires an owning plugin render context".into());
    };
    cx::read(Dep::CustomDiff(id));
    let pal = p(a);
    let mode_prop = a.string("mode").map(|m| if m == "unified" { DiffMode::Unified } else { DiffMode::Split });
    let expand_prop = a.get("expand").is_some().then(|| if a.flag("expand") { ExpandMode::Expand } else { ExpandMode::Collapse });
    let file_prop = a.string("file").map(str::to_owned).or_else(|| request::path(a));
    let reveal = a.number("revealLine").filter(|line| *line >= 1.0).map(|line| {
        let side = if a.string("revealSide") == Some("old") { Side::Old } else { Side::New };
        (LineRef::new(side, line as u32), a.number("revealToken").unwrap_or_default() as u64)
    });
    if let Some(m) = crate::files::split::ready_module(app) {
        let notes = super::annotations::from_props(app, a, super::annotations::Origin::Custom(id))?;
        let reading = request::reading(app, a, plugin, id, notes.as_ref().map_or(0, |n| n.1))?;
        return (m.custom_diff_view)(app, &pal, crate::files::split::CustomDiffViewArgs {
            id, plugin: plugin.to_owned(), mode: mode_prop, expand: expand_prop, file: file_prop, reveal, notes, reading,
        });
    }
    if crate::files::split::is_failed_custom_diff(app, plugin, id) {
        return Ok(crate::files::split::render_custom_diff_failed(&pal, id));
    }
    if !crate::files::split::is_failed(app) && !crate::files::split::has_pending_custom_diff(app, plugin, id) {
        return Err("ui.diffView: custom diff handle is closed or belongs to another plugin".into());
    }
    crate::files::split::request_load_from_render(app, false);
    let key = format!("custom-diff-split-{id}");
    Ok(crate::files::split::render_lazy(app, &pal, &key, "Diff", false, |_| rune::el()))
}

pub(crate) fn render_impl(app: &App, pal: &crate::palette::Pal, args: crate::files::split::CustomDiffViewArgs) -> Result<El, String> {
    let crate::files::split::CustomDiffViewArgs { id, plugin, mode: mode_prop, expand: expand_prop, file: file_prop, reveal, notes, reading } = args;
    let wanted: AppliedProps = (mode_prop, expand_prop, file_prop.clone(), reveal);

    let store = app.kernel.slots.get(&CUSTOM_DIFFS);
    let owned_in_entries = store.entries.get(&id).filter(|e| e.plugin == plugin);
    let in_pending = owned_in_entries.is_none()
        && store.pending.borrow().iter().any(|e| e.id == id && e.plugin == plugin);
    if owned_in_entries.is_none() && !in_pending {
        return Err("ui.diffView: custom diff handle is closed or belongs to another plugin".into());
    }
    let needs_sync = in_pending || reading.is_some()
        || owned_in_entries.is_some_and(|e| e.applied_props.as_ref() != Some(&wanted));
    if needs_sync {
        let owner = plugin.to_owned();
        app.later(Box::new(move |s: &mut App, tx: &mut Tx| {
            tx.instant();
            flush_pending_impl(s);
            let should_sync = s
                .kernel
                .slots
                .untracked(&CUSTOM_DIFFS)
                .entries
                .get(&id)
                .is_some_and(|e| e.plugin == owner && e.navigation.borrow().suspended().is_none()
                    && (reading.is_some() || e.applied_props.as_ref() != Some(&wanted)));
            if should_sync && let Some(e) = s.kernel.slots.get_mut(&CUSTOM_DIFFS).entries.get_mut(&id) {
                let sr = &mut e.review;
                let mut mutated = false;
                if let Some(mode) = mode_prop
                    && sr.diffs.mode() != mode
                {
                    sr.diffs.set_mode(mode);
                    mutated = true;
                }
                if let Some(expand) = expand_prop
                    && sr.diffs.expand_mode() != expand
                {
                    sr.diffs.set_expand_mode(expand);
                    mutated = true;
                }
                let accepted = request::take_reveal(sr, e.applied_props.as_ref(), &wanted, owner == "review");
                if !request::sync_continuous(sr, reading, &wanted, accepted, tx) {
                    if let Some(path) = file_prop.as_deref()
                        && let Some(idx) = sr.diffs.file_index(path)
                    {
                        if sr.diffs.only() != Some(idx) {
                            sr.diffs.show_only(Some(idx));
                            mutated = true;
                        }
                        if sr.active_path.as_deref() != Some(path) {
                            sr.active_path = Some(path.to_owned());
                            mutated = true;
                        }
                    } else if file_prop.is_none()
                        && e.applied_props.as_ref().is_some_and(|(_, _, prev, _)| prev.is_some())
                    {
                        sr.diffs.show_only(None);
                        mutated = true;
                    }
                    if let Some((at, _)) = reveal
                        && accepted
                        && let Some(file) = sr.diffs.only()
                        && (sr.target_reveal().is_none() || sr.diffs.row_of_line(file, at.side, at.line).is_none())
                    {
                        sr.diffs.state.scroll_to_line(file, at, tx);
                    }
                }
                e.applied_props = Some(wanted);
                if mutated {
                    sr.stamp += 1;
                }
            }
        }));
    }
    let owner_r = plugin.to_owned();
    let owner_w = plugin.to_owned();
    let viewer = DiffViewer::new(
        format!("custom-diff-{id}"),
        move |s: &App| {
            let st = s.kernel.slots.get(&CUSTOM_DIFFS);
            st.entries.get(&id).filter(|e| e.plugin == owner_r).map_or(&st.empty, |e| e.review.display())
        },
        move |s: &mut App| {
            let st = s.kernel.slots.get_mut(&CUSTOM_DIFFS);
            match st.entries.get_mut(&id).filter(|e| e.plugin == owner_w) {
                Some(e) => e.review.display_mut(),
                None => &mut st.empty,
            }
        },
    ).overview(true).source(move |s: &App| {
        let st = s.kernel.slots.get(&CUSTOM_DIFFS);
        st.entries.get(&id).map_or(&st.empty, |e| &e.review.diffs)
    });
    let viewer = match notes {
        Some((notes, _)) => viewer.notes(notes),
        None => viewer,
    };
    let viewer = if plugin == "review" {
        super::super::diff::selection::viewer(viewer, super::super::diff::gaps::Owner::Custom(id))
    } else { viewer }.build(app, pal);
    let viewer = if plugin == "review" {
        // The current viewer can still show the previous file until the
        // deferred props above have accepted the matching reveal token.
        super::super::diff::continuous::mount(viewer, owned_in_entries.map(|e| e.review.as_ref()), super::super::diff::gaps::Owner::Custom(id), !needs_sync)
    } else { viewer };
    Ok(col().w_full().grow(1.0).min_h(0.0).child(viewer))
}
