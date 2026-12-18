const plugin = require("@opencode/plugin");
const provider = require("./provider");
const board = require("./board");
const comparison = require("./snapshot");
module.exports = plugin.defineWindow((ctx) => {
    const publishComment = require("./publish_comment").attach(ctx);
    const comments = ctx.GetService("Comments"),
        contracts = ctx.GetService("Contracts"),
        process = ctx.GetService("Process");
    const layout = ctx.GetService("Layout"),
        sessions = ctx.GetService("Sessions"),
        server = ctx.GetService("Server");
    const servers = ctx.GetService("Servers"),
        dialog = ctx.GetService("Dialog");
    const saved = ctx
        .GetService("Store")
        .SessionValue("request", { url: "", head: "", base: "", generation: 0, title: "", selection: "legacy" });
    const suspended = comparison.suspended(ctx.GetService("App").Platform === "web");
    const entries = new Map(),
        scope = (key) => (servers.Current() || "local") + "\0" + key;
    const changed = ctx.GetService("Store").Memory("drafts", null);
    changed.Changed.Connect(notice => entries.get(scope("board"))?.drafts?.load(notice));
    async function openRequest() {
        const session = sessions.Routed();
        if (!session || !server.IsLocal()) return;
        const url = await dialog.PromptAsync({
            title: "Open PR or MR",
            placeholder: "PR/MR URL or source branch (blank for current branch)",
            initial: saved.Get(session.id).url,
            confirmLabel: "Open",
        });
        if (url == null || !server.IsLocal()) return;
        const current = sessions.Routed();
        if (current?.id !== session.id || current.serverId !== session.serverId) return;
        if (!["selected", "visible"].includes(layout.PanelState("review:changes", session.id)))
            layout.OpenPanel("review:changes", { sessionId: session.id });
        load(current.id, current.directory, url.trim(), null);
    }
    let page;
    function reviewingGit(sid) {
        const record = saved.Get(sid);
        return record.selection !== "request" || (!record.url && !entries.has(scope(sid)));
    }
    const { dropSession, ...overlay } = require("./overlay").attach(ctx, publish, reviewingGit);
    function selectSource(key, selection) {
        const record = { ...saved.Get(key) },
            entry = entries.get(scope(key));
        if (selection === "local") {
            comments.ReviewSelect(key, null);
            if (entry?.state.kind === "ready") discard(scope(key), true);
        }
        else {
            // Invalidate publication immediately, before Review renders the hosted source.
            dropSession(key);
            if (entry?.state.kind === "ready") comments.ReviewSelect(key, entry.state.snapshot);
        }
        record.selection = selection;
        saved.Set(key, record);
    }
    function publish() {
        contracts.Provide("change-request.review", {
            ...overlay,
            publishComment,
            openRequest,
            selectSource(key, selection) {
                if (key === "board" || !["local", "request"].includes(selection)) return;
                selectSource(key, selection);
                publish();
            },
            info(key) {
                let record = key === "board" ? null : saved.Get(key);
                if (record && !record.url) {
                    const bound = comments.ReviewContext(key);
                    if (bound) record = { ...bound, title: bound.url, generation: 0, selection: "request" };
                }
                const entry = entries.get(scope(key)),
                    selection = record?.selection;
                if (!entry)
                    return record?.url
                        ? {
                              kind: "pinned",
                              url: record.url,
                              title: record.title || "",
                              generation: record.generation,
                              selection,
                          }
                        : null;
                const s = entry.state,
                    common = { kind: s.kind, generation: entry.generation, directory: entry.directory, selection,
                        origin: entry.origin, draft: entry.draft, resumeOffset: entry.resumeOffset };
                if (s.kind !== "ready") return { ...common, url: s.url, message: s.message };
                const r = s.request;
                return {
                    ...common,
                    url: r.url,
                    head: r.head,
                    base: r.base,
                    reference: s.reference,
                    previous: entry.previous,
                    changedFiles: r.changedFiles,
                    incomplete: r.incomplete,
                    additions: r.additions,
                    deletions: r.deletions,
                    unavailableFiles: r.unavailableFiles,
                    discussionState: s.discussions.kind,
                    discussionGeneration: s.discussions.generation,
                    draftRevision: entry.drafts?.read()?.data.revision,
                    discussionError: s.discussions.kind === "failed" ? s.discussions.message : undefined,
                    title: r.title,
                    author: r.author,
                    source: r.source,
                    target: r.target,
                    open: r.open,
                    headBranch: r.headBranch,
                    baseBranch: r.baseBranch,
                };
            },
            discussions(key) {
                const discussions = entries.get(scope(key))?.state.discussions;
                return discussions?.records || [];
            },
            retryDiscussions(key, reference) {
                const entry = entries.get(scope(key));
                if (entry?.state.kind === "ready" && entry.state.reference === reference)
                    entry.dispatch({kind: "retryDiscussions"});
            },
            snapshot(key) {
                return entries.get(scope(key))?.state.snapshot || null;
            },
            files(key) {
                const entry = entries.get(scope(key));
                return entry?.state.request?.inventory.map(({ path, status, added, removed, bytes, reason }) =>
                    ({ path, status, added, removed, bytes, reason, unchanged: entry.unchanged?.has(path) })) || [];
            },
            group(key, reference, paths) {
                return comparison.group(entries.get(scope(key))?.state, reference, paths);
            },
            readContext(key, reference, ticket, path) {
                const entry = entries.get(scope(key));
                if (!entry || entry.state.kind !== "ready" || entry.state.reference !== reference) return false;
                if (!entry.context) entry.context = require("./request_context").attach(process, entry, publish);
                return entry.context.read(ticket, path);
            },
            contextResult(key, ticket) {
                return entries.get(scope(key))?.context?.result(ticket);
            },
            cancelContext(key, ticket) {
                entries.get(scope(key))?.context?.cancel(ticket);
            },
            patch(key, path) {
                return entries.get(scope(key))?.state.request?.patches[path] ?? null;
            },
            acquire(key) {
                if (key === "board" || entries.has(scope(key))) return;
                const session = sessions.Routed();
                if (!server.IsLocal()) return;
                const mark = JSON.parse(comments.ReviewBookmark(key) || "null");
                if (mark) {
                    const bound = comments.ReviewContext(key);
                    if (bound?.reference !== mark.reference) return;
                    const board = entries.get(scope("board"));
                    const match = board?.directory === mark.directory && board.state.reference === bound.reference;
                    for (const id of entries.keys()) if (id !== scope("board")) discard(id, true);
                    load(key, mark.directory, bound.url, bound, null, null, match ?
                        {request: board.state.request, discussions: board.state.discussions} : null, mark);
                    return;
                }
                if (
                    session?.id !== key ||
                    !server.IsLocal() ||
                    !["selected", "visible"].includes(layout.PanelState("review:changes", key))
                )
                    return;
                const pin = saved.Get(key);
                if (pin.url) load(key, session.directory, pin.url, pin);
                else {
                    const bound = comments.ReviewContext(key);
                    if (bound) load(key, session.directory, bound.url, { ...bound, generation: 0 });
                }
            },
            release(key) {
                if (key !== "board" && discard(scope(key))) publish();
            },
            closedBoard() {
                page.close();
                suspended.forget(scope("board"));
            },
            back(key) {
                const mark = JSON.parse(comments.ReviewBookmark(key) || "null");
                const entry = entries.get(scope(key));
                if (!mark || entry?.origin?.reference !== mark.reference || !server.IsLocal() || !page.resume(mark)) {
                    ctx.GetService("Toast").Error(ctx.GetService("I18n").T("handoff.stale"));
                    return;
                }
                ctx.GetService("Commands").Run("pull-requests.open");
            },
        });
    }
    function discard(scoped, retain) {
        if (!retain && scoped !== scope("board")) suspended.forget(scoped);
        const entry = entries.get(scoped);
        if (!entry) return false;
        entries.delete(scoped);
        entry.privateView?.Withdraw();
        entry.reader.cancel();
        entry.context?.cancel();
        if (retain) {
            const position = entry.item && JSON.parse(comments.ReviewBookmark() || "{}");
            suspended.keep(entry.prepared, position?.offset);
        }
        return true;
    }
    function load(key, directory, url, pin, reader, report, replacement, mark, item) {
        const scoped = scope(key),
            serial = Math.max(
                entries.get(scoped)?.generation || 0,
                key === "board" ? 0 : saved.Get(key).generation || 0,
            );
        const origin = mark ? {path: mark.path, thread: mark.thread?.startsWith("draft-") ? null : mark.thread,
            line: mark.line, side: mark.side,
            reference: mark.reference, offset: mark.offset} : undefined;
        if (!replacement) replacement = suspended.take(scoped, directory, url, pin, item);
        const entry = { state: { kind: "loading", url }, directory, item, generation: pin ? serial : serial + 1,
            resumeOffset: mark ? undefined : replacement?.resumeOffset,
            origin, draft: !!mark && key !== "board" && sessions.Routed()?.id !== key,
            previous: replacement?.previous, unchanged: replacement?.unchanged };
        discard(scoped);
        const current = () => entries.get(scoped) === entry && scope(key) === scoped;
        entry.reader = reader || require("./detail").reader(process, current);
        entries.set(scoped, entry);
        if (pin && key !== "board") dropSession(key);
        if (key !== "board" && !pin) {
            comments.ReviewSelect(key, null);
            selectSource(key, "request");
        }
        if (!replacement) publish();
        function dispatch(event) {
            if (!current()) return;
            const [next, effect] = comparison.step(entry.state, event);
            if (next === entry.state) return;
            if (event.kind === "loaded" && key !== "board") {
                const r = event.request;
                const selection = mark ? "request" : saved.Get(key).selection || "legacy";
                if (selection !== "local" && (!event.resumed || comments.ReviewContext(key)?.reference !== next.reference))
                    comments.ReviewSelect(key, next.snapshot);
                if (!event.resumed) saved.Set(key, {
                    url: r.url, head: r.head, base: r.base,
                    generation: entry.generation, title: r.title, selection,
                });
            }
            entry.state = next;
            if (event.kind === "loaded" || (event.kind === "discussions" && next.discussions.kind === "ready"))
                entry.prepared = suspended.prepare(scoped, entry, event.prepared);
            if (event.kind === "loaded" && key === "board") {
                entry.revision = comparison.revisions(entry, current, effect => {
                    if (effect === "overview") entry.prepared = suspended.prepare(scoped, entry);
                    report({kind: "revision"});
                }, request => {
                    // Install a fresh reader, draft owner and context manager together.
                    load(key, directory, request.url, null, null, report, {
                        request, previous: {reference: next.reference, generation: entry.generation},
                        unchanged: new Set(comparison.unchanged(next.request, request)),
                    }, null, item);
                }, id => ctx.GetService("I18n").T("detail." + id));
                entry.drafts = require("./drafts").attach(ctx, entry, current, () => {
                    report({kind: "drafts"});
                    publish();
                }, changed);
                entry.submit = require("./submit").attach(ctx, entry, event => {
                    if (current()) report(event);
                });
                entry.handoff = require("./handoff").attach(ctx, entry, current, report);
                entry.privateView = contracts.Provide("change-request.drafts", {
                    view(reference) {
                        return current() && entry.state.reference === reference ? entry.drafts.view().records : [];
                    },
                    act(reference, event) {
                        if (!current() || entry.state.reference !== reference) return;
                        if (event.kind === "inline") task.spawn(() => entry.handoff.gutter(event));
                        else if (event.kind === "discuss") report({kind: "ask", thread: event.id});
                        else if (event.kind === "focus") entry.handoff.track(event);
                        else entry.drafts.act(event);
                    },
                });
            }
            report?.({ ...event, revision: entry.revision, drafts: entry.drafts, submit: entry.submit, handoff: entry.handoff,
                discussions: next.discussions, retry: () => dispatch({ kind: "retryDiscussions" }) });
            publish();
            if (event.kind === "loaded") entry.drafts?.load();
            if (effect === "discussions") task.spawn(async () => {
                let result;
                try {
                    const records = await require("./discussions").load(entry.reader, directory, next.request, next.snapshot, "snapshot");
                    result = { kind: "ready", records, generation: ctx.GetService("System").RandomId() };
                } catch (error) {
                    result = { kind: "failed", message: String(error) };
                }
                dispatch({ kind: "discussions", result });
            });
        }
        entry.dispatch = dispatch;
        if (replacement) return dispatch({kind: "loaded", request: replacement.request,
            snapshot: replacement.snapshot, prepared: replacement.prepared,
            discussions: replacement.discussions, resumed: replacement.kind === "suspended"});
        task.spawn(async () => {
            try {
                const request = await provider.load(entry.reader, directory, url, { pin, overview: key === "board" });
                dispatch({ kind: "loaded", request });
            } catch (error) {
                dispatch({ kind: "failed", message: String(error) });
            }
        });
    }
    page = board.register(ctx,
        (directory, item, reader, report, mark) =>
            load("board", directory, item.url, mark?.pin, reader, report, null, mark, item),
        () => {
            if (discard(scope("board"), true)) publish();
        },
    );
    publish();
    ctx.AddCommand({
        id: "open",
        title: "Open PR or MR",
        section: "session",
        requiresSession: true,
        enabled: () => server.IsLocal(),
        run: openRequest,
    });
    ctx.Disposing.Connect(() => {
        for (const key of entries.keys()) discard(key);
        suspended.clear();
    });
    let reviewServer = servers.Current();
    sessions.RoutedChanged.Connect((session) => {
        const current = servers.Current();
        if (current !== reviewServer) {
            reviewServer = current;
            page.close();
            for (const key of entries.keys()) discard(key);
            suspended.clear();
            publish();
        }
        // Unmount foreground work before resuming the exact saved comparison.
        const active = session && scope(session.id);
        const pageKey = scope("board");
        let changed = false;
        for (const key of entries.keys()) {
            if (key !== pageKey && (key !== active || entries.get(key).directory !== session.directory))
                changed = discard(key, key !== active) || changed;
        }
        if (changed) publish();
        if (!session) return;
        if (comments.ReviewBookmark(session.id) && !layout.Narrow() &&
            !["selected", "visible"].includes(layout.PanelState("review:changes", session.id)))
            layout.OpenPanel("review:changes", {sessionId: session.id});
        if (!entries.has(active) && server.IsLocal() &&
            ["selected", "visible"].includes(layout.PanelState("review:changes", session.id))) {
            const pin = saved.Get(session.id);
            const mark = comments.ReviewBookmark(session.id);
            const target = mark ? comments.ReviewContext(session.id) : pin;
            if (target?.url && pin.selection !== "local") {
                const cached = suspended.take(active, session.directory, target.url, target);
                if (cached) load(session.id, session.directory, target.url, target, null, null, cached,
                    mark && JSON.parse(mark));
            }
        }
        const entry = entries.get(active);
        if (entry?.state.kind !== "ready" || saved.Get(session.id).selection === "local") return;
        const snapshot = entry.state.snapshot,
            bound = comments.ReviewContext(session.id);
        if (bound?.url !== snapshot.url || bound.head !== snapshot.head || bound.base !== snapshot.base)
            comments.ReviewSelect(session.id, snapshot);
    });
});
