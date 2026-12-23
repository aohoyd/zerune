const ui = require("@opencode/ui");
const {differs} = require("./forge_post");

const closed = {kind: "closed"};
const locked = row => ["staged", "uncertain", "busy"].includes(row.kind);

function step(state, event) {
    if (event.job && state.job !== event.job && event.kind !== "open") return [state];
    switch (event.kind) {
        case "close": return [closed];
        case "open":
            if (state.kind !== "submitting") return [{kind: "checking", job: event.job}, "checkout"];
            break;
        case "checked":
            if (state.kind === "checking") return [{kind: "preparing", job: state.job}, "prepare"];
            if (state.kind === "validating") return [{...state, kind: "submitting"}, "submit"];
            if (state.kind === "retrying") return [closed, "retryDraft"];
            break;
        case "retryDraft":
            if (state.kind === "selecting" && state.job.check && !state.job.o.fixture &&
                state.preview.rows.some(row => row.sourceId === event.id && row.retryDraft))
                return [{kind: "retrying", job: state.job, id: event.id, preview: state.preview}, "checkout"];
            break;
        case "selecting":
            if (state.kind === "preparing") return [{kind: "selecting", job: state.job,
                preview: event.result, selected: new Set(event.result.rows
                    .filter(row => row.kind === "eligible" && (!state.job.checked || state.job.checked.has(row.sourceId)))
                    .map(row => row.sourceId))}, state.job.check ? "refresh" : null];
            break;
        case "toggle": {
            if (state.kind !== "selecting") break;
            const selected = new Set(state.selected);
            const ids = state.preview.rows.filter(r => r.kind === "eligible").map(r => r.sourceId);
            if (!event.id) return [{...state, selected: selected.size === ids.length ? new Set() : new Set(ids)}];
            if (!ids.includes(event.id)) break;
            if (selected.has(event.id)) selected.delete(event.id);
            else selected.add(event.id);
            return [{...state, selected}];
        }
        case "submit":
            if (state.kind === "selecting" && !state.job.o.fixture && state.selected.size && state.selected.size <= 100)
                return [{...state, kind: "validating"}, "checkout"];
            break;
        case "reselect": return [closed, "reselect"];
        case "outcomes":
        case "interrupted": {
            if (state.kind !== "submitting") break;
            const outcomes = event.result.outcomes || [];
            const rows = state.preview.rows.filter(row => state.selected.has(row.sourceId)).map(row => {
                const result = outcomes.find(item => item.sourceId === row.sourceId);
                return {...row, kind: result?.kind || "uncertain", message: result?.message || event.result.message};
            });
            return [{kind: "complete", job: state.job, preview: {...state.preview, rows}}, "refresh"];
        }
        case "failed":
            return [{kind: "failed", job: state.job, message: event.message, checked: state.selected || state.job.checked}];
    }
    return [state];
}

function attach(ctx, env, live, owner, destination, redraw, posted, post) {
    const system = ctx.GetService("System");
    const tr = (key, vars) => env.I18n.T("batch." + key, vars);
    let state = closed;

    function dispatch(event, paint = true) {
        const old = state, [next, effect] = step(old, event);
        if (next === old) return;
        state = next;
        if (old.job && old.job !== next.job) {
            const ticket = old.job.ticket;
            task.defer(() => live.Get()?.releaseReview?.(ticket));
        }
        if (effect === "checkout") task.spawn(() => checkout(next));
        if (effect === "retryDraft") {
            const {o, origin} = old.job;
            const {request, account} = old.preview;
            if (!live.Get()?.publishLocal?.(o.sid, {...origin, sourceId: old.id}, o.request, {request, account}))
                ctx.GetService("Toast").Error(o.request.url, env.I18n.T("forge.unavailable"));
        }
        if (effect === "prepare" || effect === "submit") {
            const {job} = next, {o, ticket, origin, displayed, check} = job;
            const api = live.Get();
            const ok = effect === "prepare" ?
                api?.prepareReview?.(o.sid, ticket, origin, o.request, displayed, check, job.selection) :
                api?.submitReview?.(ticket, next.preview.operation, [...next.selected]);
            if (!ok) return dispatch({kind: "failed", job, message: env.I18n.T("forge.unavailable")});
        }
        if (effect === "refresh") {
            if (next.kind === "complete") post.reset();
            return posted(next.job.o, next.preview.rows);
        }
        if (effect === "reselect") {
            post.reset();
            ctx.GetService("Toast").Error(old.job.o.request.url, event.message);
        }
        if (paint) redraw();
    }
    function open(o, data, check, selection, checked) {
        if (destination(o.sid, o.doc) !== o.key) return;
        const reference = env.comments.ReviewLocalContext(o.sid)?.reference;
        const origin = {reference, branchBase: o.base, revision: o.revision};
        const displayed = o.fixture ? {...(o.request.overlay || {request: o.request}), fixture: true} :
            data ? {request: data.request, account: data.account} : null;
        dispatch({kind: "open", job: {o, ticket: system.RandomId(), origin, displayed, check, selection, checked}});
    }
    async function checkout(pending) {
        const {job} = pending, {o, origin} = job;
        try {
            const info = await o.doc.CheckoutAsync(true);
            if (state !== pending) return;
            const verified = owner(o.sid, o.doc, info);
            if (info?.requestPending || verified?.key !== o.key || verified.fixture !== o.fixture ||
                destination(o.sid, o.doc) !== o.key ||
                env.comments.ReviewLocalContext(o.sid)?.reference !== origin.reference)
                return dispatch({kind: "reselect", job, message: env.I18n.T("forge.changed")});
            dispatch({kind: "checked", job});
        } catch (error) {
            dispatch({kind: "failed", job, message: String(error.message || error)});
        }
    }
    function changed() {
        const {kind, job} = state;
        if (kind !== "preparing" && kind !== "submitting") return;
        const {o, ticket} = job;
        if (destination(o.sid, o.doc) !== o.key) return dispatch({kind: "close"});
        const result = live.Get()?.reviewResult?.(ticket);
        if (!result) {
            const message = env.I18n.T("forge.unavailable");
            if (kind === "submitting") return dispatch({kind: "interrupted", job, result: {message}});
            return dispatch({kind: "failed", job, message});
        }
        if (result.kind === "selecting" && (!result.operation || result.request.url !== o.request.url ||
            !!result.fixture !== o.fixture)) return dispatch({kind: "reselect", job, message: env.I18n.T("forge.changed")});
        dispatch({kind: result.kind, job, result, message: result.message});
    }

    function render(sid, doc) {
        const view = state;
        if (!view.job || view.job.o.sid !== sid || destination(sid, doc) !== view.job.o.key) return null;
        const {job, preview, selected} = view;
        const act = fn => () => { if (state === view) fn(); };
        const button = (key, fn, primary, disabled) => ui.button({key: "batch-" + key, text: tr(key),
            size: "small", variant: primary ? "primary" : "neutral", disabled: !!disabled, onPress: act(fn)});
        const text = (value, strong, color) => ui.text(value, {size: 13, lineHeight: 19, wrap: true,
            weight: strong ? "medium" : "regular", color: color || (strong ? "text-strong" : "text-weak")});
        const fields = [text(tr(job.check ? "check" : "title"), true)], footer = [];
        const close = () => dispatch({kind: "close"});
        if (view.kind === "failed") {
            fields.push(text(view.message, false, "status-danger"));
            footer.push(button("close", close), button("retry", () => open(job.o, job.displayed, job.check, job.selection, view.checked), true));
        } else if (view.kind !== "selecting" && view.kind !== "complete") {
            fields.push(text(tr(view.kind === "submitting" ? "sending" : job.check ? "checking" : "preparing")));
            if (view.kind !== "submitting") footer.push(button("cancel", close));
        } else {
            const {action, request, rows, account} = preview;
            const selecting = view.kind === "selecting";
            const eligible = rows.filter(row => row.kind === "eligible");
            const waiting = rows.filter(locked);
            const id = (job.o.request.forge === "github" ? "PR #" : "MR !") + job.o.request.number;
            fields.push(text([id, account?.login && "@" + account.login].filter(Boolean).join("  ·  "), true),
                text(request.url));
            if (request.head) {
                const revs = [request.base, request.head].filter(Boolean);
                fields.push(ui.text(revs.map(sha => sha.slice(0, 10)).join(" → "), {
                    size: 12, lineHeight: 18, color: "text-muted", help: revs.join(" → "), wrap: true,
                }));
            }
            if (job.o.fixture) fields.push(text(env.I18n.T("forge.readOnly")));
            if (selecting && eligible.length) fields.push(text(tr(action)));
            if (!rows.length) fields.push(text(tr("empty")));
            const checkbox = (id, label) => ui.checkbox({key: "batch-select-" + (id || "all"), text: label,
                checked: id ? selected.has(id) : selected.size === eligible.length,
                onChange: act(() => dispatch({kind: "toggle", id}))});
            if (eligible.length) fields.push(checkbox(null, tr("all")));
            function card(row) {
                const {sourceId, body, first, last, side, kind, message} = row;
                const line = first && (first === last ? String(first) : first + "–" + last);
                const where = line ? env.I18n.T("comments." + (side || "new")) + " · " + line :
                    env.I18n.T("comments.group");
                const parts = kind === "eligible" ? [checkbox(sourceId, where)] :
                    [text(tr(kind), true, kind === "posted" ? "status-success" : undefined),
                        text([row.path, first && where].filter(Boolean).join(" · ") || where)];
                parts.push(text(body, true));
                if (message) parts.push(text(message));
                if (row.retryDraft && !job.o.fixture) parts.push(ui.button({
                    key: "retry-" + sourceId, text: env.I18n.T("forge.retry"), size: "small", variant: "neutral",
                    onPress: act(() => dispatch({kind: "retryDraft", id: sourceId})),
                }));
                fields.push(ui.col({key: "batch-item-" + sourceId, w: "full", gap: 6, pad: 10, radius: 7,
                    border: selected?.has(sourceId) ? "border-base" : "border-weak",
                    fill: selected?.has(sourceId) ? "surface-2" : undefined}, parts));
            }
            const groups = new Map();
            for (const row of eligible) {
                if (!groups.has(row.path)) groups.set(row.path, []);
                groups.get(row.path).push(row);
            }
            for (const [path, group] of groups) {
                fields.push(text(path || env.I18n.T("comments.group"), true));
                if (path) group.sort((a, b) => a.first - b.first || a.last - b.last);
                group.forEach(card);
            }
            for (const row of rows) if (row.kind !== "eligible") card(row);
            if (waiting.length) {
                fields.push(text(tr("waiting")));
                if (waiting.some(row => row.kind === "staged")) fields.push(
                    text(tr("otherDrafts"), true),
                    button("openMR", () => system.OpenExternal(request.url)));
                fields.push(button("check", () => open(job.o, null, waiting.map(row => row.sourceId))));
            }
            if (selecting && eligible.length) {
                const count = selected.size;
                footer.push(text(tr("count", {chosen: count, total: eligible.length})), ui.spacer(),
                    button("cancel", close), button(action === "stage" ? "stageButton" : "send",
                        () => dispatch({kind: "submit"}), true, !count || count > 100 || job.o.fixture));
                if (eligible.length > 100) fields.push(text(tr("limit")));
            } else footer.push(button("close", close));
        }
        return ui.col({key: "review-batch", w: "full", h: "full"}, [
            ui.col({key: "review-batch-list", grow: 1, minH: 0, scrollY: true, pad: 16, gap: 10}, fields),
            ui.divider({color: "border-weak"}),
            ui.row({w: "full", px: 12, py: 10, gap: 8, align: "center", wrap: true}, footer),
        ]);
    }

    return {
        render, changed,
        active() { return state !== closed; },
        review(o, data, selection) { if (state === closed) open(o, data, null, selection); },
        sync(o, data) {
            const {job, preview} = state;
            if (job && (o?.key !== job.o.key || o.doc !== job.o.doc || differs(preview || job.displayed, data)))
                dispatch({kind: "close"}, false);
        },
        recovery(o, data, ids) {
            return ui.button({key: "review-check-delivery", text: tr("check"), size: "small", variant: "neutral",
                onPress: () => { if (state === closed) open(o, data, ids); }});
        },
    };
}

module.exports = {attach};
