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

function annotation(env, c, inline) {
    const tr = (key, vars) => env.I18n.T("forge." + key, vars);
    const discussion = {
        forge: c.forge, time: time(env, c), actions: env.I18n.T("comments.actions"),
        reply: c.canReply ? tr("reply") : undefined,
    };
    if (c.replies.length) {
        discussion.toggle = tr("replies", {count: c.replies.length});
        discussion.expanded = c.disclosure?.replies === "expanded";
        if (discussion.expanded) discussion.replies = c.replies.map(r => ({
            author: r.author.label, time: time(env, r), body: r.body,
        }));
    }
    if (!inline && c.placement.kind === "inline") {
        const p = c.placement;
        const line = p.startLine === p.endLine ? p.startLine : p.startLine + "–" + p.endLine;
        const status = c.context?.status === "loading" ? tr("locating") : tr("outdated");
        discussion.outdated = status + " · " + (p.side === "old" ? "−" : "+") + line;
        if (c.disclosure?.original === "expanded")
            discussion.original = [c.context?.reason, p.excerpt].filter(Boolean).join("\n") || tr("unplaced");
    }
    return {heading: c.author.label, body: c.body, discussion};
}

module.exports = {generalPath, virtual, filePath, sidebar, annotation, step};
