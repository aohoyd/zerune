// Fork-specific Git comparisons, discussion ownership and selection handoff.
// The shared Review panel keeps its upstream document cache and render lifecycle.
function attach(ctx, env, panel, refresh) {
    const { I18n, Sessions, Layout } = env;
    const Workspace = ctx.GetService("Workspace");
    const TAB = "changes";
    const continuous = require("./continuous");
    require("./ext_findings").register(ctx);
    env.reading = ctx.GetService("Store").SessionValue("reading", { mode: "single" });
    // A published comparison can be displayed on the page and in chat. Keep
    // its display preferences together without creating a synthetic session.
    const shared = ctx.GetService("Store").Value("request-reading", { mode: "single" });
    env.requestReading = {
        Get: () => shared.Get(),
        Set: (_, value) => shared.Set(value),
    };
    env.comments = ctx.GetService("Comments");
    require("./chat_findings").attach(ctx, env, panel);
    env.forge = require("./forge_comments").attach(ctx, env, refresh);
    env.bases = require("./branch_picker").attach(ctx, refresh, env.forge.select, env.forge.reset);
    env.threads = require("./local_comments").attach(ctx, env, refresh);
    const requests = require("./ext_requests").attach(ctx, panel, env);
    env.Diff.RevealLocal.Connect((sid, path, clearFilter) => {
        if (Sessions.Routed()?.id !== sid) return;
        env.turns.gitSource(sid);
        if (clearFilter) continuous.update(env, sid, "reveal");
        requests.selectLocal(sid);
        env.threads.focusPath(sid,path);
    });
    const drawer = require("./ext_comments");
    let disclosure = drawer.collapsed;
    Sessions.RoutedChanged.Connect(() => { disclosure = drawer.collapsed; });
    env.localFooter = (sid, doc, threads, order) => {
        const session = Sessions.Routed();
        const ui = require("@opencode/ui");
        if (session?.id !== sid) return ui.col({}, []);
        const localCount = threads?.localCount || 0;
        if (!localCount && threads?.byId.size) return ui.col({}, []);
        const expanded = disclosure.kind === "expanded";
        const rows = [ui.divider({ color: "border-base" }), drawer.disclosure(localCount, expanded, () => {
            disclosure = drawer.stepDrawer(disclosure, {kind: "toggle"});
            refresh();
        })];
        if (expanded) {
            function item(c) {
                const focus = () => env.threads.focusThread(sid, c.id, doc);
                const p = c.placement;
                const location = c.file ? c.file + ":" + c.startLine :
                    p.path ? p.path + (p.kind === "line" ? ":" + p.startLine : "") : I18n.T("comments.group");
                const label = I18n.T("rune.review.attachToChat");
                return ui.row({w: "full", align: "center", gap: 4}, [
                    ui.col({grow: 1, minW: 0}, [drawer.commentRow(c.id, location + " · " + (c.file ? c.comment : c.body), focus)]),
                    ui.iconButton({key: "drawer-attach-" + c.id, icon: "ask-ai", size: "small",
                        variant: "ghost-muted", label, help: label, onPress: () => threads.attachToChat(c.id)}),
                ]);
            }
            const items = [];
            for (const path of order) {
                for (const c of threads?.groups.get(path) || []) if (!c.forge) items.push(item(c));
            }
            rows.push(ui.col({ maxH: 180, scrollY: true }, items.length ? items : [
                ui.text(I18n.T("comments.empty"), { size: 12, color: "text-muted", px: 8 }),
            ]));
        }
        return ui.col({ w: "full", px: 8 }, rows);
    };

    ctx.AddMcpTool({
        name: "open_diff",
        description: "Open the Changes diff view in the Zerune side panel, showing Git changes, optionally scoped to a file.",
        inputSchema: {
            type: "object",
            properties: {
                path: { type: "string", description: "Optional file path in Changes to reveal and scroll to." },
                mode: { type: "string", enum: ["branch"], description: "Git changes against the selected base." },
                view: { type: "string", enum: ["unified", "split"], description: "Unified or split diff layout." },
                startLine: { type: "integer", minimum: 1 },
                endLine: { type: "integer", minimum: 1 },
                side: { type: "string", enum: ["old", "new"] },
                comparison: { type: "object", description: "Exact comparison reference from the attached selection." },
                line: { type: "integer", minimum: 1, description: "Optional 1-based line number in the new file to scroll near when 'path' is set." },
            },
            additionalProperties: false,
        },
        async call(args, context) {
            const sid = context.sessionId;
            const mode = args.mode;
            if (mode != null && mode !== "branch") {
                throw new Error(`Invalid diff mode '${mode}'`);
            }
            if (args.view != null && args.view !== "unified" && args.view !== "split") {
                throw new Error(`Invalid diff view '${args.view}'`);
            }
            if (args.startLine != null || args.endLine != null || args.line != null || args.comparison != null) {
                if (!args.path) return {status:"unavailable",reason:"A path is required"};
                const doc = panel.doc(env,sid);
                if (mode && mode !== doc.Source()) return {status:"unavailable",reason:"The requested comparison is not displayed"};
                const path = args.path.startsWith("/") || /^[A-Za-z]:[\\/]/.test(args.path) ? Workspace.Relative(args.path,context.directory) : args.path;
                if (!path) return {status:"unavailable",reason:"Path outside session"};
                const result = await doc.RevealAsync({...args,path});
                if (result.status === "exact") {
                    if (args.view) panel.setStyle(env,args.view);
                }
                return result;
            }
            env.turns.gitSource(sid);
            requests.selectLocal(sid);
            if (args.view) {
                panel.setStyle(env, args.view);
            }
            const doc = panel.doc(env, sid);
            let path = null;
            if (typeof args.path === "string" && args.path !== "") {
                path = Workspace.Relative(args.path, context.directory);
                if (path == null || `/${path}/`.includes("/../")) {
                    throw new Error(`Path '${args.path}' is outside the session folder '${context.directory}'`);
                }
                panel.focus(env, sid, path);
            }
            Layout.OpenPanel(TAB, { sessionId: sid });
            const out = {
                mode: doc.Source(),
                view: args.view || env.style.Get().diffStyle,
            };
            if (path != null) {
                out.path = path;
            }
            return out;
        },
    });

    return {
        requests,
        paths(sid, changed) {
            return continuous.model(env, sid, panel.doc(env, sid), changed).order;
        },
        contract: {
            selection(sid) { return panel.doc(env, sid).Selection(); },
            captureSelection(sid, descriptor) { return panel.doc(env, sid).CaptureSelection(descriptor); },
            reveal(sid, target) { return panel.doc(env, sid).RevealAsync(target); },
            canComment(sid) { return env.threads.available(sid); },
            commentOnFile(sid, file) { return env.threads.addFile(sid, file); },
            focusComment(sid, id) {
                if (!env.threads.focusThread(sid, id, panel.doc(env, sid))) return false;
                env.turns.gitSource(sid);
                requests.selectLocal(sid);
                Layout.OpenPanel(TAB, { sessionId:sid });
                return true;
            },
        },
    };
}

module.exports = { attach };
