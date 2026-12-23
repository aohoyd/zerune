// The source control follows packages/desktop/plugins/review/panel.js. Keep
// its live document and caches intact while the host owns a pinned comparison.
const ui = require("@opencode/ui");

const idle = { kind: "idle" };
function step(state, event) {
    if (event.kind === "close") return [idle];
    if (event.kind === "mount") {
        const next = {kind: "mounted", id: event.id, env: event.env};
        if (state.kind === "seeking" && state.token === event.token &&
            state.env.turn.sid === event.env.turn.sid && state.path === event.path) {
            return [next, state];
        }
        return [next];
    }
    if (state.kind === "idle") return [state];
    if (event.kind === "edge") return [{...state, ...event, kind: "seeking"}];
    return [{kind: "mounted", id: state.id, env: state.env}];
}

// packages/desktop/plugins/review/init.js renders the active source. Only
// entering history supersedes an existing PR/MR. A later request takes over.
function sourceStep(state, token, hosted) {
    if (!token) return [idle];
    if (state.token !== token) return hosted == null
        ? [{kind: "turn", token}] : [{kind: "opening", token, hosted}, "local"];
    if (state.kind === "hosted" || (state.kind === "opening" && state.hosted === hosted)) return [state];
    if (hosted != null) return [{kind: "hosted", token}, "release"];
    return [{kind: "turn", token}];
}

function attach(ctx, local, panel, requests) {
    const dialog = ctx.GetService("Dialog");
    const tr = key => local.I18n.T("rune.review.turn." + key);
    const git = () => local.I18n.T("ui.sessionReview.title.git");
    const status = kind => kind === "loading" ? local.I18n.T("loadingChanges") :
        kind === "empty" ? local.I18n.T("noChanges") : tr(kind);
    let state = idle;
    let source = idle;
    function dispatch(event) {
        const [next, edge] = step(state, event);
        state = next;
        if (edge) event.preview.ReviewEdge(edge.path, edge.forward);
    }
    function close(sid) {
        if (state.kind !== "idle" && (!sid || state.env.turn.sid === sid)) dispatch({kind: "close"});
    }
    local.Sessions.RoutedChanged.Connect(() => close());
    ctx.Disposing.Connect(() => close());
    const filter = ctx.CreateEditor("");

    function description(row) {
        const summary = row.status === "changed" ?
            local.I18n.T("menu.count", {count: row.files}) + " · +" + row.added + " −" + row.removed :
            status(row.status);
        return row.overlap ? summary + " · " + tr("overlap") : summary;
    }
    async function choose(doc, key) {
        const current = doc.TurnReview();
        if (!current) return;
        const capture = current.enabled ? "disable" : "enable";
        const paused = current.captureEnabled === false;
        const action = await local.Menu.OpenAsync({ anchorKey: key, minWidth: 216, items: [
            {id: "git", title: git(), checked: !current.selected},
            {id: "turns", title: tr("title"), checked: !!current.selected,
                enabled: !paused || !!doc.TurnReview(true)?.turns?.length},
            paused ? {id: "paused", title: tr("paused"), enabled: false} : {id: capture, title: tr(capture)},
            {id: "clear", title: tr("clear")},
        ]});
        if (!action || doc.TurnReview()?.token !== current.token) return;
        if (action === "git") return doc.TurnReviewAction(current.token, action);
        if (action === "turns") {
            const rows = doc.TurnReview(true)?.turns || [];
            if (!rows.length) {
                if (paused) return;
                const ok = await dialog.ConfirmAsync({title: tr("title"), body: tr("none") + "\n\n" + tr("policy"),
                    confirmLabel: tr(capture)});
                if (ok) doc.TurnReviewAction(current.token, capture);
                return;
            }
            const value = await dialog.SelectAsync({
                title: tr("title"), placeholder: tr("search"), value: current.selected || undefined,
                options: rows.map(row => ({value: row.key, label: row.preview || "#" + row.key, description: description(row)})),
            });
            if (value) doc.TurnReviewAction(current.token, "select", value);
            return;
        }
        const ok = await dialog.ConfirmAsync({
            title: tr(action), body: tr("policy") + "\n\n" + tr(action + "Help"), confirmLabel: tr(action),
        });
        if (ok) doc.TurnReviewAction(current.token, action);
    }

    function title(doc, key, selected) {
        const label = selected ? tr("title") : git();
        return ui.row({
            key, role: "button", focusable: true, label: local.I18n.T("rune.review.scope"), help: label,
            h: 24, pl: 8, pr: 4, gap: 4, align: "center", radius: 4, minW: 0, shrink: true,
            hover: "surface-hover", press: "surface-press", hoverTransition: "instant",
            menuTrigger: local.menuTrigger, onPress: () => choose(doc, key),
        }, [
            ui.text(label, {size: 13, weight: "medium", lineHeight: 16, color: "text-chrome",
                fadeOut: true, minW: 0, shrink: true}),
            ui.icon("select-chevron", {size: 16, color: "icon-weak", shrink: false}),
        ]);
    }

    // Adapt the native handle to the same sidebar, segmented controls, viewport
    // and keyboard navigation used for a published comparison. No comment owner.
    function mounted(sid, doc, info) {
        const preview = doc.TurnReviewDocument(info.token);
        if (!preview) return;
        const viewKey = "turn:" + info.document;
        const current = () => state.id === info.document;
        const action = (name, value) => {
            if (current()) doc.TurnReviewAction(info.token, name, value);
        };
        const focus = path => {
            if (!current()) return;
            dispatch({kind: "cancel"});
            preview.PickReview(path);
            if (info.continuous) preview.Focus(path);
            else action("single", path);
        };
        const request = {
            viewKey, current, focus, notices: () => undefined,
            edge(path, forward) {
                if (!current()) return;
                const active = preview.Active();
                if (info.continuous || path === active) {
                    if (path !== active || state.kind === "seeking") focus(path);
                    return preview.ReviewEdge(path, forward);
                }
                // Other files have only metadata until the replacement preview mounts.
                dispatch({kind: "edge", token: info.token, path, forward});
                action("single", path);
            },
            contextNotice: () => null,
            mounted: order => order,
            bindNavigation(order, previous, next) {
                request.navigate = direction => focus(direction === "next" ? next : previous);
            },
            renderProps(file) {
                return {diff: preview, file, reviewOwner: sid,
                    onAnnotation(event) {
                        if (event.action === "previous" || event.action === "next") request.navigate(event.action);
                    }};
            },
        };
        const reading = {
            Get: () => ({mode: info.continuous ? "continuous" : "single",
                continuousExpand: local.expand.Get().expandMode}),
            Set(_, next) {
                if (current()) dispatch({kind: "cancel"});
                if ((next.mode === "continuous") !== info.continuous)
                    action(next.mode, preview.Active());
                else local.expand.Set({expandMode: next.continuousExpand});
            },
        };
        const env = {docs: {[viewKey]: preview}, docOrder: [], cache: {}, request, reading,
            turn: {sid, doc}, filter};
        dispatch({kind: "mount", id: info.document, env, token: info.token,
            path: info.continuous ? undefined : preview.Active(), preview});
        return env;
    }

    function render(view, props) {
        const sid = props.sessionId;
        if (sid === "board" || sid !== local.Sessions.Routed()?.id) return;
        const doc = panel.doc(local, sid);
        const info = doc.TurnReview?.();
        local.turnPicker = info ? sid : null;
        const hosted = info?.selected ? requests.hostedGeneration(sid) : null;
        const [next, effect] = sourceStep(source, info?.selected && info.token, hosted);
        // Like packages/desktop/plugins/review/init.js, keep the filter across file loads.
        if (next.token !== source.token) filter.SetText("");
        source = next;
        if (effect === "release") doc.TurnReviewAction(info.token, "git");
        if (!info?.selected || source.kind === "hosted") {
            close(sid);
            return;
        }
        local.threads.suspend();
        requests.suspend(sid);
        if (effect === "local") task.defer(() => {
            if (source === next && doc.TurnReview()?.token === info.token &&
                requests.hostedGeneration(sid) === hosted) requests.selectLocal(sid);
        });
        if (info.document) {
            const env = state.id === info.document ?
                state.env : mounted(sid, doc, info);
            if (env) {
                // Only handles and metadata outlive a render. Both the toolbar
                // and the sidebar consume a heading from the current frame.
                const requestHeading = ui.text(info.preview || "#" + info.selected, {size: 12,
                    color: "text-muted", minW: 0, shrink: true, fadeOut: true, help: info.preview});
                const notice = info.overlap ? tr("overlapHelp") : undefined;
                return panel.wide({...local, ...env, requestHeading, notice}, view, props);
            }
        }
        close(sid);
        const messages = [ui.row({h: 48, px: 8, gap: 8, align: "center"}, [
            title(doc, "review-mode-btn", true),
            ui.text(info.preview || "#" + info.selected, {size: 12, color: "text-muted", minW: 0,
                shrink: true, fadeOut: true}),
        ]), ui.divider({color: "border-base"})];
        if (info.overlap) messages.push(ui.text(tr("overlapHelp"), {px: 16, pt: 12, wrap: true, color: "text-weak"}));
        messages.push(ui.text(status(info.status), {pad: 16, wrap: true, color: "text-muted"}));
        return ui.col({w: "full", h: "full"}, messages);
    }

    function gitSource(sid) {
        const doc = local.docs[sid];
        const info = doc?.TurnReview?.();
        if (info?.selected) doc.TurnReviewAction(info.token, "git");
    }
    return {render, title, choose, close, gitSource};
}

module.exports = {attach};
