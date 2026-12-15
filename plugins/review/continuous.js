// Continuous keeps Desktop's source, layout and line-comment controls in the Review panel
// (packages/gui-plugins/src/review/panel.tsx). Only the body becomes one native document.
const ui = require("@opencode/ui");

// Keep the stored session keys compatible with the original Review panel.
function state(env, sid) {
    if (env.request) return {kind: "single"};
    const saved = env.reading.Get(sid);
    if (saved.mode !== "continuous") return {kind: "single"};
    return {kind: saved.comments ? "comments" : "continuous"};
}

function step(current, event) {
    switch (event) {
        case "single": return {mode: "single"};
        case "continuous": return {mode: "continuous"};
        case "toggle":
            if (current.kind === "single") return null;
            return {comments: current.kind !== "comments"};
        case "reveal": return current.kind === "comments" ? {comments: false} : null;
        case "expand":
        case "collapse":
            return current.kind === "comments" ? {commentsExpand: event} : {continuousExpand: event};
        default: return null;
    }
}

function update(env, sid, event) {
    const patch = step(state(env, sid), event);
    if (patch) env.reading.Set(sid, {...env.reading.Get(sid), ...patch});
}

function enabled(env, sid) { return state(env, sid).kind !== "single"; }
function filtered(env, sid) { return state(env, sid).kind === "comments"; }

function expandMode(env, sid) {
    if (!enabled(env, sid)) return env.expand.Get().expandMode;
    const saved = env.reading.Get(sid);
    return (saved.comments ? saved.commentsExpand : saved.continuousExpand) || "collapse";
}

function setExpand(env, sid, mode) {
    if (!enabled(env, sid)) env.expand.Set({expandMode: mode});
    else update(env, sid, mode);
}

function control(env, sid) {
    const active = enabled(env, sid);
    const mode = ui.segmented({
        key: "review-reading-mode",
        value: active ? "continuous" : "single",
        items: [
            { id: "single", key: "review-single-file", icon: "review-single-file", label: env.I18n.T("singleFile") },
            { id: "continuous", key: "review-continuous", icon: "review-continuous", label: env.I18n.T("continuous") },
        ],
        onChange: e => update(env, sid, e.value),
    });
    const label = env.I18n.T("comments.show");
    const comments = ui.iconButton({
        key: "review-show-comments", icon: "comment", label, help: label,
        variant: "ghost-muted", size: "small", pressed: filtered(env, sid), disabled: !active,
        onPress: () => update(env, sid, "toggle"),
    });
    return ui.row({align: "center", gap: 4}, [comments, mode]);
}

function paths(env, threads, changed = []) {
    const paths=new Set(env.comments.List().map(c=>c.file));
    for (const c of threads?.records || []) {
        if (c.resolution==="open" && c.placement.path) paths.add(c.projected?.path || c.placement.path);
    }
    for (const path of changed) paths.add(path);
    return require("./kinds").sorted([...paths]);
}

function document(env, sid, doc, threads, order) {
    const ranges = [], annotations = [];
    for (const c of threads?.records || []) {
        if (c.resolution !== "open" || !c.placement.path) continue;
        const window = c.context?.status === "ready" ? c.context : null;
        const inline = window || c.projected;
        const path = inline?.path || c.placement.path;
        const bounds = inline ? {side:inline.side, startLine:inline.startLine, endLine:inline.endLine} : {};
        ranges.push({path, pending:c.context?.status === "loading", ...bounds, ...(window ? {firstLine:window.firstLine,totalLines:window.totalLines,text:window.text} : {})});
        let body = c.body;
        if (!inline && c.placement.kind === "line") {
            body = [c.placement.path + ":" + c.placement.startLine, c.context?.reason, c.placement.excerpt, body].filter(Boolean).join("\n");
        }
        annotations.push({id:c.id,path,side:"new",startLine:0,endLine:0,...bounds,
            heading:c.author.label || env.I18n.T("comments.group"),body,severity:c.author.severity});
    }
    for (const c of env.comments.List()) {
        ranges.push({path:c.file,side:c.side || "new",startLine:c.startLine,endLine:c.stopLine,draft:true});
    }
    const commentsOnly=filtered(env,sid);
    const view=ui.diffView({diff:doc,continuous:true,attachHunkLabel:env.I18n.T("finding.attach"),commentsOnly,reviewOrder:order,reviewRanges:ranges,annotations,
        onAnnotation:threads?.onAnnotation || (e => env.comments.SetFocused(e.value)),mode:env.style.Get().diffStyle,
        expand:expandMode(env,sid)==="expand",grow:1});
    if (commentsOnly && ranges.length===0) {
        return ui.col({w:"full",grow:1,minH:0},[
            ui.text(env.I18n.T("comments.noFileComments"),{px:16,pt:12,color:"text-muted"}),view,
        ]);
    }
    return view;
}

// The tree, arrow keys and virtual viewport must walk the same set of files.
function model(env, sid, doc, changed) {
    const all = enabled(env, sid);
    const threads = env.request ? null : env.threads.model(sid, doc, changed, all);
    const allowed = filtered(env, sid) ? paths(env, threads) : null;
    let order = changed;
    if (all) order = allowed || paths(env, threads, changed);
    else if (threads?.extras.length) order = require("./kinds").sorted(changed.concat(threads.extras));
    const active = all || !threads ? doc.Active() : threads.active;
    return { all, threads, allowed, order, active };
}

function discussion(env, threads, active) {
    const rows = [];
    if (threads.general.length) {
        const label = env.I18n.T("comments.group");
        rows.push(active ? ui.row({ w: "full", align: "center", px: 8 }, [
            ui.button({ text: label + " (" + threads.general.length + ")", size: "small",
                variant: "ghost", onPress: threads.selectGeneral }),
        ]) : ui.text(label, { px: 8, size: 13, weight: "medium" }));
    }
    if (threads.ordered.length) rows.push(ui.col({
        w: "full", maxH: threads.canDiff ? 190 : undefined, minH: 0, grow: threads.canDiff ? 0 : 1, scrollY: true,
    }, threads.ordered.map(threads.note)));
    return rows;
}

function unplaced(threads) {
    if (!threads) return [];
    const loose = threads.records.filter(c => !c.projected || c.resolution === "resolved");
    if (!loose.length) return [];
    if (threads.picked && loose.includes(threads.picked)) {
        loose.splice(loose.indexOf(threads.picked), 1);
        loose.unshift(threads.picked);
    }
    return [ui.col({ key: "review-loose-" + (threads.picked?.id || ""), w: "full", maxH: 200, scrollY: true },
        loose.map(threads.note))];
}

module.exports = { update, enabled, filtered, paths, expandMode, setExpand, control, document, model, discussion, unplaced };
