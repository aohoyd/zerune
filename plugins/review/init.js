// Desktop's built-in review plugin (`packages/gui-plugins/src/review`): the Review tab of a
// session's side region (its title the count of changed files), its narrow window's Changes
// view, Open review (Ctrl+Alt+R, ⌃⌘R on macOS) and the + menu's Review row, the `open_diff` MCP
// tool, and the `review.changes` and `review.details` contracts the Files tree and the session
// details read. The changes themselves come from the host's diff engine (`Diff`).

const plugin = require("@opencode/plugin");

let _kinds = null;
function getKinds() {
    return _kinds || (_kinds = require("./kinds"));
}

let _panel = null;
function getPanel() {
    return _panel || (_panel = require("./panel"));
}

// The tab's id: its key is `review:changes`, as Desktop's.
const TAB = "changes";

module.exports = plugin.defineWindow((ctx) => {
    require("./ext_findings").register(ctx);
    const I18n = ctx.GetService("I18n");
    const Sessions = ctx.GetService("Sessions");
    const Layout = ctx.GetService("Layout");
    const Store = ctx.GetService("Store");
    const Contracts = ctx.GetService("Contracts");
    const App = ctx.GetService("App");
    const Workspace = ctx.GetService("Workspace");
    const initialRouted = Sessions.Routed();
    const env = {
        I18n,
        Sessions,
        Diff: ctx.GetService("Diff"),
        Layout,
        Menu: ctx.GetService("Menu"),
        Theme: ctx.GetService("Theme"),
        menuTrigger: true,
        routedId: initialRouted != null ? initialRouted.id : null,
        docs: {},
        docOrder: [],
        cache: {},
        filter: ctx.CreateEditor(""),
        // Desktop's `layout` review style (split) and `review-panel-v2` expand mode (collapse).
        style: Store.Value("diff", { diffStyle: "split" }),
        expand: Store.Value("panel", { expandMode: "collapse" }),
        source: Store.SessionValue("session", {}),
    };

    // Track the routed session id via signal instead of calling `Sessions.Routed()` inside
    // `panel.doc` so per-session renders never acquire an unintended `Dep::Routed` subscription.
    Sessions.RoutedChanged.Connect((s) => {
        env.routedId = s != null ? s.id : null;
    });

    env.findings = require("./chat_findings").attach(ctx, env, panel);
    env.bases = require("./branch_picker").attach(ctx, () => reviewHandle.Refresh());
    env.threads = require("./local_comments").attach(ctx, env, () => reviewHandle.Refresh());
    const requests = require("./ext_requests").attach(ctx, panel, env);
    env.Diff.RevealLocal.Connect((sid, path) => {
        if (Sessions.Routed()?.id !== sid) return;
        requests.selectLocal(sid);
        env.threads.focusPath(sid,path);
    });
    env.Diff.SetMode(env.style.Get().diffStyle);

    // Enter in the filter shows the first file that matches (`applyFileListKeyDown`).
    env.filter.Submitted.Connect((text) => {
        const session = Sessions.Routed();
        const query = text.trim().toLowerCase();
        if (session == null || query === "") {
            return;
        }
        const p = getPanel();
        const k = getKinds();
        const doc = p.doc(env, session.id);
        for (const path of k.sorted(k.paths(doc.Files()))) {
            if (path.toLowerCase().includes(query)) {
                p.focus(env, session.id, path);
                return;
            }
        }
    });

    function count(sid) {
        return getPanel().doc(env, sid).Totals().files;
    }

    // Opens the review tab, the side region with it, unless the session has no project (`show`).
    function show(sid) {
        const session = sid ? Sessions.Get(sid) : Sessions.Routed();
        if (session && session.projectId && !Layout.Narrow()) {
            Layout.OpenPanel(TAB, { sessionId: session.id });
        }
    }

    const reviewHandle = ctx.AddPanel({
        id: TAB,
        title: I18n.T("tab.title"),
        icon: "review",
        launcher: false,
        tabTitle(sid) {
            const n = count(sid);
            return n > 0 ? I18n.T("tab.count", { count: n }) : I18n.T("tab.title");
        },
        // The split diff needs the wider session minimum while the side region is open: as the diffs
        // draw, so the region resizes in the frame they change.
        isWide() {
            return env.Diff.Mode() === "split";
        },
        // Closed, it lists as "Review" rather than its count.
        closed: { title: I18n.T("tab.title"), icon: "review" },
        mobile: { title: I18n.T("mobile.title", { count: 0 }), order: 10, kind: "tab" },
        onClose(props) { env.bases.reset(); requests.release(props.sessionId); },
        render(view, props) {
            const source = requests.source(view, props);
            if (!source && props.sessionId === "board") return requests.emptyBoard(props.placement);
            if (!source && props.placement === "mobile") {
                return getPanel().mobile(env, view, props);
            }
            return getPanel().wide(env, view, props);
        },
    });

    const comments = ctx.GetService("Comments");
    const drawer = require("./ext_comments");
    let expandedSession = null;
    env.localFooter = (sid, doc, threads) => {
        const session = Sessions.Routed();
        const ui = require("@opencode/ui");
        if (session?.id !== sid) return ui.col({}, []);
        const owner = JSON.stringify([session.serverId, sid]);
        const notes = comments.List();
        const records = (threads?.records || []).filter(c => c.resolution === "open");
        const expanded = owner === expandedSession;
        const rows = [ui.divider({ color: "border-base" }), drawer.disclosure(notes.length + records.length, expanded, () => {
            expandedSession = expanded ? null : owner;
            reviewHandle.Refresh();
        })];
        if (expanded) {
            const items = records.map(c => {
                const p = c.placement;
                const location = p.path ? p.path + (p.kind === "line" ? ":" + p.startLine : "") : I18n.T("comments.group");
                return drawer.commentRow(c.id, location + " · " + c.body, () => env.threads.focusThread(sid, c.id, doc));
            });
            for (const note of notes) items.push(drawer.commentRow(note.id, note.file + ":" + note.startLine + " · " + note.comment, () => {
                doc.Focus(note.file);
                comments.SetFocused(note.id);
            }));
            rows.push(ui.col({ maxH: 180, scrollY: true }, items.length ? items : [
                ui.text(I18n.T("comments.empty"), { size: 12, color: "text-muted", px: 8 }),
            ]));
        }
        return ui.col({ w: "full", px: 8 }, rows);
    };

    requests.bind(reviewHandle);

    ctx.AddCommand({
        id: "open",
        title: I18n.T("command.open"),
        group: I18n.T("command.category.view"),
        section: "session",
        bind: App.Platform === "macos" ? "ctrl+mod+r" : "ctrl+alt+r",
        editable: true,
        requiresSession: true,
        run() {
            show(null);
        },
    });

    // The + menu's and New tab's Review row (order 10), its count of changed files once there are
    // any; New tab leaves it out while the strip holds the tab.
    ctx.AddMenuItem({
        menu: "session.panel",
        id: "open",
        title: I18n.T("tab.title"),
        icon: "review",
        keybind: "review.open",
        order: 10,
        when(sid) {
            const session = Sessions.Get(sid);
            return session != null && session.projectId != null && !Layout.Narrow();
        },
        opened(sid) {
            return Layout.PanelState(TAB, sid) !== "closed";
        },
        detail(sid) {
            const n = count(sid);
            return n > 0 ? I18n.T("menu.count", { count: n }) : null;
        },
        run(sid) {
            show(sid ?? null);
        },
    });

    const VIEWS = { uncommitted: "git", branch: "branch", turn: "turn" };

    ctx.AddMcpTool({
        name: "open_diff",
        description: "Open the Changes diff view in the Zerune side panel, optionally scoped to a mode and file.",
        inputSchema: {
            type: "object",
            properties: {
                path: { type: "string", description: "Optional file path in Changes to reveal and scroll to." },
                mode: { type: "string", enum: ["uncommitted", "branch", "turn"], description: "Which changes to show (defaults to the session's current mode)." },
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
            if (mode != null && VIEWS[mode] == null) {
                throw new Error(`Invalid diff mode '${mode}'`);
            }
            if (args.view != null && args.view !== "unified" && args.view !== "split") {
                throw new Error(`Invalid diff view '${args.view}'`);
            }
            if (args.startLine != null || args.endLine != null || args.line != null || args.comparison != null) {
                if (!args.path) return {status:"unavailable",reason:"A path is required"};
                const doc = panel.doc(env,sid);
                if (mode && VIEWS[mode] !== doc.Source()) return {status:"unavailable",reason:"The requested comparison is not displayed"};
                const path = args.path.startsWith("/") || /^[A-Za-z]:[\\/]/.test(args.path) ? Workspace.Relative(args.path,context.directory) : args.path;
                if (!path) return {status:"unavailable",reason:"Path outside session"};
                const result = await doc.RevealAsync({...args,path});
                if (result.status === "exact") {
                    if (args.view) panel.setStyle(env,args.view);
                }
                return result;
            }
            const p = getPanel();
            requests.selectLocal(sid);
            if (mode) {
                p.setSource(env, sid, VIEWS[mode]);
            }
            if (args.view) {
                p.setStyle(env, args.view);
            }
            const doc = p.doc(env, sid);
            let path = null;
            if (typeof args.path === "string" && args.path !== "") {
                const session = Sessions.Get(sid);
                const dir = session && session.directory !== "" ? session.directory : context.directory;
                path = Workspace.Relative(args.path, dir);
                if (path == null || `/${path}/`.includes("/../")) {
                    throw new Error(`Path '${args.path}' is outside the session folder '${dir}'`);
                }
                p.focus(env, sid, path);
            }
            Layout.OpenPanel(TAB, { sessionId: sid });
            const shown = { git: "uncommitted", branch: "branch", turn: "turn" };
            const out = {
                mode: shown[mode ? VIEWS[mode] : doc.Source()],
                view: args.view || env.style.Get().diffStyle,
            };
            if (path != null) {
                out.path = path;
            }
            return out;
        },
    });

    // `Changes` (`@opencode/plugin/gui/review`): the routed session's changes as the panel shows
    // them, for the Files tree's change letters and the session details.
    Contracts.Provide("review.changes", {
        selection(sid) { return panel.doc(env, sid).Selection(); },
        captureSelection(sid, descriptor) { return panel.doc(env, sid).CaptureSelection(descriptor); },
        reveal(sid, target) { return panel.doc(env, sid).RevealAsync(target); },
        canComment(sid) { return env.threads.available(sid); },
        commentOnFile(sid, file) { return env.threads.addFile(sid, file); },
        focusComment(sid, id) {
            if (!env.threads.focusThread(sid, id, panel.doc(env, sid))) return false;
            requests.selectLocal(sid);
            Layout.OpenPanel(TAB, { sessionId:sid });
            return true;
        },
        diffs(sid) {
            return getPanel().cached(env, sid).files;
        },
        ready(sid) {
            return getPanel().doc(env, sid).Status() !== "loading";
        },
        kinds(sid) {
            return getPanel().cachedKinds(env, sid);
        },
        kindsVersion(sid) {
            return getPanel().doc(env, sid).Tree().Version();
        },
        active(sid) {
            return getPanel().doc(env, sid).Active();
        },
        focus(sid, path) {
            show(sid);
            getPanel().focus(env, sid, path);
        },
        open(sid) {
            Layout.OpenPanel(TAB, { sessionId: sid });
        },
    });

    // `ReviewDetails`: the session folder's uncommitted changes and how their read went.
    Contracts.Provide("review.details", {
        view(sid) {
            const doc = getPanel().doc(env, sid);
            const status = doc.Status();
            if (status === "ready") {
                return { status: "ready", rows: doc.Files(), version: doc.Version() };
            }
            return { status };
        },
        retry(sid) {
            getPanel().doc(env, sid).Retry();
        },
    });

    // A changed source or file set redraws the tab's title and the menu's count.
    ctx.Disposing.Connect(() => {
        for (const doc of Object.values(env.docs)) {
            doc.Close();
        }
        env.docs = {};
        env.cache = {};
        env.docOrder = [];
    });
});
