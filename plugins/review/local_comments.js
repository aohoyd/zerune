const cards = require("./discussion_cards");
const idle = {
    kind : "automatic"
};

function step(state, event) {
    switch (event.kind) {
        case "reset":
            return idle;
        case "file":
            return {kind : "file", sid : event.sid, path : event.path};
        default:
            return state;
    }
}

function attach(ctx, env, refresh) {
    const comments = ctx.GetService("Comments"), sessions = env.Sessions;
    const dialog = ctx.GetService("Dialog"), workspace = ctx.GetService("Workspace");
    const toast = ctx.GetService("Toast");
    const tr = (key) => env.I18n.T("comments." + key);
    let state = idle, retained = null, displayed = null;
    const bookmarks = new Map();
    function identity(sid, doc) {
        const session = sessions.Routed();
        return session?.id === sid && doc ? JSON.stringify([session.serverId, sid, session.directory,
            doc.Source(), doc.BranchBase()]) : null;
    }
    function leave(save) {
        env.forge.post.reset();
        env.forge.batch.sync(null);
        if (save && displayed) {
            const {sid, key} = displayed;
            const value = JSON.stringify({key, query: env.filter.Text()});
            // Eight 4 KiB bookmarks, including the key and map entry. Re-read local
            // records synchronously so drafts edited while hidden are immediately current.
            if (3 * (value.length + sid.length) + 256 <= 4096) {
                if (bookmarks.size >= 8) bookmarks.delete(bookmarks.keys().next().value);
                bookmarks.set(sid, value);
            }
        }
        displayed = null;
        state = step(state, {kind: "reset"});
        retained = null;
    }
    function suspend() {
        if (displayed) leave(true);
    }
    function resume(sid, doc) {
        const key = identity(sid, doc);
        if (!key || key === displayed?.key) return;
        leave(true);
        const saved = bookmarks.get(sid);
        bookmarks.delete(sid);
        const mark = saved && JSON.parse(saved);
        const match = mark?.key === key;
        displayed = {sid, key};
        const query = match ? mark.query : "";
        if (env.filter.Text() !== query) env.filter.SetText(query);
    }
    function forget(sid) {
        bookmarks.delete(sid);
        if (displayed?.sid === sid) leave(false);
        env.forge.forget(sid);
    }
    const update = (event) => {
        state = step(state, event);
        refresh();
    };
    sessions.RoutedChanged.Connect(suspend);
    ctx.Disposing.Connect(() => { leave(false); bookmarks.clear(); });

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
        const id = comments.ReviewAdd(sid, reference, body, placement);
        if (placement.kind === "general") {
            const path = cards.generalPath(env);
            focusPath(sid, path, id);
            env.docs[sid]?.Focus(path);
        } else refresh();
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
    function focusPath(sid, path, id) {
        const doc = env.docs[sid] || require("./panel").doc(env, sid);
        resume(sid, doc);
        if (displayed?.sid !== sid) return;
        // Local Focus handles the row. The viewer finishes on the measured card.
        doc.PickReview(path, id, id ? 0 : undefined);
        update({kind : "file", sid, path});
    }
    function focusThread(sid, id, doc) {
        resume(sid, doc);
        if (displayed?.sid !== sid) return false;
        const remote = id.startsWith("forge:");
        const record = remote ? env.forge.rows(sid, doc, new Set(require("./panel").cachedTree(env, sid).order)).find(c => c.id === id) :
            comments.ReviewLocalList(sid, id, true)[0];
        if (remote && !record) return false;
        if (!record) {
            const draft = comments.ReviewLocalDrafts(sid, id)[0];
            if (!draft) return false;
            focusPath(sid, draft.file, id);
            // Keep the preview in Review (packages/gui-plugins/src/review/panel.tsx).
            // SetFocused opens the draft's original surface, which can be Files.
            if (require("./continuous").filtered(env, sid) && draft.displayRow == null) {
                if (draft.inDocument) doc.Focus(draft.file);
            } else doc.Focus(draft.file, draft.stopLine, draft.side);
            return true;
        }
        if (!remote && record.resolution !== "open") return false;

        const anchor = record.context?.status === "ready" ? record.context : record.projected;
        focusPath(sid, anchor?.path || record.displayPath || record.placement.path || cards.generalPath(env), id);
        if (anchor) doc.Focus(anchor.path, anchor.endLine, anchor.side);
        else doc.Focus(record.displayPath || record.placement.path || cards.generalPath(env));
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
        resume(sid, doc);
        const target = displayed;
        const fresh = () => target && target === displayed && target.key === identity(sid, doc);
        const reference = owner(sid)?.reference;
        if (!reference && sessions.Routed()?.id !== sid) return null;
        const selected = doc.ReviewTarget();
        // The native viewer draws legacy drafts itself. Count them only if they
        // have no durable entry, and provide their ranges to the same document.
        const byId = new Map();
        for (const c of reference ? recordsFor(sid, reference, doc, withContext) : []) {
            if (c.resolution === "open") byId.set(c.id, c);
        }
        for (const draft of comments.ReviewLocalDrafts(sid)) {
            if (!byId.has(draft.id)) byId.set(draft.id, draft);
        }
        const changed = new Set(paths);
        let selectedId = selected?.id;
        const pending = [];
        for (const c of env.forge.rows(sid, doc, changed, byId, pending)) {
            for (const id of c.sourceIds) {
                // Older drafts are drawn independently by the native editor.
                // Keep their menu usable after posting a separate general note.
                if (byId.get(id)?.file) continue;
                byId.delete(id);
                if (id === selectedId) selectedId = c.id;
            }
            byId.set(c.id, c);
        }
        const { groups, general, extras, counts } = cards.groupThreads(env, byId, changed);
        let localCount = 0;
        for (const c of byId.values()) {
            if (c.forge) continue;
            localCount++;
        }
        const virtual = cards.generalPath(env);
        const picked = byId.get(selectedId);
        const statusLabel = env.forge.pendingLabel(sid, doc);
        if (picked) {
            const path = picked.file || picked.projected?.path || picked.displayPath || picked.placement.path || virtual;
            if (selectedId !== selected.id || path !== selected.path) doc.PickReview(path, selectedId);
        } else if (selectedId && !statusLabel && (reference || selectedId.startsWith("forge:"))) {
            doc.PickReview(null, selectedId);
        }
        const current = doc.Active();
        // As in packages/desktop/plugins/review/panel.js, Focus hands the file
        // back to the document. A later scroll never replays the pick.
        const pick = state.sid === sid ? state.path : null;
        if (pick) reset();
        const auto = changed.has(current) || groups.has(current) ? current : paths[0] || extras[0] || (general.length ? virtual : null);
        const active = pick && groups.has(pick) ? pick : auto;
        function attachToChat(id, action = "attach") {
            if (!fresh()) return;
            const c = byId.get(id);
            if (c?.forge) return env.forge.action(sid, doc, c, action);
            if (sessions.Routed()?.id === sid && (byId.get(id)?.file || owns(sid, reference)))
                comments.ReviewAction(id, action);
        }
        const destinationKey = env.forge.destination(sid, doc);
        function publication(c) {
            return env.forge.control(sid, doc, c);
        }
        function legacy(c) {
            const post = publication(c);
            if (post) return {id: c.id, path: c.file, side: c.side || "new", startLine: c.startLine,
                endLine: c.stopLine, heading: "", body: "", legacy: true, post};
        }
        function annotations(all) {
            const list = all ? [...byId.values()] : groups.get(active) || [];
            return list.map(c => c.file ? legacy(c) : c.projected && ({
                id : c.id, ...c.projected, ...cards.annotation(env, c, c.projected, heading, c.body), post: publication(c),
            })).filter(Boolean);
        }
        return {
            active,
            statusLabel,
            extras,
            general,
            picked,
            byId,
            heading,
            publication,
            legacy,
            annotations,
            attachToChat,
            paths,
            localCount,
            pending,
            counts,
            groups,
            onAnnotation : safelyEvent,
        };
        async function safelyEvent(event) {
            if (!fresh()) return;
            const c = byId.get(event.value);
            if (c?.forge) {
                const choice = event.action && event.action !== "menu" ? event.action : await dialog.SelectAsync({
                    title : heading(c), body : body(c),
                    options : [
                        ...(c.canReply ? [{value : "reply", label : env.I18n.T("forge.reply")}] : []),
                        {value : "open", label : env.I18n.T("forge.open")},
                        {value : "attach", label : env.I18n.T("rune.review.attachToChat")}
                    ]
                });
                return env.forge.action(sid, doc, c, choice);
            }
            if (!c || (!c.file && !c.placement)) return;
            const current = () => fresh() && (c.file ? sessions.Routed()?.id === sid : owns(sid, reference));
            if (!current()) return;
            if (event.action === "choose" || (event.action === "post" && !destinationKey)) {
                if (!env.forge.destination(sid, doc)) return env.bases.chooseRequest(sid, doc);
                return;
            }
            if (event.action === "cancel") return env.forge.post.cancel(c.id, event.ticket);
            if (event.action === "post" || event.action === "confirm") {
                if (!destinationKey || destinationKey !== env.forge.destination(sid, doc)) return;
                if (event.action === "confirm") return env.forge.post.confirm(c.id, event.ticket);
                return env.forge.saved(sid, doc, c);
            }
            if (event.action === "attach" || event.action === "collect") return attachToChat(c.id, event.action);
            const open = safely(() => jump(sid, reference, c));
            if (event.path || event.action === "source") return open();
            const post = env.forge.postLabel(sid, doc);
            const editable = !!c.file || c.author.kind === "user";
            const text = c.file ? c.comment : c.body;
            const destination = post && env.forge.destination(sid, doc);
            const request = post ? null : env.bases.requestChoice(sid, doc);
            if (event.action === "pin") {
                if (!c.file && owns(sid, reference)) {
                    const pinned = c.visibility === "pinned" || c.visibility === "pinnedSent";
                    comments.ReviewAction(c.id, pinned ? "unpin" : "pin");
                    refresh();
                }
                return;
            }
            const answer = event.action === "edit" || event.action === "resolve" ? event.action : await dialog.SelectAsync({
                title : tr("actions"),
                body : request?.status ? text + "\n\n" + request.status : text,
                options : [
                    ...(c.placement?.path ? [{value : "open", label : c.placement.path}] : []),
                    {value : "attach", label : env.I18n.T("rune.review.attachToChat")},
                    ...(c.delivery ? [] : post ? [{value : "post", label : c.receipt ? tr("viewPost") : post}] :
                        request?.label ? [{value : "choose", label : request.label}] : []),
                    ...(editable ? [{value : "edit", label : tr("edit")}, {value : "remove", label : tr("remove")}] : []),
                    {value : "resolve", label : tr("resolve")}
                ]
            });
            if (!current()) return;
            if (editable && answer === "edit") {
                const value = await dialog.PromptAsync({
                    title: tr("edit"), multiline: true, initial: text, confirmLabel: tr("save"),
                });
                if (!value?.trim() || !current()) return;
                if (c.file) comments.Update(c.id, value);
                else comments.ReviewAction(c.id, "edit", value);
                return refresh();
            }
            if (editable && answer === "remove") {
                if (c.file) comments.Remove(c.id);
                else comments.ReviewAction(c.id, "remove");
                doc.PickReview(null, c.id);
                return refresh();
            }
            if (answer === "choose") return env.bases.chooseRequest(sid, doc);
            if (answer === "open") return open();
            if (answer === "attach") return attachToChat(c.id);
            if (answer === "post" && destination && destination === env.forge.destination(sid, doc))
                return env.forge.saved(sid, doc, c);
            if (answer === "resolve" && comments.ReviewAction(c.id, "resolve")) {
                doc.PickReview(null, c.id);
                refresh();
            }
        }
    }
    return {
        model,
        suspend,
        forget,
        focusPath,
        focusThread,
        addGeneral: sid => safely(async () => {
            const reference = owner(sid)?.reference;
            if (reference) await add(sid, reference, {kind: "general"});
        })(),
        addFile : (sid, file) => safely(() => addFile(sid, file))(),
        available : (sid) => !!owner(sid)
    };
}
module.exports = {attach};
