// The native viewer owns the cursor. The plugin owns the complete file order
// (including unmounted request groups) and the existing discussion actions.
const reading = require("./continuous");
const cards = require("./discussion_cards");

function attach(ctx, root, panel) {
    const dialog = ctx.GetService("Dialog");
    // Only the mounted session and the independent requests page can receive keys.
    let session, board;
    function close(owner) {
        if (owner === "board") board = undefined;
        else if (session?.owner === owner) session = undefined;
    }
    function bind(owner, env, sid, doc, order, threads, active) {
        const view = {owner, env, sid, doc, order, threads, active};
        if (owner === "board") board = view;
        else session = view;
    }
    root.Sessions.RoutedChanged.Connect(() => { session = undefined; });
    root.Diff.ReviewKey?.Connect(event => {
        const view = event.owner === "board" ? board : session;
        if (!view || view.owner !== event.owner) return;
        const {env, sid, doc, order, threads, active} = view;
        const request = env.request;
        if (request?.current && !request.current()) return;
        if (event.owner !== "board" && root.Sessions.Routed()?.id !== event.owner) return;
        const preview = request?.preview || doc;
        if ((preview.customDiffId || 0) !== event.document) return;
        const action = event.action;
        const target = preview.ReviewTarget();
        const path = event.path || target?.path || doc.Active() || active;
        const id = target?.id;
        switch (action) {
            case "help":
                return dialog.SelectAsync({title: root.I18n.T("tab.title"), options: event.keys.map((label, i) =>
                    ({value: String(i), label}))});
            case "split":
                return panel.setStyle(env, env.style.Get().diffStyle === "split" ? "unified" : "split");
            case "reading":
                return reading.update(env, sid, reading.enabled(env, sid) ? "single" : "continuous");
            case "comments":
                if (!request || threads) reading.update(env, sid, "toggle");
                return;
            case "context":
                return reading.setExpand(env, sid, reading.expandMode(env, sid) === "expand" ? "collapse" : "expand");
            case "filter":
                if (!env.Layout.PanelSidebar().opened) env.Layout.TogglePanelSidebar();
                return env.filter.Focus();
            case "base":
                if (!request && doc.Source() === "branch") return env.bases.choose(sid, doc);
                return;
            case "source":
                if (env.turn || (!request && env.turnPicker === sid))
                    return env.turns.choose(env.turn?.doc || doc, "review-mode-btn");
                return;
            case "refresh":
                if (!request) return env.forge.refresh(sid, doc);
                return request.refreshComments?.();
            case "send":
                if (!request) return env.forge.review(sid, doc, threads);
                return;
            case "previous": case "next": case "first": case "last": {
                if (request && !reading.filtered(env, sid)) {
                    const forward = action === "next" || action === "first";
                    let i = action === "first" ? 0 : action === "last" ? order.length - 1 :
                        order.indexOf(path) + (forward ? 1 : -1);
                    for (; i >= 0 && i < order.length; i += forward ? 1 : -1) {
                        const file = order[i];
                        if (cards.virtual(file) || (request.previewable && !request.previewable(file))) continue;
                        if (request.edge) return request.edge(file, forward);
                        if (file !== path) request.focus(file);
                        (request.preview || doc).ReviewEdge(file, forward);
                        break;
                    }
                    return;
                }
                if (!threads || !reading.filtered(env, sid)) return;
                const nav = reading.navigation(env, sid, doc, order, path, threads);
                const at = id ? nav.ids.indexOf(id) : -1;
                const index = action === "first" ? 0 : action === "last" ? nav.length - 1 :
                    action === "next" ? at + 1 : at < 0 ? nav.length - 1 : at - 1;
                if (nav.ids[index]) nav.focus(nav.ids[index]);
                return;
            }
            case "nextFile": case "prevFile": case "nextUnread": case "prevUnread": case "viewed": {
                const direction = action === "prevFile" || action === "prevUnread" ? -1 : 1;
                const unread = action !== "prevFile" && action !== "nextFile";
                const viewed = new Set(event.viewed || []);
                const query = env.Layout.PanelSidebar().opened ? env.filter.Text().trim().toLowerCase() : "";
                const i = order.indexOf(path);
                for (let n = 1; n <= order.length; n++) {
                    const file = order[(i + direction * n + order.length) % order.length];
                    if (file === path || cards.virtual(file) || (query && !file.toLowerCase().includes(query))) continue;
                    if (unread && (viewed.has(file) || (!request?.groupPaths?.includes(file) && request?.viewed?.has(file)))) continue;
                    return panel.focus(env, sid, file);
                }
                return;
            }
            case "attach": {
                const r = event.range;
                if (!request?.url || !r || !event.excerpt || event.owner === "board") return;
                const composer = ctx.GetService("Composer");
                if (composer.Quotable()) composer.AttachNote({
                    text: event.excerpt, href: request.url,
                    title: r.path + ":" + r.first + "-" + r.last + " · " + r.side,
                });
                return;
            }
            case "comment":
                if (request && event.range) return threads?.onAnnotation(event.range);
                return;
        }
        const c = threads?.byId.get(id);
        if (!c) return;
        const op = {discuss:"collect", reply:"reply", edit:"edit", resolve:"resolve", pin:"pin", menu:"menu", post:"post"}[action];
        if (!op || (op === "reply" && !c.canReply) || (c.forge && !["reply","collect","menu"].includes(op))) return;
        return threads.onAnnotation({value:id, action:op});
    });
    return {bind, close};
}
module.exports = {attach};
