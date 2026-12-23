const ui = require("@opencode/ui"),
    reviewComments = require("./ext_comments");
function attach(ctx, panel, localEnv) {
    const live = ctx.GetService("Contracts").Use("change-request.review");
    const changes = ctx.GetService("Contracts").Use("change-request.changes");
    const localFor = ctx.GetService("Store").SessionValue("request-source", { generation: -1 });
    const system = ctx.GetService("System");
    const views = new Map(), bookmarks = require("./request_document").bookmarks(ctx.GetService("App").Platform === "web");
    let handle;
    const redraw = () => handle?.Refresh();
    const renderComments = reviewComments.attach(ctx, redraw);
    function release(key, retain) {
        const e = views.get(key);
        if (e) {
            views.delete(key);
            if (retain && e.kind === "ready") {
                const surface = key === "board" ? boardFilter : sessionFilter;
                bookmarks.keep(key, e, surface.key === key ? surface.editor.Text() : e.query || "");
            }
            e.close();
        }
    }
    function detach(key) {
        bookmarks.forget(key);
        release(key);
        live.Get()?.release(key);
    }
    const boardFilter = { editor: ctx.CreateEditor("") },
        sessionFilter = { editor: ctx.CreateEditor("") };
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
    function localSource(key) {
        live.Get()?.selectSource(key, "local");
        redraw();
    }
    // Match packages/desktop/plugins/review/panel.js file order. The tree
    // and arrows cover the whole inventory even when the viewer pages it.
    function groups(files, paths) {
        const sizes = new Map(files.map(f => [f.path, f.bytes]));
        const windows = new Map();
        let group = [], total = 0;
        for (const path of paths) {
            const size = sizes.get(path);
            if (group.length === 64 || total + size > 2 * 1024 * 1024) {
                group = [];
                total = 0;
            }
            group.push(path);
            total += size;
            windows.set(path, group);
        }
        return windows;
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
        const same = e && e.kind === r.kind && e.generation === r.generation && e.url === r.url &&
            e.directory === r.directory && e.reference === r.reference;
        if (same && e.preview.Version()) {
            const active = e.preview.Active();
            if (active && active !== e.active) e.visible(active);
            return e;
        }
        if (same) e.remember();
        const mark = same ? {thread: e.threads?.picked?.id, offset: e.resumeOffset, disclosure: e.disclosure} :
            r.kind === "ready" && bookmarks.take(key, r);
        const files = api.files(key),
            paths = require("./kinds").sorted(files.map(f => f.path));
        const update = key === "board" && e && r.previous?.reference === e.reference &&
            r.previous?.generation === e.generation ? require("./request_document").updatedBookmark(e, files, paths) : null;
        const refresh = update && e.url === r.url && e.directory === r.directory &&
            e.base === r.base && e.baseBranch === r.baseBranch && e.headBranch === r.headBranch;
        const hunk = same || refresh ? e.hunk() : !update && mark?.hunk;
        const selected = same ? e.active : update?.path || (key === "board" && r.origin?.path) || mark?.path || r.origin?.path;
        const viewed = same ? e.viewed : update?.viewed || mark?.viewed || new Set();
        const query = same || update ? surface.editor.Text() : mark?.query || "";
        release(key, key === "board" && !same && !update);
        const added = r.additions ?? files.reduce((a, f) => a + f.added, 0),
            removed = r.deletions ?? files.reduce((a, f) => a + f.removed, 0);
        const env = { ...localEnv, reading: localEnv.requestReading, filter: surface.editor, docOrder: [], docs: {}, cache: {}, kindsCache: {} };
        env.filter.SetText(query);
        e = {
            kind: r.kind,
            url: r.url,
            directory: r.directory,
            generation: r.generation,
            reference: r.reference,
            base: r.base,
            baseBranch: r.baseBranch,
            headBranch: r.headBranch,
            paths,
            viewed,
            disclosure: new Map(mark?.disclosure || []),
            env,
            groupPaths: [],
            fileRefs: Object.create(null),
        };
        require("./request_document").attach(e, key, files, live, redraw,
            () => views.get(key) === e && (key !== "board" || !!changes.Get()));
        const snapshot = api.snapshot(key);
        snapshot?.files.forEach((f, i) => {
            e.fileRefs[files[i].path] = f;
        });
        const windows = groups(files, paths);
        const reasons = new Map(files.filter(f => f.reason).map(f => [f.path, f.reason]));
        e.previewable = path => windows.has(path) && !reasons.has(path);
        function message(path, reason) {
            return env.I18n.T("request." + reason, { path, old: e.fileRefs[path]?.oldPath });
        }
        e.notices = order => {
            const notes = [];
            for (const path of order) {
                const reason = reasons.get(path);
                if (reason) notes.push({path, text: message(path, reason),
                    incomplete: reason === "oversized" || reason === "truncated"});
            }
            return notes.length ? notes : undefined;
        };
        function openGroup(path) {
            const group = windows.get(path);
            const patch = live.Get()?.group(key, r.reference, group);
            if (!patch) throw new Error(env.I18n.T("request.unavailable"));
            let doc;
            try {
                doc = env.Diff.FromPatch(patch);
                const parsed = doc.Files();
                if (parsed.length !== group.length || parsed.some((f, i) => f.path !== group[i]))
                    throw new Error(env.I18n.T("request.unavailable"));
                e.preview = doc;
                e.groupPaths = group;
                for (const p of group) if (e.viewed.has(p)) doc.RestoreViewed(p);
            } catch (error) {
                doc?.Close();
                if (group.length < 2) throw error;
                // Dense patches can exceed the native retained-memory budget
                // before reaching the input byte limit. Isolate that range.
                const mid = Math.floor(group.length / 2);
                for (const half of [group.slice(0, mid), group.slice(mid)])
                    for (const item of half) windows.set(item, half);
                openGroup(path);
            }
        }
        e.visible = path => {
            e.revealLine = undefined;
            e.active = path;
            const reason = reasons.get(path);
            e.message = reason ? message(path, reason) : null;
        };
        function loadFile(path) {
            if (require("./discussion_cards").virtual(path)) {
                e.visible(path);
                e.preview.Focus(path);
                return true;
            }
            if (!windows.has(path)) return;
            e.visible(path);
            if (windows.get(path) !== e.groupPaths || !e.preview?.Version()) {
                e.remember();
                e.close();
                try {
                    openGroup(path);
                } catch (error) {
                    e.groupPaths = [];
                    e.preview = env.Diff.FromFiles([{ path }]);
                    e.message = String(error);
                    return true;
                }
            }
            e.preview.Focus(path);
            return true;
        }
        e.loadFile = loadFile;
        e.focus = (path) => {
            if (views.get(key) === e && loadFile(path)) {
                e.resetThread?.();
                e.preview.PickReview(path);
                redraw();
            }
        };
        if (mark?.preview && selected === mark.path && windows.has(selected)) {
            e.preview = mark.preview;
            e.groupPaths = mark.preview.Files().map(f => f.path);
            e.groupPaths.forEach((path, i) => {
                windows.set(path, e.groupPaths);
                if (mark.ready[i]) e.context.set(path, "ready");
            });
            e.visible(selected);
        } else {
            mark?.preview?.Close();
            if (paths.length) loadFile(paths.includes(selected) ? selected : paths[0]);
            else e.preview = env.Diff.FromFiles([]);
            if (hunk && e.groupPaths.includes(hunk.path))
                e.preview.RestoreReviewHunk(hunk.path, hunk.count, hunk.digest);
        }
        if (update) {
            e.targetToken = update.token;
            e.selectedThread = update.thread;
        } else if (mark) {
            e.selectedThread = mark.thread;
            e.resumeOffset = r.resumeOffset ?? mark.offset;
        } else if (r.origin && r.origin.reference === r.reference) {
            e.resumeThread = r.origin.thread;
            if (r.origin.line && e.active === r.origin.path) {
                e.revealLine = r.origin.line;
                e.revealSide = r.origin.side;
                e.revealToken = 1;
            }
        }
        e.localSources = () => key === "board" || r.draft || r.kind === "pinned" ? [] : panel.doc(localEnv, key).Sources();
        e.selectLocal = () => localSource(key);
        e.viewKey = "request:" + key + ":" + r.generation + ":" + r.kind + ":" + (r.reference || r.url);
        env.docs[e.viewKey] = {
            Files: () => files,
            Tree: () => e.preview.Tree(),
            Focus: e.focus,
            Active: () => e.active,
            Status: () => r.kind === "ready" || r.kind === "failed" ? "ready" : "loading",
            Source: () => "custom",
            Sources: () => [],
            Version: () => e.preview.customDiffId,
            Totals: () => ({ files: Math.max(r.changedFiles || 0, files.length + (r.unavailableFiles || 0)), added, removed }),
        };
        views.set(key, e);
        return e;
    }
    live.Changed.Connect(() => {
        for (const e of views.values()) e.contextChanged();
        if (views.has("board") && !live.Get()?.info("board")) release("board", true);
    });
    changes.Changed.Connect(() => {
        if (!changes.Get()) {
            const board = views.get("board");
            board?.pause();
            if (board) {
                board.remember();
                board.resumeOffset = board.preview.SuspendReview() ?? board.resumeOffset;
            }
        }
    });
    function source(view, props) {
        const key = props.sessionId,
            api = live.Get(),
            r = api?.info(key);
        if (!r || (key !== "board" && showsLocal(key, r))) {
            release(key, !!r);
            return null;
        }
        if (key !== "board" && localEnv.Sessions.Routed()?.id === key) localEnv.bases.reset();
        if (r.kind === "pinned" && props.active !== false)
            task.defer(() => {
                const current = live.Get();
                if (current?.info(key)?.kind === "pinned" && !showsLocal(key, current.info(key))) current.acquire(key);
            });
        const e = prepare(key, r, api);
        const requestHeading = key !== "board" && r.kind === "ready" ? ui.row({
            key: "review-request-title", role: "link", label: r.title, focusable: true, minW: 0, shrink: true,
            help: [label(r), r.headBranch + " → " + r.baseBranch, r.author && "@" + r.author].filter(Boolean).join("\n"),
            onPress: () => system.OpenExternal(r.url),
        }, [ui.text(r.title, { size: 13, weight: "medium", color: "text-base", fadeOut: true, minW: 0, shrink: true })]) : null;
        const notice = [
            r.incomplete && localEnv.I18n.T("request.incomplete", { shown: e.paths.length, total: r.changedFiles ?? "?" }),
            r.unavailableFiles && localEnv.I18n.T("request.unavailableFiles", { count: r.unavailableFiles }),
        ].filter(Boolean).join(" ");
        if (!e.paths.length && notice) e.message = localEnv.I18n.T("request.unavailable");
        if (r.kind === "failed") e.message = r.message;
        const footer = renderComments(view, key, r, e, api);
        const back = r.origin && key !== "board" ? ui.row({
            w: "full", align: "center", h: 36, px: 8, gap: 8,
        }, [
            ui.button({key: "review-back-pr", icon: "arrow-left", text: localEnv.I18n.T("request.back"),
                size: "small", variant: "ghost", onPress: () => live.Get()?.back(key)}),
            ui.text(r.origin.reference, {size: 12, grow: 1, minW: 0, truncate: true, color: "text-weak"}),
        ]) : null;
        return { ...e.env, request: e, requestHeading, footer, notice, back };
    }
    ctx.Disposing.Connect(() => {
        for (const key of views.keys()) release(key);
        bookmarks.forget();
    });
    const servers = ctx.GetService("Servers");
    let viewServer = servers.Current();
    ctx.GetService("Sessions").RoutedChanged.Connect((session) => {
        const current = servers.Current();
        if (current === viewServer) {
            for (const key of views.keys()) {
                if (key === "board" || key === session?.id) continue;
                release(key, true);
            }
            return;
        }
        bookmarks.forget();
        viewServer = current;
        for (const key of views.keys()) release(key);
    });
    return {
        source,
        hostedGeneration(key) {
            const info = live.Get()?.info(key);
            return info && !showsLocal(key, info) ? info.generation ?? 0 : null;
        },
        suspend(key) {
            release(key, true);
        },
        count(key) {
            const api = live.Get(), info = api?.info(key);
            if (info?.kind !== "ready") return key === "board" ? 0 : null;
            if (key !== "board" && showsLocal(key, info)) return null;
            return info.changedFiles ?? (api.files(key).length + (info.unavailableFiles || 0));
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
