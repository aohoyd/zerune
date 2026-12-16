const ui = require("@opencode/ui");
const collapsed = { kind: "collapsed" };
function stepDrawer(state, event) {
    switch (event.kind) {
        case "toggle":
            return state.kind === "expanded" ? collapsed : { kind: "expanded", selected: null };
        case "toggleComment":
            if (state.kind !== "expanded") return state;
            return { kind: "expanded", selected: state.selected === event.id ? null : event.id };
        case "showComment":
            return { kind: "expanded", selected: event.id };
        default:
            return state;
    }
}
function attach(ctx, refresh) {
    const comments = ctx.GetService("Comments"),
        sessions = ctx.GetService("Sessions"),
        composer = ctx.GetService("Composer"),
        dialog = ctx.GetService("Dialog"),
        toast = ctx.GetService("Toast"),
        i18n = ctx.GetService("I18n");
    const tr = (key) => i18n.T(key === "attach" ? "rune.review.attachToChat" : "comments." + key);
    function location(p) {
        if (p.kind !== "inline") return null;
        return (
            (p.side === "old" ? p.oldPath : p.newPath) +
            ":" +
            p.startLine +
            (p.endLine === p.startLine ? "" : "–" + p.endLine) +
            " · " +
            tr(p.side)
        );
    }
    function heading(c) {
        const parts = c.author.kind === "agent" ? [c.author.label, tr(c.author.severity)] : [c.author.label || tr("you")];
        if (c.visibility === "pinned" || c.visibility === "pinnedSent") parts.push(tr("pinned"));
        if (c.visibility === "pinnedSent") parts.push(tr("sent"));
        return parts.join(" · ");
    }
    async function add(sid, r, placement) {
        const owner = sessions.Routed();
        if (owner?.id !== sid) return;
        const body = await dialog.PromptAsync({ multiline: true, title: tr("add"), confirmLabel: tr("add") });
        const current = sessions.Routed();
        if (!body?.trim() || current?.id !== sid || current.serverId !== owner.serverId) return;
        try {
            comments.ReviewAdd(sid, r.reference, body, placement);
        } catch (e) {
            toast.Error(tr("add"), String(e));
        }
        refresh();
    }
    // Forge discussions have no local review ID. Keep the remote snapshot in
    // the note instead of attaching working-tree code from a different revision.
    function attachDiscussion(sid, r, e, c) {
        if (sessions.Routed()?.id !== sid || !composer.Quotable()) return;
        const rev = c.placement.side === "old" ? c.snapshot.base : c.snapshot.head;
        const title = [c.author.label, r.url, location(c.placement), rev].filter(Boolean).join(" · ");
        const cards = e.discussionCards || (e.discussionCards = new Map());
        const previous = cards.get(c.id);
        if (!previous || !composer.UpdateAttachment(previous, {comment: c.body})) {
            const id = composer.AttachNote({text: c.body, title, href: r.url});
            if (!id) return;
            if (cards.size >= 256) cards.delete(cards.keys().next().value);
            cards.set(c.id, id);
        }
        composer.Focus();
    }
    async function actions(sid, api, selected) {
        const c = comments.ReviewList(sid, selected.snapshot.review.url).find((c) => c.id === selected.id);
        if (!c) return;
        const pin = ["pinned", "pinnedSent"].includes(c.visibility) ? "unpin" : "pin";
        const options = ["attach", pin, "send", "edit", "remove"].map((value) => ({ value, label: tr(value) }));
        if (api.publishComment)
            options.splice(3, 0, {
                value: "publish",
                label: tr(c.publication.kind === "posted" ? "viewPost" : "post"),
            });
        const choice = await dialog.SelectAsync({ title: tr("actions"), body: c.body, options });
        if (!choice) return;
        if (choice === "publish") api.publishComment(sid, c);
        else if (choice === "edit") {
            const body = await dialog.PromptAsync({
                multiline: true,
                title: tr("edit"),
                initial: c.body,
                confirmLabel: tr("save"),
            });
            if (body?.trim()) comments.ReviewAction(c.id, choice, body);
        } else comments.ReviewAction(c.id, choice);
        refresh();
    }
    return (view, sid, r, e, api) => {
        const local = !r.url ? [] : sid === "board" ? sessions.List({ directory: r.directory }).flatMap((session) => comments.ReviewList(session.id, r.url)) : comments.ReviewList(sid, r.url);
        const ids = new Set(local.map((c) => c.id));
        const records = local.concat((api.discussions?.(sid) || []).filter((c) => !ids.has(c.localId)));
        const byId = new Map(), inline = [], rows = [];
        const file = e.fileRefs?.[e.active];
        for (const c of records) {
            byId.set(c.id, c);
            const p = c.placement,
                active = file && p.oldPath === file.oldPath && p.newPath === file.newPath;
            const anchored = p.kind === "inline" && c.snapshot.base === r.base && c.snapshot.head === r.head;
            if (anchored && active && !e.message && c.visibility !== "sent") {
                inline.push({
                    id: c.id,
                    path: e.active,
                    side: p.side,
                    startLine: p.startLine,
                    endLine: p.endLine,
                    heading: heading(c),
                    body: c.body,
                    severity: c.author.kind === "agent" ? c.author.severity : undefined,
                });
            }
            if (e.drawer.kind === "expanded") {
                const expanded = e.drawer.selected === c.id;
                rows.push(commentRow("comment-" + c.id, heading(c) + " · " + (location(p) || c.body.split("\n")[0]),
                    () => {
                        e.drawer = stepDrawer(e.drawer, { kind: "toggleComment", id: c.id });
                        if (anchored && e.focus) {
                            e.focus(p.newPath || p.oldPath);
                            e.revealSide = p.side;
                            e.revealLine = p.startLine;
                            e.revealToken = (e.revealToken || 0) + 1;
                        }
                        refresh();
                    }));
                if (expanded) {
                    rows.push(ui.text(c.body, { size: 13, wrap: true, px: 8 }));
                    if (sid !== "board") {
                        const remote = c.author.kind === "forge";
                        rows.push(ui.button({ text: tr(remote ? "attach" : "actions"), size: "small", variant: "ghost",
                            onPress: () => remote ? attachDiscussion(sid, r, e, c) : actions(sid, api, c) }));
                    }
                }
            }
        }
        e.annotations = inline;
        e.onAnnotation = (event) => {
            if (event.value) {
                const c = byId.get(event.value);
                if (!c) return;
                if (sid === "board" || c.author.kind === "forge") {
                    e.drawer = stepDrawer(e.drawer, { kind: "showComment", id: c.id });
                    refresh();
                } else return actions(sid, api, c);
            } else if (sid !== "board" && event.path && event.side && event.first && event.last) {
                const f = e.fileRefs[event.path];
                if (f)
                    return add(sid, r, {
                        kind: "inline",
                        path: event.side === "old" ? f.oldPath : f.newPath,
                        otherPath: event.side === "old" ? f.newPath : f.oldPath,
                        side: event.side,
                        startLine: event.first,
                        endLine: event.last,
                    });
            }
        };
        const footer = [];
        if (r.discussionError) footer.push(ui.text("Could not load forge comments: " + r.discussionError, { wrap: true, size: 12 }));
        if (records.length) {
            footer.push(ui.divider({ color: "border-base" }), disclosure(records.length, e.drawer.kind === "expanded", () => {
                e.drawer = stepDrawer(e.drawer, { kind: "toggle" });
                refresh();
            }));
            if (rows.length) footer.push(ui.col({ w: "full", maxH: 180, scrollY: true }, rows));
        }
        return ui.col({ w: "full", px: 8 }, footer);
    };
}
// Match the review file tree's root folder row (opencode_ui::panel_chrome::PIERRE).
function disclosure(count, expanded, onPress) {
    return ui.row({ key: "review-comments", h: 28, w: "full", px: 8, gap: 6, align: "center",
        role: "button", label: "Comments", radius: 6, hover: "surface-hover", onPress }, [
        ui.icon(expanded ? "chevron-down" : "chevron-right", { size: 16, color: "icon-weak" }),
        ui.text("Comments (" + count + ")", { size: 12, weight: 500, lineHeight: 16, color: "text-muted" }),
    ]);
}
function commentRow(key, label, onPress) {
    return ui.row({ key, role: "button", label, w: "full", minH: 28, pl: 30, pr: 8,
        align: "center", radius: 6, hover: "surface-hover", onPress }, [
        ui.text(label, { size: 12, weight: 500, lineHeight: 16, color: "text-muted", truncate: true }),
    ]);
}
module.exports = { attach, disclosure, commentRow, collapsed, stepDrawer };
