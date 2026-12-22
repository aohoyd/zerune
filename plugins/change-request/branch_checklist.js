// The contract exposes display rows and one short-lived confirmation token.
// Only this VM retains the exact inputs used to prepare a publication.
const publication = require("./branch_publication");
const delivery = require("./branch_delivery");
const batch = require("./branch_batch");

function pin(request) {
    const {url, base, head, start, mergeRequestId, source} = request;
    return {url, base, head, start, mergeRequestId, source};
}

function sameDestination(preview, view) {
    return publication.sameAccount(preview.account, view.account) &&
        JSON.stringify(preview.request) === JSON.stringify(pin(view.request));
}

function sessionSource(id) {
    return id && !/^forge-(new|reply)-/.test(id);
}

function display(sourceId, kind, body, p, message) {
    const path = p.path || (p.side === "old" ? p.oldPath : p.newPath);
    return {sourceId, kind, body, path, side: p.side, first: p.startLine, last: p.endLine, message};
}

// The fixture has neither a forge-side patch nor a provider account to authorize
// writes. Simulated line locations are never accepted as publication inputs.
function fixturePlacement(p) {
    return p.startLine ? {...p, kind: "inline"} : p;
}

async function prepare(ctx, job, displayed, check) {
    const {sid, active, fixture} = job;
    const comments = ctx.GetService("Comments");
    const view = await publication.open(ctx, job, displayed);
    const action = fixture ? fixture.action : await delivery.action(ctx, job, view);
    const saved = check ? await delivery.recover(ctx, job, view) : await batch.status(ctx, job, view);
    if (!active()) throw new Error(job.tr("changed"));
    const pending = new Map(saved.map(row => [row.sourceId, row.kind]));
    const items = [], rows = [], sources = new Map();
    for (const draft of comments.ReviewLocalDrafts(sid)) {
        sources.set(draft.id, {body: draft.comment, placement: {kind: "file", path: draft.file,
            startLine: draft.startLine, endLine: draft.stopLine, side: draft.side}});
    }
    for (const c of comments.ReviewLocalList(sid)) {
        if (c.resolution === "open" && c.author.kind === "user" && c.placement.kind !== "reply") sources.set(c.id, c);
        else sources.delete(c.id);
    }
    // Use the originally submitted text for locked items even after a local edit.
    for (const record of comments.ReviewList(sid, view.request.url)) {
        const {sourceId, placement, body} = record;
        if (!sessionSource(sourceId) || record.author.kind !== "user" || placement.kind === "reply") continue;
        const prior = record.publication.kind;
        const kind = prior === "posted" ? prior : pending.get(sourceId) ||
            (["uncertain", "submitting"].includes(prior) && "uncertain");
        if (!kind) continue;
        sources.delete(sourceId);
        if (kind !== "posted" || check?.includes(sourceId)) rows.push(display(sourceId, kind, body, placement));
    }
    for (const [sourceId, c] of sources) {
        if (!sessionSource(sourceId) || !c.body.trim()) continue;
        if (!active()) throw new Error(job.tr("changed"));
        const savedKind = pending.get(sourceId);
        if (savedKind) {
            if (savedKind !== "posted") rows.push(display(sourceId, savedKind, c.body, c.placement));
            continue;
        }
        try {
            const item = await publication.prepareItem(ctx, job, view, sourceId);
            const p = fixture ? fixturePlacement(item.local.placement) : item.placement;
            if (p.kind === "inline" || p.kind === "general") {
                items.push(item);
                rows.push(display(sourceId, "eligible", item.body, p));
            } else rows.push(display(sourceId, "unplaced", item.body, item.local.placement));
        } catch (error) {
            if (!active()) throw error;
            rows.push(display(sourceId, "invalid", c.body, c.placement, String(error.message || error).slice(0, 1200)));
        }
    }
    const preview = {action, request: pin(view.request), account: view.account, rows, fixture: !!fixture,
        operation: ctx.GetService("System").RandomId()};
    return {preview, items};
}

async function validate(ctx, job, prepared, ids) {
    const {preview, items} = prepared;
    const view = await publication.open(ctx, job, preview);
    if (!sameDestination(preview, view) || preview.action !== await delivery.action(ctx, job, view))
        throw new Error(job.tr("reselect"));
    const selected = items.filter(item => ids.includes(item.sourceId));
    if (selected.length !== ids.length) throw new Error(job.tr("reselect"));
    for (const item of selected) {
        const fresh = await publication.prepareItem(ctx, job, view, item.sourceId);
        if (!publication.sameItem(item, fresh) || fresh.placement.kind === "unplaced")
            throw new Error(job.tr("reselect"));
    }
    return {view, selected};
}

const idle = {kind: "idle"};
function step(state, event) {
    if (event.job && event.kind !== "begin" && event.job !== state.job) return [state];
    if (event.kind !== "begin" && event.ticket !== state.job?.ticket) return [state];
    switch (event.kind) {
        case "begin":
            if (state.kind !== "publishing") return [{kind: "preparing", job: event.job}, "prepare"];
            break;
        case "ready":
            if (state.kind === "preparing")
                return [{kind: "selecting", job: state.job, prepared: event.prepared}, "notify"];
            break;
        case "submit":
            if (state.kind === "selecting" && !state.job.fixture && state.prepared.preview.operation === event.operation &&
                Array.isArray(event.ids) && event.ids.length && event.ids.length <= 100 &&
                new Set(event.ids).size === event.ids.length)
                return [{kind: "validating", job: state.job}, "validate"];
            break;
        case "validated":
            if (state.kind === "validating") return [{kind: "publishing", job: state.job}, "send"];
            break;
        case "result": return [{kind: "complete", job: state.job, result: event.result}, "notify"];
        case "release": return [idle];
    }
    return [state];
}

function attach(ctx, publish, reviewingGit) {
    const sessions = ctx.GetService("Sessions"), server = ctx.GetService("Server");
    const comments = ctx.GetService("Comments"), system = ctx.GetService("System");
    const tr = key => ctx.GetService("I18n").T("publish." + key);
    let state = idle;
    function dispatch(event) {
        const old = state, [next, effect] = step(old, event);
        state = next;
        if (effect === "notify") publish();
        if (effect === "prepare" || effect === "validate" || effect === "send") task.spawn(async () => {
            const {job} = next, {ticket} = job;
            try {
                if (!job.active()) throw new Error(tr("changed"));
                if (effect === "prepare") {
                    const prepared = await prepare(ctx, job, event.displayed, event.check);
                    return dispatch({kind: "ready", job, ticket, prepared});
                }
                if (effect === "validate") {
                    const {view, selected} = await validate(ctx, job, old.prepared, event.ids);
                    return dispatch({kind: "validated", job, ticket, view, selected, action: old.prepared.preview.action});
                }
                const outcomes = await delivery.submit(ctx, job, event.view, event.selected, event.action);
                if (job.active() && event.action === "stage" && outcomes.some(row => row.kind === "staged"))
                    system.OpenExternal(event.view.request.url);
                dispatch({kind: "result", job, ticket, result: {kind: "outcomes", outcomes}});
            } catch (error) {
                const kind = effect === "validate" ? "reselect" : effect === "send" ? "interrupted" : "failed";
                dispatch({kind: "result", job, ticket, result: {kind, message: String(error.message || error).slice(0, 1200)}});
            }
        });
        return !!effect;
    }
    const reset = () => dispatch({kind: "release", ticket: state.job?.ticket});
    sessions.RoutedChanged.Connect(reset);
    ctx.Disposing.Connect(reset);
    return {
        dropChecklist(sid) { if (state.job?.sid === sid) reset(); },
        prepareReview(sid, ticket, origin, expected, displayed, check) {
            const session = sessions.Routed();
            if (!ticket || origin?.sourceId || origin?.threadId || !expected?.url?.startsWith("https://") ||
                session?.id !== sid || !reviewingGit(sid)) return false;
            const fixture = displayed?.fixture ? {request: displayed.request || expected, account: displayed.account,
                snapshot: displayed.snapshot || {files: []}, action: expected.forge === "github" ? "github" :
                    displayed.action === "stage" ? "stage" : "gitlab"} : null;
            const job = {sid, ticket, origin, expected, directory: session.directory, tr, fixture,
                active() {
                    const now = sessions.Routed();
                    return state.job === job && (fixture || server.IsLocal()) && now?.id === sid &&
                        now.serverId === session.serverId && now.directory === session.directory && reviewingGit(sid) &&
                        comments.ReviewLocalContext(sid)?.reference === origin.reference;
                },
            };
            return dispatch({kind: "begin", job, displayed, check});
        },
        reviewResult(ticket) {
            if (!ticket || state.job?.ticket !== ticket) return null;
            if (state.kind === "complete") return state.result;
            if (state.kind === "selecting") return {kind: "selecting", ...state.prepared.preview};
            return {kind: state.kind};
        },
        submitReview(ticket, operation, ids) { return dispatch({kind: "submit", ticket, operation, ids}); },
        releaseReview(ticket) { dispatch({kind: "release", ticket}); },
    };
}

module.exports = {attach};
