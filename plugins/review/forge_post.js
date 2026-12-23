// Each source has its own preparation. Serialize checkouts and fallback dialogs,
// while allowing other cards to be selected or removed during preparation.
const idle = {kind: "idle"};
const sending = row => row.kind === "verifying" || row.kind === "submitting";
const ready = row => row.kind === "confirming";

function step(state, event) {
    if (event.job && state.job !== event.job && event.kind !== "begin") return [state];
    switch (event.kind) {
        case "begin":
            if (!sending(state)) return [{kind: "queued", job: event.job}];
            break;
        case "start":
            if (state.kind === "queued") return [{kind: "checking", job: state.job}, "checkout"];
            break;
        case "confirm":
            if (ready(state)) return [{kind: "verifying", job: state.job, operation: state.result.operation}, "checkout"];
            break;
        case "checked":
            if (state.kind === "checking" || state.kind === "queued")
                return [{kind: "preparing", job: state.job}, "prepare"];
            if (state.kind === "verifying") return [{kind: "submitting", job: state.job}, "submit"];
            break;
        case "confirming":
            if (state.kind === "preparing") return [{kind: "confirming", job: state.job, result: event.result}];
            break;
        case "cancel":
            if (!sending(state)) return [idle];
            break;
        case "posted": return [idle, "refresh"];
        case "uncertain":
        case "failed": return [idle, "error"];
        case "cancelled":
        case "reset": return [idle];
    }
    return [state];
}

function differs(before, data) {
    if (!before || !data) return false;
    const a = before.account, b = data.account;
    const request = before.request || before, current = data.request || data;
    return (a && (a.id !== b?.id || a.host !== b?.host || a.login !== b?.login)) ||
        (request.head && (request.head !== current.head || request.base !== current.base ||
            (request.start ?? null) !== (current.start ?? null) ||
            (request.mergeRequestId ?? null) !== (current.mergeRequestId ?? null) ||
            request.source !== current.source));
}

function attach(ctx, env, live, owner, destination, redraw, posted) {
    const system = ctx.GetService("System");
    const tr = (key, vars) => env.I18n.T("forge." + key, vars);
    const rows = new Map();
    // Invalidate clicks from a frame with different membership, even when
    // removing another card turns a preview action into a direct write.
    let ticket;

    function allReady() {
        for (const row of rows.values()) if (!ready(row)) return false;
        return rows.size > 0;
    }
    function advance() {
        let first;
        for (const row of rows.values()) {
            if (row.kind === "queued") first ||= row.job;
            else if (row.kind === "checking" || sending(row)) return;
        }
        if (first) dispatch({kind: "start", job: first});
    }
    function dispatch(event, paint = true) {
        const {id} = event.job;
        const old = rows.get(id) || idle;
        const [next, effect] = step(old, event);
        if (next === old) return;
        if (next === idle) rows.delete(id);
        else rows.set(id, next);
        if (event.kind !== "reset") ticket = system.RandomId();
        if (old.job && old.job.ticket !== next.job?.ticket) {
            const retired = old.job.ticket;
            task.defer(() => live.Get()?.cancelPost?.(retired));
        }
        if (event.kind !== "reset" && (next.kind === "queued" || next === idle)) task.defer(advance);
        if (effect === "checkout") task.spawn(() => checkout(next));
        if (effect === "prepare" || effect === "submit") {
            const {job} = next, {o, ticket, origin, displayed} = job;
            const api = live.Get();
            const ok = effect === "prepare" ?
                api?.preparePost?.(o.sid, ticket, origin, o.request, displayed) :
                api?.confirmPost?.(ticket, old.operation);
            if (!ok) return dispatch({kind: "failed", job, message: tr("unavailable")});
        }
        if (effect === "error") ctx.GetService("Toast").Error(old.job.o.request.url, event.message || tr("unavailable"));
        if (effect === "refresh") return posted(old.job.o);
        if (paint) redraw();
    }
    function reset() {
        for (const {job} of rows.values()) dispatch({kind: "reset", job}, false);
    }
    async function checkout(pending) {
        const {job} = pending, {o, origin} = job;
        try {
            const info = await o.doc.CheckoutAsync(true);
            if (rows.get(job.id) !== pending) return;
            const verified = owner(o.sid, o.doc, info);
            if (info?.requestPending || verified?.key !== o.key || verified.fixture !== o.fixture ||
                destination(o.sid, o.doc) !== o.key ||
                env.comments.ReviewLocalContext(o.sid)?.reference !== origin.reference) throw new Error(tr("changed"));
            if (pending.kind === "verifying" && o.fixture) throw new Error(tr("readOnly"));
            if (pending.kind === "verifying") return dispatch({kind: "checked", job});
            dispatch({kind: "checked", job}, false);
            for (const row of rows.values()) {
                if (row.kind === "queued" && row.job.o.key === o.key && row.job.o.doc === o.doc &&
                    row.job.o.fixture === o.fixture && row.job.origin.reference === origin.reference)
                    dispatch({kind: "checked", job: row.job}, false);
            }
            task.defer(advance);
            redraw();
        } catch (error) {
            dispatch({kind: "failed", job, message: String(error.message || error)});
        }
    }
    function changed() {
        for (const {kind, job} of rows.values()) {
            if (kind !== "preparing" && kind !== "submitting") continue;
            const {o, ticket, id, body} = job;
            if (destination(o.sid, o.doc) !== o.key) return reset();
            const result = live.Get()?.postResult?.(ticket);
            if (!result) {
                dispatch({kind: "failed", job, message: tr("unavailable")});
                continue;
            }
            if (result.kind === kind) continue;
            // The provider can finish before the render that observes a saved edit.
            if (kind === "preparing" && ["failed", "confirming"].includes(result.kind)) {
                const c = env.comments.ReviewLocalList(o.sid, id)[0] || env.comments.ReviewLocalDrafts(o.sid, id)[0];
                const saved = c?.file ? c.comment : c?.body;
                if (saved && saved !== body) {
                    replace(job, saved, true);
                    continue;
                }
            }
            if (result.kind === "confirming" && [...rows.values()].some(row => differs(row.result, result))) {
                reset();
                ctx.GetService("Toast").Error(o.request.url, tr("changed"));
                return redraw();
            }
            if (result.kind === "confirming" && (result.sourceId !== id || !result.operation ||
                result.body !== body || result.url !== o.request.url || !!result.fixture !== o.fixture))
                dispatch({kind: "failed", job, message: tr("changed")});
            else dispatch({kind: result.kind, job, result, message: result.message});
        }
    }
    function replace(job, body, paint) {
        // Keep the source ticket for a saved edit. Both the provider operation
        // and the rendered selection ticket are renewed before confirming.
        dispatch({kind: "begin", job: {...job, body}}, paint);
    }
    function begin(o, data, id, body) {
        if (rows.has(id) || [...rows.values()].some(sending)) return;
        if (rows.size >= 100) return ctx.GetService("Toast").Info(o.request.url, env.I18n.T("batch.limit"));
        const reference = env.comments.ReviewLocalContext(o.sid)?.reference;
        const origin = {reference, sourceId: id, branchBase: o.base, revision: o.revision};
        const displayed = o.fixture ? {...(o.request.overlay || {request: o.request}), fixture: true} :
            data ? {request: data.request, account: data.account} : null;
        dispatch({kind: "begin", job: {o, id, body, ticket: system.RandomId(), origin, displayed}});
    }
    function confirm(id, rendered) {
        const row = rows.get(id);
        if (!row || !rendered || rendered !== ticket || env.forge.batch.active()) return;
        if (rows.size === 1) return dispatch({kind: "confirm", job: row.job});
        preview();
    }
    function preview() {
        if (env.forge.batch.active() || !allReady()) return;
        const selected = [...rows.values()];
        const {o, displayed} = selected[0].job;
        env.forge.batch.review(o, displayed, selected.map(({job, result}) =>
            ({sourceId: job.id, ticket: job.ticket, operation: result.operation})));
    }
    function control(o, c) {
        const {forge, number, url} = o.request;
        if (c.receipt) return {kind: "posted", forge, label: tr("published")};
        if (c.delivery) return {kind: "busy", forge, label: env.I18n.T("batch." + c.delivery)};
        const id = (forge === "gitlab" ? "MR !" : "PR #") + number;
        const row = rows.get(c.id);
        if (!row) return {kind: "ready", forge, label: tr("postTo", {id})};
        if (sending(row)) return {kind: "busy", forge, label: tr("sending", {id})};
        const disabled = !allReady();
        const {account, placement} = row.result || {};
        const where = !placement ? null : placement.kind === "general" ? env.I18n.T("comments.group") :
            (placement.side === "old" ? placement.oldPath : placement.newPath) + ":" + placement.endLine;
        const title = disabled ? tr("preparing", {id}) : rows.size > 1 ?
            tr("preview", {count: rows.size, id}) : tr("confirm", {id});
        const help = [title, url, account?.login && "@" + account.login, where, o.fixture && tr("readOnly")].filter(Boolean).join("\n");
        const short = (forge === "gitlab" ? "!" : "#") + number;
        const caption = !placement ? title : tr(placement.kind === "general" ? "generalTo" : "question", {id: short});
        return {kind: "confirming", forge, label: title, help, ticket, disabled, cancel: tr("cancel"),
            caption: rows.size > 1 ? short + " · " + rows.size : caption};
    }
    return {
        begin, changed, control, confirm, preview, reset,
        cancel(id, rendered) {
            const row = rows.get(id);
            if (row && rendered === ticket) dispatch({kind: "cancel", job: row.job});
        },
        sync(o, local, data) {
            for (const {job, result} of rows.values()) {
                if (job.o.key !== o?.key || job.o.doc !== o.doc || differs(result || job.displayed, data)) {
                    reset();
                    return true;
                }
                if (!local) continue;
                const c = local.get(job.id);
                if (!c || c.receipt || c.delivery) {
                    dispatch({kind: "cancel", job}, false);
                    continue;
                }
                const body = c.file ? c.comment : c.body;
                if (body !== job.body) replace(job, body, false);
            }
        },
    };
}
module.exports = {attach, differs};
