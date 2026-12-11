const ui = require("@opencode/ui"),
    reviewComments = require("./ext_comments");
function attach(ctx, panel, localEnv) {
    const live = ctx.GetService("Contracts").Use("change-request.review");
    const localFor = ctx.GetService("Store").SessionValue("request-source", { generation: -1 });
    const system = ctx.GetService("System");
    const views = new Map(), bookmarks = new Map();
    let handle;
    const redraw = () => handle?.Refresh();
    const renderComments = reviewComments.attach(ctx, redraw);
    function release(key) {
        const e = views.get(key);
        if (e) {
            e.preview?.Close();
            e.inventory.Close();
            views.delete(key);
        }
    }
    function detach(key) {
        bookmarks.delete(key);
        release(key);
        live.Get()?.release(key);
    }
    function filterSurface() {
        const surface = { editor: ctx.CreateEditor("") };
        surface.editor.Submitted.Connect((query) => {
            const e = views.get(surface.key);
            const path = e?.paths.find((p) => p.toLowerCase().includes(query.toLowerCase()));
            if (path) e.focus(path);
        });
        return surface;
    }
    const boardFilter = filterSurface(),
        sessionFilter = filterSurface();
    function label(r) {
        if (!r.url) return "PR / MR";
        return (
            (r.url.includes("/-/merge_requests/") ? "MR !" : "PR #") +
            (r.url.match(/(\d+)\/?$/)?.[1] || "") +
            " · " +
            r.title
        );
    }
    function showsLocal(key, info) {
        if (info.selection === "local" || info.selection === "request") return info.selection === "local";
        return localFor.Get(key).generation >= (info.generation || 0);
    }
    localEnv.requestChoice = (key) => {
        return (
            live.Get() && ctx.GetService("Server").IsLocal() && {
                label: "MR/PR",
                select() {
                    if (!live.Get()?.info(key)) return live.Get()?.openRequest();
                    live.Get()?.selectSource(key, "request");
                    redraw();
                },
            }
        );
    };
    function localSource(key, mode) {
        live.Get()?.selectSource(key, "local");
        if (mode) panel.setSource(localEnv, key, mode);
        redraw();
    }
    function prepare(key, r, api) {
        let e = views.get(key);
        const surface = key === "board" ? boardFilter : sessionFilter;
        if (surface.key !== key) {
            const previous = views.get(surface.key);
            if (previous) previous.query = surface.editor.Text();
            surface.key = key;
            surface.editor.SetText(e?.query || "");
        }
        const same = e && e.kind === r.kind && e.generation === r.generation && e.url === r.url && e.directory === r.directory;
        if (same && e.inventory.Version() && e.preview?.Version()) return e;
        const mark = bookmarks.get(key);
        const restore = mark && mark.url === r.url && mark.generation === r.generation;
        const selected = same ? e.active : restore ? mark.path : null;
        const query = same ? surface.editor.Text() : restore ? mark.query : "";
        bookmarks.delete(key);
        release(key);
        const files = api.files(key),
            paths = files.map((f) => f.path);
        const added = files.reduce((a, f) => a + f.added, 0),
            removed = files.reduce((a, f) => a + f.removed, 0);
        const env = { ...localEnv, filter: surface.editor, docOrder: [], docs: {}, cache: {}, kindsCache: {} };
        env.filter.SetText(query);
        e = {
            kind: r.kind,
            url: r.url,
            directory: r.directory,
            generation: r.generation,
            paths,
            env,
            inventory: env.Diff.FromPatch(""),
            drawer: reviewComments.collapsed,
            fileRefs: Object.create(null),
        };
        const snapshot = api.snapshot(key);
        snapshot?.files.forEach((f, i) => {
            e.fileRefs[files[i].path] = f;
        });
        function loadFile(path) {
            if (e.active === path) return;
            const patch = live.Get()?.patch(key, path);
            if (patch == null) return;
            e.preview?.Close();
            e.revealLine = undefined;
            e.active = path;
            e.message = null;
            try {
                e.preview = env.Diff.FromPatch(patch);
                if (!patch.includes("\n@@ ")) e.message = "This change has no text hunks.";
            } catch (err) {
                e.message = String(err);
                e.preview = env.Diff.FromPatch("");
            }
            return true;
        }
        e.focus = (path) => {
            if (loadFile(path)) redraw();
        };
        if (paths.length) loadFile(paths.includes(selected) ? selected : paths[0]);
        else e.preview = env.Diff.FromPatch("");
        e.localSources = () => key === "board" ? [] : panel.doc(localEnv, key).Sources();
        e.selectLocal = (mode) => localSource(key, mode);
        e.viewKey = "request:" + key + ":" + r.generation + ":" + r.kind;
        env.docs[e.viewKey] = {
            Files: () => files,
            Tree: () => e.inventory.Tree(),
            Active: () => e.active,
            Status: () => r.kind === "ready" || r.kind === "failed" ? "ready" : "loading",
            Source: () => "custom",
            Sources: () => [],
            Version: () => r.generation,
            Totals: () => ({ files: files.length, added, removed }),
        };
        views.set(key, e);
        return e;
    }
    const iconAction = (key, icon, label, onPress) =>
        ui.iconButton({ key, icon, label, help: label, size: "small", variant: "ghost-muted", onPress });
    function boardBack() {
        return iconAction("board-back", "arrow-left", "Back to requests", () =>
            localEnv.Layout.ClosePanel("review:changes", { sessionId: "board" }));
    }
    function source(view, props) {
        const key = props.sessionId,
            api = live.Get(),
            r = api?.info(key);
        if (!r || (key !== "board" && showsLocal(key, r))) return null;
        if (r.kind === "pinned" && props.active !== false)
            task.defer(() => {
                const current = live.Get();
                if (current?.info(key)?.kind === "pinned" && !showsLocal(key, current.info(key))) current.acquire(key);
            });
        const e = prepare(key, r, api);
        const headerActions = r.kind === "ready" ? [
            iconAction("request-chat", "comment", "Review in chat", () => {
                const snapshot = api.snapshot(key);
                if (
                    !snapshot ||
                    snapshot.url !== r.url ||
                    snapshot.head !== r.head ||
                    snapshot.base !== r.base
                )
                    return;
                localEnv.Layout.NewDraft(
                    r.directory,
                    [
                        "Review " + r.url,
                        "Base: " + r.target + " " + r.baseBranch + " at " + r.base,
                        "Head: " + r.source + " " + r.headBranch + " at " + r.head,
                        "Inspect these revisions without switching the current checkout. Record individual findings with add_review_comment.",
                    ].join("\n"),
                    snapshot,
                );
            }),
        ] : [];
        if (props.placement === "mobile" && key === "board")
            headerActions.unshift(boardBack());
        const requestHeading = r.kind === "ready" ? ui.row({
            key: "review-request-title", role: "link", label: r.title, focusable: true, minW: 0, shrink: true,
            help: [label(r), r.headBranch + " → " + r.baseBranch, r.author && "@" + r.author].filter(Boolean).join("\n"),
            onPress: () => system.OpenExternal(r.url),
        }, [ui.text(r.title, { size: 13, weight: "medium", color: "text-base", fadeOut: true, minW: 0, shrink: true })]) : null;
        const notice = r.unavailableFiles ? localEnv.I18n.T("request.unavailableFiles", { count: r.unavailableFiles }) : null;
        if (r.kind === "failed") e.message = r.message;
        const footer = renderComments(view, key, r, e, api);
        return { ...e.env, request: e, requestHeading, headerActions, footer, notice };
    }
    ctx.Disposing.Connect(() => {
        for (const key of views.keys()) release(key);
    });
    const servers = ctx.GetService("Servers");
    let viewServer = servers.Current();
    ctx.GetService("Sessions").RoutedChanged.Connect((session) => {
        const current = servers.Current();
        if (current === viewServer) {
            for (const [key, e] of views) {
                if (key === "board" || key === session?.id) continue;
                if (bookmarks.size >= 32) bookmarks.delete(bookmarks.keys().next().value);
                bookmarks.set(key, { url: e.url, generation: e.generation, path: e.active,
                    query: sessionFilter.key === key ? sessionFilter.editor.Text() : e.query || "" });
                release(key);
            }
            return;
        }
        bookmarks.clear();
        viewServer = current;
        for (const key of views.keys()) release(key);
    });
    return {
        source,
        emptyBoard(placement) {
            const message = ui.text("Select a pull or merge request.");
            return placement === "mobile" ? ui.row({ align: "center", gap: 8 }, [boardBack(), message]) : message;
        },
        count(key) {
            const api = live.Get(), info = api?.info(key);
            if (key === "board") return api?.files(key).length || 0;
            return info?.kind === "ready" && !showsLocal(key, info) ? api.files(key).length : null;
        },
        release(key) {
            if (key === "board") live.Get()?.closedBoard();
            detach(key);
        },
        bind(h) {
            handle = h;
        },
        selectLocal(key) {
            if (live.Get()?.info(key)) localSource(key);
        },
    };
}
module.exports = { attach };
