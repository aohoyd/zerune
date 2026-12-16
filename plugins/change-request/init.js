const plugin = require("@opencode/plugin");
const provider = require("./provider");
const board = require("./board");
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
    const entries = new Map(),
        scope = (key) => (servers.Current() || "local") + "\0" + key;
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
    let closeBoard;
    function reviewingGit(sid) {
        const record = saved.Get(sid);
        return record.selection !== "request" || (!record.url && !entries.has(scope(sid)));
    }
    const { dropSession, ...overlay } = require("./overlay").attach(ctx, publish, reviewingGit);
    function selectSource(key, selection) {
        const record = { ...saved.Get(key) },
            entry = entries.get(scope(key));
        if (selection === "local") comments.ReviewSelect(key, null);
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
                    common = { kind: s.kind, generation: entry.generation, directory: entry.directory, selection };
                if (s.kind !== "ready") return { ...common, url: s.url, message: s.message };
                const r = s.request;
                return {
                    ...common,
                    url: r.url,
                    head: r.head,
                    base: r.base,
                    reference: r.url + "@" + r.base + ".." + r.head,
                    unavailableFiles: r.unavailableFiles,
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
                return discussions?.kind === "ready" ? discussions.records : [];
            },
            snapshot(key) {
                return entries.get(scope(key))?.state.snapshot || null;
            },
            files(key) {
                return entries.get(scope(key))?.state.request?.inventory || [];
            },
            patch(key, path) {
                return entries.get(scope(key))?.state.request?.patches[path] ?? null;
            },
            acquire(key) {
                if (key === "board" || entries.has(scope(key))) return;
                const session = sessions.Routed();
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
                if (key !== "board" && entries.delete(scope(key))) publish();
            },
            closedBoard() {
                entries.delete(scope("board"));
                closeBoard();
                publish();
            },
        });
    }
    function load(key, directory, url, pin) {
        const scoped = scope(key),
            serial = Math.max(
                entries.get(scoped)?.generation || 0,
                key === "board" ? 0 : saved.Get(key).generation || 0,
            );
        const entry = { state: { kind: "loading", url }, directory, generation: pin ? serial : serial + 1 };
        entries.set(scoped, entry);
        if (pin && key !== "board") dropSession(key);
        if (key !== "board" && !pin) {
            comments.ReviewSelect(key, null);
            selectSource(key, "request");
        }
        publish();
        task.spawn(async () => {
            try {
                const r = await provider.load(process, directory, url);
                if (entries.get(scoped) !== entry) return;
                if (pin && (r.head !== pin.head || r.base !== pin.base))
                    throw new Error("The request changed. Use Open PR or MR to review the latest revision.");
                const snapshot = provider.snapshot(r);
                entry.state = { kind: "ready", request: r, snapshot, discussions: { kind: "loading" } };
                if (key !== "board" && scope(key) === scoped) {
                    const selection = saved.Get(key).selection || "legacy";
                    if (selection !== "local") comments.ReviewSelect(key, snapshot);
                    saved.Set(key, {
                        url: r.url,
                        head: r.head,
                        base: r.base,
                        generation: entry.generation,
                        title: r.title,
                        selection,
                    });
                }
                publish();
                let result;
                try {
                    const discussions = await require("./discussions").load(process, directory, r, snapshot);
                    result = { kind: "ready", records: discussions };
                } catch (error) {
                    result = { kind: "failed", message: String(error) };
                }
                if (entries.get(scoped) !== entry) return;
                entry.state.discussions = result;
            } catch (e) {
                if (entries.get(scoped) !== entry) return;
                entry.state = { kind: "failed", url, message: String(e) };
            }
            publish();
        });
    }
    closeBoard = board.register(ctx, (directory, url) => {
        if (directory && url) {
            load("board", directory, url, null);
            layout.OpenPanel("review:changes", { sessionId: "board", pane: "side" });
        }
        else {
            if (entries.has(scope("board"))) layout.ClosePanel("review:changes", { sessionId: "board" });
            entries.delete(scope("board"));
            publish();
        }
    });
    publish();
    ctx.AddCommand({
        id: "open",
        title: "Open PR or MR",
        section: "session",
        requiresSession: true,
        enabled: () => server.IsLocal(),
        run: openRequest,
    });
    let reviewServer = servers.Current();
    sessions.RoutedChanged.Connect((session) => {
        const current = servers.Current();
        if (current !== reviewServer) {
            reviewServer = current;
            for (const key of entries.keys())
                if (!key.endsWith("\0board")) entries.delete(key);
            publish();
        }
        if (!session) return;
        const entry = entries.get(scope(session.id));
        if (entry?.state.kind !== "ready" || saved.Get(session.id).selection === "local") return;
        const snapshot = entry.state.snapshot,
            bound = comments.ReviewContext(session.id);
        if (bound?.url !== snapshot.url || bound.head !== snapshot.head || bound.base !== snapshot.base)
            comments.ReviewSelect(session.id, snapshot);
    });
});
