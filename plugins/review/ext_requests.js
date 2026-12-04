const ui = require("@opencode/ui"),
    reviewComments = require("./ext_comments");
function attach(ctx, panel, localEnv) {
    const live = ctx.GetService("Contracts").Use("change-request.review");
    const localFor = ctx.GetService("Store").SessionValue("request-source", { generation: -1 });
    const system = ctx.GetService("System");
    const views = new Map(),
        unavailable = new Map();
    let handle, board;
    const redraw = () => {
        handle?.Refresh();
        board?.Refresh();
    };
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
        const info = live.Get()?.info(key);
        return (
            info && {
                label: label(info),
                select() {
                    live.Get()?.selectSource(key, "request");
                    redraw();
                },
            }
        );
    };
    function localSource(key, mode) {
        live.Get()?.selectSource(key, "local");
        if (mode) panel.setSource(localEnv, key, mode);
        detach(key);
        redraw();
    }
    function prepare(key, r, api) {
        let e = views.get(key);
        if (e && e.generation === r.generation && e.url === r.url && e.directory === r.directory) return e;
        release(key);
        const files = api.files(key),
            paths = files.map((f) => f.path);
        const added = files.reduce((a, f) => a + f.added, 0),
            removed = files.reduce((a, f) => a + f.removed, 0);
        const surface = key === "board" ? boardFilter : sessionFilter;
        surface.key = key;
        const env = { ...localEnv, filter: surface.editor, docs: {}, cache: {}, kindsCache: {} };
        env.filter.SetText("");
        e = {
            url: r.url,
            directory: r.directory,
            generation: r.generation,
            paths,
            env,
            inventory: env.Diff.FromPatch(""),
            history: "collapsed",
            fileRefs: Object.create(null),
        };
        const snapshot = api.snapshot(key);
        snapshot?.files.forEach((f, i) => {
            e.fileRefs[files[i].path] = f;
        });
        views.set(key, e);
        env.request = e;
        e.focus = (path) => {
            if (e.active === path) return;
            const patch = live.Get()?.patch(key, path);
            if (patch == null) return;
            e.preview?.Close();
            e.active = path;
            e.message = null;
            try {
                e.preview = env.Diff.FromPatch(patch);
                if (!patch.includes("\n@@ ")) e.message = "This change has no text hunks.";
            } catch (err) {
                e.message = String(err);
                e.preview = env.Diff.FromPatch("");
            }
            redraw();
        };
        if (paths.length) e.focus(paths[0]);
        else e.preview = env.Diff.FromPatch("");
        e.title = (view, anchor) =>
            key === "board"
                ? ui.text("Changed files", { size: 13, weight: "medium" })
                : ui.button({
                      key: anchor,
                      size: "small",
                      variant: "ghost",
                      text: label(r),
                      onPress: async () => {
                          const names = { git: "Uncommitted changes", branch: "Branch changes", turn: "Last turn" };
                          const items = [
                              { id: "request", title: label(r), checked: true },
                              ...panel
                                  .doc(localEnv, key)
                                  .Sources()
                                  .map((id) => ({ id, title: names[id] })),
                          ];
                          const pick = await env.Menu.OpenAsync({ anchorKey: anchor, items });
                          if (pick && pick !== "request") localSource(key, pick);
                      },
                  });
        e.viewKey = "request:" + key + ":" + r.generation;
        env.docs[e.viewKey] = {
            Files: () => files,
            Tree: () => e.inventory.Tree(),
            Active: () => e.active,
            Status: () => "ready",
            Source: () => "custom",
            Sources: () => [],
            Version: () => r.generation,
            Totals: () => ({ files: files.length, added, removed }),
        };
        return e;
    }
    function render(view, props) {
        const key = props.sessionId,
            api = live.Get(),
            r = api?.info(key);
        if (!r || (key !== "board" && showsLocal(key, r))) {
            release(key);
            return null;
        }
        const children = [],
            action = (key, text, onPress) => ui.button({ key, text, size: "small", variant: "ghost", onPress });
        if (key === "board")
            children.push(ui.row({ px: 8 }, [action("board-back", "Back to requests", () => live.Get()?.back())]));
        if (r.kind !== "ready") {
            release(key);
            if (r.kind === "pinned" && props.active !== false)
                task.defer(() => {
                    const current = live.Get(),
                        info = current?.info(key);
                    if (info?.kind === "pinned" && !showsLocal(key, info)) current.acquire(key);
                });
            children.push(ui.text(r.message || "Loading request…", { pad: 12, wrap: true }));
            if (key !== "board" && r.url) {
                let e = unavailable.get(key);
                if (e?.url !== r.url) {
                    e = { url: r.url, history: "collapsed" };
                    unavailable.set(key, e);
                }
                children.push(renderComments(view, key, r, e, api));
            }
            if (key !== "board") children.push(action("local-review", "Local changes", () => localSource(key)));
        } else {
            unavailable.delete(key);
            const e = prepare(key, r, api);
            children.push(
                ui.col({ px: 16, py: 8, gap: 4 }, [
                    ui.text(r.title, { size: 15, weight: "medium", wrap: true }),
                    ui.text(r.headBranch + " → " + r.baseBranch, { size: 12, color: "text-weak", truncate: true }),
                    ui.row({ gap: 6 }, [
                        action("request-forge", "Open on forge", () => system.OpenExternal(r.url)),
                        action("request-chat", "Review in chat", () => {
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
                    ]),
                ]),
            );
            if (r.unavailableFiles)
                children.push(ui.text(localEnv.I18n.T("request.unavailableFiles", { count: r.unavailableFiles }), {
                    px: 16, wrap: true, color: "text-weak",
                }));
            if (key !== "board") children.push(renderComments(view, key, r, e, api));
            children.push(
                ui.col({ grow: 1, minH: 0, w: "full" }, [
                    panel.wide(e.env, view, { sessionId: e.viewKey, width: props.width }),
                ]),
            );
        }
        return ui.col({ w: "full", h: "full" }, children);
    }
    board = ctx.AddSlot({
        id: "request-detail",
        at: "pull-requests.main",
        render: (view, props) => render(view, { sessionId: "board", width: props.width || 800 }),
    });
    ctx.Disposing.Connect(() => {
        for (const key of views.keys()) release(key);
    });
    ctx.GetService("Sessions").RoutedChanged.Connect((session) => {
        unavailable.clear();
        for (const key of views.keys()) if (key !== "board" && session?.id !== key) release(key);
    });
    return {
        render,
        release: detach,
        bind(h) {
            handle = h;
        },
        selectLocal(key) {
            if (live.Get()?.info(key)) localSource(key);
        },
    };
}
module.exports = { attach };
