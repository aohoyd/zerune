// packages/desktop/plugins/review/panel.js uses the same source control in both headers.
// Keep the choice beside it and resolve refs only for the routed checkout.
const ui = require("@opencode/ui");
const { options, requestAction, requestTarget, sameCheckout, selection, short } = require("./branch_refs");
const idle = { kind: "idle" };

function step(state, event) {
    switch (event.kind) {
        case "reset": return [idle];
        case "load":
            if (state.key === event.key && state.doc === event.doc) return [state];
            return [{ kind: "loading", key: event.key, doc: event.doc, owner: state.owner || {},
                attempt: 0,
                previous: state.info ? state : state.previous }, "read"];
        case "busy":
            if (state !== event.pending || state.attempt >= 3) return [state];
            return [{ ...state, kind: "waiting", attempt: state.attempt + 1 }, "wait"];
        case "timeout":
            if (state !== event.pending || state.kind !== "waiting") return [state];
            return [{ ...state, kind: "loading" }, "read"];
        case "ready": {
            if (state !== event.pending) return [state];
            const previous = state.previous;
            const switching = previous?.kind === "switching" && previous.base === event.base &&
                selection(previous.info, event.info, requestAction) === event.base;
            return [{ kind: switching ? "switching" : "ready", key: state.key, doc: state.doc, owner: state.owner,
                info: event.info, base: event.base, missing: event.missing }, "apply"];
        }
        case "failed":
            return state === event.pending ? [{ kind: "failed", key: state.key, doc: state.doc, message: event.message,
                previous: state.previous }] : [state];
        case "opening":
            return [{ ...state, owner: {} }];
        case "choose": {
            return [{ kind: event.action === requestAction ? "switching" : "ready", owner: state.owner,
                key: event.key, doc: state.doc, info: event.info, base: event.base, missing: null }, "apply"];
        }
        case "applied":
            if (state.kind !== "switching" || state.base !== event.base) return [state];
            return [{ ...state, kind: "ready" }, "show"];
    }
    return [state];
}

function attach(ctx, refresh, onRequest, onClose) {
    const store = ctx.GetService("Store").Value("branch-bases", { choices: [] });
    const sessions = ctx.GetService("Sessions");
    const layout = ctx.GetService("Layout");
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
    function key(session, doc) {
        return JSON.stringify([session.serverId, session.directory, session.id, doc.BranchRefsRevision(), store.Version()]);
    }
    function current(sid, doc, expected) {
        const session = owner(sid, doc);
        return state === expected && doc === expected.doc && session && key(session, doc) === expected.key;
    }
    function stillChoosing(session, doc, from) {
        const now = owner(session.id, doc);
        return now && now.serverId === session.serverId && now.directory === session.directory &&
            state.owner === from.owner;
    }
    async function read(pending, sid, doc) {
        if (!current(sid, doc, pending)) return;
        try {
            const info = await doc.CheckoutAsync(true);
            if (!current(sid, doc, pending)) return;
            if (!info) throw new Error("Checkout discovery was interrupted.");
            const prior = store.Get().choices.find((r) => r.repo === info.repository && r.branch === preference(info))?.base;
            const missing = prior && !info.refs.includes(prior) ? prior : null;
            // Only picker choices are persisted. A provisional Git default must
            // yield to a late request, keeping the local alias when it matches.
            const previous = pending.previous;
            const active = previous && sameCheckout(previous.info, info) && info.refs.includes(previous.base) && previous.base;
            const target = requestTarget(info);
            const preferred = target && info.request.refs.includes(info.defaultRef) ? info.defaultRef : target;
            const base = (missing ? null : prior) || preferred || active || info.defaultRef || info.branch || null;
            if (dispatch({ kind: "ready", pending, info, base, missing }) && doc.BranchBase() !== base) doc.SetBranchBase(base);
        } catch (e) {
            if (!current(sid, doc, pending)) return;
            const message = String(e.message || e);
            // Rapid switches can briefly occupy both native checkout workers.
            if (message.includes("Checkout discovery is busy") && dispatch({ kind: "busy", pending })) {
                const waiting = state;
                task.delay(0.05 * (1 << waiting.attempt), () => {
                    if (current(sid, doc, waiting) && dispatch({ kind: "timeout", pending: waiting }))
                        read(state, sid, doc);
                });
                return;
            }
            dispatch({ kind: "failed", pending, message });
        }
        refresh();
    }
    function requestChoice(sid, doc) {
        if (!owner(sid, doc)) return null;
        if (!current(sid, doc, state) || ["loading", "waiting", "switching"].includes(state.kind))
            return { status: tr("loading") };
        return { label: tr(state.kind === "failed" ? "retry" : "chooseRequest") };
    }
    async function choose(sid, doc, scope = "base") {
        const session = owner(sid, doc);
        if (!session) return;
        if (scope === "request") {
            const choice = requestChoice(sid, doc);
            if (choice?.status) return ctx.GetService("Toast").Info(tr("chooseRequest"), choice.status);
        }
        if (state.kind === "failed") { dispatch({ kind: "reset" }); refresh(); return; }
        if (!state.info || !current(sid, doc, state)) return;
        dispatch({ kind: "opening" });
        const from = state;
        const active = () => stillChoosing(session, doc, from);
        const retry = () => ctx.GetService("Toast").Error(tr("choose"), tr("retryRequest"));
        // Recheck even a settled "no request" on explicit open, never on a render.
        let opened;
        try {
            opened = await doc.CheckoutAsync(true, undefined, true);
        } catch (_) {
            // A busy discovery worker shouldn't strip the last resolved suggestion.
            // Every selection is checked against a fresh checkout below.
            opened = from.info;
        }
        if (!active()) return;
        if (!opened || !sameCheckout(opened, from.info)) return retry();
        const choicesForBase = options(opened, tr);
        const requests = choicesForBase.filter(row => row.value === requestAction);
        if (scope === "request" && !requests.length) {
            ctx.GetService("Toast").Error(tr("chooseRequest"), tr("noRequest"));
            return;
        }
        const action = await dialog.SelectAsync(scope === "request" ? {
            title: tr("chooseRequest"), body: tr("requestHelp"), options: requests,
        } : {
            title: tr("choose"), placeholder: tr("search"), value: from.base || undefined,
            options: choicesForBase,
        });
        if (!action || !active()) return;
        // SelectAsync holds a static list. Only a request selection waits for the watcher.
        // An ordinary ref can be chosen immediately, even during a slow forge lookup.
        let info, base;
        for (let attempt = 0; attempt < 8; attempt++) {
            if (attempt) await task.wait(Math.min(0.1 * (1 << attempt), 1));
            if (!active()) return;
            const before = key(session, doc);
            try {
                info = await doc.CheckoutAsync(true);
            } catch (_) {
                if (active()) retry();
                return;
            }
            if (!active()) return;
            if (!info || !sameCheckout(opened, info)) return retry();
            if (key(session, doc) !== before || (action === requestAction && info.requestPending)) continue;
            base = selection(opened, info, action);
            if (base || action !== requestAction || !info.request) break;
            // A new or retargeted request needs consent for the actual destination.
            const option = options(info, tr).find(row => row.value === requestAction);
            if (!option || !await dialog.ConfirmAsync({ title: tr("choose"), body: [option.label, option.description, info.request.url].join("\n"),
                confirmLabel: tr("useRequest") })) return;
            opened = info;
        }
        if (!active()) return;
        if (!base) return retry();
        const branch = preference(info);
        const choices = store.Get().choices.filter((r) => r.repo !== info.repository || r.branch !== branch);
        choices.unshift({ repo: info.repository, branch, base });
        // Bound persisted preferences as well as the single checkout retained by this picker.
        store.Set({ choices: choices.slice(0, 128) });
        if (dispatch({ kind: "choose", action, info, base, key: key(session, doc) }) && doc.BranchBase() !== base) {
            doc.SetBranchBase(base);
        }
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
        const id = key(session, doc);
        if (dispatch({ kind: "load", key: id, doc })) {
            const pending = state;
            task.defer(() => read(pending, sid, doc));
        }
        if (state.kind === "switching" && doc.Status() === "ready" && dispatch({ kind: "applied", base: doc.BranchBase() })) {
            const ready = state;
            task.defer(() => {
                if (current(sid, doc, ready) && doc.BranchBase() === ready.base) onRequest?.(sid, doc, ready.info);
            });
        }
        // The native document still owns the last confirmed base during discovery and retry.
        const shown = state.info ? state : { ...state, kind: state.kind === "waiting" ? "loading" : state.kind,
            base: doc.BranchBase() };
        const label = shown.base ? tr("selected", { ref: short(shown.base) }) :
            shown.kind === "loading" ? tr("loading") : shown.kind === "failed" ? tr("retry") :
            shown.missing ? tr("missing", { ref: short(shown.missing) }) : tr("choose");
        // Keep the ref visible beside the title and totals in a narrow sidebar.
        const bar = layout.PanelSidebar();
        const compact = bar.opened && bar.width < 300;
        const caption = compact && shown.base ? short(shown.base) : label;
        const spacing = compact ? { end: 8, gap: 4 } : null;
        return { version: `${version}:${compact}`, info: state.info, selectedRef: shown.base, spacing,
            discovery: shown.kind, button: () => ui.row({
            key: "review-base", role: "button", focusable: true, label, help: state.message ? tr("retry") + "\n" + state.message : (state.missing ? tr("missing", { ref: short(state.missing) }) : label),
            h: 24, px: 4, align: "center", radius: 4, minW: 0, shrink: true,
            hover: "surface-hover", press: "surface-press", onPress: () => choose(sid, doc),
        }, [ui.text(caption, { size: 12, color: "text-base", fadeOut: true, minW: 0, shrink: true }),
            ui.icon(state.kind === "failed" ? "refresh" : "select-chevron", { size: 14, color: "icon-weak" })]) };
    }
    return { control, choose, requestChoice, chooseRequest: (sid, doc) => choose(sid, doc, "request"), reset() { dispatch({ kind: "reset" }); onClose?.(); } };
}
module.exports = { attach };
