// As in packages/desktop/plugins/review/panel.js, only files belong in the tree.
// General comments live above the filtered document.
const ui = require("@opencode/ui");
const idle = {
    kind : "automatic"
};

function step(state, event) {
    switch (event.kind) {
        case "reset":
            return idle;
        case "file":
            return {kind : "file", sid : event.sid, path : event.path};
        case "thread":
            return {kind : "thread", sid : event.sid, id : event.id};
        default:
            return state;
    }
}

function attach(ctx, env, refresh) {
    const comments = ctx.GetService("Comments"), sessions = env.Sessions;
    const dialog = ctx.GetService("Dialog"), workspace = ctx.GetService("Workspace");
    const toast = ctx.GetService("Toast");
    const tr = (key) => env.I18n.T("comments." + key);
    let state = idle, retained = null;
    const update = (event) => {
        state = step(state, event);
        refresh();
    };
    sessions.RoutedChanged.Connect(() => {
        state = idle;
        retained = null;
    });

    function owner(sid) {
        return comments.ReviewLocalContext(sid);
    }
    function owns(sid, reference) {
        return !!reference && owner(sid)?.reference === reference;
    }
    function heading(c) {
        if (c.forge) return env.forge.heading(c);
        return c.author.kind === "agent" ? c.author.label + " · " + tr(c.author.severity) : tr("you");
    }
    function body(c) {
        return c.forge ? env.forge.body(c) : c.body;
    }
    async function add(sid, reference, placement) {
        if (!owns(sid, reference)) return;
        const body =
            await dialog.PromptAsync({title : tr("add"), multiline : true, confirmLabel : tr("add")});
        if (!body?.trim() || !owns(sid, reference)) return;
        comments.ReviewAdd(sid, reference, body, placement);
        refresh();
    }
    function safely(run) {
        return async () => {
            try {
                await run();
            } catch (e) {
                toast.Error(tr("actions"), String(e.message || e));
            }
        };
    }
    // Both the diff and finding use repository paths. A file tab uses its session folder.
    async function prefix(sid, reference) {
        const session = sessions.Routed();
        if (!session || session.id !== sid || !owns(sid, reference)) throw new Error(tr("unavailable"));
        const doc = env.docs[sid] || require("./panel").doc(env, sid);
        if (!doc.HasBranchBases()) return "";
        const checkout = await doc.CheckoutAsync();
        if (!checkout || !owns(sid, reference)) throw new Error(tr("unavailable"));
        return checkout.prefix;
    }
    function relative(path, directory) {
        const rel = workspace.Relative(path, directory);
        return rel && !rel.split("/").some((part) => !part || part === "." || part === "..") ? rel : null;
    }
    async function addFile(sid, file) {
        const target = owner(sid);
        if (!target) return;
        const session = sessions.Routed();
        const rel = relative(file, session.directory);
        if (!rel) throw new Error(tr("unavailable"));
        const selection = workspace.OpenDocument(file).SelectedLines();
        const path = await prefix(sid, target.reference) + rel;
        const placement =
            selection ? {kind : "inline", path, side : "new", ...selection} : {kind : "file", path};
        await add(sid, target.reference, placement);
    }
    async function jump(sid, reference, c) {
        const subdir = await prefix(sid, reference);
        if (!owns(sid, reference)) return;
        // Re-read after the asynchronous checkout lookup. An old side or a historical
        // turn has no verified line in the working file.
        const current = comments.ReviewLocalList(sid, c.id, true)[0];
        const anchor = current?.projected;
        const target = anchor?.path || current?.displayPath || current?.placement.path;
        if (!target || !target.startsWith(subdir)) throw new Error(tr("unavailable"));
        const path = target.slice(subdir.length);
        const opts = anchor?.side === "new" && env.docs[sid].Source() !== "turn" ?
            {startLine : anchor.startLine, endLine : anchor.endLine} : {};
        workspace.OpenFile(sid, path, opts);
    }
    function focusPath(sid, path) {
        update({kind : "file", sid, path});
    }
    function focusThread(sid, id, doc) {
        const remote = id.startsWith("forge:");
        const record = remote ? env.forge.rows(sid, doc, true).find(c => c.id === id) :
            comments.ReviewLocalList(sid, id, true)[0];
        if (remote && !record) return false;
        if (!record) {
            const draft = comments.ReviewLocalDrafts(sid, id)[0];
            if (!draft) return false;
            update({kind : "thread", sid, id});
            // Keep the preview in Review (packages/gui-plugins/src/review/panel.tsx).
            // SetFocused opens the draft's original surface, which can be Files.
            if (require("./continuous").filtered(env, sid) && draft.displayRow == null) {
                if (draft.inDocument) doc.Focus(draft.file);
            } else doc.Focus(draft.file, draft.stopLine, draft.side);
            return true;
        }
        if (!remote && record.resolution !== "open") return false;
        if (!record.placement.path) require("./continuous").update(env, sid, "comments");
        update({kind : "thread", sid, id});
        const anchor = record.context?.status === "ready" ? record.context : record.projected;
        if (anchor) doc.Focus(anchor.path, anchor.endLine, anchor.side);
        else if (record.placement.path)
            doc.Focus(record.displayPath || record.placement.path);
        return true;
    }
    function recordsFor(sid, reference, doc, withContext) {
        const version = comments.ReviewLocalVersion(sid), diff = doc.Version();
        if (retained?.reference === reference && retained.version === version && retained.diff === diff && retained.withContext === withContext)
            return retained.rows;
        const rows = comments.ReviewLocalList(sid, null, withContext);
        // Keep only the displayed session, up to 256 records and roughly 1 MiB of text.
        const chars = rows.length <= 256 ?
            rows.reduce(
                (n, r) =>
                    n + (r.context?.text || "").length + r.body.length + (r.placement.excerpt || "").length + (r.placement.path || "").length,
                0) :
            Infinity;
        retained = chars <= 512 * 1024 ? {reference, version, diff, withContext, rows} : null;
        return rows;
    }
    function reset() {
        state = step(state, {kind : "reset"});
    }
    function model(sid, doc, paths, withContext = false) {
        const reference = owner(sid)?.reference;
        if (!reference && sessions.Routed()?.id !== sid) return null;
        const selected = state.sid === sid ? state : idle;
        // The native viewer draws legacy drafts itself. Count them only if they
        // have no durable entry, and provide their ranges to the same document.
        const byId = new Map();
        for (const c of reference ? recordsFor(sid, reference, doc, withContext) : []) {
            if (c.resolution === "open") byId.set(c.id, c);
        }
        for (const draft of comments.ReviewLocalDrafts(sid)) {
            if (!byId.has(draft.id)) byId.set(draft.id, draft);
        }
        let selectedId = selected.id;
        for (const c of env.forge.rows(sid, doc, true)) {
            for (const id of c.sourceIds) {
                byId.delete(id);
                if (id === selectedId) selectedId = c.id;
            }
            byId.set(c.id, c);
        }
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
        const changed = new Set(paths);
        const extras = [...groups.keys()].filter((p) => !changed.has(p));
        // Header cards come first. Native drafts precede annotations on a shared row.
        for (const group of groups.values()) {
            group.sort((a, b) => (a.displayRow ?? -1) - (b.displayRow ?? -1) || Number(!!b.file) - Number(!!a.file));
        }
        const picked = byId.get(selectedId);
        if (selected.kind === "thread" && !picked) reset();
        const pick =
            selected.kind === "file" ? selected.path : picked?.file || picked?.projected?.path || picked?.displayPath || picked?.placement.path;
        const current = doc.Active();
        // The document owns navigation once the requested file has mounted.
        // The comments toolbar needs the ID even after the document reaches its file.
        if (pick && pick === current && !(picked && require("./continuous").filtered(env, sid))) reset();
        const auto = changed.has(current) || groups.has(current) ? current : paths[0] || extras[0];
        const active = pick && groups.has(pick) ? pick : auto;
        const note = (c) => {
            const children = [ ui.text(heading(c), {size : 12, weight : "medium", color : "text-muted"}) ];
            children.push(ui.text(body(c), {size : 13, wrap : true}));
            if (c.forge || c.resolution === "open")
                children.push(ui.row({align : "center", gap : 4}, [
                    ui.button({key : "attach-review-thread-" + c.id, text : env.I18n.T("rune.review.attachToChat"),
                        size : "small", variant : "ghost", onPress : () => attachToChat(c.id)}),
                    c.forge ?
                    ui.button({key : "open-review-thread-" + c.id, text : env.I18n.T("forge.open"),
                        size : "small", variant : "ghost", onPress : () => env.forge.action(sid, doc, c, "open")}) :
                    ui.button({key : "resolve-review-thread-" + c.id, text : tr("resolve"),
                        size : "small", variant : "ghost", onPress : () => resolve(c.id)}),
                    ...(c.canReply ? [ui.button({key : "reply-review-thread-" + c.id, text : env.I18n.T("forge.reply"),
                        size : "small", variant : "ghost", onPress : () => env.forge.action(sid, doc, c, "reply")})] : [])
                ]));
            const post = !c.forge && env.forge.postLabel(sid, doc);
            if (post) children.push(ui.button({key : "post-review-thread-" + c.id, text : post,
                size : "small", variant : "ghost", onPress : () => env.forge.publish(sid, doc, c.id)}));
            return ui.col({key : "review-thread-" + c.id, gap : 4, pad : 8, w : "full"}, children);
        };
        function attachToChat(id) {
            const c = byId.get(id);
            if (c?.forge) return env.forge.action(sid, doc, c, "attach");
            if (sessions.Routed()?.id === sid && (byId.get(id)?.file || owns(sid, reference)))
                comments.ReviewAction(id, "attach");
        }
        function resolve(id) {
            if (!owns(sid, reference)) return;
            comments.ReviewAction(id, "resolve");
            update(active ? {kind : "file", sid, path : active} : {kind : "reset"});
        }
        function annotations(all) {
            const list = all ? [...byId.values()] : groups.get(active) || [];
            return list.filter(c => c.projected).map(c => ({
                id : c.id, ...c.projected, heading : heading(c), body : body(c), severity : c.author.severity,
            }));
        }
        return {
            active,
            extras,
            general,
            picked,
            byId,
            heading,
            body,
            annotations,
            attachToChat,
            note,
            groups,
            onAnnotation : safelyEvent,
        };
        async function safelyEvent(event) {
            const c = byId.get(event.value);
            if (c?.forge) {
                const choice = event.action || await dialog.SelectAsync({
                    title : heading(c), body : body(c),
                    options : [
                        ...(c.canReply ? [{value : "reply", label : env.I18n.T("forge.reply")}] : []),
                        {value : "open", label : env.I18n.T("forge.open")},
                        {value : "attach", label : env.I18n.T("rune.review.attachToChat")}
                    ]
                });
                return env.forge.action(sid, doc, c, choice);
            }
            if (!c?.placement || !owns(sid, reference)) return;
            const open = safely(() => jump(sid, reference, c));
            if (event.path) return open();
            const post = env.forge.postLabel(sid, doc);
            const answer = await dialog.SelectAsync({
                title : tr("actions"),
                body : c.body,
                options : [
                    {value : "open", label : c.placement.path},
                    {value : "attach", label : env.I18n.T("rune.review.attachToChat")},
                    ...(post ? [{value : "post", label : post}] : []),
                    {value : "resolve", label : tr("resolve")}
                ]
            });
            if (answer === "open") return open();
            if (answer === "attach") return attachToChat(c.id);
            if (answer === "post") return env.forge.publish(sid, doc, c.id);
            if (answer === "resolve") resolve(c.id);
        }
    }
    return {
        model,
        focusPath,
        focusThread,
        reset,
        addFile : (sid, file) => safely(() => addFile(sid, file))(),
        available : (sid) => !!owner(sid)
    };
}
module.exports = {attach};
