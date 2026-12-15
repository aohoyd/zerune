// packages/gui-plugins/src/review/panel.tsx uses the same source control in both headers.
// Keep the choice beside it and resolve refs only for the routed checkout.
const ui = require("@opencode/ui");
const { discover } = require("./branch_refs");
const idle = { kind: "idle" };

function step(state, event) {
    switch (event.kind) {
        case "reset": return [idle];
        case "load":
            if (state.key === event.key) return [state];
            return [{ kind: "loading", key: event.key,
                previous: state.kind === "ready" ? state : state.previous }, "read"];
        case "ready":
            return state === event.pending ? [{ kind: "ready", key: state.key, info: event.info, base: event.base, missing: event.missing }, "apply"] : [state];
        case "failed":
            return state === event.pending ? [{ kind: "failed", key: state.key, message: event.message }, "clear"] : [state];
        case "choose": {
            const ready = state.kind === "loading" ? state.previous : state;
            if (ready?.kind !== "ready" || ready.info.repository !== event.info.repository ||
                ready.info.branch !== event.info.branch || ready.info.detached !== event.info.detached ||
                ready.info.root !== event.info.root || !ready.info.refs.includes(event.base)) return [state];
            return state.kind === "loading" ? [state, "rememberPending"] :
                [{ ...state, base: event.base, missing: null }, "remember"];
        }
    }
    return [state];
}

function short(ref) {
    return ref.replace(/^refs\/(heads|remotes)\//, "");
}

function attach(ctx, refresh) {
    const store = ctx.GetService("Store").Value("branch-bases", { choices: [] });
    const sessions = ctx.GetService("Sessions");
    const layout = ctx.GetService("Layout");
    const requests = ctx.GetService("Contracts").Use("change-request.review");
    const dialog = ctx.GetService("Dialog");
    const i18n = ctx.GetService("I18n");
    const tr = (key, vars) => i18n.T("base." + key, vars);
    let state = idle, version = 0;
    function preference(info) {
        return info.branch || JSON.stringify([info.root, info.detached]);
    }
    function dispatch(event) {
        const [next, effect] = step(state, event);
        if (next !== state) version++;
        state = next;
        return effect;
    }
    sessions.RoutedChanged.Connect(() => dispatch({ kind: "reset" }));
    ctx.Disposing.Connect(() => dispatch({ kind: "reset" }));
    function owner(sid, doc) {
        const session = sessions.Routed();
        return session?.id === sid && doc.Source() === "branch" && doc.HasBranchBases() ? session : null;
    }
    function key(session, doc, request) {
        return JSON.stringify([session.serverId, session.directory, session.id, doc.BranchRefsRevision(),
            request?.open && request.reference, store.Version()]);
    }
    async function read(pending, sid, doc, request) {
        try {
            const info = await discover(ctx, doc, sid, request);
            const current = owner(sid, doc);
            if (state !== pending || !current || key(current, doc, requests.Get()?.info(sid)) !== pending.key) return;
            if (!info) throw new Error("Checkout discovery was interrupted.");
            const prior = store.Get().choices.find((r) => r.repo === info.repository && r.branch === preference(info))?.base;
            const missing = prior && !info.refs.includes(prior) ? prior : null;
            const base = (missing ? null : prior) || info.branch || info.requestRef || info.defaultRef || null;
            if (dispatch({ kind: "ready", pending, info, base, missing })) doc.SetBranchBase(base);
        } catch (e) {
            if (dispatch({ kind: "failed", pending, message: String(e.message || e) })) doc.SetBranchBase(null);
        }
        refresh();
    }
    async function choose(sid, doc) {
        const from = state.kind === "loading" && state.previous ? state.previous : state;
        if (!owner(sid, doc)) return;
        if (from.kind === "failed") { dispatch({ kind: "reset" }); refresh(); return; }
        if (from.kind !== "ready") return;
        const { info } = from;
        const base = await dialog.SelectAsync({
            title: tr("choose"), placeholder: tr("search"), value: from.base || undefined,
            options: info.refs.map((ref) => ({ value: ref, label: short(ref), group: tr(ref.startsWith("refs/heads/") ? "local" : "remote") })),
        });
        if (!base || !owner(sid, doc)) return;
        const effect = dispatch({ kind: "choose", info, base });
        if (!effect) return;
        {
            const branch = preference(info);
            const choices = store.Get().choices.filter((r) => r.repo !== info.repository || r.branch !== branch);
            choices.unshift({ repo: info.repository, branch, base });
            // Bound persisted preferences as well as the single checkout retained by this picker.
            store.Set({ choices: choices.slice(0, 128) });
        }
        if (effect === "remember") doc.SetBranchBase(base);
        refresh();
    }
    function control(sid, doc) {
        const session = owner(sid, doc);
        if (!session) {
            if (sessions.Routed()?.id !== sid) return null;
            return { version: "server", button: () => ui.text(tr("server"), {
                size: 12, color: "text-muted", help: tr("serverHelp"), fadeOut: true,
            }) };
        }
        const request = requests.Get()?.info(sid);
        const id = key(session, doc, request);
        if (dispatch({ kind: "load", key: id })) {
            const pending = state;
            task.defer(() => read(pending, sid, doc, request));
        }
        const shown = state.kind === "loading" && state.previous ? state.previous : state;
        const label = shown.base ? tr("selected", { ref: short(shown.base) }) :
            shown.kind === "loading" ? tr("loading") : shown.kind === "failed" ? tr("retry") :
            shown.missing ? tr("missing", { ref: short(shown.missing) }) : tr("choose");
        // Keep the ref visible beside the title and totals in a narrow sidebar.
        const bar = layout.PanelSidebar();
        const compact = bar.opened && bar.width < 300;
        const caption = compact && shown.base ? short(shown.base) : label;
        const spacing = compact ? { end: 8, gap: 4 } : null;
        return { version: `${version}:${compact}`, spacing, button: () => ui.row({
            key: "review-base", role: "button", focusable: true, label, help: state.message || (state.missing ? tr("missing", { ref: short(state.missing) }) : label),
            h: 24, px: 4, align: "center", radius: 4, minW: 0, shrink: true,
            hover: "surface-hover", press: "surface-press", onPress: () => choose(sid, doc),
        }, [ui.text(caption, { size: 12, color: "text-base", fadeOut: true, minW: 0, shrink: true }),
            ui.icon("select-chevron", { size: 14, color: "icon-weak" })]) };
    }
    return { control, reset: () => dispatch({ kind: "reset" }) };
}
module.exports = { attach };
