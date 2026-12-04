const ui = require("@opencode/ui");
function attach(ctx, refresh) {
    const comments = ctx.GetService("Comments"),
        sessions = ctx.GetService("Sessions"),
        dialog = ctx.GetService("Dialog"),
        toast = ctx.GetService("Toast"),
        i18n = ctx.GetService("I18n");
    const tr = (key) => i18n.T("comments." + key);
    const fills = { info: "status-info-bg", warning: "status-warning-bg", critical: "status-danger-bg" };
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
        const parts = c.author.kind === "agent" ? [c.author.label, tr(c.author.severity)] : [tr("you")];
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
        const options = [pin, "send", "edit", "remove"].map((value) => ({ value, label: tr(value) }));
        if (api.publishComment)
            options.splice(2, 0, {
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
    function card(sid, api, c) {
        const lines = [ui.text(heading(c), { size: 12, weight: "medium", wrap: true })],
            at = location(c.placement);
        if (at) lines.push(ui.text(at, { size: 12, color: "text-weak", wrap: true }));
        lines.push(ui.text(c.body, { size: 13, wrap: true }));
        return ui.col(
            {
                key: "comment-" + c.id,
                role: "button",
                label: tr("actions"),
                w: "full",
                px: 8,
                py: 6,
                radius: 6,
                fill: c.author.kind === "agent" ? fills[c.author.severity] : "surface-1",
                onPress: () => actions(sid, api, c),
            },
            lines,
        );
    }
    return (view, sid, r, e, api) => {
        const records = comments.ReviewList(sid, r.url),
            byId = new Map(),
            inline = [],
            sent = [],
            cards = [];
        const file = e.fileRefs?.[e.active];
        for (const c of records) {
            byId.set(c.id, c);
            const p = c.placement,
                active = file && p.oldPath === file.oldPath && p.newPath === file.newPath;
            const anchored = p.kind === "inline" && c.snapshot.base === r.base && c.snapshot.head === r.head;
            if (c.visibility === "sent") sent.push(c);
            else if (anchored && !(e.message && active)) {
                if (active)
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
            } else cards.push(card(sid, api, c));
        }
        e.annotations = inline;
        e.onAnnotation = (event) => {
            if (event.value) {
                const c = byId.get(event.value);
                if (c) return actions(sid, api, c);
            } else if (event.path && event.side && event.first && event.last) {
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
        const buttons = [];
        if (r.kind === "ready")
            buttons.push(
                ui.button({
                    key: "add-general-comment",
                    variant: "ghost",
                    size: "small",
                    text: tr("general"),
                    onPress: () => add(sid, r, { kind: "general" }),
                }),
            );
        if (sent.length) {
            const expanded = e.history === "expanded";
            buttons.push(
                ui.button({
                    key: "sent-review-comments",
                    size: "small",
                    variant: "ghost",
                    text: tr("sent") + " (" + sent.length + ")",
                    icon: expanded ? "chevron-down" : "chevron-right",
                    onPress: () => {
                        e.history = expanded ? "collapsed" : "expanded";
                        refresh();
                    },
                }),
            );
            if (expanded) for (const c of sent) cards.push(card(sid, api, c));
        }
        const rows = [ui.row({ gap: 4 }, buttons)];
        if (cards.length) rows.push(ui.col({ w: "full", maxH: 180, scrollY: true, gap: 3 }, cards));
        return ui.col({ px: 12, w: "full", gap: 4 }, rows);
    };
}
module.exports = { attach };
