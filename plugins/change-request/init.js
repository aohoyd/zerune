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
    let closeBoard;
    function selectSource(key, selection) {
        const record = { ...saved.Get(key) },
            entry = entries.get(scope(key));
        if (selection === "local") comments.ReviewSelect(key, null);
        else if (entry?.state.kind === "ready") comments.ReviewSelect(key, entry.state.snapshot);
        record.selection = selection;
        saved.Set(key, record);
    }
    function publish() {
        contracts.Provide("change-request.review", {
            publishComment,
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
                    title: r.title,
                    author: r.author,
                    source: r.source,
                    target: r.target,
                    headBranch: r.headBranch,
                    baseBranch: r.baseBranch,
                };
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
            back() {
                closeBoard();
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
                entry.state = { kind: "ready", request: r, snapshot };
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
            } catch (e) {
                if (entries.get(scoped) !== entry) return;
                entry.state = { kind: "failed", url, message: String(e) };
            }
            publish();
        });
    }
    closeBoard = board.register(ctx, (directory, url) => {
        if (directory && url) load("board", directory, url, null);
        else {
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
        run: async () => {
            const session = sessions.Routed();
            if (!session || !server.IsLocal()) return;
            const url = await dialog.PromptAsync({
                title: "Open PR or MR",
                placeholder: "Request URL or current branch",
                initial: saved.Get(session.id).url,
                confirmLabel: "Open",
            });
            if (url == null || !server.IsLocal()) return;
            const current = sessions.Routed();
            if (current?.id !== session.id || current.serverId !== session.serverId) return;
            layout.OpenPanel("review:changes", { sessionId: session.id });
            load(current.id, current.directory, url.trim(), null);
        },
    });
    sessions.RoutedChanged.Connect((session) => {
        const current = session && scope(session.id);
        let changed = false;
        for (const key of entries.keys())
            if (key !== current && key !== scope("board")) {
                entries.delete(key);
                changed = true;
            }
        if (changed) publish();
    });
});
