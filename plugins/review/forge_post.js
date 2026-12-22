// One saved source per Review window. Only the check rendered for a particular
// preparation can confirm it, including when a previous frame's press arrives late.
const idle = {kind: "idle"};

function step(state, event) {
    if (event.job && state.job !== event.job && event.kind !== "begin") return [state];
    switch (event.kind) {
        case "begin":
            if (state.kind === "submitting" || state.kind === "verifying" ||
                (state.job?.id === event.job.id && state.kind !== "confirming")) break;
            return [{kind: "checking", job: event.job}, "checkout"];
        case "confirm":
            if (state.kind === "confirming" && event.id === state.job.id && event.ticket === state.job.ticket)
                return [{kind: "verifying", job: state.job, operation: state.result.operation}, "checkout"];
            break;
        case "checked":
            if (state.kind === "checking") return [{kind: "preparing", job: state.job}, "prepare"];
            if (state.kind === "verifying") return [{kind: "submitting", job: state.job}, "submit"];
            break;
        case "confirming":
            if (state.kind === "preparing") return [{kind: "confirming", job: state.job, result: event.result}];
            break;
        case "cancel":
            if (state.kind !== "submitting") return [idle];
            break;
        case "posted": return [idle, "refresh"];
        case "uncertain":
        case "failed": return [idle, "error"];
        case "cancelled":
        case "reset": return [idle];
    }
    return [state];
}

function attach(ctx, env, live, owner, destination, redraw, posted) {
    const system = ctx.GetService("System");
    const tr = (key, vars) => env.I18n.T("forge." + key, vars);
    let state = idle;

    function dispatch(event, paint = true) {
        const old = state;
        const [next, effect] = step(old, event);
        if (next === old) return;
        state = next;
        if (old.job && old.job !== next.job) {
            const ticket = old.job.ticket;
            task.defer(() => live.Get()?.cancelPost?.(ticket));
        }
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
    async function checkout(pending) {
        const {job} = pending, {o, origin} = job;
        try {
            const info = await o.doc.CheckoutAsync(true);
            if (state !== pending) return;
            const verified = owner(o.sid, o.doc, info);
            if (info?.requestPending || verified?.key !== o.key || verified.fixture !== o.fixture ||
                destination(o.sid, o.doc) !== o.key ||
                env.comments.ReviewLocalContext(o.sid)?.reference !== origin.reference) throw new Error(tr("changed"));
            if (pending.kind === "verifying" && o.fixture) throw new Error(tr("readOnly"));
            dispatch({kind: "checked", job});
        } catch (error) {
            dispatch({kind: "failed", job, message: String(error.message || error)});
        }
    }
    function changed() {
        const {kind, job} = state;
        if (kind !== "preparing" && kind !== "submitting" && kind !== "confirming") return;
        const {o, ticket, id, body} = job;
        if (destination(o.sid, o.doc) !== o.key) return dispatch({kind: "reset"});
        const result = live.Get()?.postResult?.(ticket);
        if (!result) return dispatch({kind: "failed", job, message: tr("unavailable")});
        if (result.kind === "confirming" && (result.sourceId !== id || !result.operation ||
            result.body !== body || result.url !== o.request.url || !!result.fixture !== o.fixture))
            return dispatch({kind: "failed", job, message: tr("changed")});
        dispatch({kind: result.kind, job, result, message: result.message});
    }
    function begin(o, data, id, body) {
        const reference = env.comments.ReviewLocalContext(o.sid)?.reference;
        const origin = {reference, sourceId: id, branchBase: o.base, revision: o.revision};
        const displayed = o.fixture ? {...(o.request.overlay || {request: o.request}), fixture: true} :
            data ? {request: data.request, account: data.account} : null;
        dispatch({kind: "begin", job: {o, id, body, ticket: system.RandomId(), origin, displayed}});
    }
    function control(o, c) {
        if (!c.file && c.author.kind !== "user") return;
        const {forge, number, url} = o.request;
        if (c.receipt) return {kind: "posted", forge, label: tr("published")};
        if (c.delivery) return {kind: "busy", forge, label: env.I18n.T("batch." + c.delivery)};
        const id = (forge === "gitlab" ? "MR !" : "PR #") + number;
        if (state.job?.id !== c.id) return {kind: "ready", forge, label: tr("postTo", {id})};
        if (state.kind !== "confirming") {
            const sending = state.kind === "verifying" || state.kind === "submitting";
            return {kind: "busy", forge, label: tr(sending ? "sending" : "preparing", {id})};
        }
        const {account, placement} = state.result;
        const where = placement.kind === "general" ? env.I18n.T("comments.group") :
            (placement.side === "old" ? placement.oldPath : placement.newPath) + ":" + placement.endLine;
        const title = tr("confirm", {id});
        const help = [title, url, account?.login && "@" + account.login, where, o.fixture && tr("readOnly")].filter(Boolean).join("\n");
        return {kind: "confirming", forge, label: title, help, ticket: state.job.ticket,
            cancel: tr("cancel"), caption: tr(placement.kind === "general" ? "generalTo" : "question",
                {id: (forge === "gitlab" ? "!" : "#") + number})};
    }
    return {
        begin, changed, control,
        confirm(id, ticket) { dispatch({kind: "confirm", id, ticket}); },
        cancel(paint = true) { dispatch({kind: "cancel"}, paint); },
        sync(o, local, data) {
            const {job} = state;
            if (!job) return;
            if (job.o.key !== o?.key || job.o.doc !== o.doc) return dispatch({kind: "reset"}, false);
            const before = state.result || job.displayed;
            const request = before?.request || before;
            if (data && before && ((before.account && (before.account.id !== data.account?.id ||
                before.account.host !== data.account?.host)) || (request.head && (request.head !== data.request?.head ||
                request.base !== data.request?.base)))) return dispatch({kind: "cancel"}, false);
            const c = local?.get(job.id);
            if (local && (!c || (c.file ? c.comment : c.body) !== job.body || c.receipt || c.delivery))
                dispatch({kind: "cancel"}, false);
        },
    };
}
module.exports = {attach};
