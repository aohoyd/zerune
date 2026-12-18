const cards = require("./discussion_cards");
const automatic = {kind: "automatic"};

function step(state, event) {
    switch (event.kind) {
        case "reset": return [automatic];
        case "target":
            if (!event.id) return [automatic];
            return [{kind: event.offset == null ? "waiting" : "selected", id: event.id}];
        case "records":
            if (state.kind === "selected" && (event.available || !event.loading))
                return [event.available ? {kind: "focused", id: state.id} : automatic];
            // A late discussion can restore selection, but may no longer move the reader.
            if (state.kind === "waiting")
                return event.available ? [{kind: "focused", id: state.id}, "reveal"] :
                    [event.loading ? {kind: "selected", id: state.id} : automatic];
            if (state.kind === "focused" && !event.available)
                return [event.loading ? {kind: "selected", id: state.id} : automatic];
            break;
        case "focus": return [{kind: "focused", id: event.id}, "reveal"];
    }
    return [state];
}

function attach(e, refresh, track) {
    const changed = new Set(e.paths);
    let state = e.selectedThread ? {kind: "selected", id: e.selectedThread} :
        e.resumeThread ? {kind: "waiting", id: e.resumeThread} : automatic;
    const disclosure = e.disclosure;
    function setDisclosure(id, field, value) {
        const next = {...disclosure.get(id), [field]: value};
        disclosure.delete(id);
        if (next.replies !== "expanded" && next.original !== "expanded") return;
        if (disclosure.size >= 128) disclosure.delete(disclosure.keys().next().value);
        disclosure.set(id, next);
    }
    function dispatch(event) {
        if (!e.current()) return;
        const [next, effect] = step(state, event);
        if (effect === "reveal") {
            const row = e.threads.byId.get(next.id);
            if (!row) return dispatch({kind: "reset"});
            const p = row.projected;
            e.loadFile(p?.path || row.displayPath || cards.generalPath(e.env));
            if (p) {
                e.revealLine = p.endLine;
                e.revealSide = p.side;
                e.revealToken = (e.revealToken || 0) + 1;
            } else if (row.placement.kind === "inline") {
                setDisclosure(row.id, "original", "expanded");
                row.disclosure = disclosure.get(row.id);
            }
        }
        if (state !== next) track?.(next.id);
        state = next;
        if (effect && !event.rendering) refresh();
    }
    e.resetThread = () => dispatch({kind: "reset"});
    e.focusThread = id => dispatch({kind: "focus", id});
    return (r, records, heading, onAnnotation, target, board) => {
        const byId = new Map();
        for (const record of records) {
            const c = {...record};
            const p = c.placement;
            const path = cards.filePath(p, changed);
            if (path && e.previewable(path)) c.displayPath = path;
            const file = e.fileRefs[c.displayPath];
            if (c.author.kind === "forge") {
                c.forge = r.url.startsWith("https://github.com/") ? "github" : "gitlab";
                c.replies = c.replies || [];
                c.attach = !r.draft;
                c.canReply = board && r.draftRevision != null && !!c.threadId;
                c.disclosure = disclosure.get(c.id);
            } else if (!c.draft && p.kind === "inline" && file && file.oldPath === p.oldPath && file.newPath === p.newPath &&
                c.snapshot.base === r.base && c.snapshot.head === r.head) {
                c.projected = {path: c.displayPath, side: p.side, startLine: p.startLine, endLine: p.endLine};
            }
            if (c.projected) c.displayRow = c.projected.endLine;
            else if (p.kind === "inline" || p.kind === "file") {
                const place = require("./ext_comments").location(p, key => e.env.I18n.T("comments." + key));
                const reason = e.env.I18n.T("request.original", {location: [place, c.snapshot?.head?.slice(0, 10)].filter(Boolean).join(" · ")});
                if (c.forge && p.kind === "inline") c.context = {status: "unavailable", reason};
                else c.body = reason + "\n" + c.body;
            }
            byId.set(c.id, c);
        }
        if (r.discussionGeneration)
            for (const id of disclosure.keys()) if (!byId.has(id)) disclosure.delete(id);
        e.onAnnotation = event => {
            const c = byId.get(event.value);
            if (c?.forge && (event.action === "replies" || event.action === "original")) {
                const old = disclosure.get(c.id);
                setDisclosure(c.id, event.action, cards.step(old?.[event.action], event.action));
                refresh();
                return;
            }
            return onAnnotation(event, c);
        };
        e.threads = {
            byId, heading, paths: e.paths, ...cards.groupThreads(e.env, byId, changed),
            annotations: () => [], onAnnotation: e.onAnnotation,
            statusLabel: r.discussionState === "loading" && !r.discussionGeneration ? e.env.I18n.T("request.loadingDiscussions") :
                r.discussionError ? e.env.I18n.T("request.discussionError") : undefined,
        };
        // A Changes mount already owns the destination group. Consume the
        // bookmark in this render so a later callback cannot undo user input.
        if (e.current() && target && target.token !== e.targetToken && (!target.reference || target.reference === r.reference)) {
            e.targetToken = target.token;
            e.resumeOffset = target.offset;
            if (target.path && e.active !== target.path) e.loadFile(target.path);
            dispatch({kind: "target", id: target.id, offset: target.offset});
        }
        dispatch({kind: "records", available: byId.has(state.id), rendering: true,
            loading: r.discussionState === "loading" || (board && r.draftRevision == null)});
        e.threads.picked = state.kind === "focused" ? byId.get(state.id) : undefined;
        if (e.current() && e.resumeOffset != null) {
            e.env.Layout.ScrollSet("custom-diff-" + e.preview.customDiffId, e.resumeOffset);
            e.resumeOffset = undefined;
        }
    };
}

module.exports = {attach};
