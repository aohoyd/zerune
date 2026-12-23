// Adapt a published patch group to packages/desktop/plugins/review/panel.js.
// The tree and arrows retain the complete order across native document swaps.
const cards = require("./discussion_cards");
const idle = { kind: "idle" };

// Keep only the bookmark and an optional session document. A board document
// shares the "board" navigation owner, so close it before mounting another PR.
function bookmarks(web) {
    const budget = (web ? 32 : 256) * 1024;
    const saved = new Map();
    const identity = (key, r) => JSON.stringify([key, r.directory, r.reference, key === "board" ? null : r.generation]);
    function remove(id) {
        saved.get(id)?.preview?.Close();
        saved.delete(id);
    }
    function forget(key) {
        for (const [id, mark] of saved) if (key == null || mark.key === key) remove(id);
    }
    function keep(key, e, query) {
        const id = identity(key, e);
        if (key === "board") remove(id);
        else forget(key);
        e.remember();
        const picked = e.threads?.picked;
        const path = e.preview.Active() || e.active;
        const preview = key !== "board" && e.preview.Version() && e.groupPaths.includes(path) ? e.preview : null;
        // Only the retained document owns these attachments. Files() preserves
        // the validated patch group order, even if admission split the group.
        const ready = preview ? e.groupPaths.map(p => e.context.get(p) === "ready") : undefined;
        const data = {path, offset: e.preview.SuspendReview() ?? e.resumeOffset, thread: picked?.draft ? undefined : picked?.id,
            query, viewed: [...e.viewed], disclosure: [...e.disclosure], ready, hunk: e.hunk()};
        let text = JSON.stringify(data);
        const fixed = 1024 + (preview ? 4096 : 0) + 3 * (key.length + id.length);
        if (fixed + 3 * text.length > budget) {
            data.viewed = [];
            text = JSON.stringify(data);
        }
        if (fixed + 3 * text.length > budget) {
            data.disclosure = [];
            text = JSON.stringify(data);
        }
        const bytes = fixed + 3 * text.length;
        if (bytes > budget) return;
        let total = bytes;
        for (const mark of saved.values()) total += mark.bytes;
        for (const [old, mark] of saved) {
            if (saved.size < 32 && total <= budget) break;
            total -= mark.bytes;
            remove(old);
        }
        saved.set(id, {key, text, bytes, preview});
        if (preview) e.preview = undefined;
    }
    function take(key, r) {
        const id = identity(key, r);
        const mark = saved.get(id);
        if (!mark) return;
        saved.delete(id);
        const data = JSON.parse(mark.text);
        data.viewed = new Set(data.viewed);
        if (mark.preview?.Version()) data.preview = mark.preview;
        return data;
    }
    return {keep, take, forget};
}

// Keep packages/desktop/plugins/review/panel.js's active file while it is
// listed. If removed, prefer the next surviving file, then the previous one.
function updatedBookmark(e, files, paths) {
    e.remember();
    const active = e.preview?.Active() || e.active;
    const selected = e.paths.indexOf(active), available = new Set(paths);
    let path = available.has(active) ? active : undefined;
    for (let distance = 1; !path && distance < e.paths.length; distance++) {
        const next = e.paths[selected + distance], previous = e.paths[selected - distance];
        if (available.has(next)) path = next;
        else if (available.has(previous)) path = previous;
    }
    const viewed = new Set(files.filter(f => f.unchanged && e.viewed.has(f.path)).map(f => f.path));
    return {path: path || paths[Math.max(0, Math.min(selected, paths.length - 1))], viewed,
        thread: e.threads?.picked?.id, token: e.targetToken};
}

function step(state, event) {
    switch (event.kind) {
        case "read":
            if (state.kind === "reading" && state.job.path === event.job.path) break;
            return [{ kind: "reading", job: event.job }, "start"];
        case "result":
            if (state.kind === "reading" && state.job === event.job) return [idle, "attach"];
            break;
        case "close": return [idle];
    }
    return [state];
}

function attach(e, key, files, live, redraw, current) {
    e.current = current;
    e.hunk = () => {
        const h = e.preview?.ReviewHunk();
        const path = h && e.groupPaths[h.file];
        return path ? {path, count: h.count, digest: h.digest} : undefined;
    };
    const source = new Set(files.filter(f => !f.reason && ["modified", "renamed"].includes(f.status)).map(f => f.path));
    let state = idle;
    const context = e.context = new Map();
    function dispatch(event) {
        const previous = state;
        const [next, effect] = step(previous, event);
        if (previous === next) return;
        state = next;
        if (previous.kind === "reading" && effect !== "attach")
            live.Get()?.cancelContext(key, previous.job.ticket);
        if (effect === "start") task.defer(() => {
            const { job } = next;
            if (state !== next || !current()) return;
            if (!live.Get()?.readContext(key, e.reference, job.ticket, job.path))
                dispatch({ kind: "result", job, result: {kind: "unavailable"} });
        });
        if (effect === "attach") {
            const { job, result } = event;
            if (!current() || job.doc !== e.preview) return;
            const ok = result?.kind === "ready" && job.doc.AttachReviewText(job.path, result.text);
            context.set(job.path, ok ? "ready" : "unavailable");
            redraw();
        }
    }
    function read(path) {
        if (!source.has(path) || !e.groupPaths.includes(path) || context.has(path)) return;
        const job = { path, ticket: JSON.stringify([e.preview.customDiffId, path]), doc: e.preview };
        dispatch({ kind: "read", job });
    }
    e.contextChanged = () => {
        if (state.kind !== "reading") return;
        const { job } = state;
        const result = live.Get()?.contextResult(key, job.ticket);
        if (result?.kind !== "loading") dispatch({ kind: "result", job, result });
    };
    e.contextNotice = (all, expand) => {
        const group = all ? e.groupPaths : [e.active];
        if (expand && state.kind === "idle") {
            const first = source.has(e.active) && !context.has(e.active) ? e.active :
                group.find(path => source.has(path) && !context.has(path));
            if (first) read(first);
        }
        const missing = group.find(path => context.get(path) === "unavailable");
        return missing ? e.env.I18n.T("request.contextUnavailable", {path: missing}) :
            state.kind === "reading" ? e.env.I18n.T("request.contextLoading", {path: state.job.path}) : "";
    };
    e.bindNavigation = (order, previous, next, focus) => {
        e.order = order;
        e.navigate = direction => {
            const target = direction === "next" ? next : previous;
            if (target != null) focus(target);
        };
    };
    e.remember = () => {
        if (!e.preview) return;
        const lost = e.preview.EvictedReview();
        if (lost) {
            e.active = e.groupPaths[lost.file] ?? e.active;
            e.resumeOffset = lost.offset ?? e.resumeOffset;
        } else if (!e.preview.Version()) return;
        const marked = new Set(lost ? lost.viewed.map(i => e.groupPaths[i]) : e.preview.Viewed());
        for (const path of e.groupPaths) {
            if (marked.has(path)) {
                e.viewed.add(path);
            } else e.viewed.delete(path);
        }
        let size = 0;
        for (const path of e.viewed) size += path.length;
        while (e.viewed.size > 1024 || size > 65536) {
            const first = e.viewed.values().next().value;
            size -= first.length;
            e.viewed.delete(first);
        }
    };
    e.pause = () => dispatch({kind: "close"});
    e.close = () => {
        e.pause();
        context.clear();
        // A new patch group has its own native tree even within the same request.
        delete e.env.cache[e.viewKey];
        e.preview?.Close();
    };
    e.renderProps = (file, onAnnotation) => {
        const id = e.preview.customDiffId;
        return {
            diff: e.preview, file, reviewOwner: key,
            reviewPath: e.revealLine ? e.active : undefined,
            revealLine: e.revealLine,
            revealSide: e.revealSide,
            revealToken: e.revealToken,
            onAnnotation(event) {
                if (!current() || id !== e.preview.customDiffId) return;
                if (event.action === "context") return read(event.path);
                if (event.action === "previous" || event.action === "next") return e.navigate(event.action);
                return (onAnnotation || e.onAnnotation)?.(event);
            },
        };
    };
    e.mounted = order => order.filter(path => cards.virtual(path) || e.groupPaths.includes(path));
}

module.exports = { attach, updatedBookmark, bookmarks };
