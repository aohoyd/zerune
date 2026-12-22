// The native review projection can mount an empty file for header annotations.
// Git paths are canonical, so "./" keeps this section distinct from a real file
// named "General comments". Never persist it or hand it to Open in.
const ui = require("@opencode/ui");
const generalPath = env => "./" + env.I18n.T("comments.group");
const virtual = path => path?.startsWith("./");

// Only a Git-relative path can supply an extra file in the review tree.
// Keep malformed remote coordinates readable without offering file actions.
function filePath(placement, changed) {
    const {newPath, oldPath} = placement;
    if (changed.has(newPath)) return newPath;
    if (changed.has(oldPath)) return oldPath;
    const path = newPath || oldPath;
    if (typeof path !== "string" || path.length > 4096 || /[\\:\0]/.test(path)) return;
    if (path.split("/").every(part => part && part !== "." && part !== "..")) return path;
}

// Keep the sidebar, the comments filter and the arrows in document order
// (packages/desktop/plugins/review/panel.js), including virtual header rows.
function groupThreads(env, byId, changed) {
    const groups = new Map(), general = [];
    for (const c of byId.values()) {
        const path = c.file || c.projected?.path || c.displayPath || c.placement.path;
        if (!path) {
            general.push(c);
            continue;
        }
        if (!groups.has(path)) groups.set(path, []);
        groups.get(path).push(c);
    }
    const extras = [...groups.keys()].filter(p => !changed.has(p));
    const counts = groups.size ? Object.fromEntries([...groups].map(([path, rows]) => [path, String(rows.length)])) : undefined;
    if (general.length) groups.set(generalPath(env), general);
    // Header cards come first. Native drafts precede annotations on a shared row.
    for (const group of groups.values())
        group.sort((a, b) => (a.displayRow ?? -1) - (b.displayRow ?? -1) || Number(!!b.file) - Number(!!a.file));
    return { groups, general, extras, counts };
}

function sidebar(env, props, threads) {
    const rows = [];
    const count = threads?.general.length;
    if (count) {
        const path = generalPath(env);
        const label = env.I18n.T("comments.group");
        const selected = props.selectedPath === path;
        if (label.toLowerCase().includes(props.filter.trim().toLowerCase())) {
            rows.push(ui.row({
                key: "review-general", role: "button", focusable: true, label, selected,
                h: 28, px: 10, gap: 6, align: "center", radius: 5,
                fill: selected ? "surface-press" : undefined, hover: "surface-hover",
                onPress: () => props.onSelect({path}),
            }, [
                ui.icon("comment", {size: 14, color: "icon-weak"}),
                ui.text(label, {size: 13, grow: 1, shrink: true, minW: 0, fadeOut: true}),
                ui.text(String(count), {size: 12, color: "text-muted", tabular: true}),
            ]));
        }
    }
    if (!count || (props.allowed || threads.paths).length) {
        // The native filter searches mounted paths, including the virtual section.
        if (count && props.filter.trim() && !props.allowed) props.allowed = threads.paths;
        if (threads?.counts) props.commentCounts = threads.counts;
        rows.push(ui.fileTree(props));
    }
    return ui.col({w: "full", grow: 1, minH: 0}, rows);
}

function step(state, event) {
    if (event === "replies" || event === "original")
        return state === "expanded" ? "collapsed" : "expanded";
    return state;
}

function time(env, note) {
    const stamp = note.createdAt;
    if (typeof stamp !== "string") return;
    const ms = Date.parse(stamp);
    if (!Number.isFinite(ms)) return;
    const minutes = Math.max(0, Math.floor((Date.now() - ms) / 60000));
    if (!minutes) return env.I18n.T("forge.justNow");
    if (minutes < 60) return env.I18n.RelativeTime(-minutes, "minute");
    if (minutes < 1440) return env.I18n.RelativeTime(-Math.floor(minutes / 60), "hour");
    return env.I18n.Date(ms, "monthDayYear");
}

function annotation(env, c, inline, heading, body) {
    if (!c.forge) return {heading: heading(c), body, severity: c.author.severity};
    const tr = (key, vars) => env.I18n.T("forge." + key, vars);
    // Only the rendered name changes. Discuss and reply quotes use the provider's label.
    const mine = author => !!(c.account?.id && c.account.host &&
        author.host === c.account.host && author.id === c.account.id);
    const discussion = {
        forge: c.forge, time: time(env, c), actions: env.I18n.T("comments.actions"),
        attach: c.attach,
        reply: c.canReply ? tr("reply") : undefined,
    };
    if (c.posted) discussion.time = [tr("published"), discussion.time].filter(Boolean).join(" · ");
    if (c.replies.length) {
        discussion.toggle = tr("replies", {count: c.replies.length});
        discussion.expanded = c.disclosure?.replies === "expanded";
        if (discussion.expanded) discussion.replies = c.replies.map(r => ({
            author: r.author.label, mine: mine(r.author), time: time(env, r), body: r.body,
        }));
    }
    if (!inline && c.placement.kind === "inline") {
        const p = c.placement;
        const line = p.startLine === p.endLine ? p.startLine : p.startLine + "–" + p.endLine;
        const status = c.context?.status === "loading" ? tr("locating") : tr("outdated");
        discussion.outdated = status + " · " + (p.side === "old" ? "−" : "+") + line;
        if (c.disclosure?.original === "expanded")
            discussion.original = [c.context?.reason, p.excerpt || p.original].filter(Boolean).join("\n") || tr("unplaced");
    }
    return {heading: c.author.label, mine: mine(c.author), body: c.body, discussion};
}

module.exports = {generalPath, virtual, filePath, groupThreads, sidebar, annotation, step};
