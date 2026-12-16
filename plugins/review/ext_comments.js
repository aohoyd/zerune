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
function location(p, tr) {
    if (p.kind !== "inline") return p.newPath || p.oldPath;
    return (p.side === "old" ? p.oldPath : p.newPath) + ":" + p.startLine +
        (p.endLine === p.startLine ? "" : "–" + p.endLine) + " · " + tr(p.side);
}

function discussionBody(c) {
    if (!c.replies?.length) return c.body;
    return [c.body, ...c.replies.map(reply => reply.author.label + "\n" + reply.body)].join("\n\n");
}

// Keep the original request coordinates on the note even if the live excerpt has moved.
function attachDiscussion(ctx, sid, r, e, c) {
    const composer = ctx.GetService("Composer"), i18n = ctx.GetService("I18n");
    if (ctx.GetService("Sessions").Routed()?.id !== sid || !composer.Quotable()) return;
    const snapshot = c.snapshot;
    const rev = c.placement.side !== "old" ? snapshot?.head : snapshot?.oldSource ||
        (snapshot?.head && r.url.startsWith("https://github.com/") ?
            i18n.T("forge.prHead", { head: snapshot.head }) : null);
    const place = location(c.placement, key => i18n.T("comments." + key));
    const title = [c.author.label, r.url, place, rev].filter(Boolean).join(" · ");
    const cards = e.discussionCards || (e.discussionCards = new Map());
    const previous = cards.get(c.id);
    const text = discussionBody(c);
    if (!previous || !composer.UpdateAttachment(previous, {comment: text})) {
        const id = composer.AttachNote({text, title, href: c.url || r.url});
        if (!id) return;
        if (cards.size >= 256) cards.delete(cards.keys().next().value);
        cards.set(c.id, id);
    }
    composer.Focus();
}

function attach(ctx, refresh) {
    const comments = ctx.GetService("Comments"),
        sessions = ctx.GetService("Sessions"),
        dialog = ctx.GetService("Dialog"),
        toast = ctx.GetService("Toast"),
        i18n = ctx.GetService("I18n");
    const tr = (key) => i18n.T(key === "attach" ? "rune.review.attachToChat" : "comments." + key);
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
        // Live Git publication receipts have no private edit/send actions on the snapshot board.
        const owned = id => comments.ReviewList(id, r.url).filter(c => !c.sourceId);
        const local = !r.url ? [] : sid === "board" ? sessions.List({ directory: r.directory }).flatMap(session => owned(session.id)) : owned(sid);
        const receipts = new Map();
        for (const c of local) {
            if (c.publication.kind === "posted") receipts.set(c.id, c.publication.url);
        }
        // A copied marker alone cannot hide another reviewer's comment.
        const records = local.concat((api.discussions?.(sid) || []).filter(c =>
            !c.url || receipts.get(c.localId) !== c.url));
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
                rows.push(commentRow("comment-" + c.id, heading(c) + " · " + (location(p, tr) || c.body.split("\n")[0]),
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
                            onPress: () => remote ? attachDiscussion(ctx, sid, r, e, c) : actions(sid, api, c) }));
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
module.exports = { attach, disclosure, commentRow, collapsed, stepDrawer, location, discussionBody, attachDiscussion };
