const ui = require("@opencode/ui");
const collapsed = { kind: "collapsed" };
function stepDrawer(state, event) {
    switch (event.kind) {
        case "toggle":
            return state.kind === "expanded" ? collapsed : { kind: "expanded" };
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
function attachDiscussion(ctx, sid, r, e, c, action) {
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
    if (action !== "collect") composer.Focus();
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
    async function add(sid, r, placement, currentView) {
        const owner = sessions.Routed();
        if (owner?.id !== sid) return;
        const body = await dialog.PromptAsync({ multiline: true, title: tr("add"), confirmLabel: tr("add") });
        const current = sessions.Routed();
        if (!body?.trim() || current?.id !== sid || current.serverId !== owner.serverId || !currentView()) return;
        try {
            comments.ReviewAdd(sid, r.reference, body, placement);
        } catch (e) {
            toast.Error(tr("add"), String(e));
        }
        refresh();
    }
    async function actions(sid, api, selected, currentView, action) {
        const c = comments.ReviewList(sid, selected.snapshot.review.url).find((c) => c.id === selected.id);
        if (!c) return;
        const pin = ["pinned", "pinnedSent"].includes(c.visibility) ? "unpin" : "pin";
        const options = ["attach", pin, "send", "edit", "remove"].map((value) => ({ value, label: tr(value) }));
        if (api.publishComment)
            options.splice(3, 0, {
                value: "publish",
                label: tr(c.publication.kind === "posted" ? "viewPost" : "post"),
            });
        if (action === "collect") return comments.ReviewAction(c.id, action);
        const direct = {attach: "attach", edit: "edit", pin, post: "publish"}[action];
        if (action === "resolve" || (direct && !options.some(o => o.value === direct))) return;
        const choice = direct || await dialog.SelectAsync({ title: tr("actions"), body: c.body, options });
        if (!choice || !currentView()) return;
        if (choice === "publish") api.publishComment(sid, c);
        else if (choice === "edit") {
            const body = await dialog.PromptAsync({
                multiline: true,
                title: tr("edit"),
                initial: c.body,
                confirmLabel: tr("save"),
            });
            if (body?.trim() && currentView()) comments.ReviewAction(c.id, choice, body);
        } else comments.ReviewAction(c.id, choice);
        refresh();
    }
    const changes = ctx.GetService("Contracts").Use("change-request.changes");
    const requests = ctx.GetService("Contracts").Use("change-request.review");
    const drafts = ctx.GetService("Contracts").Use("change-request.drafts");
    const system = ctx.GetService("System");
    return (view, sid, r, e, api) => {
        if (r.kind !== "ready") return;
        const board = sid === "board";
        // Private review notes belong only to the chat that created them.
        const local = board ? [] : comments.ReviewList(sid, r.url).filter(c => !c.sourceId);
        const receipts = new Map();
        for (const c of local) {
            if (c.publication.kind === "posted") receipts.set(c.id, c.publication.url);
        }
        // A refresh can finish while the submission preview hides Changes.
        // Copy each published collection across the VM boundary only once.
        if (r.discussionGeneration && e.discussionGeneration !== r.discussionGeneration) {
            e.remoteThreads = api.discussions(sid);
            e.discussionGeneration = r.discussionGeneration;
        }
        const remote = e.remoteThreads || [];
        // Only a matching receipt can identify a local copy. Keep remote
        // conversations intact when the published note has replies.
        if (board && (e.draftRevision !== r.draftRevision || e.draftParents !== e.remoteThreads)) {
            e.draftRevision = r.draftRevision;
            e.draftParents = e.remoteThreads;
            e.drafts = drafts.Get()?.view(r.reference) || [];
        }
        const records = board ? (e.drafts || []).concat(remote) : local.concat(remote.filter(c =>
            !c.url || receipts.get(c.localId) !== c.url || c.replies?.length));
        const currentView = () => e.current() && (board ? !!changes.Get() : sessions.Routed()?.id === sid) &&
            requests.Get()?.info(sid)?.reference === r.reference;
        async function onAnnotation(event, c) {
            if (!currentView()) return;
            const draft = event => drafts.Get()?.act(r.reference, event);
            if (c?.author.kind === "forge") {
                const choice = ["collect", "attach", "reply"].includes(event.action) ? event.action : await dialog.SelectAsync({
                    title: heading(c), body: discussionBody(c), options: [
                        ...(c.canReply ? [{value: "reply", label: i18n.T("forge.reply")}] : []),
                        {value: "open", label: i18n.T("forge.open")},
                        ...(c.attach ? [{value: "attach", label: tr("attach")}] : []),
                    ],
                });
                if (!currentView()) return;
                if (choice === "open") system.OpenExternal(c.url || r.url);
                if (choice === "reply" && c.canReply) draft({kind: "reply", id: c.id});
                if ((choice === "attach" || choice === "collect") && c.attach) {
                    if (board) draft({kind: "discuss", id: c.id});
                    else attachDiscussion(ctx, sid, r, e, c, choice);
                }
                return;
            }
            if (board) {
                if (c?.draft) return draft({kind: "actions", id: c.id});
                if (!event.value && event.path && event.side && event.first && event.last)
                    return draft({kind: "inline", path: event.path, side: event.side, first: event.first, last: event.last});
                return;
            }
            if (c) return actions(sid, api, c, currentView, event.action);
            if (!event.value && event.path && event.side && event.first && event.last) {
                const f = e.fileRefs[event.path];
                if (f) return add(sid, r, {
                    kind: "inline",
                    path: event.side === "old" ? f.oldPath : f.newPath,
                    otherPath: event.side === "old" ? f.newPath : f.oldPath,
                    side: event.side,
                    startLine: event.first,
                    endLine: event.last,
                }, currentView);
            }
        }
        e.refreshComments = () => currentView() && api.retryDiscussions(sid, r.reference);
        if (!e.renderThreads) e.renderThreads = require("./request_threads").attach(e, refresh,
            board ? thread => drafts.Get()?.act(r.reference, {kind: "focus", thread, path: e.active}) : null);
        e.renderThreads(r, records, heading, onAnnotation, board && changes.Get()?.target, board);
        if (r.discussionError) return ui.col({w: "full", px: 8}, [
            ui.text(i18n.T("request.discussionError"), {wrap: true, size: 12, help: r.discussionError}),
            ui.button({text: i18n.T("common.retry"), size: "small", variant: "ghost",
                onPress: () => api.retryDiscussions(sid, r.reference)}),
        ]);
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
