// Continuous keeps Desktop's source, layout and line-comment controls in the Review panel
// (packages/desktop/plugins/review/panel.js). Only the body becomes one native document.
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
        case "single": return {mode: "single", comments: false};
        case "continuous": return {mode: "continuous", comments: false};
        case "comments": return {mode: "continuous", comments: true};
        case "toggle": return {mode: "continuous", comments: current.kind !== "comments"};
        case "reveal": return current.kind === "comments" ? {comments: false} : null;
        case "expand":
        case "collapse":
            return current.kind === "comments" ? {commentsExpand: event} : {continuousExpand: event};
        default: return null;
    }
}

function update(env, sid, event) {
    const patch = step(state(env, sid), event);
    if (patch && patch.comments === false) env.threads.reset();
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

function control(env, sid, count) {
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
    const help = env.I18n.T("comments.show");
    const pressed = filtered(env, sid);
    const content = [ui.icon("comment", {size: 16, color: pressed ? "icon-base" : "icon-weak"})];
    if (count > 0) content.push(ui.text(String(count), {
        size: 12, lineHeight: 16, tabular: true, color: pressed ? "text-chrome" : "text-muted",
    }));
    const comments = ui.row({
        key: "review-show-comments", role: "button", focusable: true, help,
        label: count > 0 ? `${help} (${count})` : help,
        h: 24, px: count > 0 ? 6 : 4, gap: 4, align: "center", radius: 6,
        fill: pressed ? "surface-press" : undefined,
        hover: "surface-hover", press: "surface-press", hoverTransition: "instant",
        onPress: () => update(env, sid, "toggle"),
    }, content);
    return ui.row({align: "center", gap: 8}, [comments, mode]);
}

function document(env, sid, doc, threads, order, file) {
    // Avoid marshalling a comparison over native/diff/continuous.rs's limits.
    // The tree and arrows still use the full order from model().
    const scoped = file && (order.length > 8192 || threads.byId.size - threads.general.length > 4096);
    if (scoped) order = [file];
    const comments = order.flatMap(path => threads?.groups.get(path) || []);
    const commentsOnly = filtered(env, sid);
    const ranges = [], annotations = [], seen = new Set();
    let remaining = 8 * 1024 * 1024;
    // UTF-8 needs at most three bytes per UTF-16 code unit. Keep all cards even
    // if their optional source windows exceed native/diff/continuous.rs's budget.
    function addRange(range) {
        const key = JSON.stringify([range.path, range.side, range.startLine, range.endLine, range.draft]);
        if (seen.has(key) || ranges.length >= 4096 || range.path.length * 3 > remaining) return;
        seen.add(key);
        remaining -= range.path.length * 3;
        if (range.text) {
            const bytes = range.text.length * 3;
            if (bytes <= remaining) remaining -= bytes;
            else delete range.text;
        }
        ranges.push(range);
    }
    for (const c of comments) {
        if (c.file) {
            addRange({path:c.file,side:c.side || "new",startLine:c.startLine,endLine:c.stopLine,draft:true});
            continue;
        }
        if (!c.placement.path) continue;
        const window = c.context?.status === "ready" ? c.context : null;
        const inline = window || c.projected;
        const path = inline?.path || c.displayPath || c.placement.path;
        const bounds = inline ? {side:inline.side, startLine:inline.startLine, endLine:inline.endLine} : {};
        addRange({path, pending:c.context?.status === "loading", ...bounds, ...(window ? {firstLine:window.firstLine,totalLines:window.totalLines,text:window.text} : {})});
        let body = threads.body(c);
        if (!inline && c.placement.kind === "line") {
            const p = c.placement;
            const location = p.path + ":" + p.startLine + (p.endLine === p.startLine ? "" : "–" + p.endLine)
                + " · " + env.I18n.T("comments." + p.side);
            body = [location, c.context?.reason, p.excerpt, body].filter(Boolean).join("\n");
        }
        const annotation = {id:c.id,path,side:"new",startLine:0,endLine:0,...bounds,
            heading:threads.heading(c),body,severity:c.author.severity};
        // Show the selected card first on a shared row without changing arrow order.
        if (commentsOnly && c === threads.picked) {
            annotation.focused = true;
            annotations.unshift(annotation);
        } else annotations.push(annotation);
    }
    const view=ui.diffView({diff:doc,file,continuous:true,attachHunkLabel:env.I18n.T("finding.attach"),commentsOnly,reviewOrder:order,reviewRanges:ranges,annotations,
        focusedDraft:commentsOnly && threads?.picked?.file ? threads.picked.id : undefined,
        onAnnotation:threads?.onAnnotation || (e => env.comments.SetFocused(e.value)),mode:env.style.Get().diffStyle,
        expand:expandMode(env,sid)==="expand",grow:1});
    if (commentsOnly && !order.length) {
        // Keep the native document in sync when the last file leaves the filter.
        const body = threads?.general.length ? discussion(env, threads) :
            ui.text(env.I18n.T("comments.empty"), {px: 16, pt: 12, color: "text-muted"});
        return ui.col({w: "full", grow: 1, minH: 0}, [body, ui.col({h: 0, clip: true}, [view])]);
    }
    if (commentsOnly && threads?.general.length)
        return ui.col({w: "full", grow: 1, minH: 0}, [discussion(env, threads, order.length), view]);
    return view;
}

// As in packages/gui-plugins/src/review/panel.tsx, a focused comment takes
// precedence over the active file. In comments mode each card is a destination.
function navigation(env, sid, doc, order, active, threads) {
    if (!filtered(env, sid)) return null;
    const ids = (threads?.general || []).map(c => c.id);
    let first = 0;
    for (const path of order) {
        const group = threads.groups.get(path);
        if (path === active) first = ids.length;
        for (const c of group) ids.push(c.id);
    }
    const index = threads?.picked ? ids.indexOf(threads.picked.id) : first;
    const length = ids.length;
    return {
        index, length,
        previous: length ? ids[(index + length - 1) % length] : null,
        next: length ? ids[(index + 1) % length] : null,
        focus: id => env.threads.focusThread(sid, id, doc),
    };
}

// The tree and virtual viewport must walk the same set of files.
function model(env, sid, doc, changed) {
    const all = enabled(env, sid);
    const threads = env.request ? null : env.threads.model(sid, doc, changed, true);
    const only = filtered(env, sid);
    const allowed = only ? require("./kinds").sorted(threads ? [...threads.groups.keys()] : []) :
        threads?.extras.length ? require("./kinds").sorted(changed.concat(threads.extras)) : null;
    const order = allowed || changed;
    const current = all || !threads ? doc.Active() : threads.active;
    const active = allowed && !allowed.includes(current) ? order[0] : current;
    const single = !all && active && threads?.groups.size > 0;
    return { all, threads, allowed, order, active, single, count: threads?.byId.size || 0 };
}

function discussion(env, threads, files) {
    const picked = threads.general.includes(threads.picked) ? threads.picked : null;
    const rows = picked ? [picked, ...threads.general.filter(c => c !== picked)] : threads.general;
    return ui.col({
        key: "review-general-" + (picked?.id || ""), w: "full", minH: 0, scrollY: true,
        maxH: files ? 190 : undefined, grow: files ? undefined : 1,
    }, [
        ui.text(env.I18n.T("comments.group"), {px: 8, size: 13, weight: "medium"}),
        ...rows.map(threads.note),
    ]);
}

module.exports = { update, enabled, filtered, expandMode, setExpand, control, document, model, navigation, discussion };
