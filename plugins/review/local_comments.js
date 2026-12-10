const runCheckoutGit = require("./checkout_git");
// The official packages/gui-plugins/src/review/panel.tsx passes comments into the preview.
// Threads outside its hunks share the file's review entry; general comments have their own entry.
const ui = require("@opencode/ui");
const {commentRow} = require("./ext_comments");
const idle = {
    kind : "automatic"
};

function step(state, event) {
    switch (event.kind) {
        case "reset":
            return idle;
        case "file":
            return {kind : "file", sid : event.sid, path : event.path};
        case "general":
            return {kind : "general", sid : event.sid};
        case "thread":
            return {kind : "thread", sid : event.sid, id : event.id};
        default:
            return state;
    }
}

function attach(ctx, env, refresh) {
    const comments = ctx.GetService("Comments"), sessions = env.Sessions;
    const dialog = ctx.GetService("Dialog"), workspace = ctx.GetService("Workspace");
    const toast = ctx.GetService("Toast"), process = ctx.GetService("Process");
    const tr = (key) => env.I18n.T("comments." + key);
    let state = idle, retained = null;
    const update = (event) => {
        state = step(state, event);
        refresh();
    };
    sessions.RoutedChanged.Connect(() => {
        state = idle;
        retained = null;
    });

    function owner(sid) {
        return comments.ReviewLocalContext(sid);
    }
    function owns(sid, reference) {
        return !!reference && owner(sid)?.reference === reference;
    }
    function heading(c) {
        return c.author.kind === "agent" ? c.author.label + " · " + tr(c.author.severity) : tr("you");
    }
    async function add(sid, reference, placement) {
        if (!owns(sid, reference)) return;
        const body =
            await dialog.PromptAsync({title : tr("add"), multiline : true, confirmLabel : tr("add")});
        if (!body?.trim() || !owns(sid, reference)) return;
        comments.ReviewAdd(sid, reference, body, placement);
        refresh();
    }
    function safely(run) {
        return async () => {
            try {
                await run();
            } catch (e) {
                toast.Error(tr("actions"), String(e.message || e));
            }
        };
    }
    // Both the diff and finding use repository paths. A file tab uses its session folder.
    async function prefix(sid, reference) {
        const session = sessions.Routed();
        if (!session || session.id !== sid || !owns(sid, reference)) throw new Error(tr("unavailable"));
        const doc = env.docs[sid] || require("./panel").doc(env, sid);
        if (!doc.HasBranchBases()) return "";
        const result = await runCheckoutGit(process, session.directory, ["rev-parse", "--show-prefix"], 5);
        if (!result.ok || !owns(sid, reference)) throw new Error(tr("unavailable"));
        return result.stdout.replace(/[\r\n]+$/, "");
    }
    function relative(path, directory) {
        const rel = workspace.Relative(path, directory);
        return rel && !rel.split("/").some((part) => !part || part === "." || part === "..") ? rel : null;
    }
    async function addFile(sid, file) {
        const target = owner(sid);
        if (!target) return;
        const session = sessions.Routed();
        const rel = relative(file, session.directory);
        if (!rel) throw new Error(tr("unavailable"));
        const selection = workspace.OpenDocument(file).SelectedLines();
        const path = await prefix(sid, target.reference) + rel;
        const placement =
            selection ? {kind : "inline", path, side : "new", ...selection} : {kind : "file", path};
        await add(sid, target.reference, placement);
    }
    async function jump(sid, reference, c) {
        const p = c.placement;
        const subdir = await prefix(sid, reference);
        if (!owns(sid, reference) || !p.path.startsWith(subdir)) throw new Error(tr("unavailable"));
        const path = p.path.slice(subdir.length);
        const opts = {};
        const server = ctx.GetService("Server");
        let sourceText;
        if (server.IsLocal()) {
            const stat = await workspace.StatAsync(path);
            if (!owns(sid, reference) || !stat.exists || stat.isDir) throw new Error(tr("unavailable"));
            if (p.kind === "line" && stat.size > 2 * 1024 * 1024) throw new Error(tr("original"));
            if (p.kind === "line") sourceText = (await workspace.ReadFileAsync(path)).text;
        } else {
            const session = sessions.Routed();
            const file = path.split("/").map((part) => server.EncodeUri(part)).join("/");
            const result = await server.RequestAsync(
                "GET", "/api/fs/read/" + file, null,
                {directory : session.directory, server : session.serverId});
            if (!result.ok) throw new Error(tr("unavailable"));
            sourceText = result.text;
        }
        if (!owns(sid, reference)) return;
        if (p.kind === "line") {
            if (p.side === "old" || !p.excerpt) throw new Error(tr("original"));
            if (typeof sourceText !== "string" || sourceText.length > 2 * 1024 * 1024)
                throw new Error(tr("unavailable"));
            const lines = sourceText.replace(/\r\n/g, "\n").split("\n");
            const needle = p.excerpt.split("\n");
            let found = -1;
            for (let at = 0; at + needle.length <= lines.length; at++) {
                if (lines[at] !== needle[0] || !needle.every((line, i) => line === lines[at + i])) continue;
                if (found >= 0) throw new Error(tr("original"));
                found = at;
            }
            if (found < 0) throw new Error(tr("original"));
            opts.startLine = found + 1;
            opts.endLine = found + needle.length;
        }
        workspace.OpenFile(sid, path, opts);
    }
    function focusPath(sid, path) {
        update({kind : "file", sid, path});
    }
    function focusThread(sid, id, doc) {
        const record = comments.ReviewLocalList(sid, id)[0];
        if (!record) return false;
        update({kind : "thread", sid, id});
        if (record.projected)
            doc.Focus(record.projected.path, record.projected.startLine, record.projected.side);
        else if (record.placement.path)
            doc.Focus(record.placement.path);
        return true;
    }
    function recordsFor(sid, reference, doc, selectedId) {
        const version = comments.ReviewLocalVersion(sid), diff = doc.Version();
        if (retained?.reference === reference && retained.version === version && retained.diff === diff && retained.selectedId === selectedId)
            return retained.rows;
        const rows = comments.ReviewLocalList(sid);
        if (selectedId && !rows.some((r) => r.id === selectedId)) rows.push(...comments.ReviewLocalList(sid, selectedId));
        // Keep only the displayed session, up to 256 records and roughly 1 MiB of text.
        const chars = rows.length <= 256 ?
            rows.reduce(
                (n, r) =>
                    n + r.body.length + (r.placement.excerpt || "").length + (r.placement.path || "").length,
                0) :
            Infinity;
        retained = chars <= 512 * 1024 ? {reference, version, diff, selectedId, rows} : null;
        return rows;
    }
    function reset() {
        state = step(state, {kind : "reset"});
    }
    function model(sid, doc, paths) {
        const target = owner(sid);
        if (!target) return null;
        const reference = target.reference;
        const selected = state.sid === sid ? state : idle;
        const records = recordsFor(sid, reference, doc, selected.id);
        const groups = new Map(), general = [];
        for (const c of records) {
            const path = c.projected?.path || c.placement.path;
            if (!path) {
                general.push(c);
                continue;
            }
            if (!groups.has(path)) groups.set(path, []);
            groups.get(path).push(c);
        }
        const changed = new Set(paths);
        const extras = [...groups.keys() ].filter((p) => !changed.has(p)).sort();
        const picked = records.find((r) => r.id === selected.id);
        const pick =
            selected.kind === "file" ? selected.path : picked?.projected?.path || picked?.placement.path;
        const showGeneral =
            (selected.kind === "general" || picked?.placement.kind === "general") && general.length > 0;
        const current = doc.Active();
        const auto = changed.has(current) ? current : paths[0] || extras[0];
        const active = showGeneral ? null : pick && groups.has(pick) ? pick : auto;
        const shown = active ? groups.get(active) || [] : general;
        const offDiff = shown.filter((c) => !c.projected || c.resolution === "resolved");
        const ordered =
            picked && offDiff.includes(picked) ? [ picked, ...offDiff.filter((c) => c !== picked) ] : offDiff;
        const note = (c) => {
            const p = c.placement;
            const children = [ ui.text(heading(c), {size : 12, weight : "medium", color : "text-muted"}) ];
            if (p.path) {
                const label = p.kind === "line" ? p.path + ":" + p.startLine +
                        (p.endLine !== p.startLine ? "–" + p.endLine : "") + " · " + tr(p.side) :
                                                  p.path;
                children.push(ui.button({
                    text : label,
                    size : "small",
                    variant : "ghost",
                    onPress : safely(() => jump(sid, reference, c))
                }));
                if (p.excerpt)
                    children.push(ui.text(p.excerpt, {size : 12, wrap : true, color : "text-muted"}));
            }
            children.push(ui.text(c.body, {size : 13, wrap : true}));
            if (c.resolution === "open")
                children.push(ui.button({
                    key : "resolve-review-thread-" + c.id,
                    text : tr("resolve"),
                    size : "small",
                    variant : "ghost",
                    onPress : () => resolve(c.id)
                }));
            return ui.col({key : "review-thread-" + c.id, gap : 4, pad : 8, w : "full"}, children);
        };
        function resolve(id) {
            if (!owns(sid, reference)) return;
            comments.ReviewAction(id, "resolve");
            update(active ? {kind : "file", sid, path : active} : {kind : "general", sid});
        }
        function annotations(all) {
            const list = all ? records : shown;
            return list.filter((c) => c.projected && c.resolution === "open").map((c) => ({
                                                                                      id : c.id,
                                                                                      ...c.projected,
                                                                                      heading : heading(c),
                                                                                      body : c.body,
                                                                                      severity :
                                                                                          c.author.severity,
                                                                                  }));
        }
        function sidebar(query) {
            const q = query.trim().toLowerCase();
            const rows = extras.filter((path) => path.toLowerCase().includes(q))
                             .map(
                                 (path) => commentRow(
                                     "comment-file-" + path, path + " (" + groups.get(path).length + ")",
                                     () => focusPath(sid, path)));
            if (general.length)
                rows.push(commentRow(
                    "general-comments", tr("group") + " (" + general.length + ")",
                    () => update({kind : "general", sid})));
            return rows.length ? [ ui.col({maxH : 180, scrollY : true, w : "full"}, rows) ] : [];
        }
        function addButton(path) {
            return ui.iconButton({
                key : "local-add-comment",
                icon : "plus",
                label : tr("add"),
                help : tr("add"),
                size : "small",
                variant : "ghost-muted",
                onPress : safely(async () => {
                    let placement = {kind : "general"};
                    if (path) {
                        const selected = comments.ReviewLocalSelection(sid, path);
                        const options = [
                            {value : "file", label : tr("file")}, {value : "general", label : tr("general")}
                        ];
                        if (selected) options.unshift({value : "line", label : tr("selection")});
                        const choice = await dialog.SelectAsync({title : tr("add"), options});
                        if (!choice) return;
                        if (choice === "file") placement = {kind : "file", path};
                        if (choice === "line") placement = selected;
                    }
                    await add(sid, reference, placement);
                })
            });
        }
        return {
            active,
            extras,
            general,
            ordered,
            picked,
            records,
            annotations,
            sidebar,
            note,
            addButton,
            has : records.length > 0,
            canDiff : changed.has(active),
            groups,
            onAnnotation : safelyEvent,
            selectGeneral : () => update({kind : "general", sid})
        };
        async function safelyEvent(event) {
            const c = records.find((r) => r.id === event.value);
            if (!c || !owns(sid, reference)) return;
            const answer = await dialog.SelectAsync({
                title : tr("actions"),
                body : c.body,
                options : [ {value : "resolve", label : tr("resolve")} ]
            });
            if (answer === "resolve") resolve(c.id);
        }
    }
    return {
        model,
        focusPath,
        focusThread,
        reset,
        addFile : (sid, file) => safely(() => addFile(sid, file))(),
        available : (sid) => !!owner(sid)
    };
}
module.exports = {attach};
